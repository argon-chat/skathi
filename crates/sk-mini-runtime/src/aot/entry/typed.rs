use super::{
    arrays, host::Bindings, numbers, objects, operations::calls, Calls, Header, Instance,
    NativeCell, OperationResult, RuntimeTable, Vm, ENTRY_COUNT,
};
use crate::aot::abi::{builtin, js, op, ty};
use crate::aot::cell::Words;
use crate::engine::{num, V};
use redjs::webapi::util::{dec_f64, enc_bool, enc_i32, UNDEF};

mod buffer {
    use super::{
        enc_bool, numbers, objects, view, Calls, NativeCell, ARRAY_BUFFER, DATA_VIEW,
        DATA_VIEW_KIND, UNDEF,
    };
    use crate::aot::abi::js;
    use crate::aot::entry::bigint;
    use crate::engine::{boolean, num, U, V};

    pub(super) fn index(c: &mut Calls<'_>, value: u64) -> Result<usize, String> {
        let n = numbers::coerce(c, value)?.trunc();
        if n < 0. || n > u32::MAX as f64 {
            return Err("Buffer index is out of range.".into());
        }
        Ok(n as usize)
    }

    pub(super) fn range(c: &mut Calls<'_>, args: &[u64]) -> Result<[V; 2], String> {
        let mut values = [U; 2];
        for (slot, &arg) in values.iter_mut().zip(args) {
            if arg != UNDEF {
                *slot = num(numbers::coerce(c, arg)?);
            }
        }
        Ok(values)
    }

    pub(super) fn view_args(c: &mut Calls<'_>, buffer: V, args: &[u64]) -> Result<[V; 3], String> {
        let mut values = [buffer, U, U];
        for (slot, &arg) in values[1..].iter_mut().zip(args) {
            if arg != UNDEF {
                *slot = num(index(c, arg)? as f64);
            }
        }
        Ok(values)
    }

    pub(super) fn call(
        c: &mut Calls<'_>,
        id: u32,
        receiver: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        let arg = |i| args.get(i).copied().unwrap_or(UNDEF);
        let first = arg(0);
        if id == ARRAY_BUFFER {
            let n = index(c, first)?;
            let options = arg(1);
            let max = if c.vm.native_cell(options).is_some() {
                let key = c.layout.intern(&c.image, "maxByteLength")?;
                objects::get(c, options, key)?
                    .filter(|&v| v != UNDEF)
                    .map(|v| index(c, v))
                    .transpose()?
            } else {
                None
            };
            let ab = c.vm.aot_array_buffer(n, max)?;
            return c.bindings.wrap(c.vm, ab);
        }
        if id == js::ARRAY_BUFFER_IS_VIEW {
            return Ok(enc_bool(
                view(c, first).is_some()
                    || matches!(c.vm.native_cell(first), Some(NativeCell::Host(_, h)) if c.vm.is_data_view(*h)),
            ));
        }
        if id == DATA_VIEW {
            let Some(&NativeCell::Host(_, buffer)) =
                c.vm.native_cell(first)
                    .filter(|cell| matches!(cell, NativeCell::Host(_, h) if c.vm.is_buffer(*h)))
            else {
                return Err("DataView requires an ArrayBuffer.".into());
            };
            let values = view_args(c, buffer, &args[1..])?;
            let result = c.vm.aot_buffer_method("DataView", U, &values)?;
            return c.bindings.wrap(c.vm, result);
        }
        let Some(&NativeCell::Host(_, handle)) = c.vm.native_cell(receiver) else {
            return Err("Expected an ArrayBuffer or DataView receiver.".into());
        };
        if matches!(
            id,
            js::ARRAY_BUFFER_PROTO_RESIZE
                | js::ARRAY_BUFFER_PROTO_SLICE
                | js::ARRAY_BUFFER_PROTO_TRANSFER
                | js::ARRAY_BUFFER_PROTO_TRANSFER_TO_FIXED_LENGTH
        ) {
            let current = c.vm.aot_buffer_length(handle)?;
            if id == js::ARRAY_BUFFER_PROTO_SLICE {
                let values = range(c, args)?;
                let result =
                    c.vm.aot_buffer_method("ArrayBuffer.prototype.slice", handle, &values)?;
                return c.bindings.wrap(c.vm, result);
            }
            let transfer = id != js::ARRAY_BUFFER_PROTO_RESIZE;
            let n = if transfer && first == UNDEF {
                current
            } else {
                index(c, first)?
            };
            let (result, affected) = c.vm.aot_change_buffer(
                handle,
                n,
                transfer,
                id == js::ARRAY_BUFFER_PROTO_TRANSFER_TO_FIXED_LENGTH,
            )?;
            super::refresh_views(c, affected)?;
            return c.bindings.wrap(c.vm, result);
        }
        if !c.vm.is_data_view(handle) {
            return Err("Expected a DataView receiver.".into());
        }
        let name = crate::aot::abi::builtin::DataView.method_name(id)?;
        let write = name.starts_with("set");
        let offset = index(c, first)?;
        let little = c.truthy(arg(if write { 2 } else { 1 }));
        if matches!(
            id,
            js::DATA_VIEW_PROTO_GET_BIG_INT64
                | js::DATA_VIEW_PROTO_GET_BIG_UINT64
                | js::DATA_VIEW_PROTO_SET_BIG_INT64
                | js::DATA_VIEW_PROTO_SET_BIG_UINT64
        ) {
            let value = if write {
                Some(bigint::to_u64(c, arg(1))?)
            } else {
                None
            };
            let word = c.vm.aot_data_word(handle, offset, little, value)?;
            return if write {
                Ok(UNDEF)
            } else if id == js::DATA_VIEW_PROTO_GET_BIG_INT64 {
                bigint::from_i64(c, word as i64)
            } else {
                bigint::from_u64(c, word)
            };
        }
        let key = format!("DataView.prototype.{name}");
        let values = if write {
            [
                num(offset as f64),
                num(numbers::coerce(c, arg(1))?),
                boolean(little),
            ]
        } else {
            [num(offset as f64), boolean(little), U]
        };
        if c.vm.aot_view_kind(handle) != Some(DATA_VIEW_KIND) {
            return Err("Expected an attached, in-bounds DataView.".into());
        }
        let result = c.vm.aot_buffer_method(&key, handle, &values)?;
        c.bindings.wrap(c.vm, result)
    }
}
mod methods {
    use super::{
        arrays,
        buffer::{index, range},
        checked_length, from_values, numbers, objects, view, Calls, UNDEF, V,
    };
    use crate::aot::abi::js;
    use crate::aot::entry::{keyed, sort};
    use redjs::webapi::util::{enc_i32, NULL};

    fn values(c: &Calls<'_>, handle: V, start: usize, n: usize) -> Result<Vec<u64>, String> {
        (start..start + n)
            .map(|i| {
                c.vm.aot_typed_get(handle, i)
                    .ok_or_else(|| "Typed array range is out of bounds.".into())
            })
            .collect()
    }

    fn write_values(
        c: &mut Calls<'_>,
        handle: V,
        start: usize,
        values: &[u64],
    ) -> Result<(), String> {
        for (i, &v) in values.iter().enumerate() {
            let n = numbers::number(c, v)?;
            c.vm.buffer_write(handle, start + i, n);
        }
        Ok(())
    }

    fn set(c: &mut Calls<'_>, handle: V, source: u64, offset: u64) -> Result<u64, String> {
        let start = index(c, offset)?;
        let len = checked_length(c, handle)?;
        if matches!(source, UNDEF | NULL) {
            return Err("TypedArray.set requires an array-like source.".into());
        }
        let source_view = view(c, source);
        let count = if let Some(h) = source_view {
            if c.vm.aot_view_kind(h).is_none() {
                return Err("Cannot read a detached or out-of-bounds typed array.".into());
            }
            c.vm.items(h).unwrap().len()
        } else if let Some(n) = keyed::read_length(c, source) {
            n as u32 as usize
        } else {
            let key = c.layout.intern(&c.image, "length")?;
            let n = objects::get(c, source, key)?.unwrap_or(UNDEF);
            numbers::coerce(c, n)? as usize
        };
        if start > len || count > len - start {
            return Err("TypedArray.set source exceeds the destination range.".into());
        }
        if let Some(h) = source_view {
            // A shared backing store permits overlap, even between different element types.
            let copy = values(c, h, 0, count)?;
            write_values(c, handle, start, &copy)?;
        } else {
            for i in 0..count {
                let item = keyed::read(c, source, enc_i32(i as i32))?;
                let n = numbers::coerce(c, item)?;
                c.vm.buffer_write(handle, start + i, n);
            }
        }
        Ok(UNDEF)
    }

    pub(super) fn call(
        c: &mut Calls<'_>,
        id: u32,
        receiver: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        let handle = view(c, receiver).ok_or("Expected a typed array receiver.")?;
        let k =
            c.vm.aot_view_kind(handle)
                .ok_or("The typed array is detached or out of bounds.")?;
        let len = c.vm.items(handle).unwrap().len();
        let arg = |i| args.get(i).copied().unwrap_or(UNDEF);
        let mut relative = |v| -> Result<i64, String> {
            let pos = numbers::coerce(c, v)? as i64;
            Ok(if pos < 0 { len as i64 + pos } else { pos })
        };
        match id {
            js::TYPED_ARRAY_PROTO_COPY_WITHIN => {
                let mut bound = |v| relative(v).map(|pos| pos.clamp(0, len as i64) as usize);
                let target = bound(arg(0))?;
                let start = bound(arg(1))?;
                let end = if arg(2) == UNDEF { len } else { bound(arg(2))? };
                let count = end.saturating_sub(start).min(len - target);
                if count == 0 {
                    return Ok(receiver);
                }
                let current = checked_length(c, handle)?;
                let count = count.min(current.saturating_sub(start.max(target)));
                let copy = values(c, handle, start, count)?;
                write_values(c, handle, target, &copy)?;
                Ok(receiver)
            }
            js::TYPED_ARRAY_PROTO_FILL => {
                let value = numbers::coerce(c, arg(0))?;
                let start = arrays::bound(len as i64, numbers::coerce(c, arg(1))? as i64);
                let end = if arg(2) == UNDEF {
                    len
                } else {
                    arrays::bound(len as i64, numbers::coerce(c, arg(2))? as i64)
                };
                let current = checked_length(c, handle)?;
                for i in start..end.min(current) {
                    c.vm.buffer_write(handle, i, value);
                }
                Ok(receiver)
            }
            js::TYPED_ARRAY_PROTO_REVERSE
            | js::TYPED_ARRAY_PROTO_SLICE
            | js::TYPED_ARRAY_PROTO_SUBARRAY => {
                let result = match id {
                    js::TYPED_ARRAY_PROTO_REVERSE => {
                        c.vm.aot_buffer_method("seq.reverse", handle, &[])?
                    }
                    _ => {
                        let values = range(c, args)?;
                        let key = if id == js::TYPED_ARRAY_PROTO_SLICE {
                            "seq.slice"
                        } else {
                            "seq.subarray"
                        };
                        c.vm.aot_buffer_method(key, handle, &values)?
                    }
                };
                c.bindings.wrap(c.vm, result)
            }
            js::TYPED_ARRAY_PROTO_SET => set(c, handle, arg(0), arg(1)),
            js::TYPED_ARRAY_PROTO_SORT
            | js::TYPED_ARRAY_PROTO_TO_REVERSED
            | js::TYPED_ARRAY_PROTO_TO_SORTED
            | js::TYPED_ARRAY_PROTO_WITH => {
                let replacement = if id == js::TYPED_ARRAY_PROTO_WITH {
                    let i = relative(arg(0))? as usize;
                    let v = redjs::webapi::util::enc_f64(numbers::coerce(c, arg(1))?);
                    Some((i, v))
                } else {
                    None
                };
                let mut list = values(c, handle, 0, len)?;
                match id {
                    js::TYPED_ARRAY_PROTO_TO_REVERSED => list.reverse(),
                    js::TYPED_ARRAY_PROTO_WITH => {
                        let (i, value) = replacement.unwrap();
                        *list
                            .get_mut(i)
                            .ok_or("TypedArray.with index out of bounds.")? = value;
                    }
                    _ => sort::stable(c, &mut list, arg(0), true)?,
                }
                if id == js::TYPED_ARRAY_PROTO_SORT {
                    write_values(c, handle, 0, &list)?;
                    Ok(receiver)
                } else {
                    from_values(c, k, &list)
                }
            }
            _ => {
                let method = match id {
                    js::TYPED_ARRAY_PROTO_AT => js::ARRAY_PROTO_AT,
                    js::TYPED_ARRAY_PROTO_ENTRIES => js::ARRAY_PROTO_ENTRIES,
                    js::TYPED_ARRAY_PROTO_EVERY => js::ARRAY_PROTO_EVERY,
                    js::TYPED_ARRAY_PROTO_FILTER => js::ARRAY_PROTO_FILTER,
                    js::TYPED_ARRAY_PROTO_FIND => js::ARRAY_PROTO_FIND,
                    js::TYPED_ARRAY_PROTO_FIND_INDEX => js::ARRAY_PROTO_FIND_INDEX,
                    js::TYPED_ARRAY_PROTO_FIND_LAST => js::ARRAY_PROTO_FIND_LAST,
                    js::TYPED_ARRAY_PROTO_FIND_LAST_INDEX => js::ARRAY_PROTO_FIND_LAST_INDEX,
                    js::TYPED_ARRAY_PROTO_FOR_EACH => js::ARRAY_PROTO_FOR_EACH,
                    js::TYPED_ARRAY_PROTO_INCLUDES => js::ARRAY_PROTO_INCLUDES,
                    js::TYPED_ARRAY_PROTO_INDEX_OF => js::ARRAY_PROTO_INDEX_OF,
                    js::TYPED_ARRAY_PROTO_JOIN => js::ARRAY_PROTO_JOIN,
                    js::TYPED_ARRAY_PROTO_KEYS => js::ARRAY_PROTO_KEYS,
                    js::TYPED_ARRAY_PROTO_LAST_INDEX_OF => js::ARRAY_PROTO_LAST_INDEX_OF,
                    js::TYPED_ARRAY_PROTO_MAP => js::ARRAY_PROTO_MAP,
                    js::TYPED_ARRAY_PROTO_REDUCE => js::ARRAY_PROTO_REDUCE,
                    js::TYPED_ARRAY_PROTO_REDUCE_RIGHT => js::ARRAY_PROTO_REDUCE_RIGHT,
                    js::TYPED_ARRAY_PROTO_SOME => js::ARRAY_PROTO_SOME,
                    js::TYPED_ARRAY_PROTO_TO_LOCALE_STRING => js::ARRAY_PROTO_TO_LOCALE_STRING,
                    js::TYPED_ARRAY_PROTO_VALUES | js::TYPED_ARRAY_PROTO_SYMBOL_ITERATOR => {
                        js::ARRAY_PROTO_VALUES
                    }
                    _ => return Err("Unknown TypedArray method.".into()),
                };
                match method {
                    js::ARRAY_PROTO_FILTER
                    | js::ARRAY_PROTO_MAP
                    | js::ARRAY_PROTO_EVERY
                    | js::ARRAY_PROTO_SOME
                    | js::ARRAY_PROTO_FOR_EACH
                    | js::ARRAY_PROTO_REDUCE
                    | js::ARRAY_PROTO_REDUCE_RIGHT => {
                        arrays::iterate(c, method, receiver, args, Some(k))
                    }
                    _ => arrays::method(c, method, receiver, args),
                }
            }
        }
    }
}
mod operations {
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

    unsafe extern "sysv64" fn refresh(variable: usize, instance: Ptr) -> u64 {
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

    unsafe extern "sysv64" fn check(instance: Ptr, address: u64) -> u64 {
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

    unsafe extern "sysv64" fn move_bytes(dst: *mut u8, src: *const u8, n: usize) {
        if n > 0 {
            // SAFETY: trusted code has checked both spans. The two ranges can overlap.
            unsafe { std::ptr::copy(src, dst, n) }
        }
    }

    unsafe extern "sysv64" fn fast<const ID: u32>(
        instance: Ptr,
        target: u64,
        a: u64,
        b: u64,
    ) -> OperationResult {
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

    unsafe extern "sysv64" fn byte_length(instance: Ptr, value: u64, name: u64) -> OperationResult {
        // SAFETY: the native string remains live through this call.
        let c = unsafe { calls(instance) };
        let n = match (c.vm.native_cell(value), encoding(c, name, true)) {
            (Some(NativeCell::String(s)), Some(Encoding::Utf8)) => s.to_string_lossy().len(),
            (Some(NativeCell::String(s)), Some(_)) => s.len() as usize,
            _ => return result(c, Ok(0)),
        };
        result(c, Ok(redjs::webapi::util::enc_f64(n as f64)))
    }

    unsafe extern "sysv64" fn text(
        instance: Ptr,
        receiver: u64,
        name: u64,
        start: u64,
        end: u64,
    ) -> OperationResult {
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
        slots[op::TYPED_ARRAY_SET_OF_ANY_VALUE] =
            fast::<{ js::TYPED_ARRAY_PROTO_SET }> as *const ();
        slots[op::TYPED_ARRAY_SUBARRAY_OF_ANY_VALUE] =
            fast::<{ js::TYPED_ARRAY_PROTO_SUBARRAY }> as *const ();
        slots[op::BYTE_LENGTH_OF_ANY_VALUE] = byte_length as *const ();
        slots[op::MOVE_BYTES] = move_bytes as *const ();
    }
}

const PROTOTYPE: u32 = js::TYPED_ARRAY_PROTOTYPE;
const ARRAY_BUFFER: u32 = js::ARRAY_BUFFER;
const DATA_VIEW: u32 = js::DATA_VIEW;
const ARRAY_BUFFER_PROTO: u32 = js::ARRAY_BUFFER_PROTOTYPE;
const DATA_VIEW_PROTO: u32 = js::DATA_VIEW_PROTOTYPE;
const ARRAY_BUFFER_TYPE: u8 = ty::ARRAY_BUFFER;
const FIRST_TYPED_ARRAY_TYPE: u8 = ty::INT8_ARRAY;
const LAST_TYPED_ARRAY_TYPE: u8 = ty::BIG_UINT64_ARRAY;
const DATA_VIEW_TYPE: u8 = ty::DATA_VIEW;
const UINT8_KIND: u32 = 2;
const DATA_VIEW_KIND: u32 = 12;
fn getter(
    c: &mut Calls<'_>,
    class: &super::builtin::Class,
    id: u32,
    receiver: u64,
) -> Result<u64, String> {
    let Some(NativeCell::Host(o, _)) = c.vm.native_cell(receiver) else {
        return Err("Invalid buffer getter receiver.".into());
    };
    match (class.prototype, Header::kind(o[0])) {
        (Some(PROTOTYPE), FIRST_TYPED_ARRAY_TYPE..=LAST_TYPED_ARRAY_TYPE)
        | (Some(ARRAY_BUFFER_PROTO), ARRAY_BUFFER_TYPE)
        | (Some(DATA_VIEW_PROTO), DATA_VIEW_TYPE) => {}
        _ => return Err("Invalid buffer getter receiver.".into()),
    }
    let key = c.layout.intern(&c.image, class.method_name(id)?)?;
    property(c, receiver, key)?.ok_or_else(|| "Missing buffer property.".into())
}

struct ArrayBuffer;
#[skathi_macros::aot_class(ArrayBuffer)]
impl ArrayBuffer {
    #[constructor]
    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        buffer::call(c, id, receiver, args)
    }

    #[getter(byteLength, detached, maxByteLength, resizable)]
    fn get(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
        getter(c, &builtin::ArrayBuffer, id, receiver)
    }
}

struct DataView;
#[skathi_macros::aot_class(DataView)]
impl DataView {
    #[constructor]
    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        buffer::call(c, id, receiver, args)
    }

    #[getter(buffer, byteLength, byteOffset)]
    fn get(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
        getter(c, &builtin::DataView, id, receiver)
    }
}

struct TypedArray;
#[skathi_macros::aot_class(TypedArray)]
impl TypedArray {
    #[constructor]
    fn construct(_: &mut Calls<'_>, _: &[u64]) -> Result<u64, String> {
        Err("Use a concrete typed array constructor.".into())
    }

    #[getter(buffer, byteLength, byteOffset, length)]
    fn get(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
        getter(c, &builtin::TypedArray, id, receiver)
    }

    #[static_method(from, of)]
    fn from(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let k = TYPES
            .iter()
            .find(|row| c.bindings.intrinsics[&row.class.id].bits == receiver)
            .ok_or("TypedArray.from and of require a typed array constructor.")?
            .kind;
        if id == js::TYPED_ARRAY_OF {
            return from_values(c, k, args);
        }
        from_source(c, k, args)
    }

    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        methods::call(c, id, receiver, args)
    }
}

struct ViewKind {
    class: &'static super::builtin::Class,
    kind: u32,
    width: i32,
}
impl ViewKind {
    const fn new(class: &'static super::builtin::Class, kind: u32, width: i32) -> Self {
        Self { class, kind, width }
    }
}

// The operand of NewTypedArray uses JSC's order, while redjs assigns its own kind numbers.
const TYPES: [ViewKind; 10] = [
    ViewKind::new(&builtin::Int8Array, 1, 1),
    ViewKind::new(&builtin::Uint8Array, UINT8_KIND, 1),
    ViewKind::new(&builtin::Uint8ClampedArray, 3, 1),
    ViewKind::new(&builtin::Int16Array, 4, 2),
    ViewKind::new(&builtin::Uint16Array, 5, 2),
    ViewKind::new(&builtin::Int32Array, 6, 4),
    ViewKind::new(&builtin::Uint32Array, 7, 4),
    ViewKind::new(&builtin::Float16Array, 13, 2),
    ViewKind::new(&builtin::Float32Array, 8, 4),
    ViewKind::new(&builtin::Float64Array, 9, 8),
];

impl Instance<'_> {
    pub(super) fn bind_typed(&mut self) -> Result<(), String> {
        for id in [
            js::LINK_TIME_CONSTANT_ARRAY_FROM_FAST_WITHOUT_MAP_FN,
            js::LINK_TIME_CONSTANT_TYPED_ARRAY_FROM_FAST,
            js::LINK_TIME_CONSTANT_TYPED_ARRAY_LENGTH,
            js::LINK_TIME_CONSTANT_IS_TYPED_ARRAY_OUT_OF_BOUNDS,
        ] {
            let function = self.native_function(false, crate::engine::U)?;
            self.bindings.intrinsics.insert(id, function);
            self.bindings.handlers.insert(id, linked);
        }
        let width_key = self.layout.intern(&self.image, "BYTES_PER_ELEMENT")?;
        for ViewKind { class, width, .. } in TYPES {
            for id in [class.id, class.prototype.unwrap()] {
                let holder = self.bindings.intrinsics[&id].bits;
                let cells = &mut self.vm.native_cells;
                cells
                    .members
                    .entry(holder)
                    .or_default()
                    .insert(width_key, enc_i32(width));
                cells.added_keys.entry(holder).or_default().push(width_key);
                cells
                    .descriptors
                    .entry(holder)
                    .or_default()
                    .insert(width_key, 0);
            }
        }
        Ok(())
    }
}

fn linked(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
    let first = args.first().copied().unwrap_or(UNDEF);
    match id {
        js::LINK_TIME_CONSTANT_TYPED_ARRAY_LENGTH => {
            let handle = view(c, first).ok_or("Expected a typed array.")?;
            Ok(enc_i32(checked_length(c, handle)? as i32))
        }
        js::LINK_TIME_CONSTANT_IS_TYPED_ARRAY_OUT_OF_BOUNDS => {
            let handle = view(c, first).ok_or("Expected a typed array.")?;
            Ok(enc_bool(c.vm.aot_view_kind(handle).is_none()))
        }
        _ => {
            let source = args.get(1).copied().unwrap_or(UNDEF);
            if !arrays::default_array_iterator(c, source)? {
                return Ok(UNDEF);
            }
            if id == js::LINK_TIME_CONSTANT_ARRAY_FROM_FAST_WITHOUT_MAP_FN {
                if first == c.bindings.intrinsics[&js::ARRAY].bits || first == UNDEF {
                    return arrays::from(c, &[source]);
                }
            } else if let Some(row) = TYPES
                .iter()
                .find(|r| c.bindings.intrinsics[&r.class.id].bits == first)
            {
                return from_array(c, row.kind, source);
            }
            Ok(UNDEF)
        }
    }
}

fn kind(ty: u32) -> Result<u32, String> {
    TYPES
        .get(ty.wrapping_sub(1) as usize)
        .map(|row| row.kind)
        .ok_or_else(|| format!("Unsupported AOT typed array kind {ty}."))
}

fn publish(words: &mut Words, info: &redjs::glue::RjsHeldBytes, mode: u64) {
    if info.kind == 0 {
        // JSArrayBuffer::m_impl points to an ArrayBuffer with shared at +32 and byte length at +48.
        words[2] = words.address() + 24;
        words[5] = info.data as u64;
        words[9] = info.byte_length;
    } else {
        words[2..6].copy_from_slice(&[info.data as u64, info.length, info.byte_offset, mode]);
    }
}

pub(crate) fn refresh_detached(vm: &mut Vm, affected: Vec<V>) -> Result<(), String> {
    super::callbacks::with_frame(vm, |c| refresh_views(c, affected))
}

fn refresh_views(c: &mut Calls<'_>, affected: Vec<V>) -> Result<(), String> {
    for v in affected {
        let Some(&bits) = c.vm.native_cells.wrappers.get(&v) else {
            continue;
        };
        let info =
            c.vm.pin_aot_typed(v)?
                .ok_or("Missing buffer after resize.")?;
        let mode = if info.kind == 0 {
            0
        } else {
            c.vm.aot_view_mode(v)
        };
        if let Some(NativeCell::Host(o, _)) = c.vm.native_cell_mut(bits) {
            publish(o, &info, mode);
        }
    }
    operations::refresh_mirrors(c)
}

pub(super) fn wrap(bindings: &Bindings, vm: &mut Vm, handle: V) -> Result<Option<u64>, String> {
    let Some(info) = vm.pin_aot_typed(handle)? else {
        return Ok(None);
    };
    let (ty, proto) = match info.kind {
        0 => (ARRAY_BUFFER_TYPE, ARRAY_BUFFER_PROTO),
        DATA_VIEW_KIND => (DATA_VIEW_TYPE, DATA_VIEW_PROTO),
        k => {
            let i = TYPES
                .iter()
                .position(|row| row.kind == k)
                .ok_or("Unknown typed array view.")?;
            (
                FIRST_TYPED_ARRAY_TYPE + i as u8,
                TYPES[i].class.prototype.unwrap(),
            )
        }
    };
    let mut words = Words::new(if ty == ARRAY_BUFFER_TYPE { 10 } else { 6 });
    words[0] = Header::typed(ty).bits();
    let mode = if ty == ARRAY_BUFFER_TYPE {
        0
    } else {
        vm.aot_view_mode(handle)
    };
    publish(&mut words, &info, mode);
    let address = vm.alloc_native(NativeCell::Host(words, handle))?.bits;
    vm.native_cells
        .prototypes
        .insert(address, bindings.intrinsics[&proto].bits);
    vm.native_cells.wrappers.insert(handle, address);
    Ok(Some(address))
}

pub(super) fn view(c: &Calls<'_>, base: u64) -> Option<V> {
    match c.vm.native_cell(base)? {
        NativeCell::Host(o, h)
            if matches!(
                Header::kind(o[0]),
                FIRST_TYPED_ARRAY_TYPE..=LAST_TYPED_ARRAY_TYPE
            ) =>
        {
            Some(*h)
        }
        _ => None,
    }
}

pub(super) fn checked_length(c: &Calls<'_>, handle: V) -> Result<usize, String> {
    c.vm.aot_view_kind(handle)
        .and_then(|_| c.vm.items(handle))
        .map(Vec::len)
        .ok_or_else(|| "The typed array is detached or out of bounds.".into())
}

pub(super) fn property(c: &mut Calls<'_>, base: u64, key: u32) -> Result<Option<u64>, String> {
    let Some(NativeCell::Host(words, handle)) = c.vm.native_cell(base) else {
        return Ok(None);
    };
    let kind = Header::kind(words[0]);
    if !(ARRAY_BUFFER_TYPE..=DATA_VIEW_TYPE).contains(&kind) {
        return Ok(None);
    }
    let handle = *handle;
    let Some(name) = c.layout.name(&c.image, key) else {
        return Ok(None);
    };
    if (FIRST_TYPED_ARRAY_TYPE..=LAST_TYPED_ARRAY_TYPE).contains(&kind) {
        if name == "length" {
            return Ok(c.vm.items(handle).map(|xs| enc_i32(xs.len() as i32)));
        }
        if let Ok(index) = name.parse::<usize>()
            && index.to_string() == name
        {
            return Ok(c.vm.aot_typed_get(handle, index));
        }
    }
    if kind == DATA_VIEW_TYPE
        && matches!(name.as_str(), "byteOffset" | "byteLength")
        && c.vm.aot_view_kind(handle).is_none()
    {
        return Err("The DataView is detached or out of bounds.".into());
    }
    if matches!(
        name.as_str(),
        "byteLength" | "byteOffset" | "buffer" | "maxByteLength" | "resizable" | "detached"
    ) && let Some(v) = c.vm.buffer_get(handle, &name)
    {
        return c.bindings.wrap(c.vm, v).map(Some);
    }
    Ok(None)
}

fn allocate(c: &mut Calls<'_>, k: u32, args: &[V]) -> Result<u64, String> {
    let handle = c.vm.aot_typed_new(k, args)?;
    c.bindings.wrap(c.vm, handle)
}

pub(super) fn output(c: &mut Calls<'_>, k: u32, len: usize) -> Result<(u64, V), String> {
    let bits = allocate(c, k, &[num(len as f64)])?;
    let handle = view(c, bits).ok_or("Missing AOT typed array.")?;
    Ok((bits, handle))
}

pub(super) fn from_values(c: &mut Calls<'_>, k: u32, values: &[u64]) -> Result<u64, String> {
    let (bits, handle) = output(c, k, values.len())?;
    for (i, &v) in values.iter().enumerate() {
        let x = numbers::coerce(c, if v == 0 { UNDEF } else { v })?;
        c.vm.buffer_write(handle, i, x);
    }
    Ok(bits)
}

fn from_source(c: &mut Calls<'_>, k: u32, args: &[u64]) -> Result<u64, String> {
    let source = args.first().copied().unwrap_or(UNDEF);
    let mapper = args.get(1).copied().unwrap_or(UNDEF);
    let this = args.get(2).copied().unwrap_or(UNDEF);
    if mapper != UNDEF && !c.callable(mapper) {
        return Err("TypedArray.from requires a callable mapper.".into());
    }
    let values = arrays::ProtocolIterator::open(c, source)?
        .map(|iter| iter.collect(c, usize::MAX))
        .transpose()?;
    let len = match &values {
        Some(values) => values.len(),
        None => arrays::access::length(c, source)?,
    };
    let (bits, handle) = output(c, k, len)?;
    for i in 0..len {
        let mut item = match &values {
            Some(values) => values[i],
            None => arrays::access::element(c, source, i, false)?,
        };
        if mapper != UNDEF {
            item = c.host_call(mapper, this, &[item, enc_i32(i as i32)])?;
        }
        let n = numbers::coerce(c, item)?;
        c.vm.buffer_write(handle, i, n);
    }
    Ok(bits)
}

struct View;
#[skathi_macros::aot_class(
    Int8Array,
    Uint8Array,
    Uint8ClampedArray,
    Int16Array,
    Uint16Array,
    Int32Array,
    Uint32Array,
    Float16Array,
    Float32Array,
    Float64Array
)]
impl View {
    #[constructor]
    fn construct(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let k = TYPES
            .iter()
            .find(|row| row.class.id == id)
            .ok_or("Unsupported typed array constructor.")?
            .kind;
        if let Some(&v) = args.first() {
            match c.vm.native_cell(v) {
                Some(&NativeCell::Host(_, h)) if c.vm.is_buffer(h) => {
                    let values = buffer::view_args(c, h, &args[1..])?;
                    return allocate(c, k, &values);
                }
                Some(&NativeCell::Host(_, h)) if view(c, v).is_some() => {
                    if c.vm.aot_view_kind(h).is_none() {
                        return Err("Cannot copy a detached or out-of-bounds typed array.".into());
                    }
                    return allocate(c, k, &[h]);
                }
                Some(NativeCell::String(_) | NativeCell::BigInt(_) | NativeCell::Symbol(_))
                | None => {
                    let len = buffer::index(c, v)?;
                    return allocate(c, k, &[num(len as f64)]);
                }
                Some(NativeCell::Array(_)) => return from_array(c, k, v),
                Some(_) => return from_source(c, k, &[v]),
            }
        }
        allocate(c, k, &[])
    }
}

type Ptr = *const *const RuntimeTable;
fn result(c: &mut Calls<'_>, r: Result<u64, String>) -> OperationResult {
    OperationResult {
        value: r.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn new(instance: Ptr, ty: u32, len: f64) -> OperationResult {
    // SAFETY: the allocating image owns this call context.
    let c = unsafe { calls(instance) };
    let r = kind(ty).and_then(|k| allocate(c, k, &[num(len)]));
    result(c, r)
}

fn from_array(c: &mut Calls<'_>, k: u32, source: u64) -> Result<u64, String> {
    if arrays::default_array_iterator(c, source)?
        && let Some(NativeCell::Array(a)) = c.vm.native_cell(source)
        && a.elements().all(|v| dec_f64(v).is_some() || v == UNDEF)
    {
        let values = a.elements().collect::<Vec<_>>();
        return from_values(c, k, &values);
    }
    from_source(c, k, &[source])
}

unsafe extern "sysv64" fn plain_array(instance: Ptr, source: u64, ty: u32) -> OperationResult {
    // SAFETY: the active image keeps its source array live.
    let c = unsafe { calls(instance) };
    let r = if matches!(c.vm.native_cell(source), Some(NativeCell::Array(_))) {
        kind(ty).and_then(|k| from_array(c, k, source))
    } else {
        Ok(0)
    };
    result(c, r)
}

unsafe extern "sysv64" fn copy_literal(
    instance: Ptr,
    data: *const u8,
    len: u32,
    buffer: u32,
) -> OperationResult {
    // SAFETY: the active image keeps literal bytes live throughout the call.
    let c = unsafe { calls(instance) };
    let r = if buffer != 0 {
        Err("Bun Buffer literals are unavailable in mini.".into())
    } else if len != 0 && data.is_null() {
        Err("Missing AOT byte literal.".into())
    } else {
        allocate(c, UINT8_KIND, &[num(len as f64)]).and_then(|bits| {
            let Some(NativeCell::Host(o, _)) = c.vm.native_cell(bits) else {
                return Err("Missing AOT byte array.".into());
            };
            if len != 0 {
                // SAFETY: the trusted literal has len bytes, and the fresh Uint8Array owns len writable bytes.
                unsafe { std::ptr::copy_nonoverlapping(data, o[2] as *mut u8, len as usize) };
            }
            Ok(bits)
        })
    };
    result(c, r)
}

unsafe extern "sysv64" fn put(instance: Ptr, address: u64, index: u64, value: f64) {
    // SAFETY: the view is rooted by the current AOT frame.
    let c = unsafe { calls(instance) };
    if let Some(handle) = view(c, address) {
        c.vm.buffer_write(handle, index as usize, value);
    } else {
        c.fail("Expected a writable AOT typed array.".into());
    }
}

unsafe extern "sysv64" fn length(view: *const u64) -> u64 {
    // SAFETY: this leaf operation receives a live JSArrayBufferView without an instance.
    unsafe { view.add(3).read() }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    operations::install(slots);
    slots[op::NEW_TYPED_ARRAY] = new as *const ();
    slots[op::COPY_BYTE_LITERAL] = copy_literal as *const ();
    slots[op::TYPED_ARRAY_PUT] = put as *const ();
    slots[op::TYPED_ARRAY_LENGTH] = length as *const ();
    slots[op::TYPED_ARRAY_OF_PLAIN_ARRAY] = plain_array as *const ();
}

#[cfg(test)]
mod basic_tests {
    use super::*;
    use crate::aot::entry::{tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_array_resizes_during_argument_conversion() {
        fixture(
            r#"(fill:string, copy:string) {
                const buf = new ArrayBuffer(2,{maxByteLength:6});
                const t = new Uint8Array(buf);
                t[fill](7, {valueOf(){buf.resize(4);return 0;}});
                const filled = t.join();
                buf.resize(6);
                t.set([1,2,3,4,5,6]);
                t[copy](0, {valueOf(){buf.resize(4);return 3;}});
                return filled + "|" + t.join();
            }"#,
            |m, f| {
                let args = [m.string("fill").unwrap(), m.string("copyWithin").unwrap()];
                // SAFETY: the entry accesses a length-tracking view through checked methods.
                let result = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "7,7,0,0|4,2,3,4");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_array_detach_invalidates_methods_and_iterators_but_not_callback_count() {
        fixture(
            r#"(set:string, values:string, each:string) {
                const t = new Uint8Array([1,2]);
                const it = t[values]();
                it.next();
                let sum = 0;
                t[each]((v,i) => { if (!i) t.buffer.transfer(); sum += v === undefined ? 10 : v; });
                try { it.next(); } catch { sum += 20; }
                const s = new Uint8Array(2);
                try { s[set]([7],{valueOf(){s.buffer.transfer();return 0;}}); }
                catch { sum += 40; }
                return sum;
            }"#,
            |m, f| {
                let set = m.string("set").unwrap();
                let each = m.string("forEach").unwrap();
                for method in ["keys", "values", "entries"] {
                    let name = m.string(method).unwrap();
                    // SAFETY: only checked methods access the views after detachment.
                    let result = unsafe { m.call(f, &[set.clone(), name, each.clone()]) }.unwrap();
                    assert_eq!(result.bits, enc_i32(71), "{method}");
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_array_from_and_map_convert_each_result_before_the_next_mapping() {
        fixture(
            r#"(map:string, from:string) {
                let n = 0;
                const shared = {valueOf(){return n;}};
                const mapper = (_:number,i:number) => { n = i + 1; return shared as unknown as number; };
                const a = [1,2];
                const b = Uint8Array.from(a,mapper);
                const d = b[map](mapper);
                const e = Uint8Array[from](a,mapper);
                const copy = Uint8Array.from(a);
                a[Symbol.iterator] = () => [9].values();
                const empty = new Uint8Array({} as ArrayLike<number>);
                return [b.join(),d.join(),e.join(),copy.join(),new Uint8Array(a).join(),empty.length].join("|");
            }"#,
            |m, f| {
                let keys = [m.string("map").unwrap(), m.string("from").unwrap()];
                // SAFETY: each output is a fresh owned Uint8Array.
                let result = unsafe { m.call(f, &keys) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "1,2|1,2|1,2|1,2|9|0");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_base64_lookup_shares_redjs_bytes() {
        fixture(
            r#"() { const t = new Uint8Array(128).fill(255); const abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"; for(let j=0;j<64;j++) t[abc.charCodeAt(j)] = j; return t; }"#,
            |m, f| {
                assert!(
                    m.image.uses(op::NEW_TYPED_ARRAY)
                        && m.image.uses(op::TYPED_ARRAY_PUT)
                        && m.image.uses(op::TYPED_ARRAY_LENGTH)
                );
                // SAFETY: the loop uses ASCII indices in a freshly allocated 128-byte view.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                m.collect(true);
                let handle = m.vm.host_value(result.bits).unwrap();
                let info = m.vm.pin_aot_typed(handle).unwrap().unwrap();
                assert_eq!((info.kind, info.length, info.byte_offset), (2, 128, 0));
                let Some(NativeCell::Host(words, _)) = m.vm.native_cell(result.bits) else {
                    panic!("Expected a Uint8Array view")
                };
                assert_eq!(words[2], info.data as u64);
                assert_eq!((words[0] >> 40) as u8, 52);
                for (i, value) in [
                    (0, 255),
                    (65, 0),
                    (90, 25),
                    (97, 26),
                    (43, 62),
                    (47, 63),
                    (127, 255),
                ] {
                    assert_eq!(m.vm.aot_typed_get(handle, i), Some(enc_i32(value)));
                }
                m.vm.buffer_write(handle, 0, 259.);
                // SAFETY: the handle and its pinned backing store are rooted by result.
                assert_eq!(unsafe { info.data.cast::<u8>().read() }, 3);
                drop(result);
                m.collect(true);
                assert!(m.vm.aot_typed_get(handle, 0).is_none());
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_byte_literals_are_independent() {
        fixture(r#"() { return Uint8Array.fromHex("61ff00"); }"#, |m, f| {
            assert!(m.image.uses(op::COPY_BYTE_LITERAL));
            // SAFETY: this literal copies three bytes from the same immutable AOT image.
            let a = unsafe { m.call(f, &[]) }.unwrap();
            let first = m.vm.host_value(a.bits).unwrap();
            m.vm.buffer_write(first, 0, 0.);
            // SAFETY: the previous call cannot overwrite the image's literal bytes.
            let b = unsafe { m.call(f, &[]) }.unwrap();
            let second = m.vm.host_value(b.bits).unwrap();
            assert_ne!(first, second);
            assert_eq!(m.vm.aot_typed_get(first, 0), Some(enc_i32(0)));
            for (index, byte) in [97, 255, 0].into_iter().enumerate() {
                assert_eq!(m.vm.aot_typed_get(second, index), Some(enc_i32(byte)));
            }
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_dynamic_fill_clips_negative_end() {
        fixture(
            "(k:string) { const t = new Uint8Array(6); t[k](260,1,-1); return [t[0],t[1],t[5],t.length,t.byteLength,t.byteOffset]; }",
            |m, f| {
                let key = m.string("fill").unwrap();
                // SAFETY: the entry reads a bounded range of an owned typed array.
                let result = unsafe { m.call(f, &[key]) }.unwrap();
                let Some(NativeCell::Array(a)) = m.vm.native_cell(result.bits) else {
                    panic!("Expected an array result");
                };
                assert_eq!(
                    a.elements().collect::<Vec<_>>(),
                    [0, 4, 0, 6, 6, 0].map(enc_i32)
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_typed_array_copies_plain_arrays() {
        fixture("(xs:number[]) { return new Uint8Array(xs); }", |m, f| {
            assert!(m.image.uses(op::TYPED_ARRAY_OF_PLAIN_ARRAY));
            let input = m.array(&[Value::number(-1.), Value::number(257.)]).unwrap();
            // SAFETY: the source is a rooted, two-element array of integers.
            let result = unsafe { m.call(f, &[input]) }.unwrap();
            let handle = m.vm.host_value(result.bits).unwrap();
            assert_eq!(m.vm.aot_typed_get(handle, 0), Some(enc_i32(255)));
            assert_eq!(m.vm.aot_typed_get(handle, 1), Some(enc_i32(1)));
            assert_eq!(m.vm.aot_typed_get(handle, 2), None);
        });
    }
}
