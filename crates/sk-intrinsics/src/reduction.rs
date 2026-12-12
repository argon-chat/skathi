use crate::{Isa, Op};
use Kind::*;
use Reduce::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduce {
    SumF32,
    DotF32,
    MinF32,
    MaxF32,
    SumF64,
    DotF64,
    MinF64,
    MaxF64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sum,
    Dot,
    Min,
    Max,
}

impl Reduce {
    const fn kind(self) -> Kind {
        match self {
            SumF32 | SumF64 => Sum,
            DotF32 | DotF64 => Dot,
            MinF32 | MinF64 => Min,
            MaxF32 | MaxF64 => Max,
        }
    }

    pub const fn unit(self) -> usize {
        match self {
            SumF32 | DotF32 | MinF32 | MaxF32 => 4,
            SumF64 | DotF64 | MinF64 | MaxF64 => 8,
        }
    }

    pub(super) const fn initial(self) -> f32 {
        self.initial64() as f32
    }

    pub(super) const fn initial64(self) -> f64 {
        match self.kind() {
            Sum | Dot => 0.0,
            Min => f64::INFINITY,
            Max => f64::NEG_INFINITY,
        }
    }

    pub(super) fn combine(self, x: f32, y: f32) -> f32 {
        match self.kind() {
            Sum | Dot => x + y,
            _ if x.is_nan() || y.is_nan() => f32::NAN,
            Min if x == y => f32::from_bits(x.to_bits() | y.to_bits()),
            Max if x == y => f32::from_bits(x.to_bits() & y.to_bits()),
            Min => x.min(y),
            Max => x.max(y),
        }
    }

    pub(super) fn combine64(self, x: f64, y: f64) -> f64 {
        match self.kind() {
            Sum | Dot => x + y,
            _ if x.is_nan() || y.is_nan() => f64::NAN,
            Min if x == y => f64::from_bits(x.to_bits() | y.to_bits()),
            Max if x == y => f64::from_bits(x.to_bits() & y.to_bits()),
            Min => x.min(y),
            Max => x.max(y),
        }
    }
}

#[derive(Clone, Copy)]
struct Inputs<L> {
    a: *const u8,
    b: *const u8,
    bytes: usize,
    lanes: L,
}

impl<T: Copy + std::ops::Mul<Output = T>, const N: usize> Inputs<[T; N]> {
    unsafe fn tail(
        self,
        op: Kind,
        mut lanes: [T; N],
        start: usize,
        combine: impl Fn(T, T) -> T,
    ) -> [T; N] {
        for i in (start..self.bytes).step_by(size_of::<T>()) {
            // SAFETY: complete elements, b is read only for a dot product.
            let x = unsafe {
                let a = self.a.add(i).cast::<T>().read_unaligned();
                if op == Dot {
                    a * self.b.add(i).cast::<T>().read_unaligned()
                } else {
                    a
                }
            };
            let lane = &mut lanes[i / size_of::<T>() % N];
            *lane = combine(*lane, x);
        }
        lanes
    }
}

pub(super) fn horizontal<T: Copy>(mut lanes: [T; 8], combine: impl Fn(T, T) -> T) -> T {
    for step in [4, 2, 1] {
        for i in 0..step {
            lanes[i] = combine(lanes[i], lanes[i + step]);
        }
    }
    lanes[0]
}

pub(super) fn horizontal64([a, b, c, d]: [f64; 4], combine: impl Fn(f64, f64) -> f64) -> f64 {
    combine(combine(a, c), combine(b, d))
}

/// Accumulates eight f32 or four f64 lanes, then combines halves until one remains.
///
/// # Safety
/// `a` and, for dot products, `b` must be readable for `bytes` bytes for the duration of the call.
pub unsafe fn reduce(isa: Isa, op: Reduce, a: *const u8, b: *const u8, bytes: usize) -> f64 {
    assert!(bytes.is_multiple_of(op.unit()));
    let add = if op.unit() == 8 {
        Op::AddF64
    } else {
        Op::AddF32
    };
    let selected = match isa {
        Isa::Auto => add.best(),
        _ => {
            assert!(isa.supports(add) && isa.is_supported());
            Some(isa)
        }
    };
    // SAFETY: the caller holds the input ranges for this reduction.
    unsafe {
        if op.unit() == 8 {
            let lanes = accumulate64(selected, op, a, b, bytes, [op.initial64(); 4]);
            horizontal64(lanes, |x, y| op.combine64(x, y))
        } else {
            let lanes = accumulate(selected, op, a, b, bytes, [op.initial(); 8]);
            f64::from(horizontal(lanes, |x, y| op.combine(x, y)))
        }
    }
}

pub(super) unsafe fn accumulate(
    selected: Option<Isa>,
    op: Reduce,
    a: *const u8,
    b: *const u8,
    bytes: usize,
    lanes: [f32; 8],
) -> [f32; 8] {
    let p = Inputs { a, b, bytes, lanes };
    // SAFETY: the ISA is available and the caller guarantees the operand ranges.
    unsafe {
        let (lanes, at) = match selected {
            #[cfg(target_arch = "x86_64")]
            Some(Isa::Avx) => x86::avx(op.kind(), p),
            #[cfg(target_arch = "x86_64")]
            Some(Isa::Sse) => x86::sse(op.kind(), p),
            #[cfg(target_arch = "aarch64")]
            Some(Isa::Neon) => neon::reduce(op.kind(), p),
            _ => (lanes, 0),
        };
        p.tail(op.kind(), lanes, at, |x, y| op.combine(x, y))
    }
}

pub(super) unsafe fn accumulate64(
    selected: Option<Isa>,
    op: Reduce,
    a: *const u8,
    b: *const u8,
    bytes: usize,
    lanes: [f64; 4],
) -> [f64; 4] {
    let p = Inputs { a, b, bytes, lanes };
    // SAFETY: the ISA is available and the caller guarantees the operand ranges.
    unsafe {
        let (lanes, at) = match selected {
            #[cfg(target_arch = "x86_64")]
            Some(Isa::Avx) => x86::avx64(op.kind(), p),
            #[cfg(target_arch = "x86_64")]
            Some(Isa::Sse2) => x86::sse2(op.kind(), p),
            #[cfg(target_arch = "aarch64")]
            Some(Isa::Neon) => neon::reduce64(op.kind(), p),
            _ => (lanes, 0),
        };
        p.tail(op.kind(), lanes, at, |x, y| op.combine64(x, y))
    }
}

// Keep the same 32-byte accumulator on narrow and wide SIMD targets.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
macro_rules! fold {
    ($p:ident, $ty:ty, |$v:ident, $a:ident $(, $b:ident)?| $body:expr) => {{
        let mut lanes = $p.lanes;
        let mut i = 0;
        while i + 32 <= $p.bytes {
            for j in (0..32).step_by(size_of::<$ty>()) {
                let acc = lanes.as_mut_ptr().byte_add(j).cast::<$ty>();
                let $v = acc.read_unaligned();
                let $a = $p.a.add(i + j).cast::<$ty>().read_unaligned();
                $(let $b = $p.b.add(i + j).cast::<$ty>().read_unaligned();)?
                acc.write_unaligned($body);
            }
            i += 32;
        }
        (lanes, i)
    }};
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::*;
    use std::arch::x86_64::*;

    // Packed min and max return the right operand on a tie. Combining both orders preserves
    // the sign of zero. OR already propagates NaNs for minimum, AND needs an unordered mask.
    pub(super) unsafe fn sse(op: Kind, p: Inputs<[f32; 8]>) -> ([f32; 8], usize) {
        // SAFETY: fold operates on complete 32-byte blocks.
        unsafe {
            match op {
                Sum => fold!(p, __m128, |v, a| _mm_add_ps(v, a)),
                Dot => fold!(p, __m128, |v, a, b| _mm_add_ps(v, _mm_mul_ps(a, b))),
                Min => fold!(p, __m128, |v, a| _mm_or_ps(
                    _mm_min_ps(v, a),
                    _mm_min_ps(a, v)
                )),
                Max => fold!(p, __m128, |v, a| _mm_or_ps(
                    _mm_cmpunord_ps(v, a),
                    _mm_and_ps(_mm_max_ps(v, a), _mm_max_ps(a, v))
                )),
            }
        }
    }

    pub(super) unsafe fn sse2(op: Kind, p: Inputs<[f64; 4]>) -> ([f64; 4], usize) {
        // SAFETY: fold operates on complete 32-byte blocks.
        unsafe {
            match op {
                Sum => fold!(p, __m128d, |v, a| _mm_add_pd(v, a)),
                Dot => fold!(p, __m128d, |v, a, b| _mm_add_pd(v, _mm_mul_pd(a, b))),
                Min => fold!(p, __m128d, |v, a| _mm_or_pd(
                    _mm_min_pd(v, a),
                    _mm_min_pd(a, v)
                )),
                Max => fold!(p, __m128d, |v, a| _mm_or_pd(
                    _mm_cmpunord_pd(v, a),
                    _mm_and_pd(_mm_max_pd(v, a), _mm_max_pd(a, v))
                )),
            }
        }
    }

    #[target_feature(enable = "avx")]
    pub(super) unsafe fn avx(op: Kind, p: Inputs<[f32; 8]>) -> ([f32; 8], usize) {
        // SAFETY: fold operates on complete 32-byte blocks.
        unsafe {
            match op {
                Sum => fold!(p, __m256, |v, a| _mm256_add_ps(v, a)),
                Dot => fold!(p, __m256, |v, a, b| _mm256_add_ps(v, _mm256_mul_ps(a, b))),
                Min => fold!(p, __m256, |v, a| _mm256_or_ps(
                    _mm256_min_ps(v, a),
                    _mm256_min_ps(a, v)
                )),
                Max => fold!(p, __m256, |v, a| _mm256_or_ps(
                    _mm256_cmp_ps::<_CMP_UNORD_Q>(v, a),
                    _mm256_and_ps(_mm256_max_ps(v, a), _mm256_max_ps(a, v))
                )),
            }
        }
    }

    #[target_feature(enable = "avx")]
    pub(super) unsafe fn avx64(op: Kind, p: Inputs<[f64; 4]>) -> ([f64; 4], usize) {
        // SAFETY: fold operates on complete 32-byte blocks.
        unsafe {
            match op {
                Sum => fold!(p, __m256d, |v, a| _mm256_add_pd(v, a)),
                Dot => fold!(p, __m256d, |v, a, b| _mm256_add_pd(v, _mm256_mul_pd(a, b))),
                Min => fold!(p, __m256d, |v, a| _mm256_or_pd(
                    _mm256_min_pd(v, a),
                    _mm256_min_pd(a, v)
                )),
                Max => fold!(p, __m256d, |v, a| _mm256_or_pd(
                    _mm256_cmp_pd::<_CMP_UNORD_Q>(v, a),
                    _mm256_and_pd(_mm256_max_pd(v, a), _mm256_max_pd(a, v))
                )),
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
mod neon {
    use super::*;
    use std::arch::aarch64::*;

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn reduce(op: Kind, p: Inputs<[f32; 8]>) -> ([f32; 8], usize) {
        // SAFETY: fold operates on complete 32-byte blocks.
        unsafe {
            match op {
                Sum => fold!(p, float32x4_t, |v, a| vaddq_f32(v, a)),
                Dot => fold!(p, float32x4_t, |v, a, b| vaddq_f32(v, vmulq_f32(a, b))),
                Min => fold!(p, float32x4_t, |v, a| vminq_f32(v, a)),
                Max => fold!(p, float32x4_t, |v, a| vmaxq_f32(v, a)),
            }
        }
    }

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn reduce64(op: Kind, p: Inputs<[f64; 4]>) -> ([f64; 4], usize) {
        // SAFETY: fold operates on complete 32-byte blocks.
        unsafe {
            match op {
                Sum => fold!(p, float64x2_t, |v, a| vaddq_f64(v, a)),
                Dot => fold!(p, float64x2_t, |v, a, b| vaddq_f64(v, vmulq_f64(a, b))),
                Min => fold!(p, float64x2_t, |v, a| vminq_f64(v, a)),
                Max => fold!(p, float64x2_t, |v, a| vmaxq_f64(v, a)),
            }
        }
    }
}
