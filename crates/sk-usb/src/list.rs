//! The USB devices there are, and a watch that lists them again whenever the system says one may
//! have come or gone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::task::Context;
use std::thread::Thread;
use std::time::{Duration, Instant};

use nusb::MaybeFuture;

use crate::info::hidden;
use crate::{park, Code, DeviceInfo, Error, InterfaceInfo, Result};

/// The id a device keeps while it is plugged in.
pub(crate) fn id_of(d: &nusb::DeviceInfo) -> String {
    #[cfg(windows)]
    return d.instance_id().to_string_lossy().into_owned();
    #[cfg(target_os = "linux")]
    return format!("{}-{}", d.busnum(), d.device_address());
    #[cfg(target_os = "macos")]
    return format!("{:x}", d.registry_entry_id());
}

fn drivers(d: &nusb::DeviceInfo, numbers: &[u8]) -> Vec<Option<String>> {
    #[cfg(windows)]
    return crate::windows::drivers(d, numbers);
    #[cfg(target_os = "linux")]
    return crate::linux::drivers(d, numbers);
    #[cfg(target_os = "macos")]
    return {
        let _ = d;
        vec![None; numbers.len()]
    };
}

pub(crate) fn info_of(d: &nusb::DeviceInfo) -> DeviceInfo {
    let mut interfaces: Vec<InterfaceInfo> = d
        .interfaces()
        .map(|i| InterfaceInfo {
            number: i.interface_number(),
            class: i.class(),
            subclass: i.subclass(),
            protocol: i.protocol(),
            name: i.interface_string().map(str::to_string),
            driver: None,
        })
        .collect();
    interfaces.sort_by_key(|i| i.number);
    interfaces.dedup_by_key(|i| i.number);
    let numbers: Vec<u8> = interfaces.iter().map(|i| i.number).collect();
    for (i, driver) in interfaces.iter_mut().zip(drivers(d, &numbers)) {
        i.driver = driver;
    }
    let text = |s: Option<&str>| {
        s.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    DeviceInfo {
        id: id_of(d),
        vendor_id: d.vendor_id(),
        product_id: d.product_id(),
        device_version: d.device_version(),
        usb_version: d.usb_version(),
        class: d.class(),
        subclass: d.subclass(),
        protocol: d.protocol(),
        manufacturer: text(d.manufacturer_string()),
        product: text(d.product_string()),
        serial_number: text(d.serial_number()),
        interfaces,
    }
}

/// Every device the module lists, with what the system needs to open it.
pub(crate) fn listed() -> Result<Vec<(DeviceInfo, nusb::DeviceInfo)>> {
    // WSL and some containers have no USB bus at all.
    if cfg!(target_os = "linux") && !std::path::Path::new("/sys/bus/usb/devices").exists() {
        return Ok(Vec::new());
    }
    let all = nusb::list_devices()
        .wait()
        .map_err(|e| Error::usb(&e, "listing the USB devices"))?;
    let mut out: Vec<(DeviceInfo, nusb::DeviceInfo)> = all
        .filter_map(|d| {
            let info = info_of(&d);
            (!hidden(
                info.class,
                info.vendor_id,
                info.product_id,
                &info.interfaces,
            ))
            .then_some((info, d))
        })
        .collect();
    out.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    Ok(out)
}

/// Every USB device there is but hubs and security keys, by id.
pub fn list() -> Result<Vec<DeviceInfo>> {
    Ok(listed()?.into_iter().map(|(d, _)| d).collect())
}

/// Whether the device is still in the system's list: a stall and an unplug can look alike.
pub(crate) fn present(id: nusb::DeviceId) -> bool {
    nusb::list_devices()
        .wait()
        .map_or(true, |mut all| all.any(|d| d.id() == id))
}

/// How long the system must be quiet before the devices are listed again: drivers and udev
/// finish their part a little after the first notice, and Windows readies the interfaces of a
/// device after it says the device came.
const DEBOUNCE: Duration = Duration::from_millis(100);
/// A notice that never quiets down still gets a list this soon.
const DEBOUNCE_MAX: Duration = Duration::from_millis(1000);
/// One more list this long after the last notice, for what is finished later still.
const LATE: Duration = Duration::from_millis(2000);
/// A list that failed is tried again this much later for each try so far, up to `TRIES` of it,
/// until one succeeds.
const RETRY: Duration = Duration::from_millis(250);
const TRIES: u32 = 5;

pub(crate) enum Woke {
    /// The system says a device may have come or gone.
    Changed,
    Stop,
    Quiet,
}

pub(crate) trait Source {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke;
}

struct Stop {
    stopped: AtomicBool,
    thread: Mutex<Option<Thread>>,
}

impl Stop {
    fn is_set(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

/// nusb's notices, waited on by parking the watch's thread.
struct Notices {
    watch: nusb::hotplug::HotplugWatch,
    stop: Arc<Stop>,
}

impl Source for Notices {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke {
        let waker = park::waker();
        let mut cx = Context::from_waker(&waker);
        let until = timeout.and_then(|t| Instant::now().checked_add(t));
        loop {
            if self.stop.is_set() {
                return Woke::Stop;
            }
            match park::ready(&mut self.watch, &mut cx) {
                None => return Woke::Stop,
                Some(events) if !events.is_empty() => return Woke::Changed,
                Some(_) => {}
            }
            match until {
                Some(u) if Instant::now() >= u => return Woke::Quiet,
                Some(u) => std::thread::park_timeout(u.saturating_duration_since(Instant::now())),
                None => std::thread::park(),
            }
        }
    }
}

/// Watches the system's USB devices until dropped.
pub struct Watch {
    stop: Arc<Stop>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.stopped.store(true, Ordering::Release);
        if let Some(t) = &*self.stop.thread.lock().unwrap_or_else(|e| e.into_inner()) {
            t.unpark();
        }
    }
}

/// Calls `on` on a thread of its own with the devices there are now, as [`list`] gives them, and
/// then with every list that differs from the one before.
pub fn watch(on: impl Fn(Vec<DeviceInfo>) + Send + 'static) -> Result<Watch> {
    let stop = Arc::new(Stop {
        stopped: AtomicBool::new(false),
        thread: Mutex::new(None),
    });
    let (started, ready) = mpsc::channel();
    let theirs = stop.clone();
    std::thread::Builder::new()
        .name("skathi-usb-watch".into())
        .spawn(move || {
            *theirs.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current());
            let watch = match nusb::watch_devices() {
                Ok(w) => w,
                Err(e) => {
                    let _ = started.send(Err(Error::usb(&e, "watching the USB devices")));
                    return;
                }
            };
            let _ = started.send(Ok(()));
            let source = Notices {
                watch,
                stop: theirs.clone(),
            };
            run(source, &|| theirs.is_set(), list, on);
        })
        .map_err(|e| Error::new(Code::System, format!("starting the watch: {e}")))?;
    ready
        .recv()
        .unwrap_or_else(|_| Err(Error::new(Code::System, "the watch thread ended")))?;
    Ok(Watch { stop })
}

/// When to list again after a list failed, or `None` once it has failed too often in a row.
fn failed(tries: &mut u32) -> Option<Instant> {
    *tries = (*tries + 1).min(TRIES);
    Some(Instant::now() + RETRY * *tries)
}

pub(crate) fn run(
    mut source: impl Source,
    stopped: &dyn Fn() -> bool,
    list: impl Fn() -> Result<Vec<DeviceInfo>>,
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
    if stopped() {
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
        if stopped() {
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
        if stopped() {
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
            assert!(!hidden(d.class, d.vendor_id, d.product_id, &d.interfaces));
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

    fn device(id: &str) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            ..DeviceInfo::default()
        }
    }

    #[test]
    fn a_burst_of_notices_lists_once_and_a_failed_list_is_tried_again() {
        let answers = Mutex::new(vec![
            Ok(vec![]),
            Err(Error::new(Code::System, "busy")),
            Ok(vec![device("a")]),
        ]);
        let calls = Mutex::new(0);
        let next = || {
            *calls.lock().unwrap() += 1;
            let mut a = answers.lock().unwrap();
            if a.len() > 1 {
                a.remove(0)
            } else {
                a[0].clone()
            }
        };
        let seen = Mutex::new(Vec::new());
        use Woke::{Changed, Quiet};
        let script = vec![Changed, Changed, Changed, Quiet, Quiet, Quiet];
        run(Script(script), &|| false, next, |l| {
            seen.lock().unwrap().push(l)
        });
        assert_eq!(*seen.lock().unwrap(), [vec![], vec![device("a")]]);
    }
}
