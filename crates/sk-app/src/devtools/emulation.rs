//! Settings → Emulation: media features, the window's size and pixel ratio, and a slower main thread,
//! held for the connection that asked and undone when it closes, like the keep-awake hold.

use gpui::{px, size, Window};
use sk_devtools_proto::reply::{Emulation, Viewport};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Weak;

/// The CPU slowdown in hundredths; read by the frame loop on the main thread.
static CPU: AtomicU32 = AtomicU32::new(100);

#[derive(Default)]
struct State {
    owner: Option<Weak<()>>,
    /// The window and its content size before the first emulated one.
    resized: Option<(u64, gpui::Size<gpui::Pixels>)>,
    /// The size asked for; the window takes it a frame or more later.
    size: Option<(f32, f32)>,
    /// The window drawn at another device pixel ratio.
    scaled: Option<u64>,
    media: Vec<&'static str>,
    forced: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn cpu_factor() -> f64 {
    f64::from(CPU.load(Ordering::Relaxed)) / 100.
}

/// Sleeps off the extra time `spent` would have taken on a CPU `cpu_factor` times slower.
pub fn stretch(spent: std::time::Duration) {
    let factor = cpu_factor();
    if factor > 1. {
        let extra = spent
            .mul_f64(factor - 1.)
            .min(std::time::Duration::from_millis(250));
        std::thread::sleep(extra);
    }
}

fn own(connection: &Weak<()>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.owner.as_ref().is_none_or(|o| o.strong_count() == 0) {
            s.owner = Some(connection.clone());
        }
    });
}

/// A forced state is held for `connection` and released with the rest.
pub(super) fn note_forced(connection: &Weak<()>) {
    own(connection);
    STATE.with(|s| s.borrow_mut().forced = true);
}

fn window_id(window: &Window) -> u64 {
    window.window_handle().window_id().as_u64()
}

pub(super) fn command(
    host: &mut super::Host<'_>,
    args: super::request::Emulate,
    connection: &Weak<()>,
) -> Result<Emulation, String> {
    if args.reset == Some(true) {
        reset(host);
        return Ok(snapshot(host));
    }
    own(connection);
    if let Some(cpu) = args.cpu {
        if !(1. ..=20.).contains(&cpu) {
            return Err("cpu takes a slowdown factor from 1 to 20".into());
        }
        CPU.store((cpu * 100.).round() as u32, Ordering::Relaxed);
    }
    if let Some(feature) = args.feature.as_deref() {
        let value = args.value.as_deref().unwrap_or("system");
        crate::media_preferences::command(feature, value).map_err(str::to_owned)?;
        let feature = MEDIA
            .iter()
            .copied()
            .find(|f| *f == feature)
            .unwrap_or("prefers-color-scheme");
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.media.retain(|f| *f != feature);
            if value != "system" {
                s.media.push(feature);
            }
        });
    }
    match (args.width, args.height) {
        (Some(w), Some(h)) if w == 0. && h == 0. => {
            STATE.with(|s| s.borrow_mut().size = None);
            if let Some((id, original)) = STATE.with(|s| s.borrow_mut().resized.take()) {
                host.window(id, |window, _| window.resize(original));
            }
        }
        (Some(w), Some(h)) => {
            if !(100. ..=8192.).contains(&w) || !(100. ..=8192.).contains(&h) {
                return Err("width and height take 100 to 8192 CSS px".into());
            }
            host.target(|window, _| {
                let id = window_id(window);
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if s.resized.is_none_or(|(w, _)| w != id) {
                        s.resized = Some((id, window.viewport_size()));
                    }
                    s.size = Some((w as f32, h as f32));
                });
                window.resize(size(px(w as f32), px(h as f32)));
            })
            .ok_or("the target window is unavailable")?;
        }
        (None, None) => {}
        _ => return Err("a size needs both `width` and `height`".into()),
    }
    if let Some(dpr) = args.dpr {
        set_dpr(host, (dpr != 0.).then_some(dpr as f32))?;
    }
    Ok(snapshot(host))
}

const DPR_SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));
/// The largest side of a window's surface, device px.
const MAX_SURFACE: f32 = 16384.;

fn set_dpr(host: &mut super::Host<'_>, dpr: Option<f32>) -> Result<(), String> {
    let Some(dpr) = dpr else {
        if let Some(id) = STATE.with(|s| s.borrow_mut().scaled.take()) {
            scale_window(host, id, None);
        }
        return Ok(());
    };
    if !DPR_SUPPORTED {
        return Err("the device pixel ratio cannot be overridden on this platform".into());
    }
    if !(0.25..=5.).contains(&dpr) {
        return Err("dpr takes a ratio from 0.25 to 5, or 0 for the display's own".into());
    }
    let (id, viewport) = host
        .target(|window, _| (window_id(window), window.viewport_size()))
        .ok_or("the target window is unavailable")?;
    let side = f32::from(viewport.width.max(viewport.height));
    if side * dpr > MAX_SURFACE {
        return Err(format!(
            "the window is too large for a ratio of {dpr}: at its size the largest is {:.2}",
            (MAX_SURFACE / side * 100.).floor() / 100.
        ));
    }
    let before = STATE.with(|s| s.borrow_mut().scaled.replace(id));
    if let Some(other) = before.filter(|w| *w != id) {
        scale_window(host, other, None);
    }
    if !scale_window(host, id, Some(dpr)) {
        STATE.with(|s| s.borrow_mut().scaled = before.filter(|w| *w == id));
        return Err("the window cannot be drawn at that ratio; try a smaller one".into());
    }
    Ok(())
}

/// Sets the ratio of a window and of the popups that hang from it.
fn scale_window(host: &mut super::Host<'_>, id: u64, dpr: Option<f32>) -> bool {
    let done = host
        .window(id, |window, _| window.vn_set_scale_override(dpr))
        .unwrap_or(false);
    if done {
        let popups = sk_tree::popup_windows();
        let mut owners = vec![id];
        while let Some(owner) = owners.pop() {
            for (popup, _, _) in popups.iter().filter(|p| p.1 == owner && p.0 != owner) {
                host.window(*popup, |window, _| window.vn_set_scale_override(dpr));
                owners.push(*popup);
            }
        }
    }
    done
}

const MEDIA: [&str; 7] = [
    "prefers-color-scheme",
    "prefers-reduced-motion",
    "prefers-contrast",
    "forced-colors",
    "inverted-colors",
    "orientation",
    "scripting",
];

fn snapshot(host: &mut super::Host<'_>) -> Emulation {
    let (viewport, dpr, display_dpr) = host
        .target(|window, _| {
            (
                window.viewport_size(),
                window.scale_factor(),
                window
                    .vn_scale_override()
                    .map(|_| window.vn_display_scale_factor()),
            )
        })
        .unwrap_or_default();
    let asked = STATE.with(|s| s.borrow().size);
    let (width, height) = asked.unwrap_or((f32::from(viewport.width), f32::from(viewport.height)));
    let resized_from = STATE.with(|s| {
        s.borrow().resized.map(|(_, size)| Viewport {
            w: f32::from(size.width),
            h: f32::from(size.height),
        })
    });
    Emulation {
        width,
        height,
        resized_from,
        dpr: (DPR_SUPPORTED && dpr > 0.).then_some(dpr),
        display_dpr,
        cpu: cpu_factor(),
        media: crate::media_preferences::overrides()
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    }
}

/// Undoes what the inspector holds once its connection is gone.
pub(super) fn sweep(host: &mut super::Host<'_>) {
    let gone = STATE.with(|s| {
        s.borrow()
            .owner
            .as_ref()
            .is_some_and(|o| o.strong_count() == 0)
    });
    if gone {
        reset(host);
    }
}

fn reset(host: &mut super::Host<'_>) {
    let state = STATE.with(|s| std::mem::take(&mut *s.borrow_mut()));
    CPU.store(100, Ordering::Relaxed);
    for feature in state.media {
        let _ = crate::media_preferences::command(feature, "system");
    }
    if state.forced {
        sk_tree::devtools::edit::clear_forced();
    }
    if let Some((id, original)) = state.resized {
        host.window(id, |window, _| window.resize(original));
    }
    if let Some(id) = state.scaled {
        scale_window(host, id, None);
    }
    host.target(|window, _| window.refresh());
}
