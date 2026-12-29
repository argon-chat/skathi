use super::{Calls, NativeCell};
use crate::aot::entry::strings;

pub(super) fn escape(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    if !matches!(c.vm.native_cell(value), Some(NativeCell::String(_))) {
        return Err("RegExp.escape requires a string.".into());
    }
    let input = c.primitive_units(value)?;
    let mut output = Vec::new();
    for (i, &u) in input.iter().enumerate() {
        let ch = char::from_u32(u32::from(u));
        match ch {
            Some(x) if "^$\\.*+?()[]{}|/".contains(x) => output.extend([92, u]),
            Some('\t') => output.extend([92, 116]),
            Some('\n') => output.extend([92, 110]),
            Some('\u{b}') => output.extend([92, 118]),
            Some('\u{c}') => output.extend([92, 102]),
            Some('\r') => output.extend([92, 114]),
            Some(x)
                if (i == 0 && x.is_ascii_alphanumeric())
                    || ",-=<>#&!%:;@~'\u{60}\" ".contains(x)
                    || u == 0xa0 =>
            {
                output.extend(format!("\\x{u:02x}").encode_utf16());
            }
            Some(
                '\u{1680}'
                | '\u{2000}'..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}',
            ) => {
                output.extend(format!("\\u{u:04x}").encode_utf16());
            }
            None if !(u <= 0xdbff && matches!(input.get(i + 1), Some(0xdc00..=0xdfff))
                || u >= 0xdc00 && i > 0 && matches!(input[i - 1], 0xd800..=0xdbff)) =>
            {
                output.extend(format!("\\u{u:04x}").encode_utf16());
            }
            _ => output.push(u),
        }
    }
    strings::emit(c, output)
}

pub(super) fn source(pattern: &[u16]) -> Vec<u16> {
    if pattern.is_empty() {
        return "(?:)".encode_utf16().collect();
    }
    let mut class = false;
    let mut escaped = false;
    let mut output = Vec::new();
    for &u in pattern {
        match u {
            10 | 13 | 0x2028 | 0x2029 => {
                if !escaped {
                    output.push(92);
                }
                output.extend(
                    match u {
                        10 => "n",
                        13 => "r",
                        0x2028 => "u2028",
                        _ => "u2029",
                    }
                    .encode_utf16(),
                );
            }
            _ => {
                if !escaped {
                    match u {
                        47 if !class => output.push(92),
                        91 => class = true,
                        93 => class = false,
                        _ => {}
                    }
                }
                output.push(u)
            }
        }
        escaped = !escaped && u == 92;
    }
    output
}
