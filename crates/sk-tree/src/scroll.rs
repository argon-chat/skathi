//! Programmatic scrolling, wheel steps, keyboard scrolling and touch gestures.
//!
//! - The write is synchronous and the read sees it at once (a `ScrollHandle` is an `Rc<RefCell<…>>`),
//!   with the same clamp gpui's wheel handler applies.
//! - A write lays out first, as a read does: the clamp needs `max_offset`, and `list.append(row);
//!   list.scrollTop = list.scrollHeight` appends after the last frame.
//! - The `scroll` event is asynchronous, as in a browser: a write queues the node and
//!   [`dispatch_pending`] (from [`crate::frame_tick`], the one place with a `Window`) fires it.
//! - A rectangle read after a scroll is corrected, not re-measured ([`unpainted_shift`]): a second
//!   `draw` is refused inside the window's own update.
//! - A smooth scroll (`behavior: "smooth"`, or `auto` on a box with `scroll-behavior: smooth`)
//!   glides there over the next frames ([`tick`]); a read sees where it is so far. An instant
//!   scroll of the same box, or the user scrolling it, stops the glide.
//! - A box with `scroll-snap-type` lands on a snap position ([`crate::snap`]).
//! - The keyboard scrolls too ([`bind_root`]), and a finger ([`pan`], then [`fling`] on gpui's
//!   touch fling curve, which ends at the box's edge).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{point, px, App, Entity, Pixels, Point, ScrollHandle, Window};

use crate::render;
use crate::tree;

pub(crate) fn scroll_parent(t: &tree::Tree, id: u32) -> u32 {
    if let Some(block) = crate::anchor::block_for_scroll(id) {
        return block;
    }
    if t.node(id)
        .and_then(|n| n.computed.as_ref())
        .is_some_and(|c| c.extras.fixed == Some(true))
    {
        return crate::anchor::fixed_block(t, id).unwrap_or(0);
    }
    crate::windows::painted_parent(t, id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align {
    Start,
    Center,
    End,
    Nearest,
}

/// CSSOM View's `ScrollBehavior`; `Auto` defers to the scrolled box's `scroll-behavior`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Behavior {
    Auto,
    Instant,
    Smooth,
}

impl Behavior {
    fn smooth_for(self, id: u32) -> bool {
        match self {
            Behavior::Instant => false,
            Behavior::Smooth => true,
            Behavior::Auto => tree::read_tree(|t| {
                t.node(id)
                    .and_then(|n| n.computed.as_ref())
                    .and_then(|cs| cs.extras.scroll_smooth)
            })
            .unwrap_or(false),
        }
    }
}

struct Glide {
    from: Point<Pixels>,
    to: Point<Pixels>,
    start: Instant,
    duration: Duration,
    /// The offset the glide last wrote: anything else means something else scrolled the box.
    last: Point<Pixels>,
    curve: Curve,
    /// A touch started it (a fling, a snap settle after a pan): the next touch stops it.
    touch: bool,
    /// The box a wheel step moved: a control and its overflow wrapper share one node id.
    scroller: Option<ScrollBox>,
}

enum Curve {
    Programmatic,
    Fling(gpui::Fling),
    Wheel { sampled: Instant },
}

impl Glide {
    fn new(from: Point<Pixels>, to: Point<Pixels>) -> Self {
        let distance = f32::from((to.x - from.x).abs()).max(f32::from((to.y - from.y).abs()));
        Glide {
            from,
            to,
            start: Instant::now(),
            duration: glide_duration(distance),
            last: from,
            curve: Curve::Programmatic,
            touch: false,
            scroller: None,
        }
    }

    fn wheel(from: Point<Pixels>, to: Point<Pixels>, start: Instant) -> Self {
        Self {
            from,
            to,
            start,
            duration: Duration::from_millis(120),
            last: from,
            curve: Curve::Wheel { sampled: start },
            touch: false,
            scroller: None,
        }
    }

    fn rebase_editor(&mut self, at: Point<Pixels>, cx: &App) {
        if self.last.y == at.y {
            return;
        }
        let Some(ScrollBox::Editor(editor)) = &self.scroller else {
            return;
        };
        let shared = editor.read(cx).shared();
        if let Some(top) = shared.geometry.borrow().corrected_wheel_top(-self.last.y) {
            let shift = -top - self.last.y;
            self.from.y += shift;
            self.to.y += shift;
            self.last.y = -top;
        }
    }

    fn at(&self, now: Instant) -> (Point<Pixels>, bool) {
        let elapsed = now.saturating_duration_since(self.start);
        if let Curve::Fling(fling) = self.curve {
            if elapsed >= self.duration {
                return (self.to, true);
            }
            let d = fling.distance_at(elapsed);
            return (
                Point {
                    x: self.from.x + px(fling.direction.x * d),
                    y: self.from.y + px(fling.direction.y * d),
                },
                false,
            );
        }
        let t = elapsed.as_secs_f32() / self.duration.as_secs_f32().max(f32::EPSILON);
        if t >= 1.0 {
            return (self.to, true);
        }
        let e = match self.curve {
            Curve::Wheel { .. } => t * (2.0 - t),
            _ => ease_in_out(t),
        };
        let lerp = |a: Pixels, b: Pixels| a + (b - a) * e;
        (
            Point {
                x: lerp(self.from.x, self.to.x),
                y: lerp(self.from.y, self.to.y),
            },
            false,
        )
    }
}

/// Longer for a longer way, as in browsers, within the 150-500 ms they keep a programmatic glide to.
fn glide_duration(distance: f32) -> Duration {
    Duration::from_secs_f32((distance.sqrt() * 15.0).clamp(150.0, 500.0) / 1000.0)
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Info {
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) scroll_width: f32,
    pub(crate) scroll_height: f32,
    /// Content size and clamp are from the LAST PAINTED frame: the tree changed in this JS wave and a
    /// layout could not be forced ([`crate::dom::layout_if_stale`]).
    pub(crate) stale: bool,
}

thread_local! {
    static SMOOTH_WHEEL: Cell<bool> = const { Cell::new(true) };
    static PENDING: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    static AT_BUILD: RefCell<HashMap<u32, (f32, f32)>> = RefCell::new(HashMap::new());
    static GLIDES: RefCell<HashMap<u32, Glide>> = RefCell::new(HashMap::new());
}

pub fn smooth_wheel() -> bool {
    SMOOTH_WHEEL.get()
}

pub fn set_smooth_wheel(enabled: bool) {
    SMOOTH_WHEEL.set(enabled);
}

pub(crate) fn animate_wheel() -> bool {
    if !smooth_wheel() || tree::env().reduce_motion {
        return false;
    }
    #[cfg(windows)]
    {
        use ::windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
        };
        let mut enabled = ::windows::core::BOOL(1);
        // SAFETY: SPI_GETCLIENTAREAANIMATION writes a single BOOL.
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut enabled).cast()),
                Default::default(),
            );
        }
        return enabled.as_bool();
    }
    #[cfg(not(windows))]
    true
}

#[derive(Clone)]
pub(crate) enum ScrollBox {
    Port(ScrollHandle),
    Input(Entity<sk_elements::TextInputState>),
    Editor(Entity<sk_elements::editor::EditorState>),
}

impl ScrollBox {
    fn of(id: u32) -> Option<Self> {
        // A control with overflow:auto also has a handle on its wrapper.
        render::input_state(id)
            .map(Self::Input)
            .or_else(|| crate::editor::state(id).map(Self::Editor))
            .or_else(|| render::scroll_handle_of(id).map(Self::Port))
    }

    fn range(&self, cx: &App) -> (Point<Pixels>, Point<Pixels>) {
        match self {
            Self::Port(h) => (h.offset(), h.max_offset()),
            Self::Input(s) => {
                let s = s.read(cx);
                (
                    point(px(0.), -s.scroll_top()),
                    point(px(0.), s.max_scroll_top()),
                )
            }
            Self::Editor(s) => {
                let shared = s.read(cx).shared();
                let mut g = shared.geometry.borrow_mut();
                (
                    point(-g.scroll_left(), -g.scroll_top()),
                    point(g.max_scroll_left(), g.max_scroll_top()),
                )
            }
        }
    }

    fn move_to(&self, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        match self {
            Self::Port(h) => h.set_offset(at),
            Self::Input(s) => s.update(cx, |s, cx| s.scroll_by(-at.y - s.scroll_top(), window, cx)),
            Self::Editor(s) => s.update(cx, |s, cx| {
                s.shared().geometry.borrow_mut().wheel_to(-at.y, -at.x);
                cx.notify();
            }),
        }
    }

    pub(crate) fn control_wheel(self, id: u32) -> sk_elements::text_input::OnWheel {
        std::rc::Rc::new(move |event, window, cx| {
            let mut delta = event.delta.vn_scroll_pixels();
            if matches!(self, Self::Editor(_)) && delta.x == px(0.) && event.modifiers.shift {
                delta = point(delta.y, px(0.));
            }
            if !render::dispatch_wheel(id, event, window, cx)
                || self.wheel(id, delta, !event.delta.precise(), window, cx)
            {
                cx.stop_propagation();
            }
        })
    }

    pub(crate) fn wheel(
        &self,
        id: u32,
        delta: Point<Pixels>,
        discrete: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let (at, max) = self.range(cx);
        let now = Instant::now();
        let Some((to, start)) = GLIDES.with_borrow_mut(|g| {
            let mut glide = g.get_mut(&id);
            if let Some(glide) = &mut glide {
                glide.rebase_editor(at, cx);
            }
            wheel_target(glide.as_deref(), at, max, delta, discrete, now)
        }) else {
            if !discrete {
                stop_glide(id);
            }
            return false;
        };
        if let Self::Port(handle) = self {
            crate::snap::note_gesture(id, handle, sk_elements::Gesture::Wheel { discrete });
        }
        if discrete && animate_wheel() && to != at {
            let mut glide = Glide::wheel(at, to, start);
            glide.scroller = Some(self.clone());
            GLIDES.with_borrow_mut(|g| {
                g.insert(id, glide);
            });
        } else {
            stop_glide(id);
            if to != at {
                self.move_to(to, window, cx);
                note_moved(id);
            }
        }
        if to != at {
            window.want_frame();
        }
        sk_runtime::frames::wake();
        true
    }
}

fn wheel_target(
    glide: Option<&Glide>,
    at: Point<Pixels>,
    max: Point<Pixels>,
    delta: Point<Pixels>,
    discrete: bool,
    now: Instant,
) -> Option<(Point<Pixels>, Instant)> {
    // Keep the time since the last painted sample. A burst between frames must not restart the clock.
    let (base, start) = match glide {
        Some(Glide {
            curve: Curve::Wheel { sampled },
            last,
            to,
            ..
        }) if discrete && *last == at => (clamp_offset(*to, max), *sampled),
        _ => (at, now),
    };
    let to = clamp_offset(base + delta, max);
    (to != base).then_some((to, start))
}

fn clamp_offset(at: Point<Pixels>, max: Point<Pixels>) -> Point<Pixels> {
    point(at.x.clamp(-max.x, px(0.)), at.y.clamp(-max.y, px(0.)))
}

pub(crate) fn note_built(id: u32, handle: &ScrollHandle) {
    let o = handle.offset();
    AT_BUILD.with(|m| {
        m.borrow_mut()
            .insert(id, (-f32::from(o.x), -f32::from(o.y)))
    });
}

/// How far `id` was scrolled in the frame its rectangles come from.
pub(crate) fn drawn_at(id: u32, horizontal: bool) -> f32 {
    AT_BUILD
        .with(|m| m.borrow().get(&id).copied())
        .map_or(0.0, |at| if horizontal { at.0 } else { at.1 })
}

pub(crate) fn unpainted_shift(id: u32) -> (f32, f32) {
    shift_with(id, &[])
}

fn shift_with(id: u32, planned: &[(u32, Point<Pixels>)]) -> (f32, f32) {
    if AT_BUILD.with(|m| m.borrow().is_empty()) {
        return (0.0, 0.0);
    }
    let moved = |node| scrolled_since_build(node, planned);
    let (dx, dy) = moved(id);
    let (sx, sy) = crate::sticky::unpainted(id, moved);
    let (ax, ay) = crate::anchor::unpainted(id, moved);
    (dx + sx + ax, dy + sy + ay)
}

fn scrolled_since_build(id: u32, planned: &[(u32, Point<Pixels>)]) -> (f32, f32) {
    let (mut dx, mut dy) = (0.0f32, 0.0f32);
    let mut cur = tree::read_tree(|t| scroll_parent(t, id));
    for _ in 0..4096 {
        if cur == 0 {
            break;
        }
        if let Some(handle) = render::scroll_handle_of(cur) {
            let at_build = AT_BUILD
                .with(|m| m.borrow().get(&cur).copied())
                .unwrap_or((0.0, 0.0));
            let now = planned
                .iter()
                .find(|(node, _)| *node == cur)
                .map_or_else(|| handle.offset(), |(_, offset)| *offset);
            dx -= (-f32::from(now.x)) - at_build.0;
            dy -= (-f32::from(now.y)) - at_build.1;
        }
        cur = tree::read_tree(|t| scroll_parent(t, cur));
    }
    (dx, dy)
}

pub(crate) fn gc(live: &dyn Fn(u32) -> bool) {
    PENDING.with(|p| p.borrow_mut().retain(|&id| live(id)));
    AT_BUILD.with(|m| m.borrow_mut().retain(|&id, _| live(id)));
    GLIDES.with(|g| g.borrow_mut().retain(|&id, _| live(id)));
    crate::snap::gc(live);
}

pub(crate) fn gutter(
    extras: &sk_css::Extras,
    style: &gpui::StyleRefinement,
    root: bool,
) -> [Pixels; 2] {
    use sk_css::{ScrollbarGutter as G, ScrollbarWidth as W};
    let Some(kind @ (G::Stable | G::Both)) = extras.scrollbar_gutter else {
        return [px(0.); 2];
    };
    if !(root && style.overflow.y.is_none())
        && matches!(extras.overflow_names(style)[1], "visible" | "clip")
    {
        return [px(0.); 2];
    }
    let width = match extras.scrollbar_width {
        Some(W::None) => px(0.),
        Some(W::Thin) => sk_elements::scrollbar::TRACK_THIN,
        _ => sk_elements::scrollbar::TRACK_AUTO,
    };
    [if kind == G::Both { width } else { px(0.) }, width]
}

pub(crate) fn reserve_gutter(
    style: &mut gpui::StyleRefinement,
    extras: &sk_css::Extras,
    root: bool,
    rem: Pixels,
) {
    use gpui::DefiniteLength as L;
    let [left, right] = gutter(extras, style, root);
    for (padding, width) in [
        (&mut style.padding.left, left),
        (&mut style.padding.right, right),
    ] {
        if width == px(0.) {
            continue;
        }
        *padding = Some(match *padding {
            None => width.into(),
            Some(L::Absolute(v)) => (v.to_pixels(rem) + width).into(),
            Some(L::Fraction(fraction)) => L::Calc {
                fraction,
                pixels: width,
            },
            Some(L::Calc { fraction, pixels }) => L::Calc {
                fraction,
                pixels: pixels + width,
            },
        });
    }
}

/// Insets from the border box to the scrollport, including stable gutters.
pub(crate) fn scrollport_insets(id: u32) -> [f32; 4] {
    let rem = px(sk_css::rem_basis());
    tree::read_tree(|t| {
        let cs = t.node(id)?.computed.as_ref()?;
        let b = &cs.base.border_widths;
        let mut insets = [b.top, b.right, b.bottom, b.left]
            .map(|w| w.map_or(0.0, |w| f32::from(w.to_pixels(rem))));
        let [left, right] = gutter(&cs.extras, &cs.base, id == t.root);
        insets[1] += f32::from(right);
        insets[3] += f32::from(left);
        Some(insets)
    })
    .unwrap_or([0.0; 4])
}

/// `id`'s scrollport: its padding box, the rectangle scroll positions are measured from.
pub(crate) fn scrollport(id: u32) -> Option<crate::windows::Rect> {
    let (x, y, w, h) = render::bounds_of(id)?;
    let [t, r, b, l] = scrollport_insets(id);
    Some((x + l, y + t, (w - l - r).max(0.0), (h - t - b).max(0.0)))
}

pub(crate) fn info(id: u32) -> Option<Info> {
    let stale = crate::dom::layout_if_stale(id);
    let handle = render::scroll_handle_of(id)?;
    Some(info_of(id, &handle, stale))
}

fn info_of(id: u32, handle: &ScrollHandle, stale: bool) -> Info {
    // gpui's offsets are <= 0 (the content is shifted up/left); CSS counts down/right as positive.
    let zoom = crate::zoom::factor(id);
    let offset = handle.offset();
    let max = handle.max_offset();
    let size = handle.bounds().size;
    let [bt, br, bb, bl] = scrollport_insets(id);
    Info {
        left: -f32::from(offset.x) / zoom,
        top: -f32::from(offset.y) / zoom,
        scroll_width: (f32::from(size.width) / zoom - bl - br).max(0.0) + f32::from(max.x) / zoom,
        scroll_height: (f32::from(size.height) / zoom - bt - bb).max(0.0) + f32::from(max.y) / zoom,
        stale,
    }
}

pub(crate) fn set(
    id: u32,
    left: Option<f32>,
    top: Option<f32>,
    behavior: Behavior,
) -> Option<Info> {
    let (handle, stale) = layout_then_handle(id)?;
    let smooth = behavior.smooth_for(id);
    // An axis a smooth call leaves alone keeps going where a glide was taking it.
    let current = smooth
        .then(|| glide_target(id))
        .flatten()
        .unwrap_or_else(|| handle.offset());
    let zoom = crate::zoom::factor(id);
    let want = Point {
        x: left.map_or(current.x, |v| px(-v * zoom)),
        y: top.map_or(current.y, |v| px(-v * zoom)),
    };
    let want = snapped(id, &handle, want, current, false, None);
    Some(apply(id, &handle, want, stale, smooth).0)
}

pub(crate) fn by(id: u32, dx: f32, dy: f32, behavior: Behavior) -> Option<Info> {
    let zoom = crate::zoom::factor(id);
    by_inner(id, dx * zoom, dy * zoom, behavior, true)
}

/// [`by`] without scroll snapping: a selection drag's autoscroll.
pub(crate) fn by_free(id: u32, dx: f32, dy: f32, behavior: Behavior) -> Option<Info> {
    by_inner(id, dx, dy, behavior, false)
}

fn by_inner(id: u32, dx: f32, dy: f32, behavior: Behavior, snap: bool) -> Option<Info> {
    let (handle, stale) = layout_then_handle(id)?;
    let smooth = behavior.smooth_for(id);
    // A smooth scrollBy during a glide adds to where it is going, as in browsers.
    let current = smooth
        .then(|| glide_target(id))
        .flatten()
        .unwrap_or_else(|| handle.offset());
    let want = Point {
        x: current.x - px(dx),
        y: current.y - px(dy),
    };
    let want = if snap {
        snapped(id, &handle, want, current, true, None)
    } else {
        want
    };
    Some(apply(id, &handle, want, stale, smooth).0)
}

/// `want` moved onto a snap position of `id`, if it snaps (`crate::snap`). Programmatic: no
/// `scroll-snap-stop`.
fn snapped(
    id: u32,
    handle: &ScrollHandle,
    want: Point<Pixels>,
    from: Point<Pixels>,
    toward: bool,
    prefer: Option<u32>,
) -> Point<Pixels> {
    let css = |p: Point<Pixels>| (-f32::from(p.x), -f32::from(p.y));
    let aim = crate::snap::Aim {
        to: css(want),
        from: css(from),
        toward,
        user: false,
        prefer,
    };
    let (x, y) = crate::snap::settle(id, handle, aim, None);
    Point {
        x: px(-x),
        y: px(-y),
    }
}

pub(crate) fn glide_target(id: u32) -> Option<Point<Pixels>> {
    GLIDES.with(|g| g.borrow().get(&id).map(|glide| glide.to))
}

/// The axes the user can scroll `id` on: a `hidden` one is for scripts alone.
pub(crate) fn user_axes(t: &tree::Tree, id: u32) -> [bool; 2] {
    match t.node(id).and_then(|n| n.computed.as_ref()) {
        Some(cs) => cs
            .extras
            .overflow_names(&cs.base)
            .map(|name| name != "hidden"),
        None => [true; 2],
    }
}

/// Whether `id` is a scroll box with more content than room.
pub(crate) fn scrollable(id: u32, cx: &App) -> bool {
    ScrollBox::of(id).is_some_and(|b| {
        let (_, max) = b.range(cx);
        let [x, y] = tree::read_tree(|t| user_axes(t, id));
        x && max.x > px(0.) || y && max.y > px(0.)
    })
}

pub(crate) fn wheel_gliding(id: u32) -> bool {
    GLIDES.with_borrow(|g| {
        g.get(&id)
            .is_some_and(|glide| matches!(glide.curve, Curve::Wheel { .. }))
    })
}

/// A snap's glide to CSS position `to`, on the programmatic curve.
pub(crate) fn glide_to(id: u32, handle: &ScrollHandle, to: (f32, f32)) {
    let want = Point {
        x: px(-to.0),
        y: px(-to.1),
    };
    apply(id, handle, want, false, true);
}

/// [`glide_to`] for a touch's snap settle, which the next touch stops.
pub(crate) fn settle_to(id: u32, handle: &ScrollHandle, to: (f32, f32)) {
    glide_to(id, handle, to);
    GLIDES.with(|g| {
        if let Some(glide) = g.borrow_mut().get_mut(&id) {
            glide.touch = true;
        }
    });
}

/// A re-snap's move to CSS position `to`, at once.
pub(crate) fn jump_to(id: u32, handle: &ScrollHandle, to: (f32, f32)) {
    let want = Point {
        x: px(-to.0),
        y: px(-to.1),
    };
    apply(id, handle, want, false, false);
}

/// A finger panning `id` by `delta` px along `axis`, in gpui's sign (the finger's direction),
/// clamped to the scroll range. Ends any glide of the box.
pub(crate) fn pan(id: u32, handle: &ScrollHandle, axis: gpui::Axis, delta: f32) {
    GLIDES.with(|g| g.borrow_mut().remove(&id));
    let before = handle.offset();
    let max = handle.max_offset();
    let mut o = before;
    match axis {
        gpui::Axis::Vertical => o.y = (o.y + px(delta)).clamp(-max.y, px(0.)),
        gpui::Axis::Horizontal => o.x = (o.x + px(delta)).clamp(-max.x, px(0.)),
    }
    if o != before {
        handle.set_offset(o);
        note_moved(id);
    }
}

/// Coasts `id` along `fling`.
pub(crate) fn fling(id: u32, handle: &ScrollHandle, fling: gpui::Fling) {
    let from = handle.offset();
    let d = fling.distance;
    let to = Point {
        x: from.x + px(fling.direction.x * d),
        y: from.y + px(fling.direction.y * d),
    };
    GLIDES.with(|g| {
        g.borrow_mut().insert(
            id,
            Glide {
                from,
                to,
                start: Instant::now(),
                duration: fling.duration,
                last: from,
                curve: Curve::Fling(fling),
                touch: true,
                scroller: None,
            },
        )
    });
}

/// Stops `id`'s glide, whatever started it: a finger took the box.
pub(crate) fn stop_glide(id: u32) {
    GLIDES.with(|g| g.borrow_mut().remove(&id));
}

/// Stops the glides a touch started (flings, snap settles) in the boxes `mine` accepts, as a
/// finger touching down does; the boxes they moved.
pub(crate) fn stop_touch_glides(mine: impl Fn(u32) -> bool) -> Vec<u32> {
    GLIDES.with(|g| {
        let mut g = g.borrow_mut();
        let mut stopped = Vec::new();
        g.retain(|&id, glide| {
            let stop = glide.touch && mine(id);
            if stop {
                stopped.push(id);
            }
            !stop
        });
        stopped
    })
}

/// Moves (or starts gliding) to `want`, clamped; answers the position now and the one it goes to.
fn apply(
    id: u32,
    handle: &ScrollHandle,
    want: Point<Pixels>,
    stale: bool,
    smooth: bool,
) -> (Info, Point<Pixels>) {
    let before = handle.offset();
    let max = handle.max_offset();
    // The clamp gpui's wheel handler applies: a programmatic scroll cannot leave the box where a
    // wheel could not.
    let clamped = clamp_offset(want, max);
    GLIDES.with(|g| {
        let mut g = g.borrow_mut();
        if smooth && clamped != before {
            g.insert(id, Glide::new(before, clamped));
        } else {
            g.remove(&id);
        }
    });
    if !smooth && clamped != before {
        handle.set_offset(clamped);
        note_moved(id);
    }
    (info_of(id, handle, stale), clamped)
}

/// Advances every glide one frame; true while any is still moving.
pub(crate) fn tick(window: &mut Window, cx: &mut App) -> bool {
    if GLIDES.with(|g| g.borrow().is_empty()) {
        return false;
    }
    let now = Instant::now();
    let mut moved = Vec::new();
    GLIDES.with(|g| {
        g.borrow_mut().retain(|&id, glide| {
            let scroller = match glide.curve {
                Curve::Wheel { .. } => glide.scroller.clone(),
                _ => render::scroll_handle_of(id).map(ScrollBox::Port),
            };
            let Some(scroller) = scroller else {
                return false;
            };
            let (current, max) = scroller.range(cx);
            glide.rebase_editor(current, cx);
            if current != glide.last {
                return false;
            }
            let (wanted, done) = glide.at(now);
            let mut at = clamp_offset(wanted, max);
            if let Curve::Wheel { sampled } = &mut glide.curve {
                *sampled = now;
                // Retained paint can only shift by whole device pixels. Keep exact endpoints.
                if !done {
                    let scale = window.scale_factor();
                    let align = |v: Pixels, last: Pixels, to: Pixels| {
                        let rounded = px((f32::from(v) * scale).round() / scale);
                        rounded.clamp(last.min(to), last.max(to))
                    };
                    at = clamp_offset(
                        point(
                            align(at.x, glide.last.x, glide.to.x),
                            align(at.y, glide.last.y, glide.to.y),
                        ),
                        max,
                    );
                }
            }
            if at != glide.last {
                scroller.move_to(at, window, cx);
                glide.last = at;
                moved.push(id);
            }
            // A fling ends at the edge it runs into.
            !done
                && match glide.curve {
                    Curve::Fling(_) => at == wanted,
                    Curve::Wheel { .. } => at != clamp_offset(glide.to, max),
                    Curve::Programmatic => true,
                }
        })
    });
    for id in &moved {
        note_moved(*id);
    }
    !moved.is_empty() || gliding()
}

/// Whether some box moves on its own with the next frame too.
pub(crate) fn gliding() -> bool {
    GLIDES.with_borrow(|g| !g.is_empty())
}

fn note_moved(id: u32) {
    PENDING.with(|p| p.borrow_mut().insert(id));
    crate::layout_move::scrolled();
    tree::with_tree(|t| t.touch_subtree(id, false));
}

fn layout_then_handle(id: u32) -> Option<(ScrollHandle, bool)> {
    let stale = crate::dom::layout_if_stale(id);
    render::scroll_handle_of(id).map(|h| (h, stale))
}

pub(crate) fn into_view(
    id: u32,
    block: Align,
    inline: Align,
    behavior: Behavior,
) -> Result<bool, String> {
    into_view_within(id, block, inline, behavior, None).map(|(stale, _)| stale)
}

pub(crate) fn reveal(id: u32) -> Result<bool, String> {
    into_view_within(id, Align::Nearest, Align::Nearest, Behavior::Instant, None)
        .map(|(_, moved)| moved)
}

/// [`into_view`] into the part of each scroller above window `y` = `limit`: what a virtual
/// keyboard covering the rest leaves visible.
pub(crate) fn into_view_above(
    id: u32,
    block: Align,
    inline: Align,
    behavior: Behavior,
    limit: f32,
) -> Result<bool, String> {
    into_view_within(id, block, inline, behavior, Some(limit)).map(|(stale, _)| stale)
}

fn into_view_within(
    id: u32,
    block: Align,
    inline: Align,
    behavior: Behavior,
    limit: Option<f32>,
) -> Result<(bool, bool), String> {
    // `stale`: the rectangles and clamps are from the last painted frame ([`Info::stale`]); the JS
    // side turns it into the one advisory.
    let stale = crate::dom::layout_if_stale(id);
    // The same correction `dom::bounds` applies, for the same reason: two `scrollIntoView()` calls
    // in one JS wave must not both aim at the position the first one moved away from.
    let mut shift = unpainted_shift(id);
    let Some((mut x, mut y, w, h)) =
        render::bounds_of(id).map(|(x, y, w, h)| (x + shift.0, y + shift.1, w, h))
    else {
        return Err(format!(
            "scrollIntoView(): node {id} has no rectangle — it is detached, \
             `display: none`, or parked in a <KeepAlive> cache, and a browser \
             would not scroll to it either"
        ));
    };
    let (chain, margin) = tree::read_tree(|t| {
        let mut out = Vec::new();
        let mut cur = scroll_parent(t, id);
        // A depth cap for the same reason `Tree::touch` has one: a corrupt parent link must not
        // hang the pump.
        for _ in 0..4096 {
            if cur == 0 {
                break;
            }
            let padding = t
                .node(cur)
                .and_then(|n| n.computed.as_ref())
                .map(|cs| cs.extras.snap.clone())
                .unwrap_or_default();
            out.push((cur, padding));
            cur = scroll_parent(t, cur);
        }
        let margin = t
            .node(id)
            .and_then(|n| n.computed.as_ref())
            .map_or([0.0; 4], |cs| cs.extras.snap.margin_px());
        (out, margin)
    });
    // `scroll-margin` grows the target: top, right, bottom, left.
    x -= margin[3];
    y -= margin[0];
    let (mut w, mut h) = (w + margin[3] + margin[1], h + margin[0] + margin[2]);
    let mut scrolled = false;
    let mut planned = Vec::new();
    for (ancestor, snap) in chain {
        let Some(handle) = render::scroll_handle_of(ancestor) else {
            continue;
        };
        // A culled scrollport moves with its parent, but its handle still has the last prepaint's origin.
        let Some((vx, vy, vw, mut vh)) = scrollport(ancestor) else {
            continue;
        };
        if vw <= 0. && vh <= 0. {
            continue;
        }
        let (sx, sy) = unpainted_shift(ancestor);
        let (vx, vy) = (vx + sx, vy + sy);
        if let Some(limit) = limit {
            vh = vh.min((limit - vy).max(0.0));
        }
        // `scroll-padding` shrinks the viewport it aligns to.
        let pad = snap.padding_px(vw, vh);
        let dx = align_delta(inline, x, w, vx + pad[3], (vw - pad[3] - pad[1]).max(0.0));
        let dy = align_delta(block, y, h, vy + pad[0], (vh - pad[0] - pad[2]).max(0.0));
        let before = handle.offset();
        let want = Point {
            x: before.x - px(dx),
            y: before.y - px(dy),
        };
        let want = snapped(ancestor, &handle, want, before, false, Some(id));
        let smooth = behavior.smooth_for(ancestor);
        let (_, after) = apply(ancestor, &handle, want, stale, smooth);
        if before != after {
            scrolled = true;
            if smooth {
                planned.push((ancestor, after));
            }
            // A sticky box can stay pinned through part or all of the scroll.
            let next = shift_with(id, &planned);
            x += next.0 - shift.0;
            y += next.1 - shift.1;
            shift = next;
        }
        // An outer scroller can reveal only the part inside the inner scrollport.
        if inline == Align::Nearest {
            w = ((x + w).min(vx + vw) - x.max(vx)).max(0.);
            x = x.max(vx);
        }
        if block == Align::Nearest {
            h = ((y + h).min(vy + vh) - y.max(vy)).max(0.);
            y = y.max(vy);
        }
    }
    Ok((stale, scrolled))
}

fn align_delta(
    align: Align,
    target_start: f32,
    target_len: f32,
    view_start: f32,
    view_len: f32,
) -> f32 {
    let target_end = target_start + target_len;
    let view_end = view_start + view_len;
    match align {
        Align::Start => target_start - view_start,
        Align::End => target_end - view_end,
        Align::Center => (target_start + target_len / 2.0) - (view_start + view_len / 2.0),
        Align::Nearest => {
            let start = target_start - view_start;
            let end = target_end - view_end;
            if start < 0. && end < 0. {
                start.max(end)
            } else if start > 0. && end > 0. {
                start.min(end)
            } else {
                0.
            }
        }
    }
}

/// Chromium's arrow-key step.
const LINE: f32 = 40.0;
/// A page is this much of the scrollport, so the last lines of one stay in view on the next.
const PAGE: f32 = 0.875;

#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyStep {
    Line { vertical: bool, dir: f32 },
    Page(f32),
    Edge(f32),
}

impl KeyStep {
    fn of(key: &str, shift: bool) -> Option<Self> {
        Some(match key {
            "up" => KeyStep::Line {
                vertical: true,
                dir: -1.0,
            },
            "down" => KeyStep::Line {
                vertical: true,
                dir: 1.0,
            },
            "left" => KeyStep::Line {
                vertical: false,
                dir: -1.0,
            },
            "right" => KeyStep::Line {
                vertical: false,
                dir: 1.0,
            },
            "pageup" => KeyStep::Page(-1.0),
            "pagedown" => KeyStep::Page(1.0),
            "space" => KeyStep::Page(if shift { -1.0 } else { 1.0 }),
            "home" => KeyStep::Edge(-1.0),
            "end" => KeyStep::Edge(1.0),
            _ => return None,
        })
    }
}

/// Arrow keys, Page Up/Down, Space, Home and End scroll the focused element's nearest scroll
/// container that can move that way. Bound on the root after every other key listener, so it runs
/// after the app's handlers and not when one cancelled the key.
pub(crate) fn bind_root<E: gpui::InteractiveElement>(e: E, root: u32) -> E {
    e.on_key_down(move |ev: &gpui::KeyDownEvent, window, _| {
        if window.default_prevented() || crate::windows::here(window, |w| w.key_prevented) {
            return;
        }
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        let Some(step) = KeyStep::of(k.key.as_str(), m.shift) else {
            return;
        };
        let focused = crate::windows::focused_node(crate::windows::key(window));
        let chain = tree::read_tree(|t| {
            let start = if t.node(focused).is_some() {
                focused
            } else {
                root
            };
            let tag = t.node(start).map_or("", |n| t.name(n.tag));
            let own_keys = matches!(tag, "input" | "textarea" | "select")
                || k.key == "space" && matches!(tag, "button" | "summary" | "a");
            if own_keys {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut cur = start;
            for _ in 0..4096 {
                let Some(n) = t.node(cur) else { break };
                out.push(cur);
                if n.parent == 0 {
                    break;
                }
                cur = n.parent;
            }
            out
        });
        for id in chain {
            if key_scroll(id, step) {
                return;
            }
        }
    })
}

/// Scrolls `id` one key step, snapped and gliding; false when it is not a scroll container or
/// cannot move that way.
fn key_scroll(id: u32, step: KeyStep) -> bool {
    let Some(handle) = render::scroll_handle_of(id) else {
        return false;
    };
    let max = handle.max_offset();
    let max = (f32::from(max.x), f32::from(max.y));
    let at = glide_target(id).unwrap_or_else(|| handle.offset());
    let at = (-f32::from(at.x), -f32::from(at.y));
    let view = handle.bounds().size;
    let mut to = at;
    let toward = match step {
        KeyStep::Line { vertical, dir } => {
            if vertical {
                to.1 += dir * LINE;
            } else {
                to.0 += dir * LINE;
            }
            true
        }
        KeyStep::Page(dir) => {
            to.1 += dir * (f32::from(view.height) * PAGE).max(LINE);
            true
        }
        KeyStep::Edge(dir) => {
            to.1 = if dir < 0.0 { 0.0 } else { max.1 };
            false
        }
    };
    let [x, y] = tree::read_tree(|t| user_axes(t, id));
    to = (if x { to.0 } else { at.0 }, if y { to.1 } else { at.1 });
    let clamped = (to.0.clamp(0.0, max.0), to.1.clamp(0.0, max.1));
    if (clamped.0 - at.0).abs() < 0.5 && (clamped.1 - at.1).abs() < 0.5 {
        return false;
    }
    // Home and End go to the edge on purpose, past any `scroll-snap-stop: always`.
    let aim = crate::snap::Aim {
        to,
        from: at,
        toward,
        user: toward,
        prefer: None,
    };
    let (x, y) = crate::snap::settle(id, &handle, aim, Some(gpui::HapticTarget::Current));
    let smooth = !tree::env().reduce_motion;
    apply(
        id,
        &handle,
        Point {
            x: px(-x),
            y: px(-y),
        },
        false,
        smooth,
    );
    true
}

pub(crate) fn dispatch_pending(window: &mut gpui::Window, cx: &mut gpui::App) -> bool {
    let pending: Vec<u32> = PENDING.with(|p| p.borrow_mut().drain().collect());
    crate::replay::pending_scroll(&pending);
    if pending.is_empty() {
        return false;
    }
    for id in pending {
        let Some(scroller) = ScrollBox::of(id) else {
            continue;
        };
        render::report_offset(id, scroller.range(cx).0, window, cx);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_bursts_accumulate_until_the_edge_then_chain() {
        let y = |v| point(px(0.), px(v));
        let start = Instant::now();
        let mut glide = Glide::wheel(y(0.), y(-100.), start);
        let middle = start + glide.duration / 2;
        let (at, _) = glide.at(middle);
        assert!(at.y < px(-50.) && at.y > glide.to.y);
        glide.last = at;
        glide.curve = Curve::Wheel { sampled: middle };
        let now = middle + Duration::from_millis(5);
        let step = |glide: &Glide, at, delta, discrete| {
            wheel_target(Some(glide), at, y(180.), y(delta), discrete, now)
        };
        let (to, sampled) = step(&glide, at, -100., true).unwrap();
        assert_eq!(to, y(-180.));
        let next = Glide::wheel(at, to, sampled);
        assert!(next.at(now).0.y < at.y);
        assert_eq!(step(&next, at, -100., true), None);
        assert_eq!(step(&next, at, 100., true).unwrap().0, y(-80.));
        assert_eq!(step(&next, at, 10., false).unwrap().0, at + y(10.));
        assert_eq!(step(&next, y(-20.), -100., true).unwrap().0, y(-120.));
    }

    #[test]
    fn a_glide_moves_one_way_and_lands_exactly() {
        let from = Point {
            x: px(0.),
            y: px(-10.),
        };
        let to = Point {
            x: px(0.),
            y: px(-410.),
        };
        let glide = Glide::new(from, to);
        assert_eq!(glide.at(glide.start), (from, false));
        let mut last = from.y;
        let steps = 20;
        for step in 1..steps {
            let (at, done) = glide.at(glide.start + glide.duration * step / steps);
            assert!(!done && at.y < last, "step {step}: {at:?}");
            last = at.y;
        }
        assert_eq!(glide.at(glide.start + glide.duration), (to, true));
        assert!(glide_duration(10.) < glide_duration(400.));
    }

    #[test]
    fn a_fling_decelerates_onto_its_landing_and_only_touch_glides_stop_for_a_touch() {
        let tuning = gpui::GestureTuning::default();
        let fling = tuning
            .fling_over(gpui::point(0.0, -1.0), 300.0)
            .expect("a distance");
        let handle = ScrollHandle::new();
        super::fling(7, &handle, fling);
        let (start, duration, to) = GLIDES.with(|g| {
            let g = g.borrow();
            let glide = g.get(&7).expect("flinging");
            (glide.start, glide.duration, glide.to)
        });
        assert_eq!(to.y, px(-300.0));
        let at = |t: Duration| {
            GLIDES
                .with(|g| g.borrow().get(&7).map(|glide| glide.at(start + t)))
                .expect("flinging")
        };
        let (mut last, mut step) = (px(0.), f32::INFINITY);
        for i in 1..20u32 {
            let (p, done) = at(duration * i / 20);
            let moved = f32::from(last - p.y);
            assert!(
                !done && moved > 0.0 && moved <= step + 1e-3,
                "{i}: slows down"
            );
            (last, step) = (p.y, moved);
        }
        assert_eq!(at(duration), (to, true));
        let programmatic = Point {
            x: px(0.),
            y: px(-50.),
        };
        GLIDES.with(|g| {
            g.borrow_mut()
                .insert(8, Glide::new(Point::default(), programmatic))
        });
        assert_eq!(stop_touch_glides(|id| id != 9), [7]);
        assert!(glide_target(7).is_none());
        assert_eq!(glide_target(8), Some(programmatic), "scrollTo glides on");
        stop_glide(8);
    }

    #[test]
    fn the_three_fixed_alignments_are_arithmetic() {
        let (t0, tl, v0, vl) = (500.0, 40.0, 100.0, 200.0);
        assert_eq!(align_delta(Align::Start, t0, tl, v0, vl), 400.0);
        assert_eq!(align_delta(Align::End, t0, tl, v0, vl), 240.0);
        assert_eq!(align_delta(Align::Center, t0, tl, v0, vl), 320.0);
    }

    #[test]
    fn nearest_moves_only_the_edge_that_is_out() {
        let (v0, vl) = (100.0, 200.0);
        assert_eq!(align_delta(Align::Nearest, 150.0, 40.0, v0, vl), 0.0);
        assert_eq!(align_delta(Align::Nearest, 40.0, 30.0, v0, vl), -60.0);
        assert_eq!(align_delta(Align::Nearest, 400.0, 30.0, v0, vl), 130.0);
        assert_eq!(align_delta(Align::Nearest, 0.0, 1000.0, v0, vl), 0.0);
        assert_eq!(align_delta(Align::Nearest, 150., 400., v0, vl), 50.);
        assert_eq!(align_delta(Align::Nearest, -150., 400., v0, vl), -50.);
    }

    /// An element exactly flush with an edge is inside: otherwise `scrollIntoView` on an aligned row jitters.
    #[test]
    fn nearest_treats_a_flush_edge_as_visible() {
        assert_eq!(align_delta(Align::Nearest, 100.0, 200.0, 100.0, 200.0), 0.0);
        assert_eq!(align_delta(Align::Nearest, 100.0, 50.0, 100.0, 200.0), 0.0);
        assert_eq!(align_delta(Align::Nearest, 250.0, 50.0, 100.0, 200.0), 0.0);
    }
}
