use super::{
    advance, calls, compile, search, string, Calls, Header, InstancePtr, NativeCell,
    OperationResult, STICKY, UNDEF,
};
#[cfg(test)]
use crate::aot::abi::op;
use crate::aot::{abi::ty, array::Array};

pub(in crate::aot::entry) fn split(
    c: &mut Calls<'_>,
    base: u64,
    separator: u64,
    limit: u32,
) -> Result<Option<u64>, String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(separator) else {
        return Ok(None);
    };
    if Header::kind(o[0]) != ty::REG_EXP_OBJECT {
        return Ok(None);
    }
    let mut result = Array::new(&[])?;
    let limit = limit as usize;
    if limit != 0 {
        let flags = (o[7] >> 16) as u32 & 255;
        let regex = compile(&c.primitive_units(o[14])?, flags)?;
        let s = c.primitive_units(base)?;
        let mut start = 0;
        let mut position = 0;
        // @@split searches from zero independently of lastIndex, including for sticky patterns.
        'matches: while position < s.len()
            && let Some(m) = search(&regex, flags & !STICKY, &s, position)
        {
            if m.start() == s.len() {
                break;
            }
            if m.end() == start {
                position = advance(&s, position, flags);
                continue;
            }
            result.put(result.len(), string(c, &s[start..m.start()])?)?;
            if result.len() == limit {
                break;
            }
            for group in m.captures {
                let value = match group {
                    Some(range) => string(c, &s[range])?,
                    None => UNDEF,
                };
                result.put(result.len(), value)?;
                if result.len() == limit {
                    break 'matches;
                }
            }
            start = m.range.end;
            position = start;
        }
        if result.len() < limit && !(s.is_empty() && search(&regex, flags, &s, 0).is_some()) {
            let tail = if start == 0 {
                base
            } else {
                string(c, &s[start..])?
            };
            result.put(result.len(), tail)?;
        }
    }
    Ok(Some(c.vm.alloc_native(NativeCell::Array(result))?.bits))
}

pub(super) unsafe extern "sysv64" fn operation(
    instance: InstancePtr,
    base: u64,
    separator: u64,
    limit: u32,
) -> OperationResult {
    // SAFETY: the stub keeps the source and separator alive until the resulting array is returned.
    let c = unsafe { calls(instance) };
    let result = split(c, base, separator, limit)
        .and_then(|v| v.ok_or_else(|| "Expected an AOT regular expression for split.".into()));
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{tests, Instance},
        Image, Value,
    };

    fn fields(m: &Instance<'_>, result: &Value) -> Vec<Option<Vec<u16>>> {
        let Some(NativeCell::Array(a)) = m.vm.native_cell(result.bits) else {
            panic!("Expected an array of split fields");
        };
        a.elements()
            .map(|v| match m.vm.native_cell(v) {
                Some(NativeCell::String(s)) => {
                    Some((0..s.len() as usize).map(|i| s.unit(i).unwrap()).collect())
                }
                _ if v == UNDEF => None,
                _ => panic!("Expected a string or an unmatched capture"),
            })
            .collect()
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn split_regexp_preserves_last_index_and_counts_missing_captures() {
        let bytes = tests::compile(
            r#"const re = /(,)|(-)/gy;
            globalThis.parts = (s:string, n:number) => {
                re.test(",");
                return s.split(re, n);
            };
            globalThis.index = () => re.lastIndex;"#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!(image.uses(op::STRING_SPLIT_REG_EXP));
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: the module runs synchronous string operations on a rooted RegExp.
        unsafe {
            m.evaluate(1).unwrap();
            let parts = m.global("parts").unwrap();
            let index = m.global("index").unwrap();
            let input = m.string("a,b-🦀").unwrap();
            let result = m.call(&parts, &[input, Value::number(5.)]).unwrap();
            m.collect(true);
            assert_eq!(m.call(&index, &[]).unwrap().as_number(), Some(1.));
            let expected = [Some("a"), Some(","), None, Some("b"), None]
                .map(|s| s.map(|s| s.encode_utf16().collect::<Vec<_>>()));
            assert_eq!(fields(&m, &result), expected);
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn split_regexp_empty_matches_advance_by_unit_or_code_point() {
        tests::fixture(
            r#"(s:string, key:string, unicode:boolean) {
                return s[key](unicode ? /(?:)/u : /(?:)/);
            }"#,
            |m, f| {
                let key = m.string("split").unwrap();
                for (text, unicode, expected) in [
                    ("", false, vec![]),
                    (
                        "🦀z",
                        false,
                        vec![Some(vec![0xd83e]), Some(vec![0xdd80]), Some(vec![122])],
                    ),
                    (
                        "🦀z",
                        true,
                        vec![Some(vec![0xd83e, 0xdd80]), Some(vec![122])],
                    ),
                ] {
                    let input = m.string(text).unwrap();
                    // SAFETY: input and the computed method name are rooted for the call.
                    let result =
                        unsafe { m.call(f, &[input, key.clone(), Value::boolean(unicode)]) }
                            .unwrap();
                    assert_eq!(fields(m, &result), expected);
                }
            },
        );
    }
}
