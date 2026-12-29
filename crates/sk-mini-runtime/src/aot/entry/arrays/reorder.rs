use super::super::{keyed, numbers, sort};
use super::{access, bound, enc_i32, of, Calls, UNDEF};
use crate::aot::abi::js;

pub(super) fn store(c: &mut Calls<'_>, base: u64, i: usize, value: u64) -> Result<(), String> {
    let key = enc_i32(i as i32);
    if value == 0 {
        keyed::remove(c, base, key, true).map(|_| ())
    } else if let Some(super::NativeCell::Array(a)) = c.vm.native_cell(base)
        && (a.elements().nth(i).is_some_and(|v| v != 0) || access::plain_hole(c, base, i))
    {
        super::mutate(c, base, |a| a.put(i, value))
    } else {
        keyed::write(c, base, key, value, true)
    }
}

pub(super) fn method(c: &mut Calls<'_>, id: u32, base: u64, args: &[u64]) -> Result<u64, String> {
    let len = access::length(c, base)?;
    let arg = |i| args.get(i).copied().unwrap_or(UNDEF);
    let pos = |c: &mut Calls<'_>, i| numbers::coerce(c, arg(i)).map(|n| n as i64);
    match id {
        js::ARRAY_PROTO_COPY_WITHIN => {
            let to = bound(len as i64, pos(c, 0)?);
            let from = bound(len as i64, pos(c, 1)?);
            let end = if arg(2) == UNDEF {
                len
            } else {
                bound(len as i64, pos(c, 2)?)
            };
            let count = end.saturating_sub(from).min(len - to);
            for step in 0..count {
                let i = if from < to && to < from + count {
                    count - step - 1
                } else {
                    step
                };
                let item = access::element(c, base, from + i, true)?;
                store(c, base, to + i, item)?;
            }
            Ok(base)
        }
        js::ARRAY_PROTO_SORT | js::ARRAY_PROTO_TO_SORTED => {
            if arg(0) != UNDEF && !c.callable(arg(0)) {
                return Err("Expected a callable array comparator.".into());
            }
            let mut items = Vec::new();
            for i in 0..len {
                let item = access::element(c, base, i, id == js::ARRAY_PROTO_SORT)?;
                if item != 0 {
                    items.push(item);
                }
            }
            sort::stable(c, &mut items, arg(0), false)?;
            if id == js::ARRAY_PROTO_TO_SORTED {
                return of(c, &items);
            }
            for i in 0..len {
                store(c, base, i, items.get(i).copied().unwrap_or(0))?;
            }
            Ok(base)
        }
        js::ARRAY_PROTO_TO_SPLICED => {
            let start = bound(len as i64, pos(c, 0)?);
            let remove = match args.len() {
                0 => 0,
                1 => len - start,
                _ => (pos(c, 1)?.max(0) as usize).min(len - start),
            };
            let mut items = Vec::new();
            for i in 0..start {
                items.push(access::element(c, base, i, false)?);
            }
            items.extend_from_slice(args.get(2..).unwrap_or_default());
            for i in start + remove..len {
                items.push(access::element(c, base, i, false)?);
            }
            of(c, &items)
        }
        js::ARRAY_PROTO_WITH => {
            let index = pos(c, 0)?;
            let index = if index < 0 { len as i64 + index } else { index } as usize;
            if index >= len {
                return Err("Array.with index is out of range.".into());
            }
            let mut items = Vec::new();
            for i in 0..len {
                items.push(if i == index {
                    arg(1)
                } else {
                    access::element(c, base, i, false)?
                });
            }
            of(c, &items)
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use crate::aot::entry::tests::fixture;
    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_copy_sort_and_replace() {
        for (src, want) in [
            (
                r#"() {const a=Array.of(3,10,1,2); return [a.toSorted().join(),a.sort((x,y)=>x-y).join(),a.copyWithin(1,0,3).join()].join("|");}"#,
                "1,10,2,3|1,2,3,10|1,1,2,3",
            ),
            (
                r#"() {const a=[1,2,3];return [a.toSpliced(-2,1,5,6).join(),a.with(-1,4).join(),a.join()].join("|");}"#,
                "1,5,6,3|1,2,4|1,2,3",
            ),
            (
                r#"() {return [1234,null,0].toLocaleString("en-US",{useGrouping:false});}"#,
                "1234,,0",
            ),
        ] {
            fixture(src, |m, f| {
                // SAFETY: this fixture takes no arguments and returns a string.
                let value = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), want);
            });
        }
    }
}
