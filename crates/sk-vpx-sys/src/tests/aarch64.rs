//! The aarch64 configuration: libvpx's NEON convolutions against its C. The rtcd headers name the
//! NEON functions directly (no dispatch), so the decoder runs them, and
//! `the_compound_clip_is_bit_exact` checks the whole decoder against the pure-C hash.

use super::*;

type Convolve = unsafe extern "C" fn(
    *const u8,
    isize,
    *mut u8,
    isize,
    *const [i16; 8],
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
);

// libvpx's symbols are `vnvpx_`-prefixed (VENDOR.md, "Symbol prefix").
unsafe extern "C" {
    #[link_name = "vnvpx_vp9_filter_kernels"]
    static vp9_filter_kernels: [*const [i16; 8]; 5];
}

macro_rules! convolves {
    ($($name:ident),* $(,)?) => {
        unsafe extern "C" {
            $(
                #[link_name = concat!("vnvpx_", stringify!($name))]
                fn $name(s: *const u8, ss: isize, d: *mut u8, ds: isize, f: *const [i16; 8], x0: c_int, xs: c_int, y0: c_int, ys: c_int, w: c_int, h: c_int);
            )*
        }
    };
}
convolves!(
    vpx_convolve8_horiz_c,
    vpx_convolve8_vert_c,
    vpx_convolve8_avg_horiz_c,
    vpx_convolve8_avg_vert_c,
    vpx_convolve8_c,
    vpx_convolve8_avg_c,
    vpx_convolve8_horiz_neon,
    vpx_convolve8_vert_neon,
    vpx_convolve8_avg_horiz_neon,
    vpx_convolve8_avg_vert_neon,
    vpx_convolve8_neon,
    vpx_convolve8_avg_neon,
);

const STRIDE: usize = 96;
const ROWS: usize = 160;
const ORIGIN: usize = 8 * STRIDE + 8;

/// Every NEON convolution against its C: every kernel table, every block size VP9 has, a random
/// sub-pixel phase, noise with runs of 0 and 255.
#[test]
fn every_neon_convolution_matches_libvpx_c() {
    let neon: [Convolve; 6] = [
        vpx_convolve8_horiz_neon,
        vpx_convolve8_vert_neon,
        vpx_convolve8_avg_horiz_neon,
        vpx_convolve8_avg_vert_neon,
        vpx_convolve8_neon,
        vpx_convolve8_avg_neon,
    ];
    let c: [Convolve; 6] = [
        vpx_convolve8_horiz_c,
        vpx_convolve8_vert_c,
        vpx_convolve8_avg_horiz_c,
        vpx_convolve8_avg_vert_c,
        vpx_convolve8_c,
        vpx_convolve8_avg_c,
    ];
    let names = ["horiz", "vert", "avg_horiz", "avg_vert", "2d", "avg_2d"];
    let mut noise = Noise(0xfeed_beef);
    for (k, (simd, c)) in neon.iter().zip(c).enumerate() {
        for (table, &kernels) in unsafe { vp9_filter_kernels }.iter().enumerate() {
            for w in [4, 8, 16, 32, 64] {
                for h in [4, 8, 16, 32, 64] {
                    let (px, py) = (
                        1 + (noise.next() % 15) as c_int,
                        1 + (noise.next() % 15) as c_int,
                    );
                    let (x0, y0) = match k {
                        0 | 2 => (px, 0),
                        1 | 3 => (0, py),
                        _ => (px, py),
                    };
                    let mut src = noise.bytes(STRIDE * ROWS);
                    for (i, b) in src.iter_mut().enumerate() {
                        match (i / 7) % 11 {
                            0 => *b = 0,
                            1 => *b = 255,
                            _ => {}
                        }
                    }
                    let dst = noise.bytes(STRIDE * ROWS);
                    let (mut expected, mut actual) = (dst.clone(), dst);
                    let src = src[ORIGIN + 16 * STRIDE..].as_ptr();
                    let s = STRIDE as isize;
                    unsafe {
                        c(
                            src,
                            s,
                            expected[ORIGIN..].as_mut_ptr(),
                            s,
                            kernels,
                            x0,
                            16,
                            y0,
                            16,
                            w,
                            h,
                        );
                        simd(
                            src,
                            s,
                            actual[ORIGIN..].as_mut_ptr(),
                            s,
                            kernels,
                            x0,
                            16,
                            y0,
                            16,
                            w,
                            h,
                        );
                    }
                    assert!(
                        actual == expected,
                        "vpx_convolve8_{}_neon: table {table}, {w}x{h}, phase {x0}/{y0}",
                        names[k]
                    );
                }
            }
        }
    }
}
