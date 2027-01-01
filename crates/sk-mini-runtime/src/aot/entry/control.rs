use super::{
    errors,
    operations::{active_calls, calls},
    side, Calls, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::{
    abi::{builtin, js, op},
    cell::NativeCell,
};
#[cfg(test)]
mod tests;

type Ptr = *const *const RuntimeTable;
const EVAL_DISABLED: &str = "JavaScript source evaluation is disabled in Mini AOT. Compile the code ahead of time or use sk build --no-aot.";

fn eval_error(c: &mut Calls<'_>) -> u64 {
    match errors::make(c, builtin::EvalError.id, EVAL_DISABLED) {
        Ok(v) => errors::throw(c, v),
        Err(e) => c.fail(e),
    }
}

pub(super) fn indirect_eval(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    if matches!(c.vm.native_cell(value), Some(NativeCell::String(_))) {
        eval_error(c);
        return Err(EVAL_DISABLED.into());
    }
    Ok(value)
}

#[skathi_macros::aot_fn]
unsafe fn check_eval(p: Ptr) -> u64 {
    // SAFETY: this operation runs in the current realm.
    eval_error(unsafe { calls(p) })
}

#[skathi_macros::aot_fn]
unsafe fn direct_eval(
    p: Ptr,
    text: u64,
    _request: u32,
    _count: u32,
    _operands: *const u64,
) -> OperationResult {
    // SAFETY: the stub holds the argument for the entire call.
    let c = unsafe { calls(p) };
    if matches!(c.vm.native_cell(text), Some(NativeCell::String(_))) {
        OperationResult {
            value: UNDEF,
            exception: eval_error(c),
        }
    } else {
        OperationResult {
            value: text,
            exception: 0,
        }
    }
}

#[skathi_macros::aot_fn]
unsafe fn reserved<const SLOT: usize>() {
    // SAFETY: the two trap entries have no argument ABI, only the pinned current instance.
    unsafe { active_calls() }.fail(format!(
        "AOT image called reserved entry {}. Rebuild the image.",
        super::super::table::entry_label(SLOT)
    ));
}

impl super::Instance<'_> {
    pub(super) fn bind_eval(&mut self) -> Result<(), String> {
        let value = self.native_function(false, crate::engine::U)?;
        let key = self.layout.intern(&self.image, "eval")?;
        self.globals.set(&mut self.vm, key, value.bits)?;
        self.bindings.intrinsics.insert(js::EVAL, value);
        let name = self.string("eval")?;
        for (property, value) in [
            ("length", redjs::webapi::util::enc_i32(1)),
            ("name", name.bits),
        ] {
            let key = self.layout.intern(&self.image, property)?;
            self.intrinsic_property(js::EVAL, key, value, super::descriptors::CONFIGURABLE);
        }
        Ok(())
    }

    pub(crate) fn enable_worker_termination(&mut self) -> Result<(), String> {
        // Align the storage before prepare publishes any pointers into it.
        const PAGE: usize = if cfg!(target_arch = "aarch64") {
            16384
        } else {
            4096
        };
        let layout = &mut self.layout;
        let words = &mut layout.words;
        let end = words.len();
        words.reserve_exact(PAGE / 8);
        let shift = words.as_ptr().align_offset(PAGE);
        words.resize(end + shift, 0);
        words.copy_within(..end, shift);
        layout.base += shift;
        layout.statics = layout.statics.start + shift..layout.statics.end + shift;
        let page = if cfg!(target_arch = "aarch64") {
            layout.base + PAGE / 8
        } else {
            layout.base - (1 << 20) / 8
        };
        if page < layout.statics.end
            || page + PAGE / 8 > words.len()
            || !words[page..page + PAGE / 8].iter().all(|&word| word == 0)
        {
            return Err("The AOT image has no separate loop poll page.".into());
        }
        let address = words.as_mut_ptr().wrapping_add(page).cast::<u8>();
        // SAFETY: this dedicated page and the boxed table outlive the VM and its termination handle.
        unsafe {
            self.vm.install_worker_poll(
                address,
                self.image.executable().len(),
                &raw const self.table.return_stack,
            )
        }
    }
}

fn poll(c: &mut Calls<'_>, stack: usize) -> u64 {
    if c.vm.terminating() {
        // The guard returns to the host without creating a catchable JS exception.
        c.failed = 1;
        return 0;
    }
    let (low, high) = crate::engine::stack_limits();
    const STACK_RESERVE: usize = 64 * 1024;
    if stack < low.saturating_add(STACK_RESERVE) || stack > high {
        return match errors::make(
            c,
            builtin::RangeError.id,
            "Maximum call stack size exceeded.",
        ) {
            Ok(v) => errors::throw(c, v),
            Err(e) => c.fail(e),
        };
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn before(p: Ptr, sp: usize) -> u64 {
    // SAFETY: the entry stub supplies its caller's stack pointer.
    poll(unsafe { calls(p) }, sp)
}

#[skathi_macros::aot_fn]
unsafe fn slow(p: Ptr) -> u64 {
    let marker = 0usize;
    // SAFETY: this operation runs on the image thread.
    poll(unsafe { calls(p) }, std::ptr::from_ref(&marker) as usize)
}

fn prologue(c: &mut Calls<'_>, address: usize) -> Option<(usize, usize, usize)> {
    let offset = address.wrapping_sub(c.vm.code.0 as usize);
    let result = side::prologue(&c.image, offset);
    if result.is_none() {
        c.fail("Unknown AOT stack check. Rebuild the image.".into());
    }
    result
}

#[skathi_macros::aot_fn]
unsafe fn resume(p: Ptr, address: usize) -> OperationResult {
    // SAFETY: the image owns the return address and code mapping until this call returns.
    let c = unsafe { calls(p) };
    let exception = poll(c, std::ptr::from_ref(&address) as usize);
    let value = if exception != 0 {
        0
    } else {
        prologue(c, address).map_or(0, |(pc, _, _)| c.vm.code.0.wrapping_add(pc) as u64)
    };
    OperationResult { value, exception }
}

#[skathi_macros::aot_fn]
unsafe fn bytes(p: Ptr, address: usize) -> OperationResult {
    // SAFETY: both words of the returned pair describe the caller's frame.
    let c = unsafe { calls(p) };
    let (_, below, above) = prologue(c, address).unwrap_or_default();
    OperationResult {
        value: below as u64,
        exception: above as u64,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::DIRECT_EVAL] = direct_eval as *const ();
    slots[op::CHECK_EVALUATION] = check_eval as *const ();
    slots[op::POLL_BEFORE_ENTERING] = before as *const ();
    slots[op::POLL_SLOW] = slow as *const ();
    slots[op::POLL_AT_PROLOGUE] = resume as *const ();
    slots[op::POLL_AT_PROLOGUE_WITHOUT_COLLECTING] = resume as *const ();
    slots[op::BYTES_ALLOCATED_AT_PROLOGUE_CHECK] = bytes as *const ();
    slots[op::ARRAY_INDEX_OF_VALUE_INT32_OR_CONTIGUOUS] =
        reserved::<{ op::ARRAY_INDEX_OF_VALUE_INT32_OR_CONTIGUOUS }> as *const ();
    slots[op::ARRAY_INCLUDES_VALUE_INT32_OR_CONTIGUOUS] =
        reserved::<{ op::ARRAY_INCLUDES_VALUE_INT32_OR_CONTIGUOUS }> as *const ();
}
