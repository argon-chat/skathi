//! Mini images in the executable or passive ELF64 shared libraries.

use super::manifest::MAX_IMAGE_BYTES;
use std::io;
use std::path::Path;

const PAGE: usize = 4096;

#[cfg(not(test))]
fn embedded(name: &str) -> Option<&'static [u8]> {
    crate::payload::get()?.payload.native_image(name)
}

#[cfg(not(test))]
pub(super) fn application(_dir: &Path) -> Result<&'static [u8], String> {
    embedded(sk_payload::name::NATIVE_IMAGE).ok_or_else(|| "Missing embedded Mini image.".into())
}

#[cfg(not(test))]
pub(super) fn script(id: &str) -> Result<&'static [u8], String> {
    embedded(&format!("sk/scripts/{id}.image"))
        .ok_or_else(|| "Missing embedded Mini script image. Rebuild the app.".into())
}

// Only one canonical header is allowed per layout. There are no initializers, imports or relocations.
fn library_header(size: usize, code: usize, executable: usize) -> [u8; PAGE] {
    const DYNAMIC: usize = 384;
    const HASH: usize = 480;
    const SYMBOLS: usize = 496;
    const STRINGS: usize = 520;
    let mut header = [0; PAGE];
    header[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    header[16] = 3; // ET_DYN
    header[18] = 62; // EM_X86_64
    header[20] = 1;
    header[32] = 64;
    header[52] = 64;
    header[54] = 56;
    let mut count = 0;
    let mut segment = |kind: u32, flags: u8, offset: usize, len: usize, align: usize| {
        let at = 64 + count * 56;
        count += 1;
        header[at..at + 4].copy_from_slice(&kind.to_le_bytes());
        header[at + 4] = flags;
        for (i, n) in [offset, offset, offset, len, len, align]
            .into_iter()
            .enumerate()
        {
            let field = at + 8 + i * 8;
            header[field..field + 8].copy_from_slice(&n.to_le_bytes());
        }
    };
    let data = code + executable;
    segment(1, 4, 0, code, PAGE);
    segment(1, 5, code, executable, PAGE);
    if data < size {
        segment(1, 4, data, size - data, PAGE);
    }
    segment(2, 4, DYNAMIC, HASH - DYNAMIC, 8);
    segment(0x6474_e551, 6, 0, 0, 16); // PT_GNU_STACK
    header[56] = count as u8;
    for (i, n) in [4, HASH, 5, STRINGS, 6, SYMBOLS, 10, 1, 11, 24]
        .into_iter()
        .enumerate()
    {
        let at = DYNAMIC + i * 8;
        header[at..at + 8].copy_from_slice(&n.to_le_bytes());
    }
    header[HASH] = 1;
    header[HASH + 4] = 1;
    header
}

fn valid_library(file: &[u8]) -> bool {
    if file.len() < 3 * PAGE
        || file.len() > PAGE + MAX_IMAGE_BYTES as usize
        || !file.len().is_multiple_of(PAGE)
    {
        return false;
    }
    let (header, image) = file.split_at(PAGE);
    let size = |at: usize| u64::from_le_bytes(image[at..at + 8].try_into().unwrap()) as usize;
    let offset = size(40);
    let executable = size(64);
    image.starts_with(b"BUNAOT01")
        && size(32) == image.len()
        && offset >= PAGE
        && offset.is_multiple_of(PAGE)
        && executable != 0
        && executable.is_multiple_of(PAGE)
        && offset
            .checked_add(executable)
            .is_some_and(|end| end <= image.len())
        && header == library_header(file.len(), PAGE + offset, executable)
}

pub(super) fn load(path: &Path) -> io::Result<&'static [u8]> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Mini ELF script library. Rebuild the app.",
        )
    };
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !(1..=PAGE as u64 + MAX_IMAGE_BYTES).contains(&meta.len()) {
        return Err(invalid());
    }
    // SAFETY: script libraries are published by atomic replacement. The mapping retains the original inode.
    let mapping = unsafe {
        memmap2::MmapOptions::new()
            .len(meta.len() as usize)
            .map_copy_read_only(&file)?
    };
    if !valid_library(&mapping) {
        return Err(invalid());
    }
    let mapped: &'static [u8] = Box::leak(Box::new(mapping));
    Ok(&mapped[PAGE..])
}

fn kernel_bytes(pages: &[u8]) -> Option<&[u8]> {
    let (data, trailer) = pages.split_last_chunk::<4>()?;
    let len = u32::from_le_bytes(*trailer) as usize;
    if !pages.len().is_multiple_of(PAGE)
        || !(1..=sk_intrinsics::kernel::image::MAX_BYTES).contains(&len)
        || (len + 4).next_multiple_of(PAGE) != pages.len()
        || data[len..].iter().any(|&byte| byte != 0)
    {
        return None;
    }
    Some(&data[..len])
}

#[cfg(not(test))]
pub(super) fn kernels(_image: &'static [u8]) -> Option<&'static [u8]> {
    let pages = embedded("sk/kernels.image")?;
    if !pages.as_ptr().addr().is_multiple_of(PAGE) {
        return None;
    }
    kernel_bytes(pages)
}

#[cfg(not(test))]
pub(super) fn enable_kernels(bytes: &'static [u8]) -> Result<(), String> {
    // SAFETY: kernels validated dedicated, page-aligned bytes in the permanent ELF mapping.
    let code = bytes.as_ptr().cast_mut().cast();
    if unsafe { libc::mprotect(code, bytes.len(), libc::PROT_READ | libc::PROT_EXEC) } != 0 {
        return Err(format!(
            "Cannot execute the embedded SIMD kernels: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_libraries_are_passive_and_match_the_image_exactly() {
        for size in [3 * PAGE, 4 * PAGE] {
            let mut file = vec![0; size];
            file[..PAGE].copy_from_slice(&library_header(size, 2 * PAGE, PAGE));
            file[PAGE..PAGE + 8].copy_from_slice(b"BUNAOT01");
            for (at, value) in [(32, size - PAGE), (40, PAGE), (64, PAGE)] {
                file[PAGE + at..PAGE + at + 8].copy_from_slice(&value.to_le_bytes());
            }
            assert!(valid_library(&file));
            assert!(!valid_library(&file[PAGE..]));
            assert!(!valid_library(&file[..size - 1]));
            for at in [
                0,
                16,
                18,
                56,
                68,
                124,
                160,
                384,
                480,
                PAGE,
                PAGE + 32,
                PAGE + 40,
                PAGE + 64,
            ] {
                file[at] ^= 2;
                assert!(!valid_library(&file), "{at}");
                file[at] ^= 2;
            }
            file[PAGE + 40..PAGE + 48].copy_from_slice(&u64::MAX.to_le_bytes());
            assert!(!valid_library(&file));
        }
    }

    #[test]
    fn kernels_must_have_exactly_their_own_pages() {
        let mut bytes = vec![0; PAGE * 2];
        bytes[..4].copy_from_slice(b"code");
        for len in [0, 4, u32::MAX, PAGE as u32 - 3, 2 * PAGE as u32 - 3] {
            bytes[2 * PAGE - 4..].copy_from_slice(&len.to_le_bytes());
            assert_eq!(kernel_bytes(&bytes).is_some(), len == PAGE as u32 - 3);
        }
        bytes[PAGE - 4..PAGE].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(kernel_bytes(&bytes[..PAGE]), Some(b"code".as_slice()));
        bytes[4] = 1;
        assert!(kernel_bytes(&bytes[..PAGE]).is_none());
        for len in 0..PAGE {
            assert!(kernel_bytes(&bytes[..len]).is_none());
        }
    }
}
