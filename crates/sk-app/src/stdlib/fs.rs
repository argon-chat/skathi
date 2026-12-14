//! `skathi:fs`: files and folders by path, within the app's own folders and what "permissions.fs"
//! lists. Every call answers with a promise; the disk work, the permission walk included, runs on
//! the module's own workers.

use std::ffi::c_void;

#[cfg(not(feature = "fs"))]
use sk_runtime::host;
use sk_runtime::redjs::webapi::util::*;

use super::support::failure as error;
use super::support::{self, *};

#[cfg(feature = "fs")]
mod access;
#[cfg(feature = "fs")]
pub(super) use access::{Authority, Narrowed};

/// Checks an isolate's fs grants against the app's on a worker; `answer` runs on `g`'s thread.
#[cfg(feature = "fs")]
pub(super) unsafe fn narrow_grants(
    g: *mut c_void,
    read: Vec<String>,
    write: Vec<String>,
    answer: impl FnOnce(*mut c_void, Result<(Narrowed, Authority), String>) + Send + 'static,
) {
    let (owner, g) = (support::tasks::owner(g), g as usize);
    live::submit(Box::new(move |runs| {
        let narrowed = if runs {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let app = access::Grants::current();
                access::narrow(&app, &read, &write).map(|n| (n, Authority::of(app)))
            }))
            .unwrap_or_else(|_| {
                Err(
                    "Checking the fs grant failed inside the host; try creating the isolate again"
                        .into(),
                )
            })
        } else {
            Err("The host could not start a thread to check the fs grant; try creating the isolate again".into())
        };
        support::tasks::finish(owner, Box::new(move || answer(g as *mut c_void, narrowed)));
    }));
}
#[cfg(feature = "fs")]
pub(super) fn image_reference(
    scope: &std::sync::Arc<crate::permissions::Scope>,
    href: &str,
    limit: usize,
) -> Option<Vec<u8>> {
    use error::Access;
    use std::io::Read;
    live::checked(Some(scope.clone()), "ImageDecoder", |check| {
        let path = check.path(href).ok()?;
        ops::land(check, &path).ok()?;
        let target = check.target(&path, Access::Read).ok()?;
        ops::existing_file(check, &target, Access::Read, &path).ok()?;
        let mut file = ops::open(check, &target.path, ops::Open::Read, &path, Access::Read).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        if len == 0 || len > limit {
            return None;
        }
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    })
}

#[cfg(feature = "fs")]
mod confined;
pub(super) mod dirs;
#[cfg(feature = "fs")]
mod handle;
#[cfg(feature = "fs")]
mod ops;
#[cfg(feature = "fs")]
mod stream;
#[cfg(all(test, feature = "fs"))]
mod tests;
#[cfg(feature = "fs")]
mod watch;

#[cfg(not(feature = "fs"))]
use error::Failure;

#[cfg(feature = "fs")]
unsafe fn path_string(g: *mut c_void, path: &std::path::Path) -> u64 {
    unsafe { js_string(g, &path.to_string_lossy()) }
}

#[cfg(feature = "fs")]
use support::symbol_method;

macro_rules! dir_getter {
    ($name:ident, $value:expr) => {
        sk_runtime::host_fn!(fn $name(g, _args) {
            let path: Option<std::path::PathBuf> = $value;
            unsafe { js_string(g, &path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()) }
        });
    };
}

dir_getter!(dirs_data, dirs::layout().map(|l| l.data.clone()));
dir_getter!(dirs_config, dirs::layout().map(|l| l.config.clone()));
dir_getter!(dirs_cache, dirs::layout().map(|l| l.cache.clone()));
dir_getter!(dirs_logs, dirs::layout().map(|l| l.logs.clone()));
dir_getter!(dirs_temp, dirs::layout().map(|l| l.temp.clone()));
dir_getter!(dirs_home, dirs::user().home.clone());
dir_getter!(dirs_documents, dirs::user().documents.clone());
dir_getter!(dirs_downloads, dirs::user().downloads.clone());
dir_getter!(dirs_desktop, dirs::user().desktop.clone());

const FUNCTIONS: &[(&str, u32)] = &[
    ("readBytes", 1),
    ("readText", 2),
    ("write", 3),
    ("append", 3),
    ("list", 1),
    ("createDir", 2),
    ("createTemp", 1),
    ("stat", 2),
    ("exists", 1),
    ("readLink", 1),
    ("realPath", 1),
    ("space", 1),
    ("rename", 3),
    ("copy", 3),
    ("remove", 2),
    ("file", 1),
    ("open", 2),
    ("watch", 2),
];

/// Answer with a stream or an iterator, so they throw rather than reject.
const SYNC_FUNCTIONS: &[(&str, u32)] = &[("readable", 2), ("writable", 2), ("walk", 2)];

#[cfg(not(feature = "fs"))]
fn unsupported() -> Failure {
    Failure::new(
        "NotSupportedError",
        "ENOTSUP",
        "skathi:fs: this host was built without the \"fs\" feature; build it with that feature to read and write files by path",
    )
}

#[cfg(not(feature = "fs"))]
std_fn!(fn off(g, _args) {
    Ok(host::rejected_with(g, unsupported().to_js(g)))
});

#[cfg(not(feature = "fs"))]
std_fn!(fn off_sync(g, _args) {
    sk_runtime::redjs::glue::rjs_throw(g, unsupported().to_js(g));
    Err(Thrown)
});

/// A worker's thread is ending: its watches stop, and what waited on its streams is let go.
pub(crate) fn forget_thread() {
    #[cfg(feature = "fs")]
    {
        watch::forget_thread();
        stream::forget_thread();
    }
}

/// Context `g` is going away while its thread goes on: its watches stop, and what waited on its
/// streams is let go.
pub(crate) fn forget_context(g: *mut c_void) {
    #[cfg(feature = "fs")]
    {
        watch::forget_context(g, super::support::tasks::owner(g));
        stream::forget_context(g);
    }
    #[cfg(not(feature = "fs"))]
    let _ = g;
}

pub(super) unsafe fn install(g: *mut c_void, std: u64, profile: super::Profile) {
    unsafe {
        let module = new_object(g, UNDEF);
        let functions = new_object(g, UNDEF);
        to_string_tag(g, functions, "FileSystem");
        for (i, (name, arity)) in FUNCTIONS.iter().enumerate() {
            #[cfg(feature = "fs")]
            let f = live::FUNCTIONS[i];
            #[cfg(not(feature = "fs"))]
            let f = {
                let _ = i;
                off as HostFn
            };
            static_fn(g, functions, name, *arity, f);
        }
        for (i, (name, arity)) in SYNC_FUNCTIONS.iter().enumerate() {
            #[cfg(feature = "fs")]
            let f = stream::FUNCTIONS[i].1;
            #[cfg(not(feature = "fs"))]
            let f = {
                let _ = i;
                off_sync as HostFn
            };
            static_fn(g, functions, name, *arity, f);
        }
        #[cfg(feature = "fs")]
        {
            stream::install(g);
            handle::install(g);
            watch::install(g, profile);
        }
        #[cfg(not(feature = "fs"))]
        let _ = profile;
        define(g, module, "fs", super::frozen(g, functions), 0);
        define(g, std, "fs", module, 0);
        if profile == super::Profile::Isolate {
            return;
        }
        let class = support::class(
            g,
            &ClassSpec {
                name: "Dirs",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[],
                getters: &[
                    ("data", dirs_data),
                    ("config", dirs_config),
                    ("cache", dirs_cache),
                    ("logs", dirs_logs),
                    ("temp", dirs_temp),
                    ("home", dirs_home),
                    ("documents", dirs_documents),
                    ("downloads", dirs_downloads),
                    ("desktop", dirs_desktop),
                ],
                accessors: &[],
            },
        );
        define(g, module, "dirs", new_object(g, class.proto), 0);
    }
}

#[cfg(feature = "fs")]
mod live {
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Arc, Condvar, Mutex};

    use sk_runtime::redjs::ffi::redjs_protect;
    use sk_runtime::redjs::glue;
    use sk_runtime::redjs::webapi::util::*;

    use super::access::{Check, Grants};
    use super::error::Failure;
    use super::ops::{self, Info, Kind, Payload, WriteOptions};
    use super::path_string;
    use crate::stdlib::memory;
    use crate::stdlib::support::*;

    pub(super) use crate::stdlib::support::tasks::{
        finish, flag, guarded, opt, owner, pending_exception, promised, resolved_undefined, task,
        thrown, uint8_array, Bad, Done, Job,
    };

    const WORKERS: usize = 4;
    /// Workers all isolates together may hold, so the app's calls always have one.
    const ISOLATE_WORKERS: usize = WORKERS - 1;
    const PER_ISOLATE_WORKERS: usize = 2;
    /// Calls one isolate may have waiting or running.
    pub(super) const ISOLATE_JOBS: usize = 64;

    pub(super) type Scope = Option<Arc<crate::permissions::Scope>>;

    #[derive(Default)]
    struct Pool {
        waiting: VecDeque<Job>,
        /// Isolates' calls, taken in order among the isolates that are under their share.
        isolated: VecDeque<(Arc<crate::permissions::Scope>, Job)>,
        /// Workers held per isolate, by the address of its scope.
        holding: std::collections::HashMap<usize, usize>,
        threads: usize,
        idle: usize,
    }

    impl Pool {
        fn held(&self) -> usize {
            self.holding.values().sum()
        }

        /// The app's calls first, then an isolate's that fits its share; a call of an isolate that
        /// has ended is taken at once, to be answered without running.
        fn next(&mut self) -> Option<(Job, Option<usize>)> {
            if let Some(job) = self.waiting.pop_front() {
                return Some((job, None));
            }
            let room = self.held() < ISOLATE_WORKERS;
            let at = self.isolated.iter().position(|(scope, _)| {
                !scope.alive()
                    || (room
                        && self.holding.get(&key(scope)).copied().unwrap_or(0)
                            < PER_ISOLATE_WORKERS)
            })?;
            let (scope, job) = self.isolated.remove(at)?;
            if !scope.alive() {
                return Some((Box::new(move |_| job(false)), None));
            }
            *self.holding.entry(key(&scope)).or_default() += 1;
            Some((job, Some(key(&scope))))
        }
    }

    fn key(scope: &Arc<crate::permissions::Scope>) -> usize {
        Arc::as_ptr(scope) as usize
    }

    static POOL: Mutex<Option<Pool>> = Mutex::new(None);
    static WORK: Condvar = Condvar::new();

    fn work() {
        loop {
            let (job, held) = {
                let mut guard = POOL.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let pool = guard.get_or_insert_with(Pool::default);
                    if let Some(next) = pool.next() {
                        break next;
                    }
                    pool.idle += 1;
                    guard = WORK.wait(guard).unwrap_or_else(|e| e.into_inner());
                    if let Some(pool) = guard.as_mut() {
                        pool.idle -= 1;
                    }
                }
            };
            job(true);
            if let Some(held) = held {
                let mut guard = POOL.lock().unwrap_or_else(|e| e.into_inner());
                let pool = guard.get_or_insert_with(Pool::default);
                if let Some(n) = pool.holding.get_mut(&held) {
                    *n -= 1;
                    if *n == 0 {
                        pool.holding.remove(&held);
                    }
                }
                let more = !pool.isolated.is_empty();
                drop(guard);
                if more {
                    WORK.notify_one();
                }
            }
        }
    }

    /// Calls past the four workers wait their turn: `Promise.all` over a big folder is ordinary code.
    pub(super) fn submit(job: Job) {
        submit_for(&None, job);
    }

    /// [`submit`] for the context whose scope is `scope`: an isolate's call waits for its share of
    /// the workers and is answered without running once the isolate has ended.
    pub(super) fn submit_for(scope: &Scope, job: Job) {
        let mut guard = POOL.lock().unwrap_or_else(|e| e.into_inner());
        let pool = guard.get_or_insert_with(Pool::default);
        match scope {
            Some(scope) => pool.isolated.push_back((scope.clone(), job)),
            None => pool.waiting.push_back(job),
        }
        if pool.idle == 0 && pool.threads < WORKERS {
            let spawned = std::thread::Builder::new()
                .name(format!("skathi-fs-{}", pool.threads))
                .spawn(work);
            if spawned.is_ok() {
                pool.threads += 1;
            } else if pool.threads == 0 {
                let unserved = std::mem::take(&mut pool.waiting);
                let isolated = std::mem::take(&mut pool.isolated);
                drop(guard);
                for job in unserved
                    .into_iter()
                    .chain(isolated.into_iter().map(|(_, j)| j))
                {
                    job(false);
                }
                return;
            }
        }
        drop(guard);
        WORK.notify_one();
    }

    #[derive(Default)]
    struct LaneState {
        busy: bool,
        waiting: VecDeque<Job>,
        own: Option<mpsc::Sender<Job>>,
        scope: Scope,
    }

    /// The work of one stream, handle or walk: one job at a time in the order given, each answered
    /// before the next starts. Jobs dispatched after [`Lane::detach`] run on a thread of their own.
    #[derive(Clone, Default)]
    pub(super) struct Lane(Arc<Mutex<LaneState>>);

    impl Lane {
        fn lock(&self) -> std::sync::MutexGuard<'_, LaneState> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }

        pub fn of(scope: Scope) -> Lane {
            Lane(Arc::new(Mutex::new(LaneState {
                scope,
                ..LaneState::default()
            })))
        }

        pub fn scope(&self) -> Scope {
            self.lock().scope.clone()
        }

        pub fn push(&self, job: Job) {
            let mut s = self.lock();
            if s.busy {
                s.waiting.push_back(job);
                return;
            }
            s.busy = true;
            let (own, scope) = (s.own.clone(), s.scope.clone());
            drop(s);
            self.dispatch(job, own, scope);
        }

        fn dispatch(&self, job: Job, own: Option<mpsc::Sender<Job>>, scope: Scope) {
            let lane = self.clone();
            let alive = scope.clone();
            let job: Job = Box::new(move |runs| {
                job(runs && alive.as_ref().is_none_or(|s| s.alive()));
                let next = {
                    let mut s = lane.lock();
                    match s.waiting.pop_front() {
                        Some(next) => Some((next, s.own.clone(), s.scope.clone())),
                        None => {
                            s.busy = false;
                            None
                        }
                    }
                };
                if let Some((next, own, scope)) = next {
                    lane.dispatch(next, own, scope);
                }
            });
            match own {
                Some(own) => {
                    // The thread is gone only if a job panicked through it; the rest fail rather
                    // than block a worker of the pool.
                    if let Err(mpsc::SendError(job)) = own.send(job) {
                        job(false);
                    }
                }
                None => submit_for(&scope, job),
            }
        }

        /// From a job of this lane: the jobs after it run on a thread of their own. When that
        /// thread cannot start the lane stays on the pool, and the caller must not block on it.
        pub fn detach(&self) -> std::io::Result<()> {
            let (send, receive) = mpsc::channel::<Job>();
            let spawned = std::thread::Builder::new()
                .name("skathi-fs-device".into())
                .spawn(move || {
                    for job in receive {
                        job(true);
                    }
                });
            spawned?;
            self.lock().own = Some(send);
            Ok(())
        }
    }

    /// [`Lane::detach`] for `what`, its failure as the call's.
    pub(super) fn detach(lane: &Lane, what: &str) -> Result<(), Failure> {
        lane.detach().map_err(|e| {
            Failure::new(
                "OperationError",
                "EIO",
                format!("{what}: the host could not start a thread to wait on the device ({e}); close devices you are done with and try again"),
            )
        })
    }

    /// [`task`] with the permissions as they are when it runs, on the pool.
    pub(super) unsafe fn run<R: Send + 'static>(
        g: *mut c_void,
        what: &'static str,
        lent: Option<u64>,
        work: impl FnOnce(&Check) -> Result<R, Failure> + Send + 'static,
        answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
    ) -> u64 {
        unsafe { run_holding(g, what, lent, 0, work, answer) }
    }

    /// [`run`] for a call that carries `bytes` of data to the worker.
    pub(super) unsafe fn run_holding<R: Send + 'static>(
        g: *mut c_void,
        what: &'static str,
        lent: Option<u64>,
        bytes: usize,
        work: impl FnOnce(&Check) -> Result<R, Failure> + Send + 'static,
        answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
    ) -> u64 {
        unsafe {
            let scope = scope_of(g);
            let ticket = match admit(&scope, what, bytes) {
                Ok(ticket) => ticket,
                Err(f) => {
                    crate::stdlib::support::tasks::returned(g, lent);
                    return sk_runtime::host::rejected_with(g, f.to_js(g));
                }
            };
            let held = scope.clone();
            let (promise, job) = task(
                g,
                what,
                lent,
                move || {
                    let _ticket = ticket;
                    checked(held, what, work)
                },
                answer,
            );
            submit_for(&scope, job);
            promise
        }
    }

    pub(super) fn scope_of(g: *mut c_void) -> Scope {
        crate::permissions::of(owner(g))
    }

    /// A call of an isolate on its way to a worker: its place among the isolate's waiting calls
    /// and the bytes it carries, both given back when the call is done or dropped.
    pub(super) struct Ticket {
        scope: Arc<crate::permissions::Scope>,
        bytes: usize,
    }

    impl Drop for Ticket {
        fn drop(&mut self) {
            self.scope
                .fs_jobs
                .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            self.scope.release(self.bytes);
        }
    }

    pub(super) fn admit(
        scope: &Scope,
        what: &str,
        bytes: usize,
    ) -> Result<Option<Ticket>, Failure> {
        use std::sync::atomic::Ordering;
        let Some(scope) = scope else { return Ok(None) };
        if scope
            .fs_jobs
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < ISOLATE_JOBS).then_some(n + 1)
            })
            .is_err()
        {
            return Err(Failure::new(
                "QuotaExceededError",
                "EAGAIN",
                format!("{what}: the isolate already has {ISOLATE_JOBS} file calls waiting; await some before starting more"),
            ));
        }
        if !scope.reserve(bytes) {
            scope.fs_jobs.fetch_sub(1, Ordering::AcqRel);
            return Err(Failure::new(
                "QuotaExceededError",
                "ENOMEM",
                format!("{what}: the data is more than the isolate's byte budget has left; write it in smaller parts"),
            ));
        }
        Ok(Some(Ticket {
            scope: scope.clone(),
            bytes,
        }))
    }

    pub(super) fn checked<R>(scope: Scope, what: &str, work: impl FnOnce(&Check) -> R) -> R {
        let grants = Grants {
            isolate: scope,
            ..Grants::current()
        };
        work(&Check::new(what, &grants))
    }

    pub(super) unsafe fn path_arg(
        g: *mut c_void,
        v: u64,
        what: &str,
        name: &str,
    ) -> Result<PathBuf, Bad> {
        unsafe {
            if kind(g, v) != KIND_STRING {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: {name} must be a string"),
                )
                .into());
            }
            let units = read_string16(g, v).ok_or(Bad::Thrown)?;
            let Ok(text) = String::from_utf16(&units) else {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: {name} has a lone surrogate, which no file name holds"),
                )
                .into());
            };
            let grants = Grants {
                isolate: scope_of(g),
                ..Grants::listed()
            };
            Ok(Check::new(what, &grants).path(&text)?)
        }
    }

    unsafe fn date(g: *mut c_void, ms: Option<f64>) -> Js<u64> {
        unsafe {
            match ms {
                Some(ms) => construct(g, get(g, glue::rjs_global(g), "Date"), &[enc_f64(ms)]),
                None => Ok(NULL),
            }
        }
    }

    pub(super) unsafe fn info_object(g: *mut c_void, info: Info) -> Js<u64> {
        unsafe {
            let o = new_object(g, UNDEF);
            define(g, o, "kind", js_string(g, info.kind.name()), 0);
            define(g, o, "size", enc_f64(info.size as f64), 0);
            define(g, o, "modified", date(g, Some(info.modified))?, 0);
            define(g, o, "created", date(g, info.created)?, 0);
            define(g, o, "accessed", date(g, info.accessed)?, 0);
            define(g, o, "readonly", enc_bool(info.readonly), 0);
            Ok(o)
        }
    }

    /// What `write` and `append` take, read before the call leaves the JS thread. A `NativeBuffer`
    /// is lent, detached until it comes back; anything else is copied.
    pub(super) unsafe fn payload(
        g: *mut c_void,
        v: u64,
        bag: u64,
        what: &str,
    ) -> Result<(Payload, Option<u64>), Bad> {
        unsafe {
            if kind(g, v) == KIND_STRING {
                let text = read_string(g, v).ok_or(Bad::Thrown)?;
                let label = opt(g, bag, "encoding")?;
                let bytes = if label == UNDEF {
                    text.into_bytes()
                } else {
                    let encoding = crate::stdlib::encoding::encoding_for(
                        g,
                        label,
                        &format!("{what}: encoding"),
                    )?;
                    crate::stdlib::encoding::encode(&text, encoding)
                };
                return Ok((Payload::Bytes(bytes), None));
            }
            if let Some(view) = buffer_source(g, v) {
                return Ok((Payload::Bytes(view.bytes().to_vec()), None));
            }
            match memory::send(g, v) {
                Ok(Some(region)) => {
                    redjs_protect(g, v);
                    return Ok((Payload::Native(region), Some(v)));
                }
                Ok(None) => {}
                Err(problem) => {
                    return Err(Failure::argument(
                        "InvalidStateError",
                        format!("{what}: {problem}"),
                    )
                    .into())
                }
            }
            if let Some(range) = sk_runtime::redjs::webapi::blob::range_of(g, v) {
                return Ok((Payload::Blob(range), None));
            }
            Err(Failure::argument(
                "TypeError",
                format!("{what}: the data must be a string, an ArrayBuffer, a typed array, a DataView, a NativeBuffer or a Blob"),
            )
            .into())
        }
    }

    std_fn!(fn read_bytes(g, args) {
        let what = "fs.readBytes";
        let v = args.arg(0).0;
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            Ok(run(g, what, None, move |c| ops::read_bytes(c, &path), |g, bytes| unsafe { uint8_array(g, bytes) }))
        }))
    });

    std_fn!(fn read_text(g, args) {
        let what = "fs.readText";
        let (v, bag) = (args.arg(0).0, args.arg(1).0);
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            let label = opt(g, bag, "encoding")?;
            let encoding = if label == UNDEF {
                encoding_rs::UTF_8
            } else {
                crate::stdlib::encoding::encoding_for(g, label, &format!("{what}: encoding"))?
            };
            let fatal = flag(g, bag, "fatal")?;
            let name = encoding.name();
            Ok(run(
                g,
                what,
                None,
                move |c| {
                    let bytes = ops::read_bytes(c, &path)?;
                    ops::decode(&bytes, encoding, fatal).ok_or_else(|| {
                        Failure::argument(
                            "TypeError",
                            format!("{what}: {:?} is not valid {name}; leave out fatal to read it with U+FFFD in place of what does not decode", path.to_string_lossy()),
                        )
                        .at(&path)
                    })
                },
                |g, text| unsafe { Ok(js_string(g, &text)) },
            ))
        }))
    });

    unsafe fn write_like(
        g: *mut c_void,
        (v, data, bag): (u64, u64, u64),
        what: &'static str,
        appending: bool,
    ) -> u64 {
        unsafe {
            promised(g, || {
                let path = path_arg(g, v, what, "the path")?;
                let options = WriteOptions {
                    atomic: !appending && flag(g, bag, "atomic")?,
                    exclusive: !appending && flag(g, bag, "exclusive")?,
                    sync: flag(g, bag, "sync")?,
                };
                let (payload, lent) = payload(g, data, bag, what)?;
                Ok(run_holding(
                    g,
                    what,
                    lent,
                    payload.copied(),
                    move |c| {
                        if appending {
                            ops::append(c, &path, payload, options.sync)
                        } else {
                            ops::write(c, &path, payload, options)
                        }
                    },
                    resolved_undefined,
                ))
            })
        }
    }

    std_fn!(fn write(g, args) { Ok(write_like(g, (args.arg(0).0, args.arg(1).0, args.arg(2).0), "fs.write", false)) });
    std_fn!(fn append(g, args) { Ok(write_like(g, (args.arg(0).0, args.arg(1).0, args.arg(2).0), "fs.append", true)) });

    std_fn!(fn list(g, args) {
        let what = "fs.list";
        let v = args.arg(0).0;
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            let shown = shown(&path);
            Ok(run(g, what, None, move |c| ops::list(c, &path), move |g, entries| unsafe {
                let out = new_array(g);
                for (i, (name, kind)) in entries.into_iter().enumerate() {
                    let o = new_object(g, UNDEF);
                    define(g, o, "name", js_string(g, &name), 0);
                    define(g, o, "path", path_string(g, &shown.join(&name)), 0);
                    define(g, o, "kind", js_string(g, Kind::name(kind)), 0);
                    set_i(g, out, i as u32, o);
                }
                Ok(out)
            }))
        }))
    });

    /// The folder as the app named it, with the platform's separator.
    pub(super) fn shown(path: &Path) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(path.to_string_lossy().replace('/', "\\"))
        } else {
            path.to_path_buf()
        }
    }

    std_fn!(fn create_dir(g, args) {
        let what = "fs.createDir";
        let (v, bag) = (args.arg(0).0, args.arg(1).0);
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            let recursive = flag(g, bag, "recursive")?;
            Ok(run(g, what, None, move |c| ops::create_dir(c, &path, recursive), resolved_undefined))
        }))
    });

    unsafe fn name_part(g: *mut c_void, bag: u64, key: &str, what: &str) -> Result<String, Bad> {
        unsafe {
            let v = opt(g, bag, key)?;
            if v == UNDEF {
                return Ok(String::new());
            }
            let text = string(g, v, &format!("{what}: {key}"))?;
            if text.contains(['/', '\\', '\0']) {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: {key} {text:?} must be part of a name, without a separator"),
                )
                .into());
            }
            Ok(text)
        }
    }

    std_fn!(fn create_temp(g, args) {
        let what = "fs.createTemp";
        let bag = args.arg(0).0;
        Ok(promised(g, || {
            let directory = flag(g, bag, "directory")?;
            let prefix = name_part(g, bag, "prefix", what)?;
            let suffix = name_part(g, bag, "suffix", what)?;
            #[cfg(windows)]
            if sk_desktop::fs::check_name(&format!("{prefix}x{suffix}")).is_err() {
                return Err(Failure::argument(
                    "TypeError",
                    format!("{what}: {prefix:?} and {suffix:?} do not make a name Windows takes"),
                )
                .into());
            }
            Ok(run(
                g,
                what,
                None,
                move |c| ops::create_temp(c, directory, &prefix, &suffix),
                |g, path| unsafe { Ok(path_string(g, &path)) },
            ))
        }))
    });

    std_fn!(fn stat(g, args) {
        let what = "fs.stat";
        let (v, bag) = (args.arg(0).0, args.arg(1).0);
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            let follow = opt(g, bag, "followLinks")?;
            let follow = follow == UNDEF || to_bool(g, follow);
            Ok(run(g, what, None, move |c| ops::stat(c, &path, follow), |g, info| unsafe { info_object(g, info) }))
        }))
    });

    std_fn!(fn exists(g, args) {
        let what = "fs.exists";
        let v = args.arg(0).0;
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            Ok(run(g, what, None, move |c| ops::exists(c, &path), |_, there| Ok(enc_bool(there))))
        }))
    });

    std_fn!(fn read_link(g, args) {
        let what = "fs.readLink";
        let v = args.arg(0).0;
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            Ok(run(g, what, None, move |c| ops::read_link(c, &path), |g, target| unsafe { Ok(path_string(g, &target)) }))
        }))
    });

    std_fn!(fn real_path(g, args) {
        let what = "fs.realPath";
        let v = args.arg(0).0;
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            Ok(run(g, what, None, move |c| ops::real_path(c, &path), |g, real| unsafe { Ok(path_string(g, &real)) }))
        }))
    });

    std_fn!(fn space(g, args) {
        let what = "fs.space";
        let v = args.arg(0).0;
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            Ok(run(g, what, None, move |c| ops::space(c, &path), |g, s| unsafe {
                let o = new_object(g, UNDEF);
                define(g, o, "total", enc_f64(s.total as f64), 0);
                define(g, o, "free", enc_f64(s.free as f64), 0);
                define(g, o, "available", enc_f64(s.available as f64), 0);
                Ok(o)
            }))
        }))
    });

    std_fn!(fn rename(g, args) {
        let what = "fs.rename";
        let (from, to, bag) = (args.arg(0).0, args.arg(1).0, args.arg(2).0);
        Ok(promised(g, || {
            let from = path_arg(g, from, what, "from")?;
            let to = path_arg(g, to, what, "to")?;
            let overwrite = flag(g, bag, "overwrite")?;
            Ok(run(g, what, None, move |c| ops::rename(c, &from, &to, overwrite), resolved_undefined))
        }))
    });

    std_fn!(fn copy(g, args) {
        let what = "fs.copy";
        let (from, to, bag) = (args.arg(0).0, args.arg(1).0, args.arg(2).0);
        Ok(promised(g, || {
            let from = path_arg(g, from, what, "from")?;
            let to = path_arg(g, to, what, "to")?;
            let overwrite = flag(g, bag, "overwrite")?;
            let recursive = flag(g, bag, "recursive")?;
            Ok(run(g, what, None, move |c| ops::copy(c, &from, &to, overwrite, recursive), resolved_undefined))
        }))
    });

    std_fn!(fn remove(g, args) {
        let what = "fs.remove";
        let (v, bag) = (args.arg(0).0, args.arg(1).0);
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            let recursive = flag(g, bag, "recursive")?;
            let missing_ok = flag(g, bag, "missingOk")?;
            Ok(run(g, what, None, move |c| ops::remove(c, &path, recursive, missing_ok), resolved_undefined))
        }))
    });

    std_fn!(fn file(g, args) {
        let what = "fs.file";
        let v = args.arg(0).0;
        Ok(promised(g, || {
            let path = path_arg(g, v, what, "the path")?;
            Ok(run(g, what, None, move |c| ops::snapshot(c, &path), |g, s| unsafe {
                let Some(bytes) = s.bytes else {
                    if let Some(open) = s.opener {
                        let disk = sk_runtime::redjs::webapi::blob::DiskFile { path: s.path, size: s.size, mtime: s.modified };
                        return Ok(sk_runtime::redjs::webapi::file::create_scoped_file(g, disk, &s.name, open));
                    }
                    return Ok(sk_runtime::redjs::webapi::file::create_file(g, &s.path, &s.name, None, s.size, s.modified, ""));
                };
                let parts = new_array(g);
                set_i(g, parts, 0, uint8_array(g, bytes)?);
                let options = new_object(g, UNDEF);
                if let Some(ms) = s.modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
                    define(g, options, "lastModified", enc_f64(ms.as_millis() as f64), 0);
                }
                let class = get(g, glue::rjs_global(g), "File");
                crate::stdlib::support::construct(g, class, &[parts, js_string(g, &s.name), options])
            }))
        }))
    });

    /// In the order of `super::FUNCTIONS`.
    pub(super) const FUNCTIONS: [HostFn; 18] = [
        read_bytes,
        read_text,
        write,
        append,
        list,
        create_dir,
        create_temp,
        stat,
        exists,
        read_link,
        real_path,
        space,
        rename,
        copy,
        remove,
        file,
        super::handle::OPEN.1,
        super::watch::WATCH.1,
    ];
}
