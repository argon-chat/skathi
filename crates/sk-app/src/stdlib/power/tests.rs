use super::*;
use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
use sk_runtime::JsRuntime;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

thread_local! {
    pub(super) static DROP_NEXT: Cell<bool> = const { Cell::new(false) };
}

static RELEASED_BEFORE_TEARDOWN: AtomicBool = AtomicBool::new(false);
static REQUESTS: Mutex<Vec<(Owner, String, Level)>> = Mutex::new(Vec::new());

struct Recording(Owner, String);

impl Drop for Recording {
    fn drop(&mut self) {
        let mut requests = REQUESTS.lock().unwrap();
        if matches!(self.0, Owner::Worker(_)) && self.1 == "sync" {
            // During a thread-local destructor LIVE is already inaccessible.
            RELEASED_BEFORE_TEARDOWN.store(
                LIVE.try_with(|_| WORKER.get().is_some()).unwrap_or(false),
                Ordering::Release,
            );
        }
        let index = requests
            .iter()
            .position(|(owner, reason, _)| *owner == self.0 && *reason == self.1)
            .unwrap();
        requests.remove(index);
    }
}

pub(super) fn record(level: Level, reason: &str, owner: Owner) -> Option<Outcome> {
    match reason {
        "unsupported" => Some(Err(HoldError::Unsupported)),
        "refused" => Some(Err(HoldError::Refused)),
        "native" => None,
        _ => {
            REQUESTS
                .lock()
                .unwrap()
                .push((owner, reason.to_owned(), level));
            Some(Ok(Box::new(Recording(owner, reason.to_owned()))))
        }
    }
}

fn until(rt: &JsRuntime, ready: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(Instant::now() < end, "power operation timed out");
        rt.pump(PUMP_MICROTASKS | PUMP_TIMERS);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn run(rt: &JsRuntime, script: &str) -> String {
    let ctx = rt.ctx();
    ctx.eval(&format!(
        r#"
        globalThis.powerResult = null;
        (async () => {{
            const {{ power }} = __sk_std.power;
            const keep = (...args) => power.keepAwake(...args);
            const options = {{ reason: "export" }};
            {script}
        }})().then(v => powerResult = String(v), e => powerResult = "unexpected: " + e);
        0
    "#
    ))
    .unwrap();
    until(rt, || {
        ctx.eval("powerResult !== null").unwrap().as_bool() == Some(true)
    });
    ctx.read_string(ctx.eval("powerResult").unwrap()).unwrap()
}

fn check(test: impl FnOnce(&JsRuntime) + Send + 'static) {
    sk_runtime::testing::on_js_thread(move || {
        JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            test(rt);
            until(rt, || REQUESTS.lock().unwrap().is_empty());
        })
    });
}

#[test]
fn task_settles_after_release_and_preserves_values_and_errors() {
    check(|rt| {
        let log = run(
            rt,
            r#"
            const events = [];
            const error = {};
            for (const task of [() => 5, () => ({then(resolve) { resolve(6) }}),
                                () => { throw error }, () => Promise.reject(error)]) {
                let hold;
                try {
                    events.push(await keep(options, h => {
                        hold = h;
                        h.onrelease = e => events.push(e.cause);
                        return task();
                    }));
                } catch (e) { events.push(e === error); }
                events.push(hold.released);
            }
            return events;
        "#,
        );
        assert_eq!(
            log,
            "release,5,true,release,6,true,release,true,true,release,true,true"
        );
    });
}

#[test]
fn release_dispose_abort_and_timeout_each_fire_once() {
    check(|rt| {
        let log = run(
            rt,
            r#"
            const log = [];
            const manual = await keep({ ...options, level: "display" });
            log.push(manual instanceof EventTarget, manual.level, manual.reason, manual.released);
            manual.addEventListener("release", e => log.push(e.cause, manual.released));
            manual[Symbol.dispose]();
            manual.release();
            const controller = new AbortController();
            log.push(await keep({ ...options, signal: controller.signal }, h => {
                h.onrelease = e => log.push(e.cause);
                controller.abort();
                h.release();
                return h.released;
            }));
            for (const timeout of [2, __sk_std.time.TimeSpan.fromMilliseconds(2)]) {
                log.push(await keep({ ...options, timeout }, h => new Promise(resolve => {
                    h.onrelease = e => resolve(e.cause);
                })));
            }
            return log;
        "#,
        );
        assert_eq!(
            log,
            "true,display,export,false,release,true,abort,true,timeout,timeout"
        );
    });
}

#[test]
fn invalid_options_and_aborted_signals_skip_the_task_but_os_failure_runs_it() {
    check(|rt| {
        let log = run(
            rt,
            r#"
            const log = [];
            const bad = async (...args) => {
                try { await keep(...args); return false; } catch (e) { return e instanceof TypeError; }
            };
            for (const changes of [{reason: " "}, {reason: "x".repeat(201)}, {level: "idle"},
                                   ...["\n", "\u0085", "\u202e", "\u2067"].map(c => ({reason: "x" + c + "y"})),
                                   {timeout: -1}, {timeout: NaN}, {timeout: "1"}, {signal: {}}]) {
                if (!await bad({...options, ...changes}, () => log.push("ran"))) return "accepted";
            }
            if (!await bad(options, undefined)) return "accepted";
            const controller = new AbortController();
            const reason = {};
            controller.abort(reason);
            try { await keep({...options, signal: controller.signal}, () => log.push("ran")); }
            catch (e) { log.push(e === reason); }
            const pending = new AbortController();
            const result = keep({...options, signal: pending.signal});
            const task = keep({...options, signal: pending.signal}, h => h.released);
            pending.abort(reason);
            try { await result; } catch (e) { log.push(e === reason); }
            log.push(await task);
            for (const reason of ["refused", "unsupported"]) {
                try { await keep({reason}); } catch (e) { log.push(e.name, e.code); }
                log.push(await keep({reason}, h => h.released));
            }
            return log;
        "#,
        );
        assert_eq!(
            log,
            "true,true,true,NotAllowedError,EACCES,true,NotSupportedError,ENOTSUP,true"
        );
    });
}

#[test]
fn dropped_acquisition_rejects_without_running_the_task() {
    check(|rt| {
        DROP_NEXT.set(true);
        let log = run(
            rt,
            r#"
            let ran = false;
            try { await keep(options, () => { ran = true }); }
            catch (e) { return [e.name, e.code, ran]; }
        "#,
        );
        assert_eq!(log, "OperationError,EIO,false");
        assert!(PENDING.with(|p| p.borrow().is_empty()));
    });
}

#[test]
fn collection_and_terminate_for_reload_keep_the_hold_until_page_reload() {
    check(|rt| {
        let ctx = rt.ctx();
        assert_eq!(
            run(
                rt,
                r#"
            globalThis.powerEvents = [];
            const hold = await keep(options);
            globalThis.weakHold = new WeakRef(hold);
            hold.onrelease = e => powerEvents.push(e.cause);
            return "held";
        "#
            ),
            "held"
        );
        ctx.gc();
        assert!(crate::stdlib::isolator::terminate_for_reload(ctx));
        assert_eq!(
            ctx.eval("weakHold.deref()?.released").unwrap().as_bool(),
            Some(false)
        );
        assert_eq!(
            &*REQUESTS.lock().unwrap(),
            &[(Owner::Page, "export".into(), Level::System)]
        );
        ctx.eval(r#"__sk_std.power.power.keepAwake({reason: "pending"}).catch(e => powerEvents.push(e.name, e.code)); 0"#).unwrap();
        crate::js::reload(ctx);
        assert_eq!(
            ctx.eval("weakHold.deref()?.released").unwrap().as_bool(),
            Some(true)
        );
        until(rt, || {
            ctx.eval("powerEvents.length > 0").unwrap().as_bool() == Some(true)
        });
        assert_eq!(
            ctx.read_string(ctx.eval("String(powerEvents)").unwrap())
                .unwrap(),
            "AbortError,ECANCELED"
        );
    });
}

#[test]
fn isolate_grants_and_disposal_are_scoped_to_the_owner() {
    check(|rt| {
        let result = run(
            rt,
            r#"
            const {isolator} = __sk_std.isolator;
            const page = await keep(options);
            const log = [];
            for (const level of ["realm","vm"]) {
                const denied = await isolator.create({level});
                try { await denied.import("skathi:power"); }
                catch (e) { log.push(e.code); }
                await denied.terminate();
                const guest = await isolator.create({level, modules:["skathi:power"]});
                log.push(await guest.evaluate("import('skathi:power').then(async ({power}) => { globalThis.h = await power.keepAwake({reason:'plugin'}); return h.released })"));
                await guest[Symbol.asyncDispose]();
                await guest.exited;
            }
            return log;
        "#,
        );
        assert_eq!(result, "module,false,module,false");
        assert_eq!(
            &*REQUESTS.lock().unwrap(),
            &[(Owner::Page, "export".into(), Level::System)]
        );
        crate::js::reload(rt.ctx());
    });
}

#[test]
fn terminating_a_worker_releases_its_own_request() {
    check(|rt| {
        RELEASED_BEFORE_TEARDOWN.store(false, Ordering::Release);
        assert_eq!(
            run(
                rt,
                r#"
            globalThis.pageHold = await keep(options);
            const body = "__sk_std.power.power.keepAwake({reason:'sync'}).then(h => postMessage(h.level))";
            globalThis.powerWorker = new Worker("data:text/javascript," + encodeURIComponent(body));
            return new Promise(resolve => powerWorker.onmessage = e => resolve(e.data));
        "#
            ),
            "system"
        );
        assert!(REQUESTS
            .lock()
            .unwrap()
            .iter()
            .any(|(owner, reason, _)| matches!(owner, Owner::Worker(_)) && reason == "sync"));
        rt.ctx().eval("powerWorker.terminate(); 0").unwrap();
        until(rt, || REQUESTS.lock().unwrap().len() == 1);
        assert!(RELEASED_BEFORE_TEARDOWN.load(Ordering::Acquire));
        assert_eq!(
            run(
                rt,
                "const live = !pageHold.released; pageHold.release(); return live;"
            ),
            "true"
        );
    });
}

#[cfg(not(feature = "power"))]
#[test]
fn feature_off_still_imports() {
    check(|rt| {
        assert_eq!(
            run(
                rt,
                "try { await keep({reason:'native'}); } catch (e) { return [e.name, e.code]; }"
            ),
            "NotSupportedError,ENOTSUP"
        );
    });
}
