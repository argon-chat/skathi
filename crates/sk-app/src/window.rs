//! Window state and chrome: browser-standard getters wired to real window state, `window-drag`,
//! `navigator.windowControlsOverlay` and the `appWindow` extension.
//!
//! [`snapshot`] reads the window once per frame and [`pump`] diffs it into events in a fixed order
//! (resize, visibility, window events). Getters read the published snapshot; mutators queue when no
//! `Phase::Commit` is live.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use gpui::{Window, WindowBackgroundAppearance};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sk_runtime::redjs::api::Value;
use sk_runtime::redjs::webapi::util::read_string;
use sk_runtime::{host_fn, with_commit, JsRuntime};
use sk_tree::context_menu::WindowCorner;

use crate::json::{self, Json};

#[path = "window_app.rs"]
mod app;
#[cfg(target_os = "macos")]
#[path = "window_appearance_mac.rs"]
pub(crate) mod appearance;
#[path = "window_controls.rs"]
mod controls;
#[path = "window_screens.rs"]
mod screens;
#[path = "window_web.rs"]
mod web;

const UNDEF: u64 = 0xa;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleBarStyle {
    /// OS-drawn chrome (`WS_CAPTION`); `window-drag` / `--window-control` are inert.
    Default,
    /// The app draws the titlebar. The default.
    Hidden,
}

/// AppKit's 14px button row is centred in the app's strip (AppKit resets it on fullscreen transitions).
pub(crate) fn traffic_light_position(
    custom_titlebar: bool,
    height: f32,
) -> Option<gpui::Point<gpui::Pixels>> {
    (cfg!(target_os = "macos") && custom_titlebar)
        .then(|| gpui::point(gpui::px(12.0), gpui::px(((height - 14.0) / 2.0).max(0.0))))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    None,
    Mica,
    MicaAlt,
    Acrylic,
    Transparent,
}

impl Backdrop {
    fn from_str(s: &str) -> Option<(Backdrop, Option<&'static str>)> {
        Some(match s {
            "none" | "opaque" => (Backdrop::None, None),
            "mica" => (Backdrop::Mica, None),
            "mica-alt" | "tabbed" => (Backdrop::MicaAlt, None),
            "acrylic" => (Backdrop::Acrylic, None),
            // Windows has one blurred material: `blur` and `acrylic` are the same pixels.
            "blur" => (Backdrop::Acrylic, Some(A20)),
            "transparent" => (Backdrop::Transparent, None),
            _ => return None,
        })
    }

    pub(crate) fn known(name: &str) -> bool {
        Backdrop::from_str(name).is_some()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Backdrop::None => "none",
            Backdrop::Mica => "mica",
            Backdrop::MicaAlt => "mica-alt",
            Backdrop::Acrylic => "acrylic",
            Backdrop::Transparent => "transparent",
        }
    }

    pub fn to_gpui(self) -> WindowBackgroundAppearance {
        match self {
            Backdrop::None => WindowBackgroundAppearance::Opaque,
            // macOS has one system material (behind-window blur).
            #[cfg(target_os = "macos")]
            Backdrop::Mica | Backdrop::MicaAlt | Backdrop::Acrylic => {
                WindowBackgroundAppearance::Blurred
            }
            // gpui's `Blurred` is KDE-only: opaque, reads as `none` ([`effective_backdrop`]).
            #[cfg(target_os = "linux")]
            Backdrop::Mica | Backdrop::MicaAlt | Backdrop::Acrylic => {
                WindowBackgroundAppearance::Opaque
            }
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            Backdrop::Mica => WindowBackgroundAppearance::MicaBackdrop,
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            Backdrop::MicaAlt => WindowBackgroundAppearance::MicaAltBackdrop,
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            Backdrop::Acrylic => WindowBackgroundAppearance::AcrylicBackdrop,
            Backdrop::Transparent => WindowBackgroundAppearance::Transparent,
        }
    }

    /// A `<SkWindow backdrop>` name resolved for this OS; advisories print through [`advise`].
    pub fn parse(name: &str) -> Option<Backdrop> {
        let (want, note) = Backdrop::from_str(name)?;
        if let Some(n) = note {
            advise(n);
        }
        let (resolved, os_note) = want.resolve_for_os();
        if let Some(n) = os_note {
            advise(n);
        }
        Some(resolved)
    }

    fn resolve_for_os(self) -> (Backdrop, Option<&'static str>) {
        let (backdrop, note) = resolve_backdrop(self, has_system_backdrop());
        // The notes name Windows builds.
        (backdrop, note.filter(|_| cfg!(target_os = "windows")))
    }
}

/// DWM draws system backdrops from build 22621; before that Mica advises and falls back to acrylic.
fn resolve_backdrop(b: Backdrop, system_backdrop: bool) -> (Backdrop, Option<&'static str>) {
    match b {
        Backdrop::Mica | Backdrop::MicaAlt if !system_backdrop => (Backdrop::Acrylic, Some(A20B)),
        Backdrop::Acrylic if !system_backdrop => (Backdrop::Acrylic, Some(A20C)),
        other => (other, None),
    }
}

/// Painted under the app on Linux: gpui keeps an alpha channel there for client-side decorations even
/// on an opaque window, so a translucent app background would show the desktop. Mica's base tints.
pub(crate) fn opaque_fill(backdrop: Backdrop, dark: bool) -> Option<gpui::Rgba> {
    if !cfg!(target_os = "linux") || backdrop == Backdrop::Transparent {
        return None;
    }
    Some(gpui::rgb(if dark { 0x202020 } else { 0xf3f3f3 }))
}

/// `appWindow.backdrop`, unless gpui stands in for the material (e.g. macOS fullscreen has no desktop picture to blur).
pub(crate) fn effective_backdrop(b: Backdrop, drawn: bool) -> Backdrop {
    match b {
        Backdrop::Mica | Backdrop::MicaAlt | Backdrop::Acrylic if !drawn => Backdrop::None,
        other => other,
    }
}

/// `appWindow.theme`: drives `prefers-color-scheme` and the windows' dark mode (DWM on Windows,
/// `NSAppearance` on macOS); `System` follows the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    fn from_str(s: &str) -> Option<Theme> {
        Some(match s {
            "system" => Theme::System,
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    fn is_dark(self, os_dark: bool) -> bool {
        match self {
            Theme::System => os_dark,
            Theme::Light => false,
            Theme::Dark => true,
        }
    }
}

const A20: &str = "`backdrop: \"blur\"` resolves to `acrylic` here — Windows has one blurred \
                   material. Use `acrylic` to say so explicitly.";
const A20B: &str = "Mica needs Windows 11 22H2 (build 22621); falling back to `acrylic`, which \
                    is the older accent-policy blur on this Windows.";
const A20C: &str = "`acrylic` before Windows 11 22H2 (build 22621) is the older accent-policy \
                    blur: it has no light or dark tint of its own, and it has known compositor \
                    cost while resizing and dragging. 22H2 and later draw DWM's own acrylic.";

/// `titleBarOverlay`: host-drawn caption buttons for custom chrome.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    /// `None` = transparent.
    pub color: Option<u32>,
    /// `None` follows the window appearance.
    pub symbol_color: Option<u32>,
}

/// Win11 caption-button metrics (46 epx wide, three buttons), hardcoded.
pub const OVERLAY_BUTTON_WIDTH: f32 = 46.0;
pub const OVERLAY_BUTTONS: f32 = 3.0;

impl Default for Overlay {
    fn default() -> Self {
        Overlay {
            color: None,
            symbol_color: None,
        }
    }
}

impl Overlay {
    /// Cluster width in CSS px, subtracted by `getTitlebarAreaRect()` and `env(titlebar-area-width)`.
    pub fn width() -> f32 {
        OVERLAY_BUTTON_WIDTH * OVERLAY_BUTTONS
    }
}

/// `#rgb` / `#rrggbb` / `#rrggbbaa` to `0xAARRGGBB`; other forms are refused, not painted black.
fn parse_color(s: &str) -> Option<u32> {
    let h = s.trim().strip_prefix('#')?;
    let n = |i: usize, len: usize| u32::from_str_radix(&h[i..i + len], 16).ok();
    let dup = |v: u32| v * 17; // `f` -> `ff`
    Some(match h.len() {
        3 => 0xff00_0000 | (dup(n(0, 1)?) << 16) | (dup(n(1, 1)?) << 8) | dup(n(2, 1)?),
        6 => 0xff00_0000 | n(0, 6)?,
        8 => (n(6, 2)? << 24) | n(0, 6)?,
        _ => return None,
    })
}

fn color_of(v: &Json, key: &str, advisories: &mut Vec<String>) -> Option<u32> {
    let s = v.get(key).and_then(Json::as_str)?;
    match parse_color(s) {
        Some(c) => Some(c),
        None => {
            advisories.push(format!(
                "`titleBarOverlay.{key}: {s:?}` is not a hex colour — expected `#rgb`, `#rrggbb` \
                 or `#rrggbbaa`. Ignored."
            ));
            None
        }
    }
}

/// The `window` block of `sk.config.json`.
#[derive(Clone, Debug)]
pub struct Config {
    pub title: String,
    pub width: f32,
    pub height: f32,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    /// Offset from the monitor's work area, CSS px; an absent axis is centred.
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub monitor: crate::placement::Monitor,
    pub frame: bool,
    pub title_bar_style: TitleBarStyle,
    pub title_bar_height: f32,
    /// `true` keeps the built-in titlebar until the app paints a drag region.
    pub title_bar_fallback: bool,
    pub title_bar_overlay: Option<Overlay>,
    pub backdrop: Backdrop,
    pub corner: WindowCorner,
    pub theme: Theme,
    pub resizable: bool,
    pub minimizable: bool,
    pub maximizable: bool,
    pub always_on_top: bool,
    pub all_workspaces: bool,
    pub initial_opacity: f32,
    pub low_latency_surface: bool,
    pub hdr_output: bool,
    /// `window.focus()`: `false` = `request_attention` (never steals focus), `true` = `activate_window`.
    pub focus_raise: bool,
    /// `false` means no listener, handshake file or F12, since the port carries `eval`. `SK_DEVTOOLS=1` overrides it.
    pub devtools: bool,
    /// Whether F12 opens the inspector; only `SK_DEVTOOLS_KEY=off` clears it.
    pub devtools_key: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            title: "Skathi".into(),
            width: 640.0,
            height: 420.0,
            min_width: None,
            min_height: None,
            x: None,
            y: None,
            monitor: crate::placement::Monitor::Primary,
            frame: true,
            title_bar_style: TitleBarStyle::Hidden,
            title_bar_height: 32.0,
            title_bar_fallback: true,
            title_bar_overlay: None,
            backdrop: Backdrop::Mica,
            corner: WindowCorner::System,
            theme: Theme::System,
            resizable: true,
            minimizable: true,
            maximizable: true,
            always_on_top: false,
            all_workspaces: false,
            initial_opacity: 1.,
            low_latency_surface: false,
            hdr_output: false,
            focus_raise: false,
            devtools: true,
            devtools_key: true,
        }
    }
}

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::new(Config::default());
}

pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

#[cfg(sk_devtools)]
pub fn devtools_config_enabled() -> bool {
    CONFIG.with(|c| c.borrow().devtools)
}

#[cfg(sk_devtools)]
pub fn devtools_key_enabled() -> bool {
    CONFIG.with(|c| c.borrow().devtools_key)
}

fn f32_of(v: &Json, key: &str) -> Option<f32> {
    v.get(key).and_then(Json::as_f64).map(|n| n as f32)
}

fn bool_of(v: &Json, key: &str) -> Option<bool> {
    match v.get(key) {
        Some(Json::Bool(b)) => Some(*b),
        _ => None,
    }
}

/// Reads the `window` block, applies the `SK_WINDOW*` overrides and stashes the result. Called
/// before `cx.open_window`: creation-time gpui options cannot change without a visible flash.
pub fn load_config(raw: Option<String>) -> Config {
    let mut cfg = Config::default();
    let mut advisories: Vec<String> = Vec::new();
    let mut asked_for_fallback = false;

    if let Some(v) = raw.as_deref().and_then(json::parse) {
        if let Some(t) = v.get("title").and_then(Json::as_str) {
            cfg.title = t.to_string();
        }
        if let Some(n) = f32_of(&v, "width") {
            cfg.width = n;
        }
        if let Some(n) = f32_of(&v, "height") {
            cfg.height = n;
        }
        cfg.min_width = f32_of(&v, "minWidth");
        cfg.min_height = f32_of(&v, "minHeight");
        cfg.x = f32_of(&v, "x").filter(|n| n.is_finite());
        cfg.y = f32_of(&v, "y").filter(|n| n.is_finite());
        if bool_of(&v, "center") == Some(true) && (cfg.x.is_some() || cfg.y.is_some()) {
            advisories.push(
                "`window.center: true` and `window.x`/`y` both place the window; it is centred. \
                 Remove one of them."
                    .into(),
            );
            cfg.x = None;
            cfg.y = None;
        }
        cfg.monitor = crate::placement::parse_monitor(v.get("monitor"), &mut advisories);
        if let Some(b) = bool_of(&v, "frame") {
            cfg.frame = b;
            if !b {
                advisories.push(A18.to_string());
            }
        }
        match v.get("titleBarStyle").and_then(Json::as_str) {
            Some("default") => cfg.title_bar_style = TitleBarStyle::Default,
            Some("hidden") | None => cfg.title_bar_style = TitleBarStyle::Hidden,
            Some("hiddenInset") => {
                advisories.push(
                    "`titleBarStyle: \"hiddenInset\"` is macOS-only; treated as `\"hidden\"` on \
                     Windows."
                        .into(),
                );
                cfg.title_bar_style = TitleBarStyle::Hidden;
            }
            Some(other) => advisories.push(format!(
                "unknown `titleBarStyle`: {other:?} — expected \"default\" | \"hidden\" | \
                 \"hiddenInset\"; using \"hidden\"."
            )),
        }
        if let Some(n) = f32_of(&v, "titleBarHeight") {
            cfg.title_bar_height = n.max(0.0);
        }
        if let Some(b) = bool_of(&v, "titleBarFallback") {
            cfg.title_bar_fallback = b;
            asked_for_fallback = b;
        }
        match v.get("titleBarOverlay") {
            None | Some(Json::Bool(false)) | Some(Json::Null) => {}
            Some(Json::Bool(true)) => cfg.title_bar_overlay = Some(Overlay::default()),
            Some(o @ Json::Obj(_)) => {
                if let Some(n) = f32_of(o, "height") {
                    cfg.title_bar_height = n.max(0.0);
                }
                cfg.title_bar_overlay = Some(Overlay {
                    color: color_of(o, "color", &mut advisories),
                    symbol_color: color_of(o, "symbolColor", &mut advisories),
                });
            }
            Some(_) => advisories.push(
                "`titleBarOverlay` expects `false` or an object `{ height?, color?, symbolColor? }`."
                    .into(),
            ),
        }
        if let Some(alpha) = f32_of(&v, "opacity") {
            cfg.initial_opacity = alpha.clamp(0., 1.);
        }
        if let Some(s) = v.get("backdrop").and_then(Json::as_str) {
            match Backdrop::from_str(s) {
                Some((b, note)) => {
                    cfg.backdrop = b;
                    advisories.extend(note.map(str::to_string));
                }
                None => advisories.push(format!(
                    "unknown `backdrop`: {s:?} — expected mica | mica-alt | tabbed | acrylic | \
                     blur | transparent | none."
                )),
            }
        }
        if let Some(corner) = v
            .get("corner")
            .and_then(|corner| parse_corner(corner.as_str(), corner.as_f64()))
        {
            cfg.corner = corner;
        }
        if let Some(s) = v.get("theme").and_then(Json::as_str) {
            match Theme::from_str(s) {
                Some(t) => cfg.theme = t,
                None => advisories.push(format!(
                    "unknown `theme`: {s:?} — expected system | light | dark; using system."
                )),
            }
        }
        for (key, slot) in [
            ("resizable", &mut cfg.resizable),
            ("minimizable", &mut cfg.minimizable),
            ("maximizable", &mut cfg.maximizable),
            ("alwaysOnTop", &mut cfg.always_on_top),
            ("visibleOnAllWorkspaces", &mut cfg.all_workspaces),
            ("lowLatencySurface", &mut cfg.low_latency_surface),
            ("hdrOutput", &mut cfg.hdr_output),
        ] {
            if let Some(b) = bool_of(&v, key) {
                *slot = b;
            }
        }
        if let Some("raise") = v.get("focus").and_then(Json::as_str) {
            cfg.focus_raise = true;
        }
        if let Some(b) = bool_of(&v, "devtools") {
            cfg.devtools = b;
        }
    }

    // Environment wins over the config.
    if let Some((w, h)) = std::env::var("SK_WINDOW").ok().and_then(|v| {
        let (w, h) = v.split_once(['x', 'X'])?;
        Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?))
    }) {
        cfg.width = w;
        cfg.height = h;
    }
    if std::env::var("SK_WINDOW_FOCUS").is_ok_and(|v| v == "raise") {
        cfg.focus_raise = true;
    }
    // `SK_DEVTOOLS_KEY=off` drops only F12; `SK_DEVTOOLS=0` / `"devtools": false` also drop the port.
    match std::env::var("SK_DEVTOOLS_KEY").as_deref() {
        Ok("off" | "none" | "0") => cfg.devtools_key = false,
        Ok("f12" | "on" | "1") => cfg.devtools_key = true,
        _ => {}
    }

    // OS-drawn chrome owns the top strip, so the fallback titlebar is forced off.
    if cfg.title_bar_style == TitleBarStyle::Default {
        if asked_for_fallback {
            advisories.push(A26.to_string());
        }
        cfg.title_bar_fallback = false;
    }

    if let Some((pinned, _)) = crate::embed::pinned_backdrop().and_then(Backdrop::from_str) {
        cfg.backdrop = pinned;
    }
    let (backdrop, note) = cfg.backdrop.resolve_for_os();
    cfg.backdrop = backdrop;
    advisories.extend(note.map(str::to_string));

    if cfg!(target_os = "windows") && cfg.min_width.is_some_and(|w| w > 500.0) {
        advisories.push(format!(
            "`minWidth: {}` exceeds the 500 epx ceiling Windows 11 snap layouts require: the \
             flyout will still appear but the zones will reject. Microsoft recommends <= 330.",
            cfg.min_width.unwrap_or_default()
        ));
    }

    for a in advisories {
        advise(&a);
    }
    CONFIG.with(|c| *c.borrow_mut() = cfg.clone());
    cfg
}

const A18: &str =
    "`frame: false` is treated as `titleBarStyle: \"hidden\"` in v1. A true frameless \
                   window would drop WS_THICKFRAME, which also removes the drop shadow, window \
                   animations and edge resizing.";
const A26: &str =
    "`titleBarFallback: true` is ignored under `titleBarStyle: \"default\"` — the OS \
                   draws the caption, so a second host-drawn strip underneath it would just eat \
                   32 px of the app. Remove one of the two.";

thread_local! {
    static ADVISED: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// One per message, ever.
pub fn advise(msg: &str) {
    sk_runtime::issues::report(
        sk_runtime::issues::Kind::Compat,
        msg,
        || msg.to_owned(),
        None,
    );
    ADVISED.with(|s| {
        if s.borrow_mut().insert(msg.to_string()) {
            eprintln!("[skathi compat] {msg}");
            sk_tree::log::record("advisory", msg);
        }
    });
}

host_fn!(fn sk_window_advise(g, args) {
    let msg = unsafe { read_string(g, args.arg(0).0) }.unwrap_or_default();
    advise(&msg);
    UNDEF
});

// Win32 operations that need the outer frame or a specific HWND.

#[cfg(target_os = "windows")]
mod win {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub fn hwnd() -> Option<HWND> {
        super::hwnd_raw().map(|h| HWND(h as *mut _))
    }

    /// Frame included; `Window::bounds()` is the client rect.
    pub fn window_rect() -> Option<(f32, f32, f32, f32)> {
        let h = hwnd()?;
        let mut r = RECT::default();
        unsafe { GetWindowRect(h, &mut r) }.ok()?;
        Some((
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
        ))
    }

    pub fn is_zoomed() -> bool {
        hwnd().is_some_and(|h| unsafe { IsZoomed(h) }.as_bool())
    }

    pub fn is_iconic() -> bool {
        hwnd().is_some_and(|h| unsafe { IsIconic(h) }.as_bool())
    }

    /// Independent of minimization or focus; visible before capture.
    pub fn is_visible() -> bool {
        hwnd().is_none_or(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    pub fn restore() {
        if let Some(h) = hwnd() {
            let _ = unsafe { ShowWindowAsync(h, SW_RESTORE) };
        }
    }

    pub fn hide() -> bool {
        let Some(h) = hwnd() else { return false };
        let _ = unsafe { ShowWindowAsync(h, SW_HIDE) };
        true
    }

    pub fn set_frame(position: Option<(f32, f32)>, size: Option<(f32, f32)>) -> bool {
        let Some(h) = hwnd() else { return false };
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
        if position.is_none() {
            flags |= SWP_NOMOVE;
        }
        if size.is_none() {
            flags |= SWP_NOSIZE;
        }
        let (x, y) = position.unwrap_or_default();
        let (w, height) = size.unwrap_or_default();
        unsafe {
            SetWindowPos(
                h,
                None,
                x.round() as i32,
                y.round() as i32,
                w.round() as i32,
                height.round() as i32,
                flags,
            )
        }
        .is_ok()
    }

    pub fn set_always_on_top(on: bool) {
        if let Some(h) = hwnd() {
            set_always_on_top_hwnd(h, on);
        }
    }

    pub fn set_always_on_top_for(raw: isize, on: bool) {
        set_always_on_top_hwnd(HWND(raw as *mut _), on);
    }

    /// Hears the main window's move/resize loop end (`WM_EXITSIZEMOVE`) for `moveend` and `resizeend`.
    pub fn watch_size_move() {
        use windows::Win32::UI::Shell::SetWindowSubclass;
        let Some(h) = hwnd() else { return };
        // SAFETY: the subclass only reads messages and forwards every one to DefSubclassProc.
        let _ = unsafe { SetWindowSubclass(h, Some(size_move_proc), SIZE_MOVE_SUBCLASS, 0) };
    }

    const SIZE_MOVE_SUBCLASS: usize = 0x534b_4d56;

    /// What the loop about to start was asked for (a press on a sizing border, `startDragging()`,
    /// `startResizeDragging()`), so it is reported at `WM_ENTERSIZEMOVE` rather than at the first step.
    static REQUESTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    static IN_LOOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub(super) fn loop_requested(kind: u8) {
        REQUESTED.store(kind, std::sync::atomic::Ordering::Relaxed);
    }

    unsafe extern "system" fn size_move_proc(
        hwnd: HWND,
        msg: u32,
        wparam: windows::Win32::Foundation::WPARAM,
        lparam: windows::Win32::Foundation::LPARAM,
        _id: usize,
        _data: usize,
    ) -> windows::Win32::Foundation::LRESULT {
        use std::sync::atomic::Ordering;
        match msg {
            WM_NCLBUTTONDOWN if (HTLEFT..=HTBOTTOMRIGHT).contains(&(wparam.0 as u32)) => {
                loop_requested(super::LOOP_RESIZE)
            }
            WM_NCLBUTTONUP | WM_LBUTTONUP => REQUESTED.store(0, Ordering::Relaxed),
            WM_ENTERSIZEMOVE => {
                IN_LOOP.store(true, Ordering::Relaxed);
                let kind = REQUESTED.swap(0, Ordering::Relaxed);
                if kind != 0 {
                    super::loop_started(kind);
                }
            }
            // gpui's finger drag sends `WM_SIZING` with no loop around it, so it would never end.
            WM_SIZING if IN_LOOP.load(Ordering::Relaxed) => super::loop_started(super::LOOP_RESIZE),
            WM_MOVING if IN_LOOP.load(Ordering::Relaxed) => super::loop_started(super::LOOP_MOVE),
            WM_EXITSIZEMOVE => {
                IN_LOOP.store(false, Ordering::Relaxed);
                REQUESTED.store(0, Ordering::Relaxed);
                let open = super::LOOP_OPEN.load(Ordering::Acquire);
                super::loop_ended(if open != 0 { open } else { super::LOOP_MOVE });
            }
            WM_NCDESTROY => {
                // SAFETY: removes this subclass from the window being destroyed.
                let _ = unsafe {
                    windows::Win32::UI::Shell::RemoveWindowSubclass(
                        hwnd,
                        Some(size_move_proc),
                        SIZE_MOVE_SUBCLASS,
                    )
                };
            }
            _ => {}
        }
        // SAFETY: forwards the message unchanged down the subclass chain.
        unsafe { windows::Win32::UI::Shell::DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// `DWMWA_USE_IMMERSIVE_DARK_MODE` (Mica tint and OS caption colours), as gpui writes on OS theme change.
    pub fn set_dark_mode_for(raw: isize, dark: bool) {
        use windows::core::BOOL;
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
        let on: BOOL = dark.into();
        let _ = unsafe {
            DwmSetWindowAttribute(
                HWND(raw as *mut _),
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &on as *const BOOL as *const _,
                std::mem::size_of::<BOOL>() as u32,
            )
        };
        // A window with corners of its own draws part of its shadow, which has a theme.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(raw as *mut _)),
                WM_THEMECHANGED,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            )
        };
    }

    fn set_always_on_top_hwnd(h: HWND, on: bool) {
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // `SWP_NOACTIVATE`: a palette that jumps in front must not steal the caret.
        let _ = unsafe {
            SetWindowPos(
                h,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }

    /// Its virtual desktop is not current; treated as minimised ([`super::cloaked`]).
    pub fn is_cloaked() -> bool {
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
        let Some(h) = hwnd() else { return false };
        let mut cloaked: u32 = 0;
        let ok = unsafe {
            DwmGetWindowAttribute(
                h,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
        };
        ok.is_ok() && cloaked != 0
    }

    /// `DWMWA_SYSTEMBACKDROP_TYPE` read back from DWM: what the compositor believes, since system
    /// backdrop and accent policy can disagree. 0 auto, 1 none, 2 mica, 3 acrylic, 4 mica-alt.
    pub fn system_backdrop() -> Option<u32> {
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE};
        let h = hwnd()?;
        let mut v: u32 = 0;
        unsafe {
            DwmGetWindowAttribute(
                h,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &mut v as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
        }
        .ok()?;
        Some(v)
    }

    pub fn dark_mode() -> Option<bool> {
        use windows::core::BOOL;
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
        let h = hwnd()?;
        let mut v = BOOL(0);
        unsafe {
            DwmGetWindowAttribute(
                h,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &mut v as *mut BOOL as *mut _,
                std::mem::size_of::<BOOL>() as u32,
            )
        }
        .ok()?;
        Some(v.as_bool())
    }

    /// The window's monitor plus its rect and work area, in physical px; the display cache key.
    pub fn monitor_key() -> Option<(isize, [i32; 8])> {
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        let h = hwnd()?;
        let m = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
        if m.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
            return None;
        }
        let (a, w) = (info.rcMonitor, info.rcWork);
        Some((
            m.0 as isize,
            [
                a.left, a.top, a.right, a.bottom, w.left, w.top, w.right, w.bottom,
            ],
        ))
    }
}

#[cfg(not(target_os = "windows"))]
#[path = "window_posix.rs"]
mod posix;

#[cfg(not(target_os = "windows"))]
mod win {
    pub fn window_rect() -> Option<(f32, f32, f32, f32)> {
        None
    }
    pub fn is_zoomed() -> bool {
        false
    }
    pub fn is_iconic() -> bool {
        false
    }
    pub fn is_visible() -> bool {
        true
    }
    pub fn restore() {}
    pub fn hide() -> bool {
        false
    }
    pub fn set_frame(_position: Option<(f32, f32)>, _size: Option<(f32, f32)>) -> bool {
        false
    }
    pub fn set_always_on_top(_on: bool) {}
    pub fn set_always_on_top_for(_raw: isize, _on: bool) {}
    pub fn set_dark_mode_for(_raw: isize, _dark: bool) {}
    pub fn is_cloaked() -> bool {
        false
    }
    pub fn system_backdrop() -> Option<u32> {
        None
    }
    pub fn dark_mode() -> Option<bool> {
        None
    }
    pub fn monitor_key() -> Option<(isize, [i32; 8])> {
        None
    }
}

const LOOP_MOVE: u8 = 1;
const LOOP_RESIZE: u8 = 2;
static LOOP_STARTS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static LOOP_ENDS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// The kinds started in the current loop and not ended yet: each start gets exactly one end.
static LOOP_OPEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(target_os = "linux")]
static LOOP_ARMED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The system's move or resize of the main window began: `movestart` / `resizestart` with the next frame.
fn loop_started(kind: u8) {
    use std::sync::atomic::Ordering;
    if LOOP_OPEN.fetch_or(kind, Ordering::AcqRel) & kind == 0 {
        LOOP_STARTS.fetch_or(kind, Ordering::AcqRel);
        sk_runtime::frames::wake();
    }
}

/// The system's move or resize loop of the main window ended: `moveend` / `resizeend` with the next frame.
fn loop_ended(kind: u8) {
    use std::sync::atomic::Ordering;
    LOOP_OPEN.fetch_and(!kind, Ordering::AcqRel);
    LOOP_ENDS.fetch_or(kind, Ordering::AcqRel);
    sk_runtime::frames::wake();
}

/// The main window was handed to the system's move or resize. AppKit's drag returns when the button
/// is up; a Linux compositor says nothing, so the first mouse move without a button after it is the
/// end. Windows hears the loop itself, from `WM_ENTERSIZEMOVE` to `WM_EXITSIZEMOVE`.
pub(crate) fn system_loop_started(resize: bool) {
    let kind = if resize { LOOP_RESIZE } else { LOOP_MOVE };
    #[cfg(target_os = "macos")]
    if !resize {
        loop_started(kind);
        loop_ended(kind);
    }
    #[cfg(target_os = "linux")]
    {
        loop_started(kind);
        LOOP_ARMED.fetch_or(kind, std::sync::atomic::Ordering::AcqRel);
    }
    #[cfg(target_os = "windows")]
    win::loop_requested(kind);
}

#[cfg(target_os = "linux")]
fn mouse_moved(pressed: bool) {
    if !pressed {
        let armed = LOOP_ARMED.swap(0, std::sync::atomic::Ordering::AcqRel);
        if armed != 0 {
            loop_ended(armed);
        }
    }
}

thread_local! {
    /// Each window's HWND, captured once; `appWindow.*` means the primary one, a pop-out is driven via [`hwnd_of`].
    static HWND_CACHE: RefCell<std::collections::HashMap<sk_tree::WinKey, isize>> =
        RefCell::new(std::collections::HashMap::new());
    /// Set by [`init`].
    static PRIMARY_WINDOW: Cell<sk_tree::WinKey> = const { Cell::new(0) };
}

fn hwnd_raw() -> Option<isize> {
    let primary = PRIMARY_WINDOW.with(|c| c.get());
    if let Some(cached) = hwnd_of(primary) {
        return Some(cached);
    }
    with_commit(|window, _| capture_hwnd(window)).flatten()
}

pub fn set_always_on_top_hwnd(hwnd: isize, on: bool) {
    win::set_always_on_top_for(hwnd, on);
}

pub fn hwnd_of(key: sk_tree::WinKey) -> Option<isize> {
    HWND_CACHE
        .with(|m| m.borrow().get(&key).copied())
        .filter(|&h| h != 0)
}

pub fn capture_hwnd(window: &Window) -> Option<isize> {
    // gpui's inherent `Window::window_handle()` shadows the trait method, hence UFCS.
    let handle = <Window as HasWindowHandle>::window_handle(window).ok()?;
    let raw = match handle.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        _ => None,
    }?;
    let key = sk_tree::windows::key(window);
    HWND_CACHE.with(|m| m.borrow_mut().insert(key, raw));
    Some(raw)
}

pub fn primary_hwnd() -> Option<isize> {
    hwnd_of(PRIMARY_WINDOW.with(|c| c.get()))
}

/// Display pixels per CSS px (1 before the first snapshot).
pub fn primary_scale() -> f32 {
    let s = SNAPSHOT.with(|s| s.borrow().display_scale);
    if s > 0.0 {
        s
    } else {
        1.0
    }
}

thread_local! {
    // A window handle belongs to the UI thread; other threads see an empty map.
    static NATIVE_WINDOWS: RefCell<std::collections::HashMap<u64, RawWindowHandle>> = RefCell::default();
}
pub(crate) fn remember_native_window(window: &Window) {
    if let Ok(handle) = <Window as HasWindowHandle>::window_handle(window) {
        NATIVE_WINDOWS.with(|windows| {
            windows
                .borrow_mut()
                .insert(sk_tree::windows::key(window), handle.as_raw())
        });
    }
}
pub(crate) fn native_window(id: Option<u64>) -> Option<RawWindowHandle> {
    let key = id.unwrap_or_else(|| PRIMARY_WINDOW.with(Cell::get));
    NATIVE_WINDOWS.with(|windows| windows.borrow().get(&key).copied())
}

pub fn forget_window(key: sk_tree::WinKey) {
    NATIVE_WINDOWS.with(|windows| windows.borrow_mut().remove(&key));
    HWND_CACHE.with(|m| m.borrow_mut().remove(&key));
    OS_DARK_SEEN.with(|m| m.borrow_mut().remove(&key));
}

/// What to add to gpui's window bounds for global coordinates (y down from the primary display's
/// top-left corner): on macOS gpui's are relative to the screen the window is on.
pub(crate) fn screen_origin(window: &Window) -> (f32, f32) {
    #[cfg(target_os = "macos")]
    {
        let handle = <Window as HasWindowHandle>::window_handle(window)
            .ok()
            .map(|h| h.as_raw());
        if let Some((x, y)) = crate::popout_mac::screen_origin(crate::popout_mac::view_of(handle)) {
            return (x as f32, y as f32);
        }
    }
    let _ = window;
    (0.0, 0.0)
}

/// The native window a file dialog is owned by: the HWND, or on macOS the `NSWindow`.
pub fn dialog_parent(window: &Window) -> Option<isize> {
    #[cfg(target_os = "macos")]
    return appkit_parent(
        <Window as HasWindowHandle>::window_handle(window)
            .ok()?
            .as_raw(),
    );
    #[cfg(not(target_os = "macos"))]
    return capture_hwnd(window);
}

#[cfg(target_os = "macos")]
fn appkit_parent(handle: RawWindowHandle) -> Option<isize> {
    let RawWindowHandle::AppKit(h) = handle else {
        return None;
    };
    // A mini player can reparent this view to a nonactivating panel.
    sk_desktop::dialog::ns_window_of_view(h.ns_view.as_ptr())
}

pub fn dialog_parent_of(key: sk_tree::WinKey) -> Option<isize> {
    #[cfg(target_os = "macos")]
    return appkit_parent(native_window(Some(key))?);
    #[cfg(not(target_os = "macos"))]
    return hwnd_of(key);
}

/// Windows 11 22H2 (build 22621)+, where `DWMWA_SYSTEMBACKDROP_TYPE` exists.
#[cfg(target_os = "windows")]
pub(crate) fn has_system_backdrop() -> bool {
    use std::sync::OnceLock;
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| {
        use sk_windows::raw::RtlGetVersion;
        use sk_windows::raw::OSVERSIONINFOW;
        let mut vi = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // `RtlGetVersion` is the only version query that does not lie for an unmanifested process.
        let status = unsafe { RtlGetVersion(&mut vi) };
        status >= 0 && vi.dwBuildNumber >= 22621
    })
}

/// macOS always has its system material, which every system backdrop maps to.
#[cfg(not(target_os = "windows"))]
pub(crate) fn has_system_backdrop() -> bool {
    cfg!(target_os = "macos")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub inner_width: f32,
    pub inner_height: f32,
    pub outer: (f32, f32, f32, f32),
    pub content: (f32, f32, f32, f32),
    /// `devicePixelRatio`; the display's own is `display_scale`.
    pub scale: f32,
    pub display_scale: f32,
    pub maximized: bool,
    pub minimized: bool,
    pub visible: bool,
    pub fullscreen: bool,
    pub focused: bool,
    pub cloaked: bool,
    pub occluded: bool,
    pub screen: (f32, f32, f32, f32, f32, f32),
    pub displays: usize,
    pub title: String,
    pub backdrop: Backdrop,
    /// What the window draws ([`effective_backdrop`]).
    pub effective_backdrop: Backdrop,
    /// Asked for; [`resolve_corner`] is what the window has.
    pub corner: WindowCorner,
    pub theme: Theme,
    pub always_on_top: bool,
    /// Asked for, not what the window draws now.
    pub hdr_output: bool,
    pub opacity: f32,
    pub traffic_light: Option<(f32, f32)>,
    pub native_buttons: Option<[f32; 4]>,
    pub buttons_visible: bool,
    pub all_workspaces: bool,
    pub title_bar_height: f32,
    pub fallback_titlebar: bool,
    pub overlay: Option<Overlay>,
    /// Client area in CSS px; `inner_*` is the app root's box inside it (the viewport).
    pub client: (f32, f32),
    /// `(left, top, right, bottom)` host-chrome inset of the app root; zero in custom-chrome mode.
    pub content_inset: (f32, f32, f32, f32),
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            inner_width: 0.0,
            inner_height: 0.0,
            outer: (0.0, 0.0, 0.0, 0.0),
            content: (0.0, 0.0, 0.0, 0.0),
            scale: 1.0,
            display_scale: 1.0,
            maximized: false,
            minimized: false,
            visible: true,
            fullscreen: false,
            focused: false,
            cloaked: false,
            occluded: false,
            screen: (0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
            displays: 1,
            title: String::new(),
            backdrop: Backdrop::Mica,
            effective_backdrop: Backdrop::Mica,
            corner: WindowCorner::System,
            theme: Theme::System,
            always_on_top: false,
            hdr_output: false,
            opacity: 1.,
            traffic_light: None,
            native_buttons: None,
            buttons_visible: true,
            all_workspaces: false,
            title_bar_height: 32.0,
            fallback_titlebar: true,
            overlay: None,
            client: (0.0, 0.0),
            content_inset: (0.0, 0.0, 0.0, 0.0),
        }
    }
}

thread_local! {
    /// What every getter reads, published once per frame.
    static SNAPSHOT: RefCell<Snapshot> = RefCell::new(Snapshot::default());
    /// DOM visibility, published at window init before app JS. Separate from PREV, whose first funnel still emits boot.
    static PAGE_HIDDEN: Cell<Option<bool>> = const { Cell::new(None) };
    // The HWND stays hidden while its first styled frame is prepared; not a page becoming document.hidden.
    static STARTUP_REVEAL_PENDING: Cell<bool> = const { Cell::new(false) };
    /// Mutators that arrived outside `Phase::Commit`; drained at the top of the next frame.
    static PENDING: RefCell<VecDeque<Op>> = const { RefCell::new(VecDeque::new()) };
    /// Set across the dispatch step: mutators queue instead of applying, since the frame funnel could re-enter.
    static IN_DISPATCH: Cell<bool> = const { Cell::new(false) };
    static LIVE: RefCell<Live> = RefCell::new(Live::default());
    /// So the frame funnel re-applies a backdrop only when `appWindow.backdrop` moves.
    static APPLIED_BACKDROP: Cell<Option<Backdrop>> = const { Cell::new(None) };
    static APPLIED_CORNER: Cell<WindowCorner> = const { Cell::new(WindowCorner::System) };
    static FULLSCREEN_TARGET: Cell<Option<bool>> = const { Cell::new(None) };
    static FULLSCREEN_WANTED: Cell<Option<(bool, bool)>> = const { Cell::new(None) };
    static NATIVE_FULLSCREEN_EVENTS: RefCell<Vec<gpui::WindowFullscreenTransition>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Debug)]
struct Live {
    title: String,
    backdrop: Backdrop,
    corner: WindowCorner,
    /// App-wide; pop-outs follow.
    theme: Theme,
    always_on_top: bool,
    title_bar_height: f32,
    overlay: Option<Overlay>,
    /// `false` once the app paints its own `window-drag: move` region.
    fallback_titlebar: bool,
}

impl Default for Live {
    fn default() -> Self {
        Live {
            title: "Skathi".into(),
            backdrop: Backdrop::Mica,
            corner: WindowCorner::System,
            theme: Theme::System,
            always_on_top: false,
            title_bar_height: 32.0,
            overlay: None,
            fallback_titlebar: true,
        }
    }
}

/// Seeds the mutable half from the config and publishes the first snapshot (from `open_window`'s
/// builder closure); it must exist before the JS prelude evaluates.
pub fn init(cfg: &Config, window: &mut Window, cx: &mut gpui::App) {
    LIVE.with(|l| {
        *l.borrow_mut() = Live {
            title: cfg.title.clone(),
            backdrop: cfg.backdrop,
            corner: cfg.corner,
            theme: cfg.theme,
            always_on_top: cfg.always_on_top,
            title_bar_height: cfg.title_bar_height,
            // OS chrome draws the real buttons; on macOS the traffic lights are always the window's.
            overlay: (cfg.title_bar_style == TitleBarStyle::Hidden && !cfg!(target_os = "macos"))
                .then_some(cfg.title_bar_overlay)
                .flatten(),
            fallback_titlebar: cfg.title_bar_fallback,
        }
    });
    controls::init(cfg);
    if cfg.initial_opacity != 1. {
        controls::apply(controls::Action::Opacity(cfg.initial_opacity), window, cx);
    }
    if cfg.all_workspaces {
        controls::apply(controls::Action::Workspaces(true), window, cx);
    }
    let app = cx.to_async();
    let foreground = cx.foreground_executor().clone();
    let handle = Window::window_handle(window);
    window.vn_on_fullscreen_transition(move |event| {
        NATIVE_FULLSCREEN_EVENTS.with(|events| events.borrow_mut().push(event));
        let mut app = app.clone();
        foreground
            .spawn(async move {
                let _ = handle.update(&mut app, |_, window, cx| {
                    platform_changed(window, cx);
                    #[cfg(target_os = "macos")]
                    crate::popout::attach_pending(cx);
                });
            })
            .detach();
    });
    APPLIED_BACKDROP.with(|a| a.set(Some(cfg.backdrop)));
    // Before anything per-window is published: `set_os_chrome` and `set_env` address "the primary window".
    let key = sk_tree::windows::key(window);
    PRIMARY_WINDOW.with(|c| c.set(key));
    remember_native_window(window);
    cx.on_window_closed(|_, id| forget_window(id.as_u64()))
        .detach();
    sk_tree::windows::set_primary(key);
    capture_hwnd(window);
    // The window opens hidden, so a configured theme is in place before it is first shown.
    #[cfg(target_os = "macos")]
    appearance::set_app(cfg.theme);
    keep_theme(window);
    // OS chrome: a stray `move` region would hand the OS `HTCAPTION` over client area and swallow clicks.
    sk_tree::set_os_chrome(cfg.title_bar_style == TitleBarStyle::Default);
    if cfg.always_on_top {
        win::set_always_on_top(true);
    }
    sync_corner(window);
    if cfg.hdr_output {
        sk_tree::surface::request_hdr_output(None, true);
    }
    #[cfg(target_os = "windows")]
    if !cfg.maximizable {
        window.vn_set_maximizable(false);
    }
    #[cfg(not(target_os = "windows"))]
    posix::init(cfg, window);
    #[cfg(target_os = "windows")]
    win::watch_size_move();
    #[cfg(target_os = "macos")]
    window.vn_on_live_resize(|active| {
        if active {
            loop_started(LOOP_RESIZE);
        } else {
            loop_ended(LOOP_RESIZE);
        }
    });
    #[cfg(target_os = "linux")]
    sk_tree::observe_mouse_moves(mouse_moved);
    // Before the first snapshot, so nothing can be read through a stale cache.
    window
        .observe_window_display(|_, _| invalidate_display())
        .detach();
    cx.observe_displays(|_, _| invalidate_display()).detach();
    let s = snapshot(window, cx);
    SNAPSHOT.with(|c| *c.borrow_mut() = s);
    if let Some(gpu) = window.gpu_specs() {
        crate::stdlib::set_gpu(crate::stdlib::Gpu {
            name: gpu.device_name,
            vendor: gpu.driver_name,
            driver: gpu.driver_info,
            software: gpu.is_software_emulated,
        });
    }
    // So the first restyle knows the real viewport, DPI and chrome mode.
    let dark = effective_dark(window);
    let s = SNAPSHOT.with(|c| c.borrow().clone());
    sk_tree::set_env(css_env(&s, dark, cx.reduce_motion()));
    publish_viewport(&s);
    // A hidden initial window may never get a platform frame; publish now so module-scope document.hidden is right.
    publish_visibility(&s);
    // Visibility and activation on the platform edge: a minimised or covered window paints no frames, so the per-frame diff would miss them.
    window
        .observe_window_visibility(|_, window, cx| platform_changed(window, cx))
        .detach();
    window
        .observe_window_activation(|window, cx| platform_changed(window, cx))
        .detach();
}

/// The pump declines a covered or cloaked window: hide the page now, not once the background tick
/// takes over, so a frame presented meanwhile is dropped as hidden.
pub fn declined(window: &mut Window, cx: &mut gpui::App) {
    if !page_hidden() {
        platform_changed(window, cx);
    }
}

/// Runs the frame funnel out of band; the next frame's diff then sees nothing new, so nothing fires twice.
fn platform_changed(window: &mut Window, cx: &mut gpui::App) {
    if sk_runtime::bridge::poisoned()
        // Before the first frame: that frame's funnel owns `boot`.
        || PREV.with(|p| p.borrow().is_none())
    {
        return;
    }
    // Nested inside a published phase (JS minimised the window, say): once it returns, since a
    // window that stopped drawing has no next frame whose diff would pick the change up.
    if sk_runtime::with_app(|_| ()).is_some() {
        window.defer(cx, |window, cx| {
            if sk_runtime::with_app(|_| ()).is_none() {
                platform_changed(window, cx);
            }
        });
        return;
    }
    sk_runtime::bridge::with_published(window, cx, sk_runtime::Phase::Commit, || {
        with_commit(|window, cx| pump(window, cx));
        JsRuntime::with(|rt| rt.ctx().drain_microtasks());
    });
}

#[cfg(target_os = "macos")]
pub(crate) fn fullscreen_changing() -> bool {
    FULLSCREEN_TARGET.get().is_some()
        || NATIVE_FULLSCREEN_EVENTS.with(|events| !events.borrow().is_empty())
}

/// On another virtual desktop. A hidden page like a minimised one, but gpui keeps asking it to
/// paint every vsync, so the pump declines (`crate::pump_frame`).
pub fn cloaked() -> bool {
    win::is_cloaked()
}

/// Every window of the app is out of sight behind other windows, or the display is off: a hidden
/// page, as when cloaked. Cached for [`crate::occlusion::RECHECK`]. Off in a test host unless
/// `SK_OCCLUSION=1`, and everywhere with `SK_OCCLUSION=0`.
pub fn occluded() -> bool {
    use crate::occlusion::{self, Seen};
    thread_local! {
        static LAST: Cell<Option<(std::time::Instant, Seen, bool)>> = const { Cell::new(None) };
        static WATCH: RefCell<Option<occlusion::Watch>> = const { RefCell::new(None) };
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(
        || match std::env::var("SK_OCCLUSION").as_deref().map(str::trim) {
            Ok("0") => false,
            Ok("1") => true,
            _ => !crate::quiet::never_focus(),
        },
    );
    if !on {
        return false;
    }
    let Some(main) = hwnd_raw() else { return false };
    let now = std::time::Instant::now();
    let seen = Seen {
        foreground: occlusion::foreground(),
        display_off: occlusion::display_off(),
        own: occlusion::own(main),
        events: occlusion::events(),
    };
    if let Some((at, then, answer)) = LAST.with(Cell::get) {
        if occlusion::still_holds(now.saturating_duration_since(at), then, seen) {
            return answer;
        }
    }
    let answer = seen.display_off
        || occlusion::hwnd_covered(main)
            && crate::popout::ids()
                .into_iter()
                .filter_map(hwnd_of)
                .all(occlusion::hwnd_unseen);
    LAST.with(|l| l.set(Some((now, seen, answer))));
    // Only a covered window needs to hear the others move; a minimised one hears its own restore.
    let watch = answer && !seen.display_off && !seen.own.0;
    WATCH.with(|w| {
        let mut w = w.borrow_mut();
        if watch != w.is_some() {
            *w = watch.then(occlusion::Watch::start);
        }
    });
    answer
}

/// A window of this process is the foreground window. Not gpui's `active_window` (`GetActiveWindow`), which keeps naming our window after another app took the foreground.
#[cfg(target_os = "windows")]
pub fn app_focused(_cx: &gpui::App) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
    pid == std::process::id()
}

#[cfg(not(target_os = "windows"))]
pub fn app_focused(cx: &gpui::App) -> bool {
    cx.active_window().is_some()
}

pub fn page_hidden() -> bool {
    PAGE_HIDDEN.with(|h| h.get()).unwrap_or(false)
}

/// A background-but-shown window remains visible.
fn hidden(s: &Snapshot) -> bool {
    (!s.visible || s.minimized || s.cloaked || s.occluded) && !crate::idle::awake()
}

fn visibility_delta(previous: Option<bool>, snapshot: &Snapshot) -> Option<bool> {
    let hidden = hidden(snapshot);
    (previous != Some(hidden)).then_some(hidden)
}

fn publish_visibility(snapshot: &Snapshot) {
    let Some(hidden) = PAGE_HIDDEN.with(|previous| {
        let hidden = visibility_delta(previous.get(), snapshot)?;
        previous.set(Some(hidden));
        Some(hidden)
    }) else {
        return;
    };
    JsRuntime::with(|rt| unsafe {
        sk_runtime::redjs::ffi::redjs_dom_set_visibility(rt.raw(), hidden as i32)
    });
    sk_tree::set_page_hidden(hidden);
    if hidden {
        crate::background::poke();
    }
}

/// Whether the host still draws its own titlebar strip; retires once the app paints a `window-drag: move` region.
pub fn fallback_titlebar() -> bool {
    LIVE.with(|l| l.borrow().fallback_titlebar)
}

pub fn backdrop() -> Backdrop {
    LIVE.with(|l| l.borrow().backdrop)
}

/// `document.title` as last sent to the OS.
pub fn title() -> String {
    LIVE.with(|l| l.borrow().title.clone())
}

pub fn title_bar_height() -> f32 {
    LIVE.with(|l| l.borrow().title_bar_height)
}

fn display_mode(fullscreen: bool) -> sk_css::DisplayMode {
    if fullscreen {
        return sk_css::DisplayMode::Fullscreen;
    }
    match config().title_bar_style {
        TitleBarStyle::Default => sk_css::DisplayMode::Standalone,
        // The titlebar strip belongs to content, with or without a host cluster; reused PWA components rely on it.
        TitleBarStyle::Hidden => sk_css::DisplayMode::WindowControlsOverlay,
    }
}

#[derive(Clone)]
struct DisplayPart {
    /// Monitor, its rect and work area (physical px), and the scale factor.
    key: Option<(isize, [i32; 8], u32)>,
    screen: (f32, f32, f32, f32, f32, f32),
    displays: usize,
}

thread_local! {
    /// The primary window's [`DisplayPart`]; `None` = read again.
    static DISPLAY: RefCell<Option<DisplayPart>> = const { RefCell::new(None) };
    static REFRESH_MS: Cell<Option<f32>> = const { Cell::new(None) };
}

fn invalidate_display() {
    DISPLAY.with(|d| *d.borrow_mut() = None);
}

/// Cached; re-read when gpui's display observers fire or the per-frame key moves (a taskbar resize moves the work area without a display event).
fn display_part(window: &Window, cx: &gpui::App) -> DisplayPart {
    let primary = sk_tree::windows::key(window) == PRIMARY_WINDOW.with(|c| c.get());
    let key = if primary {
        win::monitor_key().map(|(m, r)| (m, r, window.vn_display_scale_factor().to_bits()))
    } else {
        None
    };
    if key.is_some() {
        if let Some(hit) = DISPLAY.with(|d| d.borrow().clone().filter(|c| c.key == key)) {
            return hit;
        }
    }
    let display = window.display(cx);
    let (screen, displays) = match &display {
        Some(d) => {
            let b = d.bounds();
            let v = d.visible_bounds();
            (
                (
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                    f32::from(v.size.width),
                    f32::from(v.size.height),
                    f32::from(v.origin.x),
                    f32::from(v.origin.y),
                ),
                cx.displays().len(),
            )
        }
        None => ((0.0, 0.0, 0.0, 0.0, 0.0, 0.0), 1),
    };
    let part = DisplayPart {
        key,
        screen,
        displays,
    };
    if primary {
        DISPLAY.with(|d| *d.borrow_mut() = key.is_some().then(|| part.clone()));
        REFRESH_MS.with(|c| {
            c.set(
                window
                    .refresh_interval(cx)
                    .map(|r| r.as_secs_f32() * 1000.0),
            )
        });
    }
    part
}

/// The primary window's display in CSS px, and its scale; zeros before the first snapshot.
pub(crate) fn screen() -> (f32, f32, f32) {
    SNAPSHOT.with(|c| {
        let s = c.borrow();
        (s.screen.0, s.screen.1, s.display_scale)
    })
}

/// The primary window's display refresh interval in ms, one frame's budget; `None` before the first snapshot.
pub fn frame_budget_ms() -> Option<f32> {
    REFRESH_MS.with(|c| c.get())
}

pub(crate) fn begin_startup_reveal() {
    STARTUP_REVEAL_PENDING.with(|pending| pending.set(true));
}

#[cfg(all(windows, sk_devtools))]
pub(crate) fn startup_reveal_pending() -> bool {
    STARTUP_REVEAL_PENDING.with(Cell::get)
}

pub(crate) fn prepare_startup_reveal(window: &mut Window, cx: &mut gpui::App) {
    drain_pending(window, cx);
}
pub(crate) fn startup_should_show() -> bool {
    !crate::shutdown::is_closing()
        && !sk_runtime::bridge::poisoned()
        && !APP_HIDDEN.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn cancel_startup_reveal() {
    if STARTUP_REVEAL_PENDING.with(|pending| pending.replace(false)) {
        #[cfg(all(windows, sk_devtools))]
        crate::devtools::resume_after_reveal();
    }
}

fn startup_visibility(native_visible: bool) -> bool {
    if native_visible {
        cancel_startup_reveal();
        true
    } else {
        STARTUP_REVEAL_PENDING.with(Cell::get)
    }
}

/// Reads the window once: every event and getter derives from this, so nothing observes two frames at once.
pub fn snapshot(window: &Window, cx: &gpui::App) -> Snapshot {
    let viewport = window.viewport_size();
    let bounds = window.bounds();
    let live = LIVE.with(|l| l.borrow().clone());
    let DisplayPart {
        screen, displays, ..
    } = display_part(window, cx);
    let scale = window.vn_display_scale_factor();
    let fullscreen = window.is_fullscreen();
    let origin = screen_origin(window);
    let mut screen = screen;
    screen.4 += origin.0;
    screen.5 += origin.1;
    // `GetWindowRect` is physical px; everything else here is CSS px.
    let outer = win::window_rect()
        .map(|(x, y, w, h)| (x / scale, y / scale, w / scale, h / scale))
        .unwrap_or((
            f32::from(bounds.origin.x) + origin.0,
            f32::from(bounds.origin.y) + origin.1,
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ));
    // `innerWidth`/`innerHeight` are the app root's painted box, not the client area: host chrome is UA chrome, and the client area would disagree with `getBoundingClientRect()`. Before the first painted frame the client area is used.
    let client = (f32::from(viewport.width), f32::from(viewport.height));
    let (inner, inset) = match sk_tree::root_bounds() {
        Some((x, y, w, h)) if w > 0.0 && h > 0.0 => {
            ((w, h), (x, y, client.0 - x - w, client.1 - y - h))
        }
        _ => (client, (0.0, 0.0, 0.0, 0.0)),
    };
    let snapshot = Snapshot {
        inner_width: inner.0,
        inner_height: inner.1,
        client,
        content_inset: inset,
        outer,
        content: (
            f32::from(bounds.origin.x) + origin.0,
            f32::from(bounds.origin.y) + origin.1,
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ),
        scale: window.scale_factor(),
        display_scale: scale,
        maximized: win::is_zoomed() || window.is_maximized(),
        minimized: win::is_iconic(),
        visible: cfg!(target_os = "windows") && startup_visibility(win::is_visible()),
        fullscreen,
        focused: window.is_window_active(),
        cloaked: win::is_cloaked(),
        occluded: occluded(),
        screen,
        displays,
        title: live.title,
        backdrop: live.backdrop,
        effective_backdrop: effective_backdrop(
            live.backdrop,
            window.is_background_appearance_drawn() && !cfg!(target_os = "linux"),
        ),
        corner: live.corner,
        theme: live.theme,
        always_on_top: live.always_on_top,
        // The request itself, so an embedder's call reads back as the page's does.
        hdr_output: sk_tree::surface::hdr_output_requested(None),
        opacity: controls::window_alpha(),
        traffic_light: window
            .vn_traffic_light_position()
            .map(|p| (p.x.as_f32(), p.y.as_f32())),
        native_buttons: window.vn_window_buttons_rect().map(|b| {
            [
                b.origin.x.as_f32(),
                b.origin.y.as_f32(),
                b.size.width.as_f32(),
                b.size.height.as_f32(),
            ]
        }),
        buttons_visible: controls::buttons_visible(),
        all_workspaces: controls::all_workspaces(),
        title_bar_height: live.title_bar_height,
        fallback_titlebar: live.fallback_titlebar,
        overlay: live.overlay.filter(|_| controls::buttons_visible()),
    };
    #[cfg(not(target_os = "windows"))]
    let snapshot = posix::refine(snapshot, window);
    snapshot
}

/// The Window Controls Overlay rect (`env(titlebar-area-*)`); zero with `visible: false` when the strip is not content's.
fn titlebar_area(s: &Snapshot) -> (bool, (f32, f32, f32, f32)) {
    let visible = display_mode(s.fullscreen) == sk_css::DisplayMode::WindowControlsOverlay
        && !s.fullscreen
        && !s.minimized
        && !s.fallback_titlebar;
    if !visible {
        return (false, (0.0, 0.0, 0.0, 0.0));
    }
    let cluster = if s.overlay.is_some() {
        Overlay::width()
    } else {
        0.0
    };
    // Caption buttons sit on the right: the area keeps `x = 0` and loses width.
    (
        true,
        (
            0.0,
            0.0,
            (s.inner_width - cluster).max(0.0),
            s.title_bar_height,
        ),
    )
}

/// [`titlebar_area`] past the macOS traffic lights, which sit at its left end.
fn titlebar_rect(s: &Snapshot) -> (bool, (f32, f32, f32, f32)) {
    let (visible, (x, y, w, h)) = titlebar_area(s);
    #[cfg(not(target_os = "windows"))]
    if visible && s.buttons_visible {
        let left = posix::titlebar_inset() + s.traffic_light.map_or(0., |(x, _)| x - 12.);
        return (true, (x + left, y, (w - left).max(0.0), h));
    }
    (visible, (x, y, w, h))
}

/// Whether the host or the OS draws the caption buttons, so the app must not draw its own.
fn host_controls(s: &Snapshot) -> bool {
    s.overlay.is_some() || (cfg!(target_os = "macos") && s.buttons_visible)
}

fn window_buttons_rect(s: &Snapshot) -> Option<[f32; 4]> {
    if !s.buttons_visible || s.minimized {
        return None;
    }
    if let Some(rect) = s.native_buttons {
        return Some(rect);
    }
    if s.fullscreen || s.overlay.is_none() {
        return None;
    }
    let width = Overlay::width().min(s.client.0);
    Some([s.client.0 - width, 0., width, s.title_bar_height])
}

fn css_env(s: &Snapshot, dark: bool, reduce_motion: bool) -> sk_css::Env {
    let (dark, reduce_motion) = crate::media_preferences::scheme(dark, reduce_motion);
    let (visible, t) = titlebar_rect(s);
    let power = crate::power::state();
    let (fine_pointer, coarse_pointer) = pointing_devices();
    sk_css::Env {
        viewport_width: s.inner_width,
        viewport_height: s.inner_height,
        dark,
        reduce_motion,
        scale_factor: s.scale,
        display_mode: display_mode(s.fullscreen),
        titlebar_area: visible.then_some([t.0, t.1, t.2, t.3]),
        fine_pointer,
        coarse_pointer,
        safe_area_insets: [0.0; 4],
        reduce_transparency: crate::transparency::reduce_transparency(),
        device_size: device_size(s.screen.0, s.screen.1, (s.inner_width, s.inner_height)),
        power_scheme: power.scheme,
        compute_pressure: power.pressure,
        ..crate::media_preferences::environment()
    }
}

/// The monitor's size in CSS px, the viewport while no display is known.
fn device_size(width: f32, height: f32, viewport: (f32, f32)) -> (f32, f32) {
    if width > 0.0 && height > 0.0 {
        (width, height)
    } else {
        viewport
    }
}

fn os_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
    )
}

/// What `prefers-color-scheme` answers: `appWindow.theme`, or the OS's setting under `system`.
pub fn effective_dark(window: &Window) -> bool {
    LIVE.with(|l| l.borrow().theme).is_dark(os_dark(window))
}

thread_local! {
    static OS_DARK_SEEN: RefCell<std::collections::HashMap<sk_tree::WinKey, bool>> =
        RefCell::new(std::collections::HashMap::new());
}

/// Keeps a window's dark mode on `appWindow.theme`. On Windows gpui rewrites the OS appearance on
/// an OS theme change, which would undo a forced theme, so the first frame after a change (a
/// window's first included) writes the forced one back; nothing is written under `system`. On
/// macOS each frame checks the window's own `NSAppearance`, which also covers pop-outs opened
/// later and a view moved into another window.
pub(crate) fn keep_theme(window: &Window) {
    #[cfg(target_os = "macos")]
    appearance::keep(
        crate::popout_mac::view_of(
            <Window as HasWindowHandle>::window_handle(window)
                .ok()
                .map(|h| h.as_raw()),
        ),
        LIVE.with(|l| l.borrow().theme),
    );
    if !cfg!(target_os = "windows") {
        return;
    }
    let key = sk_tree::windows::key(window);
    // Owned menu windows first enter the HWND registry on their first frame.
    let Some(hwnd) = hwnd_of(key).or_else(|| capture_hwnd(window)) else {
        return;
    };
    let os = os_dark(window);
    if OS_DARK_SEEN.with(|m| m.borrow_mut().insert(key, os)) == Some(os) {
        return;
    }
    let theme = LIVE.with(|l| l.borrow().theme);
    if theme != Theme::System {
        win::set_dark_mode_for(hwnd, theme.is_dark(os));
    }
}

fn apply_theme(theme: Theme, window: &Window) {
    LIVE.with(|l| l.borrow_mut().theme = theme);
    // Before `os_dark` is read: AppKit updates the effective appearance at once, so under
    // `system` the read is the OS's and not the theme just cleared.
    #[cfg(target_os = "macos")]
    {
        appearance::set_app(theme);
        let views: Vec<usize> = NATIVE_WINDOWS.with(|w| {
            w.borrow()
                .values()
                .map(|&h| crate::popout_mac::view_of(Some(h)))
                .collect()
        });
        for view in views {
            appearance::keep(view, theme);
        }
    }
    let dark = theme.is_dark(os_dark(window));
    let hwnds: Vec<isize> =
        HWND_CACHE.with(|m| m.borrow().values().copied().filter(|&h| h != 0).collect());
    for h in hwnds {
        win::set_dark_mode_for(h, dark);
    }
}

/// The CSS environment of a `<SkWindow>` pop-out; `viewport` is the box its painted root was laid out at.
pub fn popout_env(
    window: &Window,
    cx: &gpui::App,
    viewport: (f32, f32),
    os_chrome: bool,
    title_bar_height: f32,
) -> sk_css::Env {
    keep_theme(window);
    let (dark, reduce_motion) =
        crate::media_preferences::scheme(effective_dark(window), cx.reduce_motion());
    let display_mode = if os_chrome {
        sk_css::DisplayMode::Standalone
    } else {
        sk_css::DisplayMode::WindowControlsOverlay
    };
    let titlebar_area = (!os_chrome).then_some([0.0, 0.0, viewport.0, title_bar_height]);
    let monitor = window.display(cx).map(|d| d.bounds().size);
    let power = crate::power::state();
    let (fine_pointer, coarse_pointer) = pointing_devices();
    sk_css::Env {
        viewport_width: viewport.0,
        viewport_height: viewport.1,
        dark,
        // An OS preference; a second pushed value would stomp the one animator.
        reduce_motion,
        scale_factor: window.scale_factor(),
        display_mode,
        titlebar_area,
        power_scheme: power.scheme,
        compute_pressure: power.pressure,
        fine_pointer,
        coarse_pointer,
        safe_area_insets: [0.0; 4],
        reduce_transparency: crate::transparency::reduce_transparency(),
        device_size: device_size(
            monitor.map_or(0.0, |s| f32::from(s.width)),
            monitor.map_or(0.0, |s| f32::from(s.height)),
            viewport,
        ),
        ..crate::media_preferences::environment()
    }
}

/// `pointer`, `hover` and their `any-` forms: whether a fine pointer that hovers and a coarse one
/// are there now. A pen digitizer is neither.
fn pointing_devices() -> (bool, bool) {
    #[cfg(target_os = "windows")]
    return gpui_platform_windows::pointer_kinds_present();
    #[cfg(target_os = "linux")]
    return (
        gpui_platform::linux_mouse_present(),
        gpui_platform::linux_max_touch_points() > 0,
    );
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    (true, false)
}

fn rect(t: (f32, f32, f32, f32)) -> Json {
    Json::obj(vec![
        ("x", Json::n(t.0)),
        ("y", Json::n(t.1)),
        ("width", Json::n(t.2)),
        ("height", Json::n(t.3)),
    ])
}

fn snapshot_json(s: &Snapshot) -> String {
    let mode = display_mode(s.fullscreen);
    let (wco_visible, titlebar) = titlebar_rect(s);
    let cfg = config();
    Json::obj(vec![
        ("innerWidth", Json::n(s.inner_width)),
        ("innerHeight", Json::n(s.inner_height)),
        ("outer", rect(s.outer)),
        ("content", rect(s.content)),
        ("devicePixelRatio", Json::n(s.scale)),
        ("maximized", Json::Bool(s.maximized)),
        ("minimized", Json::Bool(s.minimized)),
        ("visible", Json::Bool(s.visible)),
        ("fullscreen", Json::Bool(s.fullscreen)),
        ("opacity", Json::n(s.opacity)),
        (
            "trafficLightPosition",
            s.traffic_light.map_or(Json::Null, |(x, y)| {
                Json::obj(vec![("x", Json::n(x)), ("y", Json::n(y))])
            }),
        ),
        ("visibleOnAllWorkspaces", Json::Bool(s.all_workspaces)),
        ("focused", Json::Bool(s.focused)),
        ("cloaked", Json::Bool(s.cloaked)),
        ("occluded", Json::Bool(s.occluded)),
        ("title", Json::s(s.title.clone())),
        ("backdrop", Json::s(s.backdrop.as_str())),
        ("effectiveBackdrop", Json::s(s.effective_backdrop.as_str())),
        ("theme", Json::s(s.theme.as_str())),
        (
            "systemDarkMode",
            match win::dark_mode() {
                Some(v) => Json::Bool(v),
                None => Json::Null,
            },
        ),
        (
            "systemBackdrop",
            match win::system_backdrop() {
                Some(v) => Json::n(v as f64),
                None => Json::Null,
            },
        ),
        ("alwaysOnTop", Json::Bool(s.always_on_top)),
        ("hdrOutput", Json::Bool(s.hdr_output)),
        (
            "corner",
            match s.corner {
                WindowCorner::Radius(radius) => Json::n(radius),
                named => Json::s(named.name()),
            },
        ),
        ("displayMode", Json::s(mode.as_str())),
        (
            "titleBarStyle",
            Json::s(match cfg.title_bar_style {
                TitleBarStyle::Default => "default",
                TitleBarStyle::Hidden => "hidden",
            }),
        ),
        ("titleBarOverlayVisible", Json::Bool(wco_visible)),
        ("titleBarArea", rect(titlebar)),
        ("fallbackTitleBar", Json::Bool(s.fallback_titlebar)),
        ("hostControls", Json::Bool(host_controls(&s))),
        ("clientWidth", Json::n(s.client.0)),
        ("clientHeight", Json::n(s.client.1)),
        (
            "contentInset",
            Json::obj(vec![
                ("left", Json::n(s.content_inset.0)),
                ("top", Json::n(s.content_inset.1)),
                ("right", Json::n(s.content_inset.2)),
                ("bottom", Json::n(s.content_inset.3)),
            ]),
        ),
        (
            "screen",
            Json::obj(vec![
                ("width", Json::n(s.screen.0)),
                ("height", Json::n(s.screen.1)),
                ("availWidth", Json::n(s.screen.2)),
                ("availHeight", Json::n(s.screen.3)),
                ("availLeft", Json::n(s.screen.4)),
                ("availTop", Json::n(s.screen.5)),
                ("isExtended", Json::Bool(s.displays > 1)),
            ]),
        ),
    ])
    .to_json()
}

fn publish_viewport(s: &Snapshot) {
    let (_, _, outer_w, outer_h) = s.outer;
    JsRuntime::with(|rt| unsafe {
        sk_runtime::redjs::ffi::redjs_dom_set_viewport(
            rt.raw(),
            s.inner_width.round() as i32,
            s.inner_height.round() as i32,
            outer_w.round() as i32,
            outer_h.round() as i32,
            f64::from(s.scale),
        )
    });
}

thread_local! {
    static PREV: RefCell<Option<Snapshot>> = const { RefCell::new(None) };
    static BOOTED: Cell<bool> = const { Cell::new(false) };
}

/// Runs inside `pump_frame`'s `Phase::Commit` before `rt.pump`, and from `platform_changed`. Order
/// is the contract: drain queued mutators, snapshot, resize on a viewport/DPI change, visibility,
/// then the window events. Resize before them makes `fullscreenchange` fire after the
/// viewport has resized, as the Fullscreen spec requires.
pub fn pump(window: &mut Window, cx: &mut gpui::App) {
    drain_pending(window, cx);
    // Before the snapshot so `effectiveBackdrop` describes a queued backdrop.
    sync_backdrop(window, false);

    let s = snapshot(window, cx);
    SNAPSHOT.with(|c| *c.borrow_mut() = s.clone());
    let prev = PREV.with(|p| p.borrow().clone());
    #[cfg(target_os = "windows")]
    if prev
        .as_ref()
        .is_some_and(|p| p.display_scale != s.display_scale)
    {
        crate::popout::primary_scale_changed(cx);
    }

    let ctx = JsRuntime::with(|rt| rt.raw());

    // Before anything fires: renderers re-read `appWindow` before `resize` handlers run.
    if prev.as_ref().is_none_or(|p| *p != s) {
        app::changed();
    }

    // Before `resize`, so `matchMedia` in its handlers sees the new environment.
    keep_theme(window);
    let dark = effective_dark(window);
    JsRuntime::with(|rt| crate::power::refresh(rt, window, cx, !hidden(&s)));
    if sk_tree::set_env(css_env(&s, dark, cx.reduce_motion())) {
        web::note_env_changed();
    }

    publish_viewport(&s);
    // Ahead of the global `resize` below, which dispatches synchronously.
    let starts = LOOP_STARTS.swap(0, std::sync::atomic::Ordering::AcqRel);
    let start_kinds: Vec<&str> = [(LOOP_MOVE, "movestart"), (LOOP_RESIZE, "resizestart")]
        .into_iter()
        .filter(|(kind, _)| starts & kind != 0)
        .map(|(_, name)| name)
        .collect();
    if !start_kinds.is_empty() {
        IN_DISPATCH.with(|f| f.set(true));
        app::dispatch(&start_kinds);
        IN_DISPATCH.with(|f| f.set(false));
    }
    // The first pump fires `resize` too.
    let viewport_moved = prev.as_ref().is_none_or(|p| {
        p.inner_width != s.inner_width || p.inner_height != s.inner_height || p.scale != s.scale
    });
    if viewport_moved {
        unsafe {
            sk_runtime::redjs::ffi::redjs_dom_resize(
                ctx,
                s.inner_width.round() as i32,
                s.inner_height.round() as i32,
                s.scale as f64,
            )
        };
    }

    // Also seeds visibility if window init made no publication.
    publish_visibility(&s);

    let mut kinds: Vec<&str> = Vec::new();
    match &prev {
        None => kinds.push("boot"),
        Some(p) => {
            if viewport_moved {
                kinds.push("resize");
            }
            if p.maximized != s.maximized {
                kinds.push(if s.maximized {
                    "maximize"
                } else {
                    "unmaximize"
                });
            }
            if p.minimized != s.minimized {
                kinds.push(if s.minimized { "minimize" } else { "restore" });
            }
            if !cfg!(target_os = "macos") && p.fullscreen != s.fullscreen {
                kinds.push(if s.fullscreen {
                    "will-enter-fullscreen"
                } else {
                    "will-exit-fullscreen"
                });
                kinds.push("fullscreenchange");
            }
            if backdrop_moved(p, &s) {
                kinds.push("backdropchange");
            }
            if p.focused != s.focused {
                kinds.push(if s.focused { "focus" } else { "blur" });
            }
            if p.outer.0 != s.outer.0 || p.outer.1 != s.outer.1 {
                kinds.push("move");
            }
            if p.inner_width != s.inner_width
                || p.scale != s.scale
                || p.maximized != s.maximized
                || p.fullscreen != s.fullscreen
                || p.title_bar_height != s.title_bar_height
                || p.fallback_titlebar != s.fallback_titlebar
                || p.traffic_light != s.traffic_light
                || p.native_buttons != s.native_buttons
                || p.buttons_visible != s.buttons_visible
                || p.overlay.is_some() != s.overlay.is_some()
            {
                kinds.push("geometrychange");
            }
        }
    }
    for event in NATIVE_FULLSCREEN_EVENTS.take() {
        use gpui::WindowFullscreenTransition::*;
        match event {
            Will(on) => {
                FULLSCREEN_TARGET.set(Some(on));
                kinds.push(if on {
                    "will-enter-fullscreen"
                } else {
                    "will-exit-fullscreen"
                });
            }
            Did(_) => {
                FULLSCREEN_TARGET.set(None);
                kinds.push("fullscreenchange");
            }
            Cancelled(on) => {
                FULLSCREEN_TARGET.set(None);
                kinds.push(if on {
                    "cancel-enter-fullscreen"
                } else {
                    "cancel-exit-fullscreen"
                });
            }
        }
    }
    if FULLSCREEN_TARGET.get().is_none() {
        if let Some((on, fade)) = FULLSCREEN_WANTED.take() {
            PENDING.with(|ops| ops.borrow_mut().push_back(Op::Fullscreen(on, fade)));
            window.refresh();
        }
    }
    let ends = LOOP_ENDS.swap(0, std::sync::atomic::Ordering::AcqRel);
    if ends & LOOP_MOVE != 0 {
        kinds.push("moveend");
    }
    if ends & LOOP_RESIZE != 0 {
        kinds.push("resizeend");
    }
    PREV.with(|p| *p.borrow_mut() = Some(s.clone()));

    IN_DISPATCH.with(|f| f.set(true));
    app::dispatch(&kinds);
    web::dispatch_media_changes();
    screens::pump(window, cx);
    IN_DISPATCH.with(|f| f.set(false));
}

fn backdrop_moved(p: &Snapshot, s: &Snapshot) -> bool {
    p.backdrop != s.backdrop || p.effective_backdrop != s.effective_backdrop
}

/// Hands gpui `appWindow.backdrop` if it differs from the last one given; `force` re-applies regardless.
fn sync_backdrop(window: &mut Window, force: bool) {
    let want = LIVE.with(|l| l.borrow().backdrop);
    if !force && APPLIED_BACKDROP.with(|a| a.get()) == Some(want) {
        return;
    }
    APPLIED_BACKDROP.with(|a| a.set(Some(want)));
    window.set_background_appearance(want.to_gpui());
    // The renderer reads the appearance when it draws; without a frame `material -> none` would stay see-through.
    window.refresh();
}

fn sync_corner(window: &mut Window) {
    let (corner, backdrop) = LIVE.with(|l| {
        let l = l.borrow();
        (l.corner, l.backdrop)
    });
    let os_chrome = config().title_bar_style == TitleBarStyle::Default;
    let corner = resolve_corner(corner, backdrop, os_chrome);
    if APPLIED_CORNER.with(|a| a.replace(corner)) == corner {
        return;
    }
    #[cfg(target_os = "windows")]
    sk_tree::context_menu::set_window_corner(window, corner);
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

/// Retires the fallback titlebar the first frame the app paints its own drag region.
pub fn note_painted_frame() {
    if !sk_tree::painted_drag_region() {
        return;
    }
    let retired = LIVE.with(|l| {
        let mut l = l.borrow_mut();
        if !l.fallback_titlebar {
            return false;
        }
        l.fallback_titlebar = false;
        true
    });
    if retired {
        log::debug!("the app painted a `window-drag: move` region; the fallback titlebar retires");
    }
}

/// Fires `DOMContentLoaded` + `load` once, after the app bundle has evaluated.
pub fn content_loaded() {
    if BOOTED.with(|b| b.replace(true)) {
        return;
    }
    JsRuntime::with(|rt| unsafe { sk_runtime::redjs::ffi::redjs_dom_content_loaded(rt.raw()) });
}

/// A user close request: `close-requested`, then `beforeunload`; either may keep the window.
pub fn should_close() -> bool {
    let closing = app::close_requested();
    #[cfg(sk_devtools)]
    crate::devtools::debugger::close_answered(closing);
    closing
}

#[derive(Clone)]
enum Op {
    Control(controls::Action),
    Title(String),
    Minimize,
    Maximize,
    Unmaximize,
    ToggleMaximize,
    Close,
    UserClose,
    Fullscreen(bool, bool),
    Activate(bool),
    #[cfg(target_os = "linux")]
    #[cfg_attr(not(feature = "notifications"), allow(dead_code))]
    ActivateWithToken(String),
    Bounds {
        x: Option<f32>,
        y: Option<f32>,
        w: Option<f32>,
        h: Option<f32>,
        content: bool,
    },
    Center,
    AlwaysOnTop(bool),
    HdrOutput(bool),
    Corner(WindowCorner),
    FinalColorParams(Option<u64>, [f32; 16]),
    SetBackdrop(Backdrop),
    SetTheme(Theme),
    StartDragging,
    /// `None`: the edge nearest the pointer.
    StartResizeDragging(Option<gpui::ResizeEdge>),
    Hide,
}

/// Tauri's `ResizeDirection` names.
fn resize_direction(name: &str) -> Option<gpui::ResizeEdge> {
    use gpui::ResizeEdge::*;
    Some(match name {
        "North" => Top,
        "NorthEast" => TopRight,
        "East" => Right,
        "SouthEast" => BottomRight,
        "South" => Bottom,
        "SouthWest" => BottomLeft,
        "West" => Left,
        "NorthWest" => TopLeft,
        _ => return None,
    })
}

/// Within this many CSS px of two edges, the pointer picks the corner between them.
const RESIZE_CORNER: f32 = 8.0;

/// The edge nearest `(x, y)` in a `width` × `height` client area.
fn resize_edge_at(x: f32, y: f32, width: f32, height: f32) -> gpui::ResizeEdge {
    use gpui::ResizeEdge::*;
    let (left, dx) = if x < width / 2.0 {
        (true, x)
    } else {
        (false, width - x)
    };
    let (top, dy) = if y < height / 2.0 {
        (true, y)
    } else {
        (false, height - y)
    };
    if dx <= RESIZE_CORNER && dy <= RESIZE_CORNER {
        match (left, top) {
            (true, true) => TopLeft,
            (true, false) => BottomLeft,
            (false, true) => TopRight,
            (false, false) => BottomRight,
        }
    } else if dx <= dy {
        if left {
            Left
        } else {
            Right
        }
    } else if top {
        Top
    } else {
        Bottom
    }
}

/// `SetWindowPos` sends `WM_SIZE`/`WM_MOVE` re-entrantly inside `Phase::Commit`, where `App` is
/// already borrowed: gpui's `on_resize` update fails (swallowed) and `Window::viewport_size` would
/// stay stale. This does what the swallowed callback would have done.
fn resync_bounds(window: &mut Window, cx: &mut gpui::App) {
    window.bounds_changed(cx);
}

/// Closes the app as `appWindow.close()` does (`why` names it in the `[shutdown]` line); pop-outs
/// go with the primary, which is removed after any file dialog it owns closes.
pub(crate) fn close_primary(why: &'static str, window: &mut Window, cx: &mut gpui::App) {
    crate::shutdown::begin(why);
    if crate::popout::count() > 0 {
        crate::popout::close_all(cx);
    }
    if !sk_desktop::dialog::owner_closing(sk_tree::windows::key(window)) {
        window.remove_window();
    } else {
        // gpui's own handle, not raw-window-handle's.
        let handle = gpui::Window::window_handle(window);
        cx.defer(move |cx| crate::dialogs::remove_window(handle, cx));
    }
}

fn apply(op: Op, window: &mut Window, cx: &mut gpui::App) {
    if matches!(op, Op::Activate(true)) {
        controls::restore_alpha_on_show(window);
    }
    if matches!(
        op,
        Op::Center | Op::Fullscreen(..) | Op::Minimize | Op::Maximize | Op::Bounds { .. }
    ) {
        controls::cancel_glide();
    }
    #[cfg(not(target_os = "windows"))]
    let Some(op) = posix::apply(op, window, cx) else {
        return;
    };
    match op {
        #[cfg(target_os = "linux")]
        Op::ActivateWithToken(token) => {
            use std::sync::atomic::Ordering;
            if !crate::quiet::never_focus() {
                controls::restore_alpha_on_show(window);
                if APP_HIDDEN.swap(false, Ordering::AcqRel) {
                    window.show_window(false, || true, |_| {});
                }
                REVEALED.store(true, Ordering::Release);
                window.activate_window_with_token(&token);
            }
        }
        Op::Control(action) => controls::apply(action, window, cx),
        Op::Title(t) => {
            window.set_window_title(&t);
            LIVE.with(|l| l.borrow_mut().title = t);
            if fallback_titlebar() {
                cx.defer(crate::refresh_main);
            }
        }
        Op::Minimize => window.minimize_window(),
        // `zoom_window` does not toggle, so the verbs stay distinct.
        Op::Maximize => window.zoom_window(),
        Op::Unmaximize => win::restore(),
        Op::ToggleMaximize => {
            if win::is_zoomed() || window.is_maximized() {
                win::restore();
            } else {
                window.zoom_window();
            }
        }
        Op::Close => close_primary("close()", window, cx),
        Op::UserClose => {
            if should_close() {
                cancel_startup_reveal();
                close_primary("a close request (caption button)", window, cx);
            }
        }
        // `toggle_fullscreen` toggles, so guard with the live state.
        Op::Fullscreen(on, fade) => {
            if let Some(target) = FULLSCREEN_TARGET.get() {
                FULLSCREEN_WANTED.set((target != on).then_some((on, fade)));
            } else if window.is_fullscreen() != on {
                if cfg!(target_os = "macos") {
                    FULLSCREEN_TARGET.set(Some(on));
                }
                if fade && !cx.reduce_motion() {
                    window.vn_toggle_fullscreen_faded();
                } else {
                    window.toggle_fullscreen();
                }
            }
        }
        Op::Activate(raise)
            if raise && APP_HIDDEN.swap(false, std::sync::atomic::Ordering::AcqRel) =>
        {
            let focus = !crate::quiet::never_focus();
            let showing = window.show_window(focus, || true, |_| {});
            if focus {
                REVEALED.store(true, std::sync::atomic::Ordering::Release);
                // AppKit's show already makes the window key. Another queued activation can
                // target the NSWindow that the show just replaced with its workspace panel.
                if !cfg!(target_os = "macos") || !showing {
                    window.activate_window();
                }
            }
        }
        // A test host neither raises nor flashes the taskbar.
        Op::Activate(_) if crate::quiet::never_focus() => {}
        Op::Activate(raise) => {
            if raise {
                REVEALED.store(true, std::sync::atomic::Ordering::Release);
                window.activate_window();
            } else {
                window.request_attention();
            }
        }
        Op::Bounds {
            x,
            y,
            w,
            h,
            content,
        } => write_bounds(window, cx, x, y, w, h, content),
        Op::Center => {
            let s = SNAPSHOT.with(|s| s.borrow().clone());
            let (_, _, ow, oh) = s.outer;
            let (_, _, aw, ah, al, at) = s.screen;
            win::set_frame(
                Some((
                    (al + (aw - ow) / 2.0) * s.display_scale,
                    (at + (ah - oh) / 2.0) * s.display_scale,
                )),
                None,
            );
            resync_bounds(window, cx);
        }
        Op::AlwaysOnTop(on) => {
            win::set_always_on_top(on);
            LIVE.with(|l| l.borrow_mut().always_on_top = on);
        }
        Op::HdrOutput(on) => sk_tree::surface::request_hdr_output(None, on),
        Op::Corner(corner) => {
            LIVE.with(|l| l.borrow_mut().corner = corner);
            sync_corner(window);
        }
        Op::FinalColorParams(None, params) => window.set_final_color_params(params),
        Op::FinalColorParams(Some(id), params) => {
            crate::popout::with_window(id, cx, |popout, _| popout.set_final_color_params(params));
        }
        // Kept while fullscreen suspends it: leaving draws the last backdrop asked for.
        Op::SetBackdrop(b) => {
            LIVE.with(|l| l.borrow_mut().backdrop = b);
            sync_backdrop(window, true);
            sync_corner(window);
        }
        Op::SetTheme(t) => {
            apply_theme(t, window);
            // The env is re-read next frame; nothing else may be painting.
            window.refresh();
        }
        Op::StartDragging => {
            window.start_window_move();
            system_loop_started(false);
        }
        Op::StartResizeDragging(edge) => {
            let edge = edge.unwrap_or_else(|| {
                let at = window.mouse_position();
                let size = window.viewport_size();
                resize_edge_at(
                    at.x.as_f32(),
                    at.y.as_f32(),
                    size.width.as_f32(),
                    size.height.as_f32(),
                )
            });
            window.start_window_resize(edge);
            if window.is_resizable() {
                system_loop_started(true);
            }
        }
        Op::Hide => {
            if !win::hide() {
                window.minimize_window();
            }
            APP_HIDDEN.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

/// `(x, y, width, height)` of the work area of the monitor nearest the physical rect, in physical px.
#[cfg(target_os = "windows")]
fn work_area_at(x: f32, y: f32, w: f32, h: f32) -> Option<(f32, f32, f32, f32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    let r = RECT {
        left: x.round() as i32,
        top: y.round() as i32,
        right: (x + w).round() as i32,
        bottom: (y + h).round() as i32,
    };
    let m = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) };
    if m.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        return None;
    }
    let a = info.rcWork;
    Some((
        a.left as f32,
        a.top as f32,
        (a.right - a.left) as f32,
        (a.bottom - a.top) as f32,
    ))
}

fn write_bounds(
    window: &mut Window,
    cx: &mut gpui::App,
    x: Option<f32>,
    y: Option<f32>,
    w: Option<f32>,
    h: Option<f32>,
    content: bool,
) {
    let (w, h) = controls::limit_request(window, cx, w, h, content);
    #[cfg(target_os = "windows")]
    apply_bounds(window, cx, x, y, w, h, content);
    #[cfg(not(target_os = "windows"))]
    posix::set_bounds(window, x, y, w, h, content);
}

/// Clamps to the target monitor's work area and applies the whole frame in one Win32 call.
#[cfg(target_os = "windows")]
fn apply_bounds(
    window: &mut Window,
    cx: &mut gpui::App,
    x: Option<f32>,
    y: Option<f32>,
    w: Option<f32>,
    h: Option<f32>,
    content: bool,
) {
    let s = snapshot(window, cx);
    let scale = s.display_scale;
    let cur = if content { s.content } else { s.outer };
    let (ox, oy, ow, oh) = s.outer;
    let frame = if content {
        (ow - s.content.2, oh - s.content.3)
    } else {
        (0.0, 0.0)
    };
    let mut nw = w.unwrap_or(cur.2).max(1.0);
    let mut nh = h.unwrap_or(cur.3).max(1.0);
    let mut nx = x.unwrap_or(ox);
    let mut ny = y.unwrap_or(oy);
    if content && x.is_some() {
        nx -= s.content.0 - ox;
    }
    if content && y.is_some() {
        ny -= s.content.1 - oy;
    }
    let sized = w.is_some() || h.is_some();
    let (tw, th) = if sized {
        (nw + frame.0, nh + frame.1)
    } else {
        (ow, oh)
    };
    // The work area of the monitor the target rect lands on, so a window can move to another one.
    let (al, at, aw, ah) = work_area_at(nx * scale, ny * scale, tw * scale, th * scale)
        .map(|(l, t, w, h)| (l / scale, t / scale, w / scale, h / scale))
        .unwrap_or((s.screen.4, s.screen.5, s.screen.2, s.screen.3));

    if sized && aw > 0.0 {
        nw = nw.min(aw - frame.0).max(1.0);
        nh = nh.min(ah - frame.1).max(1.0);
    }
    let (tw, th) = if sized {
        (nw + frame.0, nh + frame.1)
    } else {
        (ow, oh)
    };
    let position = (x.is_some() || y.is_some()).then(|| {
        if aw > 0.0 {
            nx = nx.clamp(al, (al + aw - tw).max(al));
            ny = ny.clamp(at, (at + ah - th).max(at));
        }
        (nx * scale, ny * scale)
    });
    let outer_size = sized.then_some((tw * scale, th * scale));
    if win::set_frame(position, outer_size) {
        resync_bounds(window, cx);
    } else if sized {
        window.resize(gpui::size(gpui::px(nw), gpui::px(nh)));
    }
}

/// Applies now if a `Phase::Commit` is live and not inside dispatch; otherwise queues.
fn submit(op: Op) {
    if IN_DISPATCH.with(|f| f.get()) {
        PENDING.with(|p| p.borrow_mut().push_back(op));
        return;
    }
    let applied = with_commit(|window, cx| {
        if sk_tree::windows::key(window) != PRIMARY_WINDOW.with(Cell::get) {
            cx.defer(crate::refresh_main);
            return false;
        }
        apply(op.clone(), window, cx);
        true
    })
    .unwrap_or(false);
    if !applied {
        PENDING.with(|p| p.borrow_mut().push_back(op));
    }
}

/// Addresses the primary window even when JS was entered from a pop-out.
pub(crate) fn element_fullscreen(on: Option<bool>) -> bool {
    let current = SNAPSHOT.with(|snapshot| snapshot.borrow().fullscreen);
    if let Some(on) = on {
        PENDING.with(|pending| pending.borrow_mut().push_back(Op::Fullscreen(on, false)));
    }
    current
}

/// Closes without asking: the embedder's `Handle::close`, a tray `role: "quit"`. Main thread, outside any JS call.
pub(crate) fn request_close() {
    page_hide();
    submit(Op::Close);
}

/// A close the user asked for from app-drawn chrome: asked as a `WM_CLOSE` is (`close-requested`,
/// `beforeunload`, then `pagehide`). Applied at the top of the next frame, outside any JS call.
pub(crate) fn request_user_close() {
    PENDING.with(|p| p.borrow_mut().push_back(Op::UserClose));
}

/// Dispatches `pagehide` once per session; the JS side ignores repeats. Outside any JS call.
pub(crate) fn page_hide() {
    app::page_hide();
}

/// Main thread.
#[cfg(not(target_os = "windows"))]
pub(crate) fn request_minimize() {
    submit(Op::Minimize);
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn request_toggle_maximize() {
    submit(Op::ToggleMaximize);
}

/// Goes through gpui's activation path, which applies a hidden window's stored placement before showing it.
pub(crate) fn request_activate() {
    submit(Op::Activate(true));
}

#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "notifications"), allow(dead_code))]
pub(crate) fn activate_with_token(token: String) {
    submit(Op::ActivateWithToken(token));
}

/// Set once the primary window is first raised; after that a hidden start is no longer unreachable.
static REVEALED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `appWindow.hide()` ran; the next raise shows the window again (gpui's activation only shows a hidden start).
static APP_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn revealed() -> bool {
    REVEALED.load(std::sync::atomic::Ordering::Acquire)
}

fn drain_pending(window: &mut Window, cx: &mut gpui::App) {
    loop {
        let Some(op) = PENDING.with(|p| p.borrow_mut().pop_front()) else {
            return;
        };
        apply(op, window, cx);
    }
}

// A debug view of the window state; re-reads the window under a live Commit.
host_fn!(fn sk_window_state(_g, _args) {
    app::refresh();
    let json = SNAPSHOT.with(|s| snapshot_json(&s.borrow()));
    JsRuntime::with(|rt| rt.ctx().string(&json)).0
});

host_fn!(fn sk_window_verb(g, args) {
    let verb = unsafe { read_string(g, args.arg(0).0) }.unwrap_or_default();
    match verb.as_str() {
        "minimize" => submit(Op::Minimize),
        "maximize" => submit(Op::Maximize),
        "unmaximize" => submit(Op::Unmaximize),
        "toggleMaximize" => submit(Op::ToggleMaximize),
        "close" => submit(Op::Close),
        "center" => submit(Op::Center),
        "startDragging" => submit(Op::StartDragging),
        "hide" => submit(Op::Hide),
        "show" => request_activate(),
        other => advise(&format!("unknown appWindow verb {other:?}")),
    }
    UNDEF
});

fn set_backdrop(name: &str) {
    if crate::embed::pinned_backdrop().is_some() {
        advise("`appWindow.backdrop` is not applied: the embedding program fixed the window's backdrop.");
        return;
    }
    match Backdrop::from_str(name) {
        Some((b, note)) => {
            if let Some(n) = note {
                advise(n);
            }
            let (b, os_note) = b.resolve_for_os();
            if let Some(n) = os_note {
                advise(n);
            }
            submit(Op::SetBackdrop(b));
        }
        None => advise(&format!(
            "unknown `backdrop`: {name:?} — expected mica | mica-alt | tabbed | acrylic | blur | \
             transparent | none."
        )),
    }
}

fn set_theme(name: &str) {
    match Theme::from_str(name) {
        Some(t) => submit(Op::SetTheme(t)),
        None => advise(&format!(
            "unknown `theme`: {name:?} — expected system | light | dark."
        )),
    }
}

/// A corner as the page gives it: a name, or a radius in CSS px.
pub(crate) fn parse_corner(name: Option<&str>, radius: Option<f64>) -> Option<WindowCorner> {
    let corner = name
        .and_then(WindowCorner::parse)
        .or_else(|| radius.and_then(WindowCorner::radius));
    if corner.is_none() {
        advise(
            "unknown `corner`: expected \"system\", \"none\", \"small\", \"round\" or a radius in CSS px.",
        );
    }
    corner
}

/// The corner a window can have: a radius needs a frame with nothing of the system's inside it.
pub(crate) fn resolve_corner(
    corner: WindowCorner,
    backdrop: Backdrop,
    os_chrome: bool,
) -> WindowCorner {
    let reason = match (corner, backdrop) {
        // Square, which the system can do for any window.
        (WindowCorner::Radius(0.), _) => return WindowCorner::None,
        (WindowCorner::Radius(_), _) if os_chrome => "the system draws this window's title bar",
        (WindowCorner::Radius(_), Backdrop::Mica | Backdrop::MicaAlt | Backdrop::Acrylic) => {
            "the system draws this window's backdrop, which it cannot cut"
        }
        _ => return corner,
    };
    if cfg!(target_os = "windows") {
        advise(&format!(
            "a `corner` radius is not applied: {reason}. The window keeps the system's round corner."
        ));
    }
    WindowCorner::Round
}

/// What `setTitleBarOverlay()` and `defineWindow({ titleBarHeight })` ask for.
enum OverlayMode {
    /// Only the height moves; the live cluster stays as it is.
    Keep,
    Off,
    /// Colours are empty when not given.
    On {
        reset: bool,
        color: String,
        symbol_color: String,
    },
}

fn set_overlay(height: Option<f32>, mode: OverlayMode) {
    if let Some(h) = height {
        LIVE.with(|l| l.borrow_mut().title_bar_height = h.max(0.0));
        submit(Op::Control(controls::Action::RefreshTraffic));
        if fallback_titlebar() {
            sk_runtime::with_app(|cx| cx.defer(crate::refresh_main));
        }
    }
    match mode {
        OverlayMode::Keep => {}
        OverlayMode::Off => LIVE.with(|l| l.borrow_mut().overlay = None),
        OverlayMode::On {
            reset,
            color,
            symbol_color,
        } => {
            if config().title_bar_style == TitleBarStyle::Default {
                advise(A27);
                return;
            }
            if cfg!(target_os = "macos") {
                if height.is_none() || !color.is_empty() || !symbol_color.is_empty() {
                    advise(NO_OVERLAY_MACOS);
                }
                return;
            }
            let parse = |s: &str, key: &str| -> Option<u32> {
                if s.is_empty() {
                    return None;
                }
                let c = parse_color(s);
                if c.is_none() {
                    advise(&format!(
                        "`setTitleBarOverlay({{ {key}: {s:?} }})` is not a hex colour — expected \
                         `#rgb`, `#rrggbb` or `#rrggbbaa`. Ignored."
                    ));
                }
                c
            };
            let color = parse(&color, "color");
            let symbol_color = parse(&symbol_color, "symbolColor");
            LIVE.with_borrow_mut(|live| {
                let overlay = live.overlay.get_or_insert_default();
                if reset || color.is_some() {
                    overlay.color = color;
                }
                if reset || symbol_color.is_some() {
                    overlay.symbol_color = symbol_color;
                }
            });
        }
    }
}

const A27: &str =
    "`setTitleBarOverlay()` does nothing under `titleBarStyle: \"default\"` — the OS \
                   draws the caption buttons and owns their colours. The overlay is for \
                   custom-chrome windows.";
const NO_OVERLAY_MACOS: &str =
    "`titleBarOverlay` does nothing on macOS: the traffic lights are the window's caption \
     buttons there, and `env(titlebar-area-x)` starts past them. Draw no caption buttons of \
     your own on macOS.";

/// `None` in fullscreen or while minimised.
pub fn overlay() -> Option<(f32, Overlay, f32)> {
    let s = SNAPSHOT.with(|s| s.borrow().clone());
    if s.fullscreen || s.minimized {
        return None;
    }
    s.overlay
        .map(|o| (s.title_bar_height, o, controls::button_opacity()))
}

// Debug hook: a synthesised click cannot exercise `WM_NCHITTEST`, so read back the hitboxes the last
// frame of one window handed gpui (absent id = the primary).
host_fn!(fn sk_window_hitboxes(_g, args) {
    let key = match args.arg(0).as_number() {
        Some(n) if n > 0.0 => n as u64,
        _ => sk_tree::windows::primary(),
    };
    let items: Vec<Json> = sk_tree::control_hitboxes_in(key)
        .into_iter()
        .map(|(id, area)| {
            Json::obj(vec![
                ("node", Json::n(id as f64)),
                (
                    "area",
                    Json::s(match area {
                        gpui::WindowControlArea::Drag => "drag",
                        gpui::WindowControlArea::NoDrag => "no-drag",
                        gpui::WindowControlArea::Min => "minimize",
                        gpui::WindowControlArea::Max => "maximize",
                        gpui::WindowControlArea::Close => "close",
                    }),
                ),
            ])
        })
        .collect();
    let json = Json::arr(items).to_json();
    JsRuntime::with(|rt| rt.ctx().string(&json)).0
});

// A caption button's activation behaviour: `el.click()` acts as a real press does. Queued, so the
// action (a close asks `close-requested`) runs outside the click's JS.
host_fn!(fn sk_window_control_click(_g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let Some((key, area)) = sk_tree::window_control_at(node) else {
        return Value::boolean(false).0;
    };
    if key != PRIMARY_WINDOW.with(|c| c.get()) {
        return Value::boolean(crate::popout::window_control(key, area)).0;
    }
    let op = match area {
        gpui::WindowControlArea::Min => Op::Minimize,
        gpui::WindowControlArea::Max if !config().maximizable => return Value::boolean(true).0,
        gpui::WindowControlArea::Max => Op::ToggleMaximize,
        gpui::WindowControlArea::Close => {
            request_user_close();
            return Value::boolean(true).0;
        }
        _ => return Value::boolean(false).0,
    };
    PENDING.with(|p| p.borrow_mut().push_back(op));
    Value::boolean(true).0
});

pub fn install(rt: &JsRuntime) {
    let fns: &[(&str, u32, *const std::ffi::c_void)] = &[
        ("__sk_window_state", 0, sk_window_state as *const _),
        ("__sk_window_verb", 1, sk_window_verb as *const _),
        ("__sk_window_hitboxes", 1, sk_window_hitboxes as *const _),
        ("__sk_window_advise", 1, sk_window_advise as *const _),
        (
            "__sk_window_control_click",
            1,
            sk_window_control_click as *const _,
        ),
    ];
    for (name, arity, f) in fns {
        rt.register(name, *arity, *f);
    }
    web::install(rt);
    screens::install(rt);
    app::install(rt);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_loop_start_is_reported_once_and_paired_with_its_end() {
        use std::sync::atomic::Ordering::AcqRel;
        loop_started(LOOP_RESIZE);
        loop_started(LOOP_RESIZE);
        loop_started(LOOP_MOVE);
        assert_eq!(LOOP_STARTS.swap(0, AcqRel), LOOP_RESIZE | LOOP_MOVE);
        loop_started(LOOP_RESIZE);
        assert_eq!(LOOP_STARTS.swap(0, AcqRel), 0);
        loop_ended(LOOP_OPEN.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(LOOP_ENDS.swap(0, AcqRel), LOOP_RESIZE | LOOP_MOVE);
        loop_started(LOOP_RESIZE);
        assert_eq!(LOOP_STARTS.swap(0, AcqRel), LOOP_RESIZE);
        loop_ended(LOOP_RESIZE);
        assert_eq!(LOOP_OPEN.load(std::sync::atomic::Ordering::Acquire), 0);
        LOOP_ENDS.store(0, std::sync::atomic::Ordering::Release);
    }

    #[test]
    fn resize_directions_are_tauris_names_exactly() {
        use gpui::ResizeEdge::*;
        for (name, edge) in [
            ("North", Top),
            ("NorthEast", TopRight),
            ("East", Right),
            ("SouthEast", BottomRight),
            ("South", Bottom),
            ("SouthWest", BottomLeft),
            ("West", Left),
            ("NorthWest", TopLeft),
        ] {
            assert_eq!(resize_direction(name), Some(edge), "{name}");
        }
        for name in ["east", "EAST", "right", "bottom-right", "", " East"] {
            assert_eq!(resize_direction(name), None, "{name:?}");
        }
    }

    #[test]
    fn the_pointer_picks_the_nearest_edge_and_corners_only_close_to_both() {
        use gpui::ResizeEdge::*;
        let at = |x, y| resize_edge_at(x, y, 800.0, 600.0);
        assert_eq!(at(797.0, 300.0), Right);
        assert_eq!(at(797.0, 12.0), Right, "a strip below the corner band");
        assert_eq!(at(2.0, 300.0), Left);
        assert_eq!(at(400.0, 1.0), Top);
        assert_eq!(at(400.0, 598.0), Bottom);
        assert_eq!(at(796.0, 595.0), BottomRight);
        assert_eq!(at(3.0, 4.0), TopLeft);
        assert_eq!(at(792.0, 8.0), TopRight);
        assert_eq!(at(0.0, 599.0), BottomLeft);
        assert_eq!(
            at(790.0, 594.0),
            Bottom,
            "past the band on one axis: the nearer edge"
        );
        assert_eq!(at(400.0, 250.0), Top, "the middle: still the nearest edge");
    }

    #[test]
    fn hex_colours_parse_in_all_three_lengths() {
        assert_eq!(parse_color("#fff"), Some(0xffff_ffff));
        assert_eq!(parse_color("#202020"), Some(0xff20_2020));
        assert_eq!(parse_color("#20202080"), Some(0x8020_2020));
        assert_eq!(parse_color("  #c42b1c  "), Some(0xffc4_2b1c));
        // Not hex: refused rather than painted black.
        assert_eq!(parse_color("rgb(1,2,3)"), None);
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("#zzz"), None);
    }

    #[test]
    fn the_titlebar_rect_is_only_non_zero_when_the_strip_belongs_to_content() {
        let base = Snapshot {
            inner_width: 1000.0,
            title_bar_height: 32.0,
            fallback_titlebar: false,
            ..Snapshot::default()
        };
        assert_eq!(titlebar_area(&base), (true, (0.0, 0.0, 1000.0, 32.0)));

        let hosted = Snapshot {
            fallback_titlebar: true,
            ..base.clone()
        };
        assert_eq!(titlebar_area(&hosted), (false, (0.0, 0.0, 0.0, 0.0)));

        let full = Snapshot {
            fullscreen: true,
            ..base.clone()
        };
        assert_eq!(titlebar_area(&full), (false, (0.0, 0.0, 0.0, 0.0)));
        assert_eq!(
            css_env(&full, false, false).titlebar_area,
            None,
            "`env(titlebar-area-height, 40px)` must not collapse a titlebar to zero in fullscreen"
        );

        let min = Snapshot {
            minimized: true,
            ..base.clone()
        };
        assert_eq!(titlebar_area(&min), (false, (0.0, 0.0, 0.0, 0.0)));
        let cloaked = Snapshot {
            cloaked: true,
            ..base.clone()
        };
        let unfocused = Snapshot {
            focused: false,
            ..base.clone()
        };
        let not_shown = Snapshot {
            visible: false,
            ..base.clone()
        };
        assert!(
            !not_shown.minimized,
            "a hidden window need not be minimized"
        );
        assert_eq!(
            (
                hidden(&base),
                hidden(&min),
                hidden(&cloaked),
                hidden(&unfocused),
                hidden(&not_shown)
            ),
            (false, true, true, false, true)
        );
        let covered = Snapshot {
            occluded: true,
            ..base.clone()
        };
        assert!(
            hidden(&covered),
            "a window other windows cover is a hidden page"
        );

        // A host cluster takes its width off the right (3 x 46 px).
        let overlaid = Snapshot {
            overlay: Some(Overlay::default()),
            ..base.clone()
        };
        assert_eq!(titlebar_area(&overlaid), (true, (0.0, 0.0, 862.0, 32.0)));
    }

    #[test]
    fn backdropchange_follows_the_backdrop_and_what_the_window_draws() {
        let windowed = Snapshot {
            backdrop: Backdrop::Acrylic,
            effective_backdrop: Backdrop::Acrylic,
            ..Snapshot::default()
        };
        let full_glass = Snapshot {
            fullscreen: true,
            ..windowed.clone()
        };
        assert!(
            !backdrop_moved(&windowed, &full_glass),
            "the glass stays in fullscreen"
        );
        let full = Snapshot {
            fullscreen: true,
            effective_backdrop: effective_backdrop(Backdrop::Acrylic, false),
            ..windowed.clone()
        };
        let solid = Snapshot {
            backdrop: Backdrop::None,
            effective_backdrop: Backdrop::None,
            ..windowed.clone()
        };
        assert!(backdrop_moved(&windowed, &full));
        assert!(backdrop_moved(&full, &windowed));
        assert!(backdrop_moved(&windowed, &solid));
        assert!(!backdrop_moved(&full, &full.clone()));
        // A backdrop asked for while fullscreen still fires: the app's choice moved.
        let full_solid = Snapshot {
            backdrop: Backdrop::None,
            ..full.clone()
        };
        assert!(backdrop_moved(&full, &full_solid));
    }

    #[test]
    fn startup_prewarm_does_not_publish_a_hidden_page_or_mask_later_hides() {
        cancel_startup_reveal();
        assert!(
            !startup_visibility(false),
            "visible(false) embedding remains hidden"
        );
        begin_startup_reveal();
        assert!(
            startup_visibility(false),
            "the hidden HWND is only an internal first-frame warm-up"
        );
        assert!(
            startup_visibility(true),
            "the native show completes the warm-up"
        );
        assert!(
            !startup_visibility(false),
            "later explicit hides must be observable"
        );
        begin_startup_reveal();
        cancel_startup_reveal();
        assert!(
            !startup_visibility(false),
            "cancelled startup must not retain the override"
        );
    }

    #[test]
    fn visibility_is_seeded_at_boot_and_only_actual_hidden_edges_publish() {
        let shown = Snapshot::default();
        let hidden = Snapshot {
            visible: false,
            ..shown.clone()
        };
        assert_eq!(visibility_delta(None, &shown), Some(false));
        assert_eq!(visibility_delta(None, &hidden), Some(true));
        assert_eq!(
            visibility_delta(Some(true), &hidden),
            None,
            "the first pump must not repeat the boot publication"
        );
        assert_eq!(
            visibility_delta(Some(true), &shown),
            Some(false),
            "showing restores DOM visibility"
        );
        assert_eq!(
            visibility_delta(Some(false), &hidden),
            Some(true),
            "hiding does not require minimization"
        );
        let minimized = Snapshot {
            minimized: true,
            ..shown.clone()
        };
        let cloaked = Snapshot {
            cloaked: true,
            ..shown.clone()
        };
        assert_eq!(
            visibility_delta(Some(true), &minimized),
            None,
            "hidden-to-minimized is still a hidden page"
        );
        assert_eq!(visibility_delta(Some(true), &cloaked), None);
        let unfocused = Snapshot {
            focused: false,
            ..shown
        };
        assert_eq!(
            visibility_delta(Some(false), &unfocused),
            None,
            "focus is independent of visibility"
        );
    }

    #[test]
    fn low_latency_surface_is_opt_in_for_the_main_window() {
        assert!(!load_config(None).low_latency_surface);
        assert!(load_config(Some(r#"{"lowLatencySurface":true}"#.into())).low_latency_surface);
    }

    #[test]
    fn hdr_output_is_opt_in_for_the_main_window() {
        assert!(!load_config(None).hdr_output);
        assert!(load_config(Some(r#"{"hdrOutput":true}"#.into())).hdr_output);
    }

    #[test]
    fn a_corner_is_a_name_or_a_radius() {
        let corner = |json: &str| load_config(Some(json.into())).corner;
        assert_eq!(load_config(None).corner, WindowCorner::System);
        assert_eq!(corner(r#"{"corner":"small"}"#), WindowCorner::Small);
        assert_eq!(corner(r#"{"corner":20.5}"#), WindowCorner::Radius(20.5));
        assert_eq!(corner(r#"{"corner":20.1}"#), WindowCorner::Radius(20.1));
        assert_eq!(corner(r#"{"corner":1e100}"#), WindowCorner::System);
        assert_eq!(corner(r#"{"corner":-1}"#), WindowCorner::System);
        assert_eq!(corner(r#"{"corner":"20px"}"#), WindowCorner::System);
        assert_eq!(corner(r#"{"corner":true}"#), WindowCorner::System);
    }

    #[test]
    fn a_radius_needs_a_frame_the_system_draws_nothing_in() {
        let radius = WindowCorner::Radius(20.);
        for backdrop in [Backdrop::Transparent, Backdrop::None] {
            assert_eq!(resolve_corner(radius, backdrop, false), radius);
            assert_eq!(resolve_corner(radius, backdrop, true), WindowCorner::Round);
        }
        for backdrop in [Backdrop::Mica, Backdrop::MicaAlt, Backdrop::Acrylic] {
            assert_eq!(resolve_corner(radius, backdrop, false), WindowCorner::Round);
            assert_eq!(
                resolve_corner(WindowCorner::None, backdrop, true),
                WindowCorner::None
            );
            assert_eq!(
                resolve_corner(WindowCorner::Radius(0.), backdrop, true),
                WindowCorner::None
            );
        }
    }

    #[test]
    fn title_bar_fallback_false_gives_a_real_env_rect_on_the_first_frame() {
        let cfg = load_config(Some(
            r#"{"titleBarStyle":"hidden","titleBarHeight":36,"titleBarFallback":false}"#
                .to_string(),
        ));
        assert!(!cfg.title_bar_fallback);

        let boot = Snapshot {
            inner_width: 980.0,
            inner_height: 720.0,
            title_bar_height: cfg.title_bar_height,
            fallback_titlebar: cfg.title_bar_fallback,
            ..Snapshot::default()
        };
        assert_eq!(titlebar_area(&boot), (true, (0.0, 0.0, 980.0, 36.0)));
        #[cfg(target_os = "macos")]
        let inset = posix::titlebar_inset();
        #[cfg(not(target_os = "macos"))]
        let inset = 0.0;
        assert_eq!(
            css_env(&boot, false, false).titlebar_area,
            Some([inset, 0.0, 980.0 - inset, 36.0])
        );

        // The default (fallback ON) has no area until it retires.
        let default_cfg = load_config(Some(
            r#"{"titleBarStyle":"hidden","titleBarHeight":36}"#.to_string(),
        ));
        assert!(default_cfg.title_bar_fallback);
        let first_frame = Snapshot {
            fallback_titlebar: true,
            ..boot.clone()
        };
        assert_eq!(titlebar_area(&first_frame), (false, (0.0, 0.0, 0.0, 0.0)));
        assert_eq!(css_env(&first_frame, false, false).titlebar_area, None);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn title_bar_overlay_updates_keep_omitted_colours_until_reset() {
        let update = |reset, color: &str, symbol: &str| {
            set_overlay(
                None,
                OverlayMode::On {
                    reset,
                    color: color.into(),
                    symbol_color: symbol.into(),
                },
            );
            LIVE.with_borrow(|live| live.overlay.unwrap())
        };
        let initial = update(false, "#202020", "#fff");
        assert_eq!(update(false, "", ""), initial);
        assert_eq!(update(false, "#000", "").symbol_color, Some(0xffff_ffff));
        assert_eq!(update(true, "", ""), Overlay::default());
        set_overlay(None, OverlayMode::Off);
    }

    #[test]
    fn title_bar_overlay_parses_electrons_shape() {
        let cfg = load_config(Some(
            r##"{"titleBarOverlay":{"height":40,"color":"#202020","symbolColor":"#fff"}}"##
                .to_string(),
        ));
        assert_eq!(cfg.title_bar_height, 40.0);
        assert_eq!(
            cfg.title_bar_overlay,
            Some(Overlay {
                color: Some(0xff20_2020),
                symbol_color: Some(0xffff_ffff)
            })
        );

        let cfg = load_config(Some(r#"{"titleBarOverlay":false}"#.to_string()));
        assert_eq!(cfg.title_bar_overlay, None);
        let cfg = load_config(Some(r#"{}"#.to_string()));
        assert_eq!(cfg.title_bar_overlay, None);
    }
}
