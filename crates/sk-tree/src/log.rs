//! A bounded in-process log ring so the devtools `logs` command can read back what the host printed.
//! Off unless [`enable`] is called, so [`record`] is one relaxed atomic load. Output is teed here,
//! not moved: the terminal keeps showing exactly what it did. The ring belongs to the first thread that
//! calls [`enable`], the VM/gpui main thread; a line recorded on another thread (a worker's, say) waits
//! in a small queue until the owner next records or reads.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, TryLockError};
use std::time::Instant;

const CAPACITY: usize = 500;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SEQ: AtomicU64 = AtomicU64::new(0);
/// The [`THREAD`] token of the thread that owns the ring; 0 until one does.
static OWNER: AtomicU64 = AtomicU64::new(0);
static NEXT_THREAD: AtomicU64 = AtomicU64::new(1);
static FOREIGN_WAITING: AtomicBool = AtomicBool::new(false);

struct Foreign {
    objects: Option<Vec<usize>>,
    source: String,
    at: Instant,
    kind: &'static str,
    text: String,
    styles: Option<String>,
}

static FOREIGN: Mutex<VecDeque<Foreign>> = Mutex::new(VecDeque::new());

#[derive(Clone, Debug)]
pub struct Entry {
    pub objects: Option<Vec<usize>>,
    pub source: String,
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
    static THREAD: u64 = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
}

/// Whether the calling thread owns the ring; false while its thread-locals are being torn down.
fn owns_ring() -> bool {
    THREAD
        .try_with(|t| *t == OWNER.load(Ordering::Acquire))
        .unwrap_or(false)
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

/// Turns recording on. The first thread to call it owns the ring; a call from another thread after
/// that only turns recording on, and that thread's lines go through the queue like any other's.
pub fn enable() {
    if let Ok(me) = THREAD.try_with(|t| *t) {
        let _ = OWNER.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire);
    }
    if owns_ring() {
        START.with(|s| {
            if s.get().is_none() {
                s.set(Some(std::time::Instant::now()));
            }
        });
    }
    ENABLED.store(true, Ordering::Release);
}

/// Hands the ring to the calling thread, so a test owns it whatever ran before.
#[cfg(test)]
fn own_ring() {
    OWNER.store(THREAD.with(|t| *t), Ordering::Release);
    START.with(|s| s.set(Some(std::time::Instant::now())));
    ENABLED.store(true, Ordering::Release);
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
                    + e.objects
                        .as_ref()
                        .map_or(0, |v| v.capacity() * size_of::<usize>())
                    + e.source.capacity()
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
    record_from("main", kind, text, styles, None)
}

pub fn record_from(
    source: &str,
    kind: &'static str,
    text: impl Into<String>,
    styles: Option<String>,
    objects: Option<Vec<usize>>,
) {
    if !is_enabled() {
        return;
    }
    if !owns_ring() {
        let line = Foreign {
            source: source.into(),
            objects,
            at: Instant::now(),
            kind,
            text: text.into(),
            styles,
        };
        let mut queue = FOREIGN.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.len() == CAPACITY {
            queue.pop_front();
        }
        queue.push_back(line);
        FOREIGN_WAITING.store(true, Ordering::Release);
        return;
    }
    take_foreign();
    push(
        Instant::now(),
        source.into(),
        kind,
        text.into(),
        styles,
        objects,
    );
}

fn push(
    at: Instant,
    source: String,
    kind: &'static str,
    text: String,
    styles: Option<String>,
    objects: Option<Vec<usize>>,
) {
    // The seq is given here, on the ring's thread, so a reader past it never misses a line queued earlier.
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let at_ms = START
        .with(|s| s.get())
        .map(|t| at.saturating_duration_since(t).as_millis() as u64)
        .unwrap_or(0);
    let entry = Entry {
        source,
        objects,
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
/// `try_lock`: a frame never waits on a logging thread, and the next call takes what this one left.
fn take_foreign() {
    if !FOREIGN_WAITING.load(Ordering::Acquire) || !owns_ring() {
        return;
    }
    let mut queue = match FOREIGN.try_lock() {
        Ok(queue) => queue,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    FOREIGN_WAITING.store(false, Ordering::Release);
    let waiting = std::mem::take(&mut *queue);
    drop(queue);
    for line in waiting {
        push(
            line.at,
            line.source,
            line.kind,
            line.text,
            line.styles,
            line.objects,
        );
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
        super::own_ring();
        std::thread::spawn(super::enable).join().unwrap();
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
