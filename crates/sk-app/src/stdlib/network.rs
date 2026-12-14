use std::ffi::c_void;
#[cfg(feature = "network")]
use std::sync::Mutex;

#[cfg(not(feature = "sockets"))]
use sk_runtime::host;
#[cfg(feature = "network")]
use sk_runtime::redjs::context::ContextId;
use sk_runtime::redjs::webapi::util::*;

#[cfg(not(feature = "sockets"))]
use super::support::failure::Failure;
use super::support::*;
use super::Profile;

#[cfg(feature = "sockets")]
mod socket;

#[cfg(not(feature = "sockets"))]
std_fn!(fn off(g, _args) {
    let f = Failure::new(
        "NotSupportedError",
        "ENOTSUP",
        "skathi:network: this host was built without the \"sockets\" feature; build it with that feature to open sockets",
    );
    Ok(host::rejected_with(g, f.to_js(g)))
});

std_fn!(fn pin_add(g, args) {
    let origin = string(g, args.arg(0).0, "origin")?;
    let fingerprint = string(g, args.arg(1).0, "fingerprint")?;
    match crate::embed::add_certificate_pin(&origin, &fingerprint) {
        Ok(added) => Ok(enc_bool(added)),
        Err(why) => type_error(g, why),
    }
});

std_fn!(fn pin_remove(g, args) {
    let origin = string(g, args.arg(0).0, "origin")?;
    let fingerprint = string(g, args.arg(1).0, "fingerprint")?;
    match crate::embed::remove_certificate_pin(&origin, &fingerprint) {
        Ok(removed) => Ok(enc_bool(removed)),
        Err(why) => type_error(g, why),
    }
});

std_fn!(fn pin_list(g, _args) {
    let list = new_array(g);
    for (i, (origin, fp)) in crate::embed::certificate_pins().into_iter().enumerate() {
        let row = new_object(g, UNDEF);
        define(g, row, "origin", js_string(g, &origin), 0);
        define(g, row, "fingerprint", js_string(g, &fp), 0);
        set_i(g, list, i as u32, row);
    }
    Ok(list)
});

/// The workers that have the network object, and the context each is.
#[cfg(feature = "network")]
static WORKERS: Mutex<Vec<(ContextId, usize)>> = Mutex::new(Vec::new());

#[cfg(feature = "network")]
fn workers() -> std::sync::MutexGuard<'static, Vec<(ContextId, usize)>> {
    WORKERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The window hears the OS from sk-desktop's own queue; each worker in its own pump.
#[cfg(feature = "network")]
fn announced(event: &'static str) {
    let workers = workers().clone();
    for (id, g) in workers {
        // SAFETY: results run in their own context's pump, on its thread, while it is live.
        super::support::tasks::finish(
            id,
            Box::new(move || unsafe { sk_desktop::network_event(g as *mut c_void, event) }),
        );
    }
}

/// `__SK_NETWORK__` in a worker: what the OS says about the connection, with its events.
unsafe fn install_status(g: *mut c_void) {
    unsafe {
        #[cfg(feature = "network")]
        {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| sk_desktop::network::on_announce(announced));
            sk_desktop::install_worker(g);
            workers().push((super::support::tasks::owner(g), g as usize));
        }
        sk_runtime::standins::install_network(g);
    }
}

/// A worker's context ended: it hears the network no more, and its sockets close.
pub(crate) fn forget(id: sk_runtime::redjs::context::ContextId) {
    #[cfg(feature = "network")]
    workers().retain(|(c, _)| *c != id);
    #[cfg(not(feature = "network"))]
    let _ = id;
    #[cfg(feature = "sockets")]
    socket::forget_thread();
}

/// Context `id` is going away while its thread goes on: its sockets close.
pub(crate) fn forget_context(id: sk_runtime::redjs::context::ContextId) {
    #[cfg(feature = "sockets")]
    socket::forget_context(id);
    #[cfg(not(feature = "sockets"))]
    let _ = id;
}

pub(super) unsafe fn install(g: *mut c_void, std: u64, profile: Profile) {
    unsafe {
        if profile == Profile::Worker {
            install_status(g);
        }
        let module = new_object(g, UNDEF);
        #[cfg(feature = "sockets")]
        let tcp = socket::install(g, profile);
        #[cfg(not(feature = "sockets"))]
        let tcp = {
            let class = class(
                g,
                &ClassSpec {
                    name: "TcpSocket",
                    arity: 0,
                    construct: None,
                    parent_proto: 0,
                    methods: &[],
                    getters: &[],
                    accessors: &[],
                },
            );
            static_fn(g, class.ctor, "connect", 1, off);
            class.ctor
        };
        if profile != Profile::Isolate {
            let pins = new_object(g, NULL);
            static_fn(g, pins, "add", 2, pin_add);
            static_fn(g, pins, "remove", 2, pin_remove);
            static_fn(g, pins, "list", 0, pin_list);
            define(g, module, "certificatePins", pins, 0);
        }
        define(g, module, "TcpSocket", tcp, 0);
        define(g, std, "network", module, 0);
    }
}

#[cfg(all(test, feature = "network"))]
mod tests {
    use std::time::{Duration, Instant};

    use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
    use sk_runtime::JsRuntime;

    #[test]
    fn a_worker_reads_the_network_and_hears_its_events() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let context = rt.ctx();
                let body = "const n = __SK_NETWORK__; \
                    n.addEventListener('change', () => postMessage(['change', typeof n.online, typeof navigator.connection.type])); \
                    postMessage(['ready', n instanceof EventTarget, typeof n.internet]);";
                context
                    .eval(&format!(
                        "globalThis.__got = []; \
                         globalThis.__w = new Worker('data:text/javascript,' + encodeURIComponent({body:?})); \
                         __w.onmessage = (e) => __got.push(e.data); 0"
                    ))
                    .unwrap();
                let heard = |n: usize| {
                    let deadline = Instant::now() + Duration::from_secs(20);
                    while Instant::now() < deadline {
                        rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                        let code = format!("__got.length >= {n}");
                        if context.eval(&code).ok().and_then(|v| v.as_bool()) == Some(true) {
                            return true;
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    false
                };
                assert!(heard(1), "the worker read the network");
                sk_desktop::network::fake(sk_desktop::network::Fake::default());
                assert!(heard(2), "the worker heard the change");
                let got = context
                    .eval("JSON.stringify(__got)")
                    .and_then(|v| context.read_string(v))
                    .unwrap();
                assert_eq!(
                    got,
                    r#"[["ready",true,"string"],["change","boolean","string"]]"#
                );
                context.eval("__w.terminate(); 0").unwrap();
            })
        });
    }
}
