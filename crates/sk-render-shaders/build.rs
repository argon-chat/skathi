use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=SK_RENDER_SHADERS_DIR");
    let dir = env::var_os("SK_RENDER_SHADERS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("sets"));
    let dir = std::path::absolute(dir).expect("renderer shader directory");
    println!("cargo:rustc-env=SK_RENDER_SHADERS_DIR={}", dir.display());
}
