use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;

use super::marshal::Dynamic;
use super::{
    guarded, marshal, private, queue, settle_task, task_function, Caller, Entry, Fail, Failure,
    Invoke, Item, Module, Signature, STATE, TASKS,
};
use crate::js::{self, Context, HostArgs, Value};

pub enum DynamicError {
    Invalid(&'static str),
    Exception {
        message: String,
        data: Option<Dynamic>,
    },
    Cancelled,
}

type Outcome = Result<Dynamic, DynamicError>;

#[cfg(feature = "types")]
const SIGNATURE: Signature = |types, arity| {
    let unknown = types.define::<Dynamic>();
    (vec![unknown.clone(); arity], unknown)
};
#[cfg(not(feature = "types"))]
const SIGNATURE: Signature = ();

fn arguments(context: &Context, args: &HostArgs) -> Result<Vec<Dynamic>, Fail> {
    (1..=args.argc())
        .map(|i| private::argument(context, args, i, |js| js.dynamic()))
        .collect()
}

fn value(context: &Context, result: Outcome) -> Result<Value, Fail> {
    match result {
        Ok(Dynamic::Missing) => Ok(Value::undefined()),
        Ok(Dynamic::NativeBuffer(bytes)) => {
            let data = super::event_data_moved(bytes)
                .ok_or_else(|| Failure::type_error("cannot transfer the native buffer"))?;
            data.to_js(context)
                .map_err(|error| private::fail(error.into()))
        }
        Ok(value) => marshal::to_js(context, &value, false).map_err(private::fail),
        Err(DynamicError::Invalid(reason)) => Err(Failure::type_error(reason).into()),
        Err(DynamicError::Exception { message, data }) => {
            let error = context.error(0, &message);
            if let Some(data) = data {
                let value = marshal::to_js(context, &data, false).map_err(private::fail)?;
                let _ = context.set(error, &context.atom("data"), value);
            }
            Err(Fail::Thrown(error))
        }
        Err(DynamicError::Cancelled) => {
            let error = context.error(0, "the native task was cancelled");
            let _ = context.set(error, &context.atom("name"), context.string("AbortError"));
            Err(Fail::Thrown(error))
        }
    }
}

pub fn dynamic_function(
    module: &mut Module,
    name: &str,
    arity: u32,
    call: impl Fn(Caller, &mut [Dynamic]) -> Outcome + Send + Sync + 'static,
) {
    let invoke = move |context: &Context, args: &HostArgs, caller| {
        value(context, call(caller, &mut arguments(context, args)?))
    };
    module.add(
        name,
        arity as usize,
        Invoke::Function(Box::new(invoke)),
        SIGNATURE,
    );
}

pub trait ExternalTask: Send + Sync + 'static {
    fn start(&self, caller: Caller, args: &mut [Dynamic], token: u64) -> bool;
    fn cancel(&self, token: u64);
}

pub fn dynamic_task(module: &mut Module, name: &str, arity: u32, handler: impl ExternalTask) {
    module.add(
        name,
        arity as usize,
        Invoke::External(Box::new(handler)),
        SIGNATURE,
    );
}

// Only owned data crosses threads. The promise roots and buffer loans stay in STATE.pending.
pub(super) struct Active {
    isolate: Option<u64>,
    handler: &'static dyn ExternalTask,
    module: &'static Module,
    entry: &'static Entry,
    result: Option<Outcome>,
}

pub(super) fn task(
    context: &Context,
    module: &'static Module,
    entry: &'static Entry,
    handler: &'static dyn ExternalTask,
) -> js::Result<Value> {
    task_function(
        context,
        module,
        entry,
        |context, args, caller| Ok((caller, arguments(context, args)?)),
        move |(caller, mut args), token, _| {
            let isolate = match caller {
                Caller::App => None,
                Caller::Isolate { id, .. } => Some(id),
            };
            queue().external.insert(
                token,
                Active {
                    isolate,
                    handler,
                    module,
                    entry,
                    result: None,
                },
            );
            let accepted =
                catch_unwind(AssertUnwindSafe(|| handler.start(caller, &mut args, token)));
            if !matches!(accepted, Ok(true)) {
                complete_task(
                    token,
                    Err(DynamicError::Exception {
                        message: "the host could not start the native task".into(),
                        data: None,
                    }),
                );
            }
        },
    )
}

pub fn complete_task(token: u64, result: Outcome) -> bool {
    let first = {
        let mut queue = queue();
        let Some(active) = queue.external.get_mut(&token) else {
            return false;
        };
        if active.result.is_some() {
            return false;
        }
        active.result = Some(result);
        queue.push(Item::External(token))
    };
    if first {
        super::super::wake();
    }
    true
}

pub(super) fn settle(context: &Context, token: u64) {
    // Another item in this same drain batch may have terminated the isolate.
    let active = queue().external.remove(&token);
    if let Some(active) = active {
        settle_task(context, token, || {
            guarded(active.module, active.entry, || {
                value(
                    context,
                    active.result.expect("only completed tasks are queued"),
                )
            })
        });
    }
}

pub(super) fn discard(context: &Context, isolate: Option<u64>) {
    let removed = {
        let mut queue = queue();
        if queue.external.is_empty() {
            return;
        }
        let removed = match isolate {
            None => std::mem::take(&mut queue.external),
            Some(id) => queue
                .external
                .extract_if(.., |_, task| task.isolate == Some(id))
                .collect::<BTreeMap<_, _>>(),
        };
        if removed.is_empty() {
            return;
        }
        queue.retain(|item| !matches!(item, Item::External(token) if removed.contains_key(token)));
        removed
    };
    TASKS.fetch_sub(removed.len(), Ordering::AcqRel);
    for (token, task) in removed {
        let pending = STATE.with(|s| s.borrow_mut().pending.remove(&token));
        if let Some(pending) = pending {
            pending.abandon(context);
        }
        if task.result.is_none() {
            let _ = catch_unwind(AssertUnwindSafe(|| task.handler.cancel(token)));
        }
    }
}
