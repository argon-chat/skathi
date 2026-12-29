use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::{mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime};

use sk_desktop::power::{HoldError, Level, Owner};
use sk_runtime::host::{self, Settler};
use sk_runtime::redjs::context::ContextId;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::{abort, events, util::*};

#[cfg(all(feature = "power", not(feature = "mini")))]
use super::isolator::track_hold;
use super::support::failure::Failure;
use super::support::tasks::{self, opt, Bad};
use super::support::{self, *};
use super::time::span_ms;

pub(super) fn valid_reason(reason: &str) -> bool {
    !reason.trim().is_empty()
        && reason.chars().count() <= 200
        && !reason.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

type Request = Box<dyn Send>;
type Outcome = Result<Request, HoldError>;

#[cfg(all(feature = "power", feature = "mini"))]
fn track_hold(hold: sk_desktop::power::Hold) -> Request {
    Box::new(hold)
}

struct State {
    reason: String,
    level: Level,
    released: bool,
}

host_state!(state, new_hold, State, HOLD, "AwakeHold");

struct Pending {
    context: ContextId,
    object: u64,
    task: u64,
    timeout: Option<Duration>,
    settler: Settler,
    outcome: Arc<Mutex<Option<Outcome>>>,
}

impl Pending {
    unsafe fn reject(self, g: *mut c_void, failure: Failure) {
        unsafe {
            if self.task != UNDEF {
                redjs_unprotect(g, self.task);
            }
            redjs_unprotect(g, self.object);
            self.settler.reject(g, failure.to_js(g));
        }
    }
}

struct Acquisition {
    owner: ContextId,
    global: usize,
    id: u64,
    outcome: Weak<Mutex<Option<Outcome>>>,
}

impl Drop for Acquisition {
    fn drop(&mut self) {
        if self.outcome.strong_count() == 0 {
            return;
        }
        let (global, id) = (self.global, self.id);
        tasks::finish(
            self.owner,
            Box::new(move || {
                // SAFETY: the owner pump drops this callback when its context exits.
                unsafe { complete(global as *mut c_void, id) }
            }),
        );
    }
}

impl Acquisition {
    fn answer(self, result: Outcome) {
        if let Some(slot) = self.outcome.upgrade() {
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
        }
    }

    fn submit(self, level: Level, reason: String, source: Owner) {
        #[cfg(feature = "power")]
        if let Some(hold) = sk_desktop::power::try_share(level, &reason, source) {
            return self.answer(Ok(track_hold(hold)));
        }
        let job = Box::new(move || {
            if self.outcome.strong_count() != 0 {
                self.answer(acquire(level, &reason, source));
            }
        });
        #[cfg(test)]
        if tests::DROP_NEXT.replace(false) {
            return;
        }
        sk_desktop::power::enqueue(job);
    }
}

struct Live {
    context: ContextId,
    id: u64,
    request: Arc<Mutex<Option<Request>>>,
    _timer: Option<Timer>,
}

thread_local! {
    static WORKER: Cell<Option<u64>> = const { Cell::new(None) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
    static PENDING: RefCell<BTreeMap<u64, Pending>> = const { RefCell::new(BTreeMap::new()) };
    static LIVE: RefCell<BTreeMap<u64, Live>> = const { RefCell::new(BTreeMap::new()) };
}

fn acquire(level: Level, reason: &str, owner: Owner) -> Outcome {
    #[cfg(test)]
    if let Some(result) = tests::record(level, reason, owner) {
        return result;
    }
    #[cfg(feature = "power")]
    return match sk_desktop::power::hold(level, reason, owner) {
        Ok(hold) => Ok(track_hold(hold)),
        #[cfg(all(target_os = "linux", not(feature = "mini")))]
        Err(HoldError::Unsupported) if level == Level::Display => {
            super::isolator::host_display(reason)
        }
        Err(error) => Err(error),
    };
    #[cfg(not(feature = "power"))]
    {
        let _ = (level, reason, owner);
        Err(HoldError::Unsupported)
    }
}

fn failure(error: HoldError) -> Failure {
    match error {
        HoldError::Unsupported => Failure::new(
            "NotSupportedError",
            "ENOTSUP",
            "This host cannot prevent idle sleep at the requested level",
        ),
        HoldError::Refused => Failure::new(
            "NotAllowedError",
            "EACCES",
            "The system refused to prevent idle sleep",
        ),
    }
}

type Key = (SystemTime, ContextId, u64);
type Alarm = (Key, Option<tasks::Done>);
struct Timer(Key, mpsc::Sender<Alarm>);

impl Drop for Timer {
    fn drop(&mut self) {
        let _ = self.1.send((self.0, None));
    }
}

fn alarms(rx: mpsc::Receiver<Alarm>) {
    let mut due = BTreeMap::<Key, tasks::Done>::new();
    loop {
        let message = if let Some((&(at, _, _), _)) = due.first_key_value() {
            let Ok(left) = at.duration_since(SystemTime::now()) else {
                let (_, done) = due.pop_first().unwrap();
                done();
                continue;
            };
            // A monotonic wait may pause during suspend. Recheck wall time after resume.
            match rx.recv_timeout(left.min(Duration::from_secs(1))) {
                Ok(message) => message,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        } else if let Ok(message) = rx.recv() {
            message
        } else {
            break;
        };
        match message {
            (key, Some(done)) => {
                due.insert(key, done);
            }
            (key, None) => {
                due.remove(&key);
            }
        }
    }
}

fn timer(
    g: *mut c_void,
    object: u64,
    id: u64,
    delay: Duration,
    request: Weak<Mutex<Option<Request>>>,
) -> Timer {
    static QUEUE: OnceLock<mpsc::Sender<Alarm>> = OnceLock::new();
    let tx = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || alarms(rx));
        tx
    });
    let owner = tasks::owner(g);
    let key = (SystemTime::now() + delay, owner, id);
    let global = g as usize;
    let _ = tx.send((
        key,
        Some(Box::new(move || {
            let Some(request) = request.upgrade() else {
                return;
            };
            if request
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
                .is_some()
            {
                tasks::finish(
                    owner,
                    Box::new(move || {
                        if LIVE.with(|live| {
                            live.borrow()
                                .get(&object)
                                .is_some_and(|entry| entry.id == id)
                        }) {
                            // SAFETY: the owner pump runs on the JS thread and the same hold is protected.
                            unsafe { release(global as *mut c_void, object, Some("timeout")) };
                        }
                    }),
                );
            }
        })),
    ));
    Timer(key, tx.clone())
}

unsafe fn callback(g: *mut c_void, object: u64, f: HostFn) -> u64 {
    unsafe {
        let callback = make_fn(g, "", 1, f);
        slot_set(g, callback, "hold", object);
        callback
    }
}

unsafe fn release(g: *mut c_void, object: u64, cause: Option<&str>) {
    let Some(live) = LIVE.with(|live| live.borrow_mut().remove(&object)) else {
        return;
    };
    let expired = live
        .request
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
        .is_none();
    drop(live);
    unsafe {
        if let Ok(s) = state(g, object) {
            s.released = true;
        }
        let signal = slot_get(g, object, "signal");
        if signal != UNDEF {
            let listener = slot_get(g, object, "listener");
            let _ = call(
                g,
                get(g, signal, "removeEventListener"),
                signal,
                &[js_string(g, "abort"), listener],
            );
            slot_set(g, object, "signal", UNDEF);
            slot_set(g, object, "listener", UNDEF);
        }
        if let Some(cause) = cause {
            let cause = if expired { "timeout" } else { cause };
            let event = events::new_trusted_event(g, "release");
            define(g, event, "cause", js_string(g, cause), 1);
            events::dispatch(g, object, event);
        }
        redjs_unprotect(g, object);
    }
}

std_fn!(fn on_abort(g, args) {
    let object = slot_get(g, args.callee().0, "hold");
    let signal = slot_get(g, object, "signal");
    if signal != UNDEF && abort::is_aborted(g, signal) {
        release(g, object, Some("abort"));
    }
    Ok(UNDEF)
});

std_fn!(fn fulfilled(g, args) {
    release(g, slot_get(g, args.callee().0, "hold"), Some("release"));
    Ok(args.arg(0).0)
});

std_fn!(fn rejected(g, args) {
    release(g, slot_get(g, args.callee().0, "hold"), Some("release"));
    glue::rjs_throw(g, args.arg(0).0);
    Err(Thrown)
});

unsafe fn run_task(g: *mut c_void, object: u64, task: u64, settler: Settler) {
    unsafe {
        let result = call(g, task, UNDEF, &[object]);
        redjs_unprotect(g, task);
        match result {
            Ok(value) => {
                let chained = glue::rjs_promise_chain(
                    g,
                    value,
                    callback(g, object, fulfilled),
                    callback(g, object, rejected),
                );
                settler.resolve(g, chained);
            }
            Err(error) => {
                release(g, object, Some("release"));
                settler.reject(g, error);
            }
        }
    }
}

unsafe fn complete(g: *mut c_void, id: u64) {
    let Some(pending) = PENDING.with(|p| p.borrow_mut().remove(&id)) else {
        return;
    };
    let result = pending
        .outcome
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    let Some(result) = result else {
        let error = Failure::new(
            "OperationError",
            "EIO",
            "The host could not process the awake request",
        );
        return unsafe { pending.reject(g, error) };
    };
    let Pending {
        object,
        task,
        timeout,
        settler,
        ..
    } = pending;
    unsafe {
        let signal = slot_get(g, object, "signal");
        let result = if signal != UNDEF && abort::is_aborted(g, signal) {
            drop(result);
            Err(get(g, signal, "reason"))
        } else {
            result.map_err(|error| failure(error).to_js(g))
        };
        let request = match result {
            Ok(request) => request,
            Err(error) => {
                if let Ok(s) = state(g, object) {
                    s.released = true;
                }
                if task == UNDEF {
                    settler.reject(g, error);
                } else {
                    run_task(g, object, task, settler);
                }
                redjs_unprotect(g, object);
                return;
            }
        };
        let request = Arc::new(Mutex::new(Some(request)));
        let timer = timeout.map(|delay| timer(g, object, id, delay, Arc::downgrade(&request)));
        LIVE.with(|live| {
            live.borrow_mut().insert(
                object,
                Live {
                    context: tasks::owner(g),
                    id,
                    request,
                    _timer: timer,
                },
            )
        });
        if signal != UNDEF {
            let listener = callback(g, object, on_abort);
            slot_set(g, object, "listener", listener);
            let _ = call(
                g,
                get(g, signal, "addEventListener"),
                signal,
                &[js_string(g, "abort"), listener],
            );
        }
        if task == UNDEF {
            settler.resolve(g, object);
        } else {
            run_task(g, object, task, settler);
        }
    }
}

fn invalid(message: &str) -> Bad {
    Failure::argument("TypeError", format!("power.keepAwake: {message}")).into()
}

std_fn!(fn keep_awake(g, args) {
    Ok(tasks::promised(g, || {
        let bag = args.arg(0).0;
        if kind(g, bag) != KIND_OBJECT {
            return Err(invalid("provide options with a reason"));
        }
        let reason = string(g, opt(g, bag, "reason")?, "power.keepAwake: reason")?;
        if !valid_reason(&reason) {
            return Err(invalid("provide a nonblank reason of at most 200 characters without control or bidirectional formatting characters"));
        }
        let level = match opt(g, bag, "level")? {
            UNDEF => Level::System,
            v => match string(g, v, "power.keepAwake: level")?.as_str() {
                "system" => Level::System,
                "display" => Level::Display,
                _ => return Err(invalid("level must be system or display")),
            }
        };
        let timeout = match opt(g, bag, "timeout")? {
            UNDEF => None,
            v => {
                let ms = dec_f64(v).or_else(|| span_ms(g, v));
                let delay = ms.and_then(|ms| Duration::try_from_secs_f64(ms / 1000.0).ok())
                    .filter(|&d| SystemTime::now().checked_add(d).is_some())
                    .ok_or_else(|| invalid("use a finite, non-negative timeout in milliseconds or a TimeSpan"))?;
                Some(delay)
            }
        };
        let task = args.arg(1).0;
        if args.argc() > 1 && !events::is_callable(g, task) {
            return Err(invalid("the second argument must be a function"));
        }
        let signal = opt(g, bag, "signal")?;
        if signal != UNDEF {
            if !abort::is_signal(g, signal) {
                return Err(invalid("signal must be an AbortSignal"));
            }
            if abort::is_aborted(g, signal) {
                return Ok(host::rejected_with(g, get(g, signal, "reason")));
            }
        }

        let object = new_hold(g, State { reason: reason.clone(), level, released: false });
        redjs_protect(g, object);
        if signal != UNDEF { slot_set(g, object, "signal", signal); }
        if task != UNDEF { redjs_protect(g, task); }
        let (promise, settler) = host::deferred(g);
        let id = NEXT.with(|next| { next.set(next.get() + 1); next.get() });
        let outcome = Arc::new(Mutex::new(None));
        let weak = Arc::downgrade(&outcome);
        let owner = tasks::owner(g);
        PENDING.with(|p| p.borrow_mut().insert(id, Pending { context: owner, object, task, timeout, settler, outcome }));
        #[cfg(feature = "mini")]
        let source = WORKER.get().map_or(Owner::Page, Owner::Worker);
        #[cfg(not(feature = "mini"))]
        let source = if let Some(id) = super::isolator::isolate_id(g) {
            Owner::Isolate(id)
        } else if let Some(id) = WORKER.get() { Owner::Worker(id) } else { Owner::Page };
        Acquisition { owner, global: g as usize, id, outcome: weak }.submit(level, reason, source);
        Ok(promise)
    }))
});

std_fn!(fn hold_reason(g, args) {
    Ok(js_string(g, &state(g, args.this().0)?.reason))
});

std_fn!(fn hold_level(g, args) {
    Ok(js_string(g, match state(g, args.this().0)?.level {
        Level::System => "system",
        Level::Display => "display",
    }))
});

std_fn!(fn hold_released(g, args) {
    Ok(enc_bool(state(g, args.this().0)?.released))
});

std_fn!(fn hold_release(g, args) {
    let object = args.this().0;
    state(g, object)?;
    release(g, object, Some("release"));
    Ok(UNDEF)
});

std_fn!(fn get_onrelease(g, args) {
    let object = args.this().0;
    state(g, object)?;
    let handler = slot_get(g, object, "onrelease");
    Ok(if handler == UNDEF { NULL } else { handler })
});

std_fn!(fn set_onrelease(g, args) {
    let object = args.this().0;
    state(g, object)?;
    let handler = args.arg(0).0;
    slot_set(g, object, "onrelease", if events::is_callable(g, handler) { handler } else { NULL });
    Ok(UNDEF)
});

fn take_pending(context: ContextId) -> Vec<Pending> {
    PENDING.with(|p| {
        p.borrow_mut()
            .extract_if(.., |_, entry| entry.context == context)
            .map(|(_, entry)| entry)
            .collect()
    })
}

#[cfg(not(feature = "mini"))]
pub(super) unsafe fn forget_context(g: *mut c_void) {
    let context = tasks::owner(g);
    unsafe {
        for request in take_pending(context) {
            if request.task != UNDEF {
                redjs_unprotect(g, request.task);
            }
            redjs_unprotect(g, request.object);
            request.settler.abandon(g);
        }
        LIVE.with(|live| {
            for (object, _) in live
                .borrow_mut()
                .extract_if(.., |_, entry| entry.context == context)
            {
                redjs_unprotect(g, object);
            }
        });
    }
}

unsafe fn close_all(g: *mut c_void) {
    let context = tasks::owner(g);
    let pending = take_pending(context);
    let objects = LIVE.with(|live| {
        live.borrow()
            .iter()
            .filter_map(|(&object, entry)| (entry.context == context).then_some(object))
            .collect::<Vec<_>>()
    });
    unsafe {
        for object in objects {
            release(g, object, None);
        }
        for request in pending {
            let failure = Failure::new(
                "AbortError",
                "ECANCELED",
                "The page closed before the system answered the awake request",
            );
            request.reject(g, failure);
        }
    }
}

pub(super) fn set_worker(id: u64) {
    WORKER.set(Some(id));
}

pub(super) fn worker_exit() {
    PENDING.with(|p| p.borrow_mut().clear());
    LIVE.with(|live| live.borrow_mut().clear());
}

pub(super) unsafe fn install(g: *mut c_void, std: u64, profile: super::Profile) {
    unsafe {
        let target = get(g, get(g, host::global(g), "EventTarget"), "prototype");
        let hold = support::class(
            g,
            &ClassSpec {
                name: "AwakeHold",
                arity: 0,
                construct: None,
                parent_proto: target,
                methods: &[("release", 0, hold_release)],
                getters: &[
                    ("reason", hold_reason),
                    ("level", hold_level),
                    ("released", hold_released),
                ],
                accessors: &[("onrelease", get_onrelease, set_onrelease)],
            },
        );
        symbol_method(g, hold.proto, "dispose", "[Symbol.dispose]", hold_release);
        let power = support::class(
            g,
            &ClassSpec {
                name: "Power",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("keepAwake", 1, keep_awake)],
                getters: &[],
                accessors: &[],
            },
        );
        let module = new_object(g, UNDEF);
        define(g, module, "power", new_object(g, power.proto), 0);
        define(g, std, "power", module, 0);
        if profile == super::Profile::Main {
            crate::js::on_reload(|context| close_all(context.raw()));
            crate::js::on_shutdown(|context| close_all(context.raw()));
        }
    }
}

#[cfg(test)]
mod tests;
