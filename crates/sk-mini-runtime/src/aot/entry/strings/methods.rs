use super::{
    convert_case, matches_at, part, search, split_string, trimmed, Array, Calls, FlatString,
    NativeCell, Trim,
};
use crate::aot::abi::{js, ty};
use crate::aot::cell::Header;
use crate::aot::entry::{keyed, numbers::coerce, objects, regexp};
use redjs::webapi::util::{enc_bool, enc_f64, enc_i32, NULL, UNDEF};

pub(in crate::aot::entry) fn text(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    if matches!(c.vm.native_cell(value), Some(NativeCell::Symbol(_))) {
        return Err("Cannot convert a symbol to a string.".into());
    }
    super::super::concat::convert(c, Some(value))
}

fn string<'a>(c: &'a Calls<'_>, value: u64) -> Result<&'a FlatString, String> {
    match c.vm.native_cell(value) {
        Some(NativeCell::String(s)) => Ok(s),
        _ => Err("Expected a flat AOT string.".into()),
    }
}

pub(in crate::aot::entry) fn emit(c: &mut Calls<'_>, units: Vec<u16>) -> Result<u64, String> {
    if units.len() > i32::MAX as usize {
        return Err("The result exceeds the JavaScript string length limit.".into());
    }
    let s = FlatString::from_utf16(Header::string(), units.into_iter());
    Ok(c.vm.alloc_native(NativeCell::String(s))?.bits)
}

fn append(c: &mut Calls<'_>, output: &mut Vec<u16>, value: u64) -> Result<(), String> {
    let value = text(c, value)?;
    let s = string(c, value)?;
    if output.len() + s.len() as usize > i32::MAX as usize {
        return Err("The result exceeds the JavaScript string length limit.".into());
    }
    output.extend((0..s.len() as usize).map(|i| s.unit(i).unwrap()));
    Ok(())
}

pub(super) fn repeat(c: &mut Calls<'_>, base: u64, count: f64) -> Result<u64, String> {
    let n = count.trunc();
    if n < 0. || n.is_infinite() {
        return Err("String.repeat requires a finite nonnegative count.".into());
    }
    let len = string(c, base)?.len() as usize;
    if n == 1. || len == 0 {
        return Ok(base);
    }
    let n = n as usize;
    if n > i32::MAX as usize / len {
        return Err("Repeated string exceeds the JavaScript string length limit.".into());
    }
    if n == 0 {
        return part(c, base, 0, 0);
    }
    let input = c.primitive_units(base)?;
    emit(c, input.repeat(n))
}

fn html(c: &mut Calls<'_>, base: u64, id: u32, arg: u64) -> Result<u64, String> {
    let (tag, attribute) = match id {
        js::STRING_PROTO_ANCHOR => ("a", "name"),
        js::STRING_PROTO_BIG => ("big", ""),
        js::STRING_PROTO_BLINK => ("blink", ""),
        js::STRING_PROTO_BOLD => ("b", ""),
        js::STRING_PROTO_FIXED => ("tt", ""),
        js::STRING_PROTO_FONTCOLOR => ("font", "color"),
        js::STRING_PROTO_FONTSIZE => ("font", "size"),
        js::STRING_PROTO_ITALICS => ("i", ""),
        js::STRING_PROTO_LINK => ("a", "href"),
        js::STRING_PROTO_SMALL => ("small", ""),
        js::STRING_PROTO_STRIKE => ("strike", ""),
        js::STRING_PROTO_SUB => ("sub", ""),
        js::STRING_PROTO_SUP => ("sup", ""),
        _ => return Err("Unknown HTML string wrapper.".into()),
    };
    let mut output = vec![b'<' as u16];
    output.extend(tag.encode_utf16());
    if !attribute.is_empty() {
        output.push(32);
        output.extend(attribute.encode_utf16());
        output.extend("=\"".encode_utf16());
        let attr = text(c, arg)?;
        for unit in c.primitive_units(attr)? {
            if unit == 34 {
                output.extend("&quot;".encode_utf16());
            } else {
                output.push(unit);
            }
        }
        output.push(34);
    }
    output.push(b'>' as u16);
    append(c, &mut output, base)?;
    output.extend("</".encode_utf16());
    output.extend(tag.encode_utf16());
    output.push(b'>' as u16);
    emit(c, output)
}

pub(super) fn pad(
    c: &mut Calls<'_>,
    base: u64,
    len: u32,
    filler: u64,
    start: bool,
) -> Result<u64, String> {
    let current = string(c, base)?.len();
    if len <= current {
        return Ok(base);
    }
    let fill = if filler == UNDEF {
        vec![32]
    } else {
        let filler = text(c, filler)?;
        c.primitive_units(filler)?
    };
    if fill.is_empty() {
        return Ok(base);
    }
    let mut units = Vec::new();
    if len > i32::MAX as u32 || units.try_reserve_exact(len as usize).is_err() {
        return Err("Padded string is too long.".into());
    }
    let padding = fill.iter().copied().cycle().take((len - current) as usize);
    let s = string(c, base)?;
    let input = (0..current as usize).map(|i| s.unit(i).unwrap());
    if start {
        units.extend(padding.chain(input));
    } else {
        units.extend(input.chain(padding));
    }
    let text = FlatString::from_utf16(Header::string(), units.into_iter());
    Ok(c.vm.alloc_native(NativeCell::String(text))?.bits)
}

struct JsString;
#[skathi_macros::aot_class(String)]
impl JsString {
    #[constructor]
    fn boxed(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        if args
            .first()
            .is_some_and(|&a| matches!(c.vm.native_cell(a), Some(NativeCell::Symbol(_))))
        {
            return Err("Cannot construct a String object from a symbol.".into());
        }
        let primitive = Self::construct(c, args)?;
        super::super::boxed::object(c, primitive)
    }
    #[call]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        super::super::concat::convert(c, args.first().copied())
    }
    #[static_method(fromCharCode, fromCodePoint)]
    fn from_codes(c: &mut Calls<'_>, id: u32, _receiver: u64, args: &[u64]) -> Result<u64, String> {
        super::from_codes(c, id == js::STRING_FROM_CODE_POINT, args)
    }
    #[static_method]
    fn raw(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let template = args.first().copied().unwrap_or(UNDEF);
        let key = c.layout.intern(&c.image, "raw")?;
        let raw = objects::get(c, template, key)?.unwrap_or(UNDEF);
        let len = c.layout.intern(&c.image, "length")?;
        let len = objects::get(c, raw, len)?.unwrap_or(UNDEF);
        let count = coerce(c, len)? as usize;
        if count > i32::MAX as usize {
            return Err("String.raw received too many literal segments.".into());
        }
        let mut output = Vec::new();
        for i in 0..count {
            if i > 0
                && let Some(&v) = args.get(i)
            {
                append(c, &mut output, v)?;
            }
            let part = keyed::read(c, raw, enc_i32(i as i32))?;
            append(c, &mut output, part)?;
        }
        emit(c, output)
    }

    #[method(replace, replaceAll)]
    fn replace(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        regexp::replace_method(c, id, receiver, args)
    }
    fn receiver(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
        if matches!(value, UNDEF | NULL) {
            return Err("String method requires a non-null receiver.".into());
        }
        text(c, value)
    }

    #[method]
    fn normalize(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let s = Self::receiver(c, receiver)?;
        super::intl::normalize(c, s, args.first().copied().unwrap_or(UNDEF))
    }

    #[method]
    fn repeat(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let s = Self::receiver(c, receiver)?;
        let count = super::super::numbers::coerce(c, args.first().copied().unwrap_or(UNDEF))?;
        repeat(c, s, count)
    }

    #[method(toLocaleLowerCase, toLocaleUpperCase, toLowerCase, toUpperCase)]
    fn case(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let s = Self::receiver(c, receiver)?;
        let upper = matches!(
            id,
            js::STRING_PROTO_TO_UPPER_CASE | js::STRING_PROTO_TO_LOCALE_UPPER_CASE
        );
        if matches!(
            id,
            js::STRING_PROTO_TO_LOCALE_LOWER_CASE | js::STRING_PROTO_TO_LOCALE_UPPER_CASE
        ) {
            super::intl::case(c, s, args.first().copied().unwrap_or(UNDEF), upper)
        } else {
            convert_case(c, s, upper)
        }
    }

    #[method]
    fn iterator(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let s = Self::receiver(c, receiver)?;
        super::iterator::string_iterator(c, s)
    }

    #[method(trim, trimStart, trimEnd)]
    fn trim(c: &mut Calls<'_>, id: u32, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let s = Self::receiver(c, receiver)?;
        let ends = match id {
            js::STRING_PROTO_TRIM_START => Trim::Start,
            js::STRING_PROTO_TRIM_END => Trim::End,
            _ => Trim::Both,
        };
        trimmed(c, s, ends)
    }

    #[method(padStart, padEnd)]
    fn pad(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let s = Self::receiver(c, receiver)?;
        let len = super::super::numbers::coerce(c, args.first().copied().unwrap_or(UNDEF))? as u32;
        pad(
            c,
            s,
            len,
            args.get(1).copied().unwrap_or(UNDEF),
            id == js::STRING_PROTO_PAD_START,
        )
    }

    #[method(
        anchor, big, blink, bold, fixed, fontcolor, fontsize, italics, link, small, strike, sub,
        sup
    )]
    fn wrap_html(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let base = Self::receiver(c, receiver)?;
        html(c, base, id, args.first().copied().unwrap_or(UNDEF))
    }

    #[dispatch]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        if matches!(id, js::STRING_PROTO_TO_STRING | js::STRING_PROTO_VALUE_OF) {
            let receiver = super::super::boxed::primitive(c, receiver);
            if receiver == c.bindings.intrinsics[&super::PROTOTYPE].bits {
                return emit(c, Vec::new());
            }
            return string(c, receiver).map(|_| receiver);
        }
        let first = args.first().copied().unwrap_or(UNDEF);
        let second = args.get(1).copied().unwrap_or(UNDEF);
        if matches!(receiver, UNDEF | NULL) {
            return Err("String method requires a non-null receiver.".into());
        }
        if matches!(
            id,
            js::STRING_PROTO_MATCH | js::STRING_PROTO_MATCH_ALL | js::STRING_PROTO_SEARCH
        ) {
            return regexp::string_method(c, id, receiver, first);
        }
        if id == js::STRING_PROTO_SPLIT && !matches!(first, UNDEF | NULL) {
            let symbol = c.bindings.intrinsics[&js::SYMBOL_SPLIT].bits;
            let key = super::super::descriptors::property_key(c, symbol)?;
            if let Some(split) = objects::get(c, first, key)?
                && !matches!(split, NULL | UNDEF)
            {
                return c.host_call(split, first, &[receiver, second]);
            }
        }
        let base = text(c, receiver)?;
        match id {
            js::STRING_PROTO_CONCAT => {
                let mut output = c.primitive_units(base)?;
                for &arg in args {
                    append(c, &mut output, arg)?;
                }
                emit(c, output)
            }
            js::STRING_PROTO_IS_WELL_FORMED | js::STRING_PROTO_TO_WELL_FORMED => {
                let mut units = c.primitive_units(base)?;
                let mut changed = false;
                let mut index = 0;
                while index < units.len() {
                    match units[index] {
                        0xd800..=0xdbff
                            if matches!(units.get(index + 1), Some(0xdc00..=0xdfff)) =>
                        {
                            index += 1
                        }
                        0xd800..=0xdfff => {
                            if id == js::STRING_PROTO_IS_WELL_FORMED {
                                return Ok(enc_bool(false));
                            }
                            units[index] = 0xfffd;
                            changed = true;
                        }
                        _ => {}
                    }
                    index += 1;
                }
                if id == js::STRING_PROTO_IS_WELL_FORMED {
                    Ok(enc_bool(true))
                } else if changed {
                    emit(c, units)
                } else {
                    Ok(base)
                }
            }
            js::STRING_PROTO_LOCALE_COMPARE => {
                let other = text(c, first)?;
                super::intl::compare(
                    c,
                    base,
                    other,
                    second,
                    args.get(2).copied().unwrap_or(UNDEF),
                )
                .map(enc_i32)
            }
            js::STRING_PROTO_AT
            | js::STRING_PROTO_CHAR_AT
            | js::STRING_PROTO_CHAR_CODE_AT
            | js::STRING_PROTO_CODE_POINT_AT => {
                let mut i = coerce(c, first)? as i32;
                let s = string(c, base)?;
                if id == js::STRING_PROTO_AT && i < 0 {
                    i += s.len() as i32;
                }
                match (id, s.unit(i as usize)) {
                    (js::STRING_PROTO_AT | js::STRING_PROTO_CHAR_AT, Some(_)) => {
                        part(c, base, i, i + 1)
                    }
                    (js::STRING_PROTO_AT | js::STRING_PROTO_CODE_POINT_AT, None) => Ok(UNDEF),
                    (js::STRING_PROTO_CODE_POINT_AT, Some(high @ 0xd800..=0xdbff))
                        if let Some(low @ 0xdc00..=0xdfff) = s.unit(i as usize + 1) =>
                    {
                        Ok(enc_i32(
                            0x10000 + (i32::from(high - 0xd800) << 10) + i32::from(low - 0xdc00),
                        ))
                    }
                    (js::STRING_PROTO_CHAR_AT, None) => part(c, base, 0, 0),
                    (_, Some(unit)) => Ok(enc_i32(unit.into())),
                    (_, None) => Ok(enc_f64(f64::NAN)),
                }
            }
            js::STRING_PROTO_SLICE | js::STRING_PROTO_SUBSTR | js::STRING_PROTO_SUBSTRING => {
                let len = string(c, base)?.len() as i32;
                let bound = |i: i32| if i < 0 { (len + i).max(0) } else { i.min(len) };
                let from = coerce(c, first)? as i32;
                let to = if second == UNDEF {
                    len
                } else {
                    coerce(c, second)? as i32
                };
                if id == js::STRING_PROTO_SUBSTRING {
                    let (a, b) = (from.clamp(0, len), to.clamp(0, len));
                    return part(c, base, a.min(b), a.max(b));
                }
                let from = bound(from);
                let end = if id == js::STRING_PROTO_SUBSTR {
                    from + to.clamp(0, len - from)
                } else {
                    bound(to).max(from)
                };
                part(c, base, from, end)
            }
            js::STRING_PROTO_SPLIT => {
                let limit = if second == UNDEF {
                    u32::MAX
                } else {
                    coerce(c, second)?.trunc().rem_euclid(4294967296.) as u32
                };
                let separator = text(c, first)?;
                if first == UNDEF || limit == 0 {
                    let values = [base];
                    let a = Array::new(&values[..usize::from(limit != 0)])?;
                    return Ok(c.vm.alloc_native(NativeCell::Array(a))?.bits);
                }
                split_string(c, base, separator, limit)
            }
            js::STRING_PROTO_ENDS_WITH
            | js::STRING_PROTO_INCLUDES
            | js::STRING_PROTO_INDEX_OF
            | js::STRING_PROTO_LAST_INDEX_OF
            | js::STRING_PROTO_STARTS_WITH => {
                if !matches!(
                    id,
                    js::STRING_PROTO_INDEX_OF | js::STRING_PROTO_LAST_INDEX_OF
                ) && matches!(c.vm.native_cell(first), Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::REG_EXP_OBJECT)
                {
                    return Err(
                        "Pass a string instead of a regular expression for this search.".into(),
                    );
                }
                let needle = text(c, first)?;
                let position = coerce(c, second)?;
                let (s, n) = (string(c, base)?, string(c, needle)?);
                let at = if id == js::STRING_PROTO_ENDS_WITH && second == UNDEF
                    || id == js::STRING_PROTO_LAST_INDEX_OF && position.is_nan()
                {
                    s.len() as i32
                } else {
                    (position as i32).clamp(0, s.len() as i32)
                };
                Ok(match id {
                    js::STRING_PROTO_STARTS_WITH => enc_bool(matches_at(s, n, at as usize)),
                    js::STRING_PROTO_ENDS_WITH => enc_bool(
                        (at as usize)
                            .checked_sub(n.len() as usize)
                            .is_some_and(|p| matches_at(s, n, p)),
                    ),
                    js::STRING_PROTO_INCLUDES => enc_bool(search(s, n, at, false) != u64::MAX),
                    _ => enc_i32(search(s, n, at, id == js::STRING_PROTO_LAST_INDEX_OF) as i32),
                })
            }
            _ => Err("Unsupported AOT string method.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{entry::tests::fixture, Value};
    use redjs::webapi::util::{FALSE, TRUE};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn string_pattern_hooks_receive_original_receiver_and_split_can_be_disabled() {
        fixture(
            r#"() {
                const receiver = { toString() { throw new Error("premature conversion"); } };
                const same = (v: unknown) => v === receiver;
                const pattern = { flags: "g", [Symbol.match]: same, [Symbol.matchAll]: same, [Symbol.search]: same };
                const log = [];
                for (const key of ["match", "matchAll", "search"]) {
                    log.push(String.prototype[key].call(receiver, pattern));
                }
                for (const value of [undefined, null]) {
                    const re = /,/;
                    Object.defineProperty(re, Symbol.split, {value});
                    log.push("a,b".split(re).join("-"));
                }
                return log.join("|");
            }"#,
            |m, f| {
                // SAFETY: the fixture and callbacks finish before the image is dropped.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "true|true|true|a,b|a,b");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_string_methods_trim_and_case() {
        fixture("(s:string,k:string) { return s[k](); }", |m, f| {
            for (method, input, expected) in [
                ("trim", "\u{feff}тест\u{a0}", "тест"),
                ("trimStart", "\ttext ", "text "),
                ("trimEnd", " text\n", " text"),
                ("toLowerCase", "ТЕСТ 🦀", "тест 🦀"),
                ("toUpperCase", "weiß", "WEISS"),
            ] {
                let args = [m.string(input).unwrap(), m.string(method).unwrap()];
                // SAFETY: the receiver is a rooted string and all selected methods are unary.
                let result = unsafe { m.call(f, &args) }.unwrap();
                m.collect(true);
                assert_eq!(m.text(&result).unwrap(), expected);
            }
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_string_methods_pad_by_utf16_length() {
        fixture(
            "(s:string,k:string,n:number,p:string) { return s[k](n,p); }",
            |m, f| {
                for (key, expected) in [("padStart", "🦀!🦀x"), ("padEnd", "x🦀!🦀")] {
                    let args = [
                        m.string("x").unwrap(),
                        m.string(key).unwrap(),
                        Value::number(6.),
                        m.string("🦀!").unwrap(),
                    ];
                    // SAFETY: the source and filler are rooted strings and the requested length is six units.
                    let result = unsafe { m.call(f, &args) }.unwrap();
                    assert_eq!(m.text(&result).unwrap(), expected);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_string_methods_utf16_positions() {
        fixture(
            "(s:string, k:string, a:unknown, b:unknown) { return s[k](a,b); }",
            |m, f| {
                let s = m.string("A🦀Z").unwrap();
                let crab = m.string("🦀").unwrap();
                let call =
                    |m: &mut crate::aot::entry::Instance<'_>, method: &str, a: Value, b: Value| {
                        let key = m.string(method).unwrap();
                        // SAFETY: all operands are owned strings or immediate positions in this instance.
                        unsafe { m.call(f, &[s.clone(), key, a, b]) }.unwrap()
                    };
                let result = call(m, "slice", Value::number(-3.), Value::number(-1.));
                assert_eq!(m.text(&result).unwrap(), "🦀");
                let result = call(m, "charAt", Value::number(1.), Value::UNDEFINED);
                let Some(NativeCell::String(high)) = m.vm.native_cell(result.bits) else {
                    panic!("Expected one UTF-16 unit")
                };
                assert_eq!((high.len(), high.unit(0)), (1, Some(0xd83e)));
                let result = call(m, "charCodeAt", Value::number(2.), Value::UNDEFINED);
                assert_eq!(result.as_number(), Some(0xdd80 as f64));
                let result = call(m, "charCodeAt", Value::number(-1.), Value::UNDEFINED);
                assert!(result.as_number().unwrap().is_nan());
                for (name, offset, expected) in [
                    ("endsWith", 3., TRUE),
                    ("startsWith", 1., TRUE),
                    ("includes", 2., FALSE),
                    ("indexOf", -1., enc_i32(1)),
                ] {
                    assert_eq!(
                        call(m, name, crab.clone(), Value::number(offset)).bits,
                        expected
                    );
                }
                let parts = call(m, "split", crab, Value::number(1.));
                let Some(NativeCell::Array(pieces)) = m.vm.native_cell(parts.bits) else {
                    panic!("Expected a split array")
                };
                assert_eq!(pieces.len(), 1);
                assert_eq!(
                    m.vm.native_cell(pieces.elements().next().unwrap())
                        .and_then(|cell| match cell {
                            NativeCell::String(s) => s.try_text(),
                            _ => None,
                        })
                        .as_deref(),
                    Some("A")
                );
            },
        );
    }
}
