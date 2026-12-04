//! The thread that sends the outbox: oldest first, one at a time, through redjs's HTTP stack, with
//! backoff after a failure and nothing of a held category until its hold ends.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use sk_runtime::redjs::webapi::cookies::Credentials;
use sk_runtime::redjs::webapi::http as net;

use super::outbox::{self, Entry, Outcome, Store};
use super::{now_ms, HostEvent};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_RECHECK: Duration = Duration::from_secs(5 * 60);

struct State {
    holds: HashMap<String, u64>,
    retry_at: Option<Instant>,
    failures: u32,
    /// The last look found nothing it could send now: the queue is empty, held, backing off, or
    /// the user said no.
    idle: bool,
    /// Something changed since the last look.
    dirty: bool,
}

struct Sender {
    store: Store,
    state: Mutex<State>,
    changed: Condvar,
}

static SENDER: OnceLock<Sender> = OnceLock::new();

impl Sender {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn poke(&self, f: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        f(&mut state);
        state.dirty = true;
        state.idle = false;
        self.changed.notify_all();
    }
}

pub(super) fn start(dir: PathBuf) {
    let sender = Sender {
        store: Store::new(dir, outbox::LIMITS),
        state: Mutex::new(State {
            holds: HashMap::new(),
            retry_at: None,
            failures: 0,
            idle: false,
            dirty: true,
        }),
        changed: Condvar::new(),
    };
    if SENDER.set(sender).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("sk-diagnostics-outbox".into())
        .spawn(run);
    if let Err(e) = spawned {
        eprintln!("[diagnostics] the outbox sender could not start: {e}");
    }
}

pub(super) fn enqueue(entry: &Entry) -> std::io::Result<()> {
    let Some(sender) = SENDER.get() else {
        return Err(std::io::Error::other("the app has no data folder"));
    };
    sender.store.write(entry, now_ms())?;
    sender.poke(|_| {});
    Ok(())
}

pub(super) fn hold(category: &str, until: u64) {
    if let Some(sender) = SENDER.get() {
        sender.poke(|s| {
            s.holds.insert(category.to_string(), until);
        });
    }
}

pub(super) fn allow(allowed: bool) {
    if let Some(sender) = SENDER.get() {
        if !allowed {
            sender.store.clear();
        }
        sender.poke(|_| {});
    }
}

/// Waits until nothing is sendable now, up to `timeout`.
pub(super) fn flush(timeout: Duration) -> bool {
    let Some(sender) = SENDER.get() else {
        return true;
    };
    let deadline = Instant::now() + timeout;
    let mut state = sender.lock();
    loop {
        if state.idle && !state.dirty {
            return true;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        state = sender
            .changed
            .wait_timeout(state, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

fn run() {
    let sender = SENDER.get().expect("started");
    // Entries this pass could not claim; another process may hold them, or the folder refuses.
    let mut skipped = HashSet::new();
    loop {
        let (retry_at, holds) = {
            let mut state = sender.lock();
            state.dirty = false;
            (state.retry_at, state.holds.clone())
        };
        let mut wait = IDLE_RECHECK;
        let backing_off = retry_at.and_then(|at| at.checked_duration_since(Instant::now()));
        if let Some(left) = backing_off.filter(|d| !d.is_zero()) {
            wait = left;
        } else if super::consent() {
            let now = now_ms();
            let pending = sender.store.pending(now);
            let free = |category: &str| holds.get(category).is_none_or(|&until| until <= now);
            if let Some(next) = pending
                .iter()
                .find(|p| free(&p.category) && !skipped.contains(&p.name))
            {
                sender.lock().idle = false;
                if !send_one(sender, &next.name, &next.category) {
                    skipped.insert(next.name.clone());
                }
                continue;
            }
            let held = pending
                .iter()
                .filter_map(|p| holds.get(&p.category))
                .filter(|&&until| until > now)
                .map(|&until| Duration::from_millis(until - now))
                .min();
            if let Some(held) = held {
                wait = held.clamp(Duration::from_millis(10), IDLE_RECHECK);
            }
        }
        skipped.clear();
        let mut state = sender.lock();
        if state.dirty {
            continue;
        }
        state.idle = true;
        sender.changed.notify_all();
        drop(
            sender
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(|e| e.into_inner()),
        );
    }
}

/// `false` when the entry could not be claimed.
fn send_one(sender: &Sender, name: &str, category: &str) -> bool {
    let now = now_ms();
    let Some(claimed) = sender.store.claim(name, now) else {
        return false;
    };
    let entry = match claimed.read(category) {
        Ok(entry) => entry,
        Err(e) => {
            eprintln!("[diagnostics] dropped an outbox entry: {e}");
            claimed.finish();
            return true;
        }
    };
    let (status, headers) = send(&entry, now);
    super::push(HostEvent::Outbox {
        timestamp: now_ms(),
        category: entry.category.clone(),
        status,
        headers: headers.clone(),
    });
    let retry_after = headers
        .iter()
        .find(|(k, _)| k == "retry-after")
        .map(|(_, v)| v.as_str());
    let outcome = outbox::outcome(status, retry_after, now_ms());
    // The user may have said no while it was on the way.
    if !super::consent() {
        claimed.finish();
        return true;
    }
    let mut state = sender.lock();
    match outcome {
        Outcome::Done => {
            claimed.finish();
            state.failures = 0;
        }
        Outcome::Retry(after) => {
            claimed.release();
            state.failures = state.failures.saturating_add(1);
            let delay = outbox::backoff(state.failures).max(after.unwrap_or_default());
            state.retry_at = Instant::now().checked_add(delay);
        }
    }
    true
}

fn send(entry: &Entry, now: u64) -> (u16, Vec<(String, String)>) {
    let body = if entry.rewrite_sent_at {
        outbox::rewrite_sent_at(&entry.body, &outbox::rfc3339(now))
    } else {
        None
    };
    let request = net::Request {
        method: "POST".into(),
        url: entry.url.clone(),
        headers: entry.headers.clone(),
        body: Some(body.unwrap_or_else(|| entry.body.clone())),
        redirect: net::Redirect::Follow,
        credentials: Credentials::Omit,
        connect_timeout: CONNECT_TIMEOUT,
        io_timeout: IO_TIMEOUT,
        observer: None,
        cache: net::cache::CacheMode::NoStore,
    };
    match net::send(&request, &net::Cancel::new()) {
        Ok(response) => (
            response.status,
            response
                .headers
                .into_iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v))
                .collect(),
        ),
        Err(_) => (0, Vec::new()),
    }
}
