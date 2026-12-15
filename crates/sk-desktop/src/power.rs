//! Power profiles, pressure monitoring and idle sleep prevention.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    System,
    Display,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Page,
    Worker(u64),
    Isolate(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldError {
    Unsupported,
    Refused,
}

#[cfg(feature = "power")]
mod holds;
#[cfg(feature = "power")]
pub use holds::{hold, holds, report, try_share, Hold, HoldInfo, RemoteHold};

#[cfg(all(feature = "power", target_os = "linux"))]
mod linux;
#[cfg(all(feature = "power", target_os = "linux"))]
mod wayland;
#[cfg(all(feature = "power", target_os = "linux"))]
pub use wayland::register_window;

/// A helper has no surfaces. Its host owns this lease until the helper releases it or exits.
#[cfg(all(feature = "power", target_os = "linux"))]
pub fn display_for_isolate(id: u64, reason: String) -> Result<Box<dyn Send>, HoldError> {
    let display = wayland::WINDOWS.inhibit()?;
    let hold = report(HoldInfo {
        level: Level::Display,
        reason,
        owner: Owner::Isolate(id),
        since: std::time::SystemTime::now(),
        backend: "wayland",
    });
    Ok(Box::new((display, hold)))
}

#[cfg(all(feature = "power", target_os = "macos"))]
mod mac;
#[cfg(all(feature = "power", target_os = "windows"))]
mod win;

mod monitor;

/// Runs a blocking acquisition off the UI and general task threads.
pub fn enqueue(job: Box<dyn FnOnce() + Send>) -> bool {
    use std::sync::{mpsc, Mutex};
    type Job = Box<dyn FnOnce() + Send>;
    static QUEUE: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);
    let mut queue = QUEUE.lock().unwrap_or_else(|p| p.into_inner());
    if queue.is_none() {
        let (tx, rx) = mpsc::channel::<Job>();
        if std::thread::Builder::new()
            .name("sk-power".into())
            .spawn(move || {
                for job in rx {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                }
            })
            .is_err()
        {
            return false;
        }
        *queue = Some(tx);
    }
    if queue.as_ref().unwrap().send(job).is_err() {
        *queue = None;
        return false;
    }
    true
}

#[cfg(all(test, feature = "power"))]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, feature = "power"))]
pub(crate) fn drain_queue() {
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(enqueue(Box::new(move || tx.send(()).unwrap())));
    rx.recv().unwrap();
}

pub use monitor::{
    init, pressure_sample, scheme, set_pressure_demand, Pressure, PressureSample, Scheme,
};

#[cfg(all(test, feature = "power", target_os = "linux"))]
pub(crate) use linux::screen_test;
