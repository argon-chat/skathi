use super::{
    operations::calls, Calls, Instance, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::js;
use crate::aot::abi::op;

const GLOBALS: [(u32, &str); 4] = [
    (js::DECODE_URI, "decodeURI"),
    (js::DECODE_URI_COMPONENT, "decodeURIComponent"),
    (js::ENCODE_URI, "encodeURI"),
    (js::ENCODE_URI_COMPONENT, "encodeURIComponent"),
];
const RESERVED: &[u8] = b";,/?:@&=+$#";
const MALFORMED: &str = "Malformed URI.";

impl Instance<'_> {
    pub(super) fn bind_uri(&mut self) -> Result<(), String> {
        for (id, name) in GLOBALS {
            let value = self.native_function(false, crate::engine::U)?;
            let key = self.layout.intern(&self.image, name)?;
            self.globals.set(&mut self.vm, key, value.bits)?;
            self.bindings.intrinsics.insert(id, value);
        }
        Ok(())
    }
}

fn encode(s: &str, component: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut result = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric()
            || b"-_.!~*'()".contains(&b)
            || !component && RESERVED.contains(&b)
        {
            result.push(char::from(b));
        } else {
            result.push('%');
            result.push(char::from(HEX[usize::from(b >> 4)]));
            result.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
    result
}

pub(super) fn decode(s: &str, component: bool) -> Result<String, String> {
    let output = decode_units(&s.encode_utf16().collect::<Vec<_>>(), component)?;
    String::from_utf16(&output).map_err(|_| MALFORMED.into())
}

fn decode_units(mut input: &[u16], component: bool) -> Result<Vec<u16>, String> {
    const PERCENT: u16 = b'%' as u16;
    let digit = |unit: u16| {
        char::from_u32(unit.into())
            .and_then(|c| c.to_digit(16))
            .ok_or(MALFORMED)
    };
    let mut output = Vec::with_capacity(input.len());
    let mut bytes = Vec::new();
    while let Some((&unit, rest)) = input.split_first() {
        if unit != PERCENT {
            output.push(unit);
            input = rest;
            continue;
        }
        bytes.clear();
        while input.first() == Some(&PERCENT) {
            let Some((&[_, high, low], rest)) = input.split_first_chunk::<3>() else {
                return Err(MALFORMED.into());
            };
            let value = (digit(high)? * 16 + digit(low)?) as u8;
            if !component && RESERVED.contains(&value) {
                bytes.extend([b'%', high as u8, low as u8]);
            } else {
                bytes.push(value);
            }
            input = rest;
        }
        output.extend(
            std::str::from_utf8(&bytes)
                .map_err(|_| MALFORMED)?
                .encode_utf16(),
        );
    }
    Ok(output)
}

pub(super) fn intrinsic(c: &mut Calls<'_>, id: u32, value: u64) -> Result<u64, String> {
    let coding = GLOBALS
        .iter()
        .position(|&(k, _)| k == id)
        .ok_or(MALFORMED)?;
    transform(c, coding as u32, value)
}

fn transform(c: &mut Calls<'_>, coding: u32, value: u64) -> Result<u64, String> {
    transform_text(c, coding, value).inspect_err(|error| {
        if error == MALFORMED {
            super::errors::raise(c, crate::aot::abi::builtin::URIError.id, error);
        }
    })
}

fn transform_text(c: &mut Calls<'_>, coding: u32, value: u64) -> Result<u64, String> {
    if matches!(c.vm.native_cell(value), Some(NativeCell::Symbol(_))) {
        return Err("A symbol cannot be used as URI text.".into());
    }
    let text = super::concat::convert(c, Some(value))?;
    let Some(NativeCell::String(s)) = c.vm.native_cell(text) else {
        return Err(MALFORMED.into());
    };
    if coding <= 1 {
        let units = c.primitive_units(text)?;
        if !units.contains(&(b'%' as u16)) {
            return Ok(text);
        }
        return super::strings::emit(c, decode_units(&units, coding == 1)?);
    }
    let text_value = s.try_text().ok_or(MALFORMED)?;
    let result = match coding {
        2 | 3 => encode(&text_value, coding == 3),
        _ => return Err("Unknown AOT URI operation.".into()),
    };
    if result == text_value {
        return Ok(text);
    }
    Ok(c.vm.alloc_native(NativeCell::string(&result))?.bits)
}

unsafe extern "sysv64" fn code(
    p: *const *const RuntimeTable,
    value: u64,
    coding: u32,
) -> OperationResult {
    // SAFETY: the stub retains the URI operand for the conversion.
    let c = unsafe { calls(p) };
    let value = transform(c, coding, value).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::CODE_URI_OF_ANY_VALUE] = code as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn component_escapes_utf8_and_uri_preserves_reserved_escapes() {
        assert_eq!(encode("a/b я+", true), "a%2Fb%20%D1%8F%2B");
        assert_eq!(encode("a/b я+", false), "a/b%20%D1%8F+");
        assert_eq!(decode("a%2fb%20%D1%8F+", false).unwrap(), "a%2fb я+");
        assert_eq!(decode("a%2fb%20%D1%8F+", true).unwrap(), "a/b я+");
        for bad in ["%2", "%gg", "%ff", "%ED%A0%80"] {
            assert!(decode(bad, true).is_err());
        }
    }
}
