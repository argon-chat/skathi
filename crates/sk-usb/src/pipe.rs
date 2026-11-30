//! One endpoint's transfers: a thread of its own takes them in the order they came, one on the
//! bus at a time. nusb cancels every transfer of an endpoint at once, and an IN transfer is asked
//! for whole packets, so with one out at a time a cancel touches only the transfer it is for, and
//! the bytes left over from one transfer reach the next before anything new from the bus.

use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use nusb::transfer::{Buffer, Bulk, In, Interrupt, Out, TransferError};
use nusb::MaybeFuture;

use crate::park::SLICE;
use crate::{Code, Error, Reply, Result};

/// Transfers waiting on one endpoint, the one on the bus among them; past it a transfer is refused.
pub const QUEUE: usize = 64;
/// The longest transfer, an IN one rounded up to whole packets.
pub const MOST: usize = 16 << 20;

#[derive(Debug)]
pub(crate) enum Status {
    Done,
    Cancelled,
    Stalled,
    /// A fault on the bus, which a device leaving it also gives.
    Fault,
    Gone,
    Failed(Error),
}

pub(crate) struct Completion {
    /// IN: what came; OUT: nothing.
    pub data: Vec<u8>,
    pub status: Status,
}

/// What moves an endpoint's transfers: nusb's endpoint, or a fake in the tests.
pub(crate) trait Pipe: Send {
    fn packet(&self) -> usize;
    fn submit_in(&mut self, len: usize);
    fn submit_out(&mut self, data: Vec<u8>);
    /// The transfer submitted, once it ends.
    fn wait(&mut self, timeout: Duration) -> Option<Completion>;
    fn cancel(&mut self);
    fn clear_halt(&mut self) -> Result<()>;
}

pub(crate) enum Op {
    In {
        id: u64,
        len: usize,
        timeout: Option<Duration>,
        done: Reply<Vec<u8>>,
    },
    Out {
        id: u64,
        data: Vec<u8>,
        timeout: Option<Duration>,
        done: Reply<()>,
    },
    ClearHalt {
        done: Reply<()>,
    },
}

impl Op {
    fn id(&self) -> Option<u64> {
        match self {
            Op::In { id, .. } | Op::Out { id, .. } => Some(*id),
            Op::ClearHalt { .. } => None,
        }
    }

    pub(crate) fn fail(self, e: Error) {
        match self {
            Op::In { done, .. } => done(Err(e)),
            Op::Out { done, .. } | Op::ClearHalt { done } => done(Err(e)),
        }
    }
}

#[derive(Default)]
struct State {
    ops: VecDeque<Op>,
    /// The transfer on the bus.
    current: Option<u64>,
    abort_current: bool,
    stop: Option<Error>,
}

/// An endpoint's queue, shared by those who add to it and its thread.
#[derive(Default)]
pub(crate) struct Lane {
    state: Mutex<State>,
    ready: Condvar,
}

impl Lane {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn push(&self, op: Op) {
        let refused = {
            let mut s = self.lock();
            if let Some(e) = &s.stop {
                Some((op, e.clone()))
            } else if s.ops.len() + usize::from(s.current.is_some()) >= QUEUE {
                Some((
                    op,
                    Error::new(
                        Code::Invalid,
                        format!("{QUEUE} transfers already wait on the endpoint; await some first"),
                    ),
                ))
            } else {
                s.ops.push_back(op);
                None
            }
        };
        match refused {
            Some((op, e)) => op.fail(e),
            None => self.ready.notify_all(),
        }
    }

    /// Ends the transfer `id`: one still waiting at once, the one on the bus once it is cancelled.
    pub(crate) fn abort(&self, id: u64) {
        let taken = {
            let mut s = self.lock();
            if s.current == Some(id) {
                s.abort_current = true;
                None
            } else {
                let at = s.ops.iter().position(|op| op.id() == Some(id));
                at.and_then(|i| s.ops.remove(i))
            }
        };
        if let Some(op) = taken {
            op.fail(Error::cancelled());
        }
    }

    /// Every transfer still waiting, and the one on the bus, fail with `e`; the thread then ends.
    pub(crate) fn stop(&self, e: Error) {
        self.lock().stop.get_or_insert(e);
        self.ready.notify_all();
    }

    fn next(&self) -> Option<Op> {
        let mut s = self.lock();
        loop {
            if let Some(e) = s.stop.clone() {
                let ops = std::mem::take(&mut s.ops);
                drop(s);
                for op in ops {
                    op.fail(e.clone());
                }
                return None;
            }
            if let Some(op) = s.ops.pop_front() {
                s.current = op.id();
                s.abort_current = false;
                return Some(op);
            }
            s = self.ready.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Puts the current transfer on the bus with `submit`, unless it was aborted or the lane
    /// stopped since [`Lane::next`] took it: an abort comes either before this or after the submit.
    fn start(&self, submit: impl FnOnce()) -> Option<Error> {
        let s = self.lock();
        if let Some(e) = &s.stop {
            return Some(e.clone());
        }
        if s.abort_current {
            return Some(Error::cancelled());
        }
        submit();
        None
    }

    fn finished(&self) {
        let mut s = self.lock();
        s.current = None;
        s.abort_current = false;
    }

    /// Why the transfer on the bus must end now, if it must.
    fn given_up(&self, deadline: Option<Instant>, out: bool) -> Option<Error> {
        let s = self.lock();
        if let Some(e) = &s.stop {
            return Some(e.clone());
        }
        if s.abort_current {
            return Some(Error::cancelled());
        }
        deadline
            .is_some_and(|d| Instant::now() >= d)
            .then(|| Error::timed_out(out))
    }
}

/// Answers its call with a failure if dropped unanswered, as when the backend panics.
struct Answer<T: Send + 'static>(Option<Reply<T>>);

impl<T: Send + 'static> Answer<T> {
    fn send(mut self, r: Result<T>) {
        if let Some(done) = self.0.take() {
            done(r);
        }
    }
}

impl<T: Send + 'static> Drop for Answer<T> {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done(Err(Error::failed()));
        }
    }
}

/// How long a cancelled transfer may take to end before the endpoint is given up on.
pub(crate) const CANCEL_WAIT: Duration = Duration::from_secs(2);

/// The transfer submitted, run to its end; with the reason it was given up on, if it was.
fn finish(
    lane: &Lane,
    pipe: &mut dyn Pipe,
    timeout: Option<Duration>,
    out: bool,
    failure: &dyn Fn(Status, bool) -> Error,
) -> (Completion, Option<Error>) {
    let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
    loop {
        if let Some(c) = pipe.wait(SLICE) {
            return (c, None);
        }
        if let Some(why) = lane.given_up(deadline, out) {
            pipe.cancel();
            let until = Instant::now() + CANCEL_WAIT;
            loop {
                if let Some(c) = pipe.wait(SLICE) {
                    // One that ended before the cancel took keeps what it got.
                    let why = match c.status {
                        Status::Done => None,
                        Status::Gone => Some(failure(Status::Gone, out)),
                        Status::Fault => {
                            let e = failure(Status::Fault, out);
                            Some(if e.code == Code::Gone { e } else { why })
                        }
                        _ => Some(why),
                    };
                    return (c, why);
                }
                if Instant::now() >= until {
                    // nusb keeps the transfer's buffer until the system ends it.
                    let e = Error::new(
                        Code::System,
                        "the system did not end a cancelled transfer; release the interface and claim it again",
                    );
                    lane.stop(e.clone());
                    let c = Completion {
                        data: Vec::new(),
                        status: Status::Failed(e.clone()),
                    };
                    return (c, Some(e));
                }
            }
        }
    }
}

/// Serves the lane until it is stopped. `failure` makes the error of a transfer that failed on
/// its own, with `true` for an OUT one.
pub(crate) fn serve(lane: &Lane, pipe: &mut dyn Pipe, failure: &dyn Fn(Status, bool) -> Error) {
    let mut stash: VecDeque<u8> = VecDeque::new();
    while let Some(op) = lane.next() {
        let ran = catch_unwind(AssertUnwindSafe(|| {
            run(lane, pipe, &mut stash, op, failure)
        }));
        if ran.is_err() {
            lane.stop(Error::failed());
        }
    }
}

/// Runs `op`, which [`Lane::next`] made current; `stash` holds bytes an IN transfer got past
/// what it asked for.
fn run(
    lane: &Lane,
    pipe: &mut dyn Pipe,
    stash: &mut VecDeque<u8>,
    op: Op,
    failure: &dyn Fn(Status, bool) -> Error,
) {
    match op {
        Op::In {
            len, timeout, done, ..
        } => {
            let answer = Answer(Some(done));
            if !stash.is_empty() {
                let n = len.min(stash.len());
                let mut taken = Vec::new();
                let r = match lane.start(|| taken = stash.drain(..n).collect()) {
                    Some(e) => Err(e),
                    None => Ok(taken),
                };
                lane.finished();
                return answer.send(r);
            }
            let packet = pipe.packet().max(1);
            if let Some(e) = lane.start(|| pipe.submit_in(len.div_ceil(packet) * packet)) {
                lane.finished();
                return answer.send(Err(e));
            }
            let (c, why) = finish(lane, pipe, timeout, false, failure);
            lane.finished();
            let mut data = c.data;
            let r = match (why, c.status) {
                (None, Status::Done) => {
                    if data.len() > len {
                        stash.extend(data.drain(len..));
                    }
                    return answer.send(Ok(data));
                }
                (Some(e), _) => e,
                (None, s) => failure(s, false),
            };
            stash.extend(data);
            answer.send(Err(r));
        }
        Op::Out {
            data,
            timeout,
            done,
            ..
        } => {
            let answer = Answer(Some(done));
            if let Some(e) = lane.start(|| pipe.submit_out(data)) {
                lane.finished();
                return answer.send(Err(e));
            }
            let (c, why) = finish(lane, pipe, timeout, true, failure);
            lane.finished();
            answer.send(match (why, c.status) {
                (None, Status::Done) => Ok(()),
                (Some(e), _) => Err(e),
                (None, s) => Err(failure(s, true)),
            });
        }
        Op::ClearHalt { done } => {
            let answer = Answer(Some(done));
            let stopped = lane.lock().stop.clone();
            let r = match stopped {
                Some(e) => Err(e),
                None => pipe.clear_halt(),
            };
            lane.finished();
            answer.send(r);
        }
    }
}

/// nusb's endpoint of each kind.
pub(crate) enum Endpoint {
    BulkIn(nusb::Endpoint<Bulk, In>),
    BulkOut(nusb::Endpoint<Bulk, Out>),
    InterruptIn(nusb::Endpoint<Interrupt, In>),
    InterruptOut(nusb::Endpoint<Interrupt, Out>),
}

macro_rules! each {
    ($self:expr, $e:ident => $body:expr) => {
        match $self {
            Endpoint::BulkIn($e) => $body,
            Endpoint::BulkOut($e) => $body,
            Endpoint::InterruptIn($e) => $body,
            Endpoint::InterruptOut($e) => $body,
        }
    };
}

impl Pipe for Endpoint {
    fn packet(&self) -> usize {
        each!(self, e => e.max_packet_size())
    }

    fn submit_in(&mut self, len: usize) {
        each!(self, e => e.submit(Buffer::new(len)))
    }

    fn submit_out(&mut self, data: Vec<u8>) {
        each!(self, e => e.submit(Buffer::from(data)))
    }

    fn wait(&mut self, timeout: Duration) -> Option<Completion> {
        let c = each!(self, e => e.wait_next_complete(timeout))?;
        let is_in = matches!(self, Endpoint::BulkIn(_) | Endpoint::InterruptIn(_));
        let data = if is_in {
            let mut v = c.buffer.into_vec();
            v.truncate(c.actual_len);
            v
        } else {
            Vec::new()
        };
        let status = match c.status {
            Ok(()) => Status::Done,
            Err(TransferError::Cancelled) => Status::Cancelled,
            Err(TransferError::Stall) => Status::Stalled,
            Err(TransferError::Disconnected) => Status::Gone,
            Err(TransferError::Fault) => Status::Fault,
            Err(e) => Status::Failed(transfer_error(e)),
        };
        Some(Completion { data, status })
    }

    fn cancel(&mut self) {
        each!(self, e => e.cancel_all())
    }

    fn clear_halt(&mut self) -> Result<()> {
        each!(self, e => e.clear_halt().wait()).map_err(|e| Error::usb(&e, "clearing the halt"))
    }
}

/// How long a transfer that failed in a way an unplug also causes waits to learn whether the
/// device is leaving: the host controller reports the fault before the unplug.
pub(crate) const FAULT_WAIT: Duration = Duration::from_millis(400);

/// What a failed transfer asks to learn whether its device is still there.
pub(crate) struct Presence<'a> {
    /// The system has said the device is gone.
    pub gone: &'a dyn Fn() -> bool,
    /// The device is in the system's list; slow while it leaves.
    pub listed: &'a dyn Fn() -> bool,
    /// The device answers a standard request now.
    pub answers: &'a dyn Fn() -> bool,
    /// Marks the device gone.
    pub lose: &'a dyn Fn(),
}

/// `e` once the device answers a request within `wait`; the device gone if it does not, or if
/// the system says it left meanwhile.
pub(crate) fn unless_silent(e: Error, p: &Presence, wait: Duration) -> Error {
    let until = Instant::now() + wait;
    loop {
        if !(p.gone)() && (p.answers)() {
            return e;
        }
        if (p.gone)() || Instant::now() >= until {
            (p.lose)();
            return Error::gone();
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The error of a transfer that failed on its own. `halted` reads the endpoint's halt bit, as
/// WinUSB reports any failure on the bus as a stall. A failure an unplug also causes is the
/// device leaving unless, within `wait`, it answers a request.
pub(crate) fn judge(
    s: Status,
    out: bool,
    p: &Presence,
    halted: &dyn Fn() -> Option<bool>,
    wait: Duration,
) -> Error {
    let lost = || {
        (p.lose)();
        Error::gone()
    };
    if matches!(s, Status::Gone) || (p.gone)() {
        return lost();
    }
    let unclear = |e: Error| unless_silent(e, p, wait);
    let unless_unlisted = |e: Error| if (p.listed)() { e } else { lost() };
    match s {
        Status::Stalled if cfg!(windows) => match halted() {
            Some(true) => Error::stalled(),
            Some(false) => unclear(Error::new(
                Code::System,
                "the transfer failed on the bus; try it again",
            )),
            None => unclear(Error::new(
                Code::System,
                "the transfer failed, and the endpoint's status could not be read",
            )),
        },
        Status::Stalled => unless_unlisted(Error::stalled()),
        Status::Fault => unclear(transfer_error(TransferError::Fault)),
        Status::Failed(e) => unless_unlisted(e),
        Status::Cancelled => unless_unlisted(Error::new(
            Code::System,
            "the system cancelled the transfer; try it again",
        )),
        Status::Done | Status::Gone => Error::timed_out(out),
    }
}

pub(crate) fn transfer_error(e: TransferError) -> Error {
    let os = match e {
        TransferError::Unknown(n) => i32::try_from(n).ok(),
        _ => None,
    };
    Error {
        code: if e == TransferError::InvalidArgument {
            Code::Invalid
        } else {
            Code::System
        },
        os,
        detail: format!("the transfer failed: {e}"),
    }
}

#[cfg(test)]
mod tests;
