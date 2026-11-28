//! The virtual keyboard. A tap by finger or pen on an editable field asks for it, focus leaving
//! editable content puts it away, as in Chromium; a mouse click or a script's `focus()` alone
//! does neither. Whether it shows at all is the platform's call (a hardware keyboard attached, the
//! user's settings). `inputmode="none"` keeps it away; `virtualkeyboardpolicy="manual"` leaves it
//! to `navigator.virtualKeyboard.show()` / `hide()`. While it covers the focused field, the field
//! is scrolled above it, unless the page set `overlaysContent` and lays itself out from
//! `boundingRect` and `geometrychange`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;

use gpui::{App, Pixels, Point, Window};
use sk_runtime::host::global;
use sk_runtime::redjs::context::{self, ContextId};
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;
use sk_runtime::{host_fn, JsRuntime};

use crate::scroll::{Align, Behavior};
use crate::tree::{self, Tree};
use crate::windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Show,
    Hide,
}

/// The focused node, when it takes typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Field {
    pub(crate) id: u32,
    /// `virtualkeyboardpolicy="manual"`.
    pub(crate) manual: bool,
    /// `inputmode="none"`.
    pub(crate) suppressed: bool,
}

/// A finger or pen tap that ended: what was focused when it went down, and what it landed on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Tap {
    pub(crate) focused_before: u32,
    pub(crate) path: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Modality {
    Touch,
    Pen,
}

#[derive(Default)]
pub(crate) struct WindowKeyboard {
    editing: Option<u32>,
    press: Option<(Modality, u32, Point<Pixels>)>,
    tap: Option<Tap>,
    inset: f32,
}

impl WindowKeyboard {
    /// One frame's word on the keyboard, from the field focused now, a tap that ended since the
    /// last frame, and what the page's script asked for.
    fn frame(
        &mut self,
        focused: Option<Field>,
        tap: Option<Tap>,
        script: Option<Ask>,
    ) -> Option<Ask> {
        let was = std::mem::replace(&mut self.editing, focused.map(|f| f.id));
        let Some(field) = focused else {
            return was.is_some().then_some(Ask::Hide);
        };
        if field.suppressed {
            return (was != Some(field.id)).then_some(Ask::Hide);
        }
        if field.manual {
            return script;
        }
        let tap = tap?;
        (tap.focused_before != field.id || tap.path.contains(&field.id)).then_some(Ask::Show)
    }
}

thread_local! {
    static SCRIPT: Cell<Option<Ask>> = const { Cell::new(None) };
    static OVERLAYS: Cell<bool> = const { Cell::new(false) };
    static RECT: Cell<(f32, f32, f32, f32)> = const { Cell::new((0.0, 0.0, 0.0, 0.0)) };
    /// Each context's `navigator.virtualKeyboard` and its `ongeometrychange`.
    static OBJECTS: RefCell<HashMap<ContextId, (u64, u64)>> = RefCell::new(HashMap::new());
}

fn flag(t: &Tree, id: u32, name: &str) -> bool {
    t.prop(id, name).is_some_and(|v| v != "false")
}

fn keyword(t: &Tree, id: u32, name: &str, value: &str) -> bool {
    t.prop(id, name)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(value))
}

fn field(t: &Tree, id: u32) -> Option<Field> {
    let node = t.node(id)?;
    let editable =
        crate::live_state::is_text_field(t, id) || t.name(node.tag) == crate::editor::TAG;
    if !editable || flag(t, id, "readonly") || flag(t, id, "disabled") {
        return None;
    }
    Some(Field {
        id,
        manual: keyword(t, id, "virtualkeyboardpolicy", "manual"),
        suppressed: keyword(t, id, "inputmode", "none"),
    })
}

/// A press's capture: a finger or pen tip press may become a tap that asks for the keyboard.
pub(crate) fn pressed(window: &Window, primary: bool) {
    let modality = if !primary {
        None
    } else if windows::here(window, |w| w.touch.synthesizing()) {
        Some(Modality::Touch)
    } else if window.vn_pen().is_some() {
        Some(Modality::Pen)
    } else {
        None
    };
    let at = window.mouse_position();
    let before = windows::focused_node(windows::key(window));
    windows::here(window, |w| {
        w.keyboard.press = modality.map(|m| (m, before, at))
    });
}

/// A pen lifted: a tap if it stayed where it went down.
pub(crate) fn released(window: &Window) {
    let at = window.mouse_position();
    let press = windows::here(window, |w| match w.keyboard.press {
        Some((Modality::Pen, ..)) => w.keyboard.press.take(),
        _ => None,
    });
    if let Some((_, before, from)) = press {
        let (dx, dy) = (f32::from(at.x - from.x), f32::from(at.y - from.y));
        let slop = crate::touch_gesture::SLOP;
        if dx * dx + dy * dy <= slop * slop {
            note_tap(window, before, at);
        }
    }
}

/// The primary finger's press ended as a tap at `at`.
pub(crate) fn tapped(window: &Window, at: Point<Pixels>) {
    let press = windows::here(window, |w| match w.keyboard.press {
        Some((Modality::Touch, ..)) => w.keyboard.press.take(),
        _ => None,
    });
    if let Some((_, before, _)) = press {
        note_tap(window, before, at);
    }
}

fn note_tap(window: &Window, focused_before: u32, at: Point<Pixels>) {
    let path = crate::pointer::path_at(window, at);
    windows::here(window, |w| {
        w.keyboard.tap = Some(Tap {
            focused_before,
            path,
        })
    });
}

/// Once a frame: asks the platform for what the frame decided, and follows the keyboard's cover.
pub(crate) fn tick(window: &mut Window, cx: &mut App) {
    if !window.is_window_active() {
        windows::here(window, |w| w.keyboard.tap = None);
        return;
    }
    let k = windows::key(window);
    let focused_id = windows::focused_node(k);
    let focused = (focused_id != 0)
        .then(|| tree::read_tree(|t| field(t, focused_id)))
        .flatten();
    let script = SCRIPT.with(Cell::take);
    let (ask, moved) = windows::here(window, |w| {
        let before = w.keyboard.editing;
        let tap = w.keyboard.tap.take();
        let ask = w.keyboard.frame(focused, tap, script);
        (ask, before != w.keyboard.editing)
    });
    match ask {
        Some(Ask::Show) => window.request_virtual_keyboard(),
        Some(Ask::Hide) => window.dismiss_virtual_keyboard(),
        None => {}
    }

    let inset = f32::from(window.insets().ime.bottom).max(0.0);
    let changed = windows::here(window, |w| {
        std::mem::replace(&mut w.keyboard.inset, inset) != inset
    });
    let viewport = window.viewport_size();
    let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
    let overlays = OVERLAYS.with(Cell::get);
    if overlays {
        let rect = if inset > 0.0 {
            (0.0, height - inset, width, inset)
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
        if RECT.with(|r| r.replace(rect)) != rect {
            geometry_changed(window, cx);
        }
    } else if inset > 0.0 && (changed || moved) {
        if let Some(field) = focused {
            reveal(field.id, height - inset);
        }
    }
}

/// Scrolls `id` up into the part of the window above `limit`, if the keyboard covers it.
fn reveal(id: u32, limit: f32) {
    let Some((_, y, _, h)) = crate::render::bounds_of(id) else {
        return;
    };
    if y + h <= limit {
        return;
    }
    let _ =
        crate::scroll::into_view_above(id, Align::Nearest, Align::Nearest, Behavior::Auto, limit);
}

fn geometry_changed(window: &mut Window, cx: &mut App) {
    crate::off_input(|| {
        crate::render::js_wave_app(window, cx, || {
            JsRuntime::try_with(|rt| unsafe {
                let g = rt.raw();
                let Some(object) = object(g) else { return };
                let event = events::new_trusted_event(g, "geometrychange");
                events::dispatch(g, object, event);
            });
            true
        })
    });
}

unsafe fn object(g: *mut c_void) -> Option<u64> {
    let id = context::id_of(g)?;
    OBJECTS.with(|o| o.borrow().get(&id).map(|e| e.0))
}

unsafe fn is_keyboard(g: *mut c_void, this: u64) -> bool {
    unsafe { this != 0 && object(g) == Some(this) }
}

unsafe fn has_been_active(g: *mut c_void) -> bool {
    unsafe {
        let activation = get(g, get(g, global(g), "navigator"), "userActivation");
        is_cell(activation) && get(g, activation, "hasBeenActive") == TRUE
    }
}

host_fn!(fn show(g, args) {
    unsafe {
        if !is_keyboard(g, args.this().0) {
            return throw_type_error(g, "Illegal invocation");
        }
        if has_been_active(g) {
            SCRIPT.with(|s| s.set(Some(Ask::Show)));
            tree::with_tree(|t| t.mark_dirty());
        }
    }
    UNDEF
});

host_fn!(fn hide(g, args) {
    unsafe {
        if !is_keyboard(g, args.this().0) {
            return throw_type_error(g, "Illegal invocation");
        }
    }
    SCRIPT.with(|s| s.set(Some(Ask::Hide)));
    tree::with_tree(|t| t.mark_dirty());
    UNDEF
});

host_fn!(fn bounding_rect(g, args) {
    unsafe {
        if !is_keyboard(g, args.this().0) {
            return throw_type_error(g, "Illegal invocation");
        }
        crate::geometry_js::dom_rect(g, RECT.with(Cell::get))
    }
});

host_fn!(fn get_overlays(g, args) {
    unsafe {
        if !is_keyboard(g, args.this().0) {
            return throw_type_error(g, "Illegal invocation");
        }
    }
    enc_bool(OVERLAYS.with(Cell::get))
});

host_fn!(fn set_overlays(g, args) {
    unsafe {
        if !is_keyboard(g, args.this().0) {
            return throw_type_error(g, "Illegal invocation");
        }
        let on = sk_runtime::host::truthy(g, args.arg(0).0);
        OVERLAYS.with(|o| o.set(on));
        if !on {
            RECT.with(|r| r.set((0.0, 0.0, 0.0, 0.0)));
        }
        tree::with_tree(|t| t.mark_dirty());
    }
    UNDEF
});

host_fn!(fn get_ongeometrychange(g, args) {
    unsafe {
        if !is_keyboard(g, args.this().0) {
            return throw_type_error(g, "Illegal invocation");
        }
        let id = context::id_of(g);
        id.and_then(|id| OBJECTS.with(|o| o.borrow().get(&id).map(|e| e.1)))
            .filter(|v| is_cell(*v))
            .unwrap_or(NULL)
    }
});

host_fn!(fn set_ongeometrychange(g, args) {
    unsafe {
        if !is_keyboard(g, args.this().0) {
            return throw_type_error(g, "Illegal invocation");
        }
        let Some(id) = context::id_of(g) else { return UNDEF };
        let v = args.arg(0).0;
        let handler = if events::is_callable(g, v) { v } else { NULL };
        if is_cell(handler) {
            redjs_protect(g, handler);
        }
        let old = OBJECTS.with(|o| {
            o.borrow_mut()
                .get_mut(&id)
                .map(|e| std::mem::replace(&mut e.1, handler))
        });
        if let Some(old) = old.filter(|v| is_cell(*v)) {
            redjs_unprotect(g, old);
        }
    }
    UNDEF
});

host_fn!(fn navigator_virtual_keyboard(g, _args) {
    unsafe { object(g).unwrap_or(UNDEF) }
});

pub(crate) fn install(rt: &JsRuntime) {
    unsafe {
        let g = rt.raw();
        let id = context::ensure(g);
        if OBJECTS.with(|o| o.borrow().contains_key(&id)) {
            return;
        }
        let class = define_class(
            g,
            &ClassSpec {
                name: "VirtualKeyboard",
                arity: 0,
                construct: None,
                parent_proto: state(g).event_target.proto,
                methods: &[("show", 0, show), ("hide", 0, hide)],
                getters: &[("boundingRect", bounding_rect)],
                accessors: &[
                    ("overlaysContent", get_overlays, set_overlays),
                    (
                        "ongeometrychange",
                        get_ongeometrychange,
                        set_ongeometrychange,
                    ),
                ],
            },
        );
        let object = new_object(g, class.proto);
        redjs_protect(g, object);
        OBJECTS.with(|o| o.borrow_mut().insert(id, (object, NULL)));

        let ctor = get(g, global(g), "Navigator");
        let proto = if is_cell(ctor) {
            get(g, ctor, "prototype")
        } else {
            UNDEF
        };
        let navigator = if is_cell(proto) {
            proto
        } else {
            get(g, global(g), "navigator")
        };
        let object_ctor = get(g, global(g), "Object");
        let desc = new_object(g, UNDEF);
        define(
            g,
            desc,
            "get",
            make_fn(g, "get virtualKeyboard", 0, navigator_virtual_keyboard),
            0,
        );
        define(g, desc, "enumerable", TRUE, 0);
        define(g, desc, "configurable", TRUE, 0);
        let _ = call(
            g,
            get(g, object_ctor, "defineProperty"),
            object_ctor,
            &[navigator, js_string(g, "virtualKeyboard"), desc],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: u32) -> Option<Field> {
        Some(Field {
            id,
            manual: false,
            suppressed: false,
        })
    }

    fn tap(focused_before: u32, path: &[u32]) -> Option<Tap> {
        Some(Tap {
            focused_before,
            path: path.to_vec(),
        })
    }

    #[test]
    fn a_tap_on_a_field_asks_and_leaving_editable_content_puts_it_away() {
        let mut k = WindowKeyboard::default();
        assert_eq!(k.frame(input(5), None, None), None, "focus without a tap");
        assert_eq!(
            k.frame(input(5), tap(5, &[5, 1]), None),
            Some(Ask::Show),
            "a tap on the focused field"
        );
        assert_eq!(k.frame(input(5), None, None), None);
        assert_eq!(
            k.frame(input(9), tap(5, &[3, 1]), None),
            Some(Ask::Show),
            "a label's tap focused it"
        );
        assert_eq!(
            k.frame(input(9), tap(9, &[4, 1]), None),
            None,
            "a tap elsewhere that kept the focus"
        );
        assert_eq!(
            k.frame(input(7), None, None),
            None,
            "field to field leaves it up"
        );
        assert_eq!(k.frame(None, tap(7, &[1]), None), Some(Ask::Hide));
        assert_eq!(k.frame(None, None, None), None);
    }

    #[test]
    fn navigator_virtual_keyboard_queues_requests_after_activation_only() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                install(rt);
                SCRIPT.with(|s| s.set(None));
                let ran = rt.eval(
                    "globalThis.vkOut = (() => { const k = navigator.virtualKeyboard, log = []; \
                     k.show(); log.push(String(k === navigator.virtualKeyboard && k instanceof EventTarget)); \
                     Object.defineProperty(navigator, 'userActivation', { value: { hasBeenActive: true }, configurable: true }); \
                     k.overlaysContent = 1; log.push(String(k.overlaysContent)); k.overlaysContent = false; \
                     const r = k.boundingRect; log.push([r.x, r.y, r.width, r.height].join(',')); \
                     const f = () => {}; k.ongeometrychange = f; log.push(String(k.ongeometrychange === f)); \
                     k.ongeometrychange = 5; log.push(String(k.ongeometrychange)); \
                     let brand = false; try { k.show.call({}); } catch (e) { brand = e instanceof TypeError; } \
                     log.push(String(brand)); \
                     delete navigator.userActivation; return log.join('|'); })()",
                    "virtual-keyboard-test",
                );
                if let Err(e) = ran {
                    panic!("{}\n{}", e.header, e.stack);
                }
                let out = rt.ctx().global_get("vkOut").unwrap().0;
                let out = unsafe { read_string(rt.raw(), out).unwrap_or_default() };
                assert_eq!(out, "true|true|0,0,0,0|true|null|true");
                assert_eq!(
                    SCRIPT.with(Cell::take),
                    None,
                    "show() before any activation"
                );
                rt.eval(
                    "Object.defineProperty(navigator, 'userActivation', { value: { hasBeenActive: true }, configurable: true }); \
                     navigator.virtualKeyboard.show(); delete navigator.userActivation;",
                    "virtual-keyboard-test",
                )
                .ok();
                assert_eq!(SCRIPT.with(Cell::take), Some(Ask::Show));
            })
        });
    }

    #[test]
    fn inputmode_none_keeps_it_away_and_manual_leaves_it_to_the_script() {
        let mut k = WindowKeyboard::default();
        let none = Some(Field {
            suppressed: true,
            ..input(4).unwrap()
        });
        k.frame(input(3), tap(0, &[3]), None);
        assert_eq!(
            k.frame(none, tap(3, &[4]), Some(Ask::Show)),
            Some(Ask::Hide)
        );
        assert_eq!(k.frame(none, tap(4, &[4]), None), None);

        let manual = Some(Field {
            manual: true,
            ..input(6).unwrap()
        });
        assert_eq!(
            k.frame(manual, tap(4, &[6]), None),
            None,
            "a tap does not show it"
        );
        assert_eq!(k.frame(manual, None, Some(Ask::Show)), Some(Ask::Show));
        assert_eq!(k.frame(manual, None, Some(Ask::Hide)), Some(Ask::Hide));
        assert_eq!(
            k.frame(input(8), None, Some(Ask::Show)),
            None,
            "the script speaks for manual fields only"
        );
    }
}
