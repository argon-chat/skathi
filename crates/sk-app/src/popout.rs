//! One Vue subtree painted by a second OS window.
//!
//! One `JsRuntime`, one Vue app, one retained tree: `__sk_window_open` marks a node popped out
//! (it stops generating a box in the primary window) and opens a gpui window whose root view
//! lowers the same node via `sk_tree::build_subtree`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    point, prelude::*, px, size, App, Bounds, Context, Render, Subscription, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowId, WindowOptions,
};
use sk_runtime::redjs::api::Value;
use sk_runtime::redjs::webapi::util::read_string;
use sk_runtime::{host_fn, with_app, JsRuntime};
use sk_tree::context_menu::WindowCorner;

use crate::json::{self, Json};
use crate::popout_win;
use crate::window::Backdrop;

#[cfg(not(target_os = "windows"))]
#[path = "popout_posix.rs"]
mod posix;

const UNDEF: u64 = 0xa;

pub struct PopoutShell {
    node: u32,
}

impl Render for PopoutShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = window.window_handle().window_id().as_u64();
        sk_tree::window_frame_tick(window, &mut **cx);
        // Before the env: an env for an unregistered painted root would mark nothing for re-cascade.
        sk_tree::windows::set_painted_root(id, self.node);
        publish_env(id, self.node, window, cx);
        let node = self.node;
        // The painted root gets its new bounds during layout, after this render returns.
        window.defer(cx, move |window, cx| {
            report_state(window, cx);
            report_metrics(id, node, window);
            crate::power::note_popout(window);
        });
        frame_drawn(id, window, cx);
        #[cfg(target_os = "macos")]
        attach_pending(cx);
        let backdrop = POPOUTS
            .with(|p| {
                p.borrow()
                    .iter()
                    .find(|w| w.id.as_u64() == id)
                    .map(|w| w.backdrop)
            })
            .unwrap_or_else(crate::window::backdrop);
        let shell = gpui::div()
            .relative()
            .size_full()
            .text_color(gpui::white())
            .font_family(".SystemUIFont");
        #[cfg(not(target_os = "windows"))]
        let shell = crate::chrome_posix::wrap(shell, window, false);
        let shell =
            match crate::window::opaque_fill(backdrop, crate::window::effective_dark(window)) {
                Some(fill) => shell.bg(fill),
                None => shell,
            };
        shell
            .child(sk_tree::build_subtree(self.node, window, cx))
            .children(popout_inspector_overlay(id, self.node))
    }
}

fn popout_inspector_overlay(window: u64, root: u32) -> Option<gpui::Deferred> {
    #[cfg(sk_devtools)]
    {
        crate::devtools::popout_highlight_overlay(window, root)
    }
    #[cfg(not(sk_devtools))]
    {
        let _ = (window, root);
        None
    }
}

fn publish_env(id: u64, node: u32, window: &Window, cx: &App) {
    let Some(p) = POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .find(|w| w.id.as_u64() == id)
            .map(|w| (w.os_chrome, w.title_bar_height))
    }) else {
        return;
    };
    // Before the first painted frame the window's client size stands in.
    let viewport = match sk_tree::bounds_in(node, node) {
        Some((_, _, w, h)) if w > 0.0 && h > 0.0 => (w, h),
        _ => {
            let s = window.viewport_size();
            (f32::from(s.width), f32::from(s.height))
        }
    };
    let env = crate::window::popout_env(window, cx, viewport, p.0, p.1);
    sk_tree::set_env_for(id, env);
}

#[derive(Default)]
struct Show {
    epoch: u64,
    asked: Option<Instant>,
    drawn: bool,
    shown: bool,
    first_place: Option<(Option<f32>, Option<f32>, f32, f32)>,
}

impl Show {
    fn request(&mut self, visible: bool) {
        self.epoch += 1;
        self.asked = visible.then(Instant::now);
        self.drawn = false;
        self.shown = false;
    }

    fn complete(&mut self, epoch: u64) -> Option<Duration> {
        if self.epoch != epoch {
            return None;
        }
        self.first_place = None;
        self.shown = true;
        if !self.drawn {
            return None;
        }
        Some(self.asked.take()?.elapsed())
    }

    fn draw(&mut self) -> bool {
        self.asked.is_some() && !std::mem::replace(&mut self.drawn, true) && self.shown
    }
}

struct Popout {
    node: u32,
    id: WindowId,
    title: String,
    handle: WindowHandle<PopoutShell>,
    /// GC-protected JS callback `(nodeId)`; separate because `close` fires after the window is gone.
    on_close: u64,
    /// GC-protected JS callback `(kind, detailJson)` for `open`, `focus`, `blur`, `resize`.
    on_event: u64,
    /// The OS draws the caption (`chrome: "default"`).
    os_chrome: bool,
    title_bar_height: f32,
    backdrop: Backdrop,
    /// Creation-time: changing one only advises.
    resizable: bool,
    low_latency_surface: bool,
    controls: Controls,
    /// Limits last passed to gpui, in this window's logical pixels.
    applied_limits: gpui::WindowSizeConstraints,
    /// Last `(width, height)` reported to JS, so `resize` fires on change.
    last_metrics: (f32, f32),
    /// Physical screen pixels on Windows, desktop logical units on macOS.
    native_client_bounds: Option<[f32; 4]>,
    state: WindowState,
    initially_maximized: bool,
    last_focused: bool,
    fullscreen: bool,
    /// 0 = none.
    hwnd: isize,
    /// gpui's `NSView` on macOS; 0 elsewhere.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    view: usize,
    /// A hidden pop-out still paints its subtree and is shown again rather than reopened.
    visible: bool,
    cover: bool,
    taskbar: bool,
    focusable: bool,
    /// Never true for a non-`focusable` window.
    activate: bool,
    always_on_top: bool,
    ignore_mouse_events: bool,
    content_protection: bool,
    /// `EnumDisplayMonitors` index a cover window covers; `None` = the main window's.
    monitor: Option<usize>,
    /// Last declarative geometry; unrelated prop updates preserve user placement.
    requested_bounds: [Option<f32>; 4],
    show: Show,
    last_show_ms: f64,
    /// As of its latest frame.
    scale: f32,
    /// Client area in CSS px, as of its latest frame.
    viewport: (f32, f32),
}

thread_local! {
    static OPENING: RefCell<Vec<(u32, Rc<()>)>> = const { RefCell::new(Vec::new()) };
    static POPOUTS: RefCell<Vec<Popout>> = const { RefCell::new(Vec::new()) };
    static CLOSED_SUB: RefCell<Option<Subscription>> = const { RefCell::new(None) };
    static PAINT_ASKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// `taskbar={false}` pop-outs that could not be made child windows yet.
    #[cfg(target_os = "macos")]
    static PENDING_CHILDREN: RefCell<Vec<WindowId>> = const { RefCell::new(Vec::new()) };
}

#[cfg(target_os = "macos")]
fn main_view() -> usize {
    crate::popout_mac::view_of(crate::window::native_window(None))
}

/// `taskbar={false}` on macOS: a child window of the main window while both are shown. When
/// that cannot be done now, it is tried again from a later frame of either window.
#[cfg(target_os = "macos")]
fn want_child(id: WindowId) {
    let Some((view, always_on_top)) = POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .find(|w| w.id == id && !w.taskbar && w.visible)
            .map(|w| (w.view, w.always_on_top))
    }) else {
        return;
    };
    if crate::window::fullscreen_changing()
        || !crate::popout_mac::attach(view, main_view(), always_on_top)
    {
        pend_child(id);
    }
}

#[cfg(target_os = "macos")]
fn pend_child(id: WindowId) {
    PENDING_CHILDREN.with(|p| {
        let mut p = p.borrow_mut();
        if !p.contains(&id) {
            p.push(id);
        }
    });
}

/// The relation is kept only while both windows are shown.
#[cfg(target_os = "macos")]
fn drop_child(id: WindowId, view: usize) {
    PENDING_CHILDREN.with(|p| p.borrow_mut().retain(|&w| w != id));
    crate::popout_mac::detach(view);
}

/// From a task: `addChildWindow:` can call back into gpui.
#[cfg(target_os = "macos")]
pub(crate) fn attach_pending(cx: &mut App) {
    if PENDING_CHILDREN.with(|p| p.borrow().is_empty()) || crate::window::fullscreen_changing() {
        return;
    }
    cx.spawn(async move |_| {
        for id in PENDING_CHILDREN.with(|p| std::mem::take(&mut *p.borrow_mut())) {
            want_child(id);
        }
    })
    .detach();
}

/// A child window entering fullscreen of its own leaves its parent first and comes back after.
#[cfg(target_os = "macos")]
fn child_fullscreen(id: WindowId, view: usize, event: gpui::WindowFullscreenTransition) {
    use gpui::WindowFullscreenTransition::*;
    match event {
        Will(true) => drop_child(id, view),
        Did(false) | Cancelled(true) => pend_child(id),
        _ => {}
    }
}

/// Marks every pop-out dirty after a JS wave and paints the visible ones from a task.
///
/// `Window::refresh()` through the handle, not `Entity::update` + `cx.notify()`: this runs inside
/// an input listener (itself an `Entity<RootView>::update`), so notifying would re-enter that
/// borrow and panic. A window already being updated just fails, and its listener refreshes it.
///
/// The paint task exists because a refresh only waits for `WM_PAINT`, which Windows hands out one
/// window at a time; under load a pop-out whose only change was a `<canvas>` went seconds without
/// a frame. One task at a time.
pub fn notify_all(cx: &mut App) {
    notify_where(cx, |_| true);
}

/// Every pop-out draws with the main window while something moves: see `Window::want_frame`.
pub fn want_frames(cx: &mut App) {
    if !gpui::present_feedback::present_feedback_wanted() {
        return;
    }
    let ids: Vec<WindowId> = POPOUTS.with(|p| p.borrow().iter().map(|w| w.id).collect());
    for id in ids {
        let _ = gpui::AnyWindowHandle::from(WindowHandle::<PopoutShell>::new(id))
            .update(cx, |_, window, _| window.want_frame());
    }
}

/// [`notify_all`] for the pop-outs among `keys` only.
pub fn notify(cx: &mut App, keys: &[sk_tree::WinKey]) {
    notify_where(cx, |id| keys.contains(&id.as_u64()));
}

fn notify_where(cx: &mut App, wanted: impl Fn(WindowId) -> bool) {
    let ids: Vec<WindowId> = POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .map(|w| w.id)
            .filter(|&id| wanted(id))
            .collect()
    });
    if ids.is_empty() {
        return;
    }
    for id in ids {
        let _ = gpui::AnyWindowHandle::from(WindowHandle::<PopoutShell>::new(id))
            .update(cx, |_, window, _| window.refresh());
    }
    if PAINT_ASKED.with(|asked| asked.replace(true)) {
        return;
    }
    cx.spawn(async move |_| {
        PAINT_ASKED.with(|asked| asked.set(false));
        let shown: Vec<isize> = POPOUTS.with(|p| {
            p.borrow()
                .iter()
                .map(|w| w.hwnd)
                .filter(|&hwnd| hwnd != 0 && popout_win::is_visible(hwnd))
                .collect()
        });
        for hwnd in shown {
            popout_win::paint_now(hwnd);
        }
    })
    .detach();
}

/// A pop-out outliving the primary window (which owns the JS pump) would be frozen.
pub fn close_all(cx: &mut App) {
    OPENING.with(|p| p.borrow_mut().clear());
    let handles: Vec<WindowHandle<PopoutShell>> =
        POPOUTS.with(|p| p.borrow().iter().map(|w| w.handle).collect());
    for handle in handles {
        crate::dialogs::remove_window(handle.into(), cx);
    }
}

pub fn count() -> usize {
    POPOUTS.with(|p| p.borrow().len())
}

pub fn ids() -> Vec<sk_tree::WinKey> {
    POPOUTS.with(|p| p.borrow().iter().map(|w| w.id.as_u64()).collect())
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Controls {
    limits: gpui::WindowSizeConstraints,
    corner: WindowCorner,
    shadow: bool,
    opacity: f32,
    all_workspaces: bool,
    traffic: Option<gpui::Point<gpui::Pixels>>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            limits: Default::default(),
            corner: WindowCorner::System,
            shadow: true,
            opacity: 1.,
            all_workspaces: false,
            traffic: None,
        }
    }
}

impl Controls {
    fn native_limits(self, css_to_window: f32) -> gpui::WindowSizeConstraints {
        let convert = |size: gpui::Size<gpui::Pixels>| {
            size.map(|n| {
                if n == px(f32::MAX) {
                    n
                } else {
                    px((n.as_f32() * css_to_window).min(f32::MAX))
                }
            })
        };
        gpui::WindowSizeConstraints {
            min: self.limits.min.map(convert),
            max: self.limits.max.map(convert),
            aspect: self.limits.aspect,
        }
    }

    fn apply(
        self,
        old: Self,
        window: &mut gpui::Window,
        custom: bool,
        height: f32,
        height_changed: bool,
        cover: bool,
    ) {
        #[cfg(target_os = "windows")]
        if !cover && self.corner != old.corner {
            sk_tree::context_menu::set_window_corner(window, self.corner);
        }
        #[cfg(not(target_os = "windows"))]
        let _ = cover;
        #[cfg(target_os = "macos")]
        if self.shadow != old.shadow {
            sk_tree::context_menu::set_window_shadow(window, self.shadow);
        }
        if self.opacity != old.opacity {
            window.vn_set_opacity(self.opacity);
        }
        if self.all_workspaces != old.all_workspaces {
            window.vn_set_all_workspaces(self.all_workspaces);
        }
        if self.traffic != old.traffic || height_changed {
            #[cfg(target_os = "macos")]
            if let Some(pos) = self
                .traffic
                .or_else(|| crate::window::traffic_light_position(custom, height))
            {
                window.set_traffic_light_position(pos);
            } else {
                window.vn_restore_traffic_light_position();
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (custom, height);
    }

    fn fit_bounds(
        self,
        bounds: [Option<f32>; 4],
        current: gpui::Size<gpui::Pixels>,
        css_to_window: f32,
    ) -> [Option<f32>; 4] {
        let [x, y, w, h] = bounds;
        if self.limits == Default::default() || w.is_none() && h.is_none() {
            return bounds;
        }
        let fitted = self.limits.fit(
            gpui::size(
                w.map_or(current.width / css_to_window, gpui::px),
                h.map_or(current.height / css_to_window, gpui::px),
            ),
            w.is_some(),
        );
        [
            x,
            y,
            Some(fitted.width.as_f32()),
            Some(fitted.height.as_f32()),
        ]
    }
}

impl Options {
    /// Settles for a corner the window can have; `os_chrome` is the caption it was created with.
    fn resolve_corner(&mut self, os_chrome: bool) {
        self.controls.corner = crate::window::resolve_corner(
            self.controls.corner,
            self.backdrop
                .unwrap_or_else(|| crate::window::config().backdrop),
            os_chrome,
        );
    }
}

struct Options {
    controls: Controls,
    bounds: [Option<f32>; 4],
    title: String,
    x: Option<f32>,
    y: Option<f32>,
    width: f32,
    height: f32,
    os_chrome: bool,
    /// `None` = inherit the app's own backdrop.
    backdrop: Option<Backdrop>,
    always_on_top: bool,
    resizable: bool,
    maximized: bool,
    title_bar_height: f32,
    /// Defaults to false, unlike gpui's `focus: true`: a palette that grabs focus costs the user
    /// their caret. False maps to `SW_SHOWNOACTIVATE`.
    activate: bool,
    /// Live. `false` creates the window hidden (warm) and hides an open one.
    visible: bool,
    /// Covers the whole monitor, taskbar included, with no frame. Creation-time.
    cover: bool,
    /// `false`: no taskbar button, no Alt-Tab entry. Creation-time.
    taskbar: bool,
    /// Images it shows keep their full decode. Live.
    full_resolution: bool,
    low_latency_surface: bool,
    /// Live.
    ignore_mouse_events: bool,
    /// `false`: never activated, no taskbar button, unknown to the shell. Creation-time.
    focusable: bool,
    /// Live.
    content_protection: bool,
    /// The monitor a `cover` window covers, by index. Live.
    monitor: Option<usize>,
}

fn parse_options(raw: &str) -> Options {
    let j = json::parse(raw);
    let num = |k: &str| j.as_ref().and_then(|j| j.get(k)).and_then(|v| v.as_f64());
    let text = |k: &str| {
        j.as_ref()
            .and_then(|j| j.get(k))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    let flag = |k: &str| j.as_ref().and_then(|j| j.get(k)).and_then(|v| v.as_bool());
    let backdrop = text("backdrop").and_then(|name| match Backdrop::parse(&name) {
        Some(b) => Some(b),
        None => {
            crate::window::advise(&format!(
                "<SkWindow backdrop=\"{name}\">: unknown backdrop — the pop-out inherits the \
                 app's own"
            ));
            None
        }
    });
    let bounds = ["x", "y", "width", "height"].map(|key| {
        num(key)
            .map(|n| n as f32)
            .filter(|n| n.is_finite() && (matches!(key, "x" | "y") || *n > 0.0))
    });
    let dim = |key: &str| {
        num(key)
            .map(|v| v as f32)
            .filter(|v| v.is_finite() && *v > 0.)
    };
    let limit = |w: Option<f32>, h: Option<f32>, other: f32| {
        (w.is_some() || h.is_some())
            .then(|| gpui::size(gpui::px(w.unwrap_or(other)), gpui::px(h.unwrap_or(other))))
    };
    let traffic = j
        .as_ref()
        .and_then(|j| j.get("trafficLightPosition"))
        .and_then(|p| {
            Some(gpui::point(
                gpui::px(p.get("x")?.as_f64()? as f32),
                gpui::px(p.get("y")?.as_f64()? as f32),
            ))
        });
    let corner = match (text("corner"), num("corner")) {
        (None, None) => WindowCorner::System,
        (name, radius) => crate::window::parse_corner(name.as_deref(), radius).unwrap_or_default(),
    };
    Options {
        controls: Controls {
            corner,
            shadow: flag("shadow").unwrap_or(true),
            limits: gpui::WindowSizeConstraints {
                min: limit(dim("minWidth"), dim("minHeight"), 0.),
                max: limit(dim("maxWidth"), dim("maxHeight"), f32::MAX),
                aspect: dim("aspectRatio"),
            },
            all_workspaces: flag("visibleOnAllWorkspaces").unwrap_or(false),
            opacity: num("opacity").unwrap_or(1.).clamp(0., 1.) as f32,
            traffic,
        },
        bounds,
        title: text("title").unwrap_or_else(|| "Skathi".to_string()),
        x: num("x").map(|n| n as f32),
        y: num("y").map(|n| n as f32),
        width: num("width").unwrap_or(420.0) as f32,
        height: num("height").unwrap_or(320.0) as f32,
        os_chrome: !matches!(text("chrome").as_deref(), Some("hidden")),
        backdrop,
        always_on_top: flag("alwaysOnTop").unwrap_or(false),
        low_latency_surface: flag("lowLatencySurface").unwrap_or(false),
        resizable: flag("resizable").unwrap_or(true),
        maximized: flag("maximized").unwrap_or(false),
        title_bar_height: num("titleBarHeight").unwrap_or(32.0) as f32,
        activate: flag("activate").unwrap_or(false),
        visible: flag("visible").unwrap_or(true),
        cover: match text("cover").as_deref() {
            None | Some("") | Some("none") => false,
            Some("monitor") => true,
            Some(other) => {
                crate::window::advise(&format!(
                    "<SkWindow cover=\"{other}\">: unknown cover — expected \"monitor\". The window \
                     takes its `bounds` instead"
                ));
                false
            }
        },
        taskbar: flag("taskbar").unwrap_or(true),
        full_resolution: flag("fullResolution").unwrap_or(false),
        ignore_mouse_events: flag("ignoreMouseEvents").unwrap_or(false),
        focusable: flag("focusable").unwrap_or(true),
        content_protection: flag("contentProtection").unwrap_or(false),
        monitor: num("monitor").filter(|n| *n >= 0.0).map(|n| n as usize),
    }
}

fn cover_rect(main: Option<isize>, monitor: Option<usize>) -> Option<popout_win::Rect> {
    if let Some(i) = monitor {
        if let Some(r) = popout_win::monitor_rect_at(i) {
            return Some(r);
        }
        crate::window::advise(&format!(
            "<SkWindow :monitor=\"{i}\">: there is no monitor {i} — the window covers the main \
             window's monitor instead"
        ));
    }
    main.and_then(popout_win::monitor_rect)
}

fn menu_style(
    backdrop: Option<String>,
    corner: Option<String>,
    shadow: Option<bool>,
) -> sk_tree::context_menu::MenuStyle {
    use sk_tree::context_menu::{MenuStyle, WindowCorner};
    MenuStyle {
        backdrop: backdrop
            .as_deref()
            .and_then(Backdrop::parse)
            .unwrap_or(Backdrop::Acrylic)
            .to_gpui(),
        corner: corner
            .as_deref()
            .and_then(WindowCorner::parse)
            .unwrap_or(WindowCorner::Round),
        shadow: shadow.unwrap_or(true),
    }
}

host_fn!(fn sk_context_menu_open(g, args) {
    let root = args.arg(0).as_number().unwrap_or_default() as u32;
    let anchor = args.arg(1).as_number().unwrap_or_default() as u32;
    let point = args.arg(2).as_number().zip(args.arg(3).as_number())
        .filter(|(x,y)| x.is_finite() && y.is_finite()).map(|(x,y)| (x as f32,y as f32));
    let submenu = args.arg(4).as_bool().unwrap_or(false);
    let parent = args.arg(6).as_number().unwrap_or_default() as u32;
    let debug_aim = args.arg(7).as_bool().unwrap_or(false);
    let above = args.arg(8).as_bool().unwrap_or(false);
    let style = menu_style(unsafe { read_string(g, args.arg(5).0) }, unsafe { read_string(g, args.arg(9).0) }, args.arg(10).as_bool());
    if root != anchor && sk_tree::with_tree(|t| t.node(root).is_some() && t.node(anchor).is_some()) {
        sk_tree::context_menu::open_with_style(root, anchor, point, submenu, parent, debug_aim, above, style, |window, cx| {
            let size = window.viewport_size();
            let env = crate::window::popout_env(window, cx, (size.width.into(), size.height.into()), false, 0.0);
            sk_tree::set_env_for(sk_tree::windows::key(window), env);
            crate::window::opaque_fill(Backdrop::None, crate::window::effective_dark(window))
        });
        let aim = unsafe { read_string(g, args.arg(11).0) };
        let policy = aim.as_deref().and_then(sk_tree::context_menu::AimPolicy::parse).unwrap_or_default();
        sk_tree::context_menu::set_aim(root, policy);
    }
    UNDEF
});

host_fn!(fn sk_context_menu_style(g, args) {
    let root = args.arg(0).as_number().unwrap_or_default() as u32;
    let style = menu_style(unsafe { read_string(g, args.arg(1).0) }, unsafe { read_string(g, args.arg(2).0) }, args.arg(3).as_bool());
    with_app(|cx| sk_tree::context_menu::set_style(root, style, cx));
    UNDEF
});

host_fn!(fn sk_context_menu_close(_g, args) {
    let root = args.arg(0).as_number().unwrap_or_default() as u32;
    let replaced = args.arg(1).as_bool().unwrap_or(false);
    with_app(|cx| sk_tree::context_menu::close_replaced(root, replaced, cx));
    UNDEF
});

host_fn!(fn sk_context_menu_range(_g, args) {
    let id = args.arg(0).as_number().unwrap_or_default() as u32;
    let forward = args.arg(1).as_bool().unwrap_or(false);
    Value::boolean(with_app(|cx| sk_tree::context_menu::step_range(id, forward, cx)).unwrap_or(false)).0
});

// 0: the crossed row takes over; Infinity: held until the next move; otherwise held, ask again
// with `Settle` after that many ms without a move.
host_fn!(fn sk_context_menu_pointer(_g, args) {
    use sk_tree::context_menu::{PointerAt, Verdict};
    let root = args.arg(0).as_number().unwrap_or_default() as u32;
    let at = match args.arg(3).as_number() {
        Some(0.) => PointerAt::Trigger, Some(1.) => PointerAt::Row,
        Some(2.) => PointerAt::Gap, Some(3.) => PointerAt::Reset,
        Some(4.) => PointerAt::Settle,
        _ => return Value::number(0.).0,
    };
    let row = args.arg(4).as_number().unwrap_or_default() as u32;
    let Some((x, y)) = args.arg(1).as_number().zip(args.arg(2).as_number()) else {
        return Value::number(0.).0;
    };
    Value::number(match sk_tree::context_menu::aim_pointer(root, (x as f32, y as f32), at, row) {
        Verdict::Row => 0.,
        Verdict::Hold => f64::INFINITY,
        Verdict::Wait(ms) => ms,
    }).0
});

host_fn!(fn sk_window_open(g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let raw = unsafe { read_string(g, args.arg(1).0) }.unwrap_or_default();
    let on_close = args.arg(2);
    let on_event = args.arg(3);
    if node == 0 || !sk_tree::with_tree(|t| t.node(node).is_some()) {
        crate::window::advise(&format!(
            "__sk_window_open: node {node} is not in the tree — nothing was opened"
        ));
        return UNDEF;
    }
    if popout_of_node(node).is_some() || OPENING.with(|p| p.borrow().iter().any(|(n, _)| *n == node)) {
        crate::window::advise(&format!(
            "__sk_window_open: node {node} is already painted by another window — the \
             second call was refused. A node id may be painted by exactly one window, because \
             every node-keyed side map (focus, scroll, input, media) would otherwise alias"
        ));
        return UNDEF;
    }
    if let Some(outer) = enclosing_popout(node) {
        crate::window::advise(&format!(
            "<SkWindow> (node {node}) is nested inside another one (node {outer}) — it \
             was flattened to a SIBLING window. Skathi has no owner/child window \
             relationship, and a nested pop-out reads as a modality request."
        ));
    }
    let protect = |v: sk_runtime::redjs::api::Value| -> u64 {
        if v.as_number().is_some() || v.0 == UNDEF || v.0 == 0 {
            0
        } else {
            unsafe { sk_runtime::redjs::ffi::redjs_protect(g, v.0) };
            v.0
        }
    };
    let on_close = protect(on_close);
    let on_event = protect(on_event);
    let mut opts = parse_options(&raw);
    opts.resolve_corner(opts.os_chrome);
    // Not in the deferred open: the subtree would sit in two element trees for a frame (gpui scroll/hitbox state is keyed by `ElementId`).
    sk_tree::set_popped_out(node, true);
    let token = Rc::new(());
    OPENING.with(|p| p.borrow_mut().push((node, token.clone())));
    with_app(|cx| {
        cx.defer(move |cx| open_now(node, opts, on_close, on_event, token, cx));
    });
    UNDEF
});

host_fn!(fn sk_window_close_popout(_g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    OPENING.with(|p| p.borrow_mut().retain(|(n, _)| *n != node));
    let Some(handle) = popout_of_node(node).map(|i| POPOUTS.with(|p| p.borrow()[i].handle)) else {
        return UNDEF;
    };
    with_app(|cx| {
        cx.defer(move |cx| {
            // Untyped, as in `sk_window_click`.
            crate::dialogs::remove_window(handle.into(), cx);
        });
    });
    UNDEF
});

// The live half of `<SkWindow>`'s props. A changed creation-time prop advises and does nothing.
host_fn!(fn sk_window_set_options(g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let raw = unsafe { read_string(g, args.arg(1).0) }.unwrap_or_default();
    let Some(i) = popout_of_node(node) else { return UNDEF };
    let (handle, old_title, old_chrome, old_visible, old_cover, old_taskbar, old_focusable) = POPOUTS.with(|p| {
        let p = p.borrow();
        let w = &p[i];
        (w.handle, w.title.clone(), w.os_chrome, w.visible, w.cover, w.taskbar, w.focusable)
    });
    let (old_resizable, old_controls, old_backdrop, old_title_bar_height, old_low_latency_surface) = POPOUTS.with(|p| {
        let w = &p.borrow()[i];
        (w.resizable, w.controls, w.backdrop, w.title_bar_height, w.low_latency_surface)
    });
    let mut opts = parse_options(&raw);
    opts.resolve_corner(old_chrome);
    if opts.low_latency_surface != old_low_latency_surface {
        crate::window::advise("Reopen the SkWindow to change lowLatencySurface.");
    }
    if opts.maximized != POPOUTS.with(|p|p.borrow()[i].initially_maximized) {
        crate::window::advise("Reopen the SkWindow to change its initial maximized state or call maximize() or unmaximize().");
    }
    if opts.resizable != old_resizable {
        crate::window::advise(
            "<SkWindow resizable>: whether a window can be resized is decided when it is created \
             (a window STYLE and its hit test), so changing it does nothing to a window that is \
             already open — close and re-open it, for example with a `:key` that includes the value",
        );
    }
    let backdrop = opts
        .backdrop
        .unwrap_or_else(|| crate::window::config().backdrop);
    let backdrop_moved = backdrop != old_backdrop;
    let repaint = backdrop_moved || opts.title_bar_height != old_title_bar_height;
    if opts.focusable != old_focusable {
        crate::window::advise(
            "<SkWindow focusable>: whether a window can be activated is decided when it is created \
             (the taskbar and the shell read its styles when it is first shown), so changing it \
             does nothing to a window that is already open — close and re-open it",
        );
    }
    if opts.os_chrome != old_chrome {
        crate::window::advise(
            "<SkWindow chrome>: the caption mode is decided when the window is created (a real \
             `WS_CAPTION` is a window STYLE), so changing it does nothing to a window that is \
             already open — close and re-open it. Same rule as `titleBarStyle`",
        );
    }
    if opts.cover != old_cover {
        crate::window::advise(
            "<SkWindow cover>: covering the monitor is decided when the window is created (it \
             takes the frame off the window), so changing it does nothing to a window that is \
             already open — close and re-open it",
        );
    }
    if opts.taskbar != old_taskbar {
        crate::window::advise(
            "<SkWindow taskbar>: the taskbar reads a window's owner and styles when it is shown, \
             so this is decided when the window is created and changing it does nothing to a \
             window that is already open — close and re-open it",
        );
    }
    // The next residency sweep reads it.
    sk_tree::windows::set_full_res_images(handle.window_id().as_u64(), opts.full_resolution);
    let title_moved = opts.title != old_title;
    if title_moved {
        POPOUTS.with(|p| p.borrow_mut()[i].title = opts.title.clone());
    }
    // Recorded now so a second change in the same wave compares against it.
    let visible = opts.visible;
    let visible_moved = visible != old_visible;
    if visible_moved {
        POPOUTS.with(|p| p.borrow_mut()[i].visible = visible);
    }
    let always_on_top = opts.always_on_top;
    // Recorded now, applied deferred: a style change re-frames the window, and gpui hears of it through its window proc.
    let (hwnd, click_through, protection, monitor_moved, bounds_moved) = POPOUTS.with(|p| {
        let mut p = p.borrow_mut();
        let w = &mut p[i];
        w.controls = opts.controls;
        w.always_on_top = always_on_top;
        w.backdrop = backdrop;
        w.title_bar_height = opts.title_bar_height;
        w.activate = opts.activate && w.focusable;
        let click_through = (w.ignore_mouse_events != opts.ignore_mouse_events).then_some(opts.ignore_mouse_events);
        w.ignore_mouse_events = opts.ignore_mouse_events;
        let protection = (w.content_protection != opts.content_protection).then_some(opts.content_protection);
        w.content_protection = opts.content_protection;
        let monitor_moved = w.monitor != opts.monitor;
        w.monitor = opts.monitor;
        let bounds_moved = w.requested_bounds != opts.bounds && !w.cover;
        w.requested_bounds = opts.bounds;
        if let Some((x, y, width, height)) = w.show.first_place.as_mut() {
            if bounds_moved {
                *x = opts.bounds[0].or(*x);
                *y = opts.bounds[1].or(*y);
                *width = opts.bounds[2].unwrap_or(*width);
                *height = opts.bounds[3].unwrap_or(*height);
            }
            if bounds_moved || old_controls.limits != opts.controls.limits {
                let fitted = opts.controls.limits.fit(size(px(*width), px(*height)), opts.bounds[2].is_some() || opts.bounds[3].is_none());
                *width = fitted.width.as_f32();
                *height = fitted.height.as_f32();
            }
        }
        (w.hwnd, click_through, protection, monitor_moved, bounds_moved)
    });
    let replace = monitor_moved && old_cover && old_visible && visible && hwnd != 0;
    let monitor = opts.monitor;
    let mut bounds_request = bounds_moved.then_some(opts.bounds);
    let id = handle.window_id();
    with_app(|cx| {
        cx.defer(move |cx| {
            let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, window, _| {
                opts.controls.apply(old_controls, window, !old_chrome, opts.title_bar_height, opts.title_bar_height != old_title_bar_height, old_cover);
                sync_native_limits(node, window);
                bounds_request = bounds_request.map(|r| opts.controls.fit_bounds(r, window.viewport_size(), css_to_window_scale(window)));
                if title_moved {
                    window.set_window_title(&opts.title);
                }
                if backdrop_moved {
                    window.set_background_appearance(backdrop.to_gpui());
                }
                // Its next frame re-publishes the env (`env(titlebar-area-height)`).
                if repaint {
                    window.refresh();
                }
            });
            set_always_on_top(handle, always_on_top);
            if let Some(on) = click_through {
                popout_win::set_click_through(hwnd, on);
            }
            if let Some(on) = protection {
                popout_win::set_content_protection(hwnd, on);
            }
            if replace {
                if let Some(r) = cover_rect(crate::window::primary_hwnd(), monitor) {
                    cx.spawn(async move |_| {
                        popout_win::set_rect(hwnd, r);
                        popout_win::paint_now(hwnd);
                    })
                    .detach();
                }
            }
            if let Some(bounds) = bounds_request {
                // Outside App/Window borrows: SetWindowPos may synchronously send WM_SIZE/WM_DPICHANGED.
                cx.spawn(async move |_| {
                    if let (Some(window), Some(client)) =
                        (popout_win::window_rect(hwnd), popout_win::client_rect_on_screen(hwnd))
                    {
                        let rect = live_client_rect(window, client, crate::window::primary_scale(), bounds);
                        let _ = popout_win::set_rect(hwnd, rect);
                    }
                }).detach();
            }
            #[cfg(not(target_os = "windows"))]
            posix::apply_live(
                handle,
                posix::Live { always_on_top, click_through, protection, bounds: bounds_request },
                cx,
            );
            if visible_moved {
                if visible {
                    show_now(id, cx);
                } else {
                    hide_now(id, cx);
                }
            }
        });
    });
    UNDEF
});

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WindowState {
    maximized: bool,
    minimized: bool,
}

impl WindowState {
    fn read(window: &Window) -> Self {
        let zoomed = window.vn_is_zoomed();
        #[cfg(target_os = "windows")]
        let (maximized, minimized) = crate::window::capture_hwnd(window)
            .map_or((zoomed, false), |hwnd| popout_win::state(hwnd, zoomed));
        #[cfg(not(target_os = "windows"))]
        let (maximized, minimized) = (zoomed, window.vn_is_minimized());
        Self {
            maximized,
            minimized,
        }
    }

    fn changes(self, old: Self) -> [Option<&'static str>; 2] {
        [
            (self.maximized != old.maximized).then_some(if self.maximized {
                "maximize"
            } else {
                "unmaximize"
            }),
            (self.minimized != old.minimized).then_some(if self.minimized {
                "minimize"
            } else {
                "restore"
            }),
        ]
    }
}

fn report_state(window: &Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let state = WindowState::read(window);
    let Some(old) = POPOUTS.with(|p| {
        let mut p = p.borrow_mut();
        let w = p.iter_mut().find(|w| w.id == id)?;
        Some(std::mem::replace(&mut w.state, state))
    }) else {
        return;
    };
    for kind in state.changes(old).into_iter().flatten() {
        cx.defer(move |cx| {
            let cb = POPOUTS.with(|p| p.borrow().iter().find(|w| w.id == id).map(|w| w.on_event));
            if let Some(cb) = cb {
                emit_in(
                    cx,
                    cb,
                    kind,
                    Json::obj(vec![
                        ("maximized", Json::Bool(state.maximized)),
                        ("minimized", Json::Bool(state.minimized)),
                    ]),
                );
            }
        });
    }
}

#[derive(Clone, Copy)]
enum Action {
    Minimize,
    Maximize(bool),
    Toggle,
    Restore,
    Close,
}

fn control(handle: WindowHandle<PopoutShell>, action: Action) {
    with_app(|cx| {
        cx.defer(move |cx| {
            if matches!(action, Action::Close) {
                crate::dialogs::remove_window(handle.into(), cx);
                return;
            }
            let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, window, cx| {
                let state = WindowState::read(window);
                match action {
                    Action::Minimize if !state.minimized && window.is_minimizable() => {
                        #[cfg(target_os = "windows")]
                        if let Some(hwnd) = crate::window::capture_hwnd(window) {
                            popout_win::minimize(hwnd, true);
                        }
                        #[cfg(target_os = "macos")]
                        sk_tree::context_menu::minimize_owner(window, cx);
                        #[cfg(target_os = "linux")]
                        window.minimize_window();
                    }
                    Action::Restore | Action::Maximize(false) if state.minimized => {
                        #[cfg(target_os = "windows")]
                        if let Some(hwnd) = crate::window::capture_hwnd(window) {
                            popout_win::minimize(hwnd, false);
                            // The first queued restore returns to maximized, the second to normal.
                            if state.maximized && matches!(action, Action::Maximize(false)) {
                                popout_win::minimize(hwnd, false);
                            }
                        }
                        #[cfg(not(target_os = "windows"))]
                        window.vn_unminimize();
                    }
                    Action::Maximize(_) | Action::Toggle | Action::Restore
                        if window.is_resizable() =>
                    {
                        let maximize = match action {
                            Action::Toggle => !state.maximized,
                            Action::Maximize(on) => on,
                            _ => false,
                        };
                        if state.maximized != maximize
                            && !(cfg!(windows) && crate::quiet::never_focus())
                        {
                            window.vn_set_maximized(maximize);
                        }
                    }
                    _ => {}
                }
                report_state(window, cx);
            });
        })
    });
}

host_fn!(fn sk_window_control(g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    // SAFETY: the argument is rooted by this host call.
    let verb = unsafe { read_string(g, args.arg(1).0) }.unwrap_or_default();
    let action = match verb.as_str() {
        "minimize" => Action::Minimize,
        "maximize" => Action::Maximize(true),
        "unmaximize" => Action::Maximize(false),
        "toggleMaximize" => Action::Toggle,
        "restore" => Action::Restore,
        _ => return UNDEF,
    };
    if let Some(handle) =
        POPOUTS.with(|p| p.borrow().iter().find(|w| w.node == node).map(|w| w.handle))
    {
        control(handle, action);
    }
    UNDEF
});

pub(crate) fn window_control(key: sk_tree::WinKey, area: gpui::WindowControlArea) -> bool {
    let Some(handle) = POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .find(|w| w.id.as_u64() == key)
            .map(|w| w.handle)
    }) else {
        return false;
    };
    let action = match area {
        gpui::WindowControlArea::Min => Action::Minimize,
        gpui::WindowControlArea::Max => Action::Toggle,
        gpui::WindowControlArea::Close => Action::Close,
        _ => return false,
    };
    control(handle, action);
    true
}

/// gpui has no per-window API, so this goes through the cached HWND.
fn set_always_on_top(handle: WindowHandle<PopoutShell>, on: bool) {
    let key = handle.window_id().as_u64();
    let Some(hwnd) = crate::window::hwnd_of(key) else {
        return;
    };
    crate::window::set_always_on_top_hwnd(hwnd, on);
}

// Synthesizes a mouse click through the pop-out's own `Window::dispatch_event` at client
// coordinates, for specs that may not move the real cursor.
host_fn!(fn sk_window_click(_g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let x = args.arg(1).as_number().unwrap_or(0.0) as f32;
    let y = args.arg(2).as_number().unwrap_or(0.0) as f32;
    let Some(handle) = popout_of_node(node).map(|i| POPOUTS.with(|p| p.borrow()[i].handle)) else {
        return Value::boolean(false).0;
    };
    let position = gpui::Point::new(px(x), px(y));
    let done = with_app(|cx| {
        // `AnyWindowHandle::update`, not the typed handle: that one wraps the body in
        // `Entity<PopoutShell>::update`, and the click listener is another, so a hit would panic.
        gpui::AnyWindowHandle::from(handle).update(cx, |_, window, cx| {
            // gpui hit-tests from the window's own `mouse_position`.
            window.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: gpui::Modifiers::default(),
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
            window.refresh();
        })
        .is_ok()
    });
    Value::boolean(done.unwrap_or(false)).0
});

// macOS: the AppKit counterpart of `sk_window_click`, for specs about activation and key state.
// Node 0 is the main window. `kind` is "move" or "click".
#[cfg(target_os = "macos")]
host_fn!(fn sk_window_post_mouse(g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let x = args.arg(1).as_number().unwrap_or(0.0);
    let y = args.arg(2).as_number().unwrap_or(0.0);
    let click = unsafe { read_string(g, args.arg(3).0) }.as_deref() == Some("click");
    let view = if node == 0 {
        main_view()
    } else {
        match popout_of_node(node) {
            Some(i) => POPOUTS.with(|p| p.borrow()[i].view),
            None => return Value::boolean(false).0,
        }
    };
    Value::boolean(crate::popout_mac::post_mouse(view, x, y, click)).0
});

host_fn!(fn sk_window_popouts(_g, _args) {
    let json = POPOUTS.with(|p| {
        Json::arr(
            p.borrow()
                .iter()
                .map(|w| {
                    let (rect, main_rect, shown, foreground, owned_by_main) = native_facts(w);
                    let (_, appwindow, toolwindow, popup, thickframe, non_rude) =
                        popout_win::describe(w.hwnd);
                    let (layered, transparent, no_activate) = popout_win::describe_input(w.hwnd);
                    Json::obj(vec![
                        ("node", Json::n(w.node as f64)),
                        ("windowId", Json::n(w.id.as_u64() as f64)),
                        ("title", Json::s(w.title.clone())),
                        ("chrome", Json::s(if w.os_chrome { "default" } else { "hidden" })),
                        ("width", Json::n(w.last_metrics.0)),
                        ("height", Json::n(w.last_metrics.1)),
                        ("focused", Json::Bool(w.last_focused)),
                        ("visible", Json::Bool(w.visible)),
                        ("shown", Json::Bool(shown)),
                        ("foreground", Json::Bool(foreground)),
                        ("cover", Json::Bool(w.cover)),
                        ("rect", rect),
                        ("mainRect", main_rect),
                        ("hwnd", Json::n(w.hwnd as f64)),
                        ("ownedByMain", Json::Bool(owned_by_main)),
                        ("appWindow", Json::Bool(appwindow)),
                        ("toolWindow", Json::Bool(toolwindow)),
                        ("popup", Json::Bool(popup)),
                        ("thickFrame", Json::Bool(thickframe)),
                        ("nonRude", Json::Bool(non_rude)),
                        ("focusable", Json::Bool(w.focusable)),
                        ("ignoreMouseEvents", Json::Bool(w.ignore_mouse_events)),
                        ("layered", Json::Bool(layered)),
                        ("transparent", Json::Bool(transparent)),
                        ("noActivate", Json::Bool(no_activate)),
                        ("displayAffinity", Json::n(popout_win::display_affinity(w.hwnd) as f64)),
                        ("monitor", w.monitor.map_or(Json::Null, |m| Json::n(m as f64))),
                        ("lastShowMs", Json::n(w.last_show_ms)),
                        (
                            "mainMonitor",
                            crate::window::primary_hwnd().and_then(popout_win::monitor_rect).map_or(
                                Json::Null,
                                |r| Json::arr(r.iter().map(|v| Json::n(*v as f64)).collect()),
                            ),
                        ),
                    ])
                })
                .collect(),
        )
        .to_json()
    });
    JsRuntime::with(|rt| rt.ctx().string(&json)).0
});

/// `(rect, main window's rect, shown, key/foreground, owned by or child of the main window)`.
/// Rects are `[left, top, right, bottom]`: physical px on Windows, points from the top of the
/// primary screen on macOS.
fn native_facts(w: &Popout) -> (Json, Json, bool, bool, bool) {
    let rect = |r: Option<[f64; 4]>| r.map_or(Json::Null, |r| Json::arr(r.map(Json::n).into()));
    #[cfg(target_os = "macos")]
    {
        let main = main_view();
        (
            rect(crate::popout_mac::frame_top_left(w.view)),
            rect(crate::popout_mac::frame_top_left(main)),
            crate::popout_mac::is_visible(w.view),
            crate::popout_mac::is_key(w.view),
            crate::popout_mac::is_child_of(w.view, main),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let physical = |r: Option<popout_win::Rect>| rect(r.map(|r| r.map(f64::from)));
        let main = crate::window::primary_hwnd();
        let (owner, ..) = popout_win::describe(w.hwnd);
        (
            physical(popout_win::window_rect(w.hwnd)),
            physical(main.and_then(popout_win::window_rect)),
            popout_win::is_visible(w.hwnd),
            popout_win::is_foreground(w.hwnd),
            owner != 0 && Some(owner) == main,
        )
    }
}

// Maps a node as the primary window painted it into the pop-out's CSS px, relative to its painted
// root, via screen coordinates (holds across monitors and DPIs). A cover window is measured where
// its next show puts it, so the answer is right while hidden.
host_fn!(fn sk_window_map_rect(_g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let src = args.arg(1).as_number().unwrap_or(0.0) as u32;
    let Some(i) = popout_of_node(node) else { return UNDEF };
    let Some(rect) = sk_tree::bounds_in(0, src) else { return UNDEF };
    let Some((x, y, w, h)) = map_to_popout(i, rect) else { return UNDEF };
    let root = sk_tree::bounds_in(node, node).map_or((0.0, 0.0), |r| (r.0, r.1));
    let json = Json::arr(vec![Json::n(x - root.0), Json::n(y - root.1), Json::n(w), Json::n(h)]).to_json();
    JsRuntime::with(|rt| rt.ctx().string(&json)).0
});

/// Points throughout: AppKit's screen space is global and in points on every display.
#[cfg(target_os = "macos")]
fn map_to_popout(i: usize, rect: (f32, f32, f32, f32)) -> Option<(f32, f32, f32, f32)> {
    let (view, cover) = POPOUTS.with(|p| {
        let p = p.borrow();
        (p[i].view, p[i].cover)
    });
    let main = main_view();
    let from = crate::popout_mac::view_on_screen(main)?;
    let to = if cover {
        crate::popout_mac::view_on_filled_screen(view, main)?
    } else {
        crate::popout_mac::view_on_screen(view)?
    };
    Some(crate::popout_mac::map_rect(rect, from, to))
}

#[cfg(not(target_os = "macos"))]
fn map_to_popout(i: usize, rect: (f32, f32, f32, f32)) -> Option<(f32, f32, f32, f32)> {
    let (hwnd, cover, scale, monitor) = POPOUTS.with(|p| {
        let p = p.borrow();
        (p[i].hwnd, p[i].cover, p[i].scale, p[i].monitor)
    });
    let main = crate::window::primary_hwnd()?;
    let from = popout_win::client_rect_on_screen(main)?;
    let main_scale = crate::window::primary_scale();
    let (to, to_scale) = if cover {
        // Another monitor uses the scale of its own latest frame.
        let at = monitor.and_then(popout_win::monitor_rect_at);
        let s = if at.is_some() { scale } else { main_scale };
        at.or_else(|| popout_win::monitor_rect(main))
            .map(|r| (r, s))?
    } else {
        popout_win::client_rect_on_screen(hwnd).map(|r| (r, scale))?
    };
    Some(popout_win::map_rect(
        rect,
        (from[0], from[1]),
        main_scale,
        (to[0], to[1]),
        to_scale,
    ))
}

/// `0` addresses the primary window; any other id must be an existing SkWindow root (a missing
/// owner never falls back to the primary).
fn fullscreen_window(owner: u32, on: Option<bool>) -> bool {
    if owner == 0 {
        return crate::window::element_fullscreen(on);
    }
    let Some((handle, cover, current)) = POPOUTS.with(|popouts| {
        popouts
            .borrow()
            .iter()
            .find(|window| window.node == owner)
            .map(|window| {
                (
                    window.handle,
                    window.cover,
                    window.cover || window.fullscreen,
                )
            })
    }) else {
        return false;
    };
    if let Some(on) = on {
        #[cfg(target_os = "macos")]
        if on {
            if let Some((id, view)) = POPOUTS.with(|p| {
                p.borrow()
                    .iter()
                    .find(|w| w.id == handle.window_id() && !w.taskbar)
                    .map(|w| (w.id, w.view))
            }) {
                drop_child(id, view);
            }
        }
        with_app(|cx| {
            cx.defer(move |cx| {
                let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, window, _| {
                    if !cover && window.is_fullscreen() != on {
                        window.toggle_fullscreen();
                    }
                    window.refresh();
                    POPOUTS.with(|popouts| {
                        if let Some(state) = popouts
                            .borrow_mut()
                            .iter_mut()
                            .find(|state| state.id == handle.window_id())
                        {
                            state.fullscreen = window.is_fullscreen();
                        }
                    });
                });
            });
        });
    }
    current
}

host_fn!(fn sk_fullscreen_window(_g, args) {
    let owner = args.arg(0).as_number().unwrap_or(0.0) as u32;
    Value::boolean(fullscreen_window(owner, args.arg(1).as_bool())).0
});

fn popout_of_node(node: u32) -> Option<usize> {
    POPOUTS.with(|p| p.borrow().iter().position(|w| w.node == node))
}

fn bounds_json(rect: [f32; 4], native_units_per_css_pixel: f32) -> Json {
    let [x, y, width, height] = rect.map(|n| n / native_units_per_css_pixel);
    Json::obj(vec![
        ("x", Json::n(x)),
        ("y", Json::n(y)),
        ("width", Json::n(width)),
        ("height", Json::n(height)),
    ])
}

fn native_units_per_css_pixel() -> f32 {
    if cfg!(target_os = "windows") {
        crate::window::primary_scale()
    } else {
        1.0
    }
}

fn css_to_window_scale(window: &Window) -> f32 {
    if cfg!(target_os = "windows") {
        crate::window::primary_scale() / window.vn_display_scale_factor()
    } else {
        1.0
    }
}

fn apply_native_limits(window: &mut Window, limits: gpui::WindowSizeConstraints) {
    window.vn_set_size_constraints(limits);
    let current = window.viewport_size();
    let fitted = limits.fit(current, true);
    if !window.is_fullscreen() && !window.is_maximized() && fitted != current {
        window.resize(fitted);
    }
}

fn sync_native_limits(node: u32, window: &mut Window) {
    let limits = POPOUTS.with(|popouts| {
        let mut popouts = popouts.borrow_mut();
        let w = popouts.iter_mut().find(|w| w.node == node)?;
        let limits = w.controls.native_limits(css_to_window_scale(window));
        (std::mem::replace(&mut w.applied_limits, limits) != limits).then_some(limits)
    });
    if let Some(limits) = limits {
        apply_native_limits(window, limits);
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn primary_scale_changed(cx: &mut App) {
    let windows = POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .filter(|w| w.controls.limits.min.is_some() || w.controls.limits.max.is_some())
            .map(|w| (w.node, w.handle))
            .collect::<Vec<_>>()
    });
    for (node, handle) in windows {
        cx.defer(move |cx| {
            let _ = gpui::AnyWindowHandle::from(handle)
                .update(cx, |_, window, _| sync_native_limits(node, window));
        });
    }
}

fn native_client_bounds(window: &Window, _cx: &App) -> Option<[f32; 4]> {
    #[cfg(target_os = "windows")]
    {
        let [l, t, r, b] = popout_win::client_rect_on_screen(crate::window::capture_hwnd(window)?)?;
        Some([l, t, r - l, b - t].map(|n| n as f32))
    }
    #[cfg(target_os = "macos")]
    {
        let view = crate::popout_mac::view_of(crate::window::native_window(Some(
            sk_tree::windows::key(window),
        )));
        crate::popout_mac::client_bounds(view).map(|rect| rect.map(|n| n as f32))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = window;
        None
    }
}

fn bounds_changed(node: u32, window: &mut Window, cx: &mut App) {
    report_state(window, cx);
    #[cfg(target_os = "windows")]
    sync_native_limits(node, window);
    let Some(rect) = native_client_bounds(window, cx) else {
        return;
    };
    let moved = POPOUTS.with(|popouts| {
        let mut popouts = popouts.borrow_mut();
        let w = popouts.iter_mut().find(|w| w.node == node)?;
        let old = w.native_client_bounds.replace(rect)?;
        (w.visible && old[..2] != rect[..2]).then_some(w.id)
    });
    if let Some(id) = moved {
        cx.defer(move |cx| {
            let event =
                POPOUTS.with(|p| p.borrow().iter().find(|w| w.id == id).map(|w| w.on_event));
            if let Some(on_event) = event {
                emit_in(
                    cx,
                    on_event,
                    "move",
                    bounds_json(rect, native_units_per_css_pixel()),
                );
            }
        });
    }
}

host_fn!(fn sk_window_bounds(_g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let bounds = POPOUTS.with(|p| p.borrow().iter().find(|w| w.node == node)?.native_client_bounds);
    let Some(rect) = bounds else { return UNDEF };
    JsRuntime::with(|rt| rt.ctx().string(&bounds_json(rect, native_units_per_css_pixel()).to_json())).0
});

host_fn!(fn sk_window_focus(_g, args) {
    let node = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let keyboard = args.arg(1).as_bool().unwrap_or(true);
    with_app(|cx| cx.defer(move |cx| {
        if !keyboard {
            if !crate::quiet::never_focus() {
                raise(node);
            }
            return;
        }
        let handle = POPOUTS.with(|p| p.borrow().iter()
            .find(|w| w.node == node && w.visible && w.focusable).map(|w| w.handle));
        if let Some(handle) = handle {
            if !crate::quiet::never_focus() {
                // AppKit orders the key window within its application. An explicit focus request
                // also brings the application forward, just like appWindow.show().
                #[cfg(target_os = "macos")]
                cx.activate(true);
                let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, window, _| window.activate_window());
            }
        }
    }));
    UNDEF
});

/// `focus({ keyboard: false })`: to the front of its level, the keyboard staying where it is.
/// Linux leaves the window in place.
fn raise(node: u32) {
    let Some((hwnd, view)) = POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .find(|w| w.node == node && w.visible)
            .map(|w| (w.hwnd, w.view))
    }) else {
        return;
    };
    #[cfg(windows)]
    if hwnd != 0 {
        popout_win::raise(hwnd);
    }
    #[cfg(target_os = "macos")]
    crate::popout_mac::order_front(view);
    let _ = (hwnd, view);
}

fn enclosing_popout(node: u32) -> Option<u32> {
    sk_tree::with_tree(|t| {
        let mut cursor = t.node(node)?.parent;
        for _ in 0..1024 {
            if cursor == 0 {
                return None;
            }
            if sk_tree::popped_out(cursor) {
                return Some(cursor);
            }
            cursor = t.node(cursor)?.parent;
        }
        None
    })
}

/// [`emit`] with the app published, so a handler that changes a prop reaches `__sk_window_set_options`.
fn emit_in(cx: &mut App, on_event: u64, kind: &str, detail: Json) {
    if on_event == 0 {
        return;
    }
    sk_runtime::with_published_app(cx, || emit(on_event, kind, detail));
}

fn emit(on_event: u64, kind: &str, detail: Json) {
    if on_event == 0 {
        return;
    }
    // Settle an input dispatch's owed checkpoint first, as every publication does.
    sk_runtime::bridge::settle_owed_drain();
    JsRuntime::with(|rt| {
        let args = [rt.ctx().string(kind), rt.ctx().string(&detail.to_json())];
        if let Err(sk_runtime::redjs::api::Error::Exception(e)) =
            rt.ctx().call(Value(on_event), Value::undefined(), &args)
        {
            let err = rt.describe(e);
            eprintln!("[SkWindow event] {}\n{}", err.header, err.stack);
        }
        // Vue flushes patches on microtasks; drain so the handler's mutations land in this wave.
        rt.ctx().drain_microtasks();
    });
}

/// `window.innerWidth` stays the primary window's (one JS realm), so a pop-out's own size reaches
/// the app via `<SkWindow @resize>`.
fn report_metrics(id: u64, node: u32, window: &Window) {
    let viewport = match sk_tree::bounds_in(node, node) {
        Some((_, _, w, h)) if w > 0.0 && h > 0.0 => (w, h),
        _ => return,
    };
    let focused = window.is_window_active();
    let (on_event, resized, focus_moved) = POPOUTS.with(|p| {
        let mut p = p.borrow_mut();
        let Some(w) = p.iter_mut().find(|w| w.id.as_u64() == id) else {
            return (0, false, false);
        };
        let resized = w.last_metrics != viewport;
        let focus_moved = w.last_focused != focused;
        w.last_metrics = viewport;
        w.last_focused = focused;
        w.fullscreen = window.is_fullscreen();
        (w.on_event, resized, focus_moved)
    });
    if on_event == 0 {
        return;
    }
    if resized {
        emit(
            on_event,
            "resize",
            Json::obj(vec![
                ("width", Json::n(viewport.0)),
                ("height", Json::n(viewport.1)),
                ("scale", Json::n(window.scale_factor())),
            ]),
        );
    }
    if focus_moved {
        crate::stdlib::lifecycle(if focused { "focus" } else { "blur" }, id.to_string());
        emit(
            on_event,
            if focused { "focus" } else { "blur" },
            Json::obj(vec![]),
        );
    }
}

/// `(window id, painted node, title)` for every pop-out, the primary excluded.
#[cfg_attr(not(sk_devtools), allow(dead_code))]
pub fn list() -> Vec<(u64, u32, String)> {
    POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .map(|w| (w.id.as_u64(), w.node, w.title.clone()))
            .collect()
    })
}

/// Goes through `AnyWindowHandle::update` for the reason given at `sk_window_click`.
#[cfg_attr(not(sk_devtools), allow(dead_code))]
pub fn with_window<R>(
    id: u64,
    cx: &mut App,
    f: impl FnOnce(&mut Window, &mut App) -> R,
) -> Option<R> {
    let handle = POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .find(|w| w.id.as_u64() == id)
            .map(|w| w.handle)
    })?;
    gpui::AnyWindowHandle::from(handle)
        .update(cx, |_, window, cx| f(window, cx))
        .ok()
}

fn opening_current(node: u32, token: &Rc<()>) -> bool {
    OPENING.with(|p| {
        p.borrow()
            .iter()
            .any(|(n, pending)| *n == node && Rc::ptr_eq(pending, token))
    })
}

fn finish_opening(node: u32, token: &Rc<()>) {
    OPENING.with(|p| {
        p.borrow_mut()
            .retain(|(n, pending)| *n != node || !Rc::ptr_eq(pending, token))
    });
}

/// Gives the node back to the main window, unless another open or window has it.
fn release_node(node: u32, token: &Rc<()>) {
    finish_opening(node, token);
    if !OPENING.with(|p| p.borrow().iter().any(|(n, _)| *n == node))
        && popout_of_node(node).is_none()
    {
        sk_tree::set_popped_out(node, false);
    }
}

/// Ends an open whose component closed or unmounted meanwhile, which needs no event.
fn abort_open(node: u32, token: &Rc<()>, on_close: u64, on_event: u64) {
    release_node(node, token);
    JsRuntime::with(|rt| {
        for callback in [on_close, on_event].into_iter().filter(|v| *v != 0) {
            // SAFETY: each callback was protected by the open request and has no window owner.
            unsafe { sk_runtime::redjs::ffi::redjs_unprotect(rt.raw(), callback) };
        }
    });
}

/// The platform made no window: the component hears `error`, unless it closed meanwhile.
fn refused(node: u32, token: &Rc<()>, on_close: u64, on_event: u64, why: &str, cx: &mut App) {
    let wanted = opening_current(node, token);
    // Before the event, whose handler may open the same node again.
    release_node(node, token);
    crate::window::advise(&format!(
        "<SkWindow>: the window could not be opened: {why}"
    ));
    if wanted {
        sk_tree::with_tree(|t| t.mark_restyle_subtree(node));
        crate::notify_shell(cx);
        emit_in(
            cx,
            on_event,
            "error",
            Json::obj(vec![("message", Json::s(why))]),
        );
    }
    abort_open(node, token, on_close, on_event);
}

fn open_now(
    node: u32,
    mut opts: Options,
    on_close: u64,
    on_event: u64,
    token: Rc<()>,
    cx: &mut App,
) {
    // The node may have been unmounted between the call and this defer.
    if !opening_current(node, &token) || !sk_tree::with_tree(|t| t.node(node).is_some()) {
        abort_open(node, &token, on_close, on_event);
        return;
    }
    let fitted = opts.controls.limits.fit(
        size(px(opts.width), px(opts.height)),
        opts.bounds[2].is_some() || opts.bounds[3].is_none(),
    );
    opts.width = fitted.width.as_f32();
    opts.height = fitted.height.as_f32();
    let opened_at = Instant::now();
    let (bounds, display_id, css_to_window) = match (opts.x, opts.y) {
        (Some(x), Some(y)) => placed_bounds(x, y, opts.width, opts.height, cx),
        // Centred on the main window's monitor, as a window created hidden is.
        _ => {
            let main = crate::main_window_display(cx);
            let work = main
                .and_then(|id| cx.find_display(id))
                .or_else(|| cx.primary_display())
                .map(|display| display.visible_bounds());
            (
                crate::placement::client_bounds(
                    work,
                    (opts.width, opts.height),
                    None,
                    None,
                    (0., 0.),
                ),
                main,
                1.0,
            )
        }
    };
    if opts.activate && !opts.focusable {
        crate::window::advise(
            "<SkWindow activate :focusable=\"false\">: a window that cannot be activated does not \
             take the foreground when it is shown either — `activate` is ignored",
        );
    }
    let activate = opts.activate && opts.focusable;
    // Created hidden: its styles change before the first show, and the shell reads them then.
    let placed_mac = cfg!(target_os = "macos") && opts.x.is_some() && opts.y.is_some();
    let maximize = opts.maximized && opts.resizable && !opts.cover;
    let hidden_first =
        opts.cover || !opts.focusable || placed_mac || (maximize && !cfg!(target_os = "linux"));
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(if cfg!(target_os = "linux") && maximize {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
            window_background: opts
                .backdrop
                .unwrap_or_else(|| crate::window::config().backdrop)
                .to_gpui(),
            titlebar: Some(TitlebarOptions {
                title: Some(opts.title.clone().into()),
                // `"hidden"` hands the surface to the app, which must paint a `window-drag: move` region.
                appears_transparent: !opts.os_chrome,
                traffic_light_position: crate::window::traffic_light_position(
                    !opts.os_chrome,
                    opts.title_bar_height,
                ),
                ..Default::default()
            }),
            is_resizable: opts.resizable,
            low_latency_surface: opts.low_latency_surface,
            focus: activate && !crate::quiet::never_focus(),
            window_min_size: opts.controls.native_limits(css_to_window).min,
            inactive_frame_interval: None,
            show: opts.visible && !hidden_first,
            is_minimizable: !opts.cover,
            display_id,
            app_owns_titlebar_drag: !opts.os_chrome,
            nonactivating_panel: !opts.focusable,
            ..Default::default()
        },
        move |window, cx| {
            if std::env::var_os("SK_RETAINED_LAYOUT").as_deref() != Some(std::ffi::OsStr::new("0"))
            {
                window.vn_enable_retained_layout();
            }
            // The first draw precedes registration in POPOUTS, so publish_env cannot set the theme yet.
            crate::window::keep_theme(window);
            crate::quiet::send_to_back(window);
            cx.new(|cx| {
                cx.observe_window_bounds(window, move |_, window, cx| {
                    bounds_changed(node, window, cx)
                })
                .detach();
                PopoutShell { node }
            })
        },
    );
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(move |cx| {
            let handle = match opened {
                Ok(handle) => handle,
                Err(error) => {
                    refused(node, &token, on_close, on_event, &format!("{error:#}"), cx);
                    return;
                }
            };
            if !opening_current(node, &token) || !sk_tree::with_tree(|t| t.node(node).is_some()) {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                abort_open(node, &token, on_close, on_event);
                return;
            }
            finish_opening(node, &token);
            let key = handle.window_id().as_u64();
            // Before its first build: `with_control_area` reads it to decide whether `window-drag` is live.
            sk_tree::set_os_chrome_in(key, opts.os_chrome);
            sk_tree::windows::set_full_res_images(key, opts.full_resolution);
            let mut hwnd = 0;
            #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
            let mut view = 0;
            let mut first_frame = (1.0, (0.0, 0.0));
            let mut first_bounds = None;
            let mut applied_limits = gpui::WindowSizeConstraints::default();
            let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, window, cx| {
                applied_limits = opts.controls.native_limits(css_to_window_scale(window));
                if applied_limits != Default::default() {
                    apply_native_limits(window, applied_limits);
                }
                opts.controls.apply(
                    Controls::default(),
                    window,
                    !opts.os_chrome,
                    opts.title_bar_height,
                    false,
                    opts.cover,
                );
                crate::window::remember_native_window(window);
                first_bounds = native_client_bounds(window, cx);
                hwnd = crate::window::capture_hwnd(window).unwrap_or(0);
                #[cfg(target_os = "macos")]
                {
                    view = crate::popout_mac::view_of(crate::window::native_window(Some(key)));
                    // A window that is never activated draws only what the app paints, as on Windows.
                    if !opts.focusable && !opts.os_chrome {
                        window.vn_set_window_buttons(false, 1.0);
                    }
                    if !opts.taskbar {
                        let id = handle.window_id();
                        window.vn_on_fullscreen_transition(move |event| {
                            child_fullscreen(id, view, event)
                        });
                    }
                }
                let client = window.viewport_size();
                first_frame = (
                    window.scale_factor(),
                    (f32::from(client.width), f32::from(client.height)),
                );
                // The OS keeps an owner disabled under its modal dialog, so the X closes the dialog first.
                window.on_window_should_close(cx, |window, cx| {
                    let closing = crate::dialogs::may_close_now(window.window_handle(), cx);
                    #[cfg(sk_devtools)]
                    crate::devtools::debugger::close_answered(closing);
                    closing
                });
                window
                    .observe_window_activation(|window, cx| report_state(window, cx))
                    .detach();
                window
                    .observe_window_visibility(|_, window, cx| {
                        crate::power::note_popout(window);
                        report_state(window, cx);
                    })
                    .detach();
            });
            // While still hidden: the taskbar reads styles on show, and a cover window's first frame must already be monitor-sized.
            if hwnd != 0 {
                if !opts.taskbar {
                    if let Some(main) = crate::window::primary_hwnd() {
                        popout_win::make_owned(hwnd, main);
                    }
                }
                if opts.cover {
                    popout_win::make_cover(hwnd);
                    // A hidden monitor-sized swapchain costs 30 MB at 1440p, 66 MB at 4K; the first show sizes it.
                    cx.spawn(async move |_| warm_small(hwnd)).detach();
                }
                if !opts.focusable {
                    popout_win::make_unfocusable(hwnd);
                }
                if opts.ignore_mouse_events {
                    popout_win::set_click_through(hwnd, true);
                }
                if opts.content_protection {
                    popout_win::set_content_protection(hwnd, true);
                }
            }
            #[cfg(not(target_os = "windows"))]
            posix::apply_live(
                handle,
                posix::Live {
                    always_on_top: opts.always_on_top,
                    click_through: opts.ignore_mouse_events.then_some(true),
                    protection: opts.content_protection.then_some(true),
                    bounds: None,
                },
                cx,
            );
            let title = opts.title.clone();
            POPOUTS.with(|p| {
                p.borrow_mut().push(Popout {
                    node,
                    id: handle.window_id(),
                    title: title.clone(),
                    handle,
                    on_close,
                    on_event,
                    os_chrome: opts.os_chrome,
                    title_bar_height: opts.title_bar_height,
                    backdrop: opts
                        .backdrop
                        .unwrap_or_else(|| crate::window::config().backdrop),
                    resizable: opts.resizable,
                    low_latency_surface: opts.low_latency_surface,
                    controls: opts.controls,
                    applied_limits,
                    last_metrics: (0.0, 0.0),
                    native_client_bounds: first_bounds,
                    state: WindowState::default(),
                    initially_maximized: opts.maximized,
                    last_focused: false,
                    fullscreen: false,
                    hwnd,
                    view,
                    visible: opts.visible,
                    cover: opts.cover,
                    taskbar: opts.taskbar,
                    focusable: opts.focusable,
                    activate,
                    always_on_top: opts.always_on_top,
                    ignore_mouse_events: opts.ignore_mouse_events,
                    content_protection: opts.content_protection,
                    monitor: opts.monitor,
                    requested_bounds: opts.bounds,
                    show: Show {
                        first_place: ((!opts.visible || hidden_first) && !opts.cover).then_some((
                            opts.x,
                            opts.y,
                            opts.width,
                            opts.height,
                        )),
                        ..Show::default()
                    },
                    last_show_ms: 0.0,
                    scale: first_frame.0,
                    viewport: first_frame.1,
                })
            });
            if opts.always_on_top {
                set_always_on_top(handle, true);
            }
            ensure_close_observer(cx);
            let msg = format!(
        "[window] node {node} popped out into window {:?} — the primary window stopped painting it",
        handle.window_id()
    );
            eprintln!("{msg}");
            sk_tree::log::record("window", msg);
            crate::stdlib::lifecycle("open", key.to_string());
            emit_in(
                cx,
                on_event,
                "open",
                Json::obj(vec![
                    ("windowId", Json::n(key as f64)),
                    ("node", Json::n(node as f64)),
                ]),
            );
            let _ = handle.update(cx, |_, window, cx| report_state(window, cx));
            // Nothing in the tree changed, but the primary window must redraw without the subtree.
            crate::notify_shell(cx);
            // Created hidden (see `hidden_first`); this is its first show.
            if opts.visible && hidden_first {
                show_now(handle.window_id(), cx);
            } else if opts.visible {
                // gpui showed it and drew its first frame inside `open_window`; unless `@open` hid it.
                let id = handle.window_id();
                let still_shown =
                    POPOUTS.with(|p| p.borrow().iter().any(|w| w.id == id && w.visible));
                if still_shown {
                    // The initial draw can publish its metrics before POPOUTS contains this window.
                    let _ = handle.update(cx, |_, window, _| report_metrics(key, node, window));
                    report_show(cx, id, on_event, opened_at.elapsed());
                    #[cfg(target_os = "macos")]
                    if !opts.taskbar {
                        cx.spawn(async move |_| want_child(id)).detach();
                    }
                }
            }
        });
    })
    .detach();
}

/// Client bounds are CSS px at the main window's scale, as live `bounds` and a hidden window's first show
/// read them. gpui takes the rectangle in its target display's own logical px, so the display is the
/// one under the window's centre, named explicitly.
fn placed_bounds(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    cx: &App,
) -> (Bounds<gpui::Pixels>, Option<gpui::DisplayId>, f32) {
    let size = size(px(width), px(height));
    let as_given = (
        Bounds {
            origin: point(px(x), px(y)),
            size,
        },
        None,
        1.0,
    );
    let scale = crate::window::primary_scale();
    let centre = ((x + width / 2.0) * scale, (y + height / 2.0) * scale);
    let Some((id, monitor)) =
        popout_win::monitor_at(centre.0.round() as i32, centre.1.round() as i32)
    else {
        return as_given;
    };
    let id = gpui::DisplayId::new(id);
    let Some(display) = cx.find_display(id) else {
        return as_given;
    };
    let logical_width = f32::from(display.bounds().size.width);
    if logical_width <= 0.0 {
        return as_given;
    }
    let display_scale = (monitor[2] - monitor[0]) as f32 / logical_width;
    let (bounds, css_to_window) = display_bounds(as_given.0, scale, display_scale);
    (bounds, Some(id), css_to_window)
}

fn display_bounds(
    mut client: Bounds<gpui::Pixels>,
    primary_scale: f32,
    display_scale: f32,
) -> (Bounds<gpui::Pixels>, f32) {
    let css_to_window = primary_scale / display_scale;
    client *= css_to_window;
    (client, css_to_window)
}

/// Edge, physical px, of the hidden window a cover window waits as.
const WARM_SIZE: i32 = 64;
/// How long a hidden cover window keeps its monitor-sized swapchain before going back to [`WARM_SIZE`].
const SHRINK_AFTER: Duration = Duration::from_secs(30);
/// After a hide the window draws once to hand back its atlas tiles.
const TIDY_AFTER: Duration = Duration::from_millis(500);

/// The frame is drawn before the show: a hidden window gets no `WM_PAINT`, so DWM would otherwise
/// show its previous picture until the next vsync. A cover window is placed on its monitor first so
/// that frame is already monitor-sized.
fn show_now(id: WindowId, cx: &mut App) {
    let Some((handle, hwnd, cover, activate, first, maximize, monitor, on_top, epoch)) = POPOUTS
        .with(|p| {
            let mut p = p.borrow_mut();
            let w = p.iter_mut().find(|w| w.id == id)?;
            w.show.request(true);
            Some((
                w.handle,
                w.hwnd,
                w.cover,
                w.activate,
                w.show.first_place,
                w.show.first_place.is_some() && w.initially_maximized && w.resizable,
                w.monitor,
                w.always_on_top,
                w.show.epoch,
            ))
        })
    else {
        return;
    };
    if hwnd == 0 {
        #[cfg(not(target_os = "windows"))]
        posix::show(
            id,
            epoch,
            handle,
            cover,
            first.and_then(|(x, y, _, _)| x.zip(y)),
            maximize,
            activate && !crate::quiet::never_focus(),
            on_top,
            move || {
                #[cfg(target_os = "macos")]
                want_child(id);
            },
            cx,
        );
        return;
    }
    let main = crate::window::primary_hwnd();
    let target = if cover {
        cover_rect(main, monitor).filter(|r| popout_win::window_rect(hwnd) != Some(*r))
    } else {
        first.and_then(|f| first_rect(hwnd, main, f))
    };
    let _ = gpui::AnyWindowHandle::from(handle).update(cx, |_, window, _| window.refresh());
    let activate = activate && !crate::quiet::never_focus();
    // Outside this update: the draw takes the app.
    cx.spawn(async move |cx| {
        if !show_current(id, epoch) {
            return;
        }
        if let Some(r) = target {
            popout_win::set_rect(hwnd, r);
            // A frame drawn while it was being placed is not the show's.
            cx.update(|_| {
                POPOUTS.with(|p| {
                    if let Some(w) = p
                        .borrow_mut()
                        .iter_mut()
                        .find(|w| w.id == id && w.show.epoch == epoch)
                    {
                        w.show.drawn = false;
                    }
                })
            });
        }
        popout_win::paint_now(hwnd);
        if !show_current(id, epoch) {
            return;
        }
        popout_win::show_initial(hwnd, activate, maximize);
        crate::quiet::send_hwnd_to_back(hwnd);
        // Whatever became topmost while it was hidden would stay above it.
        if on_top {
            crate::window::set_always_on_top_hwnd(hwnd, true);
        }
        cx.update(|cx| shown(id, epoch, cx));
    })
    .detach();
}

/// Every resize of a pop-out runs outside any `App` update: gpui hears of a new size through
/// `WM_SIZE` and a callback that needs the app; inside an update that callback is lost and the
/// swapchain follows the new size while layout stays at the old one.
fn warm_small(hwnd: isize) {
    if let Some(r) = popout_win::window_rect(hwnd) {
        popout_win::set_rect(hwnd, [r[0], r[1], r[0] + WARM_SIZE, r[1] + WARM_SIZE]);
    }
}

fn show_current(id: WindowId, epoch: u64) -> bool {
    POPOUTS.with(|p| {
        p.borrow()
            .iter()
            .any(|w| w.id == id && w.show.epoch == epoch && w.visible)
    })
}

fn shown(id: WindowId, epoch: u64, cx: &mut App) {
    let report = POPOUTS.with(|p| {
        let mut p = p.borrow_mut();
        let w = p.iter_mut().find(|w| w.id == id && w.visible)?;
        Some((w.on_event, w.show.complete(epoch)?))
    });
    if let Some((on_event, took)) = report {
        report_show(cx, id, on_event, took);
    }
}

fn report_show(cx: &mut App, id: WindowId, on_event: u64, took: Duration) {
    let ms = took.as_secs_f64() * 1000.0;
    let viewport = POPOUTS.with(|p| {
        let mut p = p.borrow_mut();
        let w = p.iter_mut().find(|w| w.id == id)?;
        w.last_show_ms = ms;
        Some((w.viewport, w.scale))
    });
    let Some(((width, height), scale)) = viewport else {
        return;
    };
    emit_in(
        cx,
        on_event,
        "show",
        Json::obj(vec![
            ("firstFrameMs", Json::n(ms)),
            ("width", Json::n(width)),
            ("height", Json::n(height)),
            ("scale", Json::n(scale)),
        ]),
    );
}

/// Called from the pop-out's own render; also records the scale [`sk_window_map_rect`] needs.
fn frame_drawn(id: u64, window: &Window, cx: &mut App) {
    let report = POPOUTS.with(|p| {
        let mut p = p.borrow_mut();
        let w = p.iter_mut().find(|w| w.id.as_u64() == id)?;
        w.scale = window.vn_display_scale_factor();
        let size = window.viewport_size();
        w.viewport = (f32::from(size.width), f32::from(size.height));
        w.show.draw().then_some((w.id, w.show.epoch))
    });
    if let Some((wid, epoch)) = report {
        cx.defer(move |cx| shown(wid, epoch, cx));
    }
}

/// Activation returns to the main window if this one had it. Unless shown again first, a hidden
/// window gets no frames, so after [`TIDY_AFTER`] it draws once to return its atlas tiles, and
/// after [`SHRINK_AFTER`] a cover window goes back to [`WARM_SIZE`].
fn hide_now(id: WindowId, cx: &mut App) {
    let Some((hwnd, epoch, on_event, cover)) = POPOUTS.with(|p| {
        let mut p = p.borrow_mut();
        let w = p.iter_mut().find(|w| w.id == id)?;
        w.show.request(false);
        Some((w.hwnd, w.show.epoch, w.on_event, w.cover))
    }) else {
        return;
    };
    if hwnd == 0 {
        #[cfg(target_os = "macos")]
        if let Some(view) = POPOUTS.with(|p| p.borrow().iter().find(|w| w.id == id).map(|w| w.view))
        {
            drop_child(id, view);
        }
        #[cfg(not(target_os = "windows"))]
        if posix::hide(id, cx) {
            emit_in(cx, on_event, "hide", Json::obj(vec![]));
        }
        return;
    }
    let return_to = crate::window::primary_hwnd().filter(|_| !crate::quiet::never_focus());
    popout_win::hide(hwnd, return_to);
    emit_in(cx, on_event, "hide", Json::obj(vec![]));
    cx.spawn(async move |cx| {
        cx.background_executor().timer(TIDY_AFTER).await;
        if cx.update(|cx| still_hidden(id, epoch, cx)) {
            popout_win::paint_now(hwnd);
        }
        if !cover {
            return;
        }
        cx.background_executor()
            .timer(SHRINK_AFTER - TIDY_AFTER)
            .await;
        if cx.update(|cx| still_hidden(id, epoch, cx)) {
            warm_small(hwnd);
            popout_win::paint_now(hwnd);
            sk_tree::log::record(
                "window",
                format!("[window] the hidden cover window {id:?} went back to its warm size"),
            );
        }
    })
    .detach();
}

/// Whether the hide `epoch` is still the latest event for the window; if so it is made dirty for
/// the caller's draw outside this update.
fn still_hidden(id: WindowId, epoch: u64, cx: &mut App) -> bool {
    let Some((handle, hwnd)) = POPOUTS.with(|p| {
        let p = p.borrow();
        let w = p.iter().find(|w| w.id == id)?;
        (w.show.epoch == epoch && !w.visible).then_some((w.handle, w.hwnd))
    }) else {
        return false;
    };
    if popout_win::is_visible(hwnd) {
        return false;
    }
    gpui::AnyWindowHandle::from(handle)
        .update(cx, |_, window, _| window.refresh())
        .is_ok()
}

fn live_client_rect(
    window: popout_win::Rect,
    client: popout_win::Rect,
    scale: f32,
    bounds: [Option<f32>; 4],
) -> popout_win::Rect {
    let border = [
        client[0] - window[0],
        client[1] - window[1],
        window[2] - client[2],
        window[3] - client[3],
    ];
    let x = bounds[0].map_or(client[0], |n| (n * scale).round() as i32);
    let y = bounds[1].map_or(client[1], |n| (n * scale).round() as i32);
    let width = bounds[2].map_or(client[2] - client[0], |n| {
        (n * scale).round().max(1.0) as i32
    });
    let height = bounds[3].map_or(client[3] - client[1], |n| {
        (n * scale).round().max(1.0) as i32
    });
    [
        x - border[0],
        y - border[1],
        x + width + border[2],
        y + height + border[3],
    ]
}

/// First-show rect of a window created hidden without `cover`: client size at `x`/`y` or centred
/// on the main window's monitor, CSS px at the main window's scale.
fn first_rect(
    hwnd: isize,
    main: Option<isize>,
    (x, y, w, h): (Option<f32>, Option<f32>, f32, f32),
) -> Option<popout_win::Rect> {
    let scale = crate::window::primary_scale();
    let (win, client) = (
        popout_win::window_rect(hwnd)?,
        popout_win::client_rect_on_screen(hwnd)?,
    );
    let border = [
        client[0] - win[0],
        client[1] - win[1],
        win[2] - client[2],
        win[3] - client[3],
    ];
    let (cw, ch) = ((w * scale).round() as i32, (h * scale).round() as i32);
    let monitor = main
        .and_then(popout_win::monitor_rect)
        .unwrap_or([0, 0, cw, ch]);
    let left = x.map_or(monitor[0] + (monitor[2] - monitor[0] - cw) / 2, |x| {
        (x * scale).round() as i32
    });
    let top = y.map_or(monitor[1] + (monitor[3] - monitor[1] - ch) / 2, |y| {
        (y * scale).round() as i32
    });
    Some([
        left - border[0],
        top - border[1],
        left + cw + border[2],
        top + ch + border[3],
    ])
}

fn ensure_close_observer(cx: &mut App) {
    if CLOSED_SUB.with(|s| s.borrow().is_some()) {
        return;
    }
    let sub = cx.on_window_closed(|cx, id| on_window_closed(id, cx));
    CLOSED_SUB.with(|s| *s.borrow_mut() = Some(sub));
}

/// The X button, `window.close()` and `__sk_window_close` all arrive here.
fn on_window_closed(id: WindowId, cx: &mut App) {
    let Some(i) = POPOUTS.with(|p| p.borrow().iter().position(|w| w.id == id)) else {
        return;
    };
    let popout = POPOUTS.with(|p| p.borrow_mut().remove(i));
    crate::stdlib::lifecycle("close", id.as_u64().to_string());
    #[cfg(target_os = "macos")]
    drop_child(id, popout.view);
    crate::power::forget_popout(id.as_u64());
    sk_tree::set_popped_out(popout.node, false);
    // Its atlas is destroyed, so owed tiles must not reach another window's `drop_image`, which could remove keys a live window re-inserted.
    sk_tree::forget_window(id.as_u64());
    let msg = format!(
        "[window] the pop-out window for node {} closed — the subtree is back in the primary \
         window",
        popout.node
    );
    eprintln!("{msg}");
    sk_tree::log::record("window", msg);
    // Re-cascade: the subtree answered against the pop-out's `@media` env.
    sk_tree::with_tree(|t| t.mark_restyle_subtree(popout.node));
    crate::notify_shell(cx);
    if popout.on_close != 0 {
        sk_runtime::bridge::settle_owed_drain();
        JsRuntime::with(|rt| {
            let args = [Value::int32(popout.node as i32)];
            if let Err(sk_runtime::redjs::api::Error::Exception(e)) =
                rt.ctx()
                    .call(Value(popout.on_close), Value::undefined(), &args)
            {
                let err = rt.describe(e);
                eprintln!("[window close callback] {}\n{}", err.header, err.stack);
            }
            rt.ctx().drain_microtasks();
            // Fired once, so unrooted here; otherwise each open/close cycle leaks a function.
            // SAFETY: `on_close` was protected in `__sk_window_open` and not unprotected before.
            unsafe { sk_runtime::redjs::ffi::redjs_unprotect(rt.raw(), popout.on_close) };
        });
    }
    // The window is gone, but the app goes on.
    #[cfg(sk_devtools)]
    crate::devtools::debugger::close_answered(false);
    if popout.on_event != 0 {
        // SAFETY: as `on_close` above: protected once at open, unprotected once here.
        JsRuntime::with(|rt| unsafe {
            sk_runtime::redjs::ffi::redjs_unprotect(rt.raw(), popout.on_event)
        });
    }
}

/// Registered with sk-tree so a JS wave started inside an input listener reaches every window (the
/// listener consumed the dirty flag). Deferred: `update_window` on a window already being updated
/// fails and the refresh is lost; `cx.defer` runs once every window is back.
pub(crate) fn repaint_all(cx: &mut App) {
    cx.defer(|cx| {
        crate::refresh_main(cx);
        notify_all(cx);
    });
}

pub fn install(rt: &JsRuntime) {
    sk_tree::set_repaint_all(repaint_all);
    rt.register(
        "__sk_fullscreen_window",
        2,
        sk_fullscreen_window as *const _,
    );
    rt.register(
        "__sk_context_menu_open",
        12,
        sk_context_menu_open as *const _,
    );
    rt.register(
        "__sk_context_menu_style",
        4,
        sk_context_menu_style as *const _,
    );
    rt.register(
        "__sk_context_menu_range",
        2,
        sk_context_menu_range as *const _,
    );
    rt.register(
        "__sk_context_menu_close",
        2,
        sk_context_menu_close as *const _,
    );
    rt.register(
        "__sk_context_menu_pointer",
        5,
        sk_context_menu_pointer as *const _,
    );
    rt.register("__sk_window_open", 4, sk_window_open as *const _);
    rt.register("__sk_window_close", 1, sk_window_close_popout as *const _);
    rt.register("__sk_window_popouts", 0, sk_window_popouts as *const _);
    rt.register("__sk_window_click", 3, sk_window_click as *const _);
    #[cfg(target_os = "macos")]
    rt.register(
        "__sk_window_post_mouse",
        4,
        sk_window_post_mouse as *const _,
    );
    rt.register(
        "__sk_window_set_options",
        2,
        sk_window_set_options as *const _,
    );
    rt.register("__sk_window_map_rect", 2, sk_window_map_rect as *const _);
    rt.register("__sk_window_focus", 1, sk_window_focus as *const _);
    rt.register("__sk_window_control", 2, sk_window_control as *const _);
    rt.register("__sk_window_bounds", 1, sk_window_bounds as *const _);
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_show_once_after_native_show_and_draw_in_either_order() {
        let mut show = Show::default();
        show.request(true);
        assert!(!show.draw());
        assert!(!show.draw());
        assert!(show.complete(show.epoch).is_some());
        assert!(!show.draw());
        assert!(show.complete(show.epoch).is_none());

        show.request(true);
        assert!(show.complete(show.epoch).is_none());
        assert!(show.draw());
        assert!(show.complete(show.epoch).is_some());
        assert!(!show.draw());
    }

    #[test]
    fn a_cancelled_show_cannot_consume_the_first_draw_after_reopening() {
        let bounds = (Some(50.), Some(30.), 320., 160.);
        let mut show = Show {
            first_place: Some(bounds),
            ..Show::default()
        };
        show.request(true);
        let stale = show.epoch;
        show.request(false);
        show.request(true);
        assert!(!show.draw());
        assert!(show.complete(stale).is_none());
        assert_eq!(show.first_place, Some(bounds));
        assert!(show.complete(show.epoch).is_some());
        assert_eq!(show.first_place, None);
    }

    #[test]
    fn live_partial_bounds_preserve_frame_and_untouched_dimensions() {
        let window = [90, 70, 530, 420];
        let client = [100, 100, 520, 410];
        assert_eq!(
            super::live_client_rect(window, client, 1.5, [Some(200.0), None, Some(300.0), None]),
            [290, 70, 760, 420]
        );
        assert_eq!(
            super::live_client_rect(window, client, 1.0, [None; 4]),
            window
        );
    }

    use super::*;

    #[test]
    fn stationary_client_bounds_follow_the_main_windows_dpi_without_a_new_sample() {
        let native_rect = [-300.0, 200.0, 600.0, 400.0];
        let read = |primary_scale| {
            let json = bounds_json(native_rect, primary_scale);
            ["x", "y", "width", "height"].map(|key| json.get(key).unwrap().as_f64().unwrap())
        };
        assert_eq!(read(1.0), [-300.0, 200.0, 600.0, 400.0]);
        assert_eq!(read(2.0), [-150.0, 100.0, 300.0, 200.0]);
    }

    #[test]
    fn reopening_a_constrained_client_rect_at_another_dpi_preserves_its_physical_bounds() {
        let client = Bounds::new(point(px(-200.0), px(100.0)), size(px(400.0), px(210.0)));
        let controls = parse_options(r#"{"minWidth":400,"maxHeight":210}"#).controls;
        let (placement, css_to_window) = display_bounds(client, 1.5, 2.0);
        let native = controls.native_limits(css_to_window);
        assert_eq!(native.min, Some(size(px(300.0), px(0.0))));
        assert_eq!(native.max, Some(size(px(f32::MAX), px(157.5))));
        assert_eq!(native.fit(placement.size, true), placement.size);
        assert_eq!(
            placement.to_device_pixels(2.0),
            client.to_device_pixels(1.5)
        );
        let (_, reverse_scale) = display_bounds(client, 2.0, 1.5);
        let reverse = controls.native_limits(reverse_scale);
        assert_eq!(reverse.max.unwrap().width, px(f32::MAX));
        assert_eq!(reverse.max.unwrap().height, px(280.0));
    }

    #[test]
    fn a_partial_live_size_keeps_the_other_axis_in_main_window_css_pixels() {
        let controls = parse_options(r#"{"maxWidth":500}"#).controls;
        let request = [None, None, Some(460.0), None];
        let native = size(px(300.0), px(180.0));
        assert_eq!(
            controls.fit_bounds(request, native, 0.75),
            [None, None, Some(460.0), Some(240.0)]
        );

        let controls = parse_options(r#"{"minWidth":400,"aspectRatio":2}"#).controls;
        let native = controls.native_limits(0.75);
        assert_eq!(native.aspect, Some(2.0));
        assert_eq!(
            native.fit(size(px(100.0), px(80.0)), true),
            size(px(300.0), px(150.0))
        );
    }

    #[test]
    fn state_events_are_edges_and_carry_both_transitions() {
        let normal = WindowState::default();
        let max = WindowState {
            maximized: true,
            minimized: false,
        };
        let min = WindowState {
            maximized: true,
            minimized: true,
        };
        assert_eq!(max.changes(normal), [Some("maximize"), None]);
        assert_eq!(max.changes(max), [None, None]);
        assert_eq!(min.changes(max), [None, Some("minimize")]);
        assert_eq!(max.changes(min), [None, Some("restore")]);
        assert_eq!(normal.changes(max), [Some("unmaximize"), None]);
        assert!(parse_options(r#"{"maximized":true}"#).maximized);
        assert!(!parse_options("{}").maximized);
    }

    #[test]
    fn a_corner_follows_the_caption_the_window_was_created_with() {
        for (chrome, os_chrome, corner) in [
            ("hidden", true, WindowCorner::Round),
            ("default", false, WindowCorner::Radius(20.)),
        ] {
            let mut o = parse_options(&format!(
                r#"{{"chrome":"{chrome}","backdrop":"none","corner":20}}"#
            ));
            o.resolve_corner(os_chrome);
            assert_eq!(o.controls.corner, corner);
        }
    }

    #[test]
    fn options_are_read_off_the_json() {
        assert!(!parse_options("{}").low_latency_surface);
        let o = parse_options(
            r#"{"title":"Palette","x":100,"y":200,"width":300,"height":150,
                "chrome":"hidden","alwaysOnTop":true,"resizable":false,"lowLatencySurface":true,
                "minWidth":120,"minHeight":90,"backdrop":"acrylic"}"#,
        );
        assert_eq!(o.title, "Palette");
        assert_eq!(o.x, Some(100.0));
        assert_eq!(o.y, Some(200.0));
        assert_eq!((o.width, o.height), (300.0, 150.0));
        assert!(!o.os_chrome);
        assert!(o.always_on_top);
        assert!(o.low_latency_surface);
        assert!(!o.resizable);
        assert_eq!(o.controls.limits.min, Some(size(px(120.0), px(90.0))));
        assert_eq!(o.backdrop, Some(Backdrop::Acrylic));
    }
}
