//! The USB HID interfaces there are, and a watch that lists them again whenever the system says
//! one may have come or gone.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use crate::sys::{self, Waker};
use crate::DeviceInfo;

/// Every USB HID interface with at least one collection an app may reach, by id. macOS opens an
/// interface whole, so there one with a blocked collection is never reachable.
pub fn list() -> io::Result<Vec<DeviceInfo>> {
    let mut devices = all()?;
    devices
        .retain(|d| !d.collections.is_empty() && !(cfg!(target_os = "macos") && d.has_blocked()));
    Ok(devices)
}

/// Every USB HID interface, those with only blocked collections too.
pub(crate) fn all() -> io::Result<Vec<DeviceInfo>> {
    let mut devices = sys::devices()?;
    devices.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(devices)
}

/// How long the system must be quiet before the devices are listed again: drivers and udev
/// finish their part a little after the first notice.
const DEBOUNCE: Duration = Duration::from_millis(100);
/// A notice that never quiets down still gets a list this soon.
const DEBOUNCE_MAX: Duration = Duration::from_millis(1000);
/// One more list this long after the last notice, for what is finished later still.
const LATE: Duration = Duration::from_millis(2000);
/// A list that failed is tried again this much later for each try so far, up to `TRIES` times.
const RETRY: Duration = Duration::from_millis(250);
const TRIES: u32 = 5;

pub(crate) enum Woke {
    /// The system says a device may have come or gone.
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

/// Watches the system's HID devices until dropped.
pub struct Watch {
    stop: Arc<Stop>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.stopped.store(true, Ordering::Release);
        self.stop.waker.wake();
    }
}

/// Calls `on` on a thread of its own with the devices there are now, as [`list`] gives them, and
/// then with every list that differs from the one before.
pub fn watch(on: impl Fn(Vec<DeviceInfo>) + Send + 'static) -> io::Result<Watch> {
    let stop = Arc::new(Stop {
        stopped: AtomicBool::new(false),
        waker: Waker::new()?,
    });
    let (started, ready) = mpsc::channel();
    let theirs = stop.clone();
    std::thread::Builder::new()
        .name("skathi-hid-watch".into())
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

/// When to list again after a list failed, or `None` once it has failed too often in a row.
fn failed(tries: &mut u32) -> Option<Instant> {
    *tries += 1;
    (*tries <= TRIES).then(|| Instant::now() + RETRY * *tries)
}

fn run(
    mut source: impl Source,
    stop: &Stop,
    list: impl Fn() -> io::Result<Vec<DeviceInfo>>,
    on: impl Fn(Vec<DeviceInfo>),
) {
    let mut tries = 0u32;
    let mut retry: Option<Instant> = None;
    let mut known = match list() {
        Ok(d) => d,
        Err(_) => {
            retry = failed(&mut tries);
            Vec::new()
        }
    };
    if stop.is_set() {
        return;
    }
    on(known.clone());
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
                tries = 0;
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
        let Ok(devices) = list() else {
            // What was known stays known until a list succeeds.
            retry = failed(&mut tries);
            continue;
        };
        tries = 0;
        if stop.is_set() {
            return;
        }
        if devices != known {
            known = devices;
            on(known.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_lists_devices_and_a_watch_starts_and_stops() {
        for d in list().unwrap() {
            assert!(!d.collections.is_empty(), "{d:?}");
        }
        drop(watch(|_| {}).unwrap());
    }

    /// Says a device changed once, then waits as asked, until told to stop.
    struct Fake {
        changed: bool,
        stop: Arc<AtomicBool>,
        until: Instant,
    }

    impl Source for Fake {
        fn wait(&mut self, timeout: Option<Duration>) -> Woke {
            if self.stop.load(Ordering::Acquire) || Instant::now() > self.until {
                return Woke::Stop;
            }
            if !std::mem::replace(&mut self.changed, true) {
                return Woke::Changed;
            }
            std::thread::sleep(timeout.unwrap_or(Duration::from_millis(10)));
            Woke::Quiet
        }
    }

    #[test]
    fn a_device_removed_while_the_late_list_fails_is_reported_by_the_retry() {
        let gone = Arc::new(AtomicBool::new(false));
        let stop = Stop {
            stopped: AtomicBool::new(false),
            waker: Waker::new().unwrap(),
        };
        let device = DeviceInfo {
            id: "probe".into(),
            ..DeviceInfo::default()
        };
        // The first list and the prompt one after the notice still see the device; the late one
        // fails, and the device is gone by the next.
        let answers = std::sync::Mutex::new(vec![
            Ok(vec![device.clone()]),
            Ok(vec![device.clone()]),
            Err(io::Error::other("busy")),
            Ok(Vec::new()),
        ]);
        let seen = std::sync::Mutex::new(Vec::new());
        let source = Fake {
            changed: false,
            stop: gone.clone(),
            until: Instant::now() + Duration::from_secs(20),
        };
        run(
            source,
            &stop,
            || {
                let mut a = answers.lock().unwrap();
                if a.len() > 1 {
                    a.remove(0)
                } else {
                    Ok(Vec::new())
                }
            },
            |d| {
                if d.is_empty() {
                    gone.store(true, Ordering::Release);
                }
                seen.lock().unwrap().push(d.len());
            },
        );
        assert_eq!(*seen.lock().unwrap(), [1, 0]);
    }
}
