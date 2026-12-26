//! An element's input: the window's events are read as they arrive ([`tap`]), ahead of the page.

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

use gpui::{
    point, App, KeyDownEvent, Modifiers, MouseButton, Pixels, PlatformInput, Point, SharedString,
    TouchPhase, Window,
};

use super::{
    changed_by_input, ids_in, none_live, run, settle, with, AccessAction, Live, NativeElement,
    PartKey,
};
use crate::surface::input::{dom_button, event_time, held, in_box, locked_in, pointed};
use crate::surface::KeyCode;
use crate::{pointer, windows};

/// How fast the content moves with the pointer at the edge, in CSS pixels a second, and how many
/// times faster it gets at most.
const AUTOSCROLL: f32 = 600.;
const AUTOSCROLL_MOST: f32 = 4.;

/// Whether the element used an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    /// The event goes on as if the element were a `<div>`.
    No,
    /// Its default action, such as scrolling, focus or a text selection, does not happen. The page
    /// still hears the event.
    Yes,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerKind {
    #[default]
    Mouse,
    Pen,
    Touch,
}

/// The pointer at an event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pointer {
    /// CSS pixels from the top left of the content box, with every CSS transform undone.
    pub position: Point<f32>,
    pub modifiers: Modifiers,
    pub kind: PointerKind,
    /// 0 to 1; a mouse with a button down has 0.5.
    pub pressure: f32,
    /// A pen's tilt to the right and down, in degrees.
    pub tilt: Point<f32>,
    /// The eraser end of a pen is in use.
    pub eraser: bool,
}

/// What an element hears ([`NativeElement::input`]). Buttons are numbered as in the DOM: 0 primary,
/// 1 middle, 2 secondary, 3 back, 4 forward.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ElementInput {
    PointerEnter(Pointer),
    PointerLeave,
    PointerMove(Pointer),
    PointerDown {
        button: u8,
        /// 2 for the second press of a double click, and so on.
        clicks: u32,
        pointer: Pointer,
    },
    /// The release of a button that went down on the element, wherever the pointer is.
    PointerUp {
        button: u8,
        pointer: Pointer,
    },
    /// The second release of a double click of the primary button.
    DoubleClick(Pointer),
    /// The pointer that is down was taken away, and no release will come: a drag ends here.
    PointerCancel,
    /// The captured pointer is at an edge ([`super::ElementContext::autoscroll`]).
    Autoscroll {
        /// Where to, in CSS pixels a second.
        speed: Point<f32>,
        elapsed: Duration,
        pointer: Pointer,
    },
    /// Positive amounts scroll right and down, as the DOM's do.
    Wheel {
        /// CSS pixels.
        delta: Point<f32>,
        /// Exact amounts, as from a touchpad, not the steps of a wheel.
        precise: bool,
        pointer: Pointer,
    },
    /// Two fingers on a touchpad or a touch screen.
    Pinch {
        /// The point between the fingers.
        center: Point<f32>,
        /// What this step multiplies the scale by.
        scale: f32,
        phase: TouchPhase,
        modifiers: Modifiers,
    },
    /// A key, while the element has the keyboard.
    Key {
        down: bool,
        code: KeyCode,
        /// What the key means in the current layout: the DOM's `KeyboardEvent.key`.
        key: SharedString,
        repeat: bool,
        modifiers: Modifiers,
    },
    /// The element got the keyboard, or lost it.
    Focus {
        gained: bool,
    },
    /// Assistive technology asks something of a node the element described.
    Access {
        id: PartKey,
        action: AccessAction,
    },
    /// The device's own motion while the pointer is locked to the element.
    PointerDelta {
        delta: Point<f32>,
    },
}

#[derive(Default)]
pub(super) struct PointerState {
    over: bool,
    /// The buttons that went down on the element, as bits.
    buttons: u8,
    captured: bool,
    focused: bool,
    /// The window was active, as last heard.
    active: bool,
    pinching: bool,
    last: Pointer,
}

thread_local! {
    static HANDLED: Cell<bool> = const { Cell::new(false) };
}

/// Did an element use the event under way?
pub(crate) fn handled() -> bool {
    HANDLED.get()
}

/// Sends what follows from an event or a frame. The answer changes nothing.
fn send(id: u32, event: &ElementInput, window: &mut Window, app: &mut App) -> Option<Handled> {
    let answer = run(id, window, app, |object, cx| object.input(event, cx));
    settle(id, window, app);
    changed_by_input(id, window);
    answer
}

/// Sends what comes from outside the window's own input.
pub(super) fn hear(id: u32, event: ElementInput, window: &mut Window, app: &mut App) {
    let time = event_time(None, window);
    with(id, |i| i.live.time_ns = time);
    send(id, &event, window, app);
}

/// Sends the event the window is delivering, whose default action the element may take.
fn deliver(id: u32, event: &ElementInput, window: &mut Window, app: &mut App) {
    if send(id, event, window, app) == Some(Handled::Yes) {
        HANDLED.set(true);
    }
}

fn local(id: u32, p: Point<Pixels>, window: &Window) -> Option<Point<f32>> {
    let inset = with(id, |i| i.live.inset)?;
    let hitbox = crate::render::pick_hitbox(window, id)?;
    let origin = hitbox.bounds.origin + inset;
    let scale = window.scale_factor();
    let at = in_box(p, origin, hitbox.transformation, scale)?;
    Some(at.map(|v| v / scale))
}

fn pointer_at(id: u32, p: Point<Pixels>, modifiers: Modifiers, window: &Window) -> Option<Pointer> {
    let position = local(id, p, window)?;
    let down = with(id, |i| i.live.pointer.buttons != 0).unwrap_or(false);
    let mut pointer = Pointer {
        position,
        modifiers,
        pressure: if down { 0.5 } else { 0. },
        ..Default::default()
    };
    if window.vn_touch_mouse() {
        pointer.kind = PointerKind::Touch;
        if let Some(sample) = windows::here(window, |w| w.touch.mouse_sample()) {
            pointer.pressure = sample.pressure;
        }
    } else if let Some(pen) = window.vn_pen() {
        pointer.kind = PointerKind::Pen;
        pointer.pressure = pen.sample.pressure;
        pointer.tilt = point(pen.sample.tilt_x, pen.sample.tilt_y);
        pointer.eraser = pen.eraser;
    }
    Some(pointer)
}

/// Lets the pointer through to what lies behind `id` at `p`: the element says it is not there.
pub(crate) fn passes(id: u32, p: Point<Pixels>, window: &Window) -> bool {
    if none_live() {
        return false;
    }
    let Some(Some(at)) = with(id, |_| ()).map(|()| local(id, p, window)) else {
        return false;
    };
    let hit = |object: &dyn NativeElement| catch_unwind(AssertUnwindSafe(|| object.hit(at)));
    let hit = with(id, |i| i.object.as_deref().map(hit)).flatten();
    !hit.map_or(true, |hit| hit.unwrap_or(true))
}

fn state<R>(id: u32, f: impl FnOnce(&mut PointerState) -> R) -> Option<R> {
    with(id, |i| f(&mut i.live.pointer))
}

/// Every event of `window` before the page hears it; `None` when it was activated or deactivated.
pub(crate) fn tap(input: Option<&PlatformInput>, window: &mut Window, app: &mut App) {
    HANDLED.set(false);
    if none_live() {
        return;
    }
    let here = ids_in(windows::key(window));
    if here.is_empty() {
        return;
    }
    let time = event_time(input, window);
    for id in &here {
        with(*id, |i| i.live.time_ns = time);
    }
    follow(&here, window, app);
    let is_here = |id: &u32| here.contains(id);
    match input {
        Some(PlatformInput::KeyDown(KeyDownEvent {
            keystroke,
            native,
            is_held,
            ..
        })) => key(
            &here,
            true,
            *is_held,
            keystroke,
            native.as_ref(),
            window,
            app,
        ),
        Some(PlatformInput::KeyUp(ev)) => key(
            &here,
            false,
            false,
            &ev.keystroke,
            ev.native.as_ref(),
            window,
            app,
        ),
        Some(PlatformInput::MouseDown(ev)) => {
            let to = pointed(window, ev.position, true).filter(is_here);
            enter(&here, to, ev.position, ev.modifiers, window, app);
            let Some(id) = to else { return };
            let button = dom_button(ev.button);
            state(id, |s| s.buttons |= 1 << button);
            if let Some(pointer) = pointer_at(id, ev.position, ev.modifiers, window) {
                state(id, |s| s.last = pointer);
                let event = ElementInput::PointerDown {
                    button,
                    clicks: ev.click_count as u32,
                    pointer,
                };
                deliver(id, &event, window, app);
            }
        }
        Some(PlatformInput::MouseUp(ev)) => {
            let button = dom_button(ev.button);
            // Nobody let go: the position is no place.
            let cancelled = ev.click_count == 0 || window.vn_press_cancelled();
            for id in here {
                let Some(true) = state(id, |s| s.buttons & (1 << button) != 0) else {
                    continue;
                };
                if cancelled {
                    cancel(id, window, app);
                    continue;
                }
                let pointer = pointer_at(id, ev.position, ev.modifiers, window);
                state(id, |s| {
                    s.buttons &= !(1 << button);
                    s.captured &= s.buttons != 0;
                });
                let pointer = pointer
                    .or_else(|| state(id, |s| s.last))
                    .unwrap_or_default();
                deliver(
                    id,
                    &ElementInput::PointerUp { button, pointer },
                    window,
                    app,
                );
                if ev.button == MouseButton::Left && ev.click_count == 2 {
                    send(id, &ElementInput::DoubleClick(pointer), window, app);
                }
                end_autoscroll(id);
            }
        }
        Some(PlatformInput::MouseMove(ev)) if locked_in(window).is_none() => {
            if ev.pressed_button.is_none() {
                for id in &here {
                    // Its release was lost.
                    if state(*id, |s| s.buttons != 0) == Some(true) {
                        cancel(*id, window, app);
                    }
                }
            }
            let to = pointed(window, ev.position, false).filter(is_here);
            enter(&here, to, ev.position, ev.modifiers, window, app);
            let Some(id) = to else { return };
            if let Some(pointer) = pointer_at(id, ev.position, ev.modifiers, window) {
                let moved = state(id, |s| std::mem::replace(&mut s.last, pointer) != pointer);
                if moved == Some(true) {
                    deliver(id, &ElementInput::PointerMove(pointer), window, app);
                }
            }
        }
        Some(PlatformInput::MouseExited(_)) => {
            let captured = pointer::captured_target(window).filter(is_here);
            enter(
                &here,
                captured,
                Point::default(),
                Modifiers::default(),
                window,
                app,
            );
        }
        Some(PlatformInput::LockedMotion(ev)) => {
            if let Some(id) = locked_in(window).filter(is_here) {
                deliver(
                    id,
                    &ElementInput::PointerDelta { delta: ev.delta },
                    window,
                    app,
                );
            }
        }
        Some(PlatformInput::Scroll(ev)) => {
            if pointer::picker_covers(window, ev.position) {
                return;
            }
            let to = crate::wheel_latch::target(ev, window, app)
                .or_else(|| pointer::topmost(window, ev.position))
                .filter(is_here);
            let delta = ev.delta.vn_event_pixels().map(|v| 0. - f32::from(v));
            let Some(id) = to.filter(|_| delta != Point::default()) else {
                return;
            };
            if let Some(pointer) = pointer_at(id, ev.position, ev.modifiers, window) {
                let event = ElementInput::Wheel {
                    delta,
                    precise: ev.delta.precise(),
                    pointer,
                };
                deliver(id, &event, window, app);
            }
        }
        Some(PlatformInput::Pinch(ev)) => {
            let ending = matches!(ev.phase, TouchPhase::Ended | TouchPhase::Cancelled);
            let under_way = here
                .iter()
                .copied()
                .find(|id| state(*id, |s| s.pinching) == Some(true));
            let to = under_way.or_else(|| {
                (!ending)
                    .then(|| pointer::topmost(window, ev.position).filter(is_here))
                    .flatten()
            });
            let Some(id) = to else { return };
            state(id, |s| s.pinching = !ending);
            let scale = 1. + ev.delta;
            let scale = if scale > 0. && scale.is_finite() {
                scale
            } else {
                1.
            };
            if let Some(center) = local(id, ev.position, window) {
                let event = ElementInput::Pinch {
                    center,
                    scale,
                    phase: ev.phase,
                    modifiers: ev.modifiers,
                };
                deliver(id, &event, window, app);
            }
        }
        _ => {}
    }
}

fn key(
    here: &[u32],
    down: bool,
    repeat: bool,
    stroke: &gpui::Keystroke,
    native: Option<&gpui::NativeKey>,
    window: &mut Window,
    app: &mut App,
) {
    let focused = here
        .iter()
        .find(|id| state(**id, |s| s.focused) == Some(true));
    let Some(id) = focused else { return };
    let (key, modifiers) = held(stroke, native);
    let event = ElementInput::Key {
        down,
        code: key.code,
        key: key.key,
        repeat,
        modifiers,
    };
    deliver(*id, &event, window, app);
}

/// The pointer is over `to` from now on, and over no other element.
fn enter(
    here: &[u32],
    to: Option<u32>,
    p: Point<Pixels>,
    modifiers: Modifiers,
    window: &mut Window,
    app: &mut App,
) {
    for id in here.iter().filter(|id| Some(**id) != to) {
        if state(*id, |s| std::mem::take(&mut s.over)) == Some(true) {
            send(*id, &ElementInput::PointerLeave, window, app);
        }
    }
    let Some(id) = to else { return };
    if state(id, |s| std::mem::replace(&mut s.over, true)) == Some(false) {
        if let Some(pointer) = pointer_at(id, p, modifiers, window) {
            send(id, &ElementInput::PointerEnter(pointer), window, app);
        }
    }
}

fn end_autoscroll(id: u32) {
    with(id, |i| {
        if !i.live.pointer.captured {
            i.live.autoscroll = None;
        }
    });
}

fn cancel(id: u32, window: &mut Window, app: &mut App) {
    let down = state(id, |s| {
        s.captured = false;
        std::mem::take(&mut s.buttons) != 0
    });
    if down == Some(true) {
        send(id, &ElementInput::PointerCancel, window, app);
    }
    end_autoscroll(id);
}

pub(super) fn capture(id: u32, live: &mut Live, window: &Window) {
    if live.pointer.buttons != 0 && !live.pointer.captured {
        live.pointer.captured = pointer::capture_pressed(id, window);
        if autoscrolls(live) {
            sk_runtime::frames::wake();
        }
    }
}

/// Whether frames are needed to move the content with a pointer at the edge.
pub(super) fn autoscrolls(live: &Live) -> bool {
    live.autoscroll.is_some() && live.pointer.captured
}

/// What focus, the capture and the window's activation changed since the last event or frame.
fn follow(here: &[u32], window: &mut Window, app: &mut App) {
    let active = window.is_window_active();
    let captured = pointer::captured_target(window);
    for &id in here {
        let focus = active && crate::render::holds_focus(id, window);
        let Some((focused, lost)) = state(id, |s| {
            let focused = std::mem::replace(&mut s.focused, focus) != focus;
            let left = std::mem::replace(&mut s.active, active) && !active;
            let lost = s.captured && captured != Some(id) || s.buttons != 0 && left;
            (focused, lost)
        }) else {
            continue;
        };
        if lost {
            cancel(id, window, app);
        }
        if focused {
            send(id, &ElementInput::Focus { gained: focus }, window, app);
        }
    }
}

/// Once a frame.
pub(super) fn sync(window: &mut Window, app: &mut App) {
    let here = ids_in(windows::key(window));
    follow(&here, window, app);
}

/// Does the lock hold the pointer in an element that hears its motion?
pub(crate) fn wants_motion(id: u32) -> bool {
    with(id, |_| ()).is_some()
}

pub(super) fn autoscroll(id: u32, elapsed: Duration, window: &mut Window, app: &mut App) {
    let Some((margin, size, pointer)) = with(id, |i| {
        let margin = i.live.autoscroll.filter(|_| i.live.pointer.captured)?;
        i.live.last_frame = Some(Instant::now());
        Some((margin, i.kept.place.size, i.live.pointer.last))
    })
    .flatten() else {
        return;
    };
    let along = |at: f32, length: f32| {
        // Both edges of a narrow box cannot pull at once.
        let margin = margin.clamp(1., (length / 2.).max(1.));
        let past = (at - (length - margin)).max(0.) + (at - margin).min(0.);
        (past / margin).clamp(-AUTOSCROLL_MOST, AUTOSCROLL_MOST) * AUTOSCROLL
    };
    let speed = point(
        along(pointer.position.x, size.0),
        along(pointer.position.y, size.1),
    );
    if speed != Point::default() {
        let event = ElementInput::Autoscroll {
            speed,
            elapsed,
            pointer,
        };
        send(id, &event, window, app);
    }
}
