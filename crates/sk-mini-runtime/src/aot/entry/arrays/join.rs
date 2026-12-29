use super::super::{numbers, objects, Header};
use super::{access, Calls, NativeCell, NULL, UNDEF};
use crate::aot::abi::js;
#[cfg(test)]
use crate::aot::abi::op;
use crate::aot::string::FlatString;

const COMMA: &[u16] = &[b',' as u16];

fn append(out: &mut Vec<u16>, units: &[u16]) -> Result<(), String> {
    if units.len() > i32::MAX as usize - out.len() || out.try_reserve(units.len()).is_err() {
        return Err("Array.join result is too long.".into());
    }
    out.extend_from_slice(units);
    Ok(())
}

fn convert(c: &mut Calls<'_>, v: u64) -> Result<Vec<u16>, String> {
    let value = numbers::primitive(c, v, "string")?;
    c.primitive_units(value)
}

fn render(c: &mut Calls<'_>, receiver: u64, separator: u64) -> Result<u64, String> {
    let length = access::length(c, receiver)?;
    let units;
    let separator = if separator == UNDEF {
        COMMA
    } else {
        units = convert(c, separator)?;
        units.as_slice()
    };
    let mut out = Vec::new();
    for i in 0..length {
        if i != 0 {
            append(&mut out, separator)?;
        }
        let value = access::element(c, receiver, i, false)?;
        if !matches!(value, 0 | NULL | UNDEF) {
            append(&mut out, &convert(c, value)?)?;
        }
    }
    let text = FlatString::from_utf16(Header::string(), out.into_iter());
    Ok(c.vm.alloc_native(NativeCell::String(text))?.bits)
}

pub(super) fn join(c: &mut Calls<'_>, receiver: u64, separator: u64) -> Result<u64, String> {
    if c.vm.native_cells.joining.contains(&receiver) {
        return Ok(c.vm.alloc_native(NativeCell::string(""))?.bits);
    }
    if c.vm.native_cells.joining.len() >= 64 {
        return Err("Array.join nesting is too deep.".into());
    }
    c.vm.native_cells.joining.push(receiver);
    let result = render(c, receiver, separator);
    c.vm.native_cells.joining.pop();
    result
}

pub(super) fn locale(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
    fn render_locale(
        c: &mut Calls<'_>,
        base: u64,
        args: &[u64],
        path: &mut Vec<u64>,
        out: &mut Vec<u16>,
    ) -> Result<(), String> {
        if path.contains(&base) {
            return Ok(());
        }
        if path.len() >= 64 {
            return Err("Array.toLocaleString nesting is too deep.".into());
        }
        path.push(base);
        let length = access::length(c, base)?;
        let key = c.layout.intern(&c.image, "toLocaleString")?;
        for i in 0..length {
            if i != 0 {
                append(out, COMMA)?;
            }
            let v = access::element(c, base, i, false)?;
            if matches!(v, 0 | NULL | UNDEF) {
                continue;
            }
            let result = if redjs::webapi::util::dec_f64(v).is_some() {
                c.intrinsic(js::NUMBER_PROTO_TO_LOCALE_STRING, v, args)?
            } else if matches!(c.vm.native_cell(v), Some(NativeCell::BigInt(_))) {
                c.intrinsic(js::BIG_INT_PROTO_TO_LOCALE_STRING, v, args)?
            } else if matches!(c.vm.native_cell(v), None | Some(NativeCell::String(_))) {
                v
            } else {
                let method =
                    objects::get(c, v, key)?.ok_or("Missing toLocaleString on array element.")?;
                if method == c.bindings.intrinsics[&js::ARRAY_PROTO_TO_LOCALE_STRING].bits {
                    render_locale(c, v, args, path, out)?;
                    continue;
                }
                c.host_call(method, v, args)?
            };
            append(out, &c.primitive_units(result)?)?;
        }
        path.pop();
        Ok(())
    }
    let mut units = Vec::new();
    render_locale(c, receiver, args, &mut Vec::new(), &mut units)?;
    let text = FlatString::from_utf16(Header::string(), units.into_iter());
    Ok(c.vm.alloc_native(NativeCell::String(text))?.bits)
}

pub(super) fn to_string(c: &mut Calls<'_>, receiver: u64) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, "join")?;
    if let Some(function) = objects::get(c, receiver, key)?
        && c.callable(function)
    {
        return c.host_call(function, receiver, &[]);
    }
    Ok(c.vm
        .alloc_native(NativeCell::string("[object Array]"))?
        .bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{array::Array, entry::tests::fixture, Value};
    use redjs::webapi::util::enc_i32;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_join_mapped_strings_and_default_separator() {
        fixture(
            r#"(a:string[]) { return a.map(x => x+"!").join(" "); }"#,
            |m, f| {
                assert!(m.image.uses(op::ARRAY_JOIN_OF_ANY_RECEIVER));
                let a = m.string("one").unwrap();
                let b = m.string("два").unwrap();
                let items = m.array(&[a, b]).unwrap();
                // SAFETY: the callback appends a constant to each rooted flat string.
                let result = unsafe { m.call(f, &[items]) }.unwrap();
                m.collect(true);
                assert_eq!(m.text(&result).unwrap(), "one! два!");
            },
        );
        fixture("(a:string, b:string) { return [a,b].join(); }", |m, f| {
            assert!(m.image.uses(op::ARRAY_JOIN));
            let a = m.string("one").unwrap();
            let b = m.string("two").unwrap();
            // SAFETY: both words remain rooted for the literal and the direct join operation.
            let result = unsafe { m.call(f, &[a, b]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "one,two");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_join_computed_preserves_empty_fields() {
        fixture(
            "(a:unknown[], k:string, sep:string) { return a[k](sep); }",
            |m, f| {
                let nested = m
                    .array(&[Value::boolean(false), Value::number(-0.)])
                    .unwrap();
                let items = Array::new(&[enc_i32(1), 0, NULL, UNDEF, nested.bits]).unwrap();
                let items = m.vm.alloc_native(NativeCell::Array(items)).unwrap();
                let key = m.string("join").unwrap();
                let sep = m.string("🦀").unwrap();
                // SAFETY: the boxed receiver and its nested array stay live for the dynamic call.
                let result = unsafe { m.call(f, &[items, key, sep]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "1🦀🦀🦀🦀false,0");
            },
        );
    }
}
