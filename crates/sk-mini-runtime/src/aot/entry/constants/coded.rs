use crate::aot::word;

const GROUP: usize = 8;
const PREFIX_LENGTH: usize = 40;
const CODE_COUNT: usize = PREFIX_LENGTH + 1;
const MAX_BITS: usize = 15;

fn context(byte: u8) -> usize {
    match byte {
        b'a'..=b'z' => usize::from(byte - b'a'),
        b'A'..=b'Z' => 26,
        b'0'..=b'9' => 27,
        _ => b"\0.()_$ \"'[]"
            .iter()
            .position(|&b| b == byte)
            .map_or(39, |i| 28 + i),
    }
}

pub(in crate::aot::entry) struct Reader<'a> {
    pub(in crate::aot::entry) codes: &'a [u8],
    pub(in crate::aot::entry) input: &'a [u8],
    pub(in crate::aot::entry) bit: usize,
}

impl Reader<'_> {
    pub(in crate::aot::entry) fn read(&mut self, context: usize) -> Option<u8> {
        self.codes.get(4 * context..4 * context + 8)?;
        let place = word(self.codes, 4 * context);
        let width = 64 - (place as usize & 63);
        if !(1..=10).contains(&width) {
            return None;
        }
        let start = (place >> 6) as usize;
        let end = (word(self.codes, 4 * (context + 1)) >> 6) as usize;
        let table = self.codes.get(start..end)?;
        let rest = self.input.get(self.bit / 8..)?;
        let peek = u32::from_be_bytes([
            *rest.first()?,
            rest.get(1).copied().unwrap_or(255),
            rest.get(2).copied().unwrap_or(255),
            255,
        ]) << (self.bit % 8);
        let prefix = |bits: usize| (peek >> (32 - bits)) as usize;
        let &[mut byte, short] = table.as_chunks::<2>().0.get(prefix(width))?;
        let mut length = usize::from(short);
        if length == 0 {
            // Long codes follow the short lookup table in canonical length order.
            let long = table.get(2 << width..)?;
            let header = word(long.get(..4)?, 0);
            let mut first = header as u16 as usize;
            let mut at = 4 + MAX_BITS + (header >> 16) as usize;
            for n in width + 1..=MAX_BITS {
                let count = usize::from(*long.get(3 + n)?);
                let index = prefix(n).checked_sub(first)?;
                if index < count {
                    length = n;
                    byte = *long.get(at + index)?;
                    break;
                }
                at += count;
                first = (first + count) * 2;
            }
        } else if length > width {
            return None;
        }
        self.bit += length;
        (length > 0 && self.bit <= self.input.len() * 8).then_some(byte)
    }
}

pub(super) fn decode(bytes: &[u8], count: usize, index: usize) -> Option<Vec<u8>> {
    if index >= count {
        return None;
    }
    let places = bytes.get(..4 * (CODE_COUNT + 1))?;
    let end = (word(places, 4 * CODE_COUNT) >> 6) as usize;
    if end < places.len() {
        return None;
    }
    let codes = bytes.get(..end)?;
    let offsets = bytes.get(end..end + count.div_ceil(GROUP) * 4)?;
    let groups = bytes.get(end + offsets.len()..)?;
    let at = index / GROUP * 4;
    let start = word(offsets, at) as usize;
    let end = if at + 4 < offsets.len() {
        word(offsets, at + 4) as usize
    } else {
        groups.len()
    };
    let mut reader = Reader {
        codes,
        input: groups.get(start..end)?,
        bit: 0,
    };
    let mut text = Vec::new();
    for i in 0..=index % GROUP {
        if i != 0 {
            let len = usize::from(reader.read(PREFIX_LENGTH)?);
            if len > text.len() {
                return None;
            }
            text.truncate(len);
        }
        loop {
            match reader.read(context(text.last().copied().unwrap_or(0)))? {
                0 => break,
                b @ 1..=127 => text.push(b),
                _ => return None,
            }
        }
        if text.is_empty() {
            return None;
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_prefix_and_truncated_stream() {
        let mut bytes = Vec::new();
        for i in 0..=CODE_COUNT {
            let place = (((CODE_COUNT + 1 + i) * 4) as u32) << 6 | 63;
            bytes.extend_from_slice(&place.to_le_bytes());
        }
        for i in 0..CODE_COUNT {
            bytes.extend_from_slice(&[if i == PREFIX_LENGTH { 1 } else { b'x' }, 1, 0, 1]);
        }
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.push(0b01001111);
        assert_eq!(decode(&bytes, 2, 0).unwrap(), b"x");
        assert_eq!(decode(&bytes, 2, 1).unwrap(), b"xx");
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end], 2, 1).is_none());
        }
        assert!(decode(&bytes, 2, 2).is_none());
    }
}
