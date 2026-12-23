//! Keeps memory that was reserved and never used out of the core dump. The kernel writes a touched
//! mapping whole, and the engine reserves gigabytes in a few of them: a dump that is piped to a program,
//! as on most distributions, takes tens of seconds of zeros.

use std::ffi::{c_int, CStr};

/// Shorter gaps cost less in the dump than the mapping they would split.
const MIN_GAP: usize = 1 << 20;
/// What a page's entry in `pagemap` has when it is in memory, or in swap.
const USED: u64 = 0b11 << 62;

struct File(c_int);

impl File {
    fn open(path: &CStr) -> Option<File> {
        // SAFETY: a NUL-terminated path; the descriptor is closed on drop.
        let file = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
        (file >= 0).then_some(File(file))
    }
}

impl Drop for File {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe { libc::close(self.0) };
    }
}

/// Allocates nothing and takes no lock.
pub fn leave_out_unused_memory() {
    let (Some(maps), Some(pagemap)) = (
        File::open(c"/proc/self/maps"),
        File::open(c"/proc/self/pagemap"),
    ) else {
        return;
    };
    // SAFETY: always callable.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let mut buffer = [0u8; 4096];
    // The start of a line is all that is read of it; a path can be longer than this.
    let mut line = [0u8; 80];
    let mut length = 0;
    loop {
        // SAFETY: room for the length passed.
        let n = unsafe { libc::read(maps.0, buffer.as_mut_ptr().cast(), buffer.len()) };
        if n <= 0 {
            return;
        }
        for &byte in &buffer[..n as usize] {
            if byte != b'\n' {
                if let Some(to) = line.get_mut(length) {
                    *to = byte;
                    length += 1;
                }
                continue;
            }
            if let Some((start, end)) = private_anonymous(&line[..length])
                && end - start >= MIN_GAP
            {
                leave_out_gaps(&pagemap, start, end, page);
            }
            length = 0;
        }
    }
}

/// The addresses of a line of `maps`, if its mapping is writable, private and of no file.
fn private_anonymous(line: &[u8]) -> Option<(usize, usize)> {
    let mut words = std::str::from_utf8(line).ok()?.split_ascii_whitespace();
    let (start, end) = words.next()?.split_once('-')?;
    let access = words.next()?.as_bytes();
    let inode = words.nth(2)?;
    (access.get(1) == Some(&b'w') && access.get(3) == Some(&b'p') && inode == "0").then_some(())?;
    Some((
        usize::from_str_radix(start, 16).ok()?,
        usize::from_str_radix(end, 16).ok()?,
    ))
}

fn leave_out_gaps(pagemap: &File, start: usize, end: usize, page: usize) {
    let mut entries = [0u64; 4096];
    let mut gap = start;
    let mut at = start;
    let close = |gap: usize, at: usize| {
        if at - gap >= MIN_GAP {
            // SAFETY: only what a dump holds changes, not the memory.
            unsafe { libc::madvise(gap as *mut _, at - gap, libc::MADV_DONTDUMP) };
        }
    };
    while at < end {
        let wanted = ((end - at) / page).min(entries.len());
        // SAFETY: room for `wanted` entries.
        let n = unsafe {
            libc::pread64(
                pagemap.0,
                entries.as_mut_ptr().cast(),
                wanted * size_of::<u64>(),
                (at / page * size_of::<u64>()) as i64,
            )
        };
        let read = n.max(0) as usize / size_of::<u64>();
        if read == 0 {
            break;
        }
        for entry in &entries[..read] {
            if entry & USED != 0 {
                close(gap, at);
                gap = at + page;
            }
            at += page;
        }
    }
    close(gap, at);
}
