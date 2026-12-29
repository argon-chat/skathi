use super::*;
#[cfg(not(feature = "mini"))]
use crate::stdlib::isolator::NetworkReporter;
use crate::{
    devtools::{native::Scope, sources},
    js::{Context, Error, Result as JsResult, Value},
};
use serde_json::{json, Value as Data};
use sk_runtime::redjs::{
    context::{self, ContextId},
    web,
    webapi::http::{cache::Outcome, HttpError},
};
use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

const SMALL_BLOB: usize = 65536;
/// How long an isolate gathers the news of an arriving body before it reports them.
const REPORT_EVERY_MS: f64 = 50.0;
type Headers = Vec<(String, String)>;

#[cfg(feature = "mini")]
enum NetworkReporter {}

#[cfg(feature = "mini")]
impl NetworkReporter {
    fn of(_: *mut c_void) -> Option<Self> {
        None
    }
    fn send(&self, _: String) {
        match *self {}
    }
}

#[derive(Clone, Copy)]
struct Capture {
    id: u64,
    isolated: bool,
    start: f64,
}

impl Capture {
    fn begin(js: &Scope, isolated: bool, mut data: Data) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let start = now_ms();
        data["at"] = json!(start);
        let raw = data.to_string();
        let mut cap = Self {
            id: 0,
            isolated,
            start,
        };
        if isolated {
            cap.id = NEXT.fetch_add(1, Ordering::Relaxed);
            cap.post(js.c.raw(), "begin", raw, None);
        } else if let Some(mut meta) = json::parse(&raw) {
            let jar = take_flag(&mut meta, "jar")
                .then(|| {
                    meta.get("url")?
                        .as_str()
                        .map(|u| (u.to_owned(), jar_snapshot(u)))
                })
                .flatten();
            cap.id = with_ring(|ring| ring.begin(meta, raw.len(), jar));
        }
        cap
    }
    fn post(self, g: *mut c_void, op: &str, raw: String, body: Option<Body>) {
        if let Some(reporter) = NetworkReporter::of(g) {
            self.report(&reporter, op, raw, body)
        }
    }
    fn report(self, reporter: &NetworkReporter, op: &str, raw: String, body: Option<Body>) {
        if raw.len() > META_CAP {
            return;
        }
        let msg = Packet {
            op: op.into(),
            local: self.id,
            raw,
            text: body.as_ref().is_some_and(|b| b.text),
            cut: body.as_ref().is_some_and(|b| b.cut),
            body: body.map(|b| redjs::webapi::fsutil::b64_encode(&b.bytes)),
        };
        if let Ok(line) = serde_json::to_string(&msg) {
            reporter.send(line)
        }
    }
    fn elapsed(self) -> f64 {
        now_ms() - self.start
    }
    fn row(self, js: &Scope, mut data: Data) {
        data["rid"] = json!(self.id);
        if let Some(obj) = data.as_object_mut() {
            obj.retain(|_, v| !v.is_null())
        }
        let raw = data.to_string();
        if self.isolated {
            self.post(js.c.raw(), "row", raw, None)
        } else {
            record_source(&sources::name(js.c.raw()), &raw);
        }
    }
    fn meta(self, js: &Scope, data: Data) {
        let raw = data.to_string();
        if self.isolated {
            return self.post(js.c.raw(), "meta", raw, None);
        }
        let Some(mut meta) = json::parse(&raw) else {
            return;
        };
        let after = take_flag(&mut meta, "jarAfter");
        let snapshot = if after {
            with_ring(|ring| ring.jar_url(self.id)).map(|u| jar_snapshot(&u))
        } else {
            None
        };
        with_ring(|ring| {
            ring.merge_meta(self.id, meta, raw.len());
            if let Some(s) = snapshot {
                ring.jar_after(self.id, s)
            }
        })
    }
    fn body(self, js: &Scope, side: Which, bytes: Vec<u8>, text: bool, cut: bool, mut data: Data) {
        if let Some(obj) = data.as_object_mut() {
            obj.retain(|_, v| !v.is_null())
        }
        let raw = data.to_string();
        let Some(Json::Obj(meta)) = json::parse(&raw) else {
            return;
        };
        let body = Body {
            bytes,
            text,
            cut,
            meta,
            evicted: false,
        };
        if self.isolated {
            self.post(
                js.c.raw(),
                if side == Which::Req { "req" } else { "res" },
                raw,
                Some(body),
            )
        } else {
            with_ring(|ring| ring.attach_body(self.id, side, body))
        }
    }
    fn note(self, js: &Scope, side: Which, data: Data) {
        self.body(js, side, vec![], false, false, data)
    }
    fn text(self, js: &Scope, side: Which, s: String, mut data: Data) {
        let n = s.encode_utf16().count();
        let (bytes, cut) = cap_string(s);
        data["total"] = json!(n);
        data["unit"] = json!("chars");
        data["complete"] = json!(n <= BODY_CAP);
        self.body(js, side, bytes, true, cut, data)
    }
    fn bytes(self, js: &Scope, side: Which, v: Value, mut data: Data) -> bool {
        // SAFETY: copy the view before any operation can reenter JSC.
        let Some((bytes, n)) = unsafe { redjs::webapi::util::bufferish(js.c.raw(), v.0) }
            .map(|view| (view[..view.len().min(BODY_CAP)].to_vec(), view.len()))
        else {
            return false;
        };
        data["total"] = json!(n);
        data["complete"] = json!(n <= BODY_CAP);
        if side == Which::Res {
            data["seen"] = json!(n)
        }
        self.body(js, side, bytes, false, n > BODY_CAP, data);
        true
    }
    fn read_blob(self, js: &Scope, side: Which, blob: Value, mut data: Data) {
        let size = js.get(blob, "size").as_number().unwrap_or_default() as usize;
        data["total"] = json!(size);
        let Ok(p) = (if size <= SMALL_BLOB {
            js.call(blob, "arrayBuffer", &[])
        } else {
            Err(Error::BadArg)
        }) else {
            data["note"] = json!("Blob preview unavailable. Only Blobs up to 64 KB are read.");
            return self.note(js, side, data);
        };
        let success = data.clone();
        let done = js.callback("blob", 1, move |js, args| {
            self.bytes(js, side, args.arg(0), success.clone());
            Ok(Value::undefined())
        });
        let fail = js.callback("blobError", 1, move |js, args| {
            let mut data = data.clone();
            data["note"] = json!(format!("reading the Blob failed: {}", js.text(args.arg(0))));
            self.note(js, side, data);
            Ok(Value::undefined())
        });
        let _ = js.call(p, "then", &[done, fail]);
    }
    fn request(self, js: &Scope, b: Value, ct: &str) {
        if b.is_null() || b.is_undefined() {
            return;
        }
        let params = js.instance(b, "URLSearchParams");
        let mut info = json!({});
        let mut implied = String::new();
        let kind =
            if js.c.kind(b) == 5 || params {
                let (kind, mime) = if params {
                    (
                        "urlencoded",
                        "application/x-www-form-urlencoded;charset=UTF-8",
                    )
                } else {
                    ("text", "text/plain;charset=UTF-8")
                };
                implied = mime.into();
                self.text(
                    js,
                    Which::Req,
                    js.text(b),
                    json!({"kind":kind,"mime":if ct.is_empty(){mime}else{ct}}),
                );
                kind
            } else if js.instance(b, "FormData") {
                let mut fields = vec![];
                entries(js, b, 64, |key, value| {
                    let field = if js.c.kind(value) == 5 {
                        json!({"name":key,"value":clip(js.text(value),512)})
                    } else {
                        json!({"name":key,"file":{
                            "name":js.field(value,"name"),"size":js.get(value,"size").as_number(),
                            "type":js.field(value,"type")
                        }})
                    };
                    fields.push(field);
                });
                info["fields"] = json!(fields);
                implied = "multipart/form-data".into();
                self.note(js,Which::Req,json!({
                "kind":"formdata","note":"multipart/form-data: showing fields before encoding"
            }));
                "formdata"
            } else if js.instance(b, "Blob") {
                implied = js.field(b, "type");
                self.read_blob(
                    js,
                    Which::Req,
                    b,
                    json!({"kind":"blob","mime":if ct.is_empty(){&implied}else{ct}}),
                );
                "blob"
            } else if self.bytes(
                js,
                Which::Req,
                b,
                json!({"kind":"binary","mime":(!ct.is_empty()).then_some(ct)}),
            ) {
                "binary"
            } else if js.c.kind(js.get(b, "getReader")) == 9 {
                self.note(
                    js,
                    Which::Req,
                    json!({"kind":"stream","note":"ReadableStream request bodies are unsupported"}),
                );
                "stream"
            } else {
                implied = "text/plain;charset=UTF-8".into();
                self.text(
                    js,
                    Which::Req,
                    js.text(b),
                    json!({"kind":"text","mime":if ct.is_empty(){&implied}else{ct}}),
                );
                "text"
            };
        info["kind"] = json!(kind);
        if ct.is_empty() && !implied.is_empty() {
            info["implied"] = json!(implied)
        }
        self.meta(js, json!({"request":{"bodyInfo":info}}))
    }
}

fn clip(s: String, n: usize) -> String {
    if s.len() <= n || s.chars().count() <= n {
        s
    } else {
        s.chars().take(n).chain(['…']).collect()
    }
}
fn entries(js: &Scope, obj: Value, limit: u32, mut f: impl FnMut(String, Value)) {
    let Ok(iter) = js.call(obj, "entries", &[]) else {
        return;
    };
    for _ in 0..limit {
        let Ok(step) = js.call(iter, "next", &[]) else {
            break;
        };
        if js.get(step, "done").as_bool() == Some(true) {
            break;
        }
        let pair = js.get(step, "value");
        f(js.text(js.index(pair, 0)), js.index(pair, 1))
    }
}
fn headers(js: &Scope, h: Value) -> Headers {
    let mut out = vec![];
    if js.c.kind(h) < 8 {
        return out;
    }
    if js.c.kind(js.get(h, "get")) == 9 {
        entries(js, h, 100, |k, v| out.push((k, clip(js.text(v), 4096))));
    } else {
        let list = if js.c.kind(h) == 10 {
            h
        } else if let Ok(list) = js.builtin("Object", "entries", &[h]) {
            list
        } else {
            return out;
        };
        for i in 0..js.c.array_length(list).unwrap_or_default().min(100) {
            let pair = js.index(list, i);
            out.push((
                js.text(js.index(pair, 0)),
                clip(js.text(js.index(pair, 1)), 4096),
            ))
        }
    }
    out
}
fn header<'a>(pairs: &'a Headers, name: &str) -> &'a str {
    pairs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map_or("", |(_, v)| v)
}

fn empty(method: &str, status: u16) -> Option<String> {
    if method == "HEAD" {
        Some("a HEAD response has no body".into())
    } else if matches!(status, 204 | 205 | 304) {
        Some(format!("a {status} response has no body"))
    } else {
        None
    }
}

fn media(ct: &str) -> bool {
    let mime = ct.trim_start().to_ascii_lowercase();
    ["image/", "audio/", "video/"]
        .iter()
        .any(|s| mime.starts_with(s))
}

/// Shows the panel a response body as it arrives, from the network's threads.
struct Watcher {
    cap: Capture,
    /// How an isolate reports, and the context that waits for more to report.
    report: Option<(Arc<NetworkReporter>, usize, ContextId)>,
    state: Arc<Mutex<Watched>>,
}

#[derive(Default)]
struct Watched {
    news: Arrival,
    /// How much more of the body is wanted.
    room: usize,
    /// Not reported yet.
    bytes: Vec<u8>,
    fresh: bool,
    waiting: bool,
}

impl Watched {
    /// Under the lock, so that reports of several threads leave in order.
    fn report(&mut self, cap: Capture, reporter: &NetworkReporter) {
        if !std::mem::take(&mut self.fresh) {
            return;
        }
        let body = Body {
            bytes: std::mem::take(&mut self.bytes),
            text: false,
            cut: false,
            meta: vec![],
            evicted: false,
        };
        cap.report(
            reporter,
            "arrived",
            json!(self.news).to_string(),
            Some(body),
        );
    }
}

impl Watcher {
    fn new(js: &Scope, cap: Capture, preview: bool) -> Self {
        let g = js.c.raw();
        let reporter = cap.isolated.then(|| NetworkReporter::of(g)).flatten();
        Self {
            cap,
            report: reporter.and_then(|r| Some((Arc::new(r), g as usize, context::id_of(g)?))),
            state: Arc::new(Mutex::new(Watched {
                room: if preview { BODY_CAP } else { 0 },
                ..Default::default()
            })),
        }
    }

    fn tell(&self, bytes: &[u8], over: Option<Option<String>>) {
        let mut s = self.state.lock().unwrap();
        let n = bytes.len().min(s.room);
        s.room -= n;
        s.news.seen += bytes.len();
        s.news.ms = self.cap.elapsed();
        if let Some(error) = over {
            s.news.over = true;
            s.news.error = error;
        }
        if !self.cap.isolated {
            let news = s.news.clone();
            return with_ring(|ring| ring.arrived(self.cap.id, &bytes[..n], news));
        }
        let Some((reporter, g, id)) = &self.report else {
            return;
        };
        s.bytes.extend_from_slice(&bytes[..n]);
        s.fresh = true;
        // Script hears of the end after this call and may end the isolate at once, with every task of it.
        if s.news.over {
            return s.report(self.cap, reporter);
        }
        if std::mem::replace(&mut s.waiting, true) {
            return;
        }
        drop(s);
        let (cap, state, reporter) = (self.cap, self.state.clone(), reporter.clone());
        let report = move |_| {
            let mut s = state.lock().unwrap();
            s.waiting = false;
            s.report(cap, &reporter);
        };
        web::schedule_for(*g as *mut c_void, *id, REPORT_EVERY_MS, Box::new(report));
    }
}

impl fetch::Watch for Watcher {
    fn chunk(&self, bytes: &[u8]) {
        self.tell(bytes, None);
    }
    fn end(&self, result: Result<Option<Outcome>, &HttpError>) {
        if let (false, Ok(Some(outcome))) = (self.cap.isolated, &result) {
            with_ring(|ring| ring.cached(self.cap.id, outcome.as_str()));
        }
        self.tell(&[], Some(result.err().map(|e| e.message.clone())));
    }
}

fn response(js: &Scope, cap: Capture, res: Value, url: &str, method: &str) {
    if !cap.isolated {
        // SAFETY: res is rooted in this callback's owning context.
        if let Some(info) = unsafe { fetch::net_info(js.c.raw(), res.0) } {
            let conn = Conn {
                protocol: info.protocol,
                reused: info.reused,
                id: info.connection_id,
                remote: info.remote_addr.map(|a| a.to_string()),
                cache: info.cache.as_str(),
            };
            with_ring(|r| r.conn(cap.id, conn, info.set_cookies))
        }
    }
    let hs = headers(js, js.get(res, "headers"));
    let status = js.get(res, "status").as_number().unwrap_or_default() as u16;
    let ct = header(&hs, "content-type");
    let size = header(&hs, "content-length").parse::<usize>().ok();
    let empty = empty(method, status);
    cap.row(
        js,
        json!({
            "kind":"fetch", "method":method, "url":url, "at":cap.start, "ms":cap.elapsed(),
            "status":status, "ok":js.get(res,"ok").as_bool(),
            "received":size.filter(|n| empty.is_some() && *n > 0),
            "type":(!ct.is_empty()).then_some(ct)
        }),
    );
    cap.meta(js,json!({
        "response":{
            "status":status, "statusText":js.field(res,"statusText"), "type":js.field(res,"type"),
            "redirected":js.get(res,"redirected").as_bool(), "url":js.field(res,"url"), "headers":hs
        },
        "timing":{"headersMs":cap.elapsed()}, "jarAfter":true
    }));
    if let Some(note) = empty {
        return cap.note(js, Which::Res, json!({"note":note,"total":size,"mime":ct}));
    }
    let preview = !media(ct);
    let coded = !header(&hs, "content-encoding").is_empty();
    cap.note(
        js,
        Which::Res,
        json!({
            "mime":ct, "seen":0, "complete":false, "total":size.filter(|_| !coded),
            "note":(!preview).then_some("media bodies are not captured")
        }),
    );
    let watch = Arc::new(Watcher::new(js, cap, preview));
    // SAFETY: res is rooted in this callback's owning context.
    if unsafe { fetch::watch_body(js.c.raw(), res.0, watch) } {
        return;
    }
    // The body is a stream of the app's own.
    match js
        .call(res, "clone", &[])
        .and_then(|clone| js.call(js.get(clone, "body"), "getReader", &[]))
    {
        Ok(reader) => stream(js, cap, reader, ct, size),
        Err(e) => cap.note(js, Which::Res, json!({"note":js.error(e),"mime":ct})),
    }
}

fn stream(js: &Scope, cap: Capture, reader: Value, ct: &str, size: Option<usize>) {
    let mime = ct.to_string();
    let fail = js.callback("bodyError", 1, move |js, args| {
        let note = format!("reading the clone failed: {}", js.text(args.arg(0)));
        cap.note(js, Which::Res, json!({"mime":mime,"note":note}));
        Ok(Value::undefined())
    });
    let mime = ct.to_string();
    let bytes = Mutex::new(Vec::new());
    let step = js.callback("read", 1, move |js, args| {
        let reader = js.slot(args.callee(), "reader");
        let result = args.arg(0);
        let done = js.get(result, "done").as_bool() == Some(true);
        let chunk = js.get(result, "value");
        let (seen, full) = {
            let mut out = bytes.lock().unwrap();
            let mut seen = out.len();
            // SAFETY: the view is copied before reentering the VM.
            if let Some(view) = unsafe { redjs::webapi::util::bufferish(js.c.raw(), chunk.0) } {
                seen += view.len();
                let n = view.len().min(BODY_CAP - out.len());
                out.extend_from_slice(&view[..n]);
            }
            (seen, out.len() >= BODY_CAP)
        };
        if done || full {
            if full && let Ok(cancelled) = js.call(reader, "cancel", &[]) {
                let noop = js.callback("cancel", 0, |_, _| Ok(Value::undefined()));
                let _ = js.call(cancelled, "then", &[noop, noop]);
            }
            let bytes = std::mem::take(&mut *bytes.lock().unwrap());
            let total = if done { Some(seen) } else { size };
            let meta = json!({"mime":mime,"seen":seen,"complete":done,"total":total});
            cap.body(js, Which::Res, bytes, false, full, meta);
            cap.meta(js, json!({"timing":{"bodyMs":cap.elapsed()}}));
        } else {
            read_next(js, reader, args.callee(), js.slot(args.callee(), "fail"));
        }
        Ok(Value::undefined())
    });
    js.attach(step, "reader", reader);
    js.attach(step, "fail", fail);
    read_next(js, reader, step, fail);
}

fn read_next(js: &Scope, reader: Value, step: Value, fail: Value) {
    if let Err(e) = js
        .call(reader, "read", &[])
        .and_then(|p| js.call(p, "then", &[step, fail]))
    {
        let _ = js.c.call(fail, Value::undefined(), &[js.str(&js.error(e))]);
    }
}

fn install_fetch(js: &Scope, isolated: bool) {
    let _ = js.wrap(js.c.global(), "fetch", 1, move |js, args| {
        if !isolated && !super::super::enabled() {
            return js.forward(args);
        }
        let input = args.arg(0);
        let init = args.arg(1);
        let result = js.forward(args);
        if let Err(Error::Exception(v)) = &result {
            js.keep(*v);
        }
        let url = match js.field(input, "url") {
            s if s.is_empty() => js.text(input),
            s => s,
        };
        let pick = |key: &str| {
            let v = js.get(init, key);
            if v.is_undefined() || v.is_null() {
                js.get(input, key)
            } else {
                v
            }
        };
        let option = |key: &str, default: &str| {
            let v = pick(key);
            if v.is_undefined() || v.is_null() {
                default.to_owned()
            } else {
                js.text(v)
            }
        };
        let method = option("method", "GET").to_uppercase();
        let credentials = option("credentials", "same-origin");
        let hs = headers(js, pick("headers"));
        let cap = Capture::begin(
            js,
            isolated,
            json!({
                "kind":"fetch", "url":url, "method":method, "jar":credentials=="include",
                "request":{
                    "headers":hs, "credentials":credentials, "mode":option("mode","cors"),
                    "redirect":option("redirect","follow"), "cache":option("cache","default")
                }
            }),
        );
        let p = match result {
            Ok(p) => p,
            Err(e) => {
                let message = match &e {
                    Error::Exception(v) => js.text(*v),
                    _ => e.to_string(),
                };
                cap.row(js,json!({
                    "kind":"fetch","url":url,"method":method,"at":cap.start,"ms":0,"error":message
                }));
                return Err(e);
            }
        };
        let body = js.get(init, "body");
        if (body.is_null() || body.is_undefined())
            && !matches!(method.as_str(), "GET" | "HEAD")
            && js.instance(input, "Request")
        {
            cap.note(
                js,
                Which::Req,
                json!({
                    "kind":"request","note":"the body inside a Request object is not read"
                }),
            );
            cap.meta(js, json!({"request":{"bodyInfo":{"kind":"request"}}}));
        } else {
            cap.request(js, body, header(&hs, "content-type"))
        }
        let (u, m) = (url.clone(), method.clone());
        let done = js.callback("response", 1, move |js, args| {
            response(js, cap, args.arg(0), &u, &m);
            Ok(args.arg(0))
        });
        let fail = js.callback("failed", 1, move |js, args| {
            let e = args.arg(0);
            let mut message = js.field(e, "message");
            if message.is_empty() {
                message = js.text(e)
            }
            cap.row(
                js,
                json!({
                    "kind":"fetch", "url":url, "method":method, "at":cap.start,
                    "ms":cap.elapsed(), "error":message
                }),
            );
            cap.meta(
                js,
                json!({
                    "error":{"name":js.field(e,"name"),"message":message},
                    "timing":{"failedMs":cap.elapsed()}
                }),
            );
            Err(Error::Exception(e))
        });
        Ok(js.call(p, "then", &[done, fail]).unwrap_or(p))
    });
}

fn frame(js: &Scope, rid: u64, sent: bool, data: Value) {
    let mut frame = Frame {
        sent,
        at: now_ms(),
        size: 0,
        text: js.c.kind(data) == 5,
        bytes: Vec::new(),
        read: true,
    };
    let mut blob = false;
    if frame.text {
        let text = js.text(data);
        frame.size = text.len();
        frame.bytes = cap_line(text, FRAME_CAP).into_bytes();
    // SAFETY: the view is copied before anything can reenter JSC.
    } else if let Some(view) = unsafe { redjs::webapi::util::bufferish(js.c.raw(), data.0) } {
        frame.size = view.len();
        frame.bytes = view[..view.len().min(FRAME_CAP)].to_vec();
    } else {
        blob = true;
        frame.read = false;
        frame.size = js.get(data, "size").as_number().unwrap_or_default() as usize;
    }
    let small = frame.size <= SMALL_BLOB;
    let n = with_ring(|ring| ring.frame(rid, frame));
    MESSAGES.store(true, Ordering::Relaxed);
    let (Some(n), true) = (n, blob && small) else {
        return;
    };
    if let Ok(p) = js.call(data, "arrayBuffer", &[]) {
        let done = js.callback("blob", 1, move |js, args| {
            // SAFETY: as above.
            if let Some(view) = unsafe { redjs::webapi::util::bufferish(js.c.raw(), args.arg(0).0) }
            {
                let bytes = view[..view.len().min(FRAME_CAP)].to_vec();
                with_ring(|ring| ring.fill_frame(rid, n, bytes, true));
                MESSAGES.store(true, Ordering::Relaxed);
            }
            Ok(Value::undefined())
        });
        let fail = js.callback("blobError", 1, |_, _| Ok(Value::undefined()));
        let _ = js.call(p, "then", &[done, fail]);
    }
}

fn socket(js: &Scope, ws: Value, arguments: Value, proto: Value) {
    let url = js.field(ws, "url");
    let protocols = js.index(arguments, 1);
    let asked = if js.c.kind(protocols) == 10 {
        (0..js.c.array_length(protocols).unwrap_or_default())
            .map(|i| js.text(js.index(protocols, i)))
            .collect()
    } else if protocols.is_undefined() {
        vec![]
    } else {
        vec![js.text(protocols)]
    };
    let cap = Capture::begin(
        js,
        false,
        json!({"kind":"ws","url":url,"jar":true,"ws":{"protocols":asked}}),
    );
    js.attach(ws, "socket", Value::number(cap.id as f64));
    js.attach(ws, "sent", Value::int32(0));
    cap.row(
        js,
        json!({"kind":"ws","url":url,"at":cap.start,"phase":"open-requested"}),
    );
    let received = Arc::new(AtomicU64::new(0));
    for event in ["open", "message", "error", "close"] {
        let url = url.clone();
        let received = received.clone();
        let listener = js.callback(event, 1, move |js, args| {
            let ws = args.this();
            let e = args.arg(0);
            let mut row = json!({"kind":"ws","url":url,"at":now_ms(),"phase":event});
            if event == "message" {
                received.fetch_add(1, Ordering::Relaxed);
                frame(js, cap.id, false, js.get(e, "data"));
                return Ok(Value::undefined());
            }
            if event != "open" {
                row["received"] = json!(received.load(Ordering::Relaxed));
                row["sent"] = json!(js.slot(ws, "sent").as_number());
            }
            let meta = match event {
                "open" => {
                    row["ms"] = json!(cap.elapsed());
                    json!({"ws":{
                        "protocol":js.field(ws,"protocol"), "extensions":js.field(ws,"extensions"),
                        "binaryType":js.field(ws,"binaryType"), "openMs":cap.elapsed()
                    },"jarAfter":true})
                }
                "close" => {
                    let code = js.get(e, "code").as_number();
                    row["status"] = json!(code);
                    row["ms"] = json!(cap.elapsed());
                    json!({"ws":{
                        "closeCode":code, "closeReason":js.field(e,"reason"),
                        "wasClean":js.get(e,"wasClean").as_bool(), "closeMs":cap.elapsed()
                    }})
                }
                _ => json!({"ws":{"error":true,"errorMs":cap.elapsed()}}),
            };
            cap.row(js, row);
            cap.meta(js, meta);
            Ok(Value::undefined())
        });
        let _ = js.c.call(
            js.get(proto, "addEventListener"),
            ws,
            &[js.str(event), listener],
        );
    }
}

fn install_socket(js: &Scope) -> JsResult<()> {
    let global = js.c.global();
    let ctor = js.read(global, "WebSocket")?;
    if js.c.kind(ctor) != 9 {
        return Ok(());
    }
    let proto = js.read(ctor, "prototype")?;
    js.wrap(proto, "send", 1, |js, args| {
        let result = js.forward(args)?;
        let ws = args.this();
        if let Some(id) = js.slot(ws, "socket").as_number() {
            let sent = js.slot(ws, "sent").as_number().unwrap_or_default();
            js.attach(ws, "sent", Value::number(sent + 1.));
            frame(js, id as u64, true, args.arg(0));
        }
        Ok(result)
    })?;
    let handler = js.keep(js.c.object());
    let construct = js.callback("construct", 3, |js, args| {
        let target = args.arg(0);
        let arguments = args.arg(1);
        let ws = js.builtin("Reflect", "construct", &[target, arguments, args.arg(2)])?;
        if super::super::enabled() && js.slot(ws, "socket").is_undefined() {
            socket(js, ws, arguments, js.get(target, "prototype"));
        }
        Ok(ws)
    });
    js.set(handler, "construct", construct)?;
    let proxy = js.read(global, "Proxy")?;
    let wrap = |ctor| js.c.construct(proxy, &[ctor, handler]).map(|v| js.keep(v));
    let wrapped = wrap(ctor)?;
    let sched = js.get(global, "__SK_NATIVE_SCHED__");
    if js.c.kind(sched) >= 8 {
        let native = js.get(sched, "WebSocket");
        if js.c.kind(native) == 9 {
            js.set(
                sched,
                "WebSocket",
                if native == ctor {
                    wrapped
                } else {
                    wrap(native)?
                },
            )?;
        }
    }
    if js.get(proto, "constructor") == ctor {
        let _ = js.set(proto, "constructor", wrapped);
    }
    js.set(global, "WebSocket", wrapped)
}

fn finish_xhr(js: &Scope, x: Value, cap: Capture, url: &str, method: &str) {
    let status = js.get(x, "status").as_number().unwrap_or_default() as u16;
    let rt = js.field(x, "responseType");
    let hs: Headers = js
        .call(x, "getAllResponseHeaders", &[])
        .map(|v| js.text(v))
        .unwrap_or_default()
        .lines()
        .filter_map(|s| s.split_once(':'))
        .take(100)
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), clip(v.trim().into(), 4096)))
        .collect();
    let ct = header(&hs, "content-type");
    let mut why = js.text(js.slot(x, "failure"));
    if why.is_empty() {
        why = "failed".into()
    }
    cap.row(
        js,
        json!({
            "kind":"xhr", "method":method, "url":url, "at":cap.start, "ms":cap.elapsed(),
            "status":(status!=0).then_some(status), "ok":(200..300).contains(&status),
            "type":(!ct.is_empty()).then_some(ct), "error":(status==0).then_some(&why)
        }),
    );
    let mut meta = json!({
        "response":{
            "status":status, "url":js.field(x,"responseURL"),
            "statusText":js.field(x,"statusText"), "headers":hs, "responseType":rt
        },
        "timing":{"headersMs":cap.elapsed()},"jarAfter":true
    });
    if status == 0 {
        meta["error"] = json!({"message":why})
    }
    cap.meta(js, meta);
    if status == 0 {
        return;
    }
    let data = json!({"mime":ct});
    match rt.as_str() {
        "" | "text" => cap.text(js, Which::Res, js.field(x, "responseText"), data),
        "json" => {
            let value = js
                .builtin("JSON", "stringify", &[js.get(x, "response")])
                .map(|v| js.text(v))
                .unwrap_or_default();
            cap.text(
                js,
                Which::Res,
                value,
                json!({
                    "mime":if ct.is_empty(){"application/json"}else{ct},
                    "note":"re-serialized from the parsed value"
                }),
            )
        }
        "arraybuffer" => {
            cap.bytes(js, Which::Res, js.get(x, "response"), data);
        }
        "blob" => cap.read_blob(js, Which::Res, js.get(x, "response"), data),
        _ => cap.note(
            js,
            Which::Res,
            json!({"mime":ct,"note":format!("responseType {rt:?} is not captured")}),
        ),
    }
}

fn install_xhr(js: &Scope, isolated: bool) -> JsResult<()> {
    let ctor = js.read(js.c.global(), "XMLHttpRequest")?;
    if js.c.kind(ctor) != 9 {
        return Ok(());
    }
    let proto = js.read(ctor, "prototype")?;
    js.wrap(proto, "open", 2, |js, args| {
        let result = js.forward(args)?;
        let x = args.this();
        js.attach(x, "url", js.str(&js.text(args.arg(1))));
        js.attach(x, "method", js.str(&js.text(args.arg(0)).to_uppercase()));
        js.attach(x, "headers", js.keep(js.c.array(0)?));
        js.attach(x, "failure", Value::undefined());
        js.attach(x, "rid", Value::undefined());
        Ok(result)
    })?;
    js.wrap(proto, "setRequestHeader", 2, |js, args| {
        let result = js.forward(args)?;
        let list = js.slot(args.this(), "headers");
        if let Ok(n) = js.c.array_length(list)
            && n < 100
        {
            let pair = js.keep(js.c.array(2)?);
            js.c.set_index(pair, 0, js.str(&js.text(args.arg(0))))?;
            js.c.set_index(pair, 1, js.str(&clip(js.text(args.arg(1)), 4096)))?;
            js.c.set_index(list, n, pair)?;
        }
        Ok(result)
    })?;
    js.wrap(proto, "send", 0, move |js, args| {
        let x = args.this();
        if (isolated || super::super::enabled())
            && js.c.kind(x) >= 8
            && !js.slot(x, "url").is_undefined()
            && js.slot(x, "rid").is_undefined()
        {
            if js.slot(x, "listeners").is_undefined() {
                for (event, reason) in [
                    ("error", "network error"),
                    ("abort", "aborted"),
                    ("timeout", "timed out"),
                    ("loadend", ""),
                ] {
                    let listener = js.callback(event, 1, move |js, args| {
                        let x = args.this();
                        if event != "loadend" {
                            js.attach(x, "failure", js.str(reason))
                        } else if let Some(id) = js.slot(x, "rid").as_number() {
                            let cap = Capture {
                                id: id as u64,
                                start: js.slot(x, "start").as_number().unwrap_or_default(),
                                isolated,
                            };
                            js.attach(x, "rid", Value::undefined());
                            finish_xhr(
                                js,
                                x,
                                cap,
                                &js.text(js.slot(x, "url")),
                                &js.text(js.slot(x, "method")),
                            );
                        }
                        Ok(Value::undefined())
                    });
                    let _ = js.call(x, "addEventListener", &[js.str(event), listener]);
                }
                js.attach(x, "listeners", Value::boolean(true));
            }
            let method = js.text(js.slot(x, "method"));
            let url = js.text(js.slot(x, "url"));
            let hs = headers(js, js.slot(x, "headers"));
            let cred = js.get(x, "withCredentials").as_bool() == Some(true);
            let cap = Capture::begin(
                js,
                isolated,
                json!({"kind":"xhr","url":url,"method":method,"jar":cred,
                "request":{"headers":hs,"credentials":if cred{"include"}else{"same-origin"}}}),
            );
            js.attach(x, "rid", Value::number(cap.id as f64));
            js.attach(x, "start", Value::number(cap.start));
            if !matches!(method.as_str(), "GET" | "HEAD") {
                cap.request(js, args.arg(0), header(&hs, "content-type"))
            }
        }
        js.forward(args)
    })
}

pub(crate) fn install(c: &Context, isolated: bool) {
    let js = Scope::new(c);
    install_fetch(&js, isolated);
    let _ = install_xhr(&js, isolated);
    // The mini host cannot wrap a constructor in a callable Proxy.
    if !isolated && !cfg!(feature = "mini") {
        let _ = install_socket(&js);
    }
}
