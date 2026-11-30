use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
use objc2_io_kit::{
    IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty, IOServiceGetMatchingServices,
    IOServiceMatching,
};

use super::{cvt, Seen};
use crate::settings::{Flow, Parity, Settings};
use crate::{Code, Error, Result};

pub(super) type Request = libc::c_ulong;

// <sys/ttycom.h>; libc leaves them out for Apple targets.
pub(super) const TIOCEXCL: Request = 0x2000_740d;
pub(super) const TIOCNXCL: Request = 0x2000_740e;
pub(super) const TIOCSBRK: Request = 0x2000_747b;
pub(super) const TIOCCBRK: Request = 0x2000_747a;
pub(super) const TIOCMGET: Request = 0x4004_746a;
pub(super) const TIOCMBIS: Request = 0x8004_746c;
pub(super) const TIOCMBIC: Request = 0x8004_746b;
pub(super) const TIOCOUTQ: Request = 0x4004_7473;
pub(super) const TIOCM_DTR: libc::c_int = 0x002;
pub(super) const TIOCM_RTS: libc::c_int = 0x004;
pub(super) const TIOCM_CTS: libc::c_int = 0x020;
pub(super) const TIOCM_CAR: libc::c_int = 0x040;
pub(super) const TIOCM_RNG: libc::c_int = 0x080;
pub(super) const TIOCM_DSR: libc::c_int = 0x100;
/// `_IOW('T', 2, speed_t)` of <IOKit/serial/ioss.h>.
const IOSSIOSPEED: Request = 0x8008_5402;

/// What `cfsetspeed` takes; any other speed goes through IOSSIOSPEED.
const STANDARD: &[u32] = &[
    50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 7200, 9600, 14400, 19200, 28800,
    38400, 57600, 76800, 115200, 230400,
];

/// `poll` does not work on devices on macOS: the port thread waits in `select`, on a pipe.
pub(crate) struct Waker {
    read: OwnedFd,
    write: OwnedFd,
}

impl Waker {
    pub(crate) fn new() -> io::Result<Waker> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` holds the two descriptors pipe() writes.
        cvt(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
        // SAFETY: both were just made and nothing else owns them.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in [&read, &write] {
            let raw = fd.as_raw_fd();
            // SAFETY: fcntl on descriptors owned here.
            unsafe {
                let flags = cvt(libc::fcntl(raw, libc::F_GETFL))?;
                cvt(libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK))?;
                cvt(libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC))?;
            }
        }
        Ok(Waker { read, write })
    }

    pub(crate) fn wake(&self) {
        let one = 1u8;
        // SAFETY: writes one byte; a full pipe already wakes the thread.
        unsafe { libc::write(self.write.as_raw_fd(), (&one as *const u8).cast(), 1) };
    }

    pub(super) fn fd(&self) -> RawFd {
        self.read.as_raw_fd()
    }

    /// The end a write to wakes the port thread.
    pub(super) fn notify_fd(&self) -> RawFd {
        self.write.as_raw_fd()
    }
}

fn wake_pipe_drain(fd: RawFd) {
    let mut buf = [0u8; 64];
    // SAFETY: reads into a local buffer from a nonblocking descriptor.
    while unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
}

/// The `key` of every IOSerialBSDClient: the device nodes IOKit made for serial ports.
fn bsd_nodes(key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let key = CFString::from_str(key);
    // SAFETY: a C string; the dictionary made is a CFMutableDictionary, which is a CFDictionary.
    let Some(matching) = (unsafe { IOServiceMatching(c"IOSerialBSDClient".as_ptr()) }) else {
        return out;
    };
    let matching = unsafe { CFRetained::cast_unchecked::<CFDictionary>(matching) };
    let mut iterator = 0;
    // SAFETY: the lookup consumes the dictionary and writes the iterator, released below.
    if unsafe { IOServiceGetMatchingServices(0, Some(matching), &mut iterator) } != 0 {
        return out;
    }
    loop {
        let service = IOIteratorNext(iterator);
        if service == 0 {
            break;
        }
        // SAFETY: a live registry entry and a string key.
        let value = unsafe { IORegistryEntryCreateCFProperty(service, Some(&key), None, 0) };
        if let Some(name) = value.and_then(|v| v.downcast::<CFString>().ok()) {
            out.push(name.to_string());
        }
        IOObjectRelease(service);
    }
    IOObjectRelease(iterator);
    out
}

/// A callout node (/dev/cu.*) of an IOSerialBSDClient. Its dial-in twin, /dev/tty.*, waits for
/// carrier before it opens.
pub(super) fn is_port(real: &str, _device: u64) -> Result<()> {
    if bsd_nodes("IOCalloutDevice").iter().any(|n| n == real) {
        return Ok(());
    }
    if real.starts_with("/dev/tty.") && bsd_nodes("IODialinDevice").iter().any(|n| n == real) {
        return Err(Error::new(
            Code::Forbidden,
            "a /dev/tty.* node waits for a carrier before it opens; use its /dev/cu.* twin",
        ));
    }
    Err(Error::new(
        Code::Forbidden,
        "it is not a serial port: IOKit has no serial device for it",
    ))
}

/// macOS drivers have no call for the shift register: `tcdrain` on a helper tells.
pub(super) fn shifter_empty(_fd: RawFd) -> io::Result<Option<bool>> {
    Ok(None)
}

/// `select` takes descriptors below FD_SETSIZE only.
pub(super) fn fits(fd: RawFd) -> Result<()> {
    if fd < libc::FD_SETSIZE as RawFd {
        return Ok(());
    }
    Err(Error::new(
        Code::System,
        "the process has too many files open to wait on the port",
    ))
}

/// How long an idle port waits before it asks the driver whether the device is still there:
/// `select` reports an unplugged device only to a read.
const PROBE: Duration = Duration::from_secs(1);

/// `next_probe` is when the next probe is due, kept across calls so wakes cannot put it off.
pub(super) fn wait(
    fd: RawFd,
    wake: RawFd,
    read: bool,
    write: bool,
    timeout: Option<Duration>,
    next_probe: &mut Instant,
) -> io::Result<Seen> {
    let to_probe = next_probe.saturating_duration_since(Instant::now());
    let t = timeout.map_or(to_probe, |t| t.min(to_probe));
    // SAFETY: fd_set is plain data, and every descriptor is below FD_SETSIZE (`fits`).
    unsafe {
        let mut reads: libc::fd_set = std::mem::zeroed();
        let mut writes: libc::fd_set = std::mem::zeroed();
        libc::FD_ZERO(&mut reads);
        libc::FD_ZERO(&mut writes);
        libc::FD_SET(wake, &mut reads);
        if read {
            libc::FD_SET(fd, &mut reads);
        }
        if write {
            libc::FD_SET(fd, &mut writes);
        }
        let micros = t.as_nanos().div_ceil(1000);
        let mut tv = libc::timeval {
            tv_sec: (micros / 1_000_000) as libc::time_t,
            tv_usec: (micros % 1_000_000) as libc::suseconds_t,
        };
        let n = libc::select(
            fd.max(wake) + 1,
            &mut reads,
            &mut writes,
            std::ptr::null_mut(),
            &mut tv,
        );
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted {
                Ok(Seen::default())
            } else {
                Err(e)
            };
        }
        if libc::FD_ISSET(wake, &reads) {
            wake_pipe_drain(wake);
        }
        let mut seen = Seen {
            readable: read && libc::FD_ISSET(fd, &reads),
            writable: write && libc::FD_ISSET(fd, &writes),
            hangup: false,
        };
        let now = Instant::now();
        if now >= *next_probe {
            *next_probe = now + PROBE;
            let mut bits: libc::c_int = 0;
            if !read && libc::ioctl(fd, TIOCMGET, &mut bits as *mut libc::c_int) < 0 {
                seen.hangup = super::is_gone(&io::Error::last_os_error());
            }
        }
        Ok(seen)
    }
}

fn get(fd: RawFd) -> io::Result<libc::termios> {
    // SAFETY: an all-zero termios is valid, and tcgetattr fills it.
    let mut t: libc::termios = unsafe { std::mem::zeroed() };
    cvt(unsafe { libc::tcgetattr(fd, &mut t) })?;
    Ok(t)
}

pub(super) fn current(fd: RawFd) -> io::Result<Settings> {
    let t = get(fd)?;
    let c = t.c_cflag;
    let data_bits = match c & libc::CSIZE {
        libc::CS5 => 5,
        libc::CS6 => 6,
        libc::CS7 => 7,
        _ => 8,
    };
    let parity = match (c & libc::PARENB != 0, c & libc::PARODD != 0) {
        (false, _) => Parity::None,
        (true, true) => Parity::Odd,
        (true, false) => Parity::Even,
    };
    let flow = if c & libc::CRTSCTS != 0 {
        Flow::Hardware
    } else if t.c_iflag & (libc::IXON | libc::IXOFF) != 0 {
        Flow::Software
    } else {
        Flow::None
    };
    // SAFETY: reads a termios filled above.
    let baud = unsafe { libc::cfgetospeed(&t) };
    Ok(Settings {
        baud_rate: baud as u32,
        data_bits,
        parity,
        stop_bits: if c & libc::CSTOPB != 0 { 2 } else { 1 },
        flow,
    })
}

/// tcsetattr with a standard speed, then IOSSIOSPEED for any other, which every tcsetattr
/// undoes. Answers the speed tcgetattr will not report.
pub(super) fn apply(fd: RawFd, s: &Settings) -> io::Result<Option<u32>> {
    if matches!(s.parity, Parity::Mark | Parity::Space) {
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
    let mut t = get(fd)?;
    // SAFETY: cfmakeraw and cfsetspeed change the termios they are given.
    unsafe { libc::cfmakeraw(&mut t) };
    t.c_iflag &= !(libc::IXON | libc::IXOFF | libc::IXANY | libc::INPCK | libc::IGNPAR);
    t.c_cflag &= !(libc::CSIZE | libc::CSTOPB | libc::PARENB | libc::PARODD | libc::CRTSCTS);
    t.c_cflag |= libc::CLOCAL | libc::CREAD;
    t.c_cflag |= match s.data_bits {
        5 => libc::CS5,
        6 => libc::CS6,
        7 => libc::CS7,
        _ => libc::CS8,
    };
    t.c_cflag |= match s.parity {
        Parity::Odd => libc::PARENB | libc::PARODD,
        Parity::Even => libc::PARENB,
        _ => 0,
    };
    if s.stop_bits == 2 {
        t.c_cflag |= libc::CSTOPB;
    }
    match s.flow {
        Flow::None => {}
        Flow::Hardware => t.c_cflag |= libc::CRTSCTS,
        Flow::Software => t.c_iflag |= libc::IXON | libc::IXOFF,
    }
    t.c_cc[libc::VMIN] = 0;
    t.c_cc[libc::VTIME] = 0;
    let standard = STANDARD.contains(&s.baud_rate);
    let speed = if standard { s.baud_rate } else { 9600 } as libc::speed_t;
    unsafe { cvt(libc::cfsetspeed(&mut t, speed))? };
    // SAFETY: tcsetattr reads the termios; IOSSIOSPEED reads a speed_t.
    unsafe {
        cvt(libc::tcsetattr(fd, libc::TCSANOW, &t))?;
        if !standard {
            let speed = s.baud_rate as libc::speed_t;
            cvt(libc::ioctl(fd, IOSSIOSPEED, &speed as *const libc::speed_t))?;
        }
    }
    Ok((!standard).then_some(s.baud_rate))
}
