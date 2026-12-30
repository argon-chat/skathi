use super::{
    calls, dec_f64, methods, result, view, Calls, Header, NativeCell, OperationResult, Ptr,
    ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use crate::aot::word;

pub(super) fn refresh_mirrors(c: &mut Calls<'_>) -> Result<(), String> {
    let statics = &mut c.layout.words[c.layout.statics.clone()];
    for (group, row) in c.image.records(50, 8)?.chunks_exact(8).enumerate() {
        let start = word(row, 0) as usize;
        let size = word(row, 4) as usize;
        if !start.is_multiple_of(8) || !size.is_multiple_of(32) {
            return Err("Invalid AOT typed array variable range.".into());
        }
        let entries = statics
            .get_mut(start / 8..(start + size) / 8)
            .ok_or("AOT typed array variable is out of bounds.")?;
        let mut common = usize::MAX;
        let mut vector = None;
        for mirror in entries.chunks_exact_mut(4) {
            let Some(NativeCell::Host(o,h)) = c.vm.native_cell(mirror[0])
                .filter(|cell| matches!(cell, NativeCell::Host(o, _) if matches!(Header::kind(o[0]), super::FIRST_TYPED_ARRAY_TYPE..=super::LAST_TYPED_ARRAY_TYPE) && o[5] & 7 == 0))
            else {
                mirror[1..].fill(0);
                common = 0;
                continue;
            };
            let width =
                c.vm.aot_view_kind(*h)
                    .and_then(|k| super::TYPES.iter().find(|row| row.kind == k))
                    .map_or(1, |row| row.width as u64);
            mirror[1] = o[2];
            mirror[2] = o[3].min((1 << 31) / width);
            common = if *vector.get_or_insert(o[2]) == o[2] {
                common.min((mirror[2] * width) as usize)
            } else {
                0
            };
            mirror[3] = width;
        }
        for mirror in entries.chunks_exact_mut(4) {
            mirror[3] = if group == 0 || common == 0 {
                0
            } else {
                common as u64 / mirror[3]
            };
        }
    }
    Ok(())
}

#[skathi_macros::aot_fn]
unsafe fn refresh(variable: usize, instance: Ptr) -> u64 {
    // SAFETY: the variable belongs to the active image's statics.
    let c = unsafe { calls(instance) };
    if let Err(e) = refresh_mirrors(c) {
        return c.fail(e);
    }
    let statics = &c.layout.words[c.layout.statics.clone()];
    variable
        .checked_sub(statics.as_ptr() as usize)
        .filter(|off| off.is_multiple_of(8))
        .and_then(|off| statics.get(off / 8 + 2))
        .copied()
        .unwrap_or(0)
}

#[skathi_macros::aot_fn]
unsafe fn check(instance: Ptr, address: u64) -> u64 {
    // SAFETY: the image owns the instance and its view until this operation returns.
    let c = unsafe { calls(instance) };
    if view(c, address)
        .and_then(|h| c.vm.aot_view_kind(h))
        .is_none()
    {
        return c.fail("Detached or out-of-bounds AOT typed array.".into());
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn move_bytes(dst: *mut u8, src: *const u8, n: usize) {
    if n > 0 {
        // SAFETY: trusted code has checked both spans. The two ranges can overlap.
        unsafe { std::ptr::copy(src, dst, n) }
    }
}

#[skathi_macros::aot_fn]
unsafe fn fast<const ID: u32>(instance: Ptr, target: u64, a: u64, b: u64) -> OperationResult {
    // SAFETY: all arguments belong to the currently executing image.
    let c = unsafe { calls(instance) };
    let allowed = |x| x == UNDEF || dec_f64(x).is_some_and(|v| v == v as i32 as f64);
    let mut run = view(c, target).is_some() && allowed(b);
    if ID == js::TYPED_ARRAY_PROTO_SET {
        run &= view(c, a).is_some();
    } else {
        run &= allowed(a);
    }
    let value = if run {
        methods::call(c, ID, target, &[a, b])
    } else {
        Ok(0)
    };
    result(c, value)
}

enum Encoding {
    Utf8,
    Latin1,
    Ascii,
}

fn encoding(c: &Calls<'_>, value: u64, len: bool) -> Option<Encoding> {
    let Some(NativeCell::String(s)) = c.vm.native_cell(value) else {
        return (value == UNDEF || len).then_some(Encoding::Utf8);
    };
    match s.try_text()?.as_str() {
        "utf8" | "utf-8" => Some(Encoding::Utf8),
        "latin1" | "binary" => Some(Encoding::Latin1),
        "ascii" => Some(Encoding::Ascii),
        _ => None,
    }
}

#[skathi_macros::aot_fn]
unsafe fn byte_length(instance: Ptr, value: u64, name: u64) -> OperationResult {
    // SAFETY: the native string remains live through this call.
    let c = unsafe { calls(instance) };
    let n = match (c.vm.native_cell(value), encoding(c, name, true)) {
        (Some(NativeCell::String(s)), Some(Encoding::Utf8)) => s.to_string_lossy().len(),
        (Some(NativeCell::String(s)), Some(_)) => s.len() as usize,
        _ => return result(c, Ok(0)),
    };
    result(c, Ok(redjs::webapi::util::enc_f64(n as f64)))
}

#[skathi_macros::aot_fn]
unsafe fn text(instance: Ptr, receiver: u64, name: u64, start: u64, end: u64) -> OperationResult {
    // SAFETY: the exposed view stays pinned while the bytes are decoded.
    let c = unsafe { calls(instance) };
    let value = (|| {
        let Some(NativeCell::Host(o, _)) = c.vm.native_cell(receiver).filter(
            |cell| matches!(cell, NativeCell::Host(o, h) if c.vm.aot_view_kind(*h) == Some(super::UINT8_KIND) && o[2] != 0),
        ) else {
            return Ok(0);
        };
        let index = |v, default| {
            if v == UNDEF {
                Some(default)
            } else {
                dec_f64(v)
                    .filter(|&n| n == n as u32 as f64)
                    .map(|n| n as usize)
            }
        };
        let (Some(a), Some(b)) = (index(start, 0), index(end, o[3] as usize)) else {
            return Ok(0);
        };
        if a > b || b > o[3] as usize {
            return Ok(0);
        }
        // SAFETY: the validated Uint8Array range is contained in the pinned allocation.
        let bytes = unsafe { std::slice::from_raw_parts((o[2] as *const u8).add(a), b - a) };
        let s = match encoding(c, name, false) {
            Some(Encoding::Latin1) => bytes.iter().map(|&b| char::from(b)).collect::<String>(),
            Some(Encoding::Ascii) => bytes.iter().map(|&b| char::from(b & 0x7f)).collect(),
            Some(Encoding::Utf8) => String::from_utf8_lossy(bytes).into_owned(),
            None => return Ok(0),
        };
        Ok(c.vm.alloc_native(NativeCell::string(&s))?.bits)
    })();
    result(c, value)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::REFRESH_VIEW_MIRROR] = refresh as *const ();
    slots[op::THROW_IF_TYPED_ARRAY_IS_DETACHED] = check as *const ();
    slots[op::TEXT_OF_BYTES] = text as *const ();
    slots[op::TYPED_ARRAY_SET_OF_ANY_VALUE] = fast::<{ js::TYPED_ARRAY_PROTO_SET }> as *const ();
    slots[op::TYPED_ARRAY_SUBARRAY_OF_ANY_VALUE] =
        fast::<{ js::TYPED_ARRAY_PROTO_SUBARRAY }> as *const ();
    slots[op::BYTE_LENGTH_OF_ANY_VALUE] = byte_length as *const ();
    slots[op::MOVE_BYTES] = move_bytes as *const ();
}
