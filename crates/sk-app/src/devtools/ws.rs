//! Shared DevTools event streams and WebSocket framing.

use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use sk_runtime::redjs::webapi::websocket::{accept_key, OP_CLOSE, OP_PING, OP_PONG, OP_TEXT};

use crate::json::{self, Json, Raw};

/// How often a frame-time sample is pushed.
const PERF_EVERY_MS: u64 = 250;

/// A socket past this many queued messages has a wedged peer and is dropped.
pub(super) const MAX_QUEUED: usize = 512;

const WANT_LOGS: u32 = 1;
const WANT_PERF: u32 = 2;
const WANT_TREE: u32 = 4;
const WANT_NET: u32 = 8;
const WANT_STATUS: u32 = 16;
const WANT_PICK: u32 = 32;
const WANT_WINDOWS: u32 = 64;
const WANT_ALL: u32 = WANT_LOGS | WANT_PERF | WANT_TREE | WANT_NET | WANT_STATUS;

struct Sub {
    id: u64,
    sink: Sink,
    tree: super::diff::Subscription,
    windows: String,
    status: Option<String>,
    /// The log sequence this socket has been sent up to.
    cursor: u64,
    want: u32,
    /// Shuts down both socket halves when devtools revoke this subscription.
    socket: TcpStream,
}

enum Sink {
    WebSocket(Sender<Vec<u8>>, Arc<AtomicUsize>),
    Line(Arc<super::connection::Output>),
}

impl Sub {
    fn send(&self, text: &str) {
        match &self.sink {
            Sink::WebSocket(tx, queued) => {
                queue(tx, queued, encode(OP_TEXT, text.as_bytes()));
            }
            Sink::Line(output) => {
                let message = match text.strip_prefix("{\"t\":") {
                    Some(payload) => format!("{{\"event\":{payload}"),
                    None => text.to_owned(),
                };
                output.event(message);
            }
        }
    }
}

pub(super) fn subscribe(
    id: &mut Option<u64>,
    socket: &TcpStream,
    out: &Arc<super::connection::Output>,
    req: &Json,
    generation: u64,
) -> Result<serde_json::Value, String> {
    let list = req
        .get("sub")
        .and_then(Json::as_arr)
        .ok_or("sub needs a list of streams")?;
    let mut want = 0;
    for name in list {
        want |= match name.as_str() {
            Some("logs") => WANT_LOGS,
            Some("perf") => WANT_PERF,
            Some("net") => WANT_NET,
            Some("pick") => WANT_PICK,
            Some("windows") => WANT_WINDOWS,
            Some("status") => WANT_STATUS,
            Some("tree") => WANT_TREE,
            _ => return Err(format!("unknown stream {}", name.to_json())),
        };
    }
    let mut subs = SUBS.lock().unwrap();
    if !session_matches(
        super::enabled(),
        generation,
        super::ACCEPT_GEN.load(Ordering::SeqCst),
    ) {
        return Err("this devtools session was revoked".into());
    }
    let key = *id.get_or_insert_with(|| NEXT_ID.fetch_add(1, Ordering::Relaxed));
    subs.retain(|s| s.id != key);
    if want != 0 {
        subs.push(Sub {
            id: key,
            sink: Sink::Line(out.clone()),
            socket: socket.try_clone().map_err(|e| e.to_string())?,
            cursor: req.get("since").and_then(Json::as_f64).unwrap_or_default() as u64,
            want,
            tree: super::diff::Subscription::new(req.get("depth").and_then(Json::as_f64)),
            windows: String::new(),
            status: None,
        });
    }
    drop(subs);
    super::signal_reads();
    Ok(serde_json::json!({"proto":sk_devtools_proto::PROTO,"features":sk_devtools_proto::FEATURES}))
}

pub(super) fn pick(phase: &str, picker: impl FnOnce() -> sk_devtools_proto::reply::Picker) {
    let subs = SUBS.lock().unwrap();
    if subs.iter().any(|s| s.want & WANT_PICK != 0) {
        let mut event = serde_json::to_value(picker()).unwrap();
        event["event"] = "pick".into();
        event["phase"] = phase.into();
        let text = event.to_string();
        for sub in subs.iter().filter(|s| s.want & WANT_PICK != 0) {
            sub.send(&text);
        }
    }
}

pub(super) fn windows(host: &mut super::Host<'_>) {
    if !SUBS
        .lock()
        .unwrap()
        .iter()
        .any(|s| s.want & WANT_WINDOWS != 0)
    {
        return;
    }
    let text = super::proto::to_wire(&super::windows_data(host, false));
    let event = format!("{{\"event\":\"windows\",{}", &text[1..]);
    for sub in SUBS
        .lock()
        .unwrap()
        .iter_mut()
        .filter(|s| s.want & WANT_WINDOWS != 0)
    {
        if sub.windows != event {
            sub.send(&event);
            sub.windows.clone_from(&event);
        }
    }
}

static SUBS: Mutex<Vec<Sub>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Serves the connection until it closes. The token is read from the query string (`/?token=…`):
/// a browser `WebSocket` cannot set a header.
pub fn serve(
    target: &str,
    headers: &[(String, String)],
    mut out: TcpStream,
    reader: BufReader<TcpStream>,
) {
    let generation = super::ACCEPT_GEN.load(Ordering::SeqCst);
    let header = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    };
    let key = header("sec-websocket-key");
    if key.is_empty() {
        let _ = out.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    if header("sec-websocket-version") != "13" {
        let _ = out.write_all(
            b"HTTP/1.1 426 Upgrade Required\r\nSec-WebSocket-Version: 13\r\n\
              Content-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    if !session_matches(
        super::enabled(),
        generation,
        super::ACCEPT_GEN.load(Ordering::SeqCst),
    ) || !token_ok(target)
    {
        // Not a 401: it is the same "bad or missing token" the other framings answer.
        let _ = out
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let accept = accept_key(key);
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if out.write_all(response.as_bytes()).is_err() {
        return;
    }
    let _ = out.flush();

    let (tx, rx): (Sender<Vec<u8>>, Receiver<Vec<u8>>) = mpsc::channel();
    let queued = Arc::new(AtomicUsize::new(0));
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let since = query_number(target, "since").unwrap_or(0.0) as u64;
    let socket = match out.try_clone() {
        Ok(socket) => socket,
        Err(_) => return,
    };
    {
        // Linearize admission with close_all: a handshake accepted before disable cannot register after its session was revoked.
        let mut subs = SUBS.lock().unwrap_or_else(|error| error.into_inner());
        if !session_matches(
            super::enabled(),
            generation,
            super::ACCEPT_GEN.load(Ordering::SeqCst),
        ) || !token_ok(target)
        {
            return;
        }
        subs.push(Sub {
            id,
            sink: Sink::WebSocket(tx.clone(), queued.clone()),
            tree: Default::default(),
            windows: String::new(),
            status: None,
            cursor: since,
            want: WANT_ALL,
            socket,
        });
    }

    // The writer owns the write half, so the main thread never does I/O: `broadcast` only queues.
    let writer_queued = queued.clone();
    let mut write_half = match out.try_clone() {
        Ok(w) => w,
        Err(_) => {
            drop_sub(id);
            return;
        }
    };
    let writer = std::thread::Builder::new()
        .name("sk-devtools-ws-tx".into())
        .spawn(move || {
            for frame in rx {
                writer_queued.fetch_sub(1, Ordering::Relaxed);
                if write_half.write_all(&frame).is_err() {
                    break;
                }
                let _ = write_half.flush();
            }
            // Best-effort close; the peer may already be gone.
            let _ = write_half.write_all(&encode(OP_CLOSE, &1000u16.to_be_bytes()));
            let _ = write_half.shutdown(std::net::Shutdown::Both);
        })
        .ok();

    send_to(id, &hello());
    eprintln!("[devtools] websocket attached (#{id}) — pushing logs/perf/tree");

    read_loop(id, reader, &tx, &queued);

    drop_sub(id);
    if let Some(w) = writer {
        // Dropping every sender ends the writer's `for frame in rx`.
        drop(tx);
        let _ = w.join();
    }
}

fn token_ok(target: &str) -> bool {
    let Some(token) = query_string(target, "token") else {
        return false;
    };
    super::TOKEN
        .lock()
        .map(|expected| token_matches(&expected, &token))
        .unwrap_or(false)
}

fn token_matches(expected: &str, supplied: &str) -> bool {
    !expected.is_empty() && expected == supplied
}
fn session_matches(enabled: bool, requested: u64, current: u64) -> bool {
    enabled && requested == current
}

/// `/?token=abc&since=12` → the value of one parameter.
fn query_string(target: &str, name: &str) -> Option<String> {
    let (_, query) = target.split_once('?')?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == name {
            return Some(percent_decode(v));
        }
    }
    None
}

fn query_number(target: &str, name: &str) -> Option<f64> {
    query_string(target, name)?.parse().ok()
}

/// Only what a query string can legally contain; this is not a URL parser.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_loop(
    id: u64,
    mut reader: BufReader<TcpStream>,
    tx: &Sender<Vec<u8>>,
    queued: &Arc<AtomicUsize>,
) {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        // Decode everything already buffered first, so two pipelined frames in one packet are not stalled.
        loop {
            match parse_client_frame(&buf) {
                Err(e) => {
                    eprintln!("[devtools] websocket #{id}: {e}");
                    return;
                }
                Ok(None) => break,
                Ok(Some((opcode, payload, used))) => {
                    buf.drain(..used);
                    match opcode {
                        OP_CLOSE => return,
                        OP_PING => {
                            let _ = queue(tx, queued, encode(OP_PONG, &payload));
                        }
                        OP_PONG => {}
                        OP_TEXT => on_text(id, &String::from_utf8_lossy(&payload)),
                        // Binary frames are ignored, not fatal.
                        _ => {}
                    }
                }
            }
        }
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

fn on_text(id: u64, text: &str) {
    let Some(doc) = json::parse(text) else { return };
    let mut subs = SUBS.lock().unwrap();
    let Some(sub) = subs.iter_mut().find(|s| s.id == id) else {
        return;
    };
    if let Some(since) = doc.get("since").and_then(Json::as_f64) {
        sub.cursor = since.max(0.0) as u64;
    }
    if let Some(list) = doc.get("sub").and_then(Json::as_arr) {
        let mut want = 0;
        for item in list {
            want |= match item.as_str().unwrap_or("") {
                "logs" => WANT_LOGS,
                "perf" => WANT_PERF,
                "tree" => WANT_TREE,
                "net" => WANT_NET,
                "status" => WANT_STATUS,
                _ => 0,
            };
        }
        sub.want = want;
    }
}

/// `Ok(None)` = need more bytes. A client frame must be masked (RFC 6455): an unmasked one would
/// take payload bytes as the mask key.
fn parse_client_frame(buf: &[u8]) -> Result<Option<(u8, Vec<u8>, usize)>, String> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let (b0, b1) = (buf[0], buf[1]);
    if b0 & 0x70 != 0 {
        return Err("a reserved frame bit is set but no extension was negotiated".into());
    }
    let opcode = b0 & 0x0f;
    if b1 & 0x80 == 0 {
        return Err("the client sent an unmasked frame".into());
    }
    let (len, mut at) = match b1 & 0x7f {
        126 => {
            if buf.len() < 4 {
                return Ok(None);
            }
            (u16::from_be_bytes([buf[2], buf[3]]) as usize, 4usize)
        }
        127 => {
            if buf.len() < 10 {
                return Ok(None);
            }
            let n = u64::from_be_bytes([
                buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
            ]);
            // The only client sends a tiny subscription object; anything this large is a bug or an attack.
            if n > (1 << 20) {
                return Err(format!("a client frame of {n} bytes exceeds the 1 MiB cap"));
            }
            (n as usize, 10usize)
        }
        n => (n as usize, 2usize),
    };
    if buf.len() < at + 4 + len {
        return Ok(None);
    }
    let mask = [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]];
    at += 4;
    let mut payload = buf[at..at + len].to_vec();
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    Ok(Some((opcode, payload, at + len)))
}

/// One unmasked server frame. Always `fin`: nothing here fragments.
fn encode(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let n = payload.len();
    let mut out = Vec::with_capacity(n + 10);
    out.push(0x80 | opcode);
    if n < 126 {
        out.push(n as u8);
    } else if n <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(n as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn queue(tx: &Sender<Vec<u8>>, queued: &Arc<AtomicUsize>, frame: Vec<u8>) -> bool {
    if queued.load(Ordering::Relaxed) >= MAX_QUEUED {
        return false;
    }
    queued.fetch_add(1, Ordering::Relaxed);
    tx.send(frame).is_ok()
}

pub(super) fn drop_sub(id: u64) {
    if let Ok(mut subs) = SUBS.lock() {
        subs.retain(|s| s.id != id);
    }
}

/// For `appDevtools.disable()`: an attached inspector sees its feed close rather than go stale.
pub fn close_all() {
    let subscribers = {
        let mut subs = SUBS.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut *subs)
    };
    // serve/read_loop also retain senders, so dropping the registry does not disconnect the writer channel; shutdown wakes both blocked I/O halves.
    for subscriber in subscribers {
        let _ = subscriber.socket.shutdown(std::net::Shutdown::Both);
    }
}

fn send_to(id: u64, text: &str) {
    let Ok(subs) = SUBS.lock() else { return };
    if let Some(sub) = subs.iter().find(|s| s.id == id) {
        sub.send(text);
    }
}

fn hello() -> String {
    Json::obj(vec![
        ("t", Json::s("hello")),
        (
            "features",
            Json::arr(
                sk_devtools_proto::FEATURES
                    .iter()
                    .map(|s| Json::s(*s))
                    .collect(),
            ),
        ),
        ("proto", Json::n(sk_devtools_proto::PROTO)),
        ("pid", Json::n(std::process::id() as f64)),
        ("logCursor", Json::n(sk_tree::log::next_seq() as f64)),
        ("treeRev", Json::n(sk_tree::tree_revision() as f64)),
    ])
    .to_json()
}

thread_local! {
    static LAST_PERF: std::cell::Cell<Option<std::time::Instant>> =
        const { std::cell::Cell::new(None) };
    static LAST_TREE_REV: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Publishes committed changes on the foreground thread.
pub fn broadcast_frame() {
    let Ok(mut subs) = SUBS.lock() else { return };
    let rev = sk_tree::tree_revision();
    let subscribed = subs
        .iter()
        .any(|s| s.want & WANT_TREE != 0 && matches!(s.sink, Sink::Line(_)));
    let changes = sk_tree::devtools::changes(subscribed, rev);
    if subs.is_empty() {
        return;
    }
    for sub in subs.iter_mut().filter(|s| s.want & WANT_TREE != 0) {
        if let Sink::Line(out) = &sub.sink {
            sub.tree.publish(out, rev, changes.as_deref());
        }
    }

    // logs: one `since` over the oldest cursor, sliced per subscriber, so N sockets do not walk the ring N times.
    let want_logs = subs.iter().any(|s| s.want & WANT_LOGS != 0);
    if want_logs {
        let oldest = subs
            .iter()
            .filter(|s| s.want & WANT_LOGS != 0)
            .map(|s| s.cursor)
            .min()
            .unwrap_or(0);
        let (entries, dropped) = sk_tree::log::since(oldest);
        if !entries.is_empty() {
            let next = entries.last().map(|e| e.seq + 1).unwrap_or(oldest);
            for sub in subs.iter_mut() {
                if sub.want & WANT_LOGS == 0 {
                    continue;
                }
                let mine: Vec<&sk_tree::log::Entry> =
                    entries.iter().filter(|e| e.seq >= sub.cursor).collect();
                if mine.is_empty() {
                    continue;
                }
                let payload = Json::obj(vec![
                    ("t", Json::s("logs")),
                    (
                        "entries",
                        Json::arr(
                            mine.iter()
                                .map(|e| {
                                    Json::obj(vec![
                                        ("seq", Json::n(e.seq as f64)),
                                        ("at", Json::n(e.at_ms as f64)),
                                        ("source", Json::s(&e.source)),
                                        (
                                            "objects",
                                            e.objects.as_ref().map_or(Json::Null, |items| {
                                                Json::arr(
                                                    items
                                                        .iter()
                                                        .map(|n| Json::n(*n as f64))
                                                        .collect(),
                                                )
                                            }),
                                        ),
                                        ("kind", Json::s(e.kind)),
                                        ("text", Json::s(e.text.clone())),
                                        (
                                            "styles",
                                            match &e.styles {
                                                Some(runs) => Json::from(Raw(runs.clone())),
                                                None => Json::Null,
                                            },
                                        ),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                    ("next", Json::n(next as f64)),
                    ("dropped", Json::n(dropped as f64)),
                ])
                .to_json();
                sub.cursor = next;
                sub.send(&payload);
            }
        }
    }

    // The tree revision: a number, not a tree, so the client decides whether to spend the target's frame on a `tree` command.
    if LAST_TREE_REV.with(|c| c.replace(rev)) != rev {
        broadcast(
            &mut subs,
            WANT_TREE,
            &Json::obj(vec![("t", Json::s("tree")), ("rev", Json::n(rev as f64))]).to_json(),
        );
    }

    if let Some(status) = sk_tree::log::status() {
        for sub in subs.iter_mut().filter(|s| s.want & WANT_STATUS != 0) {
            if sub.status.as_ref() != Some(&status) {
                sub.send(
                    &Json::obj(vec![("t", Json::s("status")), ("text", Json::s(&status))])
                        .to_json(),
                );
                sub.status = Some(status.clone());
            }
        }
    }

    let net = super::net::drain();
    if !net.is_empty() {
        #[derive(serde::Serialize)]
        struct NetPush {
            t: &'static str,
            entries: Vec<sk_devtools_proto::network::Entry>,
            pool: sk_devtools_proto::network::Pool,
        }
        let push = NetPush {
            t: "net",
            entries: net.iter().map(|raw| super::net::entry(raw)).collect(),
            pool: super::net::pool_json(),
        };
        broadcast(&mut subs, WANT_NET, &sk_devtools_proto::to_wire(&push));
    }

    let now = std::time::Instant::now();
    let due = LAST_PERF.with(|c| match c.get() {
        Some(t) if now.duration_since(t).as_millis() < u128::from(PERF_EVERY_MS) => false,
        _ => {
            c.set(Some(now));
            true
        }
    });
    if due {
        broadcast(&mut subs, WANT_PERF, &super::perf_json());
    }
}

fn broadcast(subs: &mut [Sub], want: u32, text: &str) {
    for sub in subs.iter() {
        if sub.want & want != 0 && !(want == WANT_TREE && matches!(sub.sink, Sink::Line(_))) {
            sub.send(text);
        }
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    #[test]
    fn blank_token_is_never_authorization_even_after_disable() {
        assert!(!token_matches("", ""));
        assert!(!token_matches("live", ""));
        assert!(!token_matches("", "stale"));
        assert!(token_matches("live", "live"));
    }
    #[test]
    fn handshake_cannot_survive_disable_or_reenabled_generation() {
        assert!(session_matches(true, 4, 4));
        assert!(!session_matches(false, 4, 4));
        assert!(!session_matches(true, 4, 5));
        assert!(!session_matches(false, 4, 5));
    }
}
