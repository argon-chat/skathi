//! A weak, lazy WebGPU guest of the already-created native renderer device.
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, OnceLock, Weak,
};

use anyhow::{ensure, Context as _, Result};
use gpui_platform_windows::{
    install_renderer_d3d12_generation_observer, renderer_d3d12_device, RendererD3D12Handle,
};
use sk_runtime::redjs_webgpu::{
    backend::{self, Adapter, AdapterFuture, AdapterOptions, Context, GpuHost},
    canvas,
};
use sk_tree::surface::SurfaceError;
use windows::{
    core::{IUnknown, Interface},
    Win32::Graphics::Direct3D12::ID3D12Device,
};

use crate::embed::{WgpuRequestError, WgpuRequirements};

#[path = "native_presentation.rs"]
mod presentation;

static STATE: OnceLock<Arc<HostState>> = OnceLock::new();

static CONTEXTS: AtomicU64 = AtomicU64::new(0);
static CONVERTERS: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

struct Lifetime(&'static AtomicU64);
impl Lifetime {
    fn new(counter: &'static AtomicU64) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter)
    }
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

struct RendererOwner {
    _physical: Arc<dyn std::any::Any + Send + Sync>,
    _lifetime: Option<Lifetime>,
}

pub(super) fn stats() -> super::Stats {
    let generation = STATE.get().map_or(0, |state| {
        state
            .generation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .number
    });
    super::Stats {
        generation,
        contexts: CONTEXTS.load(Ordering::Relaxed),
        converters: CONVERTERS.load(Ordering::Relaxed),
        frames: FRAMES.load(Ordering::Relaxed),
        video_bridge_active: !gpui_platform_windows::renderer_d3d11_device().0.is_null(),
    }
}

fn ensure_generation(number: u64, context: &Context) -> Result<()> {
    if !renderer_d3d12_device().is_some_and(|renderer| renderer.generation == number) {
        context.notify_lost(
            "unknown",
            "Renderer generation changed during WebGPU request",
        );
        anyhow::bail!("Renderer generation changed during WebGPU request");
    }
    Ok(())
}

#[derive(Default)]
struct Generation {
    number: u64,
    context: Weak<Context>,
}

#[derive(Default)]
struct HostState {
    generation: Mutex<Generation>,
}

impl HostState {
    fn retire(&self, number: u64) {
        let mut current = self
            .generation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if current.number != number {
            if let Some(previous) = current.context.upgrade() {
                previous.notify_lost(
                    "unknown",
                    "Host renderer replaced its native D3D12 generation",
                );
            }
            current.number = number;
            current.context = Weak::new();
        }
    }

    fn current_generation(&self, context: &Arc<Context>) -> Option<u64> {
        let renderer = renderer_d3d12_device()?;
        self.retire(renderer.generation);
        let current = self
            .generation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let shared = current.context.upgrade()?;
        if !Arc::ptr_eq(&shared, context) {
            // Extra WebGPU features or limits require a separate validation
            // context and queue. Import only on the same physical COM device.
            let native = unsafe { context.device.as_hal::<wgpu::hal::api::Dx12>() }?;
            let physical = unsafe { ID3D12Device::from_raw_borrowed(&renderer.device) }?;
            if native.raw_device().cast::<IUnknown>().ok()? != physical.cast::<IUnknown>().ok()? {
                return None;
            }
        }
        Some(current.number)
    }

    fn request_adapter(&self, options: AdapterOptions) -> Result<Option<Adapter>> {
        let renderer =
            renderer_d3d12_device().context("The native renderer has no active D3D12 device")?;
        self.retire(renderer.generation);
        // Serialize only first-use guest creation. This is intentionally not a
        // host startup action; an ordinary chat never creates a wgpu instance.
        let mut current = self
            .generation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(context) = current.context.upgrade().filter(|c| c.loss().is_none()) {
            if options.force_fallback_adapter
                && context.adapter.get_info().device_type != wgpu::DeviceType::Cpu
            {
                return Ok(None);
            }
            ensure_generation(current.number, &context)?;
            return Ok(Some(Adapter {
                raw: context.adapter.clone(),
                shared: Some(context),
            }));
        }
        let physical = physical_device(&renderer)?;
        let matching = renderer_adapter(renderer.generation, &physical)?.filter(|adapter| {
            !options.force_fallback_adapter
                || adapter.get_info().device_type == wgpu::DeviceType::Cpu
        });
        let Some(adapter) = matching else {
            return Ok(None);
        };
        // The renderer's adapter selection is authoritative. WebGPU's power
        // preference is a hint and cannot move a canvas to another device.
        let (required_features, required_limits) = backend::shareable_capabilities(&adapter);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("skathi lazy shared D3D12 WebGPU guest"),
                required_features,
                required_limits,
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            }))?;
        ensure_same_physical(&device, &physical)?;
        let context = Arc::new(Context::from_shared_with_owner(
            adapter,
            Arc::new(device),
            Arc::new(queue),
            Arc::new(RendererOwner {
                _physical: renderer.keep_alive,
                _lifetime: Some(Lifetime::new(&CONTEXTS)),
            }),
        ));
        follow_loss(&context);
        // Creation runs on redjs's request worker. Do not publish a device
        // whose renderer was replaced while the asynchronous request ran.
        ensure_generation(renderer.generation, &context)?;
        current.context = Arc::downgrade(&context);
        log::info!(
            "WebGPU lazily joined native D3D12 renderer generation {}: {}",
            current.number,
            context.adapter.get_info().name
        );
        Ok(Some(Adapter {
            raw: context.adapter.clone(),
            shared: Some(context),
        }))
    }
}

fn physical_device(renderer: &RendererD3D12Handle) -> Result<ID3D12Device> {
    let physical = unsafe { ID3D12Device::from_raw_borrowed(&renderer.device) }
        .context("Renderer returned an invalid D3D12 device")?
        .clone();
    // A logical context can be lost before the renderer publishes a new generation.
    // SAFETY: the renderer lease keeps the device alive during the query.
    unsafe { physical.GetDeviceRemovedReason() }
        .context("The renderer's D3D12 device was removed")?;
    Ok(physical)
}

/// The renderer's adapter, as a wgpu instance with Skathi's settings sees it. The devices of one
/// generation come from one instance: making it opens every adapter of the machine. It is held
/// weakly, as D3D12 makes no new device while anything references a removed one.
fn renderer_adapter(
    generation: u64,
    physical: &ID3D12Device,
) -> Result<Option<Arc<wgpu::Adapter>>> {
    static FOUND: Mutex<(u64, Weak<wgpu::Adapter>)> = Mutex::new((0, Weak::new()));
    let mut found = FOUND.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(adapter) = found.1.upgrade().filter(|_| found.0 == generation) {
        return Ok(Some(adapter));
    }
    let adapter = find_adapter(physical)?.map(Arc::new);
    *found = (
        generation,
        adapter.as_ref().map_or_else(Weak::new, Arc::downgrade),
    );
    Ok(adapter)
}

fn find_adapter(physical: &ID3D12Device) -> Result<Option<wgpu::Adapter>> {
    let wanted_luid = unsafe { physical.GetAdapterLuid() };
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    // Debug layers must be configured before the platform creates its
    // device. Enabling them again while joining an existing device can
    // remove it; wgpu's API validation remains enabled independently.
    descriptor
        .flags
        .remove(wgpu::InstanceFlags::VALIDATION | wgpu::InstanceFlags::GPU_BASED_VALIDATION);
    descriptor.flags |= crate::gpu_setup::wgpu_flags(physical)
        | wgpu::InstanceFlags::AUTOMATIC_TIMESTAMP_NORMALIZATION;
    backend::configure_dx12(&mut descriptor);
    let instance = wgpu::Instance::new(descriptor);
    for adapter in pollster::block_on(instance.enumerate_adapters(wgpu::Backends::DX12)) {
        let luid = {
            let native = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() }
                .context("The selected WebGPU adapter is not D3D12")?;
            unsafe { native.raw_adapter().GetDesc2()? }.AdapterLuid
        };
        if luid.LowPart == wanted_luid.LowPart && luid.HighPart == wanted_luid.HighPart {
            return Ok(Some(adapter));
        }
    }
    Ok(None)
}

fn ensure_same_physical(device: &wgpu::Device, physical: &ID3D12Device) -> Result<()> {
    let native = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }
        .context("The WebGPU device is not D3D12")?;
    ensure!(
        native.raw_device().cast::<IUnknown>()? == physical.cast::<IUnknown>()?,
        "WebGPU and the native renderer have different D3D12 device identities",
    );
    Ok(())
}

fn follow_loss(context: &Arc<Context>) {
    let weak = Arc::downgrade(context);
    context.device.set_device_lost_callback(move |_, message| {
        if let Some(context) = weak.upgrade() {
            context.notify_lost("unknown", message);
        }
    });
}

struct SharedHost(Arc<HostState>);
impl GpuHost for SharedHost {
    fn request_adapter(&self, options: AdapterOptions) -> AdapterFuture {
        let state = self.0.clone();
        Box::pin(async move {
            state
                .request_adapter(options)
                .map_err(|error| format!("{error:#}"))
        })
    }
}

fn generation_changed(number: u64) {
    if let Some(state) = STATE.get() {
        state.retire(number);
    }
}

fn check_enabled() -> Result<(), SurfaceError> {
    if super::shared_device_enabled(std::env::var("SK_GPU_SHARED").ok().as_deref()) {
        return Ok(());
    }
    Err(SurfaceError::NotSupported(
        "shared WebGPU is disabled, unset SK_GPU_SHARED=0 before starting the host",
    ))
}

const NO_ADAPTER: SurfaceError =
    SurfaceError::NotSupported("no WebGPU adapter matches the renderer, use present_bgra");

/// A wgpu device and queue nobody else gets, on the renderer's D3D12 device. The JS guest is
/// neither made nor asked.
pub(crate) fn own_context(
    needs: &WgpuRequirements,
) -> Result<(u64, Arc<Context>), WgpuRequestError> {
    check_enabled()?;
    let renderer = renderer_d3d12_device().ok_or_else(|| {
        SurfaceError::NoDevice("request the device after the first window has drawn".into())
    })?;
    let retry = |error: anyhow::Error| {
        SurfaceError::NoDevice(format!("{error:#}. Retry when the renderer is ready"))
    };
    let physical = physical_device(&renderer).map_err(retry)?;
    let adapter = renderer_adapter(renderer.generation, &physical)
        .map_err(retry)?
        .ok_or(NO_ADAPTER)?;
    let required_features = needs.grant(&adapter)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: needs.label.as_deref(),
        required_features,
        required_limits: needs.limits.clone(),
        memory_hints: needs.memory_hints.clone(),
        experimental_features: needs.experimental_features,
        ..Default::default()
    }))
    .map_err(|error| {
        SurfaceError::Platform(format!("creating the wgpu device failed ({error})"))
    })?;
    ensure_same_physical(&device, &physical).map_err(retry)?;
    let generation = renderer.generation;
    let context = Arc::new(Context::from_shared_with_owner(
        adapter,
        Arc::new(device),
        Arc::new(queue),
        Arc::new(RendererOwner {
            _physical: renderer.keep_alive,
            _lifetime: None,
        }),
    ));
    follow_loss(&context);
    Ok((generation, context))
}

pub(crate) fn shared_context() -> Result<(u64, Arc<Context>), SurfaceError> {
    check_enabled()?;
    let state = STATE.get().ok_or_else(|| {
        SurfaceError::NoDevice("request the shared context after the first window has drawn".into())
    })?;
    let context = state
        .request_adapter(AdapterOptions::default())
        .map_err(|e| SurfaceError::NoDevice(format!("{e}. Retry when the renderer is ready")))?
        .and_then(|adapter| adapter.shared)
        .ok_or(NO_ADAPTER)?;
    let generation = state
        .current_generation(&context)
        .ok_or(SurfaceError::DeviceChanged)?;
    Ok((generation, context))
}

pub(crate) fn device_removed() {
    generation_changed(u64::MAX);
}

pub fn install() -> Result<()> {
    if !super::shared_device_enabled(std::env::var("SK_GPU_SHARED").ok().as_deref()) {
        // Explicit diagnostic mode leaves redjs's independent lazy backend and
        // bounded readback presenter active. Native GPUI still owns D3D12.
        backend::set_host(None);
        canvas::set_presenter(None);
        return Ok(());
    }
    let state = STATE.get_or_init(|| Arc::new(HostState::default())).clone();
    install_renderer_d3d12_generation_observer(generation_changed)?;
    backend::set_host(Some(Arc::new(SharedHost(state.clone()))));
    if std::env::var("SK_GPU_PRESENT").as_deref() == Ok("readback") {
        canvas::set_presenter(None);
    } else {
        canvas::set_presenter(Some(Arc::new(presentation::Presenter::new(state))));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(context: &Context) -> IUnknown {
        let native = unsafe { context.device.as_hal::<wgpu::hal::api::Dx12>() }.unwrap();
        native.raw_device().cast().unwrap()
    }

    #[test]
    fn an_own_device_stands_beside_the_one_js_clients_share() {
        let _dx12 = crate::shared_gpu::conversion::tests::DX12
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let renderer = gpui_platform_windows::publish_test_renderer().unwrap();
        let needs = WgpuRequirements {
            features: wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::DEPTH_CLIP_CONTROL,
            limits: wgpu::Limits {
                max_storage_buffers_per_shader_stage: 16,
                max_sampled_textures_per_shader_stage: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let (_, own) = own_context(&needs).unwrap();
        assert_eq!(stats().contexts, 0, "the JS guest was not asked for");
        assert!(own.device.features().contains(needs.features));
        assert_eq!(own.device.limits().max_storage_buffers_per_shader_stage, 16);

        let state = HostState::default();
        let client = || {
            let adapter = state.request_adapter(Default::default()).unwrap().unwrap();
            // What redjs asks for when the page asks for nothing.
            let asked = adapter.request_device(
                wgpu::Features::CORE_FEATURES_AND_LIMITS,
                wgpu::Limits::default(),
            );
            (pollster::block_on(asked).unwrap(), adapter.shared.unwrap())
        };
        let ((first, shared), (second, _)) = (client(), client());
        assert!(Arc::ptr_eq(&first, &shared) && Arc::ptr_eq(&first, &second));
        assert_eq!(raw(&own), raw(&shared));
        assert!(state.current_generation(&own).is_some());

        let own_scope = own.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let js_scope = shared
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let _ = own.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::empty(),
            mapped_at_creation: false,
        });
        assert!(pollster::block_on(js_scope.pop()).is_none());
        assert!(pollster::block_on(own_scope.pop()).is_some());

        own.device.destroy();
        let _ = own.device.poll(wgpu::PollType::wait_indefinitely());
        assert!(own.loss().is_some() && shared.loss().is_none());
        drop(renderer);
    }
}
