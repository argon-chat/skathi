use crate::{plain, Answer, Exit, Frame, Packet, Source, Thrown, BYTE_LIMIT};
use std::{
    fmt,
    io::{self, Read, Write},
};

#[derive(Debug, Clone, Copy)]
pub struct Invalid;
impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Invalid isolate frame")
    }
}
impl std::error::Error for Invalid {}
pub type Result<T> = std::result::Result<T, Invalid>;

pub const MAX_EXPORTS: usize = 4096;
pub const MAX_EXPORT_BYTES: usize = 1 << 20;
pub const MAX_ARGS: usize = 8192;
const MAX_BUFFERS: usize = 4096;

pub fn read_length(input: &mut impl Read) -> io::Result<usize> {
    let mut prefix = [0; 4];
    input.read_exact(&mut prefix)?;
    let len = u32::from_le_bytes(prefix) as usize;
    if !(1..=BYTE_LIMIT).contains(&len) {
        return Err(io::Error::other(Invalid));
    }
    Ok(len)
}

pub fn write_frame(out: &mut impl Write, body: &[u8]) -> io::Result<()> {
    if !(1..=BYTE_LIMIT).contains(&body.len()) {
        return Err(io::Error::other(Invalid));
    }
    out.write_all(&(body.len() as u32).to_le_bytes())?;
    out.write_all(body)?;
    out.flush()
}

pub trait CloneData {
    fn bytes(&self) -> &[u8];
    fn buffer_count(&self) -> usize;
    fn buffer(&self, index: usize) -> Result<Buffer<'_>>;
}

pub fn validate_clone(bytes: &[u8], buffers: &[usize]) -> Result<(usize, usize)> {
    validate_clone_detailed(bytes, buffers).map_err(|_| Invalid)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneError {
    Nodes(usize),
    Depth(usize),
    ResizableBuffer,
    RegExp,
    Invalid,
}

impl fmt::Display for CloneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nodes(limit) => write!(
                f,
                "The value exceeds the process isolate limit of {limit} nodes, including primitives. \
                 Send fewer values or use a string or ArrayBuffer."
            ),
            Self::Depth(limit) => write!(
                f,
                "The value is nested more than {limit} levels deep. \
                 Flatten it before sending it from a process isolate."
            ),
            Self::ResizableBuffer => f.write_str(
                "A process isolate cannot send a resizable ArrayBuffer to the app. \
                 Send a fixed-length buffer instead.",
            ),
            Self::RegExp => f.write_str(
                "A process isolate cannot send a RegExp to the app. Send its source and flags instead.",
            ),
            Self::Invalid => f.write_str("Invalid process isolate clone"),
        }
    }
}

impl std::error::Error for CloneError {}

/// Checks a helper's outgoing clone before its transfers are committed.
pub fn validate_clone_detailed(
    bytes: &[u8],
    buffers: &[usize],
) -> std::result::Result<(usize, usize), CloneError> {
    plain::validate(bytes, buffers, &[], &mut |_| Ok(()))
}

pub struct Parts<'a> {
    pub bytes: &'a [u8],
    pub buffers: Vec<Buffer<'a>>,
}

pub struct Buffer<'a> {
    pub bytes: &'a [u8],
    pub maximum: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sender {
    App,
    Helper,
}

struct Writer(Vec<u8>);
impl Writer {
    fn byte(&mut self, n: u8) {
        self.0.push(n);
    }
    fn count(&mut self, n: usize) -> Result<()> {
        self.0
            .extend_from_slice(&u32::try_from(n).map_err(|_| Invalid)?.to_le_bytes());
        Ok(())
    }
    fn id(&mut self, n: u64) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) -> Result<()> {
        self.count(b.len())?;
        if b.len() > BYTE_LIMIT.saturating_sub(self.0.len()) {
            return Err(Invalid);
        }
        self.0.extend_from_slice(b);
        Ok(())
    }
    fn text(&mut self, s: &str) -> Result<()> {
        self.bytes(s.as_bytes())
    }
    fn source(&mut self, s: &Source) -> Result<()> {
        self.text(&s.text)?;
        self.text(&s.url)
    }
    fn thrown(&mut self, e: &Thrown) -> Result<()> {
        self.text(&e.name)?;
        self.text(&e.message)?;
        self.text(&e.stack)
    }
    fn packet<C>(
        &mut self,
        p: &Packet<C>,
        data: &impl Fn(&C, &mut Vec<u8>) -> Result<()>,
    ) -> Result<()> {
        self.count(p.handles.len())?;
        for &(i, id) in &p.handles {
            self.count(i as usize)?;
            self.id(id);
        }
        data(&p.clone, &mut self.0)
    }
}

pub fn encode_clone(data: &impl CloneData, out: &mut Vec<u8>) -> Result<()> {
    let mut w = Writer(std::mem::take(out));
    w.bytes(data.bytes())?;
    w.count(data.buffer_count())?;
    for i in 0..data.buffer_count() {
        let b = data.buffer(i)?;
        w.byte(u8::from(b.maximum.is_some()));
        if let Some(max) = b.maximum {
            w.id(max);
        }
        w.bytes(b.bytes)?;
    }
    *out = w.0;
    Ok(())
}

pub fn encode<C>(
    frame: &Frame<C>,
    data: impl Fn(&C, &mut Vec<u8>) -> Result<()>,
) -> Result<Vec<u8>> {
    encode_with_capacity(frame, 0, data)
}

pub fn encode_with_capacity<C>(
    frame: &Frame<C>,
    capacity: usize,
    data: impl Fn(&C, &mut Vec<u8>) -> Result<()>,
) -> Result<Vec<u8>> {
    if capacity > BYTE_LIMIT {
        return Err(Invalid);
    }
    let mut w = Writer(Vec::with_capacity(capacity));
    match frame {
        Frame::Ready => w.byte(0),
        Frame::Failed(s) => {
            w.byte(1);
            w.text(s)?;
        }
        Frame::Define(k, s) => {
            w.byte(2);
            w.text(k)?;
            w.source(s)?;
        }
        Frame::Import(i, k) => {
            w.byte(3);
            w.id(*i);
            w.text(k)?;
        }
        Frame::Evaluate(i, s) => {
            w.byte(4);
            w.id(*i);
            w.source(s)?;
        }
        Frame::Call(i, k, n, p) => {
            w.byte(5);
            w.id(*i);
            w.text(k)?;
            w.text(n)?;
            w.packet(p, &data)?;
        }
        Frame::Get(i, k, n) => {
            w.byte(6);
            w.id(*i);
            w.text(k)?;
            w.text(n)?;
        }
        Frame::HostCall(i, k, n, p) => {
            w.byte(7);
            w.id(*i);
            w.text(k)?;
            w.text(n)?;
            w.packet(p, &data)?;
        }
        Frame::Resolve(i, k, n) => {
            w.byte(8);
            w.id(*i);
            w.text(k)?;
            w.text(n)?;
        }
        Frame::Resolved(i, src) => {
            w.byte(9);
            w.id(*i);
            match src {
                Ok(s) => {
                    w.byte(0);
                    w.source(s)?;
                }
                Err(s) => {
                    w.byte(1);
                    w.text(s)?;
                }
            }
        }
        Frame::Invoke(i, h, p) => {
            w.byte(10);
            w.id(*i);
            w.id(*h);
            w.packet(p, &data)?;
        }
        Frame::Release(h, n) => {
            w.byte(11);
            w.id(*h);
            w.id(*n as u64);
        }
        Frame::Settled(i, a) => {
            w.byte(12);
            w.id(*i);
            match a {
                Answer::Value(p) => {
                    w.byte(0);
                    w.packet(p, &data)?;
                }
                Answer::Module(k, names) => {
                    w.byte(1);
                    w.text(k)?;
                    w.count(names.len())?;
                    for n in names {
                        w.text(n)?;
                    }
                }
                Answer::Memory(a, b, c) => {
                    w.byte(2);
                    w.id(*a);
                    w.id(*b);
                    w.id(*c);
                }
                Answer::Heap(micros, packed) => {
                    w.byte(5);
                    w.id(*micros);
                    w.bytes(packed)?;
                }
                Answer::Error(e) => {
                    w.byte(3);
                    w.thrown(e)?;
                }
                Answer::ModuleError(s) => {
                    w.byte(4);
                    w.text(s)?;
                }
            }
        }
        Frame::Message(p) => {
            w.byte(13);
            w.packet(p, &data)?;
        }
        Frame::Network(s) => {
            w.byte(26);
            w.text(s)?;
        }
        Frame::Console(n, s) => {
            w.byte(14);
            w.byte(*n);
            w.text(s)?;
        }
        Frame::Uncaught(e) => {
            w.byte(15);
            w.thrown(e)?;
        }
        Frame::Memory(i) => {
            w.byte(16);
            w.id(*i);
        }
        Frame::Heap(i) => {
            w.byte(27);
            w.id(*i);
        }
        Frame::ForgetHeap => w.byte(28),
        Frame::Exit(e) => {
            w.byte(17);
            w.byte(*e as u8);
        }
        Frame::SlotAcquire(p, i) | Frame::SlotReceive(p, i) | Frame::SlotCancel(p, i) => {
            w.byte(match frame {
                Frame::SlotAcquire(..) => 18,
                Frame::SlotReceive(..) => 19,
                _ => 20,
            });
            w.count(*p as usize)?;
            w.id(*i);
        }
        Frame::SlotSend(p, s, len, tag) => {
            w.byte(21);
            w.count(*p as usize)?;
            w.count(*s as usize)?;
            w.id(*len);
            w.count(*tag as usize)?;
        }
        Frame::SlotRelease(p, s) | Frame::SlotDecline(p, s) => {
            w.byte(if matches!(frame, Frame::SlotRelease(..)) {
                22
            } else {
                23
            });
            w.count(*p as usize)?;
            w.count(*s as usize)?;
        }
        Frame::SlotLease(p, i, s, sent) => {
            w.byte(24);
            w.count(*p as usize)?;
            w.id(*i);
            w.count(*s as usize)?;
            match sent {
                None => w.byte(0),
                Some((len, tag)) => {
                    w.byte(1);
                    w.id(*len);
                    w.count(*tag as usize)?;
                }
            }
        }
        Frame::PoolClose(p) => {
            w.byte(25);
            w.count(*p as usize)?;
        }
    }
    if w.0.len() > BYTE_LIMIT {
        return Err(Invalid);
    }
    Ok(w.0)
}

struct Reader<'a, 'b> {
    input: &'a [u8],
    cost: usize,
    sender: Sender,
    attachment_size: usize,
    admit: &'b mut dyn FnMut(usize) -> bool,
}
impl<'a> Reader<'a, '_> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.input.split_at_checked(n).ok_or(Invalid)?;
        self.input = rest;
        Ok(part)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn id(&mut self) -> Result<u64> {
        let id = self.u64()?;
        if id == 0 {
            return Err(Invalid);
        }
        Ok(id)
    }
    fn count(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize)
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        self.cost = self
            .cost
            .checked_add(n)
            .filter(|n| *n <= BYTE_LIMIT)
            .ok_or(Invalid)?;
        if !(self.admit)(n) {
            return Err(Invalid);
        }
        Ok(())
    }
    fn items<T>(&mut self, min_wire_size: usize) -> Result<usize> {
        let n = self.count()?;
        if n > self.input.len() / min_wire_size {
            return Err(Invalid);
        }
        self.charge(n.checked_mul(size_of::<T>()).ok_or(Invalid)?)?;
        Ok(n)
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.count()?;
        self.take(n)
    }
    fn text(&mut self) -> Result<String> {
        let text = std::str::from_utf8(self.bytes()?).map_err(|_| Invalid)?;
        self.charge(text.len())?;
        Ok(text.to_owned())
    }
    fn source(&mut self) -> Result<Source> {
        Ok(Source {
            text: self.text()?,
            url: self.text()?,
        })
    }
    fn thrown(&mut self) -> Result<Thrown> {
        Ok(Thrown {
            name: self.text()?,
            message: self.text()?,
            stack: self.text()?,
        })
    }
    fn packet<C>(
        &mut self,
        convert: &impl Fn(Parts<'a>) -> C,
        single: bool,
        callbacks: bool,
    ) -> Result<Packet<C>> {
        let n = self.items::<(u32, u64)>(12)?;
        if (n != 0 && !callbacks) || n > MAX_ARGS {
            return Err(Invalid);
        }
        let mut handles = Vec::with_capacity(n);
        for _ in 0..n {
            let i = self.count()? as u32;
            if handles.last().is_some_and(|&(prev, _)| prev >= i) {
                return Err(Invalid);
            }
            handles.push((i, self.id()?));
        }
        let bytes = self.bytes()?;
        self.charge(bytes.len())?;
        let n = self.items::<Buffer>(5)?;
        if n > MAX_BUFFERS {
            return Err(Invalid);
        }
        self.charge(n.checked_mul(self.attachment_size).ok_or(Invalid)?)?;
        let mut buffers = Vec::with_capacity(n);
        for _ in 0..n {
            let maximum = match self.byte()? {
                0 => None,
                1 if self.sender == Sender::App => Some(self.u64()?),
                _ => return Err(Invalid),
            };
            let bytes = self.bytes()?;
            self.charge(bytes.len())?;
            if maximum.is_some_and(|max| max < bytes.len() as u64) {
                return Err(Invalid);
            }
            buffers.push(Buffer { bytes, maximum });
        }
        if self.sender == Sender::Helper {
            self.charge(n * size_of::<usize>())?;
            let sizes = buffers.iter().map(|b| b.bytes.len()).collect::<Vec<_>>();
            let (arity, _) = plain::validate(bytes, &sizes, &handles, &mut |n| self.charge(n))
                .map_err(|_| Invalid)?;
            if single && arity != 1 {
                return Err(Invalid);
            }
        }
        Ok(Packet {
            clone: convert(Parts { bytes, buffers }),
            handles,
        })
    }
}

pub fn decode<'a, C>(
    bytes: &'a [u8],
    convert: impl Fn(Parts<'a>) -> C,
) -> Result<(Frame<C>, usize)> {
    decode_from(
        bytes,
        Sender::Helper,
        size_of::<Buffer>(),
        &mut |_| true,
        convert,
    )
}

pub fn decode_from<'a, C>(
    bytes: &'a [u8],
    sender: Sender,
    attachment_size: usize,
    admit: &mut dyn FnMut(usize) -> bool,
    convert: impl Fn(Parts<'a>) -> C,
) -> Result<(Frame<C>, usize)> {
    if bytes.len() > BYTE_LIMIT {
        return Err(Invalid);
    }
    let mut r = Reader {
        input: bytes,
        cost: 0,
        sender,
        attachment_size,
        admit,
    };
    let f = match r.byte()? {
        0 => Frame::Ready,
        1 => Frame::Failed(r.text()?),
        2 => Frame::Define(r.text()?, r.source()?),
        3 => Frame::Import(r.id()?, r.text()?),
        4 => Frame::Evaluate(r.id()?, r.source()?),
        5 => Frame::Call(
            r.id()?,
            r.text()?,
            r.text()?,
            r.packet(&convert, false, true)?,
        ),
        6 => Frame::Get(r.id()?, r.text()?, r.text()?),
        7 => Frame::HostCall(
            r.id()?,
            r.text()?,
            r.text()?,
            r.packet(&convert, false, true)?,
        ),
        8 => Frame::Resolve(r.id()?, r.text()?, r.text()?),
        9 => Frame::Resolved(
            r.id()?,
            match r.byte()? {
                0 => Ok(r.source()?),
                1 => Err(r.text()?),
                _ => return Err(Invalid),
            },
        ),
        10 => Frame::Invoke(r.id()?, r.id()?, r.packet(&convert, false, true)?),
        11 => Frame::Release(r.id()?, usize::try_from(r.id()?).map_err(|_| Invalid)?),
        12 => Frame::Settled(
            r.id()?,
            match r.byte()? {
                0 => Answer::Value(r.packet(&convert, true, true)?),
                1 => {
                    let k = r.text()?;
                    let n = r.items::<String>(4)?;
                    if n > MAX_EXPORTS || r.input.len() > MAX_EXPORT_BYTES + 4 * n {
                        return Err(Invalid);
                    }
                    r.charge(n * 64)?;
                    let mut names = Vec::with_capacity(n);
                    for _ in 0..n {
                        names.push(r.text()?);
                    }
                    Answer::Module(k, names)
                }
                2 => Answer::Memory(r.u64()?, r.u64()?, r.u64()?),
                3 => Answer::Error(r.thrown()?),
                4 => Answer::ModuleError(r.text()?),
                5 => {
                    let micros = r.u64()?;
                    let packed = r.bytes()?;
                    r.charge(packed.len())?;
                    Answer::Heap(micros, packed.to_vec())
                }
                _ => return Err(Invalid),
            },
        ),
        13 => Frame::Message(r.packet(&convert, true, false)?),
        14 => {
            let level = r.byte()?;
            if level > 3 {
                return Err(Invalid);
            }
            Frame::Console(level, r.text()?)
        }
        15 => Frame::Uncaught(r.thrown()?),
        16 => Frame::Memory(r.id()?),
        27 => Frame::Heap(r.id()?),
        28 => Frame::ForgetHeap,
        17 => Frame::Exit(match r.byte()? {
            0 => Exit::Closed,
            1 => Exit::Terminated,
            2 => Exit::Timeout,
            3 => Exit::Memory,
            4 => Exit::Crashed,
            _ => return Err(Invalid),
        }),
        18 => Frame::SlotAcquire(r.count()? as u32, r.id()?),
        19 => Frame::SlotReceive(r.count()? as u32, r.id()?),
        20 => Frame::SlotCancel(r.count()? as u32, r.id()?),
        21 => Frame::SlotSend(
            r.count()? as u32,
            r.count()? as u32,
            r.u64()?,
            r.count()? as u32,
        ),
        22 => Frame::SlotRelease(r.count()? as u32, r.count()? as u32),
        23 => Frame::SlotDecline(r.count()? as u32, r.count()? as u32),
        24 => Frame::SlotLease(
            r.count()? as u32,
            r.id()?,
            r.count()? as u32,
            match r.byte()? {
                0 => None,
                1 => Some((r.u64()?, r.count()? as u32)),
                _ => return Err(Invalid),
            },
        ),
        26 => Frame::Network(r.text()?),
        25 => Frame::PoolClose(r.count()? as u32),
        _ => return Err(Invalid),
    };
    if !r.input.is_empty() {
        return Err(Invalid);
    }
    Ok((f, r.cost))
}
