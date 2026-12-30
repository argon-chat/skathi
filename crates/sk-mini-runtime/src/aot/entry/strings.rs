use super::{
    operations::calls, Array, Calls, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use crate::aot::string::FlatString;
use redjs::webapi::util::enc_bool;

use super::locale::strings as intl;
mod iterator;
mod literals;
mod methods;
pub(super) use iterator::{
    advance, match_iterator, next, string_iterator, MATCH_NEXT, STRING_NEXT,
};
pub(super) use methods::{emit, text};

const PROTOTYPE: u32 = js::STRING_PROTOTYPE;

type InstancePtr = *const *const RuntimeTable;

fn matches_at(s: &FlatString, n: &FlatString, at: usize) -> bool {
    at + n.len() as usize <= s.len() as usize
        && (0..n.len() as usize).all(|i| s.unit(at + i) == n.unit(i))
}

fn search(s: &FlatString, n: &FlatString, position: i32, reverse: bool) -> u64 {
    crate::aot::string::find_units(
        s.len() as usize,
        |i| s.unit(i),
        n.len() as usize,
        |i| n.unit(i),
        position as u32,
        reverse,
    ) as u64
}

unsafe fn pair(
    instance: InstancePtr,
    a: u64,
    b: u64,
    op: impl FnOnce(&FlatString, &FlatString) -> u64,
) -> OperationResult {
    // SAFETY: the calling stub borrows the active instance and roots both operands.
    let c = unsafe { calls(instance) };
    let value = match (c.vm.native_cell(a), c.vm.native_cell(b)) {
        (Some(NativeCell::String(s)), Some(NativeCell::String(n))) => op(s, n),
        _ => c.fail("Expected two flat strings for the AOT string operation.".into()),
    };
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn find<const REVERSE: bool>(
    p: InstancePtr,
    a: u64,
    b: u64,
    position: i32,
) -> OperationResult {
    // SAFETY: both strings are live in the lookup stub.
    unsafe { pair(p, a, b, |s, n| search(s, n, position, REVERSE)) }
}

#[skathi_macros::aot_fn]
unsafe fn has_at(p: InstancePtr, a: u64, b: u64, position: i32) -> OperationResult {
    // SAFETY: both strings are live in the lookup stub.
    unsafe {
        pair(p, a, b, |s, n| {
            u64::from(position >= 0 && matches_at(s, n, position as usize))
        })
    }
}

#[skathi_macros::aot_fn]
unsafe fn includes(p: InstancePtr, a: u64, b: u64) -> OperationResult {
    // SAFETY: both strings are live in the lookup stub.
    unsafe { pair(p, a, b, |s, n| enc_bool(search(s, n, 0, false) != u64::MAX)) }
}

#[skathi_macros::aot_fn]
unsafe fn ends_with(p: InstancePtr, a: u64, b: u64) -> OperationResult {
    // SAFETY: both strings are live in the lookup stub.
    unsafe {
        pair(p, a, b, |s, n| {
            enc_bool(
                s.len()
                    .checked_sub(n.len())
                    .is_some_and(|at| matches_at(s, n, at as usize)),
            )
        })
    }
}

#[skathi_macros::aot_fn]
unsafe fn equal(p: InstancePtr, a: u64, b: u64) -> u64 {
    // SAFETY: both strings are live in the lookup stub.
    unsafe {
        pair(p, a, b, |s, n| {
            u64::from(s.len() == n.len() && matches_at(s, n, 0))
        })
        .value
    }
}

#[skathi_macros::aot_fn]
unsafe fn find_character(p: InstancePtr, a: u64, character: u32, position: i32) -> OperationResult {
    // SAFETY: the image roots the flat string throughout the search.
    let c = unsafe { calls(p) };
    let value = match c.vm.native_cell(a) {
        Some(NativeCell::String(s)) => (position as u32..s.len())
            .find(|&i| s.unit(i as usize).map(u32::from) == Some(character))
            .map_or(u64::MAX, u64::from),
        _ => c.fail("Expected a flat string for a character search.".into()),
    };
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn substring(instance: InstancePtr, subject: u64, from: i32, to: i32) -> OperationResult {
    // SAFETY: the stub keeps the source string rooted until the new cell is returned.
    let c = unsafe { calls(instance) };
    OperationResult {
        value: part(c, subject, from, to).unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

fn part(c: &mut Calls<'_>, subject: u64, from: i32, to: i32) -> Result<u64, String> {
    match c.vm.native_cell(subject) {
        Some(NativeCell::String(s)) if from == 0 && to == s.len() as i32 => Ok(subject),
        Some(NativeCell::String(s)) => s
            .substring(from, to)
            .ok_or_else(|| format!("Invalid AOT substring range {from}..{to}."))
            .and_then(|part| c.vm.alloc_native(NativeCell::String(part)).map(|v| v.bits)),
        _ => Err("Expected a flat string for AOT substring.".into()),
    }
}

fn next_piece(
    start: u32,
    length: u32,
    width: u32,
    matches: impl Fn(u32) -> bool,
) -> Option<(u32, u32)> {
    if width == 0 {
        return (start < length).then_some((start + 1, start + 1));
    }
    if start > length {
        return None;
    }
    if let Some(last) = length.checked_sub(width)
        && let Some(at) = (start..=last).find(|&at| matches(at))
    {
        return Some((at, at + width));
    }
    Some((length, length + 1))
}

fn split_string(
    c: &mut Calls<'_>,
    subject: u64,
    separator: u64,
    limit: u32,
) -> Result<u64, String> {
    let mut result = Array::new(&[])?;
    let mut start = 0;
    for i in 0..limit {
        let (Some(NativeCell::String(s)), Some(NativeCell::String(n))) =
            (c.vm.native_cell(subject), c.vm.native_cell(separator))
        else {
            return Err("Expected two strings for AOT split.".into());
        };
        let Some((end, next)) =
            next_piece(start, s.len(), n.len(), |at| matches_at(s, n, at as usize))
        else {
            break;
        };
        let part = if start == 0 && end == s.len() {
            subject
        } else {
            let part = s
                .substring(start as i32, end as i32)
                .ok_or("Invalid AOT split range.")?;
            c.vm.alloc_native(NativeCell::String(part))?.bits
        };
        result.put(i as usize, part)?;
        start = next;
    }
    Ok(c.vm.alloc_native(NativeCell::Array(result))?.bits)
}

#[skathi_macros::aot_fn]
unsafe fn split(
    instance: InstancePtr,
    subject: u64,
    separator: u64,
    limit: u32,
) -> OperationResult {
    // SAFETY: the stub keeps both operands alive and cannot collect until the array is published.
    let c = unsafe { calls(instance) };
    OperationResult {
        value: split_string(c, subject, separator, limit).unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn change_case<const UPPER: bool>(instance: InstancePtr, base: u64) -> OperationResult {
    // SAFETY: the stub holds the resolved string live through the conversion.
    let c = unsafe { calls(instance) };
    let value = convert_case(c, base, UPPER).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

fn convert_case(c: &mut Calls<'_>, base: u64, upper: bool) -> Result<u64, String> {
    let Some(NativeCell::String(s)) = c.vm.native_cell(base) else {
        return Err("Expected an AOT string for case conversion.".into());
    };
    let units =
        crate::collections::change_case((0..s.len() as usize).map(|i| s.unit(i).unwrap()), upper);
    let result = FlatString::from_utf16(super::Header::string(), units.into_iter());
    c.vm.alloc_native(NativeCell::String(result))
        .map(|v| v.bits)
}

#[skathi_macros::aot_fn]
unsafe fn trim(instance: InstancePtr, base: u64, ends: u32) -> OperationResult {
    // SAFETY: the underlying UTF-16 units remain live while the range is selected.
    let c = unsafe { calls(instance) };
    let value = match ends {
        0 => trimmed(c, base, Trim::Start),
        1 => trimmed(c, base, Trim::End),
        2 => trimmed(c, base, Trim::Both),
        _ => Err("Invalid AOT trim request.".into()),
    }
    .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

enum Trim {
    Start,
    End,
    Both,
}

fn trimmed(c: &mut Calls<'_>, base: u64, ends: Trim) -> Result<u64, String> {
    let Some(NativeCell::String(s)) = c.vm.native_cell(base) else {
        return Err("Expected an AOT string for trim.".into());
    };

    let space = |at: usize| {
        matches!(
            s.unit(at),
            Some(
                9..=13
                | 32
                | 160
                | 0x1680
                | 0x2000..=0x200a
                | 0x2028
                | 0x2029
                | 0x202f
                | 0x205f
                | 0x3000
                | 0xfeff,
            )
        )
    };
    let (mut start, mut end) = (0, s.len() as usize);
    while !matches!(ends, Trim::End) && start < end && space(start) {
        start += 1;
    }
    while !matches!(ends, Trim::Start) && end > start && space(end - 1) {
        end -= 1;
    }
    part(c, base, start as i32, end as i32)
}

#[skathi_macros::aot_fn]
unsafe fn pad(
    instance: InstancePtr,
    base: u64,
    len: u32,
    filler: u64,
    start: u32,
) -> OperationResult {
    // SAFETY: the stub keeps the source and filler strings live throughout the call.
    let c = unsafe { calls(instance) };
    let value = methods::pad(c, base, len, filler, start != 0).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn repeat(instance: InstancePtr, base: u64, count: u32) -> OperationResult {
    // SAFETY: the string stays rooted while the repeat stub allocates its result.
    let c = unsafe { calls(instance) };
    OperationResult {
        value: methods::repeat(c, base, f64::from(count)).unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn locale_compare(instance: InstancePtr, base: u64, other: u64) -> OperationResult {
    // SAFETY: the comparison stub roots both input strings and requests the default locale.
    let c = unsafe { calls(instance) };
    let result = intl::compare(c, base, other, super::UNDEF, super::UNDEF);
    OperationResult {
        value: result
            .map(|order| order as u64)
            .unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn compare(instance: InstancePtr, a: u64, b: u64) -> OperationResult {
    // SAFETY: both resolved operands belong to the invoking image.
    unsafe {
        pair(instance, a, b, |s, t| {
            (0..s.len())
                .map(|i| s.unit(i as usize))
                .cmp((0..t.len()).map(|i| t.unit(i as usize))) as i64 as u64
        })
    }
}

#[skathi_macros::aot_fn]
unsafe fn unit(instance: InstancePtr, base: u64, index: u32) -> u64 {
    // SAFETY: the calling stub checks the index before requesting a code unit.
    let c = unsafe { calls(instance) };
    match c.vm.native_cell(base) {
        Some(NativeCell::String(s)) => s.unit(index as usize).map_or(u64::MAX, u64::from),
        _ => c.fail("Expected an AOT string for character access.".into()),
    }
}

pub(super) fn from_codes(c: &mut Calls<'_>, points: bool, args: &[u64]) -> Result<u64, String> {
    let mut units = Vec::with_capacity(args.len());
    for &arg in args {
        let n = super::numbers::coerce(c, arg)?;
        if !points {
            units.push(n.trunc().rem_euclid(65536.) as u16);
        } else if n.fract() != 0. || !(0.0..=0x10ffff as f64).contains(&n) {
            return Err("Invalid Unicode code point.".into());
        } else if n < 65536. {
            units.push(n as u16);
        } else {
            let code = n as u32 - 0x10000;
            units.extend([0xd800 + (code >> 10) as u16, 0xdc00 + (code & 1023) as u16]);
        }
    }
    let string = FlatString::from_utf16(super::Header::string(), units.into_iter());
    Ok(c.vm.alloc_native(NativeCell::String(string))?.bits)
}

#[skathi_macros::aot_fn]
unsafe fn step_match(instance: InstancePtr, receiver: u64) -> OperationResult {
    // SAFETY: the stub keeps the iterator and its input alive through the regexp operation.
    let c = unsafe { calls(instance) };
    let value = iterator::step(c, MATCH_NEXT, receiver)
        .map(|v| v.unwrap_or(redjs::webapi::util::NULL))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::STEP_MATCH_ITERATOR] = step_match as *const ();
    literals::install(slots);
    slots[op::STRING_TRIM] = trim as *const ();
    slots[op::STRING_LOCALE_COMPARE] = locale_compare as *const ();
    slots[op::STRING_REPEAT] = repeat as *const ();
    slots[op::STRING_CODE_UNIT_AT] = unit as *const ();
    slots[op::STRING_TO_LOWER_CASE] = change_case::<false> as *const ();
    slots[op::STRING_TO_UPPER_CASE] = change_case::<true> as *const ();
    slots[op::STRING_PAD] = pad as *const ();
    slots[op::SUBSTRING] = substring as *const ();
    slots[op::COMPARE_STRINGS] = compare as *const ();
    slots[op::STRING_HAS_AT] = has_at as *const ();
    slots[op::STRING_INDEX_OF_FROM] = find::<false> as *const ();
    slots[op::STRING_INDEX_OF_CHARACTER] = find_character as *const ();
    slots[op::STRINGS_ARE_EQUAL] = equal as *const ();
    slots[op::STRING_LAST_INDEX_OF] = find::<true> as *const ();
    slots[op::STRING_INCLUDES] = includes as *const ();
    slots[op::STRING_ENDS_WITH] = ends_with as *const ();
    // Both operations get a fresh array with writable storage.
    slots[op::STRING_SPLIT_STRING] = split as *const ();
    slots[op::STRING_SPLIT_WITH_OWN_STORAGE] = split as *const ();
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod split_tests {
    use super::super::{tests::fixture, NativeCell, Value};
    use super::{matches_at, next_piece, FlatString};
    use crate::aot::abi::op;

    #[test]
    fn split_ranges_preserve_empty_fields_and_utf16_boundaries() {
        let pieces = |s: &str, sep: &str| {
            let s = FlatString::new(super::super::Header::string(), s);
            let sep = FlatString::new(super::super::Header::string(), sep);
            let mut start = 0;
            let mut ranges = Vec::new();
            while let Some((end, next)) = next_piece(start, s.len(), sep.len(), |at| {
                matches_at(&s, &sep, at as usize)
            }) {
                ranges.push(start..end);
                start = next;
            }
            ranges
        };
        assert_eq!(pieces("🦀", ""), [0..1, 1..2]);
        assert!(pieces("", "").is_empty());
        assert_eq!(pieces("::x::::", "::"), [0..0, 2..3, 5..5, 7..7]);
        assert_eq!(pieces("a🦀é", "🦀"), [0..1, 3..4]);
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn split_uses_utf16_units_and_owns_mutable_results() {
        fixture(
            r#"(s:unknown,sep:unknown,mode:number) {
            if (typeof s !== "string" || typeof sep !== "string") return null;
            if (mode === 1) {
                const pieces = s.split(sep);
                pieces[0] = "updated";
                return pieces;
            }
            if (mode === 2) return s.split(sep, 2);
            if (mode === 0) return s.split(sep, 0);
            return s.split(sep);
        }"#,
            |m, f| {
                assert!(
                    m.image.uses(op::STRING_SPLIT_STRING)
                        && m.image.uses(op::STRING_SPLIT_WITH_OWN_STORAGE)
                );
                for (s, sep, mode, expected) in [
                    ("a,b,c", ",", 0., &[][..]),
                    ("a,b,c", ",", 2., &["a", "b"]),
                    ("пр🦀ив🦀", "🦀", 3., &["пр", "ив", ""]),
                    ("aaabaaa", "aa", 3., &["", "ab", "a"]),
                    ("A::B", "::", 1., &["updated", "B"]),
                    ("A::B", "::", 3., &["A", "B"]),
                    ("", "", 3., &[]),
                    ("", ":", 3., &[""]),
                    ("a", "abc", 3., &["a"]),
                    ("a🦀", "", 3., &["a", "�", "�"]),
                ] {
                    let args = [
                        m.string(s).unwrap(),
                        m.string(sep).unwrap(),
                        Value::number(mode),
                    ];
                    // SAFETY: the probe splits two rooted strings and can mutate the fresh result.
                    let result = unsafe { m.call(f, &args) }.unwrap();
                    m.collect(true);
                    let Some(NativeCell::Array(parts)) = m.vm.native_cell(result.bits) else {
                        panic!("Expected an array of split strings");
                    };
                    assert_eq!(parts.len(), expected.len());
                    for (bits, expected) in parts.elements().zip(expected) {
                        let Some(NativeCell::String(part)) = m.vm.native_cell(bits) else {
                            panic!("Expected a split string");
                        };
                        assert_eq!(part.to_string_lossy(), *expected);
                    }
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_substring_handles_utf16_indices() {
        fixture(
            "(s:string, a:number, b:number) { return s.substring(a,b); }",
            |m, f| {
                for (s, a, b, expected) in [
                    ("abécd", 1., 4., "béc"),
                    ("a🦀é", 3., 1., "🦀"),
                    ("a🦀é", 1., 2., "�"),
                ] {
                    let value = m.string(s).unwrap();
                    // SAFETY: the fixture clamps the integer bounds before requesting a flat substring.
                    let part =
                        unsafe { m.call(f, &[value, Value::number(a), Value::number(b)]) }.unwrap();
                    m.collect(true);
                    assert_eq!(m.text(&part).unwrap(), expected);
                }
            },
        );
    }
}
