use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use sk_runtime::redjs::webapi::serialize::Serialized;

pub(super) const BYTE_LIMIT: usize = 64 << 20;
pub(super) const PENDING_LIMIT: usize = 1024;
pub(super) const HANDLE_LIMIT: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Exit {
    Closed,
    Terminated,
    Timeout,
    Memory,
    Crashed,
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
pub(super) struct Source {
    pub text: String,
    pub url: String,
}

pub(super) struct Packet {
    pub clone: Serialized,
    pub handles: Vec<(u32, u64)>,
}

pub(super) struct Thrown {
    pub name: String,
    pub message: String,
    pub stack: String,
}

pub(super) enum Answer {
    Value(Packet),
    Module(String, Vec<String>),
    Memory(u64, u64, u64),
    Error(Thrown),
    ModuleError(String),
}

pub(super) enum Frame {
    Ready,
    Failed(String),
    Define(String, Source),
    Import(u64, String),
    Evaluate(u64, Source),
    Call(u64, String, String, Packet),
    Get(u64, String, String),
    HostCall(u64, String, String, Packet),
    Resolve(u64, String, String),
    Resolved(u64, Result<Source, String>),
    Invoke(u64, u64, Packet),
    Release(u64, usize),
    Settled(u64, Answer),
    Message(Packet),
    Console(u8, String),
    Uncaught(Thrown),
    Memory(u64),
    Exit(Exit),
}

impl Frame {
    fn strings(&self) -> usize {
        let src_len = |s: &Source| s.url.len() + s.text.len();
        let err_len = |e: &Thrown| e.name.len() + e.message.len() + e.stack.len();
        match self {
            Self::Define(key, src) => key.len() + src_len(src),
            Self::Import(_, key) | Self::Console(_, key) | Self::Failed(key) => key.len(),
            Self::Evaluate(_, src) | Self::Resolved(_, Ok(src)) => src_len(src),
            Self::HostCall(_, a, b, _)
            | Self::Call(_, a, b, _)
            | Self::Get(_, a, b)
            | Self::Resolve(_, a, b) => a.len() + b.len(),
            Self::Resolved(_, Err(s)) | Self::Settled(_, Answer::ModuleError(s)) => s.len(),
            Self::Settled(_, Answer::Module(key, names)) => {
                key.len()
                    + names
                        .iter()
                        .map(|s| size_of::<String>() + s.len())
                        .sum::<usize>()
            }
            Self::Uncaught(e) | Self::Settled(_, Answer::Error(e)) => err_len(e),
            _ => 0,
        }
    }

    fn carries_packet(&self) -> bool {
        matches!(
            self,
            Self::Call(..)
                | Self::HostCall(..)
                | Self::Invoke(..)
                | Self::Message(_)
                | Self::Settled(_, Answer::Value(_))
        )
    }

    pub fn account(&self, charge: &mut Charge) -> bool {
        let metadata = size_of::<Frame>() + self.strings();
        if self.carries_packet() {
            charge.add(self.strings())
        } else {
            charge.grow(metadata)
        }
    }
}

#[derive(Default)]
pub(super) struct Budget(AtomicUsize);

impl Budget {
    pub fn reserve(&self, bytes: usize) -> bool {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|total| *total <= BYTE_LIMIT)
            })
            .is_ok()
    }

    pub fn release(&self, bytes: usize) {
        self.0.fetch_sub(bytes, Ordering::AcqRel);
    }
}

pub(super) struct Charge(Arc<Allocation>);

pub(super) struct Allocation {
    budget: Arc<Budget>,
    bytes: AtomicUsize,
}

impl Charge {
    pub fn new(budget: &Arc<Budget>) -> Self {
        Self(Arc::new(Allocation {
            budget: Arc::clone(budget),
            bytes: AtomicUsize::new(0),
        }))
    }

    pub fn retain(&self) -> Arc<Allocation> {
        Arc::clone(&self.0)
    }

    pub fn bytes(&self) -> usize {
        self.0.bytes.load(Ordering::Relaxed)
    }

    pub fn add(&mut self, n: usize) -> bool {
        if n == 0 {
            return true;
        }
        if !self.0.budget.reserve(n) {
            return false;
        }
        self.0.bytes.fetch_add(n, Ordering::Relaxed);
        true
    }

    pub fn grow(&mut self, n: usize) -> bool {
        self.add(n.saturating_sub(self.bytes()))
    }
}

impl Drop for Allocation {
    fn drop(&mut self) {
        self.budget.release(*self.bytes.get_mut());
    }
}

pub(super) struct Envelope {
    pub frame: Frame,
    pub charge: Charge,
}

pub(super) trait Backend: Send + Sync {
    fn start(self: Arc<Self>, grants: super::Grants) -> Result<(), String>;
    unsafe fn encode(
        &self,
        g: *mut std::ffi::c_void,
        v: u64,
        transfer: &[u64],
        charge: &mut Charge,
    ) -> Result<Serialized, u64>;
    unsafe fn decode(&self, g: *mut std::ffi::c_void, data: Serialized) -> Result<u64, u64>;
    fn send(&self, to_app: bool, envelope: Envelope) -> bool;
    fn terminate(&self, reason: Exit);
    fn exit(&self) -> Option<Exit>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_frames_share_a_budget_until_their_last_use() {
        let b = Arc::new(Budget::default());
        let mut a = Charge::new(&b);
        let mut c = Charge::new(&b);
        assert!(a.grow(BYTE_LIMIT - 12));
        assert!(c.add(12));
        assert!(!c.add(1));
        assert!(!c.add(usize::MAX));
        let pending = a.retain();
        drop(a);
        assert!(!c.add(1));
        drop(pending);
        assert!(c.grow(BYTE_LIMIT));
        assert!(c.grow(0));
        assert!(!c.add(1));
        drop(c);
        assert_eq!(b.0.load(Ordering::Acquire), 0);
    }

    #[test]
    fn empty_requests_and_export_names_consume_capacity() {
        let b = Arc::new(Budget::default());
        let mut charge = Charge::new(&b);
        assert!(Frame::Memory(1).account(&mut charge));
        assert!(charge.bytes() >= size_of::<Frame>());
        let names = vec![String::from("a"), String::from("z")];
        assert!(Frame::Settled(2, Answer::Module("mod".into(), names)).account(&mut charge));
        assert!(charge.bytes() >= size_of::<Frame>() + 2 * size_of::<String>() + 5);
    }
}
