//! `usb.open`, `usb.list` and `UsbDevice`: every call goes to the device's own threads in sk-usb
//! and settles on the JS thread through the shared queue of finished work. A transfer given a
//! signal is aborted when the signal is.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use sk_runtime::host;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;
use sk_usb::{
    Code, Configuration, DeviceInfo, Direction, Kind, Recipient, Reply, RequestType, Setup,
};

use super::rules::{Filter, Rules};
use crate::stdlib::support::failure::{code_of, name_of, Access, Failure};
use crate::stdlib::support::tasks::{self, opt, pending_exception, Bad};
use crate::stdlib::support::{self, *};
use crate::stdlib::time::ms_arg;
use sk_runtime::redjs::webapi::abort;

/// Devices open at once; past it `usb.open` rejects with `EMFILE`.
const LIMIT: usize = 16;
/// A timeout past 30 days is no timeout.
const NO_LIMIT_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;

static OPEN: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Names the transfers for `abort`.
static CALLS: AtomicU64 = AtomicU64::new(1);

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
    device: sk_usb::Device,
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

pub(super) fn failure(what: &str, e: &sk_usb::Error) -> Failure {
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

fn refusal(rules: &Rules, d: &DeviceInfo) -> sk_usb::Error {
    let detail = if rules.embedded {
        "the device is not allowed by the program this app is embedded in; it allows devices with Builder::allow_usb".to_string()
    } else {
        format!(
            "the device is not covered by \"permissions.usb\" of sk.config.json; add \"permissions\": {{ \"usb\": [{{ \"vendorId\": \"{:04x}\", \"productId\": \"{:04x}\" }}] }}",
            d.vendor_id, d.product_id
        )
    };
    sk_usb::Error::new(Code::Forbidden, detail)
}

fn no_rules(rules: &Rules) -> sk_usb::Error {
    let detail = if rules.embedded {
        "the program this app is embedded in allows no USB device; it allows them with Builder::allow_usb"
    } else {
        "\"permissions.usb\" of sk.config.json allows no device; add \"permissions\": { \"usb\": [{ \"vendorId\": \"<four hex digits>\" }] }"
    };
    sk_usb::Error::new(Code::Forbidden, detail)
}

/// A promise and the reply that settles it on the JS thread with what `then` makes of the
/// outcome: `Ok` resolves, `Err` rejects.
unsafe fn promise_of<R: Send + 'static>(
    g: *mut c_void,
    then: impl FnOnce(*mut c_void, sk_usb::Result<R>) -> Result<u64, u64> + Send + 'static,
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

unsafe fn number(g: *mut c_void, o: u64, key: &str, n: impl Into<f64>) {
    unsafe { define(g, o, key, enc_f64(n.into()), 0) }
}

pub(super) unsafe fn info_object(g: *mut c_void, d: &DeviceInfo) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "id", js_string(g, &d.id), 0);
        number(g, o, "vendorId", d.vendor_id);
        number(g, o, "productId", d.product_id);
        number(g, o, "deviceClass", d.class);
        number(g, o, "deviceSubclass", d.subclass);
        number(g, o, "deviceProtocol", d.protocol);
        number(g, o, "deviceVersion", d.device_version);
        number(g, o, "usbVersion", d.usb_version);
        for (key, value) in [
            ("product", &d.product),
            ("manufacturer", &d.manufacturer),
            ("serialNumber", &d.serial_number),
        ] {
            if let Some(v) = value {
                define(g, o, key, js_string(g, v), 0);
            }
        }
        let interfaces = new_array(g);
        for (n, i) in d.interfaces.iter().enumerate() {
            let io = new_object(g, UNDEF);
            number(g, io, "interfaceNumber", i.number);
            number(g, io, "interfaceClass", i.class);
            number(g, io, "interfaceSubclass", i.subclass);
            number(g, io, "interfaceProtocol", i.protocol);
            if let Some(name) = &i.name {
                define(g, io, "name", js_string(g, name), 0);
            }
            if let Some(driver) = &i.driver {
                define(g, io, "driver", js_string(g, driver), 0);
            }
            set_i(g, interfaces, n as u32, io);
        }
        define(g, o, "interfaces", interfaces, 0);
        o
    }
}

unsafe fn configuration_object(g: *mut c_void, c: &Configuration) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        number(g, o, "configurationValue", c.value);
        let interfaces = new_array(g);
        for (n, i) in c.interfaces.iter().enumerate() {
            let io = new_object(g, UNDEF);
            number(g, io, "interfaceNumber", i.number);
            let alternates = new_array(g);
            for (m, a) in i.alternates.iter().enumerate() {
                let ao = new_object(g, UNDEF);
                number(g, ao, "alternateSetting", a.setting);
                number(g, ao, "interfaceClass", a.class);
                number(g, ao, "interfaceSubclass", a.subclass);
                number(g, ao, "interfaceProtocol", a.protocol);
                let endpoints = new_array(g);
                for (k, e) in a.endpoints.iter().enumerate() {
                    let eo = new_object(g, UNDEF);
                    number(g, eo, "endpointNumber", e.number);
                    let direction = if e.direction == Direction::In {
                        "in"
                    } else {
                        "out"
                    };
                    define(g, eo, "direction", js_string(g, direction), 0);
                    let kind = match e.kind {
                        Kind::Bulk => "bulk",
                        Kind::Interrupt => "interrupt",
                        Kind::Isochronous => "isochronous",
                    };
                    define(g, eo, "type", js_string(g, kind), 0);
                    number(g, eo, "packetSize", e.packet_size as f64);
                    set_i(g, endpoints, k as u32, eo);
                }
                define(g, ao, "endpoints", endpoints, 0);
                set_i(g, alternates, m as u32, ao);
            }
            define(g, io, "alternates", alternates, 0);
            set_i(g, interfaces, n as u32, io);
        }
        define(g, o, "interfaces", interfaces, 0);
        o
    }
}

/// A whole number from 0 to `max`.
unsafe fn whole(g: *mut c_void, v: u64, max: u32, what: &str) -> Result<u32, Bad> {
    unsafe {
        let n = support::count(g, v, what)?;
        match u32::try_from(n) {
            Ok(n) if n <= max => Ok(n),
            _ => Err(
                Failure::argument("RangeError", format!("{what} must be from 0 to {max}")).into(),
            ),
        }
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
        whole(g, v, max, &format!("{what}: {name}")).map(Some)
    }
}

pub(super) unsafe fn filter_from(g: *mut c_void, bag: u64, what: &str) -> Result<Filter, Bad> {
    unsafe {
        let id = |name: &str| -> Result<Option<u16>, Bad> {
            Ok(small(g, bag, name, 0xffff, what)?.map(|n| n as u16))
        };
        let serial = opt(g, bag, "serialNumber")?;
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
            class_code: small(g, bag, "classCode", 0xff, what)?.map(|n| n as u8),
        })
    }
}

/// `timeout` and `signal` of a transfer's options.
struct Options {
    timeout: Option<Duration>,
    signal: Option<u64>,
}

unsafe fn options(g: *mut c_void, bag: u64, what: &str) -> Result<Options, Bad> {
    unsafe {
        let v = opt(g, bag, "timeout")?;
        let timeout = if v == UNDEF {
            None
        } else {
            let ms = ms_arg(g, v, &format!("{what}: timeout"))?;
            if ms < 0.0 {
                return Err(Failure::argument(
                    "RangeError",
                    format!("{what}: timeout must not be negative"),
                )
                .into());
            }
            if ms > NO_LIMIT_MS {
                None
            } else {
                Duration::try_from_secs_f64(ms / 1000.0).ok()
            }
        };
        let signal = match opt(g, bag, "signal")? {
            UNDEF => None,
            s if abort::is_signal(g, s) => {
                if abort::is_aborted(g, s) {
                    return Err(Failure::new(
                        "AbortError",
                        "ECANCELED",
                        format!("{what}: the signal is already aborted"),
                    )
                    .into());
                }
                Some(s)
            }
            _ => {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: signal must be an AbortSignal"),
                )
                .into())
            }
        };
        Ok(Options { timeout, signal })
    }
}

unsafe fn setup_from(g: *mut c_void, v: u64, what: &str) -> Result<Setup, Bad> {
    unsafe {
        if !is_cell(v) || kind(g, v) == KIND_STRING {
            return Err(Failure::argument("TypeError", format!("{what}: pass a setup such as {{ requestType: \"vendor\", recipient: \"interface\", request: 1, value: 0, index: 3 }}")).into());
        }
        let pick = |name: &str, names: &[&str]| -> Result<usize, Bad> {
            let v = opt(g, v, name)?;
            if v == UNDEF {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: setup.{name} is missing"),
                )
                .into());
            }
            Ok(support::choice(
                g,
                v,
                names,
                0,
                &format!("{what}: setup.{name}"),
            )?)
        };
        let request_type = match pick("requestType", &["standard", "class", "vendor"])? {
            0 => RequestType::Standard,
            1 => RequestType::Class,
            _ => RequestType::Vendor,
        };
        let recipient = match pick("recipient", &["device", "interface", "endpoint", "other"])? {
            0 => Recipient::Device,
            1 => Recipient::Interface,
            2 => Recipient::Endpoint,
            _ => Recipient::Other,
        };
        let field = |name: &str, max: u32| -> Result<u32, Bad> {
            let n = opt(g, v, name)?;
            if n == UNDEF {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: setup.{name} is missing"),
                )
                .into());
            }
            whole(g, n, max, &format!("{what}: setup.{name}"))
        };
        Ok(Setup {
            request_type,
            recipient,
            request: field("request", 0xff)? as u8,
            value: field("value", 0xffff)? as u16,
            index: field("index", 0xffff)? as u16,
        })
    }
}

struct DeviceState {
    live: Arc<Live>,
    info: DeviceInfo,
    configuration: Option<Configuration>,
    /// Calls not answered yet: the device stays alive for them.
    pending: usize,
    /// `disconnect` was dispatched.
    gone: bool,
    protected: bool,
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
    USB_DEVICE,
    "UsbDevice"
);

/// Taken at install, so a call never looks up what the page may have replaced.
#[derive(Clone, Copy)]
struct Fns {
    bind: u64,
    add: u64,
    remove: u64,
    on_signal: u64,
}

thread_local! {
    static FNS: Cell<Option<Fns>> = const { Cell::new(None) };
    /// The devices kept alive, by id: only those hear of an unplug.
    static LISTENED: RefCell<HashMap<u64, (usize, u64)>> = Default::default();
    /// Every device opened on this thread, which a reload closes.
    static MADE: RefCell<Vec<Weak<Live>>> = const { RefCell::new(Vec::new()) };
    /// Counts this thread's reloads: a device opened across one belongs to no page.
    static PAGE: Cell<u64> = const { Cell::new(0) };
}

/// Keeps the device alive while a call waits or, until it closes, something listens.
unsafe fn refresh(g: *mut c_void, this: u64, st: &mut DeviceState) {
    unsafe {
        let open = !st.live.is_closed() && !st.gone && (st.protected || !st.live.device.is_gone());
        let wanted = st.pending > 0 || (open && events::has_listener(g, this, "disconnect"));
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

std_fn!(fn on_signal(g, args) {
    let this = args.this().0;
    let id = support::number(g, args.arg(0).0)? as u64;
    if let Ok(st) = device_state(g, this) {
        st.live.device.abort(id);
    }
    Ok(UNDEF)
});

/// The call about to be made, and the signal listener that aborts it.
struct Pending {
    id: u64,
    watched: Option<(u64, u64)>,
}

impl Pending {
    fn unwatched() -> Pending {
        Pending {
            id: CALLS.fetch_add(1, Ordering::Relaxed),
            watched: None,
        }
    }
}

/// Names the next call and, with a signal, aborts it when the signal is; the listener goes once
/// the call is answered. Made before the device's state is taken.
unsafe fn watch_signal(
    g: *mut c_void,
    this: u64,
    signal: Option<u64>,
    what: &str,
) -> Result<Pending, Bad> {
    unsafe {
        let Some(signal) = signal else {
            return Ok(Pending::unwatched());
        };
        let id = CALLS.fetch_add(1, Ordering::Relaxed);
        let fns = FNS.get().expect("installed");
        let not_a_signal = || {
            Failure::argument(
                "TypeError",
                format!("{what}: signal must be an AbortSignal"),
            )
        };
        let listener = call(g, fns.bind, fns.on_signal, &[this, enc_f64(id as f64)])
            .map_err(|_| not_a_signal())?;
        let once = new_object(g, UNDEF);
        define(g, once, "once", TRUE, 0);
        call(g, fns.add, signal, &[js_string(g, "abort"), listener, once])
            .map_err(|_| not_a_signal())?;
        redjs_protect(g, signal);
        redjs_protect(g, listener);
        Ok(Pending {
            id,
            watched: Some((signal, listener)),
        })
    }
}

unsafe fn unwatch_signal(g: *mut c_void, watched: Option<(u64, u64)>) {
    unsafe {
        if let Some((signal, listener)) = watched {
            if let Some(fns) = FNS.get() {
                let _ = call(g, fns.remove, signal, &[js_string(g, "abort"), listener]);
            }
            redjs_unprotect(g, signal);
            redjs_unprotect(g, listener);
        }
    }
}

/// The device's state for a call watched by `pending`; the watch goes if there is none.
unsafe fn state_for<'a>(
    g: *mut c_void,
    this: u64,
    pending: &mut Pending,
) -> Result<&'a mut DeviceState, Bad> {
    unsafe {
        match device_state(g, this) {
            Ok(st) => Ok(st),
            Err(e) => {
                unwatch_signal(g, pending.watched.take());
                Err(e.into())
            }
        }
    }
}

/// A call on the device: `answer` makes the value of what it returns.
unsafe fn device_call<R: Send + 'static>(
    g: *mut c_void,
    this: u64,
    st: &mut DeviceState,
    what: &'static str,
    pending: Pending,
    answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
) -> (u64, Reply<R>, u64) {
    unsafe {
        let Pending { id, watched } = pending;
        st.pending += 1;
        refresh(g, this, st);
        let (promise, reply) = promise_of(g, move |g, r| {
            unwatch_signal(g, watched);
            let outcome = match r {
                Ok(v) => made(g, answer(g, v)),
                Err(e) => Err(failure(what, &e).to_js(g)),
            };
            if let Ok(st) = device_state(g, this) {
                st.pending -= 1;
                refresh(g, this, st);
            }
            outcome
        });
        (promise, reply, id)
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

/// How long an exit waits for devices to give interfaces back to the kernel's drivers.
const GIVE_BACK: Duration = Duration::from_secs(2);

fn close_all(exiting: bool) {
    PAGE.with(|p| p.set(p.get() + 1));
    let made = MADE.with(|m| std::mem::take(&mut *m.borrow_mut()));
    let (closed, waiting) = std::sync::mpsc::channel::<()>();
    let mut wait_for = 0;
    for live in made.iter().filter_map(Weak::upgrade) {
        if exiting && live.device.holds_detached() {
            wait_for += 1;
            let closed = closed.clone();
            live.close(Box::new(move |_| {
                let _ = closed.send(());
            }));
        } else {
            live.close(Box::new(|_| {}));
        }
    }
    let until = std::time::Instant::now() + GIVE_BACK;
    for _ in 0..wait_for {
        let left = until.saturating_duration_since(std::time::Instant::now());
        if waiting.recv_timeout(left).is_err() {
            break;
        }
    }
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

unsafe fn interface_number(g: *mut c_void, v: u64, what: &str) -> Result<u8, Bad> {
    unsafe { Ok(whole(g, v, 0xff, &format!("{what}: the interface number"))? as u8) }
}

std_fn!(fn device_claim_interface(g, args) {
    let what = "device.claimInterface";
    let this = args.this().0;
    device_state(g, this)?;
    let (n, bag) = (args.arg(0).0, args.arg(1).0);
    Ok(tasks::promised(g, || {
        let number = interface_number(g, n, what)?;
        let detach = tasks::flag(g, bag, "detachKernelDriver")?;
        let st = device_state(g, this)?;
        let rules = Rules::current();
        let checked = match st.configuration.as_ref().and_then(|c| c.interface(number)) {
            None => Ok(()),
            Some(i) if i.is_hub() => Ok(()),
            Some(i) => rules.claimable(&st.info, i),
        };
        if let Err(detail) = checked {
            return Err(failure(what, &sk_usb::Error::new(Code::Forbidden, detail)).into());
        }
        let (promise, reply, _) = device_call(g, this, st, what, Pending::unwatched(), tasks::resolved_undefined);
        st.live.device.claim_interface(number, detach, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_release_interface(g, args) {
    let what = "device.releaseInterface";
    let this = args.this().0;
    device_state(g, this)?;
    let n = args.arg(0).0;
    Ok(tasks::promised(g, || {
        let number = interface_number(g, n, what)?;
        let st = device_state(g, this)?;
        let p = Pending::unwatched();
        let (promise, reply, _) = device_call(g, this, st, what, p, tasks::resolved_undefined);
        st.live.device.release_interface(number, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_select_alternate(g, args) {
    let what = "device.selectAlternateInterface";
    let this = args.this().0;
    device_state(g, this)?;
    let (n, s) = (args.arg(0).0, args.arg(1).0);
    Ok(tasks::promised(g, || {
        let number = interface_number(g, n, what)?;
        let setting = whole(g, s, 0xff, &format!("{what}: the alternate setting"))? as u8;
        let st = device_state(g, this)?;
        let p = Pending::unwatched();
        let (promise, reply, _) = device_call(g, this, st, what, p, tasks::resolved_undefined);
        st.live.device.select_alternate(number, setting, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_control_in(g, args) {
    let what = "device.controlTransferIn";
    let this = args.this().0;
    device_state(g, this)?;
    let (s, l, bag) = (args.arg(0).0, args.arg(1).0, args.arg(2).0);
    Ok(tasks::promised(g, || {
        let setup = setup_from(g, s, what)?;
        let length = whole(g, l, 0xffff, &format!("{what}: length"))? as u16;
        let o = options(g, bag, what)?;
        let mut p = watch_signal(g, this, o.signal, what)?;
        let st = state_for(g, this, &mut p)?;
        let (promise, reply, id) = device_call(g, this, st, what, p, |g, bytes| unsafe { tasks::uint8_array(g, bytes) });
        st.live.device.control_in(setup, length, sk_usb::Call { id, timeout: o.timeout }, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_control_out(g, args) {
    let what = "device.controlTransferOut";
    let this = args.this().0;
    device_state(g, this)?;
    let (s, d, bag) = (args.arg(0).0, args.arg(1).0, args.arg(2).0);
    Ok(tasks::promised(g, || {
        let setup = setup_from(g, s, what)?;
        let data = if d == UNDEF {
            Vec::new()
        } else {
            support::bytes_arg(g, d, &format!("{what}: the data"))?.to_vec()
        };
        let o = options(g, bag, what)?;
        let mut p = watch_signal(g, this, o.signal, what)?;
        let st = state_for(g, this, &mut p)?;
        let (promise, reply, id) = device_call(g, this, st, what, p, tasks::resolved_undefined);
        st.live.device.control_out(setup, data, sk_usb::Call { id, timeout: o.timeout }, reply);
        Ok(promise)
    }))
});

unsafe fn endpoint_number(g: *mut c_void, v: u64, what: &str) -> Result<u8, Bad> {
    unsafe {
        let n = support::count(g, v, &format!("{what}: the endpoint number"))?;
        match u8::try_from(n) {
            Ok(n @ 1..=15) => Ok(n),
            _ => Err(Failure::argument(
                "RangeError",
                format!("{what}: the endpoint number must be from 1 to 15"),
            )
            .into()),
        }
    }
}

std_fn!(fn device_transfer_in(g, args) {
    let what = "device.transferIn";
    let this = args.this().0;
    device_state(g, this)?;
    let (e, l, bag) = (args.arg(0).0, args.arg(1).0, args.arg(2).0);
    Ok(tasks::promised(g, || {
        let endpoint = endpoint_number(g, e, what)?;
        let length = support::count(g, l, &format!("{what}: length"))?;
        if length == 0 || length > sk_usb::MOST {
            return Err(Failure::argument("RangeError", format!("{what}: length must be from 1 to {}", sk_usb::MOST)).into());
        }
        let o = options(g, bag, what)?;
        let mut p = watch_signal(g, this, o.signal, what)?;
        let st = state_for(g, this, &mut p)?;
        let (promise, reply, id) = device_call(g, this, st, what, p, |g, bytes| unsafe { tasks::uint8_array(g, bytes) });
        st.live.device.transfer_in(endpoint, length, sk_usb::Call { id, timeout: o.timeout }, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_transfer_out(g, args) {
    let what = "device.transferOut";
    let this = args.this().0;
    device_state(g, this)?;
    let (e, d, bag) = (args.arg(0).0, args.arg(1).0, args.arg(2).0);
    Ok(tasks::promised(g, || {
        let endpoint = endpoint_number(g, e, what)?;
        let data = support::bytes_arg(g, d, &format!("{what}: the data"))?.to_vec();
        let o = options(g, bag, what)?;
        let mut p = watch_signal(g, this, o.signal, what)?;
        let st = state_for(g, this, &mut p)?;
        let (promise, reply, id) = device_call(g, this, st, what, p, tasks::resolved_undefined);
        st.live.device.transfer_out(endpoint, data, sk_usb::Call { id, timeout: o.timeout }, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_clear_halt(g, args) {
    let what = "device.clearHalt";
    let this = args.this().0;
    device_state(g, this)?;
    let (d, e) = (args.arg(0).0, args.arg(1).0);
    Ok(tasks::promised(g, || {
        if d == UNDEF {
            return Err(Failure::argument("TypeError", format!("{what}: pass the direction, \"in\" or \"out\"")).into());
        }
        let direction = if support::choice(g, d, &["in", "out"], 0, &format!("{what}: the direction"))? == 0 {
            Direction::In
        } else {
            Direction::Out
        };
        let endpoint = endpoint_number(g, e, what)?;
        let st = device_state(g, this)?;
        let p = Pending::unwatched();
        let (promise, reply, _) = device_call(g, this, st, what, p, tasks::resolved_undefined);
        st.live.device.clear_halt(direction, endpoint, reply);
        Ok(promise)
    }))
});

std_fn!(fn device_reset(g, args) {
    let this = args.this().0;
    let st = device_state(g, this)?;
    let p = Pending::unwatched();
    let (promise, reply, _) = device_call(g, this, st, "device.reset", p, tasks::resolved_undefined);
    st.live.device.reset(reply);
    Ok(promise)
});

std_fn!(fn device_close(g, args) {
    let this = args.this().0;
    let st = device_state(g, this)?;
    let p = Pending::unwatched();
    let (promise, reply, _) = device_call(g, this, st, "device.close", p, tasks::resolved_undefined);
    st.live.close(reply);
    Ok(promise)
});

std_fn!(fn device_info(g, args) {
    let this = args.this().0;
    device_state(g, this)?;
    Ok(support::slot_get(g, this, "info"))
});

std_fn!(fn device_configuration(g, args) {
    let this = args.this().0;
    device_state(g, this)?;
    Ok(support::slot_get(g, this, "configuration"))
});

std_fn!(fn device_configurations(g, args) {
    let this = args.this().0;
    device_state(g, this)?;
    Ok(support::slot_get(g, this, "configurations"))
});

std_fn!(fn get_ondisconnect(g, args) {
    let this = args.this().0;
    device_state(g, this)?;
    let v = support::slot_get(g, this, "ondisconnect");
    Ok(if events::is_callable(g, v) { v } else { NULL })
});

std_fn!(fn set_ondisconnect(g, args) {
    let this = args.this().0;
    device_state(g, this)?;
    let v = args.arg(0).0;
    support::slot_set(g, this, "ondisconnect", if events::is_callable(g, v) { v } else { NULL });
    refresh(g, this, device_state(g, this)?);
    Ok(UNDEF)
});

unsafe fn call_js(g: *mut c_void, f: u64, this: u64, args: &[u64]) -> Js<u64> {
    unsafe {
        call(g, f, this, args).map_err(|e| {
            glue::rjs_throw(g, e);
            Thrown
        })
    }
}

/// `EventTarget`'s own method on this device, then whether it is still listened to.
unsafe fn listeners(g: *mut c_void, this: u64, add: bool, args: &[u64]) -> Js<u64> {
    unsafe {
        let fns = FNS.get().expect("installed");
        call_js(g, if add { fns.add } else { fns.remove }, this, args)?;
        let st = device_state(g, this)?;
        refresh(g, this, st);
        Ok(UNDEF)
    }
}

std_fn!(fn device_listen(g, args) {
    listeners(g, args.this().0, true, &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

std_fn!(fn device_unlisten(g, args) {
    listeners(g, args.this().0, false, &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

/// The devices there are that the rules allow.
pub(super) fn shown_by(rules: &Rules, all: &[DeviceInfo]) -> Vec<DeviceInfo> {
    all.iter().filter(|d| rules.allows(d)).cloned().collect()
}

fn described(d: &DeviceInfo) -> String {
    let mut s = format!("{:04x}:{:04x}", d.vendor_id, d.product_id);
    if let Some(n) = &d.serial_number {
        s.push_str(&format!(" serial {n}"));
    }
    s
}

/// What `usb.open` was given: a device from `list()` or an event, or a filter.
enum Wanted {
    Id(String),
    Filter(Filter),
}

fn choose(wanted: Wanted, rules: Rules) -> sk_usb::Choose {
    Box::new(move |all: &[DeviceInfo]| match wanted {
        Wanted::Id(id) => {
            let d = all.iter().find(|d| d.id == id).ok_or_else(|| {
                sk_usb::Error::new(
                    Code::NotFound,
                    "the device is no longer there; list the devices again",
                )
            })?;
            if !rules.allows(d) {
                return Err(refusal(&rules, d));
            }
            Ok(d.clone())
        }
        Wanted::Filter(filter) => {
            let picked: Vec<&DeviceInfo> = all
                .iter()
                .filter(|d| rules.allows(d) && filter.picks(d))
                .collect();
            match picked.as_slice() {
                [one] => Ok((*one).clone()),
                [] => Err(sk_usb::Error::new(
                    Code::NotFound,
                    "no device \"permissions.usb\" allows matches the filter",
                )),
                many => {
                    let list: Vec<String> = many.iter().map(|d| described(d)).collect();
                    Err(sk_usb::Error::new(
                        Code::Invalid,
                        format!(
                            "{} devices match the filter: {}; name one by its serialNumber, or open one from usb.list()",
                            many.len(),
                            list.join(", ")
                        ),
                    ))
                }
            }
        }
    })
}

std_fn!(fn usb_open(g, args) {
    let what = "usb.open";
    let v = args.arg(0).0;
    Ok(tasks::promised(g, || {
        if !is_cell(v) || kind(g, v) == KIND_STRING {
            return Err(Failure::argument("TypeError", format!("{what}: pass a device from usb.list() or a filter such as {{ vendorId: 0x1209 }}")).into());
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
        let (promise, reply) = promise_of(g, move |g, r: sk_usb::Result<sk_usb::Opened>| unsafe {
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
            let active = opened
                .active
                .and_then(|v| opened.configurations.iter().find(|c| c.value == v).cloned());
            let configurations = new_array(g);
            for (n, c) in opened.configurations.iter().enumerate() {
                set_i(g, configurations, n as u32, configuration_object(g, c));
            }
            let configuration = active.as_ref().map_or(NULL, |c| configuration_object(g, c));
            let info = info_object(g, &opened.info);
            let this = device_state_new(g, DeviceState {
                live,
                info: opened.info,
                configuration: active,
                pending: 0,
                gone: false,
                protected: false,
            });
            support::slot_set(g, this, "info", info);
            support::slot_set(g, this, "configuration", configuration);
            support::slot_set(g, this, "configurations", configurations);
            Ok(this)
        });
        let owner = tasks::owner(g);
        let gone: Box<dyn FnOnce() + Send> = Box::new(move || {
            drop(place);
            tasks::finish(owner, Box::new(move || on_gone(id)));
        });
        if let Err(e) = sk_usb::open(choose(wanted, rules), gone, reply) {
            return Err(failure(what, &e).into());
        }
        Ok(promise)
    }))
});

pub(super) const OPEN_FN: HostFn = usb_open;

pub(super) unsafe fn install(g: *mut c_void) {
    unsafe {
        let global = glue::rjs_global(g);
        let event_target = get(g, get(g, global, "EventTarget"), "prototype");
        let fns = Fns {
            bind: get(g, get(g, get(g, global, "Function"), "prototype"), "bind"),
            add: get(g, event_target, "addEventListener"),
            remove: get(g, event_target, "removeEventListener"),
            on_signal: make_fn(g, "abort", 1, on_signal),
        };
        for f in [fns.bind, fns.add, fns.remove, fns.on_signal] {
            redjs_protect(g, f);
        }
        FNS.set(Some(fns));
        let class = support::class(
            g,
            &ClassSpec {
                name: "UsbDevice",
                arity: 0,
                construct: None,
                parent_proto: event_target,
                methods: &[
                    ("claimInterface", 1, device_claim_interface),
                    ("releaseInterface", 1, device_release_interface),
                    ("selectAlternateInterface", 2, device_select_alternate),
                    ("controlTransferIn", 2, device_control_in),
                    ("controlTransferOut", 1, device_control_out),
                    ("transferIn", 2, device_transfer_in),
                    ("transferOut", 2, device_transfer_out),
                    ("clearHalt", 2, device_clear_halt),
                    ("reset", 0, device_reset),
                    ("close", 0, device_close),
                    ("addEventListener", 2, device_listen),
                    ("removeEventListener", 2, device_unlisten),
                ],
                getters: &[
                    ("info", device_info),
                    ("configuration", device_configuration),
                    ("configurations", device_configurations),
                ],
                accessors: &[("ondisconnect", get_ondisconnect, set_ondisconnect)],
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
    crate::js::on_reload(|_| close_all(false));
    crate::js::on_shutdown(|_| close_all(true));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::UsbRule;

    fn device(id: &str, serial: &str) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            vendor_id: 0x1209,
            product_id: 0x0001,
            serial_number: Some(serial.into()),
            ..DeviceInfo::default()
        }
    }

    fn chosen(wanted: Wanted, rules: Vec<UsbRule>, all: &[DeviceInfo]) -> sk_usb::Result<String> {
        choose(wanted, Rules::with(rules))(all).map(|d| d.id)
    }

    #[test]
    fn a_filter_opens_the_one_device_it_picks_and_never_one_the_rules_leave_out() {
        let all = [device("a", "SKPROBE01"), device("b", "SKPROBE02")];
        let vendor = || vec![UsbRule::new(0x1209)];
        let filter = |serial: Option<&str>| {
            Wanted::Filter(Filter {
                vendor_id: Some(0x1209),
                serial_number: serial.map(str::to_string),
                ..Filter::default()
            })
        };
        assert_eq!(
            chosen(filter(Some("SKPROBE02")), vendor(), &all).unwrap(),
            "b"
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
        let one = vec![UsbRule::new(0x1209).serial_number("SKPROBE01")];
        assert_eq!(chosen(filter(None), one.clone(), &all).unwrap(), "a");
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
