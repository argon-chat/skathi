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

// redjs requires __SKHDR to follow __TEXT immediately. The address of the
// validated image therefore bounds all of __TEXT, including its load commands.
fn kernel_range(header: &[u8], image_offset: usize) -> Option<Range<usize>> {
    if word(header, 0)? != 0xfeed_facf
        || word(header, 4)? != 0x0100_000c
        || word(header, 8)? != 0
        || word(header, 12)? != 6
        || image_offset < PAGE
        || !image_offset.is_multiple_of(PAGE)
    {
        return None;
    }
    let end = HEADER + word(header, 20)? as usize;
    let mut commands = header.get(HEADER..end)?;
    let mut result = None;
    let mut text = false;
    for _ in 0..word(header, 16)? {
        let length = word(commands, 4)? as usize;
        if length < 8 || !length.is_multiple_of(8) {
            return None;
        }
        let (command, rest) = commands.split_at_checked(length)?;
        commands = rest;
        if word(command, 0)? != 0x19 || name(command.get(8..24)?) != b"__TEXT" {
            continue;
        }
        if text
            || size(command, 24)? != 0
            || size(command, 40)? != 0
            || size(command, 32)? != image_offset
            || size(command, 48)? != image_offset
            || word(command, 56)? != 5
            || word(command, 60)? != 5
            || length != SEGMENT + word(command, 64)? as usize * SECTION
        {
            return None;
        }
        text = true;
        for section in command[SEGMENT..].as_chunks::<SECTION>().0 {
            if name(&section[..16]) != b"__text" {
                continue;
            }
            let start = size(section, 32)?;
            let len = size(section, 40)?;
            let end = start.checked_add(len)?;
            if result.is_some()
                || name(&section[16..32]) != b"__TEXT"
                || start < PAGE
                || !start.is_multiple_of(16)
                || start != word(section, 48)? as usize
                || end > image_offset
                || !(1..=sk_intrinsics::kernel::image::MAX_BYTES).contains(&len)
                || !len.is_multiple_of(4)
                || word(section, 60)? != 0
                || word(section, 64)? != 0x8000_0400
            {
                return None;
            }
            result = Some(start..end);
        }
    }
    commands.is_empty().then_some(())?;
    result
}

#[cfg(target_os = "macos")]
pub(crate) fn kernels(image: &'static [u8]) -> Option<&'static [u8]> {
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: the app image is in a dylib retained for the process lifetime.
    if unsafe { libc::dladdr(image.as_ptr().cast(), info.as_mut_ptr()) } == 0 {
        return None;
    }
    // SAFETY: dladdr succeeded and initialized the record.
    let base = unsafe { info.assume_init() }.dli_fbase.cast::<u8>();
    let image_offset = image.as_ptr().addr().checked_sub(base.addr())?;
    if base.is_null() || image_offset < PAGE {
        return None;
    }
    // SAFETY: dyld mapped the module header and redjs checked the first page.
    let header = unsafe { std::slice::from_raw_parts(base, PAGE) };
    let range = kernel_range(header, image_offset)?;
    // SAFETY: this is a bounded section of the same immutable RX segment.
    Some(unsafe { std::slice::from_raw_parts(base.add(range.start), range.len()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Vec<u8> {
        let mut bytes = vec![0; HEADER + SEGMENT + SECTION];
        let length = (SEGMENT + SECTION) as u32;
        for (i, value) in [0xfeed_facf, 0x0100_000c, 0, 6, 1, length]
            .into_iter()
            .enumerate()
        {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        let command = &mut bytes[HEADER..];
        command[0] = 0x19;
        command[4..8].copy_from_slice(&length.to_le_bytes());
        command[8..14].copy_from_slice(b"__TEXT");
        for at in [32, 48] {
            command[at..at + 8].copy_from_slice(&(2 * PAGE).to_le_bytes());
        }
        command[56] = 5;
        command[60] = 5;
        command[64] = 1;
        let section = &mut command[SEGMENT..];
        section[..6].copy_from_slice(b"__text");
        section[16..22].copy_from_slice(b"__TEXT");
        section[32..40].copy_from_slice(&PAGE.to_le_bytes());
        section[40] = 96;
        section[48..52].copy_from_slice(&(PAGE as u32).to_le_bytes());
        section[64..68].copy_from_slice(&0x8000_0400u32.to_le_bytes());
        bytes
    }

    #[test]
    fn only_a_bounded_executable_section_in_the_app_module_is_accepted() {
        let bytes = header();
        assert_eq!(kernel_range(&bytes, 2 * PAGE), Some(PAGE..PAGE + 96));
        assert!(kernel_range(&bytes, 3 * PAGE).is_none());
        for len in 0..bytes.len() {
            assert!(kernel_range(&bytes[..len], 2 * PAGE).is_none());
        }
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
        ] {
            let mut bad = bytes.clone();
            bad[at] ^= 1;
            assert!(kernel_range(&bad, 2 * PAGE).is_none(), "{at}");
        }
        let mut bad = bytes;
        bad[HEADER + SEGMENT + 40..HEADER + SEGMENT + 48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(kernel_range(&bad, 2 * PAGE).is_none());
    }
}
