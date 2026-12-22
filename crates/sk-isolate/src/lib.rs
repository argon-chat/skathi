//! Anonymous pipe transport and wire validation for process isolates.
pub mod peer;
mod plain;
pub mod pool;
pub mod process;
pub mod region;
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
    /// A packed heap snapshot, after the microseconds the isolate stood still for it.
    Heap(u64, Vec<u8>),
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
    Network(String),
    Uncaught(Thrown),
    Memory(u64),
    /// App to isolate: take a heap snapshot.
    Heap(u64),
    /// App to isolate: forget the objects of earlier heap snapshots.
    ForgetHeap,
    Exit(Exit),
    /// Isolate to app: request `.1` waits for a free slot of granted pool `.0`.
    SlotAcquire(u32, u64),
    /// Isolate to app: request `.1` waits for the next slot of pool `.0` sent to the isolate.
    SlotReceive(u32, u64),
    /// Isolate to app: request `.1` of pool `.0` stopped waiting.
    SlotCancel(u32, u64),
    /// Isolate to app: slot `.1` of pool `.0` goes to the app with a length and a tag.
    SlotSend(u32, u32, u64, u32),
    /// Isolate to app: slot `.1` of pool `.0` is free again.
    SlotRelease(u32, u32),
    /// Isolate to app: slot `.1` of pool `.0` reached a request that had stopped waiting.
    SlotDecline(u32, u32),
    /// App to isolate: request `.1` of pool `.0` holds slot `.2`, with the length and tag sent with
    /// it when it was received.
    SlotLease(u32, u64, u32, Option<(u64, u32)>),
    /// App to isolate: pool `.0` closed. The isolate answers with the same frame once none of its
    /// script can reach the pool's memory.
    PoolClose(u32),
}
