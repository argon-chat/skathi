use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::time::{Duration, Instant};

use super::{cvt, Seen};
use crate::rs485::Raw;
use crate::settings::{Flow, Parity, Settings};
use crate::{Code, Error, Result};

pub(super) type Request = libc::Ioctl;

pub(super) use libc::{
    TIOCCBRK, TIOCEXCL, TIOCMBIC, TIOCMBIS, TIOCMGET, TIOCM_CAR, TIOCM_CTS, TIOCM_DSR, TIOCM_DTR,
    TIOCM_RNG, TIOCM_RTS, TIOCNXCL, TIOCOUTQ, TIOCSBRK,
};

pub(crate) struct Waker(OwnedFd);

impl Waker {
    pub(crate) fn new() -> io::Result<Waker> {
        // SAFETY: eventfd takes no pointers.
        let fd = cvt(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) })?;
        // SAFETY: `fd` was just made and nothing else owns it.
        Ok(Waker(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    pub(crate) fn wake(&self) {
        let one: u64 = 1;
        // SAFETY: writes the 8 bytes an eventfd takes.
        unsafe { libc::write(self.0.as_raw_fd(), (&one as *const u64).cast(), 8) };
    }

    pub(super) fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// The descriptor a write to wakes the port thread.
    pub(super) fn notify_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

pub(super) fn is_port(_real: &str, device: u64) -> Result<()> {
    is_port_in(Path::new("/sys"), device)
}

/// A tty with a device behind it, by what sysfs under `root` says before anything opens it:
/// pseudo-terminals, virtual consoles, /dev/tty, /dev/console and /dev/ptmx have no device, and a
/// watchdog, hidraw or input node is no tty; opening one may already act on it.
fn is_port_in(root: &Path, device: u64) -> Result<()> {
    let dev = device as libc::dev_t;
    let node = root.join(format!(
        "dev/char/{}:{}",
        libc::major(dev),
        libc::minor(dev)
    ));
    let tty = std::fs::canonicalize(node.join("subsystem")).is_ok_and(|s| s.ends_with("class/tty"));
    if !tty {
        return Err(Error::new(Code::Forbidden, "it is not a serial port"));
    }
    if !node.join("device").exists() {
        return Err(Error::new(
            Code::Forbidden,
            "it is not a serial port: no device stands behind it",
        ));
    }
    Ok(())
}

pub(super) fn fits(_fd: RawFd) -> Result<()> {
    Ok(())
}

/// <linux/serial.h>; libc has it for few targets.
const TIOCSER_TEMT: libc::c_int = 1;

/// Whether the last byte has left the shift register; `None` from a driver that cannot tell
/// (CP210x, most USB adapters, ptys).
pub(super) fn shifter_empty(fd: RawFd) -> io::Result<Option<bool>> {
    let mut lsr: libc::c_int = 0;
    // SAFETY: TIOCSERGETLSR writes an int.
    match cvt(unsafe { libc::ioctl(fd, libc::TIOCSERGETLSR, &mut lsr as *mut libc::c_int) }) {
        Ok(_) => Ok(Some(lsr & TIOCSER_TEMT != 0)),
        Err(e) if super::is_unsupported(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn timeout_ms(timeout: Option<Duration>) -> libc::c_int {
    match timeout {
        None => -1,
        Some(t) => t
            .as_nanos()
            .div_ceil(1_000_000)
            .min(libc::c_int::MAX as u128) as libc::c_int,
    }
}

pub(super) fn wait(
    fd: RawFd,
    wake: RawFd,
    read: bool,
    write: bool,
    timeout: Option<Duration>,
    _next_probe: &mut Instant,
) -> io::Result<Seen> {
    let mut events = 0;
    if read {
        events |= libc::POLLIN;
    }
    if write {
        events |= libc::POLLOUT;
    }
    let mut fds = [
        libc::pollfd {
            fd,
            events,
            revents: 0,
        },
        libc::pollfd {
            fd: wake,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: `fds` holds two pollfd.
    let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms(timeout)) };
    if n < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::Interrupted {
            Ok(Seen::default())
        } else {
            Err(e)
        };
    }
    if fds[1].revents & libc::POLLIN != 0 {
        let mut count = 0u64;
        // SAFETY: reads the 8 bytes of an eventfd.
        unsafe { libc::read(wake, (&mut count as *mut u64).cast(), 8) };
    }
    let r = fds[0].revents;
    Ok(Seen {
        readable: r & libc::POLLIN != 0,
        writable: r & libc::POLLOUT != 0,
        hangup: r & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0,
    })
}

pub(super) fn get_rs485(fd: RawFd) -> io::Result<Raw> {
    let mut r = Raw::default();
    // SAFETY: TIOCGRS485 writes a struct serial_rs485, which `Raw` lays out.
    cvt(unsafe { libc::ioctl(fd, libc::TIOCGRS485, &mut r as *mut Raw) })?;
    Ok(r)
}

pub(super) fn set_rs485(fd: RawFd, r: &Raw) -> io::Result<()> {
    let mut r = *r;
    // SAFETY: TIOCSRS485 reads a struct serial_rs485 and may write back what it took.
    cvt(unsafe { libc::ioctl(fd, libc::TIOCSRS485, &mut r as *mut Raw) }).map(|_| ())
}

pub(super) fn get(fd: RawFd) -> io::Result<libc::termios2> {
    // SAFETY: an all-zero termios2 is valid, and TCGETS2 fills it.
    let mut t: libc::termios2 = unsafe { std::mem::zeroed() };
    cvt(unsafe { libc::ioctl(fd, libc::TCGETS2, &mut t as *mut libc::termios2) })?;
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
    let parity = match (
        c & libc::PARENB != 0,
        c & libc::CMSPAR != 0,
        c & libc::PARODD != 0,
    ) {
        (false, _, _) => Parity::None,
        (true, true, true) => Parity::Mark,
        (true, true, false) => Parity::Space,
        (true, false, true) => Parity::Odd,
        (true, false, false) => Parity::Even,
    };
    let flow = if c & libc::CRTSCTS != 0 {
        Flow::Hardware
    } else if t.c_iflag & (libc::IXON | libc::IXOFF) != 0 {
        Flow::Software
    } else {
        Flow::None
    };
    Ok(Settings {
        baud_rate: t.c_ospeed,
        data_bits,
        parity,
        stop_bits: if c & libc::CSTOPB != 0 { 2 } else { 1 },
        flow,
    })
}

/// termios2 with BOTHER takes any speed.
pub(super) fn apply(fd: RawFd, s: &Settings) -> io::Result<Option<u32>> {
    let mut t = get(fd)?;
    t.c_iflag &= !(libc::IGNBRK
        | libc::BRKINT
        | libc::PARMRK
        | libc::ISTRIP
        | libc::INLCR
        | libc::IGNCR
        | libc::ICRNL
        | libc::IXON
        | libc::IXOFF
        | libc::IXANY
        | libc::INPCK
        | libc::IGNPAR);
    t.c_oflag &= !libc::OPOST;
    t.c_lflag &= !(libc::ECHO | libc::ECHONL | libc::ICANON | libc::ISIG | libc::IEXTEN);
    t.c_cflag &= !(libc::CBAUD
        | libc::CIBAUD
        | libc::CSIZE
        | libc::CSTOPB
        | libc::PARENB
        | libc::PARODD
        | libc::CMSPAR
        | libc::CRTSCTS);
    t.c_cflag |= libc::CLOCAL | libc::CREAD | libc::BOTHER as libc::tcflag_t;
    t.c_cflag |= match s.data_bits {
        5 => libc::CS5,
        6 => libc::CS6,
        7 => libc::CS7,
        _ => libc::CS8,
    };
    t.c_cflag |= match s.parity {
        Parity::None => 0,
        Parity::Even => libc::PARENB,
        Parity::Odd => libc::PARENB | libc::PARODD,
        Parity::Mark => libc::PARENB | libc::CMSPAR | libc::PARODD,
        Parity::Space => libc::PARENB | libc::CMSPAR,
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
    t.c_ispeed = s.baud_rate;
    t.c_ospeed = s.baud_rate;
    // SAFETY: TCSETS2 reads a termios2.
    cvt(unsafe { libc::ioctl(fd, libc::TCSETS2, &t as *const libc::termios2) })?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_tty_with_a_device_is_a_port() {
        let root = std::env::temp_dir().join(format!("sk-serial-sysfs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let node = |major: u32, minor: u32, class: &str, device: bool| {
            let dir = root.join(format!("dev/char/{major}:{minor}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::create_dir_all(root.join("class").join(class)).unwrap();
            std::os::unix::fs::symlink(format!("../../../class/{class}"), dir.join("subsystem"))
                .unwrap();
            if device {
                std::fs::create_dir(dir.join("device")).unwrap();
            }
            libc::makedev(major, minor) as u64
        };
        let usb = node(188, 0, "tty", true);
        let pty = node(136, 3, "tty", false);
        let watchdog = node(10, 130, "watchdog", true);
        let hidraw = node(243, 0, "hidraw", true);
        assert!(is_port_in(&root, usb).is_ok());
        for refused in [pty, watchdog, hidraw, libc::makedev(4, 64) as u64] {
            let e = is_port_in(&root, refused).unwrap_err();
            assert_eq!(e.code, Code::Forbidden);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
