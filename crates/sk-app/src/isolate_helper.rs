use std::sync::atomic::{AtomicBool, Ordering};

static ROUTED: AtomicBool = AtomicBool::new(false);

/// Call first in an embedder's main to enable process isolates and route helper invocations.
pub fn run_helper_if_requested() {
    #[cfg(not(feature = "mini"))]
    ROUTED.store(true, Ordering::Release);
    #[cfg(not(feature = "mini"))]
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsStr::new(sk_isolate::process::FLAG)])
    {
        let result =
            sk_isolate::process::watch_parent().and_then(|()| crate::stdlib::isolator::helper());
        if let Err(error) = result {
            let failed = sk_isolate::Frame::<()>::Failed(format!(
                "The isolate helper could not start: {error}"
            ));
            if let Ok(bytes) = sk_isolate::wire::encode(&failed, |_, _| unreachable!()) {
                let _ = sk_isolate::wire::write_frame(&mut std::io::stdout().lock(), &bytes);
            }
            std::process::exit(1);
        }
        std::process::exit(0);
    }
}

pub(crate) fn enabled() -> bool {
    ROUTED.load(Ordering::Acquire)
}
