use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::transport::*;
use super::{Endpoint, Grants};
use sk_runtime::redjs::{agent, context::ContextId, module_loader, web, webapi::messaging};

static THREADS: AtomicUsize = AtomicUsize::new(0);
const MAX_THREADS: usize = 16;
const EXIT_GRACE: Duration = Duration::from_secs(1);

struct ThreadSlot;
impl Drop for ThreadSlot {
    fn drop(&mut self) {
        THREADS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
struct State {
    policy: Option<Arc<super::isolate::network::NetworkPolicy>>,
    target: Option<ContextId>,
    handle: Option<agent::TerminationHandle>,
    exit: Option<Exit>,
    running: bool,
    linger_at: Option<Instant>,
    flushing: bool,
    storage_error: Option<String>,
    deadline: Option<Instant>,
    /// What is left until the deadline of a task whose clock is stopped.
    #[cfg(sk_debugger)]
    left: Option<Duration>,
}

pub(super) struct Vm {
    id: u64,
    app: Arc<super::AppQueue>,
    reports: super::binding::Reports,
    budget: Arc<Budget>,
    task_time: Option<Duration>,
    state: Mutex<State>,
    changed: Condvar,
}

impl sk_runtime::redjs::webapi::isolate::ByteBudget for Vm {
    fn held_bytes(&self) -> usize {
        self.budget.held()
    }
    fn free_bytes(&self) -> usize {
        self.budget.free()
    }
    fn storage_active(&self) -> bool {
        self.exit().is_none()
    }

    fn reserve(&self, bytes: usize) -> bool {
        if self.budget.reserve(bytes) {
            return true;
        }
        self.terminate(Exit::Memory);
        false
    }

    fn try_reserve(&self, bytes: usize) -> bool {
        self.budget.reserve(bytes)
    }
    fn release(&self, bytes: usize) {
        self.budget.release(bytes);
    }
}

impl crate::permissions::Owner for Vm {
    fn alive(&self) -> bool {
        self.exit().is_none()
    }

    fn reserve(&self, bytes: usize) -> bool {
        sk_runtime::redjs::webapi::isolate::ByteBudget::reserve(self, bytes)
    }

    fn try_reserve(&self, bytes: usize) -> bool {
        sk_runtime::redjs::webapi::isolate::ByteBudget::try_reserve(self, bytes)
    }
    fn release(&self, bytes: usize) {
        self.budget.release(bytes);
    }
}

impl Vm {
    pub fn new(
        id: u64,
        app: ContextId,
        budget: Arc<Budget>,
        task_time: Option<Duration>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            app: super::AppQueue::for_owner(app),
            reports: Default::default(),
            budget,
            task_time,
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    fn launch(self: Arc<Self>, grants: Grants) -> Result<(), StartError> {
        THREADS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_THREADS).then_some(n + 1)
            })
            .map_err(|_| {
                StartError::Full("The host already has 16 active Moderate isolates".into())
            })?;
        let slot = ThreadSlot;
        #[cfg(feature = "storages")]
        let disk = grants.storage.disk.clone();
        {
            let mut s = self.state.lock().unwrap();
            #[cfg(feature = "storages")]
            {
                s.flushing = disk.is_some();
            }
            s.running = true;
            s.policy = grants.net.policy.clone();
        }
        let name = format!("skathi-isolate:{}", grants.name);
        agent::spawn(name, move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(grants)));
            let failure = match result {
                Ok(Ok(())) => None,
                Ok(Err(message)) => Some(message),
                Err(_) => Some("The isolate thread panicked".into()),
            };
            self.terminate(Exit::Crashed);
            #[cfg(feature = "storages")]
            let error =
                disk.and_then(|disk| crate::embed::PartitionClaim::finish_vm(self.id, &disk).err());
            let mut s = self.state.lock().unwrap();
            #[cfg(feature = "storages")]
            if error.is_some() {
                s.storage_error = error;
            }
            drop(slot);
            s.flushing = false;
            s.running = false;
            let reason = s.exit.unwrap_or(Exit::Crashed);
            self.changed.notify_all();
            drop(s);
            self.notify(match (reason, failure) {
                (Exit::Crashed, Some(message)) => Frame::Failed(message),
                _ => Frame::Exit(reason),
            });
        })
        .map(|_| ())
        .map_err(|e| StartError::Failed(format!("The isolate thread could not start: {e}")))
    }

    fn notify(&self, frame: Frame) {
        self.send(
            true,
            Envelope {
                frame,
                charge: Charge::new(&self.budget),
            },
        );
    }

    fn run(self: &Arc<Self>, mut grants: Grants) -> Result<(), String> {
        let c = module_loader::context(Rc::new(super::Loader(self.id)))?;
        let g = c.raw();
        let handle = unsafe { agent::prepare(g) };
        let _cleanup = Cleanup {
            g,
            id: self.id,
            handle: handle.clone(),
        };
        let waker = web::set_own_loop(c.id());
        {
            let mut s = self.state.lock().unwrap();
            if s.exit.is_some() {
                return Ok(());
            }
            s.target = Some(c.id());
            s.handle = Some(handle);
        }
        #[cfg(sk_devtools)]
        let name = grants.name.clone();
        #[cfg(feature = "storages")]
        let gate = grants.storage.disk.as_ref().map(|d| d.gate.clone());
        #[cfg(feature = "storages")]
        let guard = gate.as_ref().map(|g| g.lock().unwrap());
        let endpoint = Endpoint::plugin(
            &c,
            self.id,
            self.clone(),
            self.clone(),
            self.budget.clone(),
            &mut grants,
        )?;
        #[cfg(feature = "storages")]
        drop(guard);
        web::set_thread_pump_budget_us(Some(0));
        // SAFETY: this thread's context, until `Cleanup`.
        #[cfg(sk_devtools)]
        unsafe {
            crate::devtools::debugger::started(format!("isolate:{}", self.id), name, g)
        };
        if self.task_time.is_some() {
            let vm = Arc::clone(self);
            agent::spawn("skathi-isolate-deadline".into(), move || vm.watch())
                .map_err(|e| format!("The isolate timer could not start: {e}"))?;
        }
        self.notify(Frame::Ready);
        unsafe {
            agent::run_loop(
                g,
                &waker,
                1000.0,
                || self.exit().is_some(),
                |active| self.running(active),
            );
            if agent::exceeded_heap_limit(g) {
                self.terminate(Exit::Memory);
            }
        }
        drop(endpoint);
        Ok(())
    }

    pub fn running(&self, active: bool) {
        let Some(limit) = self.task_time else { return };
        let mut s = self.state.lock().unwrap();
        if s.deadline.is_some_and(|at| Instant::now() >= at) {
            drop(s);
            self.terminate(Exit::Timeout);
            return;
        }
        s.deadline = if active {
            Instant::now().checked_add(limit)
        } else {
            None
        };
        self.changed.notify_one();
    }

    fn watch(&self) {
        let mut s = self.state.lock().unwrap();
        while s.exit.is_none() {
            match s.deadline {
                None => s = self.changed.wait(s).unwrap(),
                Some(at) => {
                    if let Some(wait) = at.checked_duration_since(Instant::now()) {
                        s = self.changed.wait_timeout(s, wait).unwrap().0;
                    } else {
                        drop(s);
                        self.terminate(Exit::Timeout);
                        return;
                    }
                }
            }
        }
    }

    fn end(&self, reason: Exit) {
        let mut s = self.state.lock().unwrap();
        if s.exit.is_some() {
            return;
        }
        s.exit = Some(reason);
        let policy = s.policy.take();
        if let Some(policy) = &policy {
            policy.revoke_cookies();
        }
        let linger_at = s.running.then(|| Instant::now() + EXIT_GRACE);
        s.linger_at = linger_at;
        self.stop(&s);
        #[cfg(feature = "indexeddb")]
        let target = s.target;
        drop(s);
        if let Some(at) = linger_at {
            self.schedule_exit(at, reason);
        }
        if let Some(policy) = policy {
            policy.close();
        }
        #[cfg(feature = "indexeddb")]
        if let Some(target) = target {
            sk_runtime::redjs::webapi::indexeddb::context_gone(target);
        }
    }

    fn schedule_exit(&self, at: Instant, reason: Exit) {
        let id = self.id;
        let app = self.app.id;
        // A normal exit removes the id from LIVE. No timer owns the VM or its grants.
        self.app.post(move |g| {
            if super::endpoint(id).is_none_or(|e| e.backend.finished().is_some()) {
                return;
            }
            let delay = at.saturating_duration_since(Instant::now()).as_secs_f64() * 1000.0;
            web::schedule_for(
                g,
                app,
                delay,
                Box::new(move |g| {
                    if let Some(e) = super::endpoint(id).filter(|e| e.backend.lingering()) {
                        unsafe { super::binding::finish(g, &e, reason, None) }
                    }
                }),
            );
        });
    }

    fn stop(&self, state: &State) {
        if let Some(handle) = &state.handle {
            handle.terminate();
        }
        if let Some(target) = state.target {
            web::wake(target);
        }
        self.changed.notify_one();
    }
}

struct Cleanup {
    g: *mut c_void,
    id: u64,
    handle: agent::TerminationHandle,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        #[cfg(sk_devtools)]
        crate::devtools::debugger::ended();
        crate::permissions::forget_isolate();
        super::super::fs::forget_thread();
        super::super::network::forget(super::super::support::tasks::owner(self.g));
        super::forget_plugin(self.id);
        web::set_thread_pump_budget_us(None);
        super::super::support::tasks::forget(super::super::support::tasks::owner(self.g));
        unsafe {
            agent::destroy(self.g, Some(&self.handle)).expect("the isolate left its VM");
        }
    }
}

impl Backend for Vm {
    fn address_refused(&self, name: &str, address: std::net::SocketAddr) {
        self.reports
            .address_refused(&self.app, self.id, name, address);
    }
    fn certificate_refused(&self, origin: &str, fingerprint: &str) {
        self.reports
            .certificate_refused(&self.app, self.id, origin, fingerprint);
    }

    fn running(&self, active: bool) {
        Vm::running(self, active);
    }
    #[cfg(sk_debugger)]
    fn clock(&self, on: bool) {
        let now = Instant::now();
        let mut s = self.state.lock().unwrap();
        if on {
            if let Some(left) = s.left.take() {
                s.deadline = now.checked_add(left);
            }
        } else if let Some(at) = s.deadline.take() {
            s.left = Some(at.saturating_duration_since(now));
        }
        self.changed.notify_one();
    }
    unsafe fn decode(
        &self,
        g: *mut c_void,
        data: sk_runtime::redjs::webapi::serialize::Serialized,
    ) -> Result<u64, u64> {
        unsafe { sk_runtime::redjs::webapi::serialize::deserialize(g, data) }
    }
    fn start(self: Arc<Self>, grants: Grants) -> Result<(), StartError> {
        self.launch(grants)
    }
    fn send(&self, to_app: bool, mut envelope: Envelope) -> bool {
        if !matches!(
            envelope.frame,
            Frame::Ready | Frame::Exit(_) | Frame::Failed(_)
        ) && !envelope.frame.account(&mut envelope.charge)
        {
            self.terminate(Exit::Memory);
            return false;
        }
        let state = self.state.lock().unwrap();
        if state.exit.is_some() && !matches!(envelope.frame, Frame::Exit(_) | Frame::Failed(_)) {
            return false;
        }
        let target = if to_app {
            Some(self.app.id)
        } else {
            state.target
        };
        let id = self.id;
        target.is_some_and(|target| {
            let deliver = move |g| super::deliver(g, id, envelope);
            if to_app {
                self.app.post(deliver)
            } else {
                messaging::run_on(target, deliver)
            }
        })
    }

    fn terminate(&self, reason: Exit) {
        self.end(reason);
    }

    fn storage_error(&self) -> Option<String> {
        self.state.lock().unwrap().storage_error.clone()
    }
    fn lingering(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.running && s.linger_at.is_some_and(|at| Instant::now() >= at)
    }
    fn revoked(&self) -> bool {
        self.exit().is_some_and(|why| why != Exit::Closed)
    }
    fn finished(&self) -> Option<Exit> {
        let s = self.state.lock().unwrap();
        if s.running || s.flushing {
            None
        } else {
            s.exit
        }
    }
    fn wait_for_storage(&self, until: Instant) {
        let (mut s, _) = self
            .changed
            .wait_timeout_while(
                self.state.lock().unwrap(),
                until.saturating_duration_since(Instant::now()),
                |s| s.flushing,
            )
            .unwrap();
        if s.flushing {
            s.storage_error.get_or_insert_with(|| {
                "The partition flush is still pending after the shutdown deadline".into()
            });
        }
    }
    fn exit(&self) -> Option<Exit> {
        self.state.lock().unwrap().exit
    }

    unsafe fn encode(
        &self,
        g: *mut c_void,
        v: u64,
        transfer: &[u64],
        charge: &mut Charge,
    ) -> Result<sk_runtime::redjs::webapi::serialize::Serialized, u64> {
        unsafe {
            let metadata = charge.bytes();
            sk_runtime::redjs::webapi::serialize::serialize_isolate(g, v, transfer, &mut |n| {
                let ok = charge.grow(metadata.saturating_add(n));
                if !ok {
                    self.terminate(Exit::Memory);
                }
                ok
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdlib::isolator::{App, Local, Root};
    use sk_runtime::{
        host,
        redjs::api::{Context, Value},
        redjs::webapi::util::*,
    };
    use std::collections::HashMap;
    use std::sync::mpsc;

    #[test]
    fn reload_waits_only_until_the_shared_deadline_for_a_slow_vm_flush() {
        let vm = Vm::new(1, ContextId(0), Arc::new(Budget::default()), None);
        vm.state.lock().unwrap().flushing = true;
        vm.terminate(Exit::Terminated);
        let slow = vm.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = rx.recv_timeout(Duration::from_secs(4));
            slow.state.lock().unwrap().flushing = false;
            slow.changed.notify_all();
        });
        let start = Instant::now();
        vm.wait_for_storage(start + Duration::from_millis(40));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(vm.storage_error().is_some());
        assert!(vm.finished().is_none());
        tx.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(vm.finished(), Some(Exit::Terminated));
    }

    #[test]
    fn exit_waits_for_the_native_callback_and_the_thread_slot() {
        native_wait(false);
    }

    #[test]
    fn exit_reports_a_lingering_native_callback_without_releasing_its_slot() {
        // The partition roots and JS bindings are process-wide.
        if std::env::var_os("SKATHI_NATIVE_WAIT").is_none() {
            let status = crate::stdlib::test_command(std::env::current_exe().unwrap())
                .args([
                    std::thread::current().name().unwrap(),
                    "--exact",
                    "--nocapture",
                ])
                .env("SKATHI_NATIVE_WAIT", "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        #[cfg(feature = "storages")]
        sk_storage::cookies::install(
            std::env::temp_dir().join(format!("sk-linger-{}", std::process::id())),
        );
        native_wait(true);
    }

    fn native_wait(linger: bool) {
        sk_runtime::testing::on_js_thread(move || {
            sk_runtime::JsRuntime::with(|rt| unsafe {
                let c = rt.ctx();
                let g = c.raw();
                use super::super::{binding, partition};
                let id = u64::MAX - 1;
                let object = if linger {
                    let std = new_object(g, NULL);
                    binding::install(g, std);
                    c.global_set("api", Value(get(g, get(g, std, "isolator"), "isolator")))
                        .unwrap();
                    binding::isolate_handle(g, id, "native")
                } else {
                    new_object(g, UNDEF)
                };
                let object = Root::new(g, object);
                let claim = || {
                    crate::embed::PartitionClaim::acquire(Some("native-wait"), 20, "process", true)
                };
                let partition = if linger && cfg!(feature = "storages") {
                    partition::HeldPartition::open(Some("native-wait"), id, "vm", true).unwrap()
                } else {
                    None
                };
                let budget = Arc::new(Budget::default());
                let vm = Vm::new(id, c.id(), budget.clone(), None);
                let (started, created) = host::deferred(g);
                let started = Root::new(g, started);
                let (exit, settler) = host::deferred(g);
                let exit = Root::new(g, exit);
                let endpoint = Endpoint::new(
                    id,
                    "native".into(),
                    vm.clone(),
                    budget,
                    Local::App(App {
                        partition,
                        object,
                        create: Some(created),
                        exited: Some(settler),
                        expose: HashMap::new(),
                        modules: Vec::new(),
                        resolver: None,
                        #[cfg(sk_devtools)]
                        description: Some(binding::description(1, "vm", &Grants::default())),
                    }),
                );
                let mut grants = Grants::default();
                grants.net.fetch = Some(vec!["https://example.test/*".into()]);
                grants
                    .net
                    .compile(Some(Arc::new(
                        sk_runtime::redjs::webapi::cookies::CookieJar::new(None),
                    )))
                    .unwrap();
                let policy = grants.net.policy.clone().unwrap();
                assert!(policy.cookie_request("https://example.test/", None).is_ok());
                vm.clone().start(grants).unwrap();
                let until = Instant::now() + Duration::from_secs(5);
                while c.promise_info(Value(started.v)).unwrap().0 == 0 {
                    rt.pump(web::PUMP_MICROTASKS | web::PUMP_TIMERS);
                    assert!(Instant::now() < until);
                    std::thread::yield_now();
                }
                let target = vm.state.lock().unwrap().target.unwrap();
                let (entered, inside) = mpsc::channel();
                let (release, held) = mpsc::channel();
                assert!(messaging::run_on(target, move |g| {
                    let guest = Context::from_raw(g);
                    let native = guest
                        .function("held", 0, move |_, _| {
                            entered.send(()).unwrap();
                            let _ = held.recv_timeout(Duration::from_secs(8));
                            UNDEF
                        })
                        .unwrap();
                    guest.global_set("held", native).unwrap();
                }));
                let promise = endpoint.request(
                    g,
                    |id| {
                        Frame::Evaluate(
                            id,
                            Source {
                                text: "held()".into(),
                                url: "test".into(),
                            },
                        )
                    },
                    Charge::new(&endpoint.budget),
                );
                let promise = Root::new(g, promise);
                inside.recv_timeout(Duration::from_secs(5)).unwrap();
                let reason = if linger {
                    Exit::Timeout
                } else {
                    Exit::Terminated
                };
                vm.terminate(reason);
                vm.terminate(Exit::Terminated);
                rt.pump(web::PUMP_MICROTASKS | web::PUMP_TIMERS);
                assert!(vm.finished().is_none());
                assert_eq!(c.promise_info(Value(exit.v)).unwrap().0, 0);
                assert!(THREADS.load(Ordering::Acquire) > 0);
                if linger {
                    let until = Instant::now() + Duration::from_secs(3);
                    while c.promise_info(Value(exit.v)).unwrap().0 == 0 {
                        rt.pump(web::PUMP_MICROTASKS | web::PUMP_TIMERS);
                        assert!(Instant::now() < until);
                        std::thread::yield_now();
                    }
                    let info = c.promise_info(Value(exit.v)).unwrap().1;
                    assert_eq!(
                        c.get(info, &c.atom("lingering")).unwrap().as_bool(),
                        Some(true)
                    );
                    assert_eq!(
                        read_string(g, get(g, info.0, "reason")).as_deref(),
                        Some("timeout")
                    );
                    let (status, error) = c.promise_info(Value(promise.v)).unwrap();
                    assert_eq!(status, 2);
                    assert_eq!(
                        read_string(g, get(g, error.0, "code")).as_deref(),
                        Some("timeout")
                    );
                    assert!(vm.finished().is_none());
                    assert!(THREADS.load(Ordering::Acquire) > 0);
                    assert!(super::super::endpoint(id).is_some());
                    assert_eq!(
                        c.eval("api.list()[0].state === 'lingering'")
                            .unwrap()
                            .as_bool(),
                        Some(true)
                    );
                    #[cfg(sk_devtools)]
                    assert_eq!(binding::describe()()[0].state, "lingering");
                    if cfg!(feature = "storages") {
                        assert!(claim().is_err());
                    }
                    assert!(!crate::permissions::Owner::alive(&*vm));
                    assert!(!sk_runtime::redjs::webapi::isolate::ByteBudget::storage_active(&*vm));
                    assert!(!vm.accepts_inbound());
                    assert!(vm.revoked());
                    assert!(policy
                        .cookie_request("https://example.test/", None)
                        .is_err());
                }
                release.send(()).unwrap();
                let until = Instant::now() + Duration::from_secs(2);
                while super::super::endpoint(id).is_some() {
                    rt.pump(web::PUMP_MICROTASKS | web::PUMP_TIMERS);
                    assert!(Instant::now() < until);
                }
                assert_eq!(c.promise_info(Value(exit.v)).unwrap().0, 1);
                assert_eq!(c.promise_info(Value(promise.v)).unwrap().0, 2);
                assert_eq!(vm.finished(), Some(reason));
                if linger {
                    assert_eq!(c.eval("api.list().length").unwrap().as_number(), Some(0.0));
                    assert!(claim().is_ok());
                }
            })
        });
    }
}
