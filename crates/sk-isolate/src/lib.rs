//! Anonymous pipe transport and wire validation for process isolates.
pub mod peer;
mod plain;
pub mod process;
pub mod wire;

pub const BYTE_LIMIT: usize = 64 << 20;
pub const PENDING_LIMIT: usize = 1024;
pub const HANDLE_LIMIT: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Exit {
    Closed = 0,
    Terminated = 1,
    Timeout = 2,
    Memory = 3,
    Crashed = 4,
}

impl Exit {
    pub fn code(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Terminated => "terminated",
            Self::Timeout => "timeout",
            Self::Memory => "memory",
            Self::Crashed => "crashed",
        }
    }
}

#[derive(Debug)]
pub struct Source {
    pub text: String,
    pub url: String,
}

pub struct Packet<C> {
    pub clone: C,
    pub handles: Vec<(u32, u64)>,
}

pub struct Thrown {
    pub name: String,
    pub message: String,
    pub stack: String,
}

pub enum Answer<C> {
    Value(Packet<C>),
    Module(String, Vec<String>),
    Memory(u64, u64, u64),
    Error(Thrown),
    ModuleError(String),
}

pub enum Frame<C> {
    Ready,
    Failed(String),
    Define(String, Source),
    Import(u64, String),
    Evaluate(u64, Source),
    Call(u64, String, String, Packet<C>),
    Get(u64, String, String),
    HostCall(u64, String, String, Packet<C>),
    Resolve(u64, String, String),
    Resolved(u64, Result<Source, String>),
    Invoke(u64, u64, Packet<C>),
    Release(u64, usize),
    Settled(u64, Answer<C>),
    Message(Packet<C>),
    Console(u8, String),
    Uncaught(Thrown),
    Memory(u64),
    Exit(Exit),
}
