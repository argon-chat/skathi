//! `skathi:diagnostics`: what an error reporter needs from the host, with no vendor in it. A durable
//! outbox sent from a host thread, host events for breadcrumbs (console lines, HTTP exchanges, window
//! changes, send results), the machine's context, the run's session and the bundle's debug ID.
//!
//! Debug hosts and `sk dev` send nothing unless `SK_DIAGNOSTICS=1`. The user's consent is kept in
//! the diagnostics folder, so it holds from the first line of the next launch.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::http::Exchange;
use sk_runtime::redjs::webapi::util::*;
use sk_runtime::{host, JsRuntime};

use super::support::tasks;
use super::support::*;

mod context;
pub(crate) use context::app_debug_id;
#[cfg(sk_debugger)]
pub(crate) use context::debug_id;
mod outbox;
mod sender;
mod session;

pub(crate) use context::{set_gpu, Gpu};

const FLUSH_AT_EXIT: Duration = Duration::from_secs(2);
const MAX_QUEUED_EVENTS: usize = 1000;
const MAX_CONSOLE_LINE: usize = 8 * 1024;
const MAX_SESSION_DATA: usize = 64 * 1024;
/// The URL JSC gives the native image's frames: sk-aot compiles `native-input.js` from its folder.
const AOT_INPUT_URL: &str = "./native-input.js";
const APP_URL: &str = "sk://app.prod.js";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

struct Setup {
    enabled: bool,
    start_ms: u64,
    dir: Option<PathBuf>,
}

static SETUP: OnceLock<Setup> = OnceLock::new();
static CONSENT: AtomicBool = AtomicBool::new(true);
/// An opt-out this run could not save: the file would still say yes.
static UNSAVED_OPT_OUT: AtomicBool = AtomicBool::new(false);
static SESSIONS: Mutex<Option<session::Sessions>> = Mutex::new(None);

fn setup() -> &'static Setup {
    SETUP.get_or_init(|| {
        let devtools = sk_desktop::args::process().host.devtools;
        let release = cfg!(feature = "prod") && !cfg!(debug_assertions);
        let asked = std::env::var("SK_DIAGNOSTICS").is_ok_and(|v| v.trim() == "1");
        let dir = (!devtools)
            .then(super::own_folder)
            .flatten()
            .map(|root| root.join("diagnostics"));
        Setup {
            enabled: !devtools && (release || asked),
            start_ms: now_ms(),
            dir,
        }
    })
}

/// The kept consent, read again each time: another instance of the app may have changed it.
fn consent() -> bool {
    if UNSAVED_OPT_OUT.load(Ordering::Relaxed) {
        return false;
    }
    if let Some(dir) = &setup().dir {
        let kept = match std::fs::read(dir.join("consent")) {
            Ok(b) => b.trim_ascii() != b"0",
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => CONSENT.load(Ordering::Relaxed),
            Err(_) => false,
        };
        CONSENT.store(kept, Ordering::Relaxed);
    }
    CONSENT.load(Ordering::Relaxed)
}

fn sending() -> bool {
    setup().enabled && consent()
}

static BEGUN: std::sync::Once = std::sync::Once::new();

/// On the app's first use of the module: an app that never touches it gets no session files,
/// sender thread or hooks.
fn begin() {
    BEGUN.call_once(start);
}

/// The session, the consent, and the sender for what the last run left.
fn start() {
    let setup = setup();
    sk_runtime::redjs::webapi::set_console_hook(on_console);
    sk_runtime::redjs::webapi::http::set_exchange_hook(on_exchange);
    let Some(dir) = &setup.dir else {
        return;
    };
    let sessions = session::Sessions::begin(setup.enabled.then_some(dir.as_path()), setup.start_ms);
    *SESSIONS.lock().unwrap_or_else(|e| e.into_inner()) = Some(sessions);
    if setup.enabled {
        sender::start(dir.join("outbox"));
    }
}

/// A clean close; later `updateSession` calls keep it `exited`.
pub(crate) fn end_session() {
    if let Some(sessions) = SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        sessions.end(now_ms());
    }
}

/// The last quit hook: the outbox gets what is left of the close's deadline, at most [`FLUSH_AT_EXIT`].
pub(crate) fn flush_at_exit() {
    if BEGUN.is_completed() && sending() {
        sender::flush(FLUSH_AT_EXIT.min(crate::shutdown::time_left(Duration::from_millis(500))));
    }
}

pub(super) enum HostEvent {
    Console {
        timestamp: u64,
        level: String,
        message: String,
    },
    Http {
        timestamp: u64,
        api: &'static str,
        method: String,
        url: String,
        status: u16,
        duration: f64,
    },
    Lifecycle {
        timestamp: u64,
        action: &'static str,
        window: String,
    },
    Outbox {
        timestamp: u64,
        category: String,
        status: u16,
        headers: Vec<(String, String)>,
    },
}

static LISTENING: AtomicBool = AtomicBool::new(false);
static QUEUE: Mutex<VecDeque<HostEvent>> = Mutex::new(VecDeque::new());
static SCHEDULED: AtomicBool = AtomicBool::new(false);

fn set_listening(on: bool) {
    LISTENING.store(on, Ordering::Relaxed);
    sk_runtime::redjs::webapi::set_console_hook_active(on);
}

thread_local! {
    static LISTENERS: RefCell<(usize, Vec<u64>)> = const { RefCell::new((0, Vec::new())) };
    /// A console line a listener prints is not another event.
    static DELIVERING: Cell<bool> = const { Cell::new(false) };
}

/// Queued for the listeners, delivered at the next pump; dropped while nothing listens.
pub(super) fn push(event: HostEvent) {
    if !LISTENING.load(Ordering::Relaxed) {
        return;
    }
    {
        let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if queue.len() >= MAX_QUEUED_EVENTS {
            queue.pop_front();
        }
        queue.push_back(event);
    }
    if !SCHEDULED.swap(true, Ordering::AcqRel) {
        tasks::finish(tasks::main(), Box::new(deliver));
    }
}

/// A window opened, closed, took or lost focus, or was minimized or restored.
pub(crate) fn lifecycle(action: &'static str, window: String) {
    push(HostEvent::Lifecycle {
        timestamp: now_ms(),
        action,
        window,
    });
}

fn on_console(method: &str, line: &str) {
    if !LISTENING.load(Ordering::Relaxed) || DELIVERING.get() {
        return;
    }
    let mut end = line.len().min(MAX_CONSOLE_LINE);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    push(HostEvent::Console {
        timestamp: now_ms(),
        level: method.to_string(),
        message: redact_home(&line[..end]).into_owned(),
    });
}

/// The URL without query, fragment or `user:pass@`.
fn without_query(url: &str) -> String {
    let url = url.find(['?', '#']).map_or(url, |at| &url[..at]);
    let Some(scheme) = url.find("://").map(|at| at + 3) else {
        return url.to_string();
    };
    let rest = &url[scheme..];
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    match authority.rfind('@') {
        Some(at) => format!("{}{}", &url[..scheme], &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// The user's home folder in `text` as `~`, so the paths in what is sent do not name the user.
fn redact_home(text: &str) -> std::borrow::Cow<'_, str> {
    static HOMES: OnceLock<Vec<String>> = OnceLock::new();
    let homes = HOMES.get_or_init(|| {
        let Some(home) = std::env::home_dir().filter(|h| h.is_absolute()) else {
            return Vec::new();
        };
        let home = home.to_string_lossy();
        let home = home.trim_end_matches(['/', '\\']);
        if home.len() < 2 {
            return Vec::new();
        }
        let mut homes = vec![home.to_string()];
        if cfg!(windows) {
            homes.push(home.replace('\\', "/"));
        }
        homes
    });
    redact(text, homes, cfg!(windows))
}

fn redact<'a>(text: &'a str, homes: &[String], fold_case: bool) -> std::borrow::Cow<'a, str> {
    let mut text = std::borrow::Cow::Borrowed(text);
    for home in homes {
        let (t, h) = (text.as_bytes(), home.as_bytes());
        let mut out = String::new();
        let (mut last, mut i) = (0, 0);
        while i + h.len() <= t.len() {
            let end = i + h.len();
            let same = if fold_case {
                t[i..end].eq_ignore_ascii_case(h)
            } else {
                t[i..end] == *h
            };
            // `C:\Users\bob` is not the start of `C:\Users\bobby`.
            if same
                && t.get(end)
                    .is_none_or(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
            {
                out.push_str(&text[last..i]);
                out.push('~');
                (last, i) = (end, end);
            } else {
                i += 1;
            }
        }
        if last > 0 {
            out.push_str(&text[last..]);
            text = std::borrow::Cow::Owned(out);
        }
    }
    text
}

fn on_exchange(exchange: &Exchange<'_>) {
    push(HostEvent::Http {
        timestamp: now_ms(),
        api: exchange.api,
        method: exchange.method.to_string(),
        url: redact_home(&without_query(exchange.url)).into_owned(),
        status: exchange.status,
        duration: exchange.duration.as_secs_f64() * 1000.0,
    });
}

unsafe fn event_object(g: *mut c_void, event: &HostEvent) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        let set_str = |key: &str, v: &str| define(g, o, key, js_string(g, v), 0);
        let set_num = |key: &str, v: f64| define(g, o, key, enc_f64(v), 0);
        match event {
            HostEvent::Console {
                timestamp,
                level,
                message,
            } => {
                set_str("type", "console");
                set_num("timestamp", *timestamp as f64);
                set_str("level", level);
                set_str("message", message);
            }
            HostEvent::Http {
                timestamp,
                api,
                method,
                url,
                status,
                duration,
            } => {
                set_str("type", "http");
                set_num("timestamp", *timestamp as f64);
                set_str("api", api);
                set_str("method", method);
                set_str("url", url);
                set_num("status", f64::from(*status));
                set_num("duration", *duration);
            }
            HostEvent::Lifecycle {
                timestamp,
                action,
                window,
            } => {
                set_str("type", "app.lifecycle");
                set_num("timestamp", *timestamp as f64);
                set_str("action", action);
                set_str("window", window);
            }
            HostEvent::Outbox {
                timestamp,
                category,
                status,
                headers,
            } => {
                set_str("type", "outbox");
                set_num("timestamp", *timestamp as f64);
                set_str("category", category);
                set_num("status", f64::from(*status));
                let h = new_object(g, UNDEF);
                for (k, v) in headers {
                    define(g, h, k, js_string(g, v), 0);
                }
                define(g, o, "headers", h, 0);
            }
        }
        o
    }
}

fn deliver() {
    SCHEDULED.store(false, Ordering::Release);
    let events = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    let (owner, listeners) = LISTENERS.with(|l| l.borrow().clone());
    if events.is_empty() || listeners.is_empty() {
        return;
    }
    JsRuntime::with(|rt| unsafe {
        let g = rt.raw();
        if g as usize != owner {
            return;
        }
        DELIVERING.set(true);
        for event in &events {
            let object = event_object(g, event);
            for &listener in &listeners {
                // One that an earlier listener took off is no longer protected, and is not called.
                if !LISTENERS.with(|l| l.borrow().1.contains(&listener)) {
                    continue;
                }
                if let Err(e) = call(g, listener, UNDEF, &[object]) {
                    let report = get(g, glue::rjs_global(g), "reportError");
                    let _ = call(g, report, UNDEF, &[e]);
                }
            }
        }
        DELIVERING.set(false);
    });
}

fn forget_listeners() {
    let (owner, listeners) = LISTENERS.with(|l| std::mem::take(&mut *l.borrow_mut()));
    set_listening(false);
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    if owner != 0 {
        for listener in listeners {
            // SAFETY: on the JS thread of the context that protected it.
            unsafe { redjs_unprotect(owner as *mut c_void, listener) };
        }
    }
}

std_fn!(fn on_host_event(g, args) {
    begin();
    let listener = args.arg(0).0;
    if kind(g, listener) != KIND_FUNCTION {
        return type_error(g, "diagnostics.onHostEvent: the listener must be a function");
    }
    redjs_protect(g, listener);
    LISTENERS.with(|l| {
        let mut l = l.borrow_mut();
        l.0 = g as usize;
        l.1.push(listener);
    });
    set_listening(true);
    let off = make_fn(g, "", 0, off_host_event);
    Ok(call(g, get(g, off, "bind"), off, &[UNDEF, listener]).unwrap_or(UNDEF))
});

std_fn!(fn off_host_event(g, args) {
    let listener = args.arg(0).0;
    let removed = LISTENERS.with(|l| {
        let mut l = l.borrow_mut();
        let at = l.1.iter().position(|&x| glue::rjs_strict_equals(g, x, listener) != 0)?;
        let gone = l.1.remove(at);
        set_listening(!l.1.is_empty());
        Some(gone)
    });
    if let Some(listener) = removed {
        redjs_unprotect(g, listener);
    }
    Ok(UNDEF)
});

std_fn!(fn get_enabled(_g, _args) {
    begin();
    Ok(enc_bool(setup().enabled))
});

std_fn!(fn get_consent(_g, _args) {
    begin();
    Ok(enc_bool(consent()))
});

std_fn!(fn set_consent(g, args) {
    begin();
    let v = args.arg(0).0;
    if v != TRUE && v != FALSE {
        return type_error(g, "diagnostics.setConsent: pass true or false");
    }
    let consent = v == TRUE;
    CONSENT.store(consent, Ordering::Relaxed);
    UNSAVED_OPT_OUT.store(false, Ordering::Relaxed);
    if let Some(dir) = &setup().dir {
        let bit: &[u8] = if consent { b"1" } else { b"0" };
        if let Err(e) = session::write_atomic(&dir.join("consent"), bit) {
            UNSAVED_OPT_OUT.store(!consent, Ordering::Relaxed);
            eprintln!("[diagnostics] the consent could not be kept for the next launch: {e}");
        }
    }
    if setup().enabled {
        sender::allow(consent);
    }
    Ok(UNDEF)
});

std_fn!(fn debug_ids(g, _args) {
    begin();
    let o = new_object(g, UNDEF);
    if let Some(id) = app_debug_id() {
        define(g, o, APP_URL, js_string(g, id), 0);
    }
    Ok(o)
});

std_fn!(fn source_sections(g, _args) {
    begin();
    let list = new_array(g);
    if let Some((offset, lines)) = context::aot_app_lines() {
        let s = new_object(g, UNDEF);
        define(g, s, "url", js_string(g, AOT_INPUT_URL), 0);
        define(g, s, "firstLine", enc_f64(f64::from(offset) + 1.0), 0);
        define(g, s, "lastLine", enc_f64(f64::from(offset) + f64::from(lines)), 0);
        define(g, s, "target", js_string(g, APP_URL), 0);
        define(g, s, "lineOffset", enc_f64(f64::from(offset)), 0);
        set_i(g, list, 0, s);
    }
    Ok(list)
});

unsafe fn culture(g: *mut c_void) -> (String, String) {
    unsafe {
        let intl = get(g, glue::rjs_global(g), "Intl");
        let options = call(g, get(g, intl, "DateTimeFormat"), intl, &[])
            .and_then(|format| call(g, get(g, format, "resolvedOptions"), format, &[]));
        let Ok(options) = options else {
            return (String::new(), String::new());
        };
        let read = |key: &str| read_string(g, get(g, options, key)).unwrap_or_default();
        (read("locale"), read("timeZone"))
    }
}

std_fn!(fn context_of(g, _args) {
    begin();
    let mut value = context::context(setup().start_ms);
    let (locale, time_zone) = culture(g);
    value["culture"] = serde_json::json!({ "locale": locale, "timeZone": time_zone });
    Ok(host::to_js(g, &value))
});

unsafe fn session_object(g: *mut c_void, s: &session::Session) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "id", js_string(g, &s.id), 0);
        define(g, o, "started", enc_f64(s.started as f64), 0);
        define(g, o, "data", host::to_js(g, &s.data), 0);
        o
    }
}

std_fn!(fn session_of(g, _args) {
    begin();
    let guard = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    let fallback;
    let sessions = match guard.as_ref() {
        Some(s) => s,
        None => {
            fallback = session::Sessions::begin(None, setup().start_ms);
            &fallback
        }
    };
    let o = new_object(g, UNDEF);
    define(g, o, "current", session_object(g, &sessions.current), 0);
    let previous = match &sessions.previous {
        Some(p) => {
            let po = session_object(g, &p.session);
            define(g, po, "status", js_string(g, if p.exited { "exited" } else { "abnormal" }), 0);
            define(g, po, "ended", p.ended.map_or(NULL, |e| enc_f64(e as f64)), 0);
            po
        }
        None => NULL,
    };
    define(g, o, "previous", previous, 0);
    Ok(o)
});

std_fn!(fn update_session(g, args) {
    begin();
    let text = host::stringify(g, args.arg(0).0).unwrap_or_else(|| "null".into());
    if text.len() > MAX_SESSION_DATA {
        return range_error(g, "diagnostics.updateSession: the data is over 64 KiB as JSON; keep less with the session");
    }
    let data = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    if let Some(sessions) = SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        sessions.update(data);
    }
    Ok(UNDEF)
});

unsafe fn entry_of(g: *mut c_void, bag: u64) -> Js<outbox::Entry> {
    unsafe {
        if !is_cell(bag) {
            return type_error(g, "outbox.enqueue: pass { url, headers, body, category }");
        }
        let url = string(g, try_option(g, bag, "url")?, "outbox.enqueue: url")?;
        let lower = url.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return type_error(g, "outbox.enqueue: url must be an http: or https: URL");
        }
        let category = string(
            g,
            try_option(g, bag, "category")?,
            "outbox.enqueue: category",
        )?;
        if !outbox::valid_category(&category) {
            return type_error(
                g,
                "outbox.enqueue: category must be 1 to 32 letters, digits, '-' or '_'",
            );
        }
        let body_v = try_option(g, bag, "body")?;
        let body = if kind(g, body_v) == KIND_STRING {
            read_string(g, body_v).unwrap_or_default().into_bytes()
        } else if let Some(bytes) = bufferish(g, body_v) {
            bytes.to_vec()
        } else {
            return type_error(
                g,
                "outbox.enqueue: body must be a string, an ArrayBuffer or a view of one",
            );
        };
        let mut headers = Vec::new();
        let headers_v = try_option(g, bag, "headers")?;
        if is_cell(headers_v) {
            let object = get(g, glue::rjs_global(g), "Object");
            let pairs = call(g, get(g, object, "entries"), object, &[headers_v]).map_err(|e| {
                glue::rjs_throw(g, e);
                Thrown
            })?;
            for i in 0..array_len(g, pairs) {
                let pair = get_i(g, pairs, i);
                let name = string(g, get_i(g, pair, 0), "outbox.enqueue: a header name")?;
                let value = string(g, get_i(g, pair, 1), "outbox.enqueue: a header value")?;
                headers.push((name, value));
            }
        } else if headers_v != UNDEF {
            return type_error(g, "outbox.enqueue: headers must be an object of strings");
        }
        let rewrite = try_option(g, bag, "rewriteSentAt")?;
        Ok(outbox::Entry {
            url,
            headers,
            body,
            category,
            rewrite_sent_at: rewrite != UNDEF && glue::rjs_to_boolean(g, rewrite) != 0,
        })
    }
}

std_fn!(fn enqueue(g, args) {
    begin();
    let entry = entry_of(g, args.arg(0).0)?;
    if !sending() {
        return Ok(FALSE);
    }
    Ok(enc_bool(match sender::enqueue(&entry) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("[diagnostics] an outbox entry could not be written: {e}");
            false
        }
    }))
});

std_fn!(fn hold(g, args) {
    begin();
    let category = string(g, args.arg(0).0, "outbox.hold: category")?;
    let until = number(g, args.arg(1).0)?;
    if !until.is_finite() {
        return type_error(g, "outbox.hold: until must be a time in milliseconds since the epoch");
    }
    sender::hold(&category, until.max(0.0) as u64);
    Ok(UNDEF)
});

std_fn!(fn flush(g, args) {
    begin();
    let timeout = match args.arg(0).0 {
        UNDEF => FLUSH_AT_EXIT,
        v => {
            let ms = number(g, v)?;
            if ms.is_nan() || ms < 0.0 {
                return range_error(g, "outbox.flush: timeout must be milliseconds, 0 or more");
            }
            Duration::from_millis(ms.min(600_000.0) as u64)
        }
    };
    let (promise, settler) = host::deferred(g);
    if !sending() {
        settler.resolve(g, TRUE);
        return Ok(promise);
    }
    let (owner, context) = (g as usize, tasks::owner(g));
    let waiter = std::thread::Builder::new()
        .name("sk-diagnostics-flush".into())
        .spawn(move || {
            let done = sender::flush(timeout);
            tasks::finish(context, Box::new(move || {
                JsRuntime::with(|rt| unsafe {
                    if rt.raw() as usize == owner {
                        settler.resolve(rt.raw(), enc_bool(done));
                    }
                });
            }));
        });
    if waiter.is_err() {
        return Ok(host::resolved(g, FALSE));
    }
    Ok(promise)
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let outbox_class = super::support::class(
            g,
            &ClassSpec {
                name: "Outbox",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("enqueue", 1, enqueue),
                    ("hold", 2, hold),
                    ("flush", 0, flush),
                ],
                getters: &[],
                accessors: &[],
            },
        );
        let class = super::support::class(
            g,
            &ClassSpec {
                name: "Diagnostics",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("setConsent", 1, set_consent),
                    ("debugIds", 0, debug_ids),
                    ("sourceSections", 0, source_sections),
                    ("context", 0, context_of),
                    ("session", 0, session_of),
                    ("updateSession", 1, update_session),
                    ("onHostEvent", 1, on_host_event),
                ],
                getters: &[("enabled", get_enabled), ("consent", get_consent)],
                accessors: &[],
            },
        );
        let diagnostics = new_object(g, class.proto);
        define(
            g,
            diagnostics,
            "outbox",
            new_object(g, outbox_class.proto),
            1 | 4,
        );
        define(g, std, "diagnostics", diagnostics, 0);
        crate::js::on_reload(|_| forget_listeners());
        crate::js::on_shutdown(|_| forget_listeners());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_http_breadcrumb_keeps_no_query_fragment_or_credentials() {
        assert_eq!(
            super::without_query("https://api.test/v1/items?token=secret#top"),
            "https://api.test/v1/items"
        );
        assert_eq!(
            super::without_query("https://api.test/a#b?c"),
            "https://api.test/a"
        );
        assert_eq!(
            super::without_query("https://bob:hunter2@api.test/a@b?c=d@e"),
            "https://api.test/a@b"
        );
    }

    #[test]
    fn the_home_folder_reads_as_a_tilde_and_a_longer_name_is_left_alone() {
        let homes = ["C:\\Users\\bob".to_string(), "C:/Users/bob".to_string()];
        assert_eq!(
            super::redact(
                "ENOENT c:\\users\\BOB\\a.txt, file:///C:/Users/bob/b and C:\\Users\\bobby\\c",
                &homes,
                true
            ),
            "ENOENT ~\\a.txt, file:///~/b and C:\\Users\\bobby\\c"
        );
    }
}
