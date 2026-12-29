use gpui::App;
use gpui_platform::application;
#[cfg(feature = "webgpu")]
use sk_runtime::redjs::trim;
use sk_runtime::JsRuntime;

use crate::{
    boot_mode, crash_report, effects_prewarm, embed, fault, gpu_setup, graphics, isolator, js, jsc,
    json, logger, main_window, memory, notifications, owner, payload, perf, resource_loader,
    shutdown, slot, stdlib, text_rendering, wheel_scroll, window,
};

/// Routes GPUI resource loads through the host network stack.
fn install_resource_loader(app: gpui::Application) -> gpui::Application {
    app.with_resource_loader(std::sync::Arc::new(
        resource_loader::RedjsResourceLoader::new(),
    ))
}

/// The host exe's `main`: this process IS the app.
pub fn run_exe() {
    run_host(false);
}

/// Entry point for the SDK binary, which may replace its own process image during startup.
#[doc(hidden)]
pub fn run_standalone_exe() {
    run_host(true);
}

fn run_host(standalone: bool) {
    #[cfg(sk_devtools)]
    let process_ns = sk_tree::surface::monotonic_ns();
    isolator::run_helper_if_requested();
    #[cfg(sk_aot_kernels)]
    crate::native_aot::kernels::answer_query();
    // The one parse of the command line; consumers never read `std::env::args()`.
    let args = sk_desktop::args::process();
    #[cfg(sk_devtools)]
    if args.host.devtools {
        crate::inspector::start_timing(process_ns, args.host.devtools_open_ns);
        logger::install();
        crate::inspector::run();
        return;
    }
    // `sk build`'s host check: a bare host prints one JSON line and exits. A packaged exe's argv belongs to its app.
    if args.host.host_info && !payload::embedded_present() {
        println!("{}", payload::host_info_json());
        return;
    }
    // A bare host has no native modules: nothing to declare.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == embed::HOST_TYPES_FLAG)
        && !payload::embedded_present()
    {
        return;
    }
    slot::init(&args.host);
    memory::apply(standalone);
    #[cfg(all(target_os = "macos", not(feature = "prod")))]
    crate::responsible::claim();
    fault::install();
    owner::watch();
    {
        let launch_cfg = boot_mode::launch_config();
        // The instance key is the app's id and storage folder, not the slot.
        #[cfg(not(feature = "prod"))]
        let dev_slot = Some(slot::dir());
        #[cfg(feature = "prod")]
        let dev_slot = None;
        let build_name = boot_mode::app_name();
        let data_dir = embed::adopt_data_dir_override().unwrap_or_else(|e| {
            eprintln!("[skathi] SK_DATA_DIR: {e}; set it to an absolute folder or unset it");
            std::process::exit(1);
        });
        if let sk_desktop::launch::Outcome::Exit(code) = sk_desktop::launch::start_with_profile(
            args,
            launch_cfg.as_deref(),
            build_name,
            dev_slot,
            !notifications::background_launch(),
            data_dir,
        ) {
            std::process::exit(code);
        }
        sk_desktop::launch::register_declared();
    }
    crash_report::start(true);
    #[cfg(feature = "prod")]
    crate::prod::require_payload();
    run_app();
    // Ends the process without the C runtime's exit path.
    shutdown::finish();
}

/// The exe's boot without the process-owned parts: the embedder owns the command line and is the
/// instance; the end is reported rather than taken.
pub(crate) fn run_embedded() {
    #[cfg(all(feature = "c_api", not(feature = "prod")))]
    owner::watch();
    let args = sk_desktop::args::process();
    if !embed::desktop_launch_prepared() {
        let _ = sk_desktop::launch::start_with_activation(
            args,
            None,
            boot_mode::app_name(),
            None,
            !notifications::background_launch(),
        );
    }
    crash_report::start(false);
    run_app();
    shutdown::finish();
}

fn run_app() {
    // Before anything gpui does, so the renderer's boot messages are visible.
    logger::install();
    gpui::RenderShaders::for_host();
    notifications::initialize();
    graphics::configure();
    perf::boot();
    text_rendering::apply();
    gpu_setup::choose_adapter();
    #[cfg(sk_devtools)]
    if crate::heapcount::on() {
        sk_tree::perf::set_live_bytes_probe(|| crate::heapcount::snapshot().map(|s| s.0));
        sk_tree::devtools::set_image_tracking(true);
    }
    // The primary window owns the JS pump; closing it ends the host on every OS (AppKit otherwise keeps a windowless app running).
    let app =
        install_resource_loader(application()).with_quit_mode(gpui::QuitMode::LastWindowClosed);
    // The show is queued, never applied inside AppKit's callback.
    #[cfg(target_os = "macos")]
    app.on_reopen(|_| embed::reopen());
    #[cfg(target_os = "macos")]
    app.on_open_urls(embed::open_urls);
    #[cfg(feature = "prod")]
    if payload::get().is_some() {
        payload::install_effects();
    }
    let app = app.with_assets(payload::GpuiAssets);
    app.run(start);
}

fn start(cx: &mut App) {
    #[cfg(target_os = "linux")]
    notifications::set_display(cx.compositor_name());
    #[cfg(target_os = "macos")]
    shutdown::observe_appkit_termination();
    #[cfg(target_os = "macos")]
    graphics::observe_metal_device_loss(cx);
    #[cfg(all(sk_devtools, any(feature = "no-jit", feature = "mini")))]
    let devtools_available = crate::prod::devtools_allowed();
    #[cfg(all(sk_devtools, not(any(feature = "no-jit", feature = "mini"))))]
    let devtools_available = true;
    sk_elements::init(cx);
    publish_app_root();
    install_lifecycle_hooks(
        cx,
        #[cfg(sk_devtools)]
        devtools_available,
    );
    // Before the runtime exists so the log ring records the first advisory.
    #[cfg(sk_devtools)]
    if devtools_available {
        crate::devtools::arm();
    }

    // The window config is read before `open_window` (creation-time-only options need it to
    // avoid a flash) and before the JS runtime (`"devtools": false` must be answered before a port is bound).
    let window_json = boot_mode::window_config();
    // The HTTP cache cap rides in the same block; read before it is consumed.
    #[cfg(feature = "storages")]
    let http_cache_mb = resource_loader::cache_mb(window_json.as_deref());
    sk_tree::color_picker::use_system_dialog(system_color_picker(window_json.as_deref()));
    wheel_scroll::apply(window_json.as_deref());
    effects_prewarm::apply(window_json.as_deref());
    embed::elements::check_list(window_json.as_deref());
    let cfg = window::load_config(window_json);

    // Before `JsRuntime::init` so the bundle's first line sees the settled state.
    #[cfg(sk_devtools)]
    if devtools_available {
        crate::devtools::boot(
            window::devtools_config_enabled(),
            boot_mode::devtools_published(),
        );
    }

    // Seeded before `JsRuntime::init` so the first `navigator.onLine` read queues no event.
    #[cfg(feature = "network")]
    sk_desktop::network::install();
    #[cfg(all(feature = "power", target_os = "linux"))]
    gpui_platform::on_wayland_surface(sk_desktop::power::register_window);
    #[cfg(target_os = "linux")]
    sk_desktop::touch::install(Some(gpui_platform::linux_max_touch_points));
    #[cfg(target_os = "windows")]
    sk_desktop::touch::install(Some(gpui_platform_windows::max_touch_points));
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    sk_desktop::touch::install(None);

    #[cfg(feature = "native-aot")]
    if let Err(summary) = crate::native_aot::prepare() {
        eprintln!("[native-aot] {summary}");
        let embedded =
            payload::get().is_some_and(|l| matches!(l.source, payload::Source::Embedder(_)));
        if !embedded {
            payload::message_box(&summary);
            std::process::exit(3);
        }
        embed::finished(false, summary);
        cx.quit();
        return;
    }
    let setup_result = jsc::install(
        cx,
        &cfg,
        #[cfg(feature = "storages")]
        http_cache_mb,
        #[cfg(sk_devtools)]
        devtools_available,
    );
    if let Err(error) = setup_result {
        let summary = format!("host setup failed: {error}");
        eprintln!("[embed] {summary}");
        embed::finished(false, summary);
        cx.quit();
        return;
    }

    main_window::open(
        cx,
        cfg,
        #[cfg(sk_devtools)]
        devtools_available,
    );
}

fn install_lifecycle_hooks(cx: &mut App, #[cfg(sk_devtools)] devtools_available: bool) {
    // First quit hook (they run in order): a quit no accepted close announced, such as the
    // session ending, hides the windows and arms the deadline; `pagehide` runs before storage flushes.
    std::mem::forget(cx.on_app_quit(|_| {
        sk_tree::surface_app_closed();
        window::cancel_startup_reveal();
        shutdown::begin("quit");
        window::page_hide();
        stdlib::end_diagnostics_session();
        std::future::ready(())
    }));
    std::mem::forget(cx.on_app_quit(|_| {
        JsRuntime::try_with(|runtime| js::shutdown(runtime.ctx()));
        std::future::ready(())
    }));
    close_iframes_on_quit(cx);
    #[cfg(feature = "process")]
    std::mem::forget(cx.on_app_quit(|_| {
        shutdown::step("process", stdlib::end_processes);
        std::future::ready(())
    }));
    // Before any text field's interceptor, so Escape leaves a pointer lock ahead of them all.
    std::mem::forget(cx.intercept_keystrokes(sk_tree::pointer_lock_intercept_escape));
    #[cfg(sk_devtools)]
    if devtools_available {
        crate::inspector::install_hotkey(cx);
        // A debugger must not outlive its subject (the child also watches us, for a crash).
        std::mem::forget(cx.on_app_quit(|_| {
            shutdown::step("inspector", crate::inspector::close_child);
            std::future::ready(())
        }));
    }
    // So a final-frame `Set-Cookie` or `pagehide` `setItem` reaches disk.
    #[cfg(feature = "storages")]
    std::mem::forget(cx.on_app_quit(|_| {
        shutdown::step("storage", || {
            if let Err(e) = sk_storage::flush() {
                eprintln!("[storage] localStorage: the last change was not written: {e}");
            }
            if let Err(e) = sk_storage::cookies::flush() {
                eprintln!("[storage] cookies: the last change was not written: {e}");
            }
        });
        shutdown::step(
            "http-cache",
            sk_runtime::redjs::webapi::http::cache::uninstall,
        );
        std::future::ready(())
    }));
    #[cfg(feature = "webgpu")]
    std::mem::forget(cx.on_app_quit(|_| {
        trim::when::<{ trim::WEB_GPU.id }>(|| {
            shutdown::step(
                "gpu-pipeline-cache",
                sk_runtime::redjs_webgpu::pipeline_cache::flush,
            );
        });
        std::future::ready(())
    }));
    // Synchronous: gpui gives quit futures only 200 ms.
    #[cfg(feature = "indexeddb")]
    std::mem::forget(cx.on_app_quit(|_| {
        let t = std::time::Instant::now();
        let done = shutdown::step("indexeddb", || sk_runtime::redjs::ffi::redjs_idb_shutdown(2_000));
        if done == 0 {
            eprintln!(
                "[sk] IndexedDB did not finish closing within {} ms; the next start recovers from its WAL",
                t.elapsed().as_millis()
            );
        }
        std::future::ready(())
    }));
    shutdown::install_test_delay(cx);
    // Last: it takes only what the hooks before it left of the deadline.
    std::mem::forget(cx.on_app_quit(|_| {
        shutdown::step("diagnostics", stdlib::flush_diagnostics);
        std::future::ready(())
    }));
}

/// Closes every `<iframe>` document on quit, so no browser process outlives the app.
fn close_iframes_on_quit(cx: &mut App) {
    std::mem::forget(cx.on_app_quit(|_| {
        sk_tree::iframe::shutdown();
        sk_tree::layer::shutdown();
        std::future::ready(())
    }));
}

/// Resolve relative image sources against the packaged assets, `SK_APP_ROOT` or the dev manifest.
fn publish_app_root() {
    #[cfg(feature = "prod")]
    if crate::prod::publish_asset_store() {
        return;
    }
    if let Some(dir) = std::env::var_os("SK_APP_ROOT") {
        if !dir.is_empty() {
            sk_tree::set_asset_base(std::path::PathBuf::from(dir));
        }
    }
}

/// `sk.config.json`'s `"colorPicker": "system"`: `<input type=color>` opens the OS dialog.
fn system_color_picker(window_json: Option<&str>) -> bool {
    window_json
        .and_then(json::parse)
        .is_some_and(|w| w.get("colorPicker").and_then(json::Json::as_str) == Some("system"))
}
