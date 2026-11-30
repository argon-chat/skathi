//! The serial ports there are, what USB says of their devices, and a watch that lists them again
//! whenever the system says one may have come or gone.

use std::cmp::Ordering as Order;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use crate::sys::{self, Waker};

/// What USB says of a port's device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usb {
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial_number: Option<String>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    /// The USB interface the port belongs to.
    pub interface: Option<u8>,
}

impl Usb {
    /// The same device and interface, whatever it calls itself.
    pub fn same_device(&self, other: &Usb) -> bool {
        self.vendor_id == other.vendor_id
            && self.product_id == other.product_id
            && self.serial_number == other.serial_number
            && self.interface == other.interface
    }

    /// Both without USB data, or both the same device.
    pub fn same(a: &Option<Usb>, b: &Option<Usb>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same_device(b),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// What [`crate::open`] takes: a device node, or a port name on Windows.
    pub path: String,
    /// How the system names the port.
    pub name: String,
    pub usb: Option<Usb>,
    /// Linux: the links under /dev/serial/by-id and by-path that lead to it.
    pub aliases: Vec<String>,
}

/// Compares runs of digits by their value: COM9 before COM10.
pub fn natural(a: &str, b: &str) -> Order {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Order::Equal,
            (None, _) => return Order::Less,
            (_, None) => return Order::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let run = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
                let (n, m) = (run(a), run(b));
                let (x, y) = (&a[..n], &b[..m]);
                let zeros = |s: &[u8]| s.iter().take_while(|&&c| c == b'0').count();
                let (x, y) = (&x[zeros(x)..], &y[zeros(y)..]);
                let by_value = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
                if by_value != Order::Equal {
                    return by_value;
                }
                (a, b) = (&a[n..], &b[m..]);
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(y);
                }
                (a, b) = (&a[1..], &b[1..]);
            }
        }
    }
}

/// Every serial port with a device behind it, by path.
pub fn list() -> io::Result<Vec<PortInfo>> {
    let mut ports = sys::ports()?;
    ports.sort_by(|a, b| natural(&a.path, &b.path).then_with(|| a.path.cmp(&b.path)));
    Ok(ports)
}

/// How long the system must be quiet before the ports are listed again: drivers, udev and the
/// registry finish their part a little after the first notice.
const DEBOUNCE: Duration = Duration::from_millis(100);
/// A notice that never quiets down still gets a list this soon.
const DEBOUNCE_MAX: Duration = Duration::from_millis(1000);
/// One more list this long after the last notice, for what is finished later still.
const LATE: Duration = Duration::from_millis(2000);

pub(crate) enum Woke {
    /// The system says a port may have come or gone.
    Changed,
    Stop,
    Quiet,
}

/// What a platform's watch waits on.
pub(crate) trait Source {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke;
}

pub(crate) struct Stop {
    pub(crate) stopped: AtomicBool,
    pub(crate) waker: Waker,
}

impl Stop {
    pub(crate) fn is_set(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

/// Watches the system's serial ports until dropped.
pub struct Watch {
    stop: Arc<Stop>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.stopped.store(true, Ordering::Release);
        self.stop.waker.wake();
    }
}

/// Calls `on` on a thread of its own with the ports there are now, and then with every list
/// that differs from the one before.
pub fn watch(on: impl Fn(Vec<PortInfo>) + Send + 'static) -> io::Result<Watch> {
    let stop = Arc::new(Stop {
        stopped: AtomicBool::new(false),
        waker: Waker::new()?,
    });
    let (started, ready) = mpsc::channel();
    let theirs = stop.clone();
    std::thread::Builder::new()
        .name("skathi-serial-watch".into())
        .spawn(move || {
            // The source is made here: on macOS it belongs to this thread's run loop.
            let source = match sys::Source::new(theirs.clone()) {
                Ok(s) => s,
                Err(e) => {
                    let _ = started.send(Err(e));
                    return;
                }
            };
            let _ = started.send(Ok(()));
            run(source, &theirs, list, on);
        })?;
    ready
        .recv()
        .unwrap_or_else(|_| Err(io::Error::other("the watch thread ended")))?;
    Ok(Watch { stop })
}

/// A list that failed is tried again this much later for each failure in a row, at most five
/// times as much.
const RETRY: Duration = Duration::from_millis(250);
const TRIES: u32 = 5;

fn failed(tries: &mut u32) -> Option<Instant> {
    *tries = (*tries + 1).min(TRIES);
    Some(Instant::now() + RETRY * *tries)
}

fn run(
    mut source: impl Source,
    stop: &Stop,
    list: impl Fn() -> io::Result<Vec<PortInfo>>,
    on: impl Fn(Vec<PortInfo>),
) {
    let mut tries = 0u32;
    let mut retry: Option<Instant> = None;
    let mut known = match list() {
        Ok(ports) => ports,
        Err(_) => {
            retry = failed(&mut tries);
            Vec::new()
        }
    };
    on(known.clone());
    // The first notice not yet listed, and the time of the last one.
    let mut pending: Option<Instant> = None;
    let mut last: Option<Instant> = None;
    let mut late = false;
    loop {
        let now = Instant::now();
        let soon = pending
            .zip(last)
            .map(|(p, l)| (l + DEBOUNCE).min(p + DEBOUNCE_MAX));
        let later = last.filter(|_| late).map(|l| l + LATE);
        let due = soon.into_iter().chain(later).chain(retry).min();
        match source.wait(due.map(|d| d.saturating_duration_since(now))) {
            Woke::Stop => return,
            Woke::Changed => {
                let now = Instant::now();
                pending.get_or_insert(now);
                last = Some(now);
                late = true;
            }
            Woke::Quiet => {}
        }
        if stop.is_set() {
            return;
        }
        let now = Instant::now();
        let soon_due = pending
            .zip(last)
            .is_some_and(|(p, l)| (l + DEBOUNCE).min(p + DEBOUNCE_MAX) <= now);
        let late_due = late && last.is_some_and(|l| l + LATE <= now);
        let retry_due = retry.is_some_and(|r| r <= now);
        if !soon_due && !late_due && !retry_due {
            continue;
        }
        pending = None;
        if late_due {
            late = false;
        }
        retry = None;
        let Ok(ports) = list() else {
            // What was known stays known until a list succeeds.
            retry = failed(&mut tries);
            continue;
        };
        tries = 0;
        if stop.is_set() {
            return;
        }
        if ports != known {
            known = ports;
            on(known.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn ports_sort_by_the_value_of_their_numbers() {
        let mut names = [
            "COM10",
            "COM9",
            "COM1",
            "/dev/ttyUSB10",
            "/dev/ttyUSB2",
            "/dev/ttyS0",
            "/dev/ttyACM1",
            "COM02",
        ];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "/dev/ttyACM1",
                "/dev/ttyS0",
                "/dev/ttyUSB2",
                "/dev/ttyUSB10",
                "COM1",
                "COM02",
                "COM9",
                "COM10",
            ]
        );
    }

    #[test]
    fn this_machine_lists_ports_open_takes_and_a_watch_starts_and_stops() {
        for p in list().unwrap() {
            #[cfg(unix)]
            assert!(crate::unix_name_ok(&p.path), "{p:?}");
            #[cfg(windows)]
            assert!(crate::windows_name(&p.path).is_some(), "{p:?}");
        }
        drop(watch(|_| {}).unwrap());
    }

    struct Script(Vec<Woke>);

    impl Source for Script {
        fn wait(&mut self, timeout: Option<Duration>) -> Woke {
            if self.0.is_empty() {
                return Woke::Stop;
            }
            if let Some(t) = timeout {
                std::thread::sleep(t.min(Duration::from_millis(150)));
            }
            self.0.remove(0)
        }
    }

    fn port(path: &str) -> PortInfo {
        PortInfo {
            path: path.into(),
            name: path.into(),
            usb: None,
            aliases: Vec::new(),
        }
    }

    #[test]
    fn a_burst_of_notices_lists_once_and_only_a_different_list_is_handed_on() {
        let lists = Mutex::new(vec![vec![], vec![port("/dev/ttyACM0")], vec![]]);
        let calls = Mutex::new(0);
        let next = || {
            *calls.lock().unwrap() += 1;
            let mut l = lists.lock().unwrap();
            Ok(if l.len() > 1 {
                l.remove(0)
            } else {
                l[0].clone()
            })
        };
        let seen = Mutex::new(Vec::new());
        let stop = Stop {
            stopped: AtomicBool::new(false),
            waker: Waker::new().unwrap(),
        };
        use Woke::{Changed, Quiet};
        let script = vec![Changed, Changed, Changed, Quiet, Quiet];
        run(Script(script), &stop, next, |l| {
            seen.lock().unwrap().push(l)
        });
        assert_eq!(*seen.lock().unwrap(), [vec![], vec![port("/dev/ttyACM0")]]);
        assert_eq!(*calls.lock().unwrap(), 2);
    }

    #[test]
    fn a_port_removed_while_a_list_fails_is_reported_by_the_retry() {
        let lists = Mutex::new(vec![
            Ok(vec![port("/dev/ttyACM0")]),
            Err(io::Error::other("busy")),
            Ok(vec![]),
        ]);
        let next = || {
            let mut l = lists.lock().unwrap();
            if l.len() > 1 {
                l.remove(0)
            } else {
                Ok(vec![])
            }
        };
        let seen = Mutex::new(Vec::new());
        let stop = Stop {
            stopped: AtomicBool::new(false),
            waker: Waker::new().unwrap(),
        };
        use Woke::{Changed, Quiet};
        let script = vec![Changed, Quiet, Quiet, Quiet, Quiet, Quiet, Quiet];
        run(Script(script), &stop, next, |l| {
            seen.lock().unwrap().push(l.len())
        });
        assert_eq!(*seen.lock().unwrap(), [1, 0]);
    }
}
