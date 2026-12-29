use super::{
    arrays,
    buffer::{index, range},
    checked_length, from_values, numbers, objects, view, Calls, UNDEF, V,
};
use crate::aot::abi::js;
use crate::aot::entry::{keyed, sort};
use redjs::webapi::util::{enc_i32, NULL};

fn values(c: &mut Calls<'_>, handle: V, start: usize, n: usize) -> Result<Vec<u64>, String> {
    (start..start + n)
        .map(|i| {
            super::read(c, handle, i)?.ok_or_else(|| "Typed array range is out of bounds.".into())
        })
        .collect()
}

fn write_values(c: &mut Calls<'_>, handle: V, start: usize, values: &[u64]) -> Result<(), String> {
    for (i, &v) in values.iter().enumerate() {
        super::write(c, handle, start + i, v)?;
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
        c.vm.typed_len(h).unwrap()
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
        c.vm.copy_typed(handle, start, h, 0, count)?;
    } else {
        for i in 0..count {
            let item = keyed::read(c, source, enc_i32(i as i32))?;
            super::write(c, handle, start + i, item)?;
        }
    }
    Ok(UNDEF)
}

pub(super) fn call(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
    let handle = view(c, receiver).ok_or("Expected a typed array receiver.")?;
    let k =
        c.vm.aot_view_kind(handle)
            .ok_or("The typed array is detached or out of bounds.")?;
    let len = c.vm.typed_len(handle).unwrap();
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
            if count != 0 {
                c.vm.copy_typed(handle, target, handle, start, count)?;
            }
            Ok(receiver)
        }
        js::TYPED_ARRAY_PROTO_FILL => {
            let word = if matches!(k, 10 | 11) {
                Some(super::super::bigint::to_u64(c, arg(0))?)
            } else {
                None
            };
            let value = if word.is_none() {
                numbers::coerce(c, arg(0))?
            } else {
                0.
            };
            let start = arrays::bound(len as i64, numbers::coerce(c, arg(1))? as i64);
            let end = if arg(2) == UNDEF {
                len
            } else {
                arrays::bound(len as i64, numbers::coerce(c, arg(2))? as i64)
            };
            let current = checked_length(c, handle)?;
            if let Some(word) = word {
                for i in start..end.min(current) {
                    c.vm.write_bigint(handle, i, word);
                }
            } else {
                c.vm.fill_typed(handle, start, end.min(current), value);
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
                    if let Some(ctor) = super::custom_species(c, receiver, k)? {
                        let start = arrays::bound(len as i64, f64::from_bits(values[0]) as i64);
                        let end = if arg(1) == UNDEF {
                            len
                        } else {
                            arrays::bound(len as i64, f64::from_bits(values[1]) as i64)
                        };
                        let count = end.saturating_sub(start);
                        if id == js::TYPED_ARRAY_PROTO_SLICE {
                            let (bits, to) = super::construct_species(
                                c,
                                ctor,
                                k,
                                &[enc_i32(count as i32)],
                                count,
                            )?;
                            if count > 0 {
                                let n = checked_length(c, handle)?.min(end).saturating_sub(start);
                                if n != 0 {
                                    c.vm.copy_typed(to, 0, handle, start, n)?;
                                }
                            }
                            return Ok(bits);
                        }
                        let buffer =
                            c.vm.buffer_get(handle, "buffer")
                                .ok_or("Missing typed array buffer.")?;
                        let offset =
                            c.vm.buffer_get(handle, "byteOffset")
                                .ok_or("Missing typed array offset.")?;
                        let width =
                            super::TYPES.iter().find(|r| r.kind == k).unwrap().width as usize;
                        let offset = f64::from_bits(offset) as usize + start * width;
                        let buffer = c.bindings.wrap(c.vm, buffer)?;
                        let args = [buffer, enc_i32(offset as i32), enc_i32(count as i32)];
                        let argc = if c.vm.aot_view_mode(handle) & 1 != 0 && arg(1) == UNDEF {
                            2
                        } else {
                            3
                        };
                        return super::construct_species(c, ctor, k, &args[..argc], 0).map(|p| p.0);
                    }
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
                let v = if matches!(k, 10 | 11) {
                    let word = super::super::bigint::to_u64(c, arg(1))?;
                    super::super::bigint::from_u64(c, word)?
                } else {
                    redjs::webapi::util::enc_f64(numbers::coerce(c, arg(1))?)
                };
                if i >= c.vm.typed_len(handle).unwrap_or_default() {
                    let message = "TypedArray.with index out of bounds.";
                    super::super::errors::raise(
                        c,
                        crate::aot::abi::builtin::RangeError.id,
                        message,
                    );
                    return Err(message.into());
                }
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
