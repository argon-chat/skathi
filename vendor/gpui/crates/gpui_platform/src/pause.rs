//! A debugger's pause of the app: the thread that runs it stays inside [`run`] until the pause
//! ends, and its windows stay alive.

pub use gpui::pause::{PauseCommands, PauseEnd, PauseError};

cfg_select! {
    target_os = "windows" => {
        pub use gpui_platform_windows::pause::{PauseWaker, run, waker};
    }
    target_os = "macos" => {
        pub use gpui_platform_macos::pause::{PauseWaker, run, waker};
    }
    _ => {
        /// Makes a paused app call its command callback. No app pauses on this platform.
        #[derive(Clone)]
        pub struct PauseWaker(());

        impl PauseWaker {
            /// See [`PauseWaker`].
            pub fn wake(&self) {}
        }

        /// The waker of the app this thread runs, or `None` where it cannot be paused.
        pub fn waker() -> Option<PauseWaker> {
            None
        }

        /// Always [`PauseError::Unsupported`] on this platform.
        pub fn run(_commands: PauseCommands) -> Result<PauseEnd, PauseError> {
            Err(PauseError::Unsupported)
        }
    }
}
