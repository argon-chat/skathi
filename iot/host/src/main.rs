#[cfg(target_os = "linux")]
#[global_allocator]
static GLOBAL: sk_app::HostAllocator = sk_app::HostAllocator;

#[cfg(target_os = "linux")]
fn main() {
    if let Err(e) = sk_app::embed::set_crypto_registry(sk_iot_crypto::registry()) {
        eprintln!("[skathi] {e}");
        std::process::exit(1);
    }
    if let Err(e) = sk_app::embed::Builder::new().edition("iot").run_host_exe() {
        eprintln!("[skathi] {e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the iot host runs on Linux only: build and run an iot app on Linux x64 or arm64");
    std::process::exit(1);
}
