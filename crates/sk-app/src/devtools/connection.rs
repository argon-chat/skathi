use super::{err, json, REPLY_TIMEOUT};
use crate::json::Json;
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[derive(Clone)]
pub(super) struct Destination(Arc<Output>, Tag, Arc<HandedOver>);

/// The context and the pause a command led to, and the command: its client was told of that instead
/// of the result.
type HandedOver = OnceLock<(String, u64, &'static str)>;

#[derive(Clone, PartialEq)]
pub(super) enum Tag {
    Id(String),
    Ordered(u64),
}

impl Destination {
    #[cfg(test)]
    pub fn unread() -> Self {
        Self(Arc::default(), Tag::Ordered(0), Arc::default())
    }
    pub fn send(&self, text: String) {
        match self.2.get() {
            Some((context, pause, command)) => {
                super::debugger::finished(context, *pause, command, &text)
            }
            None => self.reply(text),
        }
    }
    /// The answer may take as long as it likes: the connection does not count as stalled for it.
    pub fn open_ended(&self) {
        self.0.queue.lock().unwrap().open_ended.push(self.1.clone());
    }
    fn reply(&self, text: String) {
        self.0.queue.lock().unwrap().reply(&self.1, text);
        self.0.changed.notify_all();
    }
    /// Answers with `text` now, once: what `send` gets later goes to the `debug` stream.
    #[cfg(sk_debugger)]
    pub fn hand_over(
        &self,
        context: &str,
        pause: u64,
        command: &'static str,
        text: impl FnOnce(u64) -> String,
    ) {
        if self.2.set((context.into(), pause, command)).is_ok() {
            self.reply(text(pause));
        }
    }
}

#[derive(Default)]
struct Queue {
    ready: VecDeque<String>,
    waiting: BTreeMap<u64, String>,
    next: u64,
    events: VecDeque<String>,
    outstanding: usize,
    /// Of the outstanding, those that wait for the app: [`Destination::open_ended`].
    open_ended: Vec<Tag>,
    eof: bool,
    failed: bool,
}

impl Queue {
    /// Whether a reply is owed that is neither open-ended nor held back by one before it. A full queue
    /// owes them all, as nothing more is read until one comes.
    fn stalled(&self) -> bool {
        let patient = match self.eof || self.full() {
            true => 0,
            false => self.open_ended.len() + self.waiting.len(),
        };
        self.ready.is_empty() && self.outstanding > patient
    }
    fn full(&self) -> bool {
        self.outstanding >= 128
    }
    fn reply(&mut self, tag: &Tag, mut text: String) {
        self.open_ended.retain(|open| open != tag);
        match tag {
            Tag::Id(id) => {
                text.insert_str(1, &format!("\"id\":{id},"));
                self.ready.push_back(text);
            }
            Tag::Ordered(n) => {
                self.waiting.insert(*n, text);
                while let Some(text) = self.waiting.remove(&self.next) {
                    self.ready.push_back(text);
                    self.next += 1;
                }
            }
        }
    }

    fn event(&mut self, text: String) {
        if self.events.len() >= MAX_QUEUED {
            self.events.clear();
            self.events.push_back(r#"{"event":"resync"}"#.into());
        } else {
            self.events.push_back(text);
        }
    }
}

#[derive(Default)]
pub(super) struct Output {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Output {
    #[cfg(test)]
    pub(super) fn take_event(&self) -> serde_json::Value {
        serde_json::from_str(&self.queue.lock().unwrap().events.pop_front().unwrap()).unwrap()
    }

    pub fn event(&self, text: String) {
        self.queue.lock().unwrap().event(text);
        self.changed.notify_all();
    }

    fn write(&self, stream: &mut TcpStream) -> std::io::Result<()> {
        let mut q = self.queue.lock().unwrap();
        loop {
            let line = if let Some(text) = q.ready.pop_front() {
                q.outstanding -= 1;
                self.changed.notify_all();
                text
            } else if q.eof && q.outstanding == 0 {
                break;
            } else if let Some(event) = q.events.pop_front() {
                event
            } else {
                let (next, timeout) = self.changed.wait_timeout(q, REPLY_TIMEOUT).unwrap();
                q = next;
                if timeout.timed_out() && q.stalled() {
                    break;
                }
                continue;
            };
            drop(q);
            stream.write_all(line.as_bytes())?;
            stream.write_all(b"\n")?;
            q = self.queue.lock().unwrap();
        }
        Ok(())
    }
}

pub(super) fn serve(socket: TcpStream) {
    let Ok(mut stream) = socket.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let output = Arc::new(Output::default());
    let writer = output.clone();
    let _ = stream.set_write_timeout(Some(REPLY_TIMEOUT));
    let _ = stream.set_nodelay(true);
    if std::thread::Builder::new()
        .name("sk-devtools-tx".into())
        .spawn(move || {
            let _ = writer.write(&mut stream);
            writer.queue.lock().unwrap().failed = true;
            writer.changed.notify_all();
            let _ = stream.shutdown(Shutdown::Both);
        })
        .is_err()
    {
        return;
    }
    let connection = Arc::new(());
    let mut next = 0;
    let mut subscription = None;
    loop {
        if !line.trim().is_empty() {
            {
                let mut q = output
                    .changed
                    .wait_while(output.queue.lock().unwrap(), |q| !q.failed && q.full())
                    .unwrap();
                if q.failed {
                    break;
                }
                q.outstanding += 1;
            }
            let req = json::parse(&line);
            let tag = match req.as_ref().and_then(|r| r.get("id")) {
                Some(id) => Tag::Id(id.to_json()),
                None => {
                    next += 1;
                    Tag::Ordered(next - 1)
                }
            };
            let reply = Destination(output.clone(), tag, Arc::default());
            let generation = super::ACCEPT_GEN.load(std::sync::atomic::Ordering::SeqCst);
            match super::authenticate(req) {
                Err(message) => reply.send(err(message)),
                Ok(req) if req.get("sub").is_some() => {
                    let result = subscribe(
                        &mut subscription,
                        reader.get_ref(),
                        &output,
                        &req,
                        generation,
                    );
                    reply.send(result.map_or_else(err, super::ok));
                }
                Ok(req) => super::dispatch(req, generation, Arc::downgrade(&connection), reply),
            }
        }
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
    }
    if let Some(id) = subscription {
        drop_sub(id);
        #[cfg(not(feature = "mini"))]
        let gone = Arc::downgrade(&connection);
        drop(connection);
        #[cfg(not(feature = "mini"))]
        super::heap::inspector_gone(&gone);
    } else {
        drop(connection);
    }
    super::conditions::release();
    super::debugger::connection_ended();
    super::signal_reads();
    output.queue.lock().unwrap().eof = true;
    output.changed.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_bypass_the_ordered_lane() {
        let mut q = Queue::default();
        q.reply(&Tag::Ordered(1), "second".into());
        q.reply(&Tag::Id("17".into()), r#"{"ok":true}"#.into());
        q.reply(&Tag::Id(r#""x""#.into()), r#"{"ok":false}"#.into());
        q.reply(&Tag::Ordered(0), "first".into());
        assert_eq!(
            q.ready,
            [
                r#"{"id":17,"ok":true}"#,
                r#"{"id":"x","ok":false}"#,
                "first",
                "second"
            ]
        );
    }

    #[test]
    fn an_open_ended_reply_does_not_stall_what_waits_behind_it() {
        let mut q = Queue {
            outstanding: 2,
            open_ended: vec![Tag::Ordered(0)],
            ..Default::default()
        };
        assert!(q.stalled(), "the second is owed");
        q.reply(&Tag::Ordered(1), "second".into());
        assert!(!q.stalled());
        q.eof = true;
        assert!(q.stalled(), "nobody waits for the first");
    }

    #[test]
    fn a_queue_full_of_open_ended_replies_stalls() {
        let mut q = Queue::default();
        while !q.full() {
            assert!(!q.stalled());
            q.open_ended.push(Tag::Id(q.outstanding.to_string()));
            q.outstanding += 1;
        }
        assert!(q.stalled());
    }

    #[test]
    fn resync_replaces_only_events() {
        let mut q = Queue::default();
        q.reply(&Tag::Ordered(0), "reply".into());
        for _ in 0..=MAX_QUEUED {
            q.event("event".into());
        }
        assert_eq!(q.events, [r#"{"event":"resync"}"#]);
        assert_eq!(q.ready, ["reply"]);
    }
}

/// How often a frame-time sample is pushed.
const PERF_EVERY_MS: u64 = 250;

const MAX_QUEUED: usize = 512;

const WANT_LOGS: u32 = 1;
const WANT_PERF: u32 = 2;
const WANT_TREE: u32 = 4;
const WANT_NET: u32 = 8;
const WANT_STATUS: u32 = 16;
const WANT_PICK: u32 = 32;
const WANT_WINDOWS: u32 = 64;
const WANT_ISSUES: u32 = 128;
const WANT_COMPONENTS: u32 = 256;
const WANT_DEBUG: u32 = 512;

struct Sub {
    id: u64,
    output: Arc<Output>,
    tree: super::diff::Subscription,
    windows: String,
    status: Option<String>,
    issues: Option<u64>,
    /// The log sequence this socket has been sent up to.
    cursor: u64,
    want: u32,
    /// Shuts down both socket halves when devtools revoke this subscription.
    socket: TcpStream,
}

fn subscribe(
    id: &mut Option<u64>,
    socket: &TcpStream,
    out: &Arc<Output>,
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
            Some("issues") => WANT_ISSUES,
            Some("components") => WANT_COMPONENTS,
            Some("debug") => match super::debugger::why_not() {
                None => WANT_DEBUG,
                Some(why) => return Err(why.to_string()),
            },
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
            output: out.clone(),
            socket: socket.try_clone().map_err(|e| e.to_string())?,
            cursor: req.get("since").and_then(Json::as_f64).unwrap_or_default() as u64,
            want,
            tree: super::diff::Subscription::new(req.get("depth").and_then(Json::as_f64)),
            windows: String::new(),
            status: None,
            issues: None,
        });
    }
    #[cfg(sk_debugger)]
    if want & WANT_DEBUG != 0 {
        for event in super::debugger::state_events() {
            out.event(debug_text(&event));
        }
    }
    drop(subs);
    super::signal_reads();
    Ok(serde_json::json!({"proto":sk_devtools_proto::PROTO,"features":super::features()}))
}

pub(super) fn pick(phase: &str, picker: impl FnOnce() -> sk_devtools_proto::reply::Picker) {
    let subs = SUBS.lock().unwrap();
    if subs.iter().any(|s| s.want & WANT_PICK != 0) {
        let mut event = serde_json::to_value(picker()).unwrap();
        event["event"] = "pick".into();
        event["phase"] = phase.into();
        let text = event.to_string();
        for sub in subs.iter().filter(|s| s.want & WANT_PICK != 0) {
            sub.output.event(text.clone());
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
            sub.output.event(event.clone());
            sub.windows.clone_from(&event);
        }
    }
}

static SUBS: Mutex<Vec<Sub>> = Mutex::new(Vec::new());

#[cfg(sk_debugger)]
fn debug_text(event: &sk_devtools_proto::debug::Event) -> String {
    let text = sk_devtools_proto::to_wire(event);
    format!("{{\"event\":\"debug\",{}", &text[1..])
}

#[cfg(sk_debugger)]
pub(super) fn wants_debug() -> bool {
    SUBS.lock()
        .is_ok_and(|subs| subs.iter().any(|s| s.want & WANT_DEBUG != 0))
}

#[cfg(sk_debugger)]
pub(super) fn debug_event(event: impl FnOnce() -> Option<sk_devtools_proto::debug::Event>) {
    let Ok(mut subs) = SUBS.lock() else { return };
    if subs.iter().any(|s| s.want & WANT_DEBUG != 0)
        && let Some(event) = event()
    {
        broadcast(&mut subs, WANT_DEBUG, &debug_text(&event));
    }
}

pub(super) fn wants_components() -> bool {
    SUBS.lock()
        .is_ok_and(|subs| subs.iter().any(|s| s.want & WANT_COMPONENTS != 0))
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn session_matches(enabled: bool, requested: u64, current: u64) -> bool {
    enabled && requested == current
}

fn drop_sub(id: u64) {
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
    for subscriber in subscribers {
        let _ = subscriber.socket.shutdown(std::net::Shutdown::Both);
    }
}

thread_local! {
    static LAST_PERF: std::cell::Cell<Option<std::time::Instant>> =
        const { std::cell::Cell::new(None) };
    static TREE_SEEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(serde::Serialize)]
struct LogPush {
    event: &'static str,
    entries: Vec<sk_devtools_proto::reply::LogEntry>,
    next: u64,
    dropped: u64,
}

/// Publishes committed changes on the foreground thread.
pub fn broadcast_frame() {
    let Ok(mut subs) = SUBS.lock() else { return };
    let rev = sk_tree::tree_revision();
    let subscribed = subs.iter().any(|s| s.want & WANT_TREE != 0);
    let changes = sk_tree::devtools::changes(subscribed, rev);
    let watching = subs.iter().any(|s| s.want & WANT_COMPONENTS != 0);
    if subs.is_empty() {
        return;
    }
    if watching {
        let moved = TREE_SEEN.with(|seen| seen.replace(rev) != rev);
        if super::components::take_changed() || moved {
            broadcast(&mut subs, WANT_COMPONENTS, r#"{"event":"components"}"#);
        }
    }
    for sub in subs.iter_mut().filter(|s| s.want & WANT_TREE != 0) {
        sub.tree.publish(&sub.output, rev, changes.as_deref());
    }
    broadcast_records(&mut subs);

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

/// What a paused app still has to tell: nothing of its tree or its frames.
#[cfg(sk_debugger)]
pub(super) fn broadcast_paused() {
    if let Ok(mut subs) = SUBS.lock()
        && !subs.is_empty()
    {
        broadcast_records(&mut subs);
    }
}

fn broadcast_records(subs: &mut [Sub]) {
    if subs.iter().any(|s| s.want & WANT_ISSUES != 0) {
        let revision = super::issues::revision();
        for sub in subs.iter_mut().filter(|s| s.want & WANT_ISSUES != 0) {
            if sub.issues != Some(revision) {
                sub.issues = Some(revision);
                sub.output
                    .event(format!("{{\"event\":\"issues\",\"revision\":{revision}}}"));
            }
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
                let mine: Vec<_> = entries
                    .iter()
                    .filter(|e| e.seq >= sub.cursor)
                    .map(super::console::entry)
                    .collect();
                if mine.is_empty() {
                    continue;
                }
                sub.cursor = next;
                sub.output.event(sk_devtools_proto::to_wire(&LogPush {
                    event: "logs",
                    entries: mine,
                    next,
                    dropped,
                }));
            }
        }
    }

    if let Some(status) = sk_tree::log::status() {
        for sub in subs.iter_mut().filter(|s| s.want & WANT_STATUS != 0) {
            if sub.status.as_ref() != Some(&status) {
                sub.output.event(
                    Json::obj(vec![
                        ("event", Json::s("status")),
                        ("text", Json::s(&status)),
                    ])
                    .to_json(),
                );
                sub.status = Some(status.clone());
            }
        }
    }

    // A push without rows says that a socket has new messages.
    let net = super::net::drain();
    if super::net::take_messages() || !net.is_empty() {
        #[derive(serde::Serialize)]
        struct NetPush {
            event: &'static str,
            entries: Vec<sk_devtools_proto::network::Entry>,
            pool: sk_devtools_proto::network::Pool,
        }
        let push = NetPush {
            event: "net",
            entries: net.iter().map(|raw| super::net::entry(raw)).collect(),
            pool: super::net::pool_json(),
        };
        broadcast(subs, WANT_NET, &sk_devtools_proto::to_wire(&push));
    }
}

fn broadcast(subs: &mut [Sub], want: u32, text: &str) {
    for sub in subs.iter() {
        if sub.want & want != 0 {
            sub.output.event(text.to_owned());
        }
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    #[test]
    fn handshake_cannot_survive_disable_or_reenabled_generation() {
        assert!(session_matches(true, 4, 4));
        assert!(!session_matches(false, 4, 4));
        assert!(!session_matches(true, 4, 5));
        assert!(!session_matches(false, 4, 5));
    }
}
