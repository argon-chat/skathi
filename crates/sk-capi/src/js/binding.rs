use super::{enter, next_id, op, page, run, Context, Local, Report, Request, Scope, Value, PAGE};
use redjs::api::HostArgs;
use redjs::webapi::util::{self, host_create, host_data, ClassSpec};
use redjs::{capi, glue};
use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{mpsc, OnceLock};

type Invoke = unsafe extern "C" fn(*mut c_void, u64, Local, *const Local, usize, *mut Local) -> i32;

#[repr(C)]
struct Binding {
    user: *mut c_void,
    invoke: Option<Invoke>,
    release: Option<unsafe extern "C" fn(*mut c_void)>,
    brand: u64,
}

impl Drop for Binding {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            // SAFETY: the owner transfers exactly one user registration to the VM thread.
            unsafe { release(self.user) };
        }
    }
}

struct Ticket {
    id: u64,
    queue: mpsc::Sender<u64>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // JSC may finalize on a GC thread. Only the VM thread consumes registrations.
        let _ = self.queue.send(self.id);
    }
}

fn class() -> capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    // SAFETY: only Ticket values are ever put into this process-lifetime class.
    *CLASS.get_or_init(|| unsafe { util::make_host_class::<Ticket>("SkathiBinding") as usize }) as _
}

pub(super) struct Registry {
    slot: *mut c_void,
    global: *mut c_void,
    entries: HashMap<u64, Binding>,
    sender: mpsc::Sender<u64>,
    receiver: mpsc::Receiver<u64>,
}

impl Registry {
    pub(super) fn new(global: *mut c_void) -> Self {
        let (sender, receiver) = mpsc::channel();
        // SAFETY: the key is private to the live context and is used only on its thread.
        let slot = unsafe { util::atom_priv(global, "skathi.binding") };
        Self {
            global,
            slot,
            entries: HashMap::new(),
            sender,
            receiver,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        // SAFETY: the registry is released on its global's VM thread before teardown.
        unsafe { glue::rjs_atom_free(self.global, self.slot) }
    }
}

pub(super) fn collect() {
    while let Some(entry) = page(|p| {
        let registry = &mut p.bindings;
        registry
            .receiver
            .try_recv()
            .ok()
            .map(|id| registry.entries.remove(&id))
    }) {
        drop(entry);
    }
}

fn ticket(g: *mut c_void, object: u64) -> Option<u64> {
    // SAFETY: the class check selects only our Ticket objects. Copy the ID before any reentry.
    unsafe { host_data::<Ticket>(g, class(), object) }.map(|t| t.id)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_js_bind(token: u64, request: *mut Request, binding: Binding) -> Report {
    run(token, |s| {
        if binding.release.is_none() {
            return Err("Supply a release callback for the managed binding".into());
        }
        collect();
        // SAFETY: the caller lends one initialized request for registration.
        let req = unsafe { request.as_mut() }.ok_or("Pass a registration request")?;
        let id = next_id();
        let g = s.cx.raw();
        let (slot, queue) = page(|p| (p.bindings.slot, p.bindings.sender.clone()));
        let ticket = Ticket { id, queue };
        let value = if binding.invoke.is_none() {
            let proto = s.get(req.x)?;
            if binding.brand == 0 || !proto.is_cell() {
                return Err("Supply a prototype and a class brand".into());
            }
            // SAFETY: proto is live until the scope ends and the host object owns the ticket.
            unsafe { host_create(g, class(), proto.0, ticket) }
        } else {
            // SAFETY: the caller lends a UTF-8 name for registration.
            let name = unsafe { req.text.text() }?;
            // SAFETY: the two callbacks use the JSC host ABI and retrieve only our own hidden slot.
            unsafe {
                let function = if req.op == 0 {
                    util::make_fn(g, name, req.kind, dispatch)
                } else {
                    let class = util::define_class_unpublished(
                        g,
                        &ClassSpec {
                            name,
                            arity: req.kind,
                            construct: Some(dispatch),
                            parent_proto: 0,
                            methods: &[],
                            getters: &[],
                            accessors: &[],
                        },
                    );
                    s.cx.unprotect(Value(class.proto));
                    s.cx.unprotect(Value(class.ctor));
                    class.ctor
                };
                let data = host_create(g, class(), util::NULL, ticket);
                if glue::rjs_define(g, function, slot, data, 7) != 0 {
                    return Err("Cannot attach the managed function".into());
                }
                function
            }
        };
        req.x = s.keep(Value(value));
        page(|p| p.bindings.entries.insert(id, binding));
        Ok(Report::ok())
    })
}

pub(super) fn operation(s: &Scope<'_>, req: &mut Request) -> Result<Report, Report> {
    let g = s.cx.raw();
    let object = s.get(req.x)?;
    if req.op == op::ACCESSOR {
        // SAFETY: the request borrows the property name and all values until return.
        let name = unsafe { req.text.text() }?;
        let get = s.get(req.y)?;
        let set = s.get(req.z)?;
        if s.cx.kind(get) != 9 || (!set.is_undefined() && s.cx.kind(set) != 9) {
            return Err("The JavaScript accessor needs callable functions".into());
        }
        // SAFETY: use an atom and functions from the same VM, releasing the atom immediately.
        unsafe {
            let atom = util::atom(g, name);
            let result = glue::rjs_define_accessor(g, object.0, atom, get.0, set.0, 2);
            glue::rjs_atom_free(g, atom);
            if result != 0 {
                return Err("Cannot define this JavaScript accessor".into());
            }
        }
        return Ok(Report::ok());
    }
    let id = ticket(g, object.0).ok_or("Invalid JavaScript receiver")?;
    let user = page(|p| {
        p.bindings
            .entries
            .get(&id)
            .filter(|b| b.invoke.is_none() && b.brand == req.reference)
            .map(|b| b.user)
    })
    .ok_or("The JavaScript receiver has the wrong class or is closed")?;
    if req.op == op::CLOSE {
        drop(page(|p| p.bindings.entries.remove(&id)));
    } else {
        req.reference = user as u64;
    }
    Ok(Report::ok())
}

#[redjs::host_fn]
unsafe fn dispatch(g: *mut c_void, frame: *mut c_void) -> u64 {
    // SAFETY: JSC lends both the active global and its call frame for this synchronous invocation.
    let cx = unsafe { Context::from_raw(g) };
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: HostArgs never leaves this callback.
        let args = unsafe { HostArgs::new(frame) };
        let Some((generation, slot)) = PAGE.with_borrow(|p| {
            p.as_ref()
                .filter(|p| p.global == g)
                .map(|p| (p.generation, p.bindings.slot))
        }) else {
            return Err(cx.error(1, "The managed JavaScript page has closed"));
        };
        // SAFETY: JSC provides the callee and the key is private to the active managed page.
        let data = unsafe { glue::rjs_private_slot(g, args.callee().0, slot) };
        let binding = ticket(g, data).and_then(|id| {
            page(|p| {
                p.bindings
                    .entries
                    .get(&id)
                    .and_then(|b| b.invoke.map(|invoke| (b.user, invoke)))
            })
        });
        let Some((user, invoke)) = binding else {
            return Err(cx.error(1, "The managed function is no longer available"));
        };
        enter(&cx, generation, |s| {
            let receiver = s.keep(args.this());
            let count = args.argc() as usize;
            let mut stack = [Local::default(); 8];
            let mut spill;
            let arguments = if count <= stack.len() {
                &mut stack[..count]
            } else {
                spill = vec![Local::default(); count];
                &mut spill
            };
            for (index, out) in arguments.iter_mut().enumerate() {
                *out = s.keep(args.arg(index as u32));
            }
            let mut result = Local::default();
            // SAFETY: the callee roots its ticket throughout the call. Nested JS calls use a fresh scope.
            let code =
                unsafe { invoke(user, s.id, receiver, arguments.as_ptr(), count, &mut result) };
            let value = s
                .local(result)
                .ok_or_else(|| cx.error(0, "Invalid managed JavaScript result"))?;
            if code == 0 {
                Ok(value)
            } else {
                Err(value)
            }
        })
    }));
    match result {
        Ok(Ok(value)) => value.0,
        Ok(Err(error)) => {
            cx.throw(error);
            util::UNDEF
        }
        Err(_) => {
            cx.throw(cx.error(0, "The JavaScript callback panicked"));
            util::UNDEF
        }
    }
}
