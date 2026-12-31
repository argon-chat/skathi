use super::*;
use redjs::profiling::FunctionInfo;

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_lock(g: G) {
    assert!(current(g), "The AOT VM must be called on its owner thread");
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_unlock(g: G) {
    assert!(current(g), "The AOT VM must be called on its owner thread");
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_stack_soft_limit(_: G) -> usize {
    crate::engine::stack_limits().0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_profile_function_info(g: G, f: u64, out: *mut FunctionInfo) -> i32 {
    let Some(out) = out.as_mut() else { return 0 };
    let m = vm(g);
    let Some(Cell::Func(id, ..)) = m.cell(dec(f)) else {
        return 0;
    };
    let Some(info) = m.prog.funcs.get(id) else {
        return 0;
    };
    let n = info.name.len().min(out.name.len());
    out.name[..n].copy_from_slice(&info.name.as_bytes()[..n]);
    out.name_len = n as u32;
    out.line = 0;
    out.column = 0;
    out.url_len = 0;
    1
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_release_memory(g: G) {
    lifetime::rjs_gc(g, redjs::backend::GcMode::Full as i32);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_release_memory_and_code(g: G) {
    rjs_release_memory(g);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_agent_prepare(g: G) -> G {
    std::sync::Arc::as_ptr(&vm(g).bridge.termination)
        .cast_mut()
        .cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_agent_request_termination(flag: G) {
    // SAFETY: the termination handle holds its mutex until the store completes. Destroy unpublishes first.
    unsafe { (*flag.cast::<termination::Signal>()).request() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_agent_terminating(g: G) -> i32 {
    i32::from(vm(g).terminating())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_is_termination(g: G, _: u64) -> i32 {
    rjs_agent_terminating(g)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_agent_forbid_execution(g: G) -> i32 {
    let m = vm(g);
    m.bridge.termination.forbid();
    i32::from(m.depth != 0 || !m.native_cells.active.is_null())
}
