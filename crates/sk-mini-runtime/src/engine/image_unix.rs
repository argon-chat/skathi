#[cfg(target_os = "macos")]
use libc::{c_char, c_void};
use libc::{PROT_EXEC, PROT_READ, PROT_WRITE};
#[cfg(target_os = "macos")]
use std::mem::MaybeUninit;

#[cfg(target_os = "macos")]
const PAGE: usize = 16384;
#[cfg(target_os = "linux")]
const PAGE: usize = 4096;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getsegmentdata(header: *const c_void, name: *const c_char, size: *mut usize) -> *const u8;
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
}

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "linux")]
static LINKED: std::sync::Mutex<std::collections::BTreeSet<(usize, usize, usize)>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

impl Image {
    #[cfg(target_os = "linux")]
    pub(crate) unsafe fn link(bytes: &'static [u8], executable: usize) -> Result<(), String> {
        let code = bytes.as_ptr().cast_mut();
        if !code.addr().is_multiple_of(PAGE)
            || executable == 0
            || executable > bytes.len()
            || !executable.is_multiple_of(PAGE)
        {
            return Err("The Mini code does not occupy whole pages. Rebuild the app.".into());
        }
        // SAFETY: the caller keeps the verified image in its own permanent read-only mapping.
        if unsafe { libc::mprotect(code.cast(), executable, PROT_READ | PROT_EXEC) } != 0 {
            return Err(format!(
                "Cannot execute the Mini image: {}",
                std::io::Error::last_os_error()
            ));
        }
        LINKED
            .lock()
            .unwrap()
            .insert((code.addr(), bytes.len(), executable));
        Ok(())
    }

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
        #[cfg(target_os = "macos")]
        if linked(bytes, executable) {
            return Ok(Self(bytes.as_ptr().cast_mut(), 0));
        }
        #[cfg(target_os = "linux")]
        if LINKED
            .lock()
            .unwrap()
            .contains(&(bytes.as_ptr().addr(), bytes.len(), executable))
        {
            return Ok(Self(bytes.as_ptr().cast_mut(), 0));
        }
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
            #[cfg(target_os = "macos")]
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
        #[cfg(target_arch = "aarch64")]
        bytes[..8].copy_from_slice(&[0x40, 5, 0x80, 0xd2, 0xc0, 3, 0x5f, 0xd6]);
        #[cfg(target_arch = "x86_64")]
        bytes[..6].copy_from_slice(&[0xb8, 42, 0, 0, 0, 0xc3]);
        assert!(Image::map(&bytes, PAGE - 1).is_err());
        let image = Image::map(&bytes, PAGE).unwrap();
        bytes.fill(0);
        // SAFETY: the mapped instructions return 42 and the following page is readable.
        unsafe {
            let entry: unsafe extern "C" fn() -> u64 = std::mem::transmute(image.0);
            assert_eq!(entry(), 42);
            assert_eq!(image.0.add(PAGE).read(), 42);
        }
    }
}
