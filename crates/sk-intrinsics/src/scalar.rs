use crate::{Args, Op};

pub(super) unsafe fn run(op: Op, p: Args, start: usize) {
    use Op::*;
    // SAFETY: each step is a complete element or shuffle block in the caller's ranges.
    unsafe {
        match op {
            AddF32 => map!(p, start, f32, |a, b| a + b),
            SubF32 => map!(p, start, f32, |a, b| a - b),
            MulF32 => map!(p, start, f32, |a, b| a * b),
            DivF32 => map!(p, start, f32, |a, b| a / b),
            SqrtF32 => map!(p, start, f32, |a| a.sqrt()),
            AbsF32 => map!(p, start, f32, |a| a.abs()),
            EqualF32 => map!(p, start, f32, |a, b| mask(a == b)),
            GreaterThanF32 => map!(p, start, f32, |a, b| mask(a > b)),
            LessThanF32 => map!(p, start, f32, |a, b| mask(a < b)),
            MulAddF32 => map!(p, start, f32, |a, b, c| a * b + c),
            FmaF32 => map!(p, start, f32, |a, b, c| a.mul_add(b, c)),
            AddF64 => map!(p, start, f64, |a, b| a + b),
            SubF64 => map!(p, start, f64, |a, b| a - b),
            MulF64 => map!(p, start, f64, |a, b| a * b),
            DivF64 => map!(p, start, f64, |a, b| a / b),
            SqrtF64 => map!(p, start, f64, |a| a.sqrt()),
            AbsF64 => map!(p, start, f64, |a| a.abs()),
            EqualF64 => map!(p, start, f64, |a, b| mask64(a == b)),
            GreaterThanF64 => map!(p, start, f64, |a, b| mask64(a > b)),
            LessThanF64 => map!(p, start, f64, |a, b| mask64(a < b)),
            SelectF64 => map!(p, start, u64, |m, a, b| (m & a) | (!m & b)),
            MulAddF64 => map!(p, start, f64, |a, b, c| a * b + c),
            FmaF64 => map!(p, start, f64, |a, b, c| a.mul_add(b, c)),
            AddI32 => map!(p, start, i32, |a, b| a.wrapping_add(b)),
            SubI32 => map!(p, start, i32, |a, b| a.wrapping_sub(b)),
            MulI32 => map!(p, start, i32, |a, b| a.wrapping_mul(b)),
            EqualI32 => map!(p, start, i32, |a, b| -i32::from(a == b)),
            GreaterThanI32 => map!(p, start, i32, |a, b| -i32::from(a > b)),
            LessThanI32 => map!(p, start, i32, |a, b| -i32::from(a < b)),
            ShiftLeftI32 => map!(p, start, i32, |a| a << p.shift),
            ShiftRightI32 => map!(p, start, i32, |a| a >> p.shift),
            AddSaturateU8 => map!(p, start, u8, |a, b| a.saturating_add(b)),
            SubSaturateU8 => map!(p, start, u8, |a, b| a.saturating_sub(b)),
            AndU8 => map!(p, start, u8, |a, b| a & b),
            OrU8 => map!(p, start, u8, |a, b| a | b),
            XorU8 => map!(p, start, u8, |a, b| a ^ b),
            AndNotU8 => map!(p, start, u8, |a, b| !a & b),
            SelectF32 | SelectI32 => map!(p, start, u32, |m, a, b| (m & a) | (!m & b)),
            ShuffleBytes => map!(p, start, [u8; 16], |a, b| b.map(|control| {
                if control & 0x80 == 0 {
                    a[usize::from(control & 15)]
                } else {
                    0
                }
            })),
        };
    }
}

fn mask(test: bool) -> f32 {
    f32::from_bits(u32::from(test).wrapping_neg())
}

fn mask64(test: bool) -> f64 {
    f64::from_bits(u64::from(test).wrapping_neg())
}
