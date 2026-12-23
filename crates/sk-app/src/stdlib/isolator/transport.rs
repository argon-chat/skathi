use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use sk_runtime::redjs::webapi::serialize::Serialized;

pub(super) use sk_isolate::{Exit, Source, Thrown, BYTE_LIMIT, HANDLE_LIMIT, PENDING_LIMIT};
pub(super) type Packet = sk_isolate::Packet<Serialized>;
pub(super) type Answer = sk_isolate::Answer<Serialized>;
pub(super) type Frame = sk_isolate::Frame<Serialized>;

pub(super) trait Account {
    fn strings(&self) -> usize;
    fn carries_packet(&self) -> bool;
    fn account(&self, charge: &mut Charge) -> bool;
}

impl Account for Frame {
    fn strings(&self) -> usize {
        let src_len = |s: &Source| s.url.len() + s.text.len();
        let err_len = |e: &Thrown| e.name.len() + e.message.len() + e.stack.len();
        match self {
            Self::Define(key, src) => key.len() + src_len(src),
            Self::Import(_, key)
            | Self::Network(key)
            | Self::Console(_, key)
            | Self::Failed(key) => key.len(),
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
            Self::Settled(_, Answer::Heap(_, packed)) => packed.len(),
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

    fn account(&self, charge: &mut Charge) -> bool {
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
    pub fn held(&self) -> usize {
        self.0.load(Ordering::Acquire)
    }
    pub fn free(&self) -> usize {
        BYTE_LIMIT.saturating_sub(self.held())
    }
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

#[derive(Debug)]
pub(super) enum StartError {
    Full(String),
    Failed(String),
}

pub(super) trait Backend: Send + Sync {
    fn certificate_refused(&self, origin: &str, fingerprint: &str);
    fn address_refused(&self, name: &str, address: std::net::SocketAddr);
    fn message_bytes(&self, n: usize, _: usize) -> usize {
        size_of::<Envelope>().saturating_add(n)
    }
    fn running(&self, _active: bool) {}
    /// Stops the time of the task under way, or lets the rest of it pass.
    #[cfg(sk_debugger)]
    fn clock(&self, _on: bool) {}
    /// The isolate runs on the app's thread, beside the app's contexts.
    fn shares_thread(&self) -> bool {
        false
    }
    fn resident(&self) -> Option<u64> {
        None
    }
    fn exit_code(&self) -> Option<i64> {
        None
    }
    fn start(self: Arc<Self>, grants: super::Grants) -> Result<(), StartError>;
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
    fn wait_for_storage(&self, _until: std::time::Instant) {}
    fn storage_error(&self) -> Option<String> {
        None
    }
    fn finished(&self) -> Option<Exit> {
        self.exit()
    }
    fn lingering(&self) -> bool {
        false
    }
    fn accepts_inbound(&self) -> bool {
        self.exit().is_none()
    }
    /// The app ended the isolate and its exit is not settled yet: nothing more reaches the app.
    fn revoked(&self) -> bool {
        false
    }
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
