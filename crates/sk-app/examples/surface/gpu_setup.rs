//! A renderer with a wgpu device of its own, and what `Builder` settled about the GPU.
//!
//! `SURFACE_GPU` is `low-power`, `high-performance` or a LUID; `SURFACE_GPU_DEBUG` is `layer` or
//! `validation`; `SURFACE_GPU_CAPTURE` is the path of a capture library.

use std::sync::Mutex;

use serde_json::{json, Value};
use sk_app::embed::{
    active_gpu_adapter, gpu_adapters, gpu_capture, gpu_debug_layer, Builder, GpuAdapter, GpuDebug,
    GpuPreference, WgpuContext, WgpuRequestError, WgpuRequirements,
};
use windows::Win32::Graphics::Direct3D12::*;

pub fn configure(mut builder: Builder) -> Builder {
    let var = |name| std::env::var(name).ok();
    builder = match var("SURFACE_GPU").as_deref() {
        Some("low-power") => builder.gpu_preference(GpuPreference::LowPower),
        Some("high-performance") => builder.gpu_preference(GpuPreference::HighPerformance),
        Some(luid) => builder.gpu_preference(GpuPreference::Adapter(luid.parse().unwrap_or(0))),
        None => builder,
    };
    let mut debug = GpuDebug::new();
    debug = match var("SURFACE_GPU_DEBUG").as_deref() {
        Some("layer") => debug.debug_layer(true),
        Some("validation") => debug.gpu_validation(true),
        _ => debug,
    };
    if let Some(path) = var("SURFACE_GPU_CAPTURE") {
        debug = debug.capture_library(path);
    }
    builder.gpu_debug(debug)
}

fn needs() -> WgpuRequirements {
    WgpuRequirements {
        label: Some("surface example".into()),
        features: wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::DEPTH_CLIP_CONTROL,
        limits: wgpu::Limits {
            max_storage_buffers_per_shader_stage: 16,
            max_sampled_textures_per_shader_stage: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The renderer's own device, made again after a device loss.
pub fn own() -> Result<WgpuContext, WgpuRequestError> {
    static OWN: Mutex<Option<WgpuContext>> = Mutex::new(None);
    let mut own = OWN.lock().unwrap();
    if own.as_ref().is_none_or(WgpuContext::is_lost) {
        *own = None;
        *own = Some(WgpuContext::request_own(&needs())?);
    }
    Ok(own.clone().unwrap())
}

fn shown(adapter: &GpuAdapter) -> Value {
    json!({
        "index": adapter.index,
        "name": adapter.name,
        "kind": format!("{:?}", adapter.kind),
        "vendor": adapter.vendor_id,
        "luid": adapter.luid.to_string(),
        "dedicatedMemory": adapter.dedicated_memory,
    })
}

pub fn report() -> Value {
    let active = active_gpu_adapter();
    json!({
        "adapters": gpu_adapters().iter().map(shown).collect::<Vec<_>>(),
        "active": active.as_ref().map(|active| shown(&active.adapter)),
        "fallback": active.and_then(|active| active.fallback),
        "debugLayer": gpu_debug_layer().map_or_else(|e| e.to_string(), |()| "on".into()),
        "capture": gpu_capture().map_or_else(|e| e.to_string(), |tool| format!("{tool:?}")),
    })
}

/// Asks for more than any adapter has: what was missing, or what else went wrong.
pub fn impossible() -> Result<Value, String> {
    let mut needs = needs();
    needs.limits.max_texture_dimension_2d = 1 << 24;
    needs.limits.max_bind_groups = 1 << 24;
    match WgpuContext::request_own(&needs) {
        Err(WgpuRequestError::Unsupported(shortfall)) => Ok(json!({
            "adapter": shortfall.adapter.name,
            "limits": shortfall.limits.iter().map(|l| l.name).collect::<Vec<_>>(),
        })),
        Err(other) => Err(other.to_string()),
        Ok(_) => Err("the adapter granted it".into()),
    }
}

/// Asks the own device's D3D12 device for a texture with no width.
pub fn misuse() -> Result<(), String> {
    let own = own().map_err(|e| e.to_string())?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Height: 4,
        DepthOrArraySize: 1,
        MipLevels: 1,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: the call is refused, and the device stays as it was.
    let made = unsafe {
        let device = own
            .device()
            .as_hal::<wgpu::hal::api::Dx12>()
            .ok_or("not D3D12")?;
        device.raw_device().CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut resource,
        )
    };
    match made {
        Err(_) => Ok(()),
        Ok(()) => Err("the texture was made".into()),
    }
}
