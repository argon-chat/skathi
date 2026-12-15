use sk_app::{
    embed::{crypto, set_crypto_registry, Builder},
    isolator::run_helper_if_requested,
};
use std::{
    env,
    process::{self, Command},
    thread,
    time::{Duration, Instant},
};

fn main() {
    static ECHO: crypto::Algorithm = crypto::Algorithm {
        digest: Some(|_, bytes| Ok(crypto::Bytes::new(bytes.to_vec()))),
        ..crypto::Algorithm::new("ECHO")
    };
    let mut registry = crypto::Registry::default();
    registry.register(&ECHO);
    set_crypto_registry(registry).unwrap();
    let exe = env::current_exe().unwrap();
    let case = exe.file_stem().unwrap().to_string_lossy();
    if env::args_os()
        .nth(1)
        .is_some_and(|s| s == sk_isolate::process::FLAG)
    {
        match &*case {
            "died" => process::exit(7),
            "silent" => loop {
                thread::park()
            },
            "malformed" => {
                use std::io::Write;
                std::io::stdout().write_all(b"early output").unwrap();
                std::io::stdout().flush().unwrap();
                loop {
                    thread::park()
                }
            }
            _ => run_helper_if_requested(),
        }
    }
    run_helper_if_requested();
    if !matches!(
        &*case,
        "realm" | "vm" | "process" | "silent" | "malformed" | "died"
    ) {
        #[cfg(target_os = "linux")]
        if env::var_os("WAYLAND_DISPLAY").is_none() && env::var_os("DISPLAY").is_none() {
            eprintln!("isolate_host requires a display for the hidden embedder");
            return;
        }
        let directory = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
        for case in ["realm", "vm", "process", "silent", "malformed", "died"] {
            let host = directory
                .path()
                .join(format!("{case}{}", env::consts::EXE_SUFFIX));
            std::fs::hard_link(&exe, &host).unwrap();
            let status = Command::new(host)
                .env("SK_DATA_DIR", directory.path())
                .env("SK_DIST", directory.path())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(23), "{case}");
        }
        return;
    }
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(30));
        process::exit(2)
    });
    let case = case.into_owned();
    let builder = Builder::new().visible(false).activate(false);
    #[cfg(feature = "prod")]
    let builder = {
        use sk_payload::{kind, name, write_unaligned};
        builder.payload_bytes(write_unaligned(&[
            (kind::META, name::META, br#"{"name":"isolator-test"}"#),
            (kind::SCRIPT, name::SCRIPT, b"void 0;"),
        ]))
    };
    let builder = builder.setup(move |host| {
        let level = match case.as_str() {
            "silent" | "malformed" | "died" => "process",
            other => other,
        };
        let expected = match case.as_str() {
            "silent" => "timeout",
            "malformed" | "died" => "crashed",
            _ => "live",
        };
        let start = Instant::now();
        let limits = if case == "silent" {
            ",limits:{startTime:300}"
        } else if case == "process" && cfg!(feature = "power") {
            ",modules:['skathi:power']"
        } else {
            ""
        };
        let js = host.js();
        let p = js
            .eval(&format!(
                r#"
            __sk_std.isolator.isolator.create({{level:'{level}'{limits}}})
            .then(async i=>{{
                globalThis.live=i;
                const digest=async()=>new Uint8Array(await crypto.subtle.digest('ECHO',new Uint8Array([17])))[0];
                if(await digest()!==17 || await i.evaluate('('+digest+')()')!==17) throw Error('missing echo algorithm');
                return 'live';
            }},
              e=>{{if(e.name!=='IsolateError'||!e.message)throw e;return e.code+' '+e.message}})
        "#
            ))
            .unwrap();
        js.protect(p);
        loop {
            host.runtime().pump(
                sk_runtime::redjs::web::PUMP_MICROTASKS | sk_runtime::redjs::web::PUMP_TIMERS,
            );
            let (state, v) = js.promise_info(p).unwrap();
            if state != 0 {
                assert_eq!(state, 1, "{case}");
                let outcome = js.read_string(v).unwrap();
                eprintln!("{case} {outcome}");
                assert_eq!(outcome.split_whitespace().next(), Some(expected));
                if case == "silent" {
                    assert!(start.elapsed() < Duration::from_secs(5))
                }
                #[cfg(feature = "power")]
                if case == "process" {
                    use sk_desktop::power::{holds, Owner};
                    let wait = |script: &str| {
                        let promise = js.eval(script).unwrap();
                        js.protect(promise);
                        loop {
                            host.runtime().pump(sk_runtime::redjs::web::PUMP_MICROTASKS | sk_runtime::redjs::web::PUMP_TIMERS);
                            let (state, value) = js.promise_info(promise).unwrap();
                            if state != 0 {
                                assert_eq!(state, 1, "{}", js.to_rust_string(value).unwrap_or_default());
                                let result = js.read_string(value).unwrap();
                                js.unprotect(promise);
                                break result;
                            }
                            thread::sleep(Duration::from_millis(1));
                        }
                    };
                    let outcome = wait(r#"live.evaluate("import('skathi:power').then(({power}) => power.keepAwake({reason:'helper export'}).then(h=>h.reason,e=>e.name))")"#);
                    if cfg!(target_os = "linux") && matches!(outcome.as_str(), "NotSupportedError" | "NotAllowedError") {
                        process::exit(23);
                    }
                    assert_eq!(outcome,"helper export");
                    let listed = holds();
                    assert_eq!(listed.len(),1);
                    assert!(matches!(listed[0].owner,Owner::Isolate(_)));
                    assert_eq!(listed[0].reason,outcome);
                    assert_eq!(wait("live.terminate().then(e=>e.reason)"),"terminated");
                    assert!(holds().is_empty());
                }
                process::exit(23);
            }
            thread::sleep(Duration::from_millis(1));
        }
    });
    #[cfg(target_os = "macos")]
    builder.run_on_main_thread(|_| 1).unwrap();
    #[cfg(not(target_os = "macos"))]
    builder.spawn().unwrap().wait();
}
