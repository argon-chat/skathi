use std::ffi::{c_char, c_int, c_void, CString};
use std::fmt::Write as _;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

use super::report::{Cause, Module, Text};
use super::slot::Slot;
use super::{report, state, FAULT_LIMIT, PREPARING};

#[cfg(target_os = "linux")]
#[path = "elf.rs"]
mod binary;
#[cfg(target_os = "macos")]
#[path = "macho.rs"]
mod binary;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod binary {
    pub fn module_at(_: usize) -> Option<super::Module> {
        None
    }
    pub fn walk(_: &super::Registers, _: usize, _: &mut dyn FnMut(usize, bool)) {}
}

pub use binary::{module_at, walk};
#[cfg(target_os = "linux")]
pub use binary::{set_native_images, NativeImage};

#[cfg(target_os = "linux")]
#[path = "core_dump.rs"]
pub mod core_dump;

#[cfg(target_arch = "x86_64")]
pub mod reg {
    /// DWARF's numbers.
    pub const FRAME: usize = 6;
    pub const STACK: usize = 7;
    pub const PC: usize = 16;
    pub const COUNT: usize = 17;
}
#[cfg(target_arch = "aarch64")]
pub mod reg {
    /// DWARF's numbers, with the program counter after them.
    pub const FRAME: usize = 29;
    pub const LINK: usize = 30;
    pub const STACK: usize = 31;
    pub const PC: usize = 32;
    pub const COUNT: usize = 33;
}

#[derive(Clone, Copy)]
pub struct Registers(pub [usize; reg::COUNT]);

pub struct NativePath(CString);

pub fn native_path(path: &Path) -> NativePath {
    NativePath(CString::new(path.as_os_str().as_bytes()).unwrap_or_default())
}

pub fn make_folder(path: &NativePath) {
    // SAFETY: a NUL-terminated path.
    unsafe { libc::mkdir(path.0.as_ptr(), 0o700) };
}

pub fn modified(path: &NativePath) -> u64 {
    let mut found = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: a NUL-terminated path and room for the answer, read only when it was given.
    unsafe {
        if libc::stat(path.0.as_ptr(), found.as_mut_ptr()) != 0 {
            return 0;
        }
        found.assume_init().st_mtime as u64
    }
}

pub struct Sink(c_int);

impl Sink {
    fn open(path: &NativePath, how: c_int) -> Option<Sink> {
        // SAFETY: a NUL-terminated path; the descriptor is closed on drop.
        let file = unsafe {
            libc::open(
                path.0.as_ptr(),
                libc::O_WRONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | how,
                0o600,
            )
        };
        (file >= 0).then_some(Sink(file))
    }

    pub fn create_new(path: &NativePath) -> Option<Sink> {
        Sink::open(path, libc::O_CREAT | libc::O_EXCL)
    }

    pub fn replace(path: &NativePath) -> Option<Sink> {
        Sink::open(path, libc::O_CREAT | libc::O_TRUNC)
    }

    pub fn append(path: &NativePath) -> Option<Sink> {
        Sink::open(path, libc::O_APPEND)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        write_all(self.0, bytes);
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe { libc::close(self.0) };
    }
}

fn write_all(file: c_int, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        // SAFETY: the buffer is readable for its length.
        let n = unsafe { libc::write(file, bytes.as_ptr().cast(), bytes.len()) };
        if n <= 0 {
            return;
        }
        bytes = &bytes[n as usize..];
    }
}

pub fn to_stderr(text: &str) {
    write_all(libc::STDERR_FILENO, text.as_bytes());
}

pub fn thread_id() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut id = 0;
        // SAFETY: 0 is the calling thread.
        unsafe { libc::pthread_threadid_np(0, &mut id) };
        id
    }
    #[cfg(target_os = "linux")]
    // SAFETY: no arguments.
    unsafe {
        libc::syscall(libc::SYS_gettid) as u64
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    0
}

/// The registers a caller's frame is found by, as they are where this is inlined.
#[inline(always)]
pub fn capture() -> Registers {
    let mut r = [0usize; reg::COUNT];
    // SAFETY: stores registers into the array and changes nothing else.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!(
            "mov [{r} + 24], rbx",
            "mov [{r} + 48], rbp",
            "mov [{r} + 56], rsp",
            "mov [{r} + 96], r12",
            "mov [{r} + 104], r13",
            "mov [{r} + 112], r14",
            "mov [{r} + 120], r15",
            "lea {t}, [rip]",
            "mov [{r} + 128], {t}",
            r = in(reg) r.as_mut_ptr(),
            t = out(reg) _,
            options(nostack, preserves_flags),
        );
    }
    // SAFETY: as above.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!(
            "stp x19, x20, [{r}, #152]",
            "stp x21, x22, [{r}, #168]",
            "stp x23, x24, [{r}, #184]",
            "stp x25, x26, [{r}, #200]",
            "stp x27, x28, [{r}, #216]",
            "stp x29, x30, [{r}, #232]",
            "mov {t}, sp",
            "str {t}, [{r}, #248]",
            "adr {t}, .",
            "str {t}, [{r}, #256]",
            r = in(reg) r.as_mut_ptr(),
            t = out(reg) _,
            options(nostack, preserves_flags),
        );
    }
    Registers(r)
}

const SIGNALS: [(c_int, &str); 7] = [
    (libc::SIGSEGV, "SIGSEGV"),
    (libc::SIGBUS, "SIGBUS"),
    (libc::SIGILL, "SIGILL"),
    (libc::SIGFPE, "SIGFPE"),
    (libc::SIGTRAP, "SIGTRAP"),
    (libc::SIGABRT, "SIGABRT"),
    (libc::SIGSYS, "SIGSYS"),
];

/// What was installed before: a fault is theirs after the report.
static mut PREVIOUS: [MaybeUninit<libc::sigaction>; SIGNALS.len()] =
    [MaybeUninit::uninit(); SIGNALS.len()];

/// The write end wakes the reporting thread; the other pipe answers.
static WAKE: AtomicI32 = AtomicI32::new(-1);
static DONE: AtomicI32 = AtomicI32::new(-1);
static ANSWER: AtomicI32 = AtomicI32::new(-1);
static PROCESS: AtomicI32 = AtomicI32::new(0);
static REPORTER: AtomicU64 = AtomicU64::new(0);
/// The thread whose fault is reported: the first one, as the process ends with it.
static FAULTED: AtomicU64 = AtomicU64::new(0);
static FAULT: Slot<Fault> = Slot::new();

struct Fault {
    signal: c_int,
    info: *const libc::siginfo_t,
    context: *const c_void,
    thread: u64,
}

/// What a report needs of a [`Fault`], whose thread goes on once it has waited long enough.
struct Taken {
    signal: c_int,
    /// Of the two signals that have one.
    address: Option<usize>,
    registers: Registers,
    thread: u64,
}

impl Fault {
    fn copy(&self) -> Taken {
        let has_address = matches!(self.signal, libc::SIGSEGV | libc::SIGBUS);
        Taken {
            signal: self.signal,
            // SAFETY: the record of a signal whose thread waits; `si_addr` is set for these two.
            address: has_address.then(|| unsafe { (*self.info).si_addr() } as usize),
            // SAFETY: the context of a signal whose thread waits.
            registers: unsafe { binary_registers(self.context) },
            thread: self.thread,
        }
    }
}

fn pipe() -> Option<(c_int, c_int)> {
    let mut ends = [0; 2];
    // SAFETY: room for two descriptors, kept for the life of the process.
    unsafe {
        if libc::pipe(ends.as_mut_ptr()) != 0 {
            return None;
        }
        for end in ends {
            libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    Some((ends[0], ends[1]))
}

pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let (Some((wait, wake)), Some((answer, done))) = (pipe(), pipe()) else {
            return;
        };
        ANSWER.store(answer, Ordering::Release);
        DONE.store(done, Ordering::Release);
        // SAFETY: always callable.
        PROCESS.store(unsafe { libc::getpid() }, Ordering::Release);
        let started = std::thread::Builder::new()
            .name("sk-crash".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                REPORTER.store(thread_id(), Ordering::Release);
                let mut byte = 0u8;
                loop {
                    // SAFETY: one byte into a local; the pipe is never closed.
                    if unsafe { libc::read(wait, (&raw mut byte).cast(), 1) } != 1 {
                        continue;
                    }
                    match FAULT.take(Fault::copy) {
                        Some(fault) => {
                            report_fault(&fault);
                            #[cfg(target_os = "linux")]
                            core_dump::leave_out_unused_memory();
                            write_all(done, &[1]);
                        }
                        None => super::prepare_as_reporter(),
                    }
                }
            });
        if started.is_err() {
            return;
        }
        WAKE.store(wake, Ordering::Release);
        for (index, (signal, _)) in SIGNALS.iter().enumerate() {
            // SAFETY: a handler with `SA_SIGINFO`'s signature; the slot is written before a fault
            // can read it, as nothing else installs this handler.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_signal as *const () as usize;
                action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
                libc::sigemptyset(&mut action.sa_mask);
                let slot = (*std::ptr::addr_of_mut!(PREVIOUS))[index].as_mut_ptr();
                libc::sigaction(*signal, &action, slot);
            }
        }
    });
}

pub fn wake_to_prepare() -> bool {
    let wake = WAKE.load(Ordering::Acquire);
    if wake < 0 {
        return false;
    }
    write_all(wake, &[0]);
    true
}

fn report_fault(fault: &Taken) {
    let Some(state) = state() else {
        return;
    };
    let mut line = [0; 200];
    let mut text = Text {
        to: &mut line,
        len: 0,
    };
    let name = SIGNALS
        .iter()
        .find(|(s, _)| *s == fault.signal)
        .map_or("signal", |(_, name)| name);
    let _ = text.write_str(name);
    if let Some(address) = fault.address {
        let _ = write!(text, " at 0x{address:x}");
    }
    let length = text.len;
    report::write(
        state,
        &Cause::Fault(std::str::from_utf8(&line[..length]).unwrap_or("")),
        &fault.registers,
        (fault.thread, ""),
    );
}

/// # Safety
/// `context` is the `ucontext_t` a signal handler was given.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
unsafe fn binary_registers(context: *const c_void) -> Registers {
    let g = unsafe { &(*context.cast::<libc::ucontext_t>()).uc_mcontext.gregs };
    let at = |r: c_int| g[r as usize] as usize;
    Registers([
        at(libc::REG_RAX),
        at(libc::REG_RDX),
        at(libc::REG_RCX),
        at(libc::REG_RBX),
        at(libc::REG_RSI),
        at(libc::REG_RDI),
        at(libc::REG_RBP),
        at(libc::REG_RSP),
        at(libc::REG_R8),
        at(libc::REG_R9),
        at(libc::REG_R10),
        at(libc::REG_R11),
        at(libc::REG_R12),
        at(libc::REG_R13),
        at(libc::REG_R14),
        at(libc::REG_R15),
        at(libc::REG_RIP),
    ])
}

/// # Safety
/// As above.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
unsafe fn binary_registers(context: *const c_void) -> Registers {
    let m = unsafe { &(*context.cast::<libc::ucontext_t>()).uc_mcontext };
    let mut r = [0; reg::COUNT];
    for (to, from) in r.iter_mut().zip(m.regs) {
        *to = from as usize;
    }
    r[reg::STACK] = m.sp as usize;
    r[reg::PC] = m.pc as usize;
    Registers(r)
}

/// # Safety
/// As above.
#[cfg(target_os = "macos")]
unsafe fn binary_registers(context: *const c_void) -> Registers {
    let s = unsafe { &(*(*context.cast::<libc::ucontext_t>()).uc_mcontext).__ss };
    let mut r = [0; reg::COUNT];
    #[cfg(target_arch = "aarch64")]
    {
        r[reg::FRAME] = s.__fp as usize;
        r[reg::LINK] = s.__lr as usize;
        r[reg::STACK] = s.__sp as usize;
        r[reg::PC] = s.__pc as usize;
    }
    #[cfg(target_arch = "x86_64")]
    {
        r[reg::FRAME] = s.__rbp as usize;
        r[reg::STACK] = s.__rsp as usize;
        r[reg::PC] = s.__rip as usize;
    }
    Registers(r)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
unsafe fn binary_registers(_: *const c_void) -> Registers {
    Registers([0; reg::COUNT])
}

fn monotonic_ms() -> i64 {
    // SAFETY: a plain struct for an async-signal-safe call to fill.
    let now = unsafe {
        let mut now: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now);
        now
    };
    now.tv_sec as i64 * 1000 + now.tv_nsec as i64 / 1_000_000
}

/// Waits until one of `ends` is readable or [`FAULT_LIMIT`] is over. A signal ends `poll` early.
fn wait(ends: &mut [libc::pollfd]) {
    let deadline = monotonic_ms() + FAULT_LIMIT.as_millis() as i64;
    loop {
        let left = deadline - monotonic_ms();
        // SAFETY: async-signal-safe, on a slice of its own length.
        if left <= 0 || unsafe { libc::poll(ends.as_mut_ptr(), ends.len() as _, left as c_int) } > 0
        {
            return;
        }
    }
}

/// Hands the fault to the reporting thread and waits: this may run on a small alternate stack.
fn hand_over(fault: &Fault) {
    let me = fault.thread;
    // SAFETY: async-signal-safe calls on descriptors that are never closed.
    unsafe {
        // A forked child has no reporting thread.
        if libc::getpid() != PROCESS.load(Ordering::Acquire) {
            return;
        }
        if me == REPORTER.load(Ordering::Acquire) {
            if PREPARING.load(Ordering::Acquire) {
                return;
            }
            FAULT.clear();
            // The report itself faulted: what is written stays, and the first fault goes on.
            write_all(DONE.load(Ordering::Acquire), &[1]);
            loop {
                libc::pause();
            }
        }
        if let Err(first) = FAULTED.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
            if first != me {
                // The process ends with the first fault, once its report is written.
                wait(&mut []);
            }
            return;
        }
        FAULT.put(fault);
        write_all(WAKE.load(Ordering::Acquire), &[0]);
        wait(&mut [libc::pollfd {
            fd: ANSWER.load(Ordering::Acquire),
            events: libc::POLLIN,
            revents: 0,
        }]);
        FAULT.take_back(fault, || {
            libc::poll(null_mut(), 0, 1);
        });
    }
}

unsafe extern "C" fn on_signal(signal: c_int, info: *mut libc::siginfo_t, context: *mut c_void) {
    hand_over(&Fault {
        signal,
        info,
        context,
        thread: thread_id(),
    });
    let Some(index) = SIGNALS.iter().position(|(s, _)| *s == signal) else {
        return;
    };
    // SAFETY: written before this handler was installed; what it holds has the kernel's contract.
    unsafe {
        let previous = (*std::ptr::addr_of!(PREVIOUS))[index].assume_init();
        let handler = previous.sa_sigaction;
        if handler == libc::SIG_DFL || handler == libc::SIG_IGN {
            let mut default: libc::sigaction = std::mem::zeroed();
            default.sa_sigaction = libc::SIG_DFL;
            libc::sigaction(signal, &default, null_mut());
            // Delivered when this handler returns: the signal is blocked until then.
            libc::raise(signal);
        } else if previous.sa_flags & libc::SA_SIGINFO != 0 {
            let chained: unsafe extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void) =
                std::mem::transmute(handler);
            chained(signal, info, context);
        } else {
            let chained: unsafe extern "C" fn(c_int) = std::mem::transmute(handler);
            chained(signal);
        }
    }
}

/// The file name of a path the loader gave.
///
/// # Safety
/// `path` is NUL-terminated.
unsafe fn push_file_name(module: &mut Module, path: *const c_char) {
    let path = unsafe { std::ffi::CStr::from_ptr(path) }.to_bytes();
    let name = path.rsplit(|b| *b == b'/').next().unwrap_or(path);
    for chunk in name.utf8_chunks() {
        chunk.valid().chars().for_each(|c| module.push_name(c));
        if !chunk.invalid().is_empty() {
            module.push_name('?');
        }
    }
}
