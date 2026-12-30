use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};
use windows::{Win32::Graphics::Direct3D12::ID3D12Device, core::Interface};

mod adapter;
mod atlas;
mod atlas_upload;
mod device;
mod pipelines;
mod renderer;
mod video;
pub use video::{RendererD3D11Handle, ensure_renderer_d3d11_device, renderer_d3d11_device};

pub use adapter::gpu_adapters;
pub use renderer::DirectXRenderer;

static PREWARM_BUILTINS: AtomicBool = AtomicBool::new(true);

/// Whether new D3D12 renderers prepare built-in pipelines before their first use.
pub fn set_builtin_pipeline_prewarm(enabled: bool) {
    PREWARM_BUILTINS.store(enabled, Ordering::Relaxed);
}

struct Published {
    generation: u64,
    device: Weak<device::Device>,
}
static CURRENT: LazyLock<Mutex<Published>> = LazyLock::new(|| {
    Mutex::new(Published {
        generation: 0,
        device: Weak::new(),
    })
});

static GENERATION_OBSERVER: OnceLock<fn(u64)> = OnceLock::new();

/// Registers an embedder's generation invalidation hook before platform startup.
/// The callback runs after publication, without renderer locks held.
pub fn install_renderer_d3d12_generation_observer(observer: fn(u64)) -> Result<()> {
    GENERATION_OBSERVER
        .set(observer)
        .map_err(|_| anyhow::anyhow!("D3D12 generation observer already installed"))
}

/// Owned lease on the current native renderer device. Raw COM pointers allow
/// an embedder using a different windows-rs version to borrow the same device.
/// Keep this lease alive while borrowing either pointer.
pub struct RendererD3D12Handle {
    /// ID3D12Device owned by `keep_alive`.
    pub device: *mut std::ffi::c_void,
    /// The renderer's ID3D12CommandQueue.
    pub queue: *mut std::ffi::c_void,
    /// Changes when the renderer recovers from device loss.
    pub generation: u64,
    /// Retains the native device and renderer queue.
    pub keep_alive: Arc<dyn std::any::Any + Send + Sync>,
}

/// Returns a retained renderer generation without initializing WebGPU.
pub fn renderer_d3d12_device() -> Option<RendererD3D12Handle> {
    let current = CURRENT.lock().unwrap_or_else(|error| error.into_inner());
    let device = current.device.upgrade()?;
    Some(RendererD3D12Handle {
        device: device.device.as_raw(),
        queue: device.queue.as_raw(),
        generation: current.generation,
        keep_alive: device,
    })
}

/// How many command lists the renderer has submitted, for benches.
#[doc(hidden)]
pub fn renderer_submissions() -> Option<u64> {
    let current = CURRENT.lock().unwrap_or_else(|error| error.into_inner());
    let stats = current.device.upgrade()?.command_stats();
    Some(stats.created + stats.reused)
}

/// The adapter of the current renderer generation.
pub fn active_gpu_adapter() -> Option<gpui::gpu_adapter::ActiveGpuAdapter> {
    let device = CURRENT
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .device
        .upgrade()?;
    let mut active = device.active_adapter.clone();
    adapter::classify(std::slice::from_mut(&mut active.adapter));
    Some(active)
}

/// Publishes a renderer generation without a window; dropping it ends the generation.
#[doc(hidden)]
pub fn publish_test_renderer() -> Result<impl Sized> {
    DirectXDevices::new()
}

/// Waits for queued presents before a compositor readback.
pub fn wait_for_renderer() -> Result<()> {
    let device = CURRENT
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .device
        .upgrade();
    if let Some(device) = device {
        device.wait_idle()?;
    }
    Ok(())
}

/// The device was removed: it is handed out no more, so nothing new holds it while it is replaced.
pub fn retire_current() {
    CURRENT
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .device = Weak::new();
}

#[derive(Clone)]
pub struct DirectXDevices {
    pub(super) gpu: Arc<device::Device>,
    pub device: ID3D12Device,
    pipelines: Arc<parking_lot::Mutex<pipelines::Pipelines>>,
}
impl DirectXDevices {
    pub fn new() -> Result<Self> {
        let gpu = device::Device::new()?;
        let pipelines = Arc::new(parking_lot::Mutex::new(pipelines::Pipelines::new(&gpu)?));
        let mut current = CURRENT.lock().unwrap_or_else(|error| error.into_inner());
        current.generation += 1;
        current.device = Arc::downgrade(&gpu);
        let generation = current.generation;
        drop(current);
        if let Some(observer) = GENERATION_OBSERVER.get() {
            observer(generation);
        }
        Ok(Self {
            device: gpu.device.clone(),
            pipelines,
            gpu,
        })
    }
}
