//! `fs.readable`, `fs.writable` and `fs.walk`: a file or a tree a piece at a time, each piece read
//! or written on a worker in the order asked.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use sk_desktop::fs::writable::Writable;
use sk_runtime::host::{self, Settler};
use sk_runtime::redjs::context::ContextId;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

use super::access::{Check, Resolved};
use super::error::{self, Access, Failure};
use super::handle;
use super::live::{self, Bad, Done, Lane};
use super::ops::{self, Identity, Kind, Open, Payload};
use crate::stdlib::support::{self, *};
use crate::stdlib::text::Glob;

pub(crate) const CHUNK: usize = 64 << 10;
pub(crate) const MAX_CHUNK: usize = 1 << 20;
/// Bytes a readable stream reads before JS asks.
pub(crate) const AHEAD: usize = 4 << 20;
/// Chunks a stream on a device reads before JS asks: what is read cannot be read again.
const DEVICE_AHEAD: usize = 2;
pub(crate) const BATCH: usize = 256;
/// Entries one batch looks at, so a glob that keeps few does not hold a worker for the whole tree.
const BATCH_VISITS: usize = BATCH * 16;

fn ahead(chunk: usize) -> usize {
    (AHEAD / chunk).clamp(2, 64)
}

fn emfile(check: &Check, given: &Path) -> Failure {
    Failure::new(
        "QuotaExceededError",
        "EMFILE",
        handle::Slot::exhausted(&check.grants.isolate, check.what),
    )
    .at(given)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Regular files the module's readable streams have open, so a write cannot empty its own source.
static READING: Mutex<Vec<(u64, Identity)>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn reading(identity: Identity) -> bool {
    lock(&READING).iter().any(|(_, i)| *i == identity)
}

pub(crate) struct Source {
    id: u64,
    what: &'static str,
    given: PathBuf,
    start: u64,
    end: Option<u64>,
    chunk: usize,
    file: Option<File>,
    pos: u64,
    regular: bool,
    opened: bool,
    slot: Option<handle::Slot>,
}

impl Source {
    pub fn new(given: PathBuf, start: u64, end: Option<u64>, chunk: usize) -> Source {
        Source {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            what: "fs.readable",
            given,
            start,
            end,
            chunk,
            file: None,
            pos: start,
            regular: true,
            opened: false,
            slot: None,
        }
    }

    /// Opens the file the first time; `false` when it may block (a device), which the caller moves
    /// off the pool.
    pub fn open(&mut self, check: &Check) -> Result<bool, Failure> {
        if self.opened {
            return Ok(true);
        }
        self.opened = true;
        let given = self.given.clone();
        ops::land(check, &given)?;
        let r = check.target(&given, Access::Read)?;
        ops::existing_file(check, &r, Access::Read, &given)?;
        let mut file = ops::open_stream(check, &r.path, Open::Read, &given, Access::Read)?;
        let m = file
            .metadata()
            .map_err(ops::io_err(check, Access::Read, &given))?;
        self.regular = m.is_file();
        if !self.regular {
            self.slot = Some(
                handle::Slot::take_for(&check.grants.isolate)
                    .ok_or_else(|| emfile(check, &given))?,
            );
        }
        if self.start > 0 {
            file.seek(SeekFrom::Start(self.start)).map_err(ops::io_err(
                check,
                Access::Read,
                &given,
            ))?;
        }
        if self.regular {
            if let Ok(identity) = ops::identity(&file) {
                lock(&READING).push((self.id, identity));
            }
        }
        self.file = Some(file);
        Ok(self.regular)
    }

    /// The next chunk, waiting on a device only until `stop` is set; `None` at the end.
    pub fn next(&mut self, stop: &AtomicBool) -> Result<Option<Vec<u8>>, Failure> {
        let want = match self.end {
            Some(end) => (end.saturating_sub(self.pos)).min(self.chunk as u64) as usize,
            None => self.chunk,
        };
        let Some(file) = self.file.as_mut().filter(|_| want > 0) else {
            self.close();
            return Ok(None);
        };
        let fail = |e: io::Error| error::from_io(&e, Access::Read, self.what, &self.given);
        let mut buf = Vec::with_capacity(want);
        let n = if self.regular {
            file.by_ref()
                .take(want as u64)
                .read_to_end(&mut buf)
                .map_err(fail)?
        } else {
            buf.resize(want, 0);
            let n = match (ops::Waiting { file, stop }).read(&mut buf) {
                Err(_) if stop.load(Ordering::Acquire) => 0,
                r => r.map_err(fail)?,
            };
            buf.truncate(n);
            if n < want / 2 {
                buf.shrink_to_fit();
            }
            n
        };
        if n == 0 {
            self.close();
            return Ok(None);
        }
        self.pos += n as u64;
        Ok(Some(buf))
    }

    pub fn close(&mut self) {
        self.file = None;
        self.slot = None;
        let id = self.id;
        lock(&READING).retain(|(i, _)| *i != id);
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Default)]
struct Queue {
    chunks: VecDeque<Vec<u8>>,
    end: Option<Result<(), Failure>>,
    ended: bool,
    filling: bool,
    cancelled: bool,
}

struct ReadShared {
    scope: live::Scope,
    id: u64,
    owner: ContextId,
    ahead: AtomicUsize,
    stop: AtomicBool,
    lane: Lane,
    source: Mutex<Source>,
    queue: Mutex<Queue>,
}

enum Step {
    /// The file turned out to be a device: its reads go to a thread of their own.
    Moved,
    Chunk(Vec<u8>),
    End,
}

impl ReadShared {
    fn ahead(&self) -> usize {
        self.ahead.load(Ordering::Relaxed)
    }

    /// Reads on unless enough is waiting, the end is known or a read is already queued.
    fn fill(self: &Arc<Self>) {
        {
            let mut q = lock(&self.queue);
            if q.filling || q.cancelled || q.end.is_some() || q.chunks.len() >= self.ahead() {
                return;
            }
            q.filling = true;
        }
        self.step();
    }

    /// One chunk a job, so the streams on the pool take turns; the next is queued while under
    /// the budget.
    fn step(self: &Arc<Self>) {
        let shared = self.clone();
        self.lane.push(Box::new(move |runs| {
            let read = live::guarded("fs.readable", runs, || {
                let mut source = lock(&shared.source);
                if !source.opened
                    && !live::checked(shared.scope.clone(), "fs.readable", |c| source.open(c))?
                {
                    shared.ahead.store(DEVICE_AHEAD, Ordering::Relaxed);
                    live::detach(&shared.lane, "fs.readable")?;
                    return Ok(Step::Moved);
                }
                Ok(match source.next(&shared.stop)? {
                    Some(chunk) => Step::Chunk(chunk),
                    None => Step::End,
                })
            });
            let moved = matches!(read, Ok(Step::Moved));
            if read.is_err() {
                lock(&shared.source).close();
            }
            let mut q = lock(&shared.queue);
            match read {
                Ok(Step::Moved) => {}
                Ok(Step::Chunk(chunk)) => {
                    if !q.cancelled {
                        q.chunks.push_back(chunk);
                    }
                }
                Ok(Step::End) => q.end = Some(Ok(())),
                Err(f) => q.end = Some(Err(f)),
            }
            let more = runs && !q.cancelled && q.end.is_none() && q.chunks.len() < shared.ahead();
            if !more {
                q.filling = false;
            }
            drop(q);
            if !moved {
                let posted = shared.clone();
                live::finish(shared.owner, Box::new(move || deliver(&posted)));
            }
            if more {
                shared.step();
            }
        }));
    }

    fn cancel(self: &Arc<Self>) {
        self.stop.store(true, Ordering::Release);
        {
            let mut q = lock(&self.queue);
            q.cancelled = true;
            q.chunks.clear();
        }
        let shared = self.clone();
        self.lane.push(Box::new(move |_| {
            lock(&shared.source).close();
        }));
    }
}

struct ReadState {
    shared: Arc<ReadShared>,
}

impl Drop for ReadState {
    fn drop(&mut self) {
        self.shared.cancel();
    }
}

support::host_state!(
    read_state,
    read_state_new,
    ReadState,
    READ_SOURCE,
    "FileReadSource"
);

struct Pull {
    g: usize,
    controller: u64,
    settler: Settler,
}

thread_local! {
    static PULLS: std::cell::RefCell<std::collections::HashMap<u64, Pull>> = Default::default();
}

/// Hands `controller` one chunk, or the end; false when neither is ready. One at a time keeps
/// what the stream holds within the read-ahead: the next pull comes as soon as it is read.
unsafe fn offer(g: *mut c_void, shared: &Arc<ReadShared>, controller: u64) -> bool {
    unsafe {
        let mut q = lock(&shared.queue);
        if let Some(chunk) = q.chunks.pop_front() {
            drop(q);
            match live::uint8_array(g, chunk) {
                Ok(array) => {
                    let _ = call(g, get(g, controller, "enqueue"), controller, &[array]);
                }
                Err(Thrown) => {
                    let e = live::pending_exception(g);
                    let _ = call(g, get(g, controller, "error"), controller, &[e]);
                    shared.cancel();
                    return true;
                }
            }
            shared.fill();
            return true;
        }
        if q.ended || q.cancelled {
            return false;
        }
        let Some(end) = q.end.take() else {
            return false;
        };
        q.ended = true;
        drop(q);
        match end {
            Ok(()) => {
                let _ = call(g, get(g, controller, "close"), controller, &[]);
            }
            Err(f) => {
                let _ = call(g, get(g, controller, "error"), controller, &[f.to_js(g)]);
            }
        }
        true
    }
}

fn deliver(shared: &Arc<ReadShared>) {
    let Some(pull) = PULLS.with(|p| p.borrow_mut().remove(&shared.id)) else {
        return;
    };
    let g = pull.g as *mut c_void;
    // SAFETY: on the JS thread, in the pump; the controller was protected when the pull waited.
    unsafe {
        if offer(g, shared, pull.controller) || lock(&shared.queue).cancelled {
            pull.settler.resolve(g, UNDEF);
            redjs_unprotect(g, pull.controller);
        } else {
            PULLS.with(|p| p.borrow_mut().insert(shared.id, pull));
        }
    }
}

std_fn!(fn source_pull(g, args) {
    let shared = read_state(g, args.this().0)?.shared.clone();
    let controller = args.arg(0).0;
    if offer(g, &shared, controller) {
        return Ok(UNDEF);
    }
    shared.fill();
    let (promise, settler) = host::deferred(g);
    redjs_protect(g, controller);
    let old = PULLS.with(|p| p.borrow_mut().insert(shared.id, Pull { g: g as usize, controller, settler }));
    if let Some(old) = old {
        old.settler.resolve(g, UNDEF);
        redjs_unprotect(g, old.controller);
    }
    Ok(promise)
});

std_fn!(fn source_cancel(g, args) {
    let shared = read_state(g, args.this().0)?.shared.clone();
    shared.cancel();
    if let Some(pull) = PULLS.with(|p| p.borrow_mut().remove(&shared.id)) {
        pull.settler.resolve(g, UNDEF);
        redjs_unprotect(g, pull.controller);
    }
    Ok(UNDEF)
});

unsafe fn bound(g: *mut c_void, name: &str, arity: u32, f: HostFn, this: u64) -> Result<u64, Bad> {
    unsafe {
        let fun = make_fn(g, name, arity, f);
        call(g, get(g, fun, "bind"), fun, &[this]).map_err(|e| {
            glue::rjs_throw(g, e);
            Bad::Thrown
        })
    }
}

unsafe fn offset(g: *mut c_void, bag: u64, name: &str, what: &str) -> Result<Option<u64>, Bad> {
    unsafe {
        let v = live::opt(g, bag, name)?;
        if v == UNDEF {
            return Ok(None);
        }
        Ok(Some(
            support::count(g, v, &format!("{what}: {name}"))? as u64
        ))
    }
}

std_fn!(fn readable(g, args) {
    let what = "fs.readable";
    let (v, bag) = (args.arg(0).0, args.arg(1).0);
    live::thrown(g, || {
        let path = live::path_arg(g, v, what, "the path")?;
        let start = offset(g, bag, "start", what)?.unwrap_or(0);
        let end = offset(g, bag, "end", what)?;
        let chunk = offset(g, bag, "chunkSize", what)?.unwrap_or(CHUNK as u64);
        if chunk == 0 || chunk > MAX_CHUNK as u64 {
            return Err(Failure::argument("RangeError", format!("{what}: chunkSize must be from 1 to {MAX_CHUNK} bytes")).into());
        }
        if end.is_some_and(|end| end < start) {
            return Err(Failure::argument("RangeError", format!("{what}: end must not be before start")).into());
        }
        let source = Source::new(path, start, end, chunk as usize);
        let shared = Arc::new(ReadShared {
            scope: live::scope_of(g),
            id: source.id,
            owner: live::owner(g),
            ahead: AtomicUsize::new(ahead(chunk as usize)),
            stop: AtomicBool::new(false),
            lane: Lane::of(live::scope_of(g)),
            source: Mutex::new(source),
            queue: Mutex::new(Queue::default()),
        });
        let this = read_state_new(g, ReadState { shared });
        let underlying = new_object(g, UNDEF);
        define(g, underlying, "pull", bound(g, "pull", 1, source_pull, this)?, 0);
        define(g, underlying, "cancel", bound(g, "cancel", 1, source_cancel, this)?, 0);
        let strategy = new_object(g, UNDEF);
        define(g, strategy, "highWaterMark", enc_f64(0.0), 0);
        Ok(support::construct(g, get(g, glue::rjs_global(g), "ReadableStream"), &[underlying, strategy])?)
    })
});

#[derive(Clone, Copy, Default)]
pub(crate) struct SinkMode {
    pub append: bool,
    pub atomic: bool,
    pub exclusive: bool,
}

enum Target {
    Unopened,
    Plain {
        file: File,
        path: PathBuf,
        confined: Option<super::confined::Entry>,
        made: bool,
        regular: bool,
        emptied: bool,
        _slot: Option<handle::Slot>,
    },
    Atomic(Writable),
    ConfinedAtomic(super::confined::AtomicWrite),
    Done,
}

pub(crate) struct Sink {
    what: &'static str,
    given: PathBuf,
    mode: SinkMode,
    target: Target,
}

impl Sink {
    pub fn new(given: PathBuf, mode: SinkMode) -> Sink {
        Sink {
            what: "fs.writable",
            given,
            mode,
            target: Target::Unopened,
        }
    }

    fn io(&self) -> impl Fn(io::Error) -> Failure + use<> {
        let (what, given) = (self.what, self.given.clone());
        move |e| error::from_io(&e, Access::Write, what, &given)
    }

    fn closed(&self) -> Failure {
        Failure::new(
            "InvalidStateError",
            "EIO",
            format!("{}: the stream is closed", self.what),
        )
    }

    /// Opens or makes the file; `false` when it may block (a device), which the caller moves off
    /// the pool. Nothing is cut yet: a plain write empties the file at its first chunk.
    pub fn open(&mut self, check: &Check) -> Result<bool, Failure> {
        let given = self.given.clone();
        ops::land(check, &given)?;
        let r = check.target(&given, Access::Write)?;
        if r.exists() {
            if self.mode.exclusive {
                return Err(ops::coded(
                    check,
                    "EEXIST",
                    Access::Write,
                    &given,
                    "the file is already there",
                ));
            }
            if ops::kind_at(check, &r.path).is_ok_and(|k| k == ops::Kind::Directory) {
                return Err(ops::coded(
                    check,
                    "EISDIR",
                    Access::Write,
                    &given,
                    "it is a folder, not a file",
                ));
            }
        }
        if self.mode.atomic {
            if check.grants.isolate.is_some() {
                let w =
                    super::confined::AtomicWrite::new(check, &r.path, &given, self.mode.exclusive)?;
                self.target = Target::ConfinedAtomic(w);
                return Ok(true);
            }
            let w = if self.mode.exclusive {
                Writable::create_new(&r.path)
            } else {
                Writable::open(&r.path, false, false)
            }
            .map_err(|f| ops::from_desktop(check, f, Access::Write, &given))?;
            self.target = Target::Atomic(w);
            return Ok(true);
        }
        let how = if self.mode.append {
            Open::Append
        } else {
            Open::Write {
                new: self.mode.exclusive || !r.exists(),
            }
        };
        let file = ops::open_stream(check, &r.path, how, &given, Access::Write)?;
        let m = file
            .metadata()
            .map_err(ops::io_err(check, Access::Write, &given))?;
        let regular = m.is_file();
        let slot = if regular {
            None
        } else {
            Some(
                handle::Slot::take_for(&check.grants.isolate)
                    .ok_or_else(|| emfile(check, &given))?,
            )
        };
        let made = !r.exists();
        self.target = Target::Plain {
            confined: if check.grants.isolate.is_some() {
                Some(super::confined::Entry::at(&r.path).map_err(self.io())?)
            } else {
                None
            },
            file,
            path: r.path,
            made,
            regular,
            emptied: self.mode.append || !regular,
            _slot: slot,
        };
        Ok(regular)
    }

    /// Cuts the file before the first chunk, unless that would empty what is being written.
    fn empty(&mut self, data: Option<&Payload>) -> Result<(), Failure> {
        let io = self.io();
        let (what, given) = (self.what, self.given.clone());
        if let Target::Plain { file, emptied, .. } = &mut self.target {
            if !*emptied {
                if ops::identity(file).is_ok_and(reading) {
                    return Err(error::from_code(
                        "EINVAL",
                        None,
                        Access::Write,
                        what,
                        &given,
                        "a stream is reading this same file, which writing would empty first; write it with { atomic: true }, or to another file",
                    ));
                }
                if let Some(data) = data {
                    ops::same_source(what, data, file, &given)?;
                }
                file.set_len(0).map_err(io)?;
                *emptied = true;
            }
        }
        Ok(())
    }

    /// Writes `data`; on a device it waits for room only until `stop` is set.
    pub fn write(&mut self, data: Payload, stop: &AtomicBool) -> Result<(), Failure> {
        let (what, given) = (self.what, self.given.clone());
        ops::blob_source(what, &data, &given)?;
        self.empty(Some(&data))?;
        let closed = self.closed();
        match &mut self.target {
            Target::Plain { file, .. } => {
                let wrote = data.write_to(&mut ops::Waiting { file, stop }, what, &given);
                match wrote {
                    Err(_) if stop.load(Ordering::Acquire) => Err(closed),
                    r => r,
                }
            }
            Target::ConfinedAtomic(w) => data.write_to(&mut w.file, what, &given),
            Target::Atomic(w) => w.write(None, &data.into_data()).map_err(|f| {
                error::from_os(f.os_error, "EIO", Access::Write, what, &given, &f.message)
            }),
            Target::Unopened | Target::Done => Err(closed),
        }
    }

    pub fn close(&mut self) -> Result<(), Failure> {
        self.empty(None)?;
        let (what, given) = (self.what, self.given.clone());
        match std::mem::replace(&mut self.target, Target::Done) {
            Target::ConfinedAtomic(w) => w.close().map_err(self.io()),
            Target::Atomic(w) => w.close().map_err(|f| {
                error::from_os(f.os_error, "EIO", Access::Write, what, &given, &f.message)
            }),
            _ => Ok(()),
        }
    }

    /// Takes back what the stream wrote: with `atomic` the old file stays, a file it made is
    /// removed and one it emptied is left empty. What `append` added stays, as others may have
    /// appended after it.
    pub fn abort(&mut self) {
        match std::mem::replace(&mut self.target, Target::Done) {
            Target::Atomic(mut w) => w.abort(),
            Target::Plain {
                file,
                path,
                confined,
                made,
                regular: true,
                emptied,
                ..
            } if !self.mode.append => {
                if made {
                    let there = match &confined {
                        Some(entry) => entry.open(Open::Read),
                        None => ops::probe(&path),
                    }
                    .and_then(|f| ops::identity(&f));
                    let same = there.ok() == ops::identity(&file).ok();
                    drop(file);
                    if same {
                        if let Some(entry) = confined {
                            let _ = entry.remove();
                        } else {
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                } else if emptied {
                    let _ = file.set_len(0);
                }
            }
            _ => {}
        }
    }
}

/// Bytes a writable stream takes before a write waits for the disk. Completions reach JS once a
/// frame, so a write that waited for its own would move one chunk a frame.
pub(crate) const BEHIND: usize = 8 << 20;

#[derive(Default)]
struct Backlog {
    bytes: usize,
    /// Set by the first failed write and never cleared: every write queued after it is dropped.
    failed: bool,
    /// That failure until JS has been told.
    failure: Option<Failure>,
    waiter: Option<Settler>,
}

impl Backlog {
    fn refusal(&mut self) -> Option<Failure> {
        self.failed.then(|| {
            self.failure.take().unwrap_or_else(|| {
                Failure::new(
                    "InvalidStateError",
                    "EIO",
                    "fs.writable: an earlier write failed, so nothing after it is written; open a new stream to try again",
                )
            })
        })
    }
}

pub(crate) struct WriteShared {
    scope: live::Scope,
    lane: Lane,
    /// Set when the first write or `close()` queues the open: until then nothing is on disk.
    opening: AtomicBool,
    stop: AtomicBool,
    sink: Mutex<Sink>,
    backlog: Mutex<Backlog>,
}

impl WriteShared {
    pub fn new(sink: Sink) -> WriteShared {
        WriteShared {
            scope: None,
            lane: Lane::default(),
            opening: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            sink: Mutex::new(sink),
            backlog: Mutex::new(Backlog::default()),
        }
    }

    /// Opens the file, refusing first a `File` chunk that would block; a device moves the lane
    /// to a thread of its own.
    fn open(&self, data: Option<&Payload>) -> Result<(), Failure> {
        let opened = (|| {
            let mut sink = lock(&self.sink);
            if let Some(data) = data {
                ops::blob_source(sink.what, data, &sink.given)?;
            }
            if !live::checked(self.scope.clone(), "fs.writable", |c| sink.open(c))? {
                live::detach(&self.lane, "fs.writable").inspect_err(|_| sink.abort())?;
            }
            Ok(())
        })();
        if opened.is_err() {
            lock(&self.backlog).failed = true;
        }
        opened
    }

    /// Writes `data`, or drops it when a write before it failed.
    pub fn write(&self, data: Payload) -> Result<(), Failure> {
        if lock(&self.backlog).failed {
            return Ok(());
        }
        let wrote = lock(&self.sink).write(data, &self.stop);
        if wrote.is_err() {
            lock(&self.backlog).failed = true;
        }
        wrote
    }
}

/// A write that answered before it was done has finished: the one waiting for room is answered,
/// with the failure if a write failed.
unsafe fn written(g: *mut c_void, shared: &WriteShared, n: usize) {
    unsafe {
        let mut b = lock(&shared.backlog);
        b.bytes -= n;
        if b.bytes > BEHIND && b.failure.is_none() {
            return;
        }
        let Some(waiter) = b.waiter.take() else {
            return;
        };
        let failure = b.failure.take();
        drop(b);
        match failure {
            Some(f) => waiter.reject(g, f.to_js(g)),
            None => waiter.resolve(g, UNDEF),
        }
    }
}

/// Queues `data` behind the writes before it and answers at once while the backlog is small.
unsafe fn write_behind(
    g: *mut c_void,
    shared: &Arc<WriteShared>,
    data: Payload,
    ticket: Option<live::Ticket>,
) -> u64 {
    unsafe {
        let n = data.len() as usize;
        let waits = {
            let mut b = lock(&shared.backlog);
            b.bytes += n;
            b.bytes > BEHIND
        };
        let s = shared.clone();
        let (gu, owner) = (g as usize, live::owner(g));
        shared.lane.push(Box::new(move |runs| {
            let _ticket = ticket;
            let wrote = live::guarded("fs.writable", runs, || s.write(data));
            if let Err(f) = wrote {
                let mut b = lock(&s.backlog);
                b.failed = true;
                b.failure.get_or_insert(f);
            }
            live::finish(owner, Box::new(move || written(gu as *mut c_void, &s, n)));
        }));
        if !waits {
            return host::resolved(g, UNDEF);
        }
        let (promise, settler) = host::deferred(g);
        lock(&shared.backlog).waiter = Some(settler);
        promise
    }
}

struct WriteState {
    shared: Arc<WriteShared>,
}

impl Drop for WriteState {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

support::host_state!(
    write_state,
    write_state_new,
    WriteState,
    WRITE_SINK,
    "FileWriteSink"
);

unsafe fn on_lane<R: Send + 'static>(
    g: *mut c_void,
    shared: &Arc<WriteShared>,
    lent: Option<u64>,
    work: impl FnOnce(&WriteShared) -> Result<R, Failure> + Send + 'static,
    answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
) -> u64 {
    unsafe {
        let s = shared.clone();
        let (promise, job) = live::task(g, "fs.writable", lent, move || work(&s), answer);
        shared.lane.push(job);
        promise
    }
}

std_fn!(fn sink_write(g, args) {
    let shared = write_state(g, args.this().0)?.shared.clone();
    let chunk = args.arg(0).0;
    Ok(live::promised(g, || {
        if let Some(f) = lock(&shared.backlog).refusal() {
            return Err(f.into());
        }
        let (data, lent) = live::payload(g, chunk, UNDEF, "fs.writable")?;
        let ticket = live::admit(&shared.scope, "fs.writable", data.copied()).inspect_err(|_| {
            support::tasks::returned(g, lent);
        })?;
        if !shared.opening.swap(true, Ordering::AcqRel) {
            // A job of its own: a device moves the lane to its thread, and the write must run there.
            let first = Arc::new(Mutex::new(Some(data)));
            let (s, held) = (shared.clone(), first.clone());
            shared.lane.push(Box::new(move |runs| {
                let opened = runs.then(|| s.open(lock(&held).as_ref()));
                {
                    let mut b = lock(&s.backlog);
                    match opened {
                        Some(Ok(())) => {}
                        Some(Err(f)) => b.failure = Some(f),
                        None => b.failed = true,
                    }
                }
            }));
            return Ok(on_lane(g, &shared, lent, move |s| {
                let _ticket = ticket;
                if let Some(f) = lock(&s.backlog).refusal() {
                    return Err(f);
                }
                match lock(&first).take() {
                    Some(data) => s.write(data),
                    None => Ok(()),
                }
            }, live::resolved_undefined));
        }
        if lent.is_some() {
            return Ok(on_lane(g, &shared, lent, move |s| {
                let _ticket = ticket;
                if let Some(f) = lock(&s.backlog).refusal() {
                    return Err(f);
                }
                s.write(data)
            }, live::resolved_undefined));
        }
        Ok(write_behind(g, &shared, data, ticket))
    }))
});

std_fn!(fn sink_close(g, args) {
    let shared = write_state(g, args.this().0)?.shared.clone();
    let unopened = !shared.opening.swap(true, Ordering::AcqRel);
    Ok(on_lane(g, &shared, None, move |s| {
        if unopened {
            s.open(None)?;
        }
        let refused = lock(&s.backlog).refusal();
        if let Some(f) = refused {
            lock(&s.sink).abort();
            return Err(f);
        }
        lock(&s.sink).close()
    }, live::resolved_undefined))
});

std_fn!(fn sink_abort(g, args) {
    let shared = write_state(g, args.this().0)?.shared.clone();
    shared.stop.store(true, Ordering::Release);
    shared.opening.store(true, Ordering::Release);
    Ok(on_lane(g, &shared, None, |s| { lock(&s.sink).abort(); Ok(()) }, live::resolved_undefined))
});

std_fn!(fn writable(g, args) {
    let what = "fs.writable";
    let (v, bag) = (args.arg(0).0, args.arg(1).0);
    live::thrown(g, || {
        let path = live::path_arg(g, v, what, "the path")?;
        let mode = SinkMode {
            append: live::flag(g, bag, "append")?,
            atomic: live::flag(g, bag, "atomic")?,
            exclusive: live::flag(g, bag, "exclusive")?,
        };
        if mode.append && (mode.atomic || mode.exclusive) {
            return Err(Failure::argument("TypeError", format!("{what}: append adds to the file as it is, so it takes neither atomic nor exclusive")).into());
        }
        let scope = live::scope_of(g);
        let shared = Arc::new(WriteShared { lane: Lane::of(scope.clone()), scope, ..WriteShared::new(Sink::new(path, mode)) });
        let this = write_state_new(g, WriteState { shared });
        let underlying = new_object(g, UNDEF);
        for (name, arity, f) in [
            ("write", 2, sink_write as HostFn),
            ("close", 0, sink_close),
            ("abort", 1, sink_abort),
        ] {
            define(g, underlying, name, bound(g, name, arity, f, this)?, 0);
        }
        Ok(support::construct(g, get(g, glue::rjs_global(g), "WritableStream"), &[underlying])?)
    })
});

/// A subfolder that fails this way is yielded but not entered.
fn skipped(f: &Failure) -> bool {
    matches!(
        f.code,
        Some("ENOENT" | "ELOOP" | "ENOTDIR" | "EACCES" | "EPERM" | "EFORBIDDEN")
    )
}

pub(crate) struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
}

struct Frame {
    real: PathBuf,
    rel: String,
    shown: PathBuf,
    level: usize,
    /// By name, last first.
    entries: Vec<(String, Kind)>,
}

pub(crate) struct Walk {
    given: PathBuf,
    shown: PathBuf,
    globs: Vec<Glob>,
    depth: Option<usize>,
    stack: Vec<Frame>,
    started: bool,
    /// A folder that failed after entries were gathered; the next batch answers with it.
    failure: Option<Failure>,
}

impl Walk {
    pub fn new(given: PathBuf, shown: PathBuf, globs: Vec<Glob>, depth: Option<usize>) -> Walk {
        Walk {
            given,
            shown,
            globs,
            depth,
            stack: Vec::new(),
            started: false,
            failure: None,
        }
    }

    fn wanted(&self, rel: &str) -> bool {
        let mut positive = false;
        let mut hit = false;
        for glob in &self.globs {
            if glob.negated() {
                if !glob.matches(rel) {
                    return false;
                }
            } else {
                positive = true;
                hit = hit || glob.matches(rel);
            }
        }
        hit || !positive
    }

    /// The folder's entries, last name first.
    fn read(check: &Check, real: &Path, shown: &Path) -> Result<Vec<(String, Kind)>, Failure> {
        let mut entries = ops::list_dir(check, real, shown)?;
        entries.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(entries)
    }

    fn begin(&mut self, check: &Check) -> Result<(), Failure> {
        let given = self.given.clone();
        ops::land(check, &given)?;
        let r = check.target(&given, Access::Read)?;
        if !r.exists() {
            return Err(ops::missing(check, Access::Read, &given));
        }
        if ops::kind_at(check, &r.path).map_err(ops::io_err(check, Access::Read, &given))?
            != ops::Kind::Directory
        {
            return Err(ops::coded(
                check,
                "ENOTDIR",
                Access::Read,
                &given,
                "it is a file, not a folder",
            ));
        }
        if self.depth == Some(0) {
            return Ok(());
        }
        let entries = Walk::read(check, &r.path, &given)?;
        self.stack.push(Frame {
            real: r.path,
            rel: String::new(),
            shown: self.shown.clone(),
            level: 1,
            entries,
        });
        Ok(())
    }

    /// Up to [`BATCH`] entries, depth first, and whether the walk is over. A folder is entered
    /// only when it is not a link and the call may read it: a folder of the host under an
    /// allowed one, one that went away or turned into a link, or one the system will not open,
    /// is listed, not entered.
    pub fn batch(&mut self, check: &Check) -> Result<(Vec<Entry>, bool), Failure> {
        if let Some(f) = self.failure.take() {
            self.stack.clear();
            return Err(f);
        }
        if !self.started {
            self.started = true;
            self.begin(check)?;
        }
        let mut out = Vec::new();
        let mut visits = 0;
        while out.len() < BATCH && visits < BATCH_VISITS {
            let Some(frame) = self.stack.last_mut() else {
                return Ok((out, true));
            };
            let Some((name, kind)) = frame.entries.pop() else {
                self.stack.pop();
                continue;
            };
            visits += 1;
            let rel = if frame.rel.is_empty() {
                name.clone()
            } else {
                format!("{}/{name}", frame.rel)
            };
            let real = frame.real.join(&name);
            let shown = frame.shown.join(&name);
            let level = frame.level;
            if self.wanted(&rel) {
                out.push(Entry {
                    name,
                    path: shown.clone(),
                    kind,
                });
            }
            if kind == Kind::Directory && self.depth.is_none_or(|d| level < d) {
                let resolved = Resolved {
                    existing: real.components().count(),
                    path: real.clone(),
                };
                if check.allow(&shown, &resolved, Access::Read).is_ok() {
                    match Walk::read(check, &real, &shown) {
                        Ok(entries) => self.stack.push(Frame {
                            real,
                            rel,
                            shown,
                            level: level + 1,
                            entries,
                        }),
                        Err(f) if skipped(&f) => {}
                        Err(f) if out.is_empty() => return Err(f),
                        Err(f) => {
                            self.failure = Some(f);
                            return Ok((out, false));
                        }
                    }
                }
            }
        }
        let done = self.stack.is_empty();
        Ok((out, done))
    }
}

struct WalkState {
    walk: Arc<Mutex<Walk>>,
    buffer: VecDeque<Entry>,
    waiting: VecDeque<Settler>,
    failure: Option<Failure>,
    done: bool,
    fetching: bool,
}

support::host_state!(walk_state, walk_state_new, WalkState, WALK, "FileWalk");

unsafe fn step(g: *mut c_void, value: u64, done: bool) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "value", value, 0);
        define(g, o, "done", enc_bool(done), 0);
        o
    }
}

unsafe fn entry_object(g: *mut c_void, e: Entry) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "name", js_string(g, &e.name), 0);
        define(g, o, "path", super::path_string(g, &e.path), 0);
        define(g, o, "kind", js_string(g, e.kind.name()), 0);
        o
    }
}

/// Settles the `next()` calls that can be answered, in order; asks for more when one is left.
unsafe fn answer(g: *mut c_void, this: u64, it: &mut WalkState) {
    unsafe {
        while !it.waiting.is_empty() {
            if let Some(entry) = it.buffer.pop_front() {
                let s = it.waiting.pop_front().expect("one is waiting");
                s.resolve(g, step(g, entry_object(g, entry), false));
            } else if let Some(f) = it.failure.take() {
                let s = it.waiting.pop_front().expect("one is waiting");
                s.reject(g, f.to_js(g));
            } else if it.done {
                let s = it.waiting.pop_front().expect("one is waiting");
                s.resolve(g, step(g, UNDEF, true));
            } else {
                fetch(g, this, it);
                return;
            }
        }
    }
}

unsafe fn fetch(g: *mut c_void, this: u64, it: &mut WalkState) {
    unsafe {
        if it.fetching {
            return;
        }
        it.fetching = true;
        redjs_protect(g, this);
        let walk = it.walk.clone();
        let scope = live::scope_of(g);
        let (gu, obj, owner) = (g as usize, this, live::owner(g));
        let held = scope.clone();
        live::submit_for(
            &held,
            Box::new(move |runs| {
                let result = live::guarded("fs.walk", runs, || {
                    live::checked(scope, "fs.walk", |c| lock(&walk).batch(c))
                });
                // On the thread of `g`'s context; `obj` stayed protected while the batch was read.
                let done: Done = Box::new(move || {
                    let g = gu as *mut c_void;
                    if let Ok(it) = walk_state(g, obj) {
                        it.fetching = false;
                        if !it.done {
                            match result {
                                Ok((entries, done)) => {
                                    it.buffer.extend(entries);
                                    it.done = done;
                                }
                                Err(f) => {
                                    it.failure = Some(f);
                                    it.done = true;
                                }
                            }
                        }
                        if it.done {
                            end_walk(it);
                        }
                        answer(g, obj, it);
                    }
                    redjs_unprotect(g, obj);
                });
                live::finish(owner, done);
            }),
        );
    }
}

std_fn!(fn walk_next(g, args) {
    let this = args.this().0;
    let it = walk_state(g, this)?;
    let (promise, settler) = host::deferred(g);
    it.waiting.push_back(settler);
    answer(g, this, it);
    Ok(promise)
});

/// Lets go of the folders still to visit; a batch in flight does this when it comes back.
fn end_walk(it: &WalkState) {
    if let Ok(mut walk) = it.walk.try_lock() {
        walk.stack = Vec::new();
        walk.started = true;
        walk.failure = None;
    }
}

std_fn!(fn walk_return(g, args) {
    let this = args.this().0;
    let it = walk_state(g, this)?;
    it.done = true;
    it.failure = None;
    it.buffer = VecDeque::new();
    if !it.fetching {
        end_walk(it);
    }
    answer(g, this, it);
    Ok(host::resolved(g, step(g, args.arg(0).0, true)))
});

std_fn!(fn walk_self(_g, args) { Ok(args.this().0) });

unsafe fn globs(g: *mut c_void, v: u64, what: &str) -> Result<Vec<Glob>, Bad> {
    unsafe {
        if v == UNDEF {
            return Ok(Vec::new());
        }
        let patterns = if kind(g, v) == KIND_STRING {
            vec![support::string(g, v, &format!("{what}: glob"))?]
        } else {
            let is_array = to_bool(
                g,
                call(
                    g,
                    get(g, get(g, glue::rjs_global(g), "Array"), "isArray"),
                    UNDEF,
                    &[v],
                )
                .unwrap_or(UNDEF),
            );
            if !is_array {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: glob must be a string or an array of strings"),
                )
                .into());
            }
            let n = support::count(g, get(g, v, "length"), &format!("{what}: glob.length"))?;
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                out.push(support::string(
                    g,
                    get_i(g, v, i as u32),
                    &format!("{what}: glob[{i}]"),
                )?);
            }
            out
        };
        patterns
            .iter()
            .map(|p| {
                Glob::new(p, false).map_err(|e| {
                    Failure::argument("RangeError", format!("{what}: glob {p:?}: {e}")).into()
                })
            })
            .collect()
    }
}

std_fn!(fn walk(g, args) {
    let what = "fs.walk";
    let (v, bag) = (args.arg(0).0, args.arg(1).0);
    live::thrown(g, || {
        let path = live::path_arg(g, v, what, "the path")?;
        let globs = globs(g, live::opt(g, bag, "glob")?, what)?;
        let depth = offset(g, bag, "depth", what)?.map(|d| d as usize);
        let shown = live::shown(&path);
        let state = WalkState {
            walk: Arc::new(Mutex::new(Walk::new(path, shown, globs, depth))),
            buffer: VecDeque::new(),
            waiting: VecDeque::new(),
            failure: None,
            done: false,
            fetching: false,
        };
        Ok(walk_state_new(g, state))
    })
});

pub(super) const FUNCTIONS: [(&str, HostFn); 3] = [
    ("readable", readable),
    ("writable", writable),
    ("walk", walk),
];

/// The thread's waiting pulls go unanswered: no JS runs as its thread ends.
pub(super) fn forget_thread() {
    PULLS.with(|p| p.borrow_mut().clear());
}

/// [`forget_thread`] for the pulls of context `g`, which is going away.
pub(super) fn forget_context(g: *mut c_void) {
    PULLS.with(|p| p.borrow_mut().retain(|_, pull| pull.g != g as usize));
}

pub(super) unsafe fn install(g: *mut c_void) {
    unsafe {
        for name in ["FileReadSource", "FileWriteSink"] {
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
        let walk = support::class(
            g,
            &ClassSpec {
                name: "FileWalk",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("next", 0, walk_next), ("return", 1, walk_return)],
                getters: &[],
                accessors: &[],
            },
        );
        super::symbol_method(
            g,
            walk.proto,
            "asyncIterator",
            "[Symbol.asyncIterator]",
            walk_self,
        );
    }
}
