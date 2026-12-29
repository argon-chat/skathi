#[cfg(target_os = "windows")]
use crate::popout_win;
use crate::{
    background, dialogs, embed, graphics, jsc, notifications, placement, popout, pump_frame, quiet,
    refresh_main, shell, shutdown, window, MAIN_WINDOW,
};
use gpui::{px, size, App, TitlebarOptions, WindowBounds, WindowOptions};
use std::cell::RefCell;

pub(crate) fn open(
    cx: &mut App,
    cfg: window::Config,
    #[cfg(sk_devtools)] devtools_available: bool,
) {
    let (bounds, display_id) = placement::initial_bounds(&cfg, cx);
    let notification_launch = notifications::background_launch();
    let startup_visible = embed::visible() && !notification_launch;
    let startup_focus = !notification_launch && !quiet::never_focus() && embed::activates();
    if startup_visible {
        window::begin_startup_reveal();
    }
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            window_background: cfg.backdrop.to_gpui(),
            titlebar: Some(TitlebarOptions {
                title: Some(cfg.title.clone().into()),
                // The chrome-mode switch (`!hide_title_bar` adds `WS_CAPTION`): creation-time only.
                appears_transparent: cfg.title_bar_style == window::TitleBarStyle::Hidden,
                traffic_light_position: window::traffic_light_position(
                    cfg.title_bar_style == window::TitleBarStyle::Hidden,
                    cfg.title_bar_height,
                ),
                ..Default::default()
            }),
            is_resizable: cfg.resizable,
            is_minimizable: cfg.minimizable,
            // macOS: the app's `window-drag` regions move the window, not AppKit's title-bar band.
            app_owns_titlebar_drag: cfg.title_bar_style == window::TitleBarStyle::Hidden,
            window_min_size: match (cfg.min_width, cfg.min_height) {
                (None, None) => None,
                (w, h) => Some(size(px(w.unwrap_or(0.0)), px(h.unwrap_or(0.0)))),
            },
            // The armed pump must not opt the window into the 33 ms unfocused throttle (JS timers would coarsen).
            inactive_frame_interval: None,
            low_latency_surface: cfg.low_latency_surface,
            show: false,
            focus: startup_focus,
            #[cfg(target_os = "linux")]
            window_decorations: Some(gpui::WindowDecorations::Client),
            #[cfg(target_os = "linux")]
            app_id: embed::desktop_id()
                .or_else(|| sk_desktop::launch::identity().map(|i| i.id.clone())),
            ..Default::default()
        },
        move |window, cx| {
            if std::env::var_os("SK_RETAINED_LAYOUT").as_deref() != Some(std::ffi::OsStr::new("0"))
            {
                window.vn_enable_retained_layout();
            }
            // Before the first frame is presented, so a test host is never seen in front.
            quiet::send_to_back(window);
            graphics::publish_video_device();
            let shell = shell::attach(cx);
            window::init(&cfg, window, cx);
            #[cfg(target_os = "macos")]
            crate::app_menu::install(cx, &cfg.title);
            // The pipe thread raises it directly: the foreground grant is short-lived.
            if let Some(hwnd) = window::capture_hwnd(window) {
                sk_desktop::launch::set_window(hwnd);
            }
            // `close-requested` and `beforeunload`: a synchronous boolean.
            window.on_window_should_close(cx, |window, cx| {
                let closing = window::should_close();
                if closing {
                    window::cancel_startup_reveal();
                    shutdown::begin("a close request (WM_CLOSE)");
                }
                // A pop-out left open would be a live window with no JS clock.
                if closing && popout::count() > 0 {
                    sk_tree::log::record(
                        "window",
                        format!(
                            "[window] the primary window is closing — taking {} pop-out(s) \
                             with it",
                            popout::count()
                        ),
                    );
                    popout::close_all(cx);
                }
                // A file dialog owned by this window outlives a close request by its own 100 ms timer.
                closing && dialogs::may_close_now(window.window_handle(), cx)
            });
            window.on_next_frame(pump_frame);
            shell
        },
    );
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(move |cx| {
            let handle = match opened {
                Ok(handle) => handle,
                Err(error) => {
                    let summary = format!("main window creation failed: {error}");
                    eprintln!("[embed] {summary}");
                    embed::finished(false, summary);
                    window::cancel_startup_reveal();
                    cx.quit();
                    return;
                }
            };
            MAIN_WINDOW.with(|w| w.set(Some(handle.into())));
            #[cfg(sk_devtools)]
            if devtools_available {
                crate::devtools::install_reader(cx);
            }
            if let Err(error) = jsc::install_embedder() {
                let summary = format!("host setup failed: {error}");
                eprintln!("[embed] {summary}");
                embed::finished(false, summary);
                cx.quit();
                return;
            }
            background::start(cx);
            #[cfg(target_os = "windows")]
            sk_runtime::frames::set_waker(|| {
                gpui_platform_windows::wake_frames();
                background::poke();
            });

            // Before any JS: the bundle's `onMounted` needs layout reads.
            sk_tree::set_sync_layout(shell::sync_layout);
            install_fonts(cx);
            jsc::boot(cx);
            refresh_main(cx);
            reveal(cx, notification_launch, startup_visible, startup_focus);
            embed::ready();
        });
    })
    .detach();
}

fn install_fonts(cx: &mut App) {
    let text_system = cx.text_system().clone();
    sk_css::set_font_source(move || text_system.all_font_names());
    let decoration_system = cx.text_system().clone();
    sk_css::set_underline_thickness_source(move |font, size| {
        f32::from(
            decoration_system
                .underline_thickness(decoration_system.resolve_font(font), gpui::px(size)),
        )
    });
    let aspect_system = cx.text_system().clone();
    sk_css::set_font_aspect_source(move |font, aspect| {
        aspect_system.font_aspect(aspect_system.resolve_font(font), aspect)
    });
    let line_system = cx.text_system().clone();
    sk_css::set_normal_line_height_source(move |font, size, metrics, adjust| {
        let used = line_system.adjusted_font_size(font, gpui::px(size), adjust);
        f32::from(line_system.normal_line_height_with(font, used, metrics))
    });
    let metric_system = cx.text_system().clone();
    let metric_text = RefCell::new((0usize, gpui::WindowTextSystem::new(metric_system.clone())));
    sk_css::set_font_metric_source(move |font, size| {
        let mut cache = metric_text.borrow_mut();
        let (queries, text) = &mut *cache;
        // This metric-only window is not frame-pumped: bound its line cache.
        if *queries >= 128 {
            *text = gpui::WindowTextSystem::new(metric_system.clone());
            *queries = 0;
        }
        *queries += 1;
        let run = gpui::TextRun {
            len: 1,
            font: font.clone(),
            color: gpui::black(),
            ..Default::default()
        };
        let lines = text
            .shape_text("0".into(), gpui::px(size), &[run], None, None)
            .ok()?;
        let line = lines.first()?;
        let font_id = line.runs().first()?.font_id;
        Some(sk_css::FontRelativeMetrics {
            zero_advance: f32::from(line.size(gpui::px(size)).width),
            x_height: f32::from(text.x_height(font_id, gpui::px(size))),
        })
    });
}

fn reveal(cx: &mut App, notification_launch: bool, startup_visible: bool, startup_focus: bool) {
    // AppKit can deliver the action while the first JS context is starting.
    let notification_launch = notification_launch || notifications::background_launch();
    if notification_launch && startup_visible {
        window::cancel_startup_reveal();
    }
    let startup_visible = startup_visible && !notification_launch;
    let startup_focus = startup_focus && !notification_launch;
    if startup_visible {
        if let Some(handle) = MAIN_WINDOW.with(|w| w.get()) {
            let _ = handle.update(cx, |_, window, cx| {
                window::prepare_startup_reveal(window, cx)
            });
            if window::startup_should_show() {
                #[cfg(target_os = "windows")]
                reveal_startup_window(cx, startup_focus);
                #[cfg(not(target_os = "windows"))]
                let _ = handle.update(cx, |_, window, _| {
                    if !window.show_window(startup_focus, window::startup_should_show, |_| {
                        window::cancel_startup_reveal()
                    }) {
                        window::cancel_startup_reveal();
                    }
                });
            } else {
                window::cancel_startup_reveal();
            }
        }
    }
    // A hidden window has no frame callback to own the boot wave: start its background clock.
    if !startup_visible {
        background::note_frame();
        if !notification_launch {
            reveal_if_unreachable(cx);
        }
    }
    if startup_focus && !notifications::background_launch() {
        cx.activate(true);
    }
}

const HIDDEN_START_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

fn tray_shown() -> bool {
    #[cfg(feature = "tray")]
    return sk_desktop::tray::Tray::app_shown();
    #[cfg(not(feature = "tray"))]
    false
}

/// A hidden start with no tray icon and no shown window after [`HIDDEN_START_GRACE`] shows the
/// window, so a failed tray cannot strand the app.
fn reveal_if_unreachable(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(HIDDEN_START_GRACE).await;
        let _ = cx.update(|_| {
            if shutdown::is_closing() || window::revealed() || tray_shown() {
                return;
            }
            let line = format!(
                "[sk] started hidden, and no tray icon is up after {} s: showing the window so the app can be reached",
                HIDDEN_START_GRACE.as_secs()
            );
            eprintln!("{line}");
            sk_tree::log::record("warn", line);
            window::request_activate();
        });
    })
    .detach();
}

#[cfg(target_os = "windows")]
fn reveal_startup_window(cx: &mut App, activate: bool) {
    let Some(handle) = MAIN_WINDOW.with(|window| window.get()) else {
        window::cancel_startup_reveal();
        return;
    };
    cx.spawn(async move |cx| {
        if shutdown::is_closing() || sk_runtime::bridge::poisoned() {
            window::cancel_startup_reveal();
            return;
        }
        let hwnd = cx.update(|cx| handle.update(cx, |_, window, _| window::capture_hwnd(window)));
        let Ok(Some(hwnd)) = hwnd else {
            window::cancel_startup_reveal();
            return;
        };
        // WM_PAINT takes the App itself, so it must run outside any update.
        popout_win::paint_now(hwnd);
        if shutdown::is_closing() || sk_runtime::bridge::poisoned() {
            window::cancel_startup_reveal();
            return;
        }
        let shown = cx.update(|cx| {
            handle.update(cx, |_, window, _| {
                window.show_window(activate, window::startup_should_show, move |shown| {
                    window::cancel_startup_reveal();
                    if shown {
                        quiet::send_hwnd_to_back(hwnd);
                    }
                    if !shown && !shutdown::is_closing() {
                        eprintln!("[window] the prepared startup window could not be shown");
                    }
                })
            })
        });
        if !matches!(shown, Ok(true)) {
            window::cancel_startup_reveal();
            eprintln!("[window] failed to reveal the prepared startup window");
        }
    })
    .detach();
}
