use super::{VirtualAlloc, VirtualFree, VirtualProtect};
use sk_windows::raw::{GetCurrentProcess, GetModuleHandleW, HANDLE, HMODULE};
use std::ptr;

const PAGE_SIZE: usize = 4096;
const PAGE_READONLY: u32 = 2;
const PAGE_READWRITE: u32 = 4;
const PAGE_EXECUTE_READ: u32 = 0x20;
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_RELEASE: u32 = 0x8000;
const MEM_IMAGE: u32 = 0x100_0000;

#[repr(C)]
#[derive(Default)]
struct MemoryBasicInformation {
    base_address: *const u8,
    allocation_base: HMODULE,
    allocation_protect: u32,
    partition_id: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualQuery(addr: *const u8, info: *mut MemoryBasicInformation, len: usize) -> usize;
    fn FlushInstructionCache(p: HANDLE, addr: *const u8, len: usize) -> i32;
}

fn linked(bytes: &[u8], executable: usize) -> bool {
    if !bytes.as_ptr().addr().is_multiple_of(PAGE_SIZE) {
        return false;
    }
    // SAFETY: a null name selects the main executable, mapped for the process lifetime.
    let module = unsafe { GetModuleHandleW(ptr::null()) };
    let section = |bytes: &[u8], protect| {
        let mut info = MemoryBasicInformation::default();
        let size = size_of::<MemoryBasicInformation>();
        // SAFETY: VirtualQuery only inspects the mapping and writes to the supplied record.
        let read = unsafe { VirtualQuery(bytes.as_ptr(), &mut info, size) };
        read == size
            && info.allocation_base == module
            && info.kind == MEM_IMAGE
            && info.state == MEM_COMMIT
            && info.protect == protect
            && info.base_address == bytes.as_ptr()
            && info.region_size >= bytes.len()
    };
    let (code, data) = bytes.split_at(executable);
    !module.is_null()
        && section(code, PAGE_EXECUTE_READ)
        && (data.is_empty() || section(data, PAGE_READONLY))
}

enum Storage {
    Executable,
    Private,
}

pub(crate) struct Image(pub(crate) *mut u8, Storage);

impl Image {
    #[cfg(all(test, feature = "gc-profile"))]
    pub(crate) fn reserved_uncommitted_bytes() -> usize {
        let mut info = MemoryBasicInformation::default();
        let size = size_of::<MemoryBasicInformation>();
        let mut cursor = ptr::null();
        let mut reserved = 0;
        // SAFETY: VirtualQuery reads mapping metadata without dereferencing cursor.
        while unsafe { VirtualQuery(cursor, &mut info, size) } == size {
            if info.state == MEM_RESERVE {
                reserved += info.region_size;
            }
            cursor = info.base_address.wrapping_add(info.region_size);
        }
        reserved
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
            || (executable < bytes.len() && !executable.is_multiple_of(PAGE_SIZE))
        {
            return Err("Invalid native executable range".into());
        }
        if linked(bytes, executable) {
            return Ok(Self(bytes.as_ptr().cast_mut(), Storage::Executable));
        }
        // SAFETY: the allocation belongs to Image and is sealed before its address escapes.
        unsafe {
            let p = VirtualAlloc(
                ptr::null_mut(),
                bytes.len(),
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if p.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let image = Self(p, Storage::Private);
            ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            if VirtualProtect(p, bytes.len(), PAGE_READONLY, &mut 0) == 0
                || VirtualProtect(p, executable, PAGE_EXECUTE_READ, &mut 0) == 0
                || FlushInstructionCache(GetCurrentProcess(), p, executable) == 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(image)
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        if let Storage::Private = self.1 {
            // SAFETY: the unique owner releases its entire allocation after the last call.
            unsafe { VirtualFree(self.0, 0, MEM_RELEASE) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(4096))]
    struct Pages([u8; 2 * PAGE_SIZE]);

    // SAFETY: this immutable fixture only needs to be read from an executable section.
    #[unsafe(link_section = ".text$sk_mini_test")]
    static CODE: Pages = Pages([0xc3; 2 * PAGE_SIZE]);

    #[test]
    fn executable_pages_are_shared_only_with_matching_protections() {
        let first = Image::load(&CODE.0).unwrap();
        let second = Image::load(&CODE.0).unwrap();
        assert_eq!(first.0.cast_const(), CODE.0.as_ptr());
        assert_eq!(second.0, first.0);
        drop(first);
        assert!(linked(&CODE.0, CODE.0.len()));
        let split = Image::map(&CODE.0, PAGE_SIZE).unwrap();
        assert_ne!(split.0, second.0);
        assert!(Image::map(&CODE.0, PAGE_SIZE - 1).is_err());
    }

    #[test]
    fn private_images_own_their_code_and_data() {
        let mut bytes = Box::new(Pages([0xc3; 2 * PAGE_SIZE]));
        let image = Image::map(&bytes.0, PAGE_SIZE).unwrap();
        assert_ne!(image.0.cast_const(), bytes.0.as_ptr());
        bytes.0.fill(0);
        // SAFETY: both pages are readable for the lifetime of the mapped image.
        let copied = unsafe { std::slice::from_raw_parts(image.0, bytes.0.len()) };
        assert_eq!(copied, CODE.0);
        let other = Image::map(copied, PAGE_SIZE).unwrap();
        assert_ne!(other.0, image.0);
    }
}
