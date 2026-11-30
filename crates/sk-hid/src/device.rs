//! One open device. A thread reads its input reports into a queue the app takes them from, and
//! another sends output and feature reports one after another, each with its own timeout, so a
//! call that waits never holds up the reports coming in.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use crate::descriptor::Kind;
use crate::{Code, DeviceInfo, Error, Result};

pub type Reply<T> = Box<dyn FnOnce(Result<T>) + Send>;
/// Picks the device to open from every USB HID interface there is, and the indexes of its
/// [`DeviceInfo::collections`] to open.
pub type Choose = Box<dyn FnOnce(&[DeviceInfo]) -> Result<(DeviceInfo, Vec<usize>)> + Send>;

/// Input reports waiting for the app; past it the oldest go.
pub const QUEUE: usize = 256;
/// How long an open waits for this process's own open of the same device to finish closing.
const RELEASE_WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputReport {
    /// 0 on a device whose reports carry no id.
    pub id: u8,
    pub data: Vec<u8>,
    /// Reports lost to a full queue just before this one.
    pub dropped: u64,
}

pub(crate) enum Next {
    /// An input report: the id byte first on a device that numbers its reports.
    Report(Vec<u8>),
    Stopped,
    Gone,
}

/// What reads a platform's device; it runs on the device's reading thread.
pub(crate) trait Reader: Send {
    fn next(&mut self) -> Next;
}

/// Makes a waiting [`Reader::next`] answer [`Next::Stopped`]; called from any thread.
pub(crate) trait Stopper: Send + Sync {
    fn stop(&self);
}

/// When a call must give up: at `deadline`, or as soon as `cancelled` says so.
pub(crate) struct Call<'a> {
    pub deadline: Option<Instant>,
    pub cancelled: &'a dyn Fn() -> bool,
}

impl Call<'_> {
    pub(crate) fn left(&self) -> Option<Duration> {
        self.deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }
}

/// What sends to a platform's device; it runs on the device's calling thread. Reports are given
/// and taken as [`Next::Report`] holds them. A call past its deadline fails with
/// [`io::ErrorKind::TimedOut`].
pub(crate) trait Calls: Send {
    fn output(&mut self, id: u8, report: &[u8], call: &Call) -> io::Result<()>;
    fn set_feature(&mut self, id: u8, report: &[u8], call: &Call) -> io::Result<()>;
    /// At most `len` bytes, the id byte included on a numbered device.
    fn get_feature(&mut self, id: u8, len: usize, call: &Call) -> io::Result<Vec<u8>>;
    fn is_gone(&self, e: &io::Error) -> bool;
}

pub(crate) struct Backend {
    pub reader: Box<dyn Reader>,
    pub calls: Box<dyn Calls>,
    pub stopper: Box<dyn Stopper>,
    /// `None` where the system gives none (Windows).
    pub descriptor: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
struct Slot {
    len: usize,
    open: bool,
}

/// Which reports the device has, how long each is, and which of them this open may use.
pub(crate) struct Layout {
    numbered: bool,
    slots: HashMap<(Kind, u8), Slot>,
}

impl Layout {
    pub(crate) fn new(info: &DeviceInfo, keep: &[usize]) -> Layout {
        let mut slots: HashMap<(Kind, u8), Slot> = HashMap::new();
        let opened = info
            .collections
            .iter()
            .enumerate()
            .map(|(i, c)| (c, keep.contains(&i)));
        let closed = info.blocked.iter().map(|c| (c, false));
        for (c, open) in opened.chain(closed) {
            for kind in [Kind::Input, Kind::Output, Kind::Feature] {
                for r in c.reports(kind) {
                    let slot = slots
                        .entry((kind, r.id))
                        .or_insert(Slot { len: r.len, open });
                    // A report id two collections claim is closed if either is.
                    slot.open &= open;
                    slot.len = slot.len.max(r.len);
                }
            }
        }
        Layout {
            numbered: info.numbered,
            slots,
        }
    }

    fn slot(&self, kind: Kind, id: u8) -> Result<Slot> {
        let name = match kind {
            Kind::Input => "input",
            Kind::Output => "output",
            Kind::Feature => "feature",
        };
        if self.numbered && id == 0 {
            return Err(Error::new(
                Code::Invalid,
                "the device numbers its reports, and 0 is not one of them",
            ));
        }
        if !self.numbered && id != 0 {
            return Err(Error::new(
                Code::Invalid,
                format!("the device does not number its reports; send {name} reports with id 0"),
            ));
        }
        let Some(slot) = self.slots.get(&(kind, id)) else {
            return Err(Error::new(
                Code::Invalid,
                format!("the device has no {name} report {id}"),
            ));
        };
        if !slot.open {
            return Err(Error::new(
                Code::Forbidden,
                format!("{name} report {id} belongs to a collection this app may not use"),
            ));
        }
        Ok(*slot)
    }

    /// An input report as the app gets it, or `None` for one it may not see.
    fn input(&self, raw: Vec<u8>) -> Option<(u8, Vec<u8>)> {
        let (id, mut data) = if self.numbered {
            let (&id, rest) = raw.split_first()?;
            (id, rest.to_vec())
        } else {
            (0, raw)
        };
        let slot = self.slots.get(&(Kind::Input, id))?;
        if !slot.open {
            return None;
        }
        data.truncate(slot.len);
        Some((id, data))
    }

    /// The report to send: the data padded to the report's length, behind the id on a numbered
    /// device.
    fn outgoing(&self, kind: Kind, id: u8, mut data: Vec<u8>) -> Result<Vec<u8>> {
        let slot = self.slot(kind, id)?;
        if data.len() > slot.len {
            return Err(Error::new(
                Code::Invalid,
                format!(
                    "the data is {} bytes, and report {id} holds {}",
                    data.len(),
                    slot.len
                ),
            ));
        }
        data.resize(slot.len, 0);
        if self.numbered {
            data.insert(0, id);
        }
        Ok(data)
    }

    /// How many bytes to ask for, id included, and how many of the data to keep.
    fn wanted(&self, id: u8, length: Option<usize>) -> Result<(usize, usize)> {
        let slot = self.slot(Kind::Feature, id)?;
        let keep = length.unwrap_or(slot.len);
        let len = keep
            .checked_add(usize::from(self.numbered))
            .ok_or_else(|| Error::new(Code::Invalid, "the length asked for is too large"))?;
        Ok((len, keep))
    }

    fn received(&self, raw: Vec<u8>, keep: usize) -> Vec<u8> {
        let mut data = if self.numbered {
            raw.get(1..).unwrap_or_default().to_vec()
        } else {
            raw
        };
        data.truncate(keep);
        data
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Open,
    Closing,
    Closed,
    Gone,
}

enum Op {
    Send {
        kind: Kind,
        id: u8,
        report: Vec<u8>,
        timeout: Option<Duration>,
        done: Reply<()>,
    },
    Receive {
        id: u8,
        len: usize,
        keep: usize,
        timeout: Option<Duration>,
        done: Reply<Vec<u8>>,
    },
}

impl Op {
    fn fail(self, e: Error) {
        match self {
            Op::Send { done, .. } => done(Err(e)),
            Op::Receive { done, .. } => done(Err(e)),
        }
    }
}

struct Inner {
    state: State,
    ops: VecDeque<Op>,
    queue: VecDeque<InputReport>,
    listening: bool,
    /// The app was told reports are waiting and has not taken them yet.
    told: bool,
    closers: Vec<Reply<()>>,
    /// The device's threads have ended and its claim is let go: a close answers at once.
    released: bool,
}

type Status = Mutex<Inner>;

fn lock(s: &Status) -> MutexGuard<'_, Inner> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Devices this process holds, by [`DeviceInfo::id`]: nothing in the system keeps a second
/// open of the same interface out, and a device being closed still holds it.
static CLAIMS: Mutex<Vec<(String, Weak<Status>)>> = Mutex::new(Vec::new());
static RELEASED: Condvar = Condvar::new();

struct Claim(String);

impl Claim {
    /// Waits a while for an own open of the device that is closing; one that is open is busy.
    fn take(key: String, holder: &Arc<Status>) -> Result<Claim> {
        let until = Instant::now() + RELEASE_WAIT;
        let mut claims = CLAIMS.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let Some((_, other)) = claims.iter().find(|(k, _)| *k == key) else {
                claims.push((key.clone(), Arc::downgrade(holder)));
                return Ok(Claim(key));
            };
            let closing = other
                .upgrade()
                .is_none_or(|s| lock(&s).state != State::Open);
            let left = until.saturating_duration_since(Instant::now());
            if !closing || left.is_zero() {
                return Err(Error::new(
                    Code::Busy,
                    "this app already has the device open",
                ));
            }
            claims = RELEASED
                .wait_timeout(claims, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        CLAIMS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(k, _)| *k != self.0);
        RELEASED.notify_all();
    }
}

struct Shared {
    status: Arc<Status>,
    calls_ready: Condvar,
    layout: Layout,
    descriptor: Option<Vec<u8>>,
    stopper: Box<dyn Stopper>,
    on_input: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        lock(&self.status)
    }

    fn state(&self) -> State {
        self.lock().state
    }

    fn deliver(&self, raw: Vec<u8>) {
        let Some((id, data)) = self.layout.input(raw) else {
            return;
        };
        let tell = {
            let mut inner = self.lock();
            if inner.state != State::Open || !inner.listening {
                return;
            }
            let mut dropped = 0;
            if inner.queue.len() >= QUEUE
                && let Some(lost) = inner.queue.pop_front()
            {
                match inner.queue.front_mut() {
                    Some(next) => next.dropped += lost.dropped + 1,
                    None => dropped = lost.dropped + 1,
                }
            }
            inner.queue.push_back(InputReport { id, data, dropped });
            !std::mem::replace(&mut inner.told, true)
        };
        if tell {
            (self.on_input)();
        }
    }

    /// A call found the device unplugged before its reader did, as a device with no input reports
    /// has no read waiting.
    fn lose(&self) {
        {
            let mut inner = self.lock();
            if inner.state != State::Open {
                return;
            }
            inner.state = State::Gone;
        }
        self.calls_ready.notify_all();
        self.stopper.stop();
    }

    fn mapped(&self, e: &io::Error, calls: &dyn Calls, doing: &str) -> Error {
        match self.state() {
            State::Gone => Error::gone(),
            State::Closing | State::Closed => Error::closed(),
            State::Open if calls.is_gone(e) => {
                self.lose();
                Error::gone()
            }
            State::Open if e.kind() == io::ErrorKind::TimedOut => Error::timed_out(),
            State::Open => Error::system(e, doing),
        }
    }
}

/// An open device. Dropping it closes the device.
pub struct Device {
    shared: Arc<Shared>,
}

pub struct Opened {
    pub device: Device,
    /// The device as it was opened: its collections only those this open may use.
    pub info: DeviceInfo,
}

/// Opens the device `choose` picks on a thread of its own: `on_input` is called when input
/// reports start waiting in [`Device::take`], and `gone` if the device is unplugged. `gone` is
/// dropped when the device's thread ends, whether it was called or not, and before a close
/// answers.
pub fn open(
    choose: Choose,
    on_input: Box<dyn Fn() + Send + Sync>,
    gone: Box<dyn FnOnce() + Send>,
    done: Reply<Opened>,
) -> io::Result<()> {
    start(
        move || {
            let all =
                crate::list::all().map_err(|e| Error::system(&e, "listing the HID devices"))?;
            choose(&all)
        },
        crate::sys::open,
        on_input,
        gone,
        done,
    )
}

pub(crate) fn start(
    find: impl FnOnce() -> Result<(DeviceInfo, Vec<usize>)> + Send + 'static,
    connect: impl FnOnce(&DeviceInfo, &[usize]) -> Result<Backend> + Send + 'static,
    on_input: Box<dyn Fn() + Send + Sync>,
    gone: Box<dyn FnOnce() + Send>,
    done: Reply<Opened>,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("skathi-hid".into())
        .spawn(move || {
            let status = Arc::new(Mutex::new(Inner {
                state: State::Open,
                ops: VecDeque::new(),
                queue: VecDeque::new(),
                listening: false,
                told: false,
                closers: Vec::new(),
                released: false,
            }));
            let opening = catch_unwind(AssertUnwindSafe(|| {
                let (mut info, keep) = find()?;
                if keep.is_empty() {
                    return Err(Error::new(
                        Code::Forbidden,
                        "none of the device's collections may be opened",
                    ));
                }
                let claim = Claim::take(info.id.clone(), &status)?;
                let backend = connect(&info, &keep)?;
                let layout = Layout::new(&info, &keep);
                let mut i = 0;
                info.collections.retain(|_| {
                    i += 1;
                    keep.contains(&(i - 1))
                });
                Ok((info, layout, claim, backend))
            }));
            let (info, layout, claim, backend) = match opening {
                Ok(Ok(o)) => o,
                Ok(Err(e)) => return done(Err(e)),
                Err(_) => return done(Err(Error::failed())),
            };
            let Backend {
                mut reader,
                calls,
                stopper,
                descriptor,
            } = backend;
            let shared = Arc::new(Shared {
                status,
                calls_ready: Condvar::new(),
                layout,
                descriptor,
                stopper,
                on_input,
            });
            let theirs = shared.clone();
            let caller = std::thread::Builder::new()
                .name("skathi-hid-calls".into())
                .spawn(move || serve(&theirs, calls));
            let caller = match caller {
                Ok(c) => c,
                Err(e) => return done(Err(Error::system(&e, "starting the device's thread"))),
            };
            done(Ok(Opened {
                device: Device {
                    shared: shared.clone(),
                },
                info,
            }));
            let lost =
                catch_unwind(AssertUnwindSafe(|| read(&shared, reader.as_mut()))).unwrap_or(true);
            {
                let mut inner = shared.lock();
                let closing = inner.state == State::Closing;
                inner.state = if lost && !closing {
                    State::Gone
                } else {
                    State::Closed
                };
                inner.queue.clear();
            }
            shared.calls_ready.notify_all();
            let _ = caller.join();
            drop(reader);
            drop(claim);
            let (state, closers) = {
                let mut inner = shared.lock();
                inner.released = true;
                (inner.state, std::mem::take(&mut inner.closers))
            };
            if state == State::Gone {
                gone();
            } else {
                drop(gone);
            }
            for done in closers {
                done(Ok(()));
            }
        })?;
    Ok(())
}

/// Reads until the device is stopped (`false`) or lost (`true`).
fn read(shared: &Shared, reader: &mut dyn Reader) -> bool {
    loop {
        match reader.next() {
            Next::Report(raw) => shared.deliver(raw),
            Next::Stopped => return matches!(shared.state(), State::Open | State::Gone),
            Next::Gone => return true,
        }
    }
}

fn serve(shared: &Shared, mut calls: Box<dyn Calls>) {
    loop {
        let op = {
            let mut inner = shared.lock();
            loop {
                if inner.state != State::Open {
                    let state = inner.state;
                    let ops = std::mem::take(&mut inner.ops);
                    drop(inner);
                    for op in ops {
                        op.fail(refusal(state));
                    }
                    return;
                }
                if let Some(op) = inner.ops.pop_front() {
                    break op;
                }
                inner = shared
                    .calls_ready
                    .wait(inner)
                    .unwrap_or_else(|e| e.into_inner());
            }
        };
        let cancelled = || shared.state() != State::Open;
        let at = |timeout: Option<Duration>| timeout.and_then(|t| Instant::now().checked_add(t));
        let calls = calls.as_mut();
        // The reply stays outside the unwind, so a call whose backend panics is still answered.
        let panicked =
            match op {
                Op::Send {
                    kind,
                    id,
                    report,
                    timeout,
                    done,
                } => {
                    let call = Call {
                        deadline: at(timeout),
                        cancelled: &cancelled,
                    };
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        if kind == Kind::Feature {
                            calls.set_feature(id, &report, &call)
                        } else {
                            calls.output(id, &report, &call)
                        }
                    }));
                    match r {
                        Ok(r) => {
                            done(r.map_err(|e| shared.mapped(&e, calls, "sending the report")));
                            false
                        }
                        Err(_) => {
                            done(Err(Error::failed()));
                            true
                        }
                    }
                }
                Op::Receive {
                    id,
                    len,
                    keep,
                    timeout,
                    done,
                } => {
                    let call = Call {
                        deadline: at(timeout),
                        cancelled: &cancelled,
                    };
                    match catch_unwind(AssertUnwindSafe(|| calls.get_feature(id, len, &call))) {
                        Ok(r) => {
                            done(r.map(|raw| shared.layout.received(raw, keep)).map_err(|e| {
                                shared.mapped(&e, calls, "reading the feature report")
                            }));
                            false
                        }
                        Err(_) => {
                            done(Err(Error::failed()));
                            true
                        }
                    }
                }
            };
        if panicked {
            {
                let mut inner = shared.lock();
                if inner.state == State::Open {
                    inner.state = State::Closing;
                }
            }
            shared.stopper.stop();
        }
    }
}

fn refusal(state: State) -> Error {
    if state == State::Gone {
        Error::gone()
    } else {
        Error::closed()
    }
}

impl Device {
    fn submit(&self, op: Op) {
        let refused = {
            let mut inner = self.shared.lock();
            match inner.state {
                State::Open => {
                    inner.ops.push_back(op);
                    None
                }
                state => Some((op, state)),
            }
        };
        match refused {
            None => self.shared.calls_ready.notify_all(),
            Some((op, state)) => op.fail(refusal(state)),
        }
    }

    /// The error a call on a device that is no longer open gets.
    fn shut(&self) -> Option<Error> {
        match self.shared.state() {
            State::Open => None,
            state => Some(refusal(state)),
        }
    }

    /// Whether input reports are kept for [`Device::take`]; without it they are dropped as they
    /// come, and turning it off drops those waiting.
    pub fn listen(&self, on: bool) {
        let mut inner = self.shared.lock();
        inner.listening = on;
        if !on {
            inner.queue.clear();
            inner.told = false;
        }
    }

    /// The input reports waiting, oldest first; `on_input` is called again for the next.
    pub fn take(&self) -> Vec<InputReport> {
        let mut inner = self.shared.lock();
        inner.told = false;
        inner.queue.drain(..).collect()
    }

    /// An output report; reports and feature calls go out one after another. `timeout` counts
    /// from when the report starts going out.
    pub fn send_report(&self, id: u8, data: Vec<u8>, timeout: Option<Duration>, done: Reply<()>) {
        self.send(Kind::Output, id, data, timeout, done);
    }

    pub fn send_feature_report(
        &self,
        id: u8,
        data: Vec<u8>,
        timeout: Option<Duration>,
        done: Reply<()>,
    ) {
        self.send(Kind::Feature, id, data, timeout, done);
    }

    fn send(&self, kind: Kind, id: u8, data: Vec<u8>, timeout: Option<Duration>, done: Reply<()>) {
        if let Some(e) = self.shut() {
            return done(Err(e));
        }
        match self.shared.layout.outgoing(kind, id, data) {
            Ok(report) => self.submit(Op::Send {
                kind,
                id,
                report,
                timeout,
                done,
            }),
            Err(e) => done(Err(e)),
        }
    }

    /// A feature report: `length` bytes of data, or as many as the descriptor declares.
    pub fn receive_feature_report(
        &self,
        id: u8,
        length: Option<usize>,
        timeout: Option<Duration>,
        done: Reply<Vec<u8>>,
    ) {
        if let Some(e) = self.shut() {
            return done(Err(e));
        }
        match self.shared.layout.wanted(id, length) {
            Ok((len, keep)) => self.submit(Op::Receive {
                id,
                len,
                keep,
                timeout,
                done,
            }),
            Err(e) => done(Err(e)),
        }
    }

    /// The report descriptor as the device gave it.
    pub fn report_descriptor(&self) -> Result<Vec<u8>> {
        if let Some(e) = self.shut() {
            return Err(e);
        }
        self.shared.descriptor.clone().ok_or_else(|| {
            Error::new(
                Code::NotSupported,
                "Windows gives no report descriptor, only what it parsed of it; the device's collections and their reports are in its info",
            )
        })
    }

    /// Calls still waiting fail as closed; `done` answers once the device is let go.
    pub fn close(&self, done: Reply<()>) {
        let first = {
            let mut inner = self.shared.lock();
            match inner.state {
                State::Open => {
                    inner.state = State::Closing;
                    inner.closers.push(done);
                    None
                }
                State::Closing => {
                    inner.closers.push(done);
                    return;
                }
                State::Closed | State::Gone if !inner.released => {
                    inner.closers.push(done);
                    return;
                }
                State::Closed | State::Gone => Some(done),
            }
        };
        match first {
            None => {
                self.shared.calls_ready.notify_all();
                self.shared.stopper.stop();
            }
            Some(done) => done(Ok(())),
        }
    }

    pub fn is_gone(&self) -> bool {
        self.shared.state() == State::Gone
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.close(Box::new(|_| {}));
    }
}

#[cfg(test)]
mod tests;
