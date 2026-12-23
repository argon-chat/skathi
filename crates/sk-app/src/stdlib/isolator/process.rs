use super::*;
use redjs::{
    agent,
    context::ContextId,
    module_loader, web,
    webapi::{
        messaging,
        serialize::{self, Attachment, Serialized},
    },
};
use sk_isolate::{peer::Peer, process as os, wire};
use std::io::{self, Read};
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    mpsc, Condvar, Mutex,
};

#[cfg(feature = "storages")]
use crate::embed::{PartitionClaim, RemoteStorage, StorageOp, StorageReply};
#[cfg(feature = "storages")]
const STORAGE: u8 = 24;
#[cfg(feature = "storages")]
const STORAGE_REPLY: u8 = 25;
const STOP: u8 = 26;
const STORAGE_FAILED: u8 = 27;
const FLUSHED: u8 = 28;
const ADDRESS: u8 = 30;
#[cfg(feature = "power")]
const AWAKE: u8 = 31;
#[cfg(feature = "power")]
static HELPER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "power")]
pub(in crate::stdlib) fn track_hold(hold: sk_desktop::power::Hold) -> Box<dyn Send> {
    if !HELPER.load(Ordering::Acquire) {
        return Box::new(hold);
    }
    let (id, level, reason, backend) = hold.details();
    send_hold(
        id,
        Some((level == sk_desktop::power::Level::Display, reason, backend)),
    );
    Box::new((hold, Report(id)))
}

#[cfg(feature = "power")]
struct Report(u64);

#[cfg(feature = "power")]
impl Drop for Report {
    fn drop(&mut self) {
        send_hold(self.0, None);
    }
}

#[cfg(all(feature = "power", target_os = "linux"))]
const HOST_DISPLAY: u8 = 32;

#[cfg(all(feature = "power", target_os = "linux"))]
static DISPLAY_REPLY: Mutex<Option<(u64, mpsc::SyncSender<Option<Report>>)>> = Mutex::new(None);

#[cfg(all(feature = "power", target_os = "linux"))]
pub(in crate::stdlib) fn host_display(
    reason: &str,
) -> Result<Box<dyn Send>, sk_desktop::power::HoldError> {
    use sk_desktop::power::HoldError;
    if !HELPER.load(Ordering::Acquire) {
        return Err(HoldError::Unsupported);
    }
    // The acquisition queue serializes exchanges. Reserve the high half for host leases.
    static NEXT: AtomicU64 = AtomicU64::new(1 << 63);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::sync_channel(1);
    let mut bytes = vec![HOST_DISPLAY];
    serde_json::to_writer(&mut bytes, &(id, reason)).map_err(|_| HoldError::Refused)?;
    *DISPLAY_REPLY.lock().unwrap() = Some((id, tx));
    if !Guest.write(&bytes) {
        DISPLAY_REPLY.lock().unwrap().take();
        return Err(HoldError::Refused);
    }
    let reply = rx.recv_timeout(Duration::from_secs(5));
    DISPLAY_REPLY.lock().unwrap().take();
    let lease = reply
        .map_err(|_| HoldError::Refused)?
        .ok_or(HoldError::Unsupported)?;
    Ok(Box::new(lease))
}

#[cfg(feature = "power")]
fn send_hold(id: u64, details: Option<(bool, &str, &str)>) {
    let mut bytes = vec![AWAKE];
    if serde_json::to_writer(&mut bytes, &(id, details)).is_err() || !Guest.write(&bytes) {
        std::process::exit(1);
    }
}
const MAX_ADDRESS: usize = 4096;
const CERTIFICATE: u8 = 29;
const FINGERPRINT_END: usize = 1 + 64;
const MAX_CERTIFICATE: usize = FINGERPRINT_END + 4096;
const ACTIVE: u8 = 18;
const IDLE: u8 = 19;
const STARTED: u8 = 20;
const DELIVERED: u8 = 21;
const COOKIE: u8 = 22;
const COOKIE_REPLY: u8 = 23;
/// How long a heap snapshot may suspend an isolate's time limit.
const CAPTURE_TIME: Duration = Duration::from_secs(60);
static CHILDREN: AtomicUsize = AtomicUsize::new(0);

struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        CHILDREN.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Data<'a>(&'a Serialized);
impl wire::CloneData for Data<'_> {
    fn bytes(&self) -> &[u8] {
        &self.0.bytes
    }
    fn buffer_count(&self) -> usize {
        self.0.attachments.len()
    }
    fn buffer(&self, i: usize) -> wire::Result<wire::Buffer<'_>> {
        match &self.0.attachments[i] {
            Attachment::TransferredBuffer {
                bytes,
                max_byte_length,
            } => Ok(wire::Buffer {
                bytes,
                maximum: *max_byte_length,
            }),
            Attachment::MovedBuffer(buffer) => Ok(wire::Buffer {
                bytes: buffer.as_slice(),
                maximum: None,
            }),
            _ => Err(wire::Invalid),
        }
    }
}

fn encode(frame: &Frame) -> io::Result<Vec<u8>> {
    wire::encode(frame, |data, out| wire::encode_clone(&Data(data), out)).map_err(io::Error::other)
}

fn encode_for_pipe(frame: &Frame, budget: &Arc<Budget>) -> io::Result<Block> {
    let packet = match frame {
        Frame::Call(_, _, _, p)
        | Frame::HostCall(_, _, _, p)
        | Frame::Invoke(_, _, p)
        | Frame::Message(p)
        | Frame::Settled(_, Answer::Value(p)) => Some(p),
        _ => None,
    };
    // The fixed header is smaller than 64 bytes. Each attachment adds at most one tag and two lengths.
    let mut size = 64 + frame.strings();
    if let Some(p) = packet {
        use wire::CloneData;
        let data = Data(&p.clone);
        size += 12 * p.handles.len() + data.bytes().len() + 13 * data.buffer_count();
        for i in 0..data.buffer_count() {
            size += data.buffer(i).map_err(io::Error::other)?.bytes.len();
        }
    }
    let mut charge = Charge::new(budget);
    if !matches!(frame, Frame::Message(_)) && !charge.add(size) {
        return Err(io::ErrorKind::OutOfMemory.into());
    }
    let bytes = wire::encode_with_capacity(frame, size, |data, out| {
        wire::encode_clone(&Data(data), out)
    })
    .map_err(io::Error::other)?;
    debug_assert!(bytes.capacity() <= size);
    Ok(Block {
        bytes,
        _charge: charge,
    })
}

unsafe fn clone_value(
    backend: &dyn Backend,
    g: G,
    v: u64,
    transfer: &[u64],
    charge: &mut Charge,
    sender: wire::Sender,
) -> Result<Serialized, u64> {
    let overhead = charge.bytes();
    let mut account = |size| {
        let ok = charge.grow(overhead.saturating_add(size));
        if !ok {
            backend.terminate(Exit::Memory);
        }
        ok
    };
    // SAFETY: v and the transfer list belong to the calling context.
    unsafe {
        match sender {
            wire::Sender::App => serialize::serialize_isolate(g, v, transfer, &mut account),
            wire::Sender::Helper => {
                let mut rejection = None;
                let result = serialize::serialize_isolate_checked(
                    g,
                    v,
                    transfer,
                    &mut account,
                    &mut |bytes, sizes| {
                        rejection = wire::validate_clone_detailed(bytes, sizes).err();
                        rejection.is_none()
                    },
                );
                result.map_err(|error| match rejection {
                    None | Some(wire::CloneError::Invalid) => error,
                    Some(reason) => host::error(g, "DataCloneError", &reason.to_string()),
                })
            }
        }
    }
}

fn decode(data: &[u8], sender: wire::Sender, budget: &Arc<Budget>) -> io::Result<Envelope> {
    let mut charge = Charge::new(budget);
    if !charge.add(size_of::<Envelope>()) {
        return Err(io::ErrorKind::OutOfMemory.into());
    }
    let mut full = false;
    let result = wire::decode_from(
        data,
        sender,
        size_of::<Attachment>(),
        &mut |n| {
            full = !charge.add(n);
            !full
        },
        |parts| Serialized {
            bytes: parts.bytes.to_vec(),
            attachments: parts
                .buffers
                .into_iter()
                .map(|b| Attachment::TransferredBuffer {
                    bytes: b.bytes.to_vec(),
                    max_byte_length: b.maximum,
                })
                .collect(),
        },
    );
    if full {
        return Err(io::ErrorKind::OutOfMemory.into());
    }
    let (frame, _) = result.map_err(io::Error::other)?;
    Ok(Envelope { frame, charge })
}

fn invalid_protocol(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::InvalidData
        || error
            .get_ref()
            .is_some_and(|cause| cause.is::<wire::Invalid>())
}

struct Block {
    bytes: Vec<u8>,
    _charge: Charge,
}
fn read(input: &mut impl Read, budget: &Arc<Budget>) -> io::Result<Block> {
    let mut header = [0; 5];
    input.read_exact(&mut header)?;
    let n = wire::read_length(&mut &header[..4])?;
    let tag = [header[4]];
    let mut charge = Charge::new(budget);
    if tag[0] == CERTIFICATE {
        if !(FINGERPRINT_END + 1..=MAX_CERTIFICATE).contains(&n) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    } else if tag[0] == ADDRESS {
        if n > MAX_ADDRESS {
            return Err(io::ErrorKind::InvalidData.into());
        }
    } else if !charge.add(n + size_of::<Envelope>()) {
        if matches!(tag[0], STOP | FLUSHED | DELIVERED | ACTIVE | IDLE | STARTED) && n == 1 {
            return Ok(Block {
                bytes: tag.to_vec(),
                _charge: charge,
            });
        }
        #[cfg(feature = "storages")]
        if matches!(tag[0], STORAGE | STORAGE_REPLY | STORAGE_FAILED) {
            let count = (n - 1) as u64;
            if io::copy(&mut input.take(count), &mut io::sink())? != count {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return Ok(Block {
                bytes: tag.to_vec(),
                _charge: charge,
            });
        }
        io::copy(&mut input.take((n - 1) as u64), &mut io::sink())?;
        return Err(io::Error::from(io::ErrorKind::OutOfMemory));
    }
    let mut bytes = vec![0; n];
    bytes[0] = tag[0];
    input.read_exact(&mut bytes[1..])?;
    Ok(Block {
        bytes,
        _charge: charge,
    })
}

enum Outbound {
    Frame(Envelope),
    Control(Block),
    Stop,
}

#[derive(Default)]
struct State {
    #[cfg(feature = "power")]
    holds: BTreeMap<u64, (Box<dyn Send>, Charge)>,
    #[cfg(feature = "storages")]
    pending: Option<mpsc::SyncSender<Block>>,
    cookie_policy: Option<Arc<isolate::network::NetworkPolicy>>,
    disk: bool,
    revoked: bool,
    slot: Option<Slot>,
    sender: Option<mpsc::Sender<Outbound>>,
    stop: Option<Exit>,
    exit: Option<Exit>,
    status: Option<i64>,
    failure: Option<String>,
    storage_error: Option<String>,
    flushed: bool,
    activity: Activity,
    ready: bool,
    reader_done: bool,
    disconnected: bool,
    deliveries: std::collections::VecDeque<Arc<Allocation>>,
}

impl State {
    fn configure(&mut self, grants: &Grants, tx: mpsc::Sender<Outbound>) {
        #[cfg(feature = "storages")]
        {
            self.disk = grants.storage.folders.is_some();
        }
        self.activity.limit = grants.task_time;
        self.activity.deadline =
            Instant::now().checked_add(grants.start_time.unwrap_or(Duration::from_secs(120)));
        if grants.net.cookies {
            self.cookie_policy = grants.net.policy.clone();
        }
        self.sender = Some(tx);
    }

    fn cookie_access(&self) -> io::Result<Arc<isolate::network::NetworkPolicy>> {
        self.cookie_policy
            .clone()
            .filter(|_| self.ready && self.stop.is_none())
            .ok_or_else(|| io::Error::other(wire::Invalid))
    }

    fn revoke_cookies(&mut self) {
        if let Some(policy) = self.cookie_policy.take() {
            policy.revoke_cookies();
        }
    }
}

/// What the helper reports about its event loop, checked against the host's own clock.
#[derive(Default)]
struct Activity {
    limit: Option<Duration>,
    deadline: Option<Instant>,
    idle_from: Option<Instant>,
    stirred: bool,
    /// Task-starting requests the helper has not started, with the time each was written.
    queued: std::collections::VecDeque<Option<Instant>>,
    written_count: usize,
    started_unwritten: usize,
    front_since: Option<Instant>,
    /// Idle time the oldest unstarted request waited in idle periods that have ended.
    waited: Duration,
    /// The devtools' heap snapshots the isolate still owes. They hold it up, for which it is not to
    /// blame until `capturing`.
    captures: Vec<u64>,
    capturing: Option<Instant>,
}

impl Activity {
    fn capture(&mut self, request: u64, now: Instant) {
        self.captures.push(request);
        self.capturing = now.checked_add(CAPTURE_TIME);
    }

    fn settled(&mut self, request: u64, now: Instant) {
        let Some(i) = self.captures.iter().position(|&id| id == request) else {
            return;
        };
        self.captures.swap_remove(i);
        if !self.captures.is_empty() || self.capturing.take().is_none() {
            return;
        }
        self.waited = Duration::ZERO;
        self.front_since = Some(now);
        self.idle_from = self.idle_from.map(|_| now);
        if self.deadline.is_some() {
            self.deadline = self.limit.and_then(|t| now.checked_add(t));
        }
    }

    fn front_start(&self) -> Option<Instant> {
        let written = (*self.queued.front()?)?;
        Some(self.front_since.map_or(written, |s| s.max(written)))
    }

    fn active(&mut self, now: Instant) {
        if let Some(idle) = self.idle_from.take()
            && let Some(start) = self.front_start()
        {
            self.waited += now.saturating_duration_since(idle.max(start));
        }
        self.stirred = true;
        self.deadline = self.limit.and_then(|t| now.checked_add(t));
    }

    fn idle(&mut self, now: Instant) {
        self.idle_from.get_or_insert(now);
        self.deadline = None;
    }

    fn queue(&mut self) {
        if self.limit.is_some() {
            self.queued.push_back(None);
        }
    }

    fn written(&mut self, now: Instant) {
        if self.started_unwritten > 0 {
            self.started_unwritten -= 1;
        } else if let Some(slot) = self.queued.get_mut(self.written_count) {
            *slot = Some(now);
            self.written_count += 1;
        }
    }

    fn started(&mut self, now: Instant) -> bool {
        match self.queued.pop_front() {
            None => return false,
            Some(None) => self.started_unwritten += 1,
            Some(Some(_)) => self.written_count -= 1,
        }
        self.front_since = Some(now);
        self.waited = Duration::ZERO;
        true
    }

    fn expired(&self, now: Instant) -> bool {
        if self.capturing.is_some_and(|until| now < until) {
            return false;
        }
        if self.deadline.is_some_and(|at| now >= at) {
            return true;
        }
        let Some(limit) = self.limit else {
            return false;
        };
        let open = match (self.idle_from, self.front_start()) {
            (Some(idle), Some(start)) => now.saturating_duration_since(idle.max(start)),
            _ => Duration::ZERO,
        };
        self.waited + open >= limit
    }

    /// Whether the helper reported no task during the whole interval since the previous call.
    fn quiet(&mut self) -> bool {
        let quiet = !self.stirred && self.idle_from.is_some();
        self.stirred = self.idle_from.is_none();
        quiet
    }
}

fn starts_task(frame: &Frame) -> bool {
    matches!(
        frame,
        Frame::Import(..)
            | Frame::Evaluate(..)
            | Frame::Call(..)
            | Frame::Get(..)
            | Frame::Invoke(..)
            | Frame::Message(_)
            | Frame::Memory(_)
    )
}

#[derive(Default)]
struct CpuWatch {
    last: Option<(Instant, Duration)>,
    busy: Duration,
}

impl CpuWatch {
    /// Counts CPU time the helper spends while it reports no running task. Time on several
    /// threads counts once, so a collector finishing on helper threads is not mistaken for a task.
    fn exceeded(&mut self, now: Instant, cpu: Duration, quiet: bool, limit: Duration) -> bool {
        if let Some((prev, time)) = self.last.replace((now, cpu))
            && quiet
        {
            let elapsed = now.duration_since(prev);
            let used = cpu.saturating_sub(time).min(elapsed);
            self.busy = self
                .busy
                .saturating_add(used)
                .saturating_sub(elapsed - used);
        }
        self.busy >= limit
    }
}

#[derive(Default)]
struct SampleFailures(u8);

impl SampleFailures {
    fn exceeded<T>(&mut self, sample: &io::Result<T>) -> bool {
        self.0 = if sample.is_err() {
            self.0.saturating_add(1)
        } else {
            0
        };
        self.0 >= 3
    }
}

pub(super) struct Process {
    id: u64,
    app: Arc<super::AppQueue>,
    reports: super::binding::Reports,
    budget: Arc<Budget>,
    state: Mutex<State>,
    wake: Condvar,
    #[cfg(feature = "storages")]
    requests: Mutex<()>,
    resident: AtomicU64,
}

impl Process {
    #[cfg(feature = "power")]
    fn update_hold(&self, block: Block, grants: &Grants) -> io::Result<()> {
        use sk_desktop::power::{self, HoldInfo, Level, Owner};
        let invalid = || io::Error::other(wire::Invalid);
        if block.bytes.len() > 2048 || !grants.modules.iter().any(|m| m == "skathi:power") {
            return Err(invalid());
        }
        let mut state = self.state.lock().unwrap();
        if state.exit.is_some() || state.disconnected {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        if block.bytes[0] == HOST_DISPLAY {
            let (id, reason): (u64, String) = serde_json::from_slice(&block.bytes[1..])?;
            if state.holds.contains_key(&id) || !crate::stdlib::power::valid_reason(&reason) {
                return Err(invalid());
            }
            let lease = power::display_for_isolate(self.id, reason);
            let mut bytes = vec![HOST_DISPLAY];
            serde_json::to_writer(&mut bytes, &(id, lease.is_ok()))?;
            let mut charge = Charge::new(&self.budget);
            if !charge.add(bytes.len()) {
                return Err(io::ErrorKind::OutOfMemory.into());
            }
            if let Ok(lease) = lease {
                state.holds.insert(id, (lease, block._charge));
            }
            return state
                .sender
                .as_ref()
                .ok_or_else(invalid)?
                .send(Outbound::Control(Block {
                    bytes,
                    _charge: charge,
                }))
                .map_err(|_| io::ErrorKind::BrokenPipe.into());
        }
        let (id, details): (u64, Option<(bool, String, String)>) =
            serde_json::from_slice(&block.bytes[1..])?;
        if let Some((display, reason, backend)) = details {
            if state.holds.contains_key(&id) || !crate::stdlib::power::valid_reason(&reason) {
                return Err(invalid());
            }
            let backend = match backend.as_str() {
                "PowerRequest" => "PowerRequest",
                "NSProcessInfo" => "NSProcessInfo",
                "portal" => "portal",
                "logind" => "logind",
                "wayland" if display => "wayland",
                _ => return Err(invalid()),
            };
            let hold = power::report(HoldInfo {
                level: if display {
                    Level::Display
                } else {
                    Level::System
                },
                reason,
                backend,
                owner: Owner::Isolate(self.id),
                since: std::time::SystemTime::now(),
            });
            state.holds.insert(id, (Box::new(hold), block._charge));
        } else {
            drop(state.holds.remove(&id).ok_or_else(invalid)?);
        }
        Ok(())
    }

    pub fn reserve(
        id: u64,
        app: ContextId,
        budget: Arc<Budget>,
    ) -> Result<Arc<Self>, &'static str> {
        CHILDREN
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 8).then_some(n + 1)
            })
            .map_err(|_| "The host already has 8 active process isolates")?;
        Ok(Arc::new(Self {
            id,
            app: super::AppQueue::for_owner(app),
            reports: Default::default(),
            budget,
            state: Mutex::new(State {
                slot: Some(Slot),
                ..State::default()
            }),
            wake: Condvar::new(),
            #[cfg(feature = "storages")]
            requests: Mutex::new(()),
            resident: AtomicU64::new(0),
        }))
    }
    fn post(&self, envelope: Envelope) -> bool {
        let id = self.id;
        #[cfg(sk_devtools)]
        if matches!(envelope.frame, Frame::Settled(..))
            && self.app.id == super::super::support::tasks::main()
        {
            let ready = Arc::new(OnceLock::new());
            let stamp = ready.clone();
            let sent = self.app.post(move |g| {
                crate::perf::delivered_process_reply(stamp.get().copied());
                super::deliver(g, id, envelope);
            });
            // Stamp after enqueue. Delivery racing the post itself has waited zero frames.
            let _ = ready.set(crate::perf::process_reply_frame());
            return sent;
        }
        self.app.post(move |g| super::deliver(g, id, envelope))
    }

    fn peer_exit(&self, reason: Exit) {
        self.state.lock().unwrap().stop.get_or_insert(reason);
        self.wake.notify_one();
    }

    fn listen(&self, mut output: impl Read, peer: &Mutex<Peer>, grants: &Grants) -> io::Result<()> {
        let mut console = ConsoleRate::default();
        loop {
            if self.state.lock().unwrap().disconnected {
                return Ok(());
            }
            let block = match read(&mut output, &self.budget) {
                Err(error) if error.kind() == io::ErrorKind::OutOfMemory => {
                    self.terminate(Exit::Memory);
                    continue;
                }
                result => result?,
            };
            let bytes = &block.bytes;
            #[cfg(feature = "power")]
            if bytes[0] == AWAKE {
                self.update_hold(block, grants)?;
                continue;
            }
            #[cfg(all(feature = "power", target_os = "linux"))]
            if bytes[0] == HOST_DISPLAY {
                self.update_hold(block, grants)?;
                continue;
            }
            if bytes[0] == CERTIFICATE {
                let fingerprint =
                    std::str::from_utf8(&bytes[1..FINGERPRINT_END]).map_err(io::Error::other)?;
                let origin =
                    std::str::from_utf8(&bytes[FINGERPRINT_END..]).map_err(io::Error::other)?;
                if !fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
                    || !url::Url::parse(origin).is_ok_and(|url| {
                        matches!(url.scheme(), "https" | "wss")
                            && url.origin().ascii_serialization() == origin
                    })
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.certificate_refused(origin, fingerprint);
                continue;
            }
            if bytes[0] == ADDRESS {
                let (name, address) = std::str::from_utf8(&bytes[1..])
                    .map_err(io::Error::other)?
                    .split_once('\0')
                    .ok_or(wire::Invalid)
                    .map_err(io::Error::other)?;
                if !matches!(url::Host::parse(name), Ok(url::Host::Domain(_))) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.address_refused(name, address.parse().map_err(io::Error::other)?);
                continue;
            }
            if bytes.as_slice() == [FLUSHED] {
                self.state.lock().unwrap().flushed = true;
                continue;
            }
            if bytes.first() == Some(&STORAGE_FAILED) {
                self.state.lock().unwrap().storage_error = Some(if bytes.len() == 1 {
                    "Partition flush failed".into()
                } else {
                    String::from_utf8_lossy(&bytes[1..]).into_owned()
                });
                continue;
            }
            #[cfg(feature = "storages")]
            if bytes.first() == Some(&STORAGE_REPLY) {
                let pending = self
                    .state
                    .lock()
                    .unwrap()
                    .pending
                    .take()
                    .ok_or_else(|| io::Error::other(wire::Invalid))?;
                let _ = pending.try_send(block);
                continue;
            }
            if bytes.first() == Some(&COOKIE) {
                let s = self.state.lock().unwrap();
                if s.stop.is_some() && s.disk {
                    continue;
                }
                let policy = s.cookie_access()?;
                let tx = s
                    .sender
                    .clone()
                    .ok_or_else(|| io::Error::other(wire::Invalid))?;
                drop(s);
                let reply = cookie_reply(&bytes[1..], &policy, &self.budget)?;
                tx.send(Outbound::Control(reply))
                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
                continue;
            }
            if bytes.as_slice() == [DELIVERED] {
                self.state
                    .lock()
                    .unwrap()
                    .deliveries
                    .pop_front()
                    .ok_or_else(|| io::Error::other(wire::Invalid))?;
                continue;
            }
            if matches!(bytes.as_slice(), [STARTED] | [ACTIVE] | [IDLE]) {
                if grants.task_time.is_none() {
                    return Err(io::Error::other(wire::Invalid));
                }
                let now = Instant::now();
                let mut s = self.state.lock().unwrap();
                if s.activity.expired(now) {
                    s.stop.get_or_insert(Exit::Timeout);
                }
                match bytes[0] {
                    ACTIVE => s.activity.active(now),
                    IDLE => s.activity.idle(now),
                    _ => {
                        if !s.activity.started(now) {
                            return Err(io::Error::other(wire::Invalid));
                        }
                    }
                }
                self.wake.notify_one();
                continue;
            }
            let Envelope { mut frame, charge } =
                match decode(bytes, wire::Sender::Helper, &self.budget) {
                    Err(error) if error.kind() == io::ErrorKind::OutOfMemory => {
                        self.terminate(Exit::Memory);
                        continue;
                    }
                    result => result?,
                };
            drop(block);
            peer.lock()
                .unwrap()
                .receive(&frame, &grants.functions, grants.resolve)
                .map_err(io::Error::other)?;
            match frame {
                Frame::Ready => {
                    let mut s = self.state.lock().unwrap();
                    s.ready = true;
                    s.activity.idle(Instant::now());
                }
                Frame::Failed(message) => {
                    self.state.lock().unwrap().failure = Some(message);
                    self.terminate(Exit::Crashed);
                    return Ok(());
                }
                Frame::Exit(why) => {
                    self.peer_exit(why);
                    return Ok(());
                }
                Frame::Settled(id, Answer::Heap(..) | Answer::Error(_)) => {
                    let mut s = self.state.lock().unwrap();
                    s.activity.settled(id, Instant::now())
                }
                Frame::Console(level, line) => {
                    let Some(line) = console.accept(line, Instant::now()) else {
                        continue;
                    };
                    frame = Frame::Console(level, line);
                }
                _ => (),
            }
            if !self.post(Envelope { frame, charge }) {
                return Err(io::Error::other("The app context closed"));
            }
        }
    }

    fn supervise(self: &Arc<Self>, grants: Grants, rx: mpsc::Receiver<Outbound>) -> io::Result<()> {
        #[cfg(feature = "storages")]
        if let Some(disk) = &grants.storage.disk {
            drop(disk.gate.lock().unwrap());
        }
        let os::Spawned {
            mut child,
            mut input,
            output,
        } = os::spawn(grants.memory)?;
        let config = serde_json::to_vec(&(self.id, &grants, crate::crash_report::details()))?;
        let limit = grants.memory;
        let task_time = grants.task_time;
        if limit.is_some() {
            let n = child
                .resident()
                .map_err(|e| io::Error::other(format!("Cannot measure helper memory: {e}")))?;
            self.resident.store(n, Ordering::Release);
            if limit.is_some_and(|max| n > max) {
                self.terminate(Exit::Memory);
                return Ok(());
            }
        }
        if task_time.is_some() {
            child.cpu_time()?;
        }
        let peer = Arc::new(Mutex::new(Peer::default()));
        let sender = self.clone();
        let sending = peer.clone();
        let writer = std::thread::Builder::new()
            .name("sk-isolate-send".into())
            .spawn(move || {
                let result = (|| -> io::Result<()> {
                    wire::write_frame(&mut input, &config)?;
                    let mut definitions = HashMap::new();
                    let mut resolved = Vec::new();
                    for env in rx {
                        if sender.state.lock().unwrap().disconnected {
                            break;
                        }
                        let env = match env {
                            Outbound::Frame(env) => env,
                            Outbound::Stop => {
                                wire::write_frame(&mut input, &[STOP])?;
                                continue;
                            }
                            Outbound::Control(reply) => {
                                wire::write_frame(&mut input, &reply.bytes)?;
                                continue;
                            }
                        };
                        let block = match encode_for_pipe(&env.frame, &sender.budget) {
                            Err(error) if error.kind() == io::ErrorKind::OutOfMemory => {
                                sender.terminate(Exit::Memory);
                                continue;
                            }
                            result => result?,
                        };
                        sending
                            .lock()
                            .unwrap()
                            .sent(&env.frame)
                            .map_err(io::Error::other)?;
                        // Sources stay in the helper's module registry for the isolate's lifetime.
                        match &env.frame {
                            Frame::Define(key, _) => {
                                definitions.insert(key.clone(), env.charge.retain());
                            }
                            Frame::Resolved(_, Ok(_)) => resolved.push(env.charge.retain()),
                            _ => (),
                        }
                        sender
                            .state
                            .lock()
                            .unwrap()
                            .deliveries
                            .push_back(env.charge.retain());
                        wire::write_frame(&mut input, &block.bytes)?;
                        if starts_task(&env.frame) {
                            sender
                                .state
                                .lock()
                                .unwrap()
                                .activity
                                .written(Instant::now());
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    if error.kind() == io::ErrorKind::OutOfMemory {
                        sender.terminate(Exit::Memory);
                    } else {
                        let mut s = sender.state.lock().unwrap();
                        if !s.ready && s.stop.is_none() {
                            s.failure =
                                Some(format!("Could not start the isolate helper: {error}"));
                        }
                        s.stop.get_or_insert(Exit::Crashed);
                        sender.wake.notify_one();
                    }
                }
            })?;
        let receiver = self.clone();
        #[cfg(unix)]
        let socket =
            std::os::unix::net::UnixStream::from(std::os::fd::OwnedFd::from(output.try_clone()?));
        let reader = std::thread::Builder::new()
            .name("sk-isolate-receive".into())
            .spawn(move || {
                let result = receiver.listen(output, &peer, &grants);
                let mut s = receiver.state.lock().unwrap();
                let reason = match result {
                    Err(e) if e.kind() == io::ErrorKind::OutOfMemory => Exit::Memory,
                    Err(e) if !s.ready && s.stop.is_none() => {
                        s.failure = Some(if invalid_protocol(&e) {
                            "The isolate helper did not send a valid startup frame. Put run_helper_if_requested() first in main, before any output.".into()
                        } else {
                            format!("The isolate helper stopped during startup: {e}")
                        });
                        Exit::Crashed
                    }
                    _ => Exit::Crashed,
                };
                s.reader_done = true;
                s.stop.get_or_insert(reason);
                receiver.wake.notify_one();
            })?;
        let mut killed = false;
        let mut stopping = None;
        let mut sampled = None;
        let mut natural_exit = None;
        let mut missed_memory = SampleFailures::default();
        let mut missed_cpu = SampleFailures::default();
        let mut cpu_watch = CpuWatch::default();
        loop {
            let status = child.try_wait()?;
            let now = Instant::now();
            let exceeded = child.memory_exceeded();
            let mut memory = false;
            let mut timeout = false;
            if status.is_none()
                && sampled.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(20))
            {
                let resident = child.resident();
                memory = limit.is_some() && missed_memory.exceeded(&resident);
                if let Ok(n) = resident {
                    self.resident.store(n, Ordering::Release);
                    memory = limit.is_some_and(|max| n > max);
                }
                if let Some(t) = task_time {
                    let quiet = {
                        let mut s = self.state.lock().unwrap();
                        if s.activity.capturing.is_some_and(|until| now < until) {
                            cpu_watch = CpuWatch::default();
                            None
                        } else {
                            s.ready.then(|| s.activity.quiet())
                        }
                    };
                    if let Some(quiet) = quiet {
                        let at = Instant::now();
                        let cpu = child.cpu_time();
                        let quiet = quiet && !self.state.lock().unwrap().activity.stirred;
                        timeout = missed_cpu.exceeded(&cpu);
                        if let Ok(cpu) = cpu {
                            timeout = cpu_watch.exceeded(at, cpu, quiet, t);
                        }
                    }
                }
                sampled = Some(now);
            }
            let mut s = self.state.lock().unwrap();
            if exceeded || memory {
                s.stop = Some(Exit::Memory);
            }
            if timeout || s.activity.expired(now) {
                s.stop.get_or_insert(Exit::Timeout);
            }
            if let Some(code) = status {
                s.status = child.exit_code(code);
                if s.reader_done
                    || now.duration_since(*natural_exit.get_or_insert(now))
                        >= Duration::from_millis(200)
                {
                    break;
                }
            } else if s.stop.is_some() && !killed {
                s.revoke_cookies();
                if s.disk && s.ready && !s.reader_done && !s.flushed {
                    let started = stopping.get_or_insert_with(|| {
                        if let Some(tx) = &s.sender {
                            let _ = tx.send(Outbound::Stop);
                        }
                        now
                    });
                    if now.duration_since(*started) < Duration::from_secs(10) {
                        drop(
                            self.wake
                                .wait_timeout(s, Duration::from_millis(10))
                                .unwrap(),
                        );
                        continue;
                    }
                    s.storage_error = Some(
                        "The partition writer did not finish before the helper stopped".into(),
                    );
                }
                drop(s);
                child.kill()?;
                killed = true;
                continue;
            }
            let delay = s
                .activity
                .deadline
                .and_then(|at| at.checked_duration_since(now))
                .unwrap_or(Duration::from_millis(10))
                .min(Duration::from_millis(10));
            drop(self.wake.wait_timeout(s, delay).unwrap());
        }
        {
            let mut s = self.state.lock().unwrap();
            s.disconnected = true;
            s.sender.take();
        }
        #[cfg(unix)]
        {
            let _ = socket.shutdown(std::net::Shutdown::Both);
            let _ = reader.join();
            let _ = writer.join();
        }
        #[cfg(windows)]
        {
            let _ = os::join_pipe_thread(reader);
            let _ = os::join_pipe_thread(writer);
        }
        Ok(())
    }

    fn finish(&self, result: io::Result<()>) {
        let mut s = self.state.lock().unwrap();
        #[cfg(feature = "power")]
        s.holds.clear();
        s.sender.take();
        #[cfg(feature = "storages")]
        s.pending.take();
        let reason = s.stop.unwrap_or(Exit::Crashed);
        if s.disk && !s.flushed {
            s.storage_error.get_or_insert_with(|| {
                "The helper exited without confirming the partition flush".into()
            });
        }
        s.exit = Some(reason);
        self.wake.notify_all();
        let frame = s
            .failure
            .take()
            .or_else(|| {
                result
                    .err()
                    .map(|e| format!("The isolate helper could not run: {e}"))
            })
            .map_or(Frame::Exit(reason), Frame::Failed);
        drop(s);
        self.post(Envelope {
            frame,
            charge: Charge::new(&self.budget),
        });
    }
}

#[cfg(feature = "storages")]
impl RemoteStorage for Process {
    fn run(&self, op: StorageOp) -> Result<StorageReply, String> {
        let _one = self.requests.lock().unwrap();
        let mut bytes = vec![STORAGE];
        serde_json::to_writer(&mut bytes, &op).map_err(|e| e.to_string())?;
        if bytes.len() > BYTE_LIMIT {
            return Err("The partition request is too large for the helper".into());
        }
        let mut charge = Charge::new(&self.budget);
        if !charge.add(bytes.len()) {
            return Err("Partition request exceeds the byte budget".into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut s = self.state.lock().unwrap();
            if s.stop.is_some() || !s.ready || s.pending.is_some() {
                return Err("The partition helper is unavailable".into());
            }
            s.sender
                .as_ref()
                .ok_or("The partition helper exited")?
                .send(Outbound::Control(Block {
                    bytes,
                    _charge: charge,
                }))
                .map_err(|_| "The partition helper exited")?;
            s.pending = Some(tx);
        }
        let block = rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Disconnected => {
                    "The partition helper exited before answering"
                }
                mpsc::RecvTimeoutError::Timeout => {
                    "The partition operation timed out and may still finish"
                }
            })?;
        if block.bytes.len() == 1 {
            return Err("Partition reply exceeds the byte budget".into());
        }
        serde_json::from_slice(&block.bytes[1..]).map_err(|e| e.to_string())?
    }
}

impl Backend for Process {
    fn certificate_refused(&self, origin: &str, fingerprint: &str) {
        self.reports
            .certificate_refused(&self.app, self.id, origin, fingerprint);
    }

    fn message_bytes(&self, n: usize, buffers: usize) -> usize {
        // Until acknowledgement the sender must cover both the wire frame and decoded packet.
        let per_buffer = 13 + size_of::<wire::Buffer>() + size_of::<Attachment>();
        (size_of::<Envelope>() + n)
            .saturating_mul(2)
            .saturating_add(64 + buffers * per_buffer)
    }

    fn address_refused(&self, name: &str, address: std::net::SocketAddr) {
        self.reports
            .address_refused(&self.app, self.id, name, address);
    }

    fn start(self: Arc<Self>, grants: Grants) -> Result<(), StartError> {
        let slot = self
            .state
            .lock()
            .unwrap()
            .slot
            .take()
            .expect("reserved process slot");
        let (tx, rx) = mpsc::channel();
        self.state.lock().unwrap().configure(&grants, tx);
        #[cfg(feature = "storages")]
        if grants.storage.folders.is_some() {
            PartitionClaim::attach(self.id, self.clone());
        }
        std::thread::Builder::new()
            .name("sk-isolate-supervisor".into())
            .spawn(move || {
                let result = self.supervise(grants, rx);
                drop(slot);
                self.finish(result);
            })
            .map(|_| ())
            .map_err(|e| StartError::Failed(e.to_string()))
    }
    fn send(&self, to_app: bool, mut envelope: Envelope) -> bool {
        if to_app {
            return false;
        }
        if !envelope.frame.account(&mut envelope.charge) {
            self.terminate(Exit::Memory);
            return false;
        }
        let mut s = self.state.lock().unwrap();
        if s.stop.is_some() {
            return false;
        }
        if starts_task(&envelope.frame) {
            s.activity.queue();
        }
        if let Frame::Heap(id) = envelope.frame {
            s.activity.capture(id, Instant::now());
        }
        let Some(tx) = s.sender.as_ref() else {
            return false;
        };
        if tx.send(Outbound::Frame(envelope)).is_err() {
            drop(s);
            self.peer_exit(Exit::Crashed);
            return false;
        }
        true
    }
    fn terminate(&self, reason: Exit) {
        let mut s = self.state.lock().unwrap();
        s.revoke_cookies();
        s.revoked = true;
        s.stop.get_or_insert(reason);
        self.wake.notify_one();
    }
    fn accepts_inbound(&self) -> bool {
        let s = self.state.lock().unwrap();
        !s.revoked && !matches!(s.stop, Some(Exit::Timeout | Exit::Memory))
    }
    fn revoked(&self) -> bool {
        self.state.lock().unwrap().revoked
    }
    fn exit(&self) -> Option<Exit> {
        let s = self.state.lock().unwrap();
        s.stop.or(s.exit)
    }
    fn storage_error(&self) -> Option<String> {
        self.state.lock().unwrap().storage_error.clone()
    }
    fn wait_for_storage(&self, until: Instant) {
        let (mut s, _) = self
            .wake
            .wait_timeout_while(
                self.state.lock().unwrap(),
                until.saturating_duration_since(Instant::now()),
                |s| s.disk && s.exit.is_none(),
            )
            .unwrap();
        if s.disk && s.exit.is_none() {
            s.storage_error.get_or_insert_with(|| {
                "The partition flush is still pending after the shutdown deadline".into()
            });
        }
    }
    fn finished(&self) -> Option<Exit> {
        self.state.lock().unwrap().exit
    }
    fn exit_code(&self) -> Option<i64> {
        self.state.lock().unwrap().status
    }
    fn resident(&self) -> Option<u64> {
        Some(self.resident.load(Ordering::Acquire))
    }
    unsafe fn encode(
        &self,
        g: G,
        v: u64,
        transfer: &[u64],
        charge: &mut Charge,
    ) -> Result<Serialized, u64> {
        unsafe { clone_value(self, g, v, transfer, charge, wire::Sender::App) }
    }
    unsafe fn decode(&self, g: G, data: Serialized) -> Result<u64, u64> {
        unsafe { serialize::deserialize(g, data) }
    }
}

fn cookie_reply(
    request: &[u8],
    policy: &isolate::network::NetworkPolicy,
    budget: &Arc<Budget>,
) -> io::Result<Block> {
    let invalid = || io::Error::other(wire::Invalid);
    let raw = std::str::from_utf8(request).map_err(|_| invalid())?;
    let (url, fields) = raw
        .split_once('\0')
        .map_or((raw, None), |(url, values)| (url, Some(values)));
    let values = match fields {
        None => None,
        Some(fields) => {
            if fields.len() > 256 * 1024 {
                return Err(invalid());
            }
            let values: Vec<_> = fields
                .split('\0')
                .take(isolate::network::MAX_COOKIE_FIELDS + 1)
                .collect();
            Some(values)
        }
    };
    let value = policy
        .cookie_request(url, values.as_deref())
        .map_err(|_| invalid())?
        .unwrap_or_default();
    let mut charge = Charge::new(budget);
    if !charge.add(1 + value.len() + size_of::<Outbound>()) {
        return Err(io::ErrorKind::OutOfMemory.into());
    }
    let mut bytes = Vec::with_capacity(1 + value.len());
    bytes.push(COOKIE_REPLY);
    bytes.extend_from_slice(value.as_bytes());
    Ok(Block {
        bytes,
        _charge: charge,
    })
}

// One outstanding exchange per helper. Only network threads wait for the pipe reader.
struct GuestCookies {
    replies: Mutex<mpsc::Receiver<Block>>,
    budget: Arc<Budget>,
}

impl GuestCookies {
    fn exchange(&self, url: &str, fields: &[&str]) -> Option<String> {
        let replies = self.replies.lock().unwrap();
        let len = 1 + url.len() + fields.iter().map(|f| f.len() + 1).sum::<usize>();
        let mut charge = Charge::new(&self.budget);
        if !charge.add(len) {
            Guest.terminate(Exit::Memory);
            return None;
        }
        let mut bytes = Vec::with_capacity(len);
        bytes.push(COOKIE);
        bytes.extend_from_slice(url.as_bytes());
        for field in fields {
            if !field.contains('\0') {
                bytes.push(0);
                bytes.extend_from_slice(field.as_bytes());
            }
        }
        if !Guest.write(&bytes) {
            std::process::exit(1);
        }
        let reply = replies.recv().ok()?;
        (reply.bytes.len() > 1).then(|| String::from_utf8_lossy(&reply.bytes[1..]).into_owned())
    }
}

impl isolate::network::NetworkCookies for GuestCookies {
    fn header(&self, url: &str) -> Option<String> {
        self.exchange(url, &[])
    }
    fn store(&self, url: &str, values: &[&str], _: &isolate::network::NetworkPolicy) {
        self.exchange(url, values);
    }
}

#[cfg(feature = "storages")]
static GUEST_DISK: OnceLock<Arc<crate::embed::Disk>> = OnceLock::new();

static STOPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn flush_guest() {
    STOPPING.store(true, Ordering::Release);
    #[cfg(feature = "storages")]
    if let Some(disk) = GUEST_DISK.get() {
        static FLUSH: OnceLock<()> = OnceLock::new();
        FLUSH.get_or_init(|| {
            if let Err(why) = disk.close_helper() {
                let mut frame = vec![STORAGE_FAILED];
                frame.extend_from_slice(why.as_bytes());
                Guest.write(&frame);
            }
            Guest.write(&[FLUSHED]);
        });
    }
}

struct Guest;
impl Guest {
    fn write(&self, data: &[u8]) -> bool {
        wire::write_frame(&mut io::stdout().lock(), data).is_ok()
    }
}
impl Backend for Guest {
    fn address_refused(&self, name: &str, address: std::net::SocketAddr) {
        let mut bytes = vec![ADDRESS];
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(address.to_string().as_bytes());
        if bytes.len() <= MAX_ADDRESS {
            self.write(&bytes);
        }
    }
    fn certificate_refused(&self, origin: &str, fingerprint: &str) {
        if origin.len() + FINGERPRINT_END <= MAX_CERTIFICATE {
            let mut bytes = Vec::with_capacity(FINGERPRINT_END + origin.len());
            bytes.push(CERTIFICATE);
            bytes.extend_from_slice(fingerprint.as_bytes());
            bytes.extend_from_slice(origin.as_bytes());
            self.write(&bytes);
        }
    }

    fn running(&self, active: bool) {
        if !self.write(&[if active { ACTIVE } else { IDLE }]) {
            std::process::exit(1);
        }
    }
    fn start(self: Arc<Self>, _: Grants) -> Result<(), StartError> {
        unreachable!()
    }
    fn send(&self, to_app: bool, mut env: Envelope) -> bool {
        if !to_app {
            return false;
        }
        if let Frame::Settled(id, Answer::Module(_, names)) = &env.frame
            && (names.len() > wire::MAX_EXPORTS
                || names.iter().map(String::len).sum::<usize>() > wire::MAX_EXPORT_BYTES)
        {
            env.frame=Frame::Settled(*id,Answer::ModuleError("Too many module exports or export-name bytes for a process isolate; split the module".into()));
        }
        if !env.frame.account(&mut env.charge) {
            self.terminate(Exit::Memory);
        }
        encode(&env.frame).is_ok_and(|bytes| self.write(&bytes))
    }
    fn terminate(&self, why: Exit) {
        flush_guest();
        if let Ok(bytes) = encode(&Frame::Exit(why)) {
            self.write(&bytes);
        }
        std::process::exit(0);
    }
    fn exit(&self) -> Option<Exit> {
        None
    }
    unsafe fn encode(
        &self,
        g: G,
        v: u64,
        transfer: &[u64],
        charge: &mut Charge,
    ) -> Result<Serialized, u64> {
        unsafe { clone_value(self, g, v, transfer, charge, wire::Sender::Helper) }
    }
    unsafe fn decode(&self, g: G, data: Serialized) -> Result<u64, u64> {
        unsafe { serialize::deserialize(g, data) }
    }
}

/// The helper's isolate runs until the process exits, which is how it ends.
struct Hold(Arc<Budget>);
impl isolate::ByteBudget for Hold {
    fn held_bytes(&self) -> usize {
        self.0.held()
    }
    fn free_bytes(&self) -> usize {
        self.0.free()
    }
    fn reserve(&self, bytes: usize) -> bool {
        if self.0.reserve(bytes) {
            return true;
        }
        Guest.terminate(Exit::Memory);
        false
    }
    fn try_reserve(&self, bytes: usize) -> bool {
        self.0.reserve(bytes)
    }
    fn release(&self, bytes: usize) {
        self.0.release(bytes);
    }
}
impl crate::permissions::Owner for Hold {
    fn alive(&self) -> bool {
        !STOPPING.load(Ordering::Acquire)
    }
    fn reserve(&self, bytes: usize) -> bool {
        isolate::ByteBudget::reserve(self, bytes)
    }
    fn try_reserve(&self, bytes: usize) -> bool {
        sk_runtime::redjs::webapi::isolate::ByteBudget::try_reserve(self, bytes)
    }
    fn release(&self, bytes: usize) {
        self.0.release(bytes);
    }
}

pub(crate) fn helper() -> io::Result<()> {
    #[cfg(feature = "power")]
    HELPER.store(true, Ordering::Release);
    let budget = Arc::new(Budget::default());
    let first = read(&mut io::stdin().lock(), &budget)?;
    let (id, mut grants, crash): (u64, Grants, Option<crate::crash_report::Details>) =
        serde_json::from_slice(&first.bytes)?;
    drop(first);
    crate::crash_report::start_in_helper(crash);
    #[cfg(feature = "fs-policy")]
    if let Some(app) = grants.fs.authority.take()
        && !app.adopt()
    {
        return Err(io::Error::other(
            "The helper could not take the app's folders",
        ));
    }
    // SAFETY: helper mode precedes all host initialization and creates the first VM below.
    if unsafe {
        redjs::ffi::redjs_init(if grants.jit {
            std::ptr::null()
        } else {
            c"useJIT=false".as_ptr()
        })
    } != 0
    {
        return Err(io::Error::other(
            "The helper could not configure JavaScriptCore",
        ));
    }
    let deadline = grants.task_time.is_some();
    // Keep the native budget, runtime and streaming writer outside the JS heap.
    #[cfg(feature = "storages")]
    let heap = grants
        .memory
        .filter(|_| grants.storage.quotas.local.is_some())
        .map(|n| {
            n.saturating_sub(BYTE_LIMIT as u64 + (48 << 20))
                .max(4 << 20)
                .min(n)
        });
    #[cfg(not(feature = "storages"))]
    let heap = None;
    grants.memory = heap;
    let c = module_loader::context(Rc::new(super::Loader(id))).map_err(io::Error::other)?;
    let g = c.raw();
    // SAFETY: this thread owns the fresh source VM until process exit.
    let termination = unsafe { agent::prepare(g) };
    let waker = web::set_own_loop(c.id());
    let guest = Arc::new(Guest);
    let (reply_tx, replies) = mpsc::sync_channel(1);
    let jar: Option<Arc<dyn isolate::network::NetworkCookies>> = if grants.net.cookies {
        if !budget.reserve(redjs::webapi::cookies::PRIVATE_JAR_BYTES) {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        Some(Arc::new(GuestCookies {
            replies: Mutex::new(replies),
            budget: budget.clone(),
        }))
    } else {
        None
    };
    grants.net.compile(jar).map_err(io::Error::other)?;
    #[cfg(feature = "storages")]
    let storage = grants.storage.folders.take().map(|folders| {
        let disk = Arc::new(crate::embed::Disk::new(folders, Default::default()));
        let _ = GUEST_DISK.set(disk.clone());
        grants.storage.disk = Some(disk.clone());
        (disk, grants.storage.quotas)
    });
    let _endpoint = Endpoint::plugin(
        &c,
        id,
        guest.clone(),
        Arc::new(Hold(budget.clone())),
        budget.clone(),
        &mut grants,
    )
    .map_err(io::Error::other)?;
    web::set_thread_pump_budget_us(Some(0));
    let target = c.id();
    std::thread::Builder::new()
        .name("sk-isolate-input".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            loop {
                let block = match read(&mut input, &budget) {
                    Ok(block) => block,
                    Err(e) if e.kind() == io::ErrorKind::OutOfMemory => {
                        Guest.terminate(Exit::Memory);
                        return;
                    }
                    Err(_) => break,
                };
                if block.bytes == [STOP] {
                    termination.terminate();
                    web::wake(target);
                    flush_guest();
                    std::process::exit(0);
                }
                #[cfg(feature = "storages")]
                if block.bytes.first() == Some(&STORAGE) {
                    let Some((disk, quotas)) = &storage else {
                        break;
                    };
                    let reply = if block.bytes.len() == 1 {
                        Err("Partition request exceeds the helper byte budget".into())
                    } else {
                        let Ok(op) = serde_json::from_slice(&block.bytes[1..]) else {
                            break;
                        };
                        disk.run(op, *quotas)
                    };
                    let mut bytes = vec![STORAGE_REPLY];
                    if serde_json::to_writer(&mut bytes, &reply).is_err()
                        || bytes.len() > BYTE_LIMIT
                    {
                        bytes.truncate(1);
                        let _ = serde_json::to_writer(
                            &mut bytes,
                            &Err::<StorageReply, _>(
                                "The partition reply is too large for the pipe",
                            ),
                        );
                    }
                    if !Guest.write(&bytes) {
                        break;
                    }
                    continue;
                }
                #[cfg(all(feature = "power", target_os = "linux"))]
                if block.bytes.first() == Some(&HOST_DISPLAY) {
                    let Ok((id, held)) = serde_json::from_slice::<(u64, bool)>(&block.bytes[1..])
                    else {
                        break;
                    };
                    let report = held.then(|| Report(id));
                    let mut pending = DISPLAY_REPLY.lock().unwrap();
                    if pending
                        .as_ref()
                        .is_some_and(|(expected, _)| *expected == id)
                    {
                        let (_, tx) = pending.take().unwrap();
                        let _ = tx.try_send(report);
                    }
                    continue;
                }
                if block.bytes.first() == Some(&COOKIE_REPLY) {
                    if reply_tx.try_send(block).is_err() {
                        break;
                    }
                    continue;
                }
                let Envelope { frame, charge } =
                    match decode(&block.bytes, wire::Sender::App, &budget) {
                        Ok(env) => env,
                        Err(e) if e.kind() == io::ErrorKind::OutOfMemory => {
                            Guest.terminate(Exit::Memory);
                            return;
                        }
                        Err(_) => break,
                    };
                drop(block);
                if !messaging::run_on(target, move |g| {
                    if deadline && starts_task(&frame) && !Guest.write(&[STARTED]) {
                        std::process::exit(1);
                    }
                    super::deliver(g, id, Envelope { frame, charge });
                    if !Guest.write(&[DELIVERED]) {
                        std::process::exit(1);
                    }
                }) {
                    break;
                }
            }
            std::process::exit(1);
        })?;
    wire::write_frame(&mut io::stdout().lock(), &encode(&Frame::Ready)?)?;
    // SAFETY: the VM remains on this thread. EOF and termination exit even when JS is busy.
    unsafe {
        agent::run_loop(
            g,
            &waker,
            1000.,
            || false,
            |active| {
                if deadline {
                    guest.running(active)
                }
            },
        );
        if agent::exceeded_heap_limit(g) {
            Guest.terminate(Exit::Memory);
        }
    }
    flush_guest();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "power")]
    #[test]
    fn helper_exit_discards_live_power_reports() {
        use sk_desktop::power::{holds, Owner};
        let p = Process::reserve(74, ContextId(0), Arc::new(Budget::default())).unwrap();
        let mut grants = Grants::default();
        let frame = || {
            let mut bytes = vec![AWAKE];
            serde_json::to_writer(&mut bytes, &(5, Some((false, "helper export", "portal"))))
                .unwrap();
            Block {
                bytes,
                _charge: Charge::new(&p.budget),
            }
        };
        assert!(p.update_hold(frame(), &grants).is_err());
        grants.modules.push("skathi:power".into());
        p.update_hold(frame(), &grants).unwrap();
        let listed = || {
            holds()
                .iter()
                .any(|h| h.owner == Owner::Isolate(74) && h.reason == "helper export")
        };
        assert!(listed());
        p.finish(Err(io::ErrorKind::BrokenPipe.into()));
        assert!(!listed());
    }

    #[test]
    fn unconfirmed_disk_exits_report_failure_even_after_a_memory_stop() {
        let p = Process::reserve(1, ContextId(0), Arc::new(Budget::default())).unwrap();
        {
            let mut s = p.state.lock().unwrap();
            s.disk = true;
            s.ready = true;
            s.stop = Some(Exit::Memory);
        }
        p.finish(Ok(()));
        assert_eq!(p.finished(), Some(Exit::Memory));
        assert!(p.storage_error().is_some());
    }

    #[test]
    fn startup_distinguishes_invalid_frames_from_pipe_failures() {
        let header = [255; 5];
        let invalid = wire::read_length(&mut header.as_slice()).unwrap_err();
        assert!(invalid_protocol(&invalid));
        assert!(invalid_protocol(&io::ErrorKind::InvalidData.into()));
        for kind in [
            io::ErrorKind::UnexpectedEof,
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::PermissionDenied,
        ] {
            assert!(!invalid_protocol(&kind.into()));
        }
    }

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn silent_helper_times_out_even_without_a_task_limit() {
        let mut s = State::default();
        s.configure(&Grants::default(), mpsc::channel().0);
        assert!(!s.activity.expired(Instant::now() + Duration::from_secs(30)));
        let later = Instant::now() + Duration::from_secs(180);
        assert!(s.activity.expired(later));
        s.activity.idle(Instant::now());
        assert!(!s.activity.expired(later));
    }

    #[test]
    fn a_cookie_frame_without_a_grant_or_before_ready_ends_the_reader() {
        let mut frame = vec![COOKIE];
        frame.extend_from_slice(b"https://example.test/\0sid=1");
        let mut pipe = Vec::new();
        wire::write_frame(&mut pipe, &frame).unwrap();
        for ready in [true, false] {
            let jar = Arc::new(redjs::webapi::cookies::CookieJar::new(None));
            let mut grants = Grants::default();
            grants.net.fetch = Some(vec!["https://example.test/*".into()]);
            grants.net.cookies = !ready;
            grants
                .net
                .compile(if ready { None } else { Some(jar.clone()) })
                .unwrap();
            let process = Process::reserve(1, ContextId(0), Arc::default()).unwrap();
            let (tx, rx) = mpsc::channel();
            {
                let mut s = process.state.lock().unwrap();
                s.ready = ready;
                s.configure(&grants, tx);
            }
            let error = process
                .listen(pipe.as_slice(), &Mutex::default(), &grants)
                .unwrap_err();
            assert!(error.get_ref().is_some_and(|e| e.is::<wire::Invalid>()));
            assert!(rx.try_recv().is_err());
            assert!(jar.get(None).is_empty());
        }
    }

    #[test]
    fn cookie_pipe_rechecks_both_grants() {
        let jar = Arc::new(redjs::webapi::cookies::CookieJar::new(None));
        let mut net = NetGrant {
            fetch: Some(vec!["https://example.test/ok/*".into()]),
            websocket: Some(vec!["wss://example.test/socket".into()]),
            cookies: true,
            ..NetGrant::default()
        };
        net.compile(Some(jar.clone())).unwrap();
        let mut state = State {
            ready: true,
            cookie_policy: net.policy,
            ..State::default()
        };
        let policy = state.cookie_access().unwrap();
        let budget = Arc::new(Budget::default());
        let reply = |request: &[u8]| cookie_reply(request, &policy, &budget);
        assert!(reply(b"https://example.test/no\0bad=1; Path=/").is_err());
        assert!(reply(b"wss://example.test/ok/x").is_err());
        assert!(reply(b"https://example.test/socket").is_err());
        assert!(jar.get(None).is_empty());
        reply(b"https://example.test/ok/login\0sid=1; Path=/\0b=2; Path=/").unwrap();
        assert_eq!(
            &reply(b"wss://example.test/socket").unwrap().bytes[1..],
            b"sid=1; b=2"
        );
        assert!(reply(b"https://example.test/no").is_err());
        let oversized = format!(
            "https://example.test/ok/x{}",
            "\0x=1".repeat(isolate::network::MAX_COOKIE_FIELDS + 1)
        );
        assert!(reply(oversized.as_bytes()).is_err());
        state.revoke_cookies();
        jar.clear();
        assert!(reply(b"https://example.test/ok/x\0late=1").is_err());
        assert!(jar.get(None).is_empty());
    }

    #[test]
    fn cpu_while_reported_idle_is_capped_and_task_cpu_is_not() {
        let start = Instant::now();
        let mut busy = CpuWatch::default();
        assert!(!busy.exceeded(start, ms(0), true, ms(100)));
        for n in 1..=20 {
            assert!(!busy.exceeded(start + ms(20 * n), ms(20 * n), false, ms(100)));
        }
        let mut lying = CpuWatch::default();
        assert!(!lying.exceeded(start, ms(0), true, ms(100)));
        assert!(!lying.exceeded(start + ms(20), ms(80), true, ms(100)));
        assert!(!lying.exceeded(start + ms(500), ms(81), true, ms(100)));
        let spun = (1..=6)
            .any(|n| lying.exceeded(start + ms(500 + 20 * n), ms(81 + 20 * n), true, ms(100)));
        assert!(spun);
    }

    #[test]
    fn queued_requests_wait_only_while_the_helper_reports_idle() {
        let start = Instant::now();
        let mut a = Activity {
            limit: Some(ms(100)),
            ..Activity::default()
        };
        a.idle(start);
        for _ in 0..3 {
            a.queue();
        }
        for _ in 0..3 {
            a.written(start + ms(1));
        }
        a.active(start + ms(2));
        assert!(a.started(start + ms(2)));
        for n in 0..4u64 {
            let at = start + ms(2 + 90 * n);
            assert!(!a.expired(at + ms(89)));
            a.active(at + ms(89));
        }
        a.idle(start + ms(400));
        assert!(a.started(start + ms(401)));
        assert!(!a.expired(start + ms(500)));
        assert!(a.expired(start + ms(502)));
        let mut silent = Activity {
            limit: Some(ms(100)),
            ..Activity::default()
        };
        silent.active(start);
        assert!(silent.expired(start + ms(100)));
    }

    #[test]
    fn only_the_last_snapshots_own_answer_ends_its_grace() {
        let start = Instant::now();
        let mut a = Activity {
            limit: Some(ms(100)),
            ..Activity::default()
        };
        a.active(start);
        a.capture(7, start);
        a.capture(8, start);
        a.settled(3, start + ms(50));
        a.settled(7, start + ms(60));
        assert!(!a.expired(start + ms(500)));
        a.settled(8, start + ms(500));
        assert!(!a.expired(start + ms(599)));
        assert!(a.expired(start + ms(600)));

        a.capture(9, start);
        assert!(a.expired(start + CAPTURE_TIME));
    }

    #[test]
    fn a_start_report_before_the_write_is_recorded_keeps_later_requests_unstarted() {
        let start = Instant::now();
        let mut a = Activity {
            limit: Some(ms(100)),
            ..Activity::default()
        };
        a.idle(start);
        a.queue();
        a.queue();
        assert!(a.started(start));
        a.written(start);
        assert_eq!(a.front_start(), None);
        a.written(start + ms(5));
        assert!(!a.expired(start + ms(104)));
        assert!(a.expired(start + ms(105)));
        assert!(a.started(start + ms(110)));
        assert!(!a.started(start + ms(110)));
    }

    #[cfg(feature = "storages")]
    #[test]
    fn storage_request_fits_the_original_string_budget() {
        let value = "é漢😀\n".repeat(8192);
        let mut original = vec![STORAGE];
        serde_json::to_writer(&mut original, &serde_json::json!({"Set":["k",value]})).unwrap();
        let budget = Arc::new(Budget::default());
        assert!(budget.reserve(BYTE_LIMIT - original.len()));
        let op = StorageOp::Set(
            vec![107].into(),
            value.encode_utf16().collect::<Vec<_>>().into(),
        );
        let mut bytes = vec![STORAGE];
        serde_json::to_writer(&mut bytes, &op).unwrap();
        assert_eq!(bytes, original);
        let mut charge = Charge::new(&budget);
        assert!(charge.add(bytes.len()));
        assert!(!charge.add(1));
        let StorageOp::Set(_, v) = serde_json::from_slice(&bytes[1..]).unwrap() else {
            panic!()
        };
        assert_eq!(v.0.to_string_lossy(), value);

        let reply = Ok::<_, String>(StorageReply::Keys(vec![
            vec![0xd800].into(),
            vec![0xdc00].into(),
        ]));
        let bytes = serde_json::to_vec(&reply).unwrap();
        assert_eq!(bytes, br#"{"Ok":{"Keys":["\ud800","\udc00"]}}"#);
        let Ok(StorageReply::Keys(keys)) =
            serde_json::from_slice::<Result<StorageReply, String>>(&bytes).unwrap()
        else {
            panic!()
        };
        assert_eq!(keys[0].0.units().as_ref(), &[0xd800]);
        assert_eq!(keys[1].0.units().as_ref(), &[0xdc00]);
    }

    #[test]
    fn certificate_control_bypasses_a_full_isolate_budget() {
        let budget = Arc::new(Budget::default());
        assert!(budget.reserve(BYTE_LIMIT));
        let mut bytes = vec![CERTIFICATE];
        bytes.extend_from_slice("ab".repeat(32).as_bytes());
        bytes.extend_from_slice(b"https://example.test");
        let mut wire_data = Vec::new();
        wire::write_frame(&mut wire_data, &bytes).unwrap();
        let console = encode(&Frame::Console(2, "line".into())).unwrap();
        wire::write_frame(&mut wire_data, &console).unwrap();
        let mut input = wire_data.as_slice();
        let block = read(&mut input, &budget).unwrap();
        assert_eq!(block.bytes, bytes);
        assert_eq!(block._charge.bytes(), 0);
        assert!(
            matches!(read(&mut input, &budget), Err(e) if e.kind() == io::ErrorKind::OutOfMemory)
        );
    }

    #[test]
    fn three_consecutive_failed_samples_end_enforcement() {
        let mut misses = SampleFailures::default();
        let failed = Err::<u64, _>(io::Error::other("measurement unavailable"));
        assert!(!misses.exceeded(&failed));
        assert!(!misses.exceeded(&failed));
        assert!(!misses.exceeded(&Ok(42)));
        assert!(!misses.exceeded(&failed));
        assert!(!misses.exceeded(&failed));
        assert!(misses.exceeded(&failed));
    }
}
