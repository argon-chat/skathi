//! `cargo bench -p sk-intrinsics --bench magnitude`

use std::hint::black_box;
use std::time::Instant;

use sk_intrinsics::kernel::{Kernel, Step};
use sk_intrinsics::{Args, Op};

fn magnitude() -> Kernel {
    let step = |op, a, b| Step {
        op,
        args: [a, b, 0],
    };
    Kernel::compile(
        vec![
            step(Op::MulF32, 0, 0),
            step(Op::MulF32, 1, 1),
            step(Op::AddF32, 3, 4),
            step(Op::SqrtF32, 5, 0),
        ],
        6,
    )
    .unwrap()
}

fn portable(dst: &mut [f32], x: &[f32], y: &[f32]) {
    for i in 0..dst.len() {
        dst[i] = (x[i] * x[i] + y[i] * y[i]).sqrt();
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn avx(dst: &mut [f32], x: &[f32], y: &[f32]) {
    use std::arch::x86_64::*;
    let mut i = 0;
    while i + 8 <= dst.len() {
        // SAFETY: the three buffers have equal length and eight elements remain.
        unsafe {
            let a = _mm256_loadu_ps(x.as_ptr().add(i));
            let b = _mm256_loadu_ps(y.as_ptr().add(i));
            let sum = _mm256_add_ps(_mm256_mul_ps(a, a), _mm256_mul_ps(b, b));
            _mm256_storeu_ps(dst.as_mut_ptr().add(i), _mm256_sqrt_ps(sum));
        }
        i += 8;
    }
    portable(&mut dst[i..], &x[i..], &y[i..]);
}

fn measure(size: usize, kernel: &Kernel) {
    let x: Vec<_> = (0..size).map(|i| ((i % 53) as f64 / 17.) as f32).collect();
    let y: Vec<_> = (0..size)
        .map(|i| (1. - (i % 61) as f64 / 43.) as f32)
        .collect();
    let mut expected = vec![0.; size];
    portable(&mut expected, &x, &y);
    let mut dst = vec![0.; size];
    let calls = (1usize << 21).div_ceil(size).clamp(4, 16384);
    type Run<'a> = dyn Fn(&mut [f32], &[f32], &[f32]) + 'a;
    let mut bench = |name: &str, run: &Run<'_>| {
        dst.fill(f32::NAN);
        run(&mut dst, &x, &y);
        assert_eq!(dst, expected, "{name} differs from the reference");
        let mut samples = [0.; 9];
        for sample in &mut samples {
            let start = Instant::now();
            for _ in 0..calls {
                run(black_box(&mut dst), black_box(&x), black_box(&y));
                black_box(&dst);
            }
            *sample = start.elapsed().as_secs_f64() * 1e9 / calls as f64;
        }
        samples.sort_by(f64::total_cmp);
        println!("{size:>8} {name:>12} {:>12.1} ns/call", samples[4]);
    };
    bench("Rust", &portable);
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx") {
        // SAFETY: AVX is available and the benchmark supplies equal-length slices.
        bench("AVX", &|dst, x, y| unsafe { avx(dst, x, y) });
    }
    bench("kernelF32", &|dst, x, y| {
        // SAFETY: the two live sources are disjoint from the equally long output.
        unsafe {
            kernel.run(Args {
                dst: dst.as_mut_ptr().cast(),
                a: x.as_ptr().cast(),
                b: y.as_ptr().cast(),
                c: std::ptr::null(),
                bytes: size_of_val(dst),
                shift: 0,
            });
        }
    });
}

fn main() {
    let kernel = magnitude();
    for size in [8, 1024, 1_048_579] {
        measure(size, &kernel);
    }
}
