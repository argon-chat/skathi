use super::{Lane, Step, INPUTS, VALUE_SLOTS};
use crate::{Args, Isa, Op};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Formula {
    Single(Op),
    SumSquares,
    Magnitude,
    SumSquares3,
    Magnitude3,
    AbsDiff,
    SquareDiff,
    SqrtAbs,
    SqrtSum,
    MulSub,
    AddProduct,
    SubProduct,
    ScaledSum,
    ScaledDiff,
}

use Formula::*;

pub(super) fn select(
    step: Step,
    code: &[Step],
    uses: &[usize; VALUE_SLOTS],
) -> (Formula, [usize; 3]) {
    use Op::*;
    let (add, sub, mul, abs, mul_add) = if step.op.unit() == 8 {
        (AddF64, SubF64, MulF64, AbsF64, MulAddF64)
    } else {
        (AddF32, SubF32, MulF32, AbsF32, MulAddF32)
    };
    // A shared node must remain a single computation, even when it fits a pattern.
    let operands = |id: usize, op| {
        let s = code.get(id.checked_sub(INPUTS)?)?;
        (uses[id] == 1 && s.op == op).then_some(s.args)
    };
    let square = |id| {
        let [a, b, _] = operands(id, mul)?;
        (a == b).then_some(a)
    };
    let pair = |[a, b, _]: [usize; 3]| Some([square(a)?, square(b)?]);
    let [a, b, _] = step.args;
    let root = matches!(step.op, SqrtF32 | SqrtF64);
    let sum = if root {
        operands(a, add)
    } else {
        (step.op == add).then_some(step.args)
    };
    if let Some(args @ [x, y, _]) = sum {
        if let Some([u, v]) = pair(args) {
            return (if root { Magnitude } else { SumSquares }, [u, v, 0]);
        }
        if let (Some([u, v]), Some(w)) = (operands(x, add).and_then(pair), square(y)) {
            return (if root { Magnitude3 } else { SumSquares3 }, [u, v, w]);
        }
        if root {
            return (SqrtSum, args);
        }
    }
    match step.op {
        AbsF32 | AbsF64 if let Some(args) = operands(a, sub) => return (AbsDiff, args),
        SqrtF32 | SqrtF64 if let Some(args) = operands(a, abs) => return (SqrtAbs, args),
        AddF32 | SubF32 | AddF64 | SubF64 => {
            if let Some([x, y, _]) = operands(a, mul) {
                return (
                    if step.op == add {
                        Single(mul_add)
                    } else {
                        MulSub
                    },
                    [x, y, b],
                );
            }
            if let Some([x, y, _]) = operands(b, mul) {
                return (
                    if step.op == add {
                        AddProduct
                    } else {
                        SubProduct
                    },
                    [a, x, y],
                );
            }
        }
        MulF32 | MulF64 => {
            if a == b && a >= INPUTS && uses[a] == 2 && code[a - INPUTS].op == sub {
                return (SquareDiff, code[a - INPUTS].args);
            }
            if let Some([x, y, _]) = operands(a, add) {
                return (ScaledSum, [x, y, b]);
            }
            if let Some([x, y, _]) = operands(a, sub) {
                return (ScaledDiff, [x, y, b]);
            }
        }
        _ => {}
    }
    (Single(step.op), step.args)
}

impl Formula {
    pub(super) fn best(self, lane: Lane) -> Option<Isa> {
        match self {
            Single(op) => op.best(),
            _ if lane == Lane::F64 => Op::AddF64.best(),
            _ => Op::AddF32.best(),
        }
    }

    pub(super) unsafe fn run(self, lane: Lane, isa: Option<Isa>, p: Args) {
        // SAFETY: the plan checked the ISA for each formula and the caller holds its ranges.
        unsafe {
            if let Single(op) = self {
                return crate::run_selected(isa, op, p);
            }
            let at = match (lane, isa) {
                #[cfg(target_arch = "x86_64")]
                (Lane::F32, Some(Isa::Avx)) => x86::avx(self, p),
                #[cfg(target_arch = "x86_64")]
                (Lane::F64, Some(Isa::Avx)) => x86::avx64(self, p),
                #[cfg(target_arch = "x86_64")]
                (Lane::F64, Some(Isa::Sse2)) => x86::sse64(self, p),
                #[cfg(target_arch = "x86_64")]
                (Lane::F32, Some(Isa::Sse)) => x86::sse(self, p),
                #[cfg(target_arch = "aarch64")]
                (Lane::F32, Some(Isa::Neon)) => neon(self, p),
                #[cfg(target_arch = "aarch64")]
                (Lane::F64, Some(Isa::Neon)) => neon64(self, p),
                _ => 0,
            };
            if at < p.bytes {
                scalar(self, lane, p, at);
            }
        }
    }
}

// Use the same expression tree for vectors and tails. A plain multiply must round before add.
macro_rules! evaluate {
    ($f:ident, $p:ident, $at:expr, $ty:ty, $add:path, $sub:path, $mul:path, $abs:path, $sqrt:path) => {
        match $f {
            SumSquares => map!($p, $at, $ty, |a, b| $add($mul(a, a), $mul(b, b))),
            Magnitude => map!($p, $at, $ty, |a, b| $sqrt($add($mul(a, a), $mul(b, b)))),
            SumSquares3 => map!($p, $at, $ty, |a, b, c| $add(
                $add($mul(a, a), $mul(b, b)),
                $mul(c, c)
            )),
            Magnitude3 => map!($p, $at, $ty, |a, b, c| $sqrt($add(
                $add($mul(a, a), $mul(b, b)),
                $mul(c, c)
            ))),
            AbsDiff => map!($p, $at, $ty, |a, b| $abs($sub(a, b))),
            SquareDiff => map!($p, $at, $ty, |a, b| {
                let d = $sub(a, b);
                $mul(d, d)
            }),
            SqrtAbs => map!($p, $at, $ty, |a| $sqrt($abs(a))),
            SqrtSum => map!($p, $at, $ty, |a, b| $sqrt($add(a, b))),
            MulSub => map!($p, $at, $ty, |a, b, c| $sub($mul(a, b), c)),
            AddProduct => map!($p, $at, $ty, |a, b, c| $add(a, $mul(b, c))),
            SubProduct => map!($p, $at, $ty, |a, b, c| $sub(a, $mul(b, c))),
            ScaledSum => map!($p, $at, $ty, |a, b, c| $mul($add(a, b), c)),
            ScaledDiff => map!($p, $at, $ty, |a, b, c| $mul($sub(a, b), c)),
            Single(_) => unreachable!(),
        }
    };
}

unsafe fn scalar(f: Formula, lane: Lane, p: Args, start: usize) {
    use std::ops::{Add, Mul, Sub};
    // SAFETY: map reads and writes complete elements, including an unaligned tail.
    unsafe {
        if lane == Lane::F64 {
            evaluate!(
                f,
                p,
                start,
                f64,
                f64::add,
                f64::sub,
                f64::mul,
                f64::abs,
                f64::sqrt
            );
        } else {
            evaluate!(
                f,
                p,
                start,
                f32,
                f32::add,
                f32::sub,
                f32::mul,
                f32::abs,
                f32::sqrt
            );
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::*;
    use std::arch::x86_64::*;

    fn abs128d(v: __m128d) -> __m128d {
        // SAFETY: SSE2 is part of x86-64.
        unsafe { _mm_andnot_pd(_mm_set1_pd(-0.0), v) }
    }

    #[target_feature(enable = "avx")]
    fn abs256d(v: __m256d) -> __m256d {
        _mm256_andnot_pd(_mm256_set1_pd(-0.0), v)
    }

    pub(super) unsafe fn sse64(f: Formula, p: Args) -> usize {
        // SAFETY: map processes complete vectors within the checked ranges.
        unsafe {
            evaluate!(
                f,
                p,
                0,
                __m128d,
                _mm_add_pd,
                _mm_sub_pd,
                _mm_mul_pd,
                abs128d,
                _mm_sqrt_pd
            )
        }
    }

    #[target_feature(enable = "avx")]
    pub(super) unsafe fn avx64(f: Formula, p: Args) -> usize {
        // SAFETY: map processes complete vectors within the checked ranges.
        unsafe {
            evaluate!(
                f,
                p,
                0,
                __m256d,
                _mm256_add_pd,
                _mm256_sub_pd,
                _mm256_mul_pd,
                abs256d,
                _mm256_sqrt_pd
            )
        }
    }

    fn abs128(v: __m128) -> __m128 {
        // SAFETY: SSE is part of x86-64.
        unsafe { _mm_andnot_ps(_mm_set1_ps(-0.0), v) }
    }

    #[target_feature(enable = "avx")]
    fn abs256(v: __m256) -> __m256 {
        _mm256_andnot_ps(_mm256_set1_ps(-0.0), v)
    }

    pub(super) unsafe fn sse(f: Formula, p: Args) -> usize {
        // SAFETY: map processes complete vectors within the checked ranges.
        unsafe {
            evaluate!(
                f,
                p,
                0,
                __m128,
                _mm_add_ps,
                _mm_sub_ps,
                _mm_mul_ps,
                abs128,
                _mm_sqrt_ps
            )
        }
    }

    #[target_feature(enable = "avx")]
    pub(super) unsafe fn avx(f: Formula, p: Args) -> usize {
        // SAFETY: map processes complete vectors within the checked ranges.
        unsafe {
            evaluate!(
                f,
                p,
                0,
                __m256,
                _mm256_add_ps,
                _mm256_sub_ps,
                _mm256_mul_ps,
                abs256,
                _mm256_sqrt_ps
            )
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn neon(f: Formula, p: Args) -> usize {
    use std::arch::aarch64::*;
    // SAFETY: map processes complete vectors within the checked ranges.
    unsafe {
        evaluate!(
            f,
            p,
            0,
            float32x4_t,
            vaddq_f32,
            vsubq_f32,
            vmulq_f32,
            vabsq_f32,
            vsqrtq_f32
        )
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn neon64(f: Formula, p: Args) -> usize {
    use std::arch::aarch64::*;
    // SAFETY: map processes complete vectors within the checked ranges.
    unsafe {
        evaluate!(
            f,
            p,
            0,
            float64x2_t,
            vaddq_f64,
            vsubq_f64,
            vmulq_f64,
            vabsq_f64,
            vsqrtq_f64
        )
    }
}
