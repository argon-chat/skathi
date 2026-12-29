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
