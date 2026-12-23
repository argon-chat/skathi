use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

use super::transport::*;
use super::{Endpoint, Grants};
use crate::stdlib::support::tasks;
use sk_runtime::redjs::{api::Context, context::ContextId, module_loader, realm};

static REALMS: AtomicUsize = AtomicUsize::new(0);
const MAX_REALMS: usize = 256;
/// A realm's task runs on the app's thread, so it always has a task time.
const DEFAULT_TASK_TIME: Duration = Duration::from_secs(1);

struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        REALMS.fetch_sub(1, Ordering::AcqRel);
    }
}

thread_local! {
    /// Each open realm of this thread's app, by isolate id.
    static OPEN: RefCell<HashMap<u64, (usize, Arc<Realm>)>> = RefCell::new(HashMap::new());
}

#[derive(Default)]
struct State {
    policy: Option<Arc<super::isolate::network::NetworkPolicy>>,
    target: Option<ContextId>,
    exit: Option<Exit>,
    /// Why it failed, reported with its exit.
    failure: Option<String>,
    /// Its partition is still being written out; the exit waits for it.
    flushing: bool,
    storage_error: Option<String>,
    finished: bool,
    slot: Option<Slot>,
    #[cfg(feature = "storages")]
    disk: Option<Arc<crate::embed::Disk>>,
}

/// A Low isolate: a second global object in the app's own VM, on the app's thread.
pub(super) struct Realm {
    id: u64,
    app: Arc<super::AppQueue>,
    reports: super::binding::Reports,
    thread: ThreadId,
    budget: Arc<Budget>,
    task_time: Option<Duration>,
    state: Mutex<State>,
}

impl sk_runtime::redjs::webapi::isolate::ByteBudget for Realm {
    fn held_bytes(&self) -> usize {
        self.budget.held()
    }
    fn free_bytes(&self) -> usize {
        self.budget.free()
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

impl crate::permissions::Owner for Realm {
    fn alive(&self) -> bool {
        self.exit().is_none()
    }

    fn reserve(&self, bytes: usize) -> bool {
        sk_runtime::redjs::webapi::isolate::ByteBudget::reserve(self, bytes)
    }

    fn try_reserve(&self, bytes: usize) -> bool {
        self.budget.reserve(bytes)
    }

    fn release(&self, bytes: usize) {
        self.budget.release(bytes);
    }
}

impl Realm {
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
            thread: std::thread::current().id(),
            budget,
            task_time: Some(task_time.unwrap_or(DEFAULT_TASK_TIME)),
            state: Mutex::default(),
        })
    }

    /// Makes the realm, from a task of the app's own, with no script on the stack.
    fn open(self: &Arc<Self>, host: *mut c_void, grants: Grants) -> Result<(), String> {
        self.open_with(host, grants, |context, grants| {
            Endpoint::plugin(
                context,
                self.id,
                self.clone(),
                self.clone(),
                self.budget.clone(),
                grants,
            )
        })
    }

    fn open_with(
        self: &Arc<Self>,
        host: *mut c_void,
        mut grants: Grants,
        install: impl FnOnce(&Context, &mut Grants) -> Result<Rc<Endpoint>, String>,
    ) -> Result<(), String> {
        if self.exit().is_some() {
            return Ok(());
        }
        let host = unsafe { Context::from_raw(host) };
        let owner = Arc::downgrade(self);
        let options = realm::Options {
            task_time: self.task_time,
            timed_out: Box::new(move || {
                if let Some(owner) = owner.upgrade() {
                    owner.terminate(Exit::Timeout);
                }
            }),
        };
        let c = module_loader::realm(&host, Rc::new(super::Loader(self.id)), options)?;
        let g = c.raw();
        OPEN.with(|open| {
            open.borrow_mut()
                .insert(self.id, (g as usize, self.clone()))
        });
        {
            let mut s = self.state.lock().unwrap();
            s.target = Some(c.id());
            if s.exit.is_some() {
                drop(s);
                close(self.id);
                return Ok(());
            }
        }
        #[cfg(sk_devtools)]
        crate::devtools::debugger::realm_opened(&unsafe { Context::from_raw(g) });
        #[cfg(feature = "storages")]
        let gate = grants.storage.disk.as_ref().map(|d| d.gate.clone());
        #[cfg(feature = "storages")]
        let guard = gate.as_ref().map(|g| g.lock().unwrap());
        let started = c.turn(|context| {
            // The timeout callback can flush this partition as soon as the turn returns.
            #[cfg(feature = "storages")]
            let _guard = guard;
            install(context, &mut grants)
        });
        match started {
            Some(Ok(_)) => self.notify(Frame::Ready),
            Some(Err(why)) => return Err(why),
            None => {}
        }
        Ok(())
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

    fn end(&self, reason: Exit, failure: Option<String>) {
        let mut s = self.state.lock().unwrap();
        if s.exit.is_some() {
            return;
        }
        if let Some(policy) = s.policy.take() {
            policy.revoke_cookies();
        }
        s.exit = Some(reason);
        s.failure = failure;
        let target = s.target;
        drop(s);
        let Some(target) = target else {
            return;
        };
        #[cfg(feature = "indexeddb")]
        sk_runtime::redjs::webapi::indexeddb::context_gone(target);
        #[cfg(not(feature = "indexeddb"))]
        let _ = target;
        let id = self.id;
        if std::thread::current().id() == self.thread {
            close(id);
        } else {
            self.app.post(move |_| close(id));
        }
    }

    /// The realm is gone: its partition is written out, and the app hears that it exited.
    fn finish(&self) {
        let mut s = self.state.lock().unwrap();
        if std::mem::replace(&mut s.finished, true) {
            return;
        }
        s.slot.take();
        #[cfg(feature = "storages")]
        if let Some(disk) = s.disk.take() {
            drop(s);
            let error = crate::embed::PartitionClaim::finish_vm(self.id, &disk).err();
            drop(disk);
            s = self.state.lock().unwrap();
            if error.is_some() {
                s.storage_error = error;
            }
        }
        s.flushing = false;
        let reason = *s.exit.get_or_insert(Exit::Crashed);
        let failure = s.failure.take();
        drop(s);
        self.notify(failure.map_or(Frame::Exit(reason), Frame::Failed));
    }
}

#[cfg(sk_debugger)]
pub(super) fn contexts() -> Vec<*mut c_void> {
    OPEN.with(|open| {
        let open = open.borrow();
        open.values().map(|(g, _)| *g as *mut c_void).collect()
    })
}

/// Closes realm `id` on the app's thread: what its context started stops, its isolate side and
/// grants are let go, then the realm itself, and its partition is written out.
fn close(id: u64) {
    let Some((g, realm)) = OPEN.with(|open| open.borrow_mut().remove(&id)) else {
        return;
    };
    let g = g as *mut c_void;
    let owner = tasks::owner(g);
    super::forget_plugin(id);
    crate::permissions::forget_realm(owner);
    crate::stdlib::fs::forget_context(g);
    crate::stdlib::network::forget_context(owner);
    tasks::forget(owner);
    unsafe { realm::close(g) };
    if realm::is_realm(g) {
        realm.app.clone().post(move |_| realm.finish());
    } else {
        realm.finish();
    }
}

impl Backend for Realm {
    fn address_refused(&self, name: &str, address: std::net::SocketAddr) {
        self.reports
            .address_refused(&self.app, self.id, name, address);
    }
    fn certificate_refused(&self, origin: &str, fingerprint: &str) {
        self.reports
            .certificate_refused(&self.app, self.id, origin, fingerprint);
    }

    fn shares_thread(&self) -> bool {
        true
    }

    unsafe fn decode(
        &self,
        g: *mut c_void,
        data: sk_runtime::redjs::webapi::serialize::Serialized,
    ) -> Result<u64, u64> {
        unsafe { sk_runtime::redjs::webapi::serialize::deserialize(g, data) }
    }

    fn start(self: Arc<Self>, grants: Grants) -> Result<(), StartError> {
        REALMS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_REALMS).then_some(n + 1)
            })
            .map_err(|_| {
                StartError::Full(format!(
                    "The host already has {MAX_REALMS} active Low isolates"
                ))
            })?;
        static FORGET: std::sync::Once = std::sync::Once::new();
        FORGET.call_once(|| {
            sk_runtime::redjs::context::on_forget(|g, _| crate::stdlib::support::forget_context(g))
        });
        {
            let mut s = self.state.lock().unwrap();
            s.slot = Some(Slot);
            s.policy = grants.net.policy.clone();
            #[cfg(feature = "storages")]
            {
                s.disk = grants.storage.disk.clone();
                s.flushing = s.disk.is_some();
            }
        }
        let realm = self.clone();
        let queued = self.app.post(move |g| {
            let opened =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| realm.open(g, grants)));
            let failure = match opened {
                Ok(Ok(())) if OPEN.with(|open| open.borrow().contains_key(&realm.id)) => return,
                Ok(Ok(())) => None,
                Ok(Err(why)) => Some(why),
                Err(_) => Some("The realm panicked while starting".into()),
            };
            realm.end(Exit::Crashed, failure);
            if !OPEN.with(|open| open.borrow().contains_key(&realm.id)) {
                realm.finish();
            }
        });
        if queued {
            Ok(())
        } else {
            let mut s = self.state.lock().unwrap();
            s.slot.take();
            s.flushing = false;
            Err(StartError::Failed("The app's context has closed".into()))
        }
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
        drop(state);
        let id = self.id;
        target.is_some_and(|target| {
            self.app
                .post_to(target, move |g| super::deliver(g, id, envelope))
        })
    }

    fn terminate(&self, reason: Exit) {
        self.end(reason, None);
    }

    fn exit(&self) -> Option<Exit> {
        self.state.lock().unwrap().exit
    }

    fn finished(&self) -> Option<Exit> {
        let s = self.state.lock().unwrap();
        if s.flushing {
            None
        } else {
            s.exit
        }
    }

    fn storage_error(&self) -> Option<String> {
        self.state.lock().unwrap().storage_error.clone()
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

#[cfg(all(test, feature = "storages"))]
#[test]
fn startup_timeout_releases_the_partition_before_flushing() {
    let result = sk_runtime::testing::on_js_thread(|| {
        sk_runtime::JsRuntime::with(|rt| {
            let host = rt.ctx();
            let disk = Arc::new(crate::embed::Disk::new(
                Default::default(),
                Default::default(),
            ));
            let realm = Realm::new(
                u64::MAX - 2,
                host.id(),
                Arc::default(),
                Some(Duration::from_millis(50)),
            );
            let mut grants = Grants::default();
            grants.storage.disk = Some(disk.clone());
            {
                let mut state = realm.state.lock().unwrap();
                state.disk = Some(disk.clone());
                state.flushing = true;
            }
            let mut locked = false;
            let started = realm.open_with(host.raw(), grants, |c, _| {
                locked = matches!(
                    disk.gate.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                );
                c.eval("const end = Date.now() + 5000; while (Date.now() < end) {}")
                    .map_err(|e| e.to_string())?;
                Err("Startup ran past the task deadline".into())
            });
            (
                started,
                locked,
                realm.finished(),
                disk.gate.try_lock().is_ok(),
                !OPEN.with(|open| open.borrow().contains_key(&realm.id)),
                host.eval("21 * 2").ok().and_then(|v| v.as_number()),
            )
        })
    });
    let (started, locked, exit, released, closed, answer) = result;
    started.unwrap();
    assert!(locked, "startup must hold the partition gate");
    assert_eq!(exit, Some(Exit::Timeout));
    assert!(released, "the partition gate is still held");
    assert!(closed, "the realm is still open");
    assert_eq!(answer, Some(42.0));
}
