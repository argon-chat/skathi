//! The contexts that can be paused, each on the thread it runs on: the window's, those of workers and
//! those of isolates with a VM of their own.

use super::*;
use crate::devtools::sources::Evaluation;
use redjs::context::{self, ContextId};
use redjs::webapi::messaging;
use std::collections::VecDeque;
use std::ffi::c_void;

/// A termination wakes a paused thread, so this only bounds what a lost wake would cost.
const LONGEST_NAP: Duration = Duration::from_secs(1);

pub(super) struct Agent {
    pub name: String,
    /// The window's has none: gpui wakes its thread.
    owner: Option<ContextId>,
    pub remote: Mutex<Option<engine::Remote>>,
    /// The pause under way, or 0.
    pub paused: AtomicU64,
    /// The evaluation it runs while paused, or 0.
    pub evaluation: AtomicU64,
    /// Its engine may do something else than the sessions want: [`sweep`] looks.
    pub stale: AtomicBool,
    /// The sessions changed and it has not looked since.
    pub behind: AtomicBool,
    /// None once the context is gone.
    inbox: Mutex<Option<VecDeque<Job>>>,
    kicked: AtomicBool,
}

thread_local! {
    static HERE: RefCell<Option<(Arc<Agent>, *mut c_void)>> = const { RefCell::new(None) };
}

impl Agent {
    fn new(name: String, owner: Option<ContextId>) -> Arc<Self> {
        Arc::new(Self {
            name,
            owner,
            remote: Mutex::new(None),
            paused: AtomicU64::new(0),
            evaluation: AtomicU64::new(0),
            stale: AtomicBool::new(false),
            behind: AtomicBool::new(false),
            inbox: Mutex::new(Some(VecDeque::new())),
            kicked: AtomicBool::new(false),
        })
    }

    pub fn is_main(&self) -> bool {
        self.owner.is_none()
    }

    pub fn pause(&self) -> Option<u64> {
        Some(self.paused.load(Ordering::SeqCst)).filter(|pause| *pause != 0)
    }

    pub fn remote(&self) -> MutexGuard<'_, Option<engine::Remote>> {
        self.remote.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn inbox(&self) -> MutexGuard<'_, Option<VecDeque<Job>>> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The sessions changed.
    pub fn outdate(&self) {
        self.stale.store(true, Ordering::SeqCst);
        self.behind.store(true, Ordering::SeqCst);
        self.kick();
    }

    /// Makes its thread look at its inbox and at the sessions, paused or not.
    pub fn kick(&self) {
        let Some(owner) = self.owner else {
            if self.pause().is_some() {
                wake();
            }
            return crate::devtools::signal_reads();
        };
        if self.kicked.swap(true, Ordering::SeqCst) {
            redjs::web::wake(owner);
        } else {
            messaging::run_on(owner, |_| serve());
        }
    }

    pub fn post(&self, job: Job) {
        match &mut *self.inbox() {
            Some(inbox) => inbox.push_back(job),
            None => return job.reply.send(err(gone(&self.name))),
        }
        self.kick();
    }

    pub fn take_job(&self) -> Option<Job> {
        if self.is_main() {
            return crate::devtools::take_job();
        }
        loop {
            let job = self.inbox().as_mut()?.pop_front()?;
            if crate::devtools::live(job.caller.generation) {
                return Some(job);
            }
            job.reply.send(err(crate::devtools::REVOKED));
        }
    }

    /// Stops this thread, which is not the window's, until `answer` ends the pause or something
    /// ends the context.
    pub fn wait(&self, pause: &engine::Pause, answer: impl Fn() -> Option<PauseEnd>) -> PauseEnd {
        let waker = redjs::web::waker(self.owner.expect("gpui waits for the window's"));
        let end = loop {
            if pause.is_ending() || QUITTING.load(Ordering::SeqCst) {
                break PauseEnd::Resume;
            }
            if let Some(end) = answer() {
                break end;
            }
            waker.wait(LONGEST_NAP);
        };
        // It may have taken one that was for the loop of the context.
        waker.wake();
        end
    }
}

pub(super) fn gone(name: &str) -> String {
    format!("`{name}` has ended")
}

pub(super) static MAIN_AGENT: LazyLock<Arc<Agent>> =
    LazyLock::new(|| Agent::new(MAIN.into(), None));

/// The context of this thread.
pub(super) fn here() -> Arc<Agent> {
    HERE.with_borrow(|here| here.as_ref().map(|(agent, _)| agent.clone()))
        .unwrap_or_else(|| MAIN_AGENT.clone())
}

/// Runs `f` with the context of this thread.
pub(super) fn in_context<R>(f: impl FnOnce(&Context) -> R) -> R {
    match HERE.with_borrow(|here| here.as_ref().map(|(_, g)| *g)) {
        // SAFETY: `started` was given it on this thread, and `ended` clears it before it goes.
        Some(g) => f(&unsafe { Context::from_raw(g) }),
        None => JsRuntime::with(|rt| f(rt.ctx())),
    }
}

/// Does what waits for a context that is not paused, as a task of its own.
fn serve() {
    let Some((agent, g)) = HERE.with_borrow(Clone::clone) else {
        return;
    };
    agent.kicked.store(false, Ordering::SeqCst);
    // The work of the debugger does not count as the task of an isolate, whose time is limited.
    let untimed = crate::stdlib::isolator::stop_clock;
    {
        let _clock = untimed();
        sweep();
    }
    while let Some(Job { caller, req, reply }) = agent.take_job() {
        match req.map(|req| req.command) {
            Err(message) => reply.send(err(message)),
            Ok(Command::Debug(args)) => {
                let _clock = untimed();
                match command(args, &caller, &reply) {
                    Ok((Some(data), _)) => reply.send(crate::devtools::ok(data)),
                    Ok((None, _)) => {}
                    Err(message) => reply.send(err(message)),
                }
            }
            Ok(Command::Eval(Eval { js: None, .. })) => reply.send(err("eval needs `js`")),
            Ok(Command::Eval(Eval {
                js: Some(js),
                settle,
                ..
            })) => {
                let call = Evaluation::new(reply.clone(), caller.generation);
                // SAFETY: the context of this thread.
                running(&reply, "eval", || unsafe {
                    call.run(g, js, None, settle == Some(true))
                })
            }
            Ok(_) => reply.send(refusal(0)),
        }
    }
}

/// Hands a job for another context than the window's to its thread. Any other comes back.
pub(in crate::devtools) fn route(job: Job) -> Option<Job> {
    let Ok(req) = &job.req else { return Some(job) };
    let wanted = match &req.command {
        Command::Debug(args) => &args.context,
        Command::Eval(args) => &args.source,
        _ => return Some(job),
    };
    let Some(name) = wanted.as_deref().filter(|name| !on_main(Some(name))) else {
        return Some(job);
    };
    let agent = shared().find(name).map(|known| {
        // The isolator runs what it can count, unless the debugger may have stopped it.
        let direct = known.attached || !name.starts_with("isolate:");
        (known.agent.clone(), direct)
    });
    match agent {
        Some((agent, direct)) if direct || matches!(req.command, Command::Debug(_)) => {
            agent.post(job);
            None
        }
        None if matches!(req.command, Command::Debug(_)) => {
            job.reply.send(err(gone(name)));
            None
        }
        _ => Some(job),
    }
}

/// A context begins on this thread, before any script of the app runs in it.
///
/// # Safety
/// `g` is a live context of this thread, until [`ended`].
pub(crate) unsafe fn started(name: String, label: String, g: *mut c_void) {
    let Some(owner) = context::id_of(g) else {
        return;
    };
    let agent = Agent::new(name, Some(owner));
    HERE.set(Some((agent.clone(), g)));
    let wanted = {
        let mut shared = shared();
        shared.contexts.push(Known::new(agent, label));
        !shared.sessions.is_empty()
    };
    if wanted {
        settle();
    }
    announce_contexts();
}

/// The context of this thread is about to be destroyed.
pub(crate) fn ended() {
    let Some(agent) = HERE.with_borrow(|here| here.as_ref().map(|(agent, _)| agent.clone())) else {
        return;
    };
    detach();
    let jobs = agent.inbox().take();
    for job in jobs.into_iter().flatten() {
        job.reply.send(err(gone(&agent.name)));
    }
    let moved: Vec<u32> = {
        let mut shared = shared();
        shared
            .contexts
            .retain(|known| known.agent.name != agent.name);
        shared.settled(&agent.name);
        let entries = shared.breakpoints.iter_mut();
        entries
            .filter_map(|entry| {
                entry
                    .found(&agent.name, None)
                    .then_some(entry.wire.breakpoint)
            })
            .collect()
    };
    HERE.take();
    for number in moved {
        announce_breakpoint(number);
    }
    announce_contexts();
}

/// An isolate that has no thread to pause here.
pub(crate) fn isolate_started(id: u64, label: &str, level: &str) {
    let why = match level {
        "realm" => {
            "it runs on the window's thread and pauses with \"main\": use that context to debug it"
        }
        "process" => "it runs in a process of its own, which the debugger does not reach",
        _ => return,
    };
    shared().others.push(proto::Context {
        context: format!("isolate:{id}"),
        label: label.to_owned(),
        paused: None,
        unavailable: Some(why.into()),
    });
    announce_contexts();
}

pub(crate) fn isolate_ended(id: u64) {
    let name = format!("isolate:{id}");
    let known = {
        let mut shared = shared();
        let before = shared.others.len();
        shared.others.retain(|other| other.context != name);
        shared.others.len() != before
    };
    if known {
        announce_contexts();
    }
}

/// A realm of the window's VM opened: it pauses with the window.
pub(crate) fn realm_opened(context: &Context) {
    if let Some(debugger) = debugger()
        && let Err(error) = debugger.add_context(context)
    {
        eprintln!("[debugger] an isolate cannot be debugged: {error}");
    }
}

fn announce_contexts() {
    if connection::wants_debug() {
        connection::debug_event(|| {
            Some(proto::Event::Contexts {
                contexts: shared().names(),
            })
        });
    }
}
