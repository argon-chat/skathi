//! The JS engine's collector for `skathi:runtime`'s `gc` and the devtools `mem` command: collections,
//! the process's resident memory, and the OS's low-memory signal.

use std::ffi::c_void;
use std::time::Instant;

use sk_runtime::redjs::ffi;

pub(crate) mod pressure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Collection {
    /// The objects allocated since the last collection (JSC's Eden).
    Young,
    Full,
    /// Two full collections, then the free pages back to the OS.
    Release,
    /// [`Collection::Release`] after dropping compiled code that is not running. Code on the
    /// stack when this runs is dropped once the stack unwinds, and freed by a later collection.
    ReleaseCode,
}

/// Milliseconds taken. On the JS thread.
pub(crate) unsafe fn collect(g: *mut c_void, how: Collection) -> f64 {
    let started = Instant::now();
    // SAFETY: the caller is on the JS thread of `g`.
    unsafe {
        match how {
            Collection::Young => ffi::redjs_gc(g, 1),
            Collection::Full => ffi::redjs_gc(g, 0),
            Collection::Release => ffi::redjs_release_memory(g),
            Collection::ReleaseCode => ffi::redjs_release_memory_and_code(g),
        }
    }
    started.elapsed().as_secs_f64() * 1000.0
}

/// The process's resident set in bytes, as the OS counts it.
#[cfg(windows)]
pub(crate) fn resident() -> Option<u64> {
    process_counters().map(|c| c.working_set_size as u64)
}

#[cfg(target_os = "macos")]
pub(crate) fn resident() -> Option<u64> {
    task_vm_info().map(|(info, _)| info.resident_size)
}

#[cfg(target_os = "linux")]
pub(crate) fn resident() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    // SAFETY: sysconf has no preconditions.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some(pages * u64::try_from(page).ok()?)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(crate) fn resident() -> Option<u64> {
    None
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
pub(crate) struct ProcessMemoryCountersEx2 {
    pub cb: u32,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_usage: usize,
    pub private_working_set_size: usize,
    pub shared_commit_usage: u64,
}

#[cfg(windows)]
pub(crate) fn process_counters() -> Option<ProcessMemoryCountersEx2> {
    // kernel32 by hand rather than through `windows` features the graph does not otherwise compile.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(
            process: isize,
            counters: *mut ProcessMemoryCountersEx2,
            cb: u32,
        ) -> i32;
    }
    let mut c = ProcessMemoryCountersEx2 {
        cb: std::mem::size_of::<ProcessMemoryCountersEx2>() as u32,
        ..Default::default()
    };
    // SAFETY: `c` is a PROCESS_MEMORY_COUNTERS_EX2 whose `cb` is its size.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0;
    ok.then_some(c)
}

// mach2 declares it `#[repr(C, packed(4))]` like the header; the size is pinned so a crate update
// that drifts from the SDK fails the build instead of reading the wrong field.
#[cfg(target_os = "macos")]
const _: () = assert!(std::mem::size_of::<mach2::task_info::task_vm_info>() == 372);

/// The task's VM info and how many `natural_t`s of it the kernel filled.
#[cfg(target_os = "macos")]
pub(crate) fn task_vm_info() -> Option<(
    mach2::task_info::task_vm_info,
    mach2::message::mach_msg_type_number_t,
)> {
    use mach2::task_info::{task_vm_info, TASK_VM_INFO};
    use std::mem::size_of;
    let mut info = task_vm_info::default();
    let mut count = (size_of::<task_vm_info>() / size_of::<mach2::vm_types::natural_t>())
        as mach2::message::mach_msg_type_number_t;
    // SAFETY: `info` has room for `count` natural_t's.
    let kr = unsafe {
        mach2::task::task_info(
            mach2::traps::mach_task_self(),
            TASK_VM_INFO,
            (&mut info as *mut task_vm_info).cast(),
            &mut count,
        )
    };
    (kr == mach2::kern_return::KERN_SUCCESS).then_some((info, count))
}
