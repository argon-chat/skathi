use crate::{
    wire::{Invalid, Result},
    Answer, Frame, Packet, HANDLE_LIMIT, PENDING_LIMIT,
};
use std::collections::{BTreeMap, HashMap, HashSet};

enum Reply {
    Call,
    Read,
    Module(String),
    Memory,
    Heap,
}

#[derive(Default)]
pub struct Peer {
    ready: bool,
    pending: HashMap<u64, Reply>,
    incoming: HashSet<u64>,
    granted: HashMap<u64, usize>,
    received: HashMap<u64, usize>,
}

fn grant<C>(table: &mut HashMap<u64, usize>, packet: &Packet<C>) -> Result<()> {
    for &(_, id) in &packet.handles {
        let n = table.entry(id).or_default();
        *n = n.checked_add(1).ok_or(Invalid)?;
        if table.len() > HANDLE_LIMIT {
            return Err(Invalid);
        }
    }
    Ok(())
}

fn release(table: &mut HashMap<u64, usize>, id: u64, n: usize) -> Result<()> {
    let count = table.get_mut(&id).ok_or(Invalid)?;
    *count = count.checked_sub(n).filter(|_| n != 0).ok_or(Invalid)?;
    if *count == 0 {
        table.remove(&id);
    }
    Ok(())
}

impl Peer {
    pub fn sent<C>(&mut self, f: &Frame<C>) -> Result<()> {
        let request = match f {
            Frame::Call(i, _, _, p) | Frame::Invoke(i, _, p) => {
                grant(&mut self.granted, p)?;
                Some((*i, Reply::Call))
            }
            Frame::Get(i, _, _) | Frame::Evaluate(i, _) => Some((*i, Reply::Read)),
            Frame::Import(i, key) => Some((*i, Reply::Module(key.clone()))),
            Frame::Memory(i) => Some((*i, Reply::Memory)),
            Frame::Heap(i) => Some((*i, Reply::Heap)),
            Frame::Settled(i, a) => {
                if !self.incoming.remove(i) {
                    return Err(Invalid);
                }
                if let Answer::Value(p) = a {
                    grant(&mut self.granted, p)?;
                }
                None
            }
            Frame::Resolved(i, _) => {
                if !self.incoming.remove(i) {
                    return Err(Invalid);
                }
                None
            }
            Frame::Release(i, n) => {
                release(&mut self.received, *i, *n)?;
                None
            }
            Frame::Message(_) | Frame::Define(..) | Frame::ForgetHeap => None,
            _ => return Err(Invalid),
        };
        if let Some((id, reply)) = request
            && (self.pending.len() >= PENDING_LIMIT || self.pending.insert(id, reply).is_some())
        {
            return Err(Invalid);
        }
        Ok(())
    }

    pub fn receive<C>(
        &mut self,
        f: &Frame<C>,
        functions: &BTreeMap<String, Vec<String>>,
        resolver: bool,
    ) -> Result<()> {
        if !self.ready {
            match f {
                Frame::Ready => self.ready = true,
                Frame::Failed(_) => (),
                _ => return Err(Invalid),
            }
            return Ok(());
        }
        let request = match f {
            Frame::HostCall(i, ns, name, p)
                if functions.get(ns).is_some_and(|names| names.contains(name)) =>
            {
                grant(&mut self.received, p)?;
                Some(*i)
            }
            Frame::Resolve(i, key, _)
                if resolver
                    && !["node:", "skathi:", "host:", "native:"]
                        .iter()
                        .any(|p| key.starts_with(p)) =>
            {
                Some(*i)
            }
            Frame::Invoke(i, h, p) if self.granted.contains_key(h) => {
                grant(&mut self.received, p)?;
                Some(*i)
            }
            Frame::Settled(i, a) => {
                match (self.pending.remove(i).ok_or(Invalid)?, a) {
                    (Reply::Call, Answer::Value(p)) => grant(&mut self.received, p)?,
                    (Reply::Read, Answer::Value(p)) if p.handles.is_empty() => (),
                    (Reply::Module(key), Answer::Module(k, _)) if &key == k => (),
                    (Reply::Module(_), Answer::ModuleError(_))
                    | (Reply::Memory, Answer::Memory(..))
                    | (Reply::Heap, Answer::Heap(..))
                    | (_, Answer::Error(_)) => (),
                    _ => return Err(Invalid),
                }
                None
            }
            Frame::Release(h, n) => {
                release(&mut self.granted, *h, *n)?;
                None
            }
            Frame::Message(_)
            | Frame::Network(_)
            | Frame::Console(..)
            | Frame::Uncaught(_)
            | Frame::Exit(crate::Exit::Closed | crate::Exit::Memory | crate::Exit::Crashed) => None,
            _ => return Err(Invalid),
        };
        if let Some(i) = request
            && (self.incoming.len() >= PENDING_LIMIT || !self.incoming.insert(i))
        {
            return Err(Invalid);
        }
        Ok(())
    }
}
