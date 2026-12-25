use std::ffi::c_void;
use std::fmt::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, Ordering};
use std::sync::OnceLock;

use sk_windows::raw::{
    AddVectoredExceptionHandler, CloseHandle, CreateEventW, CreateFileW, GetCurrentThreadId,
    SetUnhandledExceptionFilter, WaitForSingleObject, WriteFile, CONTEXT, CREATE_ALWAYS,
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, EXCEPTION_RECORD, FILE_ATTRIBUTE_NORMAL,
    FILE_SHARE_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LPTOP_LEVEL_EXCEPTION_FILTER,
    OPEN_EXISTING,
};

use super::report::{Cause, Module, Text};
use super::slot::Slot;
use super::{report, state, FAULT_LIMIT, PREPARING};

const CREATE_NEW: u32 = 1;
const FILE_APPEND_DATA: u32 = 4;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;
const SIGABRT: i32 = 22;
#[cfg(target_arch = "x86_64")]
const UNW_FLAG_EHANDLER: u32 = 1;

#[repr(C)]
struct FileAttributes {
    attributes: u32,
    created: [u32; 2],
    accessed: [u32; 2],
    written: [u32; 2],
    size: [u32; 2],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateDirectoryW(path: *const u16, security: *const c_void) -> i32;
    fn GetFileAttributesExW(path: *const u16, level: i32, out: *mut FileAttributes) -> i32;
    fn GetStdHandle(which: u32) -> HANDLE;
    fn GetTickCount64() -> u64;
    fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
    fn SetEvent(event: HANDLE) -> i32;
    fn Sleep(ms: u32);
}

#[cfg(target_arch = "x86_64")]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn RtlCaptureContext(context: *mut CONTEXT);
    fn RtlLookupFunctionEntry(pc: u64, base: *mut u64, history: *mut c_void) -> *const [u32; 3];
    fn RtlVirtualUnwind(
        handler: u32,
        base: u64,
        pc: u64,
        function: *const [u32; 3],
        context: *mut CONTEXT,
        handler_data: *mut *mut c_void,
        establisher_frame: *mut u64,
        context_pointers: *mut c_void,
    ) -> *mut c_void;
}

type SignalHandler = Option<unsafe extern "C" fn(i32)>;

unsafe extern "C" {
    fn signal(signal: i32, handler: SignalHandler) -> SignalHandler;
    fn _set_purecall_handler(
        handler: Option<unsafe extern "C" fn()>,
    ) -> Option<unsafe extern "C" fn()>;
    fn abort() -> !;
}

/// NUL-terminated.
pub struct NativePath(Vec<u16>);

pub fn native_path(path: &Path) -> NativePath {
    NativePath(path.as_os_str().encode_wide().chain(Some(0)).collect())
}

pub fn make_folder(path: &NativePath) {
    // SAFETY: a NUL-terminated path.
    unsafe { CreateDirectoryW(path.0.as_ptr(), null()) };
}

pub fn modified(path: &NativePath) -> u64 {
    // SAFETY: a plain struct the call fills; level 0 is the one it describes.
    unsafe {
        let mut found: FileAttributes = std::mem::zeroed();
        if GetFileAttributesExW(path.0.as_ptr(), 0, &mut found) == 0 {
            return 0;
        }
        u64::from(found.written[1]) << 32 | u64::from(found.written[0])
    }
}

pub struct Sink(HANDLE);

impl Sink {
    fn open(path: &NativePath, access: u32, how: u32) -> Option<Sink> {
        // SAFETY: a NUL-terminated path; the handle is closed on drop.
        let file = unsafe {
            CreateFileW(
                path.0.as_ptr(),
                access,
                FILE_SHARE_READ,
                null(),
                how,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        (file != INVALID_HANDLE_VALUE).then_some(Sink(file))
    }

    pub fn create_new(path: &NativePath) -> Option<Sink> {
        Sink::open(path, GENERIC_WRITE, CREATE_NEW)
    }

    pub fn replace(path: &NativePath) -> Option<Sink> {
        Sink::open(path, GENERIC_WRITE, CREATE_ALWAYS)
    }

    pub fn append(path: &NativePath) -> Option<Sink> {
        Sink::open(path, FILE_APPEND_DATA, OPEN_EXISTING)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        write_handle(self.0, bytes);
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

fn write_handle(file: HANDLE, bytes: &[u8]) {
    let mut written = 0;
    // SAFETY: the buffer is readable for its length.
    unsafe {
        WriteFile(
            file,
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut written,
            null_mut(),
        )
    };
}

pub fn to_stderr(text: &str) {
    // SAFETY: no arguments to get wrong; the handle is the process's.
    write_handle(unsafe { GetStdHandle(STD_ERROR_HANDLE) }, text.as_bytes());
}

pub fn thread_id() -> u64 {
    // SAFETY: always callable.
    u64::from(unsafe { GetCurrentThreadId() })
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Aligned(CONTEXT);

pub struct Registers {
    context: Aligned,
    stack: (usize, usize),
}

fn stack_limits() -> (usize, usize) {
    let (mut low, mut high) = (0, 0);
    // SAFETY: reads this thread's TEB into two locals.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    (low, high)
}

#[inline(always)]
pub fn capture() -> Registers {
    let mut context = Aligned(CONTEXT::default());
    #[cfg(target_arch = "x86_64")]
    // SAFETY: an aligned context to fill.
    unsafe {
        RtlCaptureContext(&mut context.0)
    };
    Registers {
        context,
        stack: stack_limits(),
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub fn walk(_: &Registers, _: usize, _: &mut dyn FnMut(usize, bool)) {}

#[cfg(target_arch = "x86_64")]
enum Step {
    /// By the unwind records, with the handler data of a frame that has a handler.
    Unwound(Option<*const u32>),
    /// Through code without records, by its frame pointer.
    Generated,
    End,
}

/// Turns the context of a frame into its caller's.
#[cfg(target_arch = "x86_64")]
fn step(context: &mut CONTEXT, (low, high): (usize, usize), first: bool) -> Step {
    let in_stack = |p: u64| p as usize >= low && (p as usize) < high - 64 && p.is_multiple_of(8);
    // SAFETY: only for addresses `in_stack` accepted, on a thread that is not running past them.
    let word = |p: u64| unsafe { *(p as *const u64) };
    let (pc, before) = (context.Rip, context.Rsp);
    if !in_stack(before) {
        return Step::End;
    }
    // A return address can be past the end of a function that ends in a call.
    let inside = pc - u64::from(!first);
    let mut base = 0;
    // SAFETY: an out pointer and no history table.
    let entry = unsafe { RtlLookupFunctionEntry(inside, &mut base, null_mut()) };
    if !entry.is_null() {
        // SAFETY: the record and what it names are in the mapped module at `base`.
        let frame_register = unsafe {
            let info = base + u64::from((*entry)[2] & !1);
            *((info + 3) as *const u8) & 15
        };
        // SAFETY: the integer registers are consecutive, in the order unwind records number them.
        let frame = unsafe { *(&raw const context.Rax).add(frame_register as usize) };
        if frame_register == 0 || in_stack(frame & !15) {
            let (mut data, mut establisher) = (null_mut(), 0);
            // SAFETY: the context describes a frame of this stack, its pointers checked above.
            let handler = unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_EHANDLER,
                    base,
                    pc,
                    entry,
                    context,
                    &mut data,
                    &mut establisher,
                    null_mut(),
                )
            };
            return if context.Rsp > before {
                Step::Unwound((!handler.is_null()).then_some(data.cast_const().cast()))
            } else {
                Step::End
            };
        }
    } else if first {
        // A leaf function has neither a record nor a frame; generated code has a frame.
        let caller = word(before);
        let mut base = 0;
        // SAFETY: as above.
        if !unsafe { RtlLookupFunctionEntry(caller, &mut base, null_mut()) }.is_null() {
            context.Rip = caller;
            context.Rsp = before + 8;
            return Step::Unwound(None);
        }
    }
    let frame = context.Rbp;
    if !in_stack(frame) || frame < before {
        return Step::End;
    }
    context.Rip = word(frame + 8);
    context.Rsp = frame + 16;
    context.Rbp = word(frame);
    Step::Generated
}

/// The unwind records where there are some; the frame pointer through JIT code and the engine's
/// interpreter, which have none and keep one.
#[cfg(target_arch = "x86_64")]
pub fn walk(registers: &Registers, limit: usize, emit: &mut dyn FnMut(usize, bool)) {
    let mut at = registers.context;
    for depth in 0..limit {
        if at.0.Rip == 0 {
            return;
        }
        emit(at.0.Rip as usize, true);
        if matches!(step(&mut at.0, registers.stack, depth == 0), Step::End) {
            return;
        }
    }
}

/// Whether the system's search for a handler ends at generated code: it has no unwind records, so the
/// search never gets to the unhandled-exception filter and the process ends without calling it.
#[cfg(target_arch = "x86_64")]
fn search_is_cut_off(registers: &Registers) -> bool {
    let mut at = registers.context;
    for depth in 0..4 * super::FRAMES {
        let pc = at.0.Rip;
        match step(&mut at.0, registers.stack, depth == 0) {
            Step::Unwound(Some(data)) if has_except_block(data, pc as usize) => return false,
            Step::Unwound(_) => {}
            Step::Generated => return true,
            Step::End => return false,
        }
    }
    false
}

#[cfg(not(target_arch = "x86_64"))]
fn search_is_cut_off(_: &Registers) -> bool {
    false
}

/// Whether handler data is a table of `__try` scopes with an `__except` around `pc`. That of a C++
/// function starts with an image offset instead of a count.
#[cfg(target_arch = "x86_64")]
fn has_except_block(data: *const u32, pc: usize) -> bool {
    let Some(module) = module_at(pc) else {
        return false;
    };
    let offset = (pc - module.base) as u32;
    // SAFETY: handler data is in its module's read-only data, which goes on past so short a table.
    unsafe {
        let count = *data;
        count <= 32
            && (0..count as usize).any(|i| {
                let scope = data.add(1 + i * 4);
                (*scope..*scope.add(1)).contains(&offset) && *scope.add(3) != 0
            })
    }
}

/// Finds the module by the loader's own list, read without its lock: the thread that holds the lock
/// may be the one that crashed.
#[cfg(target_arch = "x86_64")]
pub fn module_at(pc: usize) -> Option<Module> {
    // SAFETY: the documented start of the PEB and the loader's list, whose entries stay mapped while
    // their module is; the count bounds a list that changes meanwhile.
    unsafe {
        let peb: *const u8;
        std::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, pure, readonly));
        let loader = *peb.add(0x18).cast::<*const u8>();
        let head = loader.add(0x20).cast::<*const u8>();
        let mut entry = *head;
        for _ in 0..1024 {
            if entry.is_null() || entry == head.cast() {
                return None;
            }
            let base = *entry.add(0x20).cast::<usize>();
            let size = *entry.add(0x30).cast::<u32>() as usize;
            if base != 0 && pc >= base && pc - base < size {
                let mut module = Module::new(base);
                let length = *entry.add(0x48).cast::<u16>() as usize / 2;
                let name = *entry.add(0x50).cast::<*const u16>();
                let name = std::slice::from_raw_parts(name, length);
                for c in char::decode_utf16(name.iter().copied()) {
                    module.push_name(c.unwrap_or('?'));
                }
                if let Some((guid, age)) = codeview(base, size) {
                    module.set_guid(guid, age);
                }
                return Some(module);
            }
            entry = *entry.cast::<*const u8>();
        }
    }
    None
}

#[cfg(not(target_arch = "x86_64"))]
pub fn module_at(_: usize) -> Option<Module> {
    None
}

/// The GUID and age of the module's `RSDS` record, by which debuggers match its PDB.
#[cfg(target_arch = "x86_64")]
fn codeview(base: usize, size: usize) -> Option<([u8; 16], u32)> {
    let read = |at: usize| -> Option<u32> {
        // SAFETY: inside the mapped image; headers and debug data are readable.
        (at + 4 <= size).then(|| unsafe { ((base + at) as *const u32).read_unaligned() })
    };
    let pe = read(0x3c)? as usize;
    let (at, length) = (read(pe + 24 + 112 + 48)?, read(pe + 24 + 112 + 52)?);
    for i in 0..length as usize / 28 {
        let entry = at as usize + i * 28;
        if read(entry + 12)? != 2 {
            continue;
        }
        let record = read(entry + 20)? as usize;
        if read(record)? != u32::from_le_bytes(*b"RSDS") {
            continue;
        }
        let mut guid = [0; 16];
        for (i, word) in guid.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *word = read(record + 4 + i * 4)?.to_le_bytes();
        }
        return Some((guid, read(record + 20)?));
    }
    None
}

static WAKE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static DONE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static REPORTER: AtomicU32 = AtomicU32::new(0);
/// The thread whose fault is reported: the first one, as the process ends with it.
static FAULTED: AtomicU32 = AtomicU32::new(0);
static FAULT: Slot<Fault> = Slot::new();
/// The answer to an early fault that the system finds a handler for.
static DECLINED: AtomicBool = AtomicBool::new(false);
static PREVIOUS: OnceLock<LPTOP_LEVEL_EXCEPTION_FILTER> = OnceLock::new();
static PREVIOUS_ABORT: AtomicUsize = AtomicUsize::new(0);

/// Small: it is on the faulting thread's stack, which may have no room left.
struct Fault {
    context: *const CONTEXT,
    stack: (usize, usize),
    thread: u32,
    /// Null for an abort.
    record: *const EXCEPTION_RECORD,
    /// Before the system looks for a handler: reported only if it will not get to `on_exception`.
    early: bool,
}

/// What a report needs of a [`Fault`], whose thread goes on once it has waited long enough.
struct Taken {
    registers: Registers,
    thread: u32,
    record: Option<EXCEPTION_RECORD>,
    early: bool,
}

impl Fault {
    /// # Safety
    /// What the system passed to a handler, which returns only once the fault was handled.
    unsafe fn of(info: *const EXCEPTION_POINTERS, early: bool) -> Fault {
        // SAFETY: by the caller.
        let (context, record) = unsafe { ((*info).ContextRecord, (*info).ExceptionRecord) };
        Fault {
            context,
            stack: stack_limits(),
            thread: thread_id() as u32,
            record,
            early,
        }
    }

    fn copy(&self) -> Taken {
        // SAFETY: the context and the record of a thread that waits meanwhile.
        let (context, record) = unsafe { (self.context.read_unaligned(), self.record.as_ref()) };
        Taken {
            registers: Registers {
                context: Aligned(context),
                stack: self.stack,
            },
            thread: self.thread,
            record: record.copied(),
            early: self.early,
        }
    }
}

pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: unnamed auto-reset events, kept for the life of the process.
        unsafe {
            WAKE.store(CreateEventW(null(), 0, 0, null()), Ordering::Release);
            DONE.store(CreateEventW(null(), 0, 0, null()), Ordering::Release);
        }
        let started = std::thread::Builder::new()
            .name("sk-crash".into())
            .stack_size(256 * 1024)
            .spawn(|| {
                REPORTER.store(thread_id() as u32, Ordering::Release);
                loop {
                    // SAFETY: an event that is never closed.
                    unsafe { WaitForSingleObject(WAKE.load(Ordering::Acquire), u32::MAX) };
                    match FAULT.take(Fault::copy) {
                        Some(fault) => {
                            let declined = fault.early && !search_is_cut_off(&fault.registers);
                            if !declined {
                                report_fault(&fault);
                            }
                            DECLINED.store(declined, Ordering::Release);
                            // SAFETY: as above.
                            unsafe { SetEvent(DONE.load(Ordering::Acquire)) };
                        }
                        None => super::prepare_as_reporter(),
                    }
                }
            });
        if started.is_err() {
            WAKE.store(null_mut(), Ordering::Release);
            return;
        }
        // SAFETY: handlers with the signatures these take. The C runtime is linked in, so this is the
        // one the engine's C++ aborts through.
        unsafe {
            let _ = PREVIOUS.set(SetUnhandledExceptionFilter(Some(on_exception)));
            // Last, after the engine's and other runtimes' own, which resolve faults they expect.
            AddVectoredExceptionHandler(0, Some(on_early_exception));
            let previous = signal(SIGABRT, Some(on_abort));
            PREVIOUS_ABORT.store(previous.map_or(0, |f| f as usize), Ordering::Release);
            let previous = _set_purecall_handler(Some(on_purecall));
            if previous.is_some() {
                _set_purecall_handler(previous);
            }
        }
    });
}

pub fn wake_to_prepare() -> bool {
    let wake = WAKE.load(Ordering::Acquire);
    // SAFETY: null or an event that is never closed.
    !wake.is_null() && unsafe { SetEvent(wake) } != 0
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
    match &fault.record {
        Some(record) => describe(&mut text, record),
        None => {
            let _ = text.write_str("abort() in native code");
        }
    }
    let length = text.len;
    report::write(
        state,
        &Cause::Fault(std::str::from_utf8(&line[..length]).unwrap_or("")),
        &fault.registers,
        (u64::from(fault.thread), ""),
    );
}

fn describe(text: &mut Text<'_>, record: &EXCEPTION_RECORD) {
    let code = record.ExceptionCode as u32;
    let name = match code {
        0xC000_0005 => "access violation",
        0xC000_0006 => "in-page error",
        0xC000_001D => "illegal instruction",
        0xC000_0025 => "noncontinuable exception",
        0xC000_008E | 0xC000_0094 => "division by zero",
        0xC000_0096 => "privileged instruction",
        0xC000_00FD => "stack overflow",
        0xC000_0374 => "heap corruption",
        0xC000_0409 => "fail fast",
        0x8000_0003 => "breakpoint",
        0xE06D_7363 => "C++ exception",
        _ => "exception",
    };
    let _ = write!(text, "{name} (0x{code:08X})");
    if matches!(code, 0xC000_0005 | 0xC000_0006) && record.NumberParameters >= 2 {
        let how = match record.ExceptionInformation[0] {
            0 => "reading",
            1 => "writing",
            _ => "executing",
        };
        let _ = write!(text, " {how} 0x{:x}", record.ExceptionInformation[1]);
    }
}

/// Hands the fault to the reporting thread and waits.
fn hand_over(fault: &Fault) {
    let me = fault.thread;
    if me == REPORTER.load(Ordering::Acquire) {
        if PREPARING.load(Ordering::Acquire) {
            return;
        }
        FAULT.clear();
        // The report itself faulted: what is written stays, and the first fault goes on.
        // SAFETY: an event that is never closed.
        unsafe {
            SetEvent(DONE.load(Ordering::Acquire));
            loop {
                Sleep(u32::MAX);
            }
        }
    }
    // SAFETY: always callable, here and in the loop.
    let started = unsafe { GetTickCount64() };
    while let Err(first) = FAULTED.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
        // The process ends with the first fault, once its report is written.
        let waited = unsafe { GetTickCount64() } - started;
        if first == me || u128::from(waited) >= FAULT_LIMIT.as_millis() {
            return;
        }
        unsafe { Sleep(1) };
    }
    // SAFETY: events that are never closed, and a fault that is taken back below.
    let answered = unsafe {
        FAULT.put(fault);
        SetEvent(WAKE.load(Ordering::Acquire));
        WaitForSingleObject(DONE.load(Ordering::Acquire), FAULT_LIMIT.as_millis() as u32) == 0
    };
    // SAFETY: always callable.
    let unread = FAULT.take_back(fault, || unsafe { Sleep(1) });
    // The system may still find a handler for this one; the next fault gets a report then.
    if (answered && DECLINED.load(Ordering::Acquire)) || (unread && fault.early) {
        FAULTED.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn on_early_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system passes valid pointers; the thread waits here while they are read.
    unsafe {
        // Only what no code raises on purpose.
        if matches!(
            (*(*info).ExceptionRecord).ExceptionCode as u32,
            0xC000_0005 | 0xC000_0006 | 0xC000_001D | 0xC000_0094 | 0xC000_0096 | 0xC000_00FD
        ) {
            hand_over(&Fault::of(info, true));
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

unsafe extern "system" fn on_exception(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system passes valid pointers; the thread waits here while they are read.
    unsafe { hand_over(&Fault::of(info, false)) };
    match PREVIOUS.get().copied().flatten() {
        // SAFETY: the filter that was installed before this one, with the same contract.
        Some(previous) => unsafe { previous(info) },
        None => EXCEPTION_CONTINUE_SEARCH,
    }
}

unsafe extern "C" fn on_abort(code: i32) {
    let registers = capture();
    hand_over(&Fault {
        context: &registers.context.0,
        stack: registers.stack,
        thread: thread_id() as u32,
        record: null(),
        early: false,
    });
    let previous = PREVIOUS_ABORT.load(Ordering::Acquire);
    // 0 and 1 are the default and "ignore"; `abort` ends the process after either.
    if previous > 1 {
        // SAFETY: the handler that was installed before, from `signal`.
        unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(i32)>(previous)(code) };
    }
}

unsafe extern "C" fn on_purecall() {
    // SAFETY: ends the process, through `on_abort`.
    unsafe { abort() }
}
