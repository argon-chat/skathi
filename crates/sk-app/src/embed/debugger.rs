//! What the embedder has to say about the debugger's pauses ([`super::Builder::allow_debugger`]).

use super::CONFIG;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

pub(super) struct Hooks {
    pub pause: Box<dyn Fn(&str) -> bool + Send + Sync>,
    pub resume: Box<dyn Fn(&str) + Send + Sync>,
}

#[derive(PartialEq)]
enum Stage {
    Open,
    /// The app closes: no pause begins any more, and those that did are reported as over.
    Closing,
    /// The embedder has heard of the end, and nothing calls it any more.
    Closed,
}

struct Calls {
    stage: Stage,
    /// How many are in the embedder's code.
    running: usize,
    /// The contexts whose pause it allowed and has not heard the end of.
    allowed: Vec<String>,
}

static CALLS: Mutex<Calls> = Mutex::new(Calls {
    stage: Stage::Open,
    running: 0,
    allowed: Vec::new(),
});
static RETURNED: Condvar = Condvar::new();

fn calls() -> MutexGuard<'static, Calls> {
    CALLS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn hooks() -> Option<&'static Hooks> {
    CONFIG.get()?.debugger.as_ref()
}

/// Whether the debugger may stop the app at all.
pub(crate) fn debuggable() -> bool {
    !super::active() || hooks().is_some()
}

/// Asks the embedder about one pause. [`resumed`] follows if it may begin.
pub(crate) fn may_pause(context: &str) -> bool {
    if !super::active() {
        return true;
    }
    let Some(hooks) = hooks() else {
        return false;
    };
    {
        let mut calls = calls();
        if calls.stage != Stage::Open {
            return false;
        }
        calls.running += 1;
    }
    let allowed = catch_unwind(AssertUnwindSafe(|| (hooks.pause)(context))).unwrap_or(false);
    let mut calls = calls();
    calls.running -= 1;
    if allowed {
        calls.allowed.push(context.to_owned());
    }
    RETURNED.notify_all();
    allowed
}

/// The pause that [`may_pause`] allowed is over.
pub(crate) fn resumed(context: &str) {
    let Some(hooks) = hooks() else { return };
    {
        let mut calls = calls();
        let at = calls.allowed.iter().position(|name| name == context);
        let Some(at) = at.filter(|_| calls.stage != Stage::Closed) else {
            return;
        };
        calls.allowed.swap_remove(at);
        calls.running += 1;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| (hooks.resume)(context)));
    calls().running -= 1;
    RETURNED.notify_all();
}

/// Waits until no call is under way and reports the pauses that the end of the app cut off.
pub(crate) fn closing() {
    let Some(hooks) = hooks() else { return };
    let cut_off = {
        let mut calls = calls();
        if calls.stage == Stage::Open {
            calls.stage = Stage::Closing;
        }
        while calls.running > 0 {
            calls = RETURNED.wait(calls).unwrap_or_else(PoisonError::into_inner);
        }
        if calls.stage == Stage::Closed {
            return;
        }
        std::mem::take(&mut calls.allowed)
    };
    for context in cut_off {
        let _ = catch_unwind(AssertUnwindSafe(|| (hooks.resume)(&context)));
    }
}

pub(super) fn closed() {
    calls().stage = Stage::Closed;
}
