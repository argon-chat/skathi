use super::*;
use crate::kernel::SLOTS;
use std::collections::BTreeSet;

fn op(op: Op, args: [usize; 3]) -> Step {
    Step { op, args }
}

#[test]
fn scalar_slots_require_a_valid_literal_or_a_secondary_input() {
    let constant = [op(Op::AddI32, [0, SLOTS, 0])];
    assert!(emit_plan(Lane::I32, &constant, 3, None, &[], 0).is_none());
    assert!(emit_plan(Lane::I32, &constant, 3, None, &[0; 17], 0).is_none());
    assert!(emit_plan(Lane::I32, &constant, SLOTS, None, &[0], 0).is_none());
    for mask in [1, 7, 8, 255] {
        assert!(emit_plan(Lane::I32, &[], 0, None, &[], mask).is_none());
    }
}

#[test]
fn parameters_and_literals_are_broadcast_once_before_the_same_loop() {
    let split = |bytes: &[u8]| {
        let at = bytes.windows(2).position(|w| w == [0x0f, 0x82]).unwrap() + 2;
        let back = i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        (at + 4).checked_add_signed(back as isize).unwrap()
    };
    for (lane, mul, add, bits, broadcast) in [
        (
            Lane::F32,
            Op::MulF32,
            Op::AddF32,
            [2.0f32, 0.5].map(|v| u64::from(v.to_bits())),
            0x18,
        ),
        (
            Lane::F64,
            Op::MulF64,
            Op::AddF64,
            [1.0 + f64::EPSILON, -0.0].map(f64::to_bits),
            0x19,
        ),
    ] {
        let emit = |gain, bias, literals: &[u64], mask| {
            let code = [op(mul, [0, gain, 0]), op(add, [3, bias, 0])];
            emit_plan(lane, &code, 4, None, literals, mask).unwrap()
        };
        let inputs = emit(1, 2, &[], 6);
        let constants = emit(SLOTS, SLOTS + 1, &bits, 0);
        let start = split(&inputs);
        assert!(inputs[..start]
            .ends_with(&[0xc4, 0xc2, 0x7d, broadcast, 0x21, 0xc4, 0xc2, 0x7d, broadcast, 0x2a]));
        let body = &inputs[start..];
        let start = split(&constants);
        assert_eq!(body, &constants[start..start + body.len()]);
        for (at, bits) in [start - 18, start - 9].into_iter().zip(bits) {
            assert_eq!(constants[at..at + 4], [0xc4, 0xe2, 0x7d, broadcast]);
            let displacement = u32::from_le_bytes(constants[at + 5..at + 9].try_into().unwrap());
            let literal = at + 9 + displacement as usize;
            assert!(literal >= start + body.len());
            assert_eq!(
                constants[literal..literal + lane.unit()],
                bits.to_le_bytes()[..lane.unit()]
            );
        }
    }
}

#[test]
fn extrema_leave_the_broadcast_and_abs_mask_live_under_pressure() {
    let code = [
        op(Op::AbsF32, [0, 0, 0]),
        op(Op::AddF32, [3, SLOTS, 0]),
        op(Op::MulF32, [4, SLOTS + 1, 0]),
        op(Op::AddF32, [5, 1, 0]),
    ];
    let bits = [2.0f32, 0.5].map(|v| u64::from(v.to_bits()));
    let bytes = emit_plan(Lane::F32, &code, 6, Some(Fold::MaxF32), &bits, 2).unwrap();
    assert!(bytes
        .windows(5)
        .any(|w| w == [0xc4, 0xc2, 0x7d, 0x18, 0x19])); // ymm3 = b
    assert_eq!(
        bytes
            .windows(5)
            .filter(|w| *w == [0xc4, 0xe2, 0x7d, 0x18, 0x0d])
            .count(),
        2
    );
    #[rustfmt::skip]
    let extrema = [
        0xc5,0xdc,0xc2,0xca,0x03, // unordered mask in ymm1
        0xc5,0xdc,0x5f,0xc2,0xc5,0xec,0x5f,0xe4, // two orders in ymm0 and ymm4
        0xc5,0xfc,0x54,0xe4,0xc5,0xdc,0x56,0xe1,
    ];
    assert!(bytes.windows(extrema.len()).any(|w| w == extrema));
}

#[test]
fn dead_sources_are_absent_and_the_branch_returns_to_the_first_load() {
    use Op::*;
    let code = [
        op(FmaF32, [0, 1, 2]),
        op(SubF32, [0, 1, 0]),
        op(AbsF32, [4, 0, 0]),
        op(SqrtF32, [5, 0, 0]),
    ];
    let bytes = emit(&code, 6).unwrap();
    #[rustfmt::skip]
    let expected = [
        0x4c, 0x8b, 0x41, 8, 0x4c, 0x8b, 0x49, 16, // r8 = a, r9 = b
        0x4c, 0x8b, 0x19, 0x48, 0x8b, 0x49, 32, 0x31, 0xc0,
        0xc5, 0xd5, 0x76, 0xed, 0xc5, 0xd5, 0x72, 0xd5, 1,
        0xc4, 0xc1, 0x7c, 0x10, 0x24, 0, // vmovups ymm4, [r8+rax]
        0xc4, 0xc1, 0x7c, 0x10, 0x1c, 1, // vmovups ymm3, [r9+rax]
        0xc5, 0xdc, 0x5c, 0xe3, // vsubps ymm4, ymm4, ymm3
        0xc5, 0xdc, 0x54, 0xe5, // vandps ymm4, ymm4, ymm5
        0xc5, 0xfc, 0x51, 0xe4, // vsqrtps ymm4, ymm4
        0xc4, 0xc1, 0x7c, 0x11, 0x24, 3, // vmovups [r11+rax], ymm4
        0x48, 0x83, 0xc0, 32, 0x48, 0x39, 0xc8,
        0x0f, 0x82, 0xd5, 0xff, 0xff, 0xff, // jb -43
        0xc5, 0xf8, 0x77, 0xc3,
    ];
    assert_eq!(bytes, expected);
}

#[test]
fn reductions_update_a_seeded_vector_and_store_only_after_the_loop() {
    #[rustfmt::skip]
    let cases: &[(Fold, &[u8])] = &[
        (Fold::SumF32, &[0xc5, 0xdc, 0x58, 0xe5]),
        (Fold::MinF32, &[
            0xc5, 0xdc, 0x5d, 0xd5, 0xc5, 0xd4, 0x5d, 0xe4, // vminps both ways
            0xc5, 0xec, 0x56, 0xe4, // vorps
        ]),
        (Fold::MaxF32, &[
            0xc5, 0xdc, 0xc2, 0xdd, 0x03, // vcmpunordps
            0xc5, 0xdc, 0x5f, 0xd5, 0xc5, 0xd4, 0x5f, 0xe4, // vmaxps both ways
            0xc5, 0xec, 0x54, 0xe4, 0xc5, 0xdc, 0x56, 0xe3, // vandps / vorps
        ]),
        (Fold::SumF64, &[0xc5, 0xdd, 0x58, 0xe5]),
        (Fold::MinF64, &[
            0xc5, 0xdd, 0x5d, 0xd5, 0xc5, 0xd5, 0x5d, 0xe4,
            0xc5, 0xed, 0x56, 0xe4,
        ]),
        (Fold::MaxF64, &[
            0xc5, 0xdd, 0xc2, 0xdd, 0x03,
            0xc5, 0xdd, 0x5f, 0xd5, 0xc5, 0xd5, 0x5f, 0xe4,
            0xc5, 0xed, 0x54, 0xe4, 0xc5, 0xdd, 0x56, 0xe3,
        ]),
        (Fold::SumI32, &[0xc5, 0xdd, 0xfe, 0xe5]),
        (Fold::MinI32, &[0xc4, 0xe2, 0x5d, 0x39, 0xe5]),
        (Fold::MaxI32, &[0xc4, 0xe2, 0x5d, 0x3d, 0xe5]),
    ];
    for &(fold, update) in cases {
        let bytes = emit_fold(&[], 0, fold).unwrap();
        let body = bytes
            .strip_suffix(&[0xc4, 0xc1, 0x7c, 0x11, 0x23, 0xc5, 0xf8, 0x77, 0xc3])
            .unwrap();
        let (body, back) = body.split_at(body.len() - 4);
        let start = (body.len() + 4)
            .checked_add_signed(i32::from_le_bytes(back.try_into().unwrap()) as isize)
            .unwrap();
        assert!(body[..start].ends_with(&[0xc4, 0xc1, 0x7c, 0x10, 0x23]));
        let operands = body[start..]
            .strip_prefix(&[0xc4, 0xc1, 0x7c, 0x10, 0x2c, 0])
            .unwrap();
        assert_eq!(
            operands.strip_prefix(update).unwrap(),
            [0x48, 0x83, 0xc0, 32, 0x48, 0x39, 0xc8, 0x0f, 0x82]
        );
    }
}

#[test]
fn dot_rounds_the_product_before_adding_to_the_accumulator() {
    let bytes = emit_fold(&[op(Op::MulF32, [0, 1, 0])], INPUTS, Fold::SumF32).unwrap();
    assert!(bytes
        .windows(8)
        .any(|w| w == [0xc5, 0xd4, 0x59, 0xeb, 0xc5, 0xdc, 0x58, 0xe5]));
    let bytes = emit_fold(&[op(Op::MulF64, [0, 1, 0])], INPUTS, Fold::SumF64).unwrap();
    assert!(bytes
        .windows(8)
        .any(|w| w == [0xc5, 0xd5, 0x59, 0xeb, 0xc5, 0xdd, 0x58, 0xe5]));
}

#[test]
fn doubles_use_qword_sign_masks_ordered_comparisons_and_pd_arithmetic() {
    use Op::*;
    let cases: &[(Op, &[u8])] = &[
        (AbsF64, &[0xc5, 0xd5, 0x73, 0xd5, 1]),
        (AddF64, &[0xc5, 0xd5, 0x58, 0xec]),
        (SubF64, &[0xc5, 0xd5, 0x5c, 0xec]),
        (DivF64, &[0xc5, 0xd5, 0x5e, 0xec]),
        (SqrtF64, &[0xc5, 0xfd, 0x51, 0xed]),
        (EqualF64, &[0xc5, 0xd5, 0xc2, 0xec, 0x00]),
        (GreaterThanF64, &[0xc5, 0xd5, 0xc2, 0xec, 0x1e]),
        (LessThanF64, &[0xc5, 0xd5, 0xc2, 0xec, 0x11]),
        (FmaF64, &[0xc4, 0xe2, 0xe5, 0x98, 0xec]),
        (MulAddF64, &[0xc5, 0xd5, 0x59, 0xec, 0xc5, 0xd5, 0x58, 0xeb]),
    ];
    for &(operation, expected) in cases {
        let bytes = emit_plan(Lane::F64, &[op(operation, [0, 1, 2])], 3, None, &[], 0).unwrap();
        assert!(
            bytes.windows(expected.len()).any(|w| w == expected),
            "{operation:?}"
        );
    }
    let code = [op(LessThanF64, [0, 1, 0]), op(SelectF64, [3, 0, 1])];
    let bytes = emit_plan(Lane::F64, &code, 4, None, &[], 0).unwrap();
    assert!(bytes
        .windows(6)
        .any(|w| w == [0xc4, 0xe3, 0x5d, 0x4b, 0xdd, 0x30]));
}

#[test]
fn wrapping_arithmetic_signed_comparisons_and_ordered_float_predicates() {
    use Op::*;
    let cases: &[(Lane, Op, &[u8])] = &[
        (Lane::I32, AddI32, &[0xc5, 0xd5, 0xfe, 0xec]),
        (Lane::I32, SubI32, &[0xc5, 0xd5, 0xfa, 0xec]),
        (Lane::I32, MulI32, &[0xc4, 0xe2, 0x55, 0x40, 0xec]),
        (Lane::I32, EqualI32, &[0xc5, 0xd5, 0x76, 0xec]),
        (Lane::I32, GreaterThanI32, &[0xc5, 0xd5, 0x66, 0xec]),
        (Lane::I32, LessThanI32, &[0xc5, 0xdd, 0x66, 0xed]),
        (Lane::F32, EqualF32, &[0xc5, 0xd4, 0xc2, 0xec, 0x00]),
        (Lane::F32, GreaterThanF32, &[0xc5, 0xd4, 0xc2, 0xec, 0x1e]),
        (Lane::F32, LessThanF32, &[0xc5, 0xd4, 0xc2, 0xec, 0x11]),
    ];
    for &(lane, operation, expected) in cases {
        let bytes = emit_plan(lane, &[op(operation, [0, 1, 0])], INPUTS, None, &[], 0).unwrap();
        assert!(
            bytes.windows(expected.len()).any(|w| w == expected),
            "{operation:?}"
        );
    }
}

#[test]
fn blend_selects_true_lanes_with_the_high_bit_of_each_comparison() {
    use Op::*;
    for (lane, compare, select) in [
        (Lane::I32, LessThanI32, SelectI32),
        (Lane::F32, LessThanF32, SelectF32),
    ] {
        let mut code = vec![op(compare, [0, 1, 0]), op(select, [3, 0, 1])];
        let blend = |code: &[Step], rm| {
            let bytes = emit_plan(lane, code, INPUTS + code.len() - 1, None, &[], 0).unwrap();
            assert!(bytes
                .windows(6)
                .any(|w| w == [0xc4, 0xe3, 0x5d, 0x4a, rm, 0x30]));
        };
        blend(&code, 0xdd);
        code.push(op(select, [3, 4, 2]));
        blend(&code, 0xed);
        code[2] = op(select, [3, 4, 0]);
        blend(&code, 0xe5);
        code[2] = op(select, [3, 1, 0]);
        code.push(op(select, [3, 4, 5]));
        blend(&code, 0xd5);
    }
}

#[test]
fn fma_reuses_each_dying_operand_and_mul_add_stays_separate() {
    let check = |first, live: usize, expected: &[u8]| {
        let mut code = vec![op(first, [0, 1, 2])];
        for i in 0..live {
            code.push(op(Op::AddF32, [INPUTS + i, i, 0]));
        }
        let bytes = emit(&code, INPUTS + live).unwrap();
        assert!(bytes.windows(expected.len()).any(|part| part == expected));
    };
    check(Op::FmaF32, 0, &[0xc4, 0xe2, 0x65, 0x98, 0xec]);
    check(Op::FmaF32, 1, &[0xc4, 0xe2, 0x55, 0xa8, 0xe3]);
    check(Op::FmaF32, 2, &[0xc4, 0xe2, 0x55, 0xb8, 0xdc]);
    check(
        Op::FmaF32,
        3,
        &[0xc5, 0xfc, 0x28, 0xd5, 0xc4, 0xe2, 0x65, 0x98, 0xd4],
    );
    check(
        Op::MulAddF32,
        0,
        &[0xc5, 0xd4, 0x59, 0xec, 0xc5, 0xd4, 0x58, 0xeb],
    );
}

#[test]
fn maximum_graph_spills_each_live_value_once_before_reloading_it() {
    let mut code = vec![op(Op::DivF32, [0, 1, 0])];
    for i in 1..32 {
        code.push(op(Op::DivF32, [INPUTS + i - 1, 2, 0]));
    }
    let mut result = 0;
    for i in 0..32 {
        code.push(op(Op::AddF32, [result, INPUTS + i, 0]));
        result = INPUTS + code.len() - 1;
    }
    let bytes = emit(&code, result).unwrap();
    let mut saved = BTreeSet::new();
    let mut loaded = BTreeSet::new();
    for window in bytes.windows(8) {
        if let [0xc5, 0xfc, op @ (0x10 | 0x11), rm, a, b, c, d] = *window {
            assert_eq!(rm & 0xc7, 0x82);
            let offset = u32::from_le_bytes([a, b, c, d]) as usize;
            assert_eq!(offset % 32, 0);
            assert!(offset < SLOTS * 32);
            if op == 0x11 {
                assert!(saved.insert(offset));
            } else {
                assert!(saved.contains(&offset));
                loaded.insert(offset);
            }
        }
    }
    assert!(saved.len() >= 32 - 6);
    assert_eq!(saved, loaded);
}
