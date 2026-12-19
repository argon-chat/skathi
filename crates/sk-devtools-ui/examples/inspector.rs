fn main() {
    let target = std::env::args_os()
        .nth(1)
        .expect("Pass the target slot directory");
    let slot = std::env::temp_dir()
        .join("skathi/devtools")
        .join(std::process::id().to_string());
    sk_devtools_ui::run(target.into(), slot, None, Default::default());
}
