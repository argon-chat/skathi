//! Touch contacts as `pointerType: "touch"` pointers and as TouchEvents. The primary contact
//! drives gpui's mouse, carrying its own packet; every other contact is hit-tested, captured and
//! delivered here. A tap of the primary contact ends with the compatibility mouse events, after
//! its `touchend`.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui::{
    App, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, PenSample,
    Pixels, PlatformInput, Point, TouchEvent, TouchId, TouchPhase, Window,
};

use crate::render::{js_wave_app, mouse_payload};
use crate::{pointer, tree, windows, EventPayload};

/// `pointerId`s for touch contacts: after the mouse's (1) and the pen's (2), one per contact,
/// never two alive at once.
const FIRST_ID: u32 = 3;
const LAST_ID: u32 = 1 << 20;

/// How far a finger may wander and still tap, in CSS px (Chromium's touch slop).
const TAP_SLOP: f32 = 15.0;

thread_local! {
    static NEXT_ID: Cell<u32> = const { Cell::new(FIRST_ID) };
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
    /// Its `touchmove`s may be cancelled; not once a host gesture has taken it over.
    moves_cancelable: bool,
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
}

impl TouchState {
    pub(crate) fn take_release(&mut self) -> Option<Release> {
        self.release.take()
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
        time: Some(Instant::now()),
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
        let c = w.touch.contacts.iter().find(|c| c.primary);
        let interrupted = c.map(|c| (c.id, c.pointer_id, c.sample));
        if let Some((_, pointer_id, sample)) = interrupted {
            w.touch.mouse = Some((pointer_id, sample));
        }
        (interrupted, compat)
    });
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
    match ev.phase {
        TouchPhase::Started => {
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
            fire(tree::EV_TOUCHSTART, &[ev.id], None, window, cx);
        }
        TouchPhase::Moved => {
            let sample = sample_of(ev);
            let primary = windows::here(window, |w| {
                let pointer_id = w.touch.get(ev.id).map(|c| {
                    c.sample = sample;
                    c.force = ev.force;
                    c.orientation = ev.orientation;
                    c.pending = !c.primary;
                    c.unreported_move = true;
                    if beyond_slop(c.start, sample.position) {
                        c.tap = false;
                    }
                    (c.pointer_id, c.primary)
                });
                match pointer_id {
                    Some((pointer_id, true)) => {
                        w.touch.mouse = Some((pointer_id, sample));
                        Some(true)
                    }
                    Some((_, false)) => Some(false),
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
    match primary {
        Some(true) => primary_end(id, cancelled, window, cx),
        Some(false) => secondary_end(id, cancelled, window, cx),
        None => {}
    }
}

/// Whether the page cancelled contact `id`'s `touchstart` or a cancelable `touchmove`: a touch
/// gesture of the host's (scrolling, zooming) must then leave it alone.
#[allow(dead_code)]
pub(crate) fn page_prevented(window: &Window, id: TouchId) -> bool {
    windows::here(window, |w| w.touch.get(id).is_some_and(|c| c.prevented))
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
    let (interval, slop) = double_tap(window.scale_factor());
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
    pointer::hover_now(window, cx, position, true, &packet);
    let target = pointer::target_at(window, position);
    windows::here(window, |w| {
        if let Some(c) = w.touch.get(id) {
            c.target = target;
        }
    });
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
        }
    });
}

fn primary_end(id: TouchId, cancelled: bool, window: &mut Window, cx: &mut App) {
    let Some(contact) = windows::here(window, |w| w.touch.finish(id)) else {
        return;
    };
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
    }
    // Sent even when cancelled, so gpui ends its press; the wave it opens fires nothing then.
    synthesize(window, cx, |modifiers| {
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: contact.taps,
        })
    });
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
    windows::here(window, |w| w.touch.synthesizing = true);
    window.dispatch_event(input, cx);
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
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some((pointer_id, sample)) = windows::here(window, |w| {
        w.touch.get(id).map(|c| (c.pointer_id, c.sample))
    }) else {
        return true;
    };
    let payload = mouse_payload(sample.position, button, &window.modifiers());
    let packet = crate::pen::touch_packet(pointer_id, false, &sample);
    js_wave_app(window, cx, || {
        crate::pen::arm_packet(packet);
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
    send(id, target, tree::EV_MOUSEDOWN, 0.0, window, cx);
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
        crate::pointer_at_next_dispatch(
            f64::from(position.x - from.x),
            f64::from(position.y - from.y),
        );
        send(id, target, tree::EV_MOUSEMOVE, 0.0, window, cx);
    }
}

fn secondary_end(id: TouchId, cancelled: bool, window: &mut Window, cx: &mut App) {
    if !cancelled && windows::here(window, |w| w.touch.get(id).is_some_and(|c| c.pending)) {
        secondary_move(id, window, cx);
    }
    if let Some((target, _, _)) = secondary_target(window, id) {
        if cancelled {
            send(id, target, tree::EV_POINTERCANCEL, -1.0, window, cx);
        } else {
            send(id, target, tree::EV_MOUSEUP, 0.0, window, cx);
        }
    }
    boundary(id, Vec::new(), -1.0, window, cx);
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
            tree::EV_TOUCHMOVE => event.moves_cancelable,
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
                }
            }
        });
        if mouse {
            pointer::capture_mouse(node, false);
        }
        return true;
    }
    let k = windows::window_of_node(node);
    let primary = windows::peek(k, |w| {
        w.touch
            .contacts
            .iter()
            .find(|c| c.pointer_id == pointer_id)
            .map(|c| c.primary)
    })
    .flatten();
    match primary {
        Some(true) => pointer::capture_mouse(node, true),
        Some(false) if pointer::capturable_in(k, node) => {
            windows::of(k, |w| {
                if let Some(c) = w
                    .touch
                    .contacts
                    .iter_mut()
                    .find(|c| c.pointer_id == pointer_id)
                {
                    c.capture = Some(node);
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

    #[test]
    fn the_contact_ellipse_turns_less_than_a_quarter() {
        assert_eq!(ellipse(0.0, 0.0, None), (0.0, 0.0, 0.0));
        assert_eq!(ellipse(20.0, 10.0, Some(30.0)), (10.0, 5.0, 30.0));
        assert_eq!(ellipse(20.0, 10.0, Some(120.0)), (5.0, 10.0, 30.0));
        assert_eq!(ellipse(20.0, 10.0, Some(200.0)), (10.0, 5.0, 20.0));
    }
}
