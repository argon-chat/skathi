#![cfg(target_os = "windows")]

mod clipboard;
mod destination_list;
mod dialog;
mod direct_manipulation;
mod direct_write;
mod dispatcher;
mod display;
mod drag_source;
mod events;
mod frame_pacing;
mod haptics;
mod keyboard;
mod mouse;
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
pub(crate) use gpui_renderer_d3d11::{
    DISABLE_DIRECT_COMPOSITION, DirectXDevices, DirectXRenderer, try_to_recover_from_device_lost,
};
pub use gpui_renderer_d3d11::{
    ExternalDirectXDevice, install_directx_device_factory, renderer_d3d11_device,
};
#[cfg(feature = "native-dx12")]
pub use gpui_renderer_d3d11::{
    RendererD3D11Handle, RendererD3D12Handle, ensure_renderer_d3d11_device,
    install_renderer_d3d12_generation_observer, renderer_d3d12_device,
};
pub use gpui_renderer_d3d11::{device_loss, present_feedback, profiling};
pub use platform::WindowsPlatform;
pub use profiling::{FrameProfilerCallbacks, set_frame_profiler};
pub use touch::{max_touch_points, pointer_kinds_present};

pub(crate) use windows::Win32::Foundation::HWND;
