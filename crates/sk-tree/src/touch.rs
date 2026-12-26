//! Touch contacts as `pointerType: "touch"` pointers and as TouchEvents. The primary contact
//! drives gpui's mouse, carrying its own packet; every other contact is hit-tested, captured and
//! delivered here. A tap of the primary contact ends with the compatibility mouse events, after
//! its `touchend`. The host's own gestures (panning a scroll container, pinch, long press) are
//! recognized here once a frame, after the `touchmove`s, from [`crate::touch_gesture`]'s rules.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui::{
    App, Axis, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent,
    PenSample, PinchEvent, Pixels, PlatformInput, Point, TouchEvent, TouchId, TouchPhase, Window,
};
use sk_css::TouchAction;

use crate::render::{js_wave_app, mouse_payload};
use crate::touch_gesture::{self as gesture, Scroller, SLOP as TAP_SLOP};
use crate::{effect_press, pointer, tree, windows, EventPayload};

/// `pointerId`s for touch contacts: after the mouse's (1) and the pen's (2), one per contact,
/// never two alive at once.
const FIRST_ID: u32 = 3;
const LAST_ID: u32 = 1 << 20;

thread_local! {
    static NEXT_ID: Cell<u32> = const { Cell::new(FIRST_ID) };
    /// When the touch events about to be dispatched happened, from input with its own clock.
    static STAMP: Cell<Option<Instant>> = const { Cell::new(None) };
    /// When the touch event being handled happened.
    static EVENT_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The next touch events happened at `at`, not when they arrive (`None`: when they arrive). Their
/// times are what a fling's speed is measured from.
pub fn stamp_touch(at: Option<Instant>) {
    STAMP.with(|s| s.set(at));
}

/// The time [`stamp_touch`] gave the touch event being handled.
pub(crate) fn stamped() -> Option<Instant> {
    STAMP.with(Cell::get)
}

/// When the touch event being handled happened.
fn event_now() -> Instant {
    EVENT_AT.with(Cell::get).unwrap_or_else(Instant::now)
}

fn next_pointer_id(taken: impl Fn(u32) -> bool) -> u32 {
    NEXT_ID.with(|next| loop {
        let id = next.get();
        next.set(if id >= LAST_ID { FIRST_ID } else { id + 1 });
        if !taken(id) {
            return id;
        }
    })
}

#[derive(Clone)]
pub(crate) struct Contact {
    id: TouchId,
    pointer_id: u32,
    primary: bool,
    sample: PenSample,
    delivered: Point<Pixels>,
    pending: bool,
    /// Where it is over, target first: the boundary events' last state.
    over: Vec<u32>,
    capture: Option<u32>,
    taps: usize,
    /// The element it went down on, every TouchEvent's target for its whole life.
    target: u32,
    /// The target was freed; its id may name another node now.
    target_gone: bool,
    force: Option<f32>,
    orientation: Option<f32>,
    start: Point<Pixels>,
    /// Still a tap: it stayed within [`TAP_SLOP`] and no other finger joined it.
    tap: bool,
    /// Moved since its last `touchmove`.
    unreported_move: bool,
    /// The page cancelled its `touchstart` or a cancelable `touchmove`.
    prevented: bool,
    /// Its `touchstart` or a `touchmove` was cancelled: no compatibility mouse events or click.
    no_compat: bool,
    /// Its `touchstart` and `touchmove`s may be cancelled; not once a host gesture has it.
    moves_cancelable: bool,
    /// A host gesture took it over: its pointer got `pointercancel`, its TouchEvents go on.
    pointer_cancelled: bool,
}

/// The host's gesture over the current touch sequence.
#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    /// Undecided: a tap, a long press (due then), a pan or a pinch.
    Pending {
        long_press: Option<Instant>,
    },
    Pan {
        axis: Axis,
        scroller: Option<u32>,
        /// The anchor's position the pan last scrolled to.
        last: Point<Pixels>,
        /// The latched container's CSS position when the pan began.
        from: (f32, f32),
    },
    Pinch {
        span: f32,
    },
    /// The page or `touch-action` refused the pan: only a pinch may still begin.
    NoPan,
    /// Nothing more for this sequence.
    Done,
}

/// The primary contact's release, for the up wave its `MouseUp` opens.
pub(crate) struct Lift {
    packet: Vec<f64>,
    contact: Contact,
}

/// How the primary contact's release reaches the up wave its `MouseUp` opens.
pub(crate) enum Release {
    /// Lifted: the wave leaves the window and fires `touchend` after `mouseup`, before `click`.
    Up(Lift),
    Cancel,
}

type Tap = (Instant, Point<Pixels>, usize);

#[derive(Default)]
pub(crate) struct TouchState {
    contacts: Vec<Contact>,
    /// The primary contact gpui's mouse events currently stand for, and its latest reading.
    mouse: Option<(u32, PenSample)>,
    synthesizing: bool,
    release: Option<Release>,
    /// The script released the primary contact's capture during its press.
    released: bool,
    last_tap: Option<Tap>,
    /// Where the last tap left the compatibility mouse, target first, and that tap's `pointerId`.
    compat_over: Vec<u32>,
    compat_id: u32,
    /// `:hover` stays on what the last tap hit, as in Chromium, until the next touch or the mouse.
    sticky: bool,
    gesture: Gesture,
    /// What `touch-action` lets the host do with this sequence: every contact's, intersected.
    allowed: TouchAction,
    /// The scroll containers under the sequence's first finger, innermost first.
    scrollers: Vec<Scroller>,
    /// The finger a pan follows, and where it was when it began to lead.
    anchor: Option<TouchId>,
    origin: Point<Pixels>,
    velocity: gpui::VelocityTracker,
    /// The first two fingers' distance when the second went down.
    span_from: Option<f32>,
    /// Containers whose glide the sequence's first finger stopped.
    caught: Vec<u32>,
    /// The first finger landed in an open `<select>` list drawn in the window: a pan scrolls it.
    list: Option<gpui::ScrollHandle>,
}

/// What a finger lifting leaves for [`contact_ends`] to do.
#[derive(Debug, Default, PartialEq)]
struct Leaving {
    /// A pinch it was half of ended, about there.
    pinch_end: Option<Point<Pixels>>,
    /// It was the pan's last finger: the box coasts.
    release_pan: bool,
    /// After a pinch, the finger left leads: the scroll containers under its target are the pan's.
    lead: Option<u32>,
}

impl TouchState {
    /// gpui's mouse event under way stands for the primary finger.
    pub(crate) fn synthesizing(&self) -> bool {
        self.synthesizing
    }

    pub(crate) fn mouse_id(&self) -> Option<u32> {
        self.mouse.map(|(id, _)| id)
    }

    pub(crate) fn mouse_sample(&self) -> Option<PenSample> {
        self.mouse.as_ref().map(|(_, sample)| sample.clone())
    }

    pub(crate) fn take_release(&mut self) -> Option<Release> {
        self.release.take()
    }

    /// The host's gesture, a frame on: after this frame's `touchmove`s, whose `preventDefault()`
    /// it reads.
    fn step(&mut self, now: Instant) -> Option<Step> {
        let TouchState {
            contacts,
            gesture,
            allowed,
            anchor,
            origin,
            span_from,
            list,
            ..
        } = self;
        let a = contacts.iter().find(|c| Some(c.id) == *anchor)?;
        let prevented = contacts.iter().any(page_prevented);
        let pinch = || {
            let from = (*span_from)?;
            let (now_span, _) = span(contacts.iter())?;
            gesture::pinch_starts(*allowed, prevented, from, now_span).then_some(Step::StartPinch)
        };
        match gesture {
            Gesture::Pending { long_press } => {
                if let Some(step) = pinch() {
                    return Some(step);
                }
                match gesture::decide_pan(*origin, a.sample.position, page_prevented(a), *allowed) {
                    gesture::Pan::Wait => {
                        if gesture::long_press_due(*long_press, now, a.tap, prevented) {
                            *long_press = None;
                            return Some(Step::LongPress(a.id));
                        }
                        None
                    }
                    gesture::Pan::Start(axis) => Some(Step::StartPan(
                        axis,
                        along(axis, a.sample.position - *origin),
                    )),
                    gesture::Pan::Refuse => {
                        *gesture = Gesture::NoPan;
                        None
                    }
                }
            }
            Gesture::NoPan => pinch(),
            Gesture::Pan {
                axis,
                scroller,
                last,
                ..
            } => {
                if let Some(step) = pinch() {
                    return Some(step);
                }
                let d = along(*axis, a.sample.position - *last);
                *last = a.sample.position;
                if d == 0.0 {
                    return None;
                }
                if list.is_some() {
                    return Some(Step::PanList(d));
                }
                scroller.map(|id| Step::Pan(id, *axis, d))
            }
            Gesture::Pinch { span: last } => {
                let (now_span, mid) = span(contacts.iter())?;
                if *last <= 0.0 || (now_span - *last).abs() < 0.5 {
                    return None;
                }
                let delta = now_span / *last - 1.0;
                *last = now_span;
                Some(Step::Pinch(delta, mid))
            }
            Gesture::Idle | Gesture::Done => None,
        }
    }

    /// Every finger still delivering pointer events, a host gesture's from now on: no tap, no
    /// cancelable `touchmove`. The caller sends their `pointercancel`.
    fn hand_over(&mut self) -> Vec<(TouchId, bool)> {
        self.contacts
            .iter_mut()
            .filter(|c| !c.pointer_cancelled)
            .map(|c| {
                c.pointer_cancelled = true;
                c.tap = false;
                c.moves_cancelable = false;
                c.pending = false;
                (c.id, c.primary)
            })
            .collect()
    }

    /// A finger that went down while the host pans or pinches joins that gesture.
    fn joins(&self) -> bool {
        matches!(self.gesture, Gesture::Pan { .. } | Gesture::Pinch { .. })
    }

    /// Contact `id` is lifting: a pinch it was half of ends and the finger left may pan; a pan or
    /// a pending gesture it led passes to another finger, or the pan coasts.
    fn leave(&mut self, id: TouchId, now: Instant) -> Leaving {
        let mut out = Leaving::default();
        let pair = self.contacts.iter().take(2).any(|c| c.id == id);
        if pair && matches!(self.gesture, Gesture::Pinch { .. }) {
            out.pinch_end = span(self.contacts.iter()).map(|s| s.1);
            self.gesture = Gesture::Pending { long_press: None };
        }
        if pair {
            self.span_from = span(self.contacts.iter().filter(|c| c.id != id)).map(|s| s.0);
        }
        if self.anchor != Some(id) && out.pinch_end.is_none() {
            return out;
        }
        match self.contacts.iter().find(|c| c.id != id) {
            Some(next) => {
                let at = next.sample.position;
                if out.pinch_end.is_some() {
                    out.lead = Some(if next.target_gone { 0 } else { next.target });
                }
                self.anchor = Some(next.id);
                self.origin = at;
                self.velocity.clear();
                self.velocity.push(now, at);
                match &mut self.gesture {
                    Gesture::Pan { last, .. } => *last = at,
                    Gesture::Pending { long_press } => *long_press = None,
                    _ => {}
                }
            }
            None => out.release_pan = matches!(self.gesture, Gesture::Pan { .. }),
        }
        out
    }

    /// A new contact: primary when no other is down. A second finger ends the first one's tap.
    fn begin(&mut self, ev: &TouchEvent, sample: PenSample) -> (u32, bool) {
        let primary = self.contacts.is_empty();
        for c in &mut self.contacts {
            c.tap = false;
        }
        let pointer_id = next_pointer_id(|p| self.contacts.iter().any(|c| c.pointer_id == p));
        self.contacts.push(Contact {
            id: ev.id,
            pointer_id,
            primary,
            sample,
            delivered: sample.position,
            pending: false,
            over: Vec::new(),
            capture: None,
            taps: 1,
            target: 0,
            target_gone: false,
            force: ev.force,
            orientation: ev.orientation,
            start: sample.position,
            tap: true,
            unreported_move: false,
            prevented: false,
            no_compat: false,
            moves_cancelable: true,
            pointer_cancelled: false,
        });
        (pointer_id, primary)
    }

    fn get(&mut self, id: TouchId) -> Option<&mut Contact> {
        self.contacts.iter_mut().find(|c| c.id == id)
    }

    fn finish(&mut self, id: TouchId) -> Option<Contact> {
        let at = self.contacts.iter().position(|c| c.id == id)?;
        Some(self.contacts.remove(at))
    }
}

fn sample_of(ev: &TouchEvent) -> PenSample {
    let (width, height) = ev
        .size
        .map_or((0.0, 0.0), |s| (f32::from(s.width), f32::from(s.height)));
    PenSample {
        position: ev.position,
        pressure: ev.force.unwrap_or(0.5),
        width,
        height,
        time: Some(event_now()),
        ..Default::default()
    }
}

/// The packet gpui's mouse events carry while they stand for the primary contact.
pub(crate) fn mouse_packet(window: &Window) -> Option<Vec<f64>> {
    let (pointer_id, sample) = windows::here(window, |w| w.touch.mouse)?;
    Some(crate::pen::touch_packet(pointer_id, true, &sample))
}

fn compat_packet(pointer_id: u32, sample: &PenSample) -> Vec<f64> {
    let mut packet = crate::pen::touch_packet(pointer_id, true, sample);
    packet[0] += crate::pen::COMPAT_ONLY;
    packet
}

/// A mouse or pen event of the platform's own: gpui's mouse is no longer the finger's. A primary
/// finger still down is cancelled first, under its own packet, so the runtime ends its contact;
/// the compatibility mouse a tap left behind leaves.
pub(crate) fn note_mouse_event(window: &mut Window, cx: &mut App) {
    let (interrupted, compat) = windows::here(window, |w| {
        if w.touch.synthesizing {
            return (None, None);
        }
        w.touch.mouse = None;
        let compat = (!w.touch.compat_over.is_empty())
            .then(|| (std::mem::take(&mut w.touch.compat_over), w.touch.compat_id));
        let c = w
            .touch
            .contacts
            .iter()
            .find(|c| c.primary && !c.pointer_cancelled);
        let interrupted = c.map(|c| (c.id, c.pointer_id, c.sample));
        if let Some((_, pointer_id, sample)) = interrupted {
            w.touch.mouse = Some((pointer_id, sample));
        }
        (interrupted, compat)
    });
    if windows::here(window, |w| std::mem::take(&mut w.touch.sticky)) {
        pointer::set_hover_quietly(Vec::new(), window, cx);
    }
    if let Some((old, pointer_id)) = compat {
        let position = window.mouse_position();
        let sample = PenSample {
            position,
            ..Default::default()
        };
        crate::pen::with_packet(compat_packet(pointer_id, &sample), || {
            pointer::boundary_events(&old, &[], position, -1.0, window, cx)
        });
    }
    let Some((id, pointer_id, sample)) = interrupted else {
        return;
    };
    catch_up(window, cx);
    contact_ends(id, true, window, cx);
    let packet = crate::pen::touch_packet(pointer_id, true, &sample);
    crate::render::cancel_touch(window, cx, sample.position);
    pointer::hover_now(window, cx, sample.position, false, &packet);
    let ended = windows::here(window, |w| {
        w.touch.mouse = None;
        w.touch.finish(id)
    });
    if let Some(ended) = ended {
        fire(tree::EV_TOUCHCANCEL, &[], Some(&ended), window, cx);
    }
    sequence_end(window);
}

/// The count a tap at `at` starts, after the tap `last`, as a click count: taps close enough in
/// time and place make a double tap.
fn next_tap_count(
    last: Option<Tap>,
    now: Instant,
    at: Point<Pixels>,
    interval: Duration,
    slop: (f32, f32),
) -> usize {
    match last {
        Some((t, p, n))
            if now.duration_since(t) < interval
                && f32::from(at.x - p.x).abs() <= slop.0
                && f32::from(at.y - p.y).abs() <= slop.1 =>
        {
            n + 1
        }
        _ => 1,
    }
}

/// The system's double-click time and distance, the distance in window pixels.
#[cfg(windows)]
fn double_tap(scale: f32) -> (Duration, (f32, f32)) {
    use ::windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    use ::windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK,
    };
    // SAFETY: plain queries.
    let (ms, cx, cy) = unsafe {
        (
            GetDoubleClickTime(),
            GetSystemMetrics(SM_CXDOUBLECLK),
            GetSystemMetrics(SM_CYDOUBLECLK),
        )
    };
    (
        Duration::from_millis(u64::from(ms)),
        (cx as f32 / scale, cy as f32 / scale),
    )
}

#[cfg(not(windows))]
fn double_tap(_scale: f32) -> (Duration, (f32, f32)) {
    (Duration::from_millis(500), (4.0, 4.0))
}

fn beyond_slop(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    let (dx, dy) = (f32::from(to.x - from.x), f32::from(to.y - from.y));
    dx * dx + dy * dy > TAP_SLOP * TAP_SLOP
}

pub(crate) fn handle(ev: &TouchEvent, window: &mut Window, cx: &mut App) -> bool {
    let at = STAMP.with(Cell::get).unwrap_or_else(Instant::now);
    EVENT_AT.with(|e| e.set(Some(at)));
    let handled = handle_at(ev, window, cx);
    EVENT_AT.with(|e| e.set(None));
    handled
}

fn handle_at(ev: &TouchEvent, window: &mut Window, cx: &mut App) -> bool {
    match ev.phase {
        TouchPhase::Started => {
            // The app draws the title bar on Linux: a first finger on a drag area moves the window,
            // as a mouse press there does, and never reaches the page.
            #[cfg(target_os = "linux")]
            if windows::here(window, |w| w.touch.contacts.is_empty())
                && window.window_control_area_at(ev.position) == Some(gpui::WindowControlArea::Drag)
            {
                window.start_window_move();
                return true;
            }
            if windows::here(window, |w| w.touch.get(ev.id).is_some()) {
                end(ev.id, true, window, cx);
            }
            catch_up(window, cx);
            let sample = sample_of(ev);
            let (pointer_id, primary) = windows::here(window, |w| w.touch.begin(ev, sample));
            if primary {
                primary_down(ev.id, pointer_id, sample, window, cx);
            } else {
                secondary_down(ev.id, window, cx);
            }
            contact_starts(ev.id, primary, window, cx);
            fire(tree::EV_TOUCHSTART, &[ev.id], None, window, cx);
            let cancelled =
                windows::here(window, |w| w.touch.get(ev.id).is_some_and(|c| c.prevented));
            if primary && cancelled {
                // The press the finger made is not a mouse press after all: no focus move, no
                // `:active`, no selection.
                crate::render::drop_press_focus(window);
                crate::live_state::cancel_active(window);
                crate::selection::drop_gesture();
            }
        }
        TouchPhase::Moved => {
            let sample = sample_of(ev);
            let now = event_now();
            let primary = windows::here(window, |w| {
                let anchor = w.touch.anchor == Some(ev.id);
                if anchor {
                    w.touch.velocity.push(now, sample.position);
                }
                let pointer_id = w.touch.get(ev.id).map(|c| {
                    c.sample = sample;
                    c.force = ev.force;
                    c.orientation = ev.orientation;
                    c.pending = !c.primary && !c.pointer_cancelled;
                    c.unreported_move = true;
                    if beyond_slop(c.start, sample.position) {
                        c.tap = false;
                    }
                    (c.pointer_id, c.primary && !c.pointer_cancelled)
                });
                match pointer_id {
                    Some((pointer_id, true)) => {
                        w.touch.mouse = Some((pointer_id, sample));
                        Some(true)
                    }
                    Some((pointer, false)) => {
                        w.effect_presses.moved(pointer, sample.position);
                        Some(false)
                    }
                    None => None,
                }
            });
            match primary {
                Some(true) => synthesize(window, cx, |modifiers| {
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: sample.position,
                        pressed_button: Some(MouseButton::Left),
                        modifiers,
                    })
                }),
                Some(false) => {
                    sk_runtime::frames::wake();
                    window.refresh();
                }
                None => {}
            }
        }
        TouchPhase::Ended | TouchPhase::Cancelled => {
            let known = windows::here(window, |w| {
                w.touch.get(ev.id).map(|c| {
                    if beyond_slop(c.start, ev.position) {
                        c.tap = false;
                    }
                    c.sample = PenSample {
                        position: ev.position,
                        ..c.sample
                    };
                })
            });
            if known.is_some() {
                end(ev.id, ev.phase == TouchPhase::Cancelled, window, cx);
            }
        }
    }
    true
}

/// Ends contact `id`: released, or cancelled because something else took it (the system, or a
/// gesture of the host's own).
pub(crate) fn end(id: TouchId, cancelled: bool, window: &mut Window, cx: &mut App) {
    let primary = windows::here(window, |w| w.touch.get(id).map(|c| c.primary));
    if primary.is_none() {
        return;
    }
    catch_up(window, cx);
    contact_ends(id, cancelled, window, cx);
    match primary {
        Some(true) => primary_end(id, cancelled, window, cx),
        Some(false) => secondary_end(id, cancelled, window, cx),
        None => {}
    }
    sequence_end(window);
}

/// Whether the page cancelled contact `id`'s `touchstart` or a cancelable `touchmove`: a touch
/// gesture of the host's (scrolling, zooming) must then leave it alone.
fn page_prevented(c: &Contact) -> bool {
    c.prevented
}

/// The effective `touch-action` at `target` and the scroll containers it is in, innermost first.
fn touch_chain(window: &Window, target: u32) -> (TouchAction, Vec<Scroller>) {
    use sk_css::OverscrollBehavior;
    tree::read_tree(|t| {
        let root = pointer::window_root(t, window);
        let mut actions = Vec::new();
        let mut scrollers = Vec::new();
        let mut cur = target;
        while let Some(n) = t.node(cur) {
            let cs = n.computed.as_ref();
            let own = cs.and_then(|cs| cs.extras.touch_action);
            // The root is the viewport: its `touch-action` holds for the whole page.
            let scroller = cur == root || crate::render::scroll_handle_of(cur).is_some();
            actions.push((own, scroller && cur != root));
            if scroller {
                let overflow = cs.map(|cs| cs.base.overflow.clone()).unwrap_or_default();
                let scrolls =
                    |o: Option<gpui::Overflow>| cur == root || o == Some(gpui::Overflow::Scroll);
                let chains = |b: Option<OverscrollBehavior>| b.is_none_or(|b| b.chains());
                let extras = cs.map(|cs| &cs.extras);
                scrollers.push(Scroller {
                    id: cur,
                    scrolls: (scrolls(overflow.x), scrolls(overflow.y)),
                    chains: (
                        chains(extras.and_then(|x| x.overscroll_x)),
                        chains(extras.and_then(|x| x.overscroll_y)),
                    ),
                });
            }
            if cur == root || n.parent == 0 {
                break;
            }
            cur = n.parent;
        }
        // `inherit` takes the parent's computed value, the walk's next entry.
        let mut parent = TouchAction::AUTO;
        let mut computed: Vec<(TouchAction, bool)> = actions
            .iter()
            .rev()
            .map(|&(own, scroller)| {
                parent = match own {
                    Some(sk_css::LayoutValue::Value(v)) => v,
                    Some(sk_css::LayoutValue::Inherit) => parent,
                    None => TouchAction::AUTO,
                };
                (parent, scroller)
            })
            .collect();
        computed.reverse();
        (gesture::effective(&computed), scrollers)
    })
}

/// A finger went down: the first of a sequence stops the flings in the window (and is no tap then)
/// and may become a long press or a pan, unless it took a scrollbar or an open picker; a second can
/// begin a pinch; one landing during a pan or a pinch joins it.
fn contact_starts(id: TouchId, first: bool, window: &mut Window, cx: &mut App) {
    let Some((target, at)) = windows::here(window, |w| {
        w.touch.get(id).map(|c| (c.target, c.sample.position))
    }) else {
        return;
    };
    let (action, scrollers) = touch_chain(window, target);
    if !first {
        let joins = windows::here(window, |w| {
            let t = &mut w.touch;
            t.allowed = t.allowed.and(action);
            if let Gesture::Pending { long_press } = &mut t.gesture {
                *long_press = None;
            }
            if t.contacts.len() == 2 {
                t.span_from = span(t.contacts.iter()).map(|s| s.0);
            }
            let joins = t.joins();
            if let Some(c) = t.get(id).filter(|_| joins) {
                c.moves_cancelable = false;
            }
            joins
        });
        if joins {
            take_over(window, cx);
        }
        return;
    }
    let k = windows::key(window);
    let caught = crate::scroll::stop_touch_glides(|s| windows::window_of_node(s) == k);
    // A finger on a scrollbar drags it, and one in an open color picker picks, as the mouse does.
    let owned = sk_elements::scrollbar::grabbed()
        || crate::date_picker::covers(window, at)
        || crate::color_picker::covers(window, at);
    let list = crate::select::list_scroll_at(window, at).filter(|_| !owned);
    let now = event_now();
    let due = Instant::now() + window.vn_gesture_tuning().long_press_duration;
    let due = windows::here(window, |w| {
        let t = &mut w.touch;
        if let Some(c) = t.get(id) {
            c.tap &= caught.is_empty();
        }
        t.velocity.clear();
        t.velocity.push(now, at);
        t.anchor = Some(id);
        t.origin = at;
        t.span_from = None;
        t.caught = caught;
        // The list is the host's own: the page's `touch-action` and scroll containers have no say.
        if list.is_some() {
            t.allowed = TouchAction::PAN_Y;
            t.scrollers = Vec::new();
        } else {
            t.allowed = action;
            t.scrollers = scrollers;
        }
        let long_press = (list.is_none() && !owned).then_some(due);
        t.list = list;
        t.gesture = if owned {
            Gesture::Done
        } else {
            Gesture::Pending { long_press }
        };
        long_press
    });
    if let Some(due) = due {
        sk_runtime::frames::wake_at(due);
    }
}

/// The first two fingers' distance and midpoint.
fn span<'a>(mut contacts: impl Iterator<Item = &'a Contact>) -> Option<(f32, Point<Pixels>)> {
    let (a, b) = (contacts.next()?, contacts.next()?);
    let (p, q) = (a.sample.position, b.sample.position);
    let (dx, dy) = (f32::from(q.x - p.x), f32::from(q.y - p.y));
    let mid = Point {
        x: (p.x + q.x) / 2.0,
        y: (p.y + q.y) / 2.0,
    };
    Some(((dx * dx + dy * dy).sqrt(), mid))
}

fn along(axis: Axis, p: Point<Pixels>) -> f32 {
    match axis {
        Axis::Horizontal => f32::from(p.x),
        Axis::Vertical => f32::from(p.y),
    }
}

/// gpui offset of `handle` as a CSS scroll position.
fn css(handle: &gpui::ScrollHandle) -> (f32, f32) {
    let o = handle.offset();
    (-f32::from(o.x), -f32::from(o.y))
}

/// Whether container `id` has room to scroll as a finger moving `delta` along `axis` asks.
fn can_move(id: u32, axis: Axis, delta: f32) -> bool {
    let Some(handle) = crate::render::scroll_handle_of(id) else {
        return false;
    };
    let (offset, max) = (handle.offset(), handle.max_offset());
    let (at, limit) = match axis {
        Axis::Horizontal => (f32::from(offset.x), f32::from(max.x)),
        Axis::Vertical => (f32::from(offset.y), f32::from(max.y)),
    };
    if delta > 0.0 {
        at < -0.5
    } else {
        at > 0.5 - limit
    }
}

enum Step {
    StartPan(Axis, f32),
    Pan(u32, Axis, f32),
    PanList(f32),
    StartPinch,
    Pinch(f32, Point<Pixels>),
    LongPress(TouchId),
}

fn gesture_frame(window: &mut Window, cx: &mut App) {
    let (step, due) = windows::here(window, |w| {
        let step = w.touch.step(Instant::now());
        let due = match w.touch.gesture {
            Gesture::Pending { long_press } => long_press,
            _ => None,
        };
        (step, due)
    });
    if let Some(due) = due {
        sk_runtime::frames::wake_at(due);
    }
    match step {
        Some(Step::StartPan(axis, delta)) => start_pan(axis, delta, window, cx),
        Some(Step::Pan(id, axis, d)) => {
            if let Some(handle) = crate::render::scroll_handle_of(id) {
                crate::scroll::pan(id, &handle, axis, d);
            }
        }
        Some(Step::PanList(d)) => {
            if let Some(handle) = windows::here(window, |w| w.touch.list.clone()) {
                let (mut o, max) = (handle.offset(), handle.max_offset());
                o.y = (o.y + gpui::px(d)).clamp(-max.y, gpui::px(0.));
                handle.set_offset(o);
                window.refresh();
            }
        }
        Some(Step::StartPinch) => start_pinch(window, cx),
        Some(Step::Pinch(delta, mid)) => pinch(TouchPhase::Moved, delta, mid, window, cx),
        Some(Step::LongPress(id)) => long_press(id, window, cx),
        None => {}
    }
}

/// A pan begins: the container it latches to holds still for snapping, and every finger's pointer
/// is cancelled.
fn start_pan(axis: Axis, delta: f32, window: &mut Window, cx: &mut App) {
    let (scrollers, at) = windows::here(window, |w| {
        let at = w
            .touch
            .anchor
            .and_then(|a| w.touch.get(a))
            .map(|c| c.sample.position);
        (w.touch.scrollers.clone(), at)
    });
    let Some(at) = at else { return };
    let scroller = gesture::latch(&scrollers, axis, |i| can_move(scrollers[i].id, axis, delta));
    take_over(window, cx);
    let from = scroller
        .and_then(crate::render::scroll_handle_of)
        .map_or((0.0, 0.0), |h| css(&h));
    if let Some(id) = scroller {
        crate::scroll::stop_glide(id);
        crate::snap::hold(id, true);
    }
    windows::here(window, |w| {
        w.touch.caught.retain(|&c| Some(c) != scroller);
        w.touch.gesture = Gesture::Pan {
            axis,
            scroller,
            last: at,
            from,
        };
    });
}

/// A pan's finger lifted (`fling`) or was cancelled: the container coasts on, landing on a snap
/// position when it has them.
fn release_pan(fling: bool, window: &mut Window) {
    let pan = windows::here(window, |w| match std::mem::take(&mut w.touch.gesture) {
        Gesture::Pan {
            axis,
            scroller,
            from,
            ..
        } => {
            let mut v = w.touch.velocity.release_velocity(event_now());
            match axis {
                Axis::Horizontal => v.y = 0.0,
                Axis::Vertical => v.x = 0.0,
            }
            w.touch.gesture = Gesture::Done;
            scroller.map(|id| (id, axis, from, v))
        }
        other => {
            w.touch.gesture = other;
            None
        }
    });
    let Some((id, axis, from, v)) = pan else {
        return;
    };
    crate::snap::hold(id, false);
    let Some(handle) = crate::render::scroll_handle_of(id) else {
        return;
    };
    let velocity = if fling { v } else { Default::default() };
    let max = handle.max_offset();
    let coast = gesture::coast(
        &window.vn_gesture_tuning(),
        axis,
        velocity,
        css(&handle),
        (f32::from(max.x), f32::from(max.y)),
        |at| crate::snap::touch_landing(id, &handle, from, at),
    );
    match coast {
        gesture::Coast::Fling(f) => crate::scroll::fling(id, &handle, f),
        gesture::Coast::Glide(to) => crate::scroll::settle_to(id, &handle, to),
        gesture::Coast::Stay => return,
    }
    window.want_frame();
}

fn start_pinch(window: &mut Window, cx: &mut App) {
    let pan = windows::here(window, |w| matches!(w.touch.gesture, Gesture::Pan { .. }));
    if pan {
        release_pan(false, window);
    }
    take_over(window, cx);
    let Some((from, (now, mid))) = windows::here(window, |w| {
        Some((w.touch.span_from?, span(w.touch.contacts.iter())?))
    }) else {
        return;
    };
    windows::here(window, |w| w.touch.gesture = Gesture::Pinch { span: now });
    pinch(TouchPhase::Started, 0.0, mid, window, cx);
    // The spread that crossed the slop is the pinch's first step.
    pinch(TouchPhase::Moved, now / from - 1.0, mid, window, cx);
}

/// A step of a two-finger pinch, delivered as the trackpad's: `GestureEvent`s and Ctrl+wheel. The
/// mouse stays where it was: the fingers are not it.
fn pinch(phase: TouchPhase, delta: f32, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let event = PinchEvent {
        position: at,
        delta,
        modifiers: window.modifiers(),
        phase,
    };
    let before = window.bounds().origin;
    window.vn_dispatch_off_pointer(PlatformInput::Pinch(event), cx);
    let shift = before - window.bounds().origin;
    if shift != Point::default() {
        // A stationary finger sends no new sample when a pinch moves the window under it.
        windows::here(window, |w| {
            for contact in &mut w.touch.contacts {
                contact.sample.position += shift;
            }
        });
    }
}

/// A finger held still long enough: `contextmenu` where it is, as a right click's, and no click
/// when it lifts.
fn long_press(id: TouchId, window: &mut Window, cx: &mut App) {
    let Some((pointer_id, primary, sample)) = windows::here(window, |w| {
        w.touch.gesture = Gesture::Done;
        w.touch.get(id).map(|c| {
            c.tap = false;
            (c.pointer_id, c.primary, c.sample)
        })
    }) else {
        return;
    };
    let target = pointer::target_at(window, sample.position);
    if target == 0
        || !tree::read_tree(|t| crate::render::path_listens(t, target, tree::EV_CONTEXTMENU))
    {
        return;
    }
    let payload = mouse_payload(sample.position, 2.0, &window.modifiers());
    let packet = crate::pen::touch_packet(pointer_id, primary, &sample);
    js_wave_app(window, cx, || {
        crate::pen::arm_packet(packet);
        crate::haptics::dispatch(target, tree::EV_CONTEXTMENU, &payload)
    });
}

/// Every finger still delivering pointer events gets `pointercancel`: a host gesture has the
/// sequence now. Their TouchEvents go on, no longer cancelable.
fn take_over(window: &mut Window, cx: &mut App) {
    let live = windows::here(window, |w| w.touch.hand_over());
    for (id, primary) in live {
        if primary {
            cancel_primary_pointer(id, window, cx);
        } else {
            if let Some((target, _, _)) = secondary_target(window, id) {
                send(id, target, tree::EV_POINTERCANCEL, -1.0, None, window, cx);
            }
            boundary(id, Vec::new(), -1.0, window, cx);
        }
        windows::here(window, |w| {
            if let Some(c) = w.touch.get(id) {
                c.capture = None;
            }
        });
    }
}

/// The primary finger's pointer is cancelled while the finger stays down: gpui's press ends,
/// released over nothing, then `pointercancel`, `pointerout` and `pointerleave`.
fn cancel_primary_pointer(id: TouchId, window: &mut Window, cx: &mut App) {
    let Some(c) = windows::here(window, |w| w.touch.get(id).cloned()) else {
        return;
    };
    let position = c.sample.position;
    let packet = crate::pen::touch_packet(c.pointer_id, true, &c.sample);
    windows::here(window, |w| {
        w.touch.mouse = Some((c.pointer_id, c.sample));
        w.touch.release = Some(Release::Cancel);
    });
    crate::render::cancel_touch(window, cx, position);
    as_finger(window, cx, |window, cx| {
        window.vn_cancel_press(position, c.taps, cx);
    });
    synthesize(window, cx, |modifiers| {
        PlatformInput::MouseExited(MouseExitEvent {
            position,
            pressed_button: None,
            modifiers,
        })
    });
    crate::render::touch_leave_scheduled(window);
    pointer::hover_now(window, cx, position, false, &packet);
    windows::here(window, |w| w.touch.mouse = None);
}

/// Contact `id` is ending: a pan it led coasts on or passes to another finger, a pinch it was
/// half of ends.
fn contact_ends(id: TouchId, cancelled: bool, window: &mut Window, cx: &mut App) {
    let leaving = windows::here(window, |w| w.touch.leave(id, event_now()));
    if let Some(at) = leaving.pinch_end {
        let phase = if cancelled {
            TouchPhase::Cancelled
        } else {
            TouchPhase::Ended
        };
        pinch(phase, 0.0, at, window, cx);
    }
    if let Some(target) = leaving.lead {
        let (_, scrollers) = touch_chain(window, target);
        windows::here(window, |w| w.touch.scrollers = scrollers);
    }
    if leaving.release_pan {
        release_pan(!cancelled, window);
    }
}

/// The last finger lifted: boxes whose glide it stopped without panning settle on a snap position.
fn sequence_end(window: &mut Window) {
    let caught = windows::here(window, |w| {
        if !w.touch.contacts.is_empty() {
            return Vec::new();
        }
        w.touch.gesture = Gesture::Idle;
        w.touch.anchor = None;
        w.touch.span_from = None;
        w.touch.scrollers.clear();
        w.touch.list = None;
        std::mem::take(&mut w.touch.caught)
    });
    for id in caught {
        if let Some(handle) = crate::render::scroll_handle_of(id) {
            let here = css(&handle);
            if let Some(to) = crate::snap::touch_landing(id, &handle, here, here) {
                crate::scroll::settle_to(id, &handle, to);
            }
        }
    }
}

/// The hover path a tap left behind, while it stands.
pub(crate) fn sticky_hover(window: &Window) -> Vec<u32> {
    windows::here(window, |w| {
        if w.touch.sticky {
            w.touch.compat_over.clone()
        } else {
            Vec::new()
        }
    })
}

/// Delivers what moved before a press or release: the pointer moves, then the `touchmove`s.
fn catch_up(window: &mut Window, cx: &mut App) {
    flush(window, cx);
    crate::render::deliver_move_before_button(window, cx);
    flush_moves(window, cx);
}

fn primary_down(
    id: TouchId,
    pointer_id: u32,
    sample: PenSample,
    window: &mut Window,
    cx: &mut App,
) {
    let position = sample.position;
    let (interval, slop) = double_tap(window.vn_display_scale_factor());
    let taps = windows::here(window, |w| {
        let taps = next_tap_count(w.touch.last_tap, Instant::now(), position, interval, slop);
        if let Some(c) = w.touch.get(id) {
            c.taps = taps;
        }
        w.touch.mouse = Some((pointer_id, sample));
        w.touch.released = false;
        taps
    });
    let packet = crate::pen::touch_packet(pointer_id, true, &sample);
    if windows::here(window, |w| std::mem::take(&mut w.touch.sticky)) {
        pointer::set_hover_quietly(Vec::new(), window, cx);
    }
    pointer::hover_now(window, cx, position, true, &packet);
    let target = pointer::target_at(window, position);
    windows::here(window, |w| {
        if let Some(c) = w.touch.get(id) {
            c.target = target;
        }
    });
    sk_elements::scrollbar::forget_grab();
    synthesize(window, cx, |modifiers| {
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: taps,
            first_mouse: false,
        })
    });
    // Implicit capture, as on the web, even when no listener armed a press: the finger's
    // `pointerup` goes to where it went down unless the script released it.
    let capturable = pointer::capturable_in(windows::key(window), target);
    windows::here(window, |w| {
        let down = w.touch.get(id).is_some();
        if down && capturable && !w.touch.released && w.pointer_capture.is_none() {
            w.pointer_capture = Some(target);
            w.effect_presses.capture_primary(pointer_id);
        }
    });
}

fn primary_end(id: TouchId, cancelled: bool, window: &mut Window, cx: &mut App) {
    let Some(contact) = windows::here(window, |w| w.touch.finish(id)) else {
        return;
    };
    if contact.pointer_cancelled {
        windows::here(window, |w| w.touch.last_tap = None);
        let code = if cancelled {
            tree::EV_TOUCHCANCEL
        } else {
            tree::EV_TOUCHEND
        };
        fire(code, &[], Some(&contact), window, cx);
        return;
    }
    let position = contact.sample.position;
    let packet = crate::pen::touch_packet(contact.pointer_id, true, &contact.sample);
    windows::here(window, |w| {
        // Only a tap counts towards a double tap ([`lifted`]).
        w.touch.last_tap = None;
        w.touch.mouse = Some((contact.pointer_id, contact.sample));
        w.touch.release = Some(if cancelled {
            Release::Cancel
        } else {
            Release::Up(Lift {
                packet: packet.clone(),
                contact: contact.clone(),
            })
        });
    });
    if cancelled {
        crate::render::cancel_touch(window, cx, position);
        // gpui's press ends all the same; the wave it opens fires nothing.
        as_finger(window, cx, |window, cx| {
            window.vn_cancel_press(position, contact.taps, cx);
        });
    } else {
        synthesize(window, cx, |modifiers| {
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: contact.taps,
            })
        });
    }
    synthesize(window, cx, |modifiers| {
        PlatformInput::MouseExited(MouseExitEvent {
            position,
            pressed_button: None,
            modifiers,
        })
    });
    if crate::render::touch_leave_scheduled(window) {
        return;
    }
    if cancelled {
        pointer::hover_now(window, cx, position, false, &packet);
        fire(tree::EV_TOUCHCANCEL, &[], Some(&contact), window, cx);
    } else {
        lifted(&Lift { packet, contact }, true, window, cx);
    }
}

/// The lifted primary finger leaves the window, then hears its `touchend`; a tap that nothing
/// cancelled goes on with the compatibility mouse events. True when its `click` may follow.
pub(crate) fn lifted(lift: &Lift, pressed: bool, window: &mut Window, cx: &mut App) -> bool {
    let c = &lift.contact;
    pointer::hover_now(window, cx, c.sample.position, false, &lift.packet);
    let proceed = fire(tree::EV_TOUCHEND, &[], Some(c), window, cx);
    let tap = pressed && proceed && c.tap && !c.no_compat;
    if pressed && c.tap && !c.no_compat {
        crate::virtual_keyboard::tapped(window, c.sample.position, !proceed);
    }
    if tap {
        windows::here(window, |w| {
            w.touch.last_tap = Some((Instant::now(), c.start, c.taps));
        });
        compat_mouse(c, window, cx);
    }
    tap
}

/// A tap's compatibility mouse events, as Touch Events §8 has them: the mouse moves to where the
/// finger lifted (`mouseover`, `mouseenter`), then `mousemove`, `mousedown`, `mouseup`.
fn compat_mouse(c: &Contact, window: &mut Window, cx: &mut App) {
    let position = c.sample.position;
    let packet = compat_packet(c.pointer_id, &c.sample);
    let path = pointer::path_at(window, position);
    let old = windows::here(window, |w| {
        w.touch.compat_id = c.pointer_id;
        std::mem::replace(&mut w.touch.compat_over, path.clone())
    });
    crate::pen::with_packet(packet.clone(), || {
        pointer::boundary_events(&old, &path, position, -1.0, window, cx)
    });
    windows::here(window, |w| w.touch.sticky = true);
    pointer::set_hover_quietly(path.clone(), window, cx);
    let Some(&target) = path.first() else {
        return;
    };
    let mods = window.modifiers();
    for (code, payload) in [
        (tree::EV_MOUSEMOVE, mouse_payload(position, -1.0, &mods)),
        (
            tree::EV_MOUSEDOWN,
            crate::render::mouse_payload_n(position, 0.0, &mods, c.taps),
        ),
        (
            tree::EV_MOUSEUP,
            crate::render::mouse_payload_n(position, 0.0, &mods, c.taps),
        ),
    ] {
        if tree::read_tree(|t| crate::render::path_listens(t, target, code)) {
            let packet = packet.clone();
            js_wave_app(window, cx, || {
                crate::pen::arm_packet(packet);
                crate::haptics::dispatch(target, code, &payload)
            });
        }
    }
}

/// Dispatches a mouse event standing for the primary contact through gpui.
fn synthesize(
    window: &mut Window,
    cx: &mut App,
    input: impl FnOnce(gpui::Modifiers) -> PlatformInput,
) {
    let input = input(window.modifiers());
    as_finger(window, cx, |window, cx| {
        window.dispatch_event(input, cx);
    });
}

/// Runs `f`, whose mouse events stand for the primary contact.
fn as_finger(window: &mut Window, cx: &mut App, f: impl FnOnce(&mut Window, &mut App)) {
    windows::here(window, |w| w.touch.synthesizing = true);
    window.set_vn_touch_mouse(true);
    f(window, cx);
    window.set_vn_touch_mouse(false);
    windows::here(window, |w| w.touch.synthesizing = false);
}

fn secondary_target(window: &Window, id: TouchId) -> Option<(u32, Vec<u32>, Point<Pixels>)> {
    let (capture, position) = windows::here(window, |w| {
        w.touch.get(id).map(|c| (c.capture, c.sample.position))
    })?;
    let k = windows::key(window);
    let captured = capture.filter(|&node| pointer::capturable_in(k, node));
    if capture.is_some() && captured.is_none() {
        windows::here(window, |w| {
            if let Some(c) = w.touch.get(id) {
                c.capture = None;
                w.effect_presses.lost_capture(c.pointer_id);
            }
        });
    }
    let path = match captured {
        Some(node) => pointer::path_of(window, node),
        None => pointer::path_at(window, position),
    };
    Some((*path.first()?, path, position))
}

/// A press, release or cancel is always delivered: the runtime holds the contact's capture
/// from its press to its release.
fn send(
    id: TouchId,
    node: u32,
    event: u32,
    button: f64,
    movement: Option<(f64, f64)>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some((pointer_id, sample)) = windows::here(window, |w| {
        w.touch.get(id).map(|c| (c.pointer_id, c.sample))
    }) else {
        return true;
    };
    match event {
        tree::EV_MOUSEDOWN => effect_press::begin(window, cx, pointer_id, node, sample.position),
        tree::EV_MOUSEUP => effect_press::end(window, cx, pointer_id, Some(sample.position)),
        tree::EV_POINTERCANCEL => effect_press::end(window, cx, pointer_id, None),
        _ => {}
    }
    let payload = mouse_payload(sample.position, button, &window.modifiers());
    let packet = crate::pen::touch_packet(pointer_id, false, &sample);
    js_wave_app(window, cx, || {
        crate::pen::arm_packet(packet);
        if let Some((x, y)) = movement {
            crate::pointer_at_next_dispatch(x, y);
        }
        crate::haptics::dispatch(node, event, &payload)
    })
}

fn boundary(id: TouchId, new: Vec<u32>, button: f64, window: &mut Window, cx: &mut App) {
    let Some((pointer_id, sample, old)) = windows::here(window, |w| {
        w.touch.get(id).map(|c| {
            let old = std::mem::replace(&mut c.over, new.clone());
            (c.pointer_id, c.sample, old)
        })
    }) else {
        return;
    };
    let packet = crate::pen::touch_packet(pointer_id, false, &sample);
    crate::pen::with_packet(packet, || {
        pointer::boundary_events(&old, &new, sample.position, button, window, cx)
    });
}

fn secondary_down(id: TouchId, window: &mut Window, cx: &mut App) {
    let Some((target, path, _)) = secondary_target(window, id) else {
        return;
    };
    boundary(id, path, -1.0, window, cx);
    // Implicit capture, as on the web: a direct-manipulation pointer stays with the element it
    // went down on until released.
    windows::here(window, |w| {
        if let Some(c) = w.touch.get(id) {
            c.capture = Some(target);
            c.target = target;
        }
    });
    send(id, target, tree::EV_MOUSEDOWN, 0.0, None, window, cx);
}

fn secondary_move(id: TouchId, window: &mut Window, cx: &mut App) {
    let Some((target, path, position)) = secondary_target(window, id) else {
        return;
    };
    let from = windows::here(window, |w| {
        w.touch.get(id).map(|c| {
            c.pending = false;
            std::mem::replace(&mut c.delivered, position)
        })
    });
    let Some(from) = from else { return };
    boundary(id, path, 0.0, window, cx);
    if tree::read_tree(|t| crate::render::path_listens(t, target, tree::EV_MOUSEMOVE)) {
        let movement = (
            f64::from(position.x - from.x),
            f64::from(position.y - from.y),
        );
        send(
            id,
            target,
            tree::EV_MOUSEMOVE,
            0.0,
            Some(movement),
            window,
            cx,
        );
    }
}

fn secondary_end(id: TouchId, cancelled: bool, window: &mut Window, cx: &mut App) {
    let (pending, pointer_cancelled) = windows::here(window, |w| {
        w.touch
            .get(id)
            .map_or((false, true), |c| (c.pending, c.pointer_cancelled))
    });
    if !pointer_cancelled {
        if !cancelled && pending {
            secondary_move(id, window, cx);
        }
        if let Some((target, _, _)) = secondary_target(window, id) {
            if cancelled {
                send(id, target, tree::EV_POINTERCANCEL, -1.0, None, window, cx);
            } else {
                send(id, target, tree::EV_MOUSEUP, 0.0, None, window, cx);
            }
        }
        boundary(id, Vec::new(), -1.0, window, cx);
    }
    if let Some(ended) = windows::here(window, |w| w.touch.finish(id)) {
        let code = if cancelled {
            tree::EV_TOUCHCANCEL
        } else {
            tree::EV_TOUCHEND
        };
        fire(code, &[], Some(&ended), window, cx);
    }
}

/// Delivers the moves of the contacts other than the primary, once a frame as for the mouse.
pub(crate) fn flush(window: &mut Window, cx: &mut App) {
    let moved: Vec<TouchId> = windows::here(window, |w| {
        w.touch
            .contacts
            .iter()
            .filter(|c| c.pending)
            .map(|c| c.id)
            .collect()
    });
    for id in moved {
        secondary_move(id, window, cx);
    }
}

/// The `touchmove`s owed since the last ones, after the frame's pointer moves: one per target,
/// listing every contact on it that moved.
pub(crate) fn flush_moves(window: &mut Window, cx: &mut App) {
    let moved: Vec<TouchId> = windows::here(window, |w| {
        w.touch
            .contacts
            .iter_mut()
            .filter_map(|c| std::mem::take(&mut c.unreported_move).then_some(c.id))
            .collect()
    });
    if !moved.is_empty() {
        fire(tree::EV_TOUCHMOVE, &moved, None, window, cx);
    }
    gesture_frame(window, cx);
}

/// Notes the touch targets that were freed, before their ids can be handed out again.
pub(crate) fn gc(live: &impl Fn(u32) -> bool) {
    windows::each(|_, w| {
        for c in &mut w.touch.contacts {
            if c.target != 0 && !live(c.target) {
                c.target_gone = true;
            }
        }
        w.touch.compat_over.retain(|&id| live(id));
        if let Gesture::Pan { scroller, .. } = &mut w.touch.gesture {
            if scroller.is_some_and(|s| !live(s)) {
                *scroller = None;
            }
        }
        w.touch.scrollers.retain(|s| live(s.id));
        w.touch.caught.retain(|&id| live(id));
    });
}

/// `radiusX`, `radiusY` and `rotationAngle` of a contact `width` × `height` turned by
/// `orientation` degrees: the angle in `[0, 90)`, as Touch Events has it, the radii swapped when
/// a quarter turn brings it there. 0 for what the digitizer does not report.
fn ellipse(width: f32, height: f32, orientation: Option<f32>) -> (f64, f64, f64) {
    let (rx, ry) = (f64::from(width) / 2.0, f64::from(height) / 2.0);
    let angle = f64::from(orientation.unwrap_or(0.0)).rem_euclid(180.0);
    if angle >= 90.0 {
        (ry, rx, angle - 90.0)
    } else {
        (rx, ry, angle)
    }
}

/// Members per touch in a TouchEvent's list: flags ([`LISTED`], [`CHANGED`]), `identifier`, the
/// target's node, `clientX`/`Y`, `screenX`/`Y`, `radiusX`/`Y`, `rotationAngle`, `force`.
const STRIDE: usize = 11;
const LISTED: f64 = 1.0;
const CHANGED: f64 = 2.0;

struct Entry {
    id: TouchId,
    target: u32,
    gone: bool,
    live: bool,
    moves_cancelable: bool,
    values: [f64; STRIDE - 1],
}

fn entry(c: &Contact, live: bool, origin: Point<Pixels>) -> Entry {
    let p = c.sample.position;
    let (rx, ry, angle) = ellipse(c.sample.width, c.sample.height, c.orientation);
    Entry {
        id: c.id,
        target: c.target,
        gone: c.target_gone,
        live,
        moves_cancelable: c.moves_cancelable,
        values: [
            f64::from(c.pointer_id),
            f64::from(if c.target_gone { 0 } else { c.target }),
            f64::from(p.x),
            f64::from(p.y),
            f64::from(p.x + origin.x),
            f64::from(p.y + origin.y),
            rx,
            ry,
            angle,
            f64::from(c.force.unwrap_or(0.0)),
        ],
    }
}

/// Fires `code` for the `changed` contacts (or the `ended` one) at each of their targets; false
/// when a listener cancelled one. A cancelled `touchstart` or `touchmove` marks its contacts.
fn fire(
    code: u32,
    changed: &[TouchId],
    ended: Option<&Contact>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let origin = window.bounds().origin;
    let entries: Vec<Entry> = windows::here(window, |w| {
        w.touch
            .contacts
            .iter()
            .map(|c| entry(c, true, origin))
            .chain(ended.map(|c| entry(c, false, origin)))
            .collect()
    });
    let modifiers = crate::render::mods_bits(&window.modifiers());
    let mut proceed = true;
    for event in per_target(&entries, changed) {
        let target = event.target;
        let gone = event.gone || tree::read_tree(|t| t.node(target).is_none());
        // A start and an end always go out: the runtime keeps the element each touch started on
        // from one to the other.
        let heard = code != tree::EV_TOUCHMOVE
            || gone
            || tree::read_tree(|t| crate::render::path_listens(t, target, code));
        if !heard {
            continue;
        }
        let cancelable = match code {
            tree::EV_TOUCHCANCEL => false,
            tree::EV_TOUCHSTART | tree::EV_TOUCHMOVE | tree::EV_TOUCHEND => event.moves_cancelable,
            _ => true,
        };
        let payload = EventPayload {
            a: if cancelable { 1.0 } else { 0.0 },
            d: modifiers,
            ..Default::default()
        };
        let packet = event.packet;
        let ok = js_wave_app(window, cx, || {
            crate::pen::arm_packet(packet);
            crate::dispatch_event(target, code, &payload)
        });
        if !ok {
            proceed = false;
            if cancelable && (code == tree::EV_TOUCHSTART || code == tree::EV_TOUCHMOVE) {
                windows::here(window, |w| {
                    for c in w.touch.contacts.iter_mut() {
                        if event.changed.contains(&c.id) {
                            c.prevented = true;
                            c.no_compat = true;
                        }
                    }
                });
            }
        }
    }
    proceed
}

/// One TouchEvent of a [`fire`]: its target, the contacts that changed there, and its touch list.
struct PerTarget {
    target: u32,
    changed: Vec<TouchId>,
    gone: bool,
    moves_cancelable: bool,
    packet: Vec<f64>,
}

/// The events `changed` (and every entry no longer live) make, one per target in order of first
/// appearance: every live entry listed, the changed ones on that target flagged.
fn per_target(entries: &[Entry], changed: &[TouchId]) -> Vec<PerTarget> {
    let is_changed = |e: &Entry| !e.live || changed.contains(&e.id);
    let mut out: Vec<PerTarget> = Vec::new();
    for e in entries.iter().filter(|e| is_changed(e) && e.target != 0) {
        if out.iter().any(|p| p.target == e.target) {
            continue;
        }
        let here: Vec<&Entry> = entries
            .iter()
            .filter(|o| is_changed(o) && o.target == e.target)
            .collect();
        let mut packet = Vec::with_capacity(1 + entries.len() * STRIDE);
        packet.push(entries.len() as f64);
        for o in entries {
            let mut flags = if o.live { LISTED } else { 0.0 };
            if is_changed(o) && o.target == e.target {
                flags += CHANGED;
            }
            packet.push(flags);
            packet.extend_from_slice(&o.values);
        }
        out.push(PerTarget {
            target: e.target,
            changed: here.iter().map(|o| o.id).collect(),
            gone: here.iter().any(|o| o.gone),
            moves_cancelable: here.iter().all(|o| o.moves_cancelable),
            packet,
        });
    }
    out
}

/// `setPointerCapture` / `releasePointerCapture` for a touch `pointerId`.
pub(crate) fn capture(node: u32, pointer_id: u32, capture: bool) -> bool {
    if !capture {
        let mut mouse = false;
        windows::each(|_, w| {
            if w.touch.mouse.is_some_and(|(p, _)| p == pointer_id) {
                mouse = true;
                w.touch.released = true;
            }
            for c in &mut w.touch.contacts {
                if c.pointer_id == pointer_id && c.capture == Some(node) {
                    c.capture = None;
                    w.effect_presses.lost_capture(pointer_id);
                }
            }
        });
        if mouse {
            pointer::capture_mouse(node, pointer_id, false);
        }
        return true;
    }
    let k = windows::window_of_node(node);
    let primary = windows::peek(k, |w| {
        w.touch
            .contacts
            .iter()
            .find(|c| c.pointer_id == pointer_id && !c.pointer_cancelled)
            .map(|c| c.primary)
    })
    .flatten();
    match primary {
        Some(true) => pointer::capture_mouse(node, pointer_id, true),
        Some(false) if pointer::capturable_in(k, node) => {
            windows::of(k, |w| {
                if let Some(c) = w
                    .touch
                    .contacts
                    .iter_mut()
                    .find(|c| c.pointer_id == pointer_id)
                {
                    if c.capture.replace(node).is_some_and(|old| old != node) {
                        w.effect_presses.lost_capture(pointer_id);
                    }
                }
            });
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> PenSample {
        PenSample {
            position: gpui::point(gpui::px(x), gpui::px(0.0)),
            ..Default::default()
        }
    }

    fn touch(i: u64) -> TouchEvent {
        TouchEvent {
            id: TouchId(i),
            ..Default::default()
        }
    }

    #[test]
    fn ten_contacts_get_their_own_ids_and_only_the_first_is_primary() {
        let mut s = TouchState::default();
        let begun: Vec<(u32, bool)> = (0..10).map(|i| s.begin(&touch(i), at(i as f32))).collect();
        let mut ids: Vec<u32> = begun.iter().map(|b| b.0).collect();
        assert!(
            ids.iter().all(|&id| id >= FIRST_ID),
            "1 and 2 are the mouse's and the pen's"
        );
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 10);
        assert_eq!(
            begun.iter().filter(|b| b.1).count(),
            1,
            "one primary contact"
        );
        assert!(begun[0].1);
    }

    #[test]
    fn the_primary_lifting_makes_no_other_contact_primary_until_the_sequence_ends() {
        let mut s = TouchState::default();
        s.begin(&touch(1), at(0.0));
        s.begin(&touch(2), at(1.0));
        assert!(s.finish(TouchId(1)).is_some_and(|c| c.primary));
        let (_, third) = s.begin(&touch(3), at(2.0));
        assert!(!third, "another finger is still down");
        assert!(s.contacts.iter().all(|c| !c.primary));
        s.finish(TouchId(2));
        s.finish(TouchId(3));
        let (_, next) = s.begin(&touch(4), at(3.0));
        assert!(next, "a new touch sequence");
    }

    /// Each event's target and its list as (`identifier`, flags).
    fn lists(
        s: &TouchState,
        changed: &[u64],
        ended: Option<&Contact>,
    ) -> Vec<(u32, Vec<(u32, f64)>)> {
        let origin = gpui::point(gpui::px(0.0), gpui::px(0.0));
        let entries: Vec<Entry> = s
            .contacts
            .iter()
            .map(|c| entry(c, true, origin))
            .chain(ended.map(|c| entry(c, false, origin)))
            .collect();
        let changed: Vec<TouchId> = changed.iter().map(|&i| TouchId(i)).collect();
        per_target(&entries, &changed)
            .into_iter()
            .map(|e| {
                let list = e.packet[1..]
                    .chunks(STRIDE)
                    .map(|t| (t[1] as u32, t[0]))
                    .collect();
                (e.target, list)
            })
            .collect()
    }

    #[test]
    fn touch_lists_across_three_fingers_on_two_targets() {
        let mut s = TouchState::default();
        let down = |s: &mut TouchState, i: u64, target: u32| {
            let (id, _) = s.begin(&touch(i), at(i as f32));
            s.get(TouchId(i)).unwrap().target = target;
            id
        };
        let (both, changed) = (LISTED + CHANGED, CHANGED);
        let a = down(&mut s, 1, 10);
        assert_eq!(lists(&s, &[1], None), [(10, vec![(a, both)])]);
        let b = down(&mut s, 2, 20);
        assert_eq!(lists(&s, &[2], None), [(20, vec![(a, LISTED), (b, both)])]);
        let c = down(&mut s, 3, 10);
        assert_eq!(
            lists(&s, &[1, 2, 3], None),
            [
                (10, vec![(a, both), (b, LISTED), (c, both)]),
                (20, vec![(a, LISTED), (b, both), (c, LISTED)]),
            ]
        );
        let ended = s.finish(TouchId(1)).unwrap();
        assert_eq!(
            lists(&s, &[], Some(&ended)),
            [(10, vec![(b, LISTED), (c, LISTED), (a, changed)])]
        );
        down(&mut s, 4, 0);
        assert_eq!(
            lists(&s, &[4], None),
            [],
            "a finger on nothing has no event"
        );
    }

    #[test]
    fn taps_close_in_time_and_place_count_up() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let p = |x: f32, y: f32| gpui::point(gpui::px(x), gpui::px(y));
        let count = |last, dt: u64, at| next_tap_count(last, t0 + ms(dt), at, ms(500), (4.0, 4.0));
        assert_eq!(count(None, 0, p(0.0, 0.0)), 1);
        let first = Some((t0, p(10.0, 10.0), 1));
        assert_eq!(count(first, 200, p(13.0, 6.0)), 2);
        assert_eq!(count(Some((t0, p(10.0, 10.0), 2)), 200, p(10.0, 10.0)), 3);
        assert_eq!(count(first, 600, p(10.0, 10.0)), 1, "too late");
        assert_eq!(count(first, 200, p(15.0, 10.0)), 1, "too far");
    }

    #[test]
    fn an_id_in_use_is_skipped_when_the_counter_wraps() {
        NEXT_ID.with(|n| n.set(LAST_ID));
        let first = next_pointer_id(|_| false);
        assert_eq!(first, LAST_ID);
        let wrapped = next_pointer_id(|id| id == FIRST_ID);
        assert_eq!(wrapped, FIRST_ID + 1);
    }

    fn p(x: f32, y: f32) -> Point<Pixels> {
        gpui::point(gpui::px(x), gpui::px(y))
    }

    /// A sequence of fingers at `xs` on one row, the first leading.
    fn fingers(xs: &[f32]) -> TouchState {
        let mut s = TouchState::default();
        for (i, &x) in xs.iter().enumerate() {
            s.begin(&touch(i as u64 + 1), at(x));
            s.get(TouchId(i as u64 + 1)).unwrap().target = 10 + i as u32;
        }
        s.anchor = Some(TouchId(1));
        s.origin = p(xs[0], 0.0);
        s.allowed = TouchAction::AUTO;
        s.gesture = Gesture::Pending { long_press: None };
        s
    }

    fn move_to(s: &mut TouchState, i: u64, to: Point<Pixels>) {
        s.get(TouchId(i)).unwrap().sample.position = to;
    }

    #[test]
    fn the_finger_left_after_a_pinch_pans() {
        let mut s = fingers(&[0.0, 100.0]);
        s.gesture = Gesture::Pinch { span: 100.0 };
        let left = s.leave(TouchId(1), Instant::now());
        assert_eq!(left.pinch_end, Some(p(50.0, 0.0)));
        assert_eq!(left.lead, Some(11), "its own scroll containers");
        assert!(!left.release_pan);
        s.finish(TouchId(1));
        assert_eq!(s.anchor, Some(TouchId(2)));
        assert!(s.step(Instant::now()).is_none(), "still within the slop");
        move_to(&mut s, 2, p(100.0, -40.0));
        assert!(matches!(
            s.step(Instant::now()),
            Some(Step::StartPan(Axis::Vertical, d)) if d == -40.0
        ));
    }

    #[test]
    fn a_third_finger_lifting_leaves_the_pinch_of_the_other_two() {
        let mut s = fingers(&[0.0, 100.0, 300.0]);
        s.gesture = Gesture::Pinch { span: 100.0 };
        s.span_from = Some(80.0);
        assert_eq!(s.leave(TouchId(3), Instant::now()), Leaving::default());
        s.finish(TouchId(3));
        assert!(matches!(s.gesture, Gesture::Pinch { .. }));
        assert_eq!(s.span_from, Some(80.0));
        move_to(&mut s, 2, p(150.0, 0.0));
        assert!(matches!(s.step(Instant::now()), Some(Step::Pinch(..))));
    }

    #[test]
    fn a_pinch_needs_pinch_zoom_and_an_uncancelled_touch() {
        for (allowed, prevented, pinches) in [
            (TouchAction::AUTO, false, true),
            (TouchAction::PAN, false, false),
            (TouchAction::AUTO, true, false),
        ] {
            let mut s = fingers(&[0.0, 100.0]);
            s.allowed = allowed;
            s.span_from = Some(100.0);
            s.get(TouchId(2)).unwrap().prevented = prevented;
            move_to(&mut s, 2, p(160.0, 0.0));
            let step = s.step(Instant::now());
            assert_eq!(
                matches!(step, Some(Step::StartPinch)),
                pinches,
                "{allowed:?} prevented {prevented}"
            );
        }
    }

    #[test]
    fn a_long_press_needs_its_time_and_a_lone_finger_that_stayed() {
        let t0 = Instant::now();
        let due = t0 + Duration::from_millis(500);
        let pending = |xs: &[f32]| {
            let mut s = fingers(xs);
            s.gesture = Gesture::Pending {
                long_press: Some(due),
            };
            s
        };
        let mut s = pending(&[0.0]);
        assert!(s.step(t0).is_none(), "too early");
        assert!(matches!(s.step(due), Some(Step::LongPress(TouchId(1)))));
        assert!(s.step(due).is_none(), "once");

        let mut s = pending(&[0.0]);
        s.allowed = TouchAction::NONE;
        move_to(&mut s, 1, p(30.0, 0.0));
        s.get(TouchId(1)).unwrap().tap = false;
        assert!(s.step(due).is_none(), "moved past the slop");

        let mut s = pending(&[0.0]);
        s.begin(&touch(9), at(200.0));
        assert!(s.step(due).is_none(), "a second finger joined");

        let mut s = pending(&[0.0]);
        s.get(TouchId(1)).unwrap().prevented = true;
        assert!(s.step(due).is_none(), "touchstart cancelled");
    }

    #[test]
    fn a_refused_pan_still_lets_two_fingers_pinch() {
        let mut s = fingers(&[0.0]);
        s.allowed = TouchAction::PINCH_ZOOM;
        move_to(&mut s, 1, p(0.0, 40.0));
        assert!(s.step(Instant::now()).is_none());
        assert!(matches!(s.gesture, Gesture::NoPan));
        s.begin(&touch(2), at(100.0));
        s.span_from = span(s.contacts.iter()).map(|s| s.0);
        assert!(s.step(Instant::now()).is_none(), "not spread yet");
        move_to(&mut s, 2, p(160.0, 40.0));
        assert!(matches!(s.step(Instant::now()), Some(Step::StartPinch)));
    }

    #[test]
    fn a_finger_landing_during_a_pan_joins_it_and_its_last_finger_lifting_coasts() {
        let mut s = fingers(&[0.0]);
        s.gesture = Gesture::Pan {
            axis: Axis::Vertical,
            scroller: Some(5),
            last: p(0.0, 0.0),
            from: (0.0, 0.0),
        };
        assert_eq!(s.hand_over(), [(TouchId(1), true)]);
        s.begin(&touch(2), at(50.0));
        assert!(s.joins());
        assert_eq!(s.hand_over(), [(TouchId(2), false)], "only the newcomer");
        let c = s.get(TouchId(2)).unwrap();
        assert!(c.pointer_cancelled && !c.moves_cancelable && !c.tap);

        let left = s.leave(TouchId(1), Instant::now());
        assert_eq!(left, Leaving::default(), "the other finger carries on");
        s.finish(TouchId(1));
        assert_eq!(s.anchor, Some(TouchId(2)));
        assert!(matches!(s.gesture, Gesture::Pan { last, .. } if last == p(50.0, 0.0)));
        move_to(&mut s, 2, p(50.0, 20.0));
        assert!(matches!(
            s.step(Instant::now()),
            Some(Step::Pan(5, Axis::Vertical, d)) if d == 20.0
        ));
        assert!(s.leave(TouchId(2), Instant::now()).release_pan);
    }

    #[test]
    fn the_contact_ellipse_turns_less_than_a_quarter() {
        assert_eq!(ellipse(0.0, 0.0, None), (0.0, 0.0, 0.0));
        assert_eq!(ellipse(20.0, 10.0, Some(30.0)), (10.0, 5.0, 30.0));
        assert_eq!(ellipse(20.0, 10.0, Some(120.0)), (5.0, 10.0, 30.0));
        assert_eq!(ellipse(20.0, 10.0, Some(200.0)), (10.0, 5.0, 20.0));
    }
}
