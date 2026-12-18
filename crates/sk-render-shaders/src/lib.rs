//! Skathi's precompiled renderer shader sets.

/// WGSL for storage-buffer and texture-backed instance records.
pub const WGPU: &[u8] = include_bytes!(env!("SKRS_WGPU"));

/// Shader model 6.0 and 5.1 programs for D3D12.
pub const D3D12: &[u8] = include_bytes!(env!("SKRS_D3D12"));

/// Metal libraries for macOS.
pub const MACOS: &[u8] = include_bytes!(env!("SKRS_MACOS"));

/// Metal libraries for iOS devices.
pub const IOS: &[u8] = include_bytes!(env!("SKRS_IOS"));

/// Metal libraries for the iOS simulator.
pub const IOS_SIMULATOR: &[u8] = include_bytes!(env!("SKRS_SIMULATOR"));
