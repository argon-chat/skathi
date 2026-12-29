use gpui::App;
#[cfg(any(feature = "audio", all(feature = "storages", feature = "webgpu")))]
use sk_runtime::redjs::trim;
use sk_runtime::{host_fn, with_published_app, JsRuntime};

use crate::{
    boot_mode, crash_window, dialogs, embed, haptics, perf, popout, power, reload, stdlib, window,
};

use crate::{PRELUDE_JS, WINDOW_PRELUDE_JS};

pub(crate) fn install(
    cx: &mut App,
    cfg: &window::Config,
    #[cfg(feature = "storages")] http_cache_mb: u64,
    #[cfg(sk_devtools)] devtools_available: bool,
) -> Result<(), String> {
    #[cfg(all(feature = "c_api", not(feature = "mini")))]
    JsRuntime::init_with_modules(embed::page_loader());
    #[cfg(not(any(feature = "c_api", feature = "mini")))]
    JsRuntime::init();
    sk_tree::observe_layout(cx);
    #[cfg(target_os = "windows")]
    crate::consent_window::install(cx);
    JsRuntime::with(|rt| -> Result<(), String> {
        rt.register("__sk_set_status", 1, sk_set_status as *const _);
        rt.register("__sk_entry_rejected", 1, sk_entry_rejected as *const _);
        rt.register("__sk_log", 1, sk_log as *const _);
        rt.register("__sk_perf_mark", 1, sk_perf_mark as *const _);
        #[cfg(not(feature = "prod"))]
        crate::dev::install_module_loader(rt.ctx()).expect("install dev ES module loader");
        reload::install(rt);
        sk_tree::install(rt);
        window::install(rt);
        popout::install(rt);
        #[cfg(feature = "audio")]
        trim::when::<{ trim::WEB_AUDIO.id }>(crate::microphone::install);
        #[cfg(feature = "spatial-audio")]
        trim::when::<{ trim::WEB_AUDIO.id }>(|| crate::spatial_audio::install(rt));
        // gpui's clipboard, the one native <input> uses, so there is one owner of `OpenClipboard`.
        #[cfg(feature = "clipboard")]
        sk_clipboard::install();
        sk_permissions::install(rt);
        sk_locale::install(rt);
        // Without a backend every `<iframe src>` answers `error`.
        install_iframe_backend();
        sk_desktop::set_log_sink(|kind, text| sk_tree::log::record(kind, text));
        sk_desktop::install(rt);
        #[cfg(feature = "power")]
        {
            crate::js::on_reload(sk_desktop::release_wake_locks);
            crate::js::on_shutdown(sk_desktop::release_wake_locks);
        }
        // A file dialog is owned by the window published for the call that asked.
        sk_desktop::dialog::set_owner_resolver(dialogs::owner);
        #[cfg(feature = "dialogs")]
        sk_permissions::set_asker(dialogs::ask_permission);
        #[cfg(not(feature = "dialogs"))]
        {
            sk_permissions::set_asker(crate::permissions::answer_from_config);
            sk_permissions::require_asking();
        }
        sk_permissions::set_app_name(&cfg.title);
        crash_window::set_app_name(&cfg.title);
        #[cfg(feature = "storages")]
        install_storage(rt, http_cache_mb)?;
        haptics::install(rt);
        power::install(rt);
        stdlib::install(rt);
        #[cfg(feature = "gamepad")]
        crate::gamepad::install(rt)?;
        // Embedding plugins initialize against the installed storage and cookie jar.
        #[cfg(feature = "tray")]
        crate::tray::install(rt)?;
        #[cfg(feature = "notifications")]
        crate::notifications::install(rt)?;
        #[cfg(feature = "hotkeys")]
        crate::hotkeys::install(rt)?;
        #[cfg(sk_devtools)]
        if devtools_available {
            crate::devtools::install(rt);
        }
        Ok(())
    })
}

#[cfg(feature = "storages")]
fn install_storage(rt: &JsRuntime, http_cache_mb: u64) -> Result<(), String> {
    // The area loads lazily, so a late install would hand the app an empty `localStorage`.
    let encrypted = embed::storage_encrypted();
    if embed::data_dir().is_some() || encrypted.is_some() {
        let directory = embed::data_dir()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| sk_storage::default_folder(boot_mode::app_name().as_deref()));
        sk_storage::set_storage_folder(&directory, encrypted)?;
        if encrypted == Some(true) {
            sk_storage::prepare_encrypted_local_storage(&directory)?;
        }
    }
    sk_storage::install(rt, boot_mode::app_name());
    // The cache paths depend on the app name set by `install`.
    if let Some(directory) = embed::data_dir() {
        sk_storage::http_cache::install_at(http_cache_mb, directory.join("cache").join("http"));
    } else {
        sk_storage::http_cache::install(http_cache_mb);
    }
    #[cfg(feature = "webgpu")]
    trim::when::<{ trim::WEB_GPU.id }>(|| {
        stdlib::apply_pipeline_cache(embed::data_dir(), boot_mode::app_name().as_deref())
    });
    #[cfg(feature = "dialogs")]
    sk_permissions::set_decisions_file(
        sk_storage::cookies::folder().map(|f| f.join("permissions.json")),
    );
    sk_tree::color_picker::set_recents_file(
        sk_storage::cookies::folder().map(|f| f.join("recent-colors.txt")),
    );
    Ok(())
}

pub(crate) fn install_embedder() -> Result<(), String> {
    JsRuntime::with(|rt| -> Result<(), String> {
        embed::setup(rt)?;
        embed::install(rt);
        // SAFETY: this is the live runtime on its owning JS thread.
        unsafe { sk_runtime::standins::install_missing(rt.raw()) };
        Ok(())
    })
}

pub(crate) fn boot(cx: &mut App) {
    // Host fns called at top level land in Phase::App.
    with_published_app(cx, || {
        JsRuntime::with(|rt| {
            #[cfg(all(feature = "native-aot", not(feature = "no-interpreter")))]
            let image_preludes = crate::native_aot::includes_preludes();
            #[cfg(not(feature = "native-aot"))]
            let image_preludes = cfg!(feature = "mini");
            #[cfg(not(feature = "no-interpreter"))]
            if !image_preludes {
                for (script, url) in [
                    (PRELUDE_JS, "sk://prelude.js"),
                    (WINDOW_PRELUDE_JS, "sk://window.js"),
                ] {
                    if let Err(e) = perf::boot_eval("preludes", || rt.eval(script, url)) {
                        eprintln!("[js boot] {}\n{}", e.header, e.stack);
                    }
                }
            }
            // `SK_SCENARIO` pins a harness app to one screen; sanitised, published as a global.
            let scenario = std::env::var("SK_SCENARIO").unwrap_or_default();
            if !scenario.is_empty() {
                let safe: String = scenario
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                let ctx = rt.ctx();
                if let Err(error) = ctx.global_set("__SK_SCENARIO__", ctx.string(&safe)) {
                    eprintln!("[js boot] could not set __SK_SCENARIO__: {error}");
                }
            }
            boot_mode::boot(rt);
            window::content_loaded();
            commit_boot_tree(rt);
        });
    });
}

fn commit_boot_tree(runtime: &JsRuntime) {
    // Vue's mount/load handlers may queue their last DOM writes in a microtask.
    runtime.ctx().drain_microtasks();
    sk_tree::flush_changes();
}

host_fn!(fn sk_entry_rejected(_g, args) {
    JsRuntime::with(|rt| {
        let error = rt.describe(args.arg(0));
        let message = format!("{}\n{}", error.header, error.stack);
        let ctx = rt.ctx();
        let reported = ctx.global_get("reportError").and_then(|report| {
            ctx.call(report, sk_runtime::redjs::api::Value::undefined(), &[args.arg(0)])
        });
        if reported.is_ok() {
            crash_window::remember_entry_error(&message);
        } else {
            crash_window::entry_threw(&message);
        }
        #[cfg(feature = "prod")]
        if sk_tree::devtools::document_is_empty() {
            crash_window::entry_failed(message);
        }
    });
    sk_runtime::redjs::api::Value::undefined().0
});

#[cfg(not(feature = "mini"))]
pub(crate) fn observe_entry(
    rt: &JsRuntime,
    promise: sk_runtime::redjs::api::Value,
) -> sk_runtime::redjs::api::Result<()> {
    let ctx = rt.ctx();
    let reject = ctx.global_get("__sk_entry_rejected")?;
    let then = ctx.get(promise, &ctx.atom("then"))?;
    ctx.call(
        then,
        promise,
        &[sk_runtime::redjs::api::Value::undefined(), reject],
    )?;
    ctx.drain_microtasks();
    Ok(())
}

host_fn!(fn sk_set_status(g, args) {
    let text = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(0).0) }
        .unwrap_or_default();
    // The CURRENT value, not a stream: a 2 Hz status ticker must not evict the log ring.
    sk_tree::log::set_status(text);
    sk_runtime::redjs::api::Value::undefined().0
});

host_fn!(fn sk_perf_mark(g, args) {
    let text = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(0).0) }
        .unwrap_or_default();
    perf::mark(&text);
    sk_runtime::redjs::api::Value::undefined().0
});

host_fn!(fn sk_log(g, args) {
    let text = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(0).0) }
        .unwrap_or_default();
    sk_tree::log::record("log", text);
    sk_runtime::redjs::api::Value::undefined().0
});

/// Where the system webview of `<iframe>` keeps its profile.
#[cfg(feature = "webview")]
pub(crate) fn webview_dir() -> std::path::PathBuf {
    #[cfg(feature = "storages")]
    let data = embed::data_dir()
        .map(std::path::Path::to_path_buf)
        .or_else(|| {
            sk_storage::default_folder(boot_mode::app_name().as_deref())
                .parent()
                .map(std::path::Path::to_path_buf)
        });
    #[cfg(not(feature = "storages"))]
    let data: Option<std::path::PathBuf> = None;
    data.unwrap_or_else(|| std::env::temp_dir().join("skathi"))
        .join("webview")
}

#[cfg(feature = "webview")]
fn install_iframe_backend() {
    let config = sk_webview::Config {
        assets: std::rc::Rc::new(|path| sk_tree::read_app_asset(path)),
        user_data: webview_dir(),
        page_origin: "app://redjs".into(),
        devtools: !cfg!(feature = "prod"),
    };
    if let Some(backend) = sk_webview::backend(config) {
        sk_tree::iframe::set_backend(backend, std::rc::Rc::new(sk_runtime::frames::wake));
    }
}

#[cfg(not(feature = "webview"))]
fn install_iframe_backend() {
    sk_tree::iframe::set_unavailable(
        "this app's host was built without Skathi's `webview` feature. Enable it in the `skathi` \
         dependency's features to use <iframe>.",
    );
}

#[cfg(test)]
mod startup_tests {
    #[cfg(not(feature = "prod"))]
    #[test]
    fn entry_module_exception_reaches_the_global_before_logging() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                rt.register(
                    "__sk_entry_rejected",
                    1,
                    super::sk_entry_rejected as *const _,
                );
                let ctx = rt.ctx();
                rt.drain_errors();
                let (promise, _) = ctx
                    .eval_module(
                        "const problem = new Error();
                         globalThis.entryHandled = false;
                         globalThis.addEventListener('error', e => {
                             globalThis.entryHandled = e.error === problem;
                             e.preventDefault();
                         }, {once: true});
                         throw problem;",
                        "sk://entry-regression.js",
                        None,
                    )
                    .unwrap();
                super::observe_entry(rt, promise).unwrap();
                super::crash_window::entry_booting();
                assert_eq!(
                    ctx.global_get("entryHandled").unwrap().as_bool(),
                    Some(true)
                );
                assert!(rt.drain_errors().is_empty());
            });
        });
    }

    #[test]
    fn boot_microtask_styles_are_computed_before_any_frame_pump() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|runtime| {
                sk_tree::install(runtime);
                runtime.eval(
                    "globalThis.__startupRoot = __sk_create_root(); \
                     globalThis.__startupNode = __sk_create_element(__sk_intern('button')); \
                     __sk_insert(__startupNode, __startupRoot, 0); \
                     __sk_set_style(__startupNode, __sk_intern('opacity'), '0.25'); \
                     queueMicrotask(() => __sk_set_style(__startupNode, __sk_intern('opacity'), '0.75'));",
                    "sk://startup-regression.js",
                ).expect("queue the mount/load microtask through the native DOM bridge");
                super::commit_boot_tree(runtime);
                let node = runtime
                    .ctx()
                    .global_get("__startupNode")
                    .unwrap()
                    .as_number()
                    .unwrap() as u32;
                // Reads existing computed state without forcing the cascade (getComputedStyle would flush it).
                let styles = sk_tree::devtools::computed_styles(node)
                    .expect("boot writes must already be cascaded");
                let base = &styles.iter().find(|(name, _)| *name == "base").unwrap().1;
                assert!(
                    base.contains("0.75"),
                    "the first draw must not await pump_frame to cascade boot opacity: {base}"
                );
            })
        });
    }
}
