//! JavaScriptCore's `operator new` (`mi_new`, `mi_new_aligned`), which Bun defines beside its global
//! allocator. Every other `mi_*` function comes from `bun_malloc`; redjs builds no mimalloc here
//! (`external-mimalloc`), so the process has one allocator behind that interface.

use core::ffi::c_void;

fn or_abort(block: *mut c_void) -> *mut c_void {
    if block.is_null() {
        std::process::abort();
    }
    block
}

#[unsafe(no_mangle)]
extern "C" fn mi_new(size: usize) -> *mut c_void {
    #[cfg(windows)]
    let block = bun_malloc::patient::mi_malloc(size);
    #[cfg(not(windows))]
    let block = bun_malloc::mi_malloc(size);
    or_abort(block)
}

#[unsafe(no_mangle)]
extern "C" fn mi_new_aligned(size: usize, align: usize) -> *mut c_void {
    or_abort(bun_malloc::patient::mi_malloc_aligned(size, align))
}
