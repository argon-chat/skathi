use super::*;
use redjs::webapi::abort;
use std::sync::Arc;

static POOL: support::workers::Workers = support::workers::Workers::new("sk-sqlite");
/// Pages per internal step of a one-step copy, so stopping it never waits for the whole file.
const CHUNK: i32 = 256;

pub(super) struct Copy {
    pub scope: sql::Scope,
    pub source: String,
    pub options: sql::OpenOptions,
    pub image: Option<Vec<u8>>,
    pub destination: String,
    pub target: sql::OpenOptions,
    pub pages: i32,
    pub budget: Option<u64>,
}
pub(super) struct Running {
    backup: sql::Backup<Connection, Connection>,
    created: bool,
    pages: i32,
}
fn aborted() -> sql::Error {
    sql::Error::new(4, "SQLite backup aborted")
}
impl Copy {
    /// Opens both sides on this thread. `stop` interrupts their SQL.
    pub fn start(
        self,
        stop: impl Fn() -> bool + Send + Clone + 'static,
    ) -> Result<Running, sql::Error> {
        let encrypted = self.options.key.is_some() && self.image.is_none();
        let mut src = Connection::open(&self.scope, &self.source, &self.options)?;
        if let Some(image) = self.image {
            src.deserialize(&image, true)?
        }
        src.progress_handler(None, stop.clone());
        if let Some(budget) = self.budget
            && encrypted != self.target.key.is_some()
        {
            let need = src.size()?.saturating_mul(2);
            if need > budget {
                return Err(sql::Error::new(
                    7,
                    format!(
                        "A backup that changes encryption holds about {need} bytes in memory, over the isolate's memory limit"
                    ),
                ));
            }
        }
        let target = sql::OpenOptions {
            wal: false,
            ..self.target
        };
        let mut dst = Connection::open(&self.scope, &self.destination, &target)?;
        dst.progress_handler(None, stop);
        let created = dst.created();
        Ok(Running {
            backup: sql::Backup::new(src, dst)?,
            created,
            pages: self.pages,
        })
    }
    #[cfg(test)]
    pub fn run(
        self,
        stop: impl Fn() -> bool + Send + Clone + 'static,
        step: impl Fn(i32, i32, bool),
    ) -> Result<(), sql::Error> {
        let mut running = self.start(stop.clone())?;
        loop {
            if stop() {
                return Err(aborted());
            }
            let (done, remaining, total) = running.step()?;
            step(remaining, total, running.reports() || done);
            if done {
                return running.finish();
            }
        }
    }
}
impl Running {
    pub fn step(&mut self) -> Result<(bool, i32, i32), sql::Error> {
        self.backup
            .step(if self.pages == 0 { CHUNK } else { self.pages })
    }
    /// Whether each step is one the caller asked for, and so gets `onProgress`.
    pub fn reports(&self) -> bool {
        self.pages != 0
    }
    /// After the last step: a file the copy made goes to WAL like any new database.
    pub fn finish(self) -> Result<(), sql::Error> {
        let dst = self.backup.into_destination();
        if self.created {
            dst.exec("PRAGMA journal_mode=WAL")?
        }
        Ok(())
    }
}

type Settler = host::Settler;
/// One `backup()` call between its steps. Steps the caller watches (with `onProgress` or a
/// `signal`) each return to the owner thread, which runs the callback, checks the signal and
/// queues the next step; a pool thread never waits on JS.
struct Job {
    running: Running,
    stop: Arc<dyn Fn() -> bool + Send + Sync>,
    owner: ContextId,
    isolate: Option<Arc<crate::permissions::Scope>>,
    context: usize,
    promise: u64,
    signal: u64,
    progress: u64,
    settler: Settler,
}
/// Settles the promise on the owner thread.
fn conclude(g: G, promise: u64, signal: u64, settler: Settler, result: Result<(), sql::Error>) {
    // SAFETY: on the owner thread; the promise roots the signal and callback in its slots.
    unsafe {
        let failure = slot_get(g, promise, "failure");
        let outcome = if failure != UNDEF {
            Err(failure)
        } else if signal != UNDEF && abort::is_aborted(g, signal) {
            Err(get(g, signal, "reason"))
        } else {
            result.map(|_| UNDEF).map_err(|e| error::value(g, e, true))
        };
        slot_set(g, promise, "signal", UNDEF);
        slot_set(g, promise, "progress", UNDEF);
        settler.settle(g, outcome);
    }
}
/// Runs `onProgress` on the owner thread; false when it threw.
fn report(g: G, promise: u64, progress: u64, remaining: i32, total: i32) -> bool {
    // SAFETY: on the owner thread with the callback rooted by the promise.
    unsafe {
        if progress == UNDEF {
            return true;
        }
        match call(g, progress, UNDEF, &[enc_i32(remaining), enc_i32(total)]) {
            Ok(_) => true,
            Err(e) => {
                slot_set(g, promise, "failure", e);
                false
            }
        }
    }
}
#[allow(clippy::too_many_arguments)]
fn settle(
    owner: ContextId,
    context: usize,
    promise: u64,
    signal: u64,
    progress: u64,
    settler: Settler,
    result: Result<(), sql::Error>,
    last: Option<(i32, i32)>,
) {
    tasks::finish(
        owner,
        Box::new(move || {
            let g = context as G;
            if let Some((remaining, total)) = last {
                report(g, promise, progress, remaining, total);
            }
            conclude(g, promise, signal, settler, result)
        }),
    );
}
impl Job {
    /// Drops the copy, rolling it back unless it finished, and settles on the owner thread.
    fn settle(self, result: Result<(), sql::Error>, last: Option<(i32, i32)>) {
        let Job {
            running,
            owner,
            context,
            promise,
            signal,
            progress,
            settler,
            ..
        } = self;
        drop(running);
        settle(
            owner, context, promise, signal, progress, settler, result, last,
        )
    }
    /// On a pool thread: steps until the copy ends or the owner has to see a step.
    fn advance(mut self) {
        loop {
            if (self.stop)() {
                return self.settle(Err(aborted()), None);
            }
            let (remaining, total) = match self.running.step() {
                Err(e) => return self.settle(Err(e), None),
                Ok((true, remaining, total)) => {
                    let last = (self.progress != UNDEF).then_some((remaining, total));
                    let Job {
                        running,
                        owner,
                        context,
                        promise,
                        signal,
                        progress,
                        settler,
                        ..
                    } = self;
                    let result = running.finish();
                    return settle(
                        owner, context, promise, signal, progress, settler, result, last,
                    );
                }
                Ok((false, remaining, total)) => (remaining, total),
            };
            let shown = self.running.reports() && self.progress != UNDEF;
            if self.signal == UNDEF && !shown {
                continue;
            }
            let owner = self.owner;
            return tasks::finish(
                owner,
                Box::new(move || {
                    let g = self.context as G;
                    let threw = shown && !report(g, self.promise, self.progress, remaining, total);
                    // SAFETY: on the owner thread with the signal rooted by the promise.
                    let stopped =
                        self.signal != UNDEF && unsafe { abort::is_aborted(g, self.signal) };
                    if threw || stopped {
                        let Job {
                            running,
                            promise,
                            signal,
                            settler,
                            ..
                        } = self;
                        drop(running);
                        return conclude(g, promise, signal, settler, Err(aborted()));
                    }
                    self.submit();
                }),
            );
        }
    }
    fn submit(self) {
        let isolate = self.isolate.clone();
        POOL.submit_for(
            &isolate,
            Box::new(move |runs| {
                if runs {
                    self.advance()
                } else {
                    self.settle(
                        Err(sql::Error::new(4, "Could not start the SQLite worker")),
                        None,
                    )
                }
            }),
        );
    }
}

std_fn!(pub(super) fn backup(g, args) {
    Ok(tasks::promised(g, || Ok(start(g, &args)?)))
});
fn start(g: G, args: &HostArgs) -> Js<u64> {
    let obj = args.this().0;
    let db = database::db(g, obj)?;
    let _guard = db.enter(g, obj)?;
    let conn = db.conn(g)?;
    let mut options = db.options.borrow().clone();
    let mut target = sql::OpenOptions::default();
    let bag = args.arg(1).0;
    // SAFETY: all JS access is confined to this call or to completions on its owning context.
    unsafe {
        let name = string(g, args.arg(0).0, "backup destination")?;
        let destination = scope::path(g, &name, &mut target)?;
        if destination == ":memory:" || target.readonly || destination == conn.filename() {
            return type_error(g, "Choose a different writable file for backup");
        }
        let key = try_option(g, bag, "key")?;
        if key == UNDEF && options.key.is_some() {
            return type_error(
                g,
                "Specify the backup key or pass null to make a plaintext copy",
            );
        }
        if !matches!(key, UNDEF | NULL) {
            target.key = Some(bind::key(g, key)?)
        }
        let n = try_option(g, bag, "pagesPerStep")?;
        let pages = if n == UNDEF {
            0
        } else {
            count(g, n, "pagesPerStep")?.min(i32::MAX as usize) as i32
        };
        let signal = try_option(g, bag, "signal")?;
        if signal != UNDEF {
            if !abort::is_signal(g, signal) {
                return type_error(g, "Use an AbortSignal for backup");
            }
            if abort::is_aborted(g, signal) {
                return Ok(host::rejected_with(g, get(g, signal, "reason")));
            }
        }
        let progress = try_option(g, bag, "onProgress")?;
        if progress != UNDEF && kind(g, progress) != KIND_FUNCTION {
            return type_error(g, "Use a function for onProgress");
        }
        let source = conn.filename();
        let image = if source.is_empty() {
            options.key = None;
            Some(error::result(g, conn.serialize("main"))?)
        } else {
            None
        };
        options.create = false;
        options.readonly = true;
        let copy = Copy {
            scope: db.scope.clone(),
            source,
            options,
            image,
            destination,
            target,
            pages,
            budget: guard::memory(g),
        };
        let owner = tasks::owner(g);
        let (promise, settler) = host::deferred(g);
        slot_set(g, promise, "signal", signal);
        slot_set(g, promise, "progress", progress);
        let context = g as usize;
        let isolate = crate::permissions::of(owner);
        let stop: Arc<dyn Fn() -> bool + Send + Sync> = {
            let ended = guard::ended(owner);
            Arc::new(move || ended() || !redjs::context::is_live(owner))
        };
        POOL.submit_for(
            &isolate.clone(),
            Box::new(move |runs| {
                let interrupt = {
                    let stop = stop.clone();
                    move || stop()
                };
                let opened = if runs {
                    copy.start(interrupt)
                } else {
                    Err(sql::Error::new(4, "Could not start the SQLite worker"))
                };
                match opened {
                    Ok(running) => Job {
                        running,
                        stop,
                        owner,
                        isolate,
                        context,
                        promise,
                        signal,
                        progress,
                        settler,
                    }
                    .advance(),
                    Err(e) => settle(
                        owner,
                        context,
                        promise,
                        signal,
                        progress,
                        settler,
                        Err(e),
                        None,
                    ),
                }
            }),
        );
        Ok(promise)
    }
}

use database::Config;
use std::collections::{HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, Weak as WeakArc,
};

thread_local! {
    static STRANDS: RefCell<HashMap<ContextId,Vec<WeakArc<Strand>>>>=RefCell::default();
}

pub(super) fn forget(id: ContextId) {
    for strand in STRANDS
        .with_borrow_mut(|m| m.remove(&id))
        .unwrap_or_default()
    {
        if let Some(strand) = strand.upgrade() {
            strand.stop(true);
        }
    }
}

pub(super) struct Statement {
    pub text: String,
    pub script: bool,
    pub bindings: Vec<Value>,
}
#[derive(Default, Debug)]
pub(super) struct Batch {
    pub names: Vec<String>,
    pub values: Vec<Value>,
    pub command: String,
    pub affected: i64,
    pub rowid: Option<i64>,
    pub more: bool,
}

pub(super) enum Op {
    Run(Statement, Option<usize>),
    Next(usize),
    Release,
    Begin(&'static str),
    End(bool),
}
#[derive(Debug)]
pub(super) enum Failure {
    Open(sql::Error),
    Sql(sql::Error),
    Invalid(&'static str),
}
impl From<sql::Error> for Failure {
    fn from(e: sql::Error) -> Self {
        Self::Sql(e)
    }
}
fn interrupted() -> Failure {
    sql::Error::new(9, "SQLite query interrupted").into()
}
type Outcome = Result<Batch, Failure>;
type Answer = Box<dyn FnOnce(Outcome) + Send>;
struct Request {
    id: u64,
    frame: u64,
    op: Op,
    answer: Answer,
    pin_deadline: Option<Instant>,
    retry: Option<Retry>,
    offset: usize,
}
struct Retry {
    at: Instant,
    deadline: Instant,
    error: Failure,
}
const LOCK_SLICE: Duration = Duration::from_millis(8);
const RETRY_DELAY: Duration = Duration::from_millis(4);
impl Failure {
    fn busy(&self) -> bool {
        matches!(self, Self::Open(e)|Self::Sql(e) if e.primary==5)
    }
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Request>,
    frames: Vec<u64>,
    callbacks: HashMap<u64, tasks::Done>,
    cursor: Option<u64>,
    running: Option<u64>,
    session: Option<Session>,
    interrupt: Option<sql::Interrupt>,
    closing: bool,
    closed: bool,
    forced: bool,
    gone: bool,
    waiters: Vec<tasks::Done>,
}
pub(super) struct Strand {
    owner: ContextId,
    global: usize,
    isolate: support::workers::Scope,
    config: Config,
    memory: Option<u64>,
    time: Option<Duration>,
    ended: Arc<dyn Fn() -> bool + Send + Sync>,
    cancel: Arc<AtomicBool>,
    queue: Mutex<Queue>,
}
impl Strand {
    pub fn new(g: G, config: Config) -> Arc<Self> {
        let owner = tasks::owner(g);
        let strand = Arc::new(Self {
            owner,
            global: g as usize,
            isolate: crate::permissions::of(owner),
            config,
            memory: guard::memory(g),
            time: guard::task_time(g),
            ended: Arc::new(guard::ended(owner)),
            cancel: Arc::default(),
            queue: Mutex::default(),
        });
        STRANDS.with_borrow_mut(|m| {
            let list = m.entry(owner).or_default();
            list.retain(|s| s.strong_count() > 0);
            list.push(Arc::downgrade(&strand));
        });
        strand
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn deliver(&self, request: Request, result: Outcome) {
        tasks::finish(self.owner, Box::new(move || (request.answer)(result)))
    }
    pub fn submit(
        self: &Arc<Self>,
        id: u64,
        frame: u64,
        op: Op,
        answer: impl FnOnce(Outcome) + Send + 'static,
    ) {
        let request = Request {
            id,
            frame,
            op,
            answer: Box::new(answer),
            pin_deadline: None,
            retry: None,
            offset: 0,
        };
        let mut q = self.lock();
        if q.gone {
            return;
        }
        if q.forced
            || q.closed
            || q.running == Some(0)
            || (q.closing && frame == 0 && !matches!(request.op, Op::Release))
        {
            drop(q);
            self.deliver(
                request,
                Err(Failure::Invalid("The SQL connection is closed")),
            );
            return;
        }
        if frame != 0 && !q.frames.contains(&frame) {
            drop(q);
            self.deliver(
                request,
                Err(Failure::Invalid("The SQLite transaction has ended")),
            );
            return;
        }
        let ready = q.running.is_none()
            || q.frames.last().copied().unwrap_or(0) != frame
            || q.cursor.is_some_and(|c| c != id);
        q.pending.push_back(request);
        drop(q);
        if ready {
            self.drive()
        }
    }
    pub fn cancel(self: &Arc<Self>, id: u64) {
        let mut q = self.lock();
        if q.running == Some(id) {
            self.interrupt(&q);
        }
        let mut removed = Vec::new();
        while let Some(i) = q
            .pending
            .iter()
            .position(|r| r.id == id && !matches!(r.op, Op::Release))
        {
            removed.push(q.pending.remove(i).unwrap())
        }
        let release = q.cursor == Some(id);
        drop(q);
        for request in removed {
            self.deliver(request, Err(interrupted()))
        }
        if release {
            self.submit(id, 0, Op::Release, |_| {})
        } else {
            self.drive()
        }
    }
    fn interrupt(&self, q: &Queue) {
        self.cancel.store(true, Ordering::Release);
        if let Some(handle) = &q.interrupt {
            handle.interrupt()
        }
    }
    fn alarm(self: &Arc<Self>, delay: Duration, close: bool) {
        let weak = Arc::downgrade(self);
        redjs::web::schedule_for(
            self.global as G,
            self.owner,
            delay.as_secs_f64() * 1000.,
            Box::new(move |_| {
                if let Some(s) = weak.upgrade() {
                    if close {
                        s.stop(false)
                    } else {
                        s.drive()
                    }
                }
            }),
        );
    }
    #[cfg(test)]
    pub fn waiting_on_lock(&self) -> bool {
        self.lock()
            .pending
            .front()
            .is_some_and(|r| r.retry.is_some())
    }
    pub fn in_callback(&self) -> bool {
        !self.lock().callbacks.is_empty()
    }
    pub fn close(self: &Arc<Self>, timeout: Option<Duration>, answer: Option<tasks::Done>) {
        let mut q = self.lock();
        if q.closed {
            drop(q);
            if let Some(answer) = answer {
                tasks::finish(self.owner, answer)
            }
            return;
        }
        q.closing = true;
        if let Some(answer) = answer {
            q.waiters.push(answer)
        }
        drop(q);
        if let Some(delay) = timeout {
            if delay.is_zero() {
                return self.stop(false);
            }
            self.alarm(delay, true);
        }
        self.drive()
    }
    // A callback can be waiting on an unrelated promise when close times out.
    pub fn enter_callback(&self, frame: u64, abort: tasks::Done) -> bool {
        let mut q = self.lock();
        if q.forced {
            return false;
        }
        q.callbacks.insert(frame, abort);
        true
    }
    pub fn leave_callback(&self, frame: u64) -> bool {
        self.lock().callbacks.remove(&frame).is_some()
    }
    fn stop(self: &Arc<Self>, gone: bool) {
        let mut q = self.lock();
        if q.closed {
            return;
        }
        q.gone |= gone;
        q.closing = true;
        q.forced = true;
        self.interrupt(&q);
        let pending = std::mem::take(&mut q.pending);
        let callbacks = std::mem::take(&mut q.callbacks);
        drop(q);
        if !gone {
            for abort in callbacks.into_values() {
                tasks::finish(self.owner, abort)
            }
            for request in pending {
                self.deliver(request, Err(interrupted()))
            }
        }
        self.drive()
    }

    // Only the pinned scope can advance. Waiting on JS never occupies a pool worker.
    fn drive(self: &Arc<Self>) {
        let mut q = self.lock();
        if q.closed {
            return;
        }
        let current = q.frames.last().copied().unwrap_or(0);
        let now = Instant::now();
        let mut wake = None;
        let mut i = 0;
        while (current != 0 || q.cursor.is_some()) && i < q.pending.len() {
            let frame = q.pending[i].frame;
            let cursor = q.cursor.is_some_and(|id| id != q.pending[i].id);
            if (cursor || frame != current) && !matches!(q.pending[i].op, Op::Release | Op::End(_))
            {
                let delay = Duration::from_millis(self.config.options.busy_timeout as u64);
                let until = q.pending[i].pin_deadline.get_or_insert_with(|| {
                    wake = Some(delay);
                    now + delay
                });
                if *until <= now {
                    let r = q.pending.remove(i).unwrap();
                    self.deliver(
                        r,
                        Err(sql::Error::new(
                            5,
                            if cursor {
                                "The connection is busy. Finish the cursor or call return() first"
                            } else {
                                "The connection is busy. Use tx inside the transaction callback"
                            },
                        )
                        .into()),
                    );
                    continue;
                }
            } else {
                q.pending[i].pin_deadline = None
            }
            i += 1;
        }
        if let Some(delay) = wake {
            self.alarm(delay, false)
        }
        if q.running.is_some() {
            return;
        }
        let next = if q.forced {
            None
        } else if let Some(id) = q.cursor {
            let at = q.pending.iter().position(|r| r.id == id);
            if at.is_none()
                && (q.closing
                    || q.pending
                        .iter()
                        .any(|r| r.frame == current && matches!(r.op, Op::End(_))))
            {
                q.pending.push_front(Request {
                    id,
                    frame: current,
                    op: Op::Release,
                    answer: Box::new(|_| {}),
                    pin_deadline: None,
                    retry: None,
                    offset: 0,
                });
                Some(0)
            } else {
                at
            }
        } else {
            q.pending
                .iter()
                .position(|r| r.frame == current || matches!(r.op, Op::Release))
        };
        if let Some(i) = next
            && q.pending[i].retry.as_ref().is_some_and(|r| now < r.at)
        {
            return;
        }
        let request = next.and_then(|i| q.pending.remove(i));
        if request.is_none() && !(q.forced || q.closing && current == 0) {
            return;
        }
        q.running = Some(request.as_ref().map_or(0, |r| r.id));
        self.cancel.store(false, Ordering::Release);
        let session = q.session.take();
        drop(q);
        let strand = self.clone();
        tasks::submitted();
        POOL.submit_for(
            &self.isolate,
            Box::new(move |runs| strand.run(session, request, runs)),
        );
    }

    fn run(self: Arc<Self>, mut session: Option<Session>, request: Option<Request>, runs: bool) {
        let Some(mut request) = request else {
            drop(session);
            let mut q = self.lock();
            q.closed = true;
            q.running = None;
            let waiters = std::mem::take(&mut q.waiters);
            drop(q);
            for answer in waiters {
                tasks::finish(self.owner, answer)
            }
            return;
        };
        let retry = request.retry.take();
        let mut deadline = retry.as_ref().map(|r| r.deadline);
        let mut result = (|| {
            if !runs || (self.ended)() || self.cancel.load(Ordering::Acquire) {
                return Err(interrupted());
            }
            if let Some(retry) = retry
                && Instant::now() >= retry.deadline
            {
                return Err(retry.error);
            }
            if session.is_none() {
                let opened = Session::open(&self).map_err(Failure::Open)?;
                self.lock().interrupt = Some(opened.db.interrupt_handle());
                session = Some(opened)
            }
            let session = session.as_mut().unwrap();
            let result = session.execute(&mut request, &self, deadline);
            if result.as_ref().is_err_and(Failure::busy) {
                deadline = session
                    .clock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .deadline;
            }
            result
        })();
        if result.as_ref().is_err_and(Failure::busy) {
            let now = Instant::now();
            let until = deadline
                .unwrap_or(now + Duration::from_millis(self.config.options.busy_timeout as u64));
            let mut q = self.lock();
            if self.cancel.load(Ordering::Acquire) || (self.ended)() {
                result = Err(interrupted());
            } else if now < until && !q.forced {
                let delay = RETRY_DELAY.min(until - now);
                request.retry = Some(Retry {
                    at: now + delay,
                    deadline: until,
                    error: result.err().unwrap(),
                });
                q.pending.push_front(request);
                q.session = session;
                q.running = None;
                drop(q);
                self.alarm(delay, false);
                return;
            }
        }
        if matches!(request.op, Op::End(true))
            && result.is_err()
            && let Some(s) = session.as_ref()
            && s.db.in_transaction()
        {
            let outer = self.lock().frames.len() == 1;
            let _ = s.end(request.frame, outer, false);
        }
        let mut q = self.lock();
        q.running = None;
        if self.cancel.load(Ordering::Acquire)
            && let Some(s) = session.as_mut()
            && s.cursor.as_ref().is_some_and(|c| c.0 == request.id)
        {
            s.cursor = None;
            result = Err(interrupted());
        }
        match request.op {
            Op::Begin(_) if result.is_ok() => q.frames.push(request.id),
            Op::End(_) => {
                q.frames.pop();
                let mut i = 0;
                while i < q.pending.len() {
                    if q.pending[i].frame == request.frame {
                        let stale = q.pending.remove(i).unwrap();
                        self.deliver(
                            stale,
                            Err(Failure::Invalid("The SQLite transaction has ended")),
                        );
                    } else {
                        if q.frames.last().copied().unwrap_or(0) == q.pending[i].frame {
                            q.pending[i].pin_deadline = None
                        }
                        i += 1;
                    }
                }
            }
            _ => {}
        }
        q.cursor = session
            .as_ref()
            .and_then(|s| s.cursor.as_ref().map(|c| c.0));
        q.session = session;
        if !q.gone {
            self.deliver(request, result)
        }
        drop(q);
        self.drive()
    }
}

struct Clock {
    started: Instant,
    deadline: Option<Instant>,
}
struct Session {
    db: Rc<Connection>,
    cache: VecDeque<(String, sql::Statement)>,
    cursor: Option<(u64, sql::Statement)>,
    clock: Arc<Mutex<Clock>>,
}
// SAFETY: the Rc and every statement retaining it stay inside this private bundle.
// The strand moves them together, with exclusive access on one worker at a time.
unsafe impl Send for Session {}

impl Session {
    fn open(strand: &Strand) -> Result<Self, sql::Error> {
        let Config {
            scope,
            path,
            options,
            ..
        } = &strand.config;
        // Open may read the schema before the busy handler can be installed.
        let mut db = Connection::open(
            scope,
            path,
            &sql::OpenOptions {
                busy_timeout: 0,
                ..options.clone()
            },
        )?;
        let budget = strand
            .memory
            .map(|bytes| guard::bound(&mut db, bytes, path == ":memory:"))
            .transpose()?;
        let ended = strand.ended.clone();
        let cancel = strand.cancel.clone();
        let time = strand.time;
        let clock = Arc::new(Mutex::new(Clock {
            started: Instant::now(),
            deadline: None,
        }));
        let wait = clock.clone();
        let timeout = Duration::from_millis(options.busy_timeout as u64);
        let stopped = {
            let cancel = cancel.clone();
            let ended = ended.clone();
            move || cancel.load(Ordering::Acquire) || ended()
        };
        db.busy_handler(move |_| {
            if stopped() {
                return false;
            }
            let now = Instant::now();
            let until = {
                let mut watch = wait.lock().unwrap_or_else(|e| e.into_inner());
                let slice = watch.started + LOCK_SLICE;
                slice.min(*watch.deadline.get_or_insert(now + timeout))
            };
            if now >= until {
                return false;
            }
            std::thread::sleep((until - now).min(Duration::from_millis(1)));
            !stopped() && Instant::now() < until
        })?;
        let progress = clock.clone();
        db.progress_handler(budget, move || {
            cancel.load(Ordering::Acquire)
                || ended()
                || time.is_some_and(|t| {
                    progress
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .started
                        .elapsed()
                        >= t
                })
        });
        Ok(Self {
            db: Rc::new(db),
            cache: VecDeque::new(),
            cursor: None,
            clock,
        })
    }
    fn end(&self, frame: u64, outer: bool, commit: bool) -> Result<(), sql::Error> {
        let sql = match (outer, commit) {
            (true, true) => "COMMIT".into(),
            (true, false) => "ROLLBACK".into(),
            (false, true) => format!("RELEASE sk_{frame}"),
            (false, false) => format!("ROLLBACK TO sk_{frame}; RELEASE sk_{frame}"),
        };
        self.db.exec(&sql)
    }
    fn execute(
        &mut self,
        req: &mut Request,
        strand: &Strand,
        deadline: Option<Instant>,
    ) -> Outcome {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = Clock {
            started: Instant::now(),
            deadline,
        };
        if strand.cancel.load(Ordering::Acquire) {
            return Err(interrupted());
        }
        let frame = req.frame;
        let id = req.id;
        if frame != 0 && !self.db.in_transaction() && !matches!(req.op, Op::Release) {
            return Err(Failure::Invalid("SQLite rolled back the transaction"));
        }
        match &req.op {
            Op::Begin(mode) => {
                self.db.exec(&if frame == 0 {
                    format!("BEGIN {mode}")
                } else {
                    format!("SAVEPOINT sk_{id}")
                })?;
            }
            Op::End(commit) => {
                let outer = strand.lock().frames.len() == 1;
                self.end(frame, outer, *commit)?;
            }
            Op::Release => {
                if self.cursor.as_ref().is_some_and(|c| c.0 == id) {
                    self.cursor = None
                }
            }
            Op::Next(size) => {
                if self.cursor.as_ref().is_some_and(|c| c.0 == id) {
                    let (_, st) = self.cursor.take().unwrap();
                    return self.read(id, st, Some(*size), strand, "");
                }
            }
            Op::Run(spec, size) => loop {
                let text = &spec.text[req.offset..];
                let (st, tail) = match self.cache.iter().position(|(key, _)| key == text) {
                    Some(i) => (self.cache.remove(i).unwrap().1, ""),
                    None => self.db.prepare_next(text)?,
                };
                let rest = skip_separators(tail);
                if !rest.is_empty() && !spec.script {
                    return Err(Failure::Invalid("Supply one statement per query with bindings, or use begin for multiple queries"));
                }
                let n = st.params_count() as usize;
                if strand.config.strict && n != spec.bindings.len() {
                    return Err(Failure::Invalid(
                        "Supply one SQLite binding for each parameter",
                    ));
                }
                for (i, v) in spec.bindings.iter().take(n).enumerate() {
                    st.bind(i as i32 + 1, v.as_ref())?
                }
                if rest.is_empty() {
                    return self.read(id, st, *size, strand, text);
                }
                while st.step()? {
                    if strand.cancel.load(Ordering::Acquire) || (strand.ended)() {
                        return Err(interrupted());
                    }
                }
                // A later lock conflict must not replay completed statements.
                req.offset = spec.text.len() - rest.len();
                if strand.cancel.load(Ordering::Acquire) || (strand.ended)() {
                    return Err(interrupted());
                }
            },
        }
        Ok(Batch::default())
    }
    fn read(
        &mut self,
        id: u64,
        st: sql::Statement,
        size: Option<usize>,
        strand: &Strand,
        text: &str,
    ) -> Outcome {
        let mut batch = Batch::default();
        let mut bytes = 0u64;
        let mut rows = 0;
        loop {
            if strand.cancel.load(Ordering::Acquire) || (strand.ended)() {
                return Err(interrupted());
            }
            if !st.step()? {
                break;
            }
            let n = st.column_count();
            if rows == 0 {
                batch.names = (0..n).map(|i| st.column_name(i)).collect()
            }
            for i in 0..n {
                let v = st.column(i);
                bytes += std::mem::size_of::<Value>() as u64
                    + match &v {
                        Value::Text(s) => s.len() as u64,
                        Value::Blob(b) => b.len() as u64,
                        _ => 0,
                    };
                if strand.memory.is_some_and(|limit| bytes > limit / 4) {
                    return Err(sql::Error::new(
                        7,
                        "The result exceeds the isolate memory limit. Use a smaller cursor batch",
                    )
                    .into());
                }
                batch.values.push(v);
            }
            rows += 1;
            if Some(rows) == size {
                batch.more = true;
                self.cursor = Some((id, st));
                return Ok(batch);
            }
        }
        if size.is_none() {
            batch.command = command(text);
            if matches!(
                batch.command.as_str(),
                "INSERT" | "REPLACE" | "UPDATE" | "DELETE"
            ) && !st.readonly()
            {
                let (changed, rowid) = self.db.changes();
                batch.affected = changed;
                if changed != 0 && matches!(batch.command.as_str(), "INSERT" | "REPLACE") {
                    batch.rowid = Some(rowid)
                }
            }
            if text.len() <= database::MAX_SQL {
                st.clear();
                if self.cache.len() == database::CACHE_SIZE {
                    self.cache.pop_front();
                }
                self.cache.push_back((text.to_owned(), st));
            }
        }
        Ok(batch)
    }
}

fn skip_separators(mut text: &str) -> &str {
    loop {
        text = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ';');
        if let Some(comment) = text.strip_prefix("--") {
            text = comment.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(comment) = text.strip_prefix("/*") {
            text = comment.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            return text;
        }
    }
}

// Skip comments, quoted identifiers and CTE bodies before classifying a statement.
pub(super) fn command(text: &str) -> String {
    let mut chars = text.chars().peekable();
    let mut depth = 0;
    let mut cte = false;
    while let Some(c) = chars.next() {
        match c {
            '-' if chars.next_if_eq(&'-').is_some() => {
                chars.find(|c| *c == '\n');
            }
            '/' if chars.next_if_eq(&'*').is_some() => {
                while chars.find(|c| *c == '*').is_some() && chars.next_if_eq(&'/').is_none() {}
            }
            '"' | '\'' | '`' | '[' => {
                let end = if c == '[' { ']' } else { c };
                chars.find(|c| *c == end);
            }
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 && c.is_ascii_alphabetic() => {
                let mut word = c.to_ascii_uppercase().to_string();
                while let Some(ch) = chars.next_if(|ch| ch.is_alphanumeric() || *ch == '_') {
                    word.push(ch.to_ascii_uppercase())
                }
                if word == "WITH" {
                    cte = true
                } else if !cte
                    || matches!(
                        word.as_str(),
                        "SELECT" | "INSERT" | "REPLACE" | "UPDATE" | "DELETE" | "VALUES"
                    )
                {
                    return word;
                }
            }
            _ => {}
        }
    }
    String::new()
}
