use libc::{c_char, c_void, PROT_EXEC, PROT_READ, PROT_WRITE};
use std::mem::MaybeUninit;

const PAGE: usize = 16384;

unsafe extern "C" {
    fn getsegmentdata(header: *const c_void, name: *const c_char, size: *mut usize) -> *const u8;
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
}

fn linked(bytes: &[u8], executable: usize) -> bool {
    let mut info = MaybeUninit::uninit();
    // SAFETY: dladdr inspects the address without dereferencing it.
    if unsafe { libc::dladdr(bytes.as_ptr().cast(), info.as_mut_ptr()) } == 0 {
        return false;
    }
    // SAFETY: dyld identified the containing image. The host retains its signed
    // dylib and checks segment protections before handing its bytes to Mini.
    unsafe {
        let header = info.assume_init().dli_fbase;
        let mut size = 0;
        if getsegmentdata(header, c"__SKCODE".as_ptr(), &mut size) != bytes.as_ptr()
            || size != executable
        {
            return false;
        }
        let data = &bytes[executable..];
        data.is_empty()
            || (getsegmentdata(header, c"__SKDATA".as_ptr(), &mut size) == data.as_ptr()
                && size >= data.len())
    }
}

pub(crate) struct Image(pub(crate) *mut u8, usize);

impl Image {
    pub(crate) fn load(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > 16_000_000 {
            return Err("Invalid native image size".into());
        }
        Self::map(bytes, bytes.len())
    }

    pub(crate) fn map(bytes: &[u8], executable: usize) -> Result<Self, String> {
        if executable == 0
            || executable > bytes.len()
            || (executable < bytes.len() && !executable.is_multiple_of(PAGE))
        {
            return Err("Invalid native executable range".into());
        }
        if linked(bytes, executable) {
            return Ok(Self(bytes.as_ptr().cast_mut(), 0));
        }
        // Standalone probes and embedders may supply an owned image instead of a dylib.
        // SAFETY: the mapping is exclusively owned until all its pages are sealed.
        unsafe {
            let p = libc::mmap(
                std::ptr::null_mut(),
                bytes.len(),
                PROT_READ | PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if p == libc::MAP_FAILED {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let image = Self(p.cast(), bytes.len());
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), image.0, bytes.len());
            if libc::mprotect(p, bytes.len(), PROT_READ) != 0
                || libc::mprotect(p, executable, PROT_READ | PROT_EXEC) != 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
            sys_icache_invalidate(p, executable);
            Ok(image)
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        if self.1 != 0 {
            // SAFETY: only private mappings have a nonzero allocation length.
            unsafe { libc::munmap(self.0.cast(), self.1) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_image_keeps_its_code_and_separate_data() {
        let mut bytes = vec![42; 2 * PAGE];
        bytes[..8].copy_from_slice(&[0x40, 5, 0x80, 0xd2, 0xc0, 3, 0x5f, 0xd6]);
        assert!(Image::map(&bytes, PAGE - 1).is_err());
        let image = Image::map(&bytes, PAGE).unwrap();
        bytes.fill(0);
        // SAFETY: the mapped instructions are 'mov x0, #42; ret', followed by readable data.
        unsafe {
            let entry: unsafe extern "C" fn() -> u64 = std::mem::transmute(image.0);
            assert_eq!(entry(), 42);
            assert_eq!(image.0.add(PAGE).read(), 42);
        }
    }
}
