//! The Unix backend on a pseudo-terminal pair: the test holds the master side, the port the
//! slave. A pty is not a port, so these open it past `locate`.

use std::ffi::CStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;
use crate::port::{start, Port};
use crate::settings::{Flow, Parity, ReadOptions};
use crate::test_util::{answer, later};

struct Pty {
    master: Option<OwnedFd>,
    _slave: OwnedFd,
    path: String,
}

fn pty() -> Pty {
    let (mut master, mut slave) = (0, 0);
    let mut name = [0 as libc::c_char; 1024];
    // SAFETY: valid out pointers, a name buffer larger than any pty path, no termios or size.
    let r = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            name.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(r, 0, "openpty: {}", io::Error::last_os_error());
    // SAFETY: openpty made both and wrote a C string into `name`.
    unsafe {
        Pty {
            master: Some(OwnedFd::from_raw_fd(master)),
            _slave: OwnedFd::from_raw_fd(slave),
            path: CStr::from_ptr(name.as_ptr()).to_str().unwrap().to_string(),
        }
    }
}

impl Pty {
    fn fd(&self) -> RawFd {
        self.master.as_ref().unwrap().as_raw_fd()
    }

    fn send(&self, bytes: &[u8]) {
        // SAFETY: writes from a live slice.
        let n = unsafe { libc::write(self.fd(), bytes.as_ptr().cast(), bytes.len()) };
        assert_eq!(n, bytes.len() as isize);
    }

    fn send_later(&self, after: Duration, bytes: &'static [u8]) {
        let fd = self.fd();
        std::thread::spawn(move || {
            std::thread::sleep(after);
            // SAFETY: the master outlives the test that sends through it.
            unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        });
    }

    fn receive(&self, n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let until = Instant::now() + Duration::from_secs(5);
        while out.len() < n && Instant::now() < until {
            let mut fds = [libc::pollfd {
                fd: self.fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            // SAFETY: one pollfd.
            if unsafe { libc::poll(fds.as_mut_ptr(), 1, 100) } <= 0 {
                continue;
            }
            let mut buf = [0u8; 256];
            // SAFETY: reads into a local buffer.
            let got = unsafe { libc::read(self.fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if got > 0 {
                out.extend_from_slice(&buf[..got as usize]);
            }
        }
        out
    }

    fn target(&self) -> Target {
        let device = std::fs::metadata(&self.path).unwrap().rdev();
        Target::plain(&self.path, device)
    }
}

fn config() -> Config {
    Config {
        settings: Settings::new(115_200),
        data_terminal_ready: true,
        request_to_send: true,
        usb: false,
        rs485: None,
    }
}

fn open_pty(p: &Pty) -> Result<(Port, Settings, mpsc::Receiver<()>)> {
    open_pty_with(p, config())
}

fn open_pty_with(p: &Pty, config: Config) -> Result<(Port, Settings, mpsc::Receiver<()>)> {
    let target = p.target();
    let (gone_tx, gone_rx) = mpsc::channel();
    let opened = answer(|done| {
        start(
            move || Ok(target),
            super::open,
            config,
            Box::new(move || {
                let _ = gone_tx.send(());
            }),
            done,
        )
        .unwrap()
    })?;
    Ok((opened.port, opened.settings, gone_rx))
}

fn read(port: &Port, max: usize, options: ReadOptions) -> Result<Vec<u8>> {
    answer(|done| {
        port.read(max, options, done);
    })
}

fn ms(n: u64) -> Option<Duration> {
    Some(Duration::from_millis(n))
}

#[test]
fn bytes_go_both_ways_unchanged() {
    let p = pty();
    let (port, settings, _) = open_pty(&p).unwrap();
    assert_eq!(settings.baud_rate, 115_200);
    p.send(b"line\r\n\x03\x00");
    assert_eq!(
        read(
            &port,
            16,
            ReadOptions {
                idle: ms(50),
                ..Default::default()
            }
        ),
        Ok(b"line\r\n\x03\x00".to_vec())
    );
    assert_eq!(
        answer(|done| port.write(b"out\n\x11".to_vec(), None, done)),
        Ok(())
    );
    assert_eq!(p.receive(5), b"out\n\x11");
}

#[test]
fn timeout_idle_and_exact_end_a_read() {
    let p = pty();
    let (port, _, _) = open_pty(&p).unwrap();
    let started = Instant::now();
    assert_eq!(
        read(
            &port,
            8,
            ReadOptions {
                timeout: ms(50),
                ..Default::default()
            }
        ),
        Ok(vec![])
    );
    assert!(started.elapsed() >= Duration::from_millis(50));

    p.send(b"ab");
    p.send_later(Duration::from_millis(10), b"cd");
    p.send_later(Duration::from_millis(900), b"ef");
    let idle = ReadOptions {
        idle: ms(300),
        ..Default::default()
    };
    assert_eq!(read(&port, 16, idle), Ok(b"abcd".to_vec()));
    assert_eq!(read(&port, 16, idle), Ok(b"ef".to_vec()));

    p.send(b"12");
    p.send_later(Duration::from_millis(30), b"345");
    let exact = ReadOptions {
        exact: true,
        ..Default::default()
    };
    assert_eq!(read(&port, 4, exact), Ok(b"1234".to_vec()));
    let short = ReadOptions {
        exact: true,
        timeout: ms(60),
        ..Default::default()
    };
    assert_eq!(read(&port, 4, short), Ok(b"5".to_vec()));
}

#[test]
fn a_waiting_read_holds_up_neither_writes_nor_other_calls() {
    let p = pty();
    let (port, _, _) = open_pty(&p).unwrap();
    let pending = later(|done| {
        port.read(8, ReadOptions::default(), done);
    });
    assert_eq!(
        answer(|done| port.write(b"ping".to_vec(), None, done)),
        Ok(())
    );
    assert_eq!(p.receive(4), b"ping");
    assert_eq!(answer(|done| port.flush(Buffers::Input, done)), Ok(()));
    let lines = Lines {
        data_terminal_ready: Some(false),
        ..Default::default()
    };
    let _ = answer(|done| port.set_lines(lines, done));
    assert!(pending.try_recv().is_err());
    p.send(b"pong");
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"pong".to_vec())
    );
}

#[test]
fn a_write_no_one_reads_times_out() {
    let p = pty();
    let (port, _, _) = open_pty(&p).unwrap();
    let r = answer(|done| port.write(vec![b'x'; 4 << 20], ms(200), done));
    assert_eq!(r.map_err(|e| e.code), Err(Code::TimedOut));
}

#[test]
fn close_ends_a_waiting_read() {
    let p = pty();
    let (port, _, _) = open_pty(&p).unwrap();
    let pending = later(|done| {
        port.read(8, ReadOptions::default(), done);
    });
    assert_eq!(answer(|done| port.close(done)), Ok(()));
    let got = pending.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(got.map_err(|e| e.code), Err(Code::Closed));
    open_pty(&p).expect("a closed port opens again");
}

#[test]
fn settings_reach_the_line() {
    let p = pty();
    let (port, _, _) = open_pty(&p).unwrap();
    // A Linux pty keeps the speed and the stop bits and forces 8 bits without parity.
    let want = Settings {
        baud_rate: 57_600,
        data_bits: if cfg!(target_os = "linux") { 8 } else { 7 },
        parity: if cfg!(target_os = "linux") {
            Parity::None
        } else {
            Parity::Even
        },
        stop_bits: 2,
        flow: Flow::None,
    };
    assert_eq!(answer(|done| port.configure(want, done)), Ok(want));
    #[cfg(target_os = "linux")]
    {
        // On Linux the master answers termios calls with the slave's.
        let t = os::get(p.fd()).unwrap();
        assert_eq!(t.c_ospeed, 57_600);
        assert_ne!(t.c_cflag & libc::CSTOPB, 0);
        assert_ne!(t.c_cflag & libc::CLOCAL, 0);
        assert_eq!(t.c_lflag & libc::ICANON, 0);
    }
}

#[test]
fn drains_on_a_driver_without_a_shift_register_call_answer() {
    let p = pty();
    let (port, _, _) = open_pty(&p).unwrap();
    assert_eq!(
        answer(|done| port.write(b"abc".to_vec(), None, done)),
        Ok(())
    );
    let first = later(|done| port.drain(done));
    let second = later(|done| port.drain(done));
    assert_eq!(p.receive(3), b"abc");
    let wait = Duration::from_secs(5);
    assert_eq!(first.recv_timeout(wait).unwrap(), Ok(()));
    assert_eq!(second.recv_timeout(wait).unwrap(), Ok(()));
    assert_eq!(answer(|done| port.close(done)), Ok(()));
}

#[test]
fn a_port_opens_once() {
    let p = pty();
    let (_port, _, _) = open_pty(&p).unwrap();
    let again = open_pty(&p).map(|_| ());
    assert_eq!(again.map_err(|e| e.code), Err(Code::Busy));
}

#[test]
fn a_hung_up_line_fails_what_waits_and_tells() {
    let mut p = pty();
    let (port, _, gone) = open_pty(&p).unwrap();
    let pending = later(|done| {
        port.read(8, ReadOptions::default(), done);
    });
    p.master = None;
    let got = pending.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(got.map_err(|e| e.code), Err(Code::Gone));
    gone.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(answer(|done| port.close(done)), Ok(()));
}

#[test]
fn what_is_not_a_port_is_refused_before_it_opens() {
    let p = pty();
    for path in [
        p.path.as_str(),
        "/dev/tty",
        "/dev/null",
        "/dev/../etc/passwd",
        "/tmp",
    ] {
        let e = locate(path, false).unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{path}: {e}");
    }
    let e = locate("/dev/sk-serial-no-such-port", false).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

#[test]
fn a_link_moved_between_the_check_and_the_open_is_refused() {
    let (a, b) = (pty(), pty());
    let dir = std::env::temp_dir().join(format!("sk-serial-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join("port");
    std::os::unix::fs::symlink(&a.path, &link).unwrap();
    let mut target = a.target();
    target.given = link.to_str().unwrap().to_string();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&b.path, &link).unwrap();
    let waker = Waker::new().unwrap();
    let e = super::open(&target, &waker, &config())
        .map(|_| ())
        .unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rs485_on_a_port_without_it_opens_nothing() {
    let p = pty();
    let rs485 = Config {
        rs485: Some(crate::Rs485::default()),
        ..config()
    };
    let e = open_pty_with(&p, rs485).err().unwrap();
    assert_eq!(e.code, Code::NotSupported, "{e}");
    let (port, _, _) = open_pty(&p).unwrap();
    drop(port);
}
