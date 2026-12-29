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

fn write_values(c: &mut Calls<'_>, handle: V, start: usize, values: &[u64]) -> Result<(), String> {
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

pub(super) fn call(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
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
