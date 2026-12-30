//! Signed arm64 dylibs containing a Mini image and optional SIMD kernels.
use std::ops::Range;

const PAGE: usize = 16 * 1024;
const HEADER: usize = 32;
const SEGMENT: usize = 72;
const SECTION: usize = 80;

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn size(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?)).ok()
}

fn name(field: &[u8]) -> &[u8] {
    field.split(|&byte| byte == 0).next().unwrap_or_default()
}

struct Layout {
    image: Range<usize>,
    code: Range<usize>,
    kernels: Option<Range<usize>>,
    exports: Range<usize>,
}

impl Layout {
    fn matches(&self, image: &[u8]) -> bool {
        size(image, 32) == Some(self.image.len())
            && size(image, 40) == Some(self.code.start - self.image.start)
            && size(image, 64) == Some(self.code.len())
    }
}

// Validate the passive container before dlopen: no initializers, rebindings or user libraries.
fn layout(header: &[u8]) -> Option<Layout> {
    if word(header, 0)? != 0xfeed_facf
        || word(header, 4)? != 0x0100_000c
        || word(header, 8)? != 0
        || word(header, 12)? != 6
    {
        return None;
    }
    let mut commands = header.get(HEADER..HEADER + word(header, 20)? as usize)?;
    let mut segments = Vec::new();
    let mut signed = false;
    let mut exports = None;
    for _ in 0..word(header, 16)? {
        let length = word(commands, 4)? as usize;
        if length < 8 || !length.is_multiple_of(8) {
            return None;
        }
        let (command, rest) = commands.split_at_checked(length)?;
        commands = rest;
        match word(command, 0)? {
            0x19 => {
                if length != SEGMENT + word(command, 64)? as usize * SECTION {
                    return None;
                }
                segments.push(command);
            }
            0x1d => {
                if signed || word(command, 8)? == 0 || word(command, 12)? == 0 {
                    return None;
                }
                signed = true;
            }
            0xc => {
                let offset = word(command, 8)? as usize;
                if offset < 24 || name(command.get(offset..)?) != b"/usr/lib/libSystem.B.dylib" {
                    return None;
                }
            }
            0x22 | 0x8000_0022 | 0x8000_0033 => {
                let offset = if word(command, 0)? == 0x8000_0033 {
                    8
                } else {
                    if command.get(8..40)?.iter().any(|&byte| byte != 0) {
                        return None;
                    }
                    40
                };
                let start = word(command, offset)? as usize;
                let len = word(command, offset + 4)? as usize;
                if len != 0 {
                    if exports.is_some() || len > 4096 {
                        return None;
                    }
                    exports = Some(start..start + len);
                }
            }
            0x8000_0034 if word(command, 12)? == 0 => {}
            0xb if command.get(32..80)?.iter().all(|&b| b == 0) => {}
            0x2 | 0xd | 0x1b | 0x24 | 0x26 | 0x29 | 0x2a | 0x2e | 0x32 => {}
            _ => return None,
        }
    }
    if !commands.is_empty() || !signed {
        return None;
    }
    let [text, metadata, code, tail @ .., linkedit] = segments.as_slice() else {
        return None;
    };
    let mut cursor = 0;
    let mut segment = |cmd: &[u8], expected: &[u8], protection: u32| {
        let len = size(cmd, 32)?;
        if name(&cmd[8..24]) != expected
            || size(cmd, 24)? != cursor
            || size(cmd, 40)? != cursor
            || len == 0
            || !len.is_multiple_of(PAGE)
            || size(cmd, 48)? != len
            || word(cmd, 56)? != protection
            || word(cmd, 60)? != protection
        {
            return None;
        }
        let range = cursor..cursor.checked_add(len)?;
        cursor = range.end;
        Some(range)
    };
    let text_range = segment(text, b"__TEXT", 5)?;
    let header = segment(metadata, b"__SKHDR", 1)?;
    let code_range = segment(code, b"__SKCODE", 5)?;
    let end = match tail {
        [] => code_range.end,
        [cmd] => segment(cmd, b"__SKDATA", 1)?.end,
        _ => return None,
    };
    let image = header.start..end;
    let exports = exports?;
    if image.len() > super::manifest::MAX_IMAGE_BYTES as usize
        || name(&linkedit[8..24]) != b"__LINKEDIT"
        || linkedit.len() != SEGMENT
        || size(linkedit, 24)? != end
        || size(linkedit, 40)? != end
        || exports.start < end
        || exports.end > end.checked_add(size(linkedit, 48)?)?
    {
        return None;
    }
    let mut kernels = None;
    for cmd in &segments {
        let segment = name(&cmd[8..24]);
        for section in cmd[SEGMENT..].as_chunks::<SECTION>().0 {
            if name(&section[16..32]) != segment
                || word(section, 60)? != 0
                || word(section, 64)? & 0xff != 0
            {
                return None;
            }
            match (segment, name(&section[..16])) {
                (b"__TEXT", b"__text") => {
                    let len = size(section, 40)?;
                    if len == 0 {
                        continue;
                    }
                    let start = size(section, 32)?;
                    let end = start.checked_add(len)?;
                    if kernels.is_some()
                        || start < PAGE
                        || !start.is_multiple_of(16)
                        || start != word(section, 48)? as usize
                        || end > text_range.end
                        || len > sk_intrinsics::kernel::image::MAX_BYTES
                        || !len.is_multiple_of(4)
                        || word(section, 64)? != 0x8000_0400
                    {
                        return None;
                    }
                    kernels = Some(start..end);
                }
                (b"__TEXT", b"__const" | b"__unwind_info")
                | (b"__SKHDR" | b"__SKDATA", b"__aot_data")
                | (b"__SKCODE", b"__aot_code") => {}
                _ => return None,
            }
        }
    }
    Some(Layout {
        image,
        code: code_range,
        kernels,
        exports,
    })
}

fn uleb(input: &mut &[u8]) -> Option<usize> {
    let mut value = 0;
    for shift in (0..28).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn anchor_is_data(trie: &[u8]) -> Option<()> {
    let mut key = b"_skathi_image_anchor".as_slice();
    let mut node = trie;
    loop {
        let terminal_size = uleb(&mut node)?;
        let mut terminal = node.get(..terminal_size)?;
        if key.is_empty() {
            // dlsym may execute an exported resolver. The anchor must be a plain address in __TEXT.
            return (uleb(&mut terminal)? == 0
                && uleb(&mut terminal)? < PAGE
                && terminal.is_empty())
            .then_some(());
        }
        let (&children, mut edges) = node.get(terminal_size..)?.split_first()?;
        let mut found = None;
        for _ in 0..children {
            let end = edges.iter().position(|&byte| byte == 0)?;
            let edge = edges.get(..end)?;
            edges = edges.get(end + 1..)?;
            let offset = uleb(&mut edges)?;
            if !edge.is_empty() && key.starts_with(edge) {
                if found.is_some() {
                    return None;
                }
                found = Some((offset, end));
            }
        }
        let (offset, consumed) = found?;
        key = key.get(consumed..)?;
        node = trie.get(offset..)?;
    }
}

#[cfg(target_os = "macos")]
fn module(address: *const u8) -> Option<*const u8> {
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: dladdr inspects the address and writes to the supplied record.
    if unsafe { libc::dladdr(address.cast(), info.as_mut_ptr()) } == 0 {
        return None;
    }
    // SAFETY: dladdr succeeded.
    let base = unsafe { info.assume_init() }.dli_fbase.cast::<u8>();
    (!base.is_null()).then_some(base)
}

#[cfg(all(target_os = "macos", not(test)))]
pub(super) fn kernels(image: &'static [u8]) -> Option<&'static [u8]> {
    let base = module(image.as_ptr())?;
    // SAFETY: load has already validated this module and retained it for the process lifetime.
    let header = unsafe { std::slice::from_raw_parts(base, PAGE) };
    let range = layout(header)?.kernels?;
    // SAFETY: layout checked that this range lies in __TEXT, which is immutable and executable.
    Some(unsafe { std::slice::from_raw_parts(base.add(range.start), range.len()) })
}

#[cfg(all(target_os = "macos", not(test)))]
pub(super) fn application(dir: &std::path::Path) -> Result<&'static [u8], String> {
    let path = dir.join(super::manifest::APP_IMAGE);
    load(&path).map_err(|error| format!("Cannot load {}: {error}", path.display()))
}

#[cfg(target_os = "macos")]
pub(super) fn load(path: &std::path::Path) -> std::io::Result<&'static [u8]> {
    use std::ffi::{CStr, CString};
    use std::io::{Error, ErrorKind, Read, Seek, SeekFrom};
    use std::os::unix::ffi::OsStrExt;

    let invalid = || {
        Error::new(
            ErrorKind::InvalidData,
            "Invalid signed arm64 Mini image container. Rebuild the app.",
        )
    };
    let absolute = path.canonicalize()?;
    let mut file = std::fs::File::open(&absolute)?;
    let mut header = [0; PAGE];
    file.read_exact(&mut header)?;
    let parsed = layout(&header).ok_or_else(invalid)?;
    file.seek(SeekFrom::Start(parsed.exports.start as u64))?;
    let mut trie = vec![0; parsed.exports.len()];
    file.read_exact(&mut trie)?;
    anchor_is_data(&trie).ok_or_else(invalid)?;

    let path = CString::new(absolute.as_os_str().as_bytes())?;
    // SAFETY: the signed container comes from the app bundle or trusted build directory.
    let handle = unsafe {
        libc::dlopen(
            path.as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_FIRST,
        )
    };
    if handle.is_null() {
        // SAFETY: dlerror returns a thread-local diagnostic valid until the next loader call.
        let error = unsafe { libc::dlerror() };
        if error.is_null() {
            return Err(invalid());
        }
        // SAFETY: non-null dlerror results are null terminated.
        let detail = unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned();
        return Err(Error::new(ErrorKind::InvalidData, detail));
    }
    // SAFETY: RTLD_FIRST confines the lookup to the verified library, which we never unload.
    let anchor = unsafe { libc::dlsym(handle, c"skathi_image_anchor".as_ptr()) };
    let base = module(anchor.cast()).ok_or_else(invalid)?;
    // SAFETY: a dyld module with this anchor has at least one full header page.
    if unsafe { std::slice::from_raw_parts(base, PAGE) } != header {
        return Err(invalid());
    }
    // SAFETY: layout proved these are contiguous, read-only segments of the retained module.
    let bytes =
        unsafe { std::slice::from_raw_parts(base.add(parsed.image.start), parsed.image.len()) };
    if !parsed.matches(bytes) {
        return Err(invalid());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(data: bool) -> Vec<u8> {
        let mut bytes = vec![0; HEADER];
        for (i, value) in [0xfeed_facfu32, 0x0100_000c, 0, 6, 6 + u32::from(data)]
            .into_iter()
            .enumerate()
        {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        let link = (4 + usize::from(data)) * PAGE;
        for (name, start, len, prot) in [
            ("__TEXT", 0, 2 * PAGE, 5),
            ("__SKHDR", 2 * PAGE, PAGE, 1),
            ("__SKCODE", 3 * PAGE, PAGE, 5),
            ("__SKDATA", 4 * PAGE, PAGE, 1),
            ("__LINKEDIT", link, PAGE, 1),
        ] {
            if name == "__SKDATA" && !data {
                continue;
            }
            let at = bytes.len();
            let length = if start == 0 {
                SEGMENT + SECTION
            } else {
                SEGMENT
            };
            bytes.resize(at + length, 0);
            let cmd = &mut bytes[at..];
            cmd[0] = 0x19;
            cmd[4] = length as u8;
            cmd[8..8 + name.len()].copy_from_slice(name.as_bytes());
            for offset in [24, 40] {
                cmd[offset..offset + 8].copy_from_slice(&start.to_le_bytes());
            }
            for offset in [32, 48] {
                cmd[offset..offset + 8].copy_from_slice(&len.to_le_bytes());
            }
            cmd[56] = prot;
            cmd[60] = prot;
            if start == 0 {
                cmd[64] = 1;
                let section = &mut cmd[SEGMENT..];
                section[..6].copy_from_slice(b"__text");
                section[16..22].copy_from_slice(b"__TEXT");
                section[32..40].copy_from_slice(&PAGE.to_le_bytes());
                section[40] = 96;
                section[48..52].copy_from_slice(&(PAGE as u32).to_le_bytes());
                section[64..68].copy_from_slice(&0x8000_0400u32.to_le_bytes());
            }
        }
        for word in [
            0x1d,
            16,
            link as u32 + 256,
            256,
            0x8000_0033,
            16,
            link as u32,
            32,
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let length = (bytes.len() - HEADER) as u32;
        bytes[20..24].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    #[test]
    fn only_a_bounded_executable_section_in_the_app_module_is_accepted() {
        let bytes = header(false);
        let parsed = layout(&bytes).unwrap();
        assert_eq!(parsed.kernels, Some(PAGE..PAGE + 96));
        assert_eq!(parsed.exports, 4 * PAGE..4 * PAGE + 32);
        assert_eq!(parsed.image, 2 * PAGE..4 * PAGE);
        assert_eq!(parsed.code, 3 * PAGE..4 * PAGE);
        let mut image = [0; 72];
        image[32..40].copy_from_slice(&(2 * PAGE).to_le_bytes());
        image[40..48].copy_from_slice(&PAGE.to_le_bytes());
        image[64..72].copy_from_slice(&PAGE.to_le_bytes());
        assert!(parsed.matches(&image));
        image[64] ^= 1;
        assert!(!parsed.matches(&image));
        for len in 0..bytes.len() {
            assert!(layout(&bytes[..len]).is_none());
        }
        let metadata = HEADER + SEGMENT + SECTION;
        for at in [
            0,
            4,
            8,
            12,
            16,
            20,
            HEADER + 4,
            HEADER + 56,
            HEADER + 60,
            HEADER + 64,
            HEADER + SEGMENT + 32,
            HEADER + SEGMENT + 40,
            HEADER + SEGMENT + 48,
            HEADER + SEGMENT + 60,
            HEADER + SEGMENT + 64,
            metadata + 24,
            metadata + 40,
            metadata + 56,
            metadata + SEGMENT + 60,
            bytes.len() - 32,
        ] {
            let mut bad = bytes.clone();
            bad[at] ^= 1;
            assert!(layout(&bad).is_none(), "{at}");
        }
        let mut bad = bytes;
        bad[HEADER + SEGMENT + 40..HEADER + SEGMENT + 48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(layout(&bad).is_none());
    }

    #[test]
    fn the_optional_data_segment_is_read_only_and_follows_code() {
        let bytes = header(true);
        let parsed = layout(&bytes).unwrap();
        assert_eq!(parsed.image, 2 * PAGE..5 * PAGE);
        assert_eq!(parsed.code, 3 * PAGE..4 * PAGE);
        let data = HEADER + SEGMENT * 3 + SECTION;
        for at in [24, 32, 40, 48, 56, 60] {
            let mut bad = bytes.clone();
            bad[data + at] ^= 2;
            assert!(layout(&bad).is_none());
        }
    }

    #[test]
    fn the_container_cannot_run_initializers_or_depend_on_extra_libraries() {
        let mut bytes = header(false);
        bytes[HEADER + SEGMENT + 64] = 9;
        assert!(layout(&bytes).is_none());
        for command in [0xc, 0x1a, 0x1c] {
            let mut bytes = header(false);
            bytes.extend_from_slice(&[command, 0, 0, 0, 8, 0, 0, 0]);
            bytes[16] += 1;
            let length = (bytes.len() - HEADER) as u32;
            bytes[20..24].copy_from_slice(&length.to_le_bytes());
            assert!(layout(&bytes).is_none());
        }
    }

    #[test]
    fn the_payload_anchor_must_not_be_a_symbol_resolver() {
        let mut trie = vec![0, 1];
        trie.extend_from_slice(b"_skathi_image_anchor\0");
        trie.push((trie.len() + 1) as u8);
        let terminal = trie.len();
        trie.extend_from_slice(&[2, 0, 42, 0]);
        assert_eq!(anchor_is_data(&trie), Some(()));
        trie[terminal + 1] = 0x10;
        assert_eq!(anchor_is_data(&trie), None);
    }
}
