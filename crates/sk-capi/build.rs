fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // JSC distinguishes constructors by address. Folding identical functions breaks that test.
        println!("cargo:rustc-link-arg-cdylib=/OPT:NOICF");
        println!("cargo:rerun-if-env-changed=SK_PDB");
        if std::env::var("DEBUG").as_deref() == Ok("false")
            && std::env::var("PROFILE").as_deref() == Ok("release")
            && std::env::var_os("SK_PDB").is_none()
        {
            println!("cargo:rustc-link-arg-cdylib=/DEBUG:NONE");
        }
    }
}
