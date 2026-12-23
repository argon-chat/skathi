mod binding;
mod capabilities;
#[cfg(test)]
mod churn;
mod cookies;
mod partition;
mod process;
mod protocol;
mod realm;
mod shared;
pub(crate) use process::helper;
#[cfg(all(feature = "power", target_os = "linux"))]
pub(super) use process::host_display;
#[cfg(feature = "power")]
pub(super) use process::track_hold;
mod transport;
mod vm;

use super::support::*;
use redjs::api::{Context, HostArgs, Value};
use redjs::module_loader::{Fetch, ModuleLoader};
use redjs::webapi::{events, isolate, util::*};
use sk_runtime::{host, redjs};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use transport::*;

#[cfg(sk_devtools)]
pub(crate) use binding::describe;
pub(super) use binding::install;
pub(crate) use binding::terminate_for_reload;
pub(crate) use protocol::callback_identity;
#[cfg(sk_devtools)]
pub(crate) use protocol::NetworkReporter;
type G = *mut c_void;

struct Root {
    g: G,
    v: u64,
}

impl Root {
    fn new(g: G, v: u64) -> Self {
        unsafe { redjs::ffi::redjs_protect(g, v) };
        Self { g, v }
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        unsafe { redjs::ffi::redjs_unprotect(self.g, self.v) }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Grants {
    #[cfg(sk_devtools)]
    #[serde(default)]
    inspect_network: bool,
    name: String,
    #[cfg(feature = "storages")]
    storage: StorageGrants,
    fs: FsGrant,
    net: NetGrant,
    modules: Vec<String>,
    functions: BTreeMap<String, Vec<String>>,
    resolve: bool,
    wasm: bool,
    jit: bool,
    memory: Option<u64>,
    shared: Vec<shared::SharedGrant>,
    #[serde(skip)]
    start_time: Option<Duration>,
    task_time: Option<Duration>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[cfg(feature = "storages")]
struct StorageGrants {
    session: Option<usize>,
    quotas: crate::embed::Quotas,
    folders: Option<crate::embed::Folders>,
    #[serde(skip)]
    disk: Option<Arc<crate::embed::Disk>>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct FsGrant {
    /// As the app wrote them.
    read: Vec<String>,
    write: Vec<String>,
    /// Resolved by the app before the isolate starts.
    granted_read: Vec<String>,
    granted_write: Vec<String>,
    spelled_read: Vec<std::path::PathBuf>,
    spelled_write: Vec<std::path::PathBuf>,
    /// For a helper process, which checks the isolate's calls against it too.
    #[cfg(feature = "fs-policy")]
    authority: Option<super::fs::Authority>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct NetGrant {
    fetch: Option<Vec<String>>,
    websocket: Option<Vec<String>>,
    pins: Vec<(String, Vec<String>)>,
    tcp: Vec<String>,
    cookies: bool,
    #[serde(skip)]
    policy: Option<Arc<isolate::network::NetworkPolicy>>,
}

impl NetGrant {
    fn compile(
        &mut self,
        jar: Option<Arc<dyn isolate::network::NetworkCookies>>,
    ) -> Result<(), String> {
        if self.fetch.is_some() || self.websocket.is_some() || !self.pins.is_empty() {
            let mut policy = isolate::network::NetworkPolicy::with_cookies(
                self.fetch.as_deref(),
                self.websocket.as_deref(),
                jar,
            )?;
            if !self.pins.is_empty() {
                policy.bind_pins(&self.pins)?;
            }
            self.policy = Some(policy);
        }
        Ok(())
    }
}

/// What an isolate's file, socket and network objects count against and ask whether it still runs.
trait Held: crate::permissions::Owner + isolate::ByteBudget {}
impl<T: crate::permissions::Owner + isolate::ByteBudget> Held for T {}

struct App {
    partition: Option<partition::HeldPartition>,
    object: Root,
    create: Option<host::Settler>,
    exited: Option<host::Settler>,
    expose: HashMap<(String, String), Root>,
    modules: Vec<String>,
    resolver: Option<Root>,
    #[cfg(sk_devtools)]
    description: Option<sk_devtools_proto::reply::Isolate>,
}

struct ConsoleRate {
    since: Instant,
    bytes: usize,
    lines: usize,
    dropped: bool,
}

impl Default for ConsoleRate {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            bytes: 0,
            lines: 0,
            dropped: false,
        }
    }
}

impl ConsoleRate {
    fn accept(&mut self, line: String, now: Instant) -> Option<String> {
        if now.duration_since(self.since) >= Duration::from_secs(1) {
            *self = Self {
                since: now,
                ..Self::default()
            };
        }
        if self.dropped {
            return None;
        }
        self.lines += 1;
        self.bytes = self.bytes.saturating_add(line.len() + 1);
        if self.lines > 1000 || self.bytes > 1 << 20 {
            self.dropped = true;
            return Some("output dropped".into());
        }
        Some(line)
    }
}

struct Plugin {
    sources: HashMap<String, (Source, Charge)>,
    imports: HashMap<String, Root>,
    registry: HashMap<String, (Option<String>, Charge)>,
    fetches: HashMap<u64, (String, Fetch, Arc<Allocation>)>,
    std: Root,
    prelude: Root,
    functions: BTreeMap<String, Vec<String>>,
    resolve: bool,
    modules: Vec<String>,
    console: ConsoleRate,
}

enum Local {
    App(App),
    Plugin(Plugin),
}

/// What the devtools wait for from an isolate.
#[cfg(sk_devtools)]
enum Inspection {
    Evaluation(crate::devtools::Evaluation),
    Heap(crate::devtools::HeapSnapshotRequest),
}

struct Endpoint {
    id: u64,
    name: String,
    app: bool,
    /// The context this side lives in.
    context: usize,
    backend: Arc<dyn Backend>,
    budget: Arc<Budget>,
    next: Cell<u64>,
    local: RefCell<Local>,
    #[cfg(sk_devtools)]
    inspections: RefCell<HashMap<u64, (Inspection, Arc<Allocation>)>>,
    pending: RefCell<HashMap<u64, (host::Settler, Option<Arc<Allocation>>)>>,
    responses: RefCell<HashMap<u64, (protocol::Response, Charge)>>,
    callbacks: RefCell<HashMap<u64, (Root, usize)>>,
    proxies: RefCell<HashMap<u64, protocol::WeakCallable>>,
    /// The pools granted to the isolate, in grant order: the app's or the isolate's end of each.
    pools: RefCell<Vec<Rc<shared::Pool>>>,
}

thread_local! {
    /// The app's side of each isolate the app on this thread created.
    static LIVE: RefCell<BTreeMap<u64, Rc<Endpoint>>> = RefCell::new(BTreeMap::new());
    /// The isolate's side of each isolate this thread runs.
    static PLUGINS: RefCell<HashMap<u64, Rc<Endpoint>>> = RefCell::new(HashMap::new());
    /// The isolate each of this thread's isolate contexts is, by context.
    static CURRENT: RefCell<HashMap<usize, u64>> = RefCell::new(HashMap::new());
    static VM: RefCell<Option<Arc<dyn Backend>>> = const { RefCell::new(None) };
}

#[cfg(sk_devtools)]
pub(crate) fn sources() -> Vec<String> {
    LIVE.with(|live| {
        live.borrow()
            .keys()
            .map(|id| format!("isolate:{id}"))
            .collect()
    })
}
#[cfg(sk_devtools)]
pub(crate) fn inspect(id: u64, text: String, call: crate::devtools::Evaluation) {
    let url = "sk://devtools-eval.js".to_string();
    let bytes = text.len() + url.len();
    request_inspection(id, Inspection::Evaluation(call), bytes, |token| {
        Frame::Evaluate(token, Source { text, url })
    })
}

#[cfg(sk_devtools)]
pub(crate) fn take_heap_snapshot(id: u64, request: crate::devtools::HeapSnapshotRequest) {
    if endpoint(id).is_some_and(|e| e.backend.shares_thread()) {
        return request.finish(
            Duration::ZERO,
            Err("This isolate shares the window's heap. Take a snapshot of main.".into()),
        );
    }
    request_inspection(id, Inspection::Heap(request), 0, Frame::Heap)
}

#[cfg(sk_devtools)]
pub(crate) fn forget_heap_snapshots(id: u64) {
    if let Some(e) = endpoint(id).filter(|e| !e.backend.shares_thread())
        && let Some(charge) = e.charge(0)
    {
        e.send(Frame::ForgetHeap, charge);
    }
}

/// Answers a [`Frame::Heap`] in the isolate. The snapshot is packed on another thread.
#[cfg(sk_devtools)]
unsafe fn capture_heap(g: G, e: &Endpoint, request: u64, charge: Charge) {
    let c = unsafe { Context::from_raw(g) };
    // The capture is not a task of the isolate's, whose time is limited.
    e.backend.running(false);
    let start = Instant::now();
    let snapshot = c.heap_snapshot(None);
    let micros = start.elapsed().as_micros().max(1) as u64;
    e.backend.running(true);
    let (id, owner) = (e.id, c.id());
    let _ = std::thread::Builder::new()
        .name("sk-devtools-heap".into())
        .spawn(move || {
            let packed = snapshot.map_err(|e| e.to_string()).and_then(|s| {
                sk_devtools_client::heap::pack(&[], &s.json()).map_err(|e| e.to_string())
            });
            sk_runtime::redjs::webapi::messaging::run_on(owner, move |g| {
                let Some(e) = endpoint_in(g, id) else { return };
                // The bytes are held twice on their way through a pipe.
                let packed = packed.and_then(|p| {
                    if e.budget.held() + 2 * p.len() + 4096 > BYTE_LIMIT {
                        return Err("The snapshot is too large to leave the isolate".into());
                    }
                    Ok(p)
                });
                let answer = match packed {
                    Ok(packed) => Answer::Heap(micros, packed),
                    Err(message) => Answer::Error(transport::Thrown {
                        name: "Error".into(),
                        message,
                        stack: String::new(),
                    }),
                };
                e.send(Frame::Settled(request, answer), charge);
            });
        });
}

#[cfg(sk_devtools)]
fn request_inspection(id: u64, call: Inspection, bytes: usize, frame: impl FnOnce(u64) -> Frame) {
    let Some(e) = endpoint(id) else { return };
    if e.backend.exit().is_some()
        || e.inspections.borrow().len() + e.pending_count() >= PENDING_LIMIT
    {
        return;
    }
    let Some(charge) = e.charge(bytes) else {
        return;
    };
    let token = e.token();
    let held = charge.retain();
    e.inspections.borrow_mut().insert(token, (call, held));
    if !e.send(frame(token), charge) {
        e.inspections.borrow_mut().remove(&token);
    }
}

fn endpoint(id: u64) -> Option<Rc<Endpoint>> {
    LIVE.with(|live| live.borrow().get(&id).cloned())
}

#[cfg(all(sk_devtools, feature = "power"))]
pub(crate) fn name(id: u64) -> Option<String> {
    endpoint(id)
        .map(|e| e.name.clone())
        .filter(|name| !name.is_empty())
}

fn plugin(id: u64) -> Option<Rc<Endpoint>> {
    PLUGINS.with(|plugins| plugins.borrow().get(&id).cloned())
}

/// The side of isolate `id` that lives in context `g`.
fn endpoint_in(g: G, id: u64) -> Option<Rc<Endpoint>> {
    plugin(id)
        .filter(|e| e.context == g as usize)
        .or_else(|| endpoint(id))
}

/// The isolate context `g` is.
fn current(g: G) -> Option<Rc<Endpoint>> {
    CURRENT
        .with(|c| c.borrow().get(&(g as usize)).copied())
        .and_then(plugin)
}

pub(super) fn isolate_id(g: G) -> Option<u64> {
    CURRENT.with(|c| c.borrow().get(&(g as usize)).copied())
}

fn forget_plugin(id: u64) {
    let Some(e) = PLUGINS.with(|plugins| plugins.borrow_mut().remove(&id)) else {
        return;
    };
    unsafe {
        super::power::forget_context(e.context as G);
        shared::forget(&e);
    }
    CURRENT.with(|c| c.borrow_mut().remove(&e.context));
    VM.with(|vm| {
        let mut vm = vm.borrow_mut();
        if vm.as_ref().is_some_and(|vm| Arc::ptr_eq(vm, &e.backend)) {
            vm.take();
        }
    });
}

/// Keeps the time of the task that runs on this thread from passing. A pause is not part of it.
#[cfg(sk_debugger)]
pub(crate) fn stop_clock() -> impl Drop {
    struct Clock(Option<Arc<dyn Backend>>);
    impl Drop for Clock {
        fn drop(&mut self) {
            if let Some(vm) = &self.0 {
                vm.running(true);
            }
        }
    }
    let vm = VM.with(|vm| vm.borrow().clone());
    if let Some(vm) = &vm {
        vm.running(false);
    }
    Clock(vm)
}

/// The realms of the app on this thread.
#[cfg(sk_debugger)]
pub(crate) fn each_realm(f: impl FnMut(&Context)) {
    realm::contexts()
        .iter()
        // SAFETY: open realms of this thread.
        .map(|&g| unsafe { Context::from_raw(g) })
        .collect::<Vec<_>>()
        .iter()
        .for_each(f);
}

unsafe fn task_checkpoint(_: G) {
    VM.with(|vm| {
        if let Some(vm) = vm.borrow().as_ref() {
            vm.running(true);
        }
    });
}

impl Endpoint {
    fn new(
        id: u64,
        name: String,
        backend: Arc<dyn Backend>,
        budget: Arc<Budget>,
        local: Local,
    ) -> Rc<Self> {
        let app = matches!(&local, Local::App(_));
        let context = match &local {
            Local::App(a) => a.object.g,
            Local::Plugin(p) => p.std.g,
        } as usize;
        let this = Rc::new(Self {
            id,
            name,
            app,
            context,
            backend,
            budget,
            next: Cell::new(1),
            local: RefCell::new(local),
            #[cfg(sk_devtools)]
            inspections: RefCell::default(),
            pending: RefCell::new(HashMap::new()),
            responses: RefCell::new(HashMap::new()),
            callbacks: RefCell::new(HashMap::new()),
            proxies: RefCell::default(),
            pools: RefCell::default(),
        });
        if app {
            LIVE.with(|live| live.borrow_mut().insert(id, this.clone()));
        } else {
            PLUGINS.with(|plugins| plugins.borrow_mut().insert(id, this.clone()));
        }
        this
    }

    fn plugin(
        c: &Context,
        id: u64,
        vm: Arc<dyn Backend>,
        held: Arc<dyn Held>,
        budget: Arc<Budget>,
        grants: &mut Grants,
    ) -> Result<Rc<Self>, String> {
        let g = c.raw();
        let network = grants.net.policy.take();
        if let Some(policy) = &network {
            let backend = Arc::downgrade(&vm);
            policy.on_certificate_refused(move |origin, fingerprint| {
                if let Some(backend) = backend.upgrade() {
                    backend.certificate_refused(origin, fingerprint);
                }
            })?;
            let backend = Arc::downgrade(&vm);
            policy.on_address_refused(move |name, address| {
                if let Some(backend) = backend.upgrade() {
                    backend.address_refused(name, address);
                }
            })?;
        }
        #[cfg(feature = "storages")]
        if let Some(quota) = grants.storage.quotas.cache {
            let disk = grants
                .storage
                .disk
                .as_ref()
                .ok_or("Missing partition for the HTTP cache")?;
            network
                .as_ref()
                .ok_or("Missing fetch grant")?
                .bind_cache(&disk.cache(quota)?)?;
        }
        let permissions = crate::permissions::Permissions {
            fs_read: std::mem::take(&mut grants.fs.granted_read),
            fs_write: std::mem::take(&mut grants.fs.granted_write),
            tcp: (grants.net.tcp.iter())
                .filter_map(|rule| crate::permissions::AddressRule::parse(rule))
                .collect(),
            ..Default::default()
        };
        let shares_thread = vm.shares_thread();
        unsafe {
            let scope = crate::permissions::Scope::new(
                permissions,
                std::mem::take(&mut grants.fs.spelled_read),
                std::mem::take(&mut grants.fs.spelled_write),
                held.clone(),
            );
            if shares_thread {
                crate::permissions::set_realm(c.id(), scope);
            } else {
                crate::permissions::set_isolate(c.id(), scope);
            }
            isolate::install_with_crypto(
                g,
                &isolate::ScopeSpec {
                    name: &grants.name,
                    wasm: grants.wasm,
                    print: protocol::print,
                    post_message: binding::plugin_post,
                    close: binding::plugin_close,
                    on_error: Some(protocol::uncaught),
                },
                &isolate::Io {
                    network: network.as_ref(),
                    streams: grants
                        .modules
                        .iter()
                        .any(|m| matches!(m.as_str(), "skathi:fs" | "skathi:network")),
                    budget: held,
                },
                sk_runtime::runtime::crypto_registry(),
            )
            .map_err(|why| format!("The isolate scope could not be installed: {why}"))?;
            #[cfg(feature = "storages")]
            {
                let storage = &grants.storage;
                let local = storage
                    .quotas
                    .local
                    .map(|quota| -> Result<_, String> {
                        let disk = storage
                            .disk
                            .as_ref()
                            .ok_or("Missing partition for local storage")?;
                        Ok((disk.local()?.area.clone(), quota))
                    })
                    .transpose()?;
                redjs::webapi::storage::install_scoped(g, local, storage.session)?;
                #[cfg(feature = "indexeddb")]
                if let Some(quota) = storage.quotas.idb {
                    storage
                        .disk
                        .as_ref()
                        .ok_or("Missing partition for IndexedDB")?
                        .databases(Some(quota), |db| {
                            redjs::webapi::indexeddb::install_partition(g, db).map_err(String::from)
                        })?;
                }
                grants.storage.disk.take();
            }
            if let Some(bytes) = grants.memory {
                if shares_thread || !redjs::agent::set_heap_limit(g, bytes) {
                    return Err("The VM could not enforce the memory limit".into());
                }
            }
            #[cfg(feature = "sqlite")]
            super::sqlite::limits(g, grants.memory, grants.task_time);
            let std = Root::new(
                g,
                super::install_profile(g, super::Profile::Isolate, &grants.modules),
            );
            #[cfg(sk_devtools)]
            if grants.inspect_network && network.is_some() {
                crate::devtools::install_network(&c, true);
            }
            let prelude = c
                .eval_named(
                    include_str!("../../isolate.prelude.js"),
                    "sk://isolate.prelude.js",
                )
                .map_err(|e| e.to_string())?;
            let local = Local::Plugin(Plugin {
                sources: HashMap::new(),
                imports: HashMap::new(),
                registry: HashMap::new(),
                fetches: HashMap::new(),
                std,
                prelude: Root::new(g, prelude.0),
                functions: grants.functions.clone(),
                resolve: grants.resolve,
                modules: grants.modules.clone(),
                console: ConsoleRate::default(),
            });
            CURRENT.with(|current| current.borrow_mut().insert(g as usize, id));
            if grants.task_time.is_some() && !shares_thread {
                static CHECKPOINT: std::sync::Once = std::sync::Once::new();
                CHECKPOINT.call_once(|| redjs::web::on_checkpoint(task_checkpoint));
                VM.with(|active| active.replace(Some(vm.clone())));
            }
            let e = Self::new(id, grants.name.clone(), vm, budget, local);
            *e.pools.borrow_mut() = shared::peers(g, id, &mut grants.shared);
            Ok(e)
        }
    }

    fn token(&self) -> u64 {
        let id = self.next.get();
        self.next
            .set(id.checked_add(1).expect("isolate request id exhausted"));
        id
    }

    fn charge(&self, n: usize) -> Option<Charge> {
        let mut charge = Charge::new(&self.budget);
        if charge.add(n) {
            Some(charge)
        } else {
            self.backend.terminate(Exit::Memory);
            None
        }
    }

    fn send(&self, frame: Frame, charge: Charge) -> bool {
        self.backend.send(!self.app, Envelope { frame, charge })
    }

    fn request(&self, g: G, frame: impl FnOnce(u64) -> Frame, charge: Charge) -> u64 {
        self.build_request(g, |id| Ok((frame(id), charge)))
    }

    fn pending_count(&self) -> usize {
        self.pending.borrow().len()
            + match &*self.local.borrow() {
                Local::Plugin(p) => p.fetches.len(),
                Local::App(_) => 0,
            }
            + self
                .pools
                .borrow()
                .iter()
                .map(|p| p.waiting())
                .sum::<usize>()
    }

    fn build_request(&self, g: G, build: impl FnOnce(u64) -> Result<(Frame, Charge), u64>) -> u64 {
        if self.pending_count() >= PENDING_LIMIT {
            return unsafe {
                host::rejected_with(
                    g,
                    error_value(g, 2, "The isolate has 1024 pending calls in this direction"),
                )
            };
        }
        let id = self.token();
        let (promise, settler) = unsafe { host::deferred(g) };
        self.pending.borrow_mut().insert(id, (settler, None));
        let (frame, charge) = match build(id) {
            Ok(built) => built,
            Err(exc) => {
                let pending = self.pending.borrow_mut().remove(&id);
                if let Some((s, _)) = pending {
                    unsafe {
                        s.reject(g, exc);
                    }
                }
                return promise;
            }
        };
        if let Some((_, retained)) = self.pending.borrow_mut().get_mut(&id) {
            *retained = Some(charge.retain());
        }
        if self.backend.exit().is_some() || !self.send(frame, charge) {
            let removed = self.pending.borrow_mut().remove(&id);
            if let Some((s, _)) = removed {
                let why = self.backend.exit().unwrap_or(Exit::Terminated).code();
                unsafe {
                    s.reject(
                        g,
                        binding::error(
                            g,
                            self.id,
                            &self.name,
                            why,
                            &format!("The isolate ended with reason {why}"),
                        ),
                    );
                }
            }
        }
        promise
    }
}

fn reserved(key: &str) -> bool {
    ["skathi:", "native:", "host:", "node:", "shared:"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

const RELATIVE_PREFIX: &str = "node:skathi-isolate/";

fn relative_parts(registry: &str) -> Option<(&str, &str)> {
    let (length, rest) = registry.strip_prefix(RELATIVE_PREFIX)?.split_once(':')?;
    let (from, key) = rest.split_at_checked(length.parse().ok()?)?;
    Some((key, from))
}

impl Plugin {
    fn register(&mut self, e: &Endpoint, key: &str) -> Result<(), String> {
        if !self.registry.contains_key(key) {
            // JSC retains registry entries, including failed module loads, until VM teardown.
            let charge = e
                .charge(key.len() + size_of::<(String, Option<String>, Charge)>())
                .ok_or_else(|| "The isolate's byte budget was exceeded".to_owned())?;
            self.registry.insert(key.into(), (None, charge));
        }
        Ok(())
    }

    fn referrer<'a>(&'a self, registry: &'a str) -> &'a str {
        self.registry
            .get(registry)
            .and_then(|(url, _)| url.as_deref())
            .unwrap_or_else(|| {
                self.sources
                    .get(registry)
                    .map(|(src, _)| src.url.as_str())
                    .unwrap_or(registry)
            })
    }
}

struct Loader(u64);

impl ModuleLoader for Loader {
    fn error(&self, c: &Context, message: &str) -> Value {
        let name = plugin(self.0).map(|e| e.name.clone()).unwrap_or_default();
        Value(unsafe { binding::error(c.raw(), self.0, &name, "module", message) })
    }
    fn resolve(&self, key: &str, from: &str) -> Result<String, String> {
        let Some(e) = plugin(self.0) else {
            return Err("The isolate has closed".into());
        };
        let mut local = e.local.borrow_mut();
        let Local::Plugin(p) = &mut *local else {
            return Err("Expected an isolate context".into());
        };
        if reserved(key)
            && !p.modules.iter().any(|m| m == key)
            && !p.functions.contains_key(key)
            && !shared::granted(&e, key)
        {
            return Err(format!("The isolate has no grant for {key}"));
        }
        if p.resolve
            && !p.sources.contains_key(key)
            && (key.starts_with("./") || key.starts_with("../"))
            && !from.is_empty()
        {
            let from = p.referrer(from);
            let registry = format!("{RELATIVE_PREFIX}{}:{from}{key}", from.len());
            p.register(&e, &registry)?;
            return Ok(registry);
        }
        p.register(&e, key)?;
        Ok(key.into())
    }

    fn is_resolved_key(&self, key: &str) -> bool {
        key.starts_with(RELATIVE_PREFIX)
            && plugin(self.0).is_some_and(
                |e| matches!(&*e.local.borrow(), Local::Plugin(p) if p.registry.contains_key(key)),
            )
    }

    fn fetch(&self, key: &str, from: &str, request: Fetch) {
        let Some(e) = plugin(self.0) else {
            request.reject("The isolate has closed");
            return;
        };
        let id = e.token();
        let local = e.local.borrow();
        let Local::Plugin(p) = &*local else {
            return;
        };
        if key.starts_with("skathi:") && p.modules.iter().any(|m| m == key) {
            let source = match key {
                "skathi:network" => {
                    Some("export const TcpSocket = import.meta.std.network.TcpSocket".into())
                }
                "skathi:sqlite" => Some(
                    "export const {Database, Statement, SQLiteError, SQL} = import.meta.std.sqlite"
                        .into(),
                ),
                "skathi:fs" => Some("export const fs = import.meta.std.fs.fs".into()),
                "skathi:power" => Some("export const power = import.meta.std.power.power".into()),
                _ => unsafe { read_string(p.prelude.g, get(p.prelude.g, p.prelude.v, key)) },
            };
            drop(local);
            if let Some(source) = source {
                request.source(&source, key);
            } else {
                request.reject(key);
            }
        } else if let Some(names) = p.functions.get(key) {
            let source = protocol::module_source(names);
            drop(local);
            request.source(&source, key);
        } else if shared::granted(&e, key) {
            drop(local);
            request.source("export default import.meta.pool;\n", key);
        } else if let Some((source, _)) = p.sources.get(key) {
            let text = source.text.clone();
            let url = source.url.clone();
            drop(local);
            request.source(&text, &url);
        } else if p.resolve
            && (!reserved(key)
                || (key.starts_with(RELATIVE_PREFIX) && p.registry.contains_key(key)))
        {
            let registry = key.to_owned();
            let (key, from) = relative_parts(key).unwrap_or_else(|| (key, p.referrer(from)));
            let (key, from) = (key.to_owned(), from.to_owned());
            drop(local);
            if e.pending_count() >= PENDING_LIMIT {
                request.reject("The isolate has 1024 pending calls in this direction");
                return;
            }
            if let Some(charge) =
                e.charge(size_of::<Fetch>() + registry.len() + key.len() + from.len())
            {
                let mut local = e.local.borrow_mut();
                let Local::Plugin(p) = &mut *local else {
                    unreachable!()
                };
                if let Err(why) = p.register(&e, &registry) {
                    drop(local);
                    request.reject(&why);
                    return;
                }
                p.fetches.insert(id, (registry, request, charge.retain()));
                drop(local);
                if !e.send(Frame::Resolve(id, key, from), charge) {
                    let failed = match &mut *e.local.borrow_mut() {
                        Local::Plugin(p) => p.fetches.remove(&id),
                        _ => None,
                    };
                    if let Some((_, request, _)) = failed {
                        request.reject("The isolate module request could not be delivered");
                    }
                }
            } else {
                request.reject("The isolate's byte budget was exceeded");
            }
        } else {
            drop(local);
            request.reject(&format!("Unknown isolate module {key}"));
        }
    }

    fn import_meta(&self, c: &Context, key: &str, meta: Value) {
        let Some(e) = plugin(self.0) else { return };
        let local = e.local.borrow();
        let Local::Plugin(p) = &*local else {
            return;
        };
        let g = c.raw();
        unsafe {
            if key.starts_with("skathi:") && p.modules.iter().any(|m| m == key) {
                define(g, meta.0, "std", p.std.v, 0);
            } else if let Some(names) = p.functions.get(key) {
                for name in names {
                    let f = protocol::function(
                        g,
                        &e,
                        name,
                        protocol::Operation::Host(key.into(), name.clone()),
                    );
                    define(g, meta.0, name, f, 0);
                }
            } else if let Some(pool) = shared::module_value(g, &e, key) {
                define(g, meta.0, "pool", pool, 0);
            }
        }
    }
}

type ContextId = redjs::context::ContextId;
struct AppQueue {
    id: ContextId,
    count: std::sync::atomic::AtomicUsize,
}

thread_local! {
    static DELIVERIES: RefCell<BTreeMap<ContextId, Arc<AppQueue>>> = const { RefCell::new(BTreeMap::new()) };
}

pub(crate) fn queued() -> bool {
    DELIVERIES.with(|queues| {
        queues
            .borrow()
            .get(&super::support::tasks::main())
            .is_some_and(|q| q.pending())
    })
}

struct PendingDelivery(Arc<AppQueue>);

impl Drop for PendingDelivery {
    fn drop(&mut self) {
        self.0
            .count
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl AppQueue {
    fn for_owner(id: ContextId) -> Arc<Self> {
        DELIVERIES.with(|queues| {
            let mut queues = queues.borrow_mut();
            queues.retain(|_, q| Arc::strong_count(q) > 1);
            queues
                .entry(id)
                .or_insert_with(|| {
                    Arc::new(Self {
                        id,
                        count: Default::default(),
                    })
                })
                .clone()
        })
    }

    fn pending(&self) -> bool {
        self.count.load(std::sync::atomic::Ordering::Acquire) != 0
    }

    fn begin(self: &Arc<Self>) -> PendingDelivery {
        self.count.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        PendingDelivery(self.clone())
    }

    fn post(self: &Arc<Self>, task: impl FnOnce(G) + Send + 'static) -> bool {
        self.post_to(self.id, task)
    }

    fn post_to(self: &Arc<Self>, target: ContextId, task: impl FnOnce(G) + Send + 'static) -> bool {
        let pending = self.begin();
        let sent = redjs::webapi::messaging::run_on(target, move |g| {
            drop(pending);
            task(g);
        });
        if sent && self.id == super::support::tasks::main() {
            crate::background::after_wake();
        }
        sent
    }
}

fn deliver(g: G, id: u64, envelope: Envelope) {
    if let Some(e) = endpoint_in(g, id) {
        unsafe { protocol::deliver(g, &e, envelope) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deliveries_only_wake_their_owner() {
        let app = redjs::context::ContextId(u64::MAX - 1);
        let other = redjs::context::ContextId(u64::MAX - 2);
        let owner = AppQueue::for_owner(app);
        let foreign = AppQueue::for_owner(other);
        let _foreign = foreign.begin();
        let a = owner.begin();
        let b = AppQueue::for_owner(app).begin();
        drop(a);
        assert!(owner.pending());
        drop(b);
        assert!(!owner.pending());
        assert!(foreign.pending());
    }

    #[test]
    fn console_limits_empty_and_large_lines_before_dispatch() {
        let mut rate = ConsoleRate::default();
        let mut now = rate.since;
        for _ in 0..1000 {
            assert_eq!(rate.accept(String::new(), now).as_deref(), Some(""));
        }
        assert_eq!(
            rate.accept(String::new(), now).as_deref(),
            Some("output dropped")
        );
        assert_eq!(rate.accept(String::new(), now), None);
        now += Duration::from_secs(1);
        assert_eq!(
            rate.accept("x".repeat(1 << 20), now).as_deref(),
            Some("output dropped")
        );
        assert_eq!(rate.accept(String::new(), now), None);
        assert_eq!(
            rate.accept(String::new(), now + Duration::from_secs(1))
                .as_deref(),
            Some("")
        );
    }

    #[test]
    fn sdk_class_registration_preserves_main_global_names_and_html_image() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| unsafe {
                let c = rt.ctx();
                let global_names = || {
                    let v = c
                        .eval("JSON.stringify(Object.getOwnPropertyNames(globalThis).sort())")
                        .unwrap();
                    c.read_string(v).unwrap()
                };
                let before = global_names();
                let html = c.global_get("Image").unwrap();
                let ns = Root::new(c.raw(), new_object(c.raw(), UNDEF));
                binding::install(c.raw(), ns.v);
                super::super::image::install(c.raw(), ns.v);
                assert_eq!(global_names(), before);
                assert_eq!(c.global_get("Image").unwrap(), html);
            })
        });
    }

    #[test]
    fn startup_failure_rejects_creation_and_settles_exit_with_the_same_reason() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| unsafe {
                let c = rt.ctx();
                let g = c.raw();
                let (create, created) = host::deferred(g);
                let (exit, exited) = host::deferred(g);
                let create = Root::new(g, create);
                let exit = Root::new(g, exit);
                let budget = Arc::new(Budget::default());
                let id = u64::MAX;
                let vm = vm::Vm::new(id, c.id(), budget.clone(), None);
                let e = Endpoint::new(
                    id,
                    "startup".into(),
                    vm,
                    budget,
                    Local::App(App {
                        partition: None,
                        object: Root::new(g, new_object(g, UNDEF)),
                        create: Some(created),
                        exited: Some(exited),
                        expose: HashMap::new(),
                        modules: Vec::new(),
                        resolver: None,
                        #[cfg(sk_devtools)]
                        description: None,
                    }),
                );
                deliver(
                    g,
                    id,
                    Envelope {
                        frame: Frame::Failed("The isolate thread could not start".into()),
                        charge: Charge::new(&e.budget),
                    },
                );
                for (p, state, key) in [(create, 2, "code"), (exit, 1, "reason")] {
                    let (actual, value) = c.promise_info(Value(p.v)).unwrap();
                    assert_eq!(actual, state);
                    assert_eq!(
                        c.read_string(c.get(value, &c.atom(key)).unwrap()).unwrap(),
                        "crashed"
                    );
                }
            })
        });
    }
}
