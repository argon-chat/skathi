use super::{Calls, Closure, NativeCell, RuntimeTable, ENTRY_COUNT};
use crate::aot::abi::op;

thread_local! {
    pub(super) static ACTIVE: std::cell::Cell<*mut ()> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}

pub(super) unsafe fn active_calls<'a>() -> &'a mut Calls<'a> {
    // SAFETY: leaf operations without an Instance parameter enter only from run_native.
    unsafe { &mut *ACTIVE.get().cast() }
}
pub(super) unsafe fn calls<'a>(instance: *const *const RuntimeTable) -> &'a mut Calls<'a> {
    // SAFETY: the first instance word points at RuntimeTable's leading slots.
    // The calling thread installed this context for the duration of invoke.
    unsafe { &mut *(*(*instance)).context.cast() }
}

#[skathi_macros::aot_fn]
unsafe fn barrier(instance: *const *const RuntimeTable, cell: u64) {
    // SAFETY: a synchronous write barrier cannot re-enter the image.
    unsafe { calls(instance) }.vm.native_store(cell);
}

#[skathi_macros::aot_fn]
unsafe fn remember_element(instance: *const *const RuntimeTable, array: u64, value: u64) {
    if redjs::webapi::util::is_cell(value) {
        // SAFETY: same instance and owner as the generic write barrier.
        unsafe { calls(instance) }.vm.remember_element(array, value);
    }
}

#[skathi_macros::aot_fn]
unsafe fn remember_objects(instance: *const *const RuntimeTable, a: u64, b: u64) {
    // SAFETY: each owner is passed to the same synchronous barrier.
    unsafe {
        barrier(instance, a);
        barrier(instance, b);
    }
}

#[skathi_macros::aot_fn]
unsafe fn new_closure(
    instance: *const *const RuntimeTable,
    request: u64,
    a: u64,
    b: u64,
    c: u64,
    d: u64,
) -> u64 {
    // SAFETY: execution is stopped in the allocating stub. No collection occurs here.
    let calls = unsafe { calls(instance) };
    Closure::from_request(
        &calls.image,
        request,
        &[a, b, c, d],
        calls.globals.object.bits,
    )
    .and_then(|closure| calls.vm.alloc_image_cell(NativeCell::Closure(closure)))
    .unwrap_or_else(|e| calls.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn move_closure(instance: *const *const RuntimeTable, address: u64) -> u64 {
    // SAFETY: the requesting stub keeps the source closure and its captures live.
    let c = unsafe { calls(instance) };
    unsafe { Closure::promote(c.vm, &c.image, address, 0) }.unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn fill_site_cache(
    instance: *const *const RuntimeTable,
    base: u64,
    key: u32,
    cache: usize,
    access: u32,
) {
    // SAFETY: the stub requests a cache update while the mutator is stopped.
    let c = unsafe { calls(instance) };
    if access <= 1
        && let Some(NativeCell::Object(o)) = c.vm.native_cell(base)
    {
        c.layout.cache_inline(o[0] as u32, key, cache);
    }
}

#[skathi_macros::aot_fn]
unsafe fn fill_site_answers(
    instance: *const *const RuntimeTable,
    base: u64,
    key: u32,
    distance: u32,
    usage: u32,
) {
    // SAFETY: the stub requests an answer for this instance's property read.
    let c = unsafe { calls(instance) };
    if let Some(NativeCell::Object(o) | NativeCell::Host(o, _)) = c.vm.native_cell(base) {
        let field = super::objects::boxed_offset(c, o, key);
        c.layout
            .cache_read(o[0] as u32, key, distance, usage as u8, field);
    }
}

// A grouped read is speculative. Without equivalent watchpoints the image
// must use its uncached path after the claim.
#[skathi_macros::aot_fn]
fn claim_read_group(_: *const *const RuntimeTable, _base: u64, _group: *mut u64, _reads: u32) {}

#[skathi_macros::aot_fn]
unsafe fn invalid_result(instance: *const *const RuntimeTable, value: u64, written: u32) {
    // SAFETY: this operation reports a failed result check on the current frame.
    let c = unsafe { calls(instance) };
    let builtin = written >> 9 & 0x3f_ffff;
    let kind = match c.vm.native_cell(value) {
        Some(NativeCell::String(_)) => "string",
        Some(NativeCell::Symbol(_)) => "symbol",
        Some(_) => "object",
        None if value == super::UNDEF => "undefined",
        None if value == redjs::webapi::util::NULL => "null",
        None if redjs::webapi::util::dec_f64(value).is_some() => "number",
        None => "boolean",
    };
    c.fail(format!(
        "AOT builtin {builtin} returned {kind}, expected type mask {:#x}.",
        written & 0xff
    ));
}

#[skathi_macros::aot_fn]
unsafe fn prepare<const PROXY: bool>(p: *const *const RuntimeTable) {
    // SAFETY: the stub requests an allocator for the running image.
    unsafe { calls(p) }.layout.prepare_inline_allocation(PROXY);
}

pub(in crate::aot) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::PREPARE_BOUND_FUNCTION_ALLOCATION] = prepare::<false> as *const ();
    slots[op::PREPARE_PROXY_ALLOCATION] = prepare::<true> as *const ();
    super::constants::install(slots);
    slots[op::FILL_BUILTIN_VALUE] = super::host::fill_value as *const ();
    slots[op::FILL_WATCHED_BUILTIN_VALUE] = super::host::fill_value as *const ();
    slots[op::CALL_CUSTOM_GETTER] = super::host::custom_getter as *const ();
    super::control::install(slots);
    super::builder::install(slots);
    super::concat::install(slots);
    super::symbols::install(slots);
    super::module::install(slots);
    super::promises::install(slots);
    super::regexp::install(slots);
    slots[op::STOP_AT_NATIVE_RESULT] = invalid_result as *const ();
    super::objects::install(slots);
    super::proxy::install(slots);
    super::enumeration::install(slots);
    super::private::install(slots);
    super::weak_map::install(slots);
    super::strings::install(slots);
    super::classes::install(slots);
    super::checks::install(slots);
    super::arguments::install(slots);
    super::arrays::install(slots);
    super::typed::install(slots);
    super::uri::install(slots);
    super::json::install(slots);
    super::date::install(slots);
    super::errors::install(slots);
    super::numbers::install(slots);
    super::collections::install(slots);
    super::keyed::install(slots);
    super::intrinsics::install(slots);
    super::instanceof::install(slots);
    slots[op::NEW_CLOSURE_SLOW] = new_closure as *const ();
    slots[op::MOVE_CLOSURE_TO_HEAP] = move_closure as *const ();
    slots[op::BARRIER_SLOW] = barrier as *const ();
    slots[op::REMEMBER_ELEMENT] = remember_element as *const ();
    slots[op::REMEMBER_OBJECTS] = remember_objects as *const ();
    slots[op::FILL_SITE_CACHE] = fill_site_cache as *const ();
    slots[op::FILL_SITE_ANSWERS] = fill_site_answers as *const ();
    slots[op::CLAIM_READ_GROUP_ROW] = claim_read_group as *const ();
    slots[op::NON_CONSTRUCTOR_HOST_FUNCTION] = super::host::non_constructor as *const ();
    slots[op::CALL_LINK_INFO_FOR_CALL] = std::ptr::addr_of!(super::host::CALL_LINK).cast();
}
