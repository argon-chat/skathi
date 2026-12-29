use super::{
    errors,
    operations::{active_calls, calls},
    side, Calls, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::{
    abi::{builtin, op},
    cell::NativeCell,
};
#[cfg(test)]
mod tests;

type Ptr = *const *const RuntimeTable;
const EVAL_DISABLED: &str = "JavaScript source evaluation is disabled in mini. Compile the code ahead of time or use sk build --aot.";

fn eval_error(c: &mut Calls<'_>) -> u64 {
    match errors::make(c, builtin::EvalError.id, EVAL_DISABLED) {
        Ok(v) => errors::throw(c, v),
        Err(e) => c.fail(e),
    }
}

unsafe extern "sysv64" fn check_eval(p: Ptr) -> u64 {
    // SAFETY: this operation runs in the current realm.
    eval_error(unsafe { calls(p) })
}

unsafe extern "sysv64" fn direct_eval(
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

unsafe extern "sysv64" fn reserved<const SLOT: usize>() {
    // SAFETY: the two trap entries have no argument ABI, only the pinned current instance.
    unsafe { active_calls() }.fail(format!(
        "AOT image called reserved entry {}. Rebuild the image.",
        super::super::table::entry_label(SLOT)
    ));
}

unsafe extern "system" {
    fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
}

impl super::Instance<'_> {
    pub(crate) fn enable_worker_termination(&mut self) -> Result<(), String> {
        // AOTInstanceLayout reserves the first 16 KiB of the 1 MiB prefix for loop polls.
        // Align the storage before prepare publishes any pointers into it.
        const PREFIX: usize = (1 << 20) / 8;
        const PAGE: usize = 4096;
        let layout = &mut self.layout;
        let words = &mut layout.words;
        let end = words.len();
        words.reserve_exact(PAGE / 8);
        let shift = words.as_ptr().align_offset(PAGE);
        words.resize(end + shift, 0);
        words.copy_within(..end, shift);
        layout.base += shift;
        layout.statics = layout.statics.start + shift..layout.statics.end + shift;
        let page = layout.base - PREFIX;
        if page < layout.statics.end
            || page + PAGE / 8 > layout.base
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
    let (mut low, mut high) = (0, 0);
    // SAFETY: Windows writes two pointer-sized stack limits for the executing thread.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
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
    // Mini collects at turn boundaries, when there are no untraced image registers.
    0
}

unsafe extern "sysv64" fn before(p: Ptr, sp: usize) -> u64 {
    // SAFETY: the entry stub supplies its caller's stack pointer.
    poll(unsafe { calls(p) }, sp)
}

unsafe extern "sysv64" fn slow(p: Ptr) -> u64 {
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

unsafe extern "sysv64" fn resume(p: Ptr, address: usize) -> OperationResult {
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

unsafe extern "sysv64" fn bytes(p: Ptr, address: usize) -> OperationResult {
    // SAFETY: the raw pair is returned in rax and rdx, both words describe the frame.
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
