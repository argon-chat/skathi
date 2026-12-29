use super::Vm;
use crate::engine::VirtualProtect;
use sk_windows::raw::{AddVectoredExceptionHandler, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS};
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
            if unsafe { VirtualProtect(self.page as *mut u8, PAGE_SIZE, PAGE_READWRITE, &mut 0) }
                == 0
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
