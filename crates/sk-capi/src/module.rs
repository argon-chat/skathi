use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};

use sk_app::embed::__private::{
    dynamic_function, dynamic_task, Dynamic, DynamicError, ExternalTask,
};
use sk_app::embed::{Builder, Caller, EmitError, Handle, Module};

use crate::value::{buffers, Value, Views};
use crate::{boundary, input, Report, Slice, CLOSED};

#[repr(C)]
pub(super) struct Descriptor {
    name: Slice,
    functions: *const Function,
    function_count: usize,
    events: *const Slice,
    event_count: usize,
    tasks: *const Task,
    task_count: usize,
}

#[repr(C)]
struct Function {
    name: Slice,
    arity: u32,
    invoke: Option<Invoke>,
    user: *mut c_void,
}

#[repr(C)]
struct Task {
    name: Slice,
    arity: u32,
    start: Option<Start>,
    cancel: Option<Cancel>,
    user: *mut c_void,
}

#[repr(C)]
struct Call {
    args: *const Value,
    arg_count: usize,
    caller: u32,
    isolate_id: u64,
    isolate_name: Slice,
}

type Invoke = unsafe extern "C" fn(*mut c_void, *const Call, *mut Reply);
type Start = unsafe extern "C" fn(*mut c_void, *const Call, u64) -> i32;
type Cancel = unsafe extern "C" fn(*mut c_void, u64);
pub(crate) type Outcome = Result<Dynamic, DynamicError>;
struct Reply(Option<Outcome>);

struct Callback {
    invoke: Invoke,
    user: *mut c_void,
}

// SAFETY: the host lends the callback to the engine until shutdown. Only the UI thread invokes it.
unsafe impl Send for Callback {}
// SAFETY: registration is immutable and calls run serially on the UI thread.
unsafe impl Sync for Callback {}

impl Call {
    fn with<T>(
        caller: Caller,
        args: &mut [Dynamic],
        task: Option<u64>,
        invoke: impl FnOnce(&Self) -> T,
    ) -> T {
        let mut views = Views::new(task);
        let values = views.values(args);
        let (kind, isolate_id, isolate_name) = match &caller {
            Caller::App => (0, 0, Slice::default()),
            Caller::Isolate { id, name } => (1, *id, Slice::borrowed(name.as_bytes())),
        };
        let call = Call {
            args: values.as_ptr(),
            arg_count: values.len(),
            caller: kind,
            isolate_id,
            isolate_name,
        };
        invoke(&call)
    }
}

impl Callback {
    fn call(&self, caller: Caller, args: &mut [Dynamic]) -> Outcome {
        Call::with(caller, args, None, |call| {
            let mut reply = Reply(None);
            // SAFETY: the call and reply outlive the synchronous callback.
            unsafe { (self.invoke)(self.user, call, &mut reply) };
            reply.0.unwrap_or(Ok(Dynamic::Missing))
        })
    }
}

struct TaskCallback {
    start: Start,
    cancel: Option<Cancel>,
    user: *mut c_void,
}

// SAFETY: the host keeps the registration alive through shutdown.
unsafe impl Send for TaskCallback {}
// SAFETY: only the UI thread enters start and cancel. Other threads use numeric IDs.
unsafe impl Sync for TaskCallback {}

impl ExternalTask for TaskCallback {
    fn start(&self, caller: Caller, args: &mut [Dynamic], token: u64) -> bool {
        let accepted = Call::with(caller, args, Some(token), |call| {
            // SAFETY: views last through start. Numeric buffer IDs live until completion.
            unsafe { (self.start)(self.user, call, token) == 0 }
        });
        if !accepted {
            buffers::revoke(token);
        }
        accepted
    }

    fn cancel(&self, token: u64) {
        buffers::revoke(token);
        if let Some(cancel) = self.cancel {
            // SAFETY: the UI thread still owns the registration during teardown.
            unsafe { cancel(self.user, token) };
        }
    }
}

impl Descriptor {
    pub(super) unsafe fn register(&self, builder: Builder) -> Result<Builder, Report> {
        // SAFETY: start borrows all descriptors and their names for registration.
        let name = unsafe { self.name.text()? };
        if name.starts_with("skathi:") {
            return Err(Report::invalid(
                "use a bare native module name without the skathi: prefix",
            ));
        }
        let mut result = Ok(());
        let builder = builder.module(name, |module: &mut Module| {
            // SAFETY: Builder::module runs this closure before returning.
            result = unsafe { self.exports(module) };
        });
        result?;
        Ok(builder)
    }

    unsafe fn exports(&self, module: &mut Module) -> Result<(), Report> {
        // SAFETY: these tables are borrowed only during start.
        let functions = unsafe { input(self.functions, self.function_count)? };
        // SAFETY: same lifetime as the function table.
        let events = unsafe { input(self.events, self.event_count)? };
        // SAFETY: the engine copies the task registrations before start returns.
        let tasks = unsafe { input(self.tasks, self.task_count)? };
        for f in functions {
            // SAFETY: the module copies the name and keeps only the callback and user.
            let name = unsafe { f.name.text()? };
            let invoke = f
                .invoke
                .ok_or("supply an invoke callback for every native function")?;
            let callback = Callback {
                invoke,
                user: f.user,
            };
            dynamic_function(module, name, f.arity, move |caller, args| {
                callback.call(caller, args)
            });
        }
        for task in tasks {
            // SAFETY: the module copies the name and keeps only the callbacks and user.
            let name = unsafe { task.name.text()? };
            let callback = TaskCallback {
                start: task
                    .start
                    .ok_or("supply a start callback for every native task")?,
                cancel: task.cancel,
                user: task.user,
            };
            dynamic_task(module, name, task.arity, callback);
        }
        for event in events {
            // SAFETY: Module::event copies the name.
            module.event::<Dynamic>(unsafe { event.text()? });
        }
        Ok(())
    }
}

impl Reply {
    fn complete(&mut self, make: impl FnOnce() -> Outcome) {
        self.0 = Some(if self.0.is_some() {
            Err(DynamicError::Invalid("complete a native call only once"))
        } else {
            catch_unwind(AssertUnwindSafe(make)).unwrap_or(Err(DynamicError::Invalid(
                "could not read the native reply",
            )))
        });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_return(reply: *mut Reply, value: *const Value) {
    // SAFETY: the current callback exclusively borrows reply and lends value through this call.
    if let Some(reply) = unsafe { reply.as_mut() } {
        reply.complete(|| unsafe { Value::read(value) }.map_err(DynamicError::Invalid));
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_throw(reply: *mut Reply, message: Slice, data: *const Value) {
    // SAFETY: only the current callback uses reply.
    if let Some(reply) = unsafe { reply.as_mut() } {
        // SAFETY: both inputs are borrowed through this call.
        reply.complete(|| unsafe { exception(message, data) });
    }
}

unsafe fn exception(message: Slice, data: *const Value) -> Outcome {
    // SAFETY: the caller lends both inputs until this function returns.
    let message = unsafe { message.utf8() }
        .map_err(DynamicError::Invalid)?
        .to_owned();
    let data = if data.is_null() {
        None
    } else {
        // SAFETY: the optional value is non-null and borrowed through this call.
        Some(unsafe { Value::read(data) }.map_err(DynamicError::Invalid)?)
    };
    Err(DynamicError::Exception { message, data })
}

fn finish(token: u64, read: impl FnOnce() -> Outcome) -> Report {
    boundary(|| {
        let result = catch_unwind(AssertUnwindSafe(read)).unwrap_or(Err(DynamicError::Invalid(
            "could not read the native reply",
        )));
        let invalid = match &result {
            Err(DynamicError::Invalid(reason)) => Some(*reason),
            _ => None,
        };
        if !buffers::finish(token, result) {
            return Err(Report::new(CLOSED, 0, "the native task has closed".into()));
        }
        Ok(invalid.map_or_else(Report::ok, Report::invalid))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_task_resolve(token: u64, value: *const Value) -> Report {
    // SAFETY: all output data is copied before returning to the host.
    finish(token, || {
        unsafe { Value::read(value) }.map_err(DynamicError::Invalid)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_task_reject(token: u64, message: Slice, data: *const Value) -> Report {
    // SAFETY: both inputs are borrowed through this call.
    finish(token, || unsafe { exception(message, data) })
}

#[unsafe(no_mangle)]
extern "C" fn skathi_task_cancel(token: u64) -> Report {
    finish(token, || Err(DynamicError::Cancelled))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_emit_to(
    handle: *const Handle,
    module: Slice,
    event: Slice,
    data: *const Value,
) -> Report {
    boundary(|| {
        // SAFETY: the handle and all views are borrowed for this call.
        let (handle, module, event, data) = unsafe {
            (
                handle.as_ref().ok_or("supply a handle")?,
                module.text()?,
                event.text()?,
                Value::read(data)?,
            )
        };
        if matches!(data, Dynamic::Missing) {
            return Err(Report::invalid("supply a value or null for event data"));
        }
        handle
            .emit_into(module, event, data)
            .map_err(|error| match error {
                EmitError::Closed => Report::new(CLOSED, 0, error.to_string()),
                EmitError::NotDeclared => Report::invalid(&format!(
                    "declare event {event:?} on native:{module} before emitting it"
                )),
                EmitError::NotJson => Report::invalid("supply event data that can be encoded"),
            })?;
        Ok(Report::ok())
    })
}
