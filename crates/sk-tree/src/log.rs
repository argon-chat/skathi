//! A bounded in-process log ring so the devtools `logs` command can read back what the host printed.
//! Off unless [`enable`] is called, so [`record`] is one relaxed atomic load. Output is teed here,
//! not moved: the terminal keeps showing exactly what it did. The ring belongs to the thread that called
//! [`enable`], the VM/gpui main thread; a line recorded on another thread (a worker's, say) waits in a
//! small queue until that thread next records or reads.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::ThreadId;
use std::time::Instant;

const CAPACITY: usize = 500;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SEQ: AtomicU64 = AtomicU64::new(0);
static HOME: OnceLock<ThreadId> = OnceLock::new();
static FOREIGN_WAITING: AtomicBool = AtomicBool::new(false);

struct Foreign {
    at: Instant,
    kind: &'static str,
    text: String,
    styles: Option<String>,
}

static FOREIGN: Mutex<VecDeque<Foreign>> = Mutex::new(VecDeque::new());

#[derive(Clone, Debug)]
pub struct Entry {
    pub seq: u64,
    pub at_ms: u64,
    /// `log`, `warn`, `error`, `advisory`, `css`, `dev` or `js`: a coarse channel, not a severity.
    pub kind: &'static str,
    pub text: String,
    /// `console.log("%cA%cB", …)` style runs as the JSON the console tee built
    /// (`[{"at":0,"css":"…"}]`, `at` an index into [`Entry::text`]), kept as text because the inspector re-parses it.
    pub styles: Option<String>,
}

thread_local! {
    static RING: RefCell<std::collections::VecDeque<Entry>> =
        RefCell::new(std::collections::VecDeque::new());
    static START: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    /// `__sk_set_status` is a one-line STATUS, not a log stream: the shell overwrites it, and the
    /// hello app's prelude rewrites it twice a second.
    static STATUS: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    out
}

pub fn set_status(text: impl Into<String>) {
    if !is_enabled() {
        return;
    }
    STATUS.with(|s| *s.borrow_mut() = Some(text.into()));
}

pub fn status() -> Option<String> {
    STATUS.with(|s| s.borrow().clone())
}

pub fn enable() {
    let _ = HOME.set(std::thread::current().id());
    ENABLED.store(true, Ordering::Relaxed);
    START.with(|s| {
        if s.get().is_none() {
            s.set(Some(std::time::Instant::now()));
        }
    });
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn mem_stats() -> (usize, usize) {
    take_foreign();
    RING.with(|r| {
        let r = r.borrow();
        let bytes = r
            .iter()
            .map(|e| {
                std::mem::size_of::<Entry>()
                    + e.text.capacity()
                    + e.styles.as_ref().map_or(0, String::capacity)
            })
            .sum();
        (r.len(), bytes)
    })
}

pub fn record(kind: &'static str, text: impl Into<String>) {
    record_styled(kind, text, None)
}

pub fn record_styled(kind: &'static str, text: impl Into<String>, styles: Option<String>) {
    if !is_enabled() {
        return;
    }
    if HOME
        .get()
        .is_some_and(|home| *home != std::thread::current().id())
    {
        let Ok(mut queue) = FOREIGN.lock() else {
            return;
        };
        if queue.len() == CAPACITY {
            queue.pop_front();
        }
        queue.push_back(Foreign {
            at: Instant::now(),
            kind,
            text: text.into(),
            styles,
        });
        FOREIGN_WAITING.store(true, Ordering::Release);
        return;
    }
    take_foreign();
    push(Instant::now(), kind, text.into(), styles);
}

fn push(at: Instant, kind: &'static str, text: String, styles: Option<String>) {
    // The seq is given here, on the ring's thread, so a reader past it never misses a line queued earlier.
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let at_ms = START
        .with(|s| s.get())
        .map(|t| at.saturating_duration_since(t).as_millis() as u64)
        .unwrap_or(0);
    let entry = Entry {
        seq,
        at_ms,
        kind,
        text,
        styles,
    };
    RING.with(|r| {
        let mut r = r.borrow_mut();
        if r.len() == CAPACITY {
            r.pop_front();
        }
        r.push_back(entry);
    });
}

/// Moves the lines other threads recorded into the ring; on any thread but the ring's, nothing.
fn take_foreign() {
    if !FOREIGN_WAITING.load(Ordering::Acquire) || HOME.get() != Some(&std::thread::current().id())
    {
        return;
    }
    let waiting = match FOREIGN.lock() {
        Ok(mut queue) => {
            FOREIGN_WAITING.store(false, Ordering::Release);
            std::mem::take(&mut *queue)
        }
        Err(_) => return,
    };
    for line in waiting {
        push(line.at, line.kind, line.text, line.styles);
    }
}

/// Every entry with `seq >= since`, oldest first, plus how many were dropped from the front before
/// `since` could be served.
pub fn since(since: u64) -> (Vec<Entry>, u64) {
    take_foreign();
    RING.with(|r| {
        let r = r.borrow();
        let oldest = r
            .front()
            .map(|e| e.seq)
            .unwrap_or(SEQ.load(Ordering::Relaxed));
        let missed = oldest.saturating_sub(since).min(u64::from(u32::MAX));
        let out: Vec<Entry> = r.iter().filter(|e| e.seq >= since).cloned().collect();
        (out, if since == 0 { 0 } else { missed })
    })
}

pub fn next_seq() -> u64 {
    SEQ.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_line_from_another_thread_reaches_the_ring_before_what_follows_it() {
        const THERE: &str = "recorded on another thread";
        const HERE: &str = "recorded after it, on the ring's thread";
        super::enable();
        let from = super::next_seq();
        std::thread::spawn(|| super::record("warn", THERE))
            .join()
            .unwrap();
        super::record("log", HERE);
        let (entries, _) = super::since(from);
        let seen: Vec<&str> = entries
            .iter()
            .map(|e| e.text.as_str())
            .filter(|t| *t == THERE || *t == HERE)
            .collect();
        assert_eq!(seen, [THERE, HERE]);
    }
}
