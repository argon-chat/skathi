//! macOS: the IOHIDDevice services on USB, read from the IOKit registry without opening anything,
//! so listing asks for no permission; an open device delivers its input reports, and ends its
//! output and feature calls, on the reading thread's run loop.

use std::collections::VecDeque;
use std::ffi::{c_char, c_void, CStr};
use std::fmt;
use std::io;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFData, CFDictionary, CFIndex, CFNumber, CFRetained, CFRunLoop,
    CFRunLoopSource, CFRunLoopSourceContext, CFString, CFType,
};
use objc2_io_kit::{
    io_iterator_t, io_object_t, kIOFirstMatchNotification, kIOServicePlane,
    kIOTerminatedNotification, IOHIDDevice, IOHIDReportType, IOIteratorNext, IONotificationPort,
    IONotificationPortRef, IOObjectConformsTo, IOObjectRelease, IORegistryEntryCreateCFProperty,
    IORegistryEntryGetParentEntry, IORegistryEntryGetRegistryEntryID, IORegistryEntryIDMatching,
    IOReturn, IOServiceAddMatchingNotification, IOServiceGetMatchingService,
    IOServiceGetMatchingServices, IOServiceMatching,
};

use crate::descriptor::parse;
use crate::device::{Backend, Call, Calls, Next, Reader, Stopper};
use crate::info::split;
use crate::list::{Stop, Woke};
use crate::{Code, DeviceInfo, Error, Result};

const NOT_PERMITTED: IOReturn = 0xe000_02e2_u32 as IOReturn;
const EXCLUSIVE_ACCESS: IOReturn = 0xe000_02c5_u32 as IOReturn;
const NO_DEVICE: IOReturn = 0xe000_02c0_u32 as IOReturn;
const NOT_ATTACHED: IOReturn = 0xe000_02d9_u32 as IOReturn;
const NOT_RESPONDING: IOReturn = 0xe000_02ed_u32 as IOReturn;
const OFFLINE: IOReturn = 0xe000_02d7_u32 as IOReturn;

/// The watch turns its run loop briefly enough that a stop is seen without a signal.
pub(crate) struct Waker;

impl Waker {
    pub(crate) fn new() -> io::Result<Waker> {
        Ok(Waker)
    }

    pub(crate) fn wake(&self) {}
}

#[derive(Debug)]
struct Kern(IOReturn);

impl fmt::Display for Kern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IOKit answered {:#x}", self.0)
    }
}

impl std::error::Error for Kern {}

fn kern(r: IOReturn) -> io::Result<()> {
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::other(Kern(r)))
    }
}

fn kern_of(e: &io::Error) -> Option<IOReturn> {
    e.get_ref()?.downcast_ref::<Kern>().map(|k| k.0)
}

/// IOKit takes a plane or class name as a pointer to a fixed-size name.
fn name(s: &CStr) -> *mut [c_char; 128] {
    s.as_ptr() as *mut [c_char; 128]
}

fn matching() -> Option<CFRetained<CFDictionary>> {
    // SAFETY: a C string; the dictionary made is a CFMutableDictionary, which is a CFDictionary.
    let m = unsafe { IOServiceMatching(c"IOHIDDevice".as_ptr()) }?;
    Some(unsafe { CFRetained::cast_unchecked::<CFDictionary>(m) })
}

fn own(entry: io_object_t, key: &str) -> Option<CFRetained<CFType>> {
    let key = CFString::from_str(key);
    // SAFETY: a live registry entry and a string key.
    unsafe { IORegistryEntryCreateCFProperty(entry, Some(&key), None, 0) }
}

fn string(v: Option<CFRetained<CFType>>) -> Option<String> {
    let s = v?.downcast::<CFString>().ok()?.to_string();
    (!s.is_empty()).then_some(s)
}

fn number(v: Option<CFRetained<CFType>>) -> Option<i64> {
    v?.downcast::<CFNumber>().ok()?.as_i64()
}

fn bytes(v: Option<CFRetained<CFType>>) -> Option<Vec<u8>> {
    Some(v?.downcast::<CFData>().ok()?.to_vec())
}

fn conforms(entry: io_object_t, class: &CStr) -> bool {
    // SAFETY: a live object and a class name.
    unsafe { IOObjectConformsTo(entry, name(class)) }
}

/// Deeper than any USB tree goes.
const MAX_DEPTH: usize = 64;

/// The number of the USB interface above `service`.
fn interface_of(service: io_object_t) -> Option<u8> {
    let mut held = Vec::new();
    let mut entry = service;
    let mut found = None;
    for _ in 0..MAX_DEPTH {
        let mut parent: io_object_t = 0;
        // SAFETY: a live entry, a plane name and an out pointer; the parent is released below.
        let r = unsafe { IORegistryEntryGetParentEntry(entry, name(kIOServicePlane), &mut parent) };
        if r != 0 || parent == 0 {
            break;
        }
        held.push(parent);
        entry = parent;
        if conforms(entry, c"IOUSBHostInterface") || conforms(entry, c"IOUSBInterface") {
            found = number(own(entry, "bInterfaceNumber")).and_then(|n| u8::try_from(n).ok());
            break;
        }
        if conforms(entry, c"IOUSBHostDevice") || conforms(entry, c"IOUSBDevice") {
            found = Some(0);
            break;
        }
    }
    for e in held {
        IOObjectRelease(e);
    }
    found
}

fn entry_id(entry: io_object_t) -> Option<u64> {
    let mut id = 0u64;
    // SAFETY: a live entry and an out pointer.
    (unsafe { IORegistryEntryGetRegistryEntryID(entry, &mut id) } == 0).then_some(id)
}

fn device_of(service: io_object_t) -> Option<DeviceInfo> {
    if string(own(service, "Transport")).as_deref() != Some("USB") {
        return None;
    }
    let descriptor = bytes(own(service, "ReportDescriptor"))?;
    let parsed = parse(&descriptor).ok()?;
    let (collections, blocked) = split(&parsed.collections);
    let id = entry_id(service)?.to_string();
    Some(DeviceInfo {
        vendor_id: u16::try_from(number(own(service, "VendorID"))?).ok()?,
        product_id: u16::try_from(number(own(service, "ProductID"))?).ok()?,
        product: string(own(service, "Product")),
        manufacturer: string(own(service, "Manufacturer")),
        serial_number: string(own(service, "SerialNumber")),
        interface: interface_of(service),
        collections,
        numbered: parsed.numbered,
        blocked,
        node: id.clone(),
        id,
    })
}

pub(crate) fn devices() -> io::Result<Vec<DeviceInfo>> {
    let mut iterator: io_iterator_t = 0;
    // SAFETY: the lookup consumes the dictionary and writes the iterator, released below.
    kern(unsafe { IOServiceGetMatchingServices(0, matching(), &mut iterator) })?;
    let mut out = Vec::new();
    loop {
        let service = IOIteratorNext(iterator);
        if service == 0 {
            break;
        }
        out.extend(device_of(service));
        IOObjectRelease(service);
    }
    IOObjectRelease(iterator);
    Ok(out)
}

/// An IOHIDDevice used from the reading thread and the calling thread.
#[derive(Clone)]
struct Hid(CFRetained<IOHIDDevice>);

// SAFETY: IOHIDDevice's report calls may be made from any thread; its run-loop callbacks are
// scheduled on the reading thread alone.
unsafe impl Send for Hid {}
// SAFETY: as above.
unsafe impl Sync for Hid {}

fn str_key(device: &IOHIDDevice, key: &str) -> Option<CFRetained<CFType>> {
    device.property(&CFString::from_str(key))
}

pub(crate) fn open(info: &DeviceInfo, _keep: &[usize]) -> Result<Backend> {
    if info.has_blocked() {
        return Err(Error::new(
            Code::Forbidden,
            "macOS opens a HID interface whole, and this one also carries a keyboard, pointer, touch or security-key collection; the module does not open it",
        ));
    }
    let gone = || Error::new(Code::NotFound, "the device is no longer there");
    let changed = || {
        Error::new(
            Code::Forbidden,
            "the device changed between the check and the open",
        )
    };
    let id: u64 = info.node.parse().map_err(|_| gone())?;
    // SAFETY: the dictionary made is a CFMutableDictionary, which is a CFDictionary; the lookup
    // consumes it.
    let service = unsafe {
        let m =
            IORegistryEntryIDMatching(id).map(|m| CFRetained::cast_unchecked::<CFDictionary>(m));
        IOServiceGetMatchingService(0, m)
    };
    if service == 0 {
        return Err(gone());
    }
    let device = IOHIDDevice::new(None, service);
    IOObjectRelease(service);
    let device = Hid(device.ok_or_else(gone)?);
    let d = &*device.0;
    let descriptor = bytes(str_key(d, "ReportDescriptor")).ok_or_else(changed)?;
    let parsed = parse(&descriptor).map_err(|_| changed())?;
    let (open, blocked) = split(&parsed.collections);
    let same = number(str_key(d, "VendorID")) == Some(i64::from(info.vendor_id))
        && number(str_key(d, "ProductID")) == Some(i64::from(info.product_id))
        && blocked.is_empty()
        && open == info.collections
        && parsed.numbered == info.numbered;
    if !same {
        return Err(changed());
    }
    match d.open(0) {
        0 => {}
        r @ NOT_PERMITTED => {
            return Err(Error::new(
                Code::Denied,
                "macOS does not let this app open the device; allow it under Privacy & Security",
            )
            .with_os(&io::Error::other(Kern(r))))
        }
        EXCLUSIVE_ACCESS => return Err(Error::new(Code::Busy, "another program holds the device")),
        r => {
            return Err(Error::system(
                &io::Error::other(Kern(r)),
                "opening the device",
            ))
        }
    }
    let longest = info
        .collections
        .iter()
        .flat_map(|c| &c.input)
        .map(|r| r.len)
        .max()
        .unwrap_or(0)
        + 1;
    let reader = MacReader::start(device.clone(), longest).map_err(|e| {
        d.close(0);
        Error::system(&e, "opening the device")
    })?;
    let stop = reader.state.clone();
    Ok(Backend {
        calls: Box::new(MacCalls {
            state: reader.state.clone(),
        }),
        reader: Box::new(reader),
        stopper: Box::new(MacStop(stop)),
        descriptor: Some(descriptor),
    })
}

/// A report call for the reading thread to start: IOKit's calls with a timeout complete on the
/// run loop the device is scheduled on, by the timeout at the latest.
struct Request {
    kind: IOHIDReportType,
    id: u8,
    buf: Vec<u8>,
    get: bool,
    timeout_ms: f64,
    tx: mpsc::Sender<io::Result<Vec<u8>>>,
}

struct Shared {
    stopped: AtomicBool,
    run_loop: Mutex<Option<RunLoop>>,
    requests: Mutex<VecDeque<Request>>,
    /// Calls queued or with IOKit and not ended: at most one, and the device is not closed under
    /// it.
    flying: Arc<AtomicUsize>,
}

impl Shared {
    fn wake(&self) {
        if let Some(r) = &*self.run_loop.lock().unwrap_or_else(|e| e.into_inner()) {
            r.source.signal();
            r.run_loop.wake_up();
        }
    }
}

struct RunLoop {
    run_loop: CFRetained<CFRunLoop>,
    /// Signalled to make the loop return to the reader, which then starts the calls waiting.
    source: CFRetained<CFRunLoopSource>,
}

// SAFETY: CFRunLoopSourceSignal, CFRunLoopWakeUp and CFRunLoopStop may be called from any thread.
unsafe impl Send for RunLoop {}

struct MacStop(Arc<Shared>);

impl Stopper for MacStop {
    fn stop(&self) {
        {
            // Under the queue's lock, so no call is taken from it once this is set.
            let _queue = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
            self.0.stopped.store(true, Ordering::Release);
        }
        if let Some(r) = &*self.0.run_loop.lock().unwrap_or_else(|e| e.into_inner()) {
            r.run_loop.stop();
        }
        self.0.wake();
    }
}

/// What the run-loop callbacks fill, owned by the reader and given to them as their context.
struct Inbox {
    reports: VecDeque<Vec<u8>>,
    gone: bool,
}

/// The run loop is turned this long at a time, so a stop is seen even if it comes between turns.
const TURN: Duration = Duration::from_millis(250);
/// Reports kept between turns before the oldest go; the device's queue holds the rest.
const INBOX: usize = 1024;
/// How long a closing device waits for IOKit to end the calls it has taken.
const SETTLE: Duration = Duration::from_secs(2);
/// IOKit's timeout for a call without one: 30 days, in milliseconds.
const NO_TIMEOUT_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;
const TIMEOUT: IOReturn = 0xe000_02d6_u32 as IOReturn;

struct MacReader {
    device: Hid,
    state: Arc<Shared>,
    inbox: Box<Inbox>,
    buffer: Box<[u8]>,
}

unsafe extern "C-unwind" fn on_report(
    context: *mut c_void,
    result: IOReturn,
    _sender: *mut c_void,
    _kind: IOHIDReportType,
    _id: u32,
    report: NonNull<u8>,
    len: CFIndex,
) {
    if result != 0 || len < 0 {
        return;
    }
    // SAFETY: the context is the reader's inbox, which outlives the callback's registration;
    // the report is `len` bytes of the reader's buffer.
    unsafe {
        let inbox = &mut *(context as *mut Inbox);
        if inbox.reports.len() >= INBOX {
            inbox.reports.pop_front();
        }
        let data = std::slice::from_raw_parts(report.as_ptr(), len as usize);
        inbox.reports.push_back(data.to_vec());
    }
}

unsafe extern "C-unwind" fn on_removal(
    context: *mut c_void,
    _result: IOReturn,
    _sender: *mut c_void,
) {
    // SAFETY: as for reports.
    unsafe { (*(context as *mut Inbox)).gone = true };
}

unsafe extern "C-unwind" fn nothing(_info: *mut c_void) {}

/// A call IOKit has taken: its buffer stays here until IOKit ends it.
struct Pending {
    buf: Vec<u8>,
    len: CFIndex,
    get: bool,
    tx: mpsc::Sender<io::Result<Vec<u8>>>,
    flying: Arc<AtomicUsize>,
}

unsafe extern "C-unwind" fn on_done(
    context: *mut c_void,
    result: IOReturn,
    _sender: *mut c_void,
    _kind: IOHIDReportType,
    _id: u32,
    _report: NonNull<u8>,
    len: CFIndex,
) {
    // SAFETY: the context is the Pending boxed when the call was made; IOKit ends a call once.
    let p = unsafe { Box::from_raw(context as *mut Pending) };
    p.flying.fetch_sub(1, Ordering::AcqRel);
    let r = if result == 0 {
        let mut buf = p.buf;
        if p.get {
            buf.truncate(usize::try_from(len).unwrap_or(0));
        }
        Ok(buf)
    } else {
        Err(call_error(result))
    };
    let _ = p.tx.send(r);
}

fn call_error(r: IOReturn) -> io::Error {
    if r == TIMEOUT {
        io::ErrorKind::TimedOut.into()
    } else {
        io::Error::other(Kern(r))
    }
}

impl MacReader {
    /// Schedules the device on this thread's run loop, the one [`Reader::next`] turns.
    fn start(device: Hid, longest: usize) -> io::Result<MacReader> {
        let run_loop =
            CFRunLoop::current().ok_or_else(|| io::Error::other("this thread has no run loop"))?;
        // SAFETY: a static the framework defines.
        let mode = unsafe { kCFRunLoopDefaultMode }
            .ok_or_else(|| io::Error::other("the run loop has no default mode"))?;
        let mut context = CFRunLoopSourceContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: None,
            release: None,
            copyDescription: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(nothing),
        };
        // SAFETY: a version 0 context, which the source copies.
        let source = unsafe { CFRunLoopSource::new(None, 0, &mut context) }
            .ok_or_else(|| io::Error::other("the run loop source was not made"))?;
        run_loop.add_source(Some(&source), Some(mode));
        let mut reader = MacReader {
            device,
            state: Arc::new(Shared {
                stopped: AtomicBool::new(false),
                run_loop: Mutex::new(None),
                requests: Mutex::new(VecDeque::new()),
                flying: Arc::new(AtomicUsize::new(0)),
            }),
            inbox: Box::new(Inbox {
                reports: VecDeque::new(),
                gone: false,
            }),
            buffer: vec![0u8; longest.max(1)].into_boxed_slice(),
        };
        let context = &mut *reader.inbox as *mut Inbox as *mut c_void;
        let buffer = NonNull::new(reader.buffer.as_mut_ptr())
            .ok_or_else(|| io::Error::other("no buffer"))?;
        let d = &*reader.device.0;
        // SAFETY: the buffer and the inbox live as long as the reader, which unregisters the
        // callbacks before they go.
        unsafe {
            d.register_input_report_callback(
                buffer,
                reader.buffer.len() as CFIndex,
                Some(on_report),
                context,
            );
            d.register_removal_callback(Some(on_removal), context);
            d.schedule_with_run_loop(&run_loop, mode);
        }
        *reader
            .state
            .run_loop
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(RunLoop { run_loop, source });
        Ok(reader)
    }

    /// Hands the calls waiting to IOKit, on this run loop.
    fn begin(&mut self) {
        loop {
            // A stopping device sends nothing more; its Drop answers what is queued.
            let next = {
                let mut queue = self
                    .state
                    .requests
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if self.state.stopped.load(Ordering::Acquire) {
                    return;
                }
                queue.pop_front()
            };
            let Some(req) = next else { return };
            let mut p = Box::new(Pending {
                len: report_len(&req.buf),
                buf: req.buf,
                get: req.get,
                tx: req.tx,
                flying: self.state.flying.clone(),
            });
            let Some(ptr) = NonNull::new(p.buf.as_mut_ptr()) else {
                self.state.flying.fetch_sub(1, Ordering::AcqRel);
                let _ = p.tx.send(Err(io::Error::other("no buffer")));
                continue;
            };
            let len = p.len;
            let raw = Box::into_raw(p);
            let d = &*self.device.0;
            // SAFETY: the buffer and the length live in the Pending, which only `on_done` frees,
            // once IOKit ends the call.
            let r = unsafe {
                if (*raw).get {
                    d.report_with_callback(
                        req.kind,
                        CFIndex::from(req.id),
                        ptr,
                        NonNull::new_unchecked(std::ptr::addr_of_mut!((*raw).len)),
                        req.timeout_ms,
                        Some(on_done),
                        NonNull::new_unchecked(raw.cast()),
                    )
                } else {
                    d.set_report_with_callback(
                        req.kind,
                        CFIndex::from(req.id),
                        ptr,
                        len,
                        req.timeout_ms,
                        Some(on_done),
                        raw.cast(),
                    )
                }
            };
            if r != 0 {
                // SAFETY: IOKit did not take the call, so no callback frees it.
                let p = unsafe { Box::from_raw(raw) };
                self.state.flying.fetch_sub(1, Ordering::AcqRel);
                let _ = p.tx.send(Err(call_error(r)));
            }
        }
    }
}

impl Reader for MacReader {
    fn next(&mut self) -> Next {
        loop {
            self.begin();
            if let Some(r) = self.inbox.reports.pop_front() {
                return Next::Report(r);
            }
            if self.inbox.gone {
                return Next::Gone;
            }
            if self.state.stopped.load(Ordering::Acquire) {
                return Next::Stopped;
            }
            // SAFETY: a static the framework defines.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, TURN.as_secs_f64(), true);
        }
    }
}

impl Drop for MacReader {
    fn drop(&mut self) {
        let unstarted = std::mem::take(
            &mut *self
                .state
                .requests
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        self.state
            .flying
            .fetch_sub(unstarted.len(), Ordering::AcqRel);
        let until = Instant::now() + SETTLE;
        while self.state.flying.load(Ordering::Acquire) > 0 && Instant::now() < until {
            // SAFETY: a static the framework defines.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.05, true);
        }
        let d = &*self.device.0;
        let run_loop = self
            .state
            .run_loop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        // SAFETY: on the thread whose run loop the device was scheduled on; once unscheduled and
        // unregistered no callback reaches the inbox or the buffer.
        unsafe {
            if let (Some(r), Some(mode)) = (&run_loop, kCFRunLoopDefaultMode) {
                d.unschedule_from_run_loop(&r.run_loop, mode);
                r.run_loop.remove_source(Some(&r.source), Some(mode));
                r.source.invalidate();
            }
            d.register_removal_callback(None, std::ptr::null_mut());
            if let Some(buffer) = NonNull::new(self.buffer.as_mut_ptr()) {
                d.register_input_report_callback(
                    buffer,
                    self.buffer.len() as CFIndex,
                    None,
                    std::ptr::null_mut(),
                );
            }
        }
        // A call IOKit still has keeps its Pending, never freed now that nothing ends it, and the
        // device open until the last reference to it goes.
        if self.state.flying.load(Ordering::Acquire) == 0 {
            d.close(0);
        }
    }
}

struct MacCalls {
    state: Arc<Shared>,
}

/// How often a call that waits looks whether it was given up on.
const SLICE: Duration = Duration::from_millis(50);
/// How often a call waiting for the one before it looks whether that one has ended.
const TICK: Duration = Duration::from_millis(5);

impl MacCalls {
    fn call(
        &self,
        kind: IOHIDReportType,
        id: u8,
        mut buf: Vec<u8>,
        get: bool,
        call: &Call,
    ) -> io::Result<Vec<u8>> {
        if buf.is_empty() {
            buf.push(0);
        }
        // One call with IOKit at a time: one given up on here may still be out there.
        while self.state.flying.load(Ordering::Acquire) > 0 {
            if (call.cancelled)() || call.left().is_some_and(|l| l.is_zero()) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(call.left().map_or(SLICE, |l| l.min(SLICE)).min(TICK));
        }
        self.state.flying.fetch_add(1, Ordering::AcqRel);
        let (tx, rx) = mpsc::channel();
        let timeout_ms = call.left().map_or(NO_TIMEOUT_MS, |l| {
            (l.as_secs_f64() * 1000.0).clamp(1.0, NO_TIMEOUT_MS)
        });
        self.state
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(Request {
                kind,
                id,
                buf,
                get,
                timeout_ms,
                tx,
            });
        self.state.wake();
        loop {
            let wait = call.left().map_or(SLICE, |l| l.min(SLICE));
            match rx.recv_timeout(wait) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("the device's thread ended"))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if (call.cancelled)() || call.left().is_some_and(|l| l.is_zero()) {
                // Still queued, it is never sent: the caller is told it failed. With the slot
                // held, the queue holds this call alone.
                let mut q = self
                    .state
                    .requests
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if q.pop_front().is_some() {
                    self.state.flying.fetch_sub(1, Ordering::AcqRel);
                }
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
    }
}

fn report_len(buf: &[u8]) -> CFIndex {
    CFIndex::try_from(buf.len()).unwrap_or(CFIndex::MAX)
}

impl Calls for MacCalls {
    fn output(&mut self, id: u8, report: &[u8], call: &Call) -> io::Result<()> {
        self.call(IOHIDReportType::Output, id, report.to_vec(), false, call)
            .map(drop)
    }

    fn set_feature(&mut self, id: u8, report: &[u8], call: &Call) -> io::Result<()> {
        self.call(IOHIDReportType::Feature, id, report.to_vec(), false, call)
            .map(drop)
    }

    fn get_feature(&mut self, id: u8, len: usize, call: &Call) -> io::Result<Vec<u8>> {
        self.call(IOHIDReportType::Feature, id, vec![0u8; len], true, call)
    }

    fn is_gone(&self, e: &io::Error) -> bool {
        kern_of(e).is_some_and(|r| [NO_DEVICE, NOT_ATTACHED, NOT_RESPONDING, OFFLINE].contains(&r))
    }
}

/// Empties a notification's iterator, which IOKit needs to send the next one.
fn drain(iterator: io_iterator_t) {
    loop {
        let service = IOIteratorNext(iterator);
        if service == 0 {
            break;
        }
        IOObjectRelease(service);
    }
}

unsafe extern "C-unwind" fn on_match(refcon: *mut c_void, iterator: io_iterator_t) {
    drain(iterator);
    // SAFETY: `refcon` is the source's flag, which outlives its notifications.
    unsafe { (*(refcon as *const AtomicBool)).store(true, Ordering::Release) };
}

pub(crate) struct Source {
    stop: Arc<Stop>,
    port: IONotificationPortRef,
    iterators: Vec<io_iterator_t>,
    changed: Box<AtomicBool>,
}

impl Source {
    pub(crate) fn new(stop: Arc<Stop>) -> io::Result<Source> {
        let port = IONotificationPort::create(0);
        if port.is_null() {
            return Err(io::Error::other("IOKit made no notification port"));
        }
        let mut source = Source {
            stop,
            port,
            iterators: Vec::new(),
            changed: Box::new(AtomicBool::new(false)),
        };
        // SAFETY: the port is alive; the run loop retains the source it is given.
        let run_loop_source = unsafe { IONotificationPort::run_loop_source(port) }
            .ok_or_else(|| io::Error::other("IOKit gave no run loop source"))?;
        let run_loop =
            CFRunLoop::current().ok_or_else(|| io::Error::other("this thread has no run loop"))?;
        // SAFETY: a static the framework defines.
        run_loop.add_source(Some(&run_loop_source), unsafe { kCFRunLoopDefaultMode });
        let flag = &*source.changed as *const AtomicBool as *mut c_void;
        for kind in [kIOFirstMatchNotification, kIOTerminatedNotification] {
            let mut iterator: io_iterator_t = 0;
            // SAFETY: the call consumes the dictionary; `flag` lives as long as the port.
            let r = unsafe {
                IOServiceAddMatchingNotification(
                    port,
                    name(kind),
                    matching(),
                    Some(on_match),
                    flag,
                    &mut iterator,
                )
            };
            kern(r)?;
            drain(iterator);
            source.iterators.push(iterator);
        }
        Ok(source)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        for it in self.iterators.drain(..) {
            IOObjectRelease(it);
        }
        // SAFETY: made in `new`; no callback runs once this thread's loop has stopped turning.
        unsafe { IONotificationPort::destroy(self.port) };
    }
}

impl crate::list::Source for Source {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke {
        let turn = timeout.map_or(TURN, |t| t.min(TURN));
        // SAFETY: a static the framework defines.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, turn.as_secs_f64(), true);
        if self.stop.is_set() {
            Woke::Stop
        } else if self.changed.swap(false, Ordering::AcqRel) {
            Woke::Changed
        } else {
            Woke::Quiet
        }
    }
}
