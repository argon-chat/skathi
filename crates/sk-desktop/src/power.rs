//! The system request behind the Screen Wake Lock API: a power request on Windows, an IOKit assertion
//! on macOS. Both keep the display on and so the system awake.

#[cfg(all(feature = "power", target_os = "macos"))]
mod mac;
#[cfg(all(feature = "power", target_os = "windows"))]
mod win;

mod monitor;

pub use monitor::{
    init, pressure_sample, scheme, set_pressure_demand, Pressure, PressureSample, Scheme,
};

#[cfg(all(feature = "power", target_os = "macos"))]
pub use mac::hold_screen;
#[cfg(all(feature = "power", target_os = "windows"))]
pub use win::hold_screen;
