use crate::{Args, Isa, Op, Op::*};
use std::arch::x86_64::*;

pub(super) unsafe fn run(isa: Isa, op: Op, p: Args) -> usize {
    // SAFETY: the caller checked the ISA and operand ranges. SSE2 is baseline on x86_64.
    unsafe {
        match isa {
            Isa::Sse | Isa::Sse2 => sse(op, p),
            Isa::Ssse3 => shuffle(p),
            Isa::Sse41 => mul(p),
            Isa::Avx => avx(op, p),
            Isa::Avx2 => avx2(op, p),
            Isa::Fma => fma(op, p),
            _ => unreachable!(),
        }
    }
}

unsafe fn sse(op: Op, p: Args) -> usize {
    // SAFETY: map loads and stores only full 16-byte blocks.
    unsafe {
        let shift = _mm_cvtsi32_si128(p.shift as i32);
        match op {
            AddF32 => map!(p, 0, __m128, |a, b| _mm_add_ps(a, b)),
            SubF32 => map!(p, 0, __m128, |a, b| _mm_sub_ps(a, b)),
            MulF32 => map!(p, 0, __m128, |a, b| _mm_mul_ps(a, b)),
            DivF32 => map!(p, 0, __m128, |a, b| _mm_div_ps(a, b)),
            SqrtF32 => map!(p, 0, __m128, |a| _mm_sqrt_ps(a)),
            AbsF32 => map!(p, 0, __m128, |a| _mm_andnot_ps(_mm_set1_ps(-0.0), a)),
            EqualF32 => map!(p, 0, __m128, |a, b| _mm_cmpeq_ps(a, b)),
            GreaterThanF32 => map!(p, 0, __m128, |a, b| _mm_cmpgt_ps(a, b)),
            LessThanF32 => map!(p, 0, __m128, |a, b| _mm_cmplt_ps(a, b)),
            MulAddF32 => map!(p, 0, __m128, |a, b, c| _mm_add_ps(_mm_mul_ps(a, b), c)),
            AddF64 => map!(p, 0, __m128d, |a, b| _mm_add_pd(a, b)),
            SubF64 => map!(p, 0, __m128d, |a, b| _mm_sub_pd(a, b)),
            MulF64 => map!(p, 0, __m128d, |a, b| _mm_mul_pd(a, b)),
            DivF64 => map!(p, 0, __m128d, |a, b| _mm_div_pd(a, b)),
            SqrtF64 => map!(p, 0, __m128d, |a| _mm_sqrt_pd(a)),
            AbsF64 => map!(p, 0, __m128d, |a| _mm_andnot_pd(_mm_set1_pd(-0.0), a)),
            EqualF64 => map!(p, 0, __m128d, |a, b| _mm_cmpeq_pd(a, b)),
            GreaterThanF64 => map!(p, 0, __m128d, |a, b| _mm_cmpgt_pd(a, b)),
            LessThanF64 => map!(p, 0, __m128d, |a, b| _mm_cmplt_pd(a, b)),
            MulAddF64 => map!(p, 0, __m128d, |a, b, c| _mm_add_pd(_mm_mul_pd(a, b), c)),
            AddI32 => map!(p, 0, __m128i, |a, b| _mm_add_epi32(a, b)),
            SubI32 => map!(p, 0, __m128i, |a, b| _mm_sub_epi32(a, b)),
            EqualI32 => map!(p, 0, __m128i, |a, b| _mm_cmpeq_epi32(a, b)),
            GreaterThanI32 => map!(p, 0, __m128i, |a, b| _mm_cmpgt_epi32(a, b)),
            LessThanI32 => map!(p, 0, __m128i, |a, b| _mm_cmplt_epi32(a, b)),
            ShiftLeftI32 => map!(p, 0, __m128i, |a| _mm_sll_epi32(a, shift)),
            ShiftRightI32 => map!(p, 0, __m128i, |a| _mm_sra_epi32(a, shift)),
            AddSaturateU8 => map!(p, 0, __m128i, |a, b| _mm_adds_epu8(a, b)),
            SubSaturateU8 => map!(p, 0, __m128i, |a, b| _mm_subs_epu8(a, b)),
            AndU8 => map!(p, 0, __m128i, |a, b| _mm_and_si128(a, b)),
            OrU8 => map!(p, 0, __m128i, |a, b| _mm_or_si128(a, b)),
            XorU8 => map!(p, 0, __m128i, |a, b| _mm_xor_si128(a, b)),
            AndNotU8 => map!(p, 0, __m128i, |a, b| _mm_andnot_si128(a, b)),
            SelectF32 | SelectF64 | SelectI32 => map!(p, 0, __m128i, |m, a, b| _mm_or_si128(
                _mm_and_si128(m, a),
                _mm_andnot_si128(m, b)
            )),
            _ => unreachable!(),
        }
    }
}

#[target_feature(enable = "ssse3")]
unsafe fn shuffle(p: Args) -> usize {
    // SAFETY: map loads and stores only full 16-byte blocks.
    unsafe { map!(p, 0, __m128i, |a, b| _mm_shuffle_epi8(a, b)) }
}

#[target_feature(enable = "sse4.1")]
unsafe fn mul(p: Args) -> usize {
    // SAFETY: map loads and stores only full 16-byte blocks.
    unsafe { map!(p, 0, __m128i, |a, b| _mm_mullo_epi32(a, b)) }
}

#[target_feature(enable = "avx")]
unsafe fn avx(op: Op, p: Args) -> usize {
    // SAFETY: map loads and stores only full 32-byte blocks.
    unsafe {
        match op {
            AddF32 => map!(p, 0, __m256, |a, b| _mm256_add_ps(a, b)),
            SubF32 => map!(p, 0, __m256, |a, b| _mm256_sub_ps(a, b)),
            MulF32 => map!(p, 0, __m256, |a, b| _mm256_mul_ps(a, b)),
            DivF32 => map!(p, 0, __m256, |a, b| _mm256_div_ps(a, b)),
            SqrtF32 => map!(p, 0, __m256, |a| _mm256_sqrt_ps(a)),
            AbsF32 => map!(p, 0, __m256, |a| _mm256_andnot_ps(_mm256_set1_ps(-0.0), a)),
            EqualF32 => map!(p, 0, __m256, |a, b| _mm256_cmp_ps::<_CMP_EQ_OQ>(a, b)),
            GreaterThanF32 => map!(p, 0, __m256, |a, b| _mm256_cmp_ps::<_CMP_GT_OQ>(a, b)),
            LessThanF32 => map!(p, 0, __m256, |a, b| _mm256_cmp_ps::<_CMP_LT_OQ>(a, b)),
            MulAddF32 => map!(p, 0, __m256, |a, b, c| _mm256_add_ps(
                _mm256_mul_ps(a, b),
                c
            )),
            AddF64 => map!(p, 0, __m256d, |a, b| _mm256_add_pd(a, b)),
            SubF64 => map!(p, 0, __m256d, |a, b| _mm256_sub_pd(a, b)),
            MulF64 => map!(p, 0, __m256d, |a, b| _mm256_mul_pd(a, b)),
            DivF64 => map!(p, 0, __m256d, |a, b| _mm256_div_pd(a, b)),
            SqrtF64 => map!(p, 0, __m256d, |a| _mm256_sqrt_pd(a)),
            AbsF64 => map!(p, 0, __m256d, |a| _mm256_andnot_pd(_mm256_set1_pd(-0.0), a)),
            EqualF64 => map!(p, 0, __m256d, |a, b| _mm256_cmp_pd::<_CMP_EQ_OQ>(a, b)),
            GreaterThanF64 => map!(p, 0, __m256d, |a, b| _mm256_cmp_pd::<_CMP_GT_OQ>(a, b)),
            LessThanF64 => map!(p, 0, __m256d, |a, b| _mm256_cmp_pd::<_CMP_LT_OQ>(a, b)),
            SelectF64 => map!(p, 0, __m256d, |m, a, b| _mm256_or_pd(
                _mm256_and_pd(m, a),
                _mm256_andnot_pd(m, b)
            )),
            MulAddF64 => map!(p, 0, __m256d, |a, b, c| _mm256_add_pd(
                _mm256_mul_pd(a, b),
                c
            )),
            _ => unreachable!(),
        }
    }
}

#[target_feature(enable = "fma")]
unsafe fn fma(op: Op, p: Args) -> usize {
    // SAFETY: map loads and stores only full 32-byte blocks.
    unsafe {
        match op {
            FmaF32 => map!(p, 0, __m256, |a, b, c| _mm256_fmadd_ps(a, b, c)),
            FmaF64 => map!(p, 0, __m256d, |a, b, c| _mm256_fmadd_pd(a, b, c)),
            _ => unreachable!(),
        }
    }
}

#[target_feature(enable = "avx2")]
unsafe fn avx2(op: Op, p: Args) -> usize {
    // SAFETY: map loads and stores only full 32-byte blocks.
    unsafe {
        let shift = _mm_cvtsi32_si128(p.shift as i32);
        match op {
            AddI32 => map!(p, 0, __m256i, |a, b| _mm256_add_epi32(a, b)),
            SubI32 => map!(p, 0, __m256i, |a, b| _mm256_sub_epi32(a, b)),
            MulI32 => map!(p, 0, __m256i, |a, b| _mm256_mullo_epi32(a, b)),
            EqualI32 => map!(p, 0, __m256i, |a, b| _mm256_cmpeq_epi32(a, b)),
            GreaterThanI32 => map!(p, 0, __m256i, |a, b| _mm256_cmpgt_epi32(a, b)),
            LessThanI32 => map!(p, 0, __m256i, |a, b| _mm256_cmpgt_epi32(b, a)),
            ShiftLeftI32 => map!(p, 0, __m256i, |a| _mm256_sll_epi32(a, shift)),
            ShiftRightI32 => map!(p, 0, __m256i, |a| _mm256_sra_epi32(a, shift)),
            AddSaturateU8 => map!(p, 0, __m256i, |a, b| _mm256_adds_epu8(a, b)),
            SubSaturateU8 => map!(p, 0, __m256i, |a, b| _mm256_subs_epu8(a, b)),
            AndU8 => map!(p, 0, __m256i, |a, b| _mm256_and_si256(a, b)),
            OrU8 => map!(p, 0, __m256i, |a, b| _mm256_or_si256(a, b)),
            XorU8 => map!(p, 0, __m256i, |a, b| _mm256_xor_si256(a, b)),
            AndNotU8 => map!(p, 0, __m256i, |a, b| _mm256_andnot_si256(a, b)),
            SelectF32 | SelectI32 => map!(p, 0, __m256i, |m, a, b| _mm256_or_si256(
                _mm256_and_si256(m, a),
                _mm256_andnot_si256(m, b)
            )),
            ShuffleBytes => map!(p, 0, __m256i, |a, b| _mm256_shuffle_epi8(a, b)),
            _ => unreachable!(),
        }
    }
}
