use super::{
    allocate, checked_length, num, objects, Calls, Header, NativeCell, FIRST_TYPED_ARRAY_TYPE,
    TYPES, UINT8_KIND, UNDEF, V,
};
use crate::aot::{abi::js, string::FlatString};
use redjs::webapi::{fsutil::b64_encode, util::enc_i32};
use std::fmt::Write;

fn option(c: &mut Calls<'_>, options: u64, name: &str) -> Result<u64, String> {
    if options == UNDEF {
        return Ok(UNDEF);
    }
    if matches!(
        c.vm.native_cell(options),
        None | Some(NativeCell::String(_) | NativeCell::BigInt(_) | NativeCell::Symbol(_))
    ) {
        return Err("Uint8Array Base64 options must be an object.".into());
    }
    let key = c.layout.intern(&c.image, name)?;
    Ok(objects::get(c, options, key)?.unwrap_or(UNDEF))
}

fn choice(c: &mut Calls<'_>, options: u64, name: &str, default: &str) -> Result<String, String> {
    let value = option(c, options, name)?;
    match c.vm.native_cell(value) {
        Some(NativeCell::String(s)) => Ok(s.to_string_lossy()),
        _ if value == UNDEF => Ok(default.into()),
        _ => Err(format!("Expected a string for {name}.")),
    }
}

fn url_alphabet(c: &mut Calls<'_>, options: u64) -> Result<bool, String> {
    match choice(c, options, "alphabet", "base64")?.as_str() {
        "base64" => Ok(false),
        "base64url" => Ok(true),
        _ => Err("Use base64 or base64url for alphabet.".into()),
    }
}

fn uint8_receiver(c: &Calls<'_>, receiver: u64) -> Result<V, String> {
    // Options can resize or detach the buffer. Check the brand independently of its bounds.
    if let Some(NativeCell::Host(words, handle)) = c.vm.native_cell(receiver)
        && let Some(index) = Header::kind(words[0]).checked_sub(FIRST_TYPED_ARRAY_TYPE)
        && TYPES
            .get(index as usize)
            .is_some_and(|ty| ty.kind == UINT8_KIND)
    {
        return Ok(*handle);
    }
    Err("Expected a Uint8Array receiver.".into())
}

fn encode(c: &mut Calls<'_>, receiver: u64, base64: bool, options: u64) -> Result<u64, String> {
    let handle = uint8_receiver(c, receiver)?;
    let url = base64 && url_alphabet(c, options)?;
    let omit = if base64 {
        let value = option(c, options, "omitPadding")?;
        c.truthy(value)
    } else {
        false
    };
    let len = checked_length(c, handle)?;
    let info =
        c.vm.pin_aot_typed(handle)?
            .ok_or("Missing Uint8Array storage.")?;
    let bytes = if len == 0 {
        &[][..]
    } else {
        // SAFETY: this live Uint8Array has len bytes and no JS call can resize it during encoding.
        unsafe { std::slice::from_raw_parts(info.data.cast::<u8>(), len) }
    };
    let text = if base64 {
        let mut result = b64_encode(bytes);
        if omit {
            result.truncate(result.trim_end_matches('=').len());
        }
        if url {
            result.replace('+', "-").replace('/', "_")
        } else {
            result
        }
    } else {
        let mut result = String::with_capacity(len * 2);
        for byte in bytes {
            write!(&mut result, "{byte:02x}").unwrap();
        }
        result
    };
    Ok(c.vm.alloc_native(NativeCell::string(&text))?.bits)
}

fn hex(text: &FlatString, limit: usize, out: &mut Vec<u8>) -> Result<usize, &'static str> {
    if !text.len().is_multiple_of(2) {
        return Err("Expected pairs of hexadecimal digits.");
    }
    let digit = |i| {
        text.unit(i)
            .and_then(|u| char::from_u32(u.into()))
            .and_then(|ch| ch.to_digit(16))
            .ok_or("Invalid hexadecimal digit.")
    };
    for i in 0..limit.min(text.len() as usize / 2) {
        out.push(((digit(i * 2)? << 4) | digit(i * 2 + 1)?) as u8);
    }
    Ok(out.len() * 2)
}

#[derive(PartialEq, Eq)]
enum LastChunk {
    Loose,
    Strict,
    Stop,
}

fn base64(
    text: &FlatString,
    limit: usize,
    url: bool,
    last: LastChunk,
    out: &mut Vec<u8>,
) -> Result<usize, &'static str> {
    let len = text.len() as usize;
    let mut chars = (0..len)
        .map(|i| u8::try_from(text.unit(i).unwrap()).unwrap_or(0xff))
        .enumerate()
        .filter(|&(_, ch)| !ch.is_ascii_whitespace());
    let mut read = 0;
    while out.len() < limit {
        let mut word = 0u32;
        let mut end = read;
        for n in 0..4 {
            let ch = chars.next();
            if ch.is_none() || matches!(ch, Some((_, b'='))) {
                if ch.is_none() {
                    if n == 0 {
                        return Ok(len);
                    }
                    if last == LastChunk::Stop {
                        return Ok(read);
                    }
                    if n == 1 || last == LastChunk::Strict {
                        return Err("Incomplete Base64 chunk.");
                    }
                } else {
                    if n < 2 {
                        return Err("Invalid Base64 padding.");
                    }
                    if n == 2 {
                        match chars.next() {
                            Some((_, b'=')) => {}
                            None if last == LastChunk::Stop => return Ok(read),
                            _ => return Err("Expected a second Base64 padding character."),
                        }
                    }
                    if chars.next().is_some() {
                        return Err("Unexpected data after Base64 padding.");
                    }
                }
                let extra = (n * 6) % 8;
                if last == LastChunk::Strict && word & ((1 << extra) - 1) != 0 {
                    return Err("Nonzero trailing bits in Base64 input.");
                }
                let decoded = (word >> extra).to_be_bytes();
                let count = n * 6 / 8;
                out.extend_from_slice(&decoded[decoded.len() - count..]);
                return Ok(len);
            }
            let (at, ch) = ch.unwrap();
            let bits = match ch {
                b'A'..=b'Z' => ch - b'A',
                b'a'..=b'z' => ch - b'a' + 26,
                b'0'..=b'9' => ch - b'0' + 52,
                b'+' if !url => 62,
                b'-' if url => 62,
                b'/' if !url => 63,
                b'_' if url => 63,
                _ => return Err("Invalid Base64 character."),
            };
            if n > limit - out.len() {
                return Ok(read);
            }
            word = (word << 6) | u32::from(bits);
            end = at + 1;
        }
        out.extend_from_slice(&word.to_be_bytes()[1..]);
        read = end;
    }
    Ok(read)
}

pub(super) fn call(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
    let input = args.first().copied().unwrap_or(UNDEF);
    if matches!(
        id,
        js::UINT8_ARRAY_PROTO_TO_HEX | js::UINT8_ARRAY_PROTO_TO_BASE64
    ) {
        return encode(c, receiver, id == js::UINT8_ARRAY_PROTO_TO_BASE64, input);
    }
    let target = if matches!(
        id,
        js::UINT8_ARRAY_PROTO_SET_FROM_BASE64 | js::UINT8_ARRAY_PROTO_SET_FROM_HEX
    ) {
        Some(uint8_receiver(c, receiver)?)
    } else {
        None
    };
    if !matches!(c.vm.native_cell(input), Some(NativeCell::String(_))) {
        return Err("Expected a string to decode into Uint8Array.".into());
    }
    let mode = if matches!(
        id,
        js::UINT8_ARRAY_FROM_BASE64 | js::UINT8_ARRAY_PROTO_SET_FROM_BASE64
    ) {
        let opts = args.get(1).copied().unwrap_or(UNDEF);
        let url = url_alphabet(c, opts)?;
        let last = match choice(c, opts, "lastChunkHandling", "loose")?.as_str() {
            "loose" => LastChunk::Loose,
            "strict" => LastChunk::Strict,
            "stop-before-partial" => LastChunk::Stop,
            _ => {
                return Err(
                    "Use loose, strict or stop-before-partial for lastChunkHandling.".into(),
                )
            }
        };
        Some((url, last))
    } else {
        None
    };
    let limit = target.map_or(Ok(usize::MAX), |handle| checked_length(c, handle))?;
    let Some(NativeCell::String(text)) = c.vm.native_cell(input) else {
        unreachable!()
    };
    let mut bytes = Vec::new();
    let read = if let Some((url, last)) = mode {
        base64(text, limit, url, last, &mut bytes)
    } else {
        hex(text, limit, &mut bytes)
    };
    let written = bytes.len();
    let (result, handle) = if let Some(handle) = target {
        (receiver, handle)
    } else {
        read?;
        let result = allocate(c, UINT8_KIND, &[num(written as f64)])?;
        (result, uint8_receiver(c, result)?)
    };
    // setFrom* commits complete chunks even when the remaining input is invalid.
    for (i, byte) in bytes.into_iter().enumerate() {
        c.vm.buffer_write(handle, i, byte.into());
    }
    if target.is_none() {
        return Ok(result);
    }
    let progress = c.new_object(c.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits)?;
    for (name, value) in [("read", read?), ("written", written)] {
        let key = c.layout.intern(&c.image, name)?;
        objects::store(c, progress, key, enc_i32(value as i32))?;
    }
    Ok(progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::tests::fixture;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn codecs_check_brand_first_and_bounds_after_options() {
        fixture(
            r#"() {
                const encode = Uint8Array.prototype.toBase64;
                const decode = Uint8Array.prototype.setFromBase64;
                let reads = 0, errors = 0;
                const options = {get alphabet(): "base64" { reads++; return "base64"; }};
                try { encode.call({}, options); } catch (e) { if (e instanceof TypeError) errors++; }
                try { decode.call(new Int8Array(1), "YQ==", options); } catch (e) { if (e instanceof TypeError) errors++; }
                const buffer = new ArrayBuffer(4);
                const bytes = new Uint8Array(buffer);
                try { decode.call(bytes, "YQ==", {
                    get alphabet(): "base64" { reads++; buffer.transfer(); return "base64"; }
                }); } catch (e) { if (e instanceof TypeError) errors++; }
                try { encode.call(bytes, options); } catch (e) { if (e instanceof TypeError) errors++; }
                return errors * 10 + reads;
            }"#,
            |m, f| {
                // SAFETY: the synchronous fixture owns its views and buffer.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(result.as_number(), Some(42.));
            },
        );
    }

    #[test]
    fn base64_rejects_bad_padding_and_preserves_complete_chunks() {
        for text in ["A", "YQ=", "YQ", "YR==", "YWI==", "YY!!", "YQ== ", "YQ==z"] {
            let input = FlatString::new(Header::string(), &format!("YWJj{text}"));
            let mut out = Vec::new();
            let read = base64(&input, usize::MAX, false, LastChunk::Strict, &mut out);
            if text == "YQ== " {
                assert_eq!(read, Ok(9));
                assert_eq!(out, b"abca");
            } else {
                assert!(read.is_err(), "{text}");
                assert_eq!(out, b"abc");
            }
        }
    }
}
