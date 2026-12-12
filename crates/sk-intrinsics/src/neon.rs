use crate::{Args, Op, Op::*};
use std::arch::aarch64::*;

#[target_feature(enable = "neon")]
pub(super) unsafe fn run(op: Op, p: Args) -> usize {
    // SAFETY: map loads and stores only full 16-byte blocks.
    unsafe {
        match op {
            AddF32 => map!(p, 0, float32x4_t, |a, b| vaddq_f32(a, b)),
            SubF32 => map!(p, 0, float32x4_t, |a, b| vsubq_f32(a, b)),
            MulF32 => map!(p, 0, float32x4_t, |a, b| vmulq_f32(a, b)),
            DivF32 => map!(p, 0, float32x4_t, |a, b| vdivq_f32(a, b)),
            SqrtF32 => map!(p, 0, float32x4_t, |a| vsqrtq_f32(a)),
            AbsF32 => map!(p, 0, float32x4_t, |a| vabsq_f32(a)),
            EqualF32 => map!(p, 0, float32x4_t, |a, b| vreinterpretq_f32_u32(vceqq_f32(
                a, b
            ))),
            GreaterThanF32 => map!(p, 0, float32x4_t, |a, b| vreinterpretq_f32_u32(vcgtq_f32(
                a, b
            ))),
            LessThanF32 => map!(p, 0, float32x4_t, |a, b| vreinterpretq_f32_u32(vcltq_f32(
                a, b
            ))),
            MulAddF32 => map!(p, 0, float32x4_t, |a, b, c| vaddq_f32(vmulq_f32(a, b), c)),
            FmaF32 => map!(p, 0, float32x4_t, |a, b, c| vfmaq_f32(c, a, b)),
            AddF64 => map!(p, 0, float64x2_t, |a, b| vaddq_f64(a, b)),
            SubF64 => map!(p, 0, float64x2_t, |a, b| vsubq_f64(a, b)),
            MulF64 => map!(p, 0, float64x2_t, |a, b| vmulq_f64(a, b)),
            DivF64 => map!(p, 0, float64x2_t, |a, b| vdivq_f64(a, b)),
            SqrtF64 => map!(p, 0, float64x2_t, |a| vsqrtq_f64(a)),
            AbsF64 => map!(p, 0, float64x2_t, |a| vabsq_f64(a)),
            EqualF64 => map!(p, 0, float64x2_t, |a, b| vreinterpretq_f64_u64(vceqq_f64(
                a, b
            ))),
            GreaterThanF64 => map!(p, 0, float64x2_t, |a, b| vreinterpretq_f64_u64(vcgtq_f64(
                a, b
            ))),
            LessThanF64 => map!(p, 0, float64x2_t, |a, b| vreinterpretq_f64_u64(vcltq_f64(
                a, b
            ))),
            MulAddF64 => map!(p, 0, float64x2_t, |a, b, c| vaddq_f64(vmulq_f64(a, b), c)),
            FmaF64 => map!(p, 0, float64x2_t, |a, b, c| vfmaq_f64(c, a, b)),
            AddI32 => map!(p, 0, int32x4_t, |a, b| vaddq_s32(a, b)),
            SubI32 => map!(p, 0, int32x4_t, |a, b| vsubq_s32(a, b)),
            MulI32 => map!(p, 0, int32x4_t, |a, b| vmulq_s32(a, b)),
            EqualI32 => map!(p, 0, uint32x4_t, |a, b| vceqq_u32(a, b)),
            GreaterThanI32 => map!(p, 0, int32x4_t, |a, b| vreinterpretq_s32_u32(vcgtq_s32(
                a, b
            ))),
            LessThanI32 => map!(p, 0, int32x4_t, |a, b| vreinterpretq_s32_u32(vcltq_s32(
                a, b
            ))),
            ShiftLeftI32 => map!(p, 0, int32x4_t, |a| vshlq_s32(
                a,
                vdupq_n_s32(p.shift as i32)
            )),
            ShiftRightI32 => map!(p, 0, int32x4_t, |a| vshlq_s32(
                a,
                vdupq_n_s32(-(p.shift as i32))
            )),
            AddSaturateU8 => map!(p, 0, uint8x16_t, |a, b| vqaddq_u8(a, b)),
            SubSaturateU8 => map!(p, 0, uint8x16_t, |a, b| vqsubq_u8(a, b)),
            AndU8 => map!(p, 0, uint8x16_t, |a, b| vandq_u8(a, b)),
            OrU8 => map!(p, 0, uint8x16_t, |a, b| vorrq_u8(a, b)),
            XorU8 => map!(p, 0, uint8x16_t, |a, b| veorq_u8(a, b)),
            AndNotU8 => map!(p, 0, uint8x16_t, |a, b| vbicq_u8(b, a)),
            SelectF32 | SelectF64 | SelectI32 => {
                map!(p, 0, uint8x16_t, |m, a, b| vbslq_u8(m, a, b))
            }
            // TBL zeros out-of-range indices. Preserve the PSHUFB high bit and low nibble.
            ShuffleBytes => map!(p, 0, uint8x16_t, |a, b| vqtbl1q_u8(
                a,
                vandq_u8(b, vdupq_n_u8(0x8f))
            )),
        }
    }
}
