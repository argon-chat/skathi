//! One open device. A thread of its own claims and releases interfaces, sends control transfers
//! one after another and watches for the unplug; each endpoint of a claimed interface has a
//! thread for its transfers ([`crate::pipe`]).

use std::collections::{BTreeMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::task::Context;
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

use nusb::hotplug::HotplugEvent;
use nusb::transfer::{
    Bulk, ControlIn, ControlOut, ControlType, In, Interrupt, Out, Recipient as UsbRecipient,
    TransferError,
};
use nusb::MaybeFuture;

use crate::control::{route, Held, Recipient, RequestType, Setup};
use crate::info::{address, Alternate, Configuration, Direction, Interface, Kind};
use crate::pipe::{self, Lane, Op as Transfer, Status, MOST};
use crate::{park, Code, DeviceInfo, Error, Result};

pub type Reply<T> = Box<dyn FnOnce(Result<T>) + Send>;
/// Picks the device to open among every device [`crate::list`] gives.
pub type Choose = Box<dyn FnOnce(&[DeviceInfo]) -> Result<DeviceInfo> + Send>;

/// How long an open waits for this process's own open of the same device to finish closing.
const RELEASE_WAIT: Duration = Duration::from_secs(2);
/// A control transfer without a timeout still ends after this.
const CONTROL_MOST: Duration = Duration::from_secs(24 * 3600);
/// How long reading a HID interface's report descriptor may take.
const DESCRIPTOR_WAIT: Duration = Duration::from_secs(2);
/// How often a device is looked for in the system's list when the hotplug watch is not there.
const PRESENCE_POLL: Duration = Duration::from_millis(500);
/// How long an aborted control transfer may hold back the next one.
const ABANDONED_WAIT: Duration = Duration::from_secs(5);

/// What a transfer is known by to [`Device::abort`], and how long it may take once it starts.
#[derive(Clone, Copy, Debug)]
pub struct Call {
    pub id: u64,
    pub timeout: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Open,
    Closing,
    Closed,
    Gone,
}

enum Op {
    Claim {
        number: u8,
        detach: bool,
        done: Reply<()>,
    },
    Release {
        number: u8,
        done: Reply<()>,
    },
    Alternate {
        number: u8,
        setting: u8,
        done: Reply<()>,
    },
    ControlIn {
        setup: Setup,
        length: u16,
        call: Call,
        done: Reply<Vec<u8>>,
    },
    ControlOut {
        setup: Setup,
        data: Vec<u8>,
        call: Call,
        done: Reply<()>,
    },
    Reset {
        done: Reply<()>,
    },
}

impl Op {
    fn fail(self, e: Error) {
        match self {
            Op::ControlIn { done, .. } => done(Err(e)),
            Op::Claim { done, .. }
            | Op::Release { done, .. }
            | Op::Alternate { done, .. }
            | Op::ControlOut { done, .. }
            | Op::Reset { done } => done(Err(e)),
        }
    }

    fn id(&self) -> Option<u64> {
        match self {
            Op::ControlIn { call, .. } | Op::ControlOut { call, .. } => Some(call.id),
            _ => None,
        }
    }
}

struct Worker {
    lane: Arc<Lane>,
    kind: Kind,
    thread: JoinHandle<()>,
}

struct Claimed {
    interface: nusb::Interface,
    setting: u8,
    /// By endpoint address.
    workers: BTreeMap<u8, Worker>,
    /// Linux: the kernel's driver was taken off it, and goes back when it is let go.
    detached: bool,
}

struct Inner {
    state: State,
    ops: VecDeque<Op>,
    claimed: BTreeMap<u8, Claimed>,
    /// The control transfer under way, and whether it was aborted.
    control: Option<(u64, bool)>,
    closers: Vec<Reply<()>>,
    /// The device's threads have ended and it is let go: a close answers at once.
    released: bool,
}

type Locked = Mutex<Inner>;

fn lock(s: &Locked) -> MutexGuard<'_, Inner> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Devices this process holds, by [`DeviceInfo::id`]: a device being closed still holds it.
static CLAIMS: Mutex<Vec<(String, Weak<Locked>)>> = Mutex::new(Vec::new());
static RELEASED: Condvar = Condvar::new();

struct Claim(String);

impl Claim {
    fn take(key: String, holder: &Arc<Locked>) -> Result<Claim> {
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
    status: Arc<Locked>,
    thread: OnceLock<Thread>,
    id: nusb::DeviceId,
    configuration: Option<Configuration>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        lock(&self.status)
    }

    fn state(&self) -> State {
        self.lock().state
    }

    fn wake(&self) {
        if let Some(t) = self.thread.get() {
            t.unpark();
        }
    }

    /// The device was found unplugged.
    fn lose(&self) {
        {
            let mut inner = self.lock();
            if inner.state != State::Open {
                return;
            }
            inner.state = State::Gone;
        }
        self.wake();
    }

    /// What [`pipe::judge`] asks of the device behind `interface`, handed to `f`.
    fn with_presence<R>(
        &self,
        interface: &nusb::Interface,
        f: impl FnOnce(&pipe::Presence) -> R,
    ) -> R {
        f(&pipe::Presence {
            gone: &|| self.state() == State::Gone,
            listed: &|| crate::list::present(self.id),
            answers: &|| answers(interface),
            lose: &|| self.lose(),
        })
    }

    /// A transfer that failed on its own; see [`pipe::judge`].
    fn failure(&self, s: Status, out: bool, interface: &nusb::Interface, addr: u8) -> Error {
        self.with_presence(interface, |p| {
            pipe::judge(s, out, p, &|| halted(interface, addr), pipe::FAULT_WAIT)
        })
    }

    /// `e`, or the device gone if it stops answering; see [`pipe::unless_silent`].
    fn unless_silent(&self, e: Error, interface: &nusb::Interface) -> Error {
        self.with_presence(interface, |p| pipe::unless_silent(e, p, pipe::FAULT_WAIT))
    }
}

fn refusal(state: State) -> Error {
    if state == State::Gone {
        Error::gone()
    } else {
        Error::closed()
    }
}

/// An open device. Dropping it closes the device.
pub struct Device {
    shared: Arc<Shared>,
}

pub struct Opened {
    pub device: Device,
    pub info: DeviceInfo,
    pub configurations: Vec<Configuration>,
    /// The configuration value the device is in; `None` for one not configured.
    pub active: Option<u8>,
}

fn open_error(e: &nusb::Error, d: &DeviceInfo) -> Error {
    let mut error = Error::usb(e, "opening the device");
    if error.code == Code::Denied {
        error.detail = if cfg!(target_os = "linux") {
            format!(
                "the system does not let this user open the device; add a udev rule such as SUBSYSTEM==\"usb\", ATTR{{idVendor}}==\"{:04x}\", ATTR{{idProduct}}==\"{:04x}\", TAG+=\"uaccess\" to a file that sorts before 73, such as /etc/udev/rules.d/70-my-device.rules, then run udevadm control --reload and udevadm trigger",
                d.vendor_id, d.product_id
            )
        } else {
            "the system does not let this user open the device".into()
        };
    }
    error
}

/// The serial number the open device reports, trimmed as [`crate::list`] trims it.
fn serial_of(device: &nusb::Device) -> Option<String> {
    const WAIT: Duration = Duration::from_secs(1);
    const US_ENGLISH: u16 = 0x0409;
    let index = device.device_descriptor().serial_number_string_index()?;
    let read = |language| {
        device
            .get_string_descriptor(index, language, WAIT)
            .wait()
            .ok()
    };
    let serial = read(US_ENGLISH).or_else(|| {
        let language = device
            .get_string_descriptor_supported_languages(WAIT)
            .wait()
            .ok()?
            .next()?;
        read(language)
    })?;
    Some(serial.trim().to_string()).filter(|s| !s.is_empty())
}

/// Whether the device answers a standard GET_STATUS.
fn answers(interface: &nusb::Interface) -> bool {
    interface
        .control_in(
            ControlIn {
                control_type: ControlType::Standard,
                recipient: UsbRecipient::Device,
                request: 0x00,
                value: 0,
                index: 0,
                length: 2,
            },
            Duration::from_millis(200),
        )
        .wait()
        .is_ok()
}

/// The halt bit of endpoint `addr`, from a standard GET_STATUS.
fn halted(interface: &nusb::Interface, addr: u8) -> Option<bool> {
    let status = interface
        .control_in(
            ControlIn {
                control_type: ControlType::Standard,
                recipient: UsbRecipient::Endpoint,
                request: 0x00,
                value: 0,
                index: u16::from(addr),
                length: 2,
            },
            Duration::from_secs(1),
        )
        .wait()
        .ok()?;
    Some(status.first()? & 1 != 0)
}

/// Windows reports a serial number in capitals, whatever the device says.
fn same_serial(has: &str, want: &str) -> bool {
    if cfg!(windows) {
        has.eq_ignore_ascii_case(want)
    } else {
        has == want
    }
}

/// Opens the device `choose` picks on a thread of its own. `gone` is called if the device is
/// unplugged or reset; it is dropped when the device's thread ends, whether it was called or
/// not, and before a close answers.
pub fn open(choose: Choose, gone: Box<dyn FnOnce() + Send>, done: Reply<Opened>) -> Result<()> {
    std::thread::Builder::new()
        .name("skathi-usb".into())
        .spawn(move || run(choose, gone, done))
        .map(drop)
        .map_err(|e| Error::new(Code::System, format!("starting the device's thread: {e}")))
}

fn run(choose: Choose, gone: Box<dyn FnOnce() + Send>, done: Reply<Opened>) {
    let status = Arc::new(Mutex::new(Inner {
        state: State::Open,
        ops: VecDeque::new(),
        claimed: BTreeMap::new(),
        control: None,
        closers: Vec::new(),
        released: false,
    }));
    let opening = catch_unwind(AssertUnwindSafe(|| {
        let all = crate::list::listed()?;
        let infos: Vec<DeviceInfo> = all.iter().map(|(d, _)| d.clone()).collect();
        let info = choose(&infos)?;
        let Some((_, system)) = all.into_iter().find(|(d, _)| d.id == info.id) else {
            return Err(Error::new(
                Code::NotFound,
                "the device is no longer there; list the devices again",
            ));
        };
        let claim = Claim::take(info.id.clone(), &status)?;
        let device = system.open().wait().map_err(|e| open_error(&e, &info))?;
        let d = device.device_descriptor();
        let serial_ok = info
            .serial_number
            .as_deref()
            .is_none_or(|want| serial_of(&device).is_some_and(|has| same_serial(&has, want)));
        if (d.vendor_id(), d.product_id()) != (info.vendor_id, info.product_id) || !serial_ok {
            return Err(Error::new(
                Code::Forbidden,
                "another device took the place of the one listed; list the devices again",
            ));
        }
        let configurations: Vec<Configuration> = device
            .configurations()
            .map(|c| Configuration::from_descriptor(&c))
            .collect();
        let active = device
            .active_configuration()
            .ok()
            .map(|c| c.configuration_value());
        Ok((info, system, device, claim, configurations, active))
    }));
    let (info, system, device, claim, configurations, active) = match opening {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return done(Err(e)),
        Err(_) => return done(Err(Error::failed())),
    };
    let shared = Arc::new(Shared {
        status,
        thread: OnceLock::new(),
        id: system.id(),
        configuration: active.and_then(|v| configurations.iter().find(|c| c.value == v).cloned()),
    });
    let _ = shared.thread.set(std::thread::current());
    let watch = nusb::watch_devices().ok();
    done(Ok(Opened {
        device: Device {
            shared: shared.clone(),
        },
        info,
        configurations,
        active,
    }));
    let host = Host {
        shared: &shared,
        device: &device,
        system: &system,
    };
    if catch_unwind(AssertUnwindSafe(|| host.serve(watch))).is_err() {
        let mut inner = shared.lock();
        if inner.state == State::Open {
            inner.state = State::Closing;
        }
    }
    let (state, ops) = {
        let mut inner = shared.lock();
        if inner.state == State::Closing {
            inner.state = State::Closed;
        }
        (inner.state, std::mem::take(&mut inner.ops))
    };
    for op in ops {
        op.fail(refusal(state));
    }
    let claimed = std::mem::take(&mut shared.lock().claimed);
    for (number, c) in claimed {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            host.let_go(number, c, refusal(state));
        }));
    }
    drop(device);
    drop(claim);
    if shared.state() == State::Gone {
        gone();
    } else {
        drop(gone);
    }
    let closers = {
        let mut inner = shared.lock();
        inner.released = true;
        std::mem::take(&mut inner.closers)
    };
    for done in closers {
        done(Ok(()));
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

/// What the device's thread works with.
struct Host<'a> {
    shared: &'a Arc<Shared>,
    device: &'a nusb::Device,
    system: &'a nusb::DeviceInfo,
}

impl Host<'_> {
    fn serve(&self, mut watch: Option<nusb::hotplug::HotplugWatch>) {
        let waker = park::waker();
        let mut cx = Context::from_waker(&waker);
        let mut poll_at = Instant::now();
        loop {
            if let Some(w) = watch.as_mut() {
                match park::ready(w, &mut cx) {
                    Some(events) => {
                        if events.iter().any(
                            |e| matches!(e, HotplugEvent::Disconnected(id) if *id == self.shared.id),
                        ) {
                            self.shared.lose();
                        }
                    }
                    None => watch = None,
                }
            }
            if watch.is_none() && Instant::now() >= poll_at {
                if !crate::list::present(self.shared.id) {
                    self.shared.lose();
                }
                poll_at = Instant::now() + PRESENCE_POLL;
            }
            let op = {
                let mut inner = self.shared.lock();
                if inner.state != State::Open {
                    return;
                }
                let op = inner.ops.pop_front();
                if let Some(id) = op.as_ref().and_then(Op::id) {
                    inner.control = Some((id, false));
                }
                op
            };
            match op {
                Some(op) => self.run(op),
                None => std::thread::park_timeout(PRESENCE_POLL),
            }
        }
    }

    fn run(&self, op: Op) {
        match op {
            Op::Claim {
                number,
                detach,
                done,
            } => {
                let a = Answer(Some(done));
                a.send(self.claim(number, detach));
            }
            Op::Release { number, done } => {
                let a = Answer(Some(done));
                let c = self.shared.lock().claimed.remove(&number);
                a.send(match c {
                    Some(c) => {
                        let e = Error::new(
                            Code::Cancelled,
                            "the interface was released before the transfer ended",
                        );
                        self.let_go(number, c, e);
                        Ok(())
                    }
                    None => Ok(()),
                });
            }
            Op::Alternate {
                number,
                setting,
                done,
            } => {
                let a = Answer(Some(done));
                a.send(self.alternate(number, setting));
            }
            Op::ControlIn {
                setup,
                length,
                call,
                done,
            } => {
                self.control(setup, call, false, Answer(Some(done)), |i, timeout| {
                    i.control_in(
                        ControlIn {
                            control_type: control_type(setup.request_type),
                            recipient: recipient(setup.recipient),
                            request: setup.request,
                            value: setup.value,
                            index: setup.index,
                            length,
                        },
                        timeout,
                    )
                });
            }
            Op::ControlOut {
                setup,
                data,
                call,
                done,
            } => {
                self.control(setup, call, true, Answer(Some(done)), |i, timeout| {
                    i.control_out(
                        ControlOut {
                            control_type: control_type(setup.request_type),
                            recipient: recipient(setup.recipient),
                            request: setup.request,
                            value: setup.value,
                            index: setup.index,
                            data: &data,
                        },
                        timeout,
                    )
                });
            }
            Op::Reset { done } => {
                let a = Answer(Some(done));
                let r = self
                    .device
                    .reset()
                    .wait()
                    .map_err(|e| Error::usb(&e, "resetting the device"));
                if r.is_ok() {
                    self.shared.lose();
                }
                a.send(r);
            }
        }
    }

    fn configuration(&self) -> Result<&Configuration> {
        self.shared.configuration.as_ref().ok_or_else(|| {
            Error::new(
                Code::Invalid,
                "the device is not configured, so it has no interfaces to claim",
            )
        })
    }

    fn claim(&self, number: u8, detach: bool) -> Result<()> {
        if self.shared.lock().claimed.contains_key(&number) {
            return Ok(());
        }
        let interface = self.configuration()?.interface(number).ok_or_else(|| {
            Error::new(
                Code::NotFound,
                format!("the device has no interface {number}"),
            )
        })?;
        if interface.is_hub() {
            return Err(Error::new(Code::Forbidden, "a hub's interface never opens"));
        }
        let driver = self.driver(number);
        #[cfg(windows)]
        if !driver
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case("winusb"))
        {
            return Err(Error::new(
                Code::NotSupported,
                format!(
                    "interface {number} is bound to {}, and Windows lets an app reach only interfaces bound to WinUSB; the device's firmware gets WinUSB with an MS OS 2.0 descriptor, and another device with Zadig or an INF file",
                    driver.as_deref().map_or("no driver".to_string(), |d| format!("the driver {d}"))
                ),
            ));
        }
        #[cfg(target_os = "linux")]
        let disks = {
            if interface.is_hid()
                && let Some(d) = crate::linux::report_descriptor(self.system, number)
                && sk_hid::descriptor_blocked(&d)
            {
                return Err(blocked_hid(number));
            }
            if interface.protected().contains(&"mass-storage") {
                crate::linux::hold_disks(self.system, number).map_err(|why| {
                    Error::new(
                        Code::Busy,
                        format!(
                            "a disk of interface {number} cannot be taken from its driver: {why}; unmount and release it first"
                        ),
                    )
                })?
            } else {
                Vec::new()
            }
        };
        let claimed = if detach {
            self.device.detach_and_claim_interface(number).wait()
        } else {
            self.device.claim_interface(number).wait()
        };
        #[cfg(target_os = "linux")]
        drop(disks);
        let claimed = claimed.map_err(|e| claim_error(&e, number, driver.as_deref()))?;
        let detached = cfg!(target_os = "linux") && detach && driver.is_some();
        let setting = claimed.get_alt_setting();
        if !setting_allowed(interface, &claimed, number, setting) {
            self.give_back(number, claimed, detached);
            return Err(blocked_hid(number));
        }
        let workers = match interface
            .alternate(setting)
            .map(|a| self.workers(&claimed, a))
        {
            Some(Ok(w)) => w,
            Some(Err(e)) => {
                self.give_back(number, claimed, detached);
                return Err(e);
            }
            None => BTreeMap::new(),
        };
        self.shared.lock().claimed.insert(
            number,
            Claimed {
                interface: claimed,
                setting,
                workers,
                detached,
            },
        );
        Ok(())
    }

    fn driver(&self, number: u8) -> Option<String> {
        #[cfg(target_os = "linux")]
        return crate::linux::driver(self.system, number);
        #[cfg(windows)]
        return crate::windows::drivers(self.system, &[number])
            .pop()
            .flatten();
        #[cfg(target_os = "macos")]
        return {
            let _ = (self.system, number);
            None
        };
    }

    /// Releases the interface and gives it back to the kernel's driver it was taken from.
    fn give_back(&self, number: u8, interface: nusb::Interface, detached: bool) {
        let _ = interface.release().wait();
        if detached {
            let _ = self.device.attach_kernel_driver(number);
        }
    }

    fn workers(&self, interface: &nusb::Interface, a: &Alternate) -> Result<BTreeMap<u8, Worker>> {
        let mut out = BTreeMap::new();
        for e in &a.endpoints {
            let addr = e.address();
            let endpoint = match (e.kind, e.direction) {
                (Kind::Bulk, Direction::In) => interface
                    .endpoint::<Bulk, In>(addr)
                    .map(pipe::Endpoint::BulkIn),
                (Kind::Bulk, Direction::Out) => interface
                    .endpoint::<Bulk, Out>(addr)
                    .map(pipe::Endpoint::BulkOut),
                (Kind::Interrupt, Direction::In) => interface
                    .endpoint::<Interrupt, In>(addr)
                    .map(pipe::Endpoint::InterruptIn),
                (Kind::Interrupt, Direction::Out) => interface
                    .endpoint::<Interrupt, Out>(addr)
                    .map(pipe::Endpoint::InterruptOut),
                (Kind::Isochronous, _) => continue,
            };
            let Ok(mut endpoint) = endpoint else { continue };
            let lane = Arc::new(Lane::default());
            let (theirs, shared, interface) =
                (lane.clone(), self.shared.clone(), interface.clone());
            let thread = std::thread::Builder::new()
                .name("skathi-usb-endpoint".into())
                .spawn(move || {
                    pipe::serve(&theirs, &mut endpoint, &|s, out| {
                        shared.failure(s, out, &interface, addr)
                    });
                });
            match thread {
                Ok(thread) => {
                    out.insert(
                        addr,
                        Worker {
                            lane,
                            kind: e.kind,
                            thread,
                        },
                    );
                }
                Err(err) => {
                    let e = Error::new(
                        Code::System,
                        format!("starting the thread of endpoint {addr:#04x}: {err}"),
                    );
                    Self::stop_workers(out, &e);
                    return Err(e);
                }
            }
        }
        Ok(out)
    }

    fn stop_workers(workers: BTreeMap<u8, Worker>, e: &Error) {
        for w in workers.values() {
            w.lane.stop(e.clone());
        }
        for (_, w) in workers {
            let _ = w.thread.join();
        }
    }

    fn let_go(&self, number: u8, c: Claimed, e: Error) {
        Self::stop_workers(c.workers, &e);
        self.give_back(number, c.interface, c.detached);
    }

    fn alternate(&self, number: u8, setting: u8) -> Result<()> {
        let interface = self.configuration()?.interface(number).ok_or_else(|| {
            Error::new(
                Code::NotFound,
                format!("the device has no interface {number}"),
            )
        })?;
        if interface.alternate(setting).is_none() {
            return Err(Error::new(
                Code::NotFound,
                format!("interface {number} has no alternate setting {setting}"),
            ));
        }
        let Some(mut c) = self.shared.lock().claimed.remove(&number) else {
            return Err(Error::new(
                Code::Invalid,
                format!("interface {number} is not claimed; claim it first"),
            ));
        };
        let e = Error::new(
            Code::Cancelled,
            "the alternate setting changed before the transfer ended",
        );
        Self::stop_workers(std::mem::take(&mut c.workers), &e);
        let r = c
            .interface
            .set_alt_setting(setting)
            .wait()
            .map_err(|e| Error::usb(&e, "selecting the alternate setting"));
        if r.is_ok() {
            c.setting = setting;
            if !setting_allowed(interface, &c.interface, number, setting) {
                self.give_back(number, c.interface, c.detached);
                return Err(blocked_hid(number));
            }
        }
        if let Some(a) = interface.alternate(c.setting) {
            match self.workers(&c.interface, a) {
                Ok(w) => c.workers = w,
                Err(e) => {
                    self.give_back(number, c.interface, c.detached);
                    return Err(e);
                }
            }
        }
        self.shared.lock().claimed.insert(number, c);
        r
    }

    /// `serve` made the call the one under way as it took it off the queue, and nusb submits a
    /// control transfer as `send` makes it, under the lock [`Device::abort`] takes: an abort comes
    /// either before and nothing is sent, or after the submit.
    fn control<
        T: Send + 'static,
        F: MaybeFuture<Output = std::result::Result<T, TransferError>>,
    >(
        &self,
        setup: Setup,
        call: Call,
        out: bool,
        answer: Answer<T>,
        send: impl FnOnce(&nusb::Interface, Duration) -> F,
    ) {
        let started = Instant::now();
        let timeout = call.timeout.unwrap_or(CONTROL_MOST);
        let sent = {
            let mut inner = self.shared.lock();
            let held: Vec<Held> = inner
                .claimed
                .iter()
                .map(|(n, c)| Held {
                    number: *n,
                    endpoints: c.workers.keys().copied().collect(),
                })
                .collect();
            let via = if inner.state != State::Open {
                Err(refusal(inner.state))
            } else if inner.control.is_some_and(|(_, aborted)| aborted) {
                Err(Error::cancelled())
            } else {
                route(&setup, &held).map(|via| inner.claimed[&via].interface.clone())
            };
            match via {
                Ok(interface) => Ok((send(&interface, timeout).into_future(), interface)),
                Err(e) => {
                    inner.control = None;
                    Err(e)
                }
            }
        };
        let (transfer, interface) = match sent {
            Ok(s) => s,
            Err(e) => return answer.send(Err(e)),
        };
        let mut transfer = std::pin::pin!(transfer);
        let r = park::wait(transfer.as_mut(), None, || {
            let inner = self.shared.lock();
            inner.state != State::Open || inner.control.is_some_and(|(_, aborted)| aborted)
        });
        if r.is_none() && self.shared.state() == State::Open {
            // nusb cannot cancel a control transfer: the next one waits for this one to end.
            answer.send(Err(Error::cancelled()));
            let until = (started + timeout).min(Instant::now() + ABANDONED_WAIT);
            let _ = park::wait(transfer.as_mut(), Some(until), || {
                self.shared.state() != State::Open
            });
            self.shared.lock().control = None;
            return;
        }
        let state = {
            let mut inner = self.shared.lock();
            inner.control = None;
            inner.state
        };
        answer.send(match r {
            None => Err(refusal(state)),
            Some(Ok(v)) => Ok(v),
            Some(Err(TransferError::Cancelled)) => Err(Error::timed_out(out)),
            Some(Err(TransferError::Stall)) if cfg!(windows) => {
                // WinUSB reports any failure on the bus as a stall, a device leaving included.
                Err(self.shared.unless_silent(control_stall(), &interface))
            }
            Some(Err(TransferError::Stall)) => {
                if crate::list::present(self.shared.id) {
                    Err(control_stall())
                } else {
                    self.shared.lose();
                    Err(Error::gone())
                }
            }
            Some(Err(TransferError::Fault)) => {
                Err(self.shared.failure(Status::Fault, out, &interface, 0))
            }
            Some(Err(TransferError::Disconnected)) => {
                self.shared.lose();
                Err(Error::gone())
            }
            Some(Err(e)) => Err(self.shared.failure(
                Status::Failed(pipe::transfer_error(e)),
                out,
                &interface,
                0,
            )),
        });
    }
}

fn control_stall() -> Error {
    Error::new(Code::Stalled, "the device refused the request (it stalled)")
}

/// Whether the active alternate `setting` of `info` may be used: a HID one only when
/// [`hid_allowed`], and on a HID interface an alternate the configuration does not list never.
fn setting_allowed(info: &Interface, interface: &nusb::Interface, number: u8, setting: u8) -> bool {
    if !info.is_hid() {
        return true;
    }
    match info.alternate(setting) {
        Some(a) if a.is_hid() => hid_allowed(interface, number, a),
        Some(_) => true,
        None => false,
    }
}

/// Whether the report descriptor of HID interface `number` reads whole, at the length its HID
/// descriptor gives, and has no collection [`sk_hid::descriptor_blocked`] closes.
fn hid_allowed(interface: &nusb::Interface, number: u8, a: &Alternate) -> bool {
    let want = a.report_len;
    let Ok(d) = interface
        .control_in(
            ControlIn {
                control_type: ControlType::Standard,
                recipient: UsbRecipient::Interface,
                request: 0x06,
                value: 0x2200,
                index: u16::from(number),
                length: want.unwrap_or(4096),
            },
            DESCRIPTOR_WAIT,
        )
        .wait()
    else {
        return false;
    };
    let whole = want.is_none_or(|l| d.len() == usize::from(l));
    whole && !d.is_empty() && !sk_hid::descriptor_blocked(&d)
}

fn blocked_hid(number: u8) -> Error {
    Error::new(
        Code::Forbidden,
        format!(
            "interface {number} is a keyboard, a pointer, a touch screen or a security key, or its report descriptor could not be read; it never opens"
        ),
    )
}

fn claim_error(e: &nusb::Error, number: u8, driver: Option<&str>) -> Error {
    let mut error = Error::usb(e, &format!("claiming interface {number}"));
    if error.code == Code::Busy {
        error.detail = if cfg!(target_os = "linux") {
            format!(
                "the kernel's driver {} holds interface {number}; claim it with {{ detachKernelDriver: true }} to take it for as long as the app holds it",
                driver.unwrap_or("of another program")
            )
        } else if cfg!(target_os = "macos") {
            format!(
                "a driver of the system holds interface {number}, and macOS does not let an app take it"
            )
        } else {
            format!("another program holds interface {number}")
        };
    }
    error
}

fn control_type(t: RequestType) -> ControlType {
    match t {
        RequestType::Standard => ControlType::Standard,
        RequestType::Class => ControlType::Class,
        RequestType::Vendor => ControlType::Vendor,
    }
}

fn recipient(r: Recipient) -> UsbRecipient {
    match r {
        Recipient::Device => UsbRecipient::Device,
        Recipient::Interface => UsbRecipient::Interface,
        Recipient::Endpoint => UsbRecipient::Endpoint,
        Recipient::Other => UsbRecipient::Other,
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
            None => self.shared.wake(),
            Some((op, state)) => op.fail(refusal(state)),
        }
    }

    /// Claims the interface for this app; with `detach`, on Linux, from the kernel's driver.
    pub fn claim_interface(&self, number: u8, detach: bool, done: Reply<()>) {
        self.submit(Op::Claim {
            number,
            detach,
            done,
        });
    }

    /// Its transfers fail with [`Code::Cancelled`]; a driver taken from it gets it back.
    pub fn release_interface(&self, number: u8, done: Reply<()>) {
        self.submit(Op::Release { number, done });
    }

    pub fn select_alternate(&self, number: u8, setting: u8, done: Reply<()>) {
        self.submit(Op::Alternate {
            number,
            setting,
            done,
        });
    }

    pub fn control_in(&self, setup: Setup, length: u16, call: Call, done: Reply<Vec<u8>>) {
        self.submit(Op::ControlIn {
            setup,
            length,
            call,
            done,
        });
    }

    pub fn control_out(&self, setup: Setup, data: Vec<u8>, call: Call, done: Reply<()>) {
        if data.len() > usize::from(u16::MAX) {
            return done(Err(Error::new(
                Code::Invalid,
                "a control transfer carries at most 65535 bytes",
            )));
        }
        self.submit(Op::ControlOut {
            setup,
            data,
            call,
            done,
        });
    }

    /// The lane of a claimed interface's endpoint.
    fn lane(&self, direction: Direction, number: u8) -> Result<Arc<Lane>> {
        if !(1..=15).contains(&number) {
            return Err(Error::new(
                Code::Invalid,
                "the endpoint number must be from 1 to 15",
            ));
        }
        let addr = address(direction, number);
        let name = if direction == Direction::In {
            "in"
        } else {
            "out"
        };
        let inner = self.shared.lock();
        if inner.state != State::Open {
            return Err(refusal(inner.state));
        }
        let worker = inner.claimed.values().find_map(|c| c.workers.get(&addr));
        match worker {
            Some(w) if w.kind == Kind::Isochronous => Err(Error::new(
                Code::NotSupported,
                "isochronous transfers are not supported",
            )),
            Some(w) => Ok(w.lane.clone()),
            None => {
                let iso = self.shared.configuration.as_ref().is_some_and(|c| {
                    c.interfaces.iter().any(|i| {
                        i.alternates.iter().any(|a| {
                            a.endpoints
                                .iter()
                                .any(|e| e.address() == addr && e.kind == Kind::Isochronous)
                        })
                    })
                });
                Err(if iso {
                    Error::new(
                        Code::NotSupported,
                        "isochronous transfers are not supported",
                    )
                } else {
                    Error::new(
                        Code::Invalid,
                        format!(
                            "endpoint {number} {name} is not on a claimed interface; claim its interface first"
                        ),
                    )
                })
            }
        }
    }

    /// One arrival of data, at most `length` bytes: a short packet ends it.
    pub fn transfer_in(&self, endpoint: u8, length: usize, call: Call, done: Reply<Vec<u8>>) {
        if length == 0 || length > MOST {
            return done(Err(Error::new(
                Code::Invalid,
                format!("the length must be from 1 to {MOST}"),
            )));
        }
        match self.lane(Direction::In, endpoint) {
            Ok(lane) => lane.push(Transfer::In {
                id: call.id,
                len: length,
                timeout: call.timeout,
                done,
            }),
            Err(e) => done(Err(e)),
        }
    }

    /// Empty data sends a zero-length packet.
    pub fn transfer_out(&self, endpoint: u8, data: Vec<u8>, call: Call, done: Reply<()>) {
        if data.len() > MOST {
            return done(Err(Error::new(
                Code::Invalid,
                format!("a transfer carries at most {MOST} bytes"),
            )));
        }
        match self.lane(Direction::Out, endpoint) {
            Ok(lane) => lane.push(Transfer::Out {
                id: call.id,
                data,
                timeout: call.timeout,
                done,
            }),
            Err(e) => done(Err(e)),
        }
    }

    /// After the transfers already waiting on the endpoint.
    pub fn clear_halt(&self, direction: Direction, endpoint: u8, done: Reply<()>) {
        match self.lane(direction, endpoint) {
            Ok(lane) => lane.push(Transfer::ClearHalt { done }),
            Err(e) => done(Err(e)),
        }
    }

    /// Windows cannot reset a device. Elsewhere the device is gone after it: it may come back as
    /// another.
    pub fn reset(&self, done: Reply<()>) {
        if cfg!(windows) {
            return done(Err(Error::new(
                Code::NotSupported,
                "Windows does not let an app reset a USB device",
            )));
        }
        self.submit(Op::Reset { done });
    }

    /// Ends the transfer `id` with [`Code::Cancelled`].
    pub fn abort(&self, id: u64) {
        let (taken, lanes) = {
            let mut inner = self.shared.lock();
            if let Some((current, aborted)) = &mut inner.control
                && *current == id
            {
                *aborted = true;
            }
            let at = inner.ops.iter().position(|op| op.id() == Some(id));
            let taken = at.and_then(|i| inner.ops.remove(i));
            let lanes: Vec<Arc<Lane>> = inner
                .claimed
                .values()
                .flat_map(|c| c.workers.values().map(|w| w.lane.clone()))
                .collect();
            (taken, lanes)
        };
        self.shared.wake();
        if let Some(op) = taken {
            op.fail(Error::cancelled());
        }
        for lane in lanes {
            lane.abort(id);
        }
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
            None => self.shared.wake(),
            Some(done) => done(Ok(())),
        }
    }

    pub fn is_gone(&self) -> bool {
        self.shared.state() == State::Gone
    }

    /// Linux: an interface taken from the kernel's driver, which a close gives back.
    pub fn holds_detached(&self) -> bool {
        self.shared.lock().claimed.values().any(|c| c.detached)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.close(Box::new(|_| {}));
    }
}
