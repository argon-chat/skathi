use super::{current, dec, enc, vm, Cell, G, U};
use redjs::capi::{JSObjectRef, JSValueRef};
use redjs::glue::{BAD_ARG, OK};
use std::ptr::{null, null_mut};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectMakeDeferredPromise(
    ctx: G,
    resolve: *mut JSObjectRef,
    reject: *mut JSObjectRef,
    exception: *mut JSValueRef,
) -> JSObjectRef {
    // SAFETY: redjs calls on the context thread, with writable output slots.
    unsafe {
        if !exception.is_null() {
            *exception = null();
        }
        let m = vm(ctx);
        let promise = m.promise_new();
        let [yes, no] = m.resolvers(promise, 0);
        if promise == U || yes == U || no == U {
            return null_mut();
        }
        if !resolve.is_null() {
            *resolve = enc(yes) as JSObjectRef;
        }
        if !reject.is_null() {
            *reject = enc(no) as JSObjectRef;
        }
        enc(promise) as JSObjectRef
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_promise_pending(g: G) -> u64 {
    enc(unsafe { vm(g) }.promise_new())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_promise_settle(g: G, promise: u64, value: u64, rejected: bool) {
    if current(g) {
        unsafe { vm(g) }.promise_settle(dec(promise), rejected, dec(value));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_promise_mark_handled(g: G, promise: u64) {
    if let Some(Cell::Promise(state)) = unsafe { vm(g) }.cell_mut(dec(promise)) {
        state.handled = true;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_promise_is_handled(g: G, promise: u64) -> bool {
    matches!(unsafe { vm(g) }.cell(dec(promise)), Some(Cell::Promise(state)) if state.handled)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_promise_chain(g: G, value: u64, fulfilled: u64, rejected: u64) -> u64 {
    let m = unsafe { vm(g) };
    let parent = m.promise_resolve(dec(value));
    enc(m.promise_then(parent, dec(fulfilled), dec(rejected)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_promise_info(
    g: G,
    v: u64,
    status_out: *mut u32,
    result_out: *mut u64,
) -> i32 {
    let m = unsafe { vm(g) };
    let p = dec(v);
    if !matches!(m.cell(p), Some(Cell::Promise(_))) || status_out.is_null() || result_out.is_null()
    {
        return BAD_ARG;
    }
    let (status, value) = match m.promise_state(p) {
        None => (0, U),
        Some(Ok(v)) => (1, v),
        Some(Err(v)) => (2, v),
    };
    // SAFETY: redjs supplied writable status and result slots.
    unsafe {
        *status_out = status;
        *result_out = enc(value);
    }
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_queue_microtask(g: G, f: u64) -> i32 {
    if !current(g) {
        return BAD_ARG;
    }
    let m = unsafe { vm(g) };
    let callback = dec(f);
    if !m.callable(callback) {
        return BAD_ARG;
    }
    m.promise_call("queueMicrotask", U, &[callback], false);
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_drain_microtasks(g: G) {
    let m = unsafe { vm(g) };
    let saved = m.gc.checkpoint;
    m.gc.checkpoint =
        (redjs::web::take_task_entry() || saved) && m.depth == 0 && m.native_cells.active.is_null();
    m.drain_jobs();
    m.gc.checkpoint = saved;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_in_js(g: G) -> i32 {
    let m = unsafe { vm(g) };
    i32::from(m.depth != 0 || !m.native_cells.active.is_null())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSGlobalContextSetUnhandledRejectionCallback(
    g: G,
    function: JSObjectRef,
    exception: *mut JSValueRef,
) {
    let m = unsafe { vm(g) };
    let f = dec(function as u64);
    let error = if function.is_null() || m.callable(f) {
        m.jobs.rejection_hook = (!function.is_null()).then_some(f);
        null()
    } else {
        enc(m.promise_error("TypeError", "Rejection callback must be callable")) as JSValueRef
    };
    if !exception.is_null() {
        // SAFETY: the C API provides a writable exception slot when non-null.
        unsafe { *exception = error }
    }
}
