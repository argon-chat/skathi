use super::OnceLock;
#[cfg(target_os = "macos")]
use super::{Ordering, CURRENT};
use libc::{c_void, sigaction, siginfo_t, ucontext_t};

#[cfg(target_os = "macos")]
pub(super) const PAGE_SIZE: usize = 16384;
#[cfg(target_os = "linux")]
pub(super) const PAGE_SIZE: usize = 4096;
#[cfg(target_os = "macos")]
const FAULT: i32 = libc::SIGBUS;
#[cfg(target_os = "linux")]
const FAULT: i32 = libc::SIGSEGV;
static PREVIOUS: OnceLock<sigaction> = OnceLock::new();

pub(super) unsafe fn protect(page: usize, interrupt: bool) -> bool {
    let access = if interrupt {
        libc::PROT_NONE
    } else {
        libc::PROT_READ | libc::PROT_WRITE
    };
    // SAFETY: the owner has reserved this entire page for loop polls.
    unsafe { libc::mprotect(page as *mut c_void, PAGE_SIZE, access) == 0 }
}

pub(super) fn install() -> bool {
    // SAFETY: publish the previous disposition before enabling our process-wide handler.
    unsafe {
        let mut action: sigaction = std::mem::zeroed();
        if sigaction(FAULT, std::ptr::null(), &mut action) != 0 || PREVIOUS.set(action).is_err() {
            return false;
        }
        action.sa_sigaction = on_fault as *const () as usize;
        action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        sigaction(FAULT, &action, std::ptr::null_mut()) == 0
    }
}

unsafe extern "C" fn on_fault(sig: i32, info: *mut siginfo_t, raw: *mut c_void) {
    // SAFETY: SA_SIGINFO supplies these records until the handler returns.
    if unsafe { on_poll(&*info, &mut *raw.cast::<ucontext_t>()) } {
        return;
    }
    let Some(previous) = PREVIOUS.get() else {
        return;
    };
    // SAFETY: chain unrelated faults using the ABI specified by the previous disposition.
    unsafe {
        match previous.sa_sigaction {
            libc::SIG_DFL => {
                sigaction(sig, previous, std::ptr::null_mut());
                libc::raise(sig);
            }
            libc::SIG_IGN => {}
            handler if previous.sa_flags & libc::SA_SIGINFO != 0 => {
                let f: unsafe extern "C" fn(i32, *mut siginfo_t, *mut c_void) =
                    std::mem::transmute(handler);
                f(sig, info, raw);
            }
            handler => {
                let f: unsafe extern "C" fn(i32) = std::mem::transmute(handler);
                f(sig);
            }
        }
    }
}

#[cfg(target_os = "linux")]
unsafe fn on_poll(info: &siginfo_t, context: &mut ucontext_t) -> bool {
    use libc::{REG_R13, REG_RAX, REG_RIP, REG_RSP};

    const SEGV_ACCERR: i32 = 2;
    if info.si_code != SEGV_ACCERR {
        return false;
    }
    let regs = &mut context.uc_mcontext.gregs;
    // SAFETY: a protection fault provides the failing address and the interrupted registers.
    let Some((pc, sp)) = (unsafe {
        super::resume_x64(
            info.si_addr().addr(),
            regs[REG_RIP as usize] as usize,
            regs[REG_R13 as usize] as usize,
            regs[REG_RSP as usize] as usize,
        )
    }) else {
        return false;
    };
    regs[REG_RIP as usize] = pc as _;
    regs[REG_RSP as usize] = sp as _;
    regs[REG_RAX as usize] = 0;
    true
}

#[cfg(target_os = "macos")]
unsafe fn on_poll(info: &siginfo_t, context: &mut ucontext_t) -> bool {
    let Some(poll) = CURRENT.get() else {
        return false;
    };
    // SAFETY: this worker clears CURRENT before releasing its signal and mapped code.
    let signal = unsafe { &*poll.signal };
    let offset = info.si_addr.addr().wrapping_sub(signal.page);
    // SAFETY: the faulting thread owns the machine context for this signal.
    let state = unsafe { &mut (*context.uc_mcontext).__ss };
    let pc = state.__pc as usize;
    if !matches!(offset, 0 | 8 | 16)
        || state.__x[26] as usize != signal.page - PAGE_SIZE
        || pc.wrapping_sub(poll.code) > poll.len - 4
        || !signal.requested.load(Ordering::Acquire)
    {
        return false;
    }
    // SAFETY: only accept an LDR Xt, [x26, #poll] within this image.
    let instruction = unsafe { (pc as *const u32).read_unaligned() };
    let load = 0xf940_0000 | (((PAGE_SIZE + offset) as u32 / 8) << 10) | (26 << 5);
    if instruction & !31 != load {
        return false;
    }
    // SAFETY: invoke and resume save their continuation before entering the image.
    let slot = unsafe { (*poll.saved).cast::<u64>() };
    if !slot.addr().is_multiple_of(16)
        || slot.addr() < state.__sp as usize
        || slot.addr() < poll.stack.0
        || slot.addr() > poll.stack.1.saturating_sub(16)
    {
        return false;
    }
    // SAFETY: the continuation restores the host registers from the active stack.
    state.__pc = unsafe { slot.read() };
    state.__sp = slot as u64;
    state.__x[0] = 0;
    true
}
