//! Compiles the vendored libvpx VP9 decoder with `cc`: no `configure`, `make`, nasm or fetching.
//! The headers configure and rtcd.pl would generate are checked in under `config/`
//! (`tools/vendor-libvpx.ts` regenerates them) and `sources.txt` lists the C files.
//!
//! * `x86_64-msvc`: SSE2/SSSE3/AVX2 intrinsics with runtime CPU detection. libvpx's assembly is not
//!   built: rtcd entries with only an asm version point at C (`config/asm-only.txt`), and the asm
//!   helpers the intrinsics call are `csrc/sk_vpx_asm_shim.c`.
//! * `aarch64`: NEON intrinsics, called directly (NEON is part of ARMv8.0-A; nothing past it is
//!   enabled, so there is no runtime detection). Every aarch64 target but MSVC.
//! * `generic`: plain C, every other target. `SK_VPX_CONFIG=generic` forces it on x86_64 too, as the
//!   reference the intrinsics build must match bit for bit (VENDOR.md).
//!
//! Every C file is compiled with `config/prefix/<configuration>.h` force-included, renaming each
//! symbol libvpx defines to `vnvpx_*` so this copy links next to libwebrtc's libvpx
//! (`tools/prefix-symbols.ts` generates it; `SK_VPX_PREFIX=0` omits it, for that tool only).
//! libvpx is always compiled optimised: a debug build of the decoder is ten times slower.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let libvpx = manifest.join("libvpx");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let msvc = target_env == "msvc";

    println!("cargo:rerun-if-env-changed=SK_VPX_CONFIG");
    println!("cargo:rerun-if-env-changed=SK_VPX_PREFIX");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=sources.txt");
    println!("cargo:rerun-if-changed=config");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=libvpx");
    println!("cargo::rustc-check-cfg=cfg(sk_vpx_x86)");
    println!("cargo::rustc-check-cfg=cfg(sk_vpx_aarch64)");

    let native = match arch.as_str() {
        "x86_64" if msvc => Some("x86_64-msvc"),
        "aarch64" if !msvc => Some("aarch64"),
        _ => None,
    };
    let requested = env::var("SK_VPX_CONFIG").ok().filter(|v| !v.is_empty());
    let config = match requested.as_deref() {
        None => native.unwrap_or("generic"),
        Some("generic") => "generic",
        Some(other) if Some(other) == native => other,
        Some(other) => panic!(
            "SK_VPX_CONFIG={other}: expected `generic`, `x86_64-msvc` on an x86_64 MSVC target or \
             `aarch64` on a non-MSVC aarch64 target"
        ),
    };
    let x86 = config == "x86_64-msvc";
    if x86 {
        println!("cargo:rustc-cfg=sk_vpx_x86");
    }
    if config == "aarch64" {
        println!("cargo:rustc-cfg=sk_vpx_aarch64");
    }

    let mut sections = sources(&manifest.join("sources.txt"));
    let common = sections.remove("c").unwrap_or_default();
    let x86_sources = sections.remove("x86_64").unwrap_or_default();
    let aarch64_sources = sections.remove("aarch64").unwrap_or_default();
    let prefix = (env::var("SK_VPX_PREFIX").as_deref() != Ok("0")).then(|| {
        manifest
            .join("config")
            .join("prefix")
            .join(format!("{config}.h"))
    });

    let base = |build: &mut cc::Build| {
        if let Some(header) = &prefix {
            if msvc {
                build.flag(format!("/FI{}", header.display()));
            } else {
                build.flag("-include").flag(header);
            }
        }
        build
            .include(manifest.join("config").join(config))
            .include(manifest.join("config"))
            .include(&libvpx)
            .opt_level(2)
            .debug(false)
            .warnings(false)
            // A release build of libvpx: a damaged stream that trips an internal assert must not
            // abort the process.
            .define("NDEBUG", None);
        if msvc {
            build.define("_CRT_SECURE_NO_WARNINGS", None);
            // configure's generic vpx_config.h spells INLINE `inline`, which MSVC's C front end
            // accepts only from C11 on.
            if !x86 {
                build.flag("/std:c11");
            }
        }
    };

    let mut build = cc::Build::new();
    base(&mut build);
    for file in &common {
        build.file(libvpx.join(file));
    }
    build.file(manifest.join("csrc/sk_vpx_mem.c"));
    build.file(manifest.join("csrc/sk_vpx_layout.c"));
    if config == "aarch64" {
        for file in &aarch64_sources {
            build.file(libvpx.join(file));
        }
    }
    if env::var_os("CARGO_FEATURE_SHIM_STATS").is_some() {
        build.define("SK_VPX_SHIM_STATS", None);
    }

    if x86 {
        // AVX2 files get /arch:AVX2 so the whole function body is VEX-encoded (no SSE/AVX transition
        // stalls); libvpx calls them only after its runtime check. The rest compiles at the x86_64
        // baseline.
        let mut avx2 = cc::Build::new();
        base(&mut avx2);
        avx2.flag("/arch:AVX2");
        let mut any_avx2 = false;
        for file in &x86_sources {
            if file.ends_with("_avx2.c") {
                avx2.file(libvpx.join(file));
                any_avx2 = true;
            } else {
                build.file(libvpx.join(file));
            }
        }
        build.file(manifest.join("csrc/sk_vpx_asm_shim.c"));
        if any_avx2 {
            for object in avx2.compile_intermediates() {
                build.object(object);
            }
        }
    }

    build.compile("sk_vpx");
}

/// sources.txt's files by section: `c`, `x86_64`, `aarch64`.
fn sources(path: &Path) -> HashMap<&'static str, Vec<String>> {
    let text = std::fs::read_to_string(path).expect("sources.txt");
    let mut sections: HashMap<&'static str, Vec<String>> = HashMap::new();
    let mut section = "";
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let key = match section {
            "[c]" => "c",
            "[x86_64]" => "x86_64",
            "[aarch64]" => "aarch64",
            other => panic!("sources.txt: `{line}` is under unknown section {other:?}"),
        };
        sections.entry(key).or_default().push(line.to_string());
    }
    sections
}
