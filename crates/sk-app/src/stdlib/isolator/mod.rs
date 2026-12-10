mod binding;
mod capabilities;
#[cfg(test)]
mod churn;
mod protocol;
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

pub(super) use binding::install;
#[cfg(not(feature = "prod"))]
pub(crate) use binding::terminate_all;
pub(crate) use protocol::callback_identity;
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

#[derive(Default)]
struct Grants {
    name: String,
    modules: Vec<String>,
    functions: BTreeMap<String, Vec<String>>,
    resolve: bool,
    wasm: bool,
    memory: Option<u64>,
    task_time: Option<Duration>,
}

struct App {
    object: Root,
    create: Option<host::Settler>,
    exited: Option<host::Settler>,
    expose: HashMap<(String, String), Root>,
    modules: Vec<String>,
    resolver: Option<Root>,
}

struct Plugin {
    sources: HashMap<String, (Source, Charge)>,
    relative: HashMap<(String, String), String>,
    requests: HashMap<String, (String, String)>,
    imports: HashMap<String, Root>,
    urls: HashMap<String, String>,
    fetches: HashMap<u64, (String, Fetch)>,
    std: Root,
    prelude: Root,
    functions: BTreeMap<String, Vec<String>>,
    resolve: bool,
    modules: Vec<String>,
    console: (Instant, usize),
}

enum Local {
    App(App),
    Plugin(Plugin),
}

struct Endpoint {
    id: u64,
    name: String,
    app: bool,
    backend: Arc<dyn Backend>,
    budget: Arc<Budget>,
    next: Cell<u64>,
    local: RefCell<Local>,
    pending: RefCell<HashMap<u64, host::Settler>>,
    responses: RefCell<HashMap<u64, (protocol::Response, Charge)>>,
    callbacks: RefCell<HashMap<u64, (Root, usize)>>,
}

thread_local! {
    static LIVE: RefCell<BTreeMap<u64, Rc<Endpoint>>> = RefCell::new(BTreeMap::new());
    static CURRENT: Cell<Option<u64>> = const { Cell::new(None) };
    static VM: RefCell<Option<Arc<vm::Vm>>> = const { RefCell::new(None) };
}

fn endpoint(id: u64) -> Option<Rc<Endpoint>> {
    LIVE.with(|live| live.borrow().get(&id).cloned())
}

fn current() -> Option<Rc<Endpoint>> {
    CURRENT.get().and_then(endpoint)
}

fn forget_plugin(id: u64) {
    CURRENT.set(None);
    VM.with(|vm| vm.take());
    LIVE.with(|live| live.borrow_mut().remove(&id));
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
        let this = Rc::new(Self {
            id,
            name,
            app: matches!(&local, Local::App(_)),
            backend,
            budget,
            next: Cell::new(1),
            local: RefCell::new(local),
            pending: RefCell::new(HashMap::new()),
            responses: RefCell::new(HashMap::new()),
            callbacks: RefCell::new(HashMap::new()),
        });
        LIVE.with(|live| live.borrow_mut().insert(id, this.clone()));
        this
    }

    fn plugin(
        c: &Context,
        id: u64,
        vm: Arc<vm::Vm>,
        budget: Arc<Budget>,
        grants: &Grants,
    ) -> Result<Rc<Self>, String> {
        let g = c.raw();
        unsafe {
            isolate::install_isolate(
                g,
                &isolate::ScopeSpec {
                    name: &grants.name,
                    wasm: grants.wasm,
                    print: protocol::print,
                    post_message: binding::plugin_post,
                    close: binding::plugin_close,
                    on_error: Some(protocol::uncaught),
                },
            )
            .map_err(|why| format!("The isolate scope could not be installed: {why}"))?;
            if let Some(bytes) = grants.memory {
                if !redjs::agent::set_heap_limit(g, bytes) {
                    return Err("The VM could not enforce the memory limit".into());
                }
            }
            let std = Root::new(
                g,
                super::install_profile(g, super::Profile::Isolate, &grants.modules),
            );
            let prelude = c
                .eval_named(
                    include_str!("../../isolate.prelude.js"),
                    "sk://isolate.prelude.js",
                )
                .map_err(|e| e.to_string())?;
            let local = Local::Plugin(Plugin {
                sources: HashMap::new(),
                relative: HashMap::new(),
                requests: HashMap::new(),
                imports: HashMap::new(),
                urls: HashMap::new(),
                fetches: HashMap::new(),
                std,
                prelude: Root::new(g, prelude.0),
                functions: grants.functions.clone(),
                resolve: grants.resolve,
                modules: grants.modules.clone(),
                console: (Instant::now(), 0),
            });
            CURRENT.set(Some(id));
            if grants.task_time.is_some() {
                static CHECKPOINT: std::sync::Once = std::sync::Once::new();
                CHECKPOINT.call_once(|| redjs::web::on_checkpoint(task_checkpoint));
                VM.with(|active| active.replace(Some(vm.clone())));
            }
            Ok(Self::new(id, grants.name.clone(), vm, budget, local))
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
        let id = self.token();
        let (promise, settler) = unsafe { host::deferred(g) };
        self.pending.borrow_mut().insert(id, settler);
        if self.backend.exit().is_some() || !self.send(frame(id), charge) {
            let removed = self.pending.borrow_mut().remove(&id);
            if let Some(s) = removed {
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
    ["skathi:", "native:", "host:", "node:"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

const PRIVATE: &str = "sk-isolate:";
const USER_KEY: &str = "sk-isolate:user:";

fn registry_key(key: &str) -> std::borrow::Cow<'_, str> {
    if key.starts_with(PRIVATE) {
        format!("{USER_KEY}{key}").into()
    } else {
        key.into()
    }
}

impl Plugin {
    fn referrer<'a>(&'a self, registry: &'a str) -> &'a str {
        self.urls
            .get(registry)
            .map(String::as_str)
            .unwrap_or_else(|| {
                let key = registry.strip_prefix(USER_KEY).unwrap_or(registry);
                self.sources
                    .get(key)
                    .map(|(src, _)| src.url.as_str())
                    .unwrap_or(key)
            })
    }
}

struct Loader(u64);

impl ModuleLoader for Loader {
    fn error(&self, c: &Context, message: &str) -> Value {
        let name = endpoint(self.0).map(|e| e.name.clone()).unwrap_or_default();
        Value(unsafe { binding::error(c.raw(), self.0, &name, "module", message) })
    }
    fn resolve(&self, key: &str, from: &str) -> Result<String, String> {
        let Some(e) = endpoint(self.0) else {
            return Err("The isolate has closed".into());
        };
        let mut local = e.local.borrow_mut();
        let Local::Plugin(p) = &mut *local else {
            return Err("Expected an isolate context".into());
        };
        if reserved(key) && !p.modules.iter().any(|m| m == key) && !p.functions.contains_key(key) {
            return Err(format!("The isolate has no grant for {key}"));
        }
        if p.resolve
            && !p.sources.contains_key(key)
            && (key.starts_with("./") || key.starts_with("../"))
            && !from.is_empty()
        {
            let pair = (key.to_owned(), p.referrer(from).to_owned());
            let registry = p
                .relative
                .entry(pair.clone())
                .or_insert_with(|| format!("{PRIVATE}{}", e.token()))
                .clone();
            p.requests.insert(registry.clone(), pair);
            return Ok(registry);
        }
        Ok(registry_key(key).into_owned())
    }

    fn fetch(&self, registry: &str, from: &str, request: Fetch) {
        let key = registry.strip_prefix(USER_KEY).unwrap_or(registry);
        let Some(e) = endpoint(self.0) else {
            request.reject("The isolate has closed");
            return;
        };
        let id = e.token();
        let local = e.local.borrow();
        let Local::Plugin(p) = &*local else {
            return;
        };
        if key.starts_with("skathi:") && p.modules.iter().any(|m| m == key) {
            let source = unsafe { read_string(p.prelude.g, get(p.prelude.g, p.prelude.v, key)) };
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
        } else if let Some((source, _)) = p
            .sources
            .get(key)
            .filter(|_| !p.requests.contains_key(registry))
        {
            let text = source.text.clone();
            let url = source.url.clone();
            drop(local);
            request.source(&text, &url);
        } else if p.resolve && (!reserved(key) || p.requests.contains_key(registry)) {
            let (key, from) = p
                .requests
                .get(registry)
                .cloned()
                .unwrap_or_else(|| (key.into(), p.referrer(from).into()));
            drop(local);
            if let Some(charge) = e.charge(key.len() + from.len()) {
                if let Local::Plugin(p) = &mut *e.local.borrow_mut() {
                    p.fetches.insert(id, (registry.into(), request));
                }
                e.send(Frame::Resolve(id, key, from), charge);
            }
        } else {
            drop(local);
            request.reject(&format!("Unknown isolate module {key}"));
        }
    }

    fn import_meta(&self, c: &Context, key: &str, meta: Value) {
        let Some(e) = endpoint(self.0) else { return };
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
            }
        }
    }
}

fn deliver(g: G, id: u64, envelope: Envelope) {
    if let Some(e) = endpoint(id) {
        unsafe { protocol::deliver(g, &e, envelope) };
    }
}
