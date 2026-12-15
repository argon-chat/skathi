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

#[cfg(all(feature = "power", target_os = "macos"))]
mod mac;
#[cfg(all(feature = "power", target_os = "windows"))]
mod win;

mod monitor;

pub use monitor::{
    init, pressure_sample, scheme, set_pressure_demand, Pressure, PressureSample, Scheme,
};

#[cfg(all(test, feature = "power", target_os = "linux"))]
pub(crate) use linux::screen_test;
