//! `gc` in `skathi:runtime`: collections on demand, heap figures, and `pressure` from the OS.
//!
//! The OS is watched from the start, listener or not: on `critical` the host releases the
//! engine's garbage itself, after the app's listeners have had the chance to drop what they hold.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::Mutex;

use sk_runtime::redjs::context::ContextId;
use sk_runtime::redjs::ffi::redjs_protect;
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;

use crate::gc::pressure::{self, Level};
use crate::gc::{self as engine, Collection};
use crate::stdlib::support::tasks;
use crate::stdlib::support::{self, *};
use crate::stdlib::Profile;

/// The workers whose `gc` hears `pressure`; the window's is [`tasks::main`].
static WORKERS: Mutex<Vec<ContextId>> = Mutex::new(Vec::new());

thread_local! {
    /// The `gc` object and the context it lives in. A worker's thread runs only its own context.
    static GC: Cell<(usize, u64)> = const { Cell::new((0, 0)) };
    /// `Reflect.ownKeys` and `Reflect.deleteProperty`, taken before the page can replace them.
    static REFLECT: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    /// One release after `code: true` frees what every such call let go of.
    static CODE_RELEASE_QUEUED: Cell<bool> = const { Cell::new(false) };
}

fn is_gc(this: u64) -> bool {
    this != 0 && this == GC.get().1
}

std_fn!(fn get_onpressure(g, args) {
    if !is_gc(args.this().0) {
        return type_error(g, "Illegal invocation");
    }
    let v = support::slot_get(g, args.this().0, "onpressure");
    Ok(if events::is_callable(g, v) { v } else { NULL })
});

std_fn!(fn set_onpressure(g, args) {
    if !is_gc(args.this().0) {
        return type_error(g, "Illegal invocation");
    }
    let v = args.arg(0).0;
    let v = if events::is_callable(g, v) { v } else { NULL };
    support::slot_set(g, args.this().0, "onpressure", v);
    Ok(UNDEF)
});

unsafe fn flag(g: *mut c_void, bag: u64, name: &str) -> Js<Option<bool>> {
    unsafe {
        let v = try_option(g, bag, name)?;
        Ok((v != UNDEF).then(|| glue::rjs_to_boolean(g, v) != 0))
    }
}

std_fn!(fn collect(g, args) {
    let bag = args.arg(0).0;
    let young = choice(g, try_option(g, bag, "mode")?, &["full", "young"], 0, "gc.collect: mode")? == 1;
    let release = flag(g, bag, "release")?;
    let code = flag(g, bag, "code")?.unwrap_or(false);
    let how = match (young, release, code) {
        (true, None | Some(false), false) => Collection::Young,
        (true, ..) => {
            return type_error(g, "gc.collect: a young collection gives nothing back to the OS; leave out release and code, or use mode \"full\"");
        }
        (false, Some(false), true) => {
            return type_error(g, "gc.collect: code: true also releases memory; leave out release or set it to true");
        }
        (false, Some(false), false) => Collection::Full,
        (false, _, true) => Collection::ReleaseCode,
        (false, _, false) => Collection::Release,
    };
    let taken = engine::collect(g, how);
    // JSC drops code only once JS has left the stack, after the collections above; this frees it.
    if how == Collection::ReleaseCode && !CODE_RELEASE_QUEUED.replace(true) {
        let context = g as usize;
        tasks::finish(tasks::owner(g), Box::new(move || {
            CODE_RELEASE_QUEUED.set(false);
            // SAFETY: results run in their own context's pump, on its thread, while it is live.
            unsafe { engine::collect(context as *mut c_void, Collection::Release) };
        }));
    }
    Ok(enc_f64(taken))
});

unsafe fn counted(g: *mut c_void, count: u64, ms: f64) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "count", enc_f64(count as f64), 0);
        define(g, o, "totalMs", enc_f64(ms), 0);
        o
    }
}

std_fn!(fn stats(g, _args) {
    let mut heap = sk_runtime::redjs::ffi::RjsHeapUsage::default();
    let mut gc = sk_runtime::redjs::ffi::RjsGcStats::default();
    glue::rjs_heap_usage(g, &mut heap);
    glue::rjs_gc_stats(g, &mut gc);
    let o = new_object(g, UNDEF);
    for (name, v) in [
        ("heapSize", heap.size),
        ("heapCapacity", heap.capacity),
        ("extraMemory", heap.extra_memory),
        ("objects", heap.object_count),
        ("protectedObjects", heap.protected_object_count),
    ] {
        define(g, o, name, enc_f64(v as f64), 0);
    }
    let c = new_object(g, UNDEF);
    define(g, c, "count", enc_f64((gc.eden_collections + gc.full_collections) as f64), 0);
    define(g, c, "totalMs", enc_f64(gc.eden_ms + gc.full_ms), 0);
    define(g, c, "lastMs", enc_f64(gc.last_ms), 0);
    define(g, c, "young", counted(g, gc.eden_collections, gc.eden_ms), 0);
    define(g, c, "full", counted(g, gc.full_collections, gc.full_ms), 0);
    define(g, o, "collections", c, 0);
    Ok(o)
});

/// Node's `process.memoryUsage()`, in bytes. JSC counts `external` in its heap's size and capacity;
/// Node does not.
pub(super) unsafe fn memory_usage(g: *mut c_void) -> u64 {
    unsafe {
        let mut heap = sk_runtime::redjs::ffi::RjsHeapUsage::default();
        glue::rjs_heap_usage(g, &mut heap);
        let o = new_object(g, UNDEF);
        let rss = engine::resident().unwrap_or(0);
        let external = heap.extra_memory;
        for (name, v) in [
            ("rss", rss),
            ("heapTotal", heap.capacity.saturating_sub(external)),
            ("heapUsed", heap.size.saturating_sub(external)),
            ("external", external),
            ("arrayBuffers", heap.array_buffers),
        ] {
            define(g, o, name, enc_f64(v as f64), 0);
        }
        o
    }
}

fn on_pressure(level: Level) {
    let workers = WORKERS.lock().unwrap().clone();
    tasks::finish(tasks::main(), Box::new(move || deliver(level, true)));
    for context in workers {
        tasks::finish(context, Box::new(move || deliver(level, false)));
    }
}

/// A worker's context ended: its `gc` hears nothing more. On the worker's thread.
pub(crate) fn forget(context: ContextId) {
    WORKERS.lock().unwrap().retain(|c| *c != context);
    GC.set((0, 0));
}

/// `window`: the log line goes to the window thread's log, which a worker's thread does not reach.
fn deliver(level: Level, window: bool) {
    let (g, gc) = GC.get();
    if gc == 0 {
        return;
    }
    let g = g as *mut c_void;
    // SAFETY: in the pump of the context `gc` belongs to, on its thread; `gc` is protected.
    unsafe {
        if events::has_listener(g, gc, "pressure") {
            let event = events::new_trusted_event(g, "pressure");
            define(g, event, "level", js_string(g, level.name()), 2);
            events::dispatch(g, gc, event);
        }
        if level == Level::Critical && crate::reclaim::enabled() {
            let taken = engine::collect(g, Collection::Release);
            if window {
                sk_tree::log::record(
                    "memory",
                    format!("[memory] the system is low on memory — released the JS engine's garbage in {taken:.1} ms"),
                );
            }
        }
    }
}

/// A reload: what the old page listened with goes, and what it put on `gc`.
fn reset() {
    let (g, gc) = GC.get();
    if gc == 0 {
        return;
    }
    let g = g as *mut c_void;
    // SAFETY: on the JS thread; `gc` and the Reflect functions are protected.
    unsafe {
        glue::rjs_define(g, gc, with_state(g, |s| s.s_listeners), UNDEF, 0);
        glue::rjs_define(g, gc, with_state(g, |s| s.s_handler_entries), UNDEF, 0);
        support::slot_set(g, gc, "onpressure", NULL);
        let (own_keys, delete_property) = REFLECT.get();
        if let Ok(keys) = call(g, own_keys, UNDEF, &[gc]) {
            for i in 0..array_len(g, keys) {
                let _ = call(g, delete_property, UNDEF, &[gc, get_i(g, keys, i)]);
            }
        }
    }
}

pub(super) unsafe fn install(g: *mut c_void, std: u64, profile: Profile) {
    unsafe {
        let global = glue::rjs_global(g);
        let event_target = get(g, get(g, global, "EventTarget"), "prototype");
        let reflect = get(g, global, "Reflect");
        let fns = (
            get(g, reflect, "ownKeys"),
            get(g, reflect, "deleteProperty"),
        );
        redjs_protect(g, fns.0);
        redjs_protect(g, fns.1);
        REFLECT.set(fns);
        let class = support::class(
            g,
            &ClassSpec {
                name: "GarbageCollector",
                arity: 0,
                construct: None,
                parent_proto: event_target,
                methods: &[("collect", 0, collect), ("stats", 0, stats)],
                getters: &[],
                accessors: &[("onpressure", get_onpressure, set_onpressure)],
            },
        );
        let gc = new_object(g, class.proto);
        redjs_protect(g, gc);
        GC.set((g as usize, gc));
        define(g, std, "gc", gc, 0);
        match profile {
            Profile::Main => {
                crate::js::on_reload(|_| reset());
                crate::js::on_shutdown(|_| GC.set((0, 0)));
            }
            Profile::Worker => WORKERS.lock().unwrap().push(tasks::owner(g)),
            Profile::Isolate => unreachable!(),
        }
        pressure::watch(on_pressure);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
    use sk_runtime::JsRuntime;

    use super::*;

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
    fn a_worker_collects_and_measures_its_own_heap_and_hears_pressure() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                crate::stdlib::install(rt);
                let context = rt.ctx();
                let body = "const gc = __sk_std.gc; \
                    gc.onpressure = (e) => postMessage({ pressure: e.level }); \
                    const before = gc.stats().collections.full.count; \
                    gc.collect({ code: true }); \
                    setTimeout(() => { const s = gc.stats(); \
                      postMessage({ objects: s.objects, full: s.collections.full.count - before }); }, 20);";
                context
                    .eval(&format!(
                        "globalThis.__held = Array.from({{ length: 300000 }}, (_, i) => ({{ i }})); \
                         globalThis.__got = []; globalThis.__levels = []; \
                         globalThis.__w = new Worker('data:text/javascript,' + encodeURIComponent({body:?})); \
                         __w.onmessage = ({{ data }}) => data.pressure ? __levels.push(data.pressure) : __got.push(data); 0"
                    ))
                    .unwrap();
                assert!(pump_until(rt, "__got.length === 1"), "the worker reported");
                let number =
                    |code: &str| context.eval(code).ok().and_then(|v| v.as_number()).unwrap();
                let mine =
                    number("__sk_std.gc.collect({ release: false }), __sk_std.gc.stats().objects");
                let theirs = number("__got[0].objects");
                assert!(mine >= 300000.0, "the window holds its objects: {mine}");
                assert!(
                    theirs < mine / 2.0,
                    "the worker measured its own heap: {theirs} of {mine}"
                );
                assert!(
                    number("__got[0].full") >= 1.0,
                    "the worker's heap was collected"
                );

                context.eval("__levels.length = 0").unwrap();
                on_pressure(Level::Moderate);
                // A busy machine may tell of a pressure of its own at any time.
                assert!(
                    pump_until(rt, "__levels.includes('moderate')"),
                    "the worker heard the pressure"
                );
                context.eval("__w.terminate(); 0").unwrap();
            })
        });
    }
}
