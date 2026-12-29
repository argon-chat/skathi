#[cfg(sk_devtools)]
use crate::devtools;
use crate::{
    background, boot_mode, crash_window, embed, graphics, idle, js, notify_shell, perf, popout,
    pressure_observer, quiet, reclaim, reload, trimmed, window,
};
use gpui::{App, Window};
#[cfg(feature = "audio")]
use sk_runtime::redjs::trim;
use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_RAF, PUMP_TIMERS};
use sk_runtime::{with_published, JsRuntime, Phase};

thread_local! {
    pub(crate) static FRAME_NO: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static FIRST_WAVE_RELEASED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The first JS wave waits one frame for the first draw, so rAF and `onMounted` timers measure a
/// laid-out tree instead of reading 0. Later waves are never delayed by this.
fn first_wave_waits(window: &mut Window) -> bool {
    if FIRST_WAVE_RELEASED.with(|c| c.get()) {
        return false;
    }
    FIRST_WAVE_RELEASED.with(|c| c.set(true));
    window.refresh();
    true
}

/// The per-frame JS pump: runs before the frame's draw, so `cx.notify()` from a host fn lands in the same frame.
pub(crate) fn pump_frame(window: &mut Window, cx: &mut App) {
    #[cfg(sk_devtools)]
    let _allocation_scope = crate::heapcount::recording::scope("runtime", "frame/pump");
    // A cloaked or occluded window is a hidden page: decline the pump and, by not stamping the
    // frame clock, hand the window to the background tick. Not before the first frame (boot wave).
    let awake = idle::awake();
    if awake {
        window.refresh();
    } else if background::pumped_once() && (window::cloaked() || window::occluded()) {
        window::declined(window, cx);
        window.rest_frames();
        idle::rearm_paced(window, pump_frame, Some(idle::CLOAKED_INTERVAL));
        return;
    }
    #[cfg(windows)]
    sk_tree::latch_surface_frames(window);
    perf::frame();
    background::note_frame();
    if sk_runtime::bridge::poisoned() {
        // No JS after a caught native panic: show the fatal dialog once, do not re-arm.
        crash_window::on_poisoned(cx);
        return;
    }
    crash_window::on_entry_failed(cx);
    if first_wave_waits(window) {
        sk_tree::settle_container_queries(window, cx);
        idle::rearm_unpaced(window, pump_frame);
        return;
    }
    // Before the pump, so what the mousemove handler schedules drains this frame.
    sk_tree::flush_pending_mouse_move(window, cx);
    js_wave(window, cx, Wave::Frame);
    sk_tree::motion_clock::tick();
    window::note_painted_frame();
    after_wave(window, cx);
    #[cfg(sk_devtools)]
    if devtools::busy() {
        idle::note_moved();
    }
    let every_refresh = idle::rearm(
        window,
        pump_frame,
        window::app_focused(cx) || quiet::never_focus(),
    );
    if every_refresh {
        popout::want_frames(cx);
    }
    perf::pump_done();
    // Observers run after layout and before paint, so this draws ahead of gpui's draw. After
    // `pump_done` so that draw stays in gpui's bucket of the frame trace. Container queries settle
    // first: an observer must see the layout their restyle gives.
    sk_tree::settle_container_queries(window, cx);
    sk_tree::update_layout_observers(window, cx);
    // The background tick measures the stall from here, so a slow frame is not mistaken for a parked one.
    background::note_frame();
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wave {
    Frame,
    /// The window draws no frames: no `requestAnimationFrame`, as in a hidden page.
    Background,
}

#[cfg(feature = "audio")]
pub(crate) fn audio_busy(rt: &JsRuntime) -> bool {
    trim::with::<{ trim::WEB_AUDIO.id }, _>(
        || sk_runtime::redjs::webapi::audio::busy(rt.raw()),
        || false,
    )
}

/// One JS wave inside one `Phase::Commit` publication.
pub(crate) fn js_wave(window: &mut Window, cx: &mut App, wave: Wave) {
    let focused = window::app_focused(cx) || quiet::never_focus();
    with_published(window, cx, Phase::Commit, || {
        // HMR before the pump, so what Vue schedules while patching drains this frame.
        if wave == Wave::Frame {
            let n = FRAME_NO.with(|f| {
                let n = f.get().wrapping_add(1);
                f.set(n);
                n
            });
            boot_mode::poll_frame(n);
        }
        #[cfg(not(feature = "prod"))]
        if wave == Wave::Background && !background::between_frames() {
            crate::dev::poll_background();
        }
        reload::pump();
        // Before `rt.pump` so `resize` handlers' DOM mutations drain this frame.
        sk_runtime::with_commit(|window, cx| window::pump(window, cx));
        sk_runtime::runtime::set_frame_budget_ms(window::frame_budget_ms());
        let flags = match wave {
            Wave::Frame => PUMP_TIMERS | PUMP_RAF | PUMP_MICROTASKS,
            Wave::Background => PUMP_TIMERS | PUMP_MICROTASKS,
        };
        JsRuntime::with(|rt| {
            #[cfg(feature = "gamepad")]
            crate::gamepad::pump(rt, focused, !window::page_hidden());
            pressure_observer::deliver(rt, focused && !window::page_hidden());
            let pumped = std::time::Instant::now();
            let stats = rt.pump(flags);
            let elapsed = pumped.elapsed();
            if wave == Wave::Frame {
                let next_work = sk_runtime::redjs::web::next_work_ms(rt.raw());
                #[cfg_attr(not(feature = "audio"), allow(unused_mut))]
                let mut report = idle::Wave::from_stats(&stats, next_work, elapsed);
                #[cfg(feature = "audio")]
                {
                    report.audio = audio_busy(rt);
                }
                idle::note_wave(report);
            }
            #[cfg(sk_devtools)]
            devtools::trace::note_js(elapsed.as_secs_f32() * 1000.0);
            #[cfg(sk_devtools)]
            devtools::emulation::stretch(elapsed);
            for err in rt.drain_errors() {
                eprintln!("[js uncaught] {}\n{}", err.header, err.stack);
                sk_tree::log::record(
                    "error",
                    format!("[js uncaught] {}\n{}", err.header, err.stack),
                );
                if let Some(why) = trimmed::explain(&err.header) {
                    eprintln!("[js uncaught] {why}");
                    sk_tree::log::record("error", why);
                }
            }
            reclaim::after_wave(
                rt,
                focused,
                wave == Wave::Background || window::page_hidden(),
            );
        });
        #[cfg(sk_devtools)]
        // A slow first present can run the background tick before the visible app's first
        // frame. Input and script commands need that frame's layout and focus handlers.
        if FRAME_NO.get() != 0 || window::page_hidden() {
            sk_runtime::with_commit(devtools::pump);
        }
        js::frame();
        JsRuntime::with(|rt| {
            rt.locked(|| {
                sk_permissions::pump();
                sk_desktop::pump();
                embed::pump();
            })
        });
        #[cfg(feature = "mini")]
        crate::mini::after_wave();
        // At most one localStorage file write per frame.
        #[cfg(feature = "storages")]
        sk_storage::pump();
    });
    // A devtools command or a host hook above may have scheduled JS after the pump's report.
    if wave == Wave::Frame {
        let later = JsRuntime::try_with(|rt| {
            let at = sk_runtime::redjs::web::next_work_ms(rt.raw())?;
            let ms = at - sk_runtime::redjs::web::now_ms();
            Some(std::time::Duration::from_secs_f64(ms.max(0.0) / 1000.0))
        });
        idle::note_later_work(later.flatten());
    }
}

/// What follows a JS wave on both clocks. On the background tick the repaint only marks the window dirty.
pub(crate) fn after_wave(window: &mut Window, cx: &mut App) {
    // Media ticks run before the draw so a media element paints this tick's picture. The device
    // check comes first: after a renderer device loss every `<video>` must rebuild before it ticks.
    graphics::publish_video_device();
    let media_moved = sk_tree::frame_tick(window, cx);
    if sk_tree::media_polls() {
        sk_runtime::frames::wake_at(std::time::Instant::now() + idle::MEDIA_POLL);
    }
    let flush = sk_tree::flush_changes_kind();
    let tree_moved = flush != sk_tree::Flush::Unchanged;
    // A hidden page paints no animation. Playing media asks for a draw only via `media_moved`.
    let animating = sk_tree::animating() && !window::page_hidden();
    let moving = animating || media_moved;
    if animating || sk_tree::moves_on() && !window::page_hidden() {
        idle::note_moves_on();
    }
    if flush == sk_tree::Flush::DrawnBySync {
        // A forced layout already drew this tree; with no newer work the notify below is skipped.
        sk_tree::perf::note_sync_tail(!moving);
    }
    let replayed =
        moving && flush == sk_tree::Flush::Unchanged && sk_tree::try_replay(window, media_moved);
    if flush == sk_tree::Flush::Changed || (moving && !replayed) {
        notify_shell(cx);
    }
    if tree_moved || moving {
        // CSS animations alone are not work: an unfocused window paces them.
        if tree_moved || media_moved {
            idle::note_moved();
        } else {
            idle::note_animating();
        }
        // The synchronous layout draws only the primary window.
        popout::notify_all(cx);
    }
    let proxied = sk_tree::take_proxy_redraws();
    if !proxied.is_empty() {
        if proxied.contains(&sk_tree::windows::key(window)) {
            window.refresh();
        }
        popout::notify(cx, &proxied);
    }
    // After the flush, so a socket is never told about a revision the tree has not reached.
    #[cfg(sk_devtools)]
    devtools::broadcast_frame();
}
