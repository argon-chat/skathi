//! The `serial` object: `serial.list()`, and `connect` and `disconnect` for the ports the rules
//! allow. The system is watched while the page listens.
//!
//! Listeners live on an EventTarget of the page's own, made again on a reload, so nothing the
//! old page added fires or keeps the watch running. Events report `serial` as their target.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::Mutex;

use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;
use sk_serial::{PortInfo, Usb};

use super::rules::Rules;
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
    /// The `serial` object and the context it lives in.
    static SERIAL: Cell<(usize, u64)> = const { Cell::new((0, 0)) };
    /// Where the page's listeners and handlers are kept.
    static INNER: Cell<u64> = const { Cell::new(0) };
    static FNS: Cell<Option<Fns>> = const { Cell::new(None) };
    static WATCH: RefCell<Option<sk_serial::Watch>> = const { RefCell::new(None) };
    /// Counts starts and stops of the watch and reloads: lists from an older count are dropped.
    static ROUND: Cell<u64> = const { Cell::new(0) };
    /// The allowed ports the page knows of; `None` until the watch's first list.
    static ANNOUNCED: RefCell<Option<Vec<Announced>>> = const { RefCell::new(None) };
}

/// The calls waiting for the enumeration under way.
static LISTING: Mutex<Option<Vec<Settle<Vec<PortInfo>>>>> = Mutex::new(None);

fn allowed(rules: &Rules, port: &PortInfo) -> bool {
    let names: Vec<&str> = std::iter::once(port.path.as_str())
        .chain(port.aliases.iter().map(String::as_str))
        .collect();
    rules.allows(&names, port.usb.as_ref())
}

/// A port the page was told of, as it was told, and the device it turned out to be.
#[derive(Debug)]
struct Announced {
    info: PortInfo,
    usb: Option<Usb>,
}

impl Announced {
    fn is(&self, port: &PortInfo) -> bool {
        self.info.path == port.path
            && match (&self.usb, &port.usb) {
                (Some(a), Some(b)) => {
                    a.vendor_id == b.vendor_id
                        && a.product_id == b.product_id
                        && agree(&a.serial_number, &b.serial_number)
                        && agree(&a.interface, &b.interface)
                }
                _ => true,
            }
    }

    fn learn(&mut self, usb: &Option<Usb>) {
        let Some(new) = usb else { return };
        match &mut self.usb {
            None => self.usb = Some(new.clone()),
            Some(known) => {
                if known.serial_number.is_none() {
                    known.serial_number.clone_from(&new.serial_number);
                }
                if known.interface.is_none() {
                    known.interface = new.interface;
                }
            }
        }
    }
}

/// A value one side does not know yet is not a difference.
fn agree<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Change {
    Connected(PortInfo),
    Disconnected(PortInfo),
}

/// What the page is told when the allowed ports are now `now`: ports gone first, then ports
/// come. A port keeps what it was announced with until it goes; USB data a later list adds or
/// drops does not make it another port, another device on its path does.
fn announce(announced: &mut Vec<Announced>, now: Vec<PortInfo>) -> Vec<Change> {
    let mut seen = vec![false; now.len()];
    let mut changes = Vec::new();
    announced.retain_mut(|a| {
        let found = now
            .iter()
            .enumerate()
            .find(|(i, p)| !seen[*i] && a.is(p))
            .map(|(i, _)| i);
        match found {
            Some(i) => {
                seen[i] = true;
                a.learn(&now[i].usb);
                true
            }
            None => {
                changes.push(Change::Disconnected(a.info.clone()));
                false
            }
        }
    });
    for (port, seen) in now.into_iter().zip(seen) {
        if !seen {
            changes.push(Change::Connected(port.clone()));
            announced.push(Announced {
                usb: port.usb.clone(),
                info: port,
            });
        }
    }
    changes
}

unsafe fn info_object(g: *mut c_void, port: &PortInfo) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "path", js_string(g, &port.path), 0);
        define(g, o, "name", js_string(g, &port.name), 0);
        if let Some(usb) = &port.usb {
            let u = new_object(g, UNDEF);
            define(g, u, "vendorId", enc_f64(f64::from(usb.vendor_id)), 0);
            define(g, u, "productId", enc_f64(f64::from(usb.product_id)), 0);
            for (key, value) in [
                ("serialNumber", &usb.serial_number),
                ("manufacturer", &usb.manufacturer),
                ("product", &usb.product),
            ] {
                if let Some(v) = value {
                    define(g, u, key, js_string(g, v), 0);
                }
            }
            if let Some(n) = usb.interface {
                define(g, u, "interface", enc_f64(f64::from(n)), 0);
            }
            define(g, o, "usb", u, 0);
        }
        let aliases = new_array(g);
        for (i, alias) in port.aliases.iter().enumerate() {
            set_i(g, aliases, i as u32, js_string(g, alias));
        }
        define(g, o, "aliases", aliases, 0);
        o
    }
}

fn listed(what: &str, r: std::io::Result<Vec<PortInfo>>) -> Result<Vec<PortInfo>, Failure> {
    r.map_err(|e| {
        let code = e.raw_os_error().map_or("EIO", code_of);
        Failure {
            name: name_of(code, Access::Read),
            code: Some(code),
            os_error: e.raw_os_error(),
            path: None,
            message: format!("{what}: the system did not list its serial ports: {e}"),
        }
    })
}

/// Settles every call waiting on the enumeration with what it found.
fn settle_all(result: Result<Vec<PortInfo>, Failure>) {
    let waiting = LISTING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    for settle in waiting {
        settle(result.clone());
    }
}

std_fn!(fn serial_list(g, _args) {
    const WHAT: &str = "serial.list";
    let (promise, settle) = tasks::settled_by(g, None, move |g, ports: Vec<PortInfo>| unsafe {
        let rules = Rules::current();
        let out = new_array(g);
        for (n, port) in ports.iter().filter(|p| allowed(&rules, p)).enumerate() {
            set_i(g, out, n as u32, info_object(g, port));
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
        .name("skathi-serial-list".into())
        .spawn(|| settle_all(tasks::guarded(WHAT, true, || listed(WHAT, sk_serial::list()))));
    if spawned.is_err() {
        settle_all(tasks::guarded(WHAT, false, || Ok(Vec::new())));
    }
    Ok(promise)
});

fn fns() -> Fns {
    FNS.get().expect("skathi:serial is installed")
}

/// The inner target as the page should see it: `serial`.
fn as_serial(v: u64) -> u64 {
    let inner = INNER.get();
    if inner != 0 && v == inner {
        SERIAL.get().1
    } else {
        v
    }
}

unsafe fn event_field(g: *mut c_void, event: u64, field: &str) -> Js<u64> {
    unsafe {
        match events::state_of(g, event) {
            Some(s) => Ok(as_serial(get(g, s, field))),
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
        set_i(g, path, i, as_serial(get_i(g, path, i)));
    }
    Ok(path)
});

/// Makes an event dispatched at the inner target name `serial` where it names its target.
unsafe fn as_from_serial(g: *mut c_void, event: u64) {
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

fn on_lists(round: u64, ports: Vec<PortInfo>) {
    if ROUND.get() != round {
        return;
    }
    let (g, serial) = SERIAL.get();
    if serial == 0 {
        return;
    }
    let rules = Rules::current();
    let now: Vec<PortInfo> = ports.into_iter().filter(|p| allowed(&rules, p)).collect();
    let changes = ANNOUNCED.with(|a| match &mut *a.borrow_mut() {
        Some(announced) => announce(announced, now),
        empty @ None => {
            let mut first = Vec::new();
            announce(&mut first, now);
            *empty = Some(first);
            Vec::new()
        }
    });
    let g = g as *mut c_void;
    for change in changes {
        if ROUND.get() != round {
            return;
        }
        let (kind, port) = match change {
            Change::Connected(p) => ("connect", p),
            Change::Disconnected(p) => ("disconnect", p),
        };
        // SAFETY: on the JS thread, in the pump; the inner target is protected.
        unsafe {
            let event = events::new_trusted_event(g, kind);
            define(g, event, "port", info_object(g, &port), 2);
            as_from_serial(g, event);
            events::dispatch(g, INNER.get(), event);
            refresh(g);
        }
    }
}

/// Starts the watch with the first listener or handler and stops it with the last.
unsafe fn refresh(g: *mut c_void) {
    unsafe {
        let serial = SERIAL.get().1;
        // What was added to `serial` itself, past these methods, never fires: it goes.
        glue::rjs_define(g, serial, with_state(g, |s| s.s_listeners), UNDEF, 0);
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
        match sk_serial::watch(move |ports| {
            tasks::finish(owner, Box::new(move || on_lists(round, ports)));
        }) {
            Ok(watch) => WATCH.set(Some(watch)),
            Err(e) => crate::window::advise(&format!(
                "skathi:serial: connect and disconnect do not fire: the system's notices of serial ports could not be watched ({e})"
            )),
        }
    }
}

std_fn!(fn on_abort(g, _args) {
    refresh(g);
    Ok(UNDEF)
});

fn is_serial(this: u64) -> bool {
    this != 0 && this == SERIAL.get().1
}

unsafe fn forward(g: *mut c_void, f: u64, args: &[u64]) -> Js<u64> {
    unsafe {
        call(g, f, INNER.get(), args).map_err(|e| {
            glue::rjs_throw(g, e);
            Thrown
        })
    }
}

std_fn!(fn serial_listen(g, args) {
    if !is_serial(args.this().0) {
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

std_fn!(fn serial_unlisten(g, args) {
    if !is_serial(args.this().0) {
        return type_error(g, "Illegal invocation");
    }
    forward(g, fns().remove, &[args.arg(0).0, args.arg(1).0, args.arg(2).0])?;
    refresh(g);
    Ok(UNDEF)
});

std_fn!(fn serial_dispatch(g, args) {
    if !is_serial(args.this().0) {
        return type_error(g, "Illegal invocation");
    }
    let event = args.arg(0).0;
    if events::state_of(g, event).is_some() {
        as_from_serial(g, event);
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
        if !is_serial(this) {
            return type_error(g, "Illegal invocation");
        }
        let v = get(g, INNER.get(), name);
        Ok(if events::is_callable(g, v) { v } else { NULL })
    }
}

unsafe fn set_handler(g: *mut c_void, this: u64, name: &str, v: u64) -> Js<u64> {
    unsafe {
        if !is_serial(this) {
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
/// what it put on `serial`.
fn reset(again: bool) {
    ROUND.set(ROUND.get() + 1);
    WATCH.take();
    ANNOUNCED.take();
    let (g, serial) = SERIAL.get();
    if serial == 0 {
        return;
    }
    let g = g as *mut c_void;
    // SAFETY: on the JS thread; `serial` and the functions taken at install are protected.
    unsafe {
        glue::rjs_define(g, serial, with_state(g, |s| s.s_listeners), UNDEF, 0);
        let f = fns();
        if let Ok(keys) = call(g, f.own_keys, UNDEF, &[serial]) {
            for i in 0..array_len(g, keys) {
                let _ = call(g, f.delete_property, UNDEF, &[serial, get_i(g, keys, i)]);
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
                name: "Serial",
                arity: 0,
                construct: None,
                parent_proto: target_proto,
                methods: &[
                    ("open", 2, super::port::OPEN_FN),
                    ("list", 0, serial_list),
                    ("addEventListener", 2, serial_listen),
                    ("removeEventListener", 2, serial_unlisten),
                    ("dispatchEvent", 1, serial_dispatch),
                ],
                getters: &[],
                accessors: &[
                    ("onconnect", get_onconnect, set_onconnect),
                    ("ondisconnect", get_ondisconnect, set_ondisconnect),
                ],
            },
        );
        let serial = new_object(g, class.proto);
        redjs_protect(g, serial);
        SERIAL.set((g as usize, serial));
        new_inner(g);
        crate::js::on_reload(|_| reset(true));
        crate::js::on_shutdown(|_| reset(false));
        serial
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::{SerialRule, SerialUsb};

    fn port(path: &str, usb: Option<(u16, &str)>, aliases: &[&str]) -> PortInfo {
        PortInfo {
            path: path.into(),
            name: path.into(),
            usb: usb.map(|(vendor_id, serial)| Usb {
                vendor_id,
                product_id: 0x0001,
                serial_number: Some(serial.into()),
                interface: Some(0),
                ..Default::default()
            }),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
        }
    }

    /// What the page hears as the watch hands on `lists`, the first being where it starts.
    fn heard(rules: &Rules, lists: Vec<Vec<PortInfo>>) -> Vec<Change> {
        let mut announced = Vec::new();
        let mut changes = Vec::new();
        for (n, list) in lists.into_iter().enumerate() {
            let now = list.into_iter().filter(|p| allowed(rules, p)).collect();
            let c = announce(&mut announced, now);
            if n > 0 {
                changes.extend(c);
            }
        }
        changes
    }

    #[test]
    fn a_port_is_listed_by_its_path_its_links_or_its_device() {
        let port = port(
            "/dev/ttyUSB0",
            Some((0x0403, "A50285BI")),
            &["/dev/serial/by-id/usb-FTDI_FT232R_USB_UART_A50285BI-if00-port0"],
        );
        assert!(allowed(&Rules::of(&["/dev/ttyUSB*"]), &port));
        assert!(allowed(
            &Rules::of(&["/dev/serial/by-id/usb-FTDI_*"]),
            &port
        ));
        assert!(!allowed(&Rules::of(&["/dev/ttyACM*"]), &port));
        let by_usb = Rules::with(vec![SerialRule::Usb(
            SerialUsb::new(0x0403).serial_number("A50285BI"),
        )]);
        assert!(allowed(&by_usb, &port));
        let other = Rules::with(vec![SerialRule::Usb(SerialUsb::new(0x1a86))]);
        assert!(!allowed(&other, &port));
    }

    #[test]
    fn a_port_a_rule_names_by_its_link_connects_once_the_link_is_there() {
        let link = "/dev/serial/by-id/usb-Skathi_Probe_SKPROBE01-if00";
        let rules = Rules::of(&["/dev/serial/by-id/usb-Skathi_*"]);
        let bare = port("/dev/ttyACM0", None, &[]);
        let linked = port("/dev/ttyACM0", None, &[link]);
        assert_eq!(
            heard(
                &rules,
                vec![
                    vec![],
                    vec![bare.clone()],
                    vec![linked.clone()],
                    vec![linked.clone()],
                    vec![]
                ]
            ),
            [
                Change::Connected(linked.clone()),
                Change::Disconnected(linked)
            ]
        );
    }

    #[test]
    fn usb_data_a_later_list_adds_does_not_make_another_port() {
        let rules = Rules::of(&["COM*"]);
        let early = port("COM9", None, &[]);
        let late = port("COM9", Some((0x1209, "SKPROBE01")), &[]);
        assert_eq!(
            heard(
                &rules,
                vec![
                    vec![],
                    vec![early.clone()],
                    vec![late.clone()],
                    vec![early.clone()],
                    vec![]
                ]
            ),
            [
                Change::Connected(early.clone()),
                Change::Disconnected(early)
            ]
        );
    }

    #[test]
    fn a_serial_number_a_later_list_adds_does_not_make_another_port() {
        let rules = Rules::of(&["COM*"]);
        let mut early = port("COM9", Some((0x1209, "SKPROBE01")), &[]);
        let usb = early.usb.as_mut().unwrap();
        usb.serial_number = None;
        usb.interface = None;
        let late = port("COM9", Some((0x1209, "SKPROBE01")), &[]);
        let other = port("COM9", Some((0x1209, "SKPROBE02")), &[]);
        assert_eq!(
            heard(
                &rules,
                vec![
                    vec![],
                    vec![early.clone()],
                    vec![late],
                    vec![early.clone()],
                    vec![other.clone()]
                ]
            ),
            [
                Change::Connected(early.clone()),
                Change::Disconnected(early),
                Change::Connected(other)
            ]
        );
    }

    #[test]
    fn another_device_on_the_same_path_goes_and_comes() {
        let rules = Rules::of(&["COM*"]);
        let first = port("COM9", Some((0x1209, "SKPROBE01")), &[]);
        let second = port("COM9", Some((0x1209, "SKPROBE02")), &[]);
        let unknown = port("COM9", None, &[]);
        assert_eq!(
            heard(
                &rules,
                vec![vec![first.clone()], vec![unknown], vec![second.clone()]]
            ),
            [Change::Disconnected(first), Change::Connected(second)]
        );
    }

    #[test]
    fn a_port_no_rule_allows_is_never_heard_of() {
        let rules = Rules::with(vec![SerialRule::Usb(SerialUsb::new(0x1209))]);
        let other = port("COM3", Some((0x0403, "A50285BI")), &[]);
        let probe = port("COM9", None, &[]);
        let probe_usb = port("COM9", Some((0x1209, "SKPROBE01")), &[]);
        assert_eq!(
            heard(
                &rules,
                vec![
                    vec![],
                    vec![other.clone(), probe],
                    vec![other, probe_usb.clone()],
                    vec![]
                ]
            ),
            [
                Change::Connected(probe_usb.clone()),
                Change::Disconnected(probe_usb)
            ]
        );
    }
}
