//! The Network panel's feed: `fetch` / `WebSocket` / `XMLHttpRequest` are observed by native callbacks and
//! recorded in a bounded ring (`*_CAP`, [`BODY_BUDGET`]), with a detail record per exchange served
//! by `net_detail`. The tee only adds a reader; a host whose app has the devtools off never installs it.
//!
//! The ring survives `location.reload()` (same JS realm): seqs keep counting and [`mark_reload`]
//! puts a marker row between the runs. The `WebSocket` tee also wraps
//! `__SK_NATIVE_SCHED__.WebSocket`, so each new runtime's proxy sits over it.
//!
//! Script cannot see `Cookie` / `Set-Cookie`, so the host reads the jar (`webapi::cookies`): the
//! `Cookie` header and a before/after diff (a reconstruction; a concurrent request to the same site
//! lands in the same jar), plus the real lines from `fetch::net_info`. Values leave only through
//! the token-guarded `net_detail`; nothing hands a cookie to JS.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

use sk_runtime::redjs::webapi::{cookies, fetch};

use crate::json::{self, Json};
use sk_devtools_proto::network as wire;

const CAPACITY: usize = 300;
/// How often the row of a response that is still arriving is shown again.
const ROW_EVERY_MS: f64 = 100.0;
/// One body.
pub(crate) const BODY_CAP: usize = 256 * 1024;
pub(crate) const BODY_BUDGET: usize = 12 * 1024 * 1024;
const META_CAP: usize = 16 * 1024;
/// Records begun with no summary row yet (in flight, or never settled).
const OPEN_CAP: usize = 128;
const JAR_CAP: usize = 64;
const COOKIE_HEADER_CAP: usize = 8 * 1024;
const SET_COOKIE_LINES_CAP: usize = 32;
/// One raw `Set-Cookie` line: a cookie is at most 4096 bytes of name + value, plus attributes.
const WIRE_LINE_CAP: usize = 4096 + 512;
const WIRE_COOKIES_CAP: usize = 16 * 1024;
/// Per socket: messages kept, one message's preview, and all previews together.
const FRAMES_CAP: usize = 500;
const FRAME_CAP: usize = 16 * 1024;
const FRAMES_BUDGET: usize = 1024 * 1024;

const COOKIE_NOTE: &str = "reconstructed from the cookie jar: script never sees Set-Cookie (Fetch \
     forbids it, and redjs strips it before a Response exists), so these lines are what the jar \
     changed for this URL while the request was in flight — a concurrent request to the same site \
     can show up here too. The Cookie header is the jar's view of the URL when the request started.";

const WIRE_NOTE: &str = "Set-Cookie exactly as the transport received it on the final hop (redjs \
     `fetch::net_info`; the Response script sees has none, as Fetch requires). The Cookie header \
     is the jar's view of the URL when the request started.";

/// What the transport says about a response's connection (`fetch::NetInfo`, minus the cookies).
struct Conn {
    protocol: &'static str,
    reused: bool,
    id: u64,
    remote: Option<String>,
    /// HTTP cache outcome; `"hit"` has no connection (`protocol` "", `id` 0).
    cache: &'static str,
}

impl Conn {
    fn columns(&self) -> String {
        let mut out = Vec::new();
        if self.id != 0 {
            out.push(format!(
                "\"proto\":{},\"conn\":{},\"reused\":{}",
                json::quote(self.protocol),
                self.id,
                self.reused
            ));
        }
        if self.cache != "off" {
            out.push(format!("\"cache\":{}", json::quote(self.cache)));
        }
        out.join(",")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Which {
    Req,
    Res,
}

struct Body {
    bytes: Vec<u8>,
    /// Came from a JS string: text whatever the bytes look like.
    text: bool,
    /// Cut by the host at [`BODY_CAP`] (the tee caps too).
    cut: bool,
    meta: Vec<(String, Json)>,
    evicted: bool,
}

impl Body {
    fn held(&self) -> usize {
        self.bytes.len()
    }
}

/// How far a response body has come.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Arrival {
    seen: usize,
    /// Since the request.
    ms: f64,
    over: bool,
    /// Why it ended early.
    error: Option<String>,
}

#[derive(Default)]
struct WsCount {
    sent: u64,
    received: u64,
    sent_bytes: f64,
    received_bytes: f64,
    last_at: f64,
}

struct Frame {
    sent: bool,
    at: f64,
    size: usize,
    text: bool,
    bytes: Vec<u8>,
    /// Whether `bytes` came from the message; a Blob's follow later or not at all.
    read: bool,
}

#[derive(Default)]
struct Frames {
    list: VecDeque<Frame>,
    dropped: u64,
    held: usize,
}

impl Frames {
    fn drop_first(&mut self) {
        if let Some(f) = self.list.pop_front() {
            self.held -= f.bytes.len();
            self.dropped += 1;
        }
    }

    fn since(&self, since: u64) -> wire::Frames {
        let skip = since.saturating_sub(self.dropped + 1) as usize;
        let frames = self.list.iter().enumerate().skip(skip).map(|(i, f)| {
            let (encoding, data) = encode(&f.bytes, "", f.text);
            wire::Frame {
                n: self.dropped + 1 + i as u64,
                sent: f.sent,
                at: f.at,
                size: f.size as f64,
                text: f.text,
                body: f.read.then(|| wire::Body {
                    evicted: false,
                    encoding: Some(encoding.into()),
                    data: Some(data),
                    stored: f.bytes.len(),
                    truncated: f.bytes.len() < f.size,
                    meta: Default::default(),
                }),
            }
        });
        wire::Frames {
            frames: frames.collect(),
            next: self.dropped + 1 + self.list.len() as u64,
            dropped: self.dropped,
        }
    }
}

struct Cookies {
    sent: Option<String>,
    set: Vec<String>,
}

/// One cookie before/after: `(name, domain, path)` is its identity, the hash covers the rest.
type Print = ((String, String, String), u64);

#[derive(Default)]
struct Record {
    #[cfg(not(feature = "mini"))]
    isolate: Option<(u64, u64)>,
    rid: u64,
    seqs: Vec<u64>,
    meta: Vec<(String, Json)>,
    meta_bytes: usize,
    meta_truncated: bool,
    req: Option<Body>,
    res: Option<Body>,
    jar_url: Option<String>,
    jar_before: Option<Vec<Print>>,
    cookies: Option<Cookies>,
    ws: Option<WsCount>,
    frames: Frames,
    conn: Option<Conn>,
    /// The final hop's `Set-Cookie` lines as received; present exactly when `conn` is.
    wire_cookies: Option<Vec<String>>,
    /// What the row does not show yet.
    news: Option<Arrival>,
    shown_at: f64,
}

impl Record {
    fn held(&self) -> usize {
        self.req.as_ref().map_or(0, Body::held)
            + self.res.as_ref().map_or(0, Body::held)
            + self.frames.held
    }

    fn kind(&self) -> &str {
        self.meta
            .iter()
            .find(|(k, _)| k == "kind")
            .and_then(|(_, v)| v.as_str())
            .unwrap_or("")
    }

    /// Merges two levels deep: `{timing:{bodyMs}}` lands beside an earlier `headersMs`.
    fn merge(&mut self, meta: Json, size: usize) {
        let Json::Obj(entries) = meta else { return };
        // A big update past the cap is refused; a small one always lands, so a record with huge headers still finishes.
        if self.meta_bytes + size > META_CAP && size > 1024 {
            self.meta_truncated = true;
            return;
        }
        self.meta_bytes += size;
        merge_obj(&mut self.meta, entries);
    }
}

fn merge_obj(dst: &mut Vec<(String, Json)>, src: Vec<(String, Json)>) {
    for (k, v) in src {
        match dst.iter_mut().find(|(dk, _)| *dk == k) {
            Some((_, Json::Obj(old))) if matches!(v, Json::Obj(_)) => {
                if let Json::Obj(new) = v {
                    for (nk, nv) in new {
                        set(old, &nk, nv);
                    }
                }
            }
            Some((_, old)) => *old = v,
            None => dst.push((k, v)),
        }
    }
}

fn set(obj: &mut Vec<(String, Json)>, key: &str, value: Json) {
    match obj.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => obj.push((key.to_string(), value)),
    }
}

pub(super) fn entry(raw: &str) -> wire::Entry {
    let Some(row) = json::parse(raw) else {
        return wire::Entry::Other(raw.into());
    };
    if matches!(&row, Json::Obj(o) if o.iter().any(|(_, v)| matches!(v, Json::Null))) {
        return wire::Entry::Other((&row).into());
    }
    serde_json::from_value((&row).into()).expect("network row or arbitrary JSON")
}

fn fields(meta: &[(String, Json)]) -> wire::Fields {
    meta.iter().map(|(k, v)| (k.clone(), v.into())).collect()
}

fn take_fields(meta: &mut wire::Fields, key: &str) -> wire::Fields {
    match meta.remove(key) {
        Some(serde_json::Value::Object(o)) => o.into_iter().collect(),
        _ => Default::default(),
    }
}

fn take_flag(meta: &mut Json, key: &str) -> bool {
    let Json::Obj(entries) = meta else {
        return false;
    };
    match entries.iter().position(|(k, _)| k == key) {
        Some(i) => entries.remove(i).1.as_bool().unwrap_or(false),
        None => false,
    }
}

struct Ring {
    /// `(seq, JSON the JS side built)`, kept as text to skip a parse/print round trip.
    entries: VecDeque<(u64, String)>,
    pending: Vec<(u64, String)>,
    /// Records with [`Record::news`].
    arriving: Vec<u64>,
    next_seq: u64,
    dropped: u64,
    /// Ascending `rid` (pushed at the back), so a binary search finds one.
    records: VecDeque<Record>,
    by_seq: HashMap<u64, u64>,
    next_rid: u64,
    held: usize,
    evicted: u64,
}

/// `(summary rows, their JSON bytes, records, body bytes held, metadata bytes, bodies evicted)` for devtools `mem`.
pub(crate) fn mem_stats() -> (usize, usize, usize, usize, usize, u64) {
    let ring = RING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(r) = ring.as_ref() else {
        return (0, 0, 0, 0, 0, 0);
    };
    let row_bytes = r.entries.iter().map(|(_, s)| s.capacity()).sum();
    let meta: usize = r.records.iter().map(|x| x.meta_bytes).sum();
    (
        r.entries.len(),
        row_bytes,
        r.records.len(),
        r.held,
        meta,
        r.evicted,
    )
}

impl Ring {
    fn new() -> Ring {
        Ring {
            entries: VecDeque::with_capacity(CAPACITY),
            pending: Vec::new(),
            arriving: Vec::new(),
            next_seq: 1,
            dropped: 0,
            records: VecDeque::new(),
            by_seq: HashMap::new(),
            next_rid: 1,
            held: 0,
            evicted: 0,
        }
    }

    fn index_of(&self, rid: u64) -> Option<usize> {
        self.records.binary_search_by_key(&rid, |r| r.rid).ok()
    }

    fn record(&mut self, raw: &str) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        let rid = rid_of(raw).filter(|rid| self.index_of(*rid).is_some());
        // The connection is spliced in host-side (script never sees it) so the list can show Protocol /
        // Connection without a `net_detail` per row.
        let conn = rid
            .and_then(|rid| self.records[self.index_of(rid)?].conn.as_ref())
            .map(Conn::columns)
            .unwrap_or_default();
        // Spliced rather than enveloped: the panel wants one flat object.
        let stamped = splice_seq(raw, seq, &conn);
        if self.entries.len() == CAPACITY {
            if let Some((old, _)) = self.entries.pop_front() {
                self.forget_seq(old);
            }
            self.dropped += 1;
        }
        self.entries.push_back((seq, stamped.clone()));
        if self.pending.len() < CAPACITY {
            self.pending.push((seq, stamped));
        }
        if let Some(rid) = rid {
            // `forget_seq` above may have removed a record, so look it up again.
            if let Some(i) = self.index_of(rid) {
                self.records[i].seqs.push(seq);
                self.by_seq.insert(seq, rid);
            }
        }
        seq
    }

    fn conn(&mut self, rid: u64, conn: Conn, set_cookies: Vec<String>) {
        let Some(i) = self.index_of(rid) else { return };
        let mut lines = Vec::new();
        let mut total = 0;
        for line in set_cookies.into_iter().take(SET_COOKIE_LINES_CAP) {
            let line = cap_line(line, WIRE_LINE_CAP);
            if total + line.len() > WIRE_COOKIES_CAP {
                break;
            }
            total += line.len();
            lines.push(line);
        }
        let r = &mut self.records[i];
        r.conn = Some(conn);
        r.wire_cookies = Some(lines);
    }

    /// What the HTTP cache did, known once the body is complete.
    fn cached(&mut self, rid: u64, outcome: &'static str) {
        if let Some(i) = self.index_of(rid)
            && let Some(c) = self.records[i].conn.as_mut()
        {
            c.cache = outcome;
        }
    }

    /// A summary row left the ring; its record goes with its LAST row.
    fn forget_seq(&mut self, seq: u64) {
        let Some(rid) = self.by_seq.remove(&seq) else {
            return;
        };
        let Some(i) = self.index_of(rid) else { return };
        self.records[i].seqs.retain(|s| *s != seq);
        if self.records[i].seqs.is_empty() {
            if let Some(gone) = self.records.remove(i) {
                self.held -= gone.held();
            }
        }
    }

    fn begin(
        &mut self,
        meta: Json,
        size: usize,
        jar: Option<(String, Vec<cookies::Cookie>)>,
    ) -> u64 {
        if self.records.iter().filter(|r| r.seqs.is_empty()).count() >= OPEN_CAP {
            if let Some(i) = self.records.iter().position(|r| r.seqs.is_empty()) {
                if let Some(gone) = self.records.remove(i) {
                    self.held -= gone.held();
                }
            }
        }
        let rid = self.next_rid;
        self.next_rid += 1;
        let mut r = Record {
            rid,
            ..Default::default()
        };
        r.merge(meta, size);
        if let Some((url, jar)) = jar {
            r.cookies = Some(Cookies {
                sent: cookie_header(&jar),
                set: Vec::new(),
            });
            r.jar_before = Some(jar.iter().map(print).collect());
            r.jar_url = Some(url);
        }
        self.records.push_back(r);
        rid
    }

    fn merge_meta(&mut self, rid: u64, meta: Json, size: usize) {
        if let Some(i) = self.index_of(rid) {
            self.records[i].merge(meta, size);
        }
    }

    fn jar_url(&self, rid: u64) -> Option<String> {
        let r = &self.records[self.index_of(rid)?];
        r.jar_before.as_ref()?;
        r.jar_url.clone()
    }

    fn jar_after(&mut self, rid: u64, after: Vec<cookies::Cookie>) {
        let Some(i) = self.index_of(rid) else { return };
        let r = &mut self.records[i];
        let Some(before) = r.jar_before.take() else {
            return;
        };
        let lines = set_cookie_diff(&before, &after);
        if let Some(c) = r.cookies.as_mut() {
            c.set = lines;
        }
    }

    fn attach_body(&mut self, rid: u64, which: Which, body: Body) {
        let Some(i) = self.index_of(rid) else { return };
        let old = match which {
            Which::Req => self.records[i].req.take(),
            Which::Res => self.records[i].res.take(),
        };
        self.held -= old.map_or(0, |b| b.held());
        self.make_room(body.held());
        self.held += body.held();
        match which {
            Which::Req => self.records[i].req = Some(body),
            Which::Res => self.records[i].res = Some(body),
        }
    }

    /// More of a response body, or its end. Only a body announced with [`Self::attach_body`] is kept.
    fn arrived(&mut self, rid: u64, bytes: &[u8], news: Arrival) {
        self.make_room(bytes.len());
        let Some(i) = self.index_of(rid) else { return };
        let r = &mut self.records[i];
        if let Some(b) = r.res.as_mut() {
            if !b.evicted {
                let n = bytes.len().min(BODY_CAP.saturating_sub(b.bytes.len()));
                b.bytes.extend_from_slice(&bytes[..n]);
                self.held += n;
            }
            set(&mut b.meta, "seen", Json::n(news.seen as f64));
            if news.over && news.error.is_none() {
                let kept = b.evicted || b.bytes.len() == news.seen;
                let skipped = b.meta.iter().any(|(k, _)| k == "note");
                set(&mut b.meta, "total", Json::n(news.seen as f64));
                set(&mut b.meta, "complete", Json::Bool(kept || skipped));
            }
            if let Some(e) = &news.error {
                let note = format!("the body did not arrive in full: {e}");
                set(&mut b.meta, "note", Json::s(note));
            }
        }
        if news.over {
            let key = match news.error {
                Some(_) => "failedMs",
                None => "bodyMs",
            };
            let timing = Json::obj(vec![(key, Json::n(news.ms))]);
            r.merge(Json::obj(vec![("timing", timing)]), 32);
        }
        if r.news.replace(news).is_none() {
            self.arriving.push(rid);
        }
    }

    /// Brings the rows of arriving responses up to date; `now` keeps those shown a moment ago back.
    fn refresh(&mut self, now: Option<f64>) {
        for rid in std::mem::take(&mut self.arriving) {
            let Some(i) = self.index_of(rid) else {
                continue;
            };
            let r = &mut self.records[i];
            let early = now.is_some_and(|t| t - r.shown_at < ROW_EVERY_MS);
            if early && r.news.as_ref().is_some_and(|n| !n.over) {
                self.arriving.push(rid);
                continue;
            }
            let (Some(news), Some(&seq)) = (r.news.take(), r.seqs.last()) else {
                continue;
            };
            r.shown_at = now.unwrap_or(r.shown_at);
            let cache = r.conn.as_ref().map(|c| c.cache).filter(|c| *c != "off");
            let Ok(at) = self.entries.binary_search_by_key(&seq, |(s, _)| *s) else {
                continue;
            };
            let Some(Json::Obj(mut row)) = json::parse(&self.entries[at].1) else {
                continue;
            };
            set(&mut row, "ms", Json::n(news.ms));
            set(&mut row, "received", Json::n(news.seen as f64));
            if let Some(cache) = cache {
                set(&mut row, "cache", Json::s(cache));
            }
            if let Some(e) = news.error {
                set(&mut row, "error", Json::s(e));
            }
            let raw = Json::Obj(row).to_json();
            self.entries[at].1 = raw.clone();
            if let Some(at) = self.pending.iter().position(|(s, _)| *s == seq) {
                self.pending[at].1 = raw;
            } else if self.pending.len() < CAPACITY {
                self.pending.push((seq, raw));
            }
        }
    }

    fn make_room(&mut self, need: usize) {
        if self.held + need <= BODY_BUDGET {
            return;
        }
        for r in self.records.iter_mut() {
            while r.frames.held > 0 {
                let before = r.frames.held;
                r.frames.drop_first();
                self.held -= before - r.frames.held;
                if self.held + need <= BODY_BUDGET {
                    return;
                }
            }
            for slot in [&mut r.req, &mut r.res] {
                if let Some(b) = slot {
                    if !b.evicted && !b.bytes.is_empty() {
                        self.held -= b.bytes.len();
                        b.bytes = Vec::new();
                        b.evicted = true;
                        self.evicted += 1;
                        if self.held + need <= BODY_BUDGET {
                            return;
                        }
                    }
                }
            }
        }
    }

    /// Kept with the socket and never as a row: a chatty socket would evict every other one. The
    /// answer is the message's number.
    fn frame(&mut self, rid: u64, frame: Frame) -> Option<u64> {
        let i = self.index_of(rid)?;
        let w = self.records[i].ws.get_or_insert_with(WsCount::default);
        if frame.sent {
            w.sent += 1;
            w.sent_bytes += frame.size as f64;
        } else {
            w.received += 1;
            w.received_bytes += frame.size as f64;
        }
        w.last_at = frame.at;
        self.records[i].frames.list.push_back(Frame {
            bytes: Vec::new(),
            ..frame
        });
        let frames = &self.records[i].frames;
        let n = frames.dropped + frames.list.len() as u64;
        self.fill_frame(rid, n, frame.bytes, frame.read);
        Some(n)
    }

    fn fill_frame(&mut self, rid: u64, n: u64, bytes: Vec<u8>, read: bool) {
        self.make_room(bytes.len());
        let Some(i) = self.index_of(rid) else { return };
        let frames = &mut self.records[i].frames;
        let before = frames.held;
        let slot = n
            .checked_sub(frames.dropped + 1)
            .and_then(|i| frames.list.get_mut(i as usize));
        if let Some(f) = slot {
            frames.held += bytes.len();
            f.bytes = bytes;
            f.read = read;
        }
        while frames.list.len() > FRAMES_CAP || frames.held > FRAMES_BUDGET {
            frames.drop_first();
        }
        self.held = self.held - before + frames.held;
    }

    fn frames(&self, seq: u64, since: u64) -> Result<wire::Frames, String> {
        let record = self
            .by_seq
            .get(&seq)
            .and_then(|rid| self.index_of(*rid))
            .map(|i| &self.records[i])
            .filter(|r| r.kind() == "ws")
            .ok_or_else(|| format!("network entry {seq} is not a WebSocket that was recorded"))?;
        Ok(record.frames.since(since))
    }

    fn detail(&self, seq: u64) -> Result<wire::Detail, String> {
        let Some((_, raw)) = self.entries.iter().find(|(s, _)| *s == seq) else {
            return Err(match (self.entries.front(), self.entries.back()) {
                (Some(lo), Some(hi)) => format!(
                    "no network entry {seq} — the ring holds {}..={} (the newest {CAPACITY})",
                    lo.0, hi.0
                ),
                _ => format!("no network entry {seq} — nothing has been recorded yet"),
            });
        };
        let entry = entry(raw);
        let limits = wire::Limits {
            body_cap: BODY_CAP,
            budget: BODY_BUDGET,
            used: self.held,
            evicted: self.evicted,
        };
        let Some(r) = self
            .by_seq
            .get(&seq)
            .and_then(|rid| self.index_of(*rid))
            .map(|i| &self.records[i])
        else {
            let marker = raw.contains("\"reload\"")
                && json::parse(raw)
                    .is_some_and(|j| j.get("kind").and_then(Json::as_str) == Some("reload"));
            let note = if marker {
                "a reload marker: the host ran the app again here (`cause` says why), and the rows \
                 before it are the previous run's. There is no exchange behind it"
            } else {
                "no details were recorded for this entry: the devtools were off when it \
                 started, or it was recorded by a tee older than net_detail"
            };
            return Ok(wire::Detail::Missing {
                entry,
                detail: (),
                note: note.into(),
                limits,
            });
        };
        let mut meta = fields(&r.meta);
        for key in ["entry", "rid", "seqs", "limits"] {
            meta.remove(key);
        }
        let mut message = |key, body| {
            let mut meta = take_fields(&mut meta, key);
            meta.remove("body");
            wire::Message {
                body: body_json(body),
                meta,
            }
        };
        let http = r.kind() != "ws";
        let request = http.then(|| message("request", r.req.as_ref()));
        let response = http.then(|| message("response", r.res.as_ref()));
        let estimate = meta.remove("transport");
        let transport = match &r.conn {
            Some(c) => Some(wire::Transport::Connection(wire::TransportInfo {
                protocol: c.protocol.into(),
                reused: c.reused,
                connection_id: c.id,
                remote: c.remote.clone(),
                cache: c.cache.into(),
            })),
            None => estimate.map(wire::Transport::Estimate),
        };
        let cookies = (r.cookies.is_some() || r.wire_cookies.is_some()).then(|| wire::Cookies {
            sent: r.cookies.as_ref().and_then(|c| c.sent.clone()),
            set: r
                .cookies
                .as_ref()
                .map(|c| c.set.clone())
                .unwrap_or_default(),
            pending: r.jar_before.is_some(),
            wire: r.wire_cookies.clone(),
            note: if r.wire_cookies.is_some() {
                WIRE_NOTE
            } else {
                COOKIE_NOTE
            }
            .into(),
        });
        if cookies.is_some() {
            meta.remove("cookies");
        }
        if r.meta_truncated {
            meta.remove("metaTruncated");
        }
        let ws = (!http).then(|| {
            let w = r.ws.as_ref();
            let mut meta = take_fields(&mut meta, "ws");
            for key in ["sent", "received", "sentBytes", "receivedBytes"] {
                meta.remove(key);
            }
            if w.is_some() {
                meta.remove("lastAt");
            }
            wire::Socket {
                sent: w.map_or(0, |w| w.sent),
                received: w.map_or(0, |w| w.received),
                sent_bytes: w.map_or(0., |w| w.sent_bytes),
                received_bytes: w.map_or(0., |w| w.received_bytes),
                last_at: w.map(|w| w.last_at),
                meta,
            }
        });
        Ok(wire::Detail::Exchange(Box::new(wire::Exchange {
            entry,
            rid: r.rid,
            seqs: r.seqs.clone(),
            request,
            response,
            transport,
            cookies,
            ws,
            meta_truncated: r.meta_truncated,
            limits,
            meta,
        })))
    }
}

fn rid_of(raw: &str) -> Option<u64> {
    // Cheap pre-check: rows without a rid are common, and a parse is the only other test.
    if !raw.contains("\"rid\"") {
        return None;
    }
    let n = json::parse(raw)?.get("rid")?.as_f64()?;
    (n.is_finite() && n >= 1.0).then_some(n as u64)
}

/// `{"url":…}` → `{"seq":7,"url":…}` by text surgery on `JSON.stringify` output; `extra` is more leading members, serialized.
fn splice_seq(raw: &str, seq: u64, extra: &str) -> String {
    let head = if extra.is_empty() {
        format!("\"seq\":{seq}")
    } else {
        format!("\"seq\":{seq},{extra}")
    };
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix('{') {
        let sep = if rest.trim_start().starts_with('}') {
            ""
        } else {
            ","
        };
        return format!("{{{head}{sep}{rest}");
    }
    // Not an object: keep it, wrapped, rather than drop the line.
    format!("{{{head},\"raw\":{}}}", crate::json::quote(raw))
}

fn cap_line(mut s: String, cap: usize) -> String {
    if s.len() > cap {
        let mut at = cap;
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        s.truncate(at);
    }
    s
}

fn textual(mime: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    let essence = m.split(';').next().unwrap_or("").trim();
    essence.starts_with("text/")
        || essence.ends_with("+json")
        || essence.ends_with("+xml")
        || matches!(
            essence,
            "application/json"
                | "application/javascript"
                | "application/ecmascript"
                | "application/xml"
                | "application/x-www-form-urlencoded"
                | "application/graphql"
                | "application/x-ndjson"
        )
}

/// Binary media types, even when the bytes happen to decode as UTF-8.
fn binary(mime: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    let essence = m.split(';').next().unwrap_or("").trim();
    essence.starts_with("image/")
        || essence.starts_with("audio/")
        || essence.starts_with("video/")
        || essence.starts_with("font/")
        || matches!(
            essence,
            "application/octet-stream"
                | "application/ion"
                | "application/x-amzn-ion"
                | "application/protobuf"
                | "application/x-protobuf"
                | "application/grpc"
                | "application/grpc-web"
                | "application/msgpack"
                | "application/x-msgpack"
                | "application/cbor"
                | "application/zip"
                | "application/gzip"
                | "application/pdf"
                | "application/wasm"
        )
}

/// A body cut at the cap may end mid-character; that tail is dropped rather than calling it binary.
fn encode(bytes: &[u8], mime: &str, from_string: bool) -> (&'static str, String) {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => Some(s),
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).ok(),
        Err(_) => None,
    };
    match text {
        Some(s) if from_string => ("utf8", s.to_string()),
        Some(s)
            if !binary(mime)
                && (textual(mime)
                    || !s
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))) =>
        {
            ("utf8", s.to_string())
        }
        _ => (
            "base64",
            sk_runtime::redjs::webapi::fsutil::b64_encode(bytes),
        ),
    }
}

fn body_json(b: Option<&Body>) -> Option<wire::Body> {
    let b = b?;
    let mut meta = fields(&b.meta);
    meta.remove("stored");
    meta.remove("truncated");
    let incomplete = meta.get("complete").and_then(serde_json::Value::as_bool) == Some(false);
    let (encoding, data, stored) = if b.evicted {
        meta.remove("evicted");
        (None, None, 0)
    } else {
        meta.remove("data");
        meta.remove("encoding");
        let mime = meta
            .get("mime")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let (encoding, data) = encode(&b.bytes, mime, b.text);
        (Some(encoding.into()), Some(data), b.bytes.len())
    };
    Some(wire::Body {
        evicted: b.evicted,
        encoding,
        data,
        stored,
        truncated: b.cut || incomplete,
        meta,
    })
}

fn cap_string(mut s: String) -> (Vec<u8>, bool) {
    if s.len() <= BODY_CAP {
        return (s.into_bytes(), false);
    }
    let mut at = BODY_CAP;
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    s.truncate(at);
    (s.into_bytes(), true)
}

fn jar_snapshot(url: &str) -> Vec<cookies::Cookie> {
    let mut all = cookies::get(Some(url));
    all.truncate(JAR_CAP);
    all
}

/// The `Cookie` header from a jar view: longest path first, then oldest. Not `cookies::header_for`:
/// it bumps every cookie's last-access time (the jar's LRU), which a devtools read must not do.
fn cookie_header(jar: &[cookies::Cookie]) -> Option<String> {
    if jar.is_empty() {
        return None;
    }
    let mut sorted: Vec<&cookies::Cookie> = jar.iter().collect();
    sorted.sort_by(|a, b| {
        b.path
            .len()
            .cmp(&a.path.len())
            .then(a.creation.cmp(&b.creation))
    });
    let mut out = String::new();
    for c in sorted {
        if !out.is_empty() {
            out.push_str("; ");
        }
        if !c.name.is_empty() {
            out.push_str(&c.name);
            out.push('=');
        }
        out.push_str(&c.value);
    }
    if out.len() > COOKIE_HEADER_CAP {
        let mut at = COOKIE_HEADER_CAP;
        while !out.is_char_boundary(at) {
            at -= 1;
        }
        out.truncate(at);
        out.push('…');
    }
    Some(out)
}

fn print(c: &cookies::Cookie) -> Print {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        &c.value,
        c.expires,
        c.secure,
        c.http_only,
        c.host_only,
        c.same_site.as_str(),
    )
        .hash(&mut h);
    (
        (c.name.clone(), c.domain.clone(), c.path.clone()),
        h.finish(),
    )
}

fn set_cookie_diff(before: &[Print], after: &[cookies::Cookie]) -> Vec<String> {
    let mut lines = Vec::new();
    for c in after {
        let (key, fp) = print(c);
        if before.iter().any(|(k, f)| *k == key && *f == fp) {
            continue;
        }
        lines.push(set_cookie_line(c));
    }
    for ((name, domain, path), _) in before {
        if !after
            .iter()
            .any(|c| c.name == *name && c.domain == *domain && c.path == *path)
        {
            lines.push(format!(
                "{name}=; Domain={domain}; Path={path}; (deleted or expired)"
            ));
        }
    }
    lines.truncate(SET_COOKIE_LINES_CAP);
    lines
}

fn set_cookie_line(c: &cookies::Cookie) -> String {
    let mut s = if c.name.is_empty() {
        c.value.clone()
    } else {
        format!("{}={}", c.name, c.value)
    };
    if !c.host_only {
        s.push_str(&format!("; Domain={}", c.domain));
    }
    s.push_str(&format!("; Path={}", c.path));
    if let Some(e) = c.expires {
        s.push_str(&format!("; Expires={}", http_date(e)));
    }
    if c.secure {
        s.push_str("; Secure");
    }
    if c.http_only {
        s.push_str("; HttpOnly");
    }
    let ss = c.same_site.as_str();
    if !ss.is_empty() {
        s.push_str(&format!("; SameSite={ss}"));
    }
    s
}

/// IMF-fixdate, the `Expires` format.
fn http_date(secs: i64) -> String {
    const WD: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MON: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        WD[(days + 4).rem_euclid(7) as usize],
        day,
        MON[(month - 1) as usize],
        year,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

static RING: Mutex<Option<Ring>> = Mutex::new(None);

/// A socket has messages that no push has told of. They are never rows of their own.
static MESSAGES: AtomicBool = AtomicBool::new(false);

pub(super) fn take_messages() -> bool {
    MESSAGES.swap(false, Ordering::Relaxed)
}

fn with_ring<T>(f: impl FnOnce(&mut Ring) -> T) -> T {
    let mut slot = RING.lock().unwrap();
    f(slot.get_or_insert_with(Ring::new))
}

mod capture;
pub(crate) use capture::install;

#[derive(serde::Serialize, serde::Deserialize)]
struct Packet {
    op: String,
    local: u64,
    raw: String,
    body: Option<String>,
    text: bool,
    cut: bool,
}

#[cfg(not(feature = "mini"))]
impl Packet {
    fn bytes(&self) -> Vec<u8> {
        self.body
            .as_deref()
            .and_then(sk_runtime::redjs::webapi::fsutil::b64_decode)
            .unwrap_or_default()
    }
}

#[cfg(not(feature = "mini"))]
pub(crate) fn isolate_event(id: u64, message: &str) {
    if !super::enabled() || message.len() > BODY_CAP * 2 {
        return;
    }
    let Ok(msg) = serde_json::from_str::<Packet>(message) else {
        return;
    };
    if msg.raw.len() > META_CAP {
        return;
    }
    let Some(mut meta) = json::parse(&msg.raw) else {
        return;
    };
    let resolve = |ring: &Ring, local| {
        ring.records
            .iter()
            .rev()
            .find(|r| r.isolate == Some((id, local)))
            .map(|r| r.rid)
    };
    match msg.op.as_str() {
        "row" => {
            let Json::Obj(ref mut values) = meta else {
                return;
            };
            let rid = rid_of(&msg.raw).and_then(|local| with_ring(|r| resolve(r, local)));
            values.retain(|(k, _)| !matches!(k.as_str(), "source" | "rid" | "seq"));
            if let Some(rid) = rid {
                values.push(("rid".into(), Json::n(rid as f64)))
            }
            record_source(&format!("isolate:{id}"), &meta.to_json());
        }
        "begin" => with_ring(|ring| {
            take_flag(&mut meta, "jar");
            let rid = ring.begin(meta, msg.raw.len(), None);
            if let Some(i) = ring.index_of(rid) {
                ring.records[i].isolate = Some((id, msg.local))
            }
        }),
        "meta" => with_ring(|ring| {
            take_flag(&mut meta, "jarAfter");
            if let Some(rid) = resolve(ring, msg.local) {
                ring.merge_meta(rid, meta, msg.raw.len())
            }
        }),
        "arrived" => {
            let Ok(news) = serde_json::from_str::<Arrival>(&msg.raw) else {
                return;
            };
            with_ring(|ring| {
                if let Some(rid) = resolve(ring, msg.local) {
                    ring.arrived(rid, &msg.bytes(), news)
                }
            })
        }
        "req" | "res" => {
            let Json::Obj(meta) = meta else { return };
            let bytes = msg.bytes();
            if bytes.len() > BODY_CAP {
                return;
            }
            let which = if msg.op == "req" {
                Which::Req
            } else {
                Which::Res
            };
            with_ring(|ring| {
                if let Some(rid) = resolve(ring, msg.local) {
                    ring.attach_body(
                        rid,
                        which,
                        Body {
                            bytes,
                            text: msg.text,
                            cut: msg.cut,
                            meta,
                            evicted: false,
                        },
                    )
                }
            })
        }
        _ => {}
    }
}
pub(super) fn record_source(source: &str, raw: &str) -> u64 {
    let Some(rest) = raw.strip_prefix('{') else {
        return 0;
    };
    let raw = format!("{{\"source\":{},{}", json::quote(source), rest);
    with_ring(|ring| ring.record(&raw))
}

/// A summary-only row for a load the host made. Called on the network thread.
pub fn record_loader(
    method: &str,
    url: &str,
    at: f64,
    ms: f64,
    result: &Result<
        sk_runtime::redjs::webapi::http::Response,
        sk_runtime::redjs::webapi::http::HttpError,
    >,
) {
    let mut fields = vec![
        ("url", Json::s(url)),
        ("method", Json::s(method)),
        ("at", Json::n(at)),
        ("ms", Json::n(ms)),
    ];
    let kind = match result {
        Ok(r) => {
            let ty =
                sk_runtime::redjs::webapi::http::header(&r.headers, "content-type").unwrap_or("");
            fields.push(("status", Json::n(r.status as f64)));
            fields.push(("ok", Json::Bool((200..300).contains(&r.status))));
            if !ty.is_empty() {
                fields.push(("type", Json::s(ty)));
            }
            if r.connection_id != 0 {
                fields.push(("proto", Json::s(r.protocol)));
                fields.push(("conn", Json::n(r.connection_id as f64)));
                fields.push(("reused", Json::Bool(r.reused)));
            }
            if r.cache != sk_runtime::redjs::webapi::http::cache::Outcome::Off {
                fields.push(("cache", Json::s(r.cache.as_str())));
            }
            let t = ty.to_ascii_lowercase();
            if t.starts_with("image/") {
                "img"
            } else if t.starts_with("font/") || t.contains("font-woff") || t.contains("opentype") {
                "font"
            } else {
                "other"
            }
        }
        Err(e) => {
            fields.push(("error", Json::s(e.message.clone())));
            "other"
        }
    };
    fields.insert(0, ("kind", Json::s(kind)));
    let raw = Json::obj(fields).to_json();
    with_ring(|ring| ring.record(&raw));
}

/// The HTTP cache's counters plus the host's account of the folder; `null` when none is installed.
pub fn cache_json() -> Option<wire::Cache> {
    let Some(s) = sk_runtime::redjs::webapi::http::cache::stats() else {
        return None;
    };
    Some(wire::Cache {
        dir: s.dir.display().to_string(),
        max_mb: (s.max_bytes as f64 / 1048576.0 * 10.0).round() / 10.0,
        entries: s.entries as f64,
        mb: (s.bytes as f64 / 1048576.0 * 10.0).round() / 10.0,
        writable: s.writable,
        sealed: s.sealed,
        hits: s.hits as f64,
        revalidated: s.revalidated as f64,
        stored: s.stored as f64,
        misses: s.misses as f64,
        bypassed: s.bypassed as f64,
        evicted: s.evicted as f64,
        errors: s.errors as f64,
    })
}

/// `http::pool` needs redjs's `net-h2`, which sk-runtime enables by default.
pub fn pool_json() -> wire::Pool {
    let s = sk_runtime::redjs::webapi::http::pool::stats();
    wire::Pool {
        h1: s.h1_connections as f64,
        h2: s.h2_connections as f64,
        requests: s.requests as f64,
        reused: s.reused as f64,
        retries: s.retries as f64,
    }
}

/// A `kind: "reload"` marker row, called after the old app's unload and before the new bundle
/// evaluates, so only what the old run still had in flight settles below it.
pub fn mark_reload(cause: &str) {
    let raw = Json::obj(vec![
        ("kind", Json::s("reload")),
        ("url", Json::s("")),
        ("cause", Json::s(cause)),
        ("at", Json::n(now_ms().round())),
    ])
    .to_json();
    with_ring(|ring| {
        ring.record(&raw);
    });
}

/// Everything recorded since the last call; the push channel drains it once per frame. A row that
/// changed comes again under its own `seq`.
pub fn drain() -> Vec<String> {
    with_ring(|ring| {
        ring.refresh(Some(now_ms()));
        let pending = std::mem::take(&mut ring.pending);
        pending.into_iter().map(|(_, row)| row).collect()
    })
}

/// `(entries, next, dropped)` from `since`: the `net` command's answer.
pub fn since(since: u64) -> (Vec<String>, u64, u64) {
    with_ring(|ring| {
        ring.refresh(None);
        let out: Vec<String> = ring
            .entries
            .iter()
            .filter(|(seq, _)| *seq >= since)
            .map(|(_, t)| t.clone())
            .collect();
        (out, ring.next_seq, ring.dropped)
    })
}

/// The `net_detail` answer: everything recorded about the exchange behind summary row `seq`.
pub fn detail(seq: u64) -> Result<wire::Detail, String> {
    with_ring(|ring| {
        ring.refresh(None);
        ring.detail(seq)
    })
}

pub fn frames(seq: u64, since: u64) -> Result<wire::Frames, String> {
    with_ring(|ring| ring.frames(seq, since))
}

pub fn write_har(path: &str, sensitive: bool) -> Result<wire::Har, String> {
    // A socket has a row per change; the last one of an exchange stands for it.
    let seqs: Vec<u64> = with_ring(|ring| {
        let last = |seq: &u64| {
            ring.by_seq
                .get(seq)
                .and_then(|rid| ring.index_of(*rid))
                .is_none_or(|i| ring.records[i].seqs.last() == Some(seq))
        };
        ring.entries
            .iter()
            .map(|(seq, _)| *seq)
            .filter(last)
            .collect()
    });
    let details: Vec<_> = seqs
        .into_iter()
        .filter_map(|seq| {
            let mut detail = serde_json::to_value(detail(seq).ok()?).ok()?;
            if let Ok(all) = frames(seq, 0) {
                detail["ws"]["frames"] = serde_json::to_value(all.frames).ok()?;
            }
            Some(detail)
        })
        .collect();
    let har = sk_devtools_proto::har::export(&details, env!("CARGO_PKG_VERSION"), sensitive);
    let file = std::path::Path::new(path);
    if !file.is_absolute() {
        return Err("net_har takes an absolute path".into());
    }
    std::fs::write(file, har.to_string()).map_err(|e| format!("cannot write {path}: {e}"))?;
    Ok(wire::Har {
        path: path.into(),
        entries: har["log"]["entries"].as_array().map_or(0, Vec::len),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detail(ring: &Ring, seq: u64) -> Result<Json, String> {
        ring.detail(seq)
            .map(|d| json::parse(&sk_devtools_proto::to_wire(&d)).unwrap())
    }
    fn summary(ring: &mut Ring, rid: Option<u64>) -> u64 {
        let raw = match rid {
            Some(r) => format!("{{\"kind\":\"fetch\",\"url\":\"https://a.test/x\",\"rid\":{r}}}"),
            None => "{\"kind\":\"fetch\",\"url\":\"https://a.test/x\"}".to_string(),
        };
        ring.record(&raw)
    }

    fn begun(ring: &mut Ring, kind: &str) -> u64 {
        let meta = json::parse(&format!(
            "{{\"kind\":\"{kind}\",\"url\":\"https://a.test/x\"}}"
        ))
        .unwrap();
        ring.begin(meta, 40, None)
    }

    fn body(bytes: Vec<u8>, meta: &str) -> Body {
        let meta = match json::parse(meta) {
            Some(Json::Obj(o)) => o,
            _ => Vec::new(),
        };
        Body {
            bytes,
            text: false,
            cut: false,
            meta,
            evicted: false,
        }
    }

    #[test]
    fn summary_keeps_explicit_nulls() {
        let raw = r#"{"seq":1,"kind":"ws","url":"ws://host","status":null}"#;
        assert_eq!(
            serde_json::to_value(entry(raw)).unwrap(),
            serde_json::from_str::<serde_json::Value>(raw).unwrap()
        );
    }

    #[test]
    fn a_row_finds_its_record_through_its_rid() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        let seq = summary(&mut ring, Some(rid));
        ring.merge_meta(
            rid,
            json::parse(r#"{"response":{"status":201}}"#).unwrap(),
            30,
        );
        ring.attach_body(
            rid,
            Which::Res,
            body(
                b"{\"a\":1}".to_vec(),
                r#"{"mime":"application/json","complete":true}"#,
            ),
        );
        let d = detail(&ring, seq).unwrap();
        assert_eq!(
            d.get("entry")
                .and_then(|e| e.get("seq"))
                .and_then(Json::as_f64),
            Some(seq as f64)
        );
        let res = d.get("response").unwrap();
        assert_eq!(res.get("status").and_then(Json::as_f64), Some(201.0));
        let b = res.get("body").unwrap();
        assert_eq!(b.get("encoding").and_then(Json::as_str), Some("utf8"));
        assert_eq!(b.get("data").and_then(Json::as_str), Some("{\"a\":1}"));
        assert_eq!(b.get("truncated").and_then(Json::as_bool), Some(false));
    }

    #[test]
    fn a_reload_marker_is_a_row_with_nothing_behind_it() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        let before = summary(&mut ring, Some(rid));
        let marker =
            ring.record(r#"{"kind":"reload","url":"","cause":"location.reload()","at":1}"#);
        assert_eq!(marker, before + 1, "the seqs run on through a reload");
        let d = detail(&ring, marker).unwrap();
        assert!(matches!(d.get("detail"), Some(Json::Null)));
        assert_eq!(
            detail(&ring, before)
                .unwrap()
                .get("rid")
                .and_then(Json::as_f64),
            Some(rid as f64)
        );
    }

    #[test]
    fn the_connection_rides_the_row_and_answers_transport_and_raw_set_cookie() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        let conn = Conn {
            protocol: "h2",
            reused: true,
            id: 7,
            remote: Some("93.184.215.14:443".into()),
            cache: "off",
        };
        ring.conn(
            rid,
            conn,
            vec!["sid=abc; Path=/; HttpOnly".into(), "theme=dark".into()],
        );
        let seq = summary(&mut ring, Some(rid));
        let row = json::parse(&ring.entries.back().unwrap().1).unwrap();
        assert_eq!(row.get("proto").and_then(Json::as_str), Some("h2"));
        assert_eq!(row.get("conn").and_then(Json::as_f64), Some(7.0));
        assert_eq!(row.get("reused").and_then(Json::as_bool), Some(true));
        assert_eq!(row.get("seq").and_then(Json::as_f64), Some(seq as f64));
        let d = detail(&ring, seq).unwrap();
        let t = d.get("transport").unwrap();
        assert_eq!(t.get("protocol").and_then(Json::as_str), Some("h2"));
        assert_eq!(t.get("connectionId").and_then(Json::as_f64), Some(7.0));
        assert_eq!(
            t.get("remote").and_then(Json::as_str),
            Some("93.184.215.14:443")
        );
        let c = d.get("cookies").unwrap();
        assert_eq!(c.get("sent"), Some(&Json::Null));
        let wire = match c.get("wire") {
            Some(Json::Arr(a)) => a.iter().filter_map(Json::as_str).collect::<Vec<_>>(),
            _ => panic!("no wire cookies"),
        };
        assert_eq!(wire, ["sid=abc; Path=/; HttpOnly", "theme=dark"]);
    }

    #[test]
    fn a_disk_cache_hit_has_no_connection_columns_and_says_where_it_came_from() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        ring.conn(
            rid,
            Conn {
                protocol: "",
                reused: false,
                id: 0,
                remote: None,
                cache: "hit",
            },
            vec![],
        );
        let seq = summary(&mut ring, Some(rid));
        let row = json::parse(&ring.entries.back().unwrap().1).unwrap();
        assert_eq!(row.get("cache").and_then(Json::as_str), Some("hit"));
        assert!(row.get("proto").is_none() && row.get("conn").is_none());
        let t = detail(&ring, seq).unwrap();
        assert_eq!(
            t.get("transport")
                .and_then(|t| t.get("cache"))
                .and_then(Json::as_str),
            Some("hit")
        );
        let c = Conn {
            protocol: "h2",
            reused: true,
            id: 3,
            remote: None,
            cache: "revalidated",
        };
        assert_eq!(
            c.columns(),
            "\"proto\":\"h2\",\"conn\":3,\"reused\":true,\"cache\":\"revalidated\""
        );
        let off = Conn {
            protocol: "h2",
            reused: false,
            id: 4,
            remote: None,
            cache: "off",
        };
        assert!(!off.columns().contains("cache"));
    }

    #[test]
    fn raw_set_cookie_lines_are_capped_per_line_and_per_response() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        let conn = Conn {
            protocol: "http/1.1",
            reused: false,
            id: 1,
            remote: None,
            cache: "off",
        };
        let huge = format!("big={}", "x".repeat(10_000));
        let lines: Vec<String> = std::iter::once(huge)
            .chain((0..100).map(|i| format!("c{i}=v")))
            .collect();
        ring.conn(rid, conn, lines);
        let r = &ring.records[ring.index_of(rid).unwrap()];
        let wire = r.wire_cookies.as_ref().unwrap();
        assert_eq!(wire[0].len(), WIRE_LINE_CAP);
        assert!(wire.len() <= SET_COOKIE_LINES_CAP);
        assert!(wire.iter().map(String::len).sum::<usize>() <= WIRE_COOKIES_CAP);
        let other = begun(&mut ring, "fetch");
        summary(&mut ring, Some(other));
        assert!(!ring.entries.back().unwrap().1.contains("\"proto\""));
    }

    #[test]
    fn a_row_without_a_record_says_so_rather_than_failing() {
        let mut ring = Ring::new();
        let seq = summary(&mut ring, None);
        let d = detail(&ring, seq).unwrap();
        assert_eq!(d.get("detail"), Some(&Json::Null));
        assert!(detail(&ring, seq + 10).is_err());
    }

    #[test]
    fn meta_merges_two_levels_deep() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        ring.merge_meta(
            rid,
            json::parse(r#"{"timing":{"headersMs":12}}"#).unwrap(),
            30,
        );
        ring.merge_meta(rid, json::parse(r#"{"timing":{"bodyMs":20}}"#).unwrap(), 30);
        let seq = summary(&mut ring, Some(rid));
        let t = detail(&ring, seq).unwrap();
        let t = t.get("timing").unwrap();
        assert_eq!(t.get("headersMs").and_then(Json::as_f64), Some(12.0));
        assert_eq!(t.get("bodyMs").and_then(Json::as_f64), Some(20.0));
    }

    #[test]
    fn a_huge_meta_update_is_refused_but_small_ones_still_land() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        let big = format!("{{\"request\":{{\"x\":\"{}\"}}}}", "y".repeat(META_CAP));
        ring.merge_meta(rid, json::parse(&big).unwrap(), big.len());
        ring.merge_meta(
            rid,
            json::parse(r#"{"timing":{"headersMs":3}}"#).unwrap(),
            30,
        );
        let seq = summary(&mut ring, Some(rid));
        let d = detail(&ring, seq).unwrap();
        assert_eq!(d.get("metaTruncated").and_then(Json::as_bool), Some(true));
        assert!(d.get("request").and_then(|r| r.get("x")).is_none());
        assert_eq!(
            d.get("timing")
                .and_then(|t| t.get("headersMs"))
                .and_then(Json::as_f64),
            Some(3.0)
        );
    }

    #[test]
    fn bodies_stay_inside_the_budget_oldest_evicted_first() {
        let mut ring = Ring::new();
        let mut seqs = Vec::new();
        // 60 bodies at the cap = 15 MiB > the 12 MiB budget.
        for _ in 0..60 {
            let rid = begun(&mut ring, "fetch");
            seqs.push(summary(&mut ring, Some(rid)));
            ring.attach_body(
                rid,
                Which::Res,
                body(vec![b'a'; BODY_CAP], r#"{"mime":"text/plain"}"#),
            );
            assert!(ring.held <= BODY_BUDGET, "held {} > budget", ring.held);
        }
        assert_eq!(ring.held, (BODY_BUDGET / BODY_CAP) * BODY_CAP);
        assert_eq!(ring.evicted, 60 - (BODY_BUDGET / BODY_CAP) as u64);
        let oldest = detail(&ring, seqs[0]).unwrap();
        let b = oldest.get("response").and_then(|r| r.get("body")).unwrap();
        assert_eq!(b.get("evicted").and_then(Json::as_bool), Some(true));
        assert!(b.get("data").is_none());
        let newest = detail(&ring, *seqs.last().unwrap()).unwrap();
        let b = newest.get("response").and_then(|r| r.get("body")).unwrap();
        assert_eq!(
            b.get("stored").and_then(Json::as_f64),
            Some(BODY_CAP as f64)
        );
    }

    #[test]
    fn an_arriving_body_moves_its_row_and_its_preview() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        let seq = summary(&mut ring, Some(rid));
        ring.attach_body(rid, Which::Res, body(vec![], r#"{"complete":false}"#));
        let news = |seen, over, error: Option<&str>| Arrival {
            seen,
            ms: seen as f64,
            over,
            error: error.map(Into::into),
        };
        let row = |ring: &Ring| json::parse(&ring.entries.back().unwrap().1).unwrap();
        let number = |j: &Json, key: &str| j.get(key).and_then(Json::as_f64);
        ring.pending.clear();
        ring.refresh(Some(1000.0));
        assert!(ring.pending.is_empty());

        ring.arrived(rid, b"abc", news(3, false, None));
        ring.refresh(Some(1000.0));
        ring.arrived(rid, b"def", news(6, false, None));
        ring.refresh(Some(1001.0));
        assert_eq!(number(&row(&ring), "received"), Some(3.0));
        ring.refresh(Some(1000.0 + ROW_EVERY_MS));
        assert_eq!(number(&row(&ring), "received"), Some(6.0));
        assert_eq!(ring.pending.len(), 1);

        let rest = vec![b'x'; BODY_CAP];
        ring.arrived(rid, &rest, news(6 + BODY_CAP, true, None));
        ring.refresh(Some(1001.0));
        assert_eq!(number(&row(&ring), "ms"), Some((6 + BODY_CAP) as f64));
        assert_eq!((ring.held, ring.entries.len()), (BODY_CAP, 1));
        let shown = detail(&ring, seq).unwrap();
        let res = shown.get("response").and_then(|r| r.get("body")).unwrap();
        assert_eq!(number(res, "total"), Some((6 + BODY_CAP) as f64));
        assert_eq!(res.get("truncated").and_then(Json::as_bool), Some(true));

        ring.arrived(rid, &[], news(7, true, Some("cut")));
        ring.refresh(None);
        assert_eq!(row(&ring).get("error").and_then(Json::as_str), Some("cut"));
    }

    #[test]
    fn a_record_leaves_with_the_last_row_that_names_it() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "fetch");
        summary(&mut ring, Some(rid));
        ring.attach_body(rid, Which::Res, body(vec![1; 1000], "{}"));
        assert_eq!(ring.held, 1000);
        for _ in 0..CAPACITY {
            summary(&mut ring, None);
        }
        assert!(ring.records.is_empty());
        assert_eq!(ring.held, 0);
        assert!(ring.by_seq.is_empty());
    }

    #[test]
    fn requests_that_never_finish_are_capped() {
        let mut ring = Ring::new();
        for _ in 0..(OPEN_CAP + 20) {
            begun(&mut ring, "fetch");
        }
        assert_eq!(ring.records.len(), OPEN_CAP);
    }

    #[test]
    fn a_socket_is_counted_across_its_rows() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "ws");
        let first = summary(&mut ring, Some(rid));
        for (sent, text) in [(true, "0123456789"), (false, "seven b"), (false, "abc")] {
            ring.frame(rid, frame(sent, text.into()));
        }
        let last = summary(&mut ring, Some(rid));
        for seq in [first, last] {
            let d = detail(&ring, seq).unwrap();
            let ws = d.get("ws").unwrap();
            assert_eq!(ws.get("sent").and_then(Json::as_f64), Some(1.0));
            assert_eq!(ws.get("received").and_then(Json::as_f64), Some(2.0));
            assert_eq!(ws.get("receivedBytes").and_then(Json::as_f64), Some(10.0));
            assert!(
                d.get("request").is_none(),
                "a socket has no request body slot"
            );
            assert_eq!(
                d.get("seqs").and_then(Json::as_arr).map(<[Json]>::len),
                Some(2)
            );
        }
    }

    fn frame(sent: bool, bytes: Vec<u8>) -> Frame {
        Frame {
            sent,
            at: 1.,
            size: bytes.len(),
            text: false,
            bytes,
            read: true,
        }
    }

    #[test]
    fn a_socket_keeps_its_newest_messages_within_bounds() {
        let mut ring = Ring::new();
        let rid = begun(&mut ring, "ws");
        let seq = summary(&mut ring, Some(rid));
        for i in 0..FRAMES_CAP + 10 {
            ring.frame(rid, frame(false, vec![i as u8]));
        }
        let all = ring.frames(seq, 0).unwrap();
        assert_eq!((all.dropped, all.frames.len()), (10, FRAMES_CAP));
        assert_eq!((all.frames[0].n, all.next), (11, FRAMES_CAP as u64 + 11));
        assert_eq!(ring.frames(seq, all.next - 2).unwrap().frames.len(), 2);
        assert!(ring.frames(seq, all.next).unwrap().frames.is_empty());

        for _ in 0..FRAMES_BUDGET / FRAME_CAP + 5 {
            ring.frame(rid, frame(true, vec![0; FRAME_CAP]));
        }
        assert!(ring.held <= FRAMES_BUDGET);
        assert_eq!(ring.held, ring.records[0].held());

        let mut late = frame(false, vec![]);
        (late.size, late.read) = (3, false);
        let n = ring.frame(rid, late).unwrap();
        assert!(ring.frames(seq, n).unwrap().frames[0].body.is_none());
        ring.fill_frame(rid, n, b"abc".to_vec(), true);
        let read = ring.frames(seq, n).unwrap().frames.remove(0).body.unwrap();
        assert_eq!(read.data.as_deref(), Some("abc"));
        // Its number is long gone by the time a slow Blob has been read.
        ring.fill_frame(rid, 1, b"abc".to_vec(), true);
        assert_eq!(ring.held, ring.records[0].held());

        for _ in 0..2 * BODY_BUDGET / BODY_CAP {
            let rid = begun(&mut ring, "fetch");
            summary(&mut ring, Some(rid));
            ring.attach_body(rid, Which::Res, body(vec![b'a'; BODY_CAP], "{}"));
        }
        assert!(ring.held <= BODY_BUDGET);
        assert_eq!(
            ring.held,
            ring.records.iter().map(Record::held).sum::<usize>()
        );
    }

    #[test]
    fn binary_media_types_are_base64_even_when_they_decode() {
        assert_eq!(encode(b"abc", "application/ion", false).0, "base64");
        assert_eq!(encode(&[0xe0, 0x01, 0x00, 0xea], "", false).0, "base64");
        assert_eq!(
            encode(b"{\"a\":1}", "application/json; charset=utf-8", false).0,
            "utf8"
        );
        assert_eq!(encode(b"plain words", "", false).0, "utf8");
        assert_eq!(encode(b"a\x00b", "", false).0, "base64");
        // A cut through a multi-byte character keeps the text, minus the tail.
        let cut = &"hé".as_bytes()[..2];
        assert_eq!(encode(cut, "text/plain", false), ("utf8", "h".to_string()));
        assert_eq!(encode(b"\x01\x02", "", true).0, "utf8");
    }

    #[test]
    fn strings_are_capped_on_a_character_boundary() {
        let s = "é".repeat(BODY_CAP); // 2 bytes each
        let (b, cut) = cap_string(s);
        assert!(cut);
        assert!(b.len() <= BODY_CAP);
        assert!(std::str::from_utf8(&b).is_ok());
        assert_eq!(cap_string("short".into()), (b"short".to_vec(), false));
    }

    fn cookie(name: &str, value: &str, path: &str, creation: i64) -> cookies::Cookie {
        cookies::Cookie {
            name: name.into(),
            value: value.into(),
            domain: "argon.test".into(),
            path: path.into(),
            host_only: true,
            secure: true,
            http_only: true,
            same_site: cookies::SameSite::None,
            expires: Some(1_445_412_480),
            creation,
            last_access: creation,
        }
    }

    #[test]
    fn the_cookie_header_is_longest_path_then_oldest() {
        let jar = vec![
            cookie("a", "1", "/", 2),
            cookie("b", "2", "/api", 3),
            cookie("c", "3", "/", 1),
        ];
        assert_eq!(cookie_header(&jar).as_deref(), Some("b=2; c=3; a=1"));
        assert_eq!(cookie_header(&[]), None);
    }

    #[test]
    fn set_cookie_is_reconstructed_from_what_the_jar_changed() {
        let before: Vec<Print> = [
            cookie("keep", "1", "/", 1),
            cookie("rot", "old", "/", 2),
            cookie("gone", "x", "/", 3),
        ]
        .iter()
        .map(print)
        .collect();
        let after = vec![
            cookie("keep", "1", "/", 1),
            cookie("rot", "new", "/", 2),
            cookie("fresh", "y", "/", 4),
        ];
        let lines = set_cookie_diff(&before, &after);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].starts_with("rot=new; Path=/; Expires=Wed, 21 Oct 2015 07:28:00 GMT; Secure; HttpOnly; SameSite=None"), "{lines:?}");
        assert!(lines[1].starts_with("fresh=y;"), "{lines:?}");
        assert!(
            lines[2].starts_with("gone=;") && lines[2].contains("deleted"),
            "{lines:?}"
        );
    }

    #[test]
    fn http_dates() {
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(http_date(1_445_412_480), "Wed, 21 Oct 2015 07:28:00 GMT");
        assert_eq!(http_date(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
    }

    #[test]
    fn splice_seq_keeps_the_object_flat() {
        assert_eq!(splice_seq("{\"a\":1}", 7, ""), "{\"seq\":7,\"a\":1}");
        assert_eq!(splice_seq("{}", 2, ""), "{\"seq\":2}");
        assert_eq!(
            splice_seq("{\"a\":1}", 3, "\"conn\":9"),
            "{\"seq\":3,\"conn\":9,\"a\":1}"
        );
        assert_eq!(splice_seq("{}", 4, "\"conn\":9"), "{\"seq\":4,\"conn\":9}");
        assert_eq!(rid_of("{\"rid\":4,\"x\":1}"), Some(4));
        assert_eq!(rid_of("{\"x\":1}"), None);
    }
}
