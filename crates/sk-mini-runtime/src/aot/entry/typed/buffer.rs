use super::{
    enc_bool, numbers, objects, view, Calls, NativeCell, ARRAY_BUFFER, DATA_VIEW, DATA_VIEW_KIND,
    UNDEF,
};
use crate::aot::abi::{builtin, js};
use crate::aot::entry::{bigint, errors};
use crate::engine::{boolean, num, Vm, U, V};

pub(super) fn index(c: &mut Calls<'_>, value: u64) -> Result<usize, String> {
    let n = numbers::coerce(c, value)?.trunc();
    if n < 0. || n > 9_007_199_254_740_991. {
        let message = "Buffer index is out of range.";
        errors::raise(c, builtin::RangeError.id, message);
        return Err(message.into());
    }
    Ok(n as usize)
}

fn access<T>(
    c: &mut Calls<'_>,
    handle: V,
    operation: impl FnOnce(&mut Vm) -> Result<T, String>,
) -> Result<T, String> {
    // Coercion can detach or resize the view. Only the element range remains to check.
    if c.vm.aot_view_kind(handle) != Some(DATA_VIEW_KIND) {
        return Err("Expected an attached, in-bounds DataView.".into());
    }
    operation(c.vm).inspect_err(|message| {
        errors::raise(c, builtin::RangeError.id, message);
    })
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

pub(super) fn call(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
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
        let word = access(c, handle, |vm| {
            vm.aot_data_word(handle, offset, little, value)
        })?;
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
    let result = access(c, handle, |vm| vm.aot_buffer_method(&key, handle, &values))?;
    c.bindings.wrap(c.vm, result)
}
