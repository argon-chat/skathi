use super::*;
#[cfg(not(feature = "mini"))]
use crate::stdlib::isolator;
use sk_runtime::redjs::{
    api::Context,
    context::{self, ContextId},
    webapi::worker::WorkerInfo,
};
#[cfg(not(feature = "mini"))]
use sk_runtime::redjs::{api::Value, webapi::messaging};
use std::{collections::BTreeMap, ffi::c_void};

static WORKERS: Mutex<BTreeMap<ContextId, u64>> = Mutex::new(BTreeMap::new());

pub(crate) unsafe fn worker_started(info: &WorkerInfo, g: *mut c_void) {
    let Some(owner) = context::id_of(g) else {
        return;
    };
    WORKERS.lock().unwrap().insert(owner, info.id);
    let file = || {
        let path = info.url.split(['?', '#']).next()?;
        let (_, file) = path.rsplit_once('/')?;
        (!path.starts_with("data:")).then(|| file.to_owned())
    };
    let label = match &*info.name {
        "" => file().unwrap_or_default(),
        name => name.to_owned(),
    };
    // SAFETY: the worker's thread owns the context until `worker_ended`.
    unsafe { debugger::started(format!("worker:{}", info.id), label, g) };
    if !enabled() {
        return;
    }
    // SAFETY: the worker init hook holds this context's lock.
    let c = unsafe { Context::from_raw(g) };
    console::install(&c);
    net::install(&c, false);
}
pub(crate) fn worker_ended(id: ContextId) {
    debugger::ended();
    WORKERS.lock().unwrap().remove(&id);
}
pub(super) fn name(g: *mut c_void) -> String {
    context::id_of(g)
        .and_then(|id| WORKERS.lock().unwrap().get(&id).copied())
        .map_or_else(|| "main".into(), |id| format!("worker:{id}"))
}
pub(super) fn list() -> Vec<String> {
    let mut names = vec!["main".into()];
    names.extend(
        WORKERS
            .lock()
            .unwrap()
            .values()
            .map(|id| format!("worker:{id}")),
    );
    #[cfg(not(feature = "mini"))]
    names.extend(isolator::sources());
    names
}

/// The context of a live worker named `worker:<id>`.
#[cfg(not(feature = "mini"))]
pub(super) fn worker(source: &str) -> Option<ContextId> {
    let id: u64 = source.strip_prefix("worker:")?.parse().ok()?;
    WORKERS
        .lock()
        .unwrap()
        .iter()
        .find_map(|(&k, &v)| (v == id).then_some(k))
}

#[cfg(not(feature = "mini"))]
pub(crate) struct Evaluation {
    reply: Option<Destination>,
    generation: u64,
}
#[cfg(not(feature = "mini"))]
impl Evaluation {
    pub fn new(reply: Destination, generation: u64) -> Self {
        Self {
            reply: Some(reply),
            generation,
        }
    }
    /// # Safety
    /// `g` is a live context of this thread.
    pub unsafe fn run(self, g: *mut c_void, js: String, node: Option<f64>, settle: bool) {
        if self.live() {
            if let Some(reply) = self.reply.as_ref().filter(|_| settle) {
                reply.open_ended();
            }
            eval::answer(&unsafe { Context::from_raw(g) }, &js, node, settle, self);
        }
    }
    fn live(&self) -> bool {
        enabled() && self.generation == ACCEPT_GEN.load(Ordering::SeqCst)
    }
    pub(super) fn finish(mut self, result: Result<String, String>) {
        let data =
            result.and_then(|s| serde_json::from_str::<wire::Eval>(&s).map_err(|e| e.to_string()));
        if self.live() {
            self.reply.take().unwrap().send(data.map_or_else(err, ok))
        }
    }
    pub(crate) fn settled(self, c: &Context, result: Result<u64, u64>) {
        let thrown = result.is_err();
        self.finish(eval::format_value(
            c,
            Value(result.unwrap_or_else(|v| v)),
            thrown,
        ));
    }
}
#[cfg(not(feature = "mini"))]
impl Drop for Evaluation {
    fn drop(&mut self) {
        if let Some(reply) = self.reply.take() {
            reply.send(err(
                "Source unavailable. Refresh sources and select a live context.",
            ))
        }
    }
}
#[cfg(not(feature = "mini"))]
pub(super) fn evaluate(
    source: String,
    js: String,
    settle: bool,
    reply: Destination,
    generation: u64,
) {
    let call = Evaluation::new(reply, generation);
    let Some((kind, id)) = source.split_once(':') else {
        return;
    };
    let Ok(id) = id.parse::<u64>() else { return };
    match kind {
        "worker" => {
            if let Some(owner) = worker(&source) {
                // SAFETY: run_on invokes this closure on the owning worker under its VM lock.
                messaging::run_on(owner, move |g| unsafe { call.run(g, js, None, settle) });
            }
        }
        "isolate" => isolator::inspect(id, js, call),
        _ => {}
    }
}
