use super::*;
use crate::kernel::SLOTS;
use std::collections::BTreeSet;

fn op(op: Op, args: [usize; 3]) -> Step {
    Step { op, args }
}

fn words(code: &[Step]) -> Vec<u32> {
    let bytes = emit(code, INPUTS + code.len() - 1).unwrap();
    instructions(&bytes)
}

fn instructions(bytes: &[u8]) -> Vec<u32> {
    let (words, tail) = bytes.as_chunks::<4>();
    assert!(tail.is_empty());
    words.iter().copied().map(u32::from_le_bytes).collect()
}

#[test]
fn scalar_inputs_and_inline_literals_use_the_same_loop() {
    let emit = |gain, bias, literals: &[u64], mask| {
        let code = [op(Op::MulF32, [0, gain, 0]), op(Op::AddF32, [3, bias, 0])];
        instructions(&emit_plan(Lane::F32, &code, 4, None, literals, mask).unwrap())
    };
    let inputs = emit(1, 2, &[], 6);
    let bits = [2.0f32, 0.5].map(|v| u64::from(v.to_bits()));
    let constants = emit(SLOTS, SLOTS + 1, &bits, 0);
    assert_eq!(inputs[6..8], [0x4d40c89e, 0x4d40c8bf]); // ld1r v30, [x4] / v31, [x5]
    assert_eq!(
        constants[4..8],
        [0x52a80008, 0x4e040d1e, 0x52a7e008, 0x4e040d1f]
    );
    assert_eq!(inputs[8..], constants[8..]);
    assert_eq!(inputs[8], 0x3ce7687d); // ldr q29, [x3, x7]
    assert_eq!(inputs[14], 0x54ffff43); // b.lo -6 instructions
}

#[test]
fn both_halves_copy_a_broadcast_addend_before_fmla() {
    let code = [op(Op::FmaF32, [0, SLOTS, 2])];
    let bits = [u64::from(2.0f32.to_bits())];
    let bytes = emit_plan(Lane::F32, &code, 3, Some(Fold::MaxF32), &bits, 4).unwrap();
    let words = instructions(&bytes);
    assert_eq!(words[6..9], [0x4d40c8be, 0x52a80008, 0x4e040d1f]);
    for start in [9, 14] {
        assert_eq!(
            words[start..start + 3],
            [0x3ce7687d, 0x4ebe1fdc, 0x4e3fcfbc]
        );
    }
    assert_eq!(words[20], 0x54fffea3); // b.lo to the first ldr, preserving v30 and v31
}

#[test]
fn literals_keep_all_bits_including_negative_zero() {
    let load = |bits| {
        let code = [op(Op::AddI32, [0, SLOTS, 0])];
        let words = instructions(&emit_plan(Lane::I32, &code, 3, None, &[bits], 0).unwrap());
        let end = words.iter().position(|&w| w == 0x3ce7687e).unwrap();
        words[4..end].to_vec()
    };
    assert_eq!(load(0), [0x4f00041f]);
    assert_eq!(load(0x80000000), [0x52b00008, 0x4e040d1f]);
    assert_eq!(load(0x1234abcd), [0x529579a8, 0x72a24688, 0x4e040d1f]);
}

#[test]
fn double_broadcasts_preserve_each_halfword_and_keep_the_addend_live() {
    let code = [op(Op::FmaF64, [0, SLOTS, 2])];
    let emit = |bits| {
        let bytes = emit_plan(Lane::F64, &code, 3, Some(Fold::MaxF64), &[bits], 4).unwrap();
        instructions(&bytes)
    };
    let words = emit(0x1234_5678_89ab_cdef);
    assert_eq!(
        words[6..12],
        [0x4d40ccbe, 0xd299bde8, 0xf2b13568, 0xf2cacf08, 0xf2e24688, 0x4e080d1f]
    );
    for start in [12, 17] {
        assert_eq!(
            words[start..start + 3],
            [0x3ce7687d, 0x4ebe1fdc, 0x4e7fcfbc]
        );
    }
    assert_eq!(emit((-0.0f64).to_bits())[7..9], [0xd2f00008, 0x4e080d1f]);
    assert_eq!(emit(1)[7..9], [0xd2800028, 0x4e080d1f]);
    assert_eq!(emit(0)[7], 0x4f00041f);
}

#[test]
fn arm64_uses_only_live_sources_and_branches_to_the_first_vector_load() {
    use Op::*;
    let code = [
        op(FmaF32, [0, 1, 2]),
        op(SubF32, [0, 1, 0]),
        op(AbsF32, [4, 0, 0]),
        op(SqrtF32, [5, 0, 0]),
    ];
    #[rustfmt::skip]
    let expected = [
        0xf9400002, 0xf9400403, 0xf9400804, 0xf9401006, 0xaa1f03e7,
        0x3ce7687f, 0x3ce7689e, // ldr q31, [x3, x7] / ldr q30, [x4, x7]
        0x4ebed7ff, 0x4ea0fbff, 0x6ea1fbff, // fsub / fabs / fsqrt
        0x3ca7685f, 0x910040e7, 0xeb0600ff, 0x54ffff03, 0xd65f03c0,
    ];
    assert_eq!(words(&code), expected);
}

#[test]
fn reductions_accumulate_two_halves_before_advancing_to_the_next_group() {
    for (fold, lo, hi) in [
        (Fold::SumF32, 0x4e3fd400, 0x4e3fd421),
        (Fold::MinF32, 0x4ebff400, 0x4ebff421),
        (Fold::MaxF32, 0x4e3ff400, 0x4e3ff421),
        (Fold::SumF64, 0x4e7fd400, 0x4e7fd421),
        (Fold::MinF64, 0x4efff400, 0x4efff421),
        (Fold::MaxF64, 0x4e7ff400, 0x4e7ff421),
        (Fold::SumI32, 0x4ebf8400, 0x4ebf8421),
        (Fold::MinI32, 0x4ebf6c00, 0x4ebf6c21),
        (Fold::MaxI32, 0x4ebf6400, 0x4ebf6421),
    ] {
        let bytes = emit_fold(&[], 0, fold).unwrap();
        let (words, tail) = bytes.as_chunks::<4>();
        assert!(tail.is_empty());
        #[rustfmt::skip]
        let expected = [
            0xf9400002, 0xf9400403, 0xf9401006, 0xaa1f03e7,
            0xad400440, // ldp q0, q1, [x2]
            0x3ce7687f, lo, 0x910040e7,
            0x3ce7687f, hi, 0x910040e7,
            0xeb0600ff, 0x54ffff23, 0xad000440, 0xd65f03c0,
        ];
        assert!(
            words.iter().copied().map(u32::from_le_bytes).eq(expected),
            "{fold:?}"
        );
    }
}

#[test]
fn dot_rounds_both_products_before_the_accumulator_updates() {
    let bytes = emit_fold(&[op(Op::MulF32, [0, 1, 0])], INPUTS, Fold::SumF32).unwrap();
    let (words, _) = bytes.as_chunks::<4>();
    let words: Vec<_> = words.iter().copied().map(u32::from_le_bytes).collect();
    for add in [0x4e3fd400, 0x4e3fd421] {
        assert!(words.windows(2).any(|w| w == [0x6e3edfff, add]));
    }
    let bytes = emit_fold(&[op(Op::MulF64, [0, 1, 0])], INPUTS, Fold::SumF64).unwrap();
    let words = instructions(&bytes);
    for add in [0x4e7fd400, 0x4e7fd421] {
        assert!(words.windows(2).any(|w| w == [0x6e7edfff, add]));
    }
}

#[test]
fn doubles_use_two_lane_arithmetic_and_ordered_comparisons() {
    use Op::*;
    for (operation, expected) in [
        (AddF64, 0x4e7ed7ff),
        (SubF64, 0x4efed7ff),
        (MulF64, 0x6e7edfff),
        (DivF64, 0x6e7effff),
        (SqrtF64, 0x6ee1fbff),
        (AbsF64, 0x4ee0fbff),
        (EqualF64, 0x4e7ee7ff),
        (GreaterThanF64, 0x6efee7ff),
        (LessThanF64, 0x6effe7df),
        (FmaF64, 0x4e7ecffd),
    ] {
        let bytes = emit_plan(Lane::F64, &[op(operation, [0, 1, 2])], 3, None, &[], 0).unwrap();
        assert!(instructions(&bytes).contains(&expected), "{operation:?}");
    }
    let code = [op(LessThanF64, [0, 1, 0]), op(SelectF64, [3, 0, 1])];
    let bytes = emit_plan(Lane::F64, &code, 4, None, &[], 0).unwrap();
    assert!(instructions(&bytes).contains(&0x6e7e1ffd));
}

#[test]
fn wrapping_arithmetic_signed_comparisons_and_ordered_float_predicates() {
    use Op::*;
    for (operation, expected) in [
        (AddI32, 0x4ebe87ff),
        (SubI32, 0x6ebe87ff),
        (MulI32, 0x4ebe9fff),
        (EqualI32, 0x6ebe8fff),
        (GreaterThanI32, 0x4ebe37ff),
        (LessThanI32, 0x4ebf37df),
        (EqualF32, 0x4e3ee7ff),
        (GreaterThanF32, 0x6ebee7ff),
        (LessThanF32, 0x6ebfe7df),
    ] {
        assert!(
            words(&[op(operation, [0, 1, 0])]).contains(&expected),
            "{operation:?}"
        );
    }
}

#[test]
fn select_consumes_each_dying_operand_or_copies_a_live_mask() {
    use Op::*;
    for (compare, select) in [(LessThanI32, SelectI32), (LessThanF32, SelectF32)] {
        let mut code = vec![op(compare, [0, 1, 0]), op(select, [3, 0, 1])];
        assert!(words(&code).contains(&0x6e7e1ffd)); // bsl v29, v31, v30
        code.push(op(select, [3, 4, 2]));
        assert!(words(&code).contains(&0x6efd1fdf)); // bif v31, v30, v29
        code[2] = op(select, [3, 4, 0]);
        assert!(words(&code).contains(&0x6ebd1ffe)); // bit v30, v31, v29
        code[2] = op(select, [3, 1, 0]);
        code.push(op(select, [3, 4, 5]));
        assert!(words(&code)
            .windows(2)
            .any(|w| w == [0x4ebd1fbc, 0x6e7e1ffc]));
    }
}

#[test]
fn fmla_preserves_a_live_addend_and_mul_add_rounds_twice() {
    use Op::*;
    let fma = op(FmaF32, [0, 1, 2]);
    assert!(words(&[fma]).contains(&0x4e3ecffd));
    assert!(words(&[op(FmaF32, [0, 0, 0])]).contains(&0x4e3fcfff));
    let live = words(&[fma, op(AddF32, [3, 2, 0])]);
    assert!(live
        .windows(3)
        .any(|w| w == [0x4ebd1fbc, 0x4e3ecffc, 0x4e3dd79c]));
    let separate = words(&[op(MulAddF32, [0, 1, 2])]);
    assert!(separate.windows(2).any(|w| w == [0x6e3edfff, 0x4e3dd7ff]));
}

#[test]
fn spills_use_the_callers_scratch_and_preserve_nonvolatile_registers() {
    let mut code = vec![op(Op::DivF32, [0, 1, 0])];
    for i in 1..32 {
        code.push(op(Op::DivF32, [INPUTS + i - 1, 2, 0]));
    }
    let mut result = 0;
    for i in (0..32).rev() {
        code.push(op(Op::AddF32, [result, INPUTS + i, 0]));
        result = INPUTS + code.len() - 1;
    }
    let mut saved = BTreeSet::new();
    let mut loaded = BTreeSet::new();
    for word in words(&code) {
        if matches!(word >> 24, 0x3c | 0x3d | 0x4e | 0x6e) {
            assert!(!(8..16).contains(&(word & 31)));
        }
        if word >> 24 == 0x3d {
            assert_eq!(word >> 5 & 31, 1);
            let slot = (word >> 10 & 0xfff) as usize;
            assert!((INPUTS..SLOTS).contains(&slot));
            if word & (1 << 22) == 0 {
                assert!(saved.insert(slot));
            } else {
                assert!(saved.contains(&slot));
                loaded.insert(slot);
            }
        }
    }
    assert!(saved.len() >= 32 - 24);
    assert_eq!(loaded, saved);
}
