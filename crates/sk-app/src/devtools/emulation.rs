//! Settings → Emulation: media features, the window's size and pixel ratio, and a slower main thread,
//! each held for the connection that asked for it last and undone when that closes, like the
//! keep-awake hold.

use super::hold::Hold;
use gpui::{px, size, Window};
use sk_devtools_proto::reply::{Emulation, Viewport};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Weak;

/// The CPU slowdown in hundredths; read by the frame loop on the main thread.
static CPU: AtomicU32 = AtomicU32::new(100);

#[derive(Clone, Copy, PartialEq)]
enum Held {
    Cpu,
    Frame,
    Media(&'static str),
    Size,
    Ratio,
    Forced,
}

#[derive(Default)]
struct State {
    holds: Vec<(Held, Hold)>,
    /// The window and its content size before the first emulated one.
    resized: Option<(u64, gpui::Size<gpui::Pixels>)>,
    /// How far each frame moves the animations on, in ms.
    frame: Option<f64>,
    /// The size asked for; the window takes it a frame or more later.
    size: Option<(f32, f32)>,
    /// The window drawn at another device pixel ratio.
    scaled: Option<u64>,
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

/// Holds one setting for `connection`; `None` when it is back to its default.
fn hold(held: Held, connection: Option<&Weak<()>>) {
    STATE.with_borrow_mut(|s| {
        s.holds.retain(|(other, _)| *other != held);
        s.holds
            .extend(connection.map(|connection| (held, Hold::of(connection))));
    });
}

/// A forced state is held for `connection` like the rest.
pub(super) fn note_forced(connection: &Weak<()>) {
    hold(Held::Forced, Some(connection));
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
        release(host, |_| true);
        if STATE.with_borrow(|s| s.scaled.is_some()) {
            return Err(NOT_RESTORED.into());
        }
        return Ok(snapshot(host));
    }
    if args.cpu.is_some_and(|cpu| !(1. ..=20.).contains(&cpu)) {
        return Err("cpu takes a slowdown factor from 1 to 20".into());
    }
    if args
        .frame
        .is_some_and(|frame| frame != 0. && !(1. ..=1000.).contains(&frame))
    {
        return Err("frame takes 1 to 1000 ms, or 0 to follow the clock".into());
    }
    let resize = match (args.width, args.height) {
        (Some(w), Some(h)) if w == 0. && h == 0. => Some(None),
        (Some(w), Some(h)) => {
            if !(100. ..=8192.).contains(&w) || !(100. ..=8192.).contains(&h) {
                return Err("width and height take 100 to 8192 CSS px".into());
            }
            Some(Some(size(px(w as f32), px(h as f32))))
        }
        (None, None) => None,
        _ => return Err("a size needs both `width` and `height`".into()),
    };
    let dpr = args.dpr.map(|dpr| (dpr != 0.).then_some(dpr as f32));
    if let Some(Some(dpr)) = dpr {
        let asked = resize.and_then(|asked| {
            asked.or_else(|| STATE.with(|s| s.borrow().resized.map(|(_, original)| original)))
        });
        check_dpr(host, dpr, asked)?;
    }
    if let Some(cpu) = args.cpu {
        CPU.store((cpu * 100.).round() as u32, Ordering::Relaxed);
        hold(Held::Cpu, (cpu != 1.).then_some(connection));
    }
    if let Some(feature) = args.feature.as_deref() {
        let value = args.value.as_deref().unwrap_or("system");
        crate::media_preferences::command(feature, value).map_err(str::to_owned)?;
        let feature = MEDIA
            .iter()
            .copied()
            .find(|f| *f == feature)
            .unwrap_or("prefers-color-scheme");
        hold(
            Held::Media(feature),
            (value != "system").then_some(connection),
        );
    }
    match resize {
        Some(None) => {
            restore_size(host);
            hold(Held::Size, None);
        }
        Some(Some(asked)) => {
            host.target(|window, _| {
                let id = window_id(window);
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if s.resized.is_none_or(|(w, _)| w != id) {
                        s.resized = Some((id, window.viewport_size()));
                    }
                    s.size = Some((asked.width.into(), asked.height.into()));
                });
                window.resize(asked);
            })
            .ok_or("the target window is unavailable")?;
            hold(Held::Size, Some(connection));
        }
        None => {}
    }
    if let Some(dpr) = dpr {
        set_dpr(host, dpr)?;
        hold(Held::Ratio, dpr.map(|_| connection));
    }
    if let Some(frame) = args.frame {
        let frame = (frame != 0.).then_some(frame);
        step_frames(frame);
        hold(Held::Frame, frame.map(|_| connection));
    }
    Ok(snapshot(host))
}

fn step_frames(ms: Option<f64>) {
    STATE.with_borrow_mut(|s| s.frame = ms);
    sk_tree::motion_clock::set_step(ms.map(|ms| std::time::Duration::from_secs_f64(ms / 1000.)));
}

fn restore_size(host: &mut super::Host<'_>) {
    let resized = STATE.with_borrow_mut(|s| {
        s.size = None;
        s.resized.take()
    });
    if let Some((id, original)) = resized {
        host.window(id, |window, _| window.resize(original));
    }
}

const NOT_RESTORED: &str = "the window could not go back to the display's ratio; try again";
const DPR_SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

/// Refuses a ratio the window cannot be drawn at, at the size `asked` with it or else its own.
fn check_dpr(
    host: &mut super::Host<'_>,
    dpr: f32,
    asked: Option<gpui::Size<gpui::Pixels>>,
) -> Result<(), String> {
    if !DPR_SUPPORTED {
        return Err("the device pixel ratio cannot be overridden on this platform".into());
    }
    if !(0.25..=5.).contains(&dpr) {
        return Err("dpr takes a ratio from 0.25 to 5, or 0 for the display's own".into());
    }
    let viewport = host
        .target(|window, _| window.viewport_size())
        .ok_or("the target window is unavailable")?;
    let largest = gpui::vn_render_scale(dpr, asked.unwrap_or(viewport));
    if largest < dpr {
        return Err(format!(
            "the window is too large for a ratio of {dpr}: at its size the largest is {:.2}",
            (largest * 100.).floor() / 100.
        ));
    }
    Ok(())
}

/// False, with the window still tracked, if it stays at the overridden ratio.
fn restore_dpr(host: &mut super::Host<'_>) -> bool {
    let Some(id) = STATE.with_borrow(|s| s.scaled) else {
        return true;
    };
    let done = scale_window(host, id, None) != Some(false);
    if done {
        STATE.with_borrow_mut(|s| s.scaled = None);
    }
    done
}

fn set_dpr(host: &mut super::Host<'_>, dpr: Option<f32>) -> Result<(), String> {
    let Some(dpr) = dpr else {
        return restore_dpr(host)
            .then_some(())
            .ok_or_else(|| NOT_RESTORED.into());
    };
    let id = host
        .target(|window, _| window_id(window))
        .ok_or("the target window is unavailable")?;
    if STATE.with_borrow(|s| s.scaled.is_some_and(|other| other != id)) && !restore_dpr(host) {
        return Err(NOT_RESTORED.into());
    }
    if scale_window(host, id, Some(dpr)) != Some(true) {
        return Err("the window cannot be drawn at that ratio; try a smaller one".into());
    }
    STATE.with_borrow_mut(|s| s.scaled = Some(id));
    Ok(())
}

/// Sets the ratio of a window and of the popups that hang from it: whether it took it, `None` for a
/// window that is gone. A popup that stays at an overridden ratio counts as its owner staying there.
fn scale_window(host: &mut super::Host<'_>, id: u64, dpr: Option<f32>) -> Option<bool> {
    let mut done = host.window(id, |window, _| window.vn_set_scale_override(dpr));
    if done == Some(true) {
        let popups = sk_tree::popup_windows();
        let mut owners = vec![id];
        while let Some(owner) = owners.pop() {
            for (popup, _, _) in popups.iter().filter(|p| p.1 == owner && p.0 != owner) {
                let took = host.window(*popup, |window, _| window.vn_set_scale_override(dpr));
                if took == Some(false) && dpr.is_none() {
                    done = Some(false);
                }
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
        frame: STATE.with_borrow(|s| s.frame),
        media: crate::media_preferences::overrides()
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    }
}

/// Undoes what a connection held once it is gone.
pub(super) fn sweep(host: &mut super::Host<'_>) {
    release(host, Hold::ended);
}

/// Undoes what the holds `of` picks are for. A ratio that stays keeps its hold, for the next try.
fn release(host: &mut super::Host<'_>, of: impl Fn(&Hold) -> bool) {
    let held: Vec<Held> = STATE.with_borrow(|s| {
        let held = s.holds.iter().filter(|(_, hold)| of(hold));
        held.map(|(held, _)| *held).collect()
    });
    for held in held {
        match held {
            Held::Cpu => CPU.store(100, Ordering::Relaxed),
            Held::Frame => step_frames(None),
            Held::Media(feature) => {
                let _ = crate::media_preferences::command(feature, "system");
            }
            Held::Size => restore_size(host),
            Held::Ratio => {
                if !restore_dpr(host) {
                    continue;
                }
            }
            Held::Forced => sk_tree::devtools::edit::clear_forced(),
        }
        hold(held, None);
        host.target(|window, _| window.refresh());
    }
}
