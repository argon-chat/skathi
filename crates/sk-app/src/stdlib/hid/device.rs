//! `hid.open`, `hid.list` and `HidDevice`: every call goes to the device's own thread in sk-hid
//! and settles on the JS thread through the shared queue of finished work; input reports wait in
//! sk-hid until the pump hands them to `inputreport` listeners.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use sk_hid::{Code, DeviceInfo, Reply};
use sk_runtime::host;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;

use super::rules::{Filter, Rules};
use crate::stdlib::support::failure::{code_of, name_of, Access, Failure};
use crate::stdlib::support::tasks::{self, opt, pending_exception, Bad};
use crate::stdlib::support::{self, *};
use crate::stdlib::time::ms_arg;

/// Devices open at once; past it `hid.open` rejects with `EMFILE`.
const LIMIT: usize = 16;
/// The longest feature report `receiveFeatureReport` asks for.
const MOST_FEATURE: usize = 4096;
/// A timeout past 30 days is no timeout.
const NO_LIMIT_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;

static OPEN: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// One of the [`LIMIT`] places, given back when the device's thread ends.
struct Place;

impl Place {
    fn take() -> Option<Place> {
        OPEN.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < LIMIT).then_some(n + 1)
        })
        .ok()
        .map(|_| Place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Live {
    id: u64,
    device: sk_hid::Device,
    closed: AtomicBool,
}

impl Live {
    fn close(&self, done: Reply<()>) {
        self.closed.store(true, Ordering::Release);
        self.device.close(done);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

fn failure(what: &str, e: &sk_hid::Error) -> Failure {
    let code = match e.code {
        Code::System => e.os.map_or("EIO", code_of),
        c => c.name(),
    };
    Failure {
        name: if code == "ECANCELED" {
            "AbortError"
        } else {
            name_of(code, Access::Read)
        },
        code: Some(code),
        os_error: e.os,
        path: None,
        message: format!("{what}: {}", e.detail),
    }
}

fn refusal(rules: &Rules, d: &DeviceInfo) -> sk_hid::Error {
    let detail = if rules.embedded {
        "the device is not allowed by the program this app is embedded in; it allows devices with Builder::allow_hid".to_string()
    } else {
        format!(
            "the device is not covered by \"permissions.hid\" of sk.config.json; add \"permissions\": {{ \"hid\": [{{ \"vendorId\": \"{:04x}\", \"productId\": \"{:04x}\" }}] }}",
            d.vendor_id, d.product_id
        )
    };
    sk_hid::Error::new(Code::Forbidden, detail)
}

fn no_rules(rules: &Rules) -> sk_hid::Error {
    let detail = if rules.embedded {
        "the program this app is embedded in allows no HID device; it allows them with Builder::allow_hid"
    } else {
        "\"permissions.hid\" of sk.config.json allows no device; add \"permissions\": { \"hid\": [{ \"vendorId\": \"<four hex digits>\" }] }"
    };
    sk_hid::Error::new(Code::Forbidden, detail)
}

/// A promise and the reply that settles it on the JS thread with what `then` makes of the
/// outcome: `Ok` resolves, `Err` rejects.
unsafe fn promise_of<R: Send + 'static>(
    g: *mut c_void,
    then: impl FnOnce(*mut c_void, sk_hid::Result<R>) -> Result<u64, u64> + Send + 'static,
) -> (u64, Reply<R>) {
    unsafe {
        let (promise, settler) = host::deferred(g);
        let owner = tasks::owner(g);
        let g = g as usize;
        let reply: Reply<R> = Box::new(move |r| {
            tasks::finish(
                owner,
                Box::new(move || {
                    let g = g as *mut c_void;
                    let outcome = then(g, r);
                    settler.settle(g, outcome);
                }),
            );
        });
        (promise, reply)
    }
}

unsafe fn made(g: *mut c_void, v: Js<u64>) -> Result<u64, u64> {
    unsafe { v.map_err(|Thrown| pending_exception(g)) }
}

pub(super) unsafe fn info_object(g: *mut c_void, d: &DeviceInfo) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "id", js_string(g, &d.id), 0);
        define(g, o, "vendorId", enc_f64(f64::from(d.vendor_id)), 0);
        define(g, o, "productId", enc_f64(f64::from(d.product_id)), 0);
        for (key, value) in [
            ("product", &d.product),
            ("manufacturer", &d.manufacturer),
            ("serialNumber", &d.serial_number),
        ] {
            if let Some(v) = value {
                define(g, o, key, js_string(g, v), 0);
            }
        }
        if let Some(n) = d.interface {
            define(g, o, "interface", enc_f64(f64::from(n)), 0);
        }
        let collections = new_array(g);
        for (i, c) in d.collections.iter().enumerate() {
            let co = new_object(g, UNDEF);
            define(g, co, "usagePage", enc_f64(f64::from(c.usage_page)), 0);
            define(g, co, "usage", enc_f64(f64::from(c.usage)), 0);
            for (key, reports) in [
                ("inputReports", &c.input),
                ("outputReports", &c.output),
                ("featureReports", &c.feature),
            ] {
                let ids = new_array(g);
                for (n, r) in reports.iter().enumerate() {
                    set_i(g, ids, n as u32, enc_f64(f64::from(r.id)));
                }
                define(g, co, key, ids, 0);
            }
            set_i(g, collections, i as u32, co);
        }
        define(g, o, "collections", collections, 0);
        o
    }
}

/// A whole number from 0 to `max` in the bag, if it is there.
unsafe fn small(
    g: *mut c_void,
    bag: u64,
    name: &str,
    max: u32,
    what: &str,
) -> Result<Option<u32>, Bad> {
    unsafe {
        let v = opt(g, bag, name)?;
        if v == UNDEF {
            return Ok(None);
        }
        let n = support::count(g, v, &format!("{what}: {name}"))?;
        match u32::try_from(n) {
            Ok(n) if n <= max => Ok(Some(n)),
            _ => Err(Failure::argument(
                "RangeError",
                format!("{what}: {name} must be from 0 to {max:#x}"),
            )
            .into()),
        }
    }
}

pub(super) unsafe fn filter_from(g: *mut c_void, bag: u64, what: &str) -> Result<Filter, Bad> {
    unsafe {
        let id = |name: &str| -> Result<Option<u16>, Bad> {
            Ok(small(g, bag, name, 0xffff, what)?.map(|n| n as u16))
        };
        let serial = opt(g, bag, "serialNumber")?;
        let usage_page = id("usagePage")?;
        let usage = id("usage")?;
        if usage.is_some() && usage_page.is_none() {
            return Err(Failure::argument(
                "TypeError",
                format!("{what}: usage means nothing without usagePage; add the page it is on"),
            )
            .into());
        }
        Ok(Filter {
            vendor_id: id("vendorId")?,
            product_id: id("productId")?,
            serial_number: if serial == UNDEF {
                None
            } else {
                Some(support::string(
                    g,
                    serial,
                    &format!("{what}: serialNumber"),
                )?)
            },
            interface: small(g, bag, "interface", 0xff, what)?.map(|n| n as u8),
            usage_page,
            usage,
        })
    }
}

unsafe fn span(g: *mut c_void, bag: u64, what: &str) -> Result<Option<Duration>, Bad> {
    unsafe {
        let v = opt(g, bag, "timeout")?;
        if v == UNDEF {
            return Ok(None);
        }
        let ms = ms_arg(g, v, &format!("{what}: timeout"))?;
        if ms < 0.0 {
            return Err(Failure::argument(
                "RangeError",
                format!("{what}: timeout must not be negative"),
            )
            .into());
        }
        if ms > NO_LIMIT_MS {
            return Ok(None);
        }
        Ok(Duration::try_from_secs_f64(ms / 1000.0).ok())
    }
}

unsafe fn report_id(g: *mut c_void, v: u64, what: &str) -> Result<u8, Bad> {
    unsafe {
        let n = support::count(g, v, &format!("{what}: reportId"))?;
        u8::try_from(n).map_err(|_| {
            Failure::argument(
                "RangeError",
                format!("{what}: reportId must be from 0 to 255"),
            )
            .into()
        })
    }
}

struct DeviceState {
    live: Arc<Live>,
    /// Calls not answered yet: the device stays alive for them.
    pending: usize,
    /// `disconnect` was dispatched.
    gone: bool,
    protected: bool,
    /// Input reports are kept for the page.
    listening: bool,
}

impl Drop for DeviceState {
    fn drop(&mut self) {
        self.live.close(Box::new(|_| {}));
    }
}

support::host_state!(
    device_state,
    device_state_new,
    DeviceState,
    HID_DEVICE,
    "HidDevice"
);

thread_local! {
    /// The devices kept alive, by id: only those hear of input reports and an unplug.
    static LISTENED: RefCell<HashMap<u64, (usize, u64)>> = Default::default();
    /// Every device opened on this thread, which a reload closes.
    static MADE: RefCell<Vec<Weak<Live>>> = const { RefCell::new(Vec::new()) };
    /// Counts this thread's reloads: a device opened across one belongs to no page.
    static PAGE: Cell<u64> = const { Cell::new(0) };
}

/// Keeps the device alive while a call waits or, until it closes, something listens; sk-hid
/// keeps input reports only while something listens for them.
unsafe fn refresh(g: *mut c_void, this: u64, st: &mut DeviceState) {
    unsafe {
        let open = !st.live.is_closed() && !st.gone && (st.protected || !st.live.device.is_gone());
        let input = open && events::has_listener(g, this, "inputreport");
        if input != st.listening {
            st.listening = input;
            st.live.device.listen(input);
        }
        let wanted =
            st.pending > 0 || (open && (input || events::has_listener(g, this, "disconnect")));
        if wanted == st.protected {
            return;
        }
        st.protected = wanted;
        let id = st.live.id;
        if wanted {
            redjs_protect(g, this);
            LISTENED.with(|l| l.borrow_mut().insert(id, (g as usize, this)));
        } else {
            LISTENED.with(|l| l.borrow_mut().remove(&id));
            redjs_unprotect(g, this);
        }
    }
}

/// A call on the device: `answer` makes the value of what it returns.
unsafe fn call<R: Send + 'static>(
    g: *mut c_void,
    this: u64,
    st: &mut DeviceState,
    what: &'static str,
    answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
) -> (u64, Reply<R>) {
    unsafe {
        st.pending += 1;
        refresh(g, this, st);
        promise_of(g, move |g, r| {
            let outcome = match r {
                Ok(v) => made(g, answer(g, v)),
                Err(e) => Err(failure(what, &e).to_js(g)),
            };
            if let Ok(st) = device_state(g, this) {
                st.pending -= 1;
                refresh(g, this, st);
            }
            outcome
        })
    }
}

/// Hands the reports waiting to the page's listeners.
fn on_input(id: u64) {
    let Some((g, this)) = LISTENED.with(|l| l.borrow().get(&id).copied()) else {
        return;
    };
    let g = g as *mut c_void;
    // SAFETY: on the JS thread, in the pump; `this` is protected while it is in `LISTENED`.
    unsafe {
        redjs_protect(g, this);
        let reports = match device_state(g, this) {
            Ok(st) => st.live.device.take(),
            Err(_) => Vec::new(),
        };
        for r in reports {
            // A listener may have closed the device.
            if device_state(g, this).is_ok_and(|st| st.live.is_closed()) {
                break;
            }
            let event = events::new_trusted_event(g, "inputreport");
            define(g, event, "reportId", enc_f64(f64::from(r.id)), 2);
            if let Ok(data) = tasks::uint8_array(g, r.data) {
                define(g, event, "data", data, 2);
            }
            define(g, event, "dropped", enc_f64(r.dropped as f64), 2);
            events::dispatch(g, this, event);
        }
        if let Ok(st) = device_state(g, this) {
            refresh(g, this, st);
        }
        redjs_unprotect(g, this);
    }
}

fn on_gone(id: u64) {
    let Some((g, this)) = LISTENED.with(|l| l.borrow().get(&id).copied()) else {
        return;
    };
    let g = g as *mut c_void;
    // SAFETY: on the JS thread, in the pump; `this` is protected while it is in `LISTENED`.
    unsafe {
        redjs_protect(g, this);
        if let Ok(st) = device_state(g, this) {
            st.gone = true;
        }
        events::dispatch(g, this, events::new_trusted_event(g, "disconnect"));
        if let Ok(st) = device_state(g, this) {
            refresh(g, this, st);
        }
        redjs_unprotect(g, this);
    }
}

fn close_all() {
    PAGE.with(|p| p.set(p.get() + 1));
    let made = MADE.with(|m| std::mem::take(&mut *m.borrow_mut()));
    for live in made.iter().filter_map(Weak::upgrade) {
        live.close(Box::new(|_| {}));
    }
    // The old page's devices hear nothing more; a call still waiting unprotects its device when
    // it is answered.
    let listened: Vec<(usize, u64)> =
        LISTENED.with(|l| l.borrow_mut().drain().map(|(_, v)| v).collect());
    for (g, this) in listened {
        let g = g as *mut c_void;
        // SAFETY: on the JS thread; `this` is protected while it is in `LISTENED`.
        unsafe {
            if let Ok(st) = device_state(g, this) {
                refresh(g, this, st);
            }
        }
    }
}

std_fn!(fn device_send_report(g, args) {
    send(g, args.this().0, args.arg(0).0, args.arg(1).0, args.arg(2).0, false)
});

std_fn!(fn device_send_feature_report(g, args) {
    send(g, args.this().0, args.arg(0).0, args.arg(1).0, args.arg(2).0, true)
});

unsafe fn send(g: *mut c_void, this: u64, id: u64, data: u64, bag: u64, feature: bool) -> Js<u64> {
    unsafe {
        let what = if feature {
            "device.sendFeatureReport"
        } else {
            "device.sendReport"
        };
        device_state(g, this)?;
        Ok(tasks::promised(g, || {
            let id = report_id(g, id, what)?;
            let data = support::bytes_arg(g, data, &format!("{what}: the data"))?.to_vec();
            let timeout = span(g, bag, what)?;
            // Taken once the arguments are read: a getter among them may call this device.
            let st = device_state(g, this)?;
            let (promise, reply) = call(g, this, st, what, tasks::resolved_undefined);
            if feature {
                st.live.device.send_feature_report(id, data, timeout, reply);
            } else {
                st.live.device.send_report(id, data, timeout, reply);
            }
            Ok(promise)
        }))
    }
}

std_fn!(fn device_receive_feature_report(g, args) {
    let what = "device.receiveFeatureReport";
    let this = args.this().0;
    device_state(g, this)?;
    let (id, bag) = (args.arg(0).0, args.arg(1).0);
    Ok(tasks::promised(g, || {
        let id = report_id(g, id, what)?;
        let length = match small(g, bag, "length", MOST_FEATURE as u32, what)? {
            Some(0) => return Err(Failure::argument("RangeError", format!("{what}: length must be from 1 to {MOST_FEATURE}")).into()),
            n => n.map(|n| n as usize),
        };
        let timeout = span(g, bag, what)?;
        let st = device_state(g, this)?;
        let (promise, reply) = call(g, this, st, what, |g, bytes| unsafe { tasks::uint8_array(g, bytes) });
        st.live.device.receive_feature_report(id, length, timeout, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_get_report_descriptor(g, args) {
    let st = device_state(g, args.this().0)?;
    Ok(match st.live.device.report_descriptor() {
        Ok(bytes) => match tasks::uint8_array(g, bytes) {
            Ok(a) => host::resolved(g, a),
            Err(Thrown) => host::rejected_with(g, pending_exception(g)),
        },
        Err(e) => host::rejected_with(g, failure("device.getReportDescriptor", &e).to_js(g)),
    })
});

std_fn!(fn device_close(g, args) {
    let this = args.this().0;
    let st = device_state(g, this)?;
    let (promise, reply) = call(g, this, st, "device.close", tasks::resolved_undefined);
    st.live.close(reply);
    Ok(promise)
});

std_fn!(fn device_info(g, args) {
    let this = args.this().0;
    device_state(g, this)?;
    Ok(support::slot_get(g, this, "info"))
});

unsafe fn handler_get(g: *mut c_void, this: u64, slot: &'static str) -> Js<u64> {
    unsafe {
        device_state(g, this)?;
        let v = support::slot_get(g, this, slot);
        Ok(if events::is_callable(g, v) { v } else { NULL })
    }
}

unsafe fn handler_set(g: *mut c_void, this: u64, slot: &'static str, v: u64) -> Js<u64> {
    unsafe {
        device_state(g, this)?;
        support::slot_set(
            g,
            this,
            slot,
            if events::is_callable(g, v) { v } else { NULL },
        );
        refresh(g, this, device_state(g, this)?);
        Ok(UNDEF)
    }
}

std_fn!(fn get_ondisconnect(g, args) {
    handler_get(g, args.this().0, "ondisconnect")
});

std_fn!(fn set_ondisconnect(g, args) {
    handler_set(g, args.this().0, "ondisconnect", args.arg(0).0)
});

std_fn!(fn get_oninputreport(g, args) {
    handler_get(g, args.this().0, "oninputreport")
});

std_fn!(fn set_oninputreport(g, args) {
    handler_set(g, args.this().0, "oninputreport", args.arg(0).0)
});

unsafe fn call_js(g: *mut c_void, f: u64, this: u64, args: &[u64]) -> Js<u64> {
    unsafe {
        sk_runtime::redjs::webapi::util::call(g, f, this, args).map_err(|e| {
            glue::rjs_throw(g, e);
            Thrown
        })
    }
}

/// `EventTarget`'s own method on this device, then whether it is still listened to.
unsafe fn listeners(g: *mut c_void, this: u64, method: &str, args: &[u64]) -> Js<u64> {
    unsafe {
        let target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
        call_js(g, get(g, target, method), this, args)?;
        let st = device_state(g, this)?;
        refresh(g, this, st);
        Ok(UNDEF)
    }
}

std_fn!(fn device_listen(g, args) {
    listeners(g, args.this().0, "addEventListener", &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

std_fn!(fn device_unlisten(g, args) {
    listeners(g, args.this().0, "removeEventListener", &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

/// The devices there are, as the rules show them.
pub(super) fn shown_by(rules: &Rules, all: &[DeviceInfo]) -> Vec<DeviceInfo> {
    all.iter().filter_map(|d| rules.shown(d)).collect()
}

fn described(d: &DeviceInfo) -> String {
    let mut s = format!("{:04x}:{:04x}", d.vendor_id, d.product_id);
    if let Some(n) = &d.serial_number {
        s.push_str(&format!(" serial {n}"));
    }
    if let Some(n) = d.interface {
        s.push_str(&format!(" interface {n}"));
    }
    s
}

/// What `hid.open` was given: a device from `list()` or an event, or a filter.
enum Wanted {
    Id(String),
    Filter(Filter),
}

fn choose(wanted: Wanted, rules: Rules) -> sk_hid::Choose {
    Box::new(move |all: &[DeviceInfo]| {
        let found = match wanted {
            Wanted::Id(id) => {
                let d = all.iter().find(|d| d.id == id).ok_or_else(|| {
                    sk_hid::Error::new(
                        Code::NotFound,
                        "the device is no longer there; list the devices again",
                    )
                })?;
                if rules.shown(d).is_none() {
                    return Err(refusal(&rules, d));
                }
                d.clone()
            }
            Wanted::Filter(filter) => {
                let picked: Vec<&DeviceInfo> = all
                    .iter()
                    .filter(|d| rules.shown(d).is_some_and(|s| filter.picks(&s)))
                    .collect();
                match picked.as_slice() {
                    [one] => (*one).clone(),
                    [] => {
                        return Err(sk_hid::Error::new(
                            Code::NotFound,
                            "no device \"permissions.hid\" allows matches the filter",
                        ))
                    }
                    many => {
                        let list: Vec<String> = many.iter().map(|d| described(d)).collect();
                        return Err(sk_hid::Error::new(
                            Code::Invalid,
                            format!(
                                "{} devices match the filter: {}; name one by its serialNumber or interface, or open one from hid.list()",
                                many.len(),
                                list.join(", ")
                            ),
                        ));
                    }
                }
            }
        };
        let keep = rules.allowed(&found);
        Ok((found, keep))
    })
}

std_fn!(fn hid_open(g, args) {
    let what = "hid.open";
    let v = args.arg(0).0;
    Ok(tasks::promised(g, || {
        if !is_cell(v) || kind(g, v) == KIND_STRING {
            return Err(Failure::argument("TypeError", format!("{what}: pass a device from hid.list() or a filter such as {{ vendorId: 0x1209 }}")).into());
        }
        let id = opt(g, v, "id")?;
        let wanted = if id == UNDEF {
            Wanted::Filter(filter_from(g, v, what)?)
        } else {
            Wanted::Id(support::string(g, id, &format!("{what}: id"))?)
        };
        let rules = Rules::current();
        if rules.is_empty() {
            return Err(failure(what, &no_rules(&rules)).into());
        }
        let Some(place) = Place::take() else {
            return Err(Failure::new(
                "QuotaExceededError",
                "EMFILE",
                format!("{what}: {LIMIT} devices are already open; close the ones you are done with (await using closes one at the end of its block)"),
            )
            .into());
        };
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let page = PAGE.with(|p| p.get());
        let (promise, reply) = promise_of(g, move |g, r: sk_hid::Result<sk_hid::Opened>| unsafe {
            let opened = match r {
                Ok(o) => o,
                Err(e) => return Err(failure(what, &e).to_js(g)),
            };
            let live = Arc::new(Live {
                id,
                device: opened.device,
                closed: AtomicBool::new(false),
            });
            if PAGE.with(|p| p.get()) != page {
                live.close(Box::new(|_| {}));
                let f = Failure::new("AbortError", "ECANCELED", format!("{what}: the page reloaded before the device opened"));
                return Err(f.to_js(g));
            }
            MADE.with(|m| {
                let mut m = m.borrow_mut();
                m.retain(|w| w.strong_count() > 0);
                m.push(Arc::downgrade(&live));
            });
            let this = device_state_new(g, DeviceState {
                live,
                pending: 0,
                gone: false,
                protected: false,
                listening: false,
            });
            support::slot_set(g, this, "info", info_object(g, &opened.info));
            Ok(this)
        });
        let owner = tasks::owner(g);
        let input: Box<dyn Fn() + Send + Sync> = Box::new(move || {
            tasks::finish(owner, Box::new(move || on_input(id)));
        });
        let gone: Box<dyn FnOnce() + Send> = Box::new(move || {
            drop(place);
            tasks::finish(owner, Box::new(move || on_gone(id)));
        });
        if let Err(e) = sk_hid::open(choose(wanted, rules), input, gone, reply) {
            let e = sk_hid::Error::system(&e, "starting the device's thread");
            return Err(failure(what, &e).into());
        }
        Ok(promise)
    }))
});

pub(super) const OPEN_FN: HostFn = hid_open;

pub(super) unsafe fn install(g: *mut c_void) {
    unsafe {
        let event_target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
        let class = support::class(
            g,
            &ClassSpec {
                name: "HidDevice",
                arity: 0,
                construct: None,
                parent_proto: event_target,
                methods: &[
                    ("sendReport", 2, device_send_report),
                    ("sendFeatureReport", 2, device_send_feature_report),
                    ("receiveFeatureReport", 1, device_receive_feature_report),
                    ("getReportDescriptor", 0, device_get_report_descriptor),
                    ("close", 0, device_close),
                    ("addEventListener", 2, device_listen),
                    ("removeEventListener", 2, device_unlisten),
                ],
                getters: &[("info", device_info)],
                accessors: &[
                    ("oninputreport", get_oninputreport, set_oninputreport),
                    ("ondisconnect", get_ondisconnect, set_ondisconnect),
                ],
            },
        );
        support::symbol_method(
            g,
            class.proto,
            "asyncDispose",
            "[Symbol.asyncDispose]",
            device_close,
        );
    }
    crate::js::on_reload(|_| close_all());
    crate::js::on_shutdown(|_| close_all());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::HidRule;
    use sk_hid::{Collection, Report};

    fn device(id: &str, serial: &str, page: u16) -> DeviceInfo {
        let mut c = Collection::default();
        c.usage_page = page;
        c.usage = 1;
        c.input = vec![Report { id: 1, len: 63 }];
        let mut d = DeviceInfo::default();
        d.id = id.into();
        d.vendor_id = 0x1209;
        d.product_id = 0x0001;
        d.serial_number = Some(serial.into());
        d.interface = Some(2);
        d.collections = vec![c];
        d
    }

    fn chosen(
        wanted: Wanted,
        rules: Vec<HidRule>,
        all: &[DeviceInfo],
    ) -> sk_hid::Result<(String, Vec<usize>)> {
        choose(wanted, Rules::with(rules))(all).map(|(d, keep)| (d.id, keep))
    }

    #[test]
    fn a_filter_opens_the_one_device_it_picks_and_never_one_the_rules_leave_out() {
        let all = [
            device("a", "SKPROBE01", 0xff00),
            device("b", "SKPROBE02", 0xff00),
        ];
        let vendor = || vec![HidRule::new(0x1209)];
        let filter = |serial: Option<&str>| {
            Wanted::Filter(Filter {
                vendor_id: Some(0x1209),
                serial_number: serial.map(str::to_string),
                ..Filter::default()
            })
        };
        assert_eq!(
            chosen(filter(Some("SKPROBE02")), vendor(), &all).unwrap(),
            ("b".into(), vec![0])
        );
        assert_eq!(
            chosen(filter(None), vendor(), &all).unwrap_err().code,
            Code::Invalid
        );
        assert_eq!(
            chosen(filter(Some("SKPROBE03")), vendor(), &all)
                .unwrap_err()
                .code,
            Code::NotFound
        );
        let one = vec![HidRule::new(0x1209).serial_number("SKPROBE01")];
        assert_eq!(chosen(filter(None), one.clone(), &all).unwrap().0, "a");
        assert_eq!(
            chosen(Wanted::Id("b".into()), one, &all).unwrap_err().code,
            Code::Forbidden
        );
        assert_eq!(
            chosen(Wanted::Id("c".into()), vendor(), &all)
                .unwrap_err()
                .code,
            Code::NotFound
        );
    }
}
