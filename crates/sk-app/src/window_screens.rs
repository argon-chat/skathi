//! `window.getScreenDetails()`, the Window Management API: every display's rectangle and work area
//! in `appWindow.getBounds()`'s coordinates, which one holds the main window, and their changes.
//! Nothing is read until the app asks; from then on each frame compares gpui's display list.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;

use gpui::Window;
use sk_desktop::screens::Screen;
use sk_runtime::host::Settler;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;
use sk_runtime::{host, host_fn, with_commit, JsRuntime};

use super::web::{handler, set_handler};

struct Detailed(Screen);

#[derive(Default)]
struct State {
    class: usize,
    proto: u64,
    details: u64,
    objects: HashMap<String, u64>,
    screens: Vec<Screen>,
    current: Option<String>,
    array: u64,
    print: Option<Vec<f64>>,
    waiting: Vec<Settler>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static ONCHANGE: Cell<usize> = const { Cell::new(0) };
    static ONSCREENSCHANGE: Cell<usize> = const { Cell::new(0) };
    static ONCURRENTSCREENCHANGE: Cell<usize> = const { Cell::new(0) };
}

/// What, when it moves, means the displays must be read again.
fn fingerprint(window: &Window, cx: &gpui::App) -> Vec<f64> {
    let mut print = vec![
        f64::from(window.scale_factor()),
        window
            .display(cx)
            .map_or(-1.0, |d| u64::from(d.id()) as f64),
    ];
    for d in cx.displays() {
        let (b, v) = (d.bounds(), d.visible_bounds());
        print.push(u64::from(d.id()) as f64);
        for n in [
            b.origin.x,
            b.origin.y,
            b.size.width,
            b.size.height,
            v.origin.x,
            v.origin.y,
            v.size.width,
            v.size.height,
        ] {
            print.push(f64::from(f32::from(n)));
        }
    }
    print
}

#[cfg(target_os = "windows")]
fn read(window: &Window, _cx: &gpui::App) -> (Vec<Screen>, Option<String>) {
    let screens = sk_desktop::screens::list(f64::from(window.scale_factor()));
    let current = super::hwnd_raw().and_then(sk_desktop::screens::current);
    (screens, current)
}

/// gpui places a macOS window relative to the top-left corner of the screen it is on, so the
/// screens are moved to that origin too.
#[cfg(target_os = "macos")]
fn read(window: &Window, cx: &gpui::App) -> (Vec<Screen>, Option<String>) {
    let current = window.display(cx).map(|d| u64::from(d.id()).to_string());
    let mut screens = sk_desktop::screens::list();
    let origin = screens
        .iter()
        .find(|s| Some(&s.key) == current.as_ref())
        .map(|s| (s.left, s.top));
    if let Some((x, y)) = origin {
        for s in &mut screens {
            s.left -= x;
            s.top -= y;
            s.avail_left -= x;
            s.avail_top -= y;
        }
    }
    (screens, current)
}

/// gpui's displays: Linux knows no name, kind or per-display scale, so those are the window's.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn read(window: &Window, cx: &gpui::App) -> (Vec<Screen>, Option<String>) {
    let primary = cx.primary_display().map(|d| d.id());
    let scale = f64::from(window.scale_factor());
    let px = |p: gpui::Pixels| f64::from(f32::from(p));
    let mut screens: Vec<Screen> = cx
        .displays()
        .iter()
        .map(|d| {
            let (b, v) = (d.bounds(), d.visible_bounds());
            Screen {
                key: u64::from(d.id()).to_string(),
                left: px(b.origin.x),
                top: px(b.origin.y),
                width: px(b.size.width),
                height: px(b.size.height),
                avail_left: px(v.origin.x),
                avail_top: px(v.origin.y),
                avail_width: px(v.size.width),
                avail_height: px(v.size.height),
                scale,
                label: String::new(),
                primary: Some(d.id()) == primary,
                internal: false,
            }
        })
        .collect();
    screens.sort_by(|a, b| a.left.total_cmp(&b.left).then(a.top.total_cmp(&b.top)));
    let current = window.display(cx).map(|d| u64::from(d.id()).to_string());
    (screens, current)
}

/// Each frame of the main window, once the app has asked.
pub(super) fn pump(window: &Window, cx: &gpui::App) {
    if STATE.with(|s| {
        let s = s.borrow();
        s.print.is_none() && s.waiting.is_empty()
    }) {
        return;
    }
    let print = fingerprint(window, cx);
    if STATE.with(|s| s.borrow().print.as_ref() == Some(&print)) {
        return;
    }
    let (screens, current) = read(window, cx);
    JsRuntime::with(|rt| unsafe {
        apply(rt.raw(), print, screens, current);
        rt.ctx().drain_microtasks();
    });
}

/// What changed between two readings: the screens added or removed (or reordered), and the keys of those whose values moved.
fn diff(
    old: &[Screen],
    new: &[Screen],
    was: Option<&String>,
    current: Option<&String>,
) -> (bool, Vec<String>) {
    let keys = |l: &[Screen]| l.iter().map(|s| s.key.clone()).collect::<Vec<_>>();
    let listed = keys(old) != keys(new);
    // On macOS the origin is the current screen's corner: a move to another one shifts them all.
    let shift = current
        .filter(|_| was != current)
        .and_then(|c| {
            let o = old.iter().find(|s| &s.key == c)?;
            let n = new.iter().find(|s| &s.key == c)?;
            Some((n.left - o.left, n.top - o.top))
        })
        .unwrap_or((0.0, 0.0));
    let moved = new
        .iter()
        .filter(|n| {
            old.iter().any(|o| {
                let mut o = o.clone();
                o.left += shift.0;
                o.top += shift.1;
                o.avail_left += shift.0;
                o.avail_top += shift.1;
                o.key == n.key && o != **n
            })
        })
        .map(|n| n.key.clone())
        .collect();
    (listed, moved)
}

unsafe fn apply(g: *mut c_void, print: Vec<f64>, screens: Vec<Screen>, current: Option<String>) {
    unsafe {
        let class = STATE.with(|s| s.borrow().class) as sk_runtime::redjs::capi::JSClassRef;
        let (first, listed, current_moved, details, waiting, fire) = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let first = s.print.is_none();
            s.print = Some(print);
            let (listed, moved) = diff(&s.screens, &screens, s.current.as_ref(), current.as_ref());
            let current_moved =
                s.current != current || current.as_ref().is_some_and(|c| moved.contains(c));
            let mut fire = Vec::new();
            for screen in &screens {
                match s.objects.get(&screen.key) {
                    Some(&obj) => {
                        if let Some(d) = host_data::<Detailed>(g, class, obj) {
                            d.0 = screen.clone();
                        }
                        if moved.contains(&screen.key) {
                            fire.push(obj);
                        }
                    }
                    None => {
                        let obj = host_create(g, class, s.proto, Detailed(screen.clone()));
                        redjs_protect(g, obj);
                        s.objects.insert(screen.key.clone(), obj);
                    }
                }
            }
            let gone: Vec<String> = s
                .objects
                .keys()
                .filter(|k| !screens.iter().any(|n| &n.key == *k))
                .cloned()
                .collect();
            for k in gone {
                if let Some(obj) = s.objects.remove(&k) {
                    redjs_unprotect(g, obj);
                }
            }
            if listed && s.array != 0 {
                redjs_unprotect(g, std::mem::replace(&mut s.array, 0));
            }
            s.screens = screens;
            s.current = current;
            (
                first,
                listed,
                current_moved,
                s.details,
                std::mem::take(&mut s.waiting),
                fire,
            )
        });
        for settler in waiting {
            settler.resolve(g, details);
        }
        if first {
            return;
        }
        for obj in fire {
            events::dispatch(g, obj, events::new_trusted_event(g, "change"));
        }
        if listed {
            events::dispatch(g, details, events::new_trusted_event(g, "screenschange"));
        }
        if current_moved {
            events::dispatch(
                g,
                details,
                events::new_trusted_event(g, "currentscreenchange"),
            );
        }
    }
}

unsafe fn detailed<'a>(g: *mut c_void, this: u64) -> Option<&'a Screen> {
    let class = STATE.with(|s| s.borrow().class) as sk_runtime::redjs::capi::JSClassRef;
    unsafe { host_data::<Detailed>(g, class, this) }.map(|d| &d.0)
}

macro_rules! field {
    ($name:ident, |$g:ident, $s:ident| $value:expr) => {
        host_fn!(fn $name($g, args) {
            match unsafe { detailed($g, args.this().0) } {
                Some($s) => $value,
                None => unsafe { throw_type_error($g, "Illegal invocation") },
            }
        });
    };
}

field!(left, |g, s| enc_f64(s.left));
field!(top, |g, s| enc_f64(s.top));
field!(width, |g, s| enc_f64(s.width));
field!(height, |g, s| enc_f64(s.height));
field!(avail_left, |g, s| enc_f64(s.avail_left));
field!(avail_top, |g, s| enc_f64(s.avail_top));
field!(avail_width, |g, s| enc_f64(s.avail_width));
field!(avail_height, |g, s| enc_f64(s.avail_height));
field!(device_pixel_ratio, |g, s| enc_f64(s.scale));
field!(label, |g, s| unsafe { js_string(g, &s.label) });
field!(is_primary, |g, s| enc_bool(s.primary));
field!(is_internal, |g, s| enc_bool(s.internal));

host_fn!(fn onchange_get(g, args) { unsafe { handler(g, args.this().0, &ONCHANGE) } });
host_fn!(fn onchange_set(g, args) {
    unsafe { set_handler(g, args.this().0, &ONCHANGE, args.arg(0).0) };
    UNDEF
});
host_fn!(fn onscreenschange_get(g, args) { unsafe { handler(g, args.this().0, &ONSCREENSCHANGE) } });
host_fn!(fn onscreenschange_set(g, args) {
    unsafe { set_handler(g, args.this().0, &ONSCREENSCHANGE, args.arg(0).0) };
    UNDEF
});
host_fn!(fn oncurrentscreenchange_get(g, args) {
    unsafe { handler(g, args.this().0, &ONCURRENTSCREENCHANGE) }
});
host_fn!(fn oncurrentscreenchange_set(g, args) {
    unsafe { set_handler(g, args.this().0, &ONCURRENTSCREENCHANGE, args.arg(0).0) };
    UNDEF
});

host_fn!(fn screens(g, _args) {
    unsafe {
        let array = STATE.with(|s| s.borrow().array);
        if array != 0 {
            return array;
        }
        let objs: Vec<u64> = STATE.with(|s| {
            let s = s.borrow();
            s.screens.iter().filter_map(|n| s.objects.get(&n.key).copied()).collect()
        });
        let arr = new_array(g);
        for (i, obj) in objs.into_iter().enumerate() {
            set_i(g, arr, i as u32, obj);
        }
        let object = get(g, glue::rjs_global(g), "Object");
        let arr = call(g, get(g, object, "freeze"), object, &[arr]).unwrap_or(arr);
        redjs_protect(g, arr);
        STATE.with(|s| s.borrow_mut().array = arr);
        arr
    }
});

host_fn!(fn current_screen(_g, _args) {
    STATE.with(|s| {
        let s = s.borrow();
        s.current
            .as_ref()
            .and_then(|k| s.objects.get(k))
            .or_else(|| s.screens.first().and_then(|n| s.objects.get(&n.key)))
            .copied()
            .unwrap_or(NULL)
    })
});

host_fn!(fn get_screen_details(g, _args) {
    unsafe {
        let details = STATE.with(|s| s.borrow().details);
        if STATE.with(|s| s.borrow().print.is_some()) {
            return host::resolved(g, details);
        }
        let read_now = with_commit(|window, cx| {
            let print = fingerprint(window, cx);
            let (screens, current) = read(window, cx);
            (print, screens, current)
        });
        let (p, settler) = host::deferred(g);
        STATE.with(|s| s.borrow_mut().waiting.push(settler));
        match read_now {
            Some((print, screens, current)) => apply(g, print, screens, current),
            None => sk_runtime::frames::wake(),
        }
        p
    }
});

pub(super) fn install(rt: &JsRuntime) {
    let g = rt.raw();
    // SAFETY: the classes and their rooted values belong to the host's live JS realm.
    unsafe {
        let global = glue::rjs_global(g);
        let target = get(g, get(g, global, "EventTarget"), "prototype");
        let screen = get(g, get(g, global, "Screen"), "prototype");
        ONCHANGE.with(|s| s.set(atom_priv(g, "ScreenDetailed onchange") as usize));
        ONSCREENSCHANGE.with(|s| s.set(atom_priv(g, "ScreenDetails onscreenschange") as usize));
        ONCURRENTSCREENCHANGE
            .with(|s| s.set(atom_priv(g, "ScreenDetails oncurrentscreenchange") as usize));
        let detailed = define_class(
            g,
            &ClassSpec {
                name: "ScreenDetailed",
                arity: 0,
                construct: None,
                parent_proto: if is_cell(screen) { screen } else { target },
                methods: &[],
                getters: &[
                    ("left", left),
                    ("top", top),
                    ("width", width),
                    ("height", height),
                    ("availLeft", avail_left),
                    ("availTop", avail_top),
                    ("availWidth", avail_width),
                    ("availHeight", avail_height),
                    ("devicePixelRatio", device_pixel_ratio),
                    ("label", label),
                    ("isPrimary", is_primary),
                    ("isInternal", is_internal),
                ],
                accessors: &[("onchange", onchange_get, onchange_set)],
            },
        );
        let details_class = define_class(
            g,
            &ClassSpec {
                name: "ScreenDetails",
                arity: 0,
                construct: None,
                parent_proto: target,
                methods: &[],
                getters: &[("screens", screens), ("currentScreen", current_screen)],
                accessors: &[
                    ("onscreenschange", onscreenschange_get, onscreenschange_set),
                    (
                        "oncurrentscreenchange",
                        oncurrentscreenchange_get,
                        oncurrentscreenchange_set,
                    ),
                ],
            },
        );
        let details = new_object(g, details_class.proto);
        redjs_protect(g, details);
        let class = make_host_class::<Detailed>("ScreenDetailed");
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            for (_, obj) in s.objects.drain() {
                redjs_unprotect(g, obj);
            }
            *s = State {
                class: class as usize,
                proto: detailed.proto,
                details,
                ..State::default()
            };
        });
        define(
            g,
            global,
            "getScreenDetails",
            make_fn(g, "getScreenDetails", 0, get_screen_details),
            2,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(key: &str, left: f64) -> Screen {
        Screen {
            key: key.into(),
            left,
            top: 0.0,
            width: 1920.0,
            height: 1080.0,
            avail_left: left,
            avail_top: 0.0,
            avail_width: 1920.0,
            avail_height: 1040.0,
            scale: 1.0,
            label: String::new(),
            primary: left == 0.0,
            internal: false,
        }
    }

    fn eval(js: &str) -> String {
        JsRuntime::with(|rt| {
            let v = rt.ctx().eval(js).unwrap_or_else(|_| panic!("{js} threw"));
            rt.ctx().drain_microtasks();
            rt.ctx().to_rust_string(v).unwrap_or_default()
        })
    }

    #[test]
    fn screen_details_resolve_on_the_first_reading_and_follow_changes() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                super::super::web::install(rt);
                install(rt);
            });
            eval(
                "globalThis.log = []; getScreenDetails().then((d) => { globalThis.d = d;
                   d.addEventListener('screenschange', () => log.push('screens:' + d.screens.length));
                   d.oncurrentscreenchange = () => log.push('current:' + d.currentScreen.left);
                   d.screens[0].onchange = () => log.push('changed:' + d.screens[0].availHeight); }); 1",
            );
            let fill = |screens: Vec<Screen>, current: &str, print: f64| {
                JsRuntime::with(|rt| unsafe {
                    apply(rt.raw(), vec![print], screens, Some(current.into()));
                    rt.ctx().drain_microtasks();
                })
            };
            let (a, b) = (screen("A", 0.0), screen("B", 1920.0));
            fill(vec![a.clone(), b.clone()], "B", 1.0);
            assert_eq!(
                eval(
                    "[d.screens.length, Object.isFrozen(d.screens), d.currentScreen.left, d.screens[1] === d.currentScreen,
                      d.screens[0].isPrimary, d.screens[0] instanceof ScreenDetailed, d.screens[0] instanceof Screen].join()"
                ),
                "2,true,1920,true,true,true,true"
            );
            let mut lower = a.clone();
            lower.avail_height = 1000.0;
            fill(vec![lower, b.clone()], "A", 2.0);
            fill(vec![b], "B", 3.0);
            assert_eq!(
                eval("log.join()"),
                "changed:1000,current:0,screens:1,current:1920"
            );
            let (mut a, mut b) = (screen("A", 0.0), screen("B", 1920.0));
            fill(vec![a.clone(), b.clone()], "A", 4.0);
            eval("log.length = 0; for (const s of d.screens) s.onchange = () => log.push('changed:' + s.left); 1");
            for s in [&mut a, &mut b] {
                s.left -= 1920.0;
                s.avail_left -= 1920.0;
            }
            fill(vec![a, b], "B", 5.0);
            assert_eq!(
                eval("log.join()"),
                "current:0",
                "a move to another display that only shifts the origin is no change"
            );
        });
    }
}
