use crate::{wire, BYTE_LIMIT};
use wire::CloneError::{self, Invalid};

type Result<T> = std::result::Result<T, CloneError>;

const END: u8 = 0x0f;
const INDEX: u8 = 0x0a;
const ARRAY: u8 = 0x12;
const MAX_DEPTH: usize = 96;
const MAX_NODES: usize = 16384;

fn array_index(mut chars: impl ExactSizeIterator<Item = u8> + Clone) -> bool {
    if chars.len() == 0
        || chars.len() > 10
        || (chars.len() > 1 && chars.clone().next() == Some(b'0'))
    {
        return false;
    }
    chars
        .try_fold(0u32, |value, c| {
            let digit = c.checked_sub(b'0').filter(|d| *d < 10)?;
            value.checked_mul(10)?.checked_add(u32::from(digit))
        })
        .is_some_and(|value| value < u32::MAX)
}

#[derive(Clone, Copy)]
enum Object {
    Other,
    Buffer(usize),
    Building,
}

struct Reader<'a, 'b> {
    input: &'a [u8],
    buffers: &'a [usize],
    ids: Vec<Object>,
    cost: usize,
    nodes: usize,
    admit: &'b mut dyn FnMut(usize) -> wire::Result<()>,
}

impl<'a> Reader<'a, '_> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.input.split_at_checked(n).ok_or(Invalid)?;
        self.input = rest;
        Ok(part)
    }

    fn charge(&mut self, n: usize) -> Result<()> {
        self.cost = self
            .cost
            .checked_add(n)
            .filter(|n| *n <= BYTE_LIMIT)
            .ok_or(Invalid)?;
        (self.admit)(n).map_err(|_| Invalid)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn number(&mut self) -> Result<usize> {
        let mut n = 0usize;
        for shift in (0..usize::BITS).step_by(7) {
            let b = self.byte()?;
            let part = usize::from(b & 127);
            if part > (usize::MAX >> shift) {
                return Err(Invalid);
            }
            n |= part << shift;
            if b < 128 {
                return Ok(n);
            }
        }
        Err(Invalid)
    }

    fn string(&mut self, tag: u8) -> Result<&'a [u8]> {
        let width = match tag {
            8 => 1,
            9 => 2,
            _ => return Err(Invalid),
        };
        let n = self.number()?.checked_mul(width).ok_or(Invalid)?;
        self.take(n)
    }

    fn next_string(&mut self) -> Result<()> {
        let tag = self.byte()?;
        self.string(tag)?;
        Ok(())
    }

    fn bigint(&mut self) -> Result<()> {
        let len = self.number()?;
        // Decimal conversion runs inside the receiving VM.
        if len > 16384 {
            return Err(Invalid);
        }
        let bytes = self.take(len)?;
        let digits = bytes.strip_prefix(b"-").unwrap_or(bytes);
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return Err(Invalid);
        }
        Ok(())
    }

    fn array_len(&mut self) -> Result<usize> {
        let n = self.number()?;
        if n > self.input.len() {
            return Err(Invalid);
        }
        self.charge(n.checked_mul(8).ok_or(Invalid)?)?;
        Ok(n)
    }

    fn props(&mut self, depth: usize, len: Option<usize>) -> Result<()> {
        loop {
            let tag = self.byte()?;
            match tag {
                END => return Ok(()),
                INDEX => {
                    let i = self.number()?;
                    if i >= len.unwrap_or(u32::MAX as usize) {
                        return Err(Invalid);
                    }
                }
                _ => {
                    let key = self.string(tag)?;
                    if len.is_some() {
                        // Canonical indices use INDEX. A string key must never resize an array.
                        let width = if tag == 8 { 1 } else { 2 };
                        let ascii = |k: &[u8]| if width == 1 || k[1] == 0 { k[0] } else { 255 };
                        let chars = key.chunks_exact(width).map(ascii);
                        if chars.clone().eq(b"length".iter().copied()) || array_index(chars) {
                            return Err(Invalid);
                        }
                    }
                }
            }
            self.charge(32)?;
            self.value(depth + 1)?;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Object> {
        self.nodes += 1;
        if depth > MAX_DEPTH {
            return Err(CloneError::Depth(MAX_DEPTH));
        }
        if self.nodes > MAX_NODES {
            return Err(CloneError::Nodes(MAX_NODES));
        }
        self.charge(16)?;
        let t = self.byte()?;
        match t {
            1..=4 => (),
            5 => {
                u32::try_from(self.number()?).map_err(|_| Invalid)?;
            }
            6 => {
                self.take(8)?;
            }
            7 => self.bigint()?,
            8 | 9 => {
                self.string(t)?;
            }
            0x10 => {
                let id = self.number()?;
                return match self.ids.get(id) {
                    None | Some(Object::Building) => Err(Invalid),
                    Some(&kind) => Ok(kind),
                };
            }
            0x40 => {
                let i = self.number()?;
                return self
                    .buffers
                    .get(i)
                    .copied()
                    .map(Object::Buffer)
                    .ok_or(Invalid);
            }
            _ => {
                self.charge(64)?;
                let slot = self.ids.len();
                self.ids.push(Object::Other);
                match t {
                    0x11 => self.props(depth, None)?,
                    ARRAY => {
                        let n = self.array_len()?;
                        self.props(depth, Some(n))?;
                    }
                    0x14 | 0x19 => {
                        self.take(8)?;
                    }
                    0x15 => return Err(CloneError::RegExp),
                    0x16 | 0x17 => {
                        while self.input.first() != Some(&END) {
                            self.value(depth + 1)?;
                            if t == 0x16 {
                                self.value(depth + 1)?;
                            }
                        }
                        self.byte()?;
                    }
                    0x18 if self.byte()? <= 1 => (),
                    0x1a => self.next_string()?,
                    0x1b => self.bigint()?,
                    0x1c => {
                        let name = self.byte()?;
                        let mask = self.byte()?;
                        if name > 6 || mask > 7 {
                            return Err(Invalid);
                        }
                        if mask & 1 != 0 {
                            self.next_string()?;
                        }
                        if mask & 2 != 0 {
                            self.next_string()?;
                        }
                        if mask & 4 != 0 {
                            self.value(depth + 1)?;
                        }
                    }
                    0x20 => {
                        let len = self.number()?;
                        self.take(len)?;
                        self.ids[slot] = Object::Buffer(len);
                    }
                    0x21 => return Err(CloneError::ResizableBuffer),
                    0x22 => {
                        const WIDTHS: [usize; 13] = [1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8, 1, 2];
                        let k = self.byte()?.checked_sub(1).ok_or(Invalid)?;
                        let width = *WIDTHS.get(usize::from(k)).ok_or(Invalid)?;
                        let offset = self.number()?;
                        let len = self.number()?;
                        self.ids[slot] = Object::Building;
                        let Object::Buffer(bytes) = self.value(depth + 1)? else {
                            return Err(Invalid);
                        };
                        if offset % width != 0
                            || offset > bytes
                            || (len == 0 && (bytes - offset) % width != 0)
                            || (len != 0 && len - 1 > (bytes - offset) / width)
                        {
                            return Err(Invalid);
                        }
                        self.ids[slot] = Object::Other;
                    }
                    0x38 => {
                        let kind = self.byte()?;
                        self.next_string()?;
                        self.next_string()?;
                        let mask = self.byte()?;
                        if kind > 1 || mask > 7 || (kind == 0 && mask > 1) {
                            return Err(Invalid);
                        }
                        if mask & 1 != 0 {
                            self.next_string()?;
                        }
                        if mask & 2 != 0 {
                            self.take(8)?;
                        }
                        if mask & 4 != 0 {
                            self.take(8)?;
                        }
                    }
                    _ => return Err(Invalid),
                }
                return Ok(self.ids[slot]);
            }
        }
        Ok(Object::Other)
    }
}

/// Checks the RJS clone and the dense argument envelope before either reaches the receiving VM.
pub(crate) fn validate(
    bytes: &[u8],
    buffers: &[usize],
    handles: &[(u32, u64)],
    admit: &mut dyn FnMut(usize) -> wire::Result<()>,
) -> Result<(usize, usize)> {
    let input = bytes.strip_prefix(b"RJS\x01\x00\x12").ok_or(Invalid)?;
    let mut r = Reader {
        input,
        // The sender creates the argument wrapper after collecting the values. They cannot reference it.
        ids: Vec::new(),
        buffers,
        cost: 0,
        nodes: 0,
        admit,
    };
    r.charge(4 * size_of::<Object>())?;
    r.ids.push(Object::Building);
    let n = r.array_len()?;
    if n > crate::wire::MAX_ARGS {
        return Err(Invalid);
    }
    let mut callbacks = handles.iter().peekable();
    for i in 0..n {
        if r.byte()? != INDEX || r.number()? != i {
            return Err(Invalid);
        }
        if callbacks.next_if(|item| item.0 as usize == i).is_some() && r.input.first() != Some(&1) {
            return Err(Invalid);
        }
        r.value(1)?;
    }
    if callbacks.next().is_some() || r.byte()? != END || !r.input.is_empty() {
        return Err(Invalid);
    }
    Ok((n, r.cost))
}
