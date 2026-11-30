//! Windows: each collection opened is a handle of its own, read with overlapped reads that are
//! always in flight; output and feature reports go to the handle of the collection that has them.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Register_Notification, CM_Unregister_Notification, CM_NOTIFY_ACTION,
    CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE, CR_SUCCESS, HCMNOTIFICATION,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_FlushQueue;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_BAD_COMMAND, ERROR_DEVICE_NOT_CONNECTED,
    ERROR_DEVICE_REMOVED, ERROR_FILE_NOT_FOUND, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING,
    ERROR_NO_SUCH_DEVICE, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, GENERIC_READ,
    GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile, FILE_FLAG_OVERLAPPED};
use windows_sys::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, DeviceIoControl, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};

use crate::descriptor::Kind;
use crate::device::{Backend, Call, Calls, Next, Reader, Stopper};
use crate::{Code, DeviceInfo, Error, Result};

mod devices;
mod kdr;

use devices::{attributes, caps, File};
pub(crate) use devices::{devices, Source};

const IOCTL_HID_SET_FEATURE: u32 = 0xb0191;
const IOCTL_HID_GET_FEATURE: u32 = 0xb0192;
/// How long a cancelled call may take to end before it is left to the driver.
const CANCEL_WAIT_MS: u32 = 1000;
/// How often a call that waits looks whether it was given up on.
const SLICE_MS: u32 = 50;
/// Reads waited on at once: WaitForMultipleObjects takes 64 handles, two of them the stop and the
/// removal events.
const MOST_READS: usize = 62;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last() -> io::Error {
    io::Error::last_os_error()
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

/// An event handle, closed on drop.
pub(crate) struct Waker(pub(crate) HANDLE);

// SAFETY: an event handle may be signalled from any thread.
unsafe impl Send for Waker {}
// SAFETY: as above.
unsafe impl Sync for Waker {}

impl Waker {
    pub(crate) fn new() -> io::Result<Waker> {
        event(false).map(Waker)
    }

    fn manual() -> io::Result<Waker> {
        event(true).map(Waker)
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

fn is_gone(e: &io::Error) -> bool {
    e.raw_os_error().is_some_and(|c| {
        [
            ERROR_DEVICE_NOT_CONNECTED,
            ERROR_DEVICE_REMOVED,
            ERROR_NO_SUCH_DEVICE,
            ERROR_BAD_COMMAND,
        ]
        .contains(&(c as u32))
    })
}

/// A call with its OVERLAPPED and buffer, which stay put while the driver has them.
struct Io {
    overlapped: Box<OVERLAPPED>,
    event: Waker,
    buf: Vec<u8>,
    flying: bool,
}

impl Io {
    fn new() -> io::Result<Io> {
        Ok(Io {
            // SAFETY: an all-zero OVERLAPPED is valid.
            overlapped: Box::new(unsafe { std::mem::zeroed() }),
            event: Waker::manual()?,
            buf: Vec::new(),
            flying: false,
        })
    }

    fn arm(&mut self) -> *mut OVERLAPPED {
        // SAFETY: an all-zero OVERLAPPED is valid; the event is ours.
        *self.overlapped = unsafe { std::mem::zeroed() };
        self.overlapped.hEvent = self.event.0;
        // SAFETY: as above.
        unsafe { ResetEvent(self.event.0) };
        &mut *self.overlapped
    }

    /// After a call that may have gone pending: whether it is in flight.
    fn started(&mut self, ok: i32) -> io::Result<()> {
        // SAFETY: plain call.
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(last());
        }
        self.flying = true;
        Ok(())
    }

    /// What finished, or `None` while it is in flight.
    fn result(&mut self, file: HANDLE) -> Option<io::Result<usize>> {
        let mut n = 0u32;
        // SAFETY: the OVERLAPPED is the one the call was made with.
        let ok = unsafe { GetOverlappedResult(file, &*self.overlapped, &mut n, 0) };
        if ok == 0 {
            // SAFETY: plain call.
            let code = unsafe { GetLastError() };
            if code == ERROR_IO_INCOMPLETE {
                return None;
            }
            self.flying = false;
            return Some(Err(io::Error::from_raw_os_error(code as i32)));
        }
        self.flying = false;
        Some(Ok(n as usize))
    }

    /// Cancels the call in flight; one the driver does not end in time keeps its OVERLAPPED,
    /// buffer and event for good.
    fn cancel(&mut self, file: HANDLE) {
        if !self.flying {
            return;
        }
        self.flying = false;
        let mut n = 0u32;
        // SAFETY: the OVERLAPPED is the one the call was made with.
        let reaped = unsafe {
            CancelIoEx(file, &*self.overlapped);
            GetOverlappedResultEx(file, &*self.overlapped, &mut n, CANCEL_WAIT_MS, 0) != 0
                || !matches!(GetLastError(), WAIT_TIMEOUT | ERROR_IO_INCOMPLETE)
        };
        if reaped {
            return;
        }
        if let Ok(fresh) = Io::new() {
            std::mem::forget(std::mem::replace(self, fresh));
        } else {
            std::mem::forget(std::mem::take(&mut self.buf));
            // SAFETY: as in `new`.
            let old = std::mem::replace(
                &mut self.overlapped,
                Box::new(unsafe { std::mem::zeroed() }),
            );
            std::mem::forget(old);
        }
    }

    /// Waits for the call in flight as `call` allows.
    fn finish(&mut self, file: HANDLE, call: &Call) -> io::Result<usize> {
        loop {
            if let Some(r) = self.result(file) {
                return r;
            }
            let left = call.left();
            if (call.cancelled)() || left.is_some_and(|l| l.is_zero()) {
                self.cancel(file);
                return Err(io::ErrorKind::TimedOut.into());
            }
            let ms = left.map_or(SLICE_MS, |l| (l.as_millis().max(1) as u32).min(SLICE_MS));
            // SAFETY: an open event.
            unsafe { WaitForSingleObject(self.event.0, ms) };
        }
    }
}

/// A collection opened for reading and writing.
struct Col {
    file: File,
    collection: crate::Collection,
    lengths: [usize; 3],
}

// SAFETY: a file handle may be used from any thread; each thread has its own OVERLAPPEDs.
unsafe impl Send for Col {}
// SAFETY: as above.
unsafe impl Sync for Col {}

struct Cols {
    cols: Vec<Col>,
    numbered: bool,
}

impl Cols {
    fn of(&self, kind: Kind, id: u8) -> io::Result<&Col> {
        self.cols
            .iter()
            .find(|c| c.collection.reports(kind).iter().any(|r| r.id == id))
            .ok_or_else(|| io::Error::other("no open collection has the report"))
    }
}

/// `report` as the system takes it: led by the id, 0 if the device has none, and exactly as long
/// as the collection's reports of its kind. A longer buffer is cut to that length by the driver,
/// a shorter one refused.
fn wire(numbered: bool, length: usize, report: &[u8]) -> io::Result<Vec<u8>> {
    let at = usize::from(!numbered);
    if at + report.len() > length {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the report is longer than the collection's reports",
        ));
    }
    let mut buf = vec![0u8; length];
    buf[at..at + report.len()].copy_from_slice(report);
    Ok(buf)
}

fn opened(path: &str) -> Result<File> {
    File::open(path, GENERIC_READ | GENERIC_WRITE, FILE_FLAG_OVERLAPPED).map_err(|e| {
        match e.raw_os_error().map(|c| c as u32) {
            Some(ERROR_SHARING_VIOLATION) => {
                Error::new(Code::Busy, "another program holds the device").with_os(&e)
            }
            Some(ERROR_ACCESS_DENIED) => Error::new(
                Code::Denied,
                "Windows does not let this app open the device; it may hold it for itself",
            )
            .with_os(&e),
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => {
                Error::new(Code::NotFound, "the device is no longer there").with_os(&e)
            }
            _ => Error::system(&e, "opening the device"),
        }
    })
}

pub(crate) fn open(info: &DeviceInfo, keep: &[usize]) -> Result<Backend> {
    let changed = || {
        Error::new(
            Code::Forbidden,
            "the device changed between the check and the open",
        )
    };
    let reading = keep
        .iter()
        .filter(|&&i| info.collections.get(i).is_some_and(|c| !c.input.is_empty()))
        .count();
    if reading > MOST_READS {
        return Err(Error::new(
            Code::NotSupported,
            format!(
                "the device has {reading} collections with input reports, and Windows waits on at most {MOST_READS} at once; narrow the rule with usagePage"
            ),
        ));
    }
    let mut cols = Vec::new();
    for &i in keep {
        let collection = info.collections.get(i).ok_or_else(changed)?.clone();
        let path = collection.path.clone().ok_or_else(changed)?;
        let file = opened(&path)?;
        let ids = attributes(file.0).map_err(|e| Error::system(&e, "reading the device"))?;
        let c = caps(file.0).map_err(|e| Error::system(&e, "reading the device"))?;
        let listed = crate::Collection {
            path: None,
            ..collection.clone()
        };
        if ids != (info.vendor_id, info.product_id) || c.collection() != listed || c.blocked() {
            return Err(changed());
        }
        // SAFETY: an open handle.
        unsafe { HidD_FlushQueue(file.0) };
        cols.push(Col {
            file,
            collection,
            lengths: c.lengths,
        });
    }
    let cols = Arc::new(Cols {
        cols,
        numbered: info.numbered,
    });
    let stop = Arc::new(Waker::manual().map_err(|e| Error::system(&e, "opening the device"))?);
    let removed = Arc::new(Waker::manual().map_err(|e| Error::system(&e, "opening the device"))?);
    let notices: Vec<Notice> = cols
        .cols
        .iter()
        .filter_map(|c| Notice::register(c.file.0, removed.0))
        .collect();
    let mut reads = Vec::new();
    for (i, c) in cols.cols.iter().enumerate() {
        if c.lengths[0] > 0 && !c.collection.input.is_empty() {
            let mut io = Io::new().map_err(|e| Error::system(&e, "opening the device"))?;
            io.buf = vec![0; c.lengths[0]];
            reads.push((i, io));
        }
    }
    // Without a read waiting, only the notices would tell of an unplug.
    if reads.is_empty() && notices.len() < cols.cols.len() {
        return Err(Error::new(
            Code::NotSupported,
            "Windows takes no unplug notices for the device, and it has no input reports that would tell of one",
        ));
    }
    Ok(Backend {
        reader: Box::new(WinReader {
            _notices: notices,
            removed,
            cols: cols.clone(),
            reads,
            stop: stop.clone(),
            pending: VecDeque::new(),
        }),
        calls: Box::new(WinCalls {
            cols,
            io: Io::new().map_err(|e| Error::system(&e, "opening the device"))?,
        }),
        stopper: Box::new(WinStop(stop)),
        descriptor: None,
    })
}

struct WinStop(Arc<Waker>);

impl Stopper for WinStop {
    fn stop(&self) {
        self.0.wake();
    }
}

/// An unplug notice for an open handle: a collection with no input reports has no read that
/// would fail.
struct Notice {
    handle: HCMNOTIFICATION,
    wake: *mut HANDLE,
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
        // SAFETY: the context outlives the registration, which ends before it is freed, and the
        // event it names outlives the notice.
        unsafe { SetEvent(*(context as *const HANDLE)) };
    }
    0
}

impl Notice {
    fn register(file: HANDLE, wake: HANDLE) -> Option<Notice> {
        let wake = Box::into_raw(Box::new(wake));
        // SAFETY: an all-zero filter is valid; the fields set make it a handle filter.
        let mut filter: CM_NOTIFY_FILTER = unsafe { std::mem::zeroed() };
        filter.cbSize = size_of::<CM_NOTIFY_FILTER>() as u32;
        filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE;
        filter.u.DeviceHandle.hTarget = file;
        let mut handle: HCMNOTIFICATION = std::ptr::null_mut();
        // SAFETY: `wake` stays valid until the registration ends in Drop.
        let r =
            unsafe { CM_Register_Notification(&filter, wake.cast(), Some(on_notice), &mut handle) };
        if r != CR_SUCCESS {
            // SAFETY: never registered, so nothing else holds it.
            drop(unsafe { Box::from_raw(wake) });
            return None;
        }
        Some(Notice { handle, wake })
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        // SAFETY: unregistering waits for a callback in progress, after which none comes and the
        // context is ours.
        unsafe {
            CM_Unregister_Notification(self.handle);
            drop(Box::from_raw(self.wake));
        }
    }
}

struct WinReader {
    /// Ended before the handles they watch are closed and the event they set is.
    _notices: Vec<Notice>,
    removed: Arc<Waker>,
    cols: Arc<Cols>,
    reads: Vec<(usize, Io)>,
    stop: Arc<Waker>,
    pending: VecDeque<Vec<u8>>,
}

// SAFETY: the OVERLAPPEDs, buffers and notices belong to the reading thread alone.
unsafe impl Send for WinReader {}

impl Reader for WinReader {
    fn next(&mut self) -> Next {
        loop {
            if let Some(r) = self.pending.pop_front() {
                return Next::Report(r);
            }
            // SAFETY: an open event; a zero wait only looks.
            if unsafe { WaitForSingleObject(self.removed.0, 0) } == WAIT_OBJECT_0 {
                return Next::Gone;
            }
            for (i, io) in &mut self.reads {
                if io.flying {
                    continue;
                }
                let file = self.cols.cols[*i].file.0;
                let len = io.buf.len() as u32;
                let ov = io.arm();
                // SAFETY: the buffer and OVERLAPPED stay where they are until the read is reaped.
                let ok =
                    unsafe { ReadFile(file, io.buf.as_mut_ptr(), len, std::ptr::null_mut(), ov) };
                if io.started(ok).is_err() {
                    return Next::Gone;
                }
            }
            let mut handles = vec![self.stop.0, self.removed.0];
            handles.extend(self.reads.iter().map(|(_, io)| io.event.0));
            // SAFETY: every handle is an open event.
            let woke = unsafe {
                WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE)
            };
            if woke == WAIT_OBJECT_0 {
                return Next::Stopped;
            }
            // The removal notice, or a wait that failed, which no read would end.
            if woke == WAIT_OBJECT_0 + 1 || woke >= WAIT_OBJECT_0 + handles.len() as u32 {
                return Next::Gone;
            }
            for (i, io) in &mut self.reads {
                let file = self.cols.cols[*i].file.0;
                match io.result(file) {
                    None => {}
                    Some(Ok(n)) => {
                        let raw = &io.buf[..n.min(io.buf.len())];
                        let report = if self.cols.numbered {
                            raw.to_vec()
                        } else {
                            raw.get(1..).unwrap_or_default().to_vec()
                        };
                        if n > 0 {
                            self.pending.push_back(report);
                        }
                    }
                    Some(Err(_)) => return Next::Gone,
                }
            }
        }
    }
}

impl Drop for WinReader {
    fn drop(&mut self) {
        for (i, io) in &mut self.reads {
            io.cancel(self.cols.cols[*i].file.0);
        }
    }
}

struct WinCalls {
    cols: Arc<Cols>,
    io: Io,
}

// SAFETY: the OVERLAPPED and buffer belong to the calling thread alone.
unsafe impl Send for WinCalls {}

impl WinCalls {
    fn ioctl(&mut self, file: HANDLE, code: u32, input: bool, call: &Call) -> io::Result<usize> {
        let len = self.io.buf.len() as u32;
        let ptr = self.io.buf.as_mut_ptr();
        let ov = self.io.arm();
        // SAFETY: the buffer and OVERLAPPED stay where they are until the call is reaped.
        let ok = unsafe {
            if input {
                DeviceIoControl(
                    file,
                    code,
                    ptr.cast(),
                    len,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    ov,
                )
            } else {
                DeviceIoControl(
                    file,
                    code,
                    ptr.cast(),
                    len,
                    ptr.cast(),
                    len,
                    std::ptr::null_mut(),
                    ov,
                )
            }
        };
        self.io.started(ok)?;
        self.io.finish(file, call)
    }
}

impl Calls for WinCalls {
    fn output(&mut self, id: u8, report: &[u8], call: &Call) -> io::Result<()> {
        let cols = self.cols.clone();
        let col = cols.of(Kind::Output, id)?;
        self.io.buf = wire(cols.numbered, col.lengths[Kind::Output as usize], report)?;
        let len = self.io.buf.len() as u32;
        let ptr = self.io.buf.as_ptr();
        let ov = self.io.arm();
        // SAFETY: as for ioctl.
        let ok = unsafe { WriteFile(col.file.0, ptr, len, std::ptr::null_mut(), ov) };
        self.io.started(ok)?;
        self.io.finish(col.file.0, call).map(drop)
    }

    fn set_feature(&mut self, id: u8, report: &[u8], call: &Call) -> io::Result<()> {
        let cols = self.cols.clone();
        let col = cols.of(Kind::Feature, id)?;
        self.io.buf = wire(cols.numbered, col.lengths[Kind::Feature as usize], report)?;
        self.ioctl(col.file.0, IOCTL_HID_SET_FEATURE, true, call)
            .map(drop)
    }

    fn get_feature(&mut self, id: u8, len: usize, call: &Call) -> io::Result<Vec<u8>> {
        let cols = self.cols.clone();
        let col = cols.of(Kind::Feature, id)?;
        self.io.buf = wire(true, col.lengths[Kind::Feature as usize], &[id])?;
        self.ioctl(col.file.0, IOCTL_HID_GET_FEATURE, false, call)?;
        let raw = if cols.numbered {
            &self.io.buf[..]
        } else {
            &self.io.buf[1..]
        };
        Ok(raw[..len.min(raw.len())].to_vec())
    }

    fn is_gone(&self, e: &io::Error) -> bool {
        is_gone(e)
    }
}

#[cfg(test)]
mod tests {
    use super::wire;

    #[test]
    fn a_report_goes_out_exactly_as_long_as_its_collections_reports() {
        let mut numbered = vec![1];
        numbered.extend(1..=63);
        let buf = wire(true, 64, &numbered).unwrap();
        assert_eq!(buf, numbered);
        let buf = wire(true, 64, &[3, 9]).unwrap();
        assert_eq!((buf.len(), &buf[..3]), (64, &[3, 9, 0][..]));
        let buf = wire(false, 9, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(buf, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(wire(true, 64, &[1; 65]).is_err());
        assert!(wire(false, 9, &[1; 9]).is_err());
    }
}
