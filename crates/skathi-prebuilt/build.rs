//! Points rustc at the kit scripts/build-rust-kit.ts makes, after checking that it fits this build.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=SKATHI_RUST_KIT");
    let kit = PathBuf::from(env::var_os("SKATHI_RUST_KIT").unwrap_or_else(|| {
        fail("SKATHI_RUST_KIT is not set. Point it at the directory of the Skathi Rust kit.")
    }));
    let about = kit.join("kit.json");
    println!("cargo:rerun-if-changed={}", about.display());
    let about = fs::read_to_string(&about)
        .unwrap_or_else(|e| fail(&format!("cannot read {}: {e}", about.display())));
    let field = |name: &str| {
        string(&about, name).unwrap_or_else(|| {
            fail(&format!(
                "kit.json has no {name}: the kit is incomplete, build it again."
            ))
        })
    };

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    if field("version") != version {
        fail(&format!(
            "the kit is Skathi {}, this crate is {version}.",
            field("version")
        ));
    }
    let target = env::var("TARGET").unwrap();
    if field("target") != target {
        fail(&format!(
            "the kit is for {}, this build is for {target}.",
            field("target")
        ));
    }
    let (wanted, found) = (field("rustc"), rustc());
    if wanted != found {
        let release = |v: &str| v.split(' ').next().unwrap_or_default().to_owned();
        fail(&format!(
            "the kit was compiled with Rust {}, this build uses {}. Pin that version in rust-toolchain.toml:\n\n\
             [toolchain]\nchannel = \"{}\"\n\n\
             or depend on the `skathi` crate, which any recent Rust compiles from source.",
            release(&wanted),
            release(&found),
            release(&wanted)
        ));
    }
    let crt_static = env::var("CARGO_CFG_TARGET_FEATURE")
        .is_ok_and(|features| features.split(',').any(|f| f == "crt-static"));
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") && !crt_static {
        fail(
            "the kit links the static CRT. Add to .cargo/config.toml:\n\n\
             [target.x86_64-pc-windows-msvc]\nrustflags = [\"-C\", \"target-feature=+crt-static\"]",
        );
    }

    let variant = if env::var_os("CARGO_FEATURE_PROD").is_some() {
        "prod"
    } else {
        "dev"
    };
    let search = |kind: &str, dir: &Path| {
        println!("cargo:rustc-link-search={kind}={}", dir.display());
    };
    // By name the facade and what patch/ re-exports, every other crate by the hash its user recorded.
    for dir in [variant, "shared"] {
        search("crate", &kit.join(dir));
        search("dependency", &kit.join(dir));
    }
    search("dependency", &kit.join("deps"));
    search("native", &kit.join("native"));

    let mut link_args = field("linkArgs");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // As the `skathi` crate's build script: only lld folds JavaScriptCore's functions safely.
        println!("cargo:rerun-if-env-changed=RUSTC_LINKER");
        let lld = env::var("RUSTC_LINKER").is_ok_and(|linker| {
            let stem = Path::new(&linker).file_stem().unwrap_or_default();
            ["rust-lld", "lld-link"]
                .iter()
                .any(|lld| stem.eq_ignore_ascii_case(lld))
        });
        link_args += if lld && env::var("PROFILE").as_deref() == Ok("release") {
            " /OPT:SAFEICF /OPT:lldtailmerge"
        } else {
            " /OPT:NOICF"
        };
    }
    println!("cargo::metadata=link_args={link_args}");
    if about.contains("\"windowsResources\": true") {
        println!(
            "cargo::metadata=windows_resources={}",
            kit.join("resources").display()
        );
    }
}

fn rustc() -> String {
    let output = Command::new(env::var_os("RUSTC").unwrap())
        .arg("-vV")
        .output()
        .expect("rustc runs");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    format!("{} {}", field("release:"), field("commit-hash:"))
}

/// A string field of kit.json, whose values have no escapes.
fn string(json: &str, name: &str) -> Option<String> {
    let rest = json.split_once(&format!("\"{name}\": \""))?.1;
    Some(rest.split_once('"')?.0.to_owned())
}

fn fail(why: &str) -> ! {
    panic!("\n\nskathi-prebuilt: {why}\n")
}
