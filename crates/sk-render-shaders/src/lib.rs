//! Skathi's precompiled renderer shader sets.

/// WGSL for storage-buffer and texture-backed instance records.
pub const WGPU: &[u8] = include_bytes!(concat!(env!("SK_RENDER_SHADERS_DIR"), "/wgpu.skrs"));

/// Shader model 6.0 and 5.1 programs for D3D12.
pub const D3D12: &[u8] = include_bytes!(concat!(env!("SK_RENDER_SHADERS_DIR"), "/d3d12.skrs"));
