use crate::{reduce, run, scalar, Args, Isa, Op, Reduce};
use std::ptr;

fn levels(op: Op) -> impl Iterator<Item = Isa> {
    std::iter::once(Isa::Auto)
        .chain(Isa::ALL)
        .filter(move |isa| isa.supports(op) && isa.is_supported())
}

#[test]
fn feature_and_operation_tables() {
    for isa in Isa::ALL {
        assert!(!isa.is_guaranteed() || isa.is_supported());
    }
    for op in Op::ALL {
        assert!(Isa::Auto.supports(op));
        assert!(Isa::Neon.supports(op));
        assert!(Isa::ALL
            .into_iter()
            .any(|isa| isa != Isa::Neon && isa.supports(op)));
        assert_eq!(levels(op).count() > 1, op.best().is_some());
    }
    assert!(Isa::Avx.supports(Op::AddF32));
    assert!(Isa::Sse2.supports(Op::AddF64));
    assert!(!Isa::Sse.supports(Op::AddF64));
    assert!(Isa::Avx.supports(Op::SelectF64));
    assert!(!Isa::Avx.supports(Op::FmaF64));
    assert!(Isa::Fma.supports(Op::FmaF64));
    assert!(!Isa::Avx.supports(Op::AddI32));
    assert!(!Isa::Sse2.supports(Op::ShuffleBytes));
    assert!(Isa::Ssse3.supports(Op::ShuffleBytes));
}

fn same(got: f64, expected: f64) -> bool {
    got.to_bits() == expected.to_bits() || (got.is_nan() && expected.is_nan())
}

fn equal(op: Op, got: &[u8], expected: &[u8]) -> bool {
    match op {
        Op::AddF32
        | Op::SubF32
        | Op::MulF32
        | Op::DivF32
        | Op::SqrtF32
        | Op::MulAddF32
        | Op::FmaF32 => got
            .as_chunks::<4>()
            .0
            .iter()
            .zip(expected.as_chunks::<4>().0)
            .all(|(&a, &b)| same(f32::from_ne_bytes(a).into(), f32::from_ne_bytes(b).into())),
        Op::AddF64
        | Op::SubF64
        | Op::MulF64
        | Op::DivF64
        | Op::SqrtF64
        | Op::MulAddF64
        | Op::FmaF64 => got
            .as_chunks::<8>()
            .0
            .iter()
            .zip(expected.as_chunks::<8>().0)
            .all(|(&a, &b)| same(f64::from_ne_bytes(a), f64::from_ne_bytes(b))),
        _ => got == expected,
    }
}

#[test]
fn unaligned_blocks_tails_and_in_place_match_scalar() {
    let mut random = 0x564f_47d3u32;
    let data: [Vec<u8>; 3] = std::array::from_fn(|_| {
        (0..1280)
            .map(|_| {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                random as u8
            })
            .collect()
    });
    for op in Op::ALL {
        for n in 0..=73 {
            let bytes = n * op.unit();
            let mut input = [ptr::null(); 3];
            let sources = [&data[0][1..], &data[1][3..], &data[2][7..]];
            for i in 0..op.inputs() {
                input[i] = sources[i].as_ptr();
            }
            let mut expected = vec![0; bytes];
            let args = Args {
                dst: expected.as_mut_ptr(),
                a: input[0],
                b: input[1],
                c: input[2],
                bytes,
                shift: n as u32 % 32,
            };
            // SAFETY: all used sources and the output cover bytes, and are disjoint.
            unsafe { scalar::run(op, args, 0) };
            for isa in levels(op) {
                for alias in 0..=op.inputs() {
                    let mut out = vec![0xcd; bytes + 12];
                    let mut ptrs = input;
                    if alias < op.inputs() {
                        out[5..5 + bytes].copy_from_slice(&sources[alias][..bytes]);
                    }
                    let dst = out[5..].as_mut_ptr();
                    if alias < op.inputs() {
                        ptrs[alias] = dst;
                    }
                    let [a, b, c] = ptrs;
                    // SAFETY: the only overlap is an exact alias of one input.
                    unsafe {
                        run(
                            isa,
                            op,
                            Args {
                                dst,
                                a,
                                b,
                                c,
                                ..args
                            },
                        )
                    };
                    assert_eq!(&out[..5], &[0xcd; 5]);
                    assert_eq!(&out[5 + bytes..], &[0xcd; 7]);
                    assert!(
                        equal(op, &out[5..5 + bytes], &expected),
                        "{isa:?} {op:?} n={n} alias={alias}"
                    );
                }
            }
        }
    }
}

#[test]
fn multiply_add_rounding_is_explicit() {
    check_mul_add(4097.0f32, -16_785_408.0, Op::MulAddF32, Op::FmaF32);
    check_mul_add(
        134_217_729.0f64,
        -18_014_398_777_917_440.0,
        Op::MulAddF64,
        Op::FmaF64,
    );
}

fn check_mul_add<T: From<u8> + Copy + std::fmt::Debug + PartialEq>(
    x: T,
    z: T,
    mul_add: Op,
    fma: Op,
) {
    let x = [x; 17];
    let z = [z; 17];
    assert_eq!(size_of::<T>(), mul_add.unit());
    assert_eq!(size_of::<T>(), fma.unit());
    for (op, expected) in [(mul_add, T::from(0)), (fma, T::from(1))] {
        for isa in levels(op) {
            let mut out = [T::from(0); 17];
            let args = Args {
                dst: out.as_mut_ptr().cast(),
                a: x.as_ptr().cast(),
                b: x.as_ptr().cast(),
                c: z.as_ptr().cast(),
                bytes: size_of_val(&x),
                shift: 0,
            };
            // SAFETY: all arrays have the same size, only the output is written.
            unsafe { run(isa, op, args) };
            assert_eq!(out, [expected; 17], "{isa:?} {op:?}");
        }
    }
}

#[test]
fn ordered_comparisons_use_the_entire_double_lane() {
    let a = [
        f64::NAN,
        0.0,
        -0.0,
        1.0 + f64::EPSILON,
        f64::NEG_INFINITY,
        1.0,
        f64::NAN,
    ];
    let b = [0.0, -0.0, 0.0, 1.0, -1.0, 1.0 + f64::EPSILON, f64::NAN];
    for (op, expected) in [
        (Op::EqualF64, [0, -1, -1, 0, 0, 0, 0]),
        (Op::GreaterThanF64, [0, 0, 0, -1, 0, 0, 0]),
        (Op::LessThanF64, [0, 0, 0, 0, -1, -1, 0]),
    ] {
        for isa in levels(op) {
            let mut out = [42i64; 7];
            let args = Args {
                dst: out.as_mut_ptr().cast(),
                a: a.as_ptr().cast(),
                b: b.as_ptr().cast(),
                c: ptr::null(),
                bytes: size_of_val(&a),
                shift: 0,
            };
            // SAFETY: the inputs and output each have seven 64-bit lanes.
            unsafe { run(isa, op, args) };
            assert_eq!(out, expected, "{isa:?} {op:?}");
        }
    }
}

fn check_reduction(op: Reduce, a: &[f32], b: &[f32], expected: f32) {
    let misalign = |values: &[f32]| {
        let mut bytes = vec![0];
        bytes.extend(values.iter().flat_map(|x| x.to_ne_bytes()));
        bytes
    };
    check_reduction_bytes(op, &misalign(a), &misalign(b), f64::from(expected));
}

fn check_reduction64(op: Reduce, a: &[f64], b: &[f64], expected: f64) {
    let misalign = |values: &[f64]| {
        let mut bytes = vec![0];
        bytes.extend(values.iter().flat_map(|x| x.to_ne_bytes()));
        bytes
    };
    check_reduction_bytes(op, &misalign(a), &misalign(b), expected);
}

fn check_reduction_bytes(op: Reduce, lhs: &[u8], rhs: &[u8], expected: f64) {
    let right = if matches!(op, Reduce::DotF32 | Reduce::DotF64) {
        assert_eq!(lhs.len(), rhs.len());
        rhs[1..].as_ptr()
    } else {
        ptr::null()
    };
    let left = lhs[1..].as_ptr();
    let bytes = lhs.len() - 1;
    let add = if op.unit() == 8 {
        Op::AddF64
    } else {
        Op::AddF32
    };
    for isa in levels(add) {
        // SAFETY: lhs and, for dot, rhs each contain bytes after the padding byte.
        let got = unsafe { reduce(isa, op, left, right, bytes) };
        assert!(same(got, expected), "{isa:?} {op:?}: {got} vs {expected}");
    }
    if op.unit() == 8 {
        use crate::reduction::{accumulate64, horizontal64};
        // SAFETY: the same inputs are valid for the scalar fallback.
        let lanes = unsafe { accumulate64(None, op, left, right, bytes, [op.initial64(); 4]) };
        let got = horizontal64(lanes, |x, y| op.combine64(x, y));
        assert!(same(got, expected), "scalar {op:?}: {got} vs {expected}");
    }
}

#[test]
fn reductions_have_fixed_order_and_round_products() {
    use Reduce::*;
    let mut values = [0.0f32; 97];
    for n in 0..=values.len() {
        let a = &mut values[..n];
        for (i, v) in a.iter_mut().enumerate() {
            *v = [1e30, 2.0, -1e30, 4.0, 7.0, -0.5, 1.25][i % 7];
        }
        let lane = |i| a.iter().skip(i).step_by(8).fold(0.0f32, |v, x| v + x);
        let expected = ((lane(0) + lane(4)) + (lane(2) + lane(6)))
            + ((lane(1) + lane(5)) + (lane(3) + lane(7)));
        check_reduction(SumF32, a, &[], expected);
        check_reduction(
            DotF32,
            a,
            &[-1.0; 97][..n],
            if expected == 0.0 { 0.0 } else { -expected },
        );
        check_reduction(
            MinF32,
            a,
            &[],
            a.iter().copied().fold(f32::INFINITY, f32::min),
        );
        check_reduction(
            MaxF32,
            a,
            &[],
            a.iter().copied().fold(f32::NEG_INFINITY, f32::max),
        );
    }
    let mut x = [0.0; 16];
    let mut y = [0.0; 16];
    x[0] = -16_785_408.0;
    y[0] = 1.0;
    x[8] = 4097.0;
    y[8] = 4097.0;
    check_reduction(DotF32, &x, &y, 0.0);
}

#[test]
fn extrema_propagate_nan_and_preserve_signed_zero() {
    use Reduce::*;
    for i in 0..25 {
        let mut values = [0.0; 25];
        values[i] = -0.0;
        check_reduction(MinF32, &values, &[], -0.0);
        values.fill(-0.0);
        values[i] = 0.0;
        check_reduction(MaxF32, &values, &[], 0.0);
        values[i] = f32::NAN;
        check_reduction(MinF32, &values, &[], f32::NAN);
        check_reduction(MaxF32, &values, &[], f32::NAN);
    }
}

#[test]
fn double_reductions_keep_four_lanes_and_round_products() {
    use Reduce::*;
    let values: [f64; 97] =
        std::array::from_fn(|i| [1e200, 1.0 + f64::EPSILON, -1e200, 4.0, 9.0, -0.5, 1.25][i % 7]);
    for n in 0..=values.len() {
        let a = &values[..n];
        let lane = |i| a.iter().skip(i).step_by(4).fold(0.0f64, |v, x| v + x);
        let expected = (lane(0) + lane(2)) + (lane(1) + lane(3));
        check_reduction64(SumF64, a, &[], expected);
        check_reduction64(
            DotF64,
            a,
            &[-1.0; 97][..n],
            if expected == 0.0 { 0.0 } else { -expected },
        );
        check_reduction64(
            MinF64,
            a,
            &[],
            a.iter().copied().fold(f64::INFINITY, f64::min),
        );
        check_reduction64(
            MaxF64,
            a,
            &[],
            a.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
    }
    let mut x = [0.0; 8];
    let mut y = [0.0; 8];
    x[0] = -18_014_398_777_917_440.0;
    y[0] = 1.0;
    x[4] = 134_217_729.0;
    y[4] = 134_217_729.0;
    check_reduction64(DotF64, &x, &y, 0.0);
}

#[test]
fn double_extrema_propagate_nan_and_preserve_signed_zero() {
    use Reduce::*;
    for i in 0..13 {
        let mut values = [0.0; 13];
        values[i] = -0.0;
        check_reduction64(MinF64, &values, &[], -0.0);
        values.fill(-0.0);
        values[i] = 0.0;
        check_reduction64(MaxF64, &values, &[], 0.0);
        values[i] = f64::NAN;
        check_reduction64(MinF64, &values, &[], f64::NAN);
        check_reduction64(MaxF64, &values, &[], f64::NAN);
    }
}
