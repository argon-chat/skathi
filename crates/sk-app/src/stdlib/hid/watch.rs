//! The `hid` object: `hid.list()`, and `connect` and `disconnect` for the devices the rules allow.
//! The system is watched while the page listens.
//!
//! Listeners live on an EventTarget of the page's own, made again on a reload, so nothing the
//! old page added fires or keeps the watch running. Events report `hid` as their target.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::Mutex;

use sk_hid::DeviceInfo;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;

use super::device::{filter_from, info_object, shown_by};
use super::rules::{Filter, Rules};
use crate::stdlib::support::failure::{code_of, name_of, Access, Failure};
use crate::stdlib::support::tasks::{self, Settle};
use crate::stdlib::support::{self, *};

/// Functions taken when the module is installed, before the page can replace them.
#[derive(Clone, Copy)]
struct Fns {
    event_target: u64,
    add: u64,
    remove: u64,
    dispatch: u64,
    composed_path: u64,
    own_keys: u64,
    delete_property: u64,
    target_getter: u64,
    current_target_getter: u64,
    path_method: u64,
    on_abort: u64,
}

thread_local! {
    /// The `hid` object and the context it lives in.
    static HID: Cell<(usize, u64)> = const { Cell::new((0, 0)) };
    /// Where the page's listeners and handlers are kept.
    static INNER: Cell<u64> = const { Cell::new(0) };
    static FNS: Cell<Option<Fns>> = const { Cell::new(None) };
    static WATCH: RefCell<Option<sk_hid::Watch>> = const { RefCell::new(None) };
    /// Counts starts and stops of the watch and reloads: lists from an older count are dropped.
    static ROUND: Cell<u64> = const { Cell::new(0) };
    /// The allowed devices the page knows of; `None` until the watch's first list.
    static ANNOUNCED: RefCell<Option<Vec<DeviceInfo>>> = const { RefCell::new(None) };
}

/// The calls waiting for the enumeration under way.
static LISTING: Mutex<Option<Vec<Settle<Vec<DeviceInfo>>>>> = Mutex::new(None);

#[derive(Debug, PartialEq, Eq)]
enum Change {
    Connected(DeviceInfo),
    Disconnected(DeviceInfo),
}

/// What the page is told when the allowed devices are now `now`: devices gone first, then
/// devices come. A device is the same while its id is.
fn announce(announced: &mut Vec<DeviceInfo>, now: Vec<DeviceInfo>) -> Vec<Change> {
    let mut changes = Vec::new();
    announced.retain(|a| {
        let there = now.iter().any(|d| d.id == a.id);
        if !there {
            changes.push(Change::Disconnected(a.clone()));
        }
        there
    });
    for d in now {
        if !announced.iter().any(|a| a.id == d.id) {
            changes.push(Change::Connected(d.clone()));
            announced.push(d);
        }
    }
    changes
}

fn listed(what: &str, r: std::io::Result<Vec<DeviceInfo>>) -> Result<Vec<DeviceInfo>, Failure> {
    r.map_err(|e| {
        let code = e.raw_os_error().map_or("EIO", code_of);
        Failure {
            name: name_of(code, Access::Read),
            code: Some(code),
            os_error: e.raw_os_error(),
            path: None,
            message: format!("{what}: the system did not list its HID devices: {e}"),
        }
    })
}

/// Settles every call waiting on the enumeration with what it found.
fn settle_all(result: Result<Vec<DeviceInfo>, Failure>) {
    let waiting = LISTING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    for settle in waiting {
        settle(result.clone());
    }
}

std_fn!(fn hid_list(g, args) {
    const WHAT: &str = "hid.list";
    let bag = args.arg(0).0;
    Ok(tasks::promised(g, || {
        let filter = if bag == UNDEF { Filter::default() } else { filter_from(g, bag, WHAT)? };
        let (promise, settle) = tasks::settled_by(g, None, move |g, all: Vec<DeviceInfo>| unsafe {
            let rules = Rules::current();
            let out = new_array(g);
            let picked = shown_by(&rules, &all).into_iter().filter(|d| filter.picks(d));
            for (n, d) in picked.enumerate() {
                set_i(g, out, n as u32, info_object(g, &d));
            }
            Ok(out)
        });
        {
            let mut listing = LISTING.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(waiting) = listing.as_mut() {
                waiting.push(settle);
                return Ok(promise);
            }
            *listing = Some(vec![settle]);
        }
        let spawned = std::thread::Builder::new()
            .name("skathi-hid-list".into())
            .spawn(|| settle_all(tasks::guarded(WHAT, true, || listed(WHAT, sk_hid::list()))));
        if spawned.is_err() {
            settle_all(tasks::guarded(WHAT, false, || Ok(Vec::new())));
        }
        Ok(promise)
    }))
});

fn fns() -> Fns {
    FNS.get().expect("skathi:hid is installed")
}

/// The inner target as the page should see it: `hid`.
fn as_hid(v: u64) -> u64 {
    let inner = INNER.get();
    if inner != 0 && v == inner {
        HID.get().1
    } else {
        v
    }
}

unsafe fn event_field(g: *mut c_void, event: u64, field: &str) -> Js<u64> {
    unsafe {
        match events::state_of(g, event) {
            Some(s) => Ok(as_hid(get(g, s, field))),
            None => type_error(g, "Illegal invocation"),
        }
    }
}

std_fn!(fn get_event_target(g, args) {
    event_field(g, args.this().0, "target")
});

std_fn!(fn get_event_current_target(g, args) {
    event_field(g, args.this().0, "currentTarget")
});

std_fn!(fn event_composed_path(g, args) {
    let path = call(g, fns().composed_path, args.this().0, &[]).map_err(|e| {
        glue::rjs_throw(g, e);
        Thrown
    })?;
    for i in 0..array_len(g, path) {
        set_i(g, path, i, as_hid(get_i(g, path, i)));
    }
    Ok(path)
});

/// Makes an event dispatched at the inner target name `hid` where it names its target.
unsafe fn as_from_hid(g: *mut c_void, event: u64) {
    unsafe {
        let f = fns();
        for (name, getter) in [
            ("target", f.target_getter),
            ("srcElement", f.target_getter),
            ("currentTarget", f.current_target_getter),
        ] {
            let a = atom(g, name);
            glue::rjs_define_accessor(g, event, a, getter, UNDEF, 2);
            glue::rjs_atom_free(g, a);
        }
        define(g, event, "composedPath", f.path_method, 2);
    }
}

fn on_lists(round: u64, devices: Vec<DeviceInfo>) {
    if ROUND.get() != round {
        return;
    }
    let (g, hid) = HID.get();
    if hid == 0 {
        return;
    }
    let now = shown_by(&Rules::current(), &devices);
    let changes = ANNOUNCED.with(|a| match &mut *a.borrow_mut() {
        Some(announced) => announce(announced, now),
        empty @ None => {
            *empty = Some(now);
            Vec::new()
        }
    });
    let g = g as *mut c_void;
    for change in changes {
        if ROUND.get() != round {
            return;
        }
        let (kind, d) = match change {
            Change::Connected(d) => ("connect", d),
            Change::Disconnected(d) => ("disconnect", d),
        };
        // SAFETY: on the JS thread, in the pump; the inner target is protected.
        unsafe {
            let event = events::new_trusted_event(g, kind);
            define(g, event, "device", info_object(g, &d), 2);
            as_from_hid(g, event);
            events::dispatch(g, INNER.get(), event);
            refresh(g);
        }
    }
}

/// Starts the watch with the first listener or handler and stops it with the last.
unsafe fn refresh(g: *mut c_void) {
    unsafe {
        let hid = HID.get().1;
        // What was added to `hid` itself, past these methods, never fires: it goes.
        glue::rjs_define(g, hid, with_state(g, |s| s.s_listeners), UNDEF, 0);
        let inner = INNER.get();
        let wanted = inner != 0
            && !Rules::current().is_empty()
            && (events::has_listener(g, inner, "connect")
                || events::has_listener(g, inner, "disconnect"));
        if wanted == WATCH.with(|w| w.borrow().is_some()) {
            return;
        }
        ROUND.set(ROUND.get() + 1);
        ANNOUNCED.take();
        if !wanted {
            WATCH.take();
            return;
        }
        let (round, owner) = (ROUND.get(), tasks::owner(g));
        match sk_hid::watch(move |devices| {
            tasks::finish(owner, Box::new(move || on_lists(round, devices)));
        }) {
            Ok(watch) => WATCH.set(Some(watch)),
            Err(e) => crate::window::advise(&format!(
                "skathi:hid: connect and disconnect do not fire: the system's notices of HID devices could not be watched ({e})"
            )),
        }
    }
}

std_fn!(fn on_abort(g, _args) {
    refresh(g);
    Ok(UNDEF)
});

fn is_hid(this: u64) -> bool {
    this != 0 && this == HID.get().1
}

unsafe fn forward(g: *mut c_void, f: u64, args: &[u64]) -> Js<u64> {
    unsafe {
        call(g, f, INNER.get(), args).map_err(|e| {
            glue::rjs_throw(g, e);
            Thrown
        })
    }
}

std_fn!(fn hid_listen(g, args) {
    if !is_hid(args.this().0) {
        return type_error(g, "Illegal invocation");
    }
    let options = args.arg(2).0;
    forward(g, fns().add, &[args.arg(0).0, args.arg(1).0, options])?;
    if is_cell(options) && kind(g, options) != KIND_STRING {
        let signal = get(g, options, "signal");
        if is_cell(signal) {
            let once = new_object(g, UNDEF);
            define(g, once, "once", TRUE, 0);
            let abort = js_string(g, "abort");
            let _ = call(g, fns().add, signal, &[abort, fns().on_abort, once]);
        }
    }
    refresh(g);
    Ok(UNDEF)
});

std_fn!(fn hid_unlisten(g, args) {
    if !is_hid(args.this().0) {
        return type_error(g, "Illegal invocation");
    }
    forward(g, fns().remove, &[args.arg(0).0, args.arg(1).0, args.arg(2).0])?;
    refresh(g);
    Ok(UNDEF)
});

std_fn!(fn hid_dispatch(g, args) {
    if !is_hid(args.this().0) {
        return type_error(g, "Illegal invocation");
    }
    let event = args.arg(0).0;
    if events::state_of(g, event).is_some() {
        as_from_hid(g, event);
    }
    let r = forward(g, fns().dispatch, &[event]);
    refresh(g);
    r
});

std_fn!(fn get_onconnect(g, args) {
    handler(g, args.this().0, "onconnect")
});

std_fn!(fn set_onconnect(g, args) {
    set_handler(g, args.this().0, "onconnect", args.arg(0).0)
});

std_fn!(fn get_ondisconnect(g, args) {
    handler(g, args.this().0, "ondisconnect")
});

std_fn!(fn set_ondisconnect(g, args) {
    set_handler(g, args.this().0, "ondisconnect", args.arg(0).0)
});

unsafe fn handler(g: *mut c_void, this: u64, name: &str) -> Js<u64> {
    unsafe {
        if !is_hid(this) {
            return type_error(g, "Illegal invocation");
        }
        let v = get(g, INNER.get(), name);
        Ok(if events::is_callable(g, v) { v } else { NULL })
    }
}

unsafe fn set_handler(g: *mut c_void, this: u64, name: &str, v: u64) -> Js<u64> {
    unsafe {
        if !is_hid(this) {
            return type_error(g, "Illegal invocation");
        }
        let v = if events::is_callable(g, v) { v } else { NULL };
        define(g, INNER.get(), name, v, 2);
        refresh(g);
        Ok(UNDEF)
    }
}

/// A new inner target for the page; the old one, and all the old page put on it, is let go.
unsafe fn new_inner(g: *mut c_void) {
    unsafe {
        let old = INNER.replace(0);
        if old != 0 {
            redjs_unprotect(g, old);
        }
        if let Ok(inner) = support::construct(g, fns().event_target, &[]) {
            redjs_protect(g, inner);
            INNER.set(inner);
        }
    }
}

/// A reload, or the end: the watch stops, the page's listeners and handlers go, and so does
/// what it put on `hid`.
fn reset(again: bool) {
    ROUND.set(ROUND.get() + 1);
    WATCH.take();
    ANNOUNCED.take();
    let (g, hid) = HID.get();
    if hid == 0 {
        return;
    }
    let g = g as *mut c_void;
    // SAFETY: on the JS thread; `hid` and the functions taken at install are protected.
    unsafe {
        glue::rjs_define(g, hid, with_state(g, |s| s.s_listeners), UNDEF, 0);
        let f = fns();
        if let Ok(keys) = call(g, f.own_keys, UNDEF, &[hid]) {
            for i in 0..array_len(g, keys) {
                let _ = call(g, f.delete_property, UNDEF, &[hid, get_i(g, keys, i)]);
            }
        }
        if again {
            new_inner(g);
        } else if let old @ 1.. = INNER.replace(0) {
            redjs_unprotect(g, old);
        }
    }
}

pub(super) unsafe fn install(g: *mut c_void) -> u64 {
    unsafe {
        let global = glue::rjs_global(g);
        let event_target = get(g, global, "EventTarget");
        let target_proto = get(g, event_target, "prototype");
        let reflect = get(g, global, "Reflect");
        let fns = Fns {
            event_target,
            add: get(g, target_proto, "addEventListener"),
            remove: get(g, target_proto, "removeEventListener"),
            dispatch: get(g, target_proto, "dispatchEvent"),
            composed_path: get(
                g,
                get(g, get(g, global, "Event"), "prototype"),
                "composedPath",
            ),
            own_keys: get(g, reflect, "ownKeys"),
            delete_property: get(g, reflect, "deleteProperty"),
            target_getter: make_fn(g, "get target", 0, get_event_target),
            current_target_getter: make_fn(g, "get currentTarget", 0, get_event_current_target),
            path_method: make_fn(g, "composedPath", 0, event_composed_path),
            on_abort: make_fn(g, "", 0, on_abort),
        };
        for f in [
            fns.event_target,
            fns.add,
            fns.remove,
            fns.dispatch,
            fns.composed_path,
            fns.own_keys,
            fns.delete_property,
            fns.target_getter,
            fns.current_target_getter,
            fns.path_method,
            fns.on_abort,
        ] {
            redjs_protect(g, f);
        }
        FNS.set(Some(fns));
        let class = support::class(
            g,
            &ClassSpec {
                name: "Hid",
                arity: 0,
                construct: None,
                parent_proto: target_proto,
                methods: &[
                    ("open", 1, super::device::OPEN_FN),
                    ("list", 0, hid_list),
                    ("addEventListener", 2, hid_listen),
                    ("removeEventListener", 2, hid_unlisten),
                    ("dispatchEvent", 1, hid_dispatch),
                ],
                getters: &[],
                accessors: &[
                    ("onconnect", get_onconnect, set_onconnect),
                    ("ondisconnect", get_ondisconnect, set_ondisconnect),
                ],
            },
        );
        let hid = new_object(g, class.proto);
        redjs_protect(g, hid);
        HID.set((g as usize, hid));
        new_inner(g);
        crate::js::on_reload(|_| reset(true));
        crate::js::on_shutdown(|_| reset(false));
        hid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str) -> DeviceInfo {
        let mut d = DeviceInfo::default();
        d.id = id.into();
        d.vendor_id = 0x1209;
        d
    }

    #[test]
    fn devices_gone_are_told_before_devices_come_and_the_rest_is_quiet() {
        let mut announced = vec![device("a"), device("b")];
        let changes = announce(&mut announced, vec![device("b"), device("c")]);
        assert_eq!(
            changes,
            [
                Change::Disconnected(device("a")),
                Change::Connected(device("c"))
            ]
        );
        assert!(announce(&mut announced, vec![device("c"), device("b")]).is_empty());
    }
}
