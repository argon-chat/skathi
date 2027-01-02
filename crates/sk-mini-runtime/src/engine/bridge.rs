#![allow(non_snake_case, unsafe_op_in_unsafe_fn)]
use super::*;
use redjs::{ffi, glue, trim};
use rustc_hash::FxHashMap;
use std::ffi::c_void;
use std::rc::Rc;
type G = *mut c_void;
pub(super) mod buffers;
mod classes;
mod json;
mod lifetime;
mod native_aot;
pub(super) mod output;
mod platform;
mod script;
mod termination;
pub use script::script_runtime;
mod promises;
mod props;
mod proxy;
mod rows;
mod values;

// redjs sees aligned, non-number cell bits. Shared native queues can drain
// another live VM's work, so the high bits distinguish their handle spaces.
const HANDLE_BITS: u32 = 28;
const INLINE_ARGS: usize = 8;
const HANDLE_MASK: u64 = (1 << HANDLE_BITS) - 1;
const CONTEXT_SLOTS: usize = 1 << (47 - HANDLE_BITS);
const _: () = assert!((atoms::END - BASE) << 4 <= HANDLE_MASK);
thread_local! {
    static ACTIVE: std::cell::Cell<(G, *mut Vm)> =
        const { std::cell::Cell::new((std::ptr::null_mut(), std::ptr::null_mut())) };
}

#[derive(Default)]
pub(super) struct Bridge {
    context: G,
    script: Option<redjs::webapi::worker::ScriptKind>,
    worker_global: Option<u64>,
    termination: std::sync::Arc<termination::Signal>,
    serial: usize,
    pub(super) buffers: buffers::Buffers,
    resources: Option<std::sync::Arc<redjs::webapi::isolate::ResourceBytes>>,
    pub(super) classes: classes::Classes,

    pub(super) strings: FxHashMap<V, Box<[u16]>>,
    weak: lifetime::WeakState,
    pub(super) side: FxHashMap<V, Object>,
    async_iterator: V,
    pub(super) weak_refs: FxHashMap<V, V>,
    pub(super) gc_count: u64,
    pub(super) installing: bool,
    pub(super) calls: usize,
}

impl Bridge {
    pub(super) fn resource_bytes(&self) -> u64 {
        use redjs::webapi::isolate::ByteBudget;
        self.resources.as_ref().map_or(0, |r| r.held_bytes() as u64)
    }
}

#[derive(Default)]
#[must_use]
pub(super) struct Finalizers {
    classes: Vec<classes::Instance>,
    buffers: Vec<Rc<buffers::Bytes>>,
    weak: lifetime::WeakCallbacks,
}

impl Finalizers {
    pub(super) fn into_cleanup(self) -> Cleanup {
        Cleanup {
            classes: self.classes.into_iter(),
            buffers: self.buffers.into_iter(),
            weak: self.weak,
        }
    }

    pub(super) fn run(self) {
        self.into_cleanup().run_batch(usize::MAX);
    }

    fn is_empty(&self) -> bool {
        self.classes.is_empty() && self.buffers.is_empty() && self.weak.is_empty()
    }
}

#[derive(Default)]
#[must_use]
pub(super) struct Cleanup {
    classes: std::vec::IntoIter<classes::Instance>,
    buffers: std::vec::IntoIter<Rc<buffers::Bytes>>,
    weak: lifetime::WeakCallbacks,
}

impl Cleanup {
    pub(super) fn run_batch(&mut self, budget: usize) -> bool {
        for _ in 0..budget {
            if let Some(instance) = self.classes.next() {
                drop(instance);
            } else if let Some(buffer) = self.buffers.next() {
                drop(buffer);
            } else if !self.weak.run_one() {
                return true;
            }
        }
        self.classes.len() == 0 && self.buffers.len() == 0 && self.weak.is_empty()
    }
}

fn current(g: G) -> bool {
    !g.is_null() && ACTIVE.get().0 == g
}

fn handle_tag() -> u64 {
    ((ACTIVE.get().0 as usize % CONTEXT_SLOTS) as u64) << HANDLE_BITS
}

// SAFETY: only synchronous callbacks on the owner thread borrow the VM.
// Each entry refreshes its address before calling redjs.
unsafe fn vm<'a>(g: G) -> &'a mut Vm {
    assert!(
        current(g),
        "Mini context is closed or belongs to another thread"
    );
    let m = ACTIVE.get().1;
    assert!(!(*m).gc.in_gc, "Native callback during GC");
    &mut *m
}
fn enc(v: V) -> u64 {
    match v {
        U | ABS => 10,
        N => 2,
        F => 6,
        T => 7,
        _ if numeric(v) => redjs::webapi::util::enc_f64(f64::from_bits(v)),
        _ => handle_tag() | (((v - BASE) + 1) << 4),
    }
}
fn dec(bits: u64) -> V {
    match bits {
        0 | 10 => U,
        2 => N,
        6 => F,
        7 => T,
        _ => {
            if let Some(n) = redjs::webapi::util::dec_f64(bits) {
                num(n)
            } else {
                let local = bits ^ handle_tag();
                if local != 0 && local & 15 == 0 && local <= (atoms::END - BASE) << 4 {
                    BASE + (local >> 4) - 1
                } else {
                    U
                }
            }
        }
    }
}
unsafe fn slice<'a, T>(p: *const T, n: usize) -> &'a [T] {
    if n == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(p, n)
    }
}
unsafe fn result(m: &mut Vm, v: V, out: *mut u64) -> i32 {
    let failed = m.failed();
    let x = if failed { m.take_exception() } else { v };
    if !out.is_null() {
        *out = enc(x)
    }
    i32::from(failed)
}
impl Vm {
    pub(crate) fn red_ctx(&mut self) -> G {
        let g = self.bridge.context;
        ACTIVE.set((g, self));
        g
    }
    pub(super) fn red_install(&mut self) -> Result<(), String> {
        if !ACTIVE.get().0.is_null() {
            return Err("Use a single mini VM per thread".into());
        }
        self.bridge.context = self.bridge.weak.attach()?;
        let g = self.red_ctx();
        self.bridge.installing = true;
        // SAFETY: this new context is released through redjs on the owner thread.
        self.bridge.resources = Some(unsafe { redjs::webapi::isolate::track_resources(g) }?);
        let proto = self.object(None);
        let getter = self.native("TypedArray.prototype.buffer.get");
        let o = self.props_mut(proto).unwrap();
        o.getters.insert("buffer".into(), getter);
        o.attrs.insert("buffer".into(), 2);
        for name in [
            "Int8Array",
            "Uint8Array",
            "Uint8ClampedArray",
            "Int16Array",
            "Uint16Array",
            "Int32Array",
            "Uint32Array",
            "Float32Array",
            "Float64Array",
        ] {
            let p = self.native(&format!("{name}.prototype"));
            self.props_mut(p).unwrap().proto = Some(proto);
        }
        self.bridge.script = script::STARTING.get();
        if self.bridge.script.is_some() {
            self.simulated = false;
            // SAFETY: redjs installs the worker or worklet profile after context creation.
            unsafe { redjs::errors::install_rejection(g) };
            self.bridge.installing = false;
            return Ok(());
        }
        output::install();
        if self.simulated {
            redjs::web::test_time(Some(0.));
        }
        redjs_webgpu::register();
        // SAFETY: the VM owns g until release_native in Drop; all registries use the same key.
        let rc = unsafe {
            redjs::errors::install_rejection(g);
            let code = redjs::web::install(g);
            if code != 0 {
                code
            } else {
                redjs::webapi::install(g, "", "")
            }
        };
        self.bridge.installing = false;
        if rc != 0 || self.failed() {
            return Err(format!("redjs installation failed ({rc}): {:?}", self.err));
        }
        let global = self.global;
        let nav = self.get(global, "navigator");
        let clipboard = self.native("navigator.clipboard");
        self.define_data(nav, "clipboard", clipboard, 2);
        Ok(())
    }
    pub(super) fn red_pump(&mut self) {
        let g = self.red_ctx();
        self.gc.pumping = true;
        // SAFETY: all entry points into application code run on this thread.
        unsafe {
            redjs::web::pump(g, 15, std::ptr::null_mut());
        }
        self.drain_jobs();
        self.gc.pumping = false;
    }
    pub(super) fn red_pending(&self) -> bool {
        unsafe { redjs::web::mini_pending(self.bridge.context) }
    }
    pub(super) fn red_call(&mut self, fun: V, this: V, args: &[V], ctor: V, proc: usize) -> V {
        if proc == 0 {
            return self.fail("Invalid native call or constructor");
        }
        if self.depth >= 96 {
            return self.fail("Maximum native call depth exceeded");
        }
        let mut inline = [0; 6 + INLINE_ARGS];
        let mut overflow;
        let frame = if args.len() <= INLINE_ARGS {
            &mut inline[..6 + args.len()]
        } else {
            overflow = vec![0; 6 + args.len()];
            &mut overflow[..]
        };
        frame[3] = enc(fun);
        frame[4] = args.len() as u64 + 1;
        frame[5] = enc(if ctor == U { this } else { ctor });
        for (slot, &arg) in frame[6..].iter_mut().zip(args) {
            *slot = enc(arg);
        }
        self.depth += 1;
        self.bridge.calls += 1;
        // SAFETY: only redjs host_fn callbacks are installed here. Their
        // frame holds the callee, argument count and receiver at offsets 24, 32, 40.
        let r = unsafe {
            let f: redjs::webapi::util::HostFn = std::mem::transmute(proc);
            f(self.red_ctx(), frame.as_mut_ptr().cast())
        };
        self.depth -= 1;
        dec(r)
    }
    pub(super) fn red_sweep(&mut self, marked: &[bool], full: bool) -> Finalizers {
        self.red_ctx();
        self.bridge.gc_count += 1;
        let mut pending = Finalizers::default();
        self.bridge
            .classes
            .sweep(marked, (!full).then_some(&self.gc.retired), &mut pending);
        self.bridge.buffers.sweep(marked, &mut pending);
        self.bridge.strings.retain(|v, _| live(*v, marked));
        self.bridge.side.retain(|v, _| live(*v, marked));
        self.bridge
            .weak_refs
            .retain(|v, t| live(*v, marked) && live(*t, marked));
        self.bridge.weak.sweep(marked, full, &mut pending.weak);
        pending
    }
    pub fn red_globals(&self) {
        let Some(obj) = self.props(self.global) else {
            return;
        };
        let names = |o: &Object| {
            let mut keys: Vec<String> = o
                .fields
                .keys()
                .chain(o.getters.keys())
                .filter(|k| !k.starts_with('\0'))
                .cloned()
                .collect();
            keys.sort();
            keys.dedup();
            keys
        };
        let globals = names(obj);
        let mut members = BTreeMap::new();
        let mut statics = BTreeMap::new();
        for key in &globals {
            let Some(&v) = obj.fields.get(key) else {
                continue;
            };
            if let Some(o) = self.props(v) {
                statics.insert(key.clone(), names(o));
                if let Some(&proto) = o.fields.get("prototype")
                    && let Some(p) = self.props(proto)
                {
                    members.insert(key.clone(), names(p));
                }
            }
        }
        println!(
            "{}",
            serde_json::json!({"globals":globals,"members":members,"statics":statics,"bindings":self.heap.iter().filter(|x|matches!(x,Some(Cell::Host(..)))).count(),"nativeCalls":self.bridge.calls})
        );
    }
}
fn live(v: V, marked: &[bool]) -> bool {
    (atoms::ATOMS..atoms::END).contains(&v) || idx(v).is_some_and(|i| marked.get(i) == Some(&true))
}
impl Drop for Vm {
    fn drop(&mut self) {
        if !self.bridge.context.is_null() {
            self.bridge.termination.disarm();
            let g = self.red_ctx();
            self.finish_cleanup();
            self.gc.finalizing = true;
            // A callback can create another native resource before the context closes.
            loop {
                let mut pending = Finalizers::default();
                self.bridge.classes.sweep(&[], None, &mut pending);
                for instance in &pending.classes {
                    self.heap[instance.index()] = None;
                }
                self.bridge.buffers.sweep(&[], &mut pending);
                self.bridge.weak_refs.clear();
                self.bridge.weak.clear(&mut pending.weak);
                if pending.is_empty() {
                    break;
                }
                pending.run();
            }
            // SAFETY: audio finalizers queue graph removal. Drain it with all event
            // targets detached, while the context and its atom table are still valid.
            unsafe {
                trim::when::<{ trim::WEB_AUDIO.id }>(|| redjs::webapi::audio::pump(g));
                redjs::context::release_native(g);
            }
            lifetime::detach_pins(g);
            redjs::web::test_time(None);
            ACTIVE.set((std::ptr::null_mut(), std::ptr::null_mut()));
        }
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_layout(out: *mut ffi::RjsLayout) {
    *out = ffi::RjsLayout {
        abi_version: 1,
        cf_argc_offset: 32,
        cf_this_offset: 40,
        cf_args_offset: 48,
        cf_callee_offset: 24,
        reserved0: 0,
        tag_number: 0xfffe000000000000,
        double_encode_offset: 1 << 49,
        not_cell_mask: 0xfffe000000000002,
        value_undefined: 10,
        value_null: 2,
        value_true: 7,
        value_false: 6,
    };
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_function_create_full(
    g: G,
    name: *const u16,
    n: usize,
    arity: u32,
    call: G,
    ctor: G,
    out: *mut u64,
) -> i32 {
    let m = vm(g);
    let name = String::from_utf16_lossy(slice(name, n));
    let name = if m.bridge.installing {
        m.atoms.intern(name)
    } else {
        m.string(name)
    };
    let v = m.alloc(Cell::host(call as usize, ctor as usize, name, arity));
    result(m, v, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_function_create(
    g: G,
    name: *const u16,
    n: usize,
    arity: u32,
    call: G,
    out: *mut u64,
) -> i32 {
    rjs_function_create_full(g, name, n, arity, call, std::ptr::null_mut(), out)
}
unsafe fn invoke(g: G, f: u64, this: u64, args: *const u64, n: u32, out: *mut u64, ctor: V) -> i32 {
    if !current(g) {
        return glue::BAD_ARG;
    }
    let m = vm(g);
    let task = redjs::web::take_task_entry() && m.depth == 0;
    let xs = slice(args, n as usize)
        .iter()
        .copied()
        .map(dec)
        .collect::<Vec<_>>();
    let saved = std::mem::take(&mut m.pending);
    let base = m.gc.roots.len();
    let v = if task {
        m.gc.roots.extend(&saved);
        m.gc.roots.extend(&xs);
        m.gc.roots.extend([dec(f), dec(this), ctor]);
        m.dispatch_inner(dec(f), dec(this), &xs, ctor, true)
    } else {
        m.dispatch(dec(f), dec(this), &xs, ctor)
    };
    let status = result(m, v, out);
    m.gc.roots.truncate(base);
    m.pending = saved;
    status
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_call(
    g: G,
    f: u64,
    this: u64,
    args: *const u64,
    n: u32,
    out: *mut u64,
) -> i32 {
    invoke(g, f, this, args, n, out, U)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_construct(g: G, f: u64, args: *const u64, n: u32, out: *mut u64) -> i32 {
    invoke(g, f, 10, args, n, out, dec(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use redjs::capi::JSClassDefinition;
    use std::ptr::null_mut;

    mod backend;
    #[cfg(feature = "gc-profile")]
    mod native_bench;
    mod outstanding;

    struct Probe {
        g: G,
        class: G,
        weak: G,
        child: G,
        finalized: Vec<G>,
        detached: bool,
        released: usize,
        notified: usize,
        destroyed: usize,
    }

    unsafe extern "C" fn finalize(object: G) {
        // SAFETY: the test keeps the probe and class alive until both collections finish.
        unsafe {
            let data = classes::JSObjectGetPrivate(object);
            let Some(p) = data.cast::<Probe>().as_mut() else {
                return;
            };
            let m = vm(p.g);
            let v = dec(object as V);
            p.detached &= m.gc.finalizing
                && m.cell(v).is_none()
                && !m.bridge.classes.contains(v)
                && lifetime::JSWeakGetObject(p.weak).is_null();
            p.finalized.push(object);
            if p.child.is_null() {
                p.child = classes::JSObjectMake(p.g, p.class, data);
            }
            p.detached &= classes::JSObjectGetPrivate(object) == data;
        }
    }

    unsafe extern "C" fn release(_: G, data: G) {
        // SAFETY: the external byte and its callback context both outlive the VM.
        unsafe {
            let p = &mut *data.cast::<Probe>();
            p.released += 1;
            p.detached &= vm(p.g).gc.finalizing;
            lifetime::rjs_gc(p.g, 0);
        }
    }

    unsafe extern "C" fn collected(index: usize) {
        // SAFETY: the index is the probe address registered by this test.
        unsafe {
            let p = &mut *(index as *mut Probe);
            p.notified += 1;
            if p.notified == 1 {
                lifetime::rjs_on_collect(p.g, p.child as u64, index, collected);
            }
        }
    }

    unsafe extern "C" fn destroyed(_: G, data: G) {
        // SAFETY: the context is still open while the detached maps are destroyed.
        unsafe {
            let p = &mut *data.cast::<Probe>();
            p.destroyed += 1;
            if p.destroyed == 1 {
                lifetime::JSWeakObjectMapCreate(p.g, data, destroyed);
            }
        }
    }

    fn empty_vm() -> Vm {
        let program = serde_json::from_value(serde_json::json!({
            "funcs": {"0": {"offset": 0, "slots": 1, "maps": [[]], "params": [], "name": "empty"}},
            "entry": 0, "vars": [], "imports": [], "constants": [],
        }))
        .unwrap();
        #[cfg(target_arch = "x86_64")]
        let code = [0x31, 0xc0, 0xc3];
        #[cfg(target_arch = "aarch64")]
        let code = [0, 0, 0x80, 0xd2, 0xc0, 3, 0x5f, 0xd6];
        // SAFETY: the test entry returns zero without accessing any arguments.
        unsafe { Vm::load(program, &code, None, |_| None) }.unwrap()
    }

    #[test]
    fn late_releases_and_completions_cannot_reach_a_replacement_vm() {
        let mut slot = None;
        let mut previous = None;
        for _ in 0..16 {
            let m = slot.insert(empty_vm());
            let g = m.red_ctx();
            let promise = m.promise_new();
            let handle = enc(promise);
            // SAFETY: only the owner touches the VM. The delayed release carries
            // opaque identities and never dereferences either address.
            unsafe {
                lifetime::JSValueProtect(g, handle as _);
                let weak = lifetime::JSWeakCreate(g, handle as _);
                if let Some((address, old, value)) = previous {
                    assert_eq!(address, std::ptr::from_mut(m).addr());
                    assert_eq!(value & HANDLE_MASK, handle & HANDLE_MASK);
                    std::thread::spawn(move || lifetime::JSValueUnprotect(old as G, value as _))
                        .join()
                        .unwrap();
                    promises::rjs_promise_settle(old as G, value, enc(T), false);
                    assert_eq!(m.promise_state(promise), None);
                    assert_ne!(old, g as usize);
                }
                m.collect(true);
                assert_eq!(lifetime::JSWeakGetObject(weak) as u64, handle);
                previous = Some((std::ptr::from_mut(m).addr(), g as usize, handle));
                drop(slot.take());
                assert!(lifetime::JSWeakGetObject(weak).is_null());
                lifetime::JSWeakRelease(g, weak);
            }
        }
    }

    #[test]
    fn a_foreign_release_cannot_cancel_the_local_promise_pin() {
        let mut m = empty_vm();
        let g = m.red_ctx();
        let promise = m.promise_new();
        let foreign = enc(promise);
        // SAFETY: the two VM owners only exchange the opaque handle bits.
        unsafe {
            lifetime::JSValueProtect(g, foreign as _);
            std::thread::spawn(move || {
                let mut other = empty_vm();
                let local = other.red_ctx();
                let same_slot = other.promise_new();
                assert_eq!(promise, same_slot);
                let handle = enc(same_slot);
                lifetime::JSValueProtect(local, handle as _);
                lifetime::JSValueUnprotect(local, foreign as _);
                promises::rjs_promise_settle(local, foreign, enc(T), false);
                other.collect(true);
                assert!(other.cell(same_slot).is_some());
                assert_eq!(other.promise_state(same_slot), None);
                lifetime::JSValueUnprotect(local, handle as _);
                other.collect(true);
                assert!(other.cell(same_slot).is_none());
            })
            .join()
            .unwrap();
            lifetime::JSValueUnprotect(g, foreign as _);
            m.collect(true);
            assert!(m.cell(promise).is_none());
        }
    }

    #[test]
    fn canceling_one_pin_keeps_the_other_until_its_worker_releases_it() {
        let mut m = empty_vm();
        let g = m.red_ctx();
        let v = m.object(None);
        let value = enc(v);
        let key = g as usize;
        // SAFETY: cancellation and completion each consume one pin. Only the
        // owner uses the weak handle or enters the VM.
        unsafe {
            lifetime::JSValueProtect(g, value as _);
            lifetime::JSValueProtect(g, value as _);
            let weak = lifetime::JSWeakCreate(g, value as _);
            lifetime::JSValueUnprotect(g, value as _);
            m.collect(true);
            assert_eq!(lifetime::JSWeakGetObject(weak) as u64, value);
            std::thread::spawn(move || lifetime::JSValueUnprotect(key as G, value as _))
                .join()
                .unwrap();
            m.collect(true);
            assert!(lifetime::JSWeakGetObject(weak).is_null());
            assert!((0..m.free.len()).any(|_| m.object(None) == v));
            assert!(lifetime::JSWeakGetObject(weak).is_null());
            lifetime::JSWeakRelease(g, weak);
        }
    }

    #[test]
    fn registrations_from_a_finalizer_cannot_follow_a_reused_slot() {
        struct State {
            g: G,
            map: G,
            weak: G,
            collected: usize,
        }

        unsafe extern "C" fn on_collect(index: usize) {
            // SAFETY: the test keeps the callback state alive through VM shutdown.
            unsafe { (*(index as *mut State)).collected += 1 };
        }

        unsafe extern "C" fn on_finalize(object: G) {
            // SAFETY: private data is still available during the detached callback.
            unsafe {
                let data = classes::JSObjectGetPrivate(object);
                let state = &mut *data.cast::<State>();
                lifetime::JSValueProtect(state.g, object);
                state.weak = lifetime::JSWeakCreate(state.g, object);
                lifetime::JSWeakObjectMapSet(state.g, state.map, data, object);
                lifetime::rjs_on_collect(state.g, object as u64, data as usize, on_collect);
            }
        }
        unsafe extern "C" fn on_destroy(_: G, _: G) {}

        let mut state = State {
            g: null_mut(),
            map: null_mut(),
            weak: null_mut(),
            collected: 0,
        };
        let mut m = empty_vm();
        let g = m.red_ctx();
        state.g = g;
        let data = (&raw mut state).cast();
        let mut def = JSClassDefinition::empty();
        def.finalize = Some(on_finalize);
        // SAFETY: the class, map and callbacks all belong to this VM and borrow state.
        unsafe {
            state.map = lifetime::JSWeakObjectMapCreate(g, data, on_destroy);
            let class = classes::JSClassCreate(&def);
            let object = classes::JSObjectMake(g, class, data);
            classes::JSClassRelease(class);
            m.collect(true);
            assert!(!state.weak.is_null());
            let slot = dec(object as u64);
            assert!((0..m.free.len()).any(|_| m.object(None) == slot));
            m.scoped_roots(&[slot], |m| m.collect(true));
            assert!(lifetime::JSWeakGetObject(state.weak).is_null());
            assert!(lifetime::JSWeakObjectMapGet(g, state.map, data).is_null());
            assert_eq!(state.collected, 1);
            lifetime::JSWeakRelease(g, state.weak);
            m.collect(true);
            assert!(m.cell(slot).is_none());
            drop(m);
            assert_eq!(state.collected, 1);
        }
    }

    #[test]
    fn dropping_native_context_reclaims_registered_callbacks() {
        const CHILD: &str = "SK_TEST_NATIVE_CALLBACK_SLOTS";
        // The trampoline pool is shared by all threads and contexts in this process.
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(result.success());
            return;
        }
        unsafe extern "C" fn callback(_: G, _: G) -> u64 {
            redjs::webapi::util::UNDEF
        }
        let used = || {
            let mut used = 0;
            // SAFETY: the second counter is optional.
            unsafe { redjs::ffi::redjs_host_slots(&mut used, null_mut()) };
            used
        };
        let mut m = empty_vm();
        let before = used();
        let name = [u16::from(b'f')];
        let mut function = 0;
        // SAFETY: the function pointer has the native callback ABI and lives through shutdown.
        let status = unsafe {
            redjs::ffi::redjs_function_create(
                m.red_ctx(),
                name.as_ptr(),
                name.len(),
                0,
                callback as *const _,
                &mut function,
            )
        };
        assert_eq!(status, 0);
        assert_eq!(used(), before + 1);
        drop(m);
        assert!(used() <= before);
    }

    #[test]
    fn cleanup_batches_preserve_class_buffer_and_weak_order() {
        thread_local! {
            static EVENTS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        unsafe extern "C" fn on_object(object: G) {
            EVENTS.with_borrow_mut(|events| events.push(object as usize));
        }
        unsafe extern "C" fn on_buffer(_: G, _: G) {
            EVENTS.with_borrow_mut(|events| events.push(0));
        }
        unsafe extern "C" fn on_collect(index: usize) {
            EVENTS.with_borrow_mut(|events| events.push(index));
        }

        let mut byte = 0u8;
        let mut m = empty_vm();
        let g = m.red_ctx();
        let mut def = JSClassDefinition::empty();
        def.finalize = Some(on_object);
        // SAFETY: the VM and external byte outlive every detached callback.
        let [a, b, buffer] = unsafe {
            let class = classes::JSClassCreate(&def);
            let a = classes::JSObjectMake(g, class, null_mut());
            let b = classes::JSObjectMake(g, class, null_mut());
            classes::JSClassRelease(class);
            let buffer = buffers::JSObjectMakeArrayBufferWithBytesNoCopy(
                g,
                (&raw mut byte).cast(),
                1,
                Some(on_buffer),
                null_mut(),
                null_mut(),
            );
            lifetime::rjs_on_collect(g, b as u64, 1, on_collect);
            lifetime::rjs_on_collect(g, a as u64, 2, on_collect);
            [a, b, buffer]
        };
        let mut marked = vec![true; m.heap.len()];
        for object in [a, b, buffer] {
            marked[idx(dec(object as V)).unwrap()] = false;
        }
        let mut cleanup = m.red_sweep(&marked, true).into_cleanup();
        assert_eq!(m.bridge.buffers.byte_usage(), 1);
        let mut expected = [a as usize, b as usize];
        expected.sort_unstable();
        assert!(!cleanup.run_batch(0));
        assert!(EVENTS.take().is_empty());
        assert!(!cleanup.run_batch(1));
        assert_eq!(EVENTS.take(), [expected[0]]);
        assert_eq!(m.bridge.buffers.byte_usage(), 1);
        assert!(!cleanup.run_batch(3));
        assert_eq!(m.bridge.buffers.byte_usage(), 0);
        assert_eq!(EVENTS.take(), [expected[1], 0, 1]);
        assert!(cleanup.run_batch(1));
        assert_eq!(EVENTS.take(), [2]);
        assert!(cleanup.run_batch(0));
        assert!(cleanup.run_batch(1));
        assert!(EVENTS.take().is_empty());
    }

    #[test]
    fn minor_finalizes_only_retired_class_instances_in_handle_order() {
        thread_local! {
            static EVENTS: std::cell::RefCell<Vec<V>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        unsafe extern "C" fn on_object(object: G) {
            EVENTS.with_borrow_mut(|events| events.push(dec(object as u64)));
        }
        let mut m = empty_vm();
        let mut def = JSClassDefinition::empty();
        def.finalize = Some(on_object);
        // SAFETY: all handles and finalizers belong to this thread's VM.
        unsafe {
            let class = classes::JSClassCreate(&def);
            let make =
                |m: &mut Vm| dec(classes::JSObjectMake(m.red_ctx(), class, null_mut()) as u64);
            let instances = (0..256).map(|_| make(&mut m)).collect();
            let old = m.array(instances);
            m.scoped_roots(&[old], |m| {
                m.collect(true);
                let baseline = m.bridge.classes.len();
                for _ in 0..2 {
                    let live = make(m);
                    let mut dead = [make(m), make(m)];
                    m.object(None);
                    let g = m.red_ctx();
                    let weak = lifetime::JSWeakCreate(g, enc(dead[0]) as _);
                    m.scoped_roots(&[live], |m| m.collect(false));
                    dead.sort_unstable();
                    assert_eq!(EVENTS.take(), dead);
                    assert!(lifetime::JSWeakGetObject(weak).is_null());
                    lifetime::JSWeakRelease(g, weak);
                    assert!(dead.iter().all(|&v| !m.bridge.classes.contains(v)));
                    assert!(m.bridge.classes.contains(live));
                    assert_eq!(m.bridge.classes.len(), baseline + 1);
                    m.collect(true);
                    assert_eq!(EVENTS.take(), [live]);
                }
            });
            classes::JSClassRelease(class);
            m.collect(true);
            assert_eq!(EVENTS.take().len(), 256);
        }
    }

    #[test]
    fn finalizers_can_reenter_after_detach_and_before_slot_reuse() {
        let mut p = Probe {
            g: null_mut(),
            class: null_mut(),
            weak: null_mut(),
            child: null_mut(),
            finalized: vec![],
            detached: true,
            released: 0,
            notified: 0,
            destroyed: 0,
        };
        let mut byte = 0u8;
        let mut m = empty_vm();
        p.g = m.red_ctx();
        let data = (&raw mut p).cast();
        let mut def = JSClassDefinition::empty();
        def.finalize = Some(finalize);
        // SAFETY: callbacks run synchronously while the probe and external byte are in scope.
        unsafe {
            p.class = classes::JSClassCreate(&def);
            let a = classes::JSObjectMake(p.g, p.class, data);
            let b = classes::JSObjectMake(p.g, p.class, data);
            p.weak = lifetime::JSWeakCreate(p.g, a);
            lifetime::rjs_on_collect(p.g, a as u64, data as usize, collected);
            lifetime::JSWeakObjectMapCreate(p.g, data, destroyed);
            let buffer = buffers::JSObjectMakeArrayBufferWithBytesNoCopy(
                p.g,
                (&raw mut byte).cast(),
                1,
                Some(release),
                data,
                null_mut(),
            );
            m.collect(true);
            let mut expected = [a, b];
            expected.sort_unstable();
            assert_eq!(p.finalized, expected);
            assert!(p.detached && !p.child.is_null() && ![a, b, buffer].contains(&p.child));
            assert!(classes::JSObjectGetPrivate(a).is_null());
            assert_eq!(classes::JSObjectGetPrivate(p.child), data);
            assert!(m.full_requested());
            assert_eq!((p.notified, p.released), (1, 1));
            m.collect(true);
            assert_eq!(p.finalized.last(), Some(&p.child));
            assert_eq!((p.notified, p.released), (2, 1));
            lifetime::JSWeakRelease(p.g, p.weak);
            classes::JSClassRelease(p.class);
        }
        drop(m);
        assert_eq!(p.destroyed, 2);
    }
}
