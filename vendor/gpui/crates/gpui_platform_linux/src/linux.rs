mod dispatcher;
mod display_connection;
#[cfg(feature = "wayland")]
mod drag_source;
mod headless;
mod keyboard;
#[cfg(feature = "wayland")]
mod pinch;
mod platform;
#[cfg(feature = "wayland")]
mod power;
#[cfg_attr(not(feature = "notifications"), allow(dead_code))]
mod system_notifications;
#[cfg(feature = "wayland")]
mod text_system;
#[cfg(feature = "wayland")]
mod wayland;

#[cfg(feature = "wayland")]
#[cfg_attr(not(feature = "xdg-portal"), allow(dead_code))]
mod xdg_desktop_portal;

/// Stands in for `accesskit_unix` without the `accessibility` feature: windows keep the same
/// calls, and nothing is exposed over AT-SPI.
#[cfg(all(not(feature = "accessibility"), feature = "wayland"))]
pub(crate) mod accesskit_unix {
    pub(crate) struct Adapter;

    impl Adapter {
        pub(crate) fn new(
            _activation_handler: impl accesskit::ActivationHandler,
            _action_handler: impl accesskit::ActionHandler,
            _deactivation_handler: impl accesskit::DeactivationHandler,
        ) -> Self {
            Self
        }

        pub(crate) fn update_if_active(&mut self, _update: impl FnOnce() -> accesskit::TreeUpdate) {
        }

        pub(crate) fn update_window_focus_state(&mut self, _is_focused: bool) {}
    }
}

pub use dispatcher::*;
pub(crate) use display_connection::{Backend, DisplayConnection, select_backend};
pub(crate) use headless::*;
pub(crate) use keyboard::*;
pub(crate) use platform::*;
#[cfg(feature = "wayland")]
pub(crate) use text_system::*;
#[cfg(feature = "wayland")]
pub use wayland::on_wayland_surface;
#[cfg(feature = "wayland")]
pub(crate) use wayland::*;

use std::rc::Rc;

use gpui::WindowingModes;

/// Returns the default platform implementation for the current OS.
///
/// A windowed platform connects to the display server the process environment names, or starts
/// headless when it names none, and can switch between those modes later. A headless platform
/// stays headless.
pub fn current_platform(headless: bool) -> Rc<dyn gpui::Platform> {
    if headless || std::env::var_os("GPUI_HEADLESS").is_some() {
        linux_platform(WindowingModes::HEADLESS)
    } else {
        linux_platform(WindowingModes::all())
    }
}

/// Returns a platform that may switch among `allowed_modes`.
///
/// It starts windowed in the process's own environment, or headless if that names no allowed
/// display server. Set another initial mode with [`gpui::Application::with_windowing`].
pub fn linux_platform(allowed_modes: WindowingModes) -> Rc<dyn gpui::Platform> {
    Rc::new(LinuxPlatform::new(allowed_modes))
}

/// How many touch contacts the display server's seat can report; zero without a touch screen.
pub fn max_touch_points() -> u32 {
    #[cfg(feature = "wayland")]
    return wayland::touch::max_touch_points();
    #[cfg(not(feature = "wayland"))]
    0
}

/// Whether the display server's seat has a mouse: on Wayland its pointer capability, else true.
pub fn mouse_present() -> bool {
    #[cfg(feature = "wayland")]
    return wayland::touch::mouse_present();
    #[cfg(not(feature = "wayland"))]
    true
}
