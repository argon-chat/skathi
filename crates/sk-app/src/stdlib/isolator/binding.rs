use super::*;
use redjs::glue;
use std::sync::atomic::{AtomicU64, Ordering};

struct Handle {
    id: u64,
    name: String,
    module: Option<String>,
}

fn handle_class() -> redjs::capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| unsafe { make_host_class::<Handle>("IsolateHandle") as usize }) as _
}

unsafe fn handle(g: G, args: &HostArgs, module: bool) -> Js<(u64, String, Option<String>)> {
    unsafe {
        if let Some(h) = host_data::<Handle>(g, handle_class(), args.this().0) {
            if h.module.is_some() == module {
                return Ok((h.id, h.name.clone(), h.module.clone()));
            }
        }
        type_error(g, "Invalid isolate method receiver")
    }
}

pub(super) unsafe fn error(g: G, id: u64, name: &str, code: &str, message: &str) -> u64 {
    unsafe {
        let err = error_value(g, 0, message);
        let proto = prototype(g, "IsolateError");
        if is_cell(proto) {
            redjs::capi::JSObjectSetPrototype(g, err as _, proto as _);
        }
        define(g, err, "name", js_string(g, "IsolateError"), 2);
        define(g, err, "code", js_string(g, code), 1 | 4);
        define(g, err, "isolateId", enc_f64(id as f64), 1 | 4);
        define(g, err, "isolateName", js_string(g, name), 1 | 4);
        err
    }
}

pub(super) fn prop(c: &Context, obj: u64, key: &str) -> Result<u64, u64> {
    c.get(Value(obj), &c.atom(key))
        .map(|v| v.0)
        .map_err(|e| match e {
            redjs::api::Error::Exception(v) => v.0,
            _ => c.error(1, &e.to_string()).0,
        })
}

pub(super) unsafe fn text(g: G, v: u64, what: &str) -> Result<String, u64> {
    unsafe {
        if kind(g, v) == KIND_STRING {
            if let Some(s) = read_string(g, v) {
                return Ok(s);
            }
        }
        Err(error_value(g, 1, &format!("{what} must be a string")))
    }
}

pub(super) unsafe fn keys_of(g: G, v: u64) -> Result<Vec<String>, u64> {
    unsafe {
        let mut keys = UNDEF;
        if glue::rjs_own_keys(g, v, &mut keys) != 0 {
            return Err(keys);
        }
        (0..array_len(g, keys))
            .map(|i| text(g, get_i(g, keys, i), "property name"))
            .collect()
    }
}

pub(super) unsafe fn sequence(g: G, v: u64, what: &str) -> Result<Vec<Root>, u64> {
    unsafe {
        if v == UNDEF {
            return Ok(Vec::new());
        }
        let mut info = glue::RjsBrandInfo::default();
        if glue::rjs_brand(g, v, &mut info) != glue::brand::ARRAY {
            return Err(error_value(g, 1, &format!("{what} must be an array")));
        }
        let c = Context::from_raw(g);
        let len = array_len(g, v);
        if len as usize > BYTE_LIMIT / size_of::<Root>() {
            return Err(error_value(
                g,
                2,
                &format!("{what} exceeds the isolate byte budget"),
            ));
        }
        (0..len)
            .map(|i| {
                c.get_index(Value(v), i)
                    .map(|v| Root::new(g, v.0))
                    .map_err(|e| match e {
                        redjs::api::Error::Exception(v) => v.0,
                        _ => c.error(1, &e.to_string()).0,
                    })
            })
            .collect()
    }
}

pub(super) unsafe fn source(g: G, v: u64, fallback: &str) -> Result<Source, u64> {
    unsafe {
        if kind(g, v) == KIND_STRING {
            return Ok(Source {
                text: text(g, v, "Module source")?,
                url: fallback.into(),
            });
        }
        let c = Context::from_raw(g);
        let text = text(g, prop(&c, v, "source")?, "Module source")?;
        let url = prop(&c, v, "url")?;
        Ok(Source {
            text,
            url: if url == UNDEF {
                fallback.into()
            } else {
                self::text(g, url, "Module URL")?
            },
        })
    }
}

std_fn!(fn supports(g, args) {
    let level = string(g, args.arg(0).0, "Isolate level")?;
    let support = capabilities::support(&level);
    let why = support.unavailable;
    let obj = new_object(g, UNDEF);
    define(g, obj, "available", enc_bool(why.is_none()), 0);
    if let Some(why) = why {
        define(g, obj, "reason", js_string(g, why), 0);
    }
    define(g, obj, "jit", enc_bool(support.jit), 0);
    define(g, obj, "wasm", enc_bool(support.wasm), 0);
    define(g, obj, "memoryLimit", js_string(g, support.memory), 0);
    define(g, obj, "taskTime", enc_bool(support.task_time), 0);
    define(g, obj, "shared", enc_bool(support.shared), 0);
    Ok(obj)
});

#[cfg(sk_devtools)]
fn description(id: u64, level: &str, grants: &Grants) -> crate::json::Json {
    use crate::json::Json;
    let strings = |v: &[String]| Json::arr(v.iter().map(Json::s).collect());
    let mut limits = Vec::new();
    if let Some(bytes) = grants.memory {
        limits.push(("memory", Json::n(bytes as f64)));
    }
    if let Some(duration) = grants.task_time {
        limits.push(("taskTime", Json::n(duration.as_millis() as f64)));
    }
    Json::obj(vec![
        ("id", Json::n(id as f64)),
        ("name", Json::s(&grants.name)),
        ("level", Json::s(level)),
        ("state", Json::s("running")),
        ("wasm", Json::Bool(grants.wasm)),
        ("modules", strings(&grants.modules)),
        ("limits", Json::obj(limits)),
        (
            "expose",
            Json::arr(
                grants
                    .functions
                    .keys()
                    .filter_map(|s| s.strip_prefix("host:"))
                    .map(Json::s)
                    .collect(),
            ),
        ),
        (
            "net",
            Json::obj(vec![
                (
                    "fetch",
                    strings(grants.net.fetch.as_deref().unwrap_or_default()),
                ),
                (
                    "websocket",
                    strings(grants.net.websocket.as_deref().unwrap_or_default()),
                ),
                ("tcp", strings(&grants.net.tcp)),
                (
                    "cookies",
                    Json::s(if grants.net.cookies { "own" } else { "none" }),
                ),
            ]),
        ),
        (
            "fs",
            Json::obj(vec![
                ("read", strings(&grants.fs.granted_read)),
                ("write", strings(&grants.fs.granted_write)),
            ]),
        ),
    ])
}

#[cfg(sk_devtools)]
pub(crate) fn describe() -> impl FnOnce() -> crate::json::Json + Send + 'static {
    let items = LIVE.with(|live| {
        live.borrow()
            .values()
            .filter_map(|e| match &*e.local.borrow() {
                Local::App(a)
                    if a.create.is_none()
                        && (e.backend.exit().is_none() || e.backend.lingering()) =>
                {
                    Some((
                        a.description.clone(),
                        e.backend.lingering(),
                        a.partition.as_ref().map(|p| p.data.clone()),
                        shared::describe(e),
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    move || {
        crate::json::Json::arr(
            items
                .into_iter()
                .map(|(mut description, lingering, part, pools)| {
                    if let crate::json::Json::Obj(fields) = &mut description {
                        if lingering {
                            fields.retain(|(key, _)| {
                                matches!(key.as_str(), "id" | "name" | "level" | "limits")
                            });
                            fields.push(("state".into(), crate::json::Json::s("lingering")));
                        } else {
                            partition::describe(fields, part.as_ref());
                            fields.push(("shared".into(), pools));
                        }
                    }
                    description
                })
                .collect(),
        )
    }
}

std_fn!(fn list(g, _args) {
    let items = LIVE.with(|live| {
        live.borrow()
            .values()
            .filter_map(|e| match &*e.local.borrow() {
                Local::App(a) if a.create.is_none() && (e.backend.exit().is_none() || e.backend.lingering()) => {
                    Some(a.object.v)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    let arr = new_array(g);
    for (i, v) in items.into_iter().enumerate() {
        set_i(g, arr, i as u32, v);
    }
    Ok(arr)
});

pub(super) unsafe fn isolate_handle(g: G, id: u64, name: &str) -> u64 {
    unsafe {
        host_create(
            g,
            handle_class(),
            prototype(g, "Isolate"),
            Handle {
                id,
                name: name.into(),
                module: None,
            },
        )
    }
}

std_fn!(fn create(g, args) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let opts = match capabilities::options(g, id, args.arg(0).0) {
        Ok(opts) => opts,
        Err(err) => return Ok(host::rejected_with(g, err)),
    };
    let name = opts.grants.name.clone();
    if RELOADING.get() {
        return Ok(host::rejected_with(
            g,
            error(g, id, &name, "terminated", "The app is reloading and creates no isolates until it runs again"),
        ));
    }
    let budget = Arc::new(Budget::default());
    // Charge each user of a shared store for the full record limit.
    if opts.grants.net.cookies && !budget.reserve(redjs::webapi::cookies::PRIVATE_JAR_BYTES) {
        return Ok(host::rejected_with(
            g,
            error(g, id, &name, "memory", "The cookie jar exceeds the isolate byte budget"),
        ));
    }
    let backend = match capabilities::backend(
        &opts.level, id, Context::from_raw(g).id(), budget.clone(), &opts.grants,
    ) {
        Ok(backend) => backend,
        Err(why) => return Ok(host::rejected_with(g, error(g, id, &name, "unsupported", why))),
    };
    let obj = isolate_handle(g, id, &name);
    let (exited, exit) = host::deferred(g);
    for (k, v) in [
        ("id", enc_f64(id as f64)),
        ("name", js_string(g, &name)),
        ("level", js_string(g, &opts.level)),
        ("exited", exited),
    ] {
        define(g, obj, k, v, 1 | 4);
    }
    for key in ["onmessage", "onmessageerror", "onerror", "onnetwork"] {
        define(g, obj, key, NULL, 0);
    }
    let (promise, created) = host::deferred(g);
    let local = Local::App(App {
        partition: opts.partition,
        object: Root::new(g, obj),
        create: Some(created),
        exited: Some(exit),
        expose: opts.expose,
        modules: opts.grants.modules.clone(),
        resolver: opts.resolver,
        #[cfg(sk_devtools)]
        description: crate::json::Json::Null,
    });
    let e = Endpoint::new(id, name, backend, budget, local);
    shared::bind(&e, opts.pools, &opts.grants.shared);
    let mut grants = opts.grants;
    #[cfg(feature = "fs")]
    if !grants.fs.read.is_empty() || !grants.fs.write.is_empty() {
        let (read, write) = (grants.fs.read.clone(), grants.fs.write.clone());
        NARROWING.with(|n| n.borrow_mut().insert(id, (opts.level, grants)));
        super::super::fs::narrow_grants(g, read, write, move |g, narrowed| unsafe {
            narrowed_fs(g, id, narrowed)
        });
        return Ok(promise);
    }
    grants.fs = FsGrant::default();
    launch(g, &e, &opts.level, grants);
    Ok(promise)
});

#[cfg(feature = "fs")]
thread_local! {
    /// Isolates whose fs grants a worker is checking, with the grants to start them with.
    static NARROWING: RefCell<HashMap<u64, (String, Grants)>> = RefCell::new(HashMap::new());
}

#[cfg(feature = "fs")]
unsafe fn narrowed_fs(
    g: G,
    id: u64,
    narrowed: Result<(super::super::fs::Narrowed, super::super::fs::Authority), String>,
) {
    let Some((level, mut grants)) = NARROWING.with(|n| n.borrow_mut().remove(&id)) else {
        return;
    };
    let Some(e) = endpoint(id) else { return };
    match narrowed {
        Ok((n, authority)) => {
            if level == "process" {
                grants.fs.authority = Some(authority);
            }
            grants.fs.granted_read = n.read;
            grants.fs.granted_write = n.write;
            grants.fs.spelled_read = n.spelled_read;
            grants.fs.spelled_write = n.spelled_write;
            unsafe { launch(g, &e, &level, grants) };
        }
        Err(why) => unsafe { end(g, &e, Exit::Crashed, "denied", Some(why)) },
    }
}

unsafe fn launch(g: G, e: &Endpoint, level: &str, grants: Grants) {
    #[cfg(sk_devtools)]
    if let Local::App(a) = &mut *e.local.borrow_mut() {
        a.description = description(e.id, level, &grants);
    }
    #[cfg(not(sk_devtools))]
    let _ = level;
    match e.backend.clone().start(grants) {
        Ok(()) => (),
        Err(StartError::Full(why)) => unsafe { end(g, e, Exit::Crashed, "unsupported", Some(why)) },
        Err(StartError::Failed(why)) => unsafe { finish(g, e, Exit::Crashed, Some(why)) },
    }
}

pub(super) unsafe fn ready(g: G, e: &Endpoint) {
    let ready = match &mut *e.local.borrow_mut() {
        Local::App(a) => a.create.take().map(|s| (s, a.object.v)),
        _ => None,
    };
    if let Some((s, v)) = ready {
        unsafe {
            s.resolve(g, v);
        }
    }
}

pub(super) unsafe fn finish(g: G, e: &Endpoint, why: Exit, startup: Option<String>) {
    unsafe { end(g, e, why, why.code(), startup) }
}

/// Ends `e` for `why`; a `create` still pending is rejected with `code`.
unsafe fn end(g: G, e: &Endpoint, why: Exit, code: &str, startup: Option<String>) {
    unsafe {
        let lingering = e.backend.lingering();
        if !lingering {
            LIVE.with(|live| live.borrow_mut().remove(&e.id));
        }
        crate::embed::forget_isolate(&Context::from_raw(g), e.id);
        let (created, exit) = match &mut *e.local.borrow_mut() {
            Local::App(a) => {
                if !lingering {
                    a.partition.take();
                }
                a.expose.clear();
                a.modules.clear();
                a.resolver.take();
                (a.create.take(), a.exited.take())
            }
            _ => return,
        };
        if let Some(c) = created {
            let msg = format!("The isolate ended with reason {code}");
            c.reject(
                g,
                error(g, e.id, &e.name, code, startup.as_deref().unwrap_or(&msg)),
            );
        }
        let code = why.code();
        let msg = format!("The isolate ended with reason {code}");
        let pending = e.pending.take();
        for (s, _charge) in pending.into_values() {
            s.reject(g, error(g, e.id, &e.name, code, &msg));
        }
        e.responses.borrow_mut().clear();
        e.callbacks.borrow_mut().clear();
        shared::ended(g, e, why, !lingering);
        if let Some(s) = exit {
            let obj = new_object(g, UNDEF);
            define(g, obj, "reason", js_string(g, code), 1 | 4);
            if lingering {
                define(g, obj, "lingering", TRUE, 1 | 4);
                let line = format!(
                    "Isolate {} ended with {code}, but its VM thread is still running",
                    e.id
                );
                if let Some(hook) = redjs::webapi::console_hook() {
                    hook("warn", &line);
                } else {
                    eprintln!("{line}");
                }
            }
            if let Some(message) = e.backend.storage_error() {
                define(g, obj, "storageError", js_string(g, &message), 1 | 4);
            }
            if let Some(status) = e.backend.exit_code() {
                define(g, obj, "exitCode", enc_f64(status as f64), 1 | 4);
            }
            s.resolve(g, obj);
        }
    }
}

pub(super) unsafe fn module(g: G, e: &Endpoint, key: String, names: Vec<String>) -> u64 {
    unsafe {
        let obj = host_create(
            g,
            handle_class(),
            prototype(g, "IsolateModule"),
            Handle {
                id: e.id,
                name: e.name.clone(),
                module: Some(key.clone()),
            },
        );
        define(g, obj, "specifier", js_string(g, &key), 1 | 4);
        define(g, obj, "exports", host::frozen_strings(g, &names), 1 | 4);
        obj
    }
}

#[derive(Default)]
pub(super) struct Reports(Arc<std::sync::Mutex<ReportBatch>>);

#[derive(Default)]
struct ReportBatch {
    pending: Vec<Report>,
    dropped: usize,
}

#[derive(PartialEq)]
enum Report {
    Address(String, std::net::SocketAddr),
    Certificate(String, String),
    Dropped(usize),
}

impl ReportBatch {
    fn into_reports(self) -> impl Iterator<Item = Report> {
        self.pending
            .into_iter()
            .chain((self.dropped > 0).then_some(Report::Dropped(self.dropped)))
    }

    fn push(&mut self, report: Report) -> bool {
        if self.pending.contains(&report) {
            return false;
        }
        if self.pending.len() >= 32 {
            self.dropped = self.dropped.saturating_add(1);
            return false;
        }
        self.pending.push(report);
        self.pending.len() == 1
    }
}

impl Reports {
    pub(super) fn address_refused(
        &self,
        app: &Arc<AppQueue>,
        id: u64,
        name: &str,
        address: std::net::SocketAddr,
    ) {
        self.post(app, id, Report::Address(name.to_owned(), address));
    }

    pub(super) fn certificate_refused(
        &self,
        app: &Arc<AppQueue>,
        id: u64,
        origin: &str,
        fingerprint: &str,
    ) {
        self.post(
            app,
            id,
            Report::Certificate(origin.to_owned(), fingerprint.to_owned()),
        );
    }

    fn post(&self, app: &Arc<AppQueue>, id: u64, report: Report) {
        if !self.0.lock().unwrap().push(report) {
            return;
        }
        let queue = self.0.clone();
        if !app.post(move |g| {
            let batch = std::mem::take(&mut *queue.lock().unwrap());
            for report in batch.into_reports() {
                network_event(g, id, report);
            }
        }) {
            *self.0.lock().unwrap() = ReportBatch::default();
        }
    }
}

fn network_event(g: G, id: u64, report: Report) {
    let Some(e) = endpoint(id) else { return };
    if e.context != g as usize || e.backend.revoked() {
        return;
    }
    let target = match &*e.local.borrow() {
        Local::App(a) => a.object.v,
        _ => return,
    };
    unsafe {
        let event = events::new_trusted_event(g, "network");
        match report {
            Report::Address(name, address) => {
                define(g, event, "kind", js_string(g, "address-refused"), 1 | 4);
                define(g, event, "host", js_string(g, &name), 1 | 4);
                define(
                    g,
                    event,
                    "address",
                    js_string(g, &address.ip().to_string()),
                    1 | 4,
                );
                define(g, event, "port", enc_f64(address.port() as f64), 1 | 4);
            }
            Report::Certificate(origin, fingerprint) => {
                define(g, event, "kind", js_string(g, "certificate-refused"), 1 | 4);
                define(g, event, "origin", js_string(g, &origin), 1 | 4);
                define(g, event, "fingerprint", js_string(g, &fingerprint), 1 | 4);
            }
            Report::Dropped(dropped) => {
                define(g, event, "kind", js_string(g, "reports-dropped"), 1 | 4);
                define(g, event, "count", enc_f64(dropped as f64), 1 | 4);
            }
        }
        events::dispatch(g, target, event);
    }
}

#[test]
fn refusal_burst_schedules_one_delivery_and_one_overflow_report() {
    let mut batch = ReportBatch::default();
    let address = "127.0.0.1:443".parse().unwrap();
    let mut posts = 0;
    for n in 0..10_000 {
        let report = if n % 2 == 0 {
            Report::Address(format!("{n}.test"), address)
        } else {
            Report::Certificate(format!("https://{n}.test"), "ab".repeat(32))
        };
        posts += usize::from(batch.push(report));
        assert!(!batch.push(Report::Address("0.test".into(), address)));
        if n > 0 {
            assert!(!batch.push(Report::Certificate(
                "https://1.test".into(),
                "ab".repeat(32)
            )));
        }
    }
    assert_eq!(posts, 1);
    let mut drained = std::mem::take(&mut batch)
        .into_reports()
        .collect::<Vec<_>>();
    let Some(Report::Dropped(count)) = drained.pop() else {
        panic!("missing drop count")
    };
    assert!(count > 0);
    assert_eq!(drained.len() + count, 10_000);
    assert!(drained.iter().all(|r| !matches!(r, Report::Dropped(_))));
    assert!(drained.iter().any(|r| matches!(r, Report::Certificate(..))));
    assert!(drained.iter().any(|r| matches!(r, Report::Address(..))));
    assert!(batch.push(Report::Address("0.test".into(), address)));
    assert_eq!(batch.dropped, 0);
}

pub(super) unsafe fn event(g: G, e: &Endpoint, ty: &str, v: u64) {
    unsafe {
        let target = match &*e.local.borrow() {
            Local::App(a) => a.object.v,
            _ => glue::rjs_global(g),
        };
        let event = if ty == "error" {
            let message = read_string(g, get(g, v, "message")).unwrap_or_default();
            let Some(event) = redjs::webapi::report_error::error_event(g, &message, "", 0, 0, v)
            else {
                return;
            };
            event
        } else {
            redjs::webapi::websocket::new_message_event_of(g, ty, v, "")
        };
        events::dispatch(g, target, event);
    }
}

fn live(g: G, h: (u64, String, Option<String>)) -> Result<Rc<Endpoint>, u64> {
    endpoint(h.0)
        .filter(|e| e.backend.exit().is_none())
        .ok_or_else(|| unsafe { error(g, h.0, &h.1, "terminated", "The isolate has terminated") })
}

std_fn!(fn state_get(g, args) {
    let (id, _, _) = handle(g, &args, false)?;
    Ok(js_string(
        g,
        match endpoint(id) {
            Some(e) if e.backend.lingering() => "lingering",
            Some(e) if e.backend.exit().is_none() => "running",
            _ => "closed",
        },
    ))
});

std_fn!(fn define_module(g, args) {
    let e = match live(g, handle(g, &args, false)?) {
        Ok(e) => e,
        Err(err) => {
            glue::rjs_throw(g, err);
            return Ok(UNDEF);
        }
    };
    let key = string(g, args.arg(0).0, "Module specifier")?;
    if reserved(&key) {
        glue::rjs_throw(
            g,
            error(
                g,
                e.id,
                &e.name,
                "denied",
                &format!("Cannot define reserved specifier {key}"),
            ),
        );
        return Ok(UNDEF);
    }
    let src = match source(g, args.arg(1).0, &key) {
        Ok(s) => s,
        Err(err) => {
            glue::rjs_throw(g, err);
            return Ok(UNDEF);
        }
    };
    if !e.charge(key.len() + src.url.len() + src.text.len())
        .is_some_and(|charge| e.send(Frame::Define(key, src), charge))
    {
        throw_send_error(g, &e);
    }
    Ok(UNDEF)
});

std_fn!(fn import(g, args) {
    let e = match live(g, handle(g, &args, false)?) {
        Ok(e) => e,
        Err(err) => return Ok(host::rejected_with(g, err)),
    };
    let key = string(g, args.arg(0).0, "Module specifier")?;
    if key.starts_with(RELATIVE_PREFIX) {
        return Ok(host::rejected_with(g, error(g, e.id, &e.name, "module", "Cannot import an internal module key")));
    }
    let Some(charge) = e.charge(key.len()) else {
        return Ok(host::rejected_with(
            g,
            error(
                g,
                e.id,
                &e.name,
                "memory",
                "The isolate's byte budget was exceeded",
            ),
        ));
    };
    Ok(e.request(g, |id| Frame::Import(id, key), charge))
});

std_fn!(fn evaluate(g, args) {
    let e = match live(g, handle(g, &args, false)?) {
        Ok(e) => e,
        Err(err) => return Ok(host::rejected_with(g, err)),
    };
    let text = string(g, args.arg(0).0, "Script source")?;
    let url = match try_option(g, args.arg(1).0, "url")? {
        UNDEF => "isolate:eval".into(),
        v => string(g, v, "Script URL")?,
    };
    let Some(charge) = e.charge(text.len() + url.len()) else {
        return Ok(host::rejected_with(
            g,
            error(
                g,
                e.id,
                &e.name,
                "memory",
                "The isolate's byte budget was exceeded",
            ),
        ));
    };
    Ok(e.request(g, |id| Frame::Evaluate(id, Source { text, url }), charge))
});

unsafe fn throw_send_error(g: G, e: &Endpoint) {
    let code = e.backend.exit().unwrap_or(Exit::Terminated).code();
    unsafe {
        glue::rjs_throw(
            g,
            error(
                g,
                e.id,
                &e.name,
                code,
                &format!("The isolate ended with reason {code}"),
            ),
        );
    }
}

unsafe fn post(g: G, e: &Endpoint, args: &HostArgs) -> u64 {
    unsafe {
        let result = sequence(g, args.arg(1).0, "transfer").and_then(|roots| {
            let transfer = roots.iter().map(|r| r.v).collect::<Vec<_>>();
            protocol::pack(g, e, &[args.arg(0).0], false, Some(&transfer))
        });
        match result {
            Ok((p, c)) => {
                if !e.send(Frame::Message(p), c) {
                    throw_send_error(g, e);
                }
            }
            Err(exc) => {
                glue::rjs_throw(g, exc);
            }
        }
        UNDEF
    }
}

std_fn!(fn post_message(g, args) {
    let e = match live(g, handle(g, &args, false)?) {
        Ok(e) => e,
        Err(err) => {
            glue::rjs_throw(g, err);
            return Ok(UNDEF);
        }
    };
    Ok(post(g, &e, &args))
});
std_fn!(pub(super) fn plugin_post(g, args) {
    Ok(current(g).map_or(UNDEF, |e| post(g, &e, &args)))
});
std_fn!(pub(super) fn plugin_close(g, _args) {
    if let Some(e) = current(g) {
        e.backend.terminate(Exit::Closed);
    }
    Ok(UNDEF)
});

std_fn!(fn memory(g, args) {
    let e = match live(g, handle(g, &args, false)?) {
        Ok(e) => e,
        Err(err) => return Ok(host::rejected_with(g, err)),
    };
    Ok(e.request(g, Frame::Memory, Charge::new(&e.budget)))
});

std_fn!(fn terminate(g, args) {
    let (id, _, _) = handle(g, &args, false)?;
    if let Some(e) = endpoint(id) {
        e.backend.terminate(Exit::Terminated);
        if let Some(reason) = e.backend.finished() { finish(g, &e, reason, None); }
    }
    Ok(get(g, args.this().0, "exited"))
});

std_fn!(fn ignore(_g, _args) {
    Ok(UNDEF)
});
std_fn!(fn dispose(g, args) {
    let (id, _, _) = handle(g, &args, false)?;
    if let Some(e) = endpoint(id) {
        e.backend.terminate(Exit::Terminated);
        if let Some(reason) = e.backend.finished() { finish(g, &e, reason, None); }
    }
    Ok(glue::rjs_promise_chain(
        g,
        get(g, args.this().0, "exited"),
        make_fn(g, "disposed", 0, ignore),
        UNDEF,
    ))
});

std_fn!(fn module_call(g, args) {
    let h = handle(g, &args, true)?;
    let key = h.2.clone().unwrap();
    let e = match live(g, h) {
        Ok(e) => e,
        Err(err) => return Ok(host::rejected_with(g, err)),
    };
    let name = string(g, args.arg(0).0, "Export name")?;
    let a = (1..args.argc()).map(|i| args.arg(i).0).collect::<Vec<_>>();
    Ok(protocol::request_call(g, &e, &a, |id, p| {
        Frame::Call(id, key, name, p)
    }))
});

std_fn!(fn module_get(g, args) {
    let h = handle(g, &args, true)?;
    let key = h.2.clone().unwrap();
    let e = match live(g, h) {
        Ok(e) => e,
        Err(err) => return Ok(host::rejected_with(g, err)),
    };
    let name = string(g, args.arg(0).0, "Export name")?;
    let Some(charge) = e.charge(key.len() + name.len()) else {
        return Ok(host::rejected_with(
            g,
            error(
                g,
                e.id,
                &e.name,
                "memory",
                "The isolate's byte budget was exceeded",
            ),
        ));
    };
    Ok(e.request(g, |id| Frame::Get(id, key, name), charge))
});

std_fn!(fn construct_error(g, args) {
    let msg = host::string_arg(g, args.arg(0).0).unwrap_or_default();
    Ok(error(g, 0, "", "module", &msg))
});

thread_local! {
    static RELOADING: Cell<bool> = const { Cell::new(false) };
    static DEADLINE: Cell<Option<std::time::Instant>>=const{Cell::new(None)};
}

fn reload_deadline() -> std::time::Instant {
    DEADLINE.get().unwrap_or_else(|| {
        let at = std::time::Instant::now() + std::time::Duration::from_secs(2);
        DEADLINE.set(Some(at));
        at
    })
}

pub(crate) fn terminate_all(cx: &Context) {
    let until = reload_deadline();
    let done = terminate_for_reload(cx);
    #[cfg(feature = "storages")]
    if let Err(e) = sk_storage::partition::flush_until(until) {
        eprintln!("[storage] {e}");
    }
    if !done {
        let entries = LIVE.with(|live| live.borrow().values().cloned().collect::<Vec<_>>());
        for e in entries {
            e.backend.wait_for_storage(until);
        }
        terminate_for_reload(cx);
    }
    DEADLINE.set(None);
    RELOADING.set(false);
}

/// Ends every isolate for a reload. Until it returns true, `create` rejects, so the old app graph
/// cannot keep a deferred reload waiting by starting helpers.
pub(crate) fn terminate_for_reload(cx: &Context) -> bool {
    RELOADING.set(true);
    let entries = LIVE.with(|live| live.borrow().values().cloned().collect::<Vec<_>>());
    let mut done = true;
    for e in entries {
        e.backend.terminate(Exit::Terminated);
        if let Some(reason) = e.backend.finished() {
            unsafe {
                finish(cx.raw(), &e, reason, None);
            }
        } else {
            if std::time::Instant::now() >= reload_deadline() {
                e.backend.wait_for_storage(reload_deadline());
            }
            done = false;
        }
    }
    let expired = !done && std::time::Instant::now() >= reload_deadline();
    if done {
        DEADLINE.set(None);
    }
    RELOADING.set(!done && !expired);
    done || expired
}

pub(in crate::stdlib) unsafe fn install(g: G, std: u64) {
    unsafe {
        let global = glue::rjs_global(g);
        let event_target = get(g, get(g, global, "EventTarget"), "prototype");
        let error_proto = get(g, get(g, global, "Error"), "prototype");
        let iso = class(
            g,
            &ClassSpec {
                name: "Isolate",
                arity: 0,
                construct: None,
                parent_proto: event_target,
                methods: &[
                    ("define", 2, define_module),
                    ("import", 1, import),
                    ("evaluate", 1, evaluate),
                    ("postMessage", 1, post_message),
                    ("memory", 0, memory),
                    ("terminate", 0, terminate),
                ],
                getters: &[("state", state_get)],
                accessors: &[],
            },
        );
        symbol_method(
            g,
            iso.proto,
            "asyncDispose",
            "[Symbol.asyncDispose]",
            dispose,
        );
        let module = class(
            g,
            &ClassSpec {
                name: "IsolateModule",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("call", 1, module_call), ("get", 1, module_get)],
                getters: &[],
                accessors: &[],
            },
        );
        let err = class(
            g,
            &ClassSpec {
                name: "IsolateError",
                arity: 1,
                construct: Some(construct_error),
                parent_proto: error_proto,
                methods: &[],
                getters: &[],
                accessors: &[],
            },
        );
        let levels = new_object(g, NULL);
        for (k, v) in [("Low", "realm"), ("Moderate", "vm"), ("Max", "process")] {
            define(g, levels, k, js_string(g, v), 1 | 4);
        }
        let api = namespace(
            g,
            "isolator",
            &[
                ("create", 1, create),
                ("partition", 1, partition::open),
                ("partitions", 0, partition::list),
                ("supports", 1, supports),
                ("list", 0, list),
            ],
        );
        let (pool, slot) = shared::install(g);
        let ns = new_object(g, NULL);
        for (k, v) in [
            ("SharedPool", pool),
            ("Slot", slot),
            ("isolator", api),
            ("IsolateLevel", levels),
            ("Isolate", iso.ctor),
            ("IsolateCookies", cookies::install(g)),
            ("IsolateLocal", partition::install_local(g)),
            ("IsolatePartition", partition::install(g)),
            ("IsolateModule", module.ctor),
            ("IsolateError", err.ctor),
        ] {
            define(g, ns, k, v, 1 | 4);
        }
        define(g, std, "isolator", ns, 0);
        crate::js::on_reload(terminate_all);
        crate::js::on_shutdown(terminate_all);
    }
}
