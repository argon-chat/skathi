#![cfg(target_os = "windows")]

mod clipboard;
mod corners;
mod destination_list;
mod dialog;
mod direct_manipulation;
mod direct_write;
mod dispatcher;
mod display;
mod drag_source;
mod events;
mod font_fallback;
mod frame_pacing;
mod haptics;
mod keyboard;
mod mouse;
mod occlusion;
#[doc(hidden)]
pub mod pause;
mod pen;
mod platform;
mod pointer_lock;
mod skathi_raster;
mod system_notifications;
mod system_settings;
mod touch;
mod touch_keyboard;
mod touch_trace;
mod util;
mod vsync;
mod window;
mod wrapper;

pub(crate) use clipboard::*;
pub(crate) use destination_list::*;
pub(crate) use direct_write::*;
pub(crate) use dispatcher::*;
pub(crate) use display::*;
pub(crate) use events::*;
pub(crate) use keyboard::*;
pub(crate) use platform::*;
pub(crate) use system_notifications::*;
pub(crate) use system_settings::*;
pub(crate) use util::*;
pub(crate) use vsync::*;
pub(crate) use window::*;
pub(crate) use wrapper::*;

pub use device_loss::{DeviceLoss, install_device_loss_observer};
pub use frame_pacing::{pace_frames, pace_frames_from_frame, wake_frames};
pub use occlusion::{window_covered, window_unseen};
mod composed_frames;
pub mod device_loss;
mod directx12;
#[cfg(test)]
mod effect_layer_tests;
mod font_rendering;
pub mod present_feedback;
pub mod profiling;
mod shader_resources;
pub(crate) use directx12::{DirectXDevices, DirectXRenderer};
pub use directx12::{
    RendererD3D11Handle, RendererD3D12Handle, active_gpu_adapter, ensure_renderer_d3d11_device,
    gpu_adapters, install_renderer_d3d12_generation_observer, publish_test_renderer,
    renderer_d3d11_device, renderer_d3d12_device, renderer_submissions,
    set_builtin_pipeline_prewarm, wait_for_renderer,
};
pub(crate) const DISABLE_DIRECT_COMPOSITION: &str = "GPUI_DISABLE_DIRECT_COMPOSITION";

fn try_to_recover_from_device_lost<T>(
    mut f: impl FnMut() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    use anyhow::Context as _;
    use itertools::Itertools as _;
    (0..5)
        .map(|i| {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(100 + i * 10));
            }
            f()
        })
        .find_or_last(Result::is_ok)
        .unwrap()
        .context("Failed to recover from lost DirectX device after multiple attempts")
}

pub use platform::WindowsPlatform;

/// DirectWrite for TestAppContext without a platform window or GPU device.
#[cfg(feature = "test-support")]
pub fn test_text_system() -> anyhow::Result<std::sync::Arc<dyn gpui::PlatformTextSystem>> {
    Ok(std::sync::Arc::new(DirectWriteTextSystem::new()?))
}
pub use profiling::{FrameProfilerCallbacks, set_frame_profiler};
pub use touch::{max_touch_points, pointer_kinds_present};

pub(crate) use windows::Win32::Foundation::HWND;
