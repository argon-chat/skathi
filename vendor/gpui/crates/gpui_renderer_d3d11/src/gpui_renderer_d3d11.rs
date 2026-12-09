#![cfg(target_os = "windows")]

pub mod device_loss;
#[cfg(feature = "native-dx12")]
mod directx12;
#[cfg_attr(feature = "native-dx12", allow(dead_code))]
mod directx_atlas;
#[cfg_attr(feature = "native-dx12", allow(dead_code))]
mod directx_devices;
#[cfg_attr(feature = "native-dx12", allow(dead_code))]
mod directx_renderer;
pub mod present_feedback;
pub mod profiling;
mod shader_cache;

#[cfg(not(feature = "native-dx12"))]
pub use directx_devices::DirectXDevices;
#[cfg(not(feature = "native-dx12"))]
pub use directx_devices::renderer_d3d11_device;
pub use directx_devices::try_to_recover_from_device_lost;
pub use directx_devices::{ExternalDirectXDevice, install_directx_device_factory};
#[cfg(not(feature = "native-dx12"))]
pub use directx_renderer::DirectXRenderer;
pub use directx_renderer::FontInfo as FontRenderingParams;
#[cfg(feature = "native-dx12")]
pub use directx12::DirectXDevices;
#[cfg(feature = "native-dx12")]
pub use directx12::{
    DirectXRenderer, RendererD3D11Handle, RendererD3D12Handle, ensure_renderer_d3d11_device,
    install_renderer_d3d12_generation_observer, renderer_d3d11_device, renderer_d3d12_device,
};

pub use directx_renderer::DISABLE_DIRECT_COMPOSITION;
#[cfg(not(feature = "native-dx12"))]
pub use directx_renderer::probe_composition_swap_chain;
#[cfg(feature = "native-dx12")]
pub use directx12::retire_current;
