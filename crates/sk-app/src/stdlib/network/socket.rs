use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use sk_net::{Code, ConnectOptions, Reply, Target};
use sk_runtime::host::{self, Settler};
use sk_runtime::redjs::context::ContextId;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::abort;
use sk_runtime::redjs::webapi::util::*;

use crate::stdlib::support::failure::Failure;
use crate::stdlib::support::tasks::{self, opt, pending_exception, Bad};
use crate::stdlib::support::{self, *};
use crate::stdlib::time::ms_arg;

const LIMIT: usize = 256;
const DEFAULT_TIMEOUT_MS: f64 = 30_000.0;
/// A timeout past 30 days is no timeout.
const NO_LIMIT_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;
/// Linux refuses a keep-alive idle time past it with EINVAL.
const MAX_KEEP_ALIVE: f64 = 32767.0;
const KIND_INT32: u32 = 3;
const KIND_DOUBLE: u32 = 4;

static OPEN: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Sockets one isolate may have open, and all isolates together, so the app always keeps 64.
const PER_ISOLATE: usize = 16;
const ALL_ISOLATES: usize = LIMIT - 64;
static ISOLATES_OPEN: AtomicUsize = AtomicUsize::new(0);

struct Place(Option<std::sync::Arc<crate::permissions::Scope>>);

impl Place {
    fn take(scope: Option<std::sync::Arc<crate::permissions::Scope>>) -> Option<Place> {
        if let Some(s) = &scope {
            if !crate::permissions::take_place(
                &s.sockets,
                PER_ISOLATE,
                &ISOLATES_OPEN,
                ALL_ISOLATES,
            ) {
                return None;
            }
        }
        if OPEN
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < LIMIT).then_some(n + 1)
            })
            .is_err()
        {
            if let Some(s) = &scope {
                crate::permissions::give_place(&s.sockets, &ISOLATES_OPEN);
            }
            return None;
        }
        Some(Place(scope))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::AcqRel);
        if let Some(s) = &self.0 {
            crate::permissions::give_place(&s.sockets, &ISOLATES_OPEN);
        }
    }
}

struct Live {
    socket: sk_net::Socket,
    /// `host:port` as the app gave it, for messages.
    shown: String,
}

fn web_name(code: Code) -> &'static str {
    match code {
        Code::Forbidden | Code::Access => "NotAllowedError",
        Code::TimedOut => "TimeoutError",
        Code::TooMany => "QuotaExceededError",
        Code::Canceled => "AbortError",
        Code::NotSupported => "NotSupportedError",
        Code::Invalid => "TypeError",
        _ => "NetworkError",
    }
}

fn failure(what: &str, shown: &str, e: &sk_net::Error) -> Failure {
    Failure {
        name: web_name(e.code),
        code: Some(e.code.name()),
        os_error: e.os,
        path: None,
        message: format!("{what}: {shown}: {}", e.detail),
    }
}

fn refused(what: &str, shown: &str, target: &Target) -> Failure {
    let why = if crate::embed::active() {
        "it is not allowed by the program this app is embedded in; it allows destinations with Builder::allow_network".to_string()
    } else {
        let rule = match &target.host {
            sk_net::Host::Ip(IpAddr::V6(ip)) => format!("[{ip}]:{}", target.port),
            sk_net::Host::Ip(ip) => format!("{ip}:{}", target.port),
            sk_net::Host::Name(name) => format!("{name}:{}", target.port),
        };
        format!(
            "it is not covered by \"permissions.network\" of sk.config.json; add \"permissions\": {{ \"network\": {{ \"tcp\": [{rule:?}] }} }}"
        )
    };
    Failure::new(
        "NotAllowedError",
        "EFORBIDDEN",
        format!("{what}: {shown}: {why}"),
    )
}

fn not_yet(what: &str) -> Failure {
    Failure::new(
        "NotSupportedError",
        "ENOTSUP",
        format!("{what}: TLS is not available in this host yet; connect without tls"),
    )
}

/// A promise and the reply that settles it on the JS thread with what `then` makes of the outcome.
unsafe fn promise_of<R: Send + 'static>(
    g: *mut c_void,
    then: impl FnOnce(*mut c_void, sk_net::Result<R>) -> Result<u64, u64> + Send + 'static,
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

struct SocketState {
    live: Arc<Live>,
    /// Reads and writes not answered yet: the socket stays alive for them.
    pending: usize,
    protected: bool,
}

impl Drop for SocketState {
    fn drop(&mut self) {
        self.live.socket.close(Box::new(|_| {}));
    }
}

support::host_state!(
    socket_state,
    socket_state_new,
    SocketState,
    TCP_SOCKET,
    "TcpSocket"
);

struct SourceState {
    live: Arc<Live>,
    done: bool,
}

support::host_state!(
    source_state,
    source_state_new,
    SourceState,
    TCP_SOURCE,
    "TcpReadSource"
);

struct SinkState {
    live: Arc<Live>,
}

support::host_state!(
    sink_state,
    sink_state_new,
    SinkState,
    TCP_SINK,
    "TcpWriteSink"
);

/// A connection on its way, until it settles.
struct Connect {
    owner: ContextId,
    handle: sk_net::Connecting,
    signal: Option<(u64, u64)>,
    aborted: bool,
}

thread_local! {
    static CONNECTING: RefCell<HashMap<u64, Connect>> = RefCell::new(HashMap::new());
    /// The `closed` promise of each open socket, by id.
    static CLOSED: RefCell<HashMap<u64, (ContextId, Settler)>> = RefCell::new(HashMap::new());
    /// Every socket opened on this thread, which a reload closes.
    static MADE: RefCell<Vec<(ContextId, Weak<Live>)>> = const { RefCell::new(Vec::new()) };
    /// Counts this thread's reloads: a socket connected across one belongs to no page.
    static PAGE: Cell<u64> = const { Cell::new(0) };
}

/// Keeps the socket alive exactly while a read or a write waits.
unsafe fn hold(g: *mut c_void, this: u64, delta: isize) {
    unsafe {
        let Ok(st) = socket_state(g, this) else {
            return;
        };
        st.pending = st.pending.saturating_add_signed(delta);
        let wanted = st.pending > 0;
        if wanted == st.protected {
            return;
        }
        st.protected = wanted;
        if wanted {
            redjs_protect(g, this);
        } else {
            redjs_unprotect(g, this);
        }
    }
}

fn close_all() {
    PAGE.with(|p| p.set(p.get() + 1));
    CONNECTING.with(|m| {
        for c in m.borrow().values() {
            c.handle.cancel();
        }
    });
    let made = MADE.with(|m| std::mem::take(&mut *m.borrow_mut()));
    for live in made.iter().filter_map(|(_, live)| live.upgrade()) {
        live.socket.close(Box::new(|_| {}));
    }
}

unsafe fn address(g: *mut c_void, a: SocketAddr) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "address", js_string(g, &a.ip().to_string()), 1);
        define(g, o, "port", enc_f64(f64::from(a.port())), 1);
        let family = if a.is_ipv4() { "ipv4" } else { "ipv6" };
        define(g, o, "family", js_string(g, family), 1);
        let freeze = get(g, get(g, host::global(g), "Object"), "freeze");
        let _ = call(g, freeze, UNDEF, &[o]);
        o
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

unsafe fn bound(
    g: *mut c_void,
    name: &str,
    arity: u32,
    f: HostFn,
    this: u64,
    extra: &[u64],
) -> Js<u64> {
    unsafe {
        let fun = make_fn(g, name, arity, f);
        let mut args = vec![this];
        args.extend_from_slice(extra);
        call(g, get(g, fun, "bind"), fun, &args).map_err(|e| {
            glue::rjs_throw(g, e);
            Thrown
        })
    }
}

unsafe fn controller_call(g: *mut c_void, controller: u64, method: &str, args: &[u64]) {
    unsafe {
        let _ = call(g, get(g, controller, method), controller, args);
    }
}

std_fn!(fn source_pull(g, args) {
    let src = args.this().0;
    let controller = args.arg(0).0;
    let st = source_state(g, src)?;
    if st.done {
        controller_call(g, controller, "close", &[]);
        return Ok(UNDEF);
    }
    let socket = support::slot_get(g, src, "socket");
    redjs_protect(g, src);
    redjs_protect(g, controller);
    hold(g, socket, 1);
    let shown = st.live.shown.clone();
    let (promise, reply) = promise_of(g, move |g, r: sk_net::Result<Vec<u8>>| unsafe {
        let ended = !matches!(&r, Ok(bytes) if !bytes.is_empty());
        match r {
            Ok(bytes) if bytes.is_empty() => controller_call(g, controller, "close", &[]),
            Ok(bytes) => match tasks::uint8_array(g, bytes) {
                Ok(chunk) => controller_call(g, controller, "enqueue", &[chunk]),
                Err(Thrown) => controller_call(g, controller, "error", &[pending_exception(g)]),
            },
            Err(e) => controller_call(g, controller, "error", &[failure("socket.readable", &shown, &e).to_js(g)]),
        }
        if ended && let Ok(st) = source_state(g, src) {
            st.done = true;
        }
        hold(g, socket, -1);
        redjs_unprotect(g, controller);
        redjs_unprotect(g, src);
        Ok(UNDEF)
    });
    st.live.socket.read(reply);
    tasks::socket_submitted();
    Ok(promise)
});

std_fn!(fn source_cancel(g, args) {
    let st = source_state(g, args.this().0)?;
    st.done = true;
    st.live.socket.stop_reading();
    Ok(UNDEF)
});

std_fn!(fn sink_write(g, args) {
    let what = "socket.writable";
    let sink = args.this().0;
    let live = sink_state(g, sink)?.live.clone();
    let chunk = args.arg(0).0;
    Ok(tasks::promised(g, || {
        let data = data_arg(g, chunk, what)?;
        let socket = support::slot_get(g, sink, "socket");
        hold(g, socket, 1);
        let shown = live.shown.clone();
        let (promise, reply) = promise_of(g, move |g, r| unsafe {
            hold(g, socket, -1);
            match r {
                Ok(()) => Ok(UNDEF),
                Err(e) => Err(failure(what, &shown, &e).to_js(g)),
            }
        });
        live.socket.write(data, reply);
        tasks::socket_submitted();
        Ok(promise)
    }))
});

std_fn!(fn sink_close(g, args) {
    let sink = args.this().0;
    let live = sink_state(g, sink)?.live.clone();
    let shown = live.shown.clone();
    let socket = support::slot_get(g, sink, "socket");
    hold(g, socket, 1);
    let (promise, reply) = promise_of(g, move |g, r| unsafe {
        hold(g, socket, -1);
        match r {
            Ok(()) => Ok(UNDEF),
            Err(e) => Err(failure("socket.writable", &shown, &e).to_js(g)),
        }
    });
    live.socket.shutdown(reply);
    Ok(promise)
});

std_fn!(fn sink_abort(g, args) {
    let live = sink_state(g, args.this().0)?.live.clone();
    let (promise, reply) = promise_of(g, |_, _: sk_net::Result<()>| Ok(UNDEF));
    live.socket.close(reply);
    Ok(promise)
});

std_fn!(fn socket_readable(g, args) {
    let this = args.this().0;
    let old = support::slot_get(g, this, "readable");
    if is_cell(old) {
        return Ok(old);
    }
    let live = socket_state(g, this)?.live.clone();
    let src = source_state_new(g, SourceState { live, done: false });
    support::slot_set(g, src, "socket", this);
    let underlying = new_object(g, UNDEF);
    define(g, underlying, "pull", bound(g, "pull", 1, source_pull, src, &[])?, 0);
    define(g, underlying, "cancel", bound(g, "cancel", 1, source_cancel, src, &[])?, 0);
    let strategy = new_object(g, UNDEF);
    define(g, strategy, "highWaterMark", enc_f64(0.0), 0);
    let stream = support::construct(g, get(g, glue::rjs_global(g), "ReadableStream"), &[underlying, strategy])?;
    support::slot_set(g, this, "readable", stream);
    Ok(stream)
});

std_fn!(fn socket_writable(g, args) {
    let this = args.this().0;
    let old = support::slot_get(g, this, "writable");
    if is_cell(old) {
        return Ok(old);
    }
    let live = socket_state(g, this)?.live.clone();
    let sink = sink_state_new(g, SinkState { live });
    support::slot_set(g, sink, "socket", this);
    let underlying = new_object(g, UNDEF);
    for (name, arity, f) in [("write", 2, sink_write as HostFn), ("close", 0, sink_close), ("abort", 1, sink_abort)] {
        define(g, underlying, name, bound(g, name, arity, f, sink, &[])?, 0);
    }
    let stream = support::construct(g, get(g, glue::rjs_global(g), "WritableStream"), &[underlying])?;
    support::slot_set(g, this, "writable", stream);
    Ok(stream)
});

std_fn!(fn socket_local(g, args) {
    let this = args.this().0;
    socket_state(g, this)?;
    Ok(support::slot_get(g, this, "localAddress"))
});

std_fn!(fn socket_remote(g, args) {
    let this = args.this().0;
    socket_state(g, this)?;
    Ok(support::slot_get(g, this, "remoteAddress"))
});

std_fn!(fn socket_closed(g, args) {
    let this = args.this().0;
    socket_state(g, this)?;
    Ok(support::slot_get(g, this, "closed"))
});

std_fn!(fn socket_tls(g, args) {
    socket_state(g, args.this().0)?;
    Ok(NULL)
});

unsafe fn thrown_failure(g: *mut c_void, f: Failure) -> Js<u64> {
    unsafe {
        glue::rjs_throw(g, f.to_js(g));
        Err(Thrown)
    }
}

std_fn!(fn socket_set_no_delay(g, args) {
    let live = socket_state(g, args.this().0)?.live.clone();
    let on = to_bool(g, args.arg(0).0);
    match live.socket.set_no_delay(on) {
        Ok(()) => Ok(UNDEF),
        Err(e) => thrown_failure(g, failure("socket.setNoDelay", &live.shown, &e)),
    }
});

std_fn!(fn socket_set_keep_alive(g, args) {
    let what = "socket.setKeepAlive";
    let live = socket_state(g, args.this().0)?.live.clone();
    let idle = match keep_alive_arg(g, args.arg(0).0, what) {
        Ok(idle) => idle,
        Err(Bad::Failure(f)) => return thrown_failure(g, f),
        Err(Bad::Thrown) => return Err(Thrown),
    };
    match live.socket.set_keep_alive(idle) {
        Ok(()) => Ok(UNDEF),
        Err(e) => thrown_failure(g, failure(what, &live.shown, &e)),
    }
});

/// Seconds of idle time before the first probe, or `false` for none.
unsafe fn keep_alive_arg(g: *mut c_void, v: u64, what: &str) -> Result<Option<Duration>, Bad> {
    unsafe {
        if v == UNDEF || v == enc_bool(false) {
            return Ok(None);
        }
        let k = support::kind(g, v);
        if k != KIND_INT32 && k != KIND_DOUBLE {
            return Err(Failure::argument(
                "TypeError",
                format!("{what}: keepAlive must be a number of seconds or false"),
            )
            .into());
        }
        let secs = support::number(g, v)?;
        if !(1.0..=MAX_KEEP_ALIVE).contains(&secs) {
            return Err(Failure::argument(
                "RangeError",
                format!("{what}: keepAlive must be from 1 to {MAX_KEEP_ALIVE} seconds"),
            )
            .into());
        }
        Ok(Some(Duration::from_secs_f64(secs)))
    }
}

std_fn!(fn socket_start_tls(g, _args) {
    Ok(host::rejected_with(g, not_yet("socket.startTls").to_js(g)))
});

std_fn!(fn socket_close(g, args) {
    let this = args.this().0;
    let live = socket_state(g, this)?.live.clone();
    let (promise, reply) = promise_of(g, |_, _: sk_net::Result<()>| Ok(UNDEF));
    live.socket.close(reply);
    Ok(promise)
});

/// A rejection nobody waits for is not reported.
unsafe fn closed_promise(g: *mut c_void, id: u64) -> u64 {
    unsafe {
        let (promise, settler) = host::deferred(g);
        CLOSED.with(|c| c.borrow_mut().insert(id, (tasks::owner(g), settler)));
        let noop = make_fn(g, "", 0, nothing);
        let _ = call(g, get(g, promise, "then"), promise, &[UNDEF, noop]);
        promise
    }
}

std_fn!(fn nothing(_g, _args) {
    Ok(UNDEF)
});

fn on_ended(g: usize, id: u64, shown: String, r: sk_net::Result<()>) {
    let Some((_, settler)) = CLOSED.with(|c| c.borrow_mut().remove(&id)) else {
        return;
    };
    let g = g as *mut c_void;
    // SAFETY: on the JS thread, in the pump.
    unsafe {
        match r {
            Ok(()) => settler.resolve(g, UNDEF),
            Err(e) => settler.reject(g, failure("socket.closed", &shown, &e).to_js(g)),
        }
    }
}

std_fn!(fn on_abort(g, args) {
    let id = support::number(g, args.arg(0).0)? as u64;
    CONNECTING.with(|m| {
        if let Some(c) = m.borrow_mut().get_mut(&id) {
            c.aborted = true;
            c.handle.cancel();
        }
    });
    Ok(UNDEF)
});

/// The signal's reason when it aborted the connection.
unsafe fn settled(g: *mut c_void, id: u64) -> Option<u64> {
    unsafe {
        let c = CONNECTING.with(|m| m.borrow_mut().remove(&id))?;
        let (signal, listener) = c.signal?;
        let _ = call(
            g,
            get(g, signal, "removeEventListener"),
            signal,
            &[js_string(g, "abort"), listener],
        );
        let reason = c.aborted.then(|| get(g, signal, "reason"));
        redjs_unprotect(g, listener);
        redjs_unprotect(g, signal);
        reason
    }
}

struct Options {
    connect: ConnectOptions,
    target: Target,
    signal: Option<u64>,
}

unsafe fn options_from(g: *mut c_void, bag: u64, what: &str) -> Result<Options, Bad> {
    unsafe {
        if !is_cell(bag) || support::kind(g, bag) == KIND_STRING {
            return Err(Failure::argument(
                "TypeError",
                format!("{what}: options must be an object with host and port"),
            )
            .into());
        }
        let host = support::string(g, opt(g, bag, "host")?, &format!("{what}: host"))?;
        let p = opt(g, bag, "port")?;
        let k = support::kind(g, p);
        if k != KIND_INT32 && k != KIND_DOUBLE {
            return Err(
                Failure::argument("TypeError", format!("{what}: port must be a number")).into(),
            );
        }
        let port = support::number(g, p)?;
        if port.fract() != 0.0 || !(1.0..=65535.0).contains(&port) {
            return Err(Failure::argument(
                "RangeError",
                format!("{what}: port must be a whole number from 1 to 65535"),
            )
            .into());
        }
        let mut connect = ConnectOptions::new(host, port as u16);
        let target = match Target::parse(&connect.host, connect.port) {
            Ok(t) => t,
            Err(e) => {
                return Err(
                    Failure::argument("TypeError", format!("{what}: host {}", e.detail)).into(),
                );
            }
        };
        let tls = opt(g, bag, "tls")?;
        if tls != UNDEF && to_bool(g, tls) {
            return Err(not_yet(what).into());
        }
        let no_delay = opt(g, bag, "noDelay")?;
        connect.no_delay = no_delay == UNDEF || to_bool(g, no_delay);
        connect.keep_alive = keep_alive_arg(g, opt(g, bag, "keepAlive")?, what)?;
        let timeout = opt(g, bag, "timeout")?;
        let ms = if timeout == UNDEF {
            DEFAULT_TIMEOUT_MS
        } else {
            ms_arg(g, timeout, &format!("{what}: timeout"))?
        };
        if ms < 0.0 {
            return Err(Failure::argument(
                "RangeError",
                format!("{what}: timeout must not be negative"),
            )
            .into());
        }
        connect.timeout = if ms == 0.0 || ms > NO_LIMIT_MS {
            None
        } else {
            Duration::try_from_secs_f64(ms / 1000.0).ok()
        };
        let local = opt(g, bag, "localAddress")?;
        if local != UNDEF {
            let text = support::string(g, local, &format!("{what}: localAddress"))?;
            match text.parse::<IpAddr>() {
                Ok(ip) => connect.local_address = Some(ip),
                Err(_) => {
                    return Err(Failure::argument("TypeError", format!("{what}: localAddress must be an IP address of this machine, not {text:?}")).into());
                }
            }
        }
        let signal = match opt(g, bag, "signal")? {
            UNDEF => None,
            s if abort::is_signal(g, s) => Some(s),
            _ => {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: signal must be an AbortSignal"),
                )
                .into())
            }
        };
        Ok(Options {
            connect,
            target,
            signal,
        })
    }
}

std_fn!(fn tcp_connect(g, args) {
    let what = "TcpSocket.connect";
    let bag = args.arg(0).0;
    Ok(tasks::promised(g, || {
        let Options { mut connect, target, signal } = options_from(g, bag, what)?;
        if let Some(s) = signal && abort::is_aborted(g, s) {
            return Ok(host::rejected_with(g, get(g, s, "reason")));
        }
        let shown = format!("{}:{}", connect.host, connect.port);
        let scope = crate::permissions::of(tasks::owner(g));
        let Some(place) = Place::take(scope.clone()) else {
            let message = match scope {
                Some(_) => format!("{what}: the isolate already has {PER_ISOLATE} sockets open, or isolates together have the most the host allows them; close the ones you are done with"),
                None => format!("{what}: {LIMIT} sockets are already open; close the ones you are done with (await using closes one at the end of its block)"),
            };
            return Err(Failure::new("QuotaExceededError", "EMFILE", message).into());
        };
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let page = PAGE.with(|p| p.get());
        let allow = if let Some(scope) = scope {
            use crate::permissions::Dest;
            use sk_runtime::redjs::webapi::isolate::network::public_address;
            let literal = match target.host {
                sk_net::Host::Ip(ip) => ip,
                sk_net::Host::Name(_) => IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            };
            let explicit = scope.permissions.tcp.iter().any(|r| r.explicitly_allows_address(&target, literal));
            connect.allow_address = match (&target.host, explicit) {
                (sk_net::Host::Ip(_), true) => None,
                (sk_net::Host::Name(_), true) => Some(|ip| ip.to_canonical().is_loopback() || public_address(ip)),
                _ => Some(public_address),
            };
            Box::new(move |t: &sk_net::Target| {
                let dest = match &t.host { sk_net::Host::Ip(ip) => Dest::Ip(*ip), sk_net::Host::Name(n) => Dest::Name(n) };
                scope.permissions.tcp.iter().any(|r| r.allows(dest, t.port))
            }) as sk_net::Allow
        } else { crate::embed::network_allow() };
        let (gu, owner) = (g as usize, tasks::owner(g));
        let ended_shown = shown.clone();
        let ended: sk_net::Ended = Box::new(move |r| {
            drop(place);
            tasks::finish(owner, Box::new(move || on_ended(gu, id, ended_shown, r)));
        });
        let message_shown = shown.clone();
        let (promise, reply) = promise_of(g, move |g, r: sk_net::Result<sk_net::Opened>| unsafe {
            if let Some(reason) = settled(g, id) {
                if let Ok(o) = r {
                    o.socket.close(Box::new(|_| {}));
                }
                return Err(reason);
            }
            let opened = match r {
                Ok(o) => o,
                Err(e) if e.code == Code::Forbidden => {
                    return Err(refused(what, &message_shown, &target).to_js(g));
                }
                Err(e) => return Err(failure(what, &message_shown, &e).to_js(g)),
            };
            if PAGE.with(|p| p.get()) != page {
                opened.socket.close(Box::new(|_| {}));
                let f = Failure::new("AbortError", "ECANCELED", format!("{what}: {message_shown}: the page reloaded before the socket connected"));
                return Err(f.to_js(g));
            }
            let live = Arc::new(Live { socket: opened.socket, shown: message_shown });
            MADE.with(|m| {
                let mut m = m.borrow_mut();
                m.retain(|(_, w)| w.strong_count() > 0);
                m.push((tasks::owner(g), Arc::downgrade(&live)));
            });
            let this = socket_state_new(g, SocketState { live, pending: 0, protected: false });
            support::slot_set(g, this, "localAddress", address(g, opened.local));
            support::slot_set(g, this, "remoteAddress", address(g, opened.remote));
            support::slot_set(g, this, "closed", closed_promise(g, id));
            Ok(this)
        });
        let watched = match signal {
            Some(s) => {
                let listener = bound(g, "abort", 1, on_abort, UNDEF, &[enc_f64(id as f64)])?;
                let once = new_object(g, UNDEF);
                define(g, once, "once", TRUE, 0);
                let _ = call(g, get(g, s, "addEventListener"), s, &[js_string(g, "abort"), listener, once]);
                redjs_protect(g, s);
                redjs_protect(g, listener);
                Some((s, listener))
            }
            None => None,
        };
        let handle = match sk_net::open(connect, allow, ended, reply) {
            Ok(h) => h,
            Err(e) => {
                if let Some((s, l)) = watched {
                    redjs_unprotect(g, l);
                    redjs_unprotect(g, s);
                }
                let e = sk_net::Error::io(&e, "starting the sockets' thread");
                return Err(failure(what, &shown, &e).into());
            }
        };
        CONNECTING.with(|m| m.borrow_mut().insert(id, Connect { owner, handle, signal: watched, aborted: false }));
        Ok(promise)
    }))
});

/// The thread's connections close and its connects stop; no JS runs, so nothing is settled.
pub(super) fn forget_thread() {
    close_all();
    CONNECTING.with(|m| m.borrow_mut().clear());
    CLOSED.with(|m| m.borrow_mut().clear());
}

/// [`forget_thread`] for the sockets of one context of this thread.
pub(super) fn forget_context(owner: ContextId) {
    let connecting = CONNECTING.with(|m| {
        let mut m = m.borrow_mut();
        let ids: Vec<u64> = m
            .iter()
            .filter(|(_, c)| c.owner == owner)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| m.remove(&id))
            .collect::<Vec<_>>()
    });
    for c in &connecting {
        c.handle.cancel();
    }
    CLOSED.with(|m| m.borrow_mut().retain(|_, (o, _)| *o != owner));
    let made = MADE.with(|m| {
        let mut m = m.borrow_mut();
        let (theirs, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *m)
            .into_iter()
            .partition(|(o, _)| *o == owner);
        *m = rest;
        theirs
    });
    for (_, live) in made {
        if let Some(live) = live.upgrade() {
            live.socket.close(Box::new(|_| {}));
        }
    }
}

pub(super) unsafe fn install(g: *mut c_void, profile: crate::stdlib::Profile) -> u64 {
    unsafe {
        let class = support::class(
            g,
            &ClassSpec {
                name: "TcpSocket",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("setNoDelay", 1, socket_set_no_delay),
                    ("setKeepAlive", 1, socket_set_keep_alive),
                    ("startTls", 0, socket_start_tls),
                    ("close", 0, socket_close),
                ],
                getters: &[
                    ("readable", socket_readable),
                    ("writable", socket_writable),
                    ("localAddress", socket_local),
                    ("remoteAddress", socket_remote),
                    ("tls", socket_tls),
                    ("closed", socket_closed),
                ],
                accessors: &[],
            },
        );
        support::symbol_method(
            g,
            class.proto,
            "asyncDispose",
            "[Symbol.asyncDispose]",
            socket_close,
        );
        static_fn(g, class.ctor, "connect", 1, tcp_connect);
        for name in ["TcpReadSource", "TcpWriteSink"] {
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
        if profile == crate::stdlib::Profile::Main {
            crate::js::on_reload(|_| close_all());
            crate::js::on_shutdown(|_| close_all());
        }
        class.ctor
    }
}
