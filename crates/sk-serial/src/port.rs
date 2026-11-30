//! One thread a port: it waits at once for bytes to read, room to write and its waker, so a
//! read never holds up a write or a call on the lines.

use std::collections::VecDeque;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use crate::settings::{
    Buffers, Field, Lines, ReadOptions, Rs485, Settings, SettingsPatch, Signals,
};
use crate::sys::{self, Waker};
use crate::{Code, Error, Result, Target};

pub type Reply<T> = Box<dyn FnOnce(Result<T>) + Send>;
pub type Allow = Box<dyn FnOnce(&Target) -> Result<()> + Send>;

/// How often a drain looks at what the driver still holds.
const DRAIN_TICK: Duration = Duration::from_millis(2);
/// Said of a port closed because its RS-485 state could not be read.
const UNKNOWN_RS485: &str =
    "; the port's RS-485 state could not be read back, so the port is closed; open it again";
/// How long an open waits for this process's own port on the same device to finish closing.
const RELEASE_WAIT: Duration = Duration::from_secs(2);

/// What a platform's port does; every call is made on the port's thread.
pub(crate) trait Device: Send {
    fn current(&mut self) -> io::Result<Settings>;
    /// Applies `settings` and reads back what the driver took.
    fn apply(&mut self, settings: &Settings) -> io::Result<Settings>;
    fn set_lines(&mut self, lines: &Lines) -> io::Result<()>;
    /// DTR and RTS as the app opened the port with; the system raises both on open.
    fn open_lines(&mut self, config: &Config) -> io::Result<()>;
    fn signals(&mut self) -> io::Result<Signals>;
    fn flush(&mut self, which: Buffers) -> io::Result<()>;
    /// Whether every byte written has left the port; never blocks.
    fn drained(&mut self) -> io::Result<bool>;
    fn begin_read(&mut self, max: usize) -> io::Result<()>;
    fn begin_write(&mut self, data: &[u8]) -> io::Result<()>;
    /// Waits until something in flight finishes, the waker is woken or `timeout` passes.
    fn wait(&mut self, timeout: Option<Duration>) -> Ready;
    /// Ends the read in flight; the bytes it had.
    fn cancel_read(&mut self) -> Vec<u8>;
    /// Ends the write in flight; the bytes it wrote.
    fn cancel_write(&mut self) -> usize;
    /// Bytes a cancelled read brought in after it was given up on, oldest first.
    fn late_bytes(&mut self) -> Vec<u8> {
        Vec::new()
    }
    fn is_gone(&self, e: &io::Error) -> bool;
    /// Turns RS-485 direction control on with `rs485`, or off with `None`, and checks that the
    /// driver took it all; the state the port had before goes back when the device is dropped.
    fn set_rs485(&mut self, _rs485: Option<&Rs485>) -> Result<()> {
        Err(crate::rs485::unsupported())
    }
    /// Whether [`Device::set_rs485`] may work here at all.
    fn has_rs485(&self) -> bool {
        false
    }
    /// RS-485 as the driver has it now; `None` when it is off or the port has none.
    fn rs485_now(&mut self) -> io::Result<Option<Rs485>> {
        Ok(None)
    }
}

#[derive(Default)]
pub(crate) struct Ready {
    /// An empty read is no read: start another.
    pub read: Option<io::Result<Vec<u8>>>,
    pub written: Option<io::Result<usize>>,
    pub gone: bool,
}

enum Op {
    Read {
        id: u64,
        max: usize,
        options: ReadOptions,
        done: Reply<Vec<u8>>,
    },
    AbortRead(u64),
    Unread(Vec<u8>),
    Write {
        id: u64,
        data: Vec<u8>,
        timeout: Option<Duration>,
        done: Reply<()>,
    },
    AbortWrite(u64),
    Drain(Reply<()>),
    Configure(SettingsPatch, Reply<Settings>),
    Lines(Lines, Reply<()>),
    Signals(Reply<Signals>),
    Flush(Buffers, Reply<()>),
    Close(Reply<()>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Closing,
    Closed,
    Gone,
}

struct Inbox {
    ops: Vec<Op>,
    state: State,
    next_id: u64,
}

pub(crate) struct Shared {
    inbox: Mutex<Inbox>,
    waker: Waker,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Devices this process holds, by [`Target::key`]: TIOCEXCL does not stop root, nor flock a
/// second descriptor of the same process, and a port being closed still holds its device.
static CLAIMS: Mutex<Vec<(String, Weak<Shared>)>> = Mutex::new(Vec::new());
static RELEASED: Condvar = Condvar::new();

struct Claim(String);

impl Claim {
    /// Waits a while for an own port on the device that is closing; one that is open is busy.
    fn take(key: String, holder: &Arc<Shared>) -> Result<Claim> {
        let until = Instant::now() + RELEASE_WAIT;
        let mut claims = CLAIMS.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let Some((_, other)) = claims.iter().find(|(k, _)| *k == key) else {
                claims.push((key.clone(), Arc::downgrade(holder)));
                return Ok(Claim(key));
            };
            let closing = other
                .upgrade()
                .is_none_or(|s| s.lock().state != State::Open);
            let left = until.saturating_duration_since(Instant::now());
            if !closing || left.is_zero() {
                return Err(Error::new(Code::Busy, "this app already has the port open"));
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

/// An open port. Dropping it closes the port.
pub struct Port {
    shared: Arc<Shared>,
}

pub struct Opened {
    pub port: Port,
    pub target: Target,
    pub settings: Settings,
}

/// What a port is opened with.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub settings: Settings,
    pub data_terminal_ready: bool,
    pub request_to_send: bool,
    /// Look up the port's USB device for `allow`, and check after the open that it is still there.
    pub usb: bool,
    pub rs485: Option<Rs485>,
}

/// Opens `given` on a thread of the port's own: `allow` decides on the port found there, `done`
/// gets the port, and `gone` is called if the device is unplugged. `gone` is dropped when the
/// thread ends, whether it was called or not, and before a close answers.
///
/// When `given` is not a port, `allow` decides on `given` alone, so a path no rule names is
/// refused before anything is told about it.
pub fn open(
    given: String,
    allow: Allow,
    config: Config,
    gone: Box<dyn FnOnce() + Send>,
    done: Reply<Opened>,
) -> io::Result<()> {
    start(
        move || match sys::locate(&given, config.usb) {
            Ok(target) => {
                allow(&target)?;
                Ok(target)
            }
            Err(e) => {
                allow(&Target::unresolved(&given))?;
                Err(e)
            }
        },
        sys::open,
        config,
        gone,
        done,
    )
}

pub(crate) fn start<D: Device + 'static>(
    locate: impl FnOnce() -> Result<Target> + Send + 'static,
    device: impl FnOnce(&Target, &Waker, &Config) -> Result<D> + Send + 'static,
    config: Config,
    gone: Box<dyn FnOnce() + Send>,
    done: Reply<Opened>,
) -> io::Result<()> {
    let shared = Arc::new(Shared {
        inbox: Mutex::new(Inbox {
            ops: Vec::new(),
            state: State::Open,
            next_id: 1,
        }),
        waker: Waker::new()?,
    });
    std::thread::Builder::new()
        .name("skathi-serial".into())
        .spawn(move || {
            let opening = catch_unwind(AssertUnwindSafe(|| {
                locate().and_then(|target| {
                    config.settings.check()?;
                    if let Some(r) = &config.rs485 {
                        r.check(&config.settings)?;
                        if !cfg!(target_os = "linux") {
                            return Err(crate::rs485::unsupported());
                        }
                    }
                    let claim = Claim::take(target.key(), &shared)?;
                    let mut device = device(&target, &shared.waker, &config)?;
                    // RS-485 lives in the driver: it may be on already, set at boot or by
                    // another program.
                    let rs485 = match config.rs485 {
                        Some(r) => Some(r),
                        None => device
                            .rs485_now()
                            .map_err(|e| Error::system(&e, "reading the port's RS-485 state"))?,
                    };
                    if let Some(r) = &rs485 {
                        r.check(&config.settings)?;
                    }
                    // Before the line settings, so a refusal leaves the port as it was; the
                    // device puts RS-485 back as it is dropped.
                    if let Some(r) = &config.rs485 {
                        device.set_rs485(Some(r))?;
                    }
                    let before = device
                        .current()
                        .map_err(|e| Error::system(&e, "reading the port's settings"))?;
                    let settings = configure(&mut device, &before, &config.settings)?;
                    // Under RS-485 the driver drives RTS.
                    let lines = Config {
                        request_to_send: config.request_to_send || rs485.is_some(),
                        ..config
                    };
                    device
                        .open_lines(&lines)
                        .map_err(|e| Error::system(&e, "setting DTR and RTS"))?;
                    Ok((target, claim, device, settings, rs485))
                })
            }));
            let (target, claim, device, settings, rs485) = match opening {
                Ok(Ok(o)) => o,
                Ok(Err(e)) => return done(Err(e)),
                Err(_) => return done(Err(Error::failed())),
            };
            done(Ok(Opened {
                port: Port {
                    shared: shared.clone(),
                },
                target,
                settings,
            }));
            Worker::new(device, claim, shared, settings, rs485).run(gone);
        })?;
    Ok(())
}

impl Port {
    fn submit(&self, op: Op) {
        let refused = {
            let mut inbox = self.shared.lock();
            match inbox.state {
                State::Open => {
                    inbox.ops.push(op);
                    None
                }
                state => Some((op, state)),
            }
        };
        match refused {
            None => self.shared.waker.wake(),
            Some((op, state)) => refuse(op, state),
        }
    }

    fn next_id(&self) -> u64 {
        let mut inbox = self.shared.lock();
        let id = inbox.next_id;
        inbox.next_id += 1;
        id
    }

    /// Up to `max` bytes; reads run one after another. The id is for [`Port::abort_read`].
    pub fn read(&self, max: usize, options: ReadOptions, done: Reply<Vec<u8>>) -> u64 {
        let id = self.next_id();
        self.submit(Op::Read {
            id,
            max: max.max(1),
            options,
            done,
        });
        id
    }

    /// Ends a read made by [`Port::read`]: it answers empty, and the bytes it had go to the next
    /// read, after any given back and before what the device brings later.
    pub fn abort_read(&self, id: u64) {
        self.submit(Op::AbortRead(id));
    }

    /// Gives bytes back: the next read gets them before anything else.
    pub fn unread(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.submit(Op::Unread(bytes));
        }
    }

    /// Writes run one after another, independently of reads. `timeout` counts from when the
    /// write starts going out.
    pub fn write(&self, data: Vec<u8>, timeout: Option<Duration>, done: Reply<()>) {
        self.write_with_id(data, timeout, done);
    }

    /// [`Port::write`], with the id for [`Port::abort_write`].
    pub fn write_with_id(&self, data: Vec<u8>, timeout: Option<Duration>, done: Reply<()>) -> u64 {
        let id = self.next_id();
        self.submit(Op::Write {
            id,
            data,
            timeout,
            done,
        });
        id
    }

    /// Ends a write: it fails as aborted, and what it had not sent is discarded.
    pub fn abort_write(&self, id: u64) {
        self.submit(Op::AbortWrite(id));
    }

    /// Answers once everything written before it has left the port.
    pub fn drain(&self, done: Reply<()>) {
        self.submit(Op::Drain(done));
    }

    /// Applies `patch` to the settings the port has once the writes before it have left;
    /// answers what the driver took.
    pub fn configure(&self, patch: impl Into<SettingsPatch>, done: Reply<Settings>) {
        self.submit(Op::Configure(patch.into(), done));
    }

    pub fn set_lines(&self, lines: Lines, done: Reply<()>) {
        self.submit(Op::Lines(lines, done));
    }

    pub fn signals(&self, done: Reply<Signals>) {
        self.submit(Op::Signals(done));
    }

    pub fn flush(&self, which: Buffers, done: Reply<()>) {
        self.submit(Op::Flush(which, done));
    }

    /// Calls still waiting fail as closed; `done` answers once the port is let go.
    pub fn close(&self, done: Reply<()>) {
        let first = {
            let mut inbox = self.shared.lock();
            match inbox.state {
                State::Open => {
                    inbox.state = State::Closing;
                    inbox.ops.push(Op::Close(done));
                    None
                }
                _ => Some(done),
            }
        };
        match first {
            None => self.shared.waker.wake(),
            Some(done) => done(Ok(())),
        }
    }

    pub fn is_gone(&self) -> bool {
        self.shared.lock().state == State::Gone
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        self.close(Box::new(|_| {}));
    }
}

fn refuse(op: Op, state: State) {
    refuse_with(
        op,
        if state == State::Gone {
            Error::gone
        } else {
            Error::closed
        },
    );
}

fn refuse_with(op: Op, e: fn() -> Error) {
    match op {
        Op::Read { done, .. } => done(Err(e())),
        Op::Write { done, .. } | Op::Drain(done) | Op::Lines(_, done) | Op::Flush(_, done) => {
            done(Err(e()))
        }
        Op::Configure(_, done) => done(Err(e())),
        Op::Signals(done) => done(Err(e())),
        Op::Close(done) => done(Ok(())),
        Op::AbortRead(_) | Op::AbortWrite(_) | Op::Unread(_) => {}
    }
}

/// Applies `want`, or names the setting the driver refused and puts `before` back. The error
/// carries the settings the port has after it, read back when `before` did not go back.
pub(crate) fn configure(
    device: &mut dyn Device,
    before: &Settings,
    want: &Settings,
) -> Result<Settings> {
    want.check()?;
    let e = match device.apply(want) {
        Ok(applied) => return Ok(applied),
        Err(e) => e,
    };
    if device.is_gone(&e) {
        return Err(Error::gone());
    }
    let refused = Field::ALL
        .into_iter()
        .filter(|f| before.with(*f, want) != *before)
        .find(|f| device.apply(&before.with(*f, want)).is_err());
    let (now, restored) = match device.apply(before) {
        Ok(s) => (Some(s), true),
        Err(e) if device.is_gone(&e) => return Err(Error::gone()),
        Err(_) => match device.current() {
            Ok(s) => (Some(s), false),
            Err(e) if device.is_gone(&e) => return Err(Error::gone()),
            Err(_) => (None, false),
        },
    };
    let what = match refused {
        Some(f) => format!("{} {}", f.name(), value(f, want)),
        None => "these settings together".to_string(),
    };
    let kept = if restored {
        ""
    } else {
        "; the settings before it could not all be put back"
    };
    Err(Error::new(
        Code::NotSupported,
        format!("the driver does not take {what} ({e}){kept}"),
    )
    .with_os(&e)
    .with_settings(now))
}

fn value(field: Field, s: &Settings) -> String {
    match field {
        Field::BaudRate => s.baud_rate.to_string(),
        Field::DataBits => s.data_bits.to_string(),
        Field::StopBits => s.stop_bits.to_string(),
        Field::Parity => format!("{:?}", s.parity).to_lowercase(),
        Field::FlowControl => format!("{:?}", s.flow).to_lowercase(),
    }
}

/// `at + span`, or no time at all when that is past what an `Instant` holds.
fn after(at: Instant, span: Duration) -> Option<Instant> {
    at.checked_add(span)
}

/// A read takes its bytes from [`Waiting`] only when it answers.
struct Reading {
    id: u64,
    max: usize,
    options: ReadOptions,
    done: Reply<Vec<u8>>,
    started: Instant,
    /// When bytes last came while it waited.
    last: Option<Instant>,
    /// A device read is in flight for it.
    flying: bool,
}

impl Reading {
    fn complete(&self, have: usize) -> bool {
        have >= self.max || (!self.options.exact && have > 0 && self.options.idle.is_none())
    }

    fn deadline(&self, have: usize) -> Option<Instant> {
        let timeout = self
            .options
            .timeout
            .filter(|_| self.options.exact || have == 0)
            .and_then(|t| after(self.started, t));
        let idle = self
            .options
            .idle
            .zip(self.last)
            .and_then(|(idle, last)| after(last, idle));
        match (timeout, idle) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Bytes no read has answered yet, in the order reads get them.
#[derive(Default)]
struct Waiting {
    /// Given back with [`Port::unread`], the latest first.
    given: Vec<u8>,
    /// What reads that were ended early had, and what their device reads brought in late.
    kept: Vec<u8>,
    /// From the device since the last device read was ended early.
    fresh: Vec<u8>,
}

impl Waiting {
    fn len(&self) -> usize {
        self.given.len() + self.kept.len() + self.fresh.len()
    }

    /// The first `n` bytes, in order.
    fn take(&mut self, mut n: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(n);
        for part in [&mut self.given, &mut self.kept, &mut self.fresh] {
            let k = n.min(part.len());
            out.extend(part.drain(..k));
            n -= k;
        }
        out
    }

    fn clear(&mut self) {
        *self = Waiting::default();
    }
}

enum Job {
    Data {
        id: u64,
        data: Vec<u8>,
        at: usize,
        timeout: Option<Duration>,
        deadline: Option<Instant>,
        done: Reply<()>,
        flying: bool,
    },
    Drain(Reply<()>),
    Configure(SettingsPatch, Reply<Settings>),
}

enum End {
    Closed(Reply<()>),
    Gone,
}

struct Worker<D: Device> {
    device: D,
    /// Let go after the device.
    _claim: Claim,
    shared: Arc<Shared>,
    settings: Settings,
    rs485: Option<Rs485>,
    /// RS-485 could not be read back after a refusal: the port closes, as RTS may be either's.
    rs485_unknown: bool,
    reads: VecDeque<Reading>,
    reading: Option<Reading>,
    waiting: Waiting,
    writes: VecDeque<Job>,
    writing: Option<Job>,
}

impl<D: Device> Worker<D> {
    fn new(
        device: D,
        claim: Claim,
        shared: Arc<Shared>,
        settings: Settings,
        rs485: Option<Rs485>,
    ) -> Worker<D> {
        Worker {
            device,
            _claim: claim,
            shared,
            settings,
            rs485,
            rs485_unknown: false,
            reads: VecDeque::new(),
            reading: None,
            waiting: Waiting::default(),
            writes: VecDeque::new(),
            writing: None,
        }
    }

    /// A panic on this thread fails what waits and closes the port, so no call waits forever.
    fn run(mut self, gone: Box<dyn FnOnce() + Send>) {
        match catch_unwind(AssertUnwindSafe(|| self.serve())) {
            Ok(End::Closed(done)) => {
                drop(self);
                drop(gone);
                done(Ok(()));
            }
            Ok(End::Gone) => {
                drop(self);
                gone();
            }
            Err(_) => {
                let _ = catch_unwind(AssertUnwindSafe(|| self.end(Error::failed, State::Closed)));
                let _ = catch_unwind(AssertUnwindSafe(move || drop(self)));
            }
        }
    }

    fn serve(&mut self) -> End {
        loop {
            let ops = std::mem::take(&mut self.shared.lock().ops);
            let mut closing = None;
            let mut lost = false;
            for op in ops {
                match self.take(op) {
                    Taken::Close(done) => closing = Some(done),
                    Taken::Gone => lost = true,
                    Taken::Kept => {}
                }
            }
            if let Some(done) = closing {
                self.end(Error::closed, State::Closed);
                return End::Closed(done);
            }
            if !lost {
                lost = self.advance().is_err();
            }
            if self.rs485_unknown {
                self.end(Error::failed, State::Closed);
                return End::Closed(Box::new(|_| {}));
            }
            if !lost {
                let timeout = self.timeout();
                let ready = self.device.wait(timeout);
                let late = self.device.late_bytes();
                if !late.is_empty() {
                    self.waiting.kept.extend(late);
                    self.came();
                }
                lost = self.settle(ready).is_err();
                self.answer_if_done();
            }
            if !lost {
                lost = self.expire().is_err();
            }
            if lost {
                self.end(Error::gone, State::Gone);
                return End::Gone;
            }
        }
    }

    fn take(&mut self, op: Op) -> Taken {
        let gone = |device: &D, e: &io::Error| device.is_gone(e);
        match op {
            Op::Read {
                id,
                max,
                options,
                done,
            } => self.reads.push_back(Reading {
                id,
                max,
                options,
                done,
                started: Instant::now(),
                last: None,
                flying: false,
            }),
            Op::Unread(mut bytes) => {
                if !bytes.is_empty() {
                    bytes.append(&mut self.waiting.given);
                    self.waiting.given = bytes;
                    self.came();
                    self.answer_if_done();
                }
            }
            Op::AbortRead(id) => {
                if self.reading.as_ref().is_some_and(|r| r.id == id) {
                    let mut r = self.reading.take().expect("checked above");
                    self.end_device_read(&mut r);
                    (r.done)(Ok(Vec::new()));
                } else if let Some(i) = self.reads.iter().position(|r| r.id == id) {
                    let r = self.reads.remove(i).expect("found above");
                    (r.done)(Ok(Vec::new()));
                }
            }
            Op::Write {
                id,
                data,
                timeout,
                done,
            } => self.writes.push_back(Job::Data {
                id,
                data,
                at: 0,
                timeout,
                deadline: None,
                done,
                flying: false,
            }),
            Op::AbortWrite(id) => {
                let is = |job: &Job| matches!(job, Job::Data { id: i, .. } if *i == id);
                if self.writing.as_ref().is_some_and(is) {
                    let Some(Job::Data { flying, done, .. }) = self.writing.take() else {
                        unreachable!("checked above");
                    };
                    if flying {
                        self.device.cancel_write();
                    }
                    let flushed = self.device.flush(Buffers::Output);
                    done(Err(Error::aborted()));
                    if let Err(e) = flushed
                        && gone(&self.device, &e)
                    {
                        return Taken::Gone;
                    }
                } else if let Some(i) = self.writes.iter().position(is) {
                    let job = self.writes.remove(i).expect("found above");
                    fail_job(job, Error::aborted());
                }
            }
            Op::Drain(done) => self.writes.push_back(Job::Drain(done)),
            Op::Configure(s, done) => self.writes.push_back(Job::Configure(s, done)),
            Op::Lines(lines, done) if self.rs485.is_some() && lines.request_to_send.is_some() => {
                done(Err(Error::new(
                    Code::Locked,
                    "the driver drives RTS while rs485 is on; turn it off with configure({ rs485: null }) first",
                )));
            }
            Op::Lines(lines, done) => match self.device.set_lines(&lines) {
                Err(e) if gone(&self.device, &e) => {
                    done(Err(Error::gone()));
                    return Taken::Gone;
                }
                r => done(r.map_err(|e| lines_error(&e))),
            },
            Op::Signals(done) => match self.device.signals() {
                Err(e) if gone(&self.device, &e) => {
                    done(Err(Error::gone()));
                    return Taken::Gone;
                }
                r => done(r.map_err(|e| Error::system(&e, "reading the modem lines"))),
            },
            Op::Flush(which, done) => {
                if which != Buffers::Output {
                    self.waiting.clear();
                }
                match self.device.flush(which) {
                    Err(e) if gone(&self.device, &e) => {
                        done(Err(Error::gone()));
                        return Taken::Gone;
                    }
                    r => done(r.map_err(|e| Error::system(&e, "discarding the buffers"))),
                }
            }
            Op::Close(done) => return Taken::Close(done),
        }
        Taken::Kept
    }

    /// The next reads, each answered at once when the bytes waiting already end it.
    fn next_read(&mut self) {
        while self.reading.is_none() {
            let Some(mut r) = self.reads.pop_front() else {
                return;
            };
            r.started = Instant::now();
            if self.waiting.len() > 0 {
                r.last = Some(r.started);
            }
            self.reading = Some(r);
            self.answer_if_done();
        }
    }

    /// Bytes came for the active read: its idle time counts from now.
    fn came(&mut self) {
        if let Some(r) = self.reading.as_mut() {
            r.last = Some(Instant::now());
        }
    }

    /// Ends the device read in flight for `r`. What came before it and what it brings back
    /// are kept ahead of what the device brings after, as any late bytes of it will be.
    fn end_device_read(&mut self, r: &mut Reading) {
        let fresh = std::mem::take(&mut self.waiting.fresh);
        self.waiting.kept.extend(fresh);
        if r.flying {
            r.flying = false;
            let back = self.device.cancel_read();
            self.waiting.kept.extend(back);
        }
    }

    /// Answers the active read with what is waiting, up to its `max`.
    fn answer(&mut self) {
        let Some(mut r) = self.reading.take() else {
            return;
        };
        if r.flying {
            self.end_device_read(&mut r);
        }
        let n = r.max.min(self.waiting.len());
        (r.done)(Ok(self.waiting.take(n)));
    }

    fn answer_if_done(&mut self) {
        let have = self.waiting.len();
        if self.reading.as_ref().is_some_and(|r| r.complete(have)) {
            self.answer();
        }
    }

    /// The next write; its time counts from here.
    fn next_write(&mut self) {
        if self.writing.is_some() {
            return;
        }
        self.writing = self.writes.pop_front().map(|mut job| {
            if let Job::Data {
                timeout: Some(t),
                deadline,
                ..
            } = &mut job
            {
                *deadline = after(Instant::now(), *t);
            }
            job
        });
    }

    /// Starts what can start: the next read and the next write, a drain that is done.
    fn advance(&mut self) -> std::result::Result<(), ()> {
        self.next_read();
        let have = self.waiting.len();
        if let Some(r) = self.reading.as_mut()
            && !r.flying
        {
            match self.device.begin_read(r.max.saturating_sub(have).max(1)) {
                Ok(()) => r.flying = true,
                Err(e) if self.device.is_gone(&e) => return Err(()),
                Err(e) => {
                    let r = self.reading.take().expect("checked above");
                    (r.done)(Err(Error::system(&e, "reading")));
                }
            }
        }
        loop {
            self.next_write();
            match self.writing.take() {
                None => return Ok(()),
                Some(Job::Data {
                    id,
                    data,
                    at,
                    timeout,
                    deadline,
                    done,
                    flying,
                }) => {
                    if flying {
                        self.writing = Some(Job::Data {
                            id,
                            data,
                            at,
                            timeout,
                            deadline,
                            done,
                            flying,
                        });
                        return Ok(());
                    }
                    if at >= data.len() {
                        done(Ok(()));
                        continue;
                    }
                    match self.device.begin_write(&data[at..]) {
                        Ok(()) => {
                            self.writing = Some(Job::Data {
                                id,
                                data,
                                at,
                                timeout,
                                deadline,
                                done,
                                flying: true,
                            });
                            return Ok(());
                        }
                        Err(e) if self.device.is_gone(&e) => {
                            done(Err(Error::gone()));
                            return Err(());
                        }
                        Err(e) => done(Err(Error::system(&e, "writing"))),
                    }
                }
                Some(job @ (Job::Drain(_) | Job::Configure(..))) => {
                    let drained = match self.device.drained() {
                        Ok(true) => Ok(()),
                        Ok(false) => {
                            self.writing = Some(job);
                            return Ok(());
                        }
                        Err(e) if self.device.is_gone(&e) => {
                            self.writing = Some(job);
                            return Err(());
                        }
                        Err(e) => Err(Error::system(&e, "waiting for the output to leave")),
                    };
                    match (job, drained) {
                        (Job::Drain(done), r) => done(r),
                        (Job::Configure(_, done), Err(e)) => done(Err(e)),
                        (Job::Configure(patch, done), Ok(())) => {
                            let applied = self.reconfigure(&patch);
                            match &applied {
                                Ok(s) => self.settings = *s,
                                Err(e) => {
                                    if let Some(s) = e.settings {
                                        self.settings = s;
                                    }
                                }
                            }
                            let lost = matches!(&applied, Err(e) if e.code == Code::Gone);
                            done(applied);
                            if lost {
                                return Err(());
                            }
                        }
                        (Job::Data { .. }, _) => unreachable!("matched above"),
                    }
                }
            }
        }
    }

    /// Applies `patch`, RS-485 included, or nothing of it. RS-485 goes off before the settings
    /// change and on after, so RTS is never driven by both it and flow control.
    fn reconfigure(&mut self, patch: &SettingsPatch) -> Result<Settings> {
        let before = self.settings;
        let want = patch.apply_to(&before);
        let rs485 = patch.rs485.unwrap_or(self.rs485);
        want.check()?;
        if let Some(r) = &rs485 {
            r.check(&want)?;
        }
        if rs485 == self.rs485 {
            return configure(&mut self.device, &before, &want);
        }
        if rs485.is_some() && !self.device.has_rs485() {
            return Err(crate::rs485::unsupported());
        }
        let old = self.rs485;
        if rs485.is_none() {
            self.apply_rs485(None)?;
            return configure(&mut self.device, &before, &want).map_err(|mut e| {
                if e.code != Code::Gone && self.apply_rs485(old.as_ref()).is_err() {
                    self.tell_rs485(&mut e, "could not be turned back on");
                }
                e
            });
        }
        let applied = configure(&mut self.device, &before, &want)?;
        match self.apply_rs485(rs485.as_ref()) {
            Ok(()) => Ok(applied),
            Err(e) if e.code == Code::Gone => Err(e),
            Err(mut e) => {
                let now = if applied == before {
                    applied
                } else {
                    configure(&mut self.device, &applied, &before).unwrap_or_else(|back| {
                        e.detail
                            .push_str("; the settings before it could not all be put back");
                        back.settings.unwrap_or(applied)
                    })
                };
                Err(e.with_settings(Some(now)))
            }
        }
    }

    /// Sets RS-485 on the device; after a refusal the device's own state is taken, since a
    /// driver that refused may not have gone back to what it had.
    fn apply_rs485(&mut self, want: Option<&Rs485>) -> Result<()> {
        match self.device.set_rs485(want) {
            Ok(()) => {
                self.rs485 = want.copied();
                Ok(())
            }
            Err(e) if e.code == Code::Gone => Err(e),
            Err(mut e) => {
                match self.device.rs485_now() {
                    Ok(found) => self.rs485 = found,
                    Err(_) => {
                        self.rs485_unknown = true;
                        e.detail.push_str(UNKNOWN_RS485);
                    }
                }
                Err(e)
            }
        }
    }

    fn tell_rs485(&self, e: &mut Error, what: &str) {
        if self.rs485_unknown {
            e.detail.push_str(UNKNOWN_RS485);
        } else {
            let state = if self.rs485.is_some() { "on" } else { "off" };
            e.detail
                .push_str(&format!("; rs485 {what} and is {state} now"));
        }
    }

    fn timeout(&self) -> Option<Duration> {
        let have = self.waiting.len();
        let mut due: Option<Instant> = self.reading.as_ref().and_then(|r| r.deadline(have));
        let mut sooner = |t: Instant| due = Some(due.map_or(t, |d| d.min(t)));
        match &self.writing {
            Some(Job::Data {
                deadline: Some(d), ..
            }) => sooner(*d),
            Some(Job::Drain(_) | Job::Configure(..)) => sooner(Instant::now() + DRAIN_TICK),
            _ => {}
        }
        due.map(|d| d.saturating_duration_since(Instant::now()))
    }

    fn settle(&mut self, ready: Ready) -> std::result::Result<(), ()> {
        if let Some(read) = ready.read {
            if let Some(r) = self.reading.as_mut() {
                r.flying = false;
            }
            match read {
                Ok(bytes) => {
                    if !bytes.is_empty() {
                        self.waiting.fresh.extend(bytes);
                        self.came();
                    }
                }
                Err(e) if self.device.is_gone(&e) => return Err(()),
                Err(e) => {
                    if let Some(r) = self.reading.take() {
                        (r.done)(Err(Error::system(&e, "reading")));
                    }
                }
            }
        }
        if let Some(written) = ready.written
            && let Some(Job::Data {
                id,
                data,
                at,
                timeout,
                deadline,
                done,
                ..
            }) = self.writing.take()
        {
            match written {
                Ok(n) => {
                    let at = at + n;
                    if at >= data.len() {
                        done(Ok(()));
                    } else {
                        self.writing = Some(Job::Data {
                            id,
                            data,
                            at,
                            timeout,
                            deadline,
                            done,
                            flying: false,
                        });
                    }
                }
                Err(e) if self.device.is_gone(&e) => {
                    done(Err(Error::gone()));
                    return Err(());
                }
                Err(e) => done(Err(Error::system(&e, "writing"))),
            }
        }
        if ready.gone {
            return Err(());
        }
        Ok(())
    }

    /// Ends a read whose time is up with what it has, and fails a write whose time is up.
    fn expire(&mut self) -> std::result::Result<(), ()> {
        let now = Instant::now();
        let have = self.waiting.len();
        if self
            .reading
            .as_ref()
            .and_then(|r| r.deadline(have))
            .is_some_and(|d| d <= now)
        {
            self.answer();
        }
        let late = matches!(&self.writing, Some(Job::Data { deadline: Some(d), .. }) if *d <= now);
        if late && let Some(Job::Data { flying, done, .. }) = self.writing.take() {
            if flying {
                self.device.cancel_write();
            }
            let flushed = self.device.flush(Buffers::Output);
            done(Err(Error::new(
                Code::TimedOut,
                "the write did not finish in time; what was not sent is discarded",
            )));
            if let Err(e) = flushed
                && self.device.is_gone(&e)
            {
                return Err(());
            }
        }
        Ok(())
    }

    /// Fails everything waiting with `error`, and every call made after it.
    fn end(&mut self, error: fn() -> Error, state: State) {
        if let Some(mut r) = self.reading.take() {
            self.end_device_read(&mut r);
            (r.done)(Err(error()));
        }
        if let Some(job) = self.writing.take() {
            if matches!(job, Job::Data { flying: true, .. }) {
                self.device.cancel_write();
            }
            fail_job(job, error());
        }
        for r in self.reads.drain(..) {
            (r.done)(Err(error()));
        }
        for job in self.writes.drain(..) {
            fail_job(job, error());
        }
        let late = {
            let mut inbox = self.shared.lock();
            inbox.state = state;
            std::mem::take(&mut inbox.ops)
        };
        for op in late {
            refuse_with(op, error);
        }
    }
}

enum Taken {
    Kept,
    Close(Reply<()>),
    Gone,
}

fn fail_job(job: Job, e: Error) {
    match job {
        Job::Data { done, .. } | Job::Drain(done) => done(Err(e)),
        Job::Configure(_, done) => done(Err(e)),
    }
}

#[cfg(test)]
mod tests;

fn lines_error(e: &io::Error) -> Error {
    if matches!(
        e.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
    ) || sys::is_unsupported(e)
    {
        return Error::new(
            Code::NotSupported,
            format!("the driver does not set these lines ({e})"),
        )
        .with_os(e);
    }
    Error::system(e, "setting the lines")
}
