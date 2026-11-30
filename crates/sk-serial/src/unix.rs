//! Linux and macOS: a tty opened without blocking, in raw mode, held with TIOCEXCL and flock.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::port::{Config, Device, Ready};
#[cfg(target_os = "linux")]
use crate::settings::Rs485;
use crate::settings::{Buffers, Lines, Settings, Signals};
use crate::{Code, Error, Result, Target};

#[cfg(target_os = "linux")]
#[path = "unix/linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "unix/macos.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "unix/linux_ports.rs"]
mod ports;
#[cfg(target_os = "macos")]
#[path = "unix/macos_ports.rs"]
mod ports;

pub(crate) use os::Waker;
pub(crate) use ports::{ports, Source};

/// The largest single read() a read asks of the driver.
const CHUNK: usize = 64 * 1024;

fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

fn errno_is(e: &io::Error, codes: &[libc::c_int]) -> bool {
    e.raw_os_error().is_some_and(|c| codes.contains(&c))
}

pub(crate) fn is_unsupported(e: &io::Error) -> bool {
    errno_is(
        e,
        &[libc::ENOTTY, libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP],
    )
}

fn is_gone(e: &io::Error) -> bool {
    errno_is(e, &[libc::EIO, libc::ENXIO, libc::ENODEV])
}

fn not_a_port(detail: impl Into<String>) -> Error {
    Error::new(Code::Forbidden, detail)
}

fn missing(e: &io::Error) -> Error {
    if e.kind() == io::ErrorKind::NotFound {
        Error::new(Code::NotFound, "there is no such port").with_os(e)
    } else {
        Error::system(e, "finding the port")
    }
}

/// The port at `given`, checked before anything opens it: a path under /dev whose real path is
/// also there, and a tty with a device behind it. No error names where a link leads.
pub(crate) fn locate(given: &str, usb: bool) -> Result<Target> {
    if !crate::unix_name_ok(given) {
        return Err(not_a_port(
            "a port is an absolute path under /dev, without \".\" or \"..\"",
        ));
    }
    let real = std::fs::canonicalize(given).map_err(|e| missing(&e))?;
    let Some(real) = real.to_str().map(str::to_string) else {
        return Err(not_a_port("the path leads to a name that is not text"));
    };
    if !crate::unix_name_ok(&real) {
        return Err(not_a_port("the path leads out of /dev"));
    }
    let meta = std::fs::metadata(&real).map_err(|e| missing(&e))?;
    if !meta.file_type().is_char_device() {
        return Err(not_a_port("it is not a device"));
    }
    os::is_port(&real, meta.rdev())?;
    Ok(Target {
        given: given.to_string(),
        usb: if usb {
            ports::usb_of(&real, meta.rdev())
        } else {
            None
        },
        aliases: ports::aliases_of(&real),
        real,
        device: meta.rdev(),
    })
}

pub(crate) struct Serial {
    fd: OwnedFd,
    wake: RawFd,
    notify: RawFd,
    read_max: Option<usize>,
    out: Vec<u8>,
    writing: bool,
    /// macOS: a speed only IOSSIOSPEED sets, which tcgetattr does not report.
    custom_baud: Option<u32>,
    /// A `tcdrain` on a helper thread.
    drainer: Option<Drained>,
    next_probe: Instant,
    /// The RS-485 state before this port first changed it; it outlives the descriptor.
    #[cfg(target_os = "linux")]
    rs485_before: Option<crate::rs485::Raw>,
}

impl Drop for Serial {
    fn drop(&mut self) {
        // What is still to go out goes before direction control does, or its tail would leave
        // the UART with no one driving the transceiver.
        #[cfg(target_os = "linux")]
        if let Some(before) = &self.rs485_before {
            // SAFETY: a plain call on the open descriptor.
            unsafe { libc::tcflush(self.raw(), libc::TCOFLUSH) };
            let _ = os::set_rs485(self.raw(), before);
        }
        // SAFETY: the descriptor is open until `fd` drops after this.
        unsafe {
            if self.drainer.as_ref().is_some_and(|d| d.lock().is_none()) {
                // Lets the helper's tcdrain return; until it does, its duplicate keeps the
                // device open, which a reopen only meets in that short moment.
                libc::tcflush(self.fd.as_raw_fd(), libc::TCOFLUSH);
            }
            libc::ioctl(self.fd.as_raw_fd(), os::TIOCNXCL);
        }
    }
}

/// What a helper's `tcdrain` answered, once it has.
#[derive(Clone, Default)]
struct Drained(Arc<Mutex<Option<io::Result<()>>>>);

impl Drained {
    fn lock(&self) -> MutexGuard<'_, Option<io::Result<()>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn duplicate(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: fcntl makes a new descriptor, owned by what it returns.
    let new = cvt(unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) })?;
    Ok(unsafe { OwnedFd::from_raw_fd(new) })
}

/// Opens the real path of `target` without following a link, and checks by device number that
/// it is still the port that was checked, by its real path and by the path given.
pub(crate) fn open(target: &Target, waker: &Waker, config: &Config) -> Result<Serial> {
    let path = CString::new(target.real.as_bytes())
        .map_err(|_| not_a_port("the path holds a NUL character"))?;
    let flags =
        libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: `path` is a valid C string.
    let raw = unsafe { libc::open(path.as_ptr(), flags) };
    if raw < 0 {
        let e = io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::EBUSY) => {
                Error::new(Code::Busy, "another program holds the port").with_os(&e)
            }
            Some(libc::ELOOP) => {
                not_a_port("the port was replaced by a link while it was opened").with_os(&e)
            }
            _ if e.kind() == io::ErrorKind::NotFound => missing(&e),
            _ => Error::system(&e, "opening the port"),
        });
    }
    // SAFETY: `raw` was just opened and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    os::fits(raw)?;
    os::fits(waker.fd())?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `st` is a valid out pointer.
    cvt(unsafe { libc::fstat(raw, &mut st) })
        .map_err(|e| Error::system(&e, "checking the port"))?;
    let swapped = || not_a_port("the port changed between the check and the open");
    if st.st_rdev as u64 != target.device {
        return Err(swapped());
    }
    if target.given != target.real {
        let again = std::fs::canonicalize(&target.given)
            .and_then(std::fs::metadata)
            .map_err(|_| swapped())?;
        if again.rdev() != target.device {
            return Err(swapped());
        }
    }
    // A device number outlives its device: another adapter plugged in between may get it.
    if config.usb && !crate::Usb::same(&target.usb, &ports::usb_of(&target.real, st.st_rdev as u64))
    {
        return Err(swapped());
    }
    // SAFETY: ioctl and flock on a descriptor this function owns.
    unsafe {
        let exclusive = match cvt(libc::ioctl(raw, os::TIOCEXCL)) {
            Ok(_) => true,
            Err(e) if is_unsupported(&e) => false,
            Err(e) => return Err(Error::system(&e, "taking the port for this app")),
        };
        if let Err(e) = cvt(libc::flock(raw, libc::LOCK_EX | libc::LOCK_NB)) {
            return Err(if e.kind() == io::ErrorKind::WouldBlock {
                if exclusive {
                    libc::ioctl(raw, os::TIOCNXCL);
                }
                Error::new(Code::Busy, "another program holds the port").with_os(&e)
            } else {
                Error::system(&e, "locking the port")
            });
        }
    }
    Ok(Serial {
        fd,
        wake: waker.fd(),
        notify: waker.notify_fd(),
        read_max: None,
        out: Vec::new(),
        writing: false,
        custom_baud: None,
        drainer: None,
        next_probe: Instant::now(),
        #[cfg(target_os = "linux")]
        rs485_before: None,
    })
}

#[cfg(target_os = "linux")]
fn rs485_error(e: &io::Error) -> Error {
    if is_gone(e) {
        return Error::gone();
    }
    if is_unsupported(e) {
        return crate::rs485::unsupported().with_os(e);
    }
    Error::system(e, "setting RS-485")
}

impl Serial {
    fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// For a driver that cannot tell whether its last byte left: `tcdrain`, which blocks, runs
    /// on a helper that wakes the port thread; one at a time, and drains wait for the same one.
    fn drained_on_helper(&mut self) -> io::Result<bool> {
        if let Some(done) = &self.drainer {
            let Some(r) = done.lock().take() else {
                return Ok(false);
            };
            self.drainer = None;
            return r.map(|()| true);
        }
        let fd = duplicate(self.raw())?;
        let wake = duplicate(self.notify)?;
        let done = Drained::default();
        let told = done.clone();
        std::thread::Builder::new()
            .name("skathi-serial-drain".into())
            .spawn(move || {
                let r = loop {
                    // SAFETY: a plain call on a descriptor this thread owns.
                    match cvt(unsafe { libc::tcdrain(fd.as_raw_fd()) }) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        r => break r.map(|_| ()),
                    }
                };
                *told.lock() = Some(r);
                let one = 1u64;
                // SAFETY: writes 8 bytes from a local to a descriptor this thread owns.
                unsafe { libc::write(wake.as_raw_fd(), (&one as *const u64).cast(), 8) };
            })?;
        self.drainer = Some(done);
        Ok(false)
    }

    fn modem(&self, request: os::Request, bits: libc::c_int) -> io::Result<()> {
        // SAFETY: the request takes a pointer to an int.
        cvt(unsafe { libc::ioctl(self.raw(), request, &bits as *const libc::c_int) }).map(|_| ())
    }
}

impl Device for Serial {
    fn current(&mut self) -> io::Result<Settings> {
        let mut s = os::current(self.raw())?;
        if let Some(baud) = self.custom_baud {
            s.baud_rate = baud;
        }
        Ok(s)
    }

    fn apply(&mut self, settings: &Settings) -> io::Result<Settings> {
        self.custom_baud = os::apply(self.raw(), settings)?;
        self.current()
    }

    fn set_lines(&mut self, lines: &Lines) -> io::Result<()> {
        let (mut on, mut off) = (0, 0);
        for (want, bit) in [
            (lines.data_terminal_ready, os::TIOCM_DTR),
            (lines.request_to_send, os::TIOCM_RTS),
        ] {
            match want {
                Some(true) => on |= bit,
                Some(false) => off |= bit,
                None => {}
            }
        }
        if on != 0 {
            self.modem(os::TIOCMBIS, on)?;
        }
        if off != 0 {
            self.modem(os::TIOCMBIC, off)?;
        }
        if let Some(brk) = lines.brk {
            let request = if brk { os::TIOCSBRK } else { os::TIOCCBRK };
            // SAFETY: the break requests take no argument.
            cvt(unsafe { libc::ioctl(self.raw(), request) })?;
        }
        Ok(())
    }

    fn open_lines(&mut self, config: &Config) -> io::Result<()> {
        let mut off = 0;
        if !config.data_terminal_ready {
            off |= os::TIOCM_DTR;
        }
        if !config.request_to_send {
            off |= os::TIOCM_RTS;
        }
        if off != 0 {
            self.modem(os::TIOCMBIC, off)?;
        }
        Ok(())
    }

    fn signals(&mut self) -> io::Result<Signals> {
        let mut bits: libc::c_int = 0;
        // SAFETY: TIOCMGET writes an int.
        cvt(unsafe { libc::ioctl(self.raw(), os::TIOCMGET, &mut bits as *mut libc::c_int) })?;
        Ok(Signals {
            clear_to_send: bits & os::TIOCM_CTS != 0,
            data_set_ready: bits & os::TIOCM_DSR != 0,
            data_carrier_detect: bits & os::TIOCM_CAR != 0,
            ring_indicator: bits & os::TIOCM_RNG != 0,
        })
    }

    fn flush(&mut self, which: Buffers) -> io::Result<()> {
        let queue = match which {
            Buffers::Input => libc::TCIFLUSH,
            Buffers::Output => libc::TCOFLUSH,
            Buffers::Both => libc::TCIOFLUSH,
        };
        // SAFETY: plain call on an open descriptor.
        cvt(unsafe { libc::tcflush(self.raw(), queue) }).map(|_| ())
    }

    fn drained(&mut self) -> io::Result<bool> {
        if self.writing {
            return Ok(false);
        }
        let mut n: libc::c_int = 0;
        // SAFETY: TIOCOUTQ writes an int.
        cvt(unsafe { libc::ioctl(self.raw(), os::TIOCOUTQ, &mut n as *mut libc::c_int) })?;
        if n > 0 {
            return Ok(false);
        }
        match os::shifter_empty(self.raw())? {
            Some(empty) => Ok(empty),
            None => self.drained_on_helper(),
        }
    }

    fn begin_read(&mut self, max: usize) -> io::Result<()> {
        self.read_max = Some(max.min(CHUNK));
        Ok(())
    }

    fn begin_write(&mut self, data: &[u8]) -> io::Result<()> {
        self.out.clear();
        self.out.extend_from_slice(&data[..data.len().min(CHUNK)]);
        self.writing = true;
        Ok(())
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Ready {
        let mut ready = Ready::default();
        let seen = match os::wait(
            self.raw(),
            self.wake,
            self.read_max.is_some(),
            self.writing,
            timeout,
            &mut self.next_probe,
        ) {
            Ok(seen) => seen,
            Err(e) => {
                ready.gone = is_gone(&e);
                return ready;
            }
        };
        if seen.readable {
            if let Some(max) = self.read_max {
                let mut buf = vec![0u8; max];
                // SAFETY: `buf` holds `max` bytes.
                let n = unsafe { libc::read(self.raw(), buf.as_mut_ptr().cast(), max) };
                if n > 0 {
                    buf.truncate(n as usize);
                    self.read_max = None;
                    ready.read = Some(Ok(buf));
                } else if n == 0 {
                    ready.gone = true;
                } else {
                    let e = io::Error::last_os_error();
                    if is_gone(&e) {
                        ready.gone = true;
                    } else if !matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) {
                        self.read_max = None;
                        ready.read = Some(Err(e));
                    }
                }
            }
        }
        if seen.writable && self.writing {
            // SAFETY: `out` holds its length in bytes.
            let n = unsafe { libc::write(self.raw(), self.out.as_ptr().cast(), self.out.len()) };
            if n >= 0 {
                self.writing = false;
                ready.written = Some(Ok(n as usize));
            } else {
                let e = io::Error::last_os_error();
                if is_gone(&e) {
                    ready.gone = true;
                } else if !matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) {
                    self.writing = false;
                    ready.written = Some(Err(e));
                }
            }
        }
        if seen.hangup {
            ready.gone = true;
        }
        ready
    }

    fn cancel_read(&mut self) -> Vec<u8> {
        self.read_max = None;
        Vec::new()
    }

    fn cancel_write(&mut self) -> usize {
        self.writing = false;
        0
    }

    fn is_gone(&self, e: &io::Error) -> bool {
        is_gone(e)
    }

    #[cfg(target_os = "linux")]
    fn has_rs485(&self) -> bool {
        true
    }

    #[cfg(target_os = "linux")]
    fn rs485_now(&mut self) -> io::Result<Option<Rs485>> {
        match os::get_rs485(self.raw()) {
            Ok(raw) => Ok(crate::rs485::found(&raw)),
            Err(e) if is_unsupported(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    #[cfg(target_os = "linux")]
    fn set_rs485(&mut self, want: Option<&Rs485>) -> Result<()> {
        let fd = self.raw();
        let now = os::get_rs485(fd).map_err(|e| rs485_error(&e))?;
        let ask = crate::rs485::wanted(&now, want);
        self.rs485_before.get_or_insert(now);
        if let Err(e) = os::set_rs485(fd, &ask) {
            // The driver has RS-485, as TIOCGRS485 answered, but refuses these options
            // (sc16is7xx a delay after sending, max310x a delay over 15 ms).
            if errno_is(&e, &[libc::EINVAL, libc::ERANGE]) {
                return Err(Error::new(
                    Code::NotSupported,
                    "the driver has RS-485 but does not take these rs485 options; the port keeps the RS-485 state it had",
                )
                .with_os(&e));
            }
            return Err(rs485_error(&e));
        }
        let got = match os::get_rs485(fd) {
            Ok(got) => got,
            Err(e) => {
                let mut error = rs485_error(&e);
                if error.code != Code::Gone {
                    let back = if os::set_rs485(fd, &now).is_ok() {
                        "; the RS-485 state before it is put back"
                    } else {
                        "; the RS-485 state before it could not be put back"
                    };
                    error.detail.push_str(back);
                }
                return Err(error);
            }
        };
        if let Some(option) = crate::rs485::refused(&ask, &got) {
            let state = if os::set_rs485(fd, &now).is_ok() {
                "the RS-485 state before it is put back".to_string()
            } else {
                let on = if crate::rs485::found(&got).is_some() {
                    "on"
                } else {
                    "off"
                };
                format!("the RS-485 state before it could not be put back, and RS-485 is {on} as the driver took it")
            };
            return Err(Error::new(
                Code::NotSupported,
                format!("the driver does not take {option}; {state}"),
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Seen {
    readable: bool,
    writable: bool,
    hangup: bool,
}

#[cfg(test)]
mod tests;
