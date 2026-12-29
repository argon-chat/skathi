#![allow(non_snake_case, unsafe_op_in_unsafe_fn)]
use super::*;
use redjs::{ffi, glue};
use std::ffi::c_void;
use std::rc::Rc;
type G = *mut c_void;
pub(super) mod buffers;
mod classes;
mod json;
mod lifetime;
mod native_aot;
pub(super) mod output {
    use redjs::webapi::audio::{
        set_output_backend, OutputBackend, OutputOpen, OutputRequest, OutputStream, Renderer,
    };
    use std::cell::{Cell, RefCell};
    use std::sync::{Arc, Mutex, Once, Weak};
    use std::time::Instant;

    const FRAMES: usize = 128;
    const CHANNELS: usize = 2;

    struct Sink {
        renderer: Renderer,
        rate: u32,
        remainder: f64,
        last: Instant,
    }

    impl Sink {
        fn render(&mut self, ms: f64) -> f32 {
            let frames = ms * self.rate as f64 / 1000. + self.remainder;
            self.remainder = frames.fract();
            let mut left = frames as usize;
            let mut samples = [0.0f32; FRAMES * CHANNELS];
            let mut peak = 0.0f32;
            while left > 0 {
                let count = left.min(FRAMES);
                let block = &mut samples[..count * CHANNELS];
                self.renderer.render(block, CHANNELS, count);
                for sample in block {
                    assert!(sample.is_finite(), "Web Audio produced a non-finite sample");
                    peak = peak.max(sample.abs());
                }
                left -= count;
            }
            peak
        }
    }

    struct Stream(Arc<Mutex<Option<Sink>>>);
    impl OutputStream for Stream {
        fn poll(&mut self) -> Result<(), String> {
            Ok(())
        }
    }
    impl Drop for Stream {
        fn drop(&mut self) {
            self.0.lock().unwrap().take();
        }
    }

    thread_local! {
        static OUTPUTS: RefCell<Vec<Weak<Mutex<Option<Sink>>>>> = const { RefCell::new(Vec::new()) };
        static PEAK: Cell<f32> = const { Cell::new(0.) };
    }

    struct Silent;
    impl OutputBackend for Silent {
        fn object_model(&self) -> &'static str {
            "silent"
        }

        fn open(&self, request: &OutputRequest, renderer: Renderer) -> Result<OutputOpen, String> {
            let rate = request.sample_rate.unwrap_or(48_000);
            let sink = Arc::new(Mutex::new(Some(Sink {
                renderer,
                rate,
                remainder: 0.,
                last: Instant::now(),
            })));
            OUTPUTS.with_borrow_mut(|out| {
                out.retain(|p| p.strong_count() != 0);
                out.push(Arc::downgrade(&sink));
            });
            Ok(OutputOpen {
                stream: Box::new(Stream(sink)),
                sample_rate: rate,
                channels: CHANNELS as u32,
                channel_mask: 0,
                max_block_frames: FRAMES as u32,
                max_objects: 0,
                label: "In-memory stereo".into(),
            })
        }
    }

    pub(crate) fn install() {
        static INIT: Once = Once::new();
        if std::env::var_os("SK_AUDIO_SILENT").is_some()
            || std::env::args().any(|a| a == "--check" || a == "--inspect")
        {
            INIT.call_once(|| {
                assert!(
                    set_output_backend(Arc::new(Silent)),
                    "Another audio output backend is installed"
                )
            });
            PEAK.set(0.);
        }
    }

    pub(crate) fn advance(ms: f64) {
        if !ms.is_finite() || ms <= 0. {
            return;
        }
        render_outputs(|_| ms);
    }

    pub(crate) fn advance_realtime() {
        render_outputs(|sink| {
            let now = Instant::now();
            let elapsed = now.duration_since(sink.last);
            sink.last = now;
            elapsed.as_secs_f64() * 1000.
        });
    }

    fn render_outputs(elapsed: impl Fn(&mut Sink) -> f64) {
        OUTPUTS.with_borrow_mut(|out| {
            out.retain(|p| {
                let Some(stream) = p.upgrade() else {
                    return false;
                };
                let mut sink = stream.lock().unwrap();
                let Some(sink) = sink.as_mut() else {
                    return false;
                };
                let ms = elapsed(sink);
                PEAK.set(PEAK.get().max(sink.render(ms)));
                true
            });
        });
    }

    pub(crate) fn peak() -> f64 {
        PEAK.replace(0.) as f64
    }
}
mod platform {
    use super::*;
    use std::ffi::c_char;
    use std::ptr::{null, null_mut};

    type Resolve = unsafe extern "C" fn(G, u64, u64, bool) -> u64;
    type Fetch = unsafe extern "C" fn(G, u64, u64, u64);
    type Meta = unsafe extern "C" fn(G, u64, u64);
    type Report = unsafe extern "C" fn(G, u64);
    type Notify = unsafe extern "C" fn(G);

    #[repr(C)]
    struct FunctionInfo {
        line: u32,
        column: u32,
        name_len: u32,
        url_len: u32,
        name: [u8; 192],
        url: [u8; 768],
    }

    #[cold]
    fn unavailable(operation: &str) -> ! {
        eprintln!(
            "This AOT host cannot use {operation}. Compile the application ahead of time or use a host with JavaScriptCore."
        );
        std::process::abort()
    }

    unsafe fn no_source(g: G, out: *mut u64) -> i32 {
        if g.is_null() || out.is_null() {
            return glue::BAD_ARG;
        }
        *out = enc(vm(g).promise_error("TypeError", "Dynamic scripts and bytecode are unavailable in this AOT host. Compile the module with the application."));
        glue::EXCEPTION
    }

    // MSVC resolves the whole redjs object, including entry points for the JSC embedder.
    macro_rules! exports {
    ($($name:ident($($arg:tt : $ty:ty),*) $(-> $ret:ty)? $body:block)*) => {
        $(#[unsafe(no_mangle)] unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? $body)*
    };
}

    exports! {
        rjs_lock(_:G) {assert!(ACTIVE.get(), "The AOT VM must be called on its owner thread");}
        rjs_unlock(_:G) {assert!(ACTIVE.get(), "The AOT VM must be called on its owner thread");}
        rjs_stack_soft_limit(_:G) -> usize {
            #[link(name="kernel32")]
            unsafe extern "system" { fn GetCurrentThreadStackLimits(low:*mut usize, high:*mut usize); }
            let (mut low, mut high)=(0,0);
            // SAFETY: both addresses point to writable pointer-sized integers.
            GetCurrentThreadStackLimits(&mut low,&mut high);
            low
        }
        rjs_profile_function_info(g:G, f:u64, out:*mut FunctionInfo) -> i32 {
            if out.is_null() {return 0}
            let m=vm(g);
            let Some(Cell::Func(id,..))=m.cell(dec(f)) else {return 0};
            let Some(info)=m.prog.funcs.get(id) else {return 0};
            let mut name=[0;192];
            let n=info.name.len().min(name.len());
            name[..n].copy_from_slice(&info.name.as_bytes()[..n]);
            *out=FunctionInfo{line:0,column:0,name_len:n as u32,url_len:0,name,url:[0;768]};
            1
        }
        rjs_release_memory(g:G) {glue::rjs_gc(g,0)}
        rjs_release_memory_and_code(g:G) {glue::rjs_gc(g,0)}
        rjs_release_field_atoms(_:G) {}
        rjs_heap_snapshot(_:G,_:*const u8,_:usize,_:*const u8,_:usize,_:*mut glue::RjsHeapSnapshot) -> i32 {glue::BAD_ARG}
        rjs_heap_snapshot_free(p:G) {if !p.is_null() {unavailable("JSC heap snapshots")}}
        rjs_heap_snapshots_clear(_:G) {}

        rjs_eval8(g:G,_:*const u8,_:usize,_:*const u8,_:usize,out:*mut u64) -> i32 {no_source(g,out)}
        rjs_eval16(g:G,_:*const u16,_:usize,_:*const u16,_:usize,out:*mut u64) -> i32 {no_source(g,out)}
        rjs_eval8_cached_for_source(g:G,_:*const u8,_:usize,_:*const u8,_:usize,_:u32,_:*const u8,_:usize,used:*mut u32,out:*mut u64) -> i32 {
            if !used.is_null() {*used=0}
            no_source(g,out)
        }
        rjs_bytecode_cache_version() -> u32 {0}
        rjs_bytecode_cache_options(_:G,_:*mut u8,_:usize) -> usize {0}
        rjs_bytecode_generate_for_source(g:G,_:*const u8,_:usize,_:*const u8,_:usize,_:u32,_:u32,handle:*mut G,bytes:*mut *const u8,len:*mut usize,out:*mut u64) -> i32 {
            if !handle.is_null() {*handle=null_mut()}
            if !bytes.is_null() {*bytes=null()}
            if !len.is_null() {*len=0}
            no_source(g,out)
        }
        rjs_bytecode_free(p:G) {if !p.is_null() {unavailable("JSC bytecode")}}
        rjs_create_loader_context(_:Resolve,_:Fetch,_:Meta,_:Report) -> G {null_mut()}
        rjs_forget_module(_:G,_:*const u8,_:usize) {}
        rjs_load_module(g:G,_:*const u8,_:usize,out:*mut u64) -> i32 {no_source(g,out)}
        rjs_import_module(g:G,_:*const u8,_:usize,out:*mut u64) -> i32 {no_source(g,out)}
        rjs_module_namespace(g:G,_:*const u8,_:usize,out:*mut u64) -> i32 {no_source(g,out)}
        rjs_provide_module(g:G,_:*const u8,_:usize,_:*const u8,_:usize,out:*mut u64) -> i32 {no_source(g,out)}
        rjs_resolve_module_source(g:G,p:u64,_:*const u8,_:usize,_:*const u8,_:usize) {
            let mut error=enc(U);
            if no_source(g,&mut error)==glue::EXCEPTION {glue::rjs_promise_settle(g,p,error,true)}
        }

        rjs_init(_:*const c_char) -> i32 {glue::BAD_ARG}
        rjs_set_options(_:*const c_char) -> i32 {glue::BAD_ARG}
        JSContextGroupCreate() -> G {null_mut()}
        JSContextGroupRelease(p:G) {if !p.is_null() {unavailable("JSC context groups")}}
        JSGlobalContextCreateInGroup(_:G,_:G) -> G {null_mut()}
        JSGlobalContextRelease(p:G) {if !p.is_null() {unavailable("JSC global contexts")}}

        rjs_agent_prepare(g:G) -> G {std::sync::Arc::as_ptr(&vm(g).bridge.termination).cast_mut().cast()}
        rjs_agent_waker(_:G,data:G,_:Notify,release:Notify) {release(data)}
        // The termination handle holds its mutex until the store completes. Destroy unpublishes first.
        rjs_agent_request_termination(flag:G) {(*flag.cast::<termination::Signal>()).request()}
        rjs_agent_terminating(g:G) -> i32 {i32::from(vm(g).terminating())}
        rjs_check_termination(_:G) {}
        rjs_is_termination(g:G,_:u64) -> i32 {i32::from(vm(g).terminating())}
        rjs_agent_set_heap_limit(_:G,_:u64) -> i32 {glue::BAD_ARG}
        rjs_agent_exceeded_heap_limit(_:G) -> i32 {0}
        rjs_agent_forbid_execution(g:G) -> i32 {
            let m = vm(g);
            m.bridge.termination.forbid();
            i32::from(m.depth != 0 || !m.native_cells.active.is_null())
        }
        rjs_agent_destroy(_:G) -> i32 {0}
        rjs_realm_create(_:G,_:Resolve,_:Fetch,_:Meta,_:Report,_:unsafe extern "C" fn()) -> G {null_mut()}
        rjs_is_realm(_:G) -> i32 {0}
        rjs_realm_drain(_:G) -> i32 {glue::BAD_ARG}
        rjs_realm_run_deferred(_:G) -> i32 {-1}
        rjs_realm_pending(_:G) -> i32 {0}
        rjs_realm_take_rejections(_:G) -> u64 {enc(U)}
        rjs_realm_close(_:G) {unavailable("JSC realms")}
        rjs_deadline_arm(_:G,_:f64) -> G {null_mut()}
        rjs_deadline_fired(_:G) -> i32 {1}
        rjs_deadline_disarm(_:G,_:G) -> i32 {1}
    }
}
mod script {
    use super::{vm, G};
    use crate::aot::{entry::Instance, Image};
    use redjs::webapi::worker::{ScriptImage, ScriptKind, ScriptRuntime};
    use std::cell::Cell;

    thread_local! {
        pub(super) static STARTING: Cell<Option<ScriptKind>> = const { Cell::new(None) };
    }

    struct Script {
        instance: Instance<'static>,
        kind: ScriptKind,
        entry: u32,
    }

    /// Create a worker or audio worklet on the thread that will run it.
    ///
    /// # Safety
    /// The embedder must authenticate the image and keep its executable sections mapped.
    pub unsafe fn script_runtime(
        kind: ScriptKind,
        image: ScriptImage,
    ) -> Result<Box<dyn ScriptRuntime>, String> {
        let parsed = Image::parse(image.bytes)?;
        if parsed.identity() != &image.identity {
            return Err("Script image identity differs from its manifest.".into());
        }
        parsed.check_application(image.entry, false)?;
        STARTING.set(Some(kind));
        let instance = Instance::new(&parsed);
        STARTING.set(None);
        let mut instance = instance?;
        if kind == ScriptKind::Worker {
            instance.enable_worker_termination()?;
        }
        Ok(Box::new(Script {
            instance,
            kind,
            entry: image.entry,
        }))
    }

    // SAFETY: redjs owns this box on one thread until it has detached the context.
    unsafe impl ScriptRuntime for Script {
        fn context(&mut self) -> G {
            unsafe { self.instance.context() }
        }

        fn evaluate(&mut self) -> Result<(), String> {
            self.instance.import_host_globals()?;
            if self.kind == ScriptKind::Worker {
                for name in [
                    "postMessage",
                    "close",
                    "importScripts",
                    "addEventListener",
                    "removeEventListener",
                    "dispatchEvent",
                ] {
                    self.instance.import_global(name)?;
                }
                let global = self
                    .instance
                    .global("__SK_AOT_HOST__")
                    .ok_or("Missing worker global.")?;
                // SAFETY: the image roots its global until the worker has detached.
                unsafe { vm(self.context()).bridge.worker_global = Some(global.bits) };
            }
            // SAFETY: the factory has checked the entry and the embedder owns the mapping.
            unsafe { self.instance.evaluate(self.entry) }
        }

        fn after_wave(&mut self) {
            self.instance.after_wave();
        }
    }
}
mod termination {
    use super::Vm;
    use crate::engine::VirtualProtect;
    use sk_windows::raw::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock};

    const PAGE_SIZE: usize = 4096;
    const PAGE_READWRITE: u32 = 4;
    const PAGE_GUARD: u32 = 0x100;
    const GUARD_PAGE_VIOLATION: u32 = 0x80000001;
    const CONTINUE_EXECUTION: i32 = -1;

    #[derive(Default)]
    pub(super) struct Signal {
        requested: AtomicBool,
        page: usize,
    }

    impl Signal {
        pub(super) fn request(&self) {
            if !self.requested.swap(true, Ordering::AcqRel) && self.page != 0 {
                // SAFETY: redjs holds the handle lock until this call returns. Only loop polls
                // read the page and the owning thread restores it before freeing the instance.
                if unsafe {
                    VirtualProtect(
                        self.page as *mut u8,
                        PAGE_SIZE,
                        PAGE_READWRITE | PAGE_GUARD,
                        &mut 0,
                    )
                } == 0
                {
                    eprintln!(
                        "[mini] Cannot interrupt the worker loop: {}",
                        std::io::Error::last_os_error()
                    );
                }
            }
        }

        pub(super) fn forbid(&self) {
            self.requested.store(true, Ordering::Release);
        }

        pub(super) fn disarm(&self) {
            if self.page != 0 {
                CURRENT.set(None);
                // SAFETY: redjs has unpublished the handle and the layout still owns the whole page.
                if unsafe {
                    VirtualProtect(self.page as *mut u8, PAGE_SIZE, PAGE_READWRITE, &mut 0)
                } == 0
                {
                    std::process::abort();
                }
            }
        }
    }

    #[derive(Clone, Copy)]
    struct Poll {
        signal: *const Signal,
        code: usize,
        len: usize,
        saved: *const *mut (),
    }

    thread_local! {
        static CURRENT: Cell<Option<Poll>> = const { Cell::new(None) };
    }

    impl Vm {
        pub(crate) fn terminating(&self) -> bool {
            self.bridge.termination.requested.load(Ordering::Acquire)
        }

        pub(crate) unsafe fn install_worker_poll(
            &mut self,
            page: *mut u8,
            len: usize,
            saved: *const *mut (),
        ) -> Result<(), String> {
            static INSTALLED: OnceLock<bool> = OnceLock::new();
            // SAFETY: the handler belongs to the standalone executable for its whole lifetime.
            if !*INSTALLED
                .get_or_init(|| unsafe { !AddVectoredExceptionHandler(1, Some(on_poll)).is_null() })
            {
                return Err("Windows could not install the worker loop poll handler.".into());
            }
            if !page.addr().is_multiple_of(PAGE_SIZE) || len < 7 {
                return Err("Invalid worker poll page or executable range.".into());
            }
            let signal = &mut self.bridge.termination;
            Arc::get_mut(signal).unwrap().page = page as usize;
            CURRENT.set(Some(Poll {
                signal: Arc::as_ptr(signal),
                code: self.code.0 as usize,
                len,
                saved,
            }));
            Ok(())
        }
    }

    unsafe extern "system" fn on_poll(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows supplies these records only for the duration of this call.
        let record = unsafe { &*(*info).ExceptionRecord };
        if record.ExceptionCode as u32 != GUARD_PAGE_VIOLATION
            || record.NumberParameters < 2
            || record.ExceptionInformation[0] != 0
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let Some(poll) = CURRENT.get() else {
            return EXCEPTION_CONTINUE_SEARCH;
        };
        // SAFETY: this thread unpublishes CURRENT before dropping its signal or code.
        let signal = unsafe { &*poll.signal };
        let context = unsafe { &mut *(*info).ContextRecord };
        let offset = record.ExceptionInformation[1].wrapping_sub(signal.page);
        let pc = context.Rip as usize;
        if !matches!(offset, 0 | 4 | 8)
            || context.R13 as usize != signal.page + (1 << 20)
            || pc.wrapping_sub(poll.code) > poll.len.saturating_sub(7)
            || !signal.requested.load(Ordering::Acquire)
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // SAFETY: verify the exact seven-byte LoopPoll load inside the mapped executable.
        let bytes = unsafe { (pc as *const [u8; 7]).read() };
        if bytes != [0x45, 0x8b, 0x9d, offset as u8, 0, 0xf0, 0xff] {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // SAFETY: invoke and resume both save the return slot before entering the image.
        // As in the operation guard, discard only image frames and resume at the saved label.
        let slot = unsafe { (*poll.saved).cast::<u64>() };
        unsafe extern "system" {
            fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
        }
        let (mut low, mut high) = (0, 0);
        // SAFETY: the saved continuation must still be on this worker's active stack.
        unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
        if !slot.is_aligned()
            || slot as u64 <= context.Rsp
            || slot.addr() < low
            || slot.addr() > high.saturating_sub(8)
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        context.Rip = unsafe { slot.read() };
        context.Rsp = slot.wrapping_add(1) as u64;
        context.Rax = 0;
        CONTINUE_EXECUTION
    }
}
pub use script::script_runtime;
mod promises {
    use super::{dec, enc, vm, Cell, G, U};
    use redjs::capi::{JSObjectRef, JSValueRef};
    use redjs::glue::{BAD_ARG, OK};
    use std::ptr::{null, null_mut};

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn JSObjectMakeDeferredPromise(
        ctx: G,
        resolve: *mut JSObjectRef,
        reject: *mut JSObjectRef,
        exception: *mut JSValueRef,
    ) -> JSObjectRef {
        // SAFETY: redjs calls on the context thread, with writable output slots.
        unsafe {
            if !exception.is_null() {
                *exception = null();
            }
            let m = vm(ctx);
            let promise = m.promise_new();
            let [yes, no] = m.resolvers(promise, 0);
            if promise == U || yes == U || no == U {
                return null_mut();
            }
            if !resolve.is_null() {
                *resolve = enc(yes) as JSObjectRef;
            }
            if !reject.is_null() {
                *reject = enc(no) as JSObjectRef;
            }
            enc(promise) as JSObjectRef
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_promise_pending(g: G) -> u64 {
        enc(unsafe { vm(g) }.promise_new())
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_promise_settle(g: G, promise: u64, value: u64, rejected: bool) {
        unsafe { vm(g) }.promise_settle(dec(promise), rejected, dec(value));
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_promise_mark_handled(g: G, promise: u64) {
        if let Some(Cell::Promise(state)) = unsafe { vm(g) }.cell_mut(dec(promise)) {
            state.handled = true;
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_promise_is_handled(g: G, promise: u64) -> bool {
        matches!(unsafe { vm(g) }.cell(dec(promise)), Some(Cell::Promise(state)) if state.handled)
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_promise_chain(
        g: G,
        value: u64,
        fulfilled: u64,
        rejected: u64,
    ) -> u64 {
        let m = unsafe { vm(g) };
        let parent = m.promise_resolve(dec(value));
        enc(m.promise_then(parent, dec(fulfilled), dec(rejected)))
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_promise_info(
        g: G,
        v: u64,
        status_out: *mut u32,
        result_out: *mut u64,
    ) -> i32 {
        let m = unsafe { vm(g) };
        let p = dec(v);
        if !matches!(m.cell(p), Some(Cell::Promise(_)))
            || status_out.is_null()
            || result_out.is_null()
        {
            return BAD_ARG;
        }
        let (status, value) = match m.promise_state(p) {
            None => (0, U),
            Some(Ok(v)) => (1, v),
            Some(Err(v)) => (2, v),
        };
        // SAFETY: redjs supplied writable status and result slots.
        unsafe {
            *status_out = status;
            *result_out = enc(value);
        }
        OK
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_queue_microtask(g: G, f: u64) -> i32 {
        let m = unsafe { vm(g) };
        let callback = dec(f);
        if !m.callable(callback) {
            return BAD_ARG;
        }
        m.promise_call("queueMicrotask", U, &[callback], false);
        OK
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_drain_microtasks(g: G) {
        let m = unsafe { vm(g) };
        let saved = m.gc.checkpoint;
        m.gc.checkpoint = (redjs::web::take_task_entry() || saved)
            && m.depth == 0
            && m.native_cells.active.is_null();
        m.drain_jobs();
        m.gc.checkpoint = saved;
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rjs_in_js(g: G) -> i32 {
        let m = unsafe { vm(g) };
        i32::from(m.depth != 0 || !m.native_cells.active.is_null())
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn JSGlobalContextSetUnhandledRejectionCallback(
        g: G,
        function: JSObjectRef,
        exception: *mut JSValueRef,
    ) {
        let m = unsafe { vm(g) };
        let f = dec(function as u64);
        let error = if function.is_null() || m.callable(f) {
            m.jobs.rejection_hook = (!function.is_null()).then_some(f);
            null()
        } else {
            enc(m.promise_error("TypeError", "Rejection callback must be callable")) as JSValueRef
        };
        if !exception.is_null() {
            // SAFETY: the C API provides a writable exception slot when non-null.
            unsafe { *exception = error }
        }
    }
}
mod props;
mod proxy {
    use super::*;

    impl Vm {
        pub(in crate::engine) fn construct_proxy(&mut self, ctor: V, args: &[V]) -> V {
            let [target, handler, ..] = *args else {
                return self.fail("Proxy requires a target and a handler");
            };
            if ctor == U
                || [target, handler]
                    .into_iter()
                    .any(|v| self.cell(v).is_none() || self.isstr(v))
            {
                return self.fail("Use new Proxy with an object target and handler");
            }
            if self.callable(target) {
                return self.fail("Host-created callable proxies are unsupported");
            }
            let proxy = self.alloc(Cell::Proxy(target, handler));
            if let Some(proto) = self.props(target).and_then(|o| o.proto)
                && let Some(o) = self.props_mut(proxy)
            {
                o.proto = Some(proto);
            }
            proxy
        }

        pub(super) fn proxy(&self, value: V) -> Option<(V, V)> {
            match self.cell(value)? {
                Cell::Proxy(target, handler) => Some((*target, *handler)),
                _ => None,
            }
        }

        pub(super) fn trap(&mut self, handler: V, name: &str, args: &[V]) -> Option<V> {
            let method = self.get(handler, name);
            if self.failed() {
                return Some(U);
            }
            if matches!(method, U | N) {
                return None;
            }
            Some(self.call(method, handler, args))
        }

        pub(super) fn proxy_descriptor(&mut self, proxy: V, name: &str) -> Option<V> {
            let (target, handler) = self.proxy(proxy)?;
            let key = self.string(name.to_owned());
            Some(
                self.trap(handler, "getOwnPropertyDescriptor", &[target, key])
                    .unwrap_or_else(|| {
                        let f = self.native("Object.getOwnPropertyDescriptor");
                        self.call(f, U, &[target, key])
                    }),
            )
        }

        pub(super) fn proxy_keys(&mut self, proxy: V, all: bool) -> Option<Vec<String>> {
            let (target, handler) = self.proxy(proxy)?;
            let Some(list) = self.trap(handler, "ownKeys", &[target]) else {
                return Some(self.host_keys(target, all));
            };
            let Some(items) = self.items(list) else {
                self.fail("Proxy ownKeys must return an array");
                return Some(vec![]);
            };
            let mut keys = items.iter().map(|&v| self.text(v)).collect::<Vec<_>>();
            if !all {
                keys.retain(|key| {
                    let Some(desc) = self.proxy_descriptor(proxy, key) else {
                        return false;
                    };
                    if desc == U {
                        return false;
                    }
                    let enumerable = self.get(desc, "enumerable");
                    self.truth(enumerable)
                });
            }
            Some(keys)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        unsafe extern "sysv64" fn receiver(_g: G, frame: G) -> u64 {
            // SAFETY: red_call supplies the native redjs call frame.
            unsafe { redjs::webapi::util::cf_this(frame) }
        }

        #[test]
        fn host_proxy_preserves_method_receiver_and_traces_both_objects() {
            let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
            let constructor = m.get(m.global, "Proxy");
            let target = m.object(None);
            let handler = m.object(None);
            let method = m.alloc(Cell::Host(
                receiver as *const () as usize,
                0,
                Object::default(),
            ));
            m.define_data(target, "method", method, 2);
            for (name, path) in [
                ("get", "Reflect.get"),
                ("set", "Reflect.set"),
                ("has", "Reflect.has"),
                ("ownKeys", "Object.keys"),
                (
                    "getOwnPropertyDescriptor",
                    "Object.getOwnPropertyDescriptor",
                ),
            ] {
                let trap = m.native(path);
                m.define_data(handler, name, trap, 0);
            }
            let args = [enc(target), enc(handler)];
            let mut out = 0;
            // SAFETY: both encoded arguments belong to this VM and stay live through construction.
            let rc = unsafe {
                glue::rjs_construct(m.red_ctx(), enc(constructor), args.as_ptr(), 2, &mut out)
            };
            assert_eq!(rc, glue::OK);
            let proxy = dec(out);
            m.scoped_roots(&[proxy], |m| {
                m.collect(true);
                assert!(m.cell(target).is_some() && m.cell(handler).is_some());
                let f = m.get(proxy, "method");
                assert_eq!(f, method);
                assert_eq!(m.call(f, proxy, &[]), proxy);
                m.set(proxy, "name", num(4.));
                assert_eq!(m.get(target, "name"), num(4.));
                assert_eq!(m.host_proxy_has(proxy, "name").unwrap(), Some(true));
                assert_eq!(m.host_keys(proxy, false), ["name"]);
                assert_eq!(m.host_descriptor(proxy, "name"), Some((num(4.), 7, None)));
                assert_eq!(m.host_proxy_delete(proxy, "name").unwrap(), Some(true));
                assert_eq!(m.host_proxy_has(proxy, "name").unwrap(), Some(false));
            });
            m.collect(true);
            assert!(m.cell(target).is_none() && m.cell(handler).is_none());
        }

        #[test]
        fn host_storage_proxies_follow_the_installed_redjs_feature() {
            let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
            let Some(storage) = m.host_property(None, "sessionStorage").unwrap() else {
                assert!(m.host_property(None, "Storage").unwrap().is_none());
                assert!(m.host_property(None, "localStorage").unwrap().is_none());
                return;
            };
            let proto = m.host_prototype("Storage").unwrap();
            let set = m.get(storage, "setItem");
            assert_eq!(set, m.get(proto, "setItem"));
            let key = m.string("a".into());
            let val = m.string("🦀".into());
            m.call(set, storage, &[key, val]);
            assert!(!m.failed());
            m.collect(true);
            let value = m.get(storage, "a");
            assert_eq!(m.text(value), "🦀");
            m.set(storage, "b", num(42.));
            assert!(m.define_data(storage, "c", T, 0));
            assert_eq!(m.get(storage, "length"), num(3.));
            assert_eq!(m.host_keys(storage, false), ["a", "b", "c"]);
            let (v, attrs, _) = m.host_descriptor(storage, "b").unwrap();
            assert_eq!((m.text(v), attrs), ("42".to_owned(), 7));
            assert_eq!(m.host_proxy_delete(storage, "a").unwrap(), Some(true));
            assert_eq!(m.host_proxy_has(storage, "a").unwrap(), Some(false));
            assert_eq!(m.get(storage, "length"), num(2.));
        }
    }
}
mod rows {
    use super::*;
    use crate::aot::cell::NativeCell;

    // JSFinalObject reserves two words of its 512-byte inline allocation for the header.
    const MAX_COLUMNS: usize = 512 / 8 - 2;

    fn index(key: &str) -> bool {
        key.parse::<u32>()
            .is_ok_and(|n| n != u32::MAX && n.to_string() == key)
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn rjs_row_shape(
        g: G,
        proto: u64,
        names: *const G,
        n: u32,
        offsets: *mut u32,
    ) -> u64 {
        let count = n as usize;
        if !(1..=MAX_COLUMNS).contains(&count) || names.is_null() || offsets.is_null() {
            return 0;
        }
        // SAFETY: the SQLite bridge holds all n atoms alive until this call returns.
        let keys = unsafe { slice(names, count) };
        let mut fields = BTreeMap::new();
        for &name in keys {
            if name.is_null() {
                return 0;
            }
            let key = unsafe { props::key(name) };
            if index(key) {
                return 0;
            }
            fields.insert(key.to_owned(), U);
        }
        // Offsets index the ordered fields of the witness. Duplicate columns share one slot.
        for (i, &name) in keys.iter().enumerate() {
            let key = unsafe { props::key(name) };
            let Some(slot) = fields.keys().position(|k| k == key) else {
                return 0;
            };
            // SAFETY: the caller provided n writable offsets.
            unsafe { offsets.add(i).write(slot as u32) };
        }
        let m = unsafe { vm(g) };
        let base = dec(proto);
        let proto = match m.cell(base) {
            None
            | Some(
                Cell::Str(_)
                | Cell::Aot(NativeCell::String(_) | NativeCell::BigInt(_) | NativeCell::Symbol(_)),
            ) => None,
            Some(_) => Some(base),
        };
        enc(m.alloc(Cell::Obj(Object {
            fields,
            proto,
            ..Default::default()
        })))
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn rjs_row_make(
        g: G,
        witness: u64,
        offsets: *const u32,
        values: *const u64,
        n: u32,
    ) -> u64 {
        let count = n as usize;
        if !(1..=MAX_COLUMNS).contains(&count) || offsets.is_null() || values.is_null() {
            return 0;
        }
        let m = unsafe { vm(g) };
        let Some(Cell::Obj(shape)) = m.cell(dec(witness)) else {
            return 0;
        };
        if shape.fields.is_empty() || shape.fields.len() > count {
            return 0;
        }
        let mut slots = [U; MAX_COLUMNS];
        // SAFETY: the caller retained the witness and provided one offset and value per column.
        let (offsets, values) = unsafe { (slice(offsets, count), slice(values, count)) };
        for (&offset, &value) in offsets.iter().zip(values) {
            if offset as usize >= shape.fields.len() {
                return 0;
            }
            slots[offset as usize] = dec(value);
        }
        let mut fields = shape.fields.clone();
        for (dest, value) in fields.values_mut().zip(slots) {
            *dest = value;
        }
        let proto = shape.proto;
        enc(m.alloc(Cell::Obj(Object {
            fields,
            proto,
            ..Default::default()
        })))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn shape(m: &mut Vm, proto: V, names: &[&str]) -> (u64, Vec<u32>) {
            let g = m.red_ctx();
            let mut offsets = vec![u32::MAX; names.len()];
            // SAFETY: all atoms and output slots live through the synchronous bridge call.
            unsafe {
                let atoms: Vec<_> = names
                    .iter()
                    .map(|key| glue::rjs_atom8(g, key.as_ptr(), key.len()))
                    .collect();
                let witness = glue::rjs_row_shape(
                    g,
                    enc(proto),
                    atoms.as_ptr(),
                    names.len() as u32,
                    offsets.as_mut_ptr(),
                );
                for atom in atoms {
                    glue::rjs_atom_free(g, atom);
                }
                (witness, offsets)
            }
        }

        fn row(m: &mut Vm, witness: u64, offsets: &[u32], values: &[V]) -> u64 {
            assert_eq!(offsets.len(), values.len());
            let values: Vec<_> = values.iter().copied().map(enc).collect();
            // SAFETY: both slices have exactly one element per column.
            unsafe {
                glue::rjs_row_make(
                    m.red_ctx(),
                    witness,
                    offsets.as_ptr(),
                    values.as_ptr(),
                    values.len() as u32,
                )
            }
        }

        #[test]
        fn rows_reuse_keys_without_sharing_values_and_preserve_the_prototype() {
            let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
            let proto = m.object(None);
            m.set(proto, "inherited", num(17.));
            let (witness, offsets) = shape(&mut m, proto, &["z", "a", "z", "__proto__", "text"]);
            assert_ne!(witness, 0);
            assert_eq!(offsets[0], offsets[2]);
            m.scoped_roots(&[dec(witness)], |m| {
                m.collect(true);
                let text = m.string("kept".into());
                let first = dec(row(m, witness, &offsets, &[num(1.), N, num(3.), F, text]));
                let second = dec(row(
                    m,
                    witness,
                    &offsets,
                    &[num(9.), num(4.), num(7.), T, U],
                ));
                assert_ne!(first, second);
                m.scoped_roots(&[first, second], |m| {
                    m.collect(true);
                    assert_eq!(m.get(first, "inherited"), num(17.));
                    assert_eq!(m.get(first, "__proto__"), F);
                    assert_eq!(m.get(first, "z"), num(3.));
                    assert_eq!(m.get(first, "a"), N);
                    assert_eq!(m.get(second, "z"), num(7.));
                    assert_eq!(m.get(second, "a"), num(4.));
                    let string = m.get(first, "text");
                    assert_eq!(m.str_ref(string), Some("kept"));
                    assert_eq!(m.get(dec(witness), "z"), U);
                });
            });
        }

        #[test]
        fn unsuitable_rows_leave_the_fallback_in_charge() {
            let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
            for names in [
                &[][..],
                &["0"],
                &["a", "4294967294"],
                &["x"; MAX_COLUMNS + 1],
            ] {
                let (witness, offsets) = shape(&mut m, U, names);
                assert_eq!(witness, 0);
                assert!(offsets.iter().all(|&n| n == u32::MAX));
            }
            let (witness, offsets) = shape(&mut m, N, &["00", "+2", "4294967295", ""]);
            assert_ne!(witness, 0);
            assert_eq!(row(&mut m, witness, &[0, 1, 2, u32::MAX], &[N; 4]), 0);
            let object = dec(row(&mut m, witness, &offsets, &[T, F, N, num(4.)]));
            assert_eq!(m.get(object, "00"), T);
            assert_eq!(m.get(object, "+2"), F);
            assert_eq!(m.get(object, ""), num(4.));
            assert_eq!(m.props(object).unwrap().proto, None);
        }
    }
}
mod values;
thread_local! { static ACTIVE:std::cell::Cell<bool> = const {std::cell::Cell::new(false)}; }
#[derive(Default)]
pub(super) struct Bridge {
    context: Box<*mut Vm>,
    installed: bool,
    script: Option<redjs::webapi::worker::ScriptKind>,
    worker_global: Option<u64>,
    termination: std::sync::Arc<termination::Signal>,
    serial: usize,
    pub(super) buffers: buffers::Buffers,
    pub(super) classes: classes::Classes,

    pub(super) strings: HashMap<V, Box<[u16]>>,
    weak: lifetime::WeakState,
    pub(super) side: HashMap<V, Object>,
    async_iterator: V,
    pub(super) weak_refs: HashMap<V, V>,
    pub(super) gc_count: u64,
    pub(super) installing: bool,
    pub(super) calls: usize,
}

#[derive(Default)]
#[must_use]
pub(super) struct Finalizers {
    classes: Vec<classes::Instance>,
    buffers: Vec<Rc<buffers::Bytes>>,
    weak: lifetime::WeakCallbacks,
}

impl Finalizers {
    pub(super) fn run(self) {
        for object in self.classes {
            drop(object);
        }
        drop(self.buffers);
        self.weak.run();
    }

    fn is_empty(&self) -> bool {
        self.classes.is_empty() && self.buffers.is_empty() && self.weak.is_empty()
    }
}

// SAFETY: g is the address of the owning thread's stable context slot. Only
// synchronous callbacks borrow the VM, whose address is refreshed at each entry.
unsafe fn vm<'a>(g: G) -> &'a mut Vm {
    let m = *g.cast::<*mut Vm>();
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
        _ => ((v - BASE) + 1) << 4,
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
            } else if bits & 15 == 0 && bits <= (atoms::END - BASE) << 4 {
                BASE + (bits >> 4) - 1
            } else {
                U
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
        *self.bridge.context = self as *mut _;
        (&raw mut *self.bridge.context).cast()
    }
    pub(super) fn red_install(&mut self) -> Result<(), String> {
        if ACTIVE.replace(true) {
            return Err("Use a single mini VM per thread".into());
        }
        self.bridge.installed = true;
        self.bridge.installing = true;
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
            let g = self.red_ctx();
            self.bridge.weak.attach(g);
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
        let g = self.red_ctx();
        self.bridge.weak.attach(g);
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
        self.sync_buffers();
        self.drain_jobs();
        self.gc.pumping = false;
    }
    pub(super) fn red_pending(&self) -> bool {
        let g = (&raw const *self.bridge.context).cast_mut().cast();
        unsafe { redjs::web::mini_pending(g) }
    }
    pub(super) fn red_call(&mut self, fun: V, this: V, args: &[V], ctor: V, proc: usize) -> V {
        if proc == 0 {
            return self.fail("Invalid native call or constructor");
        }
        if self.depth >= 96 {
            return self.fail("Maximum native call depth exceeded");
        }
        let mut frame = Vec::with_capacity(args.len() + 6);
        frame.extend([
            0,
            0,
            0,
            enc(fun),
            args.len() as u64 + 1,
            enc(if ctor == U { this } else { ctor }),
        ]);
        frame.extend(args.iter().copied().map(enc));
        self.depth += 1;
        self.bridge.calls += 1;
        self.sync_pinned_buffers();
        // SAFETY: only redjs host_fn callbacks are installed here. Their SysV
        // frame holds the callee, argument count and receiver at offsets 24, 32, 40.
        let r = unsafe {
            let f: unsafe extern "sysv64" fn(G, G) -> u64 = std::mem::transmute(proc);
            f(self.red_ctx(), frame.as_mut_ptr().cast())
        };
        self.depth -= 1;
        self.sync_buffers();
        dec(r)
    }
    pub(super) fn red_sweep(&mut self, marked: &[bool], full: bool) -> Finalizers {
        self.red_ctx();
        self.bridge.gc_count += 1;
        let mut pending = Finalizers::default();
        self.bridge.classes.sweep(marked, &mut pending);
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
        if self.bridge.installed {
            self.bridge.termination.disarm();
            let g = self.red_ctx();
            self.gc.finalizing = true;
            // A callback can create another native resource before the context closes.
            loop {
                let mut pending = Finalizers::default();
                self.bridge.classes.sweep(&[], &mut pending);
                self.bridge.buffers.sweep(&[], &mut pending);
                self.bridge.weak_refs.clear();
                self.bridge.weak.clear(&mut pending.weak);
                if pending.is_empty() {
                    break;
                }
                pending.run();
            }
            // SAFETY: the context and its atom table outlive all detached resources.
            unsafe { redjs::context::release_native(g) }
            redjs::web::test_time(None);
            ACTIVE.set(false);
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
    let v = m.alloc(Cell::Host(call as usize, ctor as usize, Object::default()));
    m.define_data(v, "name", name, 3);
    m.define_data(v, "length", num(arity as f64), 3);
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
    let m = vm(g);
    let task = redjs::web::take_task_entry() && m.depth == 0;
    m.sync_buffers();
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
        // SAFETY: the test entry just clears EAX and returns.
        unsafe { Vm::load(program, &[0x31, 0xc0, 0xc3], None, |_| None) }.unwrap()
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
