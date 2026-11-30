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
    sent: Vec<Vec<u8>>,
    /// OUT transfers sit until cancelled.
    hold_out: bool,
    /// A cancel never ends the transfer.
    deaf: bool,
    /// A cancelled transfer ends as unplugged.
    unplug_on_cancel: bool,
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
            if bus.unplug_on_cancel {
                return Some(Completion {
                    data: Vec::new(),
                    status: Status::Gone,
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
        let lane = Arc::new(Lane::default());
        let bus = Arc::new(Mutex::new(bus));
        let (theirs, wire) = (lane.clone(), bus.clone());
        let thread = std::thread::spawn(move || {
            let mut fake = Fake {
                bus: wire,
                pending: None,
                cancelled: false,
            };
            serve(&theirs, &mut fake, &|s, _| match s {
                Status::Gone => Error::gone(),
                _ => Error::new(Code::System, "failed"),
            });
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
    std::thread::sleep(Duration::from_millis(30));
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
    std::thread::sleep(Duration::from_millis(30));
    r.lane.abort(4);
    assert_eq!(got(&d).unwrap_err().code, Code::Cancelled);
    r.bus.lock().unwrap().hold_out = false;
    got(&e).unwrap();
    assert_eq!(r.bus.lock().unwrap().sent, [vec![1], vec![3], vec![5]]);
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

#[test]
fn a_backend_that_panics_still_answers_and_stops_the_endpoint() {
    let r = Running::new(Bus::default());
    let first = r.read(1, PANIC, None);
    let next = r.read(2, 8, None);
    assert_eq!(got(&first).unwrap_err().code, Code::System);
    assert_eq!(got(&next).unwrap_err().code, Code::System);
}
