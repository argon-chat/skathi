//! A named surface's input for the program that draws it ([`SurfaceHandle::on_input`]): the
//! window's events are read as they arrive ([`tap`]), ahead of the page, and what an element holds
//! down is let go of whenever it stops hearing about it ([`sync`]).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use gpui::{
    App, KeyDownEvent, KeyUpEvent, Modifiers, MouseButton, MouseUpEvent, NativeKey, NativeKeyCode,
    NavigationDirection, Pixels, PlatformInput, Point, ScrollDelta, SharedString,
    TransformationMatrix, Window,
};

use super::key_code::KeyCode;
use super::{feedback, lock, monotonic_ns, node, Shared, SurfaceHandle};
use crate::keyboard::{self, Keyboard};
use crate::tree::{self, Tree};
use crate::windows::{self, WinKey};
use crate::{pointer, pointer_lock, render};

/// One input event of a surface's element.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceInput {
    /// When it happened, in [`monotonic_ns`]'s clock, which times frames too: the time the system
    /// stamped on the event, or when Skathi saw it where the system gives none. Never decreases.
    pub time_ns: u64,
    /// The frame of this surface that was on the element's window at `time_ns`, by the id its
    /// present returned; `None` before the first one was shown, and after a
    /// [`SurfaceHandle::clear`] until the next.
    pub shown_frame: Option<u64>,
    pub event: InputEvent,
}

/// What happened ([`SurfaceInput`]). Positions are physical pixels from the element's content box's
/// top left corner, before its CSS transform.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum InputEvent {
    /// A key, while the surface has the keyboard.
    Key {
        down: bool,
        code: KeyCode,
        /// What the key means in the current layout: the DOM's `KeyboardEvent.key`.
        key: SharedString,
        repeat: bool,
        modifiers: Modifiers,
    },
    /// Not sent while the pointer is locked: [`Self::PointerDelta`] is.
    PointerMove {
        position: Point<f32>,
        modifiers: Modifiers,
    },
    /// `button` is the DOM's: 0 primary, 1 middle, 2 secondary, 3 back, 4 forward.
    PointerButton {
        down: bool,
        button: u8,
        position: Point<f32>,
        modifiers: Modifiers,
    },
    /// The device's own motion while the pointer is locked to the element, once per report: its
    /// counts without acceleration, or physical pixels where the system only has the cursor's.
    PointerDelta { dx: f32, dy: f32 },
    /// Positive `dx` and `dy` scroll right and down, as the DOM's do.
    Wheel {
        dx: f32,
        dy: f32,
        unit: WheelUnit,
        modifiers: Modifiers,
    },
    /// The surface gained or lost the keyboard: it has it while the element is focused in the
    /// active window. `scope` is which of the two changed.
    Focus { gained: bool, scope: FocusScope },
    /// The pointer was locked to the element, or let go.
    PointerLock { granted: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusScope {
    /// Focus moved to or from the element.
    Element,
    /// The window was activated or deactivated.
    Window,
}

/// What [`InputEvent::Wheel`] counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelUnit {
    /// Lines, as the system's wheel setting makes them of a notch.
    Line,
    /// Physical pixels.
    Pixel,
}

type Callback = Arc<Mutex<Box<dyn FnMut(&SurfaceInput) + Send>>>;

struct Registration {
    id: u64,
    callback: Callback,
    /// It knows whether the surface has focus and the lock, and what is down.
    told: bool,
}

#[derive(Default)]
pub(super) struct Inputs {
    list: Vec<Registration>,
    /// Counts the times `list` stopped being empty: what was tracked before is out of date.
    epoch: u64,
}

static REGISTERED: AtomicUsize = AtomicUsize::new(0);
static UNTOLD: AtomicBool = AtomicBool::new(false);

impl Inputs {
    pub(super) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

impl SurfaceHandle {
    /// Calls `f` with the input of the elements showing this surface, until the returned guard
    /// drops. `f` runs on the UI thread, in the order the window received the events, before the
    /// page hears the same event; the UI waits for it, so only queue the event for a thread of
    /// your own. Several registrations each hear every event, in the order they were made. Nothing
    /// is withheld from the page, nor, after a `preventDefault()`, from `f`.
    ///
    /// Every key and button that went down comes up: when focus or the pointer lock goes, or the
    /// element does, `f` hears the releases first, and not again when the user lets go. Where the
    /// surface already has focus, the pointer lock or something held down, `f` is told so before
    /// anything else.
    pub fn on_input(&self, f: impl FnMut(&SurfaceInput) + Send + 'static) -> InputWatch {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.state();
            let mut inputs = lock(&self.shared.inputs);
            if inputs.list.is_empty() {
                inputs.epoch += 1;
            }
            inputs.list.push(Registration {
                id,
                callback: Arc::new(Mutex::new(Box::new(f))),
                told: false,
            });
            drop(inputs);
            st.watch(&self.shared);
            let (key, frame) = (st.key, st.frame_id);
            feedback::with(|t| t.listen(key, Some(frame)));
        }
        REGISTERED.fetch_add(1, Ordering::Release);
        UNTOLD.store(true, Ordering::Release);
        sk_runtime::frames::wake();
        InputWatch {
            shared: Arc::downgrade(&self.shared),
            id,
        }
    }

    /// The epoch of its registrations, while there are any.
    pub(super) fn input_epoch(&self) -> Option<u64> {
        let inputs = lock(&self.shared.inputs);
        (!inputs.list.is_empty()).then_some(inputs.epoch)
    }
}

/// Ends an [`SurfaceHandle::on_input`] registration when dropped; its callback may drop it too.
#[must_use = "dropping the guard ends the registration"]
pub struct InputWatch {
    shared: Weak<Shared>,
    id: u64,
}

impl Drop for InputWatch {
    fn drop(&mut self) {
        let removed = self.shared.upgrade().and_then(|shared| {
            let mut st = lock(&shared.state);
            let mut inputs = lock(&shared.inputs);
            let at = inputs.list.iter().position(|r| r.id == self.id)?;
            let removed = inputs.list.remove(at);
            let last = inputs.list.is_empty();
            drop(inputs);
            if last {
                let key = st.key;
                feedback::with(|t| t.listen(key, None));
                st.unwatch(&shared);
            }
            Some(removed)
        });
        REGISTERED.fetch_sub(1, Ordering::Release);
        // Unlocked: the callback may own a watch of the same surface.
        drop(removed);
    }
}

fn registered() -> bool {
    REGISTERED.load(Ordering::Acquire) != 0
}

struct Delivery {
    surface: SurfaceHandle,
    input: SurfaceInput,
    /// For this registration alone.
    only: Option<u64>,
}

thread_local! {
    static QUEUE: RefCell<VecDeque<Delivery>> = const { RefCell::new(VecDeque::new()) };
    static DELIVERING: Cell<bool> = const { Cell::new(false) };
}

/// Calls the callbacks. One that causes more input has it delivered after its own event.
fn deliver(batch: impl IntoIterator<Item = Delivery>) {
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            DELIVERING.set(false);
        }
    }
    QUEUE.with_borrow_mut(|q| q.extend(batch));
    if DELIVERING.replace(true) {
        return;
    }
    let _done = Done;
    while let Some(delivery) = QUEUE.with_borrow_mut(VecDeque::pop_front) {
        let inputs = &delivery.surface.shared.inputs;
        let callbacks: Vec<(u64, Callback)> = lock(inputs)
            .list
            .iter()
            .filter(|r| r.told && delivery.only.is_none_or(|id| id == r.id))
            .map(|r| (r.id, r.callback.clone()))
            .collect();
        for (id, callback) in callbacks {
            if lock(inputs).list.iter().any(|r| r.id == id) {
                (lock(&callback))(&delivery.input);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum KeyId {
    Position(NativeKeyCode),
    Name(String),
}

pub(crate) struct HeldKey {
    id: KeyId,
    pub(crate) code: KeyCode,
    pub(crate) key: SharedString,
}

/// What the callbacks were told about one element.
#[derive(Default)]
struct Told {
    focused: bool,
    locked: bool,
    keys: Vec<HeldKey>,
    /// PrintScreen went down, and its real release has not come.
    print_down: bool,
    buttons: Vec<u8>,
    /// Where the pointer last was.
    at: Option<Point<f32>>,
}

impl Told {
    fn key_down(&mut self, key: HeldKey, repeat: bool, m: Modifiers, out: &mut Vec<InputEvent>) {
        let held = self.keys.iter().position(|k| k.id == key.id);
        if repeat && held.is_none() {
            return;
        }
        if !repeat {
            // Its release was lost.
            if let Some(at) = held {
                out.push(key_event(false, false, &self.keys.remove(at), m));
            }
        }
        out.push(key_event(true, repeat, &key, m));
        if !repeat {
            self.print_down |= key.code == KeyCode::PrintScreen;
            self.keys.push(key);
        }
    }

    fn key_up(&mut self, key: HeldKey, m: Modifiers, out: &mut Vec<InputEvent>) {
        // Windows keeps PrintScreen's press to itself.
        if cfg!(windows)
            && key.code == KeyCode::PrintScreen
            && !std::mem::take(&mut self.print_down)
        {
            out.push(key_event(true, false, &key, m));
            out.push(key_event(false, false, &key, m));
            return;
        }
        let held = self.keys.iter().position(|k| k.id == key.id);
        if let Some(at) = held {
            self.keys.remove(at);
            out.push(key_event(false, false, &key, m));
        }
        // Of two Shifts held, Windows sends a key-up only for the one let go last.
        if cfg!(windows) && is_shift(key.code) && !m.shift {
            self.release_keys(is_shift, m, out);
        }
        let meta = matches!(key.code, KeyCode::MetaLeft | KeyCode::MetaRight);
        // AppKit sends no key-up for a key let go while Command is held.
        if cfg!(target_os = "macos") && held.is_some() && meta && !m.platform {
            self.release_keys(|code| !is_modifier(code), m, out);
        }
    }

    fn release_keys(
        &mut self,
        which: impl Fn(KeyCode) -> bool,
        m: Modifiers,
        out: &mut Vec<InputEvent>,
    ) {
        for key in std::mem::take(&mut self.keys) {
            if which(key.code) {
                out.push(key_event(false, false, &key, m));
            } else {
                self.keys.push(key);
            }
        }
    }

    fn button_down(&mut self, button: u8, at: Point<f32>, m: Modifiers, out: &mut Vec<InputEvent>) {
        self.button_up(button, Some(at), m, out);
        self.at = Some(at);
        self.buttons.push(button);
        out.push(InputEvent::PointerButton {
            down: true,
            button,
            position: at,
            modifiers: m,
        });
    }

    fn button_up(
        &mut self,
        button: u8,
        at: Option<Point<f32>>,
        m: Modifiers,
        out: &mut Vec<InputEvent>,
    ) {
        let Some(held) = self.buttons.iter().position(|&b| b == button) else {
            return;
        };
        self.buttons.remove(held);
        self.at = at.or(self.at);
        out.push(InputEvent::PointerButton {
            down: false,
            button,
            position: self.at.unwrap_or_default(),
            modifiers: m,
        });
    }

    fn moved(&mut self, at: Point<f32>, m: Modifiers, out: &mut Vec<InputEvent>) {
        if self.at.replace(at) != Some(at) {
            out.push(InputEvent::PointerMove {
                position: at,
                modifiers: m,
            });
        }
    }

    fn release(&mut self, m: Modifiers, out: &mut Vec<InputEvent>) {
        self.release_keys(|_| true, m, out);
        for button in self.buttons.clone() {
            self.button_up(button, None, m, out);
        }
    }

    /// Tells what the element lost. `active`: its window has the keyboard.
    fn lose(
        &mut self,
        focused: bool,
        locked: bool,
        active: bool,
        scope: FocusScope,
        m: Modifiers,
        out: &mut Vec<InputEvent>,
    ) {
        let blurred = self.focused && !focused;
        let unlocked = self.locked && !locked;
        if blurred || unlocked || !active {
            self.release(m, out);
        }
        if unlocked {
            self.locked = false;
            out.push(InputEvent::PointerLock { granted: false });
        }
        if blurred {
            self.focused = false;
            self.print_down = false;
            out.push(InputEvent::Focus {
                gained: false,
                scope,
            });
        }
    }

    fn gain(&mut self, focused: bool, locked: bool, scope: FocusScope, out: &mut Vec<InputEvent>) {
        if focused && !self.focused {
            self.focused = true;
            out.push(InputEvent::Focus {
                gained: true,
                scope,
            });
        }
        if locked && !self.locked {
            self.locked = true;
            out.push(InputEvent::PointerLock { granted: true });
        }
    }

    /// All of it, for a registration that has heard nothing.
    fn retell(&self, m: Modifiers) -> Vec<InputEvent> {
        let mut out = Vec::new();
        Told::default().gain(self.focused, self.locked, FocusScope::Element, &mut out);
        out.extend(self.keys.iter().map(|key| key_event(true, false, key, m)));
        out.extend(
            self.buttons
                .iter()
                .map(|&button| InputEvent::PointerButton {
                    down: true,
                    button,
                    position: self.at.unwrap_or_default(),
                    modifiers: m,
                }),
        );
        out
    }
}

fn key_event(down: bool, repeat: bool, key: &HeldKey, modifiers: Modifiers) -> InputEvent {
    InputEvent::Key {
        down,
        code: key.code,
        key: key.key.clone(),
        repeat,
        modifiers,
    }
}

fn is_shift(code: KeyCode) -> bool {
    matches!(code, KeyCode::ShiftLeft | KeyCode::ShiftRight)
}

fn is_modifier(code: KeyCode) -> bool {
    use KeyCode::*;
    matches!(
        code,
        ShiftLeft
            | ShiftRight
            | ControlLeft
            | ControlRight
            | AltLeft
            | AltRight
            | MetaLeft
            | MetaRight
    )
}

struct Element {
    surface: SurfaceHandle,
    epoch: u64,
    window: WinKey,
    told: Told,
}

#[derive(Clone, Copy)]
struct Keyed {
    active: bool,
    keyboard: bool,
}

impl Keyed {
    /// Follows the window's activation. A key it was sent while inactive (devtools do) counts as
    /// having the keyboard until the activation changes.
    fn follow(&mut self, active: bool, key: bool) {
        if self.active != active {
            *self = Keyed {
                active,
                keyboard: active,
            };
        }
        self.keyboard |= key;
    }
}

#[derive(Default)]
struct State {
    elements: HashMap<u32, Element>,
    windows: HashMap<WinKey, Keyed>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static LAST: Cell<u64> = const { Cell::new(0) };
}

struct Batch {
    time_ns: u64,
    list: Vec<Delivery>,
}

impl Batch {
    fn at(time_ns: u64) -> Self {
        Self {
            time_ns,
            list: Vec::new(),
        }
    }

    fn add(&mut self, window: WinKey, surface: &SurfaceHandle, events: Vec<InputEvent>) {
        self.add_for(window, surface, events, None);
    }

    fn add_for(
        &mut self,
        window: WinKey,
        surface: &SurfaceHandle,
        events: Vec<InputEvent>,
        only: Option<u64>,
    ) {
        if events.is_empty() {
            return;
        }
        let time_ns = LAST.get().max(self.time_ns);
        LAST.set(time_ns);
        let shown_frame = node::known_present_key(window)
            .and_then(|key| feedback::on_screen(key, feedback::key(&surface.shared), time_ns));
        self.list.extend(events.into_iter().map(|event| Delivery {
            surface: surface.clone(),
            input: SurfaceInput {
                time_ns,
                shown_frame,
                event,
            },
            only,
        }));
    }
}

/// Every event of `window` before the page hears it; `None` when it was activated or deactivated.
pub(crate) fn tap(input: Option<&PlatformInput>, window: &mut Window, cx: &mut App) {
    if !registered() {
        return;
    }
    let mut batch = Batch::at(event_time(input, window));
    let key = matches!(input, Some(PlatformInput::KeyDown(_)));
    follow(window, key, &mut batch);
    match input {
        Some(PlatformInput::KeyDown(ev)) => key_down(ev, window, &mut batch),
        Some(PlatformInput::KeyUp(ev)) => key_up(ev, window, &mut batch),
        Some(PlatformInput::MouseDown(ev)) => {
            let to = pointed(window, ev.position, true);
            let button = dom_button(ev.button);
            each_in(window, &mut batch, |id, told, out| {
                if Some(id) != to {
                    // Its release was lost.
                    told.button_up(button, None, ev.modifiers, out);
                }
            });
            with(to, window, &mut batch, |id, told, out| {
                let at = local(id, ev.position, window).or(told.at);
                told.button_down(button, at.unwrap_or_default(), ev.modifiers, out);
            });
        }
        Some(PlatformInput::MouseUp(ev)) => button_up(ev, window, &mut batch),
        Some(PlatformInput::MouseMove(ev)) if locked_in(window).is_none() => {
            let to = pointed(window, ev.position, false);
            with(to, window, &mut batch, |id, told, out| {
                if let Some(at) = local(id, ev.position, window) {
                    told.moved(at, ev.modifiers, out);
                }
            });
        }
        Some(PlatformInput::LockedMotion(ev)) if ev.delta != Point::default() => {
            let to = locked_in(window);
            with(to, window, &mut batch, |_, _, out| {
                out.push(InputEvent::PointerDelta {
                    dx: ev.delta.x,
                    dy: ev.delta.y,
                });
            });
        }
        Some(PlatformInput::Scroll(ev)) => {
            let to = locked_in(window).or_else(|| {
                if pointer::picker_covers(window, ev.position) {
                    return None;
                }
                crate::wheel_latch::target(ev, window, cx)
                    .or_else(|| pointer::topmost(window, ev.position))
            });
            let (delta, unit) = match ev.delta {
                ScrollDelta::Lines(lines) => (lines, WheelUnit::Line),
                ScrollDelta::Pixels(pixels) => {
                    let scale = window.scale_factor();
                    (pixels.map(|v| f32::from(v) * scale), WheelUnit::Pixel)
                }
            };
            if delta != Point::default() {
                with(to, window, &mut batch, |_, _, out| {
                    out.push(InputEvent::Wheel {
                        dx: 0.0 - delta.x,
                        dy: 0.0 - delta.y,
                        unit,
                        modifiers: ev.modifiers,
                    });
                });
            }
        }
        _ => {}
    }
    deliver(batch.list);
}

/// Tells what focus, the pointer lock, the window's activation and the tree changed. Before the
/// page hears of any of them, and once a frame.
pub(crate) fn sync(window: &Window) {
    if !registered() {
        STATE.with_borrow_mut(|s| s.elements.clear());
        let motion = locked_in(window).is_some_and(crate::element::wants_motion);
        window.vn_want_locked_motion(motion);
        return;
    }
    let mut batch = Batch::at(monotonic_ns());
    follow(window, false, &mut batch);
    deliver(batch.list);
}

fn follow(window: &Window, key: bool, batch: &mut Batch) {
    let here = windows::key(window);
    let m = window.modifiers();
    let lock = locked_in(window);
    let shown = node::listened(here);
    STATE.with_borrow_mut(|s| {
        s.elements
            .retain(|_, e| e.surface.input_epoch() == Some(e.epoch));
        // First, so that it hears the downs of what is let go of next.
        tell_new(s, m, batch);
        drop_gone(s, m, batch);
        let active = window.is_window_active();
        let keyed = s.windows.entry(here).or_insert(Keyed {
            active,
            keyboard: active,
        });
        let had = keyed.keyboard;
        keyed.follow(active, key);
        let keyboard = keyed.keyboard;
        let scope = if had == keyboard {
            FocusScope::Element
        } else {
            FocusScope::Window
        };
        let focused = |id: u32| keyboard && render::holds_focus(id, window);
        for (&id, e) in s.elements.iter_mut().filter(|(_, e)| e.window == here) {
            let mut out = Vec::new();
            let locked = lock == Some(id);
            e.told.lose(
                focused(id),
                locked,
                keyboard || had == keyboard,
                scope,
                m,
                &mut out,
            );
            batch.add(e.window, &e.surface, out);
        }
        for (id, surface) in shown {
            let (focused, locked) = (focused(id), lock == Some(id));
            if !(focused || locked) || !tree::read_tree(|t| stands(t, id, surface.name(), here)) {
                continue;
            }
            let Some(e) = element(s, id, surface, here) else {
                continue;
            };
            let mut out = Vec::new();
            e.told.gain(focused, locked, scope, &mut out);
            batch.add(e.window, &e.surface, out);
        }
        let motion =
            lock.is_some_and(|id| s.elements.contains_key(&id) || crate::element::wants_motion(id));
        window.vn_want_locked_motion(motion);
    });
}

/// Elements that left the document or their window, or are `display: none`, let go of everything.
fn drop_gone(s: &mut State, m: Modifiers, batch: &mut Batch) {
    let gone: Vec<u32> = tree::read_tree(|t| {
        s.elements
            .iter()
            .filter(|&(&id, ref e)| !stands(t, id, e.surface.name(), e.window))
            .map(|(&id, _)| id)
            .collect()
    });
    for id in gone {
        forget(s, id, m, batch);
    }
}

/// Is `id` still a rendered element of `window` that shows the surface `name`?
fn stands(t: &Tree, id: u32, name: &str, window: WinKey) -> bool {
    t.connected(id)
        && t.node(id).is_some_and(|n| t.name(n.tag) == "sk-surface")
        && t.prop(id, "name").unwrap_or("").trim() == name
        && !render::in_display_none(t, id)
        && windows::window_of_node_in(t, id) == window
}

pub(crate) fn locked_in(window: &Window) -> Option<u32> {
    pointer_lock::target_in(window).filter(|_| window.vn_pointer_locked())
}

fn forget(s: &mut State, id: u32, m: Modifiers, batch: &mut Batch) {
    let Some(mut e) = s.elements.remove(&id) else {
        return;
    };
    if e.surface.input_epoch() != Some(e.epoch) {
        return;
    }
    let mut out = Vec::new();
    e.told
        .lose(false, false, false, FocusScope::Element, m, &mut out);
    batch.add(e.window, &e.surface, out);
}

/// A registration made after others is told what they already know.
fn tell_new(s: &State, m: Modifiers, batch: &mut Batch) {
    if !UNTOLD.swap(false, Ordering::AcqRel) {
        return;
    }
    for surface in super::all() {
        let new: Vec<u64> = lock(&surface.shared.inputs)
            .list
            .iter_mut()
            .filter(|r| !r.told)
            .map(|r| {
                r.told = true;
                r.id
            })
            .collect();
        for id in new {
            let same = |e: &&Element| Arc::ptr_eq(&e.surface.shared, &surface.shared);
            for e in s.elements.values().filter(same) {
                batch.add_for(e.window, &surface, e.told.retell(m), Some(id));
            }
        }
    }
}

fn element(s: &mut State, id: u32, surface: SurfaceHandle, window: WinKey) -> Option<&mut Element> {
    let epoch = surface.input_epoch()?;
    Some(s.elements.entry(id).or_insert_with(|| Element {
        surface,
        epoch,
        window,
        told: Told::default(),
    }))
}

/// Runs `f` on element `id`, when it shows a surface somebody listens to.
fn with(
    id: Option<u32>,
    window: &Window,
    batch: &mut Batch,
    f: impl FnOnce(u32, &mut Told, &mut Vec<InputEvent>),
) {
    let Some((id, surface)) = id.and_then(|id| Some((id, node::shown_by(id)?))) else {
        return;
    };
    STATE.with_borrow_mut(|s| {
        if let Some(e) = element(s, id, surface, windows::key(window)) {
            let mut out = Vec::new();
            f(id, &mut e.told, &mut out);
            batch.add(e.window, &e.surface, out);
        }
    });
}

fn each_in(
    window: &Window,
    batch: &mut Batch,
    mut f: impl FnMut(u32, &mut Told, &mut Vec<InputEvent>),
) {
    let here = windows::key(window);
    STATE.with_borrow_mut(|s| {
        for (&id, e) in s.elements.iter_mut().filter(|(_, e)| e.window == here) {
            let mut out = Vec::new();
            f(id, &mut e.told, &mut out);
            batch.add(e.window, &e.surface, out);
        }
    });
}

fn key_down(ev: &KeyDownEvent, window: &Window, batch: &mut Batch) {
    each_in(window, batch, |_, told, out| {
        if told.focused {
            let (key, m) = held(&ev.keystroke, ev.native.as_ref());
            told.key_down(key, ev.is_held, m, out);
        }
    });
}

fn key_up(ev: &KeyUpEvent, window: &Window, batch: &mut Batch) {
    each_in(window, batch, |_, told, out| {
        if told.focused {
            let (key, m) = held(&ev.keystroke, ev.native.as_ref());
            told.key_up(key, m, out);
        }
    });
}

pub(crate) fn held(stroke: &gpui::Keystroke, native: Option<&NativeKey>) -> (HeldKey, Modifiers) {
    let position = native.and_then(keyboard::position);
    let id = match native {
        Some(n) if position.is_some() => KeyId::Position(n.code),
        _ => KeyId::Name(stroke.key.clone()),
    };
    let (key, modifiers) = Keyboard::new(stroke, native, false).into_key();
    let held = HeldKey {
        id,
        code: KeyCode::of(position),
        key: key.into(),
    };
    (held, modifiers)
}

/// A release goes to whoever has the button down, wherever the pointer is.
fn button_up(ev: &MouseUpEvent, window: &Window, batch: &mut Batch) {
    // Nobody let go: the position is no place.
    let cancelled = ev.click_count == 0 || window.vn_press_cancelled();
    each_in(window, batch, |id, told, out| {
        let at = (!cancelled)
            .then(|| local(id, ev.position, window))
            .flatten();
        told.button_up(dom_button(ev.button), at, ev.modifiers, out);
    });
}

pub(crate) fn dom_button(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Navigate(NavigationDirection::Back) => 3,
        MouseButton::Navigate(NavigationDirection::Forward) => 4,
    }
}

/// The element a mouse event at `p` is for.
pub(crate) fn pointed(window: &Window, p: Point<Pixels>, press: bool) -> Option<u32> {
    pointer::routed_target(window).or_else(|| {
        // A press outside an open picker closes it and does nothing else.
        let taken = press && pointer::picker_open(window);
        (!taken && !pointer::picker_covers(window, p))
            .then(|| pointer::topmost(window, p))
            .flatten()
    })
}

fn local(id: u32, p: Point<Pixels>, window: &Window) -> Option<Point<f32>> {
    let hitbox = render::pick_hitbox(window, id)?;
    let origin = hitbox.bounds.origin + node::inset(id);
    in_box(p, origin, hitbox.transformation, window.scale_factor())
}

/// The window's `p` from an untransformed `origin`, physical pixels; `None` under `scale(0)`.
pub(crate) fn in_box(
    p: Point<Pixels>,
    origin: Point<Pixels>,
    transform: TransformationMatrix,
    scale: f32,
) -> Option<Point<f32>> {
    let p = p.map(|v| v * scale);
    let p = if transform.is_unit() {
        p
    } else {
        transform.inverse()?.apply(p)
    };
    Some((p - origin.map(|v| v * scale)).map(f32::from))
}

pub(crate) fn event_time(input: Option<&PlatformInput>, window: &Window) -> u64 {
    let pointer = matches!(
        input,
        Some(PlatformInput::MouseDown(_) | PlatformInput::MouseUp(_) | PlatformInput::MouseMove(_))
    );
    let contact = if !pointer {
        None
    } else if window.vn_touch_mouse() {
        crate::touch::stamped()
    } else {
        window.vn_pen().and_then(|pen| pen.sample.time)
    };
    let at = contact.or_else(|| window.vn_input_time());
    let age = at.map_or(0, |at: Instant| at.elapsed().as_nanos() as u64);
    monotonic_ns().saturating_sub(age)
}

/// The nodes that are not `live` were freed.
pub(crate) fn gc(live: impl Fn(u32) -> bool) {
    drop_where(|id, _| !live(id));
}

pub(crate) fn window_closed(window: WinKey) {
    drop_where(|_, e| e.window == window);
    STATE.with_borrow_mut(|s| s.windows.remove(&window));
}

/// The document went away.
pub(crate) fn navigated() {
    drop_where(|_, _| true);
}

fn drop_where(gone: impl Fn(u32, &Element) -> bool) {
    let batch = STATE.with_borrow_mut(|s| {
        let ids: Vec<u32> = s
            .elements
            .iter()
            .filter(|&(&id, ref e)| gone(id, e))
            .map(|(&id, _)| id)
            .collect();
        if ids.is_empty() {
            return Vec::new();
        }
        let mut batch = Batch::at(monotonic_ns());
        for id in ids {
            forget(s, id, Modifiers::default(), &mut batch);
        }
        batch.list
    });
    deliver(batch);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn key(name: &str) -> HeldKey {
        HeldKey {
            id: KeyId::Name(name.into()),
            code: KeyCode::Unidentified,
            key: name.to_string().into(),
        }
    }

    fn tell(events: &[InputEvent]) -> Vec<String> {
        events
            .iter()
            .map(|event| match event {
                InputEvent::Key { down, key, .. } => format!("{key} {down}"),
                InputEvent::PointerButton { down, button, .. } => format!("{button} {down}"),
                InputEvent::Focus { gained, scope } => format!("focus {gained} {scope:?}"),
                InputEvent::PointerLock { granted } => format!("lock {granted}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// Focused and locked, with a key and a button down.
    fn holding() -> Told {
        let (mut told, m, mut out) = (Told::default(), Modifiers::default(), Vec::new());
        told.gain(true, true, FocusScope::Element, &mut out);
        told.key_down(key("w"), false, m, &mut out);
        told.button_down(2, point(3., 4.), m, &mut out);
        told
    }

    #[test]
    fn whatever_is_lost_everything_down_comes_up_first_and_once() {
        use FocusScope::{Element, Window};
        let m = Modifiers::default();
        for (focused, locked, active, scope, want) in [
            (false, true, true, Element, &["focus false Element"][..]),
            (
                false,
                false,
                false,
                Window,
                &["lock false", "focus false Window"],
            ),
            (true, false, true, Element, &["lock false"]),
            (
                false,
                false,
                true,
                Element,
                &["lock false", "focus false Element"],
            ),
        ] {
            let (mut told, mut out) = (holding(), Vec::new());
            told.lose(focused, locked, active, scope, m, &mut out);
            assert_eq!(tell(&out[..2]), ["w false", "2 false"]);
            assert_eq!(tell(&out[2..]), want);

            out.clear();
            told.key_up(key("w"), m, &mut out);
            told.button_up(2, None, m, &mut out);
            told.lose(focused, locked, active, scope, m, &mut out);
            assert!(out.is_empty(), "told again: {:?}", tell(&out));
        }
    }

    #[test]
    fn a_window_without_focus_lets_go_of_a_press_too() {
        let (mut told, m, mut out) = (Told::default(), Modifiers::default(), Vec::new());
        told.button_down(0, point(3., 4.), m, &mut out);
        out.clear();
        told.lose(false, false, false, FocusScope::Window, m, &mut out);
        assert_eq!(
            out,
            [InputEvent::PointerButton {
                down: false,
                button: 0,
                position: point(3., 4.),
                modifiers: m,
            }]
        );
    }

    #[test]
    fn downs_and_ups_pair_when_one_went_missing() {
        let (mut told, m, mut out) = (Told::default(), Modifiers::default(), Vec::new());
        told.key_down(key("w"), true, m, &mut out);
        assert!(out.is_empty(), "held since before the surface had focus");
        for _ in 0..2 {
            told.key_down(key("w"), false, m, &mut out);
            told.button_down(0, point(1., 1.), m, &mut out);
        }
        let twice = ["w true", "0 true", "w false", "w true", "0 false", "0 true"];
        assert_eq!(tell(&out), twice);
    }

    #[cfg(windows)]
    fn windows_key(code: u16, name: &str) -> HeldKey {
        let native = NativeKey {
            code: NativeKeyCode::Windows(code),
            key: Some(name.into()),
            modifiers: Modifiers::default(),
        };
        held(&gpui::Keystroke::default(), Some(&native)).0
    }

    #[cfg(windows)]
    #[test]
    fn the_last_shift_let_go_releases_both() {
        let (left, right) = (|| windows_key(0x2a, "L"), || windows_key(0x36, "R"));
        let (m, shift) = (Modifiers::default(), Modifiers::shift());
        let (mut told, mut out) = (Told::default(), Vec::new());
        told.key_down(left(), false, shift, &mut out);
        told.key_down(key("w"), false, shift, &mut out);
        told.key_down(right(), false, shift, &mut out);
        out.clear();
        told.key_up(right(), m, &mut out);
        assert_eq!(tell(&out), ["R false", "L false"]);

        out.clear();
        told.key_down(left(), false, shift, &mut out);
        told.key_down(right(), false, shift, &mut out);
        told.key_up(right(), shift, &mut out);
        assert_eq!(tell(&out), ["L true", "R true", "R false"], "one is held");
    }

    #[cfg(windows)]
    #[test]
    fn print_screen_goes_down_once_whether_or_not_windows_says_so() {
        let print = || windows_key(0xe037, "P");
        let (mut told, m, mut out) = (Told::default(), Modifiers::default(), Vec::new());
        told.key_up(print(), m, &mut out);
        assert_eq!(tell(&out), ["P true", "P false"]);

        out.clear();
        told.key_down(print(), false, m, &mut out);
        told.key_up(print(), m, &mut out);
        assert_eq!(tell(&out), ["P true", "P false"]);

        out.clear();
        told.gain(true, true, FocusScope::Element, &mut out);
        told.key_down(print(), false, m, &mut out);
        told.lose(true, false, true, FocusScope::Element, m, &mut out);
        out.clear();
        told.key_up(print(), m, &mut out);
        assert!(out.is_empty(), "the lock's release told it");
    }

    #[test]
    fn a_registration_made_while_something_is_held_hears_it_go_down() {
        let surface = super::super::surface("tests:input-late");
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let listen = |who: &'static str| {
            let log = log.clone();
            surface.on_input(move |input| {
                let told = tell(std::slice::from_ref(&input.event)).remove(0);
                lock(&log).push(format!("{who} {told}"));
            })
        };
        let _early = listen("early");
        lock(&surface.shared.inputs).list[0].told = true;
        let mut s = State::default();
        let e = Element {
            epoch: surface.input_epoch().unwrap(),
            surface: surface.clone(),
            window: 1,
            told: holding(),
        };
        s.elements.insert(7, e);

        let _late = listen("late");
        let (m, mut batch) = (Modifiers::default(), Batch::at(0));
        tell_new(&s, m, &mut batch);
        deliver(batch.list);
        let now = ["focus true Element", "lock true", "w true", "2 true"];
        assert_eq!(*lock(&log), now.map(|told| format!("late {told}")));

        lock(&log).clear();
        let mut batch = Batch::at(0);
        forget(&mut s, 7, m, &mut batch);
        deliver(batch.list);
        let gone = ["w false", "2 false", "lock false", "focus false Element"];
        let both = gone.map(|told| [format!("early {told}"), format!("late {told}")]);
        assert_eq!(*lock(&log), both.concat());
    }

    #[test]
    fn an_element_that_no_longer_shows_the_surface_lets_go() {
        type Change = fn(&mut Tree, u32, &mut Element);
        let changes: [Change; 4] = [
            |t, id, _| t.remove(id),
            |t, id, _| {
                let name = t.intern("name");
                t.set_prop(id, name, Some("tests:another".into()));
            },
            |t, id, _| {
                let mut hidden = sk_css::ComputedStates::default();
                hidden.base = std::rc::Rc::new(gpui::StyleRefinement {
                    display: Some(gpui::Display::None),
                    ..Default::default()
                });
                t.node_mut(id).unwrap().computed = Some(hidden);
            },
            |_, _, e| e.window += 1,
        ];
        for change in changes {
            let surface = super::super::surface("tests:input-gone");
            let _watch = surface.on_input(|_| {});
            let (mut s, m) = (State::default(), Modifiers::default());
            tree::with_tree(|t| {
                let root = t.create_root();
                let (tag, name) = (t.intern("sk-surface"), t.intern("name"));
                let id = t.create_element(tag);
                t.set_prop(id, name, Some("tests:input-gone".into()));
                t.insert(id, root, 0);
                let mut e = Element {
                    epoch: surface.input_epoch().unwrap(),
                    surface: surface.clone(),
                    window: windows::window_of_node_in(t, id),
                    told: holding(),
                };
                assert!(stands(t, id, e.surface.name(), e.window));
                change(t, id, &mut e);
                s.elements.insert(id, e);
            });
            let mut batch = Batch::at(0);
            drop_gone(&mut s, m, &mut batch);
            let events: Vec<_> = batch.list.into_iter().map(|d| d.input.event).collect();
            let all = ["w false", "2 false", "lock false", "focus false Element"];
            assert_eq!(tell(&events), all);
            assert!(s.elements.is_empty());
        }
    }

    fn send(surface: &SurfaceHandle, button: u8) {
        for r in &mut lock(&surface.shared.inputs).list {
            r.told = true;
        }
        let mut batch = Batch::at(0);
        let mut events = Vec::new();
        Told::default().button_down(button, Point::default(), Modifiers::default(), &mut events);
        batch.add(windows::UNBOUND, surface, events);
        deliver(batch.list);
    }

    fn logging(
        surface: &SurfaceHandle,
        log: &Arc<Mutex<Vec<String>>>,
        who: &'static str,
        mut then: impl FnMut(u8) + Send + 'static,
    ) -> InputWatch {
        let log = log.clone();
        surface.on_input(move |input| {
            if let InputEvent::PointerButton { button, .. } = input.event {
                lock(&log).push(format!("{who}{button}"));
                then(button);
            }
        })
    }

    #[test]
    fn registrations_hear_every_event_in_the_order_they_were_made() {
        let surface = super::super::surface("tests:input-order");
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let inner = surface.clone();
        // An event raised while another is delivered waits its turn.
        let _a = logging(&surface, &log, "a", move |button| {
            if button == 0 {
                send(&inner, 1);
            }
        });
        let _b = logging(&surface, &log, "b", |_| {});
        let _c = logging(&surface, &log, "c", |_| {});
        send(&surface, 0);
        assert_eq!(*lock(&log), ["a0", "b0", "c0", "a1", "b1", "c1"]);
    }

    #[test]
    fn a_callback_may_end_and_add_registrations() {
        let surface = super::super::surface("tests:input-reentrant");
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let watches: Arc<Mutex<Vec<InputWatch>>> = Arc::default();
        let (inner, told, held) = (surface.clone(), log.clone(), watches.clone());
        let a = logging(&surface, &log, "a", move |_| {
            // Its own, and the next one before it hears this event.
            let gone = std::mem::take(&mut *lock(&held));
            drop(gone);
            let new = logging(&inner, &told, "new", |_| {});
            lock(&held).push(new);
        });
        let b = logging(&surface, &log, "b", |_| {});
        let _c = logging(&surface, &log, "c", |_| {});
        lock(&watches).extend([a, b]);
        send(&surface, 0);
        assert_eq!(*lock(&log), ["a0", "c0"]);
        send(&surface, 1);
        assert_eq!(*lock(&log), ["a0", "c0", "c1", "new1"]);
    }

    #[test]
    fn a_callback_may_own_a_registration() {
        let surface = super::super::surface("tests:input-owned");
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let inner = logging(&surface, &log, "inner", |_| {});
        let outer = logging(&surface, &log, "outer", move |_| {
            let _ = &inner;
        });
        drop(outer);
        send(&surface, 0);
        assert!(lock(&log).is_empty());
    }

    #[test]
    fn a_point_is_mapped_back_into_the_untransformed_box() {
        let origin = point(px(40.), px(20.));
        let plain = in_box(
            point(px(50.), px(26.)),
            origin,
            TransformationMatrix::unit(),
            1.5,
        );
        assert_eq!(plain, Some(point(15., 9.)));

        let turned = TransformationMatrix::unit()
            .translate(point(px(100.).scale(1.), px(60.).scale(1.)))
            .rotate(gpui::radians(std::f32::consts::FRAC_PI_2))
            .scale(size(2., 2.));
        let local = point(px(48.), px(24.));
        let shown = turned.apply(local.map(|v| v * 1.5)).map(|v| v / 1.5);
        let back = in_box(shown, origin, turned, 1.5).unwrap();
        assert!((back.x - 12.).abs() < 0.01 && (back.y - 6.).abs() < 0.01);

        let flat = TransformationMatrix::unit().scale(size(0., 0.));
        assert_eq!(in_box(local, origin, flat, 1.5), None);
    }
}
