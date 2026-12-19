//! Work finished on other threads, settled on the thread of the context that asked for it: the
//! promise of a call, the argument errors that reject it, and the queue each context's pump drains.

#![cfg_attr(
    not(any(feature = "fs", feature = "serial", feature = "hid", feature = "usb")),
    allow(dead_code)
)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, Once};

use sk_runtime::host;
use sk_runtime::redjs::context::{self, ContextId};
use sk_runtime::redjs::ffi::redjs_unprotect;
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

use super::failure::Failure;
use super::{Js, Thrown};
use crate::stdlib::memory::{self, Region};

pub(crate) type Done = Box<dyn FnOnce() + Send>;
/// Called with `false` when no worker could take it: it then answers without doing the work.
pub(crate) type Job = Box<dyn FnOnce(bool) + Send>;

struct Queue {
    /// What waits for each context; a context with nothing waiting has no entry.
    items: BTreeMap<ContextId, Vec<Done>>,
    /// The contexts [`forget`] let go of that still report live. Once one does not, [`finish`]
    /// refuses it by that alone, under the same lock, so its id can leave the set.
    gone: BTreeSet<ContextId>,
}

static FINISHED: Mutex<Queue> = Mutex::new(Queue {
    items: BTreeMap::new(),
    gone: BTreeSet::new(),
});
/// Everything waiting, in every context.
static QUEUED: AtomicUsize = AtomicUsize::new(0);
static MAIN: AtomicU64 = AtomicU64::new(0);

fn queue() -> std::sync::MutexGuard<'static, Queue> {
    FINISHED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The window's context, which a frame and the background tick pump.
pub(crate) fn set_main(id: ContextId) {
    MAIN.store(id.0, Ordering::Release);
}

pub(crate) fn main() -> ContextId {
    ContextId(MAIN.load(Ordering::Acquire))
}

/// The context `g` is, the owner of what it starts.
pub(crate) fn owner(g: *mut c_void) -> ContextId {
    context::id_of(g).unwrap_or(ContextId(0))
}

/// Runs `done` on the thread of context `owner` at its next pump, which it wakes, a hidden window
/// too. Dropped when that context is gone.
pub(crate) fn finish(owner: ContextId, done: Done) {
    let refused = {
        let mut q = queue();
        if q.gone.contains(&owner) || !context::is_live(owner) {
            Some(done)
        } else {
            q.items.entry(owner).or_default().push(done);
            QUEUED.fetch_add(1, Ordering::AcqRel);
            None
        }
    };
    if refused.is_some() {
        dropped(1);
        return;
    }
    if owner == main() {
        crate::background::wake_completion();
    } else {
        sk_runtime::redjs::web::wake(owner);
    }
}

fn take(owner: ContextId) -> Vec<Done> {
    let mut q = queue();
    take_locked(&mut q, owner)
}

fn take_locked(q: &mut Queue, owner: ContextId) -> Vec<Done> {
    let taken = q.items.remove(&owner).unwrap_or_default();
    QUEUED.fetch_sub(taken.len(), Ordering::AcqRel);
    taken
}

/// Context `owner` is going away: what was queued for it, and what arrives for it later, is
/// dropped unrun.
pub(crate) fn forget(owner: ContextId) {
    let taken = {
        let mut q = queue();
        q.gone.insert(owner);
        q.gone.retain(|id| context::is_live(*id));
        take_locked(&mut q, owner)
    };
    dropped(taken.len());
    drop(taken);
}

#[cfg(test)]
pub(crate) fn tombstones() -> usize {
    queue().gone.len()
}

#[cfg(test)]
static DROPPED: AtomicUsize = AtomicUsize::new(0);

#[cfg_attr(not(test), allow(unused_variables))]
fn dropped(n: usize) {
    #[cfg(test)]
    DROPPED.fetch_add(n, Ordering::AcqRel);
}

/// The pump source that delivers each context its own results, registered once per process.
pub(crate) fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        sk_runtime::redjs::web::register_pump_source(sk_runtime::redjs::web::PumpSource {
            inflight: source_inflight,
            ready: source_ready,
            drain: source_drain,
        })
    });
}

// Work still running elsewhere is not waited for: the pump would spend its whole budget every frame
// while a long task or an open device is outstanding.
unsafe fn source_inflight(_: *mut c_void) -> bool {
    false
}

unsafe fn source_ready(g: *mut c_void) -> bool {
    if QUEUED.load(Ordering::Acquire) == 0 {
        return false;
    }
    let Some(id) = context::id_of(g) else {
        return false;
    };
    queue().items.contains_key(&id)
}

thread_local! {
    static SUBMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(any(feature = "sockets", feature = "sqlite"))]
pub(crate) fn submitted() {
    SUBMITTED.set(true);
}

unsafe fn source_drain(g: *mut c_void) -> usize {
    if QUEUED.load(Ordering::Acquire) == 0 {
        return 0;
    }
    let Some(id) = context::id_of(g) else {
        return 0;
    };
    if id != main() || !(crate::background::hidden_tick() || crate::background::between_frames()) {
        return unsafe { drain_batch(g, id) };
    }
    // A short operation submitted by a continuation can finish in the same wave.
    let until = std::time::Instant::now() + std::time::Duration::from_micros(500);
    let mut ran = 0;
    loop {
        SUBMITTED.set(false);
        ran += unsafe { drain_batch(g, id) };
        if !SUBMITTED.get() || std::time::Instant::now() >= until {
            return ran;
        }
        let ready_by = until.min(std::time::Instant::now() + std::time::Duration::from_micros(50));
        while QUEUED.load(Ordering::Acquire) == 0 {
            if std::time::Instant::now() >= ready_by {
                return ran;
            }
            std::hint::spin_loop();
        }
    }
}

unsafe fn drain_batch(g: *mut c_void, id: ContextId) -> usize {
    let mut finished = take(id).into_iter();
    let n = finished.len();
    let budget = sk_runtime::redjs::web::pump_budget_us();
    let start =
        (n > 1 && crate::background::between_frames() && budget != 0).then(std::time::Instant::now);
    while let Some(done) = finished.next() {
        // The pump calls this through `extern "C"`, where a panic would abort the process.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(done)).is_err() {
            eprintln!("[skathi] a std module result panicked while it settled");
        }
        unsafe { sk_runtime::redjs::web::checkpoint(g) };
        if finished.len() != 0
            && start.is_some_and(|t| t.elapsed().as_micros() >= u128::from(budget))
        {
            let ran = n - finished.len();
            let mut rest = finished.collect::<Vec<_>>();
            let mut q = queue();
            if !q.gone.contains(&id) && context::is_live(id) {
                QUEUED.fetch_add(rest.len(), Ordering::AcqRel);
                let items = q.items.entry(id).or_default();
                rest.append(items);
                *items = rest;
            }
            drop(q);
            if id == main() {
                crate::background::prompt();
            }
            return ran;
        }
    }
    n
}

/// Delivers what is queued for `g` now, as its pump would.
#[cfg(test)]
pub(crate) fn pump(g: *mut c_void) -> usize {
    unsafe { source_drain(g) }
}

/// How many results wait for `owner`.
pub(crate) fn queued_for(owner: ContextId) -> usize {
    queue().items.get(&owner).map_or(0, Vec::len)
}

pub(crate) fn queued() -> bool {
    QUEUED.load(Ordering::Acquire) != 0 && queued_for(main()) != 0
}

pub(crate) enum Bad {
    Failure(Failure),
    Thrown,
}

impl From<Failure> for Bad {
    fn from(f: Failure) -> Bad {
        Bad::Failure(f)
    }
}

impl From<Thrown> for Bad {
    fn from(_: Thrown) -> Bad {
        Bad::Thrown
    }
}

pub(crate) unsafe fn pending_exception(g: *mut c_void) -> u64 {
    unsafe {
        let mut error = UNDEF;
        glue::rjs_exception_pending(g, &mut error);
        error
    }
}

/// The promise `start` made, or one rejected with what was wrong with the arguments.
pub(crate) unsafe fn promised(g: *mut c_void, start: impl FnOnce() -> Result<u64, Bad>) -> u64 {
    unsafe {
        match start() {
            Ok(promise) => promise,
            Err(Bad::Failure(f)) => host::rejected_with(g, f.to_js(g)),
            Err(Bad::Thrown) => host::rejected_with(g, pending_exception(g)),
        }
    }
}

/// What `start` made, or the exception it raised thrown at the caller.
pub(crate) unsafe fn thrown(g: *mut c_void, start: impl FnOnce() -> Result<u64, Bad>) -> Js<u64> {
    unsafe {
        match start() {
            Ok(v) => Ok(v),
            Err(Bad::Failure(f)) => {
                glue::rjs_throw(g, f.to_js(g));
                Err(Thrown)
            }
            Err(Bad::Thrown) => Err(Thrown),
        }
    }
}

/// `work`, run where the job is taken, a panic or a job no thread took turned into a failure.
pub(crate) fn guarded<R>(
    what: &str,
    runs: bool,
    work: impl FnOnce() -> Result<R, Failure>,
) -> Result<R, Failure> {
    if !runs {
        return Err(Failure::new(
            "OperationError",
            "EIO",
            format!("{what}: the host could not start a thread to do the work"),
        ));
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| {
        Err(Failure::new(
            "InvalidStateError",
            "EIO",
            format!("{what}: the call failed inside the host"),
        ))
    })
}

pub(crate) type Settle<R> = Box<dyn FnOnce(Result<R, Failure>) + Send>;

/// A promise and what settles it from any thread: the outcome in, finished in `g`'s context,
/// `answer` making the value there. A lent `NativeBuffer` comes back first, whatever the outcome.
pub(crate) unsafe fn settled_by<R: Send + 'static>(
    g: *mut c_void,
    lent: Option<u64>,
    answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
) -> (u64, Settle<R>) {
    unsafe {
        let (promise, settler) = host::deferred(g);
        let owner = owner(g);
        let g = g as usize;
        let settle: Settle<R> = Box::new(move |result| {
            finish(
                owner,
                Box::new(move || {
                    let g = g as *mut c_void;
                    returned(g, lent);
                    match result {
                        Ok(value) => match answer(g, value) {
                            Ok(v) => settler.resolve(g, v),
                            Err(Thrown) => settler.reject(g, pending_exception(g)),
                        },
                        Err(f) => settler.reject(g, f.to_js(g)),
                    }
                }),
            )
        });
        (promise, settle)
    }
}

/// A promise and the job that settles it: `work` on a worker, `answer` making the value on the
/// thread of `g`'s context.
pub(crate) unsafe fn task<R: Send + 'static>(
    g: *mut c_void,
    what: &'static str,
    lent: Option<u64>,
    work: impl FnOnce() -> Result<R, Failure> + Send + 'static,
    answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
) -> (u64, Job) {
    unsafe {
        let (promise, settle) = settled_by(g, lent, answer);
        let job: Job = Box::new(move |runs| settle(guarded(what, runs, work)));
        (promise, job)
    }
}

/// A member of the options bag; a getter that throws stops the call before any work is queued.
pub(crate) unsafe fn opt(g: *mut c_void, bag: u64, name: &str) -> Result<u64, Bad> {
    unsafe {
        if !is_cell(bag) {
            return Ok(UNDEF);
        }
        let key = atom(g, name);
        let mut out = UNDEF;
        let failed = glue::rjs_get(g, bag, key, &mut out) != 0;
        glue::rjs_atom_free(g, key);
        if failed {
            glue::rjs_throw(g, out);
            return Err(Bad::Thrown);
        }
        Ok(out)
    }
}

pub(crate) unsafe fn flag(g: *mut c_void, bag: u64, name: &str) -> Result<bool, Bad> {
    unsafe { Ok(to_bool(g, opt(g, bag, name)?)) }
}

pub(crate) unsafe fn uint8_array(g: *mut c_void, bytes: Vec<u8>) -> Js<u64> {
    unsafe {
        let region = Region::from_vec(bytes);
        let Some(buffer) = memory::array_buffer(g, &region, true) else {
            return super::range_error(g, "the file is more than an ArrayBuffer holds");
        };
        super::construct(g, get(g, glue::rjs_global(g), "Uint8Array"), &[buffer])
    }
}

pub(crate) unsafe fn returned(g: *mut c_void, lent: Option<u64>) {
    unsafe {
        if let Some(v) = lent {
            memory::come_back(g, v);
            redjs_unprotect(g, v);
        }
    }
}

pub(crate) fn resolved_undefined(_: *mut c_void, _: ()) -> Js<u64> {
    Ok(UNDEF)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
    use sk_runtime::JsRuntime;

    use super::*;

    /// A worker running `body` from a `data:` URL, its messages pushed to `got`.
    const WORKER: &str = "globalThis.__worker = (body, got) => { \
         const w = new Worker('data:text/javascript,' + encodeURIComponent(body)); \
         w.onmessage = (e) => got.push(e.data); return w; };";

    const LINES: &str =
        "const lines = Array.from({ length: 20000 }, (_, i) => 'line ' + i).join('\\n') + '\\n';";

    fn pump_until(rt: &JsRuntime, done: &str) -> bool {
        let context = rt.ctx();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
            if context.eval(done).ok().and_then(|v| v.as_bool()) == Some(true) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }

    #[test]
    fn each_context_gets_its_own_results_with_two_workers_and_the_window_waiting() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let context = rt.ctx();
                let body = format!(
                    "{LINES} onmessage = async (e) => {{ \
                       const {{ TextDiff }} = __sk_std.text; \
                       const c = await TextDiff.changesAsync(lines, lines.replace('line ' + e.data + '\\n', 'x\\n')); \
                       const refused = (f) => {{ try {{ f(); return 'ok'; }} catch (err) {{ return err.name; }} }}; \
                       postMessage([e.data, c[0].oldStart, refused(() => __sk_std.app)]); }};"
                );
                context
                    .eval(&format!(
                        "{WORKER} (() => {{ {LINES} globalThis.__got = []; \
                         globalThis.__ws = [100, 200].map((n) => {{ const w = __worker({body:?}, __got); w.postMessage(n); return w; }}); \
                         __sk_std.text.TextDiff.changesAsync(lines, lines.replace('line 300\\n', 'x\\n')) \
                           .then((c) => __got.push(['window', c[0].oldStart])); }})(); 0"
                    ))
                    .unwrap();
                assert!(
                    pump_until(rt, "__got.length === 3"),
                    "every context heard back"
                );
                let got = context
                    .eval("JSON.stringify(__got.map(String).sort())")
                    .and_then(|v| context.read_string(v))
                    .unwrap();
                assert_eq!(
                    got,
                    r#"["100,100,NotSupportedError","200,200,NotSupportedError","window,300"]"#
                );
                context
                    .eval("__ws.forEach((w) => w.terminate()); 0")
                    .unwrap();
            })
        });
    }

    #[test]
    fn a_result_for_a_worker_that_is_gone_is_dropped() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let context = rt.ctx();
                let deadline = Instant::now() + Duration::from_secs(20);
                while !sk_runtime::redjs::webapi::worker::live_workers().is_empty() {
                    assert!(Instant::now() < deadline, "an earlier worker never ended");
                    rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                    std::thread::sleep(Duration::from_millis(2));
                }
                let before = DROPPED.load(Ordering::Acquire);
                let body = format!(
                    "{LINES} __sk_std.text.TextDiff.changesAsync(lines, lines + 'x').then(() => postMessage('settled')); close();"
                );
                context
                    .eval(&format!(
                        "{WORKER} globalThis.__heard = []; __worker({body:?}, __heard); 0"
                    ))
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(20);
                while DROPPED.load(Ordering::Acquire) == before {
                    assert!(Instant::now() < deadline, "the result was never dropped");
                    rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                    std::thread::sleep(Duration::from_millis(2));
                }
                rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                assert_eq!(
                    context
                        .eval("__heard.length")
                        .ok()
                        .and_then(|v| v.as_number()),
                    Some(0.0)
                );
            })
        });
    }

    #[test]
    fn the_ids_of_ended_workers_leave_the_tombstones() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let context = rt.ctx();
                let me = context.id().0;
                for _ in 0..5 {
                    context
                        .eval(&format!(
                            "{WORKER} for (let i = 0; i < 8; i++) __worker('close();', []); 0"
                        ))
                        .unwrap();
                    let deadline = Instant::now() + Duration::from_secs(20);
                    while sk_runtime::redjs::webapi::worker::live_workers()
                        .iter()
                        .any(|w| w.parent == me)
                    {
                        assert!(Instant::now() < deadline, "a worker never ended");
                        rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                forget(ContextId(u64::MAX));
                let left = tombstones();
                // Other tests' workers may be ending meanwhile; without pruning these 40 alone stay.
                assert!(left < 30, "{left} tombstones after 40 workers ended");
            })
        });
    }

    #[test]
    fn a_context_drains_only_what_it_asked_for() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                register();
                let other = sk_runtime::redjs::api::Context::new();
                let (mine, theirs) = (owner(rt.raw()), owner(other.raw()));
                let ran = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                for (who, name) in [(mine, "mine"), (theirs, "theirs")] {
                    let ran = ran.clone();
                    std::thread::spawn(move || {
                        finish(who, Box::new(move || ran.lock().unwrap().push(name)))
                    })
                    .join()
                    .unwrap();
                }
                pump(rt.raw());
                assert_eq!(*ran.lock().unwrap(), ["mine"]);
                assert_eq!(queued_for(theirs), 1);
                forget(theirs);
                assert_eq!(queued_for(theirs), 0);
                pump(other.raw());
                assert_eq!(*ran.lock().unwrap(), ["mine"]);
            })
        });
    }

    #[test]
    fn a_result_after_forget_is_dropped_while_the_context_is_still_live() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|_| {
                register();
                let other = sk_runtime::redjs::api::Context::new();
                let id = owner(other.raw());
                forget(id);
                assert!(context::is_live(id));
                let ran = std::sync::Arc::new(AtomicUsize::new(0));
                let counted = ran.clone();
                std::thread::spawn(move || {
                    finish(
                        id,
                        Box::new(move || {
                            counted.fetch_add(1, Ordering::AcqRel);
                        }),
                    )
                })
                .join()
                .unwrap();
                assert_eq!(queued_for(id), 0);
                pump(other.raw());
                assert_eq!(ran.load(Ordering::Acquire), 0);
            })
        });
    }

    #[test]
    fn a_result_that_panics_does_not_stop_the_ones_after_it() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|_| {
                register();
                let other = sk_runtime::redjs::api::Context::new();
                let id = owner(other.raw());
                let ran = std::sync::Arc::new(AtomicUsize::new(0));
                finish(id, Box::new(|| panic!("a result that panics")));
                let counted = ran.clone();
                finish(
                    id,
                    Box::new(move || {
                        counted.fetch_add(1, Ordering::AcqRel);
                    }),
                );
                assert_eq!(pump(other.raw()), 2);
                assert_eq!(ran.load(Ordering::Acquire), 1);
            })
        });
    }
}
