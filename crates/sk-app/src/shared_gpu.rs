//! Graphics interoperability selected without allocating a WebGPU device.
//! Native D3D12 owns the renderer; WebGPU joins its generation on first use.

#[path = "shared_gpu/conversion.rs"]
pub(crate) mod conversion;

#[path = "shared_gpu/native.rs"]
mod implementation;

pub(crate) use implementation::device_removed;
pub use implementation::install;
pub(crate) use implementation::{own_context, shared_context};

pub(crate) struct Stats {
    pub generation: u64,
    pub contexts: u64,
    pub converters: u64,
    pub frames: u64,
    pub video_bridge_active: bool,
}

pub(crate) fn stats() -> Option<Stats> {
    {
        Some(implementation::stats())
    }
}

fn shared_device_enabled(setting: Option<&str>) -> bool {
    setting != Some("0")
}
