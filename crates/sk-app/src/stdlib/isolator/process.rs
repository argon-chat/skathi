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

const ACTIVE: u8 = 18;
const IDLE: u8 = 19;
const STARTED: u8 = 20;
const DELIVERED: u8 = 21;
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
    if !charge.add(size) {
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
            wire::Sender::Helper => serialize::serialize_isolate_checked(
                g,
                v,
                transfer,
                &mut account,
                &mut |bytes, sizes| wire::validate_clone(bytes, sizes).is_ok(),
            ),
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

struct Block {
    bytes: Vec<u8>,
    _charge: Charge,
}
fn read(input: &mut impl Read, budget: &Arc<Budget>) -> io::Result<Block> {
    let n = wire::read_length(input)?;
    let mut charge = Charge::new(budget);
    if !charge.add(n + size_of::<Envelope>()) {
        return Err(io::Error::from(io::ErrorKind::OutOfMemory));
    }
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes)?;
    Ok(Block {
        bytes,
        _charge: charge,
    })
}

#[derive(Default)]
struct State {
    revoked: bool,
    slot: Option<Slot>,
    sender: Option<mpsc::Sender<Envelope>>,
    stop: Option<Exit>,
    exit: Option<Exit>,
    status: Option<i64>,
    failure: Option<String>,
    deadline: Option<Instant>,
    task_time: Option<Duration>,
    awaiting_start: std::collections::VecDeque<Instant>,
    ready: bool,
    reader_done: bool,
    disconnected: bool,
    deliveries: std::collections::VecDeque<Arc<Allocation>>,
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
    fn exceeded(&mut self, now: Instant, cpu: Duration, limit: Duration) -> bool {
        if let Some((prev, time)) = self.last.replace((now, cpu)) {
            let elapsed = now.duration_since(prev);
            let used = cpu.saturating_sub(time);
            self.busy = self
                .busy
                .saturating_add(used)
                .saturating_sub(elapsed.saturating_sub(used));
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
    app: ContextId,
    budget: Arc<Budget>,
    state: Mutex<State>,
    wake: Condvar,
    resident: AtomicU64,
}

impl Process {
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
            app,
            budget,
            state: Mutex::new(State {
                slot: Some(Slot),
                ..State::default()
            }),
            wake: Condvar::new(),
            resident: AtomicU64::new(0),
        }))
    }
    fn post(&self, envelope: Envelope) -> bool {
        let id = self.id;
        messaging::run_on(self.app, move |g| super::deliver(g, id, envelope))
    }

    fn peer_exit(&self, reason: Exit) {
        self.state.lock().unwrap().stop.get_or_insert(reason);
        self.wake.notify_one();
    }

    fn listen(
        &self,
        mut output: std::fs::File,
        peer: &Mutex<Peer>,
        grants: &Grants,
    ) -> io::Result<()> {
        let mut console = ConsoleRate::default();
        loop {
            if self.state.lock().unwrap().disconnected {
                return Ok(());
            }
            let block = read(&mut output, &self.budget)?;
            let bytes = &block.bytes;
            if bytes.as_slice() == [DELIVERED] {
                self.state
                    .lock()
                    .unwrap()
                    .deliveries
                    .pop_front()
                    .ok_or_else(|| io::Error::other(wire::Invalid))?;
                continue;
            }
            if bytes.as_slice() == [STARTED] {
                let mut s = self.state.lock().unwrap();
                let due = s
                    .awaiting_start
                    .pop_front()
                    .ok_or_else(|| io::Error::other(wire::Invalid))?;
                if Instant::now() >= due {
                    s.stop.get_or_insert(Exit::Timeout);
                }
                self.wake.notify_one();
                continue;
            }
            if matches!(bytes.as_slice(), [ACTIVE] | [IDLE]) {
                let limit = grants
                    .task_time
                    .ok_or_else(|| io::Error::other(wire::Invalid))?;
                let now = Instant::now();
                let mut s = self.state.lock().unwrap();
                if s.deadline.is_some_and(|at| now >= at) {
                    s.stop.get_or_insert(Exit::Timeout);
                } else {
                    s.deadline = if bytes[0] == ACTIVE {
                        s.deadline.or_else(|| now.checked_add(limit))
                    } else {
                        None
                    };
                }
                self.wake.notify_one();
                continue;
            }
            let Envelope { mut frame, charge } = decode(bytes, wire::Sender::Helper, &self.budget)?;
            drop(block);
            peer.lock()
                .unwrap()
                .receive(&frame, &grants.functions, grants.resolve)
                .map_err(io::Error::other)?;
            match frame {
                Frame::Ready => self.state.lock().unwrap().ready = true,
                Frame::Failed(message) => {
                    self.state.lock().unwrap().failure = Some(message);
                    self.terminate(Exit::Crashed);
                    return Ok(());
                }
                Frame::Exit(why) => {
                    self.peer_exit(why);
                    return Ok(());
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

    fn supervise(self: &Arc<Self>, grants: Grants, rx: mpsc::Receiver<Envelope>) -> io::Result<()> {
        let os::Spawned {
            mut child,
            mut input,
            output,
        } = os::spawn(grants.memory)?;
        let config = serde_json::to_vec(&(self.id, &grants))?;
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
                        let block = encode_for_pipe(&env.frame, &sender.budget)?;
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
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    if error.kind() == io::ErrorKind::OutOfMemory {
                        sender.terminate(Exit::Memory);
                    } else {
                        sender.peer_exit(Exit::Crashed);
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
                let reason = match receiver.listen(output, &peer, &grants) {
                    Err(e) if e.kind() == io::ErrorKind::OutOfMemory => Exit::Memory,
                    _ => Exit::Crashed,
                };
                let mut s = receiver.state.lock().unwrap();
                s.reader_done = true;
                s.stop.get_or_insert(reason);
                receiver.wake.notify_one();
            })?;
        let mut killed = false;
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
                if let Some(t) = task_time
                    && self.state.lock().unwrap().ready
                {
                    let cpu = child.cpu_time();
                    timeout = missed_cpu.exceeded(&cpu);
                    if let Ok(cpu) = cpu {
                        timeout = cpu_watch.exceeded(now, cpu, t);
                    }
                }
                sampled = Some(now);
            }
            let mut s = self.state.lock().unwrap();
            if exceeded || memory {
                s.stop = Some(Exit::Memory);
            }
            if timeout
                || s.awaiting_start.front().is_some_and(|at| now >= *at)
                || s.deadline.is_some_and(|at| now >= at)
            {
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
                drop(s);
                child.kill()?;
                killed = true;
                continue;
            }
            let delay = s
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
        s.sender.take();
        let reason = s.stop.unwrap_or(Exit::Crashed);
        s.exit = Some(reason);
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

impl Backend for Process {
    fn start(self: Arc<Self>, grants: Grants) -> Result<(), String> {
        let slot = self
            .state
            .lock()
            .unwrap()
            .slot
            .take()
            .expect("reserved process slot");
        let (tx, rx) = mpsc::channel();
        self.state.lock().unwrap().task_time = grants.task_time;
        self.state.lock().unwrap().sender = Some(tx);
        std::thread::Builder::new()
            .name("sk-isolate-supervisor".into())
            .spawn(move || {
                let result = self.supervise(grants, rx);
                drop(slot);
                self.finish(result);
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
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
        if starts_task(&envelope.frame)
            && let Some(at) = s.task_time.and_then(|t| Instant::now().checked_add(t))
        {
            if s.awaiting_start.len() >= sk_isolate::PENDING_LIMIT {
                drop(s);
                self.terminate(Exit::Memory);
                return false;
            }
            s.awaiting_start.push_back(at);
            self.wake.notify_one();
        }
        let Some(tx) = s.sender.as_ref() else {
            return false;
        };
        if tx.send(envelope).is_err() {
            drop(s);
            self.peer_exit(Exit::Crashed);
            return false;
        }
        true
    }
    fn terminate(&self, reason: Exit) {
        let mut s = self.state.lock().unwrap();
        s.revoked = true;
        s.stop.get_or_insert(reason);
        self.wake.notify_one();
    }
    fn accepts_inbound(&self) -> bool {
        !self.state.lock().unwrap().revoked
    }
    fn exit(&self) -> Option<Exit> {
        let s = self.state.lock().unwrap();
        s.stop.or(s.exit)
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

struct Guest;
impl Guest {
    fn write(&self, data: &[u8]) -> bool {
        wire::write_frame(&mut io::stdout().lock(), data).is_ok()
    }
}
impl Backend for Guest {
    fn running(&self, active: bool) {
        if !self.write(&[if active { ACTIVE } else { IDLE }]) {
            std::process::exit(1);
        }
    }
    fn start(self: Arc<Self>, _: Grants) -> Result<(), String> {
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

pub(crate) fn helper() -> io::Result<()> {
    let budget = Arc::new(Budget::default());
    let first = read(&mut io::stdin().lock(), &budget)?;
    let (id, mut grants): (u64, Grants) = serde_json::from_slice(&first.bytes)?;
    drop(first);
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
    grants.memory = None;
    let c = module_loader::context(Rc::new(super::Loader(id))).map_err(io::Error::other)?;
    let g = c.raw();
    // SAFETY: this thread owns the fresh source VM until process exit.
    unsafe { agent::prepare(g) };
    let waker = web::set_own_loop(c.id());
    let guest = Arc::new(Guest);
    let _endpoint = Endpoint::plugin(&c, id, guest.clone(), budget.clone(), &grants)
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
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_sampling_tracks_parallel_work_and_idle_waits() {
        let mut watch = CpuWatch::default();
        let start = Instant::now();
        let ms = Duration::from_millis;
        assert!(!watch.exceeded(start, ms(20), ms(100)));
        assert!(!watch.exceeded(start + ms(500), ms(21), ms(100)));
        assert!(!watch.exceeded(start + ms(520), ms(80), ms(100)));
        assert!(watch.exceeded(start + ms(540), ms(140), ms(100)));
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
