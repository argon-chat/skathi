//! SIMD operations on contiguous unaligned buffers. Each operand can also be the destination.

macro_rules! instruction_sets {
    ($($isa:ident => $feature:tt),+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Isa {
            Auto,
            $($isa,)+
            Neon,
        }

        impl Isa {
            pub const ALL: [Self; 10] = [$(Self::$isa,)+ Self::Neon];

            pub const fn name(self) -> &'static str {
                match self {
                    Self::Auto => "auto",
                    $(Self::$isa => $feature,)+
                    Self::Neon => "neon",
                }
            }

            pub const fn export(self) -> &'static str {
                match self {
                    Self::Auto => "Simd",
                    $(Self::$isa => stringify!($isa),)+
                    Self::Neon => "Neon",
                }
            }

            pub const fn is_guaranteed(self) -> bool {
                match self {
                    Self::Auto => true,
                    $(Self::$isa => cfg!(all(target_arch = "x86_64", target_feature = $feature)),)+
                    Self::Neon => cfg!(all(target_arch = "aarch64", target_feature = "neon")),
                }
            }

            pub fn is_supported(self) -> bool {
                match self {
                    Self::Auto => true,
                    $(
                        #[cfg(target_arch = "x86_64")]
                        Self::$isa => std::arch::is_x86_feature_detected!($feature),
                    )+
                    #[cfg(target_arch = "aarch64")]
                    Self::Neon => std::arch::is_aarch64_feature_detected!("neon"),
                    _ => false,
                }
            }
        }
    };
}

instruction_sets! {
    Sse => "sse",
    Sse2 => "sse2",
    Sse3 => "sse3",
    Ssse3 => "ssse3",
    Sse41 => "sse4.1",
    Sse42 => "sse4.2",
    Avx => "avx",
    Avx2 => "avx2",
    Fma => "fma"
}

// Each operation lists the x86 implementations in dispatch order.
macro_rules! operations {
    ($($op:ident => $name:literal, $unit:literal, $inputs:literal, [$($isa:ident),+];)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Op {
            $($op,)+
        }

        impl Op {
            pub const ALL: [Self; 40] = [$(Self::$op,)+];

            pub const fn name(self) -> &'static str {
                match self { $(Self::$op => $name,)+ }
            }

            /// Byte granularity, including the complete 16-byte groups for shuffle.
            pub const fn unit(self) -> usize {
                match self { $(Self::$op => $unit,)+ }
            }

            /// Input buffers, excluding the destination and an optional shift count.
            pub const fn inputs(self) -> usize {
                match self { $(Self::$op => $inputs,)+ }
            }

            fn best(self) -> Option<Isa> {
                match self {
                    $(Self::$op => [$(Isa::$isa,)+ Isa::Neon].into_iter().find(|isa| isa.is_supported()),)+
                }
            }
        }

        impl Isa {
            pub const fn supports(self, op: Op) -> bool {
                match op {
                    $(Op::$op => matches!(self, Self::Auto | Self::Neon $(| Self::$isa)+),)+
                }
            }
        }
    };
}

operations! {
    AddF32 => "addF32", 4, 2, [Avx, Sse];
    SubF32 => "subF32", 4, 2, [Avx, Sse];
    MulF32 => "mulF32", 4, 2, [Avx, Sse];
    DivF32 => "divF32", 4, 2, [Avx, Sse];
    SqrtF32 => "sqrtF32", 4, 1, [Avx, Sse];
    AbsF32 => "absF32", 4, 1, [Avx, Sse];
    EqualF32 => "equalF32", 4, 2, [Avx, Sse];
    GreaterThanF32 => "greaterThanF32", 4, 2, [Avx, Sse];
    LessThanF32 => "lessThanF32", 4, 2, [Avx, Sse];
    MulAddF32 => "mulAddF32", 4, 3, [Avx, Sse];
    FmaF32 => "fmaF32", 4, 3, [Fma];
    AddF64 => "addF64", 8, 2, [Avx, Sse2];
    SubF64 => "subF64", 8, 2, [Avx, Sse2];
    MulF64 => "mulF64", 8, 2, [Avx, Sse2];
    DivF64 => "divF64", 8, 2, [Avx, Sse2];
    SqrtF64 => "sqrtF64", 8, 1, [Avx, Sse2];
    AbsF64 => "absF64", 8, 1, [Avx, Sse2];
    EqualF64 => "equalF64", 8, 2, [Avx, Sse2];
    GreaterThanF64 => "greaterThanF64", 8, 2, [Avx, Sse2];
    LessThanF64 => "lessThanF64", 8, 2, [Avx, Sse2];
    SelectF64 => "selectF64", 8, 3, [Avx, Sse2];
    MulAddF64 => "mulAddF64", 8, 3, [Avx, Sse2];
    FmaF64 => "fmaF64", 8, 3, [Fma];
    AddI32 => "addI32", 4, 2, [Avx2, Sse2];
    SubI32 => "subI32", 4, 2, [Avx2, Sse2];
    MulI32 => "mulI32", 4, 2, [Avx2, Sse41];
    EqualI32 => "equalI32", 4, 2, [Avx2, Sse2];
    GreaterThanI32 => "greaterThanI32", 4, 2, [Avx2, Sse2];
    LessThanI32 => "lessThanI32", 4, 2, [Avx2, Sse2];
    SelectI32 => "selectI32", 4, 3, [Avx2, Sse2];
    ShiftLeftI32 => "shiftLeftI32", 4, 1, [Avx2, Sse2];
    ShiftRightI32 => "shiftRightI32", 4, 1, [Avx2, Sse2];
    AddSaturateU8 => "addSaturateU8", 1, 2, [Avx2, Sse2];
    SubSaturateU8 => "subSaturateU8", 1, 2, [Avx2, Sse2];
    AndU8 => "andU8", 1, 2, [Avx2, Sse2];
    OrU8 => "orU8", 1, 2, [Avx2, Sse2];
    XorU8 => "xorU8", 1, 2, [Avx2, Sse2];
    AndNotU8 => "andNotU8", 1, 2, [Avx2, Sse2];
    SelectF32 => "selectF32", 4, 3, [Avx2, Sse2];
    ShuffleBytes => "shuffleBytes", 16, 2, [Avx2, Ssse3];
}

impl Op {
    pub const fn is_comparison(self) -> bool {
        use Op::*;
        matches!(
            self,
            EqualF32
                | LessThanF32
                | GreaterThanF32
                | EqualF64
                | LessThanF64
                | GreaterThanF64
                | EqualI32
                | LessThanI32
                | GreaterThanI32
        )
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Args {
    pub dst: *mut u8,
    pub a: *const u8,
    pub b: *const u8,
    pub c: *const u8,
    pub bytes: usize,
    pub shift: u32,
}

// Load every operand of a block before writing anything, including for in-place shuffles.
macro_rules! map {
    ($p:ident, $start:expr, $ty:ty, |$a:ident $(, $b:ident $(, $c:ident)?)?| $body:expr) => {{
        let mut i = $start;
        const STEP: usize = size_of::<$ty>();
        while i + STEP <= $p.bytes {
            let $a = $p.a.add(i).cast::<$ty>().read_unaligned();
            $(
                let $b = $p.b.add(i).cast::<$ty>().read_unaligned();
                $(let $c = $p.c.add(i).cast::<$ty>().read_unaligned();)?
            )?
            $p.dst.add(i).cast::<$ty>().write_unaligned($body);
            i += STEP;
        }
        i
    }};
}

pub mod kernel;
#[cfg(target_arch = "aarch64")]
mod neon;
mod reduction;
mod scalar;
#[cfg(test)]
mod tests;
#[cfg(target_arch = "x86_64")]
mod x86;

pub use reduction::{reduce, Reduce};

/// Applies `op` to an entire range, including the final partial vector.
///
/// # Safety
/// The first `op.inputs()` sources must be readable and `dst` writable for `bytes` bytes.
/// Each source must be disjoint from or identical to `dst`, with no concurrent writers or readers of `dst`.
pub unsafe fn run(isa: Isa, op: Op, args: Args) {
    assert!(args.bytes.is_multiple_of(op.unit()));
    assert!(args.shift < 32);
    let selected = match isa {
        Isa::Auto => op.best(),
        _ => {
            assert!(isa.supports(op) && isa.is_supported());
            Some(isa)
        }
    };
    // SAFETY: dispatch checked the ISA and operand alignment is unrestricted.
    unsafe { run_selected(selected, op, args) }
}

/// The caller has already checked the ISA, operand ranges and granularity.
unsafe fn run_selected(selected: Option<Isa>, op: Op, args: Args) {
    // SAFETY: each backend processes only whole blocks within the caller's ranges.
    unsafe {
        let at = match selected {
            #[cfg(target_arch = "x86_64")]
            Some(level) => x86::run(level, op, args),
            #[cfg(target_arch = "aarch64")]
            Some(Isa::Neon) => neon::run(op, args),
            _ => 0,
        };
        if at < args.bytes {
            scalar::run(op, args, at);
        }
    }
}
