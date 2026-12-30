use super::Vm;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

#[cfg_attr(windows, path = "termination/windows.rs")]
#[cfg_attr(target_os = "macos", path = "termination/macos.rs")]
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
