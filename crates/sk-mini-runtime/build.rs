fn main() {
    if let Ok(major) = std::env::var("DEP_REDJS_ICU_MAJOR") {
        let path = std::path::Path::new("../../packages/cli/aot/toolchain.lock.json");
        let table = include_str!("src/aot/abi.rs")
            .lines()
            .nth(1)
            .and_then(|s| s.strip_prefix("// table "))
            .expect("Missing AOT table identity");
        // A published crate carries the generated table without the CLI workspace.
        if path
            .try_exists()
            .expect("Cannot inspect the AOT toolchain pin")
        {
            println!("cargo:rerun-if-changed={}", path.display());
            let pin = std::fs::read_to_string(path).expect("Cannot read the AOT toolchain pin");
            assert!(
                pin.contains(&format!("\"{table}\"")),
                "Refresh the mini ABI with bun scripts/aot/mini-abi.ts"
            );
        }
        println!("cargo:rustc-env=SK_ICU_MAJOR={major}");
        if let Ok(data) = std::env::var("DEP_REDJS_ICU_FULL_DATA") {
            println!("cargo:rustc-env=SK_ICU_FULL_DATA={data}");
        }
    }
}
