#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

#[cfg(feature = "wayland")]
pub use linux::on_wayland_surface;
pub use linux::{current_platform, linux_platform, max_touch_points, mouse_present};
