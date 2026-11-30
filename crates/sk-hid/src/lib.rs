//! USB HID devices for Skathi's `skathi:hid`: the interfaces there are with their top-level
//! collections, opening one for this process alone, input reports, output and feature reports
//! with timeouts, and unplug detection. Collections that carry keys, pointers, touches or
//! security keys are never opened. Nothing here knows about JS.

mod descriptor;
mod device;
mod error;
mod info;
mod list;
#[cfg(any(target_os = "linux", test))]
mod slot;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as sys;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("sk-hid supports Linux, macOS and Windows");

pub use descriptor::Kind;
pub use device::{open, Choose, Device, InputReport, Opened, Reply, QUEUE};
pub use error::{Code, Error, Result};
pub use info::{blocked, descriptor_blocked, Collection, DeviceInfo, Report};
pub use list::{list, watch, Watch};

#[cfg(test)]
pub(crate) mod test_util {
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::{Reply, Result};

    pub(crate) fn later<T: Send + 'static>(
        call: impl FnOnce(Reply<T>),
    ) -> mpsc::Receiver<Result<T>> {
        let (tx, rx) = mpsc::channel();
        call(Box::new(move |r| {
            let _ = tx.send(r);
        }));
        rx
    }

    pub(crate) fn answer<T: Send + 'static>(call: impl FnOnce(Reply<T>)) -> Result<T> {
        later(call)
            .recv_timeout(Duration::from_secs(10))
            .expect("the device answers")
    }
}
