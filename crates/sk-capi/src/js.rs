use super::{boundary, input, HostContext, Report, Slice, CLOSED, JS_EXCEPTION, OK};
use redjs::api::{Context, Error, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

mod binding;
mod buffers;
mod loader;

mod op {
    pub(super) const UNDEFINED: u32 = 1;
    pub(super) const NULL: u32 = 2;
    pub(super) const BOOLEAN: u32 = 3;
    pub(super) const NUMBER: u32 = 4;
    pub(super) const STRING: u32 = 5;
    pub(super) const GLOBAL: u32 = 6;
    pub(super) const OBJECT: u32 = 7;
    pub(super) const ARRAY: u32 = 8;
    pub(super) const KIND: u32 = 9;
    pub(super) const READ_NUMBER: u32 = 10;
    pub(super) const READ_BOOLEAN: u32 = 11;
    pub(super) const READ_STRING: u32 = 12;
    pub(super) const GET: u32 = 13;
    pub(super) const SET: u32 = 14;
    pub(super) const GET_INDEX: u32 = 15;
    pub(super) const SET_INDEX: u32 = 16;
    pub(super) const EXPOSE: u32 = 17;
    pub(super) const CALL: u32 = 18;
    pub(super) const CONSTRUCT: u32 = 19;
    pub(super) const RETAIN: u32 = 20;
    pub(super) const RESTORE: u32 = 21;
    pub(super) const RELEASE: u32 = 22;
    pub(super) const ERROR: u32 = 23;
    pub(super) const PROMISE: u32 = 24;
    pub(super) const READ_EXCEPTION: u32 = 25;
    pub(super) const EQUALS: u32 = 26;
    pub(super) const COLLECT: u32 = 27;
    pub(super) const STATISTICS: u32 = 28;
    pub(super) const INSTANCE: u32 = 29;
    pub(super) const CLOSE: u32 = 30;
    pub(super) const ACCESSOR: u32 = 31;
    pub(super) const COPY: u32 = 32;
    pub(super) const EXTERNAL: u32 = 33;
    pub(super) const VIEW: u32 = 34;
    pub(super) const DETACH: u32 = 35;
    pub(super) const PROVIDE_MODULE: u32 = 36;
    pub(super) const IMPORT_MODULE: u32 = 37;
    pub(super) const LOAD_MODULE: u32 = 38;
    pub(super) const MODULE_NAMESPACE: u32 = 39;
    pub(super) const FORGET_MODULE: u32 = 40;
}

pub(super) use loader::create as loader;

thread_local! {
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
    static ACTIVE: Cell<*const Scope<'static>> = const { Cell::new(ptr::null()) };
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

type Reset = unsafe extern "C" fn(u64);
struct Page {
    global: *mut c_void,
    generation: u64,
    reset: Option<Reset>,
    roots: HashMap<u64, Value>,
    modules: HashSet<String>,
    exports: Vec<String>,
    bindings: binding::Registry,
    buffers: Vec<buffers::WeakBuffer>,
}

pub(super) fn reset() {
    let Some(page) = PAGE.take() else { return };
    // SAFETY: Skathi calls this hook before the owner tears down the live VM.
    let cx = unsafe { Context::from_raw(page.global) };
    if let Some(reset) = page.reset {
        // SAFETY: the managed entry point is retained for the life of the engine.
        unsafe { reset(page.generation) };
    }
    for value in page.roots.into_values() {
        if value.is_cell() {
            cx.unprotect(value);
        }
    }
    for key in page.modules {
        cx.forget_module(&key);
    }
    for buffer in page.buffers {
        buffer.detach(&cx);
    }
    for key in page.exports {
        // SAFETY: the atom belongs to this VM and is freed after the deletion.
        unsafe {
            let atom = redjs::webapi::util::atom(page.global, &key);
            redjs::glue::rjs_delete(page.global, cx.global().0, atom);
            redjs::glue::rjs_atom_free(page.global, atom);
        }
    }
}

fn page<T>(f: impl FnOnce(&mut Page) -> T) -> T {
    PAGE.with_borrow_mut(|page| f(page.as_mut().expect("active JavaScript page")))
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Local {
    token: u64,
    index: u64,
}

struct Scope<'a> {
    cx: &'a Context,
    generation: u64,
    id: u64,
    previous: *const Scope<'static>,
    locals: RefCell<Vec<Value>>,
}

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        ACTIVE.set(self.previous);
        for v in self.locals.get_mut().drain(..) {
            if v.is_cell() {
                self.cx.unprotect(v);
            }
        }
    }
}

fn enter<R>(cx: &Context, generation: u64, callback: impl FnOnce(&Scope<'_>) -> R) -> R {
    let scope = Scope {
        cx,
        generation,
        id: next_id(),
        previous: ACTIVE.get(),
        locals: RefCell::new(Vec::new()),
    };
    // SAFETY: callback is synchronous. Drop restores the previous frame before scope or cx expire.
    ACTIVE.set(ptr::from_ref(&scope).cast());
    callback(&scope)
}

pub(super) fn with_scope<R>(
    host: &HostContext<'_>,
    generation: u64,
    callback: impl FnOnce() -> R,
) -> R {
    enter(host.js(), generation, |scope| {
        if PAGE.with_borrow(Option::is_some) {
            binding::collect();
        }
        let result = callback();
        if PAGE.with_borrow(Option::is_some) && scope.previous.is_null() {
            binding::collect();
        }
        result
    })
}

fn active<R>(callback: impl FnOnce(Option<&Scope<'_>>) -> R) -> R {
    // SAFETY: only enter sets ACTIVE on this thread. No callback can obtain the scope beyond its borrow.
    callback(unsafe { ACTIVE.get().as_ref() })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_js_open(
    context: *const super::Context,
    generation: u64,
    reset: Option<Reset>,
) -> u64 {
    std::panic::catch_unwind(|| {
        active(|scope| {
            let Some(scope) = scope.filter(|s| {
                s.generation == generation && super::context::generation_is_live(generation)
            }) else {
                return 0;
            };
            let global = scope.cx.raw();
            if context.is_null() {
                return if PAGE.with_borrow(Option::is_some) {
                    scope.id
                } else {
                    0
                };
            }
            // SAFETY: both helpers first check the host callback installed on this thread.
            if unsafe { super::context_generation(context) } != generation
                || !unsafe { super::host_context(context) }
                    .is_ok_and(|host| host.js().raw() == global)
            {
                return 0;
            }
            PAGE.with_borrow_mut(|page| {
                let current = page.get_or_insert_with(|| Page {
                    global,
                    generation,
                    reset,
                    roots: HashMap::new(),
                    modules: HashSet::new(),
                    exports: Vec::new(),
                    bindings: binding::Registry::new(global),
                    buffers: Vec::new(),
                });
                if current.global == global && current.generation == generation {
                    scope.id
                } else {
                    0
                }
            })
        })
    })
    .unwrap_or(0)
}

fn run(id: u64, f: impl FnOnce(&Scope<'_>) -> Result<Report, Report>) -> Report {
    boundary(|| {
        active(|scope| {
            let Some(scope) = scope.filter(|s| s.id == id) else {
                return Err(Report::new(
                    CLOSED,
                    0,
                    "Enter the active JavaScript callback on the VM thread".into(),
                ));
            };
            if !PAGE.with_borrow(|p| {
                p.as_ref()
                    .is_some_and(|p| p.generation == scope.generation && p.global == scope.cx.raw())
            }) {
                return Err(Report::new(
                    CLOSED,
                    0,
                    "The JavaScript page has closed".into(),
                ));
            }
            f(scope)
        })
    })
}

impl Scope<'_> {
    fn keep(&self, v: Value) -> Local {
        if v.is_cell() {
            self.cx.protect(v);
        }
        let mut locals = self.locals.borrow_mut();
        let index = locals.len() as u64;
        locals.push(v);
        Local {
            token: self.id,
            index,
        }
    }

    fn local(&self, local: Local) -> Option<Value> {
        if local.token != self.id {
            return None;
        }
        self.locals.borrow().get(local.index as usize).copied()
    }

    fn get(&self, local: Local) -> Result<Value, Report> {
        self.local(local).ok_or_else(|| {
            Report::invalid("Use a local value from this callback or retain it before returning")
        })
    }

    fn checked<T>(&self, result: redjs::api::Result<T>) -> Result<T, Report> {
        result.map_err(|error| match error {
            Error::Exception(v) if v.0 != 0 => self.exception(v),
            _ => Report::invalid(&error.to_string()),
        })
    }

    fn exception(&self, value: Value) -> Report {
        let (mut message, stack) = self.cx.error_info(value);
        if message.is_empty() {
            message = self
                .cx
                .to_rust_string(value)
                .unwrap_or_else(|_| "JavaScript exception".to_owned());
        }
        let size = message.len();
        message.push_str(&stack);
        Report::new(JS_EXCEPTION, size as i32, message)
    }
}

#[repr(C)]
struct Request {
    op: u32,
    kind: u32,
    x: Local,
    y: Local,
    z: Local,
    text: Slice,
    data: Slice,
    reference: u64,
    number: f64,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_js_apply(token: u64, request: *mut Request) -> Report {
    run(token, |s| {
        // SAFETY: the caller lends one initialized request and its buffers for this call.
        let req = unsafe { request.as_mut() }.ok_or("Pass a JavaScript request")?;
        let cx = s.cx;
        let x = || s.get(req.x);
        let y = || s.get(req.y);
        // SAFETY: only operations with text parameters read this input.
        let text = || unsafe { req.text.utf8() }.map_err(Report::from);
        let v = match req.op {
            op::UNDEFINED => Value::undefined(),
            op::NULL => Value::null(),
            op::BOOLEAN => Value::boolean(req.kind != 0),
            op::NUMBER => Value::number(req.number),
            op::STRING => cx.string(text()?),
            op::GLOBAL => cx.global(),
            op::OBJECT => cx.object(),
            op::ARRAY => s.checked(cx.array(req.kind))?,
            op::KIND => {
                req.kind = cx.kind(x()?);
                return Ok(Report::ok());
            }
            op::READ_NUMBER => {
                req.number = x()?.as_number().ok_or("Expected a JavaScript number")?;
                return Ok(Report::ok());
            }
            op::READ_BOOLEAN => {
                req.kind = u32::from(x()?.as_bool().ok_or("Expected a JavaScript boolean")?);
                return Ok(Report::ok());
            }
            op::READ_STRING => return Ok(Report::new(OK, 0, s.checked(cx.read_string(x()?))?)),
            op::GET => s.checked(cx.get(x()?, &cx.atom(text()?)))?,
            op::SET => {
                s.checked(cx.set(x()?, &cx.atom(text()?), y()?))?;
                return Ok(Report::ok());
            }
            op::GET_INDEX => s.checked(cx.get_index(x()?, req.kind))?,
            op::SET_INDEX => {
                s.checked(cx.set_index(x()?, req.kind, y()?))?;
                return Ok(Report::ok());
            }
            op::EXPOSE => {
                let key = text()?;
                if key.is_empty()
                    || key.contains('\0')
                    || key.to_ascii_lowercase().starts_with("__sk")
                    || has_global(cx, key)?
                {
                    return Err(Report::invalid(
                        "Choose a free global name outside the __sk namespace",
                    ));
                }
                s.checked(cx.global_set(key, x()?))?;
                page(|p| p.exports.push(key.into()));
                return Ok(Report::ok());
            }
            op::CALL | op::CONSTRUCT => {
                // SAFETY: data points at a Local array and len counts its entries.
                let input = unsafe { input::<Local>(req.data.data.cast(), req.data.len) }?;
                if input.len() > u32::MAX as usize {
                    return Err("Too many JavaScript arguments".into());
                }
                let mut stack = [Value::undefined(); 8];
                let mut spill;
                let args = if input.len() <= stack.len() {
                    &mut stack[..input.len()]
                } else {
                    spill = vec![Value::undefined(); input.len()];
                    &mut spill
                };
                for (dest, arg) in args.iter_mut().zip(input) {
                    *dest = s.get(*arg)?;
                }
                if req.op == op::CALL {
                    s.checked(cx.call(x()?, y()?, args))?
                } else {
                    s.checked(cx.construct(x()?, args))?
                }
            }
            op::RETAIN => {
                let v = x()?;
                if v.is_cell() {
                    cx.protect(v);
                }
                req.reference = next_id();
                page(|p| p.roots.insert(req.reference, v));
                return Ok(Report::ok());
            }
            op::RESTORE => page(|p| p.roots.get(&req.reference).copied())
                .ok_or("The JavaScript reference has expired")?,
            op::RELEASE => {
                if let Some(v) = page(|p| p.roots.remove(&req.reference)) {
                    if v.is_cell() {
                        cx.unprotect(v);
                    }
                }
                return Ok(Report::ok());
            }
            op::ERROR => cx.error(req.kind, text()?),
            op::PROMISE => {
                let (promise, resolve, reject) = s.checked(cx.promise())?;
                req.y = s.keep(resolve);
                req.z = s.keep(reject);
                promise
            }
            op::READ_EXCEPTION => return Err(s.exception(x()?)),
            op::EQUALS => {
                let a = x()?;
                let b = y()?;
                // SAFETY: both values are rooted locals of this context.
                req.kind = unsafe { redjs::glue::rjs_strict_equals(cx.raw(), a.0, b.0) } as u32;
                return Ok(Report::ok());
            }
            op::COLLECT => {
                cx.gc();
                binding::collect();
                return Ok(Report::ok());
            }
            op::STATISTICS => {
                binding::collect();
                (req.kind, req.reference) =
                    page(|p| (p.bindings.len() as u32, p.roots.len() as u64));
                req.number = f64::from(buffers::count());
                return Ok(Report::ok());
            }
            op::INSTANCE..=op::ACCESSOR => return binding::operation(s, req),
            op::COPY..=op::DETACH => return buffers::operation(s, req),
            op::PROVIDE_MODULE..=op::FORGET_MODULE => return modules(s, req),
            _ => return Err(Report::invalid("Unknown JavaScript operation")),
        };
        req.x = s.keep(v);
        Ok(Report::ok())
    })
}

fn has_global(cx: &Context, key: &str) -> Result<bool, Report> {
    // SAFETY: the atom belongs to this live VM and the presence check does not read the property.
    let status = unsafe {
        let atom = redjs::webapi::util::atom(cx.raw(), key);
        if atom.is_null() {
            return Err("Cannot intern the global name. Choose a shorter name".into());
        }
        let status = redjs::glue::rjs_has(cx.raw(), cx.global().0, atom);
        redjs::glue::rjs_atom_free(cx.raw(), atom);
        status
    };
    match status {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("Cannot check the JavaScript global property. Choose another name".into()),
    }
}

fn modules(s: &Scope<'_>, req: &mut Request) -> Result<Report, Report> {
    if !loader::enabled() {
        return Err("Enable SKATHI_MANAGED_MODULES before starting the host".into());
    }
    // SAFETY: the caller lends the module key and source for the synchronous request.
    let key = unsafe { req.text.text() }?;
    if !key.strip_prefix("managed:").is_some_and(|name| {
        name.split('/').all(|segment| {
            !matches!(segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    }) {
        return Err("Use a managed: module identifier with plain path segments".into());
    }
    let exists = page(|p| p.modules.contains(key));
    if req.op == op::PROVIDE_MODULE {
        if exists {
            return Err("Forget the previous managed module before replacing it".into());
        }
        // SAFETY: the caller supplies the source bytes for a provide request.
        let source = unsafe { req.data.utf8() }?;
        s.checked(s.cx.provide_module(key, source))?;
        page(|p| p.modules.insert(key.to_owned()));
    } else {
        if !exists {
            return Err("Provide this managed module before requesting its namespace".into());
        }
        match req.op {
            op::IMPORT_MODULE => req.x = s.keep(s.checked(s.cx.import_module(key))?),
            op::LOAD_MODULE => req.x = s.keep(s.checked(s.cx.load_module(key))?),
            op::MODULE_NAMESPACE => req.x = s.keep(s.checked(s.cx.module_namespace(key))?),
            _ => {
                s.cx.forget_module(key);
                page(|p| p.modules.remove(key));
            }
        }
    }
    Ok(Report::ok())
}
