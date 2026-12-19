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
