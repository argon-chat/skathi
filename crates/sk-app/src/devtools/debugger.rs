//! `debug`: the debugger of the app's JavaScript, and what the devtools do while it is paused.
//!
//! It attaches when a session first needs it and detaches after the last one that does, since an
//! attached debugger makes every `await` slower. Sessions and breakpoints are the app's; the engine
//! has a debugger for every context, which only its own thread may touch. That thread is the one
//! that pauses. The window's runs gpui's native loop inside the call into script, so nothing here
//! may touch gpui's state until that returns.

mod agents;
mod dom;
mod names;

pub(super) use agents::route;
pub(crate) use agents::{ended, isolate_ended, isolate_started, realm_opened, started};

use super::connection::{self, Destination};
use super::lines::{self, Code};
use super::maps::{self, internal, module_of, Map};
use super::{err, eval, wire, Caller, Command, Job, Reply};
use crate::js::{Context, Error as JsError, Value as JsValue};
use crate::stdlib::diagnostics::debug_id;
use agents::{here, in_context, Agent, MAIN_AGENT};
use gpui_platform::pause::{self, PauseEnd, PauseWaker};
use redjs::debugger::{self as engine, Debugger, Exceptions, Reason, Resume, ScopeKind, Scripts};
use sk_devtools_proto::debug as proto;
use sk_devtools_proto::request::{Debug, Eval};
use sk_runtime::JsRuntime;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

const MAIN: &str = "main";
/// How long a named session outlives its last command.
const NAMED_LEASE: Duration = Duration::from_secs(5 * 60);
/// `wait` asks again after this: clients give up on a reply after ten seconds.
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// How long `break` waits for the other contexts to look for the place.
const LONGEST_SEARCH: Duration = Duration::from_millis(300);
/// Pauses come back this long after a close request whose answer nobody reported.
const CLOSE_GRACE: Duration = Duration::from_secs(1);
/// How long a context has to see that the last session is over before it is interrupted, at first
/// and at most: one that waits in native code does not hear of it.
const ABANDONED_TICK: Duration = Duration::from_millis(20);
const LONGEST_TICK: Duration = Duration::from_secs(1);
/// How long `stop` tries: an evaluation may be in native code.
const LONGEST_STOP: Duration = Duration::from_secs(1);
const LONGEST_CODE: usize = 160;
/// How often a pause that nobody asked for just now is reported as refused: it may be in a loop.
const REFUSAL_GAP: Duration = Duration::from_millis(500);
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
    /// Whether it was a connection that is closed.
    fn gone(&self) -> bool {
        matches!(self, Self::Connection(c) if c.strong_count() == 0)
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
        self.owner.gone() || self.lease.is_some_and(|(_, until)| until <= now)
    }
}

struct Entry {
    owner: Owner,
    target: Target,
    /// The file as it was when `target.line` was a line of it.
    text: Option<Arc<str>>,
    /// What each context found, by its name.
    found: Vec<(String, Found)>,
    wire: proto::Breakpoint,
}

#[derive(Clone, Default, PartialEq)]
struct Found {
    places: Vec<proto::Place>,
    note: Option<String>,
}

impl Entry {
    /// Takes in what a context found, or that it is gone. Whether that changed anything.
    fn found(&mut self, context: &str, found: Option<Found>) -> bool {
        let at = self.found.iter().position(|(name, _)| name == context);
        match (at, found) {
            (Some(at), Some(found)) => self.found[at].1 = found,
            (Some(at), None) => drop(self.found.remove(at)),
            (None, Some(found)) if context == MAIN => self.found.insert(0, (MAIN.into(), found)),
            (None, Some(found)) => self.found.push((context.into(), found)),
            (None, None) => {}
        }
        let all = || self.found.iter().map(|(_, found)| found);
        let places: Vec<_> = all().flat_map(|found| found.places.clone()).collect();
        let note = all().find_map(|found| found.note.clone());
        let note = note.filter(|_| places.is_empty());
        let same = self.wire.places == places && self.wire.note == note;
        (self.wire.places, self.wire.note) = (places, note);
        !same
    }
}

/// What the engine of a context knows a breakpoint by.
#[derive(Clone, Default)]
struct Bound {
    /// One for each place, in each version of the file that is loaded.
    ids: Vec<engine::BreakpointId>,
    /// The version it was looked for in last.
    newest: Option<engine::ScriptId>,
    note: Option<String>,
}

enum Awaited {
    /// A pause, of that context or of any.
    Pause(Option<String>),
    /// That these contexts looked for the place of a breakpoint.
    Breakpoint { number: u32, contexts: Vec<String> },
}

struct Waiter {
    reply: Destination,
    until: Instant,
    awaited: Awaited,
}

/// A context that can be paused.
struct Known {
    agent: Arc<Agent>,
    label: String,
    attached: bool,
    requested: bool,
    paused: Option<proto::Paused>,
    /// Why the last pause did not begin.
    refused: Option<String>,
    finished: Option<proto::Finished>,
}

impl Known {
    fn new(agent: Arc<Agent>, label: String) -> Self {
        Self {
            agent,
            label,
            attached: false,
            requested: false,
            paused: None,
            refused: None,
            finished: None,
        }
    }

    fn request(&mut self) {
        self.requested = true;
        self.refused = None;
    }
}

/// What every thread may read and change. What a context's engine does about it is up to the thread
/// of that context, in [`settle`]. Its lock may be held while taking that of an agent's `remote`,
/// never the other way round.
struct Shared {
    sessions: Vec<Session>,
    /// Who ended a session by which command. What they sent before may still be in another queue.
    detached: Vec<(Owner, u64)>,
    breakpoints: Vec<Entry>,
    /// Those at the window's elements.
    dom: Vec<dom::Entry>,
    last_breakpoint: u32,
    /// The window's is the first.
    contexts: Vec<Known>,
    /// The ones that cannot be paused, or only with another.
    others: Vec<proto::Context>,
    waiters: Vec<Waiter>,
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared::new()));
/// A lease or a wait has a new deadline.
static CHANGED: Condvar = Condvar::new();
static WAKER: OnceLock<Mutex<PauseWaker>> = OnceLock::new();
/// The tray asked the paused app to quit.
static QUIT: AtomicBool = AtomicBool::new(false);
/// The app closes: nothing pauses any more.
static QUITTING: AtomicBool = AtomicBool::new(false);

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
    /// The engine waits for the answer to a pause, and must not be let go of.
    static PAUSING: Cell<bool> = const { Cell::new(false) };
    /// The breakpoints this thread looked for, by their numbers.
    static BOUND: RefCell<BTreeMap<u32, Bound>> = const { RefCell::new(BTreeMap::new()) };
    static STEP: Cell<Option<Resume>> = const { Cell::new(None) };
    static SELECTED: Cell<u32> = const { Cell::new(0) };
    /// When it was last reported that the program around the app refused a pause, since the last one
    /// it allowed.
    static REFUSED: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The first call of the app's own code, where what stopped it is in a call further in.
    static ORIGIN: Cell<u32> = const { Cell::new(0) };
    /// Where a `step` with `to` runs to, and whose it is.
    static RUN_TO: RefCell<Option<(Owner, Vec<engine::BreakpointId>)>> = const { RefCell::new(None) };
    static WALK: RefCell<Option<Walk>> = const { RefCell::new(None) };
    static MAPS: RefCell<HashMap<String, KnownMap>> = RefCell::default();
    /// The [`NAMED_SYMBOLS`] that this thread's maps are of.
    static SEEN_SYMBOLS: Cell<u32> = const { Cell::new(0) };
    static CODES: RefCell<HashMap<engine::ScriptId, Rc<Code>>> = RefCell::default();
    static DEBUG_IDS: RefCell<HashMap<engine::ScriptId, String>> = RefCell::default();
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
    "the program this app is embedded in does not allow the debugger. It has to call \
     `Builder::allow_debugger`, or to pass the setting SKATHI_DEBUGGER in C";

const COMPILED: &str = if cfg!(feature = "no-jit") {
    "this app is compiled to machine code (AOT), which has no places to stop at. Debug it with \
     `sk dev`, or publish it without \"publishJit\": false"
} else {
    "this app is compiled to machine code (AOT), which has no places to stop at. Start it with the \
     environment variable SK_APP_ENGINE=jit, and it runs its JavaScript, which can be debugged"
};

/// Why nothing here can be debugged.
pub(super) fn why_not() -> Option<&'static str> {
    if !crate::embed::debugger::debuggable() {
        Some(EMBEDDED)
    } else if crate::stdlib::app_native() {
        Some(COMPILED)
    } else {
        None
    }
}

/// The pause of the window's context.
pub(super) fn paused() -> Option<u64> {
    MAIN_AGENT.pause()
}

/// Has the other contexts do what the sessions want by now.
fn settle_others() {
    let here = here();
    let shared = shared();
    for Known { agent, .. } in &shared.contexts {
        if agent.name != here.name {
            agent.outdate();
        }
    }
    let over = shared.sessions.is_empty();
    drop(shared);
    if over {
        watch_deadlines();
    }
}

pub(super) fn wake() {
    if let Some(waker) = WAKER.get() {
        waker.lock().unwrap_or_else(PoisonError::into_inner).wake();
    }
}

pub(super) fn connection_ended() {
    let shared = shared();
    if shared.sessions.iter().any(|session| session.owner.gone()) {
        shared.nudge();
        drop(shared);
        watch_deadlines();
    }
}

// -- sessions ---------------------------------------------------------------------------------------

impl Shared {
    fn new() -> Self {
        Self {
            sessions: Vec::new(),
            detached: Vec::new(),
            breakpoints: Vec::new(),
            dom: Vec::new(),
            last_breakpoint: 0,
            contexts: vec![Known::new(MAIN_AGENT.clone(), String::new())],
            others: Vec::new(),
            waiters: Vec::new(),
        }
    }

    fn agents(&self) -> Vec<Arc<Agent>> {
        self.contexts.iter().map(|at| at.agent.clone()).collect()
    }

    /// Makes every thread look at the sessions again, paused or not.
    fn nudge(&self) {
        for known in &self.contexts {
            known.agent.kick();
        }
    }

    fn find(&self, context: &str) -> Option<&Known> {
        self.contexts.iter().find(|at| at.agent.name == context)
    }

    fn known(&mut self, agent: &Agent) -> Option<&mut Known> {
        let mut all = self.contexts.iter_mut();
        all.find(|at| at.agent.name == agent.name)
    }

    fn entry(&mut self, number: u32) -> Option<&mut Entry> {
        let mut all = self.breakpoints.iter_mut();
        all.find(|entry| entry.wire.breakpoint == number)
    }

    /// Every context by name, and why one cannot be debugged.
    fn names(&self) -> Vec<proto::Context> {
        let known = self.contexts.iter().map(|at| proto::Context {
            context: at.agent.name.clone(),
            label: at.label.clone(),
            paused: at.paused.as_ref().map(|paused| paused.pause),
            unavailable: None,
        });
        known.chain(self.others.iter().cloned()).collect()
    }

    /// The context has looked for every breakpoint there is, or ended.
    fn settled(&mut self, context: &str) {
        let waiters = std::mem::take(&mut self.waiters);
        for mut waiter in waiters {
            if let Awaited::Breakpoint { contexts, .. } = &mut waiter.awaited {
                contexts.retain(|name| name != context);
                if contexts.is_empty() {
                    waiter.reply.send(self.answer_to(&waiter.awaited));
                    continue;
                }
            }
            self.waiters.push(waiter);
        }
    }

    fn answer_to(&self, awaited: &Awaited) -> String {
        match awaited {
            Awaited::Pause(context) => {
                let context = context.as_deref().unwrap_or(MAIN);
                super::ok(proto::Reply::State(self.state(context)))
            }
            Awaited::Breakpoint { number, .. } => {
                let mut all = self.breakpoints.iter();
                match all.find(|entry| entry.wire.breakpoint == *number) {
                    Some(entry) => super::ok(proto::Reply::Breakpoint(entry.wire.clone())),
                    None => err(format!("breakpoint {number} was removed")),
                }
            }
        }
    }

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

    /// The session of a command that is being carried out: another thread may have ended it.
    fn live(&mut self, owner: &Owner) -> Result<&mut Session, String> {
        let session = self.sessions.iter_mut().find(|s| s.owner == *owner);
        session.ok_or_else(|| ENDED.into())
    }

    /// Whether the session was ended by a command that came after this one.
    fn outlived(&self, owner: &Owner, caller: &Caller) -> bool {
        let mut detached = self.detached.iter();
        owner.gone() || detached.any(|(who, order)| who == owner && *order > caller.order)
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
            for known in &mut self.contexts {
                known.finished = None;
            }
        }
        ended.into_iter().map(|session| session.owner).collect()
    }

    /// The contexts that may be stuck in script that only a session wanted: there is none any more,
    /// and they have not seen that yet.
    fn abandoned(&self, now: Instant) -> Vec<&Agent> {
        if self.sessions.iter().any(|s| !s.ended(now)) {
            return Vec::new();
        }
        let attached = self.contexts.iter().filter(|at| at.attached);
        let mut agents: Vec<&Agent> = attached.map(|at| &*at.agent).collect();
        if !self.sessions.is_empty() {
            for agent in &agents {
                if !agent.behind.load(Ordering::SeqCst) {
                    agent.outdate();
                }
            }
        }
        agents.retain(|agent| agent.behind.load(Ordering::SeqCst));
        agents
    }

    fn needs_engine(&self, session: &Session, agent: &Agent) -> bool {
        let mut elements = self.dom.iter();
        session.enabled
            || session.exceptions != Exceptions::None
            || self.breakpoints.iter().any(|b| b.owner == session.owner)
            || (agent.is_main() && elements.any(|b| b.owner == session.owner))
    }

    /// Those who wait for a pause of this context.
    fn take_waiters(&mut self, context: &str) -> Vec<Waiter> {
        let (over, waiting) = std::mem::take(&mut self.waiters)
            .into_iter()
            .partition(|waiter| match &waiter.awaited {
                Awaited::Pause(wanted) => wanted.as_ref().is_none_or(|at| *at == context),
                Awaited::Breakpoint { .. } => false,
            });
        self.waiters = waiting;
        over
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

    fn state(&self, context: &str) -> proto::State {
        let known = self.find(context);
        proto::State {
            context: context.into(),
            attached: known.is_some_and(|at| at.attached),
            requested: known.is_some_and(|at| at.requested),
            paused: known.and_then(|at| at.paused.clone()),
            refused: known.and_then(|at| at.refused.clone()),
            exceptions: match self.exceptions() {
                Exceptions::None => "none",
                Exceptions::Uncaught => "uncaught",
                Exceptions::All => "all",
            }
            .into(),
            breakpoints: self.breakpoints.iter().map(|b| b.wire.clone()).collect(),
            dom_breakpoints: self.dom.iter().map(|b| b.wire.clone()).collect(),
            finished: known.and_then(|at| at.finished.clone()),
            contexts: self.names(),
        }
    }
}

/// The state of this thread's context.
fn state() -> proto::Reply {
    proto::Reply::State(shared().state(&here().name))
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

/// Answers the waits that are over, reports the sessions nobody renewed and interrupts the contexts
/// that are stuck in what a session wanted.
fn deadlines() {
    let mut reported: Option<Instant> = None;
    // By context: when to interrupt it, and how long to wait after that.
    let mut abandoned: HashMap<String, (Instant, Duration)> = HashMap::new();
    let mut shared = shared();
    loop {
        let now = Instant::now();
        let (late, waiting) = std::mem::take(&mut shared.waiters)
            .into_iter()
            .partition::<Vec<_>, _>(|waiter| waiter.until <= now);
        shared.waiters = waiting;
        for waiter in late {
            waiter.reply.send(shared.answer_to(&waiter.awaited));
        }
        let leases = || shared.sessions.iter().filter_map(|s| Some(s.lease?.1));
        let over = leases().filter(|until| *until <= now).max();
        if over > reported {
            reported = over;
            shared.nudge();
        }
        let behind = shared.abandoned(now);
        abandoned.retain(|name, _| behind.iter().any(|agent| agent.name == *name));
        for agent in behind {
            let first = (now + ABANDONED_TICK, ABANDONED_TICK);
            let (at, tick) = abandoned.entry(agent.name.clone()).or_insert(first);
            if *at <= now {
                interrupt(agent);
                *tick = LONGEST_TICK.min(*tick * 2);
                *at = now + *tick;
            }
        }
        let next = leases()
            .filter(|until| *until > now)
            .chain(shared.waiters.iter().map(|waiter| waiter.until))
            .chain(abandoned.values().map(|(at, _)| *at))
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

/// Gets a thread out of an evaluation or a condition, and then to its next look at the sessions: a
/// condition in a loop would start over at once.
fn interrupt(agent: &Agent) {
    if let Some(remote) = agent.remote().as_ref() {
        if agent.pause().is_none() {
            remote.pause();
        }
        remote.stop_evaluation();
    }
}

/// Ends the sessions that are over and what they asked for, and has the engine of this thread's
/// context do what the others want.
pub(super) fn sweep() {
    let agent = here();
    agent.behind.store(false, Ordering::SeqCst);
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
        if shared.sessions.is_empty() && !agent.stale.load(Ordering::SeqCst) {
            return;
        }
        let ended = shared.end_sessions(|s| s.ended(now));
        shared.remove_breakpoints(|owner, _| ended.contains(owner));
        (ended, shared.known(&agent).is_some_and(|at| at.requested))
    };
    // What [`interrupt`] asked for.
    if !ended.is_empty()
        && !requested
        && let Some(debugger) = debugger()
    {
        debugger.cancel_pause();
    }
    if agent.stale.swap(false, Ordering::SeqCst) || !ended.is_empty() {
        settle();
    }
    if !ended.is_empty() {
        settle_others();
    }
    if agent.is_main() {
        dom::look();
    }
}

fn remove_all(debugger: &Debugger, ids: &[engine::BreakpointId]) {
    for &id in ids {
        debugger.remove_breakpoint(id);
    }
}

impl Shared {
    /// How many went. [`settle`] takes them out of the engines.
    fn remove_breakpoints(&mut self, which: impl Fn(&Owner, u32) -> bool) -> usize {
        let before = self.breakpoints.len() + self.dom.len();
        self.breakpoints
            .retain(|at| !which(&at.owner, at.wire.breakpoint));
        self.dom.retain(|at| !which(&at.owner, at.wire.breakpoint));
        before - self.breakpoints.len() - self.dom.len()
    }
}

/// Brings the engine of this thread's context in line with what the sessions want, and lets go of
/// it when that is nothing.
fn settle() {
    let agent = here();
    let (wanted, exceptions, statements, breakpoints) = {
        let shared = shared();
        let wanting: Vec<&Session> = shared
            .sessions
            .iter()
            .filter(|session| shared.needs_engine(session, &agent))
            .collect();
        (
            !wanting.is_empty(),
            shared.exceptions(),
            wanting.iter().any(|session| session.statements),
            !shared.breakpoints.is_empty() || (agent.is_main() && !shared.dom.is_empty()),
        )
    };
    if agent.is_main() {
        dom::watch();
    }
    let debugger = match debugger() {
        Some(debugger) => Some(debugger),
        // One that cannot be told a command that asks for it.
        None if wanted => attach().ok(),
        None => None,
    };
    let named = NAMED_SYMBOLS.load(Ordering::SeqCst);
    if SEEN_SYMBOLS.replace(named) != named {
        MAPS.take();
        // Those with no script to be in may have one by its map.
        BOUND.with_borrow_mut(|bound| bound.retain(|_, at| at.newest.is_some()));
    }
    if let Some(debugger) = &debugger {
        if wanted || PAUSING.get() {
            debugger.set_pause_on_exceptions(exceptions);
            debugger.set_pause_on_debugger_statements(statements);
            // A script that is still to load has to be compiled to stop on its first run.
            debugger.set_keep_active(breakpoints);
            bind_all(debugger);
        } else {
            detach();
        }
        announce_state();
    }
    shared().settled(&agent.name);
}

/// Takes the breakpoints that are gone out of the engine and looks for the new ones.
fn bind_all(debugger: &Debugger) {
    let (numbers, owners): (BTreeSet<u32>, Vec<Owner>) = {
        let shared = shared();
        let numbers = shared.breakpoints.iter().map(|at| at.wire.breakpoint);
        let owners = shared.sessions.iter().map(|at| at.owner.clone());
        (numbers.collect(), owners.collect())
    };
    let known: Vec<u32> = BOUND.with_borrow(|bound| bound.keys().copied().collect());
    for number in known.iter().filter(|number| !numbers.contains(number)) {
        if let Some(gone) = BOUND.with_borrow_mut(|bound| bound.remove(number)) {
            remove_all(debugger, &gone.ids);
        }
    }
    let run_to = RUN_TO.with_borrow_mut(|to| to.take_if(|(owner, _)| !owners.contains(owner)));
    if let Some((_, ids)) = run_to {
        remove_all(debugger, &ids);
    }
    for number in numbers.into_iter().filter(|at| !known.contains(at)) {
        BOUND.with_borrow_mut(|bound| bound.insert(number, Bound::default()));
        let Some(target) = shared().entry(number).map(|entry| entry.target.clone()) else {
            continue;
        };
        let mut scripts = debugger.scripts();
        scripts.retain(|script| target.is_for(script));
        for script in &scripts {
            bind(debugger, number, script, false);
        }
        if !scripts.is_empty() {
            changed(debugger, number, |_| {});
        }
    }
}

fn detach() {
    let agent = here();
    *agent.remote() = None;
    if let Some(debugger) = DEBUGGER.take() {
        debugger.detach();
    }
    // The next debugger counts its breakpoints from the start again.
    BOUND.take();
    RUN_TO.take();
    WALK.take();
    MAPS.take();
    CODES.take();
    DEBUG_IDS.take();
    REFUSED.take();
    if let Some(known) = shared().known(&agent) {
        known.attached = false;
        known.requested = false;
        known.refused = None;
    }
}

fn attach() -> Result<Debugger, String> {
    if let Some(debugger) = debugger() {
        return Ok(debugger);
    }
    let agent = here();
    if agent.is_main() {
        let waker = pause::waker().ok_or("this app cannot be paused here")?;
        let _ = WAKER.set(Mutex::new(waker));
    }
    let debugger = in_context(|context| Debugger::attach(context, Host))
        .map_err(|e| format!("the debugger could not be attached: {e}"))?;
    if agent.is_main() {
        crate::stdlib::isolator::each_realm(|realm| {
            let _ = debugger.add_context(realm);
        });
    }
    *agent.remote() = Some(debugger.remote());
    DEBUGGER.set(Some(debugger.clone()));
    if let Some(known) = shared().known(&agent) {
        known.attached = true;
    }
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
        shared.remove_breakpoints(|_, _| true);
        std::mem::take(&mut shared.waiters)
    };
    for waiter in waiters {
        waiter.reply.send(err(super::REVOKED));
    }
    here().outdate();
    dom::watch();
    if let Some(debugger) = debugger() {
        debugger.set_pause_on_exceptions(Exceptions::None);
        debugger.set_pause_on_debugger_statements(false);
        debugger.cancel_pause();
        bind_all(&debugger);
    }
    settle_others();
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
    QUITTING.store(true, Ordering::SeqCst);
    settle_others();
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
    dom::page_ends();
    if paused().is_some() {
        quiet(Quiet::Reload);
        gpui::pause::request_end(PauseEnd::Resume);
    }
}

/// The old page is gone and the app starts again.
pub(crate) fn reloading() {
    dom::page_ends();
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
pub(super) fn finished(context: &str, pause: u64, command: &'static str, text: &str) {
    let finished = proto::Finished {
        pause,
        command: command.into(),
        reply: serde_json::from_str(text).unwrap_or_default(),
    };
    {
        let mut shared = shared();
        if !shared.sessions.is_empty() {
            let mut all = shared.contexts.iter_mut();
            if let Some(known) = all.find(|at| at.agent.name == context) {
                known.finished = Some(finished.clone());
            }
        }
    }
    announce(proto::Event::Finished {
        context: context.into(),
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

fn announce(event: proto::Event) {
    connection::debug_event(|| Some(event));
}

// Several threads change what these two tell of, so each reads it in its turn to tell.

fn announce_state() {
    if connection::wants_debug() {
        connection::debug_event(|| Some(proto::Event::State(shared().state(&here().name))));
    }
}

fn announce_breakpoint(number: u32) {
    if connection::wants_debug() {
        connection::debug_event(|| {
            let breakpoint = shared().entry(number)?.wire.clone();
            Some(proto::Event::Breakpoint { breakpoint })
        });
    }
}

/// What a new subscription begins with. It holds its lock while this takes that of [`SHARED`]: never
/// both the other way round.
pub(super) fn state_events() -> Vec<proto::Event> {
    let shared = shared();
    let names = shared.contexts.iter().map(|at| &at.agent.name);
    names
        .map(|name| proto::Event::State(shared.state(name)))
        .collect()
}

// -- the engine's side ----------------------------------------------------------------------------------

struct Host;

impl engine::Handler for Host {
    fn script_parsed(&self, debugger: &Debugger, script: &engine::Script) {
        // A breakpoint this thread has not looked for yet finds the script when it does.
        let known: Vec<u32> = BOUND.with_borrow(|bound| bound.keys().copied().collect());
        let targets: Vec<(u32, Target)> = shared()
            .breakpoints
            .iter()
            .map(|entry| (entry.wire.breakpoint, entry.target.clone()))
            .filter(|(number, _)| known.contains(number))
            .collect();
        for (number, target) in targets {
            if target.is_for(script) {
                bind(debugger, number, script, true);
                changed(debugger, number, |_| {});
            }
        }
    }

    fn breakpoint_resolved(&self, debugger: &Debugger, id: engine::BreakpointId, _: engine::Place) {
        if let Some(number) = number_of(id) {
            changed(debugger, number, |_| {});
        }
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
        let (Some(debugger), Some(number)) = (debugger(), number_of(id)) else {
            return;
        };
        let text = eval::thrown(context, error);
        let known = shared()
            .entry(number)
            .is_none_or(|entry| entry.wire.error.as_ref() == Some(&text));
        if known {
            return;
        }
        changed(&debugger, number, |wire| {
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
        struct Pausing;
        impl Drop for Pausing {
            fn drop(&mut self) {
                PAUSING.set(false);
            }
        }
        let _clock = crate::stdlib::isolator::stop_clock();
        PAUSING.set(true);
        let _pausing = Pausing;
        let agent = here();
        let number = pause.number();
        let debugger = pause.debugger();
        if QUITTING.load(Ordering::SeqCst) {
            return Resume::Continue;
        }
        // One of [`interrupt`], not of a person.
        if pause.reason() == Reason::Requested
            && !shared().known(&agent).is_some_and(|at| at.requested)
        {
            sweep();
            agent.stale.store(true, Ordering::SeqCst);
            agent.kick();
            return Resume::Continue;
        }
        if let Some(mut walk) = WALK.take()
            && pause.reason() == Reason::Step
            && let Some(next) = walk.go_on(pause)
        {
            WALK.set(Some(walk));
            return next;
        }
        let ran_to = RUN_TO.take().map(|(_, ids)| ids).unwrap_or_default();
        remove_all(debugger, &ran_to);
        if !crate::embed::debugger::may_pause(&agent.name) {
            refused(&agent, pause);
            return Resume::Continue;
        }
        REFUSED.take();
        if agent.is_main() {
            QUIT.store(false, Ordering::SeqCst);
        }
        let info = describe(pause, &ran_to);
        PAUSE.set(Some(pause.clone()));
        STEP.set(None);
        let waiters = {
            let mut shared = shared();
            if let Some(known) = shared.known(&agent) {
                known.requested = false;
                known.refused = None;
                known.paused = Some(info.clone());
            }
            agent.paused.store(number, Ordering::SeqCst);
            shared.take_waiters(&agent.name)
        };
        announce(proto::Event::Paused {
            context: agent.name.clone(),
            paused: info,
        });
        if let Some((reply, command)) = RUNNING.with_borrow(Clone::clone) {
            reply.hand_over(&agent.name, number, command, |pause| {
                refuse(
                    pause,
                    true,
                    format!(
                        "{} paused in the debugger (pause {pause}) while it ran `{command}`; the \
                         result follows after the resume",
                        subject(&agent.name)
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

        let end = if agent.is_main() {
            pause::run(Box::new(answer))
        } else {
            Ok(agent.wait(pause, answer))
        };

        PAUSE.take();
        {
            let mut shared = shared();
            if let Some(known) = shared.known(&agent) {
                known.paused = None;
            }
            agent.paused.store(0, Ordering::SeqCst);
        }
        announce(proto::Event::Resumed {
            context: agent.name.clone(),
            pause: number,
        });
        crate::embed::debugger::resumed(&agent.name);
        // What came too late for the pause, and a session that ended in it.
        agent.stale.store(true, Ordering::SeqCst);
        agent.kick();
        if agent.is_main() {
            sk_runtime::frames::wake();
        }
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

/// The program around the app said no to a pause. The state says so, whoever waits for one hears it,
/// and the console prints it once until a pause is allowed again.
fn refused(agent: &Agent, pause: &engine::Pause) {
    let waiters = {
        let mut shared = shared();
        let waiters = shared.take_waiters(&agent.name);
        let known = shared.known(agent);
        let requested = known.is_some_and(|at| std::mem::take(&mut at.requested));
        let recent = REFUSED.get().is_some_and(|at| at.elapsed() < REFUSAL_GAP);
        if recent && !requested && waiters.is_empty() {
            return;
        }
        waiters
    };
    let place = describe(pause, &[]).place;
    let place = place.map(|at| {
        let file = at.file.as_deref().unwrap_or(&at.url);
        format!(" at {file}:{}", at.line)
    });
    let line = format!(
        "the program this app is embedded in did not let the debugger pause {}{}",
        subject(&agent.name),
        place.unwrap_or_default()
    );
    if let Some(known) = shared().known(agent) {
        known.refused = Some(line.clone());
    }
    for waiter in waiters {
        waiter.reply.send(err(&line));
    }
    if REFUSED.replace(Some(Instant::now())).is_none() {
        sk_tree::log::record("warn", format!("[debugger] {line}"));
    }
    announce_state();
}

/// The breakpoint of the app that the engine of this context has as `id`.
fn number_of(id: engine::BreakpointId) -> Option<u32> {
    BOUND.with_borrow(|bound| {
        let mut all = bound.iter();
        Some(*all.find(|(_, bound)| bound.ids.contains(&id))?.0)
    })
}

/// Brings the wire's copy of a breakpoint up to date and tells the subscribers.
fn changed(debugger: &Debugger, number: u32, f: impl FnOnce(&mut proto::Breakpoint)) {
    let Some(Bound { ids, newest, note }) = BOUND.with_borrow(|bound| bound.get(&number).cloned())
    else {
        return;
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
    if let Some(entry) = shared().entry(number) {
        entry.found(&here().name, Some(Found { places, note }));
        f(&mut entry.wire);
    }
    announce_breakpoint(number);
}

/// Answers what waits for this context. The pause loop calls it, the window's with gpui's state
/// locked.
fn answer() -> Option<PauseEnd> {
    let agent = here();
    let end = loop {
        sweep();
        if shared().sessions.is_empty() {
            break Some(PauseEnd::Disconnect);
        }
        if agent.is_main() && (QUIT.swap(false, Ordering::SeqCst) || crate::embed::close_waits()) {
            break Some(PauseEnd::Close);
        }
        let Some(job) = agent.take_job() else {
            break None;
        };
        let end = answer_job(&agent, job);
        if end.is_some() {
            break end;
        }
    };
    if agent.is_main() {
        connection::broadcast_paused();
    }
    end
}

fn answer_job(agent: &Agent, job: Job) -> Option<PauseEnd> {
    let pause = agent.pause()?;
    let Job { caller, req, reply } = job;
    let mut end = None;
    let text = match req {
        Err(message) => err(message),
        Ok(req) => match req.command {
            Command::Debug(args) => match command(args, &caller, &reply) {
                Ok((Some(data), ends)) => {
                    end = ends;
                    super::ok(data)
                }
                Ok((None, _)) => return None,
                Err(message) => err(message),
            },
            Command::Eval(args) if !agent.is_main() || on_main(args.source.as_deref()) => {
                evaluating(|| evaluate_in_frame(args))
            }
            other => super::without_window(other).unwrap_or_else(|_| refusal(pause)),
        },
    };
    if end.is_some() {
        // A `wait` that follows this answer is for the next pause.
        if let Some(known) = shared().known(agent) {
            known.paused = None;
        }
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
    if args.settle == Some(true) {
        return err("no promise settles while the app is paused; run it without `await`");
    }
    let frame = engine::FrameId::from_parts(pause.number(), SELECTED.get());
    let result = in_context(|context| {
        eval::with_selected(context, args.node, |_| {
            let code = names::in_frame(&pause, frame, &code);
            let evaluated = pause.evaluate(frame, &code).map_err(|e| match e {
                engine::Error::Threw(value) => JsError::Exception(value),
                other => {
                    let text = other.to_string();
                    JsError::Exception(context.error(0, &text))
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
    /// For the thread of its context.
    Queue,
}

/// What an error calls a context.
fn subject(context: &str) -> String {
    if context == MAIN {
        "the app".into()
    } else {
        format!("`{context}`")
    }
}

/// On the connection's thread: what needs no script, and what must reach an app that is busy in one.
pub(super) fn hear(
    args: &Debug,
    generation: u64,
    connection: &Weak<()>,
    reply: &Destination,
) -> Heard {
    if let Some(why) = why_not() {
        return Heard::Answer(super::unavailable(why));
    }
    let named = args.context.as_deref().filter(|name| !name.is_empty());
    let owner = Owner::of(args, connection);
    let op = args.op.as_deref().unwrap_or("status");
    // Under the lock [`revoke`] takes once the generation is over: nothing here outlives it.
    let mut shared = shared();
    if !super::live(generation) {
        return Heard::Answer(err(super::REVOKED));
    }
    let context = named.unwrap_or(MAIN);
    let Some(agent) = shared.find(context).map(|at| at.agent.clone()) else {
        let mut others = shared.others.iter();
        let other = others.find(|other| other.context == context);
        let why = other.and_then(|other| other.unavailable.clone());
        let why = why.unwrap_or_else(|| {
            let names = shared.contexts.iter().map(|at| at.agent.name.as_str());
            format!(
                "there is no such context; there are {}",
                names.collect::<Vec<_>>().join(", ")
            )
        });
        return Heard::Answer(super::unavailable(format!(
            "`{context}` cannot be debugged: {why}"
        )));
    };
    match op {
        "status" => {
            shared.renew(&owner);
            Heard::Answer(super::ok(proto::Reply::State(shared.state(context))))
        }
        "wait" => {
            let time = args.timeout_ms.unwrap_or(f64::INFINITY).max(0.0);
            let time = LONGEST_WAIT.min(Duration::from_millis(time.min(1e9) as u64));
            shared.session(&owner);
            shared.renew(&owner);
            let mut paused = shared.contexts.iter().filter(|at| at.paused.is_some());
            let paused = paused.find(|at| named.is_none_or(|name| at.agent.name == name));
            if let Some(paused) = paused {
                let state = shared.state(&paused.agent.name);
                return Heard::Answer(super::ok(proto::Reply::State(state)));
            }
            shared.waiters.push(Waiter {
                reply: reply.clone(),
                until: Instant::now() + time,
                awaited: Awaited::Pause(named.map(str::to_owned)),
            });
            drop(shared);
            watch_deadlines();
            Heard::Later
        }
        "stop" => {
            shared.renew(&owner);
            drop(shared);
            let stopped = stop_evaluation(&agent);
            Heard::Answer(super::ok(proto::Reply::Stopped(proto::Stopped { stopped })))
        }
        // Through the queue it would wait for the script it is to stop.
        "pause" if agent.pause().is_none() => {
            let remote = agent.remote();
            if let Some(remote) = remote.as_ref() {
                shared.session(&owner).enabled = true;
                shared.renew(&owner);
                if let Some(known) = shared.known(&agent) {
                    known.request();
                }
                remote.pause();
                let state = proto::Reply::State(shared.state(context));
                drop(shared);
                agent.stale.store(true, Ordering::SeqCst);
                agent.kick();
                watch_deadlines();
                return Heard::Answer(super::ok(state));
            }
            Heard::Queue
        }
        _ => Heard::Queue,
    }
}

/// Whether it ended one. It also ends a condition or a logpoint, and cannot tell.
fn stop_evaluation(agent: &Agent) -> bool {
    let running = agent.evaluation.load(Ordering::SeqCst);
    let until = Instant::now() + LONGEST_STOP;
    loop {
        let remote = agent.remote();
        if !remote.as_ref().is_some_and(|r| r.stop_evaluation()) || running == 0 {
            return false;
        }
        drop(remote);
        // The engine forgets a request that comes before the script began.
        std::thread::sleep(Duration::from_millis(5));
        if agent.evaluation.load(Ordering::SeqCst) != running {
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
    let agent = here();
    let evaluation = LAST.fetch_add(1, Ordering::SeqCst) + 1;
    agent.evaluation.store(evaluation, Ordering::SeqCst);
    let result = f();
    agent.evaluation.store(0, Ordering::SeqCst);
    result
}

const ENDED: &str = "the session has ended";

/// Without a reply, that comes by itself.
type Done = (Option<proto::Reply>, Option<PauseEnd>);

/// On the thread of the context, in a pause or outside of one.
pub(super) fn command(args: Debug, caller: &Caller, reply: &Destination) -> Result<Done, String> {
    let agent = here();
    let context = args.context.as_deref().filter(|name| !name.is_empty());
    let context = context.unwrap_or(MAIN);
    if context != agent.name {
        return Err(agents::gone(context));
    }
    let owner = Owner::of(&args, &caller.connection);
    let op = args.op.as_deref().unwrap_or("status");
    if op != "detach" && op != "disable" {
        let mut shared = shared();
        // Under the lock [`revoke`] takes once the generation is over.
        if !super::live(caller.generation) {
            return Err(super::REVOKED.into());
        }
        if shared.outlived(&owner, caller) {
            return Err(ENDED.into());
        }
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
    if let (Some(asked), now) = (args.pause.map(|n| n as u64), agent.pause())
        && now != Some(asked)
    {
        return Err(over(asked, now));
    }
    let done = |reply: proto::Reply, end: Option<PauseEnd>| Ok((Some(reply), end));
    let reply = match op {
        "status" | "wait" => state(),
        "enable" => {
            attach()?;
            let on = shared().live(&owner).map(|session| {
                session.enabled = true;
                session.statements = args.statements != Some(false);
            });
            settle();
            on?;
            settle_others();
            state()
        }
        "detach" | "disable" => {
            {
                let mut shared = shared();
                shared.end_sessions(|session| session.owner == owner);
                shared.remove_breakpoints(|of, _| *of == owner);
                let detached = &mut shared.detached;
                detached.retain(|(who, _)| *who != owner && !who.gone());
                shared.detached.push((owner, caller.order));
            }
            settle();
            settle_others();
            let end = shared()
                .sessions
                .is_empty()
                .then_some(PauseEnd::Disconnect)
                .filter(|_| agent.pause().is_some());
            return done(ending(end), end);
        }
        "break" if args.node.is_some() || args.selector.is_some() => {
            proto::Reply::DomBreakpoint(dom::set_breakpoint(&args, owner)?)
        }
        "break" => return Ok((set_breakpoint(args, owner, reply)?, None)),
        "unbreak" => {
            let id = args.breakpoint.map(|n| n as u32);
            let mine = |of: &Owner, at: u32| *of == owner && id.is_none_or(|id| at == id);
            let removed = shared().remove_breakpoints(mine);
            if removed == 0
                && let Some(id) = id
            {
                return Err(not_mine(id));
            }
            settle();
            settle_others();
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
            let set = shared().live(&owner).map(|at| at.exceptions = mode);
            settle();
            set?;
            settle_others();
            state()
        }
        "pause" => {
            if agent.pause().is_none() {
                let debugger = attach()?;
                let on = {
                    let mut shared = shared();
                    // Steps after the pause need the engine too.
                    let on = shared.live(&owner).map(|session| session.enabled = true);
                    if on.is_ok()
                        && let Some(known) = shared.known(&agent)
                    {
                        known.request();
                    }
                    on
                };
                settle();
                on?;
                settle_others();
                debugger.pause();
            }
            state()
        }
        "resume" => {
            current()?;
            let end = Some(PauseEnd::Resume);
            return done(ending(end), end);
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
                    return done(ending(end), end);
                }
                other => {
                    return Err(format!(
                        "step cannot go `{other}`: use over, into, out or to"
                    ))
                }
            };
            let inside = ORIGIN.get() > 0;
            STEP.set(Some(if inside { Resume::Out } else { kind }));
            WALK.set(Walk::from(&pause, kind));
            let end = Some(PauseEnd::Step);
            return done(ending(end), end);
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
                    files: packaged_files(&script),
                })
                .collect();
            scripts.sort_by_key(|script| script.script);
            let worker_files = match here().is_main() {
                true => maps::worker_files(),
                false => Vec::new(),
            };
            proto::Reply::Scripts(proto::Scripts {
                scripts,
                worker_files,
            })
        }
        "source" => proto::Reply::Source(source(&args)?),
        "symbols" => {
            let folder = args.folder.as_deref();
            maps::use_symbols(folder.ok_or("symbols needs a `folder`")?)?;
            NAMED_SYMBOLS.fetch_add(1, Ordering::SeqCst);
            settle();
            settle_others();
            state()
        }
        other => return Err(format!("debug has no op `{other}`")),
    };
    done(reply, None)
}

/// The state as it is once the pause ends that way.
fn ending(end: Option<PauseEnd>) -> proto::Reply {
    let agent = here();
    let mut state = shared().state(&agent.name);
    if end.is_some() {
        state.paused = None;
        let mut contexts = state.contexts.iter_mut();
        if let Some(context) = contexts.find(|at| at.context == agent.name) {
            context.paused = None;
        }
    }
    proto::Reply::State(state)
}

fn over(asked: u64, now: Option<u64>) -> String {
    let who = subject(&here().name);
    match now {
        Some(now) => format!("pause {asked} is not under way; {who} is at pause {now}"),
        None => format!("pause {asked} is over; {who} is running"),
    }
}

fn not_mine(id: u32) -> String {
    let shared = shared();
    let mut lines = shared.breakpoints.iter();
    let mut elements = shared.dom.iter();
    let owner = lines
        .find_map(|at| (at.wire.breakpoint == id).then_some(&at.owner))
        .or_else(|| elements.find_map(|at| (at.wire.breakpoint == id).then_some(&at.owner)));
    match owner {
        Some(owner) => format!(
            "breakpoint {id} belongs to the session `{}`; name that `session` to remove it",
            owner.name()
        ),
        None => format!("there is no breakpoint {id}"),
    }
}

fn current() -> Result<engine::Pause, String> {
    PAUSE.with_borrow(Clone::clone).ok_or_else(|| {
        let here = here();
        let mut text = format!("{} is not paused", subject(&here.name));
        let shared = shared();
        let mut paused = shared.contexts.iter().filter(|at| at.paused.is_some());
        if let Some(other) = paused.find(|at| at.agent.name != here.name) {
            let name = &other.agent.name;
            text += &format!("; {} is: pass \"{name}\" as `context`", subject(name));
        }
        text
    })
}

fn on() -> Result<Debugger, String> {
    debugger().ok_or_else(|| {
        "the debugger is off: turn it on with op \"enable\", or set a breakpoint".into()
    })
}

// -- places ----------------------------------------------------------------------------------------------

/// How often a person named the folder of the maps.
static NAMED_SYMBOLS: AtomicU32 = AtomicU32::new(0);

/// A source map and when it was written: the builder writes it again when the file changed and the
/// code made from it did not.
type KnownMap = (Option<SystemTime>, Result<Rc<Map>, &'static str>);

/// The map of a script, or why it has none.
fn map_of(script: &engine::Script) -> Result<Rc<Map>, &'static str> {
    let name = map_name(script);
    let path = if is_packaged(script) {
        packaged_map(script).ok_or(
            "its source map is not beside the app: `sk ctl debug symbols <folder>` takes the \
             .sk/symbols folder of its build",
        )?
    } else {
        let built = module_of(&script.url).is_some() || is_bundle(script);
        let path = built.then(|| Map::path(name)).flatten();
        path.ok_or("it has no source map")?
    };
    let written = maps::modified(&path);
    MAPS.with_borrow_mut(|known| {
        // The builder removes old maps, and code that is still paused may need them.
        if let Some((at, map)) = known.get(name)
            && (*at == written || (written.is_none() && map.is_ok()))
        {
            return map.clone();
        }
        let map = match (written, Map::read(&path)) {
            (None, _) => Err("the source map of this version is gone"),
            (_, None) => Err("its source map cannot be read"),
            (_, Some(map)) => Ok(Rc::new(map)),
        };
        let live = debugger().map(|debugger| debugger.scripts());
        known.retain(|name, _| live.iter().flatten().any(|s| map_name(s) == name));
        known.insert(name.to_owned(), (written, map.clone()));
        map
    })
}

/// What the map of a script is known by.
fn map_name(script: &engine::Script) -> &str {
    if is_packaged(script) {
        &script.url
    } else {
        &script.source_map_url
    }
}

/// A script of a packaged app or of one of its workers: both ship without the name of their map.
fn is_packaged(script: &engine::Script) -> bool {
    script.url == maps::PACKAGED
        || (script.source_map_url.is_empty() && maps::of_worker(&script.url))
}

fn packaged_map(script: &engine::Script) -> Option<std::path::PathBuf> {
    maps::packaged_map(&script.url, || {
        let known = DEBUG_IDS.with_borrow(|known| known.get(&script.id).cloned());
        known.or_else(|| {
            let id = debug_id(debugger()?.source(script.id).ok()?.as_bytes());
            DEBUG_IDS.with_borrow_mut(|known| known.insert(script.id, id.clone()));
            Some(id)
        })
    })
}

/// The app's own files in a packaged script.
fn packaged_files(script: &engine::Script) -> Vec<String> {
    let map = is_packaged(script).then(|| map_of(script).ok());
    map.flatten().map_or_else(Vec::new, |map| map.own_files())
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

/// One script made of many files: a worker's in a dev build, and that of a packaged app.
fn is_bundle(script: &engine::Script) -> bool {
    if is_packaged(script) {
        return packaged_map(script).is_some();
    }
    maps::of_worker(&script.url)
}

/// The source of a bundle that is the module `name`, or that the end of its path `wanted` names.
fn bundled(map: &Map, name: Option<&str>, wanted: &str) -> Option<u32> {
    let wanted = name.unwrap_or(wanted).replace('\\', "/");
    let wanted = wanted.trim_start_matches("./");
    let named = |file: &str| {
        let rest = file.strip_suffix(wanted);
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
    };
    let at = map.sources.iter().position(|source| named(&source.file))?;
    Some(at as u32)
}

/// Code of the runtime or of a package.
fn library(script: &engine::Script) -> bool {
    internal(&script.url) || (module_of(&script.url).is_some() && script.source_map_url.is_empty())
}

/// Whether a place is in the app's own code. A bundle has that of its packages too.
fn own(script: &engine::Script, at: lines::Generated) -> bool {
    if library(script) {
        return false;
    }
    if !is_bundle(script) {
        return true;
    }
    let map = map_of(script).ok();
    let file = map.and_then(|map| Some(map.source(lines::shown(&map, at)?)?.file.clone()));
    file.is_none_or(|file| !maps::of_package(&file))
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
    let loaded = loaded.flat_map(|script| {
        let mut names = packaged_files(script);
        names.push(name_of(&script.url).to_owned());
        names
    });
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
        context: Some(here().name.clone()).filter(|name| name != MAIN),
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
    /// Only this script of that context, not every version of the file.
    script: Option<(String, engine::ScriptId)>,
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
            (Some((here().name.clone(), id)), script.url.clone(), None)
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
        match (&self.script, &self.name) {
            (Some((context, id)), _) => *id == script.id && *context == here().name,
            (_, Some(name)) if name_of(&script.url) == name => true,
            (_, None) if named(&script.url, &self.url) => true,
            _ => {
                !self.generated
                    && is_bundle(script)
                    && map_of(script).is_ok_and(|map| self.source(script, &map).is_some())
            }
        }
    }

    /// Which of the sources of a script is the file it is in.
    fn source(&self, script: &engine::Script, map: &Map) -> Option<u32> {
        match module_of(&script.url) {
            Some(id) => Some(own_source(map, id)),
            None => bundled(map, self.name.as_deref(), &self.url),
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
        let map = map_of(script).ok().filter(|_| !self.generated);
        let source = map.and_then(|map| Some((self.source(script, &map)?, map)));
        let Some((source, map)) = source else {
            return vec![(line, column.unwrap_or(0))];
        };
        let code = code_of(debugger, script.id);
        code.and_then(|code| code.find(&map, source, line, column))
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

/// None when another context may still find the place, and the reply waits for that.
fn set_breakpoint(
    args: Debug,
    owner: Owner,
    reply: &Destination,
) -> Result<Option<proto::Reply>, String> {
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
            let source = map.sources.get(target.source(script, &map)? as usize)?;
            Some(maps::read_source(&source.file)?.into())
        });
    let wire = proto::Breakpoint {
        breakpoint: 0,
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
    let number = {
        let mut shared = shared();
        if let Err(ended) = shared.live(&owner) {
            drop(shared);
            settle();
            return Err(ended);
        }
        shared.last_breakpoint += 1;
        let number = shared.last_breakpoint;
        shared.breakpoints.push(Entry {
            owner,
            target,
            text,
            found: Vec::new(),
            wire: proto::Breakpoint {
                breakpoint: number,
                ..wire
            },
        });
        number
    };
    settle();
    let mut shared = shared();
    let wire = shared.entry(number).map(|entry| entry.wire.clone());
    let wire = wire.ok_or_else(|| format!("breakpoint {number} was removed"))?;
    if let (true, Some(nowhere)) = (wire.places.is_empty(), nowhere) {
        shared.remove_breakpoints(|_, at| at == number);
        drop(shared);
        settle();
        return Err(nowhere);
    }
    let mut contexts: Vec<String> = shared.agents().iter().map(|at| at.name.clone()).collect();
    contexts.retain(|name| *name != here().name);
    let waits = wire.places.is_empty() && !contexts.is_empty();
    if waits {
        shared.waiters.push(Waiter {
            reply: reply.clone(),
            until: Instant::now() + LONGEST_SEARCH,
            awaited: Awaited::Breakpoint { number, contexts },
        });
    }
    drop(shared);
    if waits {
        watch_deadlines();
    }
    settle_others();
    Ok((!waits).then_some(proto::Reply::Breakpoint(wire)))
}

/// Sets a breakpoint in a script it is for, at the line that the one asked for is there. `update`:
/// the script loads now, and the lines of the file are those of this version from here on.
fn bind(debugger: &Debugger, number: u32, script: &engine::Script, update: bool) {
    let entry = shared()
        .entry(number)
        .map(|e| (e.target.clone(), e.text.clone(), e.wire.clone()));
    let Some((mut target, text, wire)) = entry else {
        return;
    };
    let map = map_of(script).ok().filter(|_| !target.generated);
    let now = map.as_ref().and_then(|map| {
        let source = target.source(script, map)?;
        map.sources.get(source as usize)?.text.as_deref()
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
    BOUND.with_borrow_mut(|bound| {
        let bound = bound.entry(number).or_default();
        bound.ids.extend(ids);
        bound.newest = Some(script.id);
        bound.note = note;
    });
    let mut shared = shared();
    let Some(entry) = shared.entry(number) else {
        return;
    };
    if entry.target.script.is_none() && script.url != entry.target.url && !is_bundle(script) {
        entry.target.name = Some(name_of(&script.url).to_owned());
    }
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
    let all: Vec<_> = BOUND.with_borrow(|bound| {
        let all = bound.iter();
        all.filter_map(|(number, bound)| Some((*number, bound.newest?, bound.ids.clone())))
            .collect()
    });
    for (number, script, ids) in all {
        let gone: Vec<_> = ids
            .into_iter()
            .filter(|&id| debugger.breakpoint_places(id).is_empty())
            .collect();
        remove_all(&debugger, &gone);
        BOUND.with_borrow_mut(|bound| {
            if let Some(bound) = bound.get_mut(&number) {
                bound.ids.retain(|id| !gone.contains(id));
            }
        });
        let script = debugger.script(script);
        let map = script.and_then(|s| Some((module_of(&s.url)?.to_owned(), map_of(&s).ok()?)));
        {
            let mut shared = shared();
            let Some(entry) = shared.entry(number) else {
                continue;
            };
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
        changed(&debugger, number, |_| {});
    }
}

fn run_to(pause: &engine::Pause, mut args: Debug, owner: Owner) -> Result<(), String> {
    let mut file = None;
    if args.url.is_none() && args.script.is_none() {
        let script = selected_script(pause);
        file = script.as_ref().and_then(|script| selected_file(script));
        args.script = script.map(|script| f64::from(script.id.0));
    }
    let mut target = target(&args, "step to")?;
    // One script of a worker is many files.
    target.name = file;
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
    /// It began in such a call and is to leave the one it is counted from.
    out: bool,
    /// It went on too long in calls: it leaves them and goes into none.
    leaving: bool,
    left: u32,
}

impl Walk {
    /// None for a step that begins in the runtime or a package, where it stops everywhere.
    fn from(pause: &engine::Pause, kind: Resume) -> Option<Self> {
        let origin = ORIGIN.get();
        let inside = origin > 0;
        let page = pause.frames(origin, 1).ok()?;
        let top = page.list.first()?;
        let script = pause.debugger().script(top.script?)?;
        let at = (top.line, top.column);
        own(&script, at).then(|| Self {
            kind: match kind {
                Resume::Into if inside => Resume::Over,
                kind => kind,
            },
            from: (script.id, at),
            origin: map_of(&script)
                .ok()
                .and_then(|map| lines::written(&map, at)),
            depth: page.total - origin,
            deeper: inside,
            out: inside && kind == Resume::Out,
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
        let next = match script.filter(|script| own(script, (top.line, top.column))) {
            _ if self.leaving && page.total > self.depth => Resume::Out,
            _ if self.out && page.total >= self.depth => Resume::Out,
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

/// The file of the selected frame, if that is in this script.
fn selected_file(script: &engine::Script) -> Option<String> {
    let pause = PAUSE.with_borrow(Clone::clone)?;
    let page = pause.frames(SELECTED.get(), 1).ok()?;
    let frame = page.list.first()?;
    if frame.script != Some(script.id) {
        return None;
    }
    frame_place(pause.debugger(), frame)?.file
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
    let mut wanted = Target {
        url: args.url.clone().unwrap_or_default(),
        name: None,
        script: None,
        generated: args.generated == Some(true),
        line: 1,
        column: None,
    };
    let script = match (&args.url, args.script) {
        (_, Some(id)) => debugger.script(engine::ScriptId(id as u32)),
        (Some(url), None) => {
            wanted.name = resolved(url)?;
            let mut scripts = debugger.scripts().into_iter();
            scripts.rfind(|script| wanted.is_for(script))
        }
        (None, None) => PAUSE
            .with_borrow(Clone::clone)
            .and_then(|p| selected_script(&p)),
    }
    .ok_or("there is no such script; op \"scripts\" lists them")?;
    let is_module = module_of(&script.url).is_some();
    if wanted.url.is_empty()
        && !is_module
        && let Some(file) = selected_file(&script)
    {
        wanted.url = file;
    }
    let map = (is_module || is_packaged(&script) || is_bundle(&script)) && !wanted.generated;
    let map = map.then(|| map_of(&script));
    let unmapped = match &map {
        Some(Err(why)) if !library(&script) => Some((*why).to_owned()),
        _ => None,
    };
    let map = map.and_then(Result::ok);
    let written = map.as_ref().and_then(|map| {
        let source = map.sources.get(wanted.source(&script, map)? as usize)?;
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
        Reason::Breakpoint(id) if !ran_to.contains(&id) => number_of(id),
        _ => None,
    };
    let exception = match reason {
        Reason::Exception => pause.exception().ok().flatten().map(value),
        _ => None,
    };
    let change = dom::CHANGE.take().filter(|_| reason == Reason::Here);
    let first = match change {
        Some(_) => first_own(pause),
        None => 0,
    };
    ORIGIN.set(first);
    SELECTED.set(first);
    let (dom, attribute) = change.unzip();
    let breakpoint = breakpoint.or(dom.as_ref().map(|dom| dom.breakpoint));
    let top = pause
        .frames(first, 1)
        .ok()
        .and_then(|page| page.list.into_iter().next());
    let at = top.as_ref().and_then(|frame| frame_place(debugger, frame));
    proto::Paused {
        pause: pause.number(),
        reason: match reason {
            Reason::Breakpoint(id) if ran_to.contains(&id) => "step",
            Reason::Breakpoint(_) => "breakpoint",
            Reason::Exception => "exception",
            Reason::Here if dom.is_some() => "dom",
            Reason::DebuggerStatement | Reason::Here => "debugger-statement",
            Reason::Step => "step",
            _ => "pause",
        }
        .into(),
        breakpoint,
        dom,
        attribute: attribute.flatten(),
        exception,
        function: top.map(|frame| frame.function).unwrap_or_default(),
        code: at
            .as_ref()
            .and_then(|at| line_of(debugger, at))
            .unwrap_or_default(),
        place: at,
    }
}

/// The innermost call of the app's own code; 0 if there is none.
fn first_own(pause: &engine::Pause) -> u32 {
    let frames = pause.frames(0, 200).map(|page| page.list);
    let own = frames.ok().and_then(|frames| {
        frames.iter().position(|frame| {
            let script = frame.script.and_then(|id| pause.debugger().script(id));
            script.is_some_and(|script| own(&script, (frame.line, frame.column)))
        })
    });
    own.unwrap_or_default() as u32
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
                    internal: script.is_none_or(|script| !own(&script, (frame.line, frame.column))),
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
        let written = names::Names::of(pause, frame, &scope).zip(page.as_ref());
        let written = written.map(|(names, page)| names.written(&page.list));
        let mut written = written.unwrap_or_default();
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
                    name: written.remove(&variable.name).unwrap_or(variable.name),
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
    let code = names::in_frame(pause, frame, code);
    let result = pause.evaluate(frame, &code).map_err(|e| e.to_string())?;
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
    let scopes = pause.scopes(frame).map_err(|e| e.to_string())?;
    let mut asked = scopes.iter().enumerate();
    let written = asked.find_map(|(index, scope)| {
        let asked = args.scope.is_none_or(|asked| asked as usize == index);
        let word = asked.then(|| names::in_scope(pause, frame, scope, name))??;
        Some((index as u32, word))
    });
    let (scope, name) = match (&written, args.scope) {
        (Some((scope, word)), _) => (*scope, &**word),
        (None, Some(scope)) => (scope as u32, name),
        (None, None) => (scope_of(pause, frame, name)?, name),
    };
    let code = names::in_frame(pause, frame, code);
    let new = pause.evaluate(frame, &code).map_err(|e| e.to_string())?;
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
                engine::Error::Threw(error) => in_context(|context| {
                    format!("setting it threw: {}", eval::thrown(context, error))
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
    fn a_command_for_a_context_that_ended_reaches_no_other() {
        let connection = std::sync::Arc::new(());
        let args = serde_json::json!({ "op": "enable", "context": "worker:77", "session": "late" });
        let args: Debug = serde_json::from_value(args).unwrap();
        let caller = Caller {
            generation: 0,
            connection: std::sync::Arc::downgrade(&connection),
            order: 1,
        };
        assert!(command(args, &caller, &Destination::unread()).is_err());
        let req = serde_json::json!({ "cmd": "debug", "op": "resume", "context": "worker:77" });
        let job = Job {
            caller,
            req: Ok(serde_json::from_value(req).unwrap()),
            reply: Destination::unread(),
        };
        assert!(route(job).is_none());
        assert!(shared().sessions.is_empty());
    }

    #[test]
    fn a_session_ends_with_its_connection_or_its_lease() {
        let now = Instant::now();
        let connection = std::sync::Arc::new(());
        let mut shared = Shared::new();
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
