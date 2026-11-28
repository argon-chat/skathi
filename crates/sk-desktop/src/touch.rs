//! `navigator.maxTouchPoints`: what the touch hardware reports, 0 on a platform whose touch input
//! the host does not deliver.

use sk_runtime::redjs::webapi::navigator;

/// `platform` reads the count off the display server where the host has no OS call of its own
/// (Linux: the Wayland seat).
pub fn install(platform: Option<fn() -> u32>) {
    #[cfg(target_os = "windows")]
    {
        let _ = platform;
        navigator::set_max_touch_points(Some(max_touch_points));
    }
    #[cfg(not(target_os = "windows"))]
    navigator::set_max_touch_points(platform);
}

#[cfg(target_os = "windows")]
fn max_touch_points() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_MAXIMUMTOUCHES};
    // SAFETY: no pointers.
    let n = unsafe { GetSystemMetrics(SM_MAXIMUMTOUCHES) };
    n.max(0) as u32
}
