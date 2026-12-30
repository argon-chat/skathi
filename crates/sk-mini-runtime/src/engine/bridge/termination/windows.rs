use super::{Ordering, CURRENT};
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
    let (low, high) = poll.stack;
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
