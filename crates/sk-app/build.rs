use std::path::{Path, PathBuf};

fn main() {
    if std::env::var_os("CARGO_FEATURE_MINI").is_some() {
        println!("cargo:rustc-env=SK_AOT_TARGET=x86_64-windows");
        println!("cargo:rustc-env=SK_MINI_PROFILE={}", profile_dir().unwrap());
        assert!(
            std::env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc"),
            "The mini runtime requires x86_64-pc-windows-msvc"
        );
        for flag in ["FULL", "DEBUGGER", "NATIVE_AOT"] {
            assert!(
                std::env::var_os(format!("CARGO_FEATURE_{flag}")).is_none(),
                "Build sk-app with --no-default-features --features mini"
            );
        }
    }
    if let Some(header) = std::env::var_os("DEP_REDJS_MIMALLOC_HEADER") {
        println!(
            "cargo:rustc-env=SK_MIMALLOC_HEADER={}",
            Path::new(&header).display()
        );
    }
    println!("cargo::rustc-check-cfg=cfg(sk_aot_kernels)");
    if std::env::var_os("CARGO_FEATURE_NATIVE_AOT").is_some() {
        let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
        let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
        println!("cargo:rustc-env=SK_AOT_TARGET={arch}-{os}");
        if matches!(
            (arch.as_str(), os.as_str()),
            ("x86_64", "windows") | ("aarch64", "macos")
        ) {
            println!("cargo:rustc-cfg=sk_aot_kernels");
        }
    }
    println!("cargo::rustc-check-cfg=cfg(sk_devtools)");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    if msvc {
        suppress_release_pdb();
        if std::env::var_os("CARGO_FEATURE_MINI").is_none() {
            identical_code_folding();
        }
        thread_stack_commit();
    }
    if macos {
        macos_link();
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        // Not every linker driver asks for it, and crash reports name the host by it.
        println!("cargo:rustc-link-arg-bins=-Wl,--build-id=sha1");
    }
    if msvc || macos {
        link_map(msvc);
    }
    host_identity();
    runtime_protocol();
    standalone_manifest();

    // Cargo features are additive, so the opt-out is the absence of the cfg.
    let opted_out = std::env::var_os("CARGO_FEATURE_NO_DEVTOOLS").is_some();
    let legacy_opt_in = std::env::var_os("CARGO_FEATURE_DEVTOOLS").is_some();
    if opted_out && legacy_opt_in {
        panic!(
            "\n`--features devtools,no-devtools` asks for both halves of one switch.\n\
             `devtools` is a no-op (every build has them);\n\
             `no-devtools` is the opt-OUT. Drop one — almost certainly `devtools`.\n"
        );
    }
    if std::env::var_os("CARGO_FEATURE_NO_JIT").is_some() {
        assert!(
            std::env::var_os("CARGO_FEATURE_PROD").is_some(),
            "no-jit requires prod"
        );
    }
    if std::env::var_os("CARGO_FEATURE_NO_INTERPRETER").is_some() {
        assert!(opted_out, "no-interpreter requires no-devtools");
    }
    println!("cargo::rustc-check-cfg=cfg(sk_debugger)");
    if !opted_out {
        println!("cargo:rustc-cfg=sk_devtools");
        let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
        if std::env::var_os("CARGO_FEATURE_DEBUGGER").is_some() && (windows || macos) {
            println!("cargo:rustc-cfg=sk_debugger");
        }
    }
}

/// `/DEBUG:NONE` for the `release` profile, so a shipped build does not write a huge `sk_app.pdb`.
/// `strip = "symbols"` does not do this on windows-msvc, and RUSTFLAGS would also strip dev builds;
/// `rustc-link-arg-bins` is scoped to this package's binaries. The profile is read from `OUT_DIR`
/// because `PROFILE` says "release" for every profile that inherits it, `release-symbols` included.
/// `SK_PDB=1` opts back in.
fn suppress_release_pdb() {
    println!("cargo:rerun-if-env-changed=SK_PDB");
    let asked_for_pdb =
        std::env::var("SK_PDB").is_ok_and(|v| !v.is_empty() && v != "0" && v != "false");
    if asked_for_pdb || !matches!(profile_dir().as_deref(), Some("release" | "compact")) {
        return;
    }
    // The last `/DEBUG` wins, and rustc already passed one.
    println!("cargo:rustc-link-arg-bins=/DEBUG:NONE");
}

/// JSC tells a constructor from a plain function by comparing native function pointers, and
/// link.exe's identical-COMDAT folding made `BigInt` and `Symbol` non-constructors: link.exe gets
/// `/OPT:NOICF`. lld-link's `/OPT:SAFEICF` folds only functions whose address is never taken (per
/// the objects' `.llvm_addrsig`; rustc emits none, so Rust code is left alone), about 5 MB of a
/// release host; `native-identity.spec.ts` checks it. These land after rustc's `/OPT:REF,ICF`, and
/// both linkers take the last ICF setting.
fn identical_code_folding() {
    let lld = std::env::var("RUSTC_LINKER").is_ok_and(|linker| {
        let stem = Path::new(&linker)
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase());
        matches!(stem.as_deref(), Some("rust-lld" | "lld-link"))
    });
    if lld && std::env::var("PROFILE").as_deref() == Ok("release") {
        println!("cargo:rustc-link-arg-bins=/OPT:SAFEICF");
        println!("cargo:rustc-link-arg-bins=/OPT:lldtailmerge");
    } else {
        println!("cargo:rustc-link-arg-bins=/OPT:NOICF");
    }
}

/// `/STACK:8388608,4096`: an 8 MiB reserve (what JSC needs for deep recursion) with one page of commit.
/// `.cargo/config.toml` sets a 1 MiB commit for every workspace binary, and threads created with
/// `STACK_SIZE_PARAM_IS_A_RESERVATION` (every Rust thread, the GPU driver's workers) inherit the
/// header's commit, so each committed 1 MiB up front. Done here rather than in rustflags because
/// those rebuild every crate; this lands after them and link.exe takes the last `/STACK`, which
/// must spell out the commit. Test binaries keep the config's value.
fn thread_stack_commit() {
    println!("cargo:rustc-link-arg-bins=/STACK:8388608,4096");
}

/// `SK_HOST_LINK_MAP=<file>`: the linker writes the host's map there, for scripts/release-hosts.ts
/// to check which parts of the engine the link left out. `SK_HOST_LINK_REPRODUCE=<file.tar>`, with
/// lld-link: everything the link took, to link it again (scripts/trim/table.ts).
fn link_map(msvc: bool) {
    println!("cargo:rerun-if-env-changed=SK_HOST_LINK_MAP");
    if let Some(path) = std::env::var_os("SK_HOST_LINK_MAP").filter(|p| !p.is_empty()) {
        let path = Path::new(&path).display();
        if msvc {
            println!("cargo:rustc-link-arg-bins=/MAP:{path}");
            println!("cargo:rerun-if-env-changed=SK_HOST_LINK_REPRODUCE");
            if let Some(tar) = std::env::var_os("SK_HOST_LINK_REPRODUCE").filter(|p| !p.is_empty())
            {
                println!("cargo:rustc-link-arg-bins=/LLDMAP:{path}.lld");
                // The names as the objects spell them.
                println!("cargo:rustc-link-arg-bins=/demangle:no");
                println!(
                    "cargo:rustc-link-arg-bins=/reproduce:{}",
                    Path::new(&tar).display()
                );
            }
        } else {
            for arg in ["-Xlinker", "-map", "-Xlinker"] {
                println!("cargo:rustc-link-arg-bins={arg}");
            }
            println!("cargo:rustc-link-arg-bins={path}");
        }
    }
}

/// - `-ObjC`: keeps Objective-C categories from static libraries; a library's own link args never
///   reach the binary's link.
/// - `-rpath /usr/lib/swift`: where frameworks that load the system Swift runtime (ScreenCaptureKit)
///   find it.
/// - `-no_deduplicate`: ld64's identical-code folding, for the same constructor-identity reason as
///   `/OPT:NOICF`.
/// - `-U` for Bun's hooks: weak references in the JSC prebuilt that redjs leaves undefined. ld64
///   wants a definition unless told it may be missing; dyld then binds them to null. The list is
///   redjs's `BUN_HOOKS`.
fn macos_link() {
    println!("cargo:rustc-link-arg-bins=-Wl,-ObjC");
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-arg-bins=-Wl,-no_deduplicate");
    for symbol in [
        "Bun__reportUnhandledError",
        "Bun__thisThreadHasVM",
        "WTFTimer__cancel",
        "WTFTimer__create",
        "WTFTimer__deinit",
        "WTFTimer__isActive",
        "WTFTimer__secondsUntilTimer",
        "WTFTimer__update",
    ] {
        println!("cargo:rustc-link-arg-bins=-Wl,-U,_{symbol}");
    }
}

/// `SK_PKG_VERSION` (packages/cli/package.json `"version"`) and `SK_JSC_PIN` (the engine redjs
/// builds against), reported by `--sk-host-info` and checked against a payload.
fn host_identity() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo = manifest.join("..").join("..");
    let pkg = repo.join("packages/cli/package.json");
    println!("cargo:rerun-if-env-changed=DEP_REDJS_WEBKIT_VERSION");
    // Packaged, there is no package.json beside the crate: the crates and the CLI are released
    // with one version.
    let version = std::fs::read_to_string(&pkg)
        .ok()
        .and_then(|text| {
            println!("cargo:rerun-if-changed={}", disp(&pkg));
            let at = text.find("\"version\"")?;
            let rest = &text[at + "\"version\"".len()..];
            let open = rest.find('"')?;
            let rest = &rest[open + 1..];
            Some(rest[..rest.find('"')?].to_string())
        })
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    let pin = std::env::var("DEP_REDJS_WEBKIT_VERSION").expect("redjs reports its engine pin");
    println!("cargo:rustc-env=SK_PKG_VERSION={version}");
    println!("cargo:rustc-env=SK_JSC_PIN={pin}");
}

/// `SK_RUNTIME_PROTOCOL`: packages/cli/cli/protocol.ts `protocolOf` over packages/runtime/src, which
/// the host compares with the app's at startup. Empty (unknown) without the runtime sources.
fn runtime_protocol() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest.join("../../packages/runtime/src");
    let id = if src.is_dir() {
        watch_tree(&src);
        protocol_of(&src)
    } else {
        String::new()
    };
    println!("cargo:rustc-env=SK_RUNTIME_PROTOCOL={id}");
}

fn protocol_of(src: &Path) -> String {
    fn ident(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
    }
    fn collect(dir: &Path, names: &mut std::collections::BTreeSet<String>) {
        let entries =
            std::fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", disp(dir)));
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "node_modules" || name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                collect(&path, names);
                continue;
            }
            let bytes =
                std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", disp(&path)));
            let mut i = 0;
            while let Some(at) = bytes[i..].windows(5).position(|w| w == b"__sk_") {
                let start = i + at;
                let mut end = start + 5;
                if start == 0 || !ident(bytes[start - 1]) {
                    while end < bytes.len() && ident(bytes[end]) {
                        end += 1;
                    }
                    names.insert(String::from_utf8_lossy(&bytes[start..end]).into_owned());
                }
                i = end;
            }
        }
    }
    let mut names = std::collections::BTreeSet::new();
    collect(src, &mut names);
    let joined = names.into_iter().collect::<Vec<_>>().join("\n");
    let mut hash: u32 = 0x811c_9dc5;
    for byte in joined.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

fn profile_dir() -> Option<String> {
    let out = PathBuf::from(std::env::var("OUT_DIR").ok()?);
    let profile = out
        .ancestors()
        .find(|dir| dir.ends_with("build"))?
        .parent()?
        .file_name()?;
    Some(profile.to_string_lossy().into_owned())
}

/// Every source file under `dir`, as `rerun-if-changed` lines. Directories are listed too, so that
/// adding a file counts as a change (Cargo only sees a directory's own mtime).
fn watch_tree(dir: &Path) {
    println!("cargo:rerun-if-changed={}", disp(dir));
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "node_modules" || name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            watch_tree(&path);
        } else {
            println!("cargo:rerun-if-changed={}", disp(&path));
        }
    }
}

fn disp(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

/// A library must not inject executable identity into its consumer. The generic
/// host still owns the default Windows DPI/common-controls manifest.
fn standalone_manifest() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let resources = PathBuf::from(
        std::env::var_os("DEP_SKATHI_GPUI_WINDOWS_RESOURCES")
            .expect("skathi-gpui reports its Windows resources"),
    );
    println!(
        "cargo:rerun-if-changed={}",
        resources.join("gpui.manifest.xml").display()
    );
    embed_resource::compile_for(
        resources.join("gpui.rc"),
        ["sk-app"],
        embed_resource::ParamsIncludeDirs([&resources]),
    )
    .manifest_required()
    .unwrap();
    embed_resource::compile_for_tests(
        resources.join("gpui.rc"),
        embed_resource::ParamsIncludeDirs([&resources]),
    )
    .manifest_required()
    .unwrap();
    // The examples are this crate's own executables, and gpui's imports
    // need the Common Controls 6 the manifest names: without it Windows
    // refuses to load them (STATUS_ENTRYPOINT_NOT_FOUND). The package has none,
    // and cargo rejects an examples link argument for a crate without examples.
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    if !manifest.join("examples").is_dir() {
        return;
    }
    embed_resource::compile_for_examples(
        resources.join("gpui.rc"),
        embed_resource::ParamsIncludeDirs([&resources]),
    )
    .manifest_required()
    .unwrap();
}
