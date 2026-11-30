use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use super::*;

/// A length that makes the fake panic.
const PANIC: usize = 4242;

#[derive(Default)]
struct Bus {
    /// What the device sends, one arrival after another; an arrival ends with a short packet.
    arrivals: VecDeque<Vec<u8>>,
    /// What a cancelled IN transfer had taken in before the cancel.
    partial: Vec<u8>,
    asked: Vec<usize>,
    /// OUT transfers put on the bus.
    submitted: Vec<Vec<u8>>,
    sent: Vec<Vec<u8>>,
    /// OUT transfers sit until cancelled.
    hold_out: bool,
    /// A cancel never ends the transfer.
    deaf: bool,
    /// A cancelled transfer ends as unplugged.
    unplug_on_cancel: bool,
    /// An IN transfer ends with a fault on the bus.
    fault: bool,
    /// A cancelled transfer ends with a fault on the bus.
    fault_on_cancel: bool,
    cleared: usize,
}

struct Fake {
    bus: Arc<Mutex<Bus>>,
    pending: Option<(bool, usize, Vec<u8>)>,
    cancelled: bool,
}

impl Pipe for Fake {
    fn packet(&self) -> usize {
        64
    }

    fn submit_in(&mut self, len: usize) {
        assert!(len.is_multiple_of(64) && len > 0, "{len}");
        assert!(len != PANIC.div_ceil(64) * 64, "the fake panics");
        self.bus.lock().unwrap().asked.push(len);
        self.pending = Some((true, len, Vec::new()));
    }

    fn submit_out(&mut self, data: Vec<u8>) {
        self.bus.lock().unwrap().submitted.push(data.clone());
        self.pending = Some((false, 0, data));
    }

    fn wait(&mut self, timeout: Duration) -> Option<Completion> {
        let (is_in, len, data) = self.pending.take()?;
        let mut bus = self.bus.lock().unwrap();
        if self.cancelled && bus.deaf {
            drop(bus);
            self.pending = Some((is_in, len, data));
            std::thread::sleep(timeout.min(Duration::from_millis(5)));
            return None;
        }
        if self.cancelled {
            self.cancelled = false;
            if bus.unplug_on_cancel || bus.fault_on_cancel {
                let status = if bus.unplug_on_cancel {
                    Status::Gone
                } else {
                    Status::Fault
                };
                return Some(Completion {
                    data: Vec::new(),
                    status,
                });
            }
            let data = if is_in {
                std::mem::take(&mut bus.partial)
            } else {
                Vec::new()
            };
            return Some(Completion {
                data,
                status: Status::Cancelled,
            });
        }
        if !is_in && !bus.hold_out {
            bus.sent.push(data);
            return Some(Completion {
                data: Vec::new(),
                status: Status::Done,
            });
        }
        if is_in && bus.fault {
            return Some(Completion {
                data: Vec::new(),
                status: Status::Fault,
            });
        }
        if is_in && let Some(mut arrival) = bus.arrivals.pop_front() {
            if arrival.len() > len {
                let rest = arrival.split_off(len);
                bus.arrivals.push_front(rest);
            }
            return Some(Completion {
                data: arrival,
                status: Status::Done,
            });
        }
        drop(bus);
        self.pending = Some((is_in, len, data));
        std::thread::sleep(timeout.min(Duration::from_millis(5)));
        None
    }

    fn cancel(&mut self) {
        self.cancelled = true;
    }

    fn clear_halt(&mut self) -> Result<()> {
        self.bus.lock().unwrap().cleared += 1;
        Ok(())
    }
}

struct Running {
    lane: Arc<Lane>,
    bus: Arc<Mutex<Bus>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    fn new(bus: Bus) -> Running {
        Running::with(bus, |s, _| match s {
            Status::Gone => Error::gone(),
            _ => Error::new(Code::System, "failed"),
        })
    }

    fn with(bus: Bus, failure: impl Fn(Status, bool) -> Error + Send + 'static) -> Running {
        let lane = Arc::new(Lane::default());
        let bus = Arc::new(Mutex::new(bus));
        let (theirs, wire) = (lane.clone(), bus.clone());
        let thread = std::thread::spawn(move || {
            let mut fake = Fake {
                bus: wire,
                pending: None,
                cancelled: false,
            };
            serve(&theirs, &mut fake, &failure);
        });
        Running {
            lane,
            bus,
            thread: Some(thread),
        }
    }

    fn read(&self, id: u64, len: usize, timeout: Option<Duration>) -> Receiver<Result<Vec<u8>>> {
        let (tx, rx) = mpsc::channel();
        self.lane.push(Op::In {
            id,
            len,
            timeout,
            done: Box::new(move |r| {
                let _ = tx.send(r);
            }),
        });
        rx
    }

    fn write(&self, id: u64, data: Vec<u8>) -> Receiver<Result<()>> {
        let (tx, rx) = mpsc::channel();
        self.lane.push(Op::Out {
            id,
            data,
            timeout: None,
            done: Box::new(move |r| {
                let _ = tx.send(r);
            }),
        });
        rx
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.lane.stop(Error::closed());
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}

fn got<T>(rx: &Receiver<Result<T>>) -> Result<T> {
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

fn bytes(range: std::ops::Range<u8>) -> Vec<u8> {
    range.collect()
}

fn until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Running {
    fn on_bus(&self, data: Vec<u8>) {
        until("the OUT transfer is on the bus", || {
            self.bus.lock().unwrap().submitted.last() == Some(&data)
        });
    }

    fn queue(&self) -> (Option<u64>, Vec<u64>) {
        let s = self.lane.lock();
        (s.current, s.ops.iter().filter_map(Op::id).collect())
    }
}

#[test]
fn a_read_asks_for_whole_packets_and_what_is_left_over_goes_to_the_next_read() {
    let r = Running::new(Bus {
        arrivals: [bytes(0..100)].into(),
        ..Bus::default()
    });
    assert_eq!(got(&r.read(1, 10, None)).unwrap(), bytes(0..10));
    assert_eq!(got(&r.read(2, 100, None)).unwrap(), bytes(10..64));
    assert_eq!(got(&r.read(3, 100, None)).unwrap(), bytes(64..100));
    assert_eq!(r.bus.lock().unwrap().asked, [64, 128]);
}

#[test]
fn what_came_before_a_timeout_goes_to_the_next_read() {
    let r = Running::new(Bus {
        partial: bytes(0..64),
        ..Bus::default()
    });
    let e = got(&r.read(1, 200, Some(Duration::from_millis(30)))).unwrap_err();
    assert_eq!(e.code, Code::TimedOut);
    assert_eq!(got(&r.read(2, 10, None)).unwrap(), bytes(0..10));
    assert_eq!(got(&r.read(3, 100, None)).unwrap(), bytes(10..64));
    assert_eq!(r.bus.lock().unwrap().asked, [256]);
}

#[test]
fn an_abort_ends_only_its_own_transfer_and_the_rest_keep_their_order() {
    let r = Running::new(Bus {
        hold_out: true,
        ..Bus::default()
    });
    let a = r.write(1, vec![1]);
    let b = r.write(2, vec![2]);
    let c = r.write(3, vec![3]);
    r.on_bus(vec![1]);
    assert_eq!(r.queue(), (Some(1), vec![2, 3]));
    r.lane.abort(2);
    assert_eq!(got(&b).unwrap_err().code, Code::Cancelled);
    assert!(a.try_recv().is_err(), "the first is still on the bus");
    r.bus.lock().unwrap().hold_out = false;
    got(&a).unwrap();
    got(&c).unwrap();
    assert_eq!(r.bus.lock().unwrap().sent, [vec![1], vec![3]]);

    r.bus.lock().unwrap().hold_out = true;
    let d = r.write(4, vec![4]);
    let e = r.write(5, vec![5]);
    r.on_bus(vec![4]);
    assert_eq!(r.queue(), (Some(4), vec![5]));
    r.lane.abort(4);
    assert_eq!(got(&d).unwrap_err().code, Code::Cancelled);
    r.bus.lock().unwrap().hold_out = false;
    got(&e).unwrap();
    assert_eq!(r.bus.lock().unwrap().sent, [vec![1], vec![3], vec![5]]);
}

#[test]
fn an_abort_between_taking_a_transfer_and_submitting_it_sends_nothing() {
    let lane = Lane::default();
    let bus = Arc::new(Mutex::new(Bus::default()));
    let mut fake = Fake {
        bus: bus.clone(),
        pending: None,
        cancelled: false,
    };
    let (tx, rx) = mpsc::channel();
    lane.push(Op::Out {
        id: 1,
        data: vec![1],
        timeout: None,
        done: Box::new(move |r| {
            let _ = tx.send(r);
        }),
    });
    let op = lane.next().unwrap();
    lane.abort(1);
    let failure = |_: Status, _: bool| Error::new(Code::System, "failed");
    run(&lane, &mut fake, &mut VecDeque::new(), op, &failure);
    assert_eq!(got(&rx).unwrap_err().code, Code::Cancelled);
    assert!(bus.lock().unwrap().submitted.is_empty());
    assert_eq!(lane.lock().current, None);
}

#[test]
fn a_stop_fails_the_transfer_on_the_bus_and_those_waiting_and_a_full_queue_refuses() {
    let r = Running::new(Bus::default());
    let waiting: Vec<_> = (0..QUEUE as u64).map(|id| r.read(id, 8, None)).collect();
    let over = r.read(99, 8, None);
    assert_eq!(got(&over).unwrap_err().code, Code::Invalid);
    r.lane.stop(Error::gone());
    for w in &waiting {
        assert_eq!(got(w).unwrap_err().code, Code::Gone);
    }
    assert_eq!(got(&r.read(100, 8, None)).unwrap_err().code, Code::Gone);
}

#[test]
fn a_cancel_the_system_never_ends_still_answers_and_stops_the_endpoint() {
    let r = Running::new(Bus {
        deaf: true,
        ..Bus::default()
    });
    let first = r.read(1, 8, Some(Duration::from_millis(20)));
    let next = r.read(2, 8, None);
    assert_eq!(got(&first).unwrap_err().code, Code::System);
    assert_eq!(got(&next).unwrap_err().code, Code::System);
}

#[test]
fn a_transfer_given_up_on_that_ends_unplugged_reports_the_device_gone() {
    let r = Running::new(Bus {
        unplug_on_cancel: true,
        ..Bus::default()
    });
    let e = got(&r.read(1, 8, Some(Duration::from_millis(20)))).unwrap_err();
    assert_eq!(e.code, Code::Gone);
}

struct Judged {
    running: Running,
    /// The device was marked gone.
    lost: Arc<AtomicBool>,
    probes: Arc<AtomicUsize>,
}

/// `bus` with failures judged by [`judge`]. The first probe of the device fails; after it the
/// system says the device left if it `departs`, and otherwise the device answers. The wait is
/// long, so the outcome comes from the probes rather than from the deadline.
fn judged(bus: Bus, departs: bool) -> Judged {
    let gone = Arc::new(AtomicBool::new(false));
    let lost = Arc::new(AtomicBool::new(false));
    let probes = Arc::new(AtomicUsize::new(0));
    let (g, l, n) = (gone.clone(), lost.clone(), probes.clone());
    let running = Running::with(bus, move |s, out| {
        let answers = || {
            let first = n.fetch_add(1, Ordering::AcqRel) == 0;
            if first && departs {
                g.store(true, Ordering::Release);
            }
            !first && !departs
        };
        let presence = Presence {
            gone: &|| g.load(Ordering::Acquire),
            listed: &|| true,
            answers: &answers,
            lose: &|| l.store(true, Ordering::Release),
        };
        judge(s, out, &presence, &|| None, Duration::from_secs(30))
    });
    Judged {
        running,
        lost,
        probes,
    }
}

fn faulting() -> Bus {
    Bus {
        fault: true,
        ..Bus::default()
    }
}

#[test]
fn a_fault_while_the_device_leaves_reports_it_gone() {
    let j = judged(faulting(), true);
    assert_eq!(
        got(&j.running.read(1, 8, None)).unwrap_err().code,
        Code::Gone
    );
    assert!(j.lost.load(Ordering::Acquire));
    assert_eq!(j.probes.load(Ordering::Acquire), 1);
}

#[test]
fn a_fault_on_a_device_that_stays_is_an_error_of_the_bus() {
    let j = judged(faulting(), false);
    assert_eq!(
        got(&j.running.read(1, 8, None)).unwrap_err().code,
        Code::System
    );
    assert!(!j.lost.load(Ordering::Acquire));
    assert_eq!(j.probes.load(Ordering::Acquire), 2);
}

#[test]
fn a_transfer_given_up_on_that_ends_in_a_fault_is_gone_only_if_the_device_left() {
    let bus = || Bus {
        fault_on_cancel: true,
        ..Bus::default()
    };
    let soon = Some(Duration::from_millis(20));
    let j = judged(bus(), true);
    assert_eq!(
        got(&j.running.read(1, 8, soon)).unwrap_err().code,
        Code::Gone
    );
    assert!(j.lost.load(Ordering::Acquire));
    let j = judged(bus(), false);
    assert_eq!(
        got(&j.running.read(1, 8, soon)).unwrap_err().code,
        Code::TimedOut
    );
    assert!(!j.lost.load(Ordering::Acquire));
}

#[test]
fn an_aborted_read_leaves_the_bytes_kept_for_the_next() {
    let lane = Lane::default();
    let mut fake = Fake {
        bus: Arc::new(Mutex::new(Bus::default())),
        pending: None,
        cancelled: false,
    };
    let failure = |_: Status, _: bool| Error::new(Code::System, "failed");
    let mut stash: VecDeque<u8> = bytes(0..3).into();
    let read = |id| {
        let (tx, rx) = mpsc::channel();
        lane.push(Op::In {
            id,
            len: 8,
            timeout: None,
            done: Box::new(move |r| {
                let _ = tx.send(r);
            }),
        });
        rx
    };
    let first = read(1);
    let op = lane.next().unwrap();
    lane.abort(1);
    run(&lane, &mut fake, &mut stash, op, &failure);
    assert_eq!(got(&first).unwrap_err().code, Code::Cancelled);
    let second = read(2);
    let op = lane.next().unwrap();
    run(&lane, &mut fake, &mut stash, op, &failure);
    assert_eq!(got(&second).unwrap(), bytes(0..3));
}

#[test]
fn a_clear_halt_taken_before_a_stop_does_not_run() {
    let lane = Lane::default();
    let mut fake = Fake {
        bus: Arc::new(Mutex::new(Bus::default())),
        pending: None,
        cancelled: false,
    };
    let (tx, rx) = mpsc::channel();
    lane.push(Op::ClearHalt {
        done: Box::new(move |r| {
            let _ = tx.send(r);
        }),
    });
    let op = lane.next().unwrap();
    lane.stop(Error::closed());
    let failure = |_: Status, _: bool| Error::new(Code::System, "failed");
    run(&lane, &mut fake, &mut VecDeque::new(), op, &failure);
    assert_eq!(got(&rx).unwrap_err().code, Code::Closed);
    assert_eq!(fake.bus.lock().unwrap().cleared, 0);
}

#[test]
fn a_backend_that_panics_still_answers_and_stops_the_endpoint() {
    let r = Running::new(Bus::default());
    let first = r.read(1, PANIC, None);
    let next = r.read(2, 8, None);
    assert_eq!(got(&first).unwrap_err().code, Code::System);
    assert_eq!(got(&next).unwrap_err().code, Code::System);
}
