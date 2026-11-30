//! USB devices for Skathi's `skathi:usb`: the devices there are with their descriptors, opening
//! one for this process alone, claiming its interfaces, control transfers to what a claimed
//! interface owns, bulk and interrupt transfers with timeouts and cancel, and unplug detection.
//! Hubs and security keys are never listed, and a HID interface with a keyboard, a pointer or a
//! security key never opens. Nothing here knows about JS.

mod control;
mod device;
mod error;
mod info;
mod list;
mod park;
mod pipe;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("sk-usb supports Linux, macOS and Windows");

pub use control::{Recipient, RequestType, Setup};
pub use device::{open, Call, Choose, Device, Opened, Reply};
pub use error::{Code, Error, Result};
pub use info::{
    protected, Alternate, Configuration, DeviceInfo, Direction, Endpoint, Interface, InterfaceInfo,
    Kind, PROTECTED,
};
pub use list::{list, watch, Watch};
pub use pipe::{MOST, QUEUE};
