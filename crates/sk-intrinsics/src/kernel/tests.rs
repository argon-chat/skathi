use super::*;

fn step(op: Op, args: [usize; 3]) -> Step {
    Step { op, args }
}

#[test]
fn bundled_graphs_are_checked_before_execution() {
    assert_eq!(Kernel::decode("0").unwrap().inputs(), 1);
    assert_eq!(Kernel::decode("6m00m11a34q5").unwrap().inputs(), 2);
    assert_eq!(Kernel::decode("3f012").unwrap().inputs(), 3);
    for invalid in ["", "3", "0a01q", "3f01", "3!0", "3b/", "3b3", "0b4", "3bé"] {
        assert!(Kernel::decode(invalid).is_none(), "{invalid}");
    }
    assert!(Kernel::decode(&format!("3{}", "b0".repeat(MAX_STEPS + 1))).is_none());
}

#[test]
fn constants_are_checked_even_in_dead_operations_and_interned_by_bits() {
    let graph = Kernel::decode("5m0#80000000a3#00000000s4#80000000").unwrap();
    assert_eq!(&*graph.constants, &[0x80000000, 0]);
    assert_eq!(graph.inputs(), 1);
    for bad in [
        "3m#000000000",
        "3m0#",
        "3m0#3f80000",
        "3m0#3f80000X",
        "0a0#ff800000",
        "3m0#7fc12345",
        "3m0#7f800000",
        "s",
        "3a0s",
        "~3t#ffffffff01",
        "3a0#123456789",
    ] {
        assert!(Kernel::decode(bad).is_none(), "{bad}");
    }
    let mut constants = Constants::default();
    for i in 0..MAX_CONSTANTS {
        assert_eq!(constants.intern(i as u64), Some(SLOTS + i));
    }
    assert_eq!(constants.intern(0), Some(SLOTS));
    assert_eq!(constants.intern(123), None);
    let mut source = String::from("~3");
    for i in 0..MAX_CONSTANTS {
        source.push_str(&format!("a0#{i:08x}"));
    }
    assert!(Kernel::decode(&source).is_some());
    source.push_str("a0#ffffffff");
    assert!(Kernel::decode(&source).is_none());
}

#[test]
fn switching_between_buffers_and_scalars_preserves_rounding_and_in_place_tails() {
    let map = Kernel::decode("4m01a32").unwrap();
    let sum = Kernel::decode("+4m01a32").unwrap();
    let literal = Kernel::decode("4m0#45800800a3#cb801000").unwrap();
    let gain = 4097f32;
    let bias = -16785408f32;
    for n in (0..=35).chain([1025, 4099]) {
        let b: Vec<_> = (0..n).map(|i| (i % 37) as f32 - 7.5).collect();
        let c: Vec<_> = (0..n).map(|i| (i % 23) as f32 - 3.25).collect();
        for shape in 0..4 {
            let scalars = [
                (shape & 1 != 0).then_some(u64::from(gain.to_bits())),
                (shape & 2 != 0).then_some(u64::from(bias.to_bits())),
            ];
            let mut a = vec![gain; n + 2];
            let expected: Vec<_> = (0..n)
                .map(|i| {
                    let y = if shape & 1 == 0 { b[i] } else { gain };
                    let z = if shape & 2 == 0 { c[i] } else { bias };
                    gain * y + z
                })
                .collect();
            let dst = a[1..].as_mut_ptr().cast();
            let args = Args {
                dst,
                a: dst,
                b: if scalars[0].is_some() {
                    std::ptr::null()
                } else {
                    b.as_ptr().cast()
                },
                c: if scalars[1].is_some() {
                    std::ptr::null()
                } else {
                    c.as_ptr().cast()
                },
                bytes: n * 4,
                shift: 0,
            };
            // SAFETY: null inputs have scalar replacements and a aliases dst exactly.
            unsafe {
                let want = crate::reduce(
                    Isa::Auto,
                    crate::Reduce::SumF32,
                    expected.as_ptr().cast(),
                    std::ptr::null(),
                    n * 4,
                );
                assert_eq!(
                    sum.reduce_with([args.a, args.b, args.c], args.bytes, scalars),
                    want
                );
                map.run_with(args, scalars);
                assert_eq!(&a[1..=n], &expected);
                if shape == 3 {
                    a[1..=n].fill(gain);
                    let dst = a[1..].as_mut_ptr().cast();
                    literal.run(Args {
                        dst,
                        a: dst,
                        ..args
                    });
                    assert!(a[1..=n].iter().all(|&v| v == 0.0));
                }
            }
            assert_eq!(a[0], gain);
            assert_eq!(a[n + 1], gain);
        }
    }
}

#[test]
fn scalar_identity_masks_and_dots_use_the_buffer_for_length() {
    let n = 4103;
    let a: Vec<_> = (0..n).map(|i| i as i32 - 3).collect();
    let mut dst = vec![0i32; n];
    let args = Args {
        dst: dst.as_mut_ptr().cast(),
        a: a.as_ptr().cast(),
        b: std::ptr::null(),
        c: std::ptr::null(),
        bytes: n * 4,
        shift: 0,
    };
    let inputs = [args.a, args.b, args.c];
    let scalars = [Some(19), Some(i32::MAX as u64)];
    // SAFETY: a and dst span n elements. Both other operands are scalars.
    unsafe {
        Kernel::decode("~2").unwrap().run_with(args, scalars);
        assert!(dst.iter().all(|&v| v == i32::MAX));
        let total = Kernel::decode("~+2")
            .unwrap()
            .reduce_with(inputs, n * 4, scalars);
        assert_eq!(total, f64::from(i32::MAX.wrapping_mul(n as i32)));
        Kernel::decode("~5g01m02t34#ffffffff")
            .unwrap()
            .run_with(args, scalars);
        for (&x, y) in a.iter().zip(dst) {
            assert_eq!(y, if x > 19 { x.wrapping_mul(i32::MAX) } else { -1 });
        }
        let values = vec![1.0f32; n];
        let x = values.as_ptr().cast();
        for (plan, params) in [
            ("+3m01", [Some(u64::from(2.0f32.to_bits())), None]),
            ("+3m0#40000000", [None; 2]),
        ] {
            let dot = Kernel::decode(plan).unwrap();
            assert_eq!(
                dot.reduce_with([x, args.b, args.c], n * 4, params),
                2. * n as f64
            );
        }
    }
}

#[test]
fn reductions_validate_the_terminal_result_and_count_dot_once() {
    for bad in [
        "+3g01", "~+3e01", "++0", "+3b3", "~*3b0", "-", "+0t012", "~+0q0",
    ] {
        assert!(Kernel::decode(bad).is_none(), "{bad}");
    }
    let mut code = vec![step(Op::AddF32, [0, 1, 0]); MAX_STEPS];
    assert!(Kernel::compile_reduction(Fold::SumF32, code.clone(), SLOTS - 1).is_none());
    code[MAX_STEPS - 1] = step(Op::MulF32, [SLOTS - 2, 1, 0]);
    assert!(Kernel::compile_reduction(Fold::MinF32, code.clone(), SLOTS - 1).is_none());
    assert!(Kernel::compile_reduction(Fold::SumI32, code.clone(), SLOTS - 1).is_none());
    assert!(Kernel::compile_reduction(Fold::SumF32, code, SLOTS - 1).is_some());
}

fn reduced<T>(plan: &str, inputs: [&[T]; 3], n: usize) -> f64 {
    let kernel = Kernel::decode(plan).unwrap();
    assert!(inputs.iter().all(|v| v.len() >= n));
    assert_eq!(size_of::<T>(), kernel.lane().unit());
    // SAFETY: all three inputs have at least n initialized elements of this width.
    unsafe { kernel.reduce(inputs.map(|v| v.as_ptr().cast()), n * size_of::<T>()) }
}

#[test]
fn double_constants_use_all_bits_and_keep_older_slot_numbers_unambiguous() {
    let plan =
        Kernel::decode("$5m0#3ff0000000000001a3#8000000000000000s4#0000000000000000").unwrap();
    assert_eq!(plan.lane(), Lane::F64);
    assert_eq!(
        &*plan.constants,
        &[1f64.to_bits() + 1, (-0f64).to_bits(), 0]
    );
    let old = format!("@{}", "b0".repeat(14));
    assert_eq!(Kernel::decode(&old).unwrap().lane(), Lane::F32);
    for bad in [
        "$",
        "$~0",
        "$3g01",
        "$4l01t330",
        "$0m0#fff0000000000000",
        "$3a0#7ff8000000000001",
        "$3a0#3f800000",
        "$3a0#00000000000000001",
    ] {
        assert!(Kernel::decode(bad).is_none(), "{bad}");
    }
    assert!(Kernel::compile_for(Lane::F64, vec![step(Op::AbsF32, [0; 3])], 3).is_none());
    assert!(Kernel::compile(vec![step(Op::AbsF64, [0; 3])], 3).is_none());
}

#[test]
fn double_precision_fused_loops_handle_unaligned_in_place_buffers() {
    let mut plan = Kernel::decode("$6m00m11a34q5").unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].formula, Formula::Magnitude);
    let adjust = Kernel::decode("$4m0#3ff0000000000001a32").unwrap();
    let n = 4099;
    let y = vec![4f64; n];
    for isa in [None, Some(Isa::Sse2), Some(Isa::Avx), Some(Isa::Neon)] {
        if isa.is_some_and(|level| !level.is_supported()) {
            continue;
        }
        plan.steps[0].isa = isa;
        let mut bytes = vec![0x5a; 8 * n + 2];
        let p = bytes[1..].as_mut_ptr();
        let args = Args {
            dst: p,
            a: p,
            b: y.as_ptr().cast(),
            c: std::ptr::null(),
            bytes: 8 * n,
            shift: 0,
        };
        // SAFETY: p covers n unaligned doubles, y has n doubles, and c is supplied as a scalar.
        unsafe {
            for i in 0..n {
                p.add(i * 8).cast::<f64>().write_unaligned(3.);
            }
            plan.run(args);
            adjust.run_with(args, [None, Some((-5f64).to_bits())]);
            for i in 0..n {
                assert_eq!(
                    p.add(i * 8).cast::<f64>().read_unaligned(),
                    5.0 * (1.0 + f64::EPSILON) - 5.0
                );
            }
        }
        assert_eq!([bytes[0], bytes[n * 8 + 1]], [0x5a; 2]);
    }
}

#[test]
fn doubles_keep_four_accumulators_across_blocks_and_tails() {
    let a: Vec<_> = (0..4099)
        .map(|i| [1e30, 0.125, -1e30, 0.25, 16777217.][i % 5])
        .collect();
    let b: Vec<_> = (0..a.len()).map(|i| (i % 17) as f64 / 7.0).collect();
    let c: Vec<_> = (0..a.len()).map(|i| (i % 13) as f64 - 9.0).collect();
    for n in (0..=35).chain([511, 512, 513, 1024, 4099]) {
        let mut lanes = [0f64; 4];
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for i in 0..n {
            let d = a[i] - b[i];
            lanes[i % 4] += d * c[i];
            lo = lo.min(d);
            hi = hi.max(d);
        }
        let sum = (lanes[0] + lanes[2]) + (lanes[1] + lanes[3]);
        let run = |plan| reduced(plan, [&a, &b, &c], n);
        assert_eq!(run("$+4s01m32").to_bits(), sum.to_bits());
        assert_eq!(run("$-3s01").to_bits(), lo.to_bits());
        assert_eq!(run("$*3s01").to_bits(), hi.to_bits());
    }
}

#[test]
fn float_reductions_keep_eight_lanes_across_blocks_and_tails() {
    use crate::Reduce::*;
    let a: Vec<_> = (0..8195)
        .map(|i| [1e10f32, 0.125, -1e10, 0.25, 4097.0][i % 5])
        .collect();
    let b: Vec<_> = (0..a.len()).map(|i| (i % 33) as f32 / 7.0).collect();
    let c: Vec<_> = (0..a.len()).map(|i| (i % 17) as f32 - 9.0).collect();
    let diff: Vec<_> = a.iter().zip(&b).map(|(x, y)| x - y).collect();
    for (plan, op, src) in [
        ("+3s01", SumF32, &diff),
        ("-3s01", MinF32, &diff),
        ("*3s01", MaxF32, &diff),
        ("+4s01m32", DotF32, &diff),
        ("+3m12", DotF32, &b),
        ("-1", MinF32, &b),
    ] {
        for n in (0..=35).chain([1023, 1024, 1025, 4099, 8195]) {
            // SAFETY: both sources are initialized through element n.
            let expected = unsafe {
                crate::reduce(Isa::Auto, op, src.as_ptr().cast(), c.as_ptr().cast(), n * 4)
            };
            let actual = reduced(plan, [&a, &b, &c], n);
            assert_eq!(actual.to_bits(), expected.to_bits(), "{plan} at {n}");
        }
    }
    let zeros = [0.0f32, -0.0, f32::NAN];
    let ones = [1.0; 3];
    for (plan, zero) in [("-3m01", -0.0f64), ("*3m01", 0.0)] {
        assert_eq!(
            reduced(plan, [&zeros, &ones, &ones], 2).to_bits(),
            zero.to_bits()
        );
        assert!(reduced(plan, [&zeros, &ones, &ones], 3).is_nan());
    }
}

#[test]
fn signed_reductions_wrap_products_and_sums_and_keep_empty_identities() {
    let a: Vec<_> = (0..4099)
        .map(|i| [i32::MAX, 4097, i32::MIN, -9, 0][i % 5])
        .collect();
    let b: Vec<_> = (0..a.len()).map(|i| i as i32 - 23).collect();
    let c = vec![65537i32; a.len()];
    for n in (0..=35).chain([1024, 1025, 4099]) {
        let run = |plan| reduced(plan, [&a, &b, &c], n);
        let diff = a[..n].iter().zip(&b).map(|(&x, &y)| x.wrapping_sub(y));
        let dot = diff
            .clone()
            .map(|d| d.wrapping_mul(c[0]))
            .fold(0, i32::wrapping_add);
        assert_eq!(run("~+4s01m32"), f64::from(dot));
        assert_eq!(
            run("~-3s01"),
            f64::from(diff.clone().min().unwrap_or(i32::MAX))
        );
        assert_eq!(run("~*3s01"), f64::from(diff.max().unwrap_or(i32::MIN)));
        assert_eq!(
            run("~+0"),
            f64::from(a[..n].iter().copied().fold(0, i32::wrapping_add))
        );
    }
}

#[test]
fn mask_positions_and_numeric_domains_are_checked_before_elimination() {
    for bad in [
        "~",
        "~~0",
        "~3q0",
        "~3f012",
        "~3b0",
        "~3d01",
        "~3e01",
        "3g01",
        "3t012",
        "~4l01a32",
        "4g01t330",
        "4g01t303",
        "0e01m31",
        "~0e01t012",
        "~4e01g32",
    ] {
        assert!(Kernel::decode(bad).is_none(), "{bad}");
    }
    assert!(Kernel::compile_for(Lane::I32, vec![step(Op::AddF32, [0, 1, 0])], 0).is_none());
    assert!(Kernel::compile(vec![step(Op::MulI32, [0, 1, 0])], 3).is_none());
    let integer = Kernel::decode("~0").unwrap();
    assert_eq!(integer.lane(), Lane::I32);
    assert_eq!(integer.inputs(), 1);
    let shared = Kernel::decode("~6l01l01t301t452").unwrap();
    assert_eq!(shared.inputs(), 3);
    assert_eq!(shared.steps.len(), 3);
    assert_eq!(Kernel::decode("4e00t301").unwrap().lane(), Lane::F32);
    assert_eq!(Kernel::decode("0l02").unwrap().inputs(), 1);
}

#[test]
fn signed_comparisons_and_wrapping_arithmetic_share_a_live_mask_in_place() {
    let values = [i32::MIN, -77777, -1, 0, 1, 65537, i32::MAX];
    let lane = |i: usize| values[i % values.len()];
    let a: Vec<_> = (0..4099).map(lane).collect();
    let b: Vec<_> = (0..a.len()).map(|i| lane(i / 7)).collect();
    let c: Vec<_> = (0..a.len()).map(|i| lane(i / 49)).collect();
    for predicate in ['e', 'l', 'g'] {
        let plan = Kernel::decode(&format!("~8{predicate}01m02a12t345t354s67")).unwrap();
        let mut output = c.clone();
        let dst = output.as_mut_ptr().cast();
        // SAFETY: three equally sized inputs, overwriting the last one in place.
        unsafe {
            plan.run(Args {
                dst,
                a: a.as_ptr().cast(),
                b: b.as_ptr().cast(),
                c: dst,
                bytes: a.len() * 4,
                shift: 0,
            });
        }
        for i in 0..a.len() {
            let (x, y, z) = (a[i], b[i], c[i]);
            let yes = match predicate {
                'e' => x == y,
                'l' => x < y,
                _ => x > y,
            };
            let product = x.wrapping_mul(z);
            let sum = y.wrapping_add(z);
            let expected = if yes {
                product.wrapping_sub(sum)
            } else {
                sum.wrapping_sub(product)
            };
            assert_eq!(output[i], expected);
        }
    }
}

#[test]
fn ordered_comparisons_select_exact_bits_including_nan_payloads_and_signed_zero() {
    let values = [
        f32::from_bits(0xffc01234),
        -0.,
        0.,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -2.,
        1.,
    ];
    let a: Vec<_> = (0..49).map(|i| values[i % 7]).collect();
    let b: Vec<_> = (0..49).map(|i| values[i / 7]).collect();
    for predicate in ['e', 'l', 'g'] {
        let plan = Kernel::decode(&format!("4{predicate}01t301")).unwrap();
        let mut output = a.clone();
        let dst = output.as_mut_ptr().cast();
        // SAFETY: two equally sized buffers, overwriting the first one in place.
        unsafe {
            plan.run(Args {
                dst,
                a: dst,
                b: b.as_ptr().cast(),
                c: std::ptr::null(),
                bytes: a.len() * 4,
                shift: 0,
            });
        }
        for (i, &got) in output.iter().enumerate() {
            let (x, y) = (a[i], b[i]);
            let yes = match predicate {
                'e' => x == y,
                'l' => x < y,
                _ => x > y,
            };
            assert_eq!(got.to_bits(), if yes { x } else { y }.to_bits());
        }
    }
}

#[test]
fn folds_without_contracting_and_discards_dead_slots() {
    let kernel = Kernel::compile(
        vec![
            step(Op::AbsF32, [2, 0, 0]),
            step(Op::MulF32, [1, 1, 0]),
            step(Op::AddF32, [4, 0, 0]),
        ],
        5,
    )
    .unwrap();
    assert_eq!(kernel.inputs(), 2);
    assert_eq!(kernel.steps.len(), 1);
    assert_eq!(kernel.steps[0].formula, Formula::Single(Op::MulAddF32));
    assert_eq!(kernel.steps[0].args, [1, 1, 0]);
}

#[test]
fn validates_references_including_the_folded_product() {
    assert!(Kernel::compile(vec![], 3).is_none());
    assert!(Kernel::compile(vec![step(Op::AddF32, [0, 3, 0])], 3).is_none());
    assert!(Kernel::compile(
        vec![step(Op::MulF32, [3, 1, 0]), step(Op::AddF32, [3, 1, 0]),],
        4
    )
    .is_none());
    assert!(Kernel::compile(vec![step(Op::XorU8, [0, 1, 0])], 3).is_none());
    assert!(Kernel::compile(vec![step(Op::XorU8, [0, 1, 0])], 0).is_none());
    assert!(Kernel::compile(vec![step(Op::SqrtF32, [usize::MAX, 0, 0])], 1).is_none());
    assert!(Kernel::compile(vec![step(Op::AbsF32, [0, 0, 0]); MAX_STEPS + 1], 0).is_none());
}

#[test]
fn shared_subexpression_over_multiple_blocks_and_a_tail_in_place() {
    let kernel = Kernel::compile(
        vec![
            step(Op::MulF32, [0, 1, 0]),
            step(Op::AbsF32, [3, 0, 0]),
            step(Op::SubF32, [4, 3, 0]),
        ],
        5,
    )
    .unwrap();
    let mut a: Vec<_> = (0..2051).map(|i| i as f32 - 71.).collect();
    let b = [2f32; 2051];
    let dst = a.as_mut_ptr().cast();
    // SAFETY: both buffers cover 2051 floats, with the first input also the output.
    unsafe {
        kernel.run(Args {
            dst,
            a: dst,
            b: b.as_ptr().cast(),
            c: std::ptr::null(),
            bytes: a.len() * 4,
            shift: 0,
        });
    }
    for (i, &v) in a.iter().enumerate() {
        let x = (i as f32 - 71.) * 2.;
        assert_eq!(v, x.abs() - x);
    }
}

fn reference(code: &[Step], inputs: [f32; 3]) -> f32 {
    use Op::*;
    let mut values = [0f32; SLOTS];
    values[..INPUTS].copy_from_slice(&inputs);
    for (i, step) in code.iter().enumerate() {
        let [a, b, c] = step.args.map(|id| values[id]);
        values[INPUTS + i] = match step.op {
            AddF32 => a + b,
            SubF32 => a - b,
            MulF32 => a * b,
            DivF32 => a / b,
            AbsF32 => a.abs(),
            SqrtF32 => a.sqrt(),
            MulAddF32 => a * b + c,
            FmaF32 => a.mul_add(b, c),
            _ => unreachable!(),
        };
    }
    values[INPUTS + code.len() - 1]
}

fn verify(kernel: &Kernel, code: &[Step], len: usize) {
    let inputs: Vec<[f32; 3]> = (0..len)
        .map(|i| match i % 23 {
            0 => [4097., 4097., -16_785_408.],
            1 => [-0., 0., -0.],
            2 => [f32::INFINITY, f32::NEG_INFINITY, 1.],
            3 => [f32::NAN, 1., 0.],
            4 => [0., f32::from_bits(1), f32::MIN_POSITIVE],
            5 => [3., 4., 12.],
            _ => [
                (i as f32 - 60.) / 13.,
                (13. - i as f32) / 17.,
                i as f32 / 37.,
            ],
        })
        .collect();
    let data: [Vec<u8>; 3] = std::array::from_fn(|j| {
        let mut bytes = vec![0x7d];
        bytes.extend(inputs.iter().flat_map(|x| x[j].to_ne_bytes()));
        bytes.push(0x7d);
        bytes
    });
    let expected: Vec<_> = inputs.iter().map(|&x| reference(code, x)).collect();
    for alias in 0..=kernel.inputs() {
        let mut buffer = data[alias % 3].clone();
        let dst = buffer[1..].as_mut_ptr();
        let [a, b, c] = std::array::from_fn(|i| {
            if i >= kernel.inputs() {
                std::ptr::null()
            } else if alias == i {
                dst.cast_const()
            } else {
                data[i][1..].as_ptr()
            }
        });
        // SAFETY: all used buffers contain len floats starting at offset 1. Aliases are exact.
        unsafe {
            kernel.run(Args {
                dst,
                a,
                b,
                c,
                bytes: 4 * len,
                shift: 0,
            });
        }
        assert_eq!(buffer[0], 0x7d);
        assert_eq!(buffer[4 * len + 1], 0x7d);
        for (&bytes, &want) in buffer[1..].as_chunks::<4>().0.iter().zip(&expected) {
            let got = f32::from_ne_bytes(bytes);
            assert!(
                got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                "{got} vs {want}"
            );
        }
    }
}

#[test]
fn single_loop_formulas_match_the_unoptimized_graph() {
    use Formula::*;
    use Op::*;
    let check = |formula, code: &[Step]| {
        let mut kernel = Kernel::compile(code.to_vec(), INPUTS + code.len() - 1).unwrap();
        assert_eq!(kernel.steps.len(), 1);
        assert_eq!(kernel.steps[0].formula, formula);
        for isa in [None, Some(Isa::Sse), Some(Isa::Avx), Some(Isa::Neon)] {
            if isa.is_some_and(|level| !level.is_supported()) {
                continue;
            }
            kernel.steps[0].isa = isa;
            for len in [0, 1, 4, 7, 8, 15, 16, 17, 1031] {
                verify(&kernel, code, len);
            }
        }
    };
    let square_x = step(MulF32, [0, 0, 0]);
    let square_y = step(MulF32, [1, 1, 0]);
    let square_z = step(MulF32, [2, 2, 0]);
    let sum = step(AddF32, [3, 4, 0]);
    let sum3 = step(AddF32, [5, 6, 0]);
    check(SumSquares, &[square_x, square_y, sum]);
    check(
        Magnitude,
        &[square_x, square_y, sum, step(SqrtF32, [5, 0, 0])],
    );
    check(SumSquares3, &[square_x, square_y, sum, square_z, sum3]);
    check(
        Magnitude3,
        &[
            square_x,
            square_y,
            sum,
            square_z,
            sum3,
            step(SqrtF32, [7, 0, 0]),
        ],
    );

    let add = step(AddF32, [0, 1, 0]);
    let sub = step(SubF32, [0, 1, 0]);
    let mul = step(MulF32, [0, 1, 0]);
    check(AbsDiff, &[sub, step(AbsF32, [3, 0, 0])]);
    check(SquareDiff, &[sub, sub, step(MulF32, [3, 4, 0])]);
    check(
        SqrtAbs,
        &[step(AbsF32, [0, 0, 0]), step(SqrtF32, [3, 0, 0])],
    );
    check(SqrtSum, &[add, step(SqrtF32, [3, 0, 0])]);
    check(MulSub, &[mul, step(SubF32, [3, 2, 0])]);
    check(AddProduct, &[mul, step(AddF32, [2, 3, 0])]);
    check(SubProduct, &[mul, step(SubF32, [2, 3, 0])]);
    check(ScaledSum, &[add, step(MulF32, [3, 2, 0])]);
    check(ScaledDiff, &[sub, step(MulF32, [3, 2, 0])]);
}

#[test]
fn shared_values_are_computed_once_and_kept_until_last_use() {
    use Op::*;
    let code = vec![
        step(MulF32, [0, 1, 0]),
        step(AbsF32, [3, 0, 0]),
        step(MulF32, [0, 1, 2]),
        step(AddF32, [5, 2, 0]),
        step(DivF32, [4, 6, 0]),
        step(AbsF32, [7, 0, 0]),
        step(FmaF32, [8, 5, 2]),
    ];
    let kernel = Kernel::compile(code.clone(), 9).unwrap();
    assert_eq!(kernel.steps.len(), 6);
    assert_eq!(kernel.steps[0].formula, Formula::Single(MulF32));
    assert_eq!(kernel.steps[0].dst, kernel.steps[5].args[1]);
    assert_eq!(kernel.steps[1].dst, kernel.steps[3].dst);
    assert_eq!(kernel.steps[3].dst, kernel.steps[4].dst);
    verify(&kernel, &code, 4099);
}

#[test]
fn maximum_graph_with_many_live_slots_and_unaligned_tails() {
    let mut code = vec![step(Op::DivF32, [0, 1, 0])];
    for i in 1..32 {
        code.push(step(Op::DivF32, [INPUTS + i - 1, 2, 0]));
    }
    let mut current = 0;
    for i in 0..32 {
        code.push(step(Op::AddF32, [current, INPUTS + i, 0]));
        current = INPUTS + code.len() - 1;
    }
    let kernel = Kernel::compile(code.clone(), current).unwrap();
    assert_eq!(kernel.steps.len(), MAX_STEPS);
    assert_eq!(kernel.block(0), SCRATCH / 32);
    verify(&kernel, &code, 2019);
}
