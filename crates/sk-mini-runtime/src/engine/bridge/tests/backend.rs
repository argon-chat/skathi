use super::{empty_vm, G};
use redjs::api::{Context, Error, HostArgs, Value};
use redjs::backend::{self, GcDelivery, GcMode};
use redjs::webapi::util::{host_create, make_named_host_class, NamedProps};
use redjs::{capi, ffi, glue, web};

#[test]
fn source_is_rejected_without_executing_or_leaving_a_pending_throw() {
    let mut m = empty_vm();
    let g = m.red_ctx();
    // SAFETY: the VM remains live on this thread for all calls.
    unsafe {
        let c = Context::from_raw(g);
        const { assert!(!backend::JSC && !backend::SOURCE && !backend::DEBUGGER) }
        let Err(Error::Exception(error)) = c.eval("globalThis.ran = true") else {
            panic!("expected a script error")
        };
        let name = c.get(error, &c.atom("name")).unwrap();
        assert_eq!(c.read_string(name).unwrap(), "TypeError");
        assert!(c.global_get("ran").unwrap().is_undefined());
        assert_eq!(glue::rjs_exception_pending(g, &mut 0), 0);
    }
}

#[test]
fn class_callbacks_transfer_exceptions_once() {
    struct Property;
    impl NamedProps for Property {
        unsafe fn get(&mut self, _: G, _: u64, name: &str) -> Result<Option<u64>, u64> {
            match name {
                "answer" => Ok(Some(Value::int32(42).0)),
                "throw" => Err(Value::int32(17).0),
                _ => Ok(None),
            }
        }

        unsafe fn delete(&mut self, _: G, _: u64, _: &str) -> Result<bool, u64> {
            Err(Value::int32(23).0)
        }
    }

    let mut m = empty_vm();
    let g = m.red_ctx();
    // SAFETY: the class owns the data and the atom stays live through the delete call.
    unsafe {
        let c = Context::from_raw(g);
        let class = make_named_host_class::<Property>("Property");
        let object = Value(host_create(g, class, 0, Property));
        capi::JSClassRelease(class);
        let thrown = c.get(object, &c.atom("throw")).unwrap_err();
        assert!(matches!(thrown, Error::Exception(v) if v == Value::int32(17)));
        assert_eq!(glue::rjs_exception_pending(g, &mut 0), 0);
        let atom = glue::rjs_atom8(g, b"answer".as_ptr(), 6);
        let status = glue::rjs_delete(g, object.0, atom);
        glue::rjs_atom_free(g, atom);
        assert_eq!(status, -1);
        assert_eq!(glue::rjs_exception_pending(g, &mut 0), 0);
        assert_eq!(c.get(object, &c.atom("answer")).unwrap(), Value::int32(42));
    }
}

#[test]
fn presence_checks_consume_proxy_exceptions_and_return_the_thrown_value_when_requested() {
    let mut m = empty_vm();
    let g = m.red_ctx();
    // SAFETY: the proxy and its atom belong to the live context on this thread.
    unsafe {
        let c = Context::from_raw(g);
        let trap = c
            .function("throw", 0, |g, _| {
                Context::from_raw(g).throw(Value::int32(37));
                Value::undefined().0
            })
            .unwrap();
        let target = c.object();
        let handler = c.object();
        for key in ["has", "getOwnPropertyDescriptor"] {
            c.define(handler, &c.atom(key), trap, 0).unwrap();
        }
        let proxy = super::enc(m.alloc(super::Cell::Proxy(
            super::dec(target.0),
            super::dec(handler.0),
        )));
        let atom = glue::rjs_atom8(g, b"x".as_ptr(), 1);
        let status = glue::rjs_has(g, proxy, atom);
        glue::rjs_atom_free(g, atom);
        assert_eq!(status, -1);
        assert_eq!(glue::rjs_exception_pending(g, &mut 0), 0);
        let mut out = 0;
        assert_eq!(glue::rjs_own_get_v(g, proxy, c.string("x").0, &mut out), -1);
        assert_eq!(Value(out), Value::int32(37));
        assert_eq!(glue::rjs_exception_pending(g, &mut 0), 0);
    }
}

#[test]
fn scheduled_tasks_observe_promise_reactions_at_the_checkpoint() {
    let mut m = empty_vm();
    let g = m.red_ctx();
    // SAFETY: the owner pumps both tasks before releasing the protected promises.
    unsafe {
        let c = Context::from_raw(g);
        let f = c
            .function("identity", 1, |_, frame| HostArgs::new(frame).arg(0).0)
            .unwrap();
        let promise = glue::rjs_promise_pending(g);
        c.protect(Value(promise));
        let next = Value(glue::rjs_promise_chain(
            g,
            promise,
            f.0,
            Value::undefined().0,
        ));
        c.protect(next);
        web::schedule_for(
            g,
            c.id(),
            0.0,
            Box::new(move |g| {
                glue::rjs_promise_settle(g, promise, Value::int32(42).0, false);
            }),
        );
        web::schedule_for(
            g,
            c.id(),
            0.0,
            Box::new(move |g| {
                let c = Context::from_raw(g);
                let (state, result) = c.promise_info(next).unwrap();
                assert_eq!(state, 1);
                c.global_set("observed", result).unwrap();
            }),
        );
        m.red_pump();
        assert_eq!(c.global_get("observed").unwrap(), Value::int32(42));
        c.unprotect(next);
        c.unprotect(Value(promise));
    }
}

#[test]
fn full_gc_requests_survive_younger_requests_until_the_safepoint() {
    let mut m = empty_vm();
    let g = m.red_ctx();
    // SAFETY: all requests and safepoints run on the VM thread.
    unsafe {
        let c = Context::from_raw(g);
        for request in [GcMode::Full, GcMode::AsyncFull] {
            let before = c.gc_stats().full_collections;
            assert_eq!(c.request_gc(GcMode::Young), GcDelivery::Deferred);
            assert!(m.gc_requested() && !m.full_requested());
            assert_eq!(c.request_gc(request), GcDelivery::Deferred);
            ffi::redjs_gc(g, 1);
            assert!(m.full_requested());
            assert_eq!(glue::rjs_gc_timers_due_s(g), 0.0);
            assert_eq!(c.gc_stats().full_collections, before);
            m.end_turn_gc();
            assert!(c.gc_stats().full_collections > before);
            assert!(!m.gc_requested());
        }
        for release in [
            ffi::redjs_release_memory,
            ffi::redjs_release_memory_and_code,
        ] {
            release(g);
            assert!(m.full_requested());
            m.end_turn_gc();
            assert!(!m.gc_requested());
        }
    }
}
