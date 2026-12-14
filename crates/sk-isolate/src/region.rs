//! The memory of a shared pool: zeroed pages, committed when first written.
use std::io;
use std::ptr::NonNull;
use std::sync::Mutex;

/// The address ranges of live regions.
static LIVE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Whether `address` is in a live region: memory that changes hands, which no lasting pointer may
/// keep.
pub fn contains(address: usize) -> bool {
    LIVE.lock()
        .unwrap()
        .iter()
        .any(|&(start, end)| start <= address && address < end)
}

pub struct Region {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: the mapping belongs to the region alone; who may touch which bytes is the slot table's
// business, not the region's.
unsafe impl Send for Region {}
// SAFETY: as above; the region hands out only its address.
unsafe impl Sync for Region {}

impl Region {
    pub fn new(len: usize) -> io::Result<Self> {
        if len == 0 {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let ptr = map(len)?;
        let start = ptr.as_ptr() as usize;
        LIVE.lock().unwrap().push((start, start + len));
        Ok(Self { ptr, len })
    }

    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        let start = self.ptr.as_ptr() as usize;
        LIVE.lock().unwrap().retain(|&(s, _)| s != start);
        // SAFETY: `ptr..ptr+len` is the mapping `map` made, unmapped once, here.
        unsafe { unmap(self.ptr, self.len) }
    }
}

#[cfg(windows)]
fn map(len: usize) -> io::Result<NonNull<u8>> {
    use windows_sys::Win32::System::Memory::{
        VirtualAlloc, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE,
    };
    // SAFETY: a fresh private allocation of `len` bytes; nothing else refers to it.
    let ptr = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            len,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    NonNull::new(ptr.cast()).ok_or_else(io::Error::last_os_error)
}

#[cfg(windows)]
unsafe fn unmap(ptr: NonNull<u8>, _: usize) {
    use windows_sys::Win32::System::Memory::{VirtualFree, MEM_RELEASE};
    // SAFETY: the caller passes the base of an allocation `map` made.
    unsafe { VirtualFree(ptr.as_ptr().cast(), 0, MEM_RELEASE) };
}

#[cfg(unix)]
fn map(len: usize) -> io::Result<NonNull<u8>> {
    // SAFETY: a fresh anonymous private mapping; nothing else refers to it.
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    NonNull::new(ptr.cast()).ok_or_else(io::Error::last_os_error)
}

#[cfg(unix)]
unsafe fn unmap(ptr: NonNull<u8>, len: usize) {
    // SAFETY: the caller passes a mapping `map` made, with its length.
    unsafe { libc::munmap(ptr.as_ptr().cast(), len) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_starts_zeroed_and_keeps_what_is_written() {
        let r = Region::new(3 * 4096).unwrap();
        // SAFETY: within the region, which this test alone uses.
        let bytes = unsafe { std::slice::from_raw_parts_mut(r.as_ptr(), r.len()) };
        assert!(bytes.iter().all(|b| *b == 0));
        bytes[3 * 4096 - 1] = 7;
        assert_eq!(bytes[3 * 4096 - 1], 7);
        assert!(Region::new(0).is_err());
        let (start, end) = (r.as_ptr() as usize, r.as_ptr() as usize + r.len());
        assert!(contains(start) && contains(end - 1) && !contains(end));
        drop(r);
        assert!(!contains(start), "an unmapped region is forgotten");
    }
}
