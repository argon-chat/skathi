//! The port thread against a line in memory: what every platform shares.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::settings::{Flow, Parity};
use crate::test_util::{answer, later};

#[derive(Default)]
struct LineState {
    input: VecDeque<u8>,
    output: Vec<u8>,
    /// Bytes the line takes before it stalls, as hardware flow with no reader does.
    room: Option<usize>,
    gone: bool,
    settings: Option<Settings>,
    refuse_baud: Option<u32>,
    /// A refused baud rate half-applies the parity and leaves the driver refusing every apply.
    breaks_on_refusal: bool,
    broken: bool,
    drain_fails: bool,
    output_flushes: usize,
    panic: bool,
    /// What a read given up on brings in after all.
    late: Vec<u8>,
    reads_begun: usize,
    rs485: Option<Rs485>,
    refuse_rs485: bool,
    /// A refused RS-485 is left on, without what was refused, and cannot be put back.
    half_rs485: bool,
    rs485_unreadable: bool,
    lines: Vec<Lines>,
}

#[derive(Clone, Default)]
struct Line(Arc<Mutex<LineState>>);

impl Line {
    fn state(&self) -> std::sync::MutexGuard<'_, LineState> {
        self.0.lock().unwrap()
    }

    fn send(&self, bytes: &[u8]) {
        self.state().input.extend(bytes);
    }

    fn send_later(&self, after: Duration, bytes: &'static [u8]) {
        let line = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(after);
            line.send(bytes);
        });
    }
}

struct Mock {
    line: Line,
    read: Option<usize>,
    write: Option<Vec<u8>>,
}

impl Device for Mock {
    fn current(&mut self) -> io::Result<Settings> {
        Ok(self.line.state().settings.unwrap_or(Settings::new(9600)))
    }

    fn apply(&mut self, s: &Settings) -> io::Result<Settings> {
        let mut line = self.line.state();
        let refused = || Err(io::Error::from(io::ErrorKind::InvalidInput));
        if line.broken {
            return refused();
        }
        if line.refuse_baud == Some(s.baud_rate) {
            if line.breaks_on_refusal {
                let now = line.settings.unwrap_or(Settings::new(9600));
                line.settings = Some(Settings {
                    parity: s.parity,
                    ..now
                });
                line.broken = true;
            }
            return refused();
        }
        line.settings = Some(*s);
        Ok(*s)
    }

    fn set_lines(&mut self, lines: &Lines) -> io::Result<()> {
        self.line.state().lines.push(*lines);
        Ok(())
    }

    fn open_lines(&mut self, _: &Config) -> io::Result<()> {
        Ok(())
    }

    fn signals(&mut self) -> io::Result<Signals> {
        Ok(Signals::default())
    }

    fn flush(&mut self, which: Buffers) -> io::Result<()> {
        let mut line = self.line.state();
        if which != Buffers::Input {
            line.output_flushes += 1;
        }
        if which != Buffers::Output {
            line.input.clear();
        }
        Ok(())
    }

    fn drained(&mut self) -> io::Result<bool> {
        if self.line.state().drain_fails {
            return Err(io::Error::from(io::ErrorKind::Other));
        }
        Ok(true)
    }

    fn begin_read(&mut self, max: usize) -> io::Result<()> {
        self.read = Some(max);
        self.line.state().reads_begun += 1;
        Ok(())
    }

    fn begin_write(&mut self, data: &[u8]) -> io::Result<()> {
        self.write = Some(data.to_vec());
        Ok(())
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Ready {
        let step = Duration::from_millis(1);
        std::thread::sleep(timeout.map_or(step, |t| t.min(step)));
        let mut ready = Ready::default();
        let mut line = self.line.state();
        if line.panic {
            drop(line);
            panic!("the driver broke");
        }
        if line.gone {
            ready.gone = true;
            return ready;
        }
        if let Some(max) = self.read
            && !line.input.is_empty()
        {
            let n = max.min(line.input.len());
            ready.read = Some(Ok(line.input.drain(..n).collect()));
            self.read = None;
        }
        if let Some(data) = &self.write {
            let n = line.room.map_or(data.len(), |room| room.min(data.len()));
            if n > 0 {
                line.output.extend_from_slice(&data[..n]);
                if let Some(room) = line.room.as_mut() {
                    *room -= n;
                }
                ready.written = Some(Ok(n));
                self.write = None;
            }
        }
        ready
    }

    fn cancel_read(&mut self) -> Vec<u8> {
        self.read = None;
        Vec::new()
    }

    fn cancel_write(&mut self) -> usize {
        self.write = None;
        0
    }

    fn late_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.line.state().late)
    }

    fn is_gone(&self, e: &io::Error) -> bool {
        e.kind() == io::ErrorKind::BrokenPipe
    }

    fn has_rs485(&self) -> bool {
        true
    }

    fn rs485_now(&mut self) -> io::Result<Option<Rs485>> {
        let line = self.line.state();
        if line.rs485_unreadable {
            return Err(io::Error::from(io::ErrorKind::Other));
        }
        Ok(line.rs485)
    }

    fn set_rs485(&mut self, rs485: Option<&Rs485>) -> Result<()> {
        let mut line = self.line.state();
        if let Some(r) = rs485
            && line.half_rs485
        {
            line.rs485 = Some(Rs485 {
                termination: false,
                ..*r
            });
            return Err(Error::new(Code::NotSupported, "no termination"));
        }
        if rs485.is_some() && line.refuse_rs485 {
            return Err(Error::new(Code::NotSupported, "no termination"));
        }
        line.rs485 = rs485.copied();
        Ok(())
    }
}

fn config(settings: Settings) -> Config {
    Config {
        settings,
        data_terminal_ready: true,
        request_to_send: true,
        usb: false,
        rs485: None,
    }
}

static NEXT_DEVICE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn open_line(line: &Line) -> (Port, mpsc::Receiver<()>) {
    let n = NEXT_DEVICE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    open_as(line, Target::plain(&format!("mock{n}"), n)).unwrap()
}

fn open_as(line: &Line, target: Target) -> Result<(Port, mpsc::Receiver<()>)> {
    open_with(line, target, config(Settings::new(115_200)))
}

fn open_with(line: &Line, target: Target, config: Config) -> Result<(Port, mpsc::Receiver<()>)> {
    let (gone_tx, gone_rx) = mpsc::channel();
    let line = line.clone();
    let opened = answer(|done| {
        start(
            move || Ok(target),
            move |_, _, _| {
                Ok(Mock {
                    line,
                    read: None,
                    write: None,
                })
            },
            config,
            Box::new(move || {
                let _ = gone_tx.send(());
            }),
            done,
        )
        .unwrap()
    })?;
    Ok((opened.port, gone_rx))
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
fn a_read_that_hears_nothing_answers_empty_when_its_time_is_up() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let started = Instant::now();
    let got = read(
        &port,
        16,
        ReadOptions {
            timeout: ms(40),
            ..Default::default()
        },
    );
    assert_eq!(got, Ok(Vec::new()));
    assert!(started.elapsed() >= Duration::from_millis(40));
}

#[test]
fn a_read_answers_what_came_and_idle_waits_for_the_line_to_go_quiet() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    line.send(b"ab");
    assert_eq!(read(&port, 16, ReadOptions::default()), Ok(b"ab".to_vec()));

    line.send(b"cd");
    line.send_later(Duration::from_millis(10), b"ef");
    line.send_later(Duration::from_millis(900), b"gh");
    let options = ReadOptions {
        idle: ms(300),
        ..Default::default()
    };
    assert_eq!(read(&port, 16, options), Ok(b"cdef".to_vec()));
    assert_eq!(read(&port, 16, options), Ok(b"gh".to_vec()));
}

#[test]
fn exact_waits_for_every_byte_or_answers_what_came_in_time() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    line.send(b"ab");
    line.send_later(Duration::from_millis(30), b"cdef");
    let exact = ReadOptions {
        exact: true,
        ..Default::default()
    };
    assert_eq!(read(&port, 4, exact), Ok(b"abcd".to_vec()));
    assert_eq!(read(&port, 1, exact), Ok(b"e".to_vec()));

    let timed = ReadOptions {
        exact: true,
        timeout: ms(50),
        ..Default::default()
    };
    assert_eq!(read(&port, 4, timed), Ok(b"f".to_vec()));
}

#[test]
fn a_waiting_read_holds_up_neither_writes_nor_the_lines() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let pending = later(|done| {
        port.read(8, ReadOptions::default(), done);
    });
    assert_eq!(
        answer(|done| port.write(b"ping".to_vec(), None, done)),
        Ok(())
    );
    assert_eq!(answer(|done| port.signals(done)), Ok(Signals::default()));
    assert_eq!(
        answer(|done| port.set_lines(Lines::default(), done)),
        Ok(())
    );
    assert_eq!(answer(|done| port.drain(done)), Ok(()));
    assert_eq!(line.state().output, b"ping");
    assert!(pending.try_recv().is_err());
    line.send(b"pong");
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"pong".to_vec())
    );
}

#[test]
fn a_write_past_its_timeout_fails_and_the_rest_is_discarded() {
    let line = Line::default();
    line.state().room = Some(3);
    let (port, _) = open_line(&line);
    let started = Instant::now();
    let r = answer(|done| port.write(b"abcdef".to_vec(), ms(40), done));
    assert_eq!(r.map_err(|e| e.code), Err(Code::TimedOut));
    assert!(started.elapsed() >= Duration::from_millis(40));
    assert_eq!(line.state().output, b"abc");
    assert_eq!(line.state().output_flushes, 1);
}

#[test]
fn close_fails_what_waits_and_every_call_after_it() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let pending = later(|done| {
        port.read(8, ReadOptions::default(), done);
    });
    let queued = later(|done| {
        port.read(8, ReadOptions::default(), done);
    });
    assert_eq!(answer(|done| port.close(done)), Ok(()));
    for r in [pending, queued] {
        let got = r.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got.map_err(|e| e.code), Err(Code::Closed));
    }
    let after = answer(|done| port.write(b"x".to_vec(), None, done));
    assert_eq!(after.map_err(|e| e.code), Err(Code::Closed));
    assert_eq!(answer(|done| port.close(done)), Ok(()));
}

#[test]
fn an_unplugged_device_fails_what_waits_tells_once_and_closes_quietly() {
    let line = Line::default();
    let (port, gone) = open_line(&line);
    let pending = later(|done| {
        port.read(8, ReadOptions::default(), done);
    });
    line.state().gone = true;
    let got = pending.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(got.map_err(|e| e.code), Err(Code::Gone));
    gone.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(port.is_gone());
    let after = answer(|done| port.signals(done));
    assert_eq!(after.map_err(|e| e.code), Err(Code::Gone));
    assert_eq!(answer(|done| port.close(done)), Ok(()));
    assert!(gone.try_recv().is_err());
}

#[test]
fn a_refused_setting_is_named_and_the_old_ones_stay() {
    let line = Line::default();
    line.state().refuse_baud = Some(12_345);
    let (port, _) = open_line(&line);
    let want = Settings {
        baud_rate: 12_345,
        parity: Parity::Even,
        ..Settings::new(9600)
    };
    let e = answer(|done| port.configure(want, done)).unwrap_err();
    assert_eq!(e.code, Code::NotSupported);
    assert!(e.detail.contains("baudRate 12345"), "{}", e.detail);
    assert_eq!(line.state().settings, Some(Settings::new(115_200)));

    let fine = Settings {
        flow: Flow::Hardware,
        ..Settings::new(57_600)
    };
    assert_eq!(answer(|done| port.configure(fine, done)), Ok(fine));
    let impossible = Settings {
        data_bits: 5,
        stop_bits: 2,
        ..fine
    };
    let e = answer(|done| port.configure(impossible, done)).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(line.state().settings, Some(fine));
}

#[test]
fn an_aborted_read_frees_the_port_for_the_next() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let (tx, first) = mpsc::channel();
    let id = port.read(
        8,
        ReadOptions::default(),
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    port.abort_read(id);
    assert_eq!(
        first.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(Vec::new())
    );
    line.send(b"z");
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"z".to_vec()));
}

#[test]
fn what_an_aborted_read_had_goes_to_the_next_read() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let exact = ReadOptions {
        exact: true,
        ..Default::default()
    };
    let (tx, first) = mpsc::channel();
    let id = port.read(
        8,
        exact,
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    line.send(b"abc");
    until(|| line.state().input.is_empty());
    port.abort_read(id);
    assert_eq!(
        first.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(Vec::new())
    );
    assert_eq!(read(&port, 2, ReadOptions::default()), Ok(b"ab".to_vec()));
    line.send(b"d");
    assert_eq!(read(&port, 2, exact), Ok(b"cd".to_vec()));
}

/// Waits for what another thread does, failing the test if it never happens.
fn until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "it never happened");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn bytes_given_back_come_before_what_an_aborted_read_kept() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let (tx, first) = mpsc::channel();
    let id = port.read(
        8,
        ReadOptions {
            exact: true,
            ..Default::default()
        },
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    line.send(b"cd");
    until(|| line.state().input.is_empty());
    port.abort_read(id);
    assert_eq!(
        first.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(Vec::new())
    );
    port.unread(b"ab".to_vec());
    line.send(b"e");
    assert_eq!(read(&port, 3, ReadOptions::default()), Ok(b"abc".to_vec()));
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"d".to_vec()));
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"e".to_vec()));
}

#[test]
fn what_a_read_given_up_on_brings_in_late_goes_to_the_next_read() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    line.state().late = b"xy".to_vec();
    until(|| line.state().late.is_empty());
    line.send(b"z");
    assert_eq!(read(&port, 2, ReadOptions::default()), Ok(b"xy".to_vec()));
    assert_eq!(read(&port, 2, ReadOptions::default()), Ok(b"z".to_vec()));
}

#[test]
fn an_aborted_write_fails_and_the_next_one_goes_out() {
    let line = Line::default();
    line.state().room = Some(2);
    let (port, _) = open_line(&line);
    let (tx, stuck) = mpsc::channel();
    let id = port.write_with_id(
        b"abcdef".to_vec(),
        None,
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    until(|| line.state().output.len() == 2);
    port.abort_write(id);
    let r = stuck.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(r.map_err(|e| e.code), Err(Code::Aborted));
    assert_eq!(line.state().output_flushes, 1);
    line.state().room = None;
    assert_eq!(answer(|done| port.write(b"g".to_vec(), None, done)), Ok(()));
    assert_eq!(line.state().output, b"abg");
}

#[test]
fn times_too_long_to_count_mean_no_time_limit() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let forever = ReadOptions {
        timeout: Some(Duration::MAX),
        idle: Some(Duration::MAX),
        exact: false,
    };
    let pending = later(|done| {
        port.read(2, forever, done);
    });
    assert_eq!(
        answer(|done| port.write(b"x".to_vec(), Some(Duration::MAX), done)),
        Ok(())
    );
    line.send(b"ab");
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"ab".to_vec())
    );
}

#[test]
fn a_port_reopens_while_its_close_is_still_under_way() {
    let line = Line::default();
    let target = Target::plain("mock-reopen", u64::MAX);
    let (port, _) = open_as(&line, target.clone()).unwrap();
    let busy = open_as(&line, target.clone()).map(|_| ());
    assert_eq!(busy.map_err(|e| e.code), Err(Code::Busy));
    port.close(Box::new(|_| {}));
    open_as(&line, target).expect("the closing port lets go of the device");
}

#[test]
fn configures_made_at_once_each_change_only_their_own_settings() {
    let line = Line::default();
    line.state().refuse_baud = Some(12_345);
    let (port, _) = open_line(&line);
    let patch = |f: fn(&mut SettingsPatch)| {
        let mut p = SettingsPatch::default();
        f(&mut p);
        p
    };
    let baud = later(|done| port.configure(patch(|p| p.baud_rate = Some(57_600)), done));
    let parity = later(|done| port.configure(patch(|p| p.parity = Some(Parity::Even)), done));
    let wait = Duration::from_secs(5);
    assert_eq!(
        baud.recv_timeout(wait).unwrap().map(|s| s.baud_rate),
        Ok(57_600)
    );
    let both = Settings {
        parity: Parity::Even,
        ..Settings::new(57_600)
    };
    assert_eq!(parity.recv_timeout(wait).unwrap(), Ok(both));

    let refused = later(|done| port.configure(patch(|p| p.baud_rate = Some(12_345)), done));
    let flow = later(|done| port.configure(patch(|p| p.flow = Some(Flow::Hardware)), done));
    let e = refused.recv_timeout(wait).unwrap().unwrap_err();
    assert_eq!(e.code, Code::NotSupported);
    assert_eq!(
        flow.recv_timeout(wait).unwrap(),
        Ok(Settings {
            flow: Flow::Hardware,
            ..both
        })
    );
}

#[test]
fn a_refusal_that_cannot_be_undone_answers_what_the_port_has() {
    let line = Line::default();
    line.state().refuse_baud = Some(12_345);
    line.state().breaks_on_refusal = true;
    let (port, _) = open_line(&line);
    let want = Settings {
        parity: Parity::Odd,
        ..Settings::new(12_345)
    };
    let e = answer(|done| port.configure(want, done)).unwrap_err();
    assert_eq!(e.code, Code::NotSupported);
    assert!(e.detail.contains("baudRate 12345"), "{}", e.detail);
    let there = Settings {
        parity: Parity::Odd,
        ..Settings::new(115_200)
    };
    assert_eq!(e.settings, Some(there));
    line.state().broken = false;
    let stop = SettingsPatch {
        stop_bits: Some(2),
        ..Default::default()
    };
    assert_eq!(
        answer(|done| port.configure(stop, done)),
        Ok(Settings {
            stop_bits: 2,
            ..there
        })
    );
}

#[test]
fn a_drain_that_fails_fails_the_configure_and_changes_nothing() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    line.state().drain_fails = true;
    let e = answer(|done| port.configure(Settings::new(9600), done)).unwrap_err();
    assert_eq!(e.code, Code::System);
    assert_eq!(line.state().settings, Some(Settings::new(115_200)));
}

#[test]
fn a_panic_on_the_port_thread_fails_what_waits_and_closes_the_port() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let port = Arc::new(port);
    let (tx, pending) = mpsc::channel();
    let after = later(|done| {
        let next = port.clone();
        port.read(
            8,
            ReadOptions::default(),
            Box::new(move |r| {
                let _ = tx.send(r);
                next.signals(done);
            }),
        );
    });
    until(|| line.state().reads_begun > 0);
    line.state().panic = true;
    let wait = Duration::from_secs(5);
    let got = pending.recv_timeout(wait).unwrap();
    assert_eq!(got.map_err(|e| e.code), Err(Code::System));
    let after = after.recv_timeout(wait).unwrap();
    assert_eq!(after.map_err(|e| e.code), Err(Code::Closed));
}

/// A read on the port thread, once the device has been asked for its bytes.
fn active_read(
    port: &Port,
    line: &Line,
    max: usize,
    options: ReadOptions,
) -> mpsc::Receiver<Result<Vec<u8>>> {
    let begun = line.state().reads_begun;
    let pending = later(|done| {
        port.read(max, options, done);
    });
    until(|| line.state().reads_begun > begun);
    pending
}

#[test]
fn bytes_given_back_during_a_read_come_before_its_device_bytes() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let exact = ReadOptions {
        exact: true,
        ..Default::default()
    };
    let pending = active_read(&port, &line, 4, exact);
    line.send(b"cd");
    until(|| line.state().input.is_empty());
    port.unread(b"ab".to_vec());
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"abcd".to_vec())
    );
}

#[test]
fn bytes_given_back_past_a_reads_max_come_first_on_the_next() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let pending = active_read(&port, &line, 2, ReadOptions::default());
    port.unread(b"abcd".to_vec());
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"ab".to_vec())
    );
    line.send(b"e");
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"cd".to_vec()));
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"e".to_vec()));
}

#[test]
fn late_bytes_reach_a_read_that_is_waiting() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let pending = active_read(&port, &line, 4, ReadOptions::default());
    line.state().late = b"xy".to_vec();
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"xy".to_vec())
    );
}

#[test]
fn late_and_device_bytes_of_one_wait_are_both_kept() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let pending = active_read(&port, &line, 2, ReadOptions::default());
    {
        let mut state = line.state();
        state.late = b"ab".to_vec();
        state.input.extend(b"cd");
    }
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"ab".to_vec())
    );
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"cd".to_vec()));
}

#[test]
fn the_latest_bytes_given_back_come_first() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let exact = ReadOptions {
        exact: true,
        ..Default::default()
    };
    let pending = active_read(&port, &line, 4, exact);
    port.unread(b"cd".to_vec());
    port.unread(b"ab".to_vec());
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"abcd".to_vec())
    );
}

#[test]
fn a_read_never_answers_more_than_it_asked_for() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let exact = ReadOptions {
        exact: true,
        ..Default::default()
    };
    let pending = active_read(&port, &line, 4, exact);
    port.unread(b"ab".to_vec());
    // Calls run in order: once this answers, the bytes given back are with the read.
    answer(|done| port.signals(done)).unwrap();
    line.send(b"cdef");
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(b"abcd".to_vec())
    );
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"ef".to_vec()));
}

#[test]
fn bytes_a_flush_of_the_input_discards_reach_no_read() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    port.unread(b"old".to_vec());
    assert_eq!(answer(|done| port.flush(Buffers::Input, done)), Ok(()));
    line.send(b"new");
    assert_eq!(read(&port, 8, ReadOptions::default()), Ok(b"new".to_vec()));
}

#[test]
fn bytes_waiting_answer_an_idle_read_once_the_line_is_quiet() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    port.unread(b"ab".to_vec());
    let started = Instant::now();
    let idle = ReadOptions {
        idle: ms(100),
        ..Default::default()
    };
    assert_eq!(read(&port, 8, idle), Ok(b"ab".to_vec()));
    assert!(started.elapsed() >= Duration::from_millis(100));
}

fn patched(f: impl FnOnce(&mut SettingsPatch)) -> SettingsPatch {
    let mut p = SettingsPatch::default();
    f(&mut p);
    p
}

fn lines(f: impl FnOnce(&mut Lines)) -> Lines {
    let mut l = Lines::default();
    f(&mut l);
    l
}

#[test]
fn rs485_and_hardware_flow_never_go_together() {
    let line = Line::default();
    let hardware = config(Settings {
        flow: Flow::Hardware,
        ..Settings::new(115_200)
    });
    let both = Config {
        rs485: Some(Rs485::default()),
        ..hardware
    };
    let opened = open_with(&line, Target::plain("mock-rs485-flow", 9_485), both);
    assert_eq!(opened.err().map(|e| e.code), Some(Code::Invalid));

    let (port, _) = open_line(&line);
    let on = patched(|p| p.rs485 = Some(Some(Rs485::default())));
    assert!(answer(|done| port.configure(on, done)).is_ok());
    let flow = patched(|p| p.flow = Some(Flow::Hardware));
    let e = answer(|done| port.configure(flow, done)).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(line.state().rs485, Some(Rs485::default()));
    assert_eq!(line.state().settings.map(|s| s.flow), Some(Flow::None));

    let swap = patched(|p| {
        p.flow = Some(Flow::Hardware);
        p.rs485 = Some(None);
    });
    assert_eq!(
        answer(|done| port.configure(swap, done)).map(|s| s.flow),
        Ok(Flow::Hardware)
    );
    assert_eq!(line.state().rs485, None);
}

#[test]
fn a_configure_whose_rs485_the_driver_refuses_changes_nothing() {
    let line = Line::default();
    line.state().refuse_rs485 = true;
    let (port, _) = open_line(&line);
    let want = patched(|p| {
        p.baud_rate = Some(9_600);
        p.rs485 = Some(Some(Rs485 {
            termination: true,
            ..Rs485::default()
        }));
    });
    let e = answer(|done| port.configure(want, done)).unwrap_err();
    assert_eq!(e.code, Code::NotSupported);
    assert_eq!(e.settings.map(|s| s.baud_rate), Some(115_200));
    assert_eq!(line.state().settings.map(|s| s.baud_rate), Some(115_200));
    assert_eq!(line.state().rs485, None);
    let same = answer(|done| port.configure(SettingsPatch::default(), done));
    assert_eq!(same.map(|s| s.baud_rate), Ok(115_200));
}

#[test]
fn rts_is_the_drivers_while_rs485_is_on() {
    let line = Line::default();
    let (port, _) = open_line(&line);
    let on = patched(|p| p.rs485 = Some(Some(Rs485::default())));
    answer(|done| port.configure(on, done)).unwrap();
    let rts = lines(|l| l.request_to_send = Some(false));
    let e = answer(|done| port.set_lines(rts, done)).unwrap_err();
    assert_eq!(e.code, Code::Locked);
    let dtr = lines(|l| {
        l.data_terminal_ready = Some(false);
        l.brk = Some(true);
    });
    assert_eq!(answer(|done| port.set_lines(dtr, done)), Ok(()));
    assert_eq!(line.state().lines, [dtr]);

    let off = patched(|p| p.rs485 = Some(None));
    answer(|done| port.configure(off, done)).unwrap();
    assert_eq!(answer(|done| port.set_lines(rts, done)), Ok(()));
}

#[test]
fn rs485_the_port_already_has_is_the_ports_until_turned_off() {
    let line = Line::default();
    line.state().rs485 = Some(Rs485::default());
    let hardware = config(Settings {
        flow: Flow::Hardware,
        ..Settings::new(115_200)
    });
    let opened = open_with(&line, Target::plain("mock-rs485-found", 9_486), hardware);
    assert_eq!(opened.err().map(|e| e.code), Some(Code::Invalid));

    let (port, _) = open_line(&line);
    let rts = lines(|l| l.request_to_send = Some(true));
    let e = answer(|done| port.set_lines(rts, done)).unwrap_err();
    assert_eq!(e.code, Code::Locked);
    let flow = patched(|p| p.flow = Some(Flow::Hardware));
    let e = answer(|done| port.configure(flow, done)).unwrap_err();
    assert_eq!(e.code, Code::Invalid);

    let off = patched(|p| p.rs485 = Some(None));
    answer(|done| port.configure(off, done)).unwrap();
    assert_eq!(line.state().rs485, None);
    assert_eq!(answer(|done| port.set_lines(rts, done)), Ok(()));
}

#[test]
fn a_port_whose_rs485_state_cannot_be_read_does_not_open() {
    let line = Line::default();
    line.state().rs485_unreadable = true;
    let plain = config(Settings::new(115_200));
    let opened = open_with(&line, Target::plain("mock-rs485-unread", 9_487), plain);
    assert!(opened.is_err());
    line.state().rs485_unreadable = false;
    let plain = config(Settings::new(115_200));
    assert!(open_with(&line, Target::plain("mock-rs485-unread", 9_487), plain).is_ok());
}

#[test]
fn after_a_refused_rs485_the_port_has_what_the_driver_kept() {
    let line = Line::default();
    line.state().half_rs485 = true;
    let (port, _) = open_line(&line);
    let terminated = patched(|p| {
        p.rs485 = Some(Some(Rs485 {
            termination: true,
            ..Rs485::default()
        }))
    });
    let e = answer(|done| port.configure(terminated, done)).unwrap_err();
    assert_eq!(e.code, Code::NotSupported);
    let rts = lines(|l| l.request_to_send = Some(true));
    let e = answer(|done| port.set_lines(rts, done)).unwrap_err();
    assert_eq!(e.code, Code::Locked);
    let off = patched(|p| p.rs485 = Some(None));
    answer(|done| port.configure(off, done)).unwrap();
    assert_eq!(line.state().rs485, None);
    assert_eq!(answer(|done| port.set_lines(rts, done)), Ok(()));

    line.state().rs485_unreadable = true;
    let e = answer(|done| port.configure(terminated, done)).unwrap_err();
    assert_eq!(e.code, Code::NotSupported);
    // Closed as the port's thread ends, or failed with it when the call came in first.
    let e = answer(|done| port.set_lines(rts, done)).unwrap_err();
    assert!(matches!(e.code, Code::Closed | Code::System), "{e}");
}
