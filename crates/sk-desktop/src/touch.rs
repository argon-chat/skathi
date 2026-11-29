//! `navigator.maxTouchPoints`: what the touch hardware reports, 0 on a platform whose touch input
//! the host does not deliver.

use sk_runtime::redjs::webapi::navigator;

/// `platform` reads the count afresh at every read (Windows: the system's digitizers; Linux: the
/// Wayland seat), so a touch screen plugged in or removed shows.
pub fn install(platform: Option<fn() -> u32>) {
    navigator::set_max_touch_points(platform);
}
