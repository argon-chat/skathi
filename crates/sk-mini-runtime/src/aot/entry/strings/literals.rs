use super::{calls, Calls, FlatString, InstancePtr, NativeCell, OperationResult, ENTRY_COUNT};
use crate::aot::abi::op;
use std::arch::naked_asm;

fn pattern(c: &Calls<'_>, id: u32) -> Option<Vec<u16>> {
    let (bytes, wide) = c.image.text_by_id(id)?;
    Some(if wide {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect()
    } else {
        bytes.iter().copied().map(u16::from).collect()
    })
}

fn find(
    len: usize,
    unit: impl Fn(usize) -> u16,
    needle: &[u16],
    position: u32,
    reverse: bool,
) -> usize {
    let Some(last) = len.checked_sub(needle.len()) else {
        return usize::MAX;
    };
    let exact = |offset: &usize| {
        needle
            .iter()
            .enumerate()
            .all(|(i, &n)| n == unit(*offset + i))
    };
    if reverse {
        (0..=last.min((position as i32).max(0) as usize))
            .rev()
            .find(exact)
    } else {
        (position as usize..=last).find(exact)
    }
    .unwrap_or(usize::MAX)
}

unsafe fn slice<'a, T>(ptr: *const T, len: u32) -> &'a [T] {
    if len == 0 {
        return &[];
    }
    // SAFETY: the calling leaf stub holds this many readable, resolved code units.
    unsafe { std::slice::from_raw_parts(ptr, len as usize) }
}

#[skathi_macros::aot_fn]
unsafe fn find_units<T: Copy + Into<u16>, const REVERSE: bool>(
    p: InstancePtr,
    ptr: *const T,
    len: u32,
    id: u32,
    pos: u32,
) -> usize {
    // SAFETY: the caller passes a flat Latin-1 or UTF-16 buffer and an image literal.
    let (c, input) = unsafe { (calls(p), slice(ptr, len)) };
    match pattern(c, id) {
        Some(needle) => find(input.len(), |i| input[i].into(), &needle, pos, REVERSE),
        None => c.fail("Unknown string literal in AOT search.".into()) as usize,
    }
}

#[skathi_macros::aot_fn]
unsafe fn find_literal<const REVERSE: bool>(
    p: InstancePtr,
    base: u64,
    id: u32,
    pos: u32,
) -> OperationResult {
    // SAFETY: the calling stub roots the string while the literal table is consulted.
    let c = unsafe { calls(p) };
    let value = match (c.vm.native_cell(base), pattern(c, id)) {
        (Some(NativeCell::String(s)), Some(needle)) => find(
            s.len() as usize,
            |i| s.unit(i).unwrap(),
            &needle,
            pos,
            REVERSE,
        ) as u64,
        _ => c.fail("Invalid operands for AOT string literal search.".into()),
    };
    OperationResult {
        value,
        exception: 0,
    }
}

// These leaf operations omit the instance.
#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn split_leaf<T: Copy + Into<u16>>() {
    #[cfg(target_arch = "aarch64")]
    naked_asm!("mov x5, x26","b {target}",target=sym separate::<T>);
    #[cfg(target_arch = "x86_64")]
    naked_asm!("mov r9, r13","jmp {target}",target=sym separate::<T>);
}

#[skathi_macros::aot_fn]
unsafe fn separate<T: Copy + Into<u16>>(
    ptr: *const T,
    len: u32,
    id: u32,
    request: u32,
    bounds: *mut [u32; 2],
    p: InstancePtr,
) -> usize {
    // SAFETY: the stub holds the input and supplies one pair of writable offsets per piece.
    let (c, input) = unsafe { (calls(p), slice(ptr, len)) };
    let count = (request & 0x7fff_ffff) as usize;
    let all = request >> 31 != 0;
    let pairs = if count == 0 {
        &mut [][..]
    } else {
        // SAFETY: the high flag was excluded from the caller's capacity above.
        unsafe { std::slice::from_raw_parts_mut(bounds, count) }
    };
    let Some(needle) = pattern(c, id).filter(|s| !s.is_empty()) else {
        return c.fail("Expected a non-empty AOT split literal.".into()) as usize;
    };
    let mut pieces = 0;
    let mut start = 0;
    pairs.fill([u32::MAX; 2]);
    while pieces < count || all {
        let at = find(input.len(), |i| input[i].into(), &needle, start, false);
        if let Some(pair) = pairs.get_mut(pieces) {
            *pair = [start, len.min(at as u32)];
        }
        pieces += 1;
        if at == usize::MAX {
            break;
        }
        start = (at + needle.len()) as u32;
    }
    pieces
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn map_leaf<T: Copy + Into<u16>>() {
    #[cfg(target_arch = "aarch64")]
    naked_asm!("mov x3, x26","b {target}",target=sym lookup::<T>);
    #[cfg(target_arch = "x86_64")]
    naked_asm!("mov rcx, r13","jmp {target}",target=sym lookup::<T>);
}

#[skathi_macros::aot_fn]
unsafe fn lookup<T: Copy + Into<u16>>(owner: u64, ptr: *const T, len: u32, p: InstancePtr) -> i64 {
    // SAFETY: the caller pins both the Map storage and the source character buffer.
    let (c, subject) = unsafe { (calls(p), slice(ptr, len)) };
    let Some(NativeCell::Collection(map)) = c.vm.native_cell(owner) else {
        return -2;
    };
    let Ok((true, keys, values)) = super::super::collections::columns(c, owner) else {
        return -2;
    };
    for (&key, value) in keys.iter().zip(values) {
        if let Some(NativeCell::String(s)) = c.vm.native_cell(key)
            && s.len() == len
            && subject
                .iter()
                .enumerate()
                .all(|(i, &ch)| s.unit(i) == Some(ch.into()))
        {
            // Mini stores wide boxed values. The stub adds this offset to the table pointer.
            return (std::ptr::from_ref(value) as u64 - map[2]) as i64;
        }
    }
    -1
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn kept_pair() {
    #[cfg(target_arch = "aarch64")]
    naked_asm!("mov x0, x26","b {target}",target=sym lookup_pair);
    #[cfg(target_arch = "x86_64")]
    naked_asm!("mov rdi, r13","jmp {target}",target=sym lookup_pair);
}

#[skathi_macros::aot_fn]
unsafe fn lookup_pair(p: InstancePtr, pair: u32) -> u64 {
    // SAFETY: cached pairs are rooted by this instance's string constants.
    let c = unsafe { calls(p) };
    c.constants.pairs.get(&pair).copied().unwrap_or(0)
}

#[skathi_macros::aot_fn]
unsafe fn flatten(p: InstancePtr, base: u64) -> OperationResult {
    // SAFETY: the rooted mini string always owns an already resolved StringImpl.
    let c = unsafe { calls(p) };
    let value = match c.vm.native_cell(base) {
        Some(NativeCell::String(s)) => s.implementation(),
        _ => c.fail("Cannot flatten a non-string value.".into()),
    };
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn resolved(p: InstancePtr, base: u64) -> u64 {
    // SAFETY: the string implementation is live through the stub.
    u64::from(unsafe { flatten(p, base) }.value != 0)
}

#[skathi_macros::aot_fn]
unsafe fn narrow_subject(p: InstancePtr, ptr: *const u16, len: u32) -> usize {
    if len > 64 {
        return 0;
    }
    // SAFETY: the regexp stub supplies the flat input and retains the instance for its next read.
    let (c, input) = unsafe { (calls(p), slice(ptr, len)) };
    let dest = c.constants.narrow_subject.as_mut_slice();
    for (out, &unit) in dest[16..].iter_mut().zip(input) {
        let Ok(ch) = u8::try_from(unit) else {
            return 0;
        };
        *out = ch;
    }
    dest[16..].as_ptr() as usize
}

#[skathi_macros::aot_fn]
unsafe fn narrow_characters(p: InstancePtr, base: u64) -> u64 {
    // SAFETY: the root lives until the caller consumes the instance-local short-string record.
    let c = unsafe { calls(p) };
    let Some(NativeCell::String(s)) = c.vm.native_cell(base) else {
        return c.fail("Expected a string for AOT character narrowing.".into());
    };
    let out = &mut c.constants.short_text;
    out[0] = u64::from(s.len());
    if s.len() <= 128 {
        for i in 0..s.len() as usize {
            let Ok(ch) = u8::try_from(s.unit(i).unwrap()) else {
                out[0] = u32::MAX as u64;
                break;
            };
            let word = &mut out[1 + i / 8];
            let shift = i % 8 * 8;
            *word = (*word & !(255 << shift)) | (u64::from(ch) << shift);
        }
    }
    out.as_ptr() as u64
}

#[skathi_macros::aot_fn]
unsafe fn eq_register(p: InstancePtr, base: u64, register: u64) -> u64 {
    // SAFETY: the stub has already compared lengths and passes up to eight packed bytes.
    let c = unsafe { calls(p) };
    let Some(NativeCell::String(s)) = c.vm.native_cell(base) else {
        return c.fail("Expected a string for literal comparison.".into());
    };
    let n = s.len() as usize;
    if n == 0 || n > 8 {
        return 0;
    }
    let mut bytes = [0u8; 8];
    for (i, dest) in bytes[..n].iter_mut().enumerate() {
        let Ok(ch) = u8::try_from(s.unit(i).unwrap()) else {
            return 0;
        };
        *dest = ch;
    }
    // A seven-byte constant is loaded as two overlapping 32-bit words.
    if n == 7 {
        bytes.copy_within(3..7, 4);
    }
    u64::from(u64::from_le_bytes(bytes) == register)
}

fn equals(s: &FlatString, bytes: &[u8]) -> bool {
    s.len() as usize == bytes.len()
        && bytes
            .iter()
            .enumerate()
            .all(|(i, &b)| s.unit(i) == Some(u16::from(b)))
}

#[skathi_macros::aot_fn]
unsafe fn eq_characters(p: InstancePtr, base: u64, packed: u64) -> u64 {
    // SAFETY: both the character section and subject are owned by this invocation.
    let c = unsafe { calls(p) };
    let offset = packed as u32 as usize;
    let len = (packed >> 32) as usize;
    match (
        c.vm.native_cell(base),
        c.image
            .section(13)
            .and_then(|b| b.get(offset..offset + len)),
    ) {
        (Some(NativeCell::String(s)), Some(bytes)) => u64::from(equals(s, bytes)),
        _ => c.fail("Invalid AOT literal character range.".into()),
    }
}

fn switch(s: &FlatString, table: &[u8]) -> Option<u8> {
    let miss = *table.first()?;
    let mask = *table.get(1)? as usize;
    let len = s.len() as usize;
    if len > 255 {
        return Some(miss);
    }
    if len == 0 {
        return table.get(2 + 2 * (mask + 1)).copied();
    }
    let hash = ((usize::from(s.unit(0)?) << 2) ^ usize::from(s.unit(len - 1)?)) + len;
    let at = 2 + 2 * (hash & mask);
    let mut offset = u16::from_le_bytes(table.get(at..at + 2)?.try_into().ok()?) as usize;
    if offset == 0 {
        return Some(miss);
    }
    loop {
        let size = *table.get(offset)? as usize;
        if size == 0 {
            return Some(miss);
        }
        if size == len && equals(s, table.get(offset + 2..offset + 2 + size)?) {
            return table.get(offset + 1).copied();
        }
        offset += size + 2;
    }
}

#[skathi_macros::aot_fn]
unsafe fn switch_case(p: InstancePtr, base: u64, ptr: usize) -> u64 {
    // SAFETY: the caller supplies an address within this image's mapped code and literal tables.
    let c = unsafe { calls(p) };
    let offset = ptr.wrapping_sub(c.vm.code.0 as usize);
    let value = match c.vm.native_cell(base) {
        Some(NativeCell::String(s)) => c.image.code().get(offset..).and_then(|t| switch(s, t)),
        _ => None,
    };
    value.map_or_else(
        || c.fail("Invalid string switch table in AOT image.".into()),
        u64::from,
    )
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::FLATTEN] = flatten as *const ();
    slots[op::FIND_CHARACTERS8_IN_MAP] = map_leaf::<u8> as *const ();
    slots[op::FIND_CHARACTERS16_IN_MAP] = map_leaf::<u16> as *const ();
    slots[op::STRING_FIND_LONG_SEPARATORS8] = split_leaf::<u8> as *const ();
    slots[op::STRING_FIND_LONG_SEPARATORS16] = split_leaf::<u16> as *const ();
    slots[op::FIND_KEPT_STRING_OF_TWO_CHARACTERS] = kept_pair as *const ();
    slots[op::NARROW_SUBJECT] = narrow_subject as *const ();
    slots[op::STRING_FIND_LITERAL8] = find_units::<u8, false> as *const ();
    slots[op::STRING_REVERSE_FIND_LITERAL8] = find_units::<u8, true> as *const ();
    slots[op::STRING_FIND_LITERAL16] = find_units::<u16, false> as *const ();
    slots[op::STRING_REVERSE_FIND_LITERAL16] = find_units::<u16, true> as *const ();
    slots[op::STRING_EQUALS_CHARACTERS] = eq_characters as *const ();
    slots[op::STRING_EQUALS_LITERAL_IN_REGISTER] = eq_register as *const ();
    slots[op::STRING_INDEX_OF_LITERAL] = find_literal::<false> as *const ();
    slots[op::STRING_LAST_INDEX_OF_LITERAL] = find_literal::<true> as *const ();
    slots[op::NARROW_CHARACTERS_OF_STRING] = narrow_characters as *const ();
    slots[op::STRING_SWITCH_CASE] = switch_case as *const ();
    slots[op::TRY_RESOLVE_ROPE] = resolved as *const ();
}
