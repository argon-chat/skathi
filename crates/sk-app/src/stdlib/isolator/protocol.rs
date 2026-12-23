use super::*;
use redjs::{capi, glue};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) struct WeakCallable {
    group: G,
    weak: G,
    leases: Arc<AtomicUsize>,
}

impl Drop for WeakCallable {
    fn drop(&mut self) {
        unsafe { capi::JSWeakRelease(self.group, self.weak) }
    }
}

#[derive(Clone)]
pub(super) enum Operation {
    Host(String, String),
    Invoke(u64),
    Complete(u64, bool),
}

pub(super) enum Response {
    Call,
    Read,
    Import(String),
    Resolve(String),
}

struct NativeFunction {
    isolate: u64,
    name: String,
    op: Operation,
    release: Option<(Arc<dyn Backend>, bool, Arc<Budget>, Arc<AtomicUsize>)>,
}

impl Drop for NativeFunction {
    fn drop(&mut self) {
        if let (Some((backend, to_app, budget, leases)), Operation::Invoke(handle)) =
            (&self.release, &self.op)
        {
            if backend.exit().is_none() {
                backend.send(
                    *to_app,
                    Envelope {
                        frame: Frame::Release(*handle, leases.load(Ordering::Acquire)),
                        charge: Charge::new(budget),
                    },
                );
            }
        }
    }
}

fn function_class() -> redjs::capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| unsafe { make_host_class::<NativeFunction>("IsolateFunction") as usize })
        as _
}

pub(crate) unsafe fn callback_identity(g: G, f: u64) -> Option<(u64, u64)> {
    unsafe {
        let data =
            host_data::<NativeFunction>(g, function_class(), slot_get(g, f, "isolate.function"))?;
        if let Operation::Invoke(handle) = data.op {
            Some((data.isolate, handle))
        } else {
            None
        }
    }
}

pub(super) unsafe fn function(g: G, e: &Endpoint, name: &str, op: Operation) -> u64 {
    unsafe {
        let handle = match op {
            Operation::Invoke(id) => Some(id),
            _ => None,
        };
        if let Some(id) = handle {
            if let Some(cached) = e.proxies.borrow().get(&id) {
                let object = capi::JSWeakGetObject(cached.weak);
                if !object.is_null() {
                    cached.leases.fetch_add(1, Ordering::Relaxed);
                    return object as u64;
                }
            }
        }
        let leases = handle.map(|_| Arc::new(AtomicUsize::new(1)));
        let release = leases
            .as_ref()
            .map(|n| (e.backend.clone(), !e.app, e.budget.clone(), n.clone()));
        let data = NativeFunction {
            isolate: e.id,
            name: e.name.clone(),
            op,
            release,
        };
        let f = make_fn(g, name, 0, dispatch_function);
        slot_set(
            g,
            f,
            "isolate.function",
            host_create(g, function_class(), NULL, data),
        );
        if let Some((id, leases)) = handle.zip(leases) {
            let group = capi::JSContextGetGroup(g);
            let weak = capi::JSWeakCreate(group, f as _);
            let mut proxies = e.proxies.borrow_mut();
            if proxies.len() >= HANDLE_LIMIT {
                proxies.retain(|_, entry| !capi::JSWeakGetObject(entry.weak).is_null());
            }
            proxies.insert(
                id,
                WeakCallable {
                    group,
                    weak,
                    leases,
                },
            );
        }
        f
    }
}

std_fn!(fn dispatch_function(g, args) {
    let data = slot_get(g, args.callee().0, "isolate.function");
    let Some(data) = host_data::<NativeFunction>(g, function_class(), data) else {
        return type_error(g, "Invalid isolate function");
    };
    let (id, name, op) = (data.isolate, data.name.clone(), data.op.clone());
    let Some(e) = endpoint_in(g, id) else {
        if matches!(op, Operation::Complete(..)) {
            return Ok(UNDEF);
        }
        return Ok(host::rejected_with(
            g,
            binding::error(g, id, &name, "terminated", "The isolate has terminated"),
        ));
    };
    match op {
        Operation::Complete(id, rejected) => {
            let response = e.responses.borrow_mut().remove(&id);
            if let Some((kind, _charge)) = response {
                respond(
                    g,
                    &e,
                    id,
                    kind,
                    if rejected {
                        Err(args.arg(0).0)
                    } else {
                        Ok(args.arg(0).0)
                    },
                );
            }
            Ok(UNDEF)
        }
        Operation::Invoke(_) | Operation::Host(_, _) => {
            let values: Vec<_> = (0..args.argc()).map(|i| args.arg(i).0).collect();
            Ok(request_call(g, &e, &values, move |id, packet| match op {
                Operation::Invoke(h) => Frame::Invoke(id, h, packet),
                Operation::Host(ns, method) => Frame::HostCall(id, ns, method, packet),
                Operation::Complete(..) => unreachable!(),
            }))
        }
    }
});

pub(super) fn module_source(names: &[String]) -> String {
    let mut source = String::new();
    for (i, name) in names.iter().enumerate() {
        let key = serde_json::to_string(name).expect("a string serializes");
        source.push_str(&format!(
            "const f{i}=import.meta[{key}];export {{f{i} as {key}}};\n"
        ));
    }
    source
}

pub(super) unsafe fn request_call(
    g: G,
    e: &Endpoint,
    values: &[u64],
    frame: impl FnOnce(u64, Packet) -> Frame,
) -> u64 {
    unsafe {
        e.build_request(g, |id| {
            let (packet, charge) = pack(g, e, values, true, None)?;
            Ok((frame(id, packet), charge))
        })
    }
}

pub(super) unsafe fn pack(
    g: G,
    e: &Endpoint,
    values: &[u64],
    handles: bool,
    transfer: Option<&[u64]>,
) -> Result<(Packet, Charge), u64> {
    unsafe {
        let array = Root::new(g, new_array(g));
        let arr = array.v;
        let mut outgoing = Vec::new();
        for (i, &v) in values.iter().enumerate() {
            if handles && kind(g, v) == KIND_FUNCTION {
                outgoing.push((i as u32, Root::new(g, v)));
                glue::rjs_define_index(g, arr, i as u32, UNDEF);
            } else {
                glue::rjs_define_index(g, arr, i as u32, v);
            }
        }
        if let Some(list) = transfer.filter(|_| e.app) {
            let mut charge = Charge::new(&e.budget);
            let mut full = false;
            let clone = redjs::webapi::serialize::serialize_isolate(g, arr, list, &mut |n| {
                full = !charge.grow(e.backend.message_bytes(n, list.len()));
                !full
            });
            if full {
                return Err(binding::error(g, e.id, &e.name, "busy",
                    "The message exceeds the isolate's remaining byte budget. Wait for queued messages to be delivered or send less data."));
            }
            return Ok((
                Packet {
                    clone: clone?,
                    handles: Vec::new(),
                },
                charge,
            ));
        }
        let mut charge = e
            .charge(size_of::<Frame>() + outgoing.len() * size_of::<(u32, u64)>())
            .ok_or_else(|| {
                binding::error(
                    g,
                    e.id,
                    &e.name,
                    "memory",
                    "The isolate's byte budget was exceeded",
                )
            })?;
        let clone = e
            .backend
            .encode(g, arr, transfer.unwrap_or_default(), &mut charge)
            .map_err(|exc| {
                if e.app && e.backend.exit() == Some(Exit::Memory) {
                    binding::error(
                        g,
                        e.id,
                        &e.name,
                        "memory",
                        "The isolate's byte budget was exceeded",
                    )
                } else {
                    exc
                }
            })?;
        let mut handles = Vec::new();
        if outgoing.is_empty() {
            return Ok((Packet { clone, handles }, charge));
        }
        let mut callbacks = e.callbacks.borrow_mut();
        let mut ids: HashMap<_, _> = callbacks.iter().map(|(id, (r, _))| (r.v, *id)).collect();
        for (_, root) in &outgoing {
            ids.entry(root.v).or_insert_with(|| e.token());
        }
        if ids.len() > HANDLE_LIMIT {
            return Err(error_value(
                g,
                2,
                "The isolate has 4096 live callbacks in this direction",
            ));
        }
        for (i, root) in outgoing {
            let id = ids[&root.v];
            callbacks.entry(id).or_insert_with(|| (root, 0)).1 += 1;
            handles.push((i, id));
        }
        Ok((Packet { clone, handles }, charge))
    }
}

struct Arguments {
    _array: Root,
    values: Vec<u64>,
}

impl std::ops::Deref for Arguments {
    type Target = [u64];
    fn deref(&self) -> &[u64] {
        &self.values
    }
}

unsafe fn unpack(g: G, e: &Endpoint, packet: Packet) -> Result<Arguments, u64> {
    unsafe {
        let arr = e.backend.decode(g, packet.clone)?;
        let array = Root::new(g, arr);
        let n = array_len(g, arr);
        for (i, handle) in packet.handles {
            if i >= n {
                e.backend.terminate(Exit::Crashed);
                return Err(error_value(g, 0, "Invalid callback position"));
            }
            glue::rjs_define_index(
                g,
                arr,
                i,
                function(g, e, "callback", Operation::Invoke(handle)),
            );
        }
        Ok(Arguments {
            _array: array,
            values: (0..n).map(|i| get_i(g, arr, i)).collect(),
        })
    }
}

unsafe fn thrown(g: G, exc: u64, stack: bool) -> transport::Thrown {
    unsafe {
        let field = |key| {
            let v = if is_cell(exc) {
                get(g, exc, key)
            } else {
                UNDEF
            };
            (kind(g, v) == KIND_STRING)
                .then(|| read_string(g, v))
                .flatten()
        };
        transport::Thrown {
            name: field("name").unwrap_or_else(|| "Error".into()),
            message: field("message")
                .or_else(|| host::string_arg(g, exc))
                .unwrap_or_else(|| "An exception was thrown".into()),
            stack: if stack {
                field("stack").unwrap_or_default()
            } else {
                String::new()
            },
        }
    }
}

unsafe fn error_clone(g: G, err: transport::Thrown) -> u64 {
    unsafe {
        let v = error_value(g, 0, &err.message);
        define(g, v, "name", js_string(g, &err.name), 2);
        define(g, v, "stack", js_string(g, &err.stack), 2);
        v
    }
}

unsafe fn respond(g: G, e: &Endpoint, id: u64, response: Response, value: Result<u64, u64>) {
    unsafe {
        // The worker reports the exit reason after unwinding. A cloned exception can reach
        // the app first, while the host is still waiting for the worker or its partition.
        if let Err(exc) = value
            && !e.app
            && !e.backend.shares_thread()
            && (redjs::agent::is_termination(g, exc) || redjs::agent::exceeded_heap_limit(g))
        {
            return;
        }
        let bytes;
        let frame = match (response, value) {
            (Response::Resolve(key), result) => {
                let result = result
                    .map_err(|err| thrown(g, err, false).message)
                    .and_then(|v| {
                        binding::source(g, v, &key).map_err(|why| thrown(g, why, false).message)
                    })
                    .map_err(|why| format!("Cannot resolve {key}: {why}"));
                bytes = result
                    .as_ref()
                    .map(|s| s.url.len() + s.text.len())
                    .unwrap_or_else(|s| s.len());
                Frame::Resolved(id, result)
            }
            (Response::Import(key), Ok(_)) => {
                let c = Context::from_raw(g);
                let namespace = match c.module_namespace(&key) {
                    Ok(v) => v.0,
                    Err(err) => {
                        respond(g, e, id, Response::Import(key), Err(engine_error(&c, err)));
                        return;
                    }
                };
                let names = match binding::keys_of(g, namespace) {
                    Ok(names) => names,
                    Err(exc) => {
                        respond(g, e, id, Response::Import(key), Err(exc));
                        return;
                    }
                };
                bytes = key.len() + names.iter().map(String::len).sum::<usize>();
                if let Local::Plugin(p) = &mut *e.local.borrow_mut() {
                    p.imports.insert(key.clone(), Root::new(g, namespace));
                }
                Frame::Settled(id, Answer::Module(key, names))
            }
            (Response::Import(key), Err(exc)) => {
                let message = format!("Cannot import {key}: {}", thrown(g, exc, false).message);
                bytes = message.len();
                Frame::Settled(id, Answer::ModuleError(message))
            }
            (_, Err(exc)) => {
                let err = thrown(g, exc, !e.app);
                bytes = err.name.len() + err.message.len() + err.stack.len();
                Frame::Settled(id, Answer::Error(err))
            }
            (kind, Ok(v)) => match pack(g, e, &[v], matches!(kind, Response::Call), None) {
                Ok((packet, charge)) => {
                    e.send(Frame::Settled(id, Answer::Value(packet)), charge);
                    return;
                }
                Err(exc) => {
                    respond(g, e, id, Response::Read, Err(exc));
                    return;
                }
            },
        };
        if let Some(charge) = e.charge(bytes) {
            e.send(frame, charge);
        }
    }
}

fn engine_error(c: &Context, e: redjs::api::Error) -> u64 {
    match e {
        redjs::api::Error::Exception(v) => v.0,
        other => c.error(0, &other.to_string()).0,
    }
}

unsafe fn await_response(
    g: G,
    e: &Endpoint,
    id: u64,
    kind: Response,
    charge: Charge,
    result: Result<u64, u64>,
) {
    unsafe {
        match result {
            Err(exc) => respond(g, e, id, kind, Err(exc)),
            Ok(value) => {
                e.responses.borrow_mut().insert(id, (kind, charge));
                let yes = function(g, e, "fulfilled", Operation::Complete(id, false));
                let no = function(g, e, "rejected", Operation::Complete(id, true));
                glue::rjs_promise_chain(g, value, yes, no);
            }
        }
    }
}

unsafe fn exported(g: G, e: &Endpoint, key: &str, name: &str) -> Result<u64, u64> {
    unsafe {
        let namespace = match &*e.local.borrow() {
            Local::Plugin(p) => p.imports.get(key).map(|root| root.v),
            _ => None,
        }
        .ok_or_else(|| error_value(g, 0, "Unknown isolate module"))?;
        let c = Context::from_raw(g);
        c.get(Value(namespace), &c.atom(name))
            .map(|v| v.0)
            .map_err(|err| engine_error(&c, err))
    }
}

pub(super) unsafe fn deliver(g: G, e: &Endpoint, env: Envelope) {
    unsafe {
        let c = Context::from_raw(g);
        let Envelope { frame, charge } = env;
        match frame {
            Frame::Ready if e.backend.accepts_inbound() => binding::ready(g, e),
            Frame::Ready => {}
            Frame::Exit(why) => binding::finish(g, e, why, None),
            Frame::Failed(why) => binding::finish(g, e, Exit::Crashed, Some(why)),
            ref frame
                if !e.backend.accepts_inbound()
                    && (e.backend.revoked()
                        || !e.app
                        || !matches!(
                            frame,
                            Frame::Message(_) | Frame::Console(..) | Frame::Uncaught(_)
                        )) => {}
            Frame::Define(key, src) => {
                if let Local::Plugin(p) = &mut *e.local.borrow_mut() {
                    p.sources.insert(key, (src, charge));
                }
            }
            Frame::Import(id, key) => {
                let result = c
                    .load_module(&key)
                    .map(|v| v.0)
                    .map_err(|err| engine_error(&c, err));
                await_response(g, e, id, Response::Import(key), charge, result);
            }
            Frame::Evaluate(id, src) => {
                let result = c
                    .eval_named(&src.text, &src.url)
                    .map(|v| v.0)
                    .map_err(|err| engine_error(&c, err));
                await_response(g, e, id, Response::Read, charge, result);
            }
            Frame::Get(id, key, name) => {
                respond(g, e, id, Response::Read, exported(g, e, &key, &name))
            }
            Frame::Call(id, key, name, args) => {
                let ans = unpack(g, e, args)
                    .and_then(|a| call(g, exported(g, e, &key, &name)?, UNDEF, &a));
                await_response(g, e, id, Response::Call, charge, ans);
            }
            Frame::Invoke(id, handle, args) => {
                let f = e.callbacks.borrow().get(&handle).map(|(r, _)| r.v);
                let ans = unpack(g, e, args).and_then(|a| {
                    call(
                        g,
                        f.ok_or_else(|| error_value(g, 0, "The callback has been released"))?,
                        UNDEF,
                        &a,
                    )
                });
                await_response(g, e, id, Response::Call, charge, ans);
            }
            Frame::Release(id, leases) => {
                let mut callbacks = e.callbacks.borrow_mut();
                if let Some((_, count)) = callbacks.get_mut(&id) {
                    *count -= leases;
                    if *count == 0 {
                        callbacks.remove(&id);
                    }
                }
            }
            Frame::HostCall(id, ns, name, args) => {
                let ans = unpack(g, e, args).and_then(|a| {
                    if let Some(module) = ns.strip_prefix("native:") {
                        if !matches!(&*e.local.borrow(), Local::App(app) if app.modules.contains(&ns)) {
                            return Err(error_value(g,0,&format!("The isolate has no grant for {ns}")));
                        }
                        let caller = crate::embed::Caller::Isolate {
                            id: e.id,
                            name: e.name.clone(),
                        };
                        return crate::embed::call_from_isolate(
                            &c,
                            caller,
                            module,
                            &name,
                            &a.iter().copied().map(Value).collect::<Vec<_>>(),
                        )
                        .map(|v| v.0)
                        .map_err(|err| engine_error(&c, err));
                    }
                    let f = match &*e.local.borrow() {
                        Local::App(app) => app.expose.get(&(ns, name)).map(|v| v.v),
                        _ => None,
                    }
                    .ok_or_else(|| error_value(g, 0, "Unknown host export"))?;
                    call(g, f, UNDEF, &a)
                });
                await_response(g, e, id, Response::Call, charge, ans);
            }
            Frame::Resolve(id, key, from) => {
                let f = match &*e.local.borrow() {
                    Local::App(app) => app.resolver.as_ref().map(|r| r.v),
                    _ => None,
                };
                let ans = f
                    .ok_or_else(|| error_value(g, 0, "No module resolver was provided"))
                    .and_then(|f| call(g, f, UNDEF, &[js_string(g, &key), js_string(g, &from)]));
                await_response(g, e, id, Response::Resolve(key), charge, ans);
            }
            Frame::Resolved(id, src) => {
                let req = match &mut *e.local.borrow_mut() {
                    Local::Plugin(p) => p.fetches.remove(&id).map(|(registry, req, _)| {
                        let mut result = src;
                        if let Ok(source) = &result {
                            let (url, retained) =
                                p.registry.get_mut(&registry).expect("registered fetch");
                            if retained.add(source.url.len() + source.text.len()) {
                                *url = Some(source.url.clone());
                            } else {
                                e.backend.terminate(Exit::Memory);
                                result = Err("The isolate's byte budget was exceeded".into());
                            }
                        }
                        (req, result)
                    }),
                    _ => None,
                };
                if let Some((req, src)) = req {
                    match src {
                        Ok(src) => req.source(&src.text, &src.url),
                        Err(err) => req.reject(&err),
                    }
                } else {
                    e.backend.terminate(Exit::Crashed);
                }
            }
            Frame::Memory(id) => {
                let m = c.heap_usage();
                e.send(
                    Frame::Settled(id, Answer::Memory(m.size, m.capacity, m.extra_memory)),
                    charge,
                );
            }
            Frame::Heap(_id) => {
                #[cfg(sk_devtools)]
                super::capture_heap(g, e, _id, charge);
            }
            Frame::ForgetHeap => c.clear_heap_snapshots(),
            Frame::Settled(id, answer) => {
                #[cfg(sk_devtools)]
                {
                    let inspection = e.inspections.borrow_mut().remove(&id);
                    if let Some((Inspection::Heap(request), _charge)) = inspection {
                        match answer {
                            Answer::Heap(micros, packed) => {
                                request.finish(Duration::from_micros(micros), Ok(packed))
                            }
                            Answer::Error(e) => request.finish(Duration::ZERO, Err(e.message)),
                            _ => {}
                        }
                        return;
                    }
                    if let Some((Inspection::Evaluation(call), _charge)) = inspection {
                        match answer {
                            Answer::Value(packet) => call.settled(
                                &c,
                                unpack(g, e, packet).map(|a| a.first().copied().unwrap_or(UNDEF)),
                            ),
                            Answer::Error(err) => call.settled(&c, Err(error_clone(g, err))),
                            _ => {}
                        }
                        return;
                    }
                }
                let Some((s, _pending_charge)) = e.pending.borrow_mut().remove(&id) else {
                    e.backend.terminate(Exit::Crashed);
                    return;
                };
                let result = match answer {
                    Answer::Value(v) => {
                        unpack(g, e, v).map(|a| a.first().copied().unwrap_or(UNDEF))
                    }
                    Answer::Module(key, names) => Ok(binding::module(g, e, key, names)),
                    Answer::Memory(size, cap, external) => {
                        let object = new_object(g, UNDEF);
                        for (k, v) in [
                            ("heapSize", size),
                            ("heapCapacity", cap),
                            ("external", external),
                        ] {
                            define(g, object, k, enc_f64(v as f64), 0);
                        }
                        if let Some(bytes) = e.backend.resident() {
                            define(g, object, "process", enc_f64(bytes as f64), 0);
                        }
                        define(g, object, "shared", enc_f64(shared::mapped(e) as f64), 0);
                        Ok(object)
                    }
                    Answer::Heap(..) => return,
                    Answer::Error(err) => Err(error_clone(g, err)),
                    Answer::ModuleError(msg) => {
                        Err(binding::error(g, e.id, &e.name, "module", &msg))
                    }
                };
                s.settle(g, result);
            }
            Frame::Message(packet) => match unpack(g, e, packet) {
                Ok(args) => binding::event(g, e, "message", args.first().copied().unwrap_or(UNDEF)),
                Err(_) => binding::event(g, e, "messageerror", UNDEF),
            },
            Frame::Uncaught(err) => binding::event(g, e, "error", error_clone(g, err)),
            frame @ (Frame::SlotAcquire(..)
            | Frame::SlotReceive(..)
            | Frame::SlotCancel(..)
            | Frame::SlotSend(..)
            | Frame::SlotRelease(..)
            | Frame::SlotDecline(..)
            | Frame::SlotLease(..)
            | Frame::PoolClose(_)) => shared::deliver(g, e, frame),
            Frame::Network(_line) => {
                #[cfg(sk_devtools)]
                crate::devtools::isolate_event(e.id, &_line);
            }
            Frame::Console(level, line) => {
                #[cfg(sk_devtools)]
                sk_tree::log::record_line(sk_tree::log::Line {
                    source: format!("isolate:{}", e.id),
                    kind: match level {
                        2 => "warn",
                        3 => "error",
                        _ => "log",
                    },
                    text: line.clone(),
                    ..Default::default()
                });
                let name = e.name.escape_debug();
                let line = line.escape_debug();
                let line = format!("[isolate {name}] {line}");
                if let Some(hook) = redjs::webapi::console_hook() {
                    hook(
                        match level {
                            2 => "warn",
                            3 => "error",
                            _ => "log",
                        },
                        &line,
                    );
                }
                if level >= 2 {
                    eprintln!("{line}");
                } else {
                    println!("{line}");
                }
            }
        }
    }
}

/// Tells the app's devtools what an isolate's network does, from any thread.
#[cfg(sk_devtools)]
pub(crate) struct NetworkReporter {
    backend: Arc<dyn Backend>,
    budget: Arc<Budget>,
}

#[cfg(sk_devtools)]
impl NetworkReporter {
    /// For the isolate whose context is `g`, on its thread.
    pub(crate) fn of(g: G) -> Option<Self> {
        current(g).map(|e| Self {
            backend: e.backend.clone(),
            budget: e.budget.clone(),
        })
    }

    pub(crate) fn send(&self, line: String) {
        // Watching an isolate must not be what ends it: all that sending accounts for is charged here,
        // where a full budget only loses the report.
        let mut charge = Charge::new(&self.budget);
        if self.budget.free() > line.len() * 2 && charge.add(size_of::<Frame>() + line.len()) {
            let frame = Frame::Network(line);
            self.backend.send(true, Envelope { frame, charge });
        }
    }
}

std_fn!(pub(super) fn print(g, args) {
    let Some(e) = current(g) else {
        return Ok(UNDEF);
    };
    let level = args.arg(0).as_number().unwrap_or(1.0) as u8;
    let line = read_string(g, args.arg(1).0).unwrap_or_default();
    let line = {
        let mut local = e.local.borrow_mut();
        let Local::Plugin(p) = &mut *local else { return Ok(UNDEF) };
        let Some(line) = p.console.accept(line, Instant::now()) else { return Ok(UNDEF) };
        line
    };
    if let Some(charge) = e.charge(line.len()) {
        e.send(Frame::Console(level, line), charge);
    }
    Ok(UNDEF)
});

pub(super) unsafe fn uncaught(g: G, exc: u64) {
    unsafe {
        if let Some(e) = current(g) {
            let err = thrown(g, exc, true);
            if let Some(charge) = e.charge(err.message.len() + err.name.len() + err.stack.len()) {
                e.send(Frame::Uncaught(err), charge);
            }
        }
    }
}
