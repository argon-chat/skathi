use super::{compare, JSString, ENTRY_COUNT};
use crate::aot::abi::op;

const NOT_FOUND: usize = usize::MAX;

unsafe fn units<'a, T>(characters: *const T, length: u32) -> &'a [T] {
    if length == 0 {
        return &[];
    }
    // SAFETY: the calling stub keeps the flat string's units live throughout the leaf call.
    unsafe { std::slice::from_raw_parts(characters, length as usize) }
}

#[skathi_macros::aot_fn]
unsafe fn find_character<T: Copy + Into<u32>>(
    characters: *const T,
    length: u32,
    character: u32,
    start: u32,
) -> usize {
    // SAFETY: the image passes a flat Latin-1 or UTF-16 slice of the selected width.
    let subject = unsafe { units(characters, length) };
    let start = start as usize;
    subject
        .get(start..)
        .and_then(|s| s.iter().position(|&x| x.into() == character))
        .map_or(NOT_FOUND, |i| start + i)
}

#[skathi_macros::aot_fn]
unsafe fn reverse_character<T: Copy + Into<u32>>(
    characters: *const T,
    length: u32,
    character: u32,
    position: i32,
) -> usize {
    if position < 0 {
        return NOT_FOUND;
    }
    // SAFETY: the image passes a flat Latin-1 or UTF-16 slice of the selected width.
    let subject = unsafe { units(characters, length) };
    let end = subject.len().min(position as usize + 1);
    subject[..end]
        .iter()
        .rposition(|&x| x.into() == character)
        .unwrap_or(NOT_FOUND)
}

pub(crate) fn find_units<T: Eq>(
    length: usize,
    subject: impl Fn(usize) -> T,
    width: usize,
    needle: impl Fn(usize) -> T,
    position: u32,
    reverse: bool,
) -> usize {
    let Some(last) = length.checked_sub(width) else {
        return NOT_FOUND;
    };
    let start = if reverse {
        last.min((position as i32).max(0) as usize)
    } else {
        position as usize
    };
    if start > last {
        return NOT_FOUND;
    }
    if width == 0 {
        return start;
    }
    let count = if reverse {
        start + width
    } else {
        length - start
    };
    let pattern = |i| needle(if reverse { width - 1 - i } else { i });
    let offset = |end| {
        if reverse {
            start + width - end
        } else {
            start + end - width
        }
    };
    // KMP scans in the requested direction, including overlapping matches.
    let mut prefix = vec![0; width];
    let mut matched = 0;
    for i in 1..width {
        while matched > 0 && pattern(i) != pattern(matched) {
            matched = prefix[matched - 1];
        }
        matched += usize::from(pattern(i) == pattern(matched));
        prefix[i] = matched;
    }
    matched = 0;
    for i in 0..count {
        let unit = subject(if reverse { count - 1 - i } else { start + i });
        while matched > 0 && unit != pattern(matched) {
            matched = prefix[matched - 1];
        }
        matched += usize::from(unit == pattern(matched));
        if matched == width {
            return offset(i + 1);
        }
    }
    NOT_FOUND
}

fn search<T: Eq>(subject: &[T], needle: &[T], position: u32, reverse: bool) -> usize {
    find_units(
        subject.len(),
        |i| &subject[i],
        needle.len(),
        |i| &needle[i],
        position,
        reverse,
    )
}

#[skathi_macros::aot_fn]
unsafe fn find<T: Eq, const REVERSE: bool>(
    characters: *const T,
    length: u32,
    other: *const T,
    other_length: u32,
    position: u32,
) -> usize {
    // SAFETY: this operation is selected only when both inputs have the same unit width.
    unsafe {
        search(
            units(characters, length),
            units(other, other_length),
            position,
            REVERSE,
        )
    }
}

#[skathi_macros::aot_fn]
unsafe fn separators<T: Copy + Into<u32>>(
    characters: *const T,
    length: u32,
    separator: u32,
    request: u32,
    bounds: *mut u32,
) -> usize {
    let count = (request & 0x7fff_ffff) as usize;
    let all = request >> 31 != 0;
    // SAFETY: the split stub passes a flat subject and two writable bounds per requested piece.
    let subject = unsafe { units(characters, length) };
    let pairs = if count == 0 {
        &mut [][..]
    } else {
        // SAFETY: the encoded count excludes the high flag bit. Each pair is two u32s.
        unsafe { std::slice::from_raw_parts_mut(bounds.cast::<[u32; 2]>(), count) }
    };
    let mut pieces = 0;
    let mut start = 0;
    for part in subject.split(|&x| x.into() == separator) {
        if let Some(pair) = pairs.get_mut(pieces) {
            *pair = [start, start + part.len() as u32];
        } else if !all {
            break;
        }
        start += part.len() as u32 + 1;
        pieces += 1;
    }
    pairs[pieces.min(count)..].fill([u32::MAX; 2]);
    pieces
}

#[skathi_macros::aot_fn]
unsafe fn utf8_length8(characters: *const u8, length: u32) -> usize {
    // SAFETY: the image supplies length Latin-1 bytes.
    let bytes = unsafe { units(characters, length) };
    bytes.len() + bytes.iter().filter(|&&b| !b.is_ascii()).count()
}

#[skathi_macros::aot_fn]
unsafe fn utf8_length16(characters: *const u16, length: u32) -> usize {
    // SAFETY: the image supplies length UTF-16 units, including possible lone surrogates.
    let text = unsafe { units(characters, length) };
    char::decode_utf16(text.iter().copied())
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
        .sum()
}

#[skathi_macros::aot_fn]
unsafe fn compare_cells(a: &JSString, b: &JSString) -> i64 {
    // SAFETY: all mini string cells own resolved StringImpls.
    unsafe { compare(&a.value, &b.value) }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::STRING_FIND_CHARACTER8] = find_character::<u8> as *const ();
    slots[op::STRING_FIND_CHARACTER16] = find_character::<u16> as *const ();
    slots[op::STRING_FIND_SEPARATORS8] = separators::<u8> as *const ();
    slots[op::STRING_FIND_SEPARATORS16] = separators::<u16> as *const ();
    slots[op::STRING_REVERSE_FIND_CHARACTER8] = reverse_character::<u8> as *const ();
    slots[op::STRING_REVERSE_FIND_CHARACTER16] = reverse_character::<u16> as *const ();
    slots[op::STRING_FIND8] = find::<u8, false> as *const ();
    slots[op::STRING_FIND16] = find::<u16, false> as *const ();
    slots[op::STRING_REVERSE_FIND8] = find::<u8, true> as *const ();
    slots[op::STRING_REVERSE_FIND16] = find::<u16, true> as *const ();
    slots[op::STRING_UTF8_LENGTH8] = utf8_length8 as *const ();
    slots[op::STRING_UTF8_LENGTH16] = utf8_length16 as *const ();
    slots[op::COMPARE_STRINGS_IN_PLACE] = compare_cells as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_offsets_are_utf16_indices_and_failures_are_full_width() {
        let s = [0x00ffu16, 0xd83e, 0xdd80, 0x00ff, 0xd83e, 0xdd80];
        // SAFETY: each slice and position refers to one of these live buffers.
        unsafe {
            assert_eq!(find_character(s.as_ptr(), 6, 0xff, 1), 3);
            assert_eq!(find_character(b"x".as_ptr(), 1, 0x178, 0), NOT_FOUND);
            assert_eq!(reverse_character(s.as_ptr(), 6, 0xff, -1), NOT_FOUND);
            assert_eq!(reverse_character(s.as_ptr(), 6, 0xff, 2), 0);
            assert_eq!(find::<_, false>(s.as_ptr(), 6, s[1..].as_ptr(), 2, 2), 4);
            assert_eq!(find::<_, true>(s.as_ptr(), 6, s[1..].as_ptr(), 2, 1), 1);
        }
        assert_eq!(search(b"aba", b"", 3, false), 3);
        assert_eq!(search(b"aba", b"", 4, false), NOT_FOUND);
        assert_eq!(search(b"aba", b"a", u32::MAX, true), 0);
        assert_eq!(search(b"aa", b"aaa", 1, true), NOT_FOUND);
    }

    #[test]
    fn search_handles_repeated_prefixes_and_overlaps() {
        let text = vec![b'a'; 524288];
        let mut needle = vec![b'a'; 262144];
        needle[262143] = b'b';
        assert_eq!(search(&text, &needle, 0, false), NOT_FOUND);
        needle.reverse();
        assert_eq!(search(&text, &needle, 262144, true), NOT_FOUND);
        assert_eq!(search(b"ababa", b"aba", 1, false), 2);
        assert_eq!(search(b"ababa", b"aba", 1, true), 0);
    }

    #[test]
    fn split_bounds_include_empty_and_missing_parts_and_optional_total() {
        let s = b"a::b:";
        let mut out = [0u32; 10];
        // SAFETY: the output buffer holds up to five pairs.
        unsafe {
            assert_eq!(separators(s.as_ptr(), 5, 58, 5, out.as_mut_ptr()), 4);
            assert_eq!(out, [0, 1, 2, 2, 3, 4, 5, 5, u32::MAX, u32::MAX]);
            assert_eq!(separators(s.as_ptr(), 5, 58, 2, out.as_mut_ptr()), 2);
            assert_eq!(
                separators(s.as_ptr(), 5, 58, 0x8000_0000, std::ptr::null_mut()),
                4
            );
        }
    }

    #[test]
    fn byte_lengths_replace_unpaired_surrogates() {
        let wide = [0x0061u16, 0xd83e, 0xdd80, 0xdfff];
        // SAFETY: both input arrays outlive the calls, and null is only passed at zero length.
        unsafe {
            assert_eq!(utf8_length8(std::ptr::null(), 0), 0);
            assert_eq!(utf8_length8([0x61, 0xe9, 0x80].as_ptr(), 3), 5);
            assert_eq!(utf8_length16(wide.as_ptr(), 4), 8);
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_search_and_split_use_the_flat_string_buffers() {
        use crate::aot::entry::tests::fixture;
        for (expr, expected) in [
            ("s.indexOf('!')", 2.),
            ("s.lastIndexOf('!')", 5.),
            ("s.split('!').length", 3.),
        ] {
            fixture(&format!("(s:string) {{return {expr};}}"), |m, f| {
                for input in ["éÿ!aa!", "🦀!яю!"] {
                    let value = m.string(input).unwrap();
                    // SAFETY: the probe reads the rooted flat string and returns an integer.
                    let result = unsafe { m.call(f, &[value]) }.unwrap();
                    assert_eq!(result.as_number(), Some(expected), "{expr}");
                }
            });
        }
        for (method, expected) in [("indexOf", 1.), ("lastIndexOf", 4.)] {
            fixture(
                &format!("(s:string,needle:string) {{return s.{method}(needle);}}"),
                |m, f| {
                    for (s, n) in [("aéÿaéÿ", "éÿ"), ("a🦀a🦀", "🦀"), ("ΩabΩab", "ab")]
                    {
                        let subject = m.string(s).unwrap();
                        let needle = m.string(n).unwrap();
                        // SAFETY: both strings are flat and rooted for the call.
                        let result = unsafe { m.call(f, &[subject, needle]) }.unwrap();
                        assert_eq!(result.as_number(), Some(expected), "{method}");
                    }
                },
            );
        }
    }
}
