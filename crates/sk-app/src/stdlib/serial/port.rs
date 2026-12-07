//! `serial.open` and `SerialPort`: every call goes to the port's own thread in sk-serial and
//! settles on the JS thread through the shared queue of finished work.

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
use sk_serial::{
    Buffers, Code, Config, Flow, Lines, Parity, ReadOptions, Reply, Rs485, Settings, SettingsPatch,
    Signals, Target,
};

use super::rules::Rules;
use crate::stdlib::support::failure::{code_of, name_of, Access, Failure};
use crate::stdlib::support::tasks::{self, opt, pending_exception, Bad};
use crate::stdlib::support::{self, *};
use crate::stdlib::time::ms_arg;

/// Ports open at once; past it `serial.open` rejects with `EMFILE`.
const LIMIT: usize = 32;
/// The most one read asks for, and what a read of `readable` asks for.
const MOST_READ: usize = 16 << 20;
const STREAM_CHUNK: usize = 64 << 10;
/// A timeout past 30 days is no timeout.
const NO_LIMIT_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;

const PARITY: [&str; 5] = ["none", "even", "odd", "mark", "space"];
const FLOW: [&str; 3] = ["none", "hardware", "software"];

static OPEN: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// One of the [`LIMIT`] places, given back when the port's thread ends.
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
    port: sk_serial::Port,
    path: String,
    /// Closed by the app or by a reload.
    closed: AtomicBool,
}

impl Live {
    fn close(&self, done: Reply<()>) {
        self.closed.store(true, Ordering::Release);
        self.port.close(done);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

fn failure(what: &str, path: &str, e: &sk_serial::Error) -> Failure {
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
        path: Some(path.to_string()),
        message: format!("{what}: {path:?}: {}", e.detail),
    }
}

fn refusal(rules: &Rules, given: &str) -> sk_serial::Error {
    let detail = if rules.embedded {
        "it is not allowed by the program this app is embedded in; it allows ports with Builder::allow_serial or Builder::allow_serial_usb".to_string()
    } else {
        format!("it is not covered by \"permissions.serial\" of sk.config.json; add \"permissions\": {{ \"serial\": [{given:?}] }}")
    };
    sk_serial::Error::new(Code::Forbidden, detail)
}

/// A promise and the reply that settles it on the JS thread with what `then` makes of the
/// outcome: `Ok` resolves, `Err` rejects.
unsafe fn promise_of<R: Send + 'static>(
    g: *mut c_void,
    then: impl FnOnce(*mut c_void, sk_serial::Result<R>) -> Result<u64, u64> + Send + 'static,
) -> (u64, Reply<R>) {
    unsafe {
        let (promise, settler) = host::deferred(g);
        let owner = tasks::owner(g);
        let g = g as usize;
        let reply: Reply<R> = Box::new(move |r| {
            tasks::finish(
                owner,
                Box::new(move || {
                    // In the pump of `g`'s context, on its thread.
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

struct PortState {
    live: Arc<Live>,
    settings: Settings,
    /// Calls not answered yet: the port stays alive for them.
    pending: usize,
    /// `disconnect` was dispatched; until then a listener keeps the port alive to hear it.
    gone: bool,
    protected: bool,
}

impl Drop for PortState {
    fn drop(&mut self) {
        self.live.close(Box::new(|_| {}));
    }
}

support::host_state!(
    port_state,
    port_state_new,
    PortState,
    SERIAL_PORT,
    "SerialPort"
);

struct SourceState {
    live: Arc<Live>,
    reading: Option<u64>,
    done: bool,
}

support::host_state!(
    source_state,
    source_state_new,
    SourceState,
    SERIAL_SOURCE,
    "SerialReadSource"
);

struct SinkState {
    live: Arc<Live>,
    /// The last write sent, which an abort of the stream ends.
    writing: Option<u64>,
    done: bool,
}

support::host_state!(
    sink_state,
    sink_state_new,
    SinkState,
    SERIAL_SINK,
    "SerialWriteSink"
);

thread_local! {
    /// The ports kept alive, by id: only those hear of an unplug.
    static LISTENED: RefCell<HashMap<u64, (usize, u64)>> = Default::default();
    /// Every port opened on this thread, which a reload closes.
    static MADE: RefCell<Vec<Weak<Live>>> = const { RefCell::new(Vec::new()) };
    /// Counts this thread's reloads: a port opened across one belongs to no page.
    static PAGE: Cell<u64> = const { Cell::new(0) };
}

/// Keeps the port alive exactly while a call waits or, until it closes, something listens for
/// `disconnect`.
unsafe fn refresh(g: *mut c_void, this: u64, st: &mut PortState) {
    unsafe {
        // A port in `LISTENED` hears of its unplug through `on_gone`, which sets `gone`; one
        // that is not never does, and asks the port.
        let open = !st.live.is_closed() && !st.gone && (st.protected || !st.live.port.is_gone());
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

/// A call on the port: `answer` makes the value of what it returns.
unsafe fn call<R: Send + 'static>(
    g: *mut c_void,
    this: u64,
    st: &mut PortState,
    what: &'static str,
    answer: impl FnOnce(*mut c_void, u64, R) -> Js<u64> + Send + 'static,
) -> (u64, Reply<R>) {
    unsafe {
        st.pending += 1;
        refresh(g, this, st);
        let path = st.live.path.clone();
        promise_of(g, move |g, r| {
            let mut now = None;
            let outcome = match r {
                Ok(v) => made(g, answer(g, this, v)),
                Err(e) => {
                    now = e.settings;
                    Err(failure(what, &path, &e).to_js(g))
                }
            };
            // `this` stayed protected while the call waited.
            if let Ok(st) = port_state(g, this) {
                if let Some(s) = now {
                    st.settings = s;
                }
                st.pending -= 1;
                refresh(g, this, st);
            }
            outcome
        })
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
        if let Ok(st) = port_state(g, this) {
            st.gone = true;
        }
        events::dispatch(g, this, events::new_trusted_event(g, "disconnect"));
        if let Ok(st) = port_state(g, this) {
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
    let listened: Vec<(usize, u64)> = LISTENED.with(|l| l.borrow().values().copied().collect());
    for (g, this) in listened {
        let g = g as *mut c_void;
        // SAFETY: on the JS thread; `this` is protected while it is in `LISTENED`.
        unsafe {
            if let Ok(st) = port_state(g, this) {
                refresh(g, this, st);
            }
        }
    }
}

unsafe fn settings_object(g: *mut c_void, s: &Settings) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "baudRate", enc_f64(s.baud_rate as f64), 0);
        define(g, o, "dataBits", enc_f64(s.data_bits as f64), 0);
        let parity = match s.parity {
            Parity::None => 0,
            Parity::Even => 1,
            Parity::Odd => 2,
            Parity::Mark => 3,
            Parity::Space => 4,
        };
        define(g, o, "parity", js_string(g, PARITY[parity]), 0);
        define(g, o, "stopBits", enc_f64(s.stop_bits as f64), 0);
        let flow = match s.flow {
            Flow::None => 0,
            Flow::Hardware => 1,
            Flow::Software => 2,
        };
        define(g, o, "flowControl", js_string(g, FLOW[flow]), 0);
        o
    }
}

unsafe fn small(g: *mut c_void, bag: u64, name: &str, what: &str) -> Result<Option<u32>, Bad> {
    unsafe {
        let v = opt(g, bag, name)?;
        if v == UNDEF {
            return Ok(None);
        }
        let n = support::count(g, v, &format!("{what}: {name}"))?;
        Ok(Some(u32::try_from(n).unwrap_or(u32::MAX)))
    }
}

/// What the bag sets; what no port can do is refused on the port's thread.
unsafe fn patch_from(g: *mut c_void, bag: u64, what: &str) -> Result<SettingsPatch, Bad> {
    unsafe {
        let mut s = SettingsPatch {
            baud_rate: small(g, bag, "baudRate", what)?,
            ..Default::default()
        };
        if let Some(n) = small(g, bag, "dataBits", what)? {
            s.data_bits = Some(u8::try_from(n).unwrap_or(0));
        }
        if let Some(n) = small(g, bag, "stopBits", what)? {
            s.stop_bits = Some(u8::try_from(n).unwrap_or(0));
        }
        let parity = support::choice(
            g,
            opt(g, bag, "parity")?,
            &PARITY,
            PARITY.len(),
            &format!("{what}: parity"),
        )?;
        if let Some(p) = [
            Parity::None,
            Parity::Even,
            Parity::Odd,
            Parity::Mark,
            Parity::Space,
        ]
        .get(parity)
        {
            s.parity = Some(*p);
        }
        let flow = support::choice(
            g,
            opt(g, bag, "flowControl")?,
            &FLOW,
            FLOW.len(),
            &format!("{what}: flowControl"),
        )?;
        if let Some(f) = [Flow::None, Flow::Hardware, Flow::Software].get(flow) {
            s.flow = Some(*f);
        }
        s.rs485 = rs485_from(g, opt(g, bag, "rs485")?, what)?;
        Ok(s)
    }
}

/// `undefined` keeps RS-485 as it is, `null` turns it off.
unsafe fn rs485_from(g: *mut c_void, v: u64, what: &str) -> Result<Option<Option<Rs485>>, Bad> {
    unsafe {
        if v == UNDEF {
            return Ok(None);
        }
        if v == NULL {
            return Ok(Some(None));
        }
        if !is_cell(v) || support::kind(g, v) == KIND_STRING {
            return Err(Failure::argument(
                "TypeError",
                format!("{what}: rs485 must be an object or null"),
            )
            .into());
        }
        let delay = |name: &str| -> Result<u32, Bad> {
            let d = opt(g, v, name)?;
            if d == UNDEF {
                return Ok(0);
            }
            let ms = ms_arg(g, d, &format!("{what}: rs485.{name}"))?;
            if ms.fract() != 0.0 || !(0.0..=f64::from(Rs485::MAX_DELAY_MS)).contains(&ms) {
                return Err(Failure::argument(
                    "RangeError",
                    format!(
                        "{what}: rs485.{name} must be a whole number of milliseconds from 0 to {}",
                        Rs485::MAX_DELAY_MS
                    ),
                )
                .into());
            }
            Ok(ms as u32)
        };
        let base = Rs485::default();
        Ok(Some(Some(Rs485 {
            rts_on_send: line(g, v, "rtsOnSend")?.unwrap_or(base.rts_on_send),
            delay_before_send: delay("delayBeforeSend")?,
            delay_after_send: delay("delayAfterSend")?,
            receive_own: line(g, v, "receiveOwn")?.unwrap_or(base.receive_own),
            termination: line(g, v, "termination")?.unwrap_or(base.termination),
        })))
    }
}

unsafe fn line(g: *mut c_void, bag: u64, name: &str) -> Result<Option<bool>, Bad> {
    unsafe {
        let v = opt(g, bag, name)?;
        Ok((v != UNDEF).then(|| to_bool(g, v)))
    }
}

unsafe fn span(g: *mut c_void, bag: u64, name: &str, what: &str) -> Result<Option<Duration>, Bad> {
    unsafe {
        let v = opt(g, bag, name)?;
        if v == UNDEF {
            return Ok(None);
        }
        let ms = ms_arg(g, v, &format!("{what}: {name}"))?;
        if ms < 0.0 {
            return Err(Failure::argument(
                "RangeError",
                format!("{what}: {name} must not be negative"),
            )
            .into());
        }
        if ms > NO_LIMIT_MS {
            return Ok(None);
        }
        Ok(Duration::try_from_secs_f64(ms / 1000.0).ok())
    }
}

/// A string as UTF-8, or the bytes of a buffer source or a `NativeBuffer`, copied.
unsafe fn data_arg(g: *mut c_void, v: u64, what: &str) -> Result<Vec<u8>, Bad> {
    unsafe {
        if support::kind(g, v) == KIND_STRING {
            return Ok(read_string(g, v).ok_or(Bad::Thrown)?.into_bytes());
        }
        Ok(support::bytes_arg(g, v, &format!("{what}: the data"))?.to_vec())
    }
}

fn locked_failure(what: &str, path: &str, stream: &str) -> Failure {
    Failure::new(
        "InvalidStateError",
        "ELOCKED",
        format!("{what}: {path:?}: port.{stream} is locked to a reader or writer; release its lock, or use only the stream"),
    )
}

/// Whether the live stream in `slot` is locked; a stream that ended is not live.
unsafe fn locked(g: *mut c_void, this: u64, slot: &'static str, owner: &'static str) -> bool {
    unsafe {
        let o = support::slot_get(g, this, owner);
        if !is_cell(o) {
            return false;
        }
        let done = if slot == "readable" {
            source_state(g, o).map(|s| s.done)
        } else {
            sink_state(g, o).map(|s| s.done)
        };
        if done.unwrap_or(true) {
            return false;
        }
        to_bool(g, get(g, support::slot_get(g, this, slot), "locked"))
    }
}

std_fn!(fn port_read(g, args) {
    let what = "port.read";
    let this = args.this().0;
    port_state(g, this)?;
    let (n, bag) = (args.arg(0).0, args.arg(1).0);
    Ok(tasks::promised(g, || {
        let max = support::count(g, n, &format!("{what}: maxBytes"))?;
        if max == 0 || max > MOST_READ {
            return Err(Failure::argument("RangeError", format!("{what}: maxBytes must be from 1 to {MOST_READ}")).into());
        }
        let options = ReadOptions {
            timeout: span(g, bag, "timeout", what)?,
            idle: span(g, bag, "idle", what)?,
            exact: tasks::flag(g, bag, "exact")?,
        };
        if locked(g, this, "readable", "readableSource") {
            return Err(locked_failure(what, &port_state(g, this)?.live.path, "readable").into());
        }
        // A pull left waiting by a released reader gives way; what it had goes to this read.
        let src = support::slot_get(g, this, "readableSource");
        if is_cell(src)
            && let Ok(s) = source_state(g, src)
            && let Some(id) = s.reading.take()
        {
            s.live.port.abort_read(id);
        }
        // Taken once the arguments are read: a getter among them may call this port.
        let st = port_state(g, this)?;
        let (promise, reply) = call(g, this, st, what, |g, _, bytes| unsafe { tasks::uint8_array(g, bytes) });
        st.live.port.read(max, options, reply);
        Ok(promise)
    }))
});

std_fn!(fn port_write(g, args) {
    let what = "port.write";
    let this = args.this().0;
    port_state(g, this)?;
    let (v, bag) = (args.arg(0).0, args.arg(1).0);
    Ok(tasks::promised(g, || {
        let data = data_arg(g, v, what)?;
        let timeout = span(g, bag, "timeout", what)?;
        if locked(g, this, "writable", "writableSink") {
            return Err(locked_failure(what, &port_state(g, this)?.live.path, "writable").into());
        }
        let st = port_state(g, this)?;
        let (promise, reply) = call(g, this, st, what, |_, _, ()| Ok(UNDEF));
        st.live.port.write(data, timeout, reply);
        Ok(promise)
    }))
});

std_fn!(fn port_drain(g, args) {
    let this = args.this().0;
    let st = port_state(g, this)?;
    let (promise, reply) = call(g, this, st, "port.drain", |_, _, ()| Ok(UNDEF));
    st.live.port.drain(reply);
    Ok(promise)
});

std_fn!(fn port_flush(g, args) {
    let what = "port.flush";
    let this = args.this().0;
    port_state(g, this)?;
    let v = args.arg(0).0;
    Ok(tasks::promised(g, || {
        let which = support::choice(g, v, &["input", "output", "both"], 2, &format!("{what}: which"))?;
        let which = [Buffers::Input, Buffers::Output, Buffers::Both][which];
        let st = port_state(g, this)?;
        let (promise, reply) = call(g, this, st, what, |_, _, ()| Ok(UNDEF));
        st.live.port.flush(which, reply);
        Ok(promise)
    }))
});

std_fn!(fn port_configure(g, args) {
    let what = "port.configure";
    let this = args.this().0;
    port_state(g, this)?;
    let bag = args.arg(0).0;
    Ok(tasks::promised(g, || {
        let want = patch_from(g, bag, what)?;
        let st = port_state(g, this)?;
        let (promise, reply) = call(g, this, st, what, |g, this, applied: Settings| unsafe {
            if let Ok(st) = port_state(g, this) {
                st.settings = applied;
            }
            Ok(settings_object(g, &applied))
        });
        st.live.port.configure(want, reply);
        Ok(promise)
    }))
});

std_fn!(fn port_set_signals(g, args) {
    let what = "port.setSignals";
    let this = args.this().0;
    port_state(g, this)?;
    let bag = args.arg(0).0;
    Ok(tasks::promised(g, || {
        let lines = Lines {
            data_terminal_ready: line(g, bag, "dataTerminalReady")?,
            request_to_send: line(g, bag, "requestToSend")?,
            brk: line(g, bag, "break")?,
        };
        let st = port_state(g, this)?;
        let (promise, reply) = call(g, this, st, what, |_, _, ()| Ok(UNDEF));
        st.live.port.set_lines(lines, reply);
        Ok(promise)
    }))
});

std_fn!(fn port_get_signals(g, args) {
    let this = args.this().0;
    let st = port_state(g, this)?;
    let (promise, reply) = call(g, this, st, "port.getSignals", |g, _, s: Signals| unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "clearToSend", enc_bool(s.clear_to_send), 0);
        define(g, o, "dataSetReady", enc_bool(s.data_set_ready), 0);
        define(g, o, "dataCarrierDetect", enc_bool(s.data_carrier_detect), 0);
        define(g, o, "ringIndicator", enc_bool(s.ring_indicator), 0);
        Ok(o)
    });
    st.live.port.signals(reply);
    Ok(promise)
});

std_fn!(fn port_close(g, args) {
    let this = args.this().0;
    let st = port_state(g, this)?;
    let (promise, reply) = call(g, this, st, "port.close", |_, _, ()| Ok(UNDEF));
    st.live.close(reply);
    Ok(promise)
});

std_fn!(fn port_path(g, args) {
    Ok(js_string(g, &port_state(g, args.this().0)?.live.path))
});

std_fn!(fn port_settings(g, args) {
    Ok(settings_object(g, &port_state(g, args.this().0)?.settings))
});

unsafe fn bound(g: *mut c_void, name: &str, arity: u32, f: HostFn, this: u64) -> Js<u64> {
    unsafe {
        let fun = make_fn(g, name, arity, f);
        call_js(g, get(g, fun, "bind"), fun, &[this])
    }
}

unsafe fn call_js(g: *mut c_void, f: u64, this: u64, args: &[u64]) -> Js<u64> {
    unsafe {
        sk_runtime::redjs::webapi::util::call(g, f, this, args).map_err(|e| {
            glue::rjs_throw(g, e);
            Thrown
        })
    }
}

unsafe fn controller_call(g: *mut c_void, controller: u64, method: &str, args: &[u64]) {
    unsafe {
        let _ =
            sk_runtime::redjs::webapi::util::call(g, get(g, controller, method), controller, args);
    }
}

/// Whether bytes a pull brings would reach no reader: the stream was cancelled or let go of.
unsafe fn unread_by_stream(g: *mut c_void, src: u64) -> bool {
    unsafe {
        if source_state(g, src).is_ok_and(|s| !s.done) {
            let port = support::slot_get(g, src, "port");
            if is_cell(port) && support::slot_get(g, port, "readableSource") == src {
                let stream = support::slot_get(g, port, "readable");
                return !to_bool(g, get(g, stream, "locked"));
            }
        }
        true
    }
}

std_fn!(fn source_pull(g, args) {
    let src = args.this().0;
    let controller = args.arg(0).0;
    let st = source_state(g, src)?;
    if st.live.is_closed() {
        st.done = true;
        controller_call(g, controller, "close", &[]);
        return Ok(UNDEF);
    }
    redjs_protect(g, src);
    redjs_protect(g, controller);
    let path = st.live.path.clone();
    let (promise, reply) = promise_of(g, move |g, r: sk_serial::Result<Vec<u8>>| unsafe {
        let ended = r.is_err();
        match r {
            // No reader waits for them: the next `read()` or pull gets them first.
            Ok(bytes) if !bytes.is_empty() && unread_by_stream(g, src) => {
                if let Ok(st) = source_state(g, src) {
                    st.live.port.unread(bytes);
                }
            }
            Ok(bytes) if !bytes.is_empty() => match tasks::uint8_array(g, bytes) {
                Ok(chunk) => controller_call(g, controller, "enqueue", &[chunk]),
                Err(Thrown) => controller_call(g, controller, "error", &[pending_exception(g)]),
            },
            Ok(_) => {}
            Err(e) if e.code == Code::Closed => controller_call(g, controller, "close", &[]),
            Err(e) => controller_call(g, controller, "error", &[failure("port.readable", &path, &e).to_js(g)]),
        }
        if let Ok(st) = source_state(g, src) {
            st.reading = None;
            st.done |= ended;
        }
        redjs_unprotect(g, controller);
        redjs_unprotect(g, src);
        Ok(UNDEF)
    });
    st.reading = Some(st.live.port.read(STREAM_CHUNK, ReadOptions::default(), reply));
    Ok(promise)
});

std_fn!(fn source_cancel(g, args) {
    let st = source_state(g, args.this().0)?;
    st.done = true;
    if let Some(id) = st.reading.take() {
        st.live.port.abort_read(id);
    }
    Ok(UNDEF)
});

std_fn!(fn sink_start(g, args) {
    let sink = args.this().0;
    let signal = get(g, args.arg(0).0, "signal");
    if is_cell(signal) {
        let on_abort = bound(g, "abort", 0, sink_aborted, sink)?;
        call_js(g, get(g, signal, "addEventListener"), signal, &[js_string(g, "abort"), on_abort])?;
    }
    Ok(UNDEF)
});

// The stream was aborted: the write going out ends now rather than when it is sent.
std_fn!(fn sink_aborted(g, args) {
    let st = sink_state(g, args.this().0)?;
    if let Some(id) = st.writing.take() {
        st.live.port.abort_write(id);
    }
    Ok(UNDEF)
});

std_fn!(fn sink_write(g, args) {
    let what = "port.writable";
    let st = sink_state(g, args.this().0)?;
    let chunk = args.arg(0).0;
    let live = st.live.clone();
    Ok(tasks::promised(g, || {
        let data = data_arg(g, chunk, what)?;
        if live.is_closed() {
            let e = sk_serial::Error::new(Code::Closed, "the port is closed; open it again");
            return Err(failure(what, &live.path, &e).into());
        }
        let path = live.path.clone();
        let (promise, reply) = promise_of(g, move |g, r| match r {
            Ok(()) => Ok(UNDEF),
            Err(e) => Err(unsafe { failure(what, &path, &e).to_js(g) }),
        });
        st.writing = Some(live.port.write_with_id(data, None, reply));
        Ok(promise)
    }))
});

std_fn!(fn sink_close(g, args) {
    let st = sink_state(g, args.this().0)?;
    st.done = true;
    let path = st.live.path.clone();
    let (promise, reply) = promise_of(g, move |g, r| match r {
        Ok(()) | Err(sk_serial::Error { code: Code::Closed, .. }) => Ok(UNDEF),
        Err(e) => Err(unsafe { failure("port.writable", &path, &e).to_js(g) }),
    });
    st.live.port.drain(reply);
    Ok(promise)
});

std_fn!(fn sink_abort(g, args) {
    let st = sink_state(g, args.this().0)?;
    st.done = true;
    let (promise, reply) = promise_of(g, |_, _: sk_serial::Result<()>| Ok(UNDEF));
    st.live.port.flush(Buffers::Output, reply);
    Ok(promise)
});

std_fn!(fn port_readable(g, args) {
    let this = args.this().0;
    let live = port_state(g, this)?.live.clone();
    let old = support::slot_get(g, this, "readableSource");
    if is_cell(old) && source_state(g, old).is_ok_and(|s| !s.done) {
        return Ok(support::slot_get(g, this, "readable"));
    }
    let src = source_state_new(g, SourceState { live, reading: None, done: false });
    support::slot_set(g, src, "port", this);
    let underlying = new_object(g, UNDEF);
    define(g, underlying, "pull", bound(g, "pull", 1, source_pull, src)?, 0);
    define(g, underlying, "cancel", bound(g, "cancel", 1, source_cancel, src)?, 0);
    let strategy = new_object(g, UNDEF);
    define(g, strategy, "highWaterMark", enc_f64(0.0), 0);
    let stream = support::construct(g, get(g, glue::rjs_global(g), "ReadableStream"), &[underlying, strategy])?;
    support::slot_set(g, this, "readableSource", src);
    support::slot_set(g, this, "readable", stream);
    Ok(stream)
});

std_fn!(fn port_writable(g, args) {
    let this = args.this().0;
    let live = port_state(g, this)?.live.clone();
    let old = support::slot_get(g, this, "writableSink");
    if is_cell(old) && sink_state(g, old).is_ok_and(|s| !s.done) {
        return Ok(support::slot_get(g, this, "writable"));
    }
    let sink = sink_state_new(g, SinkState { live, writing: None, done: false });
    support::slot_set(g, sink, "port", this);
    let underlying = new_object(g, UNDEF);
    for (name, arity, f) in [
        ("start", 1, sink_start as HostFn),
        ("write", 2, sink_write),
        ("close", 0, sink_close),
        ("abort", 1, sink_abort),
    ] {
        define(g, underlying, name, bound(g, name, arity, f, sink)?, 0);
    }
    let stream = support::construct(g, get(g, glue::rjs_global(g), "WritableStream"), &[underlying])?;
    support::slot_set(g, this, "writableSink", sink);
    support::slot_set(g, this, "writable", stream);
    Ok(stream)
});

std_fn!(fn get_ondisconnect(g, args) {
    let v = support::slot_get(g, args.this().0, "ondisconnect");
    Ok(if events::is_callable(g, v) { v } else { NULL })
});

std_fn!(fn set_ondisconnect(g, args) {
    let this = args.this().0;
    let st = port_state(g, this)?;
    let v = args.arg(0).0;
    support::slot_set(g, this, "ondisconnect", if events::is_callable(g, v) { v } else { NULL });
    refresh(g, this, st);
    Ok(UNDEF)
});

/// `EventTarget`'s own method on this port, then whether it is still listened to.
unsafe fn listeners(g: *mut c_void, this: u64, method: &str, args: &[u64]) -> Js<u64> {
    unsafe {
        let target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
        call_js(g, get(g, target, method), this, args)?;
        let st = port_state(g, this)?;
        refresh(g, this, st);
        Ok(UNDEF)
    }
}

std_fn!(fn port_listen(g, args) {
    listeners(g, args.this().0, "addEventListener", &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

std_fn!(fn port_unlisten(g, args) {
    listeners(g, args.this().0, "removeEventListener", &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

std_fn!(fn serial_open(g, args) {
    let what = "serial.open";
    let (v, bag) = (args.arg(0).0, args.arg(1).0);
    Ok(tasks::promised(g, || {
        // A `SerialPortInfo` from `serial.list()` or an event names its port by `path`.
        let v = if is_cell(v) && kind(g, v) != KIND_STRING { opt(g, v, "path")? } else { v };
        let given = support::string(g, v, &format!("{what}: the path"))?;
        if !is_cell(bag) || opt(g, bag, "baudRate")? == UNDEF {
            return Err(Failure::argument("TypeError", format!("{what}: options.baudRate is required")).into());
        }
        let patch = patch_from(g, bag, what)?;
        let rules = Rules::current();
        let config = Config {
            settings: patch.apply_to(&Settings::new(0)),
            data_terminal_ready: line(g, bag, "dataTerminalReady")?.unwrap_or(true),
            request_to_send: line(g, bag, "requestToSend")?.unwrap_or(true),
            usb: rules.by_usb(),
            rs485: patch.rs485.flatten(),
        };
        if rules.is_empty() {
            return Err(failure(what, &given, &refusal(&rules, &given)).into());
        }
        let Some(place) = Place::take() else {
            return Err(Failure::new(
                "QuotaExceededError",
                "EMFILE",
                format!("{what}: {LIMIT} ports are already open; close the ones you are done with (await using closes one at the end of its block)"),
            )
            .into());
        };
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let page = PAGE.with(|p| p.get());
        let shown = given.clone();
        let (promise, reply) = promise_of(g, move |g, r: sk_serial::Result<sk_serial::Opened>| unsafe {
            let opened = match r {
                Ok(o) => o,
                Err(e) => return Err(failure(what, &shown, &e).to_js(g)),
            };
            let live = Arc::new(Live {
                id,
                port: opened.port,
                path: shown,
                closed: AtomicBool::new(false),
            });
            if PAGE.with(|p| p.get()) != page {
                live.close(Box::new(|_| {}));
                let f = Failure::new("AbortError", "ECANCELED", format!("{what}: the page reloaded before the port opened"));
                return Err(f.to_js(g));
            }
            MADE.with(|m| {
                let mut m = m.borrow_mut();
                m.retain(|w| w.strong_count() > 0);
                m.push(Arc::downgrade(&live));
            });
            Ok(port_state_new(g, PortState {
                live,
                settings: opened.settings,
                pending: 0,
                gone: false,
                protected: false,
            }))
        });
        let allow: sk_serial::Allow = Box::new(move |target: &Target| {
            if rules.allows(&target.names(), target.usb.as_ref()) {
                Ok(())
            } else {
                Err(refusal(&rules, &target.given))
            }
        });
        let owner = tasks::owner(g);
        let gone: Box<dyn FnOnce() + Send> = Box::new(move || {
            drop(place);
            tasks::finish(owner, Box::new(move || on_gone(id)));
        });
        if let Err(e) = sk_serial::open(given.clone(), allow, config, gone, reply) {
            let e = sk_serial::Error::system(&e, "starting the port's thread");
            return Err(failure(what, &given, &e).into());
        }
        Ok(promise)
    }))
});

pub(super) const OPEN_FN: HostFn = serial_open;

pub(super) unsafe fn install(g: *mut c_void) {
    unsafe {
        let event_target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
        let class = support::class(
            g,
            &ClassSpec {
                name: "SerialPort",
                arity: 0,
                construct: None,
                parent_proto: event_target,
                methods: &[
                    ("read", 2, port_read),
                    ("write", 2, port_write),
                    ("drain", 0, port_drain),
                    ("flush", 1, port_flush),
                    ("configure", 1, port_configure),
                    ("setSignals", 1, port_set_signals),
                    ("getSignals", 0, port_get_signals),
                    ("close", 0, port_close),
                    ("addEventListener", 2, port_listen),
                    ("removeEventListener", 2, port_unlisten),
                ],
                getters: &[
                    ("path", port_path),
                    ("settings", port_settings),
                    ("readable", port_readable),
                    ("writable", port_writable),
                ],
                accessors: &[("ondisconnect", get_ondisconnect, set_ondisconnect)],
            },
        );
        support::symbol_method(
            g,
            class.proto,
            "asyncDispose",
            "[Symbol.asyncDispose]",
            port_close,
        );
        for name in ["SerialReadSource", "SerialWriteSink"] {
            support::class(
                g,
                &ClassSpec {
                    name,
                    arity: 0,
                    construct: None,
                    parent_proto: 0,
                    methods: &[],
                    getters: &[],
                    accessors: &[],
                },
            );
        }
    }
    crate::js::on_reload(|_| close_all());
    crate::js::on_shutdown(|_| close_all());
}
