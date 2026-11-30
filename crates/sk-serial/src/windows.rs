//! Windows: a COM port opened for overlapped I/O, with an OVERLAPPED each for reads and writes,
//! so neither waits for the other.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows_sys::Win32::Devices::Communication::{
    ClearCommBreak, ClearCommError, EscapeCommFunction, GetCommModemStatus, GetCommProperties,
    GetCommState, PurgeComm, SetCommBreak, SetCommState, SetCommTimeouts, CLRDTR, CLRRTS, COMMPROP,
    COMMTIMEOUTS, COMSTAT, DCB, EVENPARITY, MARKPARITY, MS_CTS_ON, MS_DSR_ON, MS_RING_ON,
    MS_RLSD_ON, NOPARITY, ODDPARITY, ONESTOPBIT, PURGE_RXCLEAR, PURGE_TXCLEAR, SETDTR, SETRTS,
    SPACEPARITY, TWOSTOPBITS,
};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Register_Notification, CM_Unregister_Notification, CM_NOTIFY_ACTION,
    CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE, CR_SUCCESS, HCMNOTIFICATION,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_BAD_COMMAND, ERROR_DEVICE_NOT_CONNECTED,
    ERROR_DEVICE_REMOVED, ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE, ERROR_INVALID_FUNCTION,
    ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NOT_SUPPORTED,
    ERROR_OPERATION_ABORTED, ERROR_PATH_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileType, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_TYPE_CHAR,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};

use crate::port::{Config, Device, Ready};
use crate::settings::{Buffers, Flow, Lines, Parity, Settings, Signals};
use crate::{Code, Error, Result, Target};

mod ports;

pub(crate) use ports::{ports, Source};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last() -> io::Error {
    io::Error::last_os_error()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(last())
    } else {
        Ok(())
    }
}

pub(crate) fn is_unsupported(e: &io::Error) -> bool {
    e.raw_os_error()
        .is_some_and(|c| c == ERROR_INVALID_FUNCTION as i32 || c == ERROR_NOT_SUPPORTED as i32)
}

/// Errors with which drivers report an unplugged device; an abort is never ours here, since a
/// cancelled call is reaped where it is cancelled.
fn is_gone(e: &io::Error) -> bool {
    e.raw_os_error().is_some_and(|c| {
        [
            ERROR_ACCESS_DENIED,
            ERROR_BAD_COMMAND,
            ERROR_GEN_FAILURE,
            ERROR_DEVICE_REMOVED,
            ERROR_DEVICE_NOT_CONNECTED,
            ERROR_OPERATION_ABORTED,
        ]
        .contains(&(c as u32))
    })
}

fn event(manual: bool) -> io::Result<HANDLE> {
    // SAFETY: no attributes, no name.
    let h = unsafe { CreateEventW(std::ptr::null(), i32::from(manual), 0, std::ptr::null()) };
    if h.is_null() {
        Err(last())
    } else {
        Ok(h)
    }
}

pub(crate) struct Waker(HANDLE);

// SAFETY: an event handle may be signalled from any thread.
unsafe impl Send for Waker {}
// SAFETY: as above.
unsafe impl Sync for Waker {}

impl Waker {
    pub(crate) fn new() -> io::Result<Waker> {
        event(false).map(Waker)
    }

    pub(crate) fn wake(&self) {
        // SAFETY: the event lives as long as `self`.
        unsafe { SetEvent(self.0) };
    }
}

impl Drop for Waker {
    fn drop(&mut self) {
        // SAFETY: owned here.
        unsafe { CloseHandle(self.0) };
    }
}

/// The ports the system lists under HKLM\HARDWARE\DEVICEMAP\SERIALCOMM, as it spells them.
fn serialcomm() -> io::Result<Vec<String>> {
    let path = wide(r"HARDWARE\DEVICEMAP\SERIALCOMM");
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: valid strings and out pointer; the key is closed below.
    let r = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(Vec::new());
    }
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r as i32));
    }
    let mut out = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut name_len = name.len() as u32;
        let mut data = [0u16; 128];
        let mut data_len = (data.len() * 2) as u32;
        let mut kind = 0u32;
        // SAFETY: every buffer is passed with its size.
        let r = unsafe {
            RegEnumValueW(
                key,
                index,
                name.as_mut_ptr(),
                &mut name_len,
                std::ptr::null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut data_len,
            )
        };
        if r == ERROR_MORE_DATA {
            continue;
        }
        if r != 0 {
            break;
        }
        if kind == REG_SZ {
            let units = &data[..(data_len as usize / 2).min(data.len())];
            let value = String::from_utf16_lossy(units);
            let value = value.trim_end_matches('\0');
            if !value.is_empty() {
                out.push(value.to_string());
            }
        }
    }
    // SAFETY: opened above.
    unsafe { RegCloseKey(key) };
    Ok(out)
}

fn is_com_name(name: &str) -> bool {
    name.len() > 3
        && name[..3].eq_ignore_ascii_case("COM")
        && name[3..].bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn locate(given: &str, usb: bool) -> Result<Target> {
    let Some(name) = crate::windows_name(given) else {
        return Err(Error::new(
            Code::Forbidden,
            "a port is a name such as COM3, without a path",
        ));
    };
    let ports = serialcomm().map_err(|e| Error::system(&e, "listing the serial ports"))?;
    match ports.into_iter().find(|p| p.eq_ignore_ascii_case(name)) {
        Some(real) => Ok(Target {
            given: given.to_string(),
            usb: if usb { ports::usb_of(&real) } else { None },
            aliases: Vec::new(),
            real,
        }),
        None if is_com_name(name) => Err(Error::new(Code::NotFound, "there is no such port")),
        None => Err(Error::new(
            Code::Forbidden,
            format!("{name} is not a serial port the system lists"),
        )),
    }
}

/// Unplug notices for the open handle; some drivers leave a waiting read pending when the device
/// goes.
struct Notice {
    handle: HCMNOTIFICATION,
    state: *mut NoticeState,
}

struct NoticeState {
    gone: AtomicBool,
    wake: HANDLE,
}

unsafe extern "system" fn on_notice(
    _notify: HCMNOTIFICATION,
    context: *const core::ffi::c_void,
    action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    // A query-remove can still be vetoed; only a removal that happened is an unplug.
    if action == CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE {
        // SAFETY: the state outlives the registration, which is ended before it is freed.
        let state = unsafe { &*(context as *const NoticeState) };
        state.gone.store(true, Ordering::Release);
        // SAFETY: the waker's event outlives the port's handle.
        unsafe { SetEvent(state.wake) };
    }
    0
}

impl Notice {
    fn register(handle: HANDLE, wake: HANDLE) -> Option<Notice> {
        let state = Box::into_raw(Box::new(NoticeState {
            gone: AtomicBool::new(false),
            wake,
        }));
        // SAFETY: an all-zero filter is valid; the fields set make it a handle filter.
        let mut filter: CM_NOTIFY_FILTER = unsafe { std::mem::zeroed() };
        filter.cbSize = size_of::<CM_NOTIFY_FILTER>() as u32;
        filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE;
        filter.u.DeviceHandle.hTarget = handle;
        let mut notify: HCMNOTIFICATION = std::ptr::null_mut();
        // SAFETY: `state` stays valid until the registration ends in Drop.
        let r = unsafe {
            CM_Register_Notification(&filter, state.cast(), Some(on_notice), &mut notify)
        };
        if r != CR_SUCCESS {
            // SAFETY: never registered, so nothing else holds it.
            drop(unsafe { Box::from_raw(state) });
            return None;
        }
        Some(Notice {
            handle: notify,
            state,
        })
    }

    fn gone(&self) -> bool {
        // SAFETY: valid while registered.
        unsafe { (*self.state).gone.load(Ordering::Acquire) }
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        // SAFETY: waits for a callback in progress, after which none comes and the state is ours.
        unsafe {
            CM_Unregister_Notification(self.handle);
            drop(Box::from_raw(self.state));
        }
    }
}

#[derive(PartialEq, Eq)]
enum Flight {
    Idle,
    Flying,
}

struct Io {
    overlapped: Box<OVERLAPPED>,
    event: HANDLE,
    buf: Vec<u8>,
    flight: Flight,
}

impl Io {
    fn new() -> io::Result<Io> {
        Ok(Io {
            // SAFETY: an all-zero OVERLAPPED is valid.
            overlapped: Box::new(unsafe { std::mem::zeroed() }),
            event: event(true)?,
            buf: Vec::new(),
            flight: Flight::Idle,
        })
    }

    fn arm(&mut self) {
        // SAFETY: an all-zero OVERLAPPED is valid; the event is ours.
        *self.overlapped = unsafe { std::mem::zeroed() };
        self.overlapped.hEvent = self.event;
        unsafe { ResetEvent(self.event) };
    }

    /// What finished, or `None` while it is in flight.
    fn result(&mut self, file: HANDLE, wait: bool) -> Option<io::Result<usize>> {
        let mut n = 0u32;
        // SAFETY: the OVERLAPPED is the one the call was made with.
        let ok = unsafe { GetOverlappedResult(file, &*self.overlapped, &mut n, i32::from(wait)) };
        if ok == 0 {
            // SAFETY: plain call.
            let code = unsafe { GetLastError() };
            if code == ERROR_IO_INCOMPLETE {
                return None;
            }
            self.flight = Flight::Idle;
            return Some(Err(io::Error::from_raw_os_error(code as i32)));
        }
        self.flight = Flight::Idle;
        Some(Ok(n as usize))
    }

    /// Cancels the call in flight and waits a while for it; the bytes it moved. A call the
    /// driver does not end in time goes to `retired` with its buffer, OVERLAPPED and event.
    fn cancel(&mut self, file: HANDLE, reads: bool, retired: &mut Vec<Retired>) -> usize {
        if self.flight != Flight::Flying {
            return 0;
        }
        self.flight = Flight::Idle;
        let mut n = 0u32;
        // SAFETY: the OVERLAPPED is the one the call was made with.
        let reaped = unsafe {
            CancelIoEx(file, &*self.overlapped);
            GetOverlappedResultEx(file, &*self.overlapped, &mut n, CANCEL_WAIT_MS, 0) != 0
                || !matches!(GetLastError(), WAIT_TIMEOUT | ERROR_IO_INCOMPLETE)
        };
        if reaped {
            return self.overlapped.InternalHigh;
        }
        // Without a new event the old one serves on: a late signal only wakes the thread once.
        let event = match event(true) {
            Ok(fresh) => Some(std::mem::replace(&mut self.event, fresh)),
            Err(_) => None,
        };
        retired.push(Retired {
            // SAFETY: an all-zero OVERLAPPED is valid.
            overlapped: std::mem::replace(
                &mut self.overlapped,
                Box::new(unsafe { std::mem::zeroed() }),
            ),
            buf: std::mem::take(&mut self.buf),
            event,
            reads,
        });
        0
    }
}

/// A cancelled call the driver had not ended: what it may still write to stays alive until it
/// has, or is leaked if the port closes first.
struct Retired {
    overlapped: Box<OVERLAPPED>,
    buf: Vec<u8>,
    event: Option<HANDLE>,
    /// A read, whose bytes still count once it ends.
    reads: bool,
}

impl Retired {
    /// The bytes it moved once it has ended; `None` while the driver still has it.
    fn ended(&self, file: HANDLE) -> Option<usize> {
        let mut n = 0u32;
        // SAFETY: the OVERLAPPED the call was made with, still alive; no wait.
        let ended = unsafe {
            GetOverlappedResult(file, &*self.overlapped, &mut n, 0) != 0
                || GetLastError() != ERROR_IO_INCOMPLETE
        };
        ended.then(|| self.overlapped.InternalHigh.min(self.buf.len()))
    }
}

impl Drop for Retired {
    fn drop(&mut self) {
        if let Some(event) = self.event {
            // SAFETY: owned here, and the call that used it has ended.
            unsafe { CloseHandle(event) };
        }
    }
}

/// How long a cancelled call may take to end before it is left to the driver.
const CANCEL_WAIT_MS: u32 = 1000;
/// Without unplug notices, how often an idle port asks the driver whether the device is there.
const PROBE_MS: u32 = 1000;
/// How often cancelled calls the driver still holds are looked at again.
const RETIRED_MS: u32 = 100;

impl Drop for Io {
    fn drop(&mut self) {
        // SAFETY: owned here.
        unsafe { CloseHandle(self.event) };
    }
}

pub(crate) struct Serial {
    file: HANDLE,
    wake: HANDLE,
    notice: Option<Notice>,
    read: Io,
    write: Io,
    dtr: bool,
    rts: bool,
    retired: Vec<Retired>,
    /// What retired reads brought in after they were given up on.
    late: Vec<u8>,
}

// SAFETY: the handles and buffers belong to the port's thread, which is the only one using them.
unsafe impl Send for Serial {}

impl Serial {
    /// Frees the cancelled calls the driver has ended since, keeping what the reads brought.
    fn reap(&mut self) {
        let mut i = 0;
        while i < self.retired.len() {
            match self.retired[i].ended(self.file) {
                None => i += 1,
                Some(n) => {
                    let r = self.retired.remove(i);
                    if r.reads {
                        self.late.extend_from_slice(&r.buf[..n]);
                    }
                }
            }
        }
    }
}

impl Drop for Serial {
    fn drop(&mut self) {
        self.read.cancel(self.file, true, &mut self.retired);
        self.write.cancel(self.file, false, &mut self.retired);
        self.reap();
        for still in self.retired.drain(..) {
            std::mem::forget(still);
        }
        self.notice = None;
        // SAFETY: owned here; what is still in flight was leaked to the driver above.
        unsafe { CloseHandle(self.file) };
    }
}

pub(crate) fn open(target: &Target, waker: &Waker, config: &Config) -> Result<Serial> {
    let read = Io::new().map_err(|e| Error::system(&e, "opening the port"))?;
    let write = Io::new().map_err(|e| Error::system(&e, "opening the port"))?;
    let path = wide(&format!(r"\\.\{}", target.real));
    // SAFETY: a valid wide string; no sharing, so the system lets no one else open the port.
    let file = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            std::ptr::null_mut(),
        )
    };
    if file == INVALID_HANDLE_VALUE {
        let e = last();
        return Err(match e.raw_os_error().map(|c| c as u32) {
            Some(ERROR_ACCESS_DENIED) => {
                Error::new(Code::Busy, "this app or another program holds the port").with_os(&e)
            }
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => {
                Error::new(Code::NotFound, "there is no such port").with_os(&e)
            }
            _ => Error::system(&e, "opening the port"),
        });
    }
    let mut serial = Serial {
        file,
        wake: waker.0,
        notice: None,
        read,
        write,
        dtr: config.data_terminal_ready,
        rts: config.request_to_send,
        retired: Vec::new(),
        late: Vec::new(),
    };
    // SAFETY: COMMPROP is plain data the call fills.
    let mut prop: COMMPROP = unsafe { std::mem::zeroed() };
    prop.wPacketLength = size_of::<COMMPROP>() as u16;
    // SAFETY: an open handle and a valid out pointer.
    let is_port =
        unsafe { GetFileType(file) == FILE_TYPE_CHAR && GetCommProperties(file, &mut prop) != 0 };
    if !is_port {
        return Err(Error::new(Code::Forbidden, "it is not a serial port"));
    }
    // A name freed by one device may be given to another between the check and the open.
    if config.usb && !crate::Usb::same(&target.usb, &ports::usb_of(&target.real)) {
        return Err(Error::new(
            Code::Forbidden,
            "the port changed between the check and the open",
        ));
    }
    // A read answers as soon as a byte is there, and otherwise waits for one: the port thread
    // keeps its own time.
    let timeouts = COMMTIMEOUTS {
        ReadIntervalTimeout: u32::MAX,
        ReadTotalTimeoutMultiplier: u32::MAX,
        ReadTotalTimeoutConstant: u32::MAX - 1,
        WriteTotalTimeoutMultiplier: 0,
        WriteTotalTimeoutConstant: 0,
    };
    // SAFETY: an open handle and a valid struct.
    check(unsafe { SetCommTimeouts(file, &timeouts) })
        .map_err(|e| Error::system(&e, "setting the port's timeouts"))?;
    serial.notice = Notice::register(file, waker.0);
    Ok(serial)
}

const DTR_SHIFT: u32 = 4;
const RTS_SHIFT: u32 = 12;
const BINARY: u32 = 1;
const PARITY_CHECK: u32 = 1 << 1;
const CTS_FLOW: u32 = 1 << 2;
const XOFF_OUT: u32 = 1 << 8;
const XOFF_IN: u32 = 1 << 9;
/// fBinary through fAbortOnError; the bits above them are reserved.
const FLAGS: u32 = 0x7fff;
const RTS_HANDSHAKE: u32 = 2;

/// Writes `s` into `dcb`, keeping its reserved fields.
pub(crate) fn fill_dcb(dcb: &mut DCB, s: &Settings, dtr: bool, rts: bool) {
    let mut bits = dcb._bitfield & !FLAGS;
    bits |= BINARY;
    if s.parity != Parity::None {
        bits |= PARITY_CHECK;
    }
    bits |= u32::from(dtr) << DTR_SHIFT;
    match s.flow {
        Flow::Hardware => bits |= CTS_FLOW | RTS_HANDSHAKE << RTS_SHIFT,
        Flow::Software => bits |= XOFF_OUT | XOFF_IN | u32::from(rts) << RTS_SHIFT,
        Flow::None => bits |= u32::from(rts) << RTS_SHIFT,
    }
    dcb.DCBlength = size_of::<DCB>() as u32;
    dcb._bitfield = bits;
    dcb.BaudRate = s.baud_rate;
    dcb.ByteSize = s.data_bits;
    dcb.Parity = match s.parity {
        Parity::None => NOPARITY,
        Parity::Odd => ODDPARITY,
        Parity::Even => EVENPARITY,
        Parity::Mark => MARKPARITY,
        Parity::Space => SPACEPARITY,
    };
    dcb.StopBits = if s.stop_bits == 2 {
        TWOSTOPBITS
    } else {
        ONESTOPBIT
    };
    dcb.XonChar = 0x11;
    dcb.XoffChar = 0x13;
    dcb.ErrorChar = 0;
    dcb.EofChar = 0;
    dcb.EvtChar = 0;
}

pub(crate) fn from_dcb(dcb: &DCB) -> Settings {
    let bits = dcb._bitfield;
    let flow = if bits & CTS_FLOW != 0 || (bits >> RTS_SHIFT) & 3 == RTS_HANDSHAKE {
        Flow::Hardware
    } else if bits & (XOFF_OUT | XOFF_IN) != 0 {
        Flow::Software
    } else {
        Flow::None
    };
    Settings {
        baud_rate: dcb.BaudRate,
        data_bits: dcb.ByteSize,
        parity: match dcb.Parity {
            ODDPARITY => Parity::Odd,
            EVENPARITY => Parity::Even,
            MARKPARITY => Parity::Mark,
            SPACEPARITY => Parity::Space,
            _ => Parity::None,
        },
        stop_bits: if dcb.StopBits == ONESTOPBIT { 1 } else { 2 },
        flow,
    }
}

impl Serial {
    fn state(&self) -> io::Result<DCB> {
        // SAFETY: DCB is plain data the call fills.
        let mut dcb: DCB = unsafe { std::mem::zeroed() };
        dcb.DCBlength = size_of::<DCB>() as u32;
        check(unsafe { GetCommState(self.file, &mut dcb) })?;
        Ok(dcb)
    }

    fn escape(&self, function: u32) -> io::Result<()> {
        // SAFETY: an open handle.
        check(unsafe { EscapeCommFunction(self.file, function) })
    }
}

impl Device for Serial {
    fn current(&mut self) -> io::Result<Settings> {
        Ok(from_dcb(&self.state()?))
    }

    fn apply(&mut self, settings: &Settings) -> io::Result<Settings> {
        let mut dcb = self.state()?;
        fill_dcb(&mut dcb, settings, self.dtr, self.rts);
        // SAFETY: an open handle and a filled DCB.
        check(unsafe { SetCommState(self.file, &dcb) })?;
        self.current()
    }

    fn set_lines(&mut self, lines: &Lines) -> io::Result<()> {
        let dtr = lines.data_terminal_ready;
        let rts = lines.request_to_send;
        if dtr.is_some() || rts.is_some() {
            // usbser.sys takes an RTS change only from the DCB, so both go there first.
            let mut dcb = self.state()?;
            let mut bits = dcb._bitfield;
            if let Some(on) = dtr {
                bits = bits & !(3 << DTR_SHIFT) | u32::from(on) << DTR_SHIFT;
            }
            let handshake = (bits >> RTS_SHIFT) & 3 == RTS_HANDSHAKE;
            if let (Some(on), false) = (rts, handshake) {
                bits = bits & !(3 << RTS_SHIFT) | u32::from(on) << RTS_SHIFT;
            }
            dcb._bitfield = bits;
            // SAFETY: an open handle and the DCB the driver gave.
            check(unsafe { SetCommState(self.file, &dcb) })?;
        }
        if let Some(on) = dtr {
            self.escape(if on { SETDTR } else { CLRDTR })?;
            self.dtr = on;
        }
        if let Some(on) = rts {
            self.escape(if on { SETRTS } else { CLRRTS })?;
            self.rts = on;
        }
        if let Some(on) = lines.brk {
            // SAFETY: an open handle.
            check(unsafe {
                if on {
                    SetCommBreak(self.file)
                } else {
                    ClearCommBreak(self.file)
                }
            })?;
        }
        Ok(())
    }

    fn open_lines(&mut self, _config: &Config) -> io::Result<()> {
        // The DCB applied at open already holds them.
        Ok(())
    }

    fn signals(&mut self) -> io::Result<Signals> {
        let mut status = 0u32;
        // SAFETY: an open handle and an out pointer.
        check(unsafe { GetCommModemStatus(self.file, &mut status) })?;
        Ok(Signals {
            clear_to_send: status & MS_CTS_ON != 0,
            data_set_ready: status & MS_DSR_ON != 0,
            data_carrier_detect: status & MS_RLSD_ON != 0,
            ring_indicator: status & MS_RING_ON != 0,
        })
    }

    fn flush(&mut self, which: Buffers) -> io::Result<()> {
        let flags = match which {
            Buffers::Input => PURGE_RXCLEAR,
            Buffers::Output => PURGE_TXCLEAR,
            Buffers::Both => PURGE_RXCLEAR | PURGE_TXCLEAR,
        };
        // SAFETY: an open handle.
        check(unsafe { PurgeComm(self.file, flags) })
    }

    fn drained(&mut self) -> io::Result<bool> {
        if self.write.flight == Flight::Flying {
            return Ok(false);
        }
        let mut errors = 0u32;
        // SAFETY: COMSTAT is plain data the call fills.
        let mut stat: COMSTAT = unsafe { std::mem::zeroed() };
        check(unsafe { ClearCommError(self.file, &mut errors, &mut stat) })?;
        Ok(stat.cbOutQue == 0)
    }

    fn begin_read(&mut self, max: usize) -> io::Result<()> {
        let max = max.min(64 * 1024);
        self.read.buf.resize(max, 0);
        self.read.arm();
        // SAFETY: the buffer and OVERLAPPED stay where they are until the call is reaped.
        let ok = unsafe {
            ReadFile(
                self.file,
                self.read.buf.as_mut_ptr(),
                max as u32,
                std::ptr::null_mut(),
                &mut *self.read.overlapped,
            )
        };
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(last());
        }
        self.read.flight = Flight::Flying;
        Ok(())
    }

    fn begin_write(&mut self, data: &[u8]) -> io::Result<()> {
        self.write.buf.clear();
        self.write
            .buf
            .extend_from_slice(&data[..data.len().min(64 * 1024)]);
        self.write.arm();
        // SAFETY: as for reads.
        let ok = unsafe {
            WriteFile(
                self.file,
                self.write.buf.as_ptr(),
                self.write.buf.len() as u32,
                std::ptr::null_mut(),
                &mut *self.write.overlapped,
            )
        };
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(last());
        }
        self.write.flight = Flight::Flying;
        Ok(())
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Ready {
        let mut ready = Ready::default();
        if !self.retired.is_empty() {
            self.reap();
        }
        let gone = |s: &Serial| s.notice.as_ref().is_some_and(Notice::gone);
        if gone(self) {
            ready.gone = true;
            return ready;
        }
        let mut handles = vec![self.wake];
        if self.read.flight == Flight::Flying {
            handles.push(self.read.event);
        }
        if self.write.flight == Flight::Flying {
            handles.push(self.write.event);
        }
        let mut ms = timeout.map_or(INFINITE, |t| {
            t.as_nanos()
                .div_ceil(1_000_000)
                .min(u128::from(INFINITE - 1)) as u32
        });
        if self.notice.is_none() {
            ms = ms.min(PROBE_MS);
        }
        // Retired calls' events are not waited on: they are looked at again this often.
        if !self.retired.is_empty() {
            ms = ms.min(RETIRED_MS);
        }
        if !self.late.is_empty() {
            ms = 0;
        }
        // SAFETY: every handle is an open event.
        let woke = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms) };
        if woke == WAIT_TIMEOUT && self.notice.is_none() {
            let mut status = 0u32;
            // SAFETY: an open handle and an out pointer.
            if let Err(e) = check(unsafe { GetCommModemStatus(self.file, &mut status) })
                && is_gone(&e)
            {
                ready.gone = true;
                return ready;
            }
        }
        if self.read.flight == Flight::Flying
            && let Some(r) = self.read.result(self.file, false)
        {
            ready.read = Some(r.map(|n| self.read.buf[..n].to_vec()));
        }
        if self.write.flight == Flight::Flying
            && let Some(r) = self.write.result(self.file, false)
        {
            ready.written = Some(r);
        }
        ready.gone = gone(self);
        ready
    }

    fn cancel_read(&mut self) -> Vec<u8> {
        let n = self
            .read
            .cancel(self.file, true, &mut self.retired)
            .min(self.read.buf.len());
        self.read.buf[..n].to_vec()
    }

    fn cancel_write(&mut self) -> usize {
        self.write.cancel(self.file, false, &mut self.retired)
    }

    fn late_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.late)
    }

    fn is_gone(&self, e: &io::Error) -> bool {
        is_gone(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Field;

    #[test]
    fn settings_survive_a_dcb() {
        for parity in [
            Parity::None,
            Parity::Even,
            Parity::Odd,
            Parity::Mark,
            Parity::Space,
        ] {
            for flow in [Flow::None, Flow::Hardware, Flow::Software] {
                for (data_bits, stop_bits) in [(5, 1), (7, 2), (8, 1), (8, 2)] {
                    let s = Settings {
                        baud_rate: 250_000,
                        data_bits,
                        parity,
                        stop_bits,
                        flow,
                    };
                    // SAFETY: DCB is plain data.
                    let mut dcb: DCB = unsafe { std::mem::zeroed() };
                    dcb._bitfield = 0xdead_0000 & !FLAGS;
                    fill_dcb(&mut dcb, &s, false, true);
                    assert_eq!(from_dcb(&dcb), s);
                    assert_eq!(dcb._bitfield & !FLAGS, 0xdead_0000 & !FLAGS);
                    assert_eq!(dcb._bitfield & BINARY, BINARY);
                }
            }
        }
    }

    #[test]
    fn the_lines_go_into_the_dcb_unless_rts_drives_the_flow() {
        let base = Settings::new(9600);
        // SAFETY: DCB is plain data.
        let mut dcb: DCB = unsafe { std::mem::zeroed() };
        for (dtr, rts) in [(false, false), (true, false), (false, true), (true, true)] {
            fill_dcb(&mut dcb, &base, dtr, rts);
            assert_eq!((dcb._bitfield >> DTR_SHIFT) & 3, u32::from(dtr));
            assert_eq!((dcb._bitfield >> RTS_SHIFT) & 3, u32::from(rts));
            let hardware = base.with(
                Field::FlowControl,
                &Settings {
                    flow: Flow::Hardware,
                    ..base
                },
            );
            fill_dcb(&mut dcb, &hardware, dtr, rts);
            assert_eq!((dcb._bitfield >> RTS_SHIFT) & 3, RTS_HANDSHAKE);
        }
    }
}
