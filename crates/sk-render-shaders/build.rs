use std::{env, path::Path};

fn main() {
    println!("cargo:rerun-if-env-changed=SK_RENDER_SHADERS_DIR");
    let defaults = Path::new(env!("CARGO_MANIFEST_DIR")).join("sets");
    let dir = env::var_os("SK_RENDER_SHADERS_DIR")
        .map(|path| std::path::absolute(path).expect("renderer shader directory"))
        .unwrap_or_else(|| defaults.clone());
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut found = false;
    for name in ["wgpu", "d3d12", "macos", "ios", "simulator"] {
        let file = format!("{name}.skrs");
        let path = dir.join(&file);
        // A local rebuild can only produce the native libraries for its own platform.
        let path = if path.is_file() {
            found = true;
            path
        } else {
            defaults.join(file)
        };
        println!(
            "cargo:rustc-env=SKRS_{}={}",
            name.to_uppercase(),
            path.display()
        );
    }
    assert!(found, "no renderer sets in {}", dir.display());
}
