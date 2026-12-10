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

struct ThreadSlot;
impl Drop for ThreadSlot {
    fn drop(&mut self) {
        THREADS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
struct State {
    target: Option<ContextId>,
    handle: Option<agent::TerminationHandle>,
    exit: Option<Exit>,
    deadline: Option<Instant>,
}

pub(super) struct Vm {
    id: u64,
    app: ContextId,
    budget: Arc<Budget>,
    task_time: Option<Duration>,
    state: Mutex<State>,
    changed: Condvar,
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
            app,
            budget,
            task_time,
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    fn launch(self: Arc<Self>, grants: Grants) -> Result<(), String> {
        THREADS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_THREADS).then_some(n + 1)
            })
            .map_err(|_| "The host already has 16 active Moderate isolates".to_string())?;
        let slot = ThreadSlot;
        let name = format!("skathi-isolate:{}", grants.name);
        agent::spawn(name, move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(grants)));
            self.terminate(Exit::Crashed);
            drop(slot);
            self.notify(match result {
                Ok(Ok(())) => Frame::Exit(self.exit().unwrap_or(Exit::Crashed)),
                Ok(Err(message)) => Frame::Failed(message),
                Err(_) => Frame::Failed("The isolate thread panicked".into()),
            });
        })
        .map(|_| ())
        .map_err(|e| format!("The isolate thread could not start: {e}"))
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

    fn run(self: &Arc<Self>, grants: Grants) -> Result<(), String> {
        #[cfg(feature = "native-aot")]
        sk_runtime::redjs::aot::use_no_image_on_thread();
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
        let endpoint = Endpoint::plugin(&c, self.id, self.clone(), self.budget.clone(), &grants)?;
        web::set_thread_pump_budget_us(Some(0));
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
                        s.exit = Some(Exit::Timeout);
                        self.stop(&s);
                        return;
                    }
                }
            }
        }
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
        super::forget_plugin(self.id);
        web::set_thread_pump_budget_us(None);
        super::super::support::tasks::forget(super::super::support::tasks::owner(self.g));
        unsafe {
            agent::destroy(self.g, Some(&self.handle)).expect("the isolate left its VM");
        }
    }
}

impl Backend for Vm {
    unsafe fn decode(
        &self,
        g: *mut c_void,
        data: sk_runtime::redjs::webapi::serialize::Serialized,
    ) -> Result<u64, u64> {
        unsafe { sk_runtime::redjs::webapi::serialize::deserialize(g, data) }
    }
    fn start(self: Arc<Self>, grants: Grants) -> Result<(), String> {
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
        let target = if to_app {
            Some(self.app)
        } else {
            self.state.lock().unwrap().target
        };
        let id = self.id;
        target.is_some_and(|target| {
            messaging::run_on(target, move |g| super::deliver(g, id, envelope))
        })
    }

    fn terminate(&self, reason: Exit) {
        let mut s = self.state.lock().unwrap();
        if s.exit.is_some() {
            return;
        }
        s.exit = Some(reason);
        self.stop(&s);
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
            sk_runtime::redjs::webapi::serialize::serialize_isolate(g, v, transfer, &mut |n| {
                let ok = charge.grow(n);
                if !ok {
                    self.terminate(Exit::Memory);
                }
                ok
            })
        }
    }
}
