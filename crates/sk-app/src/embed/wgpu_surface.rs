use super::{SurfaceError, SurfaceHandle};
use sk_runtime::redjs_webgpu::{backend::Context, canvas::NativeFrame};
use std::{ffi::c_void, fmt, sync::Arc};
use windows::{core::Interface, Win32::Graphics::Direct3D12::*};

/// The current renderer generation's shared WebGPU context. May be used from any thread.
#[derive(Clone)]
pub struct WgpuContext {
    generation: u64,
    context: Arc<Context>,
}

impl WgpuContext {
    /// Acquire on a worker after the renderer starts. First use creates the shared device.
    pub fn request() -> Result<Self, SurfaceError> {
        let (generation, context) = crate::shared_gpu::shared_context()?;
        let shared = Self {
            generation,
            context,
        };
        shared.check()?;
        Ok(shared)
    }

    /// Shared with WebGPU clients. Do not destroy the device or replace its callbacks.
    pub fn device(&self) -> &wgpu::Device {
        &self.context.device
    }

    /// Submit the render pass here before calling [`WgpuTarget::present`].
    pub fn queue(&self) -> &wgpu::Queue {
        &self.context.queue
    }

    /// The adapter selected by the renderer.
    pub fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.context.adapter.get_info()
    }

    /// Changes when the renderer replaces its device.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// On loss, drop this context and its resources, then request the next generation.
    pub fn is_lost(&self) -> bool {
        self.context.loss().is_some()
            || !gpui_platform_windows::renderer_d3d12_device()
                .is_some_and(|r| r.generation == self.generation)
    }

    fn check(&self) -> Result<(), SurfaceError> {
        if self.is_lost() {
            Err(SurfaceError::DeviceChanged)
        } else {
            Ok(())
        }
    }

    /// Create a straight-alpha, sRGB-encoded BGRA8 target in physical pixels. Replace it on resize.
    pub fn create_target(&self, width: u32, height: u32) -> Result<WgpuTarget, SurfaceError> {
        self.check()?;
        let max = self.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width.max(height) > max {
            return Err(SurfaceError::Size(format!(
                "invalid target size {width}x{height}, use 1 to {max} pixels per side"
            )));
        }
        let texture = self.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("surface target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        // SAFETY: the target retains the texture and context for every atlas lease.
        let (resource, queue, fence) = unsafe {
            let resource = texture
                .as_hal::<wgpu::hal::api::Dx12>()
                .ok_or(SurfaceError::DeviceChanged)?
                .raw_resource()
                .clone();
            let device = self
                .device()
                .as_hal::<wgpu::hal::api::Dx12>()
                .ok_or(SurfaceError::DeviceChanged)?;
            let fence = device
                .raw_device()
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .map_err(|e| self.platform_error("creating the target fence", e))?;
            (resource, device.raw_queue().clone(), fence)
        };
        self.check()?;
        Ok(WgpuTarget(Arc::new(Target {
            view,
            resource,
            queue,
            fence,
            value: 0,
            size: (width, height),
            context: self.clone(),
        })))
    }

    fn platform_error(&self, action: &str, error: windows::core::Error) -> SurfaceError {
        if self.is_lost() {
            SurfaceError::DeviceChanged
        } else {
            SurfaceError::Platform(format!("{action} failed ({error}), recreate the target"))
        }
    }
}

/// A reusable surface target. Its last published image stays immutable until the last reader drops it.
pub struct WgpuTarget(Arc<Target>);

struct Target {
    view: wgpu::TextureView,
    resource: ID3D12Resource,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    value: u64,
    size: (u32, u32),
    // Drop the view and native interfaces before the last renderer lease.
    context: WgpuContext,
}

impl WgpuTarget {
    /// Whether the last submission finished. Only [`Self::acquire`] grants reuse.
    pub fn rendered(&self) -> bool {
        self.0.ready().unwrap_or(false)
    }

    /// Acquire on the render thread. On [`SurfaceError::Busy`], try another target or skip this frame.
    pub fn acquire(&mut self) -> Result<&wgpu::TextureView, SurfaceError> {
        if !self.0.ready()? {
            return Err(SurfaceError::Busy);
        }
        Ok(&Arc::get_mut(&mut self.0).ok_or(SurfaceError::Busy)?.view)
    }

    /// Publish to a named surface and return the frame ID for [`SurfaceHandle::on_frame`].
    /// # Safety
    /// Submit the live attachment on this context's queue, leave it in RENDER_TARGET and
    /// never destroy or access it through any alias until [`Self::acquire`] succeeds again.
    pub unsafe fn present(&mut self, surface: &SurfaceHandle) -> Result<u64, SurfaceError> {
        self.0.context.check()?;
        let t = Arc::get_mut(&mut self.0).ok_or(SurfaceError::Busy)?;
        let value = t
            .value
            .checked_add(1)
            .filter(|v| *v != u64::MAX)
            .ok_or_else(|| SurfaceError::Platform("fence exhausted, recreate the target".into()))?;
        // SAFETY: the preceding submit uses this same queue and the target owns the fence.
        unsafe { t.queue.Signal(&t.fence, value) }
            .map_err(|e| t.context.platform_error("signalling the target fence", e))?;
        t.value = value;
        surface.present_native_bgra(t.size, t.context.generation, self.0.clone())
    }
}

impl Target {
    fn ready(&self) -> Result<bool, SurfaceError> {
        self.context.check()?;
        // SAFETY: the target owns the fence. D3D12 reports removal as UINT64_MAX.
        match unsafe { self.fence.GetCompletedValue() } {
            u64::MAX => Err(SurfaceError::DeviceChanged),
            done => Ok(done >= self.value),
        }
    }
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WgpuTarget")
            .field("size", &self.size)
            .finish()
    }
}

// SAFETY: the atlas retains the target through copy completion. Arc exclusivity gates reuse.
unsafe impl NativeFrame for Target {
    fn copy_d3d11(&self, _: &mut dyn FnMut(*mut c_void) -> bool) -> Result<bool, String> {
        Ok(false)
    }

    fn copy_d3d12(
        &self,
        copy: &mut dyn FnMut(*mut c_void, *mut c_void, u64) -> bool,
    ) -> Result<bool, String> {
        // Never park the renderer queue behind a slow submission.
        Ok(self.ready().map_err(|e| e.to_string())?
            && copy(self.resource.as_raw(), self.fence.as_raw(), self.value))
    }
}
