use crate::engine::VirtualProtect;
use sk_windows::raw::{AddVectoredExceptionHandler, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS};
pub(super) const PAGE_SIZE: usize = 4096;
const PAGE_READWRITE: u32 = 4;
const PAGE_GUARD: u32 = 0x100;
const GUARD_PAGE_VIOLATION: u32 = 0x80000001;
const CONTINUE_EXECUTION: i32 = -1;

pub(super) fn install() -> bool {
    // SAFETY: this handler lives as long as the standalone executable.
    unsafe { !AddVectoredExceptionHandler(1, Some(on_poll)).is_null() }
}

pub(super) unsafe fn protect(page: usize, interrupt: bool) -> bool {
    let access = if interrupt {
        PAGE_READWRITE | PAGE_GUARD
    } else {
        PAGE_READWRITE
    };
    // SAFETY: the owner has reserved this entire page for loop polls.
    unsafe { VirtualProtect(page as *mut u8, PAGE_SIZE, access, &mut 0) != 0 }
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
    // SAFETY: the faulting thread owns the machine context for this exception.
    let context = unsafe { &mut *(*info).ContextRecord };
    // SAFETY: these are the access address and register values at the fault.
    let Some((pc, sp)) = (unsafe {
        super::resume_x64(
            record.ExceptionInformation[1],
            context.Rip as usize,
            context.R13 as usize,
            context.Rsp as usize,
        )
    }) else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    context.Rip = pc;
    context.Rsp = sp;
    context.Rax = 0;
    CONTINUE_EXECUTION
}
