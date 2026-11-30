//! Work finished on other threads, settled on the JS thread: the promise of a call, the argument
//! errors that reject it, and the queue the pump drains.

#![cfg_attr(
    not(any(feature = "fs", feature = "serial", feature = "hid", feature = "usb")),
    allow(dead_code)
)]

use std::ffi::c_void;
use std::sync::Mutex;

use sk_runtime::host;
use sk_runtime::redjs::ffi::redjs_unprotect;
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

use super::failure::Failure;
use super::{Js, Thrown};
use crate::stdlib::memory::{self, Region};

pub(crate) type Done = Box<dyn FnOnce() + Send>;
/// Called with `false` when no worker could take it: it then answers without doing the work.
pub(crate) type Job = Box<dyn FnOnce(bool) -> Done + Send>;

static FINISHED: Mutex<Vec<Done>> = Mutex::new(Vec::new());

/// Runs `done` on the JS thread at the next pump, which it wakes, a hidden window too.
pub(crate) fn finish(done: Done) {
    FINISHED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(done);
    sk_runtime::frames::wake();
    crate::background::prompt();
}

pub(crate) fn pump() {
    let finished = std::mem::take(&mut *FINISHED.lock().unwrap_or_else(|e| e.into_inner()));
    for done in finished {
        done();
    }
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

pub(crate) type Settle<R> = Box<dyn FnOnce(Result<R, Failure>) -> Done + Send>;

/// A promise and what settles it from any thread: the outcome in, the step for the JS thread
/// out, `answer` making the value there. A lent `NativeBuffer` comes back first, whatever the
/// outcome.
pub(crate) unsafe fn settled_by<R: Send + 'static>(
    g: *mut c_void,
    lent: Option<u64>,
    answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
) -> (u64, Settle<R>) {
    unsafe {
        let (promise, settler) = host::deferred(g);
        let g = g as usize;
        let settle: Settle<R> = Box::new(move |result| {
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
            })
        });
        (promise, settle)
    }
}

/// A promise and the job that settles it: `work` on a worker, `answer` making the value on the
/// JS thread.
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
