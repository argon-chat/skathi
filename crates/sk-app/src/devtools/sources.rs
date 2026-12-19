use super::*;
use crate::stdlib::isolator;
use sk_runtime::redjs::{
    api::{Context, Value},
    context::{self, ContextId},
    webapi::messaging,
};
use std::{collections::BTreeMap, ffi::c_void};

static WORKERS: Mutex<BTreeMap<ContextId, u64>> = Mutex::new(BTreeMap::new());

pub(crate) unsafe fn worker_started(id: u64, g: *mut c_void) {
    let Some(owner) = context::id_of(g) else {
        return;
    };
    WORKERS.lock().unwrap().insert(owner, id);
    if !enabled() {
        return;
    }
    // SAFETY: the worker init hook holds this context's lock.
    let c = unsafe { Context::from_raw(g) };
    let key = "__sk_devtools_console";
    // SAFETY: the console host_fn has the sysv ABI.
    if let Ok(f) = unsafe { c.function_sysv(key, 4, sk_devtools_console as *const _) } {
        let _ = c.global_set(key, f);
        let _ = c.eval_named(CONSOLE_TEE_JS, "sk://devtools-console.js");
    }
    net::register(&c);
    let _ = c.eval_named(net::TEE_JS, "sk://devtools-net.js");
}
pub(crate) fn worker_ended(id: ContextId) {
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
    names.extend(isolator::sources());
    names
}

pub(crate) struct Evaluation {
    reply: Option<Destination>,
    generation: u64,
}
impl Evaluation {
    fn live(&self) -> bool {
        enabled() && self.generation == ACCEPT_GEN.load(Ordering::SeqCst)
    }
    fn finish(mut self, result: Result<String, String>) {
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
impl Drop for Evaluation {
    fn drop(&mut self) {
        if let Some(reply) = self.reply.take() {
            reply.send(err(
                "Source unavailable. Refresh sources and select a live context.",
            ))
        }
    }
}
pub(super) fn evaluate(source: String, js: String, reply: Destination, generation: u64) {
    let call = Evaluation {
        reply: Some(reply),
        generation,
    };
    let Some((kind, id)) = source.split_once(':') else {
        return;
    };
    let Ok(id) = id.parse::<u64>() else { return };
    match kind {
        "worker" => {
            let owner = WORKERS
                .lock()
                .unwrap()
                .iter()
                .find_map(|(&k, &v)| (v == id).then_some(k));
            if let Some(owner) = owner {
                messaging::run_on(owner, move |g| {
                    if call.live() {
                        // SAFETY: run_on invokes this closure on the owning worker under its VM lock.
                        call.finish(eval::evaluate(&unsafe { Context::from_raw(g) }, &js));
                    }
                });
            }
        }
        "isolate" => isolator::inspect(id, js, call),
        _ => {}
    }
}
