// Keep the existing Windows API while sharing the optional hooks with GPUI.

pub(crate) use gpui::native_profiling::span;
pub use gpui::native_profiling::{FrameProfilerCallbacks, set_frame_profiler};
