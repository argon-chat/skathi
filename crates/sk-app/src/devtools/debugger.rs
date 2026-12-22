//! `debug`: the debugger of the window's JavaScript, and what the devtools do while it is paused.
//!
//! It attaches when a session first needs it and detaches after the last one that does, since an
//! attached debugger makes every `await` slower. A pause runs gpui's native loop inside the call
//! into script, so nothing here may touch gpui's state until that returns.

use super::connection::{self, Destination};
use super::lines::{self, Code};
use super::maps::{self, internal, module_of, Map};
use super::{err, eval, wire, Command, Job, Reply};
use crate::js::{Context, Error as JsError, Value as JsValue};
use gpui_platform::pause::{self, PauseEnd, PauseWaker};
use redjs::debugger::{self as engine, Debugger, Exceptions, Reason, Resume, ScopeKind, Scripts};
use sk_devtools_proto::debug as proto;
use sk_devtools_proto::request::{Debug, Eval};
use sk_runtime::JsRuntime;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

const MAIN: &str = "main";
/// How long a named session outlives its last command.
const NAMED_LEASE: Duration = Duration::from_secs(5 * 60);
/// `wait` asks again after this: clients give up on a reply after ten seconds.
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// Pauses come back this long after a close request whose answer nobody reported.
const CLOSE_GRACE: Duration = Duration::from_secs(1);
/// How often a busy app is told that its last session is over.
const ABANDONED_TICK: Duration = Duration::from_millis(20);
/// How long `stop` tries: an evaluation may be in native code.
const LONGEST_STOP: Duration = Duration::from_secs(1);
const LONGEST_CODE: usize = 160;
/// How many places a step may pass over before it leaves the calls it is in, and then before the app
/// just runs on.
const LONGEST_WALK: u32 = 50_000;

#[derive(Clone)]
enum Owner {
    Named(String),
    Connection(Weak<()>),
}

impl Owner {
    fn of(args: &Debug, connection: &Weak<()>) -> Self {
        match args.session.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => Self::Named(name.to_owned()),
            None => Self::Connection(connection.clone()),
        }
    }
    fn name(&self) -> String {
        match self {
            Self::Named(name) => name.clone(),
            Self::Connection(_) => "connection".into(),
        }
    }
}

impl PartialEq for Owner {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Named(a), Self::Named(b)) => a == b,
            (Self::Connection(a), Self::Connection(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

struct Session {
    owner: Owner,
    /// How long it lasts without a command, and until when that is.
    lease: Option<(Duration, Instant)>,
    enabled: bool,
    statements: bool,
    exceptions: Exceptions,
}

impl Session {
    fn ended(&self, now: Instant) -> bool {
        let gone = matches!(&self.owner, Owner::Connection(c) if c.strong_count() == 0);
        gone || self.lease.is_some_and(|(_, until)| until <= now)
    }
}

struct Entry {
    owner: Owner,
    /// What the engine knows it by: one for each place, in each version of the file that is loaded.
    ids: Vec<engine::BreakpointId>,
    target: Target,
    /// The file as it was when `target.line` was a line of it.
    text: Option<std::sync::Arc<str>>,
    /// The version it was looked for in last.
    newest: Option<engine::ScriptId>,
    wire: proto::Breakpoint,
}

struct Waiter {
    reply: Destination,
    until: Instant,
}

/// What every thread may read. The UI thread alone ends sessions and changes breakpoints and the
/// pause. Its lock may be held while taking [`REMOTE`]'s, never the other way round.
struct Shared {
    sessions: Vec<Session>,
    breakpoints: Vec<Entry>,
    attached: bool,
    requested: bool,
    paused: Option<proto::Paused>,
    finished: Option<proto::Finished>,
    waiters: Vec<Waiter>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    sessions: Vec::new(),
    breakpoints: Vec::new(),
    attached: false,
    requested: false,
    paused: None,
    finished: None,
    waiters: Vec::new(),
});
/// A lease or a wait has a new deadline.
static CHANGED: Condvar = Condvar::new();
static WAKER: OnceLock<Mutex<PauseWaker>> = OnceLock::new();
static REMOTE: Mutex<Option<engine::Remote>> = Mutex::new(None);
/// The pause under way, or 0.
static PAUSED: AtomicU64 = AtomicU64::new(0);
/// The evaluation a paused app runs, or 0.
static EVALUATION: AtomicU64 = AtomicU64::new(0);
/// The tray asked the paused app to quit.
static QUIT: AtomicBool = AtomicBool::new(false);
/// The engine may do more than the sessions want: [`sweep`] looks.
static STALE: AtomicBool = AtomicBool::new(false);

/// Why nothing may pause though the debugger is attached.
#[derive(Clone, Copy, PartialEq)]
enum Quiet {
    No,
    /// A close request ended the pause and waits for its answer.
    Close(Instant),
    /// `location.reload()` ended the pause: until the app starts again.
    Reload,
    Quitting,
}

thread_local! {
    static DEBUGGER: RefCell<Option<Debugger>> = const { RefCell::new(None) };
    static PAUSE: RefCell<Option<engine::Pause>> = const { RefCell::new(None) };
    static STEP: Cell<Option<Resume>> = const { Cell::new(None) };
    static SELECTED: Cell<u32> = const { Cell::new(0) };
    /// Where a `step` with `to` runs to, and whose it is.
    static RUN_TO: RefCell<Option<(Owner, Vec<engine::BreakpointId>)>> = const { RefCell::new(None) };
    static WALK: RefCell<Option<Walk>> = const { RefCell::new(None) };
    static MAPS: RefCell<HashMap<String, KnownMap>> = RefCell::default();
    static CODES: RefCell<HashMap<engine::ScriptId, Rc<Code>>> = RefCell::default();
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
    static QUIET: Cell<Quiet> = const { Cell::new(Quiet::No) };
    static HUSHED: Cell<u32> = const { Cell::new(0) };
    /// The command the app is working on.
    static RUNNING: RefCell<Option<(Destination, &'static str)>> = const { RefCell::new(None) };
}

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn debugger() -> Option<Debugger> {
    DEBUGGER.with_borrow(Clone::clone)
}

const EMBEDDED: &str =
    "an app embedded in another program cannot be debugged yet: a pause would stop \
                        that program too. Run the app with `sk dev` to debug it";

pub(super) fn available() -> bool {
    !crate::embed::active()
}

pub(super) fn paused() -> Option<u64> {
    Some(PAUSED.load(Ordering::SeqCst)).filter(|pause| *pause != 0)
}

/// Makes the UI thread look at the sessions again, paused or not.
fn nudge() {
    if paused().is_some() {
        wake();
    }
    super::signal_reads();
}

pub(super) fn wake() {
    if let Some(waker) = WAKER.get() {
        waker.lock().unwrap_or_else(PoisonError::into_inner).wake();
    }
}

pub(super) fn connection_ended() {
    let ended =
        |session: &Session| matches!(&session.owner, Owner::Connection(c) if c.strong_count() == 0);
    let any = shared().sessions.iter().any(ended);
    if any {
        nudge();
        watch_deadlines();
    }
}

// -- sessions ---------------------------------------------------------------------------------------

impl Shared {
    fn session(&mut self, owner: &Owner) -> &mut Session {
        let at = self.sessions.iter().position(|s| s.owner == *owner);
        let at = at.unwrap_or_else(|| {
            let lease = matches!(owner, Owner::Named(_))
                .then(|| (NAMED_LEASE, Instant::now() + NAMED_LEASE));
            self.sessions.push(Session {
                owner: owner.clone(),
                lease,
                enabled: false,
                statements: true,
                exceptions: Exceptions::None,
            });
            self.sessions.len() - 1
        });
        &mut self.sessions[at]
    }

    fn renew(&mut self, owner: &Owner) {
        for session in self.sessions.iter_mut().filter(|s| s.owner == *owner) {
            if let Some((time, until)) = &mut session.lease {
                *until = Instant::now() + *time;
            }
        }
    }

    fn end_sessions(&mut self, ended: impl Fn(&Session) -> bool) -> Vec<Owner> {
        let sessions = std::mem::take(&mut self.sessions).into_iter();
        let (ended, live) = sessions.partition::<Vec<_>, _>(|session| ended(session));
        self.sessions = live;
        if self.sessions.is_empty() {
            self.finished = None;
        }
        ended.into_iter().map(|session| session.owner).collect()
    }

    /// Whether the app may be stuck in script that only a session wanted.
    fn abandoned(&self, now: Instant) -> bool {
        self.attached && !self.sessions.is_empty() && self.sessions.iter().all(|s| s.ended(now))
    }

    fn needs_engine(&self, session: &Session) -> bool {
        session.enabled
            || session.exceptions != Exceptions::None
            || self.breakpoints.iter().any(|b| b.owner == session.owner)
    }

    fn exceptions(&self) -> Exceptions {
        let of = |wanted| self.sessions.iter().any(|s| s.exceptions == wanted);
        if of(Exceptions::All) {
            Exceptions::All
        } else if of(Exceptions::Uncaught) {
            Exceptions::Uncaught
        } else {
            Exceptions::None
        }
    }

    fn state(&self) -> proto::State {
        proto::State {
            context: MAIN.into(),
            attached: self.attached,
            requested: self.requested,
            paused: self.paused.clone(),
            exceptions: match self.exceptions() {
                Exceptions::None => "none",
                Exceptions::Uncaught => "uncaught",
                Exceptions::All => "all",
            }
            .into(),
            breakpoints: self.breakpoints.iter().map(|b| b.wire.clone()).collect(),
            finished: self.finished.clone(),
        }
    }
}

fn state() -> proto::Reply {
    proto::Reply::State(shared().state())
}

fn watch_deadlines() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("sk-debug-leases".into())
            .spawn(deadlines);
    });
    CHANGED.notify_all();
}

/// Answers the waits that are over and reports the sessions nobody renewed.
fn deadlines() {
    let mut reported: Option<Instant> = None;
    let mut abandoned = false;
    let mut shared = shared();
    loop {
        let now = Instant::now();
        let (late, waiting) = std::mem::take(&mut shared.waiters)
            .into_iter()
            .partition::<Vec<_>, _>(|waiter| waiter.until <= now);
        shared.waiters = waiting;
        if !late.is_empty() {
            let text = super::ok(proto::Reply::State(shared.state()));
            for waiter in late {
                waiter.reply.send(text.clone());
            }
        }
        let leases = || shared.sessions.iter().filter_map(|s| Some(s.lease?.1));
        let over = leases().filter(|until| *until <= now).max();
        if over > reported {
            reported = over;
            nudge();
        }
        // An app that is not busy ends the sessions within the first tick.
        if std::mem::replace(&mut abandoned, shared.abandoned(now)) && abandoned {
            interrupt();
        }
        let next = leases()
            .filter(|until| *until > now)
            .chain(shared.waiters.iter().map(|waiter| waiter.until))
            .chain(abandoned.then(|| now + ABANDONED_TICK))
            .min();
        shared = match next {
            Some(at) => {
                let wait = CHANGED.wait_timeout(shared, at.saturating_duration_since(now));
                wait.unwrap_or_else(PoisonError::into_inner).0
            }
            None => CHANGED.wait(shared).unwrap_or_else(PoisonError::into_inner),
        };
    }
}

/// Gets the UI thread out of an evaluation or a condition, and then to its next look at the
/// sessions: a condition in a loop would start over at once.
fn interrupt() {
    let remote = REMOTE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(remote) = remote.as_ref() {
        if paused().is_none() {
            remote.pause();
        }
        remote.stop_evaluation();
    }
}

/// Ends the sessions that are over and what they asked for. On the UI thread.
pub(super) fn sweep() {
    if let Quiet::Close(since) = QUIET.get()
        && since.elapsed() > CLOSE_GRACE
        && paused().is_none()
        && !crate::shutdown::is_closing()
    {
        QUIET.set(Quiet::No);
        apply_quiet();
    }
    let now = Instant::now();
    let (ended, requested) = {
        let mut shared = shared();
        if shared.sessions.is_empty() && !STALE.load(Ordering::SeqCst) {
            return;
        }
        (shared.end_sessions(|s| s.ended(now)), shared.requested)
    };
    if !ended.is_empty() {
        forget(|owner| ended.contains(owner));
        // What [`interrupt`] asked for.
        if !requested && let Some(debugger) = debugger() {
            debugger.cancel_pause();
        }
    }
    if STALE.swap(false, Ordering::SeqCst) || !ended.is_empty() {
        settle();
    }
}

/// Removes what ended sessions left in the engine.
fn forget(ended: impl Fn(&Owner) -> bool) {
    remove_breakpoints(|entry| ended(&entry.owner));
    let run_to = RUN_TO.with_borrow_mut(|to| to.take_if(|(owner, _)| ended(owner)));
    if let (Some((_, ids)), Some(debugger)) = (run_to, debugger()) {
        remove_all(&debugger, &ids);
    }
}

fn remove_all(debugger: &Debugger, ids: &[engine::BreakpointId]) {
    for &id in ids {
        debugger.remove_breakpoint(id);
    }
}

fn remove_breakpoints(which: impl Fn(&Entry) -> bool) -> usize {
    let gone: Vec<Entry> = {
        let mut shared = shared();
        let all = std::mem::take(&mut shared.breakpoints);
        let (gone, kept) = all.into_iter().partition(|entry| which(entry));
        shared.breakpoints = kept;
        gone
    };
    if let Some(debugger) = debugger() {
        for entry in &gone {
            remove_all(&debugger, &entry.ids);
        }
    }
    gone.len()
}

/// Brings the engine in line with what the sessions want, and lets go of it when that is nothing.
fn settle() {
    let (wanted, exceptions, statements, breakpoints) = {
        let shared = shared();
        let wanting: Vec<&Session> = shared
            .sessions
            .iter()
            .filter(|session| shared.needs_engine(session))
            .collect();
        (
            !wanting.is_empty(),
            shared.exceptions(),
            wanting.iter().any(|session| session.statements),
            !shared.breakpoints.is_empty(),
        )
    };
    let Some(debugger) = debugger() else { return };
    if wanted || paused().is_some() {
        debugger.set_pause_on_exceptions(exceptions);
        debugger.set_pause_on_debugger_statements(statements);
        // A script that is still to load has to be compiled to stop on its first run.
        debugger.set_keep_active(breakpoints);
    } else {
        detach();
    }
    announce_state();
}

fn detach() {
    *REMOTE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    if let Some(debugger) = DEBUGGER.take() {
        debugger.detach();
    }
    // The next debugger counts its breakpoints from the start again.
    RUN_TO.take();
    WALK.take();
    MAPS.take();
    CODES.take();
    let mut shared = shared();
    shared.attached = false;
    shared.requested = false;
}

fn attach() -> Result<Debugger, String> {
    if let Some(debugger) = debugger() {
        return Ok(debugger);
    }
    let waker = pause::waker().ok_or("this app cannot be paused here")?;
    let _ = WAKER.set(Mutex::new(waker));
    let debugger = JsRuntime::with(|rt| Debugger::attach(rt.ctx(), Host))
        .map_err(|e| format!("the debugger could not be attached: {e}"))?;
    *REMOTE.lock().unwrap_or_else(PoisonError::into_inner) = Some(debugger.remote());
    DEBUGGER.set(Some(debugger.clone()));
    shared().attached = true;
    apply_quiet();
    Ok(debugger)
}

fn apply_quiet() {
    if let Some(debugger) = debugger() {
        debugger.set_pauses_suppressed(QUIET.get() != Quiet::No || HUSHED.get() > 0);
    }
}

/// Runs what the devtools do for themselves in the app's context, where a stop would be in their code.
pub(super) fn hushed<R>(f: impl FnOnce() -> R) -> R {
    struct Hush;
    impl Drop for Hush {
        fn drop(&mut self) {
            HUSHED.set(HUSHED.get() - 1);
            apply_quiet();
        }
    }
    HUSHED.set(HUSHED.get() + 1);
    apply_quiet();
    let _hush = Hush;
    f()
}

/// The devtools were turned off: a paused app goes on, and the next look at the sessions detaches.
pub(super) fn revoke() {
    let waiters = {
        let mut shared = shared();
        shared.end_sessions(|_| true);
        std::mem::take(&mut shared.waiters)
    };
    for waiter in waiters {
        waiter.reply.send(err(super::REVOKED));
    }
    forget(|_| true);
    STALE.store(true, Ordering::SeqCst);
    if let Some(debugger) = debugger() {
        debugger.set_pause_on_exceptions(Exceptions::None);
        debugger.set_pause_on_debugger_statements(false);
        debugger.cancel_pause();
    }
    nudge();
}

// -- the end of a pause that something else than a command asks for -----------------------------------

fn quiet(why: Quiet) {
    if QUIET.get() == Quiet::No || why == Quiet::Quitting {
        QUIET.set(why);
    }
    apply_quiet();
}

/// Whether the app or its window is closing, once its handlers were asked.
pub(crate) fn close_answered(closing: bool) {
    if !closing && matches!(QUIET.get(), Quiet::Close(_)) {
        QUIET.set(Quiet::No);
        apply_quiet();
    }
}

/// The app closes. Its teardown needs the thread that is paused.
pub(crate) fn quitting() {
    quiet(Quiet::Quitting);
    gpui::pause::request_end(PauseEnd::Resume);
}

/// From any thread: the quit waits in a queue that a paused app does not read.
pub(crate) fn quit_asked() {
    if paused().is_some() {
        QUIT.store(true, Ordering::SeqCst);
        wake();
    }
}

/// `location.reload()`, which runs once script is off the stack.
pub(crate) fn reload_requested() {
    if paused().is_some() {
        quiet(Quiet::Reload);
        gpui::pause::request_end(PauseEnd::Resume);
    }
}

/// The old page is gone and the app starts again.
pub(crate) fn reloading() {
    if QUIET.get() == Quiet::Reload {
        QUIET.set(Quiet::No);
        apply_quiet();
    }
}

// -- the running command ------------------------------------------------------------------------------

/// Runs a command, whose client hears at once if it leads to a pause.
pub(super) fn running<R>(reply: &Destination, command: &'static str, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<(Destination, &'static str)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RUNNING.set(self.0.take());
        }
    }
    let _restore = Restore(RUNNING.replace(Some((reply.clone(), command))));
    f()
}

/// The result of a command whose client was told of the pause instead.
pub(super) fn finished(pause: u64, command: &'static str, text: &str) {
    let finished = proto::Finished {
        pause,
        command: command.into(),
        reply: serde_json::from_str(text).unwrap_or_default(),
    };
    {
        let mut shared = shared();
        if !shared.sessions.is_empty() {
            shared.finished = Some(finished.clone());
        }
    }
    announce(&proto::Event::Finished {
        context: MAIN.into(),
        finished,
    });
}

pub(super) fn refusal(pause: u64) -> String {
    refuse(
        pause,
        false,
        format!(
            "the app is paused in the debugger (pause {pause}), and this command needs it running. \
             `debug` with op \"resume\" lets it go on"
        ),
    )
}

fn refuse(pause: u64, pending: bool, error: String) -> String {
    super::proto::to_wire(&Reply::<()>::Error {
        ok: false,
        error,
        unavailable: true,
        paused: Some(pause),
        pending,
    })
}

fn announce(event: &proto::Event) {
    connection::debug_event(event);
}

fn announce_state() {
    if connection::wants_debug() {
        // A new subscription holds its lock while it takes this one: never both the other way round.
        let event = state_event();
        announce(&event);
    }
}

pub(super) fn state_event() -> proto::Event {
    proto::Event::State(shared().state())
}

// -- the engine's side ----------------------------------------------------------------------------------

struct Host;

impl engine::Handler for Host {
    fn script_parsed(&self, debugger: &Debugger, script: &engine::Script) {
        let wanted: Vec<u32> = shared()
            .breakpoints
            .iter()
            .filter(|entry| entry.target.is_for(script))
            .map(|entry| entry.wire.breakpoint)
            .collect();
        for number in wanted {
            bind(debugger, number, script, true);
            changed(debugger, |entry| entry.wire.breakpoint == number, |_| {});
        }
    }

    fn breakpoint_resolved(&self, debugger: &Debugger, id: engine::BreakpointId, _: engine::Place) {
        changed(debugger, |entry| entry.ids.contains(&id), |_| {});
    }

    fn logged(&self, context: &Context, id: engine::BreakpointId, value: JsValue) {
        let place = debugger().and_then(|debugger| {
            let at = *debugger.breakpoint_places(id).last()?;
            let script = debugger.script(at.script)?;
            Some(format!("@{}:{}:{}", script.url, at.line + 1, at.column + 1))
        });
        super::console::logged(context, value, place);
    }

    fn breakpoint_failed(&self, context: &Context, id: engine::BreakpointId, error: JsValue) {
        let Some(debugger) = debugger() else { return };
        let text = eval::thrown(context, error);
        let known = shared()
            .breakpoints
            .iter()
            .any(|entry| entry.ids.contains(&id) && entry.wire.error.as_ref() == Some(&text));
        if known {
            return;
        }
        let failed = |entry: &Entry| entry.ids.contains(&id);
        changed(&debugger, failed, |wire| {
            let what = if wire.log.is_some() {
                "expression"
            } else {
                "condition"
            };
            sk_tree::log::record(
                "warn",
                format!(
                    "[debugger] the {what} of breakpoint {} threw: {text}",
                    wire.breakpoint
                ),
            );
            wire.error = Some(text.clone());
        });
    }

    fn paused(&self, pause: &engine::Pause) -> Resume {
        let number = pause.number();
        let debugger = pause.debugger();
        if let Some(mut walk) = WALK.take()
            && pause.reason() == Reason::Step
            && let Some(next) = walk.go_on(pause)
        {
            WALK.set(Some(walk));
            return next;
        }
        let ran_to = RUN_TO.take().map(|(_, ids)| ids).unwrap_or_default();
        remove_all(debugger, &ran_to);
        QUIT.store(false, Ordering::SeqCst);
        let info = describe(pause, &ran_to);
        PAUSE.set(Some(pause.clone()));
        SELECTED.set(0);
        STEP.set(None);
        let waiters = {
            let mut shared = shared();
            shared.requested = false;
            shared.paused = Some(info.clone());
            PAUSED.store(number, Ordering::SeqCst);
            std::mem::take(&mut shared.waiters)
        };
        announce(&proto::Event::Paused {
            context: MAIN.into(),
            paused: info,
        });
        if let Some((reply, command)) = RUNNING.with_borrow(Clone::clone) {
            reply.hand_over(number, command, |pause| {
                refuse(
                    pause,
                    true,
                    format!(
                        "the app paused in the debugger (pause {pause}) while it ran `{command}`; \
                         the result follows after the resume"
                    ),
                )
            });
        }
        if !waiters.is_empty() {
            let text = super::ok(state());
            for waiter in waiters {
                waiter.reply.send(text.clone());
            }
        }

        let end = pause::run(Box::new(answer));

        PAUSE.take();
        {
            let mut shared = shared();
            shared.paused = None;
            PAUSED.store(0, Ordering::SeqCst);
        }
        announce(&proto::Event::Resumed {
            context: MAIN.into(),
            pause: number,
        });
        // What came too late for the pause, and a session that ended in it.
        STALE.store(true, Ordering::SeqCst);
        super::signal_reads();
        sk_runtime::frames::wake();
        match end {
            Ok(PauseEnd::Step) => STEP.take().unwrap_or(Resume::Over),
            Ok(PauseEnd::Close) => {
                quiet(Quiet::Close(Instant::now()));
                let _ = std::thread::Builder::new()
                    .name("sk-debug-close".into())
                    .spawn(|| {
                        std::thread::sleep(CLOSE_GRACE + Duration::from_millis(100));
                        super::signal_reads();
                    });
                Resume::Continue
            }
            Ok(PauseEnd::Quit) => {
                quitting();
                Resume::Continue
            }
            Ok(_) => Resume::Continue,
            Err(error) => {
                let line = format!("[debugger] did not stop at pause {number}: {error}");
                eprintln!("{line}");
                sk_tree::log::record("warn", line);
                Resume::Continue
            }
        }
    }
}

/// Brings the wire's copy of a breakpoint up to date and tells the subscribers.
fn changed(
    debugger: &Debugger,
    which: impl Fn(&Entry) -> bool,
    f: impl FnOnce(&mut proto::Breakpoint),
) -> Option<proto::Breakpoint> {
    let (number, ids, newest) = {
        let shared = shared();
        let entry = shared.breakpoints.iter().find(|entry| which(entry))?;
        (entry.wire.breakpoint, entry.ids.clone(), entry.newest)
    };
    let mut all: Vec<_> = ids
        .iter()
        .flat_map(|&id| debugger.breakpoint_places(id))
        .collect();
    // What stops in the code of an old version is no place in the file.
    if let Some(newest) = newest {
        all.retain(|at| at.script == newest);
    }
    let places = places(debugger, &all);
    let wire = {
        let mut shared = shared();
        let mut all = shared.breakpoints.iter_mut();
        let entry = all.find(|entry| entry.wire.breakpoint == number)?;
        entry.wire.places = places;
        f(&mut entry.wire);
        entry.wire.clone()
    };
    announce(&proto::Event::Breakpoint {
        context: MAIN.into(),
        breakpoint: wire.clone(),
    });
    Some(wire)
}

/// Answers what waits in the devtools' queue. The pause loop calls it, with gpui's state locked.
fn answer() -> Option<PauseEnd> {
    let end = loop {
        sweep();
        if shared().sessions.is_empty() {
            break Some(PauseEnd::Disconnect);
        }
        if QUIT.swap(false, Ordering::SeqCst) {
            break Some(PauseEnd::Close);
        }
        let Some(job) = super::take_job() else {
            break None;
        };
        let end = answer_job(job);
        if end.is_some() {
            break end;
        }
    };
    connection::broadcast_paused();
    end
}

fn answer_job(job: Job) -> Option<PauseEnd> {
    let pause = paused()?;
    let Job {
        connection,
        req,
        reply,
        ..
    } = job;
    let mut end = None;
    let text = match req {
        Err(message) => err(message),
        Ok(req) => match req.command {
            Command::Debug(args) => match command(args, &connection) {
                Ok((data, ends)) => {
                    end = ends;
                    super::ok(data)
                }
                Err(message) => err(message),
            },
            Command::Eval(args) if on_main(args.source.as_deref()) => {
                evaluating(|| evaluate_in_frame(args))
            }
            other => super::without_window(other).unwrap_or_else(|_| refusal(pause)),
        },
    };
    if end.is_some() {
        // A `wait` that follows this answer is for the next pause.
        shared().paused = None;
    }
    reply.send(text);
    end
}

fn on_main(source: Option<&str>) -> bool {
    source.is_none_or(|source| source.is_empty() || source == MAIN)
}

/// `eval` while paused: in the selected frame, answered as ever.
fn evaluate_in_frame(args: Eval) -> String {
    let Some(code) = args.js else {
        return err("eval needs `js`");
    };
    let Some(pause) = PAUSE.with_borrow(Clone::clone) else {
        return err("the pause is over");
    };
    let frame = engine::FrameId::from_parts(pause.number(), SELECTED.get());
    let result = JsRuntime::with(|rt| {
        eval::with_selected(rt.ctx(), args.node, |_| {
            let evaluated = pause.evaluate(frame, &code).map_err(|e| match e {
                engine::Error::Threw(value) => JsError::Exception(value),
                other => {
                    let text = other.to_string();
                    JsError::Exception(rt.ctx().error(0, &text))
                }
            })?;
            let value = pause
                .value(evaluated.value.id)
                .unwrap_or(JsValue::undefined());
            if evaluated.threw {
                Err(JsError::Exception(value))
            } else {
                Ok(value)
            }
        })
    });
    match result.map(|text| serde_json::from_str::<wire::Eval>(&text)) {
        Ok(Ok(value)) => super::ok(value),
        Ok(Err(e)) => err(e.to_string()),
        Err(e) => err(e),
    }
}

// -- commands -------------------------------------------------------------------------------------------

pub(super) enum Heard {
    Answer(String),
    /// The reply comes by itself.
    Later,
    /// For the UI thread.
    Queue,
}

/// On the connection's thread: what needs no script, and what must reach an app that is busy in one.
pub(super) fn hear(
    args: &Debug,
    generation: u64,
    connection: &Weak<()>,
    reply: &Destination,
) -> Heard {
    if !available() {
        return Heard::Answer(super::unavailable(EMBEDDED));
    }
    if let Some(context) = args.context.as_deref().filter(|c| !on_main(Some(c))) {
        return Heard::Answer(super::unavailable(format!(
            "`{context}` cannot be debugged: only \"main\", the window's context, is supported yet"
        )));
    }
    let owner = Owner::of(args, connection);
    let op = args.op.as_deref().unwrap_or("status");
    // Under the lock [`revoke`] takes once the generation is over: nothing here outlives it.
    let mut shared = shared();
    if !super::live(generation) {
        return Heard::Answer(err(super::REVOKED));
    }
    match op {
        "status" => {
            shared.renew(&owner);
            Heard::Answer(super::ok(proto::Reply::State(shared.state())))
        }
        "wait" => {
            let time = args.timeout_ms.unwrap_or(f64::INFINITY).max(0.0);
            let time = LONGEST_WAIT.min(Duration::from_millis(time.min(1e9) as u64));
            shared.session(&owner);
            shared.renew(&owner);
            if shared.paused.is_some() {
                return Heard::Answer(super::ok(proto::Reply::State(shared.state())));
            }
            shared.waiters.push(Waiter {
                reply: reply.clone(),
                until: Instant::now() + time,
            });
            drop(shared);
            watch_deadlines();
            Heard::Later
        }
        "stop" => {
            shared.renew(&owner);
            drop(shared);
            let stopped = stop_evaluation();
            Heard::Answer(super::ok(proto::Reply::Stopped(proto::Stopped { stopped })))
        }
        // Through the queue it would wait for the script it is to stop.
        "pause" if paused().is_none() => {
            let remote = REMOTE.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(remote) = remote.as_ref() {
                shared.session(&owner).enabled = true;
                shared.renew(&owner);
                shared.requested = true;
                remote.pause();
                let state = proto::Reply::State(shared.state());
                drop(shared);
                STALE.store(true, Ordering::SeqCst);
                nudge();
                watch_deadlines();
                return Heard::Answer(super::ok(state));
            }
            Heard::Queue
        }
        _ => Heard::Queue,
    }
}

/// Whether it ended one. It also ends a condition or a logpoint, and cannot tell.
fn stop_evaluation() -> bool {
    let running = EVALUATION.load(Ordering::SeqCst);
    let until = Instant::now() + LONGEST_STOP;
    loop {
        let remote = REMOTE.lock().unwrap_or_else(PoisonError::into_inner);
        if !remote.as_ref().is_some_and(|r| r.stop_evaluation()) || running == 0 {
            return false;
        }
        drop(remote);
        // The engine forgets a request that comes before the script began.
        std::thread::sleep(Duration::from_millis(5));
        if EVALUATION.load(Ordering::SeqCst) != running {
            return true;
        }
        if Instant::now() > until {
            return false;
        }
    }
}

/// Runs what evaluates script for the paused app, for [`stop_evaluation`].
fn evaluating<R>(f: impl FnOnce() -> R) -> R {
    static LAST: AtomicU64 = AtomicU64::new(0);
    EVALUATION.store(LAST.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
    let result = f();
    EVALUATION.store(0, Ordering::SeqCst);
    result
}

type Done = (proto::Reply, Option<PauseEnd>);

/// On the UI thread, in a pause or outside of one.
pub(super) fn command(args: Debug, connection: &Weak<()>) -> Result<Done, String> {
    let owner = Owner::of(&args, connection);
    let op = args.op.as_deref().unwrap_or("status");
    if op != "detach" && op != "disable" {
        let mut shared = shared();
        let session = shared.session(&owner);
        if let Some(ms) = args.lease_ms {
            let time = Duration::from_millis(ms.clamp(1000.0, 1e9) as u64);
            session.lease = Some((time, Instant::now() + time));
        }
        let leased = session.lease.is_some();
        shared.renew(&owner);
        drop(shared);
        if leased {
            watch_deadlines();
        }
    }
    if let (Some(asked), now) = (args.pause.map(|n| n as u64), paused())
        && now != Some(asked)
    {
        return Err(over(asked, now));
    }
    let reply = match op {
        "status" | "wait" => state(),
        "enable" => {
            attach()?;
            let mut shared = shared();
            let session = shared.session(&owner);
            session.enabled = true;
            session.statements = args.statements != Some(false);
            drop(shared);
            settle();
            state()
        }
        "detach" | "disable" => {
            shared().end_sessions(|session| session.owner == owner);
            forget(|ended| *ended == owner);
            settle();
            let end = shared()
                .sessions
                .is_empty()
                .then_some(PauseEnd::Disconnect)
                .filter(|_| paused().is_some());
            return Ok((ending(end), end));
        }
        "break" => return Ok((set_breakpoint(args, owner)?, None)),
        "unbreak" => {
            let id = args.breakpoint.map(|n| n as u32);
            let mine = |entry: &Entry| {
                entry.owner == owner && id.is_none_or(|id| entry.wire.breakpoint == id)
            };
            if remove_breakpoints(mine) == 0
                && let Some(id) = id
            {
                return Err(not_mine(id));
            }
            settle();
            state()
        }
        "exceptions" => {
            let mode = match args.mode.as_deref() {
                Some("none") => Exceptions::None,
                Some("uncaught") => Exceptions::Uncaught,
                Some("all") => Exceptions::All,
                _ => return Err("exceptions needs a `mode`: none, uncaught or all".into()),
            };
            if mode != Exceptions::None {
                attach()?;
            }
            shared().session(&owner).exceptions = mode;
            settle();
            state()
        }
        "pause" => {
            if paused().is_none() {
                let debugger = attach()?;
                {
                    let mut shared = shared();
                    // Steps after the pause need the engine too.
                    shared.session(&owner).enabled = true;
                    shared.requested = true;
                }
                settle();
                debugger.pause();
            }
            state()
        }
        "resume" => {
            current()?;
            let end = Some(PauseEnd::Resume);
            return Ok((ending(end), end));
        }
        "step" => {
            let pause = current()?;
            let kind = match args.kind.as_deref().unwrap_or("over") {
                "over" => Resume::Over,
                "into" => Resume::Into,
                "out" => Resume::Out,
                "to" => {
                    run_to(&pause, args, owner)?;
                    let end = Some(PauseEnd::Resume);
                    return Ok((ending(end), end));
                }
                other => {
                    return Err(format!(
                        "step cannot go `{other}`: use over, into, out or to"
                    ))
                }
            };
            STEP.set(Some(kind));
            WALK.set(Walk::from(&pause, kind));
            let end = Some(PauseEnd::Step);
            return Ok((ending(end), end));
        }
        "select" => {
            let pause = current()?;
            let frame = frame(&pause, &args)?;
            pause.this(frame).map_err(|e| e.to_string())?;
            SELECTED.set(frame.to_parts().1);
            proto::Reply::Stack(stack(&pause, &args)?)
        }
        "stack" => proto::Reply::Stack(stack(&current()?, &args)?),
        "scopes" => proto::Reply::Scopes(scopes(&current()?, &args)?),
        "properties" => proto::Reply::Properties(properties(&current()?, &args)?),
        "eval" => {
            let code = args
                .expression
                .as_deref()
                .ok_or("eval needs an `expression`")?;
            let pause = current()?;
            let frame = frame(&pause, &args)?;
            proto::Reply::Evaluated(evaluating(|| evaluated(&pause, frame, code))?)
        }
        "set" => {
            let pause = current()?;
            proto::Reply::Evaluated(evaluating(|| set_variable(&pause, &args))?)
        }
        "scripts" => {
            let debugger = on()?;
            let mut newest: BTreeMap<(String, u32), Rc<engine::Script>> = BTreeMap::new();
            for script in debugger.scripts() {
                if !script.url.is_empty() && !loads_a_module(&script.url) {
                    let name = module_of(&script.url).unwrap_or(&script.url);
                    // Two scripts of one page share its URL.
                    newest.insert((name.to_owned(), script.start.0), script.clone());
                }
            }
            let mut scripts: Vec<_> = newest
                .into_values()
                .map(|script| proto::Script {
                    script: script.id.0,
                    url: script.url.clone(),
                    module: module_of(&script.url).map(str::to_owned),
                    lines: script.end.0 + 1 - script.start.0.min(script.end.0),
                    internal: internal(&script.url),
                })
                .collect();
            scripts.sort_by_key(|script| script.script);
            proto::Reply::Scripts(proto::Scripts { scripts })
        }
        "source" => proto::Reply::Source(source(&args)?),
        other => return Err(format!("debug has no op `{other}`")),
    };
    Ok((reply, None))
}

/// The state as it is once the pause ends that way.
fn ending(end: Option<PauseEnd>) -> proto::Reply {
    let mut state = shared().state();
    if end.is_some() {
        state.paused = None;
    }
    proto::Reply::State(state)
}

fn over(asked: u64, now: Option<u64>) -> String {
    match now {
        Some(now) => format!("pause {asked} is not under way; the app is at pause {now}"),
        None => format!("pause {asked} is over; the app is running"),
    }
}

fn not_mine(id: u32) -> String {
    let shared = shared();
    match shared
        .breakpoints
        .iter()
        .find(|entry| entry.wire.breakpoint == id)
    {
        Some(entry) => format!(
            "breakpoint {id} belongs to the session `{}`; name that `session` to remove it",
            entry.owner.name()
        ),
        None => format!("there is no breakpoint {id}"),
    }
}

fn current() -> Result<engine::Pause, String> {
    PAUSE
        .with_borrow(Clone::clone)
        .ok_or_else(|| "the app is not paused".into())
}

fn on() -> Result<Debugger, String> {
    debugger().ok_or_else(|| {
        "the debugger is off: turn it on with op \"enable\", or set a breakpoint".into()
    })
}

// -- places ----------------------------------------------------------------------------------------------

/// A source map and when it was written: the builder writes it again when the file changed and the
/// code made from it did not.
type KnownMap = (Option<SystemTime>, Result<Rc<Map>, &'static str>);

/// The map of a script, or why it has none.
fn map_of(script: &engine::Script) -> Result<Rc<Map>, &'static str> {
    let name = &script.source_map_url;
    let path = module_of(&script.url).and_then(|_| Map::path(name));
    let path = path.ok_or("it has no source map")?;
    let written = maps::modified(&path);
    MAPS.with_borrow_mut(|known| {
        // The builder removes old maps, and code that is still paused may need them.
        if let Some((at, map)) = known.get(name)
            && (*at == written || (written.is_none() && map.is_ok()))
        {
            return map.clone();
        }
        let map = match (written, Map::read(name)) {
            (None, _) => Err("the source map of this version is gone"),
            (_, None) => Err("its source map cannot be read"),
            (_, Some(map)) => Ok(Rc::new(map)),
        };
        let live = debugger().map(|debugger| debugger.scripts());
        known.retain(|name, _| live.iter().flatten().any(|s| s.source_map_url == *name));
        known.insert(name.clone(), (written, map.clone()));
        map
    })
}

fn code_of(debugger: &Debugger, script: engine::ScriptId) -> Option<Rc<Code>> {
    if let Some(code) = CODES.with_borrow(|known| known.get(&script).cloned()) {
        return Some(code);
    }
    let stops = debugger.places(script, (0, 0), (u32::MAX, 0)).ok()?;
    let stops = stops.into_iter().map(|at| (at.line, at.column)).collect();
    let code = Rc::new(Code::new(&debugger.source(script).ok()?, stops));
    CODES.with_borrow_mut(|known| {
        known.retain(|&id, _| debugger.script(id).is_some());
        known.insert(script, code.clone());
    });
    Some(code)
}

/// The source of a map that a module is made of; what it inlines comes along in others.
fn own_source(map: &Map, id: &str) -> u32 {
    let own = |file: &str| file.strip_suffix(id).is_some_and(|dir| dir.ends_with('/'));
    let at = map.sources.iter().position(|source| own(&source.file));
    at.unwrap_or(0) as u32
}

/// Code of the runtime or of a package.
fn library(script: &engine::Script) -> bool {
    internal(&script.url) || (module_of(&script.url).is_some() && script.source_map_url.is_empty())
}

/// `sk://<module id>`: the script that hands a module's code to the dev loader.
fn loads_a_module(url: &str) -> bool {
    module_of(url).is_none()
        && url
            .strip_prefix("sk://")
            .is_some_and(|rest| rest.contains('/'))
}

/// What a script is called whichever version it is: the id of a module, else its URL.
fn name_of(url: &str) -> &str {
    module_of(url).unwrap_or(url)
}

/// How well `wanted` tells the script of this [name](name_of): fully, by its absolute path, or by
/// the end of its path from the app's folder.
fn fits(name: &str, wanted: &str) -> Option<usize> {
    let wanted = wanted.replace('\\', "/");
    let wanted = wanted.trim_start_matches("./");
    if let Some(short) = name.strip_prefix("sk://") {
        return (!loads_a_module(name) && (name == wanted || short == wanted))
            .then_some(usize::MAX);
    }
    let ends = |long: &str, short: &str| {
        let rest = long.strip_suffix(short);
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
    };
    if name == wanted {
        Some(usize::MAX)
    } else if std::path::Path::new(wanted).is_absolute() {
        // The id of a file on another drive has its letter without the colon.
        ends(&wanted.replacen(':', "", 1), name).then_some(name.len())
    } else {
        ends(name, wanted).then_some(0)
    }
}

/// Whether a script is the one a person means by `wanted`: its URL, or what [`fits`] its name.
fn named(url: &str, wanted: &str) -> bool {
    url == wanted || fits(name_of(url), wanted).is_some()
}

/// The [name](name_of) of the one script that `wanted` means, if the app has it.
fn resolve(names: impl Iterator<Item = String>, wanted: &str) -> Result<Option<String>, String> {
    let names: BTreeSet<String> = names.collect();
    let fitting = names.iter().filter_map(|n| Some((fits(n, wanted)?, n)));
    let fitting: Vec<(usize, &String)> = fitting.collect();
    let best = fitting.iter().map(|(how, _)| *how).max();
    let mut found = fitting.iter().filter(|(how, _)| Some(*how) == best);
    match (found.next(), found.next()) {
        (Some((_, one)), None) => Ok(Some((*one).clone())),
        (Some(_), Some(_)) => {
            let some = fitting.iter().take(10);
            let some: Vec<_> = some.map(|(_, n)| format!("`{n}`")).collect();
            Err(format!(
                "`{wanted}` is the end of {} paths, such as {}. Name more of the one you mean",
                fitting.len(),
                some.join(", ")
            ))
        }
        _ => Ok(None),
    }
}

fn resolved(wanted: &str) -> Result<Option<String>, String> {
    let loaded = debugger().map(|debugger| debugger.scripts());
    let loaded = loaded.iter().flatten();
    let loaded = loaded.map(|script| name_of(&script.url).to_owned());
    resolve(loaded.chain(maps::modules()), wanted)
}

/// A place in a script, in the file it was written in if there is a map.
fn place(script: &engine::Script, at: lines::Generated) -> proto::Place {
    let (line, column) = (at.0 + 1, at.1 + 1);
    let mut place = proto::Place {
        script: script.id.0,
        module: module_of(&script.url).map(str::to_owned),
        url: script.url.clone(),
        file: None,
        line,
        column,
        generated: None,
        outdated: false,
        unmapped: None,
    };
    if internal(&script.url) {
        return place;
    }
    let map = match map_of(script) {
        Ok(map) => map,
        Err(why) => {
            place.unmapped = Some(why.into());
            return place;
        }
    };
    match lines::shown(&map, at).and_then(|at| Some((at, map.source(at)?))) {
        Some((at, source)) => {
            place.file = Some(source.file.clone());
            (place.line, place.column) = (at.line + 1, at.column + 1);
            place.generated = Some(proto::Position { line, column });
            place.outdated = source.outdated();
        }
        None => place.unmapped = Some("the compiler added this code".into()),
    }
    place
}

/// Of a file that was loaded again only the newest copy counts.
fn places(debugger: &Debugger, all: &[engine::Place]) -> Vec<proto::Place> {
    let mut newest: BTreeMap<String, Vec<proto::Place>> = BTreeMap::new();
    for at in all {
        let Some(script) = debugger.script(at.script) else {
            continue;
        };
        let place = place(&script, (at.line, at.column));
        let name = place.module.clone().unwrap_or_else(|| place.url.clone());
        let known = newest.entry(name).or_default();
        let version = known.first().map_or(place.script, |other| other.script);
        if version < place.script {
            known.clear();
        }
        if version <= place.script {
            known.push(place);
        }
    }
    newest.into_values().flatten().collect()
}

#[derive(Clone)]
struct Target {
    url: String,
    /// The [name](name_of) of the one it means, as soon as the app has such a script.
    name: Option<String>,
    /// Only this script, not every version of the file.
    script: Option<engine::ScriptId>,
    /// The line is one of the code the app runs.
    generated: bool,
    line: u32,
    column: Option<u32>,
}

fn target(args: &Debug, op: &str) -> Result<Target, String> {
    let number = |n: Option<f64>| n.filter(|n| *n >= 1.0 && *n < f64::from(u32::MAX));
    let line = number(args.line).ok_or_else(|| format!("{op} needs a `line`, from 1"))? as u32;
    let column = number(args.column).map(|n| n as u32);
    let (script, url, name) = match (&args.url, args.script) {
        (_, Some(id)) => {
            let id = engine::ScriptId(id as u32);
            let known = debugger().and_then(|d| d.script(id));
            let script = known.ok_or_else(|| format!("there is no script {}", id.0))?;
            (Some(id), script.url.clone(), None)
        }
        (Some(url), None) if !url.is_empty() => (None, url.clone(), resolved(url)?),
        _ => return Err(format!("{op} needs a `url` or a `script`")),
    };
    Ok(Target {
        url,
        name,
        script,
        generated: args.generated == Some(true),
        line,
        column,
    })
}

impl Target {
    fn is_for(&self, script: &engine::Script) -> bool {
        match (self.script, &self.name) {
            (Some(id), _) => id == script.id,
            (_, Some(name)) => name_of(&script.url) == name,
            _ => named(&script.url, &self.url),
        }
    }

    fn nowhere(&self) -> String {
        format!(
            "nothing in `{}` can stop at or after line {}",
            self.url, self.line
        )
    }

    /// Where to ask the engine to stop in one script.
    fn places(&self, debugger: &Debugger, script: &engine::Script) -> Vec<lines::Generated> {
        let (line, column) = (self.line - 1, self.column.map(|column| column - 1));
        let id = module_of(&script.url).filter(|_| !self.generated);
        let Some((id, map)) = id.and_then(|id| Some((id, map_of(script).ok()?))) else {
            return vec![(line, column.unwrap_or(0))];
        };
        let code = code_of(debugger, script.id);
        code.and_then(|code| code.find(&map, own_source(&map, id), line, column))
            .unwrap_or_default()
    }

    /// Sets it in one script.
    fn set(
        &self,
        debugger: &Debugger,
        script: &engine::Script,
        condition: Option<&String>,
        log: Option<&String>,
    ) -> Vec<engine::BreakpointId> {
        let set = |(line, column)| {
            let mut at = engine::Breakpoint::new(Scripts::One(script.id), line, column);
            at.condition = condition.cloned();
            // An array, to take several like `console.log`; the line break ends a trailing comment.
            at.log = log.map(|log| format!("[{log}\n]"));
            Some(debugger.set_breakpoint(at).ok()?.0)
        };
        let places = self.places(debugger, script);
        places.into_iter().filter_map(set).collect()
    }
}

fn set_breakpoint(args: Debug, owner: Owner) -> Result<proto::Reply, String> {
    let blank = |text: &String| text.trim().is_empty();
    if args.log.as_ref().is_some_and(blank) {
        return Err("`log` needs an expression".into());
    }
    let debugger = attach()?;
    let target = target(&args, "break").inspect_err(|_| settle())?;
    let scripts: Vec<_> = debugger
        .scripts()
        .into_iter()
        .filter(|script| target.is_for(script))
        .collect();
    // The line is one of the file as it is now, which the app may not run yet.
    let text = scripts
        .last()
        .filter(|_| !target.generated)
        .and_then(|script| {
            let map = map_of(script).ok()?;
            let own = own_source(&map, module_of(&script.url)?);
            let source = map.sources.get(own as usize)?;
            Some(maps::read_source(&source.file)?.into())
        });
    let number = LAST_ID.get() + 1;
    LAST_ID.set(number);
    let wire = proto::Breakpoint {
        breakpoint: number,
        session: owner.name(),
        url: target.url.clone(),
        line: target.line,
        column: target.column,
        condition: args.condition.filter(|text| !blank(text)),
        log: args.log,
        places: Vec::new(),
        note: None,
        error: None,
    };
    let nowhere = target.script.is_some().then(|| target.nowhere());
    shared().breakpoints.push(Entry {
        owner,
        ids: Vec::new(),
        target,
        text,
        newest: None,
        wire: wire.clone(),
    });
    for script in &scripts {
        bind(&debugger, number, script, false);
    }
    let mine = |entry: &Entry| entry.wire.breakpoint == number;
    let wire = changed(&debugger, mine, |_| {}).unwrap_or(wire);
    if let (true, Some(nowhere)) = (wire.places.is_empty(), nowhere) {
        remove_breakpoints(mine);
        settle();
        return Err(nowhere);
    }
    settle();
    Ok(proto::Reply::Breakpoint(wire))
}

/// Sets a breakpoint in a script it is for, at the line that the one asked for is there. `update`:
/// the script loads now, and the lines of the file are those of this version from here on.
fn bind(debugger: &Debugger, number: u32, script: &engine::Script, update: bool) {
    let entry = {
        let shared = shared();
        let mut all = shared.breakpoints.iter();
        let entry = all.find(|entry| entry.wire.breakpoint == number);
        entry.map(|e| (e.target.clone(), e.text.clone(), e.wire.clone()))
    };
    let Some((mut target, text, wire)) = entry else {
        return;
    };
    let map = module_of(&script.url).and_then(|id| Some((id, map_of(script).ok()?)));
    let now = map
        .as_ref()
        .filter(|_| !target.generated)
        .and_then(|(id, map)| {
            map.sources
                .get(own_source(map, id) as usize)?
                .text
                .as_deref()
        });
    let followed = match (&text, now) {
        (Some(text), Some(now)) => lines::follow(text, now, target.line - 1),
        _ => Some(target.line - 1),
    };
    let mut note = None;
    let ids = match followed {
        Some(line) => {
            target.line = line + 1;
            target.set(debugger, script, wire.condition.as_ref(), wire.log.as_ref())
        }
        None => {
            note = Some(format!(
                "line {} is gone from the version of `{}` the app runs",
                target.line, wire.url
            ));
            Vec::new()
        }
    };
    if ids.is_empty() && note.is_none() {
        note = Some(target.nowhere());
    }
    let mut shared = shared();
    let mut all = shared.breakpoints.iter_mut();
    let Some(entry) = all.find(|entry| entry.wire.breakpoint == number) else {
        return;
    };
    entry.ids.extend(ids);
    entry.newest = Some(script.id);
    if entry.target.script.is_none() && script.url != entry.target.url {
        entry.target.name = Some(name_of(&script.url).to_owned());
    }
    entry.wire.note = note;
    if let (Some(line), Some(now)) = (followed, now)
        && (update || text.is_none())
    {
        (entry.target.line, entry.wire.line) = (line + 1, line + 1);
        entry.text = Some(now.into());
    }
}

/// The app took the builder's changes. A file whose code stayed the same was not loaded again, but
/// its lines may have moved.
pub(crate) fn files_changed() {
    let Some(debugger) = debugger() else { return };
    let all: Vec<_> = shared()
        .breakpoints
        .iter()
        .filter_map(|entry| Some((entry.wire.breakpoint, entry.newest?, entry.ids.clone())))
        .collect();
    for (number, script, ids) in all {
        let gone: Vec<_> = ids
            .into_iter()
            .filter(|&id| debugger.breakpoint_places(id).is_empty())
            .collect();
        remove_all(&debugger, &gone);
        let script = debugger.script(script);
        let map = script.and_then(|s| Some((module_of(&s.url)?.to_owned(), map_of(&s).ok()?)));
        {
            let mut shared = shared();
            let mut all = shared.breakpoints.iter_mut();
            let Some(entry) = all.find(|entry| entry.wire.breakpoint == number) else {
                continue;
            };
            entry.ids.retain(|id| !gone.contains(id));
            let now = map.as_ref().and_then(|(id, map)| {
                let source = map.sources.get(own_source(map, id) as usize)?;
                source.text.as_deref()
            });
            if let (Some(text), Some(now)) = (&entry.text, now)
                && **text != *now
                && let Some(line) = lines::follow(text, now, entry.target.line - 1)
            {
                (entry.target.line, entry.wire.line) = (line + 1, line + 1);
                entry.text = Some(now.into());
            }
        }
        changed(&debugger, |entry| entry.wire.breakpoint == number, |_| {});
    }
}

fn run_to(pause: &engine::Pause, mut args: Debug, owner: Owner) -> Result<(), String> {
    if args.url.is_none() && args.script.is_none() {
        args.script = selected_script(pause).map(|script| f64::from(script.id.0));
    }
    let target = target(&args, "step to")?;
    let debugger = pause.debugger();
    let scripts = debugger.scripts().into_iter();
    let ids: Vec<_> = scripts
        .filter(|script| target.is_for(script))
        .flat_map(|script| target.set(debugger, &script, None, None))
        .collect();
    if ids.is_empty() {
        return Err(target.nowhere());
    }
    RUN_TO.set(Some((owner, ids)));
    Ok(())
}

// -- steps ------------------------------------------------------------------------------------------------

/// A step on its way: it passes over what the compiler added and through what is not the app's.
struct Walk {
    kind: Resume,
    from: (engine::ScriptId, lines::Generated),
    /// The statement it left, which the compiler may have made several of.
    origin: Option<maps::Origin>,
    /// How many calls there were then.
    depth: u32,
    /// The last stop was in a call from there.
    deeper: bool,
    /// It went on too long in calls: it leaves them and goes into none.
    leaving: bool,
    left: u32,
}

impl Walk {
    /// None for a step that begins in the runtime or a package, where it stops everywhere.
    fn from(pause: &engine::Pause, kind: Resume) -> Option<Self> {
        let page = pause.frames(0, 1).ok()?;
        let top = page.list.first()?;
        let script = pause.debugger().script(top.script?)?;
        let at = (top.line, top.column);
        (!library(&script)).then(|| Self {
            kind,
            from: (script.id, at),
            origin: map_of(&script)
                .ok()
                .and_then(|map| lines::written(&map, at)),
            depth: page.total,
            deeper: false,
            leaving: false,
            left: LONGEST_WALK,
        })
    }

    /// How to go on from here, or None if this is where the step ends.
    fn go_on(&mut self, pause: &engine::Pause) -> Option<Resume> {
        let page = pause.frames(0, 1).ok()?;
        let top = page.list.first()?;
        let script = top.script.and_then(|id| pause.debugger().script(id));
        let inside = self.kind == Resume::Into && page.total >= self.depth;
        let returned = std::mem::replace(&mut self.deeper, page.total > self.depth);
        let next = match script.filter(|script| !library(script)) {
            _ if self.leaving && page.total > self.depth => Resume::Out,
            // Into it, for the function of the app that it may call.
            None if inside => Resume::Into,
            None => Resume::Out,
            Some(script) => {
                let at = (top.line, top.column);
                let map = map_of(&script).ok()?;
                let origin = lines::written(&map, at);
                // A call returns into the middle of the statement that made it.
                let middle = || {
                    let code = code_of(pause.debugger(), script.id);
                    returned && code.is_some_and(|code| !code.stops_at(at))
                };
                let again = page.total == self.depth
                    && if origin == self.origin {
                        returned || (script.id, at) != self.from
                    } else {
                        middle()
                    };
                if origin.is_some() && !again {
                    return None;
                }
                if inside {
                    Resume::Into
                } else {
                    Resume::Over
                }
            }
        };
        self.left -= 1;
        if self.left > 0 {
            return Some(next);
        }
        if self.kind != Resume::Into {
            return Some(Resume::Continue);
        }
        self.kind = Resume::Over;
        self.leaving = true;
        self.left = LONGEST_WALK;
        let deeper = page.total > self.depth;
        Some(if deeper { Resume::Out } else { Resume::Over })
    }
}

fn selected_script(pause: &engine::Pause) -> Option<Rc<engine::Script>> {
    let frames = pause.frames(SELECTED.get(), 1).ok()?;
    pause.debugger().script(frames.list.first()?.script?)
}

/// The line of the selected frame, in its file or in the code the app runs.
fn selected_line(generated: bool) -> Option<u32> {
    let pause = PAUSE.with_borrow(Clone::clone)?;
    let page = pause.frames(SELECTED.get(), 1).ok()?;
    let at = frame_place(pause.debugger(), page.list.first()?)?;
    Some(match at.generated {
        Some(code) if generated => code.line,
        _ => at.line,
    })
}

fn source(args: &Debug) -> Result<proto::Source, String> {
    let debugger = on()?;
    let script = match (&args.url, args.script) {
        (_, Some(id)) => debugger.script(engine::ScriptId(id as u32)),
        (Some(url), None) => {
            let name = resolved(url)?;
            let mut scripts = debugger.scripts().into_iter();
            scripts.rfind(|s| match &name {
                Some(name) => name_of(&s.url) == name,
                None => named(&s.url, url),
            })
        }
        (None, None) => PAUSE
            .with_borrow(Clone::clone)
            .and_then(|p| selected_script(&p)),
    }
    .ok_or("there is no such script; op \"scripts\" lists them")?;
    let id = module_of(&script.url).filter(|_| args.generated != Some(true));
    let map = id.map(|id| (id, map_of(&script)));
    let unmapped = match &map {
        Some((_, Err(why))) if !library(&script) => Some((*why).to_owned()),
        _ => None,
    };
    let map = map.and_then(|(id, map)| Some((id, map.ok()?)));
    let written = map.as_ref().and_then(|(id, map)| {
        let source = map.sources.get(own_source(map, id) as usize)?;
        Some((source, source.text.clone()?))
    });
    let (file, outdated, text) = match written {
        Some((source, text)) => (Some(source.file.clone()), source.outdated(), text),
        None => {
            let text = debugger.source(script.id).map_err(|e| e.to_string())?;
            (None, false, text)
        }
    };
    let limit = args
        .limit
        .map_or(usize::MAX, |limit| limit.max(1.0) as usize);
    let first = match args.line {
        Some(line) => line.max(1.0) as u32,
        // The part around the frame.
        None if args.url.is_none() && args.script.is_none() => selected_line(file.is_none())
            .unwrap_or(1)
            .saturating_sub((limit / 2).min(u32::MAX as usize) as u32)
            .max(1),
        None => 1,
    };
    let lines = text.split('\n').count() as u32;
    let text: Vec<&str> = text
        .split('\n')
        .skip(first as usize - 1)
        .take(limit)
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    Ok(proto::Source {
        script: script.id.0,
        url: script.url.clone(),
        module: module_of(&script.url).map(str::to_owned),
        file,
        outdated,
        unmapped,
        line: first,
        lines,
        text: text.join("\n"),
    })
}

// -- what a pause shows ------------------------------------------------------------------------------------

fn describe(pause: &engine::Pause, ran_to: &[engine::BreakpointId]) -> proto::Paused {
    let debugger = pause.debugger();
    let reason = pause.reason();
    let breakpoint = match reason {
        Reason::Breakpoint(id) if !ran_to.contains(&id) => shared()
            .breakpoints
            .iter()
            .find(|entry| entry.ids.contains(&id))
            .map(|entry| entry.wire.breakpoint),
        _ => None,
    };
    let exception = match reason {
        Reason::Exception => pause.exception().ok().flatten().map(value),
        _ => None,
    };
    let top = pause
        .frames(0, 1)
        .ok()
        .and_then(|page| page.list.into_iter().next());
    let at = top.as_ref().and_then(|frame| frame_place(debugger, frame));
    proto::Paused {
        pause: pause.number(),
        reason: match reason {
            Reason::Breakpoint(id) if ran_to.contains(&id) => "step",
            Reason::Breakpoint(_) => "breakpoint",
            Reason::Exception => "exception",
            Reason::DebuggerStatement | Reason::Here => "debugger-statement",
            Reason::Step => "step",
            _ => "pause",
        }
        .into(),
        breakpoint,
        exception,
        function: top.map(|frame| frame.function).unwrap_or_default(),
        code: at
            .as_ref()
            .and_then(|at| line_of(debugger, at))
            .unwrap_or_default(),
        place: at,
    }
}

fn line_of(debugger: &Debugger, at: &proto::Place) -> Option<String> {
    let script = debugger.script(engine::ScriptId(at.script))?;
    let map = at.file.as_ref().and_then(|_| map_of(&script).ok());
    let source = match &map {
        Some(map) => {
            let mut sources = map.sources.iter();
            sources
                .find(|s| Some(&s.file) == at.file.as_ref())?
                .text
                .clone()?
        }
        None => debugger.source(script.id).ok()?,
    };
    let line = source.split('\n').nth(at.line as usize - 1)?.trim_end();
    if line.chars().count() <= LONGEST_CODE {
        return Some(line.trim_start().to_owned());
    }
    let before = (at.column as usize - 1).saturating_sub(LONGEST_CODE / 4);
    Some(line.chars().skip(before).take(LONGEST_CODE).collect())
}

fn frame_place(debugger: &Debugger, frame: &engine::Frame) -> Option<proto::Place> {
    let script = debugger.script(frame.script?)?;
    Some(place(&script, (frame.line, frame.column)))
}

fn limit(args: &Debug, default: u32) -> u32 {
    args.limit
        .map_or(default, |n| n.clamp(1.0, 10_000.0) as u32)
}

fn frame(pause: &engine::Pause, args: &Debug) -> Result<engine::FrameId, String> {
    let index = args.frame.map_or(SELECTED.get(), |n| n.max(0.0) as u32);
    Ok(engine::FrameId::from_parts(pause.number(), index))
}

fn stack(pause: &engine::Pause, args: &Debug) -> Result<proto::Stack, String> {
    let debugger = pause.debugger();
    let from = args.offset.map_or(0, |n| n.max(0.0) as u32);
    let page = pause
        .frames(from, limit(args, 100))
        .map_err(|e| e.to_string())?;
    let awaiting = pause.async_frames(50).map_err(|e| e.to_string())?;
    Ok(proto::Stack {
        pause: pause.number(),
        selected: SELECTED.get(),
        total: page.total,
        frames: page
            .list
            .into_iter()
            .map(|frame| {
                let place = frame_place(debugger, &frame);
                let script = frame.script.and_then(|id| debugger.script(id));
                proto::Frame {
                    frame: frame.id.to_parts().1,
                    internal: script.is_none_or(|script| library(&script)),
                    function: frame.function,
                    place,
                }
            })
            .collect(),
        awaiting: awaiting
            .into_iter()
            .map(|frame| proto::Awaiting {
                place: (frame.script.zip(frame.at))
                    .and_then(|(script, at)| Some(place(&*debugger.script(script)?, at))),
                function: match frame.function.strip_prefix("async ") {
                    Some(name) => name.to_owned(),
                    None => frame.function,
                },
            })
            .collect(),
    })
}

fn handle(id: engine::ValueId) -> String {
    let (pause, index) = id.to_parts();
    format!("{pause}.{index}")
}

fn value(preview: engine::Preview) -> proto::Value {
    let (kind, object) = match preview.kind {
        engine::Kind::Undefined => ("undefined", false),
        engine::Kind::Null => ("null", false),
        engine::Kind::Boolean => ("boolean", false),
        engine::Kind::Number => ("number", false),
        engine::Kind::String => ("string", false),
        engine::Kind::Symbol => ("symbol", false),
        engine::Kind::BigInt => ("bigint", false),
        engine::Kind::Function => ("function", true),
        _ => ("object", true),
    };
    let sized = kind == "string" || preview.size > 0;
    proto::Value {
        kind: kind.into(),
        text: preview.text,
        class: preview.class_name,
        size: sized.then_some(preview.size as f64),
        object: object.then(|| handle(preview.id)),
    }
}

fn scopes(pause: &engine::Pause, args: &Debug) -> Result<proto::Scopes, String> {
    let frame = frame(pause, args)?;
    let this = value(pause.this(frame).map_err(|e| e.to_string())?);
    let only = args.scope.map(|n| n as u32);
    let mut list = Vec::new();
    for (index, scope) in pause
        .scopes(frame)
        .map_err(|e| e.to_string())?
        .into_iter()
        .enumerate()
    {
        let index = index as u32;
        if only.is_some_and(|only| only != index) {
            continue;
        }
        let page = match scope.object {
            Some(_) => None,
            None => Some(
                pause
                    .variables(scope.id, limit(args, 100))
                    .map_err(|e| e.to_string())?,
            ),
        };
        list.push(proto::Scope {
            scope: index,
            kind: match scope.kind {
                ScopeKind::Closure => "closure",
                ScopeKind::Block => "block",
                ScopeKind::Catch => "catch",
                ScopeKind::With => "with",
                ScopeKind::FunctionName => "function-name",
                ScopeKind::Module => "module",
                ScopeKind::Script => "script",
                _ => "global",
            }
            .into(),
            local: scope.is_local,
            function: scope.name,
            total: page.as_ref().map(|page| page.total),
            variables: page
                .map(|page| page.list)
                .unwrap_or_default()
                .into_iter()
                .map(|variable| proto::Variable {
                    name: variable.name,
                    value: variable.value.map(value),
                    read_only: variable.is_read_only,
                })
                .collect(),
            object: scope.object.map(handle),
        });
    }
    if list.is_empty() {
        return Err("the frame has no such scope".into());
    }
    Ok(proto::Scopes {
        pause: pause.number(),
        frame: frame.to_parts().1,
        this,
        scopes: list,
    })
}

fn properties(pause: &engine::Pause, args: &Debug) -> Result<proto::Properties, String> {
    let object = args
        .object
        .as_deref()
        .ok_or("properties needs an `object`, from a value")?;
    let (number, index) = object
        .split_once('.')
        .and_then(|(pause, index)| Some((pause.parse().ok()?, index.parse().ok()?)))
        .ok_or_else(|| format!("`{object}` is not an object; use the `object` of a value"))?;
    if number != pause.number() {
        return Err(over(number, Some(pause.number())));
    }
    let id = engine::ValueId::from_parts(number, index);
    let found = pause
        .properties(id, limit(args, 200))
        .map_err(|e| e.to_string())?;
    let list = found.list.into_iter().map(|property| {
        let (data, getter, setter) = match property.value {
            engine::PropertyValue::Data(preview) => (Some(value(preview)), None, None),
            engine::PropertyValue::Accessor { getter, setter } => {
                (None, getter.map(handle), setter.map(handle))
            }
            _ => (None, None, None),
        };
        proto::Property {
            name: property.name,
            read_only: data.is_some() && !property.is_writable && !property.is_internal,
            value: data,
            getter,
            setter,
            symbol: property.is_symbol,
            internal: property.is_internal,
            hidden: !property.is_enumerable && !property.is_internal,
        }
    });
    Ok(proto::Properties {
        object: object.to_owned(),
        properties: list.collect(),
        total: found.total,
        prototype: found.prototype.map(value),
    })
}

fn evaluated(
    pause: &engine::Pause,
    frame: engine::FrameId,
    code: &str,
) -> Result<proto::Evaluated, String> {
    let result = pause.evaluate(frame, code).map_err(|e| e.to_string())?;
    Ok(proto::Evaluated {
        pause: pause.number(),
        frame: frame.to_parts().1,
        result: value(result.value),
        threw: result.threw,
    })
}

fn set_variable(pause: &engine::Pause, args: &Debug) -> Result<proto::Evaluated, String> {
    let name = args.name.as_deref().ok_or("set needs a `name`")?;
    let code = args
        .expression
        .as_deref()
        .ok_or("set needs an `expression` for the new value")?;
    let frame = frame(pause, args)?;
    let scope = match args.scope {
        Some(scope) => scope as u32,
        None => scope_of(pause, frame, name)?,
    };
    let new = pause.evaluate(frame, code).map_err(|e| e.to_string())?;
    let reply = proto::Evaluated {
        pause: pause.number(),
        frame: frame.to_parts().1,
        threw: new.threw,
        result: value(new.value.clone()),
    };
    if !new.threw {
        pause
            .set_variable(frame.scope(scope), name, new.value.id)
            .map_err(|e| match e {
                engine::Error::Threw(error) => JsRuntime::with(|rt| {
                    format!("setting it threw: {}", eval::thrown(rt.ctx(), error))
                }),
                other => format!("`{name}` was not set: {other}"),
            })?;
    }
    Ok(reply)
}

/// The innermost scope with a variable of that name.
fn scope_of(pause: &engine::Pause, frame: engine::FrameId, name: &str) -> Result<u32, String> {
    let scopes = pause.scopes(frame).map_err(|e| e.to_string())?;
    let mut global = None;
    for (index, scope) in scopes.iter().enumerate() {
        if scope.object.is_some() {
            if scope.kind == ScopeKind::Global {
                global = Some(index as u32);
            }
            continue;
        }
        let page = pause
            .variables(scope.id, u32::MAX)
            .map_err(|e| e.to_string())?;
        if page.list.iter().any(|variable| variable.name == name) {
            return Ok(index as u32);
        }
    }
    global.ok_or_else(|| format!("no scope of the frame has a variable `{name}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_named_by_url_or_module_path_and_never_by_its_loader() {
        let module = "sk://dev/3/src/App.vue";
        for wanted in [
            module,
            "src/App.vue",
            "./src/App.vue",
            "src\\App.vue",
            "App.vue",
        ] {
            assert!(named(module, wanted), "{wanted}");
        }
        assert!(!named(module, "pp.vue"));
        assert!(!named("sk://src/App.vue", "src/App.vue"));
        assert!(named("sk://app.prod.js", "app.prod.js"));
    }

    #[test]
    fn a_name_means_one_script_or_none() {
        let modules = [
            "src/index.ts",
            "src/lib/index.ts",
            "index.ts",
            "src/App.vue",
        ];
        let of = |wanted: &str, all: &[&str]| resolve(all.iter().map(|m| m.to_string()), wanted);
        assert_eq!(
            of("index.ts", &modules).unwrap().as_deref(),
            Some("index.ts")
        );
        assert!(of("index.ts", &modules[..2]).is_err());
        let one = of("lib/index.ts", &modules).unwrap();
        assert_eq!(one.as_deref(), Some("src/lib/index.ts"));
        let absolute = if cfg!(windows) {
            "C:/app/src/lib/index.ts"
        } else {
            "/app/src/lib/index.ts"
        };
        let one = of(absolute, &modules).unwrap();
        assert_eq!(one.as_deref(), Some("src/lib/index.ts"));
        assert_eq!(of("other.ts", &modules).unwrap(), None);
    }

    #[test]
    fn a_command_of_a_revoked_connection_starts_no_session() {
        let connection = std::sync::Arc::new(());
        for op in ["wait", "pause"] {
            let args = serde_json::from_value(serde_json::json!({ "op": op, "session": "late" }));
            let heard = hear(
                &args.unwrap(),
                u64::MAX,
                &std::sync::Arc::downgrade(&connection),
                &Destination::unread(),
            );
            assert!(matches!(heard, Heard::Answer(_)), "{op}");
            assert!(shared().sessions.is_empty(), "{op}");
        }
    }

    #[test]
    fn a_session_ends_with_its_connection_or_its_lease() {
        let now = Instant::now();
        let connection = std::sync::Arc::new(());
        let mut shared = Shared {
            sessions: Vec::new(),
            breakpoints: Vec::new(),
            attached: false,
            requested: false,
            paused: None,
            finished: None,
            waiters: Vec::new(),
        };
        shared.session(&Owner::Connection(std::sync::Arc::downgrade(&connection)));
        shared.session(&Owner::Named("ctl".into()));
        shared.session(&Owner::Named("ctl".into())).exceptions = Exceptions::Uncaught;
        assert_eq!(shared.sessions.len(), 2);
        assert_eq!(shared.exceptions(), Exceptions::Uncaught);
        let ended = |shared: &Shared, at| -> Vec<bool> {
            shared.sessions.iter().map(|s| s.ended(at)).collect()
        };
        assert_eq!(ended(&shared, now), [false, false]);
        drop(connection);
        assert_eq!(ended(&shared, now), [true, false]);
        assert_eq!(
            ended(&shared, now + NAMED_LEASE + Duration::from_secs(1)),
            [true, true]
        );
    }
}
