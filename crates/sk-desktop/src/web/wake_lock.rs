//! Screen Wake Lock: one system request while any sentinel is active; a hidden page releases them all.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use crate::power::{self, Hold, Level, Owner};
use sk_runtime::host;
use sk_runtime::host_fn;
use sk_runtime::redjs::capi::JSClassRef;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;

use super::{handler_get, handler_set, rejected};

struct Sentinel {
    released: bool,
}

thread_local! {
    static CLASS: Cell<usize> = const { Cell::new(0) };
    static PROTO: Cell<u64> = const { Cell::new(0) };
    static WAKE_LOCK: Cell<u64> = const { Cell::new(0) };
    static ACTIVE: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static HOLD: RefCell<Option<Hold>> = const { RefCell::new(None) };
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

fn class() -> JSClassRef {
    CLASS.with(|c| c.get()) as JSClassRef
}

unsafe fn sentinel<'a>(g: *mut c_void, v: u64) -> Option<&'a mut Sentinel> {
    unsafe { host_data::<Sentinel>(g, class(), v) }
}

unsafe fn page_hidden(g: *mut c_void) -> bool {
    unsafe { get(g, with_state(g, |s| s.document), "hidden") == TRUE }
}

unsafe fn release(g: *mut c_void, obj: u64) {
    unsafe {
        let Some(s) = sentinel(g, obj) else { return };
        if s.released {
            return;
        }
        s.released = true;
        let empty = ACTIVE.with(|a| {
            let mut a = a.borrow_mut();
            a.retain(|&o| o != obj);
            a.is_empty()
        });
        if empty {
            HOLD.take();
        }
        events::dispatch(g, obj, events::new_trusted_event(g, "release"));
        redjs_unprotect(g, obj);
    }
}

struct Pending {
    token: u32,
    waiters: Vec<host::Settler>,
    result: Arc<Mutex<Option<Hold>>>,
}

unsafe fn create(g: *mut c_void) -> u64 {
    unsafe {
        let obj = host_create(
            g,
            class(),
            PROTO.with(|p| p.get()),
            Sentinel { released: false },
        );
        redjs_protect(g, obj);
        ACTIVE.with(|a| a.borrow_mut().push(obj));
        obj
    }
}

unsafe fn cancel(g: *mut c_void) {
    if let Some(pending) = PENDING.take() {
        unsafe {
            let error = host::error(
                g,
                "NotAllowedError",
                "The requesting page is no longer visible",
            );
            super::abandon(g, pending.token, error);
            for waiter in pending.waiters {
                waiter.reject(g, error);
            }
        }
    }
}

unsafe fn complete(g: *mut c_void, _: u32, _: &serde_json::Value, _: u64) -> Result<u64, u64> {
    let pending = PENDING.take().unwrap();
    let hold = pending
        .result
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    unsafe {
        if hold.is_none() || page_hidden(g) {
            let error = host::error(
                g,
                "NotAllowedError",
                "The system could not keep the screen on for this page",
            );
            for waiter in pending.waiters {
                waiter.reject(g, error);
            }
            return Err(error);
        }
        HOLD.set(hold);
        let first = create(g);
        for waiter in pending.waiters {
            waiter.resolve(g, create(g));
        }
        Ok(first)
    }
}

unsafe fn acquire(g: *mut c_void) -> u64 {
    if HOLD.with(|held| held.borrow().is_some()) {
        return unsafe { resolved_promise(g, create(g)) };
    }
    PENDING.with(|slot| {
        let mut pending = slot.borrow_mut();
        if let Some(batch) = pending.as_mut() {
            let (promise, waiter) = unsafe { host::deferred(g) };
            batch.waiters.push(waiter);
            return promise;
        }
        let token = crate::next_token();
        let result = Arc::new(Mutex::new(None));
        let weak = Arc::downgrade(&result);
        *pending = Some(Pending {
            token,
            waiters: Vec::new(),
            result,
        });
        let started = power::enqueue(Box::new(move || {
            if weak.strong_count() == 0 {
                return;
            }
            let hold = std::panic::catch_unwind(|| {
                power::hold(Level::Display, "Screen Wake Lock", Owner::Page)
            })
            .ok()
            .and_then(Result::ok);
            if let Some(result) = weak.upgrade() {
                *result.lock().unwrap_or_else(|p| p.into_inner()) = hold;
                crate::settle(token, Ok("null".into()));
            }
        }));
        if !started {
            crate::settle(token, Ok("null".into()));
        }
        unsafe { super::awaiting(g, Ok(token), complete) }
    })
}

pub(crate) unsafe fn reset(g: *mut c_void) {
    unsafe {
        cancel(g);
        HOLD.take();
        for object in ACTIVE.take() {
            if let Some(s) = sentinel(g, object) {
                s.released = true;
            }
            redjs_unprotect(g, object);
        }
    }
}

host_fn!(fn request(g, args) {
    unsafe {
        let v = args.arg(0).0;
        let ty = if v == UNDEF { Some("screen".to_string()) } else { to_js_string(g, v).ok().and_then(|s| read_string(g, s)) };
        if ty.as_deref() != Some("screen") {
            let shown = ty.unwrap_or_default();
            return rejected(g, "TypeError", &format!("Failed to execute 'request' on 'WakeLock': The provided value '{shown}' is not a valid enum value of type WakeLockType."));
        }
        if page_hidden(g) {
            return rejected(g, "NotAllowedError", "The requesting page is not visible");
        }
        acquire(g)
    }
});

host_fn!(fn sentinel_release(g, args) {
    unsafe {
        let this = args.this().0;
        if sentinel(g, this).is_none() {
            return throw_type_error(g, "Illegal invocation");
        }
        release(g, this);
        resolved_promise(g, UNDEF)
    }
});

host_fn!(fn sentinel_released(g, args) {
    unsafe {
        match sentinel(g, args.this().0) {
            Some(s) => enc_bool(s.released),
            None => throw_type_error(g, "Illegal invocation"),
        }
    }
});

host_fn!(fn sentinel_type(g, args) {
    unsafe {
        match sentinel(g, args.this().0) {
            Some(_) => js_string(g, "screen"),
            None => throw_type_error(g, "Illegal invocation"),
        }
    }
});

host_fn!(fn get_onrelease(g, args) {
    unsafe { handler_get(g, args.this().0, "onrelease") }
});

host_fn!(fn set_onrelease(g, args) {
    unsafe { handler_set(g, args.this().0, "onrelease", args.arg(0).0) };
    UNDEF
});

host_fn!(fn on_visibility(g, _args) {
    unsafe {
        if page_hidden(g) {
            cancel(g);
            for obj in ACTIVE.with(|a| a.borrow().clone()) {
                release(g, obj);
            }
        }
    }
    UNDEF
});

host_fn!(fn navigator_wake_lock(_g, _args) {
    WAKE_LOCK.with(|w| w.get())
});

pub(super) unsafe fn install(g: *mut c_void, nav: u64, event_target: u64) {
    unsafe {
        CLASS.with(|c| c.set(make_host_class::<Sentinel>("WakeLockSentinel") as usize));
        let sentinel = define_class(
            g,
            &ClassSpec {
                name: "WakeLockSentinel",
                arity: 0,
                construct: None,
                parent_proto: event_target,
                methods: &[("release", 0, sentinel_release)],
                getters: &[("released", sentinel_released), ("type", sentinel_type)],
                accessors: &[("onrelease", get_onrelease, set_onrelease)],
            },
        );
        PROTO.with(|p| p.set(sentinel.proto));
        let wake_lock = define_class(
            g,
            &ClassSpec {
                name: "WakeLock",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("request", 0, request)],
                getters: &[],
                accessors: &[],
            },
        );
        let instance = new_object(g, wake_lock.proto);
        redjs_protect(g, instance);
        WAKE_LOCK.with(|w| w.set(instance));
        super::define_getter(g, nav, "wakeLock", navigator_wake_lock);
        let document = with_state(g, |s| s.document);
        let add = get(g, document, "addEventListener");
        let _ = call(
            g,
            add,
            document,
            &[
                js_string(g, "visibilitychange"),
                make_fn(g, "", 0, on_visibility),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hiding_while_acquiring_rejects_all_waiters_even_if_shown_again() {
        let _lock = crate::power::TEST_LOCK.lock().unwrap();
        let out = super::super::testing::run_queued(
            r#"
            const requests = [navigator.wakeLock.request(), navigator.wakeLock.request()];
            Object.defineProperty(document, 'hidden', { value: true, configurable: true });
            document.dispatchEvent(new Event('visibilitychange'));
            Object.defineProperty(document, 'hidden', { value: false, configurable: true });
            return (await Promise.allSettled(requests)).map(r => r.reason?.name);
            "#,
            |_| {},
            crate::power::drain_queue,
        );
        assert_eq!(out, "NotAllowedError,NotAllowedError");
    }

    #[test]
    fn sentinels_share_one_request_and_a_hidden_page_releases_them() {
        let _lock = crate::power::TEST_LOCK.lock().unwrap();
        let run = || {
            super::super::testing::run_queued(
            "const log = []; \
             const [a,b] = await Promise.all([navigator.wakeLock.request('screen'), navigator.wakeLock.request()]); \
             const c = await navigator.wakeLock.request(); await c.release(); \
             a.onrelease = (e) => log.push('on:' + e.type); a.addEventListener('release', () => log.push('listener')); \
             log.push(a.type, a.released, a instanceof EventTarget, a instanceof WakeLockSentinel); \
             await a.release(); await a.release(); log.push(a.released); \
             try { await navigator.wakeLock.request('system'); } catch (e) { log.push(e instanceof TypeError); } \
             try { new WakeLockSentinel(); } catch (e) { log.push('ctor:' + (e instanceof TypeError)); } \
             Object.defineProperty(document, 'hidden', { value: true, configurable: true }); \
             document.dispatchEvent(new Event('visibilitychange')); log.push(b.released); \
             try { await navigator.wakeLock.request(); } catch (e) { log.push(e.name); } \
             Object.defineProperty(document, 'hidden', { value: false, configurable: true }); \
             return log.join();",
             |_| {},
             crate::power::drain_queue,
        )
        };
        #[cfg(target_os = "linux")]
        let out = crate::power::screen_test(run);
        #[cfg(not(target_os = "linux"))]
        let out = run();
        assert!(crate::power::holds().is_empty());
        assert_eq!(
            out,
            "screen,false,true,true,listener,on:release,true,true,ctor:true,true,NotAllowedError"
        );
    }
}
