#[cfg(sk_devtools)]
use crate::devtools;
use crate::{perf, power, window};
use gpui::{
    div, prelude::*, px, rgba, App, Context, Entity, WeakEntity, Window, WindowControlArea,
};
use std::cell::RefCell;

pub(crate) struct Shell;

thread_local! {
    static SHELL: RefCell<Option<WeakEntity<Shell>>> = const { RefCell::new(None) };
    /// The primary window itself, not its root view: the multi-window repaint fan-out runs inside
    /// input listeners, where the root view may already be borrowed.
    pub(crate) static MAIN_WINDOW: std::cell::Cell<Option<gpui::AnyWindowHandle>> =
        const { std::cell::Cell::new(None) };
}

/// The forced synchronous layout a DOM measurement asks for (`sk_tree::set_sync_layout`): draws the
/// primary window once. `with_app` is `None` inside a real frame, so this never runs inside a draw.
///
/// Unleased window (boot, first mount): through its handle. Later waves run leased, where
/// `handle.update` fails, so the draw goes through the window that wave published.
///
/// Never inside a gpui input listener: gpui has the frame's listeners taken out, and a draw would
/// swap the frame under them. The read stays stale there.
pub(crate) fn sync_layout() {
    let Some(handle) = MAIN_WINDOW.with(|w| w.get()) else {
        return;
    };
    let draw = |window: &mut gpui::Window, cx: &mut gpui::App| {
        sk_runtime::bridge::with_draw(|| window.draw(cx).clear(cx))
    };
    let drew = sk_runtime::bridge::with_app(|cx| {
        handle.update(cx, |_, window, cx| draw(window, cx)).is_ok()
    });
    if drew != Some(false) || sk_tree::in_input_dispatch() {
        return;
    }
    sk_runtime::with_commit(|window, cx| {
        if window.window_handle() == handle {
            draw(window, cx);
        }
    });
}

/// The display the primary window is on. Outside any update of the primary window.
pub(crate) fn main_window_display(cx: &mut App) -> Option<gpui::DisplayId> {
    let handle = MAIN_WINDOW.with(|w| w.get())?;
    handle
        .update(cx, |_, window, cx| window.display(cx).map(|d| d.id()))
        .ok()
        .flatten()
}

/// The primary window's gpui id (devtools `windows` calls it `main`).
#[cfg(sk_devtools)]
pub(crate) fn main_window_id() -> Option<u64> {
    MAIN_WINDOW
        .with(|w| w.get())
        .map(|h| h.window_id().as_u64())
}

/// Not `Window::refresh`: that raises gpui's `refreshing` flag, which makes the frame ignore every
/// `Entity::cached` recording and defeats the retained-render cache.
pub(crate) fn refresh_main(cx: &mut App) {
    notify_shell(cx);
}

pub(crate) fn notify_shell(cx: &mut App) {
    SHELL.with(|s| {
        if let Some(shell) = s.borrow().as_ref().and_then(|w| w.upgrade()) {
            shell.update(cx, |_, cx| cx.notify());
        }
    });
}

pub(crate) fn attach(cx: &mut App) -> Entity<Shell> {
    let shell = cx.new(|_| Shell);
    SHELL.with(|s| *s.borrow_mut() = Some(shell.downgrade()));
    shell
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(sk_devtools)]
        let _allocation_scope = crate::heapcount::recording::scope("render", "frame/build");
        perf::render_begin();
        #[cfg(sk_devtools)]
        let started = std::time::Instant::now();
        let el = self.render_body(window, cx);
        #[cfg(sk_devtools)]
        devtools::emulation::stretch(started.elapsed());
        window.defer(cx, |window, _| power::note_primary(window));
        #[cfg(target_os = "macos")]
        crate::popout::attach_pending(cx);
        perf::render_done();
        // An input dispatch flushes its own changes and draws, and a paced pump may not follow it.
        #[cfg(sk_devtools)]
        devtools::broadcast_frame();
        el
    }
}

impl Shell {
    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let shell = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .text_color(gpui::white())
            .font_family(".SystemUIFont");
        #[cfg(not(target_os = "windows"))]
        let shell = crate::chrome_posix::wrap(shell, window, true);
        let shell = match window::opaque_fill(window::backdrop(), window::effective_dark(window)) {
            Some(fill) => shell.bg(fill),
            None => shell,
        };
        if !window::fallback_titlebar() {
            return shell
                .child(sk_tree::build_root(window, cx))
                .children(sk_tree::build_view_transition())
                .children(window_controls_overlay(window))
                .children(inspector_overlay());
        }
        shell
            .child(
                div()
                    .id("titlebar")
                    .window_control_area(WindowControlArea::Drag)
                    .h(px(window::title_bar_height()))
                    .overflow_hidden()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .child(window::title()),
            )
            // `flex_1().min_h(0)` gives the app root a definite box; an auto-height slot would break
            // `h-full`, `overflow: auto` and `position: fixed` inside the app.
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(sk_tree::build_root(window, cx)),
            )
            .children(sk_tree::build_view_transition())
            .children(window_controls_overlay(window))
            .children(inspector_overlay())
    }
}

/// Lives in the shell, not the app's tree, so the inspector never appears in the tree it inspects.
fn inspector_overlay() -> Option<gpui::Deferred> {
    #[cfg(sk_devtools)]
    {
        devtools::highlight_overlay()
    }
    #[cfg(not(sk_devtools))]
    {
        None
    }
}

/// The host-drawn caption-button cluster (`titleBarOverlay`), top-right.
///
/// `window_control_area` makes `WM_NCHITTEST` answer HTMINBUTTON/HTMAXBUTTON/HTCLOSE, so the OS
/// performs the action and HTMAXBUTTON arms the Windows 11 snap-layouts flyout.
fn window_controls_overlay(window: &Window) -> Option<gpui::Deferred> {
    let (height, overlay, opacity) = window::overlay()?;
    let dark = window::effective_dark(window);
    // Win10 has these code points in Segoe MDL2 Assets; `fallbacks` is DirectWrite's per-code-point chain.
    const MIN: &str = "\u{e921}";
    const MAX: &str = "\u{e922}";
    const CLOSE: &str = "\u{e8bb}";
    let glyph_font = gpui::Font {
        family: "Segoe Fluent Icons".into(),
        fallbacks: Some(gpui::FontFallbacks::from_fonts(vec![
            "Segoe MDL2 Assets".to_string(),
            "Segoe UI Symbol".to_string(),
        ])),
        ..Default::default()
    };
    let symbol = overlay
        .symbol_color
        .map(rgba)
        .unwrap_or_else(|| rgba(if dark { 0xffffffe0 } else { 0x000000e0 }));
    let hover = if dark { 0xffffff1a } else { 0x0000000f };
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea, hover: u32| {
        div()
            .id(id)
            .w(px(window::OVERLAY_BUTTON_WIDTH))
            .h(px(height))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.))
            .text_color(symbol)
            .font(glyph_font.clone())
            .window_control_area(area)
            .hover(|s| s.bg(rgba(hover)))
            .child(glyph)
    };
    let mut strip = div()
        .absolute()
        .top_0()
        .right_0()
        .opacity(opacity)
        .h(px(height))
        .flex()
        .flex_row();
    if let Some(bg) = overlay.color {
        strip = strip.bg(rgba(bg));
    }
    let strip = strip
        .child(button("wco-min", MIN, WindowControlArea::Min, hover))
        .child(button("wco-max", MAX, WindowControlArea::Max, hover))
        .child(button(
            "wco-close",
            CLOSE,
            WindowControlArea::Close,
            0xc42b1cff,
        ));
    // The page's positioned and `z-index`ed boxes are deferred draws, painted and hit-tested after
    // every in-flow element; the cluster must come after all of them.
    Some(gpui::deferred(strip).priority(CAPTION_PRIORITY))
}

const CAPTION_PRIORITY: usize = usize::MAX;
