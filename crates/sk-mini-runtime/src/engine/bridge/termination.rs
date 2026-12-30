use super::Vm;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

#[cfg_attr(windows, path = "termination/windows.rs")]
#[cfg_attr(unix, path = "termination/unix.rs")]
mod platform;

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
            if !unsafe { platform::protect(self.page, true) } {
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
            if !unsafe { platform::protect(self.page, false) } {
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
    stack: (usize, usize),
    saved: *const *mut (),
}

thread_local! {
    static CURRENT: Cell<Option<Poll>> = const { Cell::new(None) };
}

#[cfg(target_arch = "x86_64")]
unsafe fn resume_x64(address: usize, pc: usize, instance: usize, sp: usize) -> Option<(u64, u64)> {
    let poll = CURRENT.get()?;
    // SAFETY: this worker clears CURRENT before releasing its signal and mapped code.
    let signal = unsafe { &*poll.signal };
    let offset = address.wrapping_sub(signal.page);
    if !matches!(offset, 0 | 4 | 8)
        || instance != signal.page + (1 << 20)
        || pc.wrapping_sub(poll.code) > poll.len - 7
        || !signal.requested.load(Ordering::Acquire)
    {
        return None;
    }
    // SAFETY: verify the exact seven-byte LoopPoll load inside the mapped executable.
    let bytes = unsafe { (pc as *const [u8; 7]).read() };
    if bytes != [0x45, 0x8b, 0x9d, offset as u8, 0, 0xf0, 0xff] {
        return None;
    }
    // SAFETY: invoke and resume both save the return slot before entering the image.
    let slot = unsafe { (*poll.saved).cast::<u64>() };
    if !slot.is_aligned()
        || slot.addr() <= sp
        || slot.addr() < poll.stack.0
        || slot.addr() > poll.stack.1.saturating_sub(8)
    {
        return None;
    }
    // SAFETY: discard only image frames and resume at the saved host label.
    Some((unsafe { slot.read() }, slot.wrapping_add(1) as u64))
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
        if !*INSTALLED.get_or_init(platform::install) {
            return Err("Cannot install the worker loop poll handler.".into());
        }
        if !page.addr().is_multiple_of(platform::PAGE_SIZE) || len < 7 {
            return Err("Invalid worker poll page or executable range.".into());
        }
        let signal = &mut self.bridge.termination;
        Arc::get_mut(signal).unwrap().page = page as usize;
        CURRENT.set(Some(Poll {
            signal: Arc::as_ptr(signal),
            code: self.code.0 as usize,
            stack: crate::engine::stack_limits(),
            len,
            saved,
        }));
        Ok(())
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn only_requested_worker_polls_resume_the_host_stack() {
    let code = [0x45u8, 0x8b, 0x9d, 4, 0, 0xf0, 0xff];
    let signal = Signal {
        page: 0x1000,
        ..Signal::default()
    };
    let mut slot = 42u64;
    let saved = (&raw mut slot).cast::<()>();
    let pc = code.as_ptr().addr();
    let instance = signal.page + (1 << 20);
    let sp = saved.addr() - 8;
    CURRENT.set(Some(Poll {
        signal: &signal,
        code: pc,
        len: code.len(),
        stack: crate::engine::stack_limits(),
        saved: &saved,
    }));
    // SAFETY: the published poll borrows this frame's live instruction and return slot.
    unsafe {
        let address = signal.page + 4;
        assert_eq!(resume_x64(address, pc, instance, sp), None);
        signal.forbid();
        assert_eq!(resume_x64(signal.page, pc, instance, sp), None);
        assert_eq!(resume_x64(address, pc + 1, instance, sp), None);
        assert_eq!(resume_x64(address, pc, instance + 8, sp), None);
        assert_eq!(resume_x64(address, pc, instance, saved.addr()), None);
        assert_eq!(
            resume_x64(address, pc, instance, sp),
            Some((42, (sp + 16) as u64))
        );
    }
    CURRENT.set(None);
}
