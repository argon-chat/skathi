use super::super::numbers;
use super::{access, enc_i32, make, Array, Calls, UNDEF};

pub(super) fn flatten(
    c: &mut Calls<'_>,
    receiver: u64,
    args: &[u64],
    map: bool,
) -> Result<u64, String> {
    let len = access::length(c, receiver)?;
    let first = args.first().copied().unwrap_or(UNDEF);
    if map && !c.callable(first) {
        return Err("Array.flatMap requires a callable mapper.".into());
    }
    let depth = if map || first == UNDEF {
        1
    } else {
        numbers::coerce(c, first)? as usize
    };
    let this = args.get(1).copied().unwrap_or(UNDEF);
    let custom = access::species(c, receiver, 0)?;
    let mut index = 0;
    let mut result = Array::new(&[])?;
    let mut stack = vec![(receiver, 0..len)];
    while let Some((source, indices)) = stack.last_mut() {
        let Some(i) = indices.next() else {
            stack.pop();
            continue;
        };
        let mut value = access::element(c, *source, i, true)?;
        if value == 0 {
            continue;
        }
        if map && stack.len() == 1 {
            value = c.host_call(first, this, &[value, enc_i32(i as i32), receiver])?;
        }
        if stack.len() <= depth && access::is_array(c, value) {
            if stack.len() >= 4096 {
                return Err("Array nesting exceeds the mini flattening limit.".into());
            }
            stack.push((value, 0..access::length(c, value)?));
        } else if let Some(target) = custom {
            access::define(c, target, index, value)?;
            index += 1;
        } else {
            result.put(result.len(), value)?;
        }
    }
    match custom {
        Some(target) => Ok(target),
        None => make(c, result),
    }
}

#[cfg(test)]
mod tests {
    use super::super::NativeCell;
    use super::*;
    use crate::aot::{
        entry::{arrays::tests::elements, tests::fixture},
        Value,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_flat_respects_depth_and_skips_holes() {
        fixture(
            "(a:unknown[], depth:number) { return a.flat(depth); }",
            |m, f| {
                let inner = m.array(&[Value::number(3.)]).unwrap();
                let middle = Array::new(&[enc_i32(2), 0, inner.bits]).unwrap();
                let middle = m.vm.alloc_native(NativeCell::Array(middle)).unwrap();
                let outer = Array::new(&[enc_i32(1), 0, UNDEF, middle.bits]).unwrap();
                let outer = m.vm.alloc_native(NativeCell::Array(outer)).unwrap();
                for (depth, expected) in [
                    (Value::number(-2.), vec![enc_i32(1), UNDEF, middle.bits]),
                    (
                        Value::UNDEFINED,
                        vec![enc_i32(1), UNDEF, enc_i32(2), inner.bits],
                    ),
                    (
                        Value::number(1.9),
                        vec![enc_i32(1), UNDEF, enc_i32(2), inner.bits],
                    ),
                    (
                        Value::number(f64::INFINITY),
                        vec![enc_i32(1), UNDEF, enc_i32(2), enc_i32(3)],
                    ),
                ] {
                    // SAFETY: all three sparse array levels stay rooted for the call.
                    let result = unsafe { m.call(f, &[outer.clone(), depth]) }.unwrap();
                    assert_eq!(elements(m, &result), expected);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_flat_map_observes_writes_and_callback_receiver() {
        fixture(
            r#"(a:number[], key:string) {
                return a[key](function (this:number[], x:number, i:number, s:number[]) {
                    if (i === 0) s[2] = 42;
                    return s === this && i !== 3 ? [x, i] : [];
                }, a);
              }"#,
            |m, f| {
                let a = Array::new(&[enc_i32(2), 0, enc_i32(8), enc_i32(9)]).unwrap();
                let a = m.vm.alloc_native(NativeCell::Array(a)).unwrap();
                let key = m.string("flatMap").unwrap();
                // SAFETY: the callback writes an in-bounds index of the rooted input.
                let result = unsafe { m.call(f, &[a, key]) }.unwrap();
                assert_eq!(
                    elements(m, &result),
                    [enc_i32(2), enc_i32(0), enc_i32(42), enc_i32(2)]
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_flat_map_flattens_proxy_results_once() {
        fixture(
            r#"(a:number[], b:number[]) {
                const p = new Proxy(b, {
                    get(t,k,r) {
                        if (k === Symbol.isConcatSpreadable) return false;
                        if (k === "1") return 7;
                        return Reflect.get(t,k,r);
                    },
                    has(t,k) { return k === "1"; }
                });
                return a.flatMap<unknown>(x => x ? p : [b]);
              }"#,
            |m, f| {
                let a = m.array(&[Value::number(1.), Value::number(0.)]).unwrap();
                let b = m.array(&[Value::number(4.), Value::number(5.)]).unwrap();
                // SAFETY: both arrays stay rooted while the callback reads through the proxy.
                let result = unsafe { m.call(f, &[a, b.clone()]) }.unwrap();
                assert_eq!(elements(m, &result), [enc_i32(7), b.bits]);
            },
        );
    }
}
