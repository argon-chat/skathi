//! The native D3D12 half of a surface, under the D3D12 renderer: frames are copied on a queue of
//! the surface's own on the renderer's device, after a GPU wait on the producer's fence, into one
//! of a few surface textures. The element's tick hands a finished one to the atlas
//! (`write_image_tile_d3d12`), so the renderer's queue never waits on a producer. A half-float
//! texture is first drawn into an 8-bit one of its own, on the same queue, when the tick asks.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::core::Interface;
use windows::Win32::Foundation::{CloseHandle, HANDLE, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12SerializeRootSignature, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12DescriptorHeap, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature, D3D12_BLEND_DESC, D3D12_BLEND_ONE,
    D3D12_BLEND_OP_ADD, D3D12_BLEND_ZERO, D3D12_BOX, D3D12_COLOR_WRITE_ENABLE_ALL,
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_CULL_MODE_NONE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_RANGE,
    D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_FENCE_FLAG_SHARED, D3D12_FILL_MODE_SOLID,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_LOGIC_OP_NOOP, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_TRANSITION_BARRIER,
    D3D12_ROOT_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER, D3D12_ROOT_PARAMETER_0,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_SIGNATURE_DESC, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_VISIBILITY_PIXEL, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_UNKNOWN, D3D12_VIEWPORT,
    D3D_ROOT_SIGNATURE_VERSION_1,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use super::d3d11::{dxgi_format, surface_format};
use super::shaders;
use super::{
    check_format, check_size, lock, Frame, State, SurfaceError, SurfaceFormat, REMOVED_DEVICE,
};

/// The renderer's D3D12 device and direct queue, retained by `keep_alive`.
pub struct D3D12Lease {
    pub device: *mut c_void,
    pub queue: *mut c_void,
    pub generation: u64,
    pub keep_alive: Arc<dyn std::any::Any + Send + Sync>,
}

pub type D3D12Provider = fn() -> Option<D3D12Lease>;

static PROVIDER: OnceLock<D3D12Provider> = OnceLock::new();

pub(super) fn install(provider: D3D12Provider) {
    let _ = PROVIDER.set(provider);
}

/// Whether the renderer is D3D12: the host installed a provider.
pub(super) fn native() -> bool {
    PROVIDER.get().is_some()
}

const D3D12_UNAVAILABLE: &str = "the host has not installed a Direct3D 12 surface provider";

/// Four copies in flight and the newest copied frame. More means the atlas is not keeping up; the
/// present is refused.
const MAX_SLOTS: usize = 5;
const STEADY_SLOTS: usize = 2;

struct Gpu {
    device: ID3D12Device,
    renderer_queue: ID3D12CommandQueue,
    generation: u64,
    pipeline: OnceLock<Result<Pipeline, String>>,
    _lease: Arc<dyn std::any::Any + Send + Sync>,
}

// SAFETY: D3D12 devices and queues are free-threaded.
unsafe impl Send for Gpu {}
unsafe impl Sync for Gpu {}

/// A surface's own copy queue: a producer fence that never arrives stalls only this surface.
struct Queue {
    gpu: Arc<Gpu>,
    queue: ID3D12CommandQueue,
    /// Signalled after each copy: the release fence the producer waits on.
    fence: ID3D12Fence,
    submit: Mutex<Submit>,
}

// SAFETY: D3D12 queues and fences are free-threaded; command lists are recorded under `submit`'s
// mutex.
unsafe impl Send for Queue {}
unsafe impl Sync for Queue {}

impl Queue {
    fn new(gpu: &Arc<Gpu>) -> Result<Arc<Self>, SurfaceError> {
        let queue: ID3D12CommandQueue = unsafe {
            gpu.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
        }
        .map_err(|e| platform("creating the surface queue", e))?;
        Self::on(gpu, queue)
    }

    fn on(gpu: &Arc<Gpu>, queue: ID3D12CommandQueue) -> Result<Arc<Self>, SurfaceError> {
        let fence: ID3D12Fence = unsafe { gpu.device.CreateFence(0, D3D12_FENCE_FLAG_SHARED) }
            .map_err(|e| platform("creating the release fence", e))?;
        Ok(Arc::new(Self {
            gpu: gpu.clone(),
            queue,
            fence,
            submit: Mutex::new(Submit::default()),
        }))
    }
}

/// The half-float mapping: a fullscreen triangle reading one texture.
struct Pipeline {
    root: ID3D12RootSignature,
    state: ID3D12PipelineState,
}

fn bytes(blob: &windows::Win32::Graphics::Direct3D::ID3DBlob) -> &[u8] {
    // SAFETY: a blob's pointer covers its size for its life.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

fn build_pipeline(device: &ID3D12Device) -> Result<Pipeline, String> {
    let vs = shaders::VS_5_0;
    let ps = shaders::PS_5_0;
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let parameter = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                NumDescriptorRanges: 1,
                pDescriptorRanges: &range,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: 1,
        pParameters: &parameter,
        ..Default::default()
    };
    let (mut serialized, mut diagnostic) = (None, None);
    unsafe {
        D3D12SerializeRootSignature(
            &desc,
            D3D_ROOT_SIGNATURE_VERSION_1,
            &mut serialized,
            Some(&mut diagnostic),
        )
    }
    .map_err(|e| {
        let why = diagnostic.as_ref().map(bytes).unwrap_or_default();
        format!(
            "serializing the root signature: {e} {}",
            String::from_utf8_lossy(why)
        )
    })?;
    let serialized = serialized.ok_or("the root signature serialized to nothing")?;
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, bytes(&serialized)) }
        .map_err(|e| format!("CreateRootSignature: {e}"))?;
    let shader = |code: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    };
    let target = D3D12_RENDER_TARGET_BLEND_DESC {
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_ZERO,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_ZERO,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    formats[0] = DXGI_FORMAT_B8G8R8A8_UNORM;
    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: shader(vs),
        PS: shader(ps),
        BlendState: D3D12_BLEND_DESC {
            RenderTarget: [target; 8],
            ..Default::default()
        },
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: formats,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let state = unsafe { device.CreateGraphicsPipelineState(&desc) };
    unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
    Ok(Pipeline {
        root,
        state: state.map_err(|e| format!("CreateGraphicsPipelineState: {e}"))?,
    })
}

impl Gpu {
    fn pipeline(&self) -> Result<&Pipeline, SurfaceError> {
        self.pipeline
            .get_or_init(|| build_pipeline(&self.device))
            .as_ref()
            .map_err(|e| SurfaceError::Platform(e.clone()))
    }
}

impl Queue {
    /// Takes back the command lists of finished work and lets go of the slots it held.
    fn reclaim(&self, submit: &mut Submit) -> u64 {
        let completed = unsafe { self.fence.GetCompletedValue() };
        while submit.pending.front().is_some_and(|p| p.value <= completed) {
            let done = submit.pending.pop_front().expect("checked");
            submit.free.push(done.commands);
        }
        completed
    }

    /// A closed command list to reset, once the work that last used it is done.
    fn commands(
        &self,
        submit: &mut Submit,
    ) -> Result<(ID3D12CommandAllocator, ID3D12GraphicsCommandList), SurfaceError> {
        self.reclaim(submit);
        let (allocator, commands) = match submit.free.pop() {
            Some(pair) => pair,
            None => {
                let allocator: ID3D12CommandAllocator = unsafe {
                    self.gpu
                        .device
                        .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                }
                .map_err(|e| platform("CreateCommandAllocator", e))?;
                let commands: ID3D12GraphicsCommandList = unsafe {
                    self.gpu.device.CreateCommandList(
                        0,
                        D3D12_COMMAND_LIST_TYPE_DIRECT,
                        &allocator,
                        None,
                    )
                }
                .map_err(|e| platform("CreateCommandList", e))?;
                unsafe { commands.Close() }.map_err(|e| platform("Close", e))?;
                (allocator, commands)
            }
        };
        unsafe {
            allocator
                .Reset()
                .map_err(|e| platform("resetting a command allocator", e))?;
            commands
                .Reset(&allocator, None)
                .map_err(|e| platform("resetting a command list", e))?;
        }
        Ok((allocator, commands))
    }
}

#[derive(Default)]
struct Submit {
    next: u64,
    free: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    pending: VecDeque<Pending>,
}

struct Pending {
    value: u64,
    commands: (ID3D12CommandAllocator, ID3D12GraphicsCommandList),
    _held: Vec<windows::core::IUnknown>,
    _slot: Arc<SlotTexture>,
}

static GPU: Mutex<Option<Arc<Gpu>>> = Mutex::new(None);

fn platform(what: &str, e: windows::core::Error) -> SurfaceError {
    SurfaceError::Platform(format!("{what}: {e}"))
}

/// The renderer's device and queue; `Err(None)` while the device is removed.
fn current() -> Result<Arc<Gpu>, Option<SurfaceError>> {
    if super::removed() {
        return Err(None);
    }
    let Some(provider) = PROVIDER.get() else {
        // The host installs the provider on its first frame.
        return Err(Some(match crate::video_device::renderer_device() {
            Ok(Some(_)) => SurfaceError::NotSupported(D3D12_UNAVAILABLE),
            _ => SurfaceError::NoDevice("no window has drawn yet".into()),
        }));
    };
    let lease =
        provider().ok_or_else(|| SurfaceError::NoDevice("no window has drawn yet".into()))?;
    let mut cached = lock(&GPU);
    if let Some(gpu) = cached.as_ref().filter(|g| g.generation == lease.generation) {
        if unsafe { gpu.device.GetDeviceRemovedReason() }.is_err() {
            // The host notices within a refresh, and has every surface let go of it.
            sk_runtime::frames::wake();
            return Err(None);
        }
        return Ok(gpu.clone());
    }
    let borrowed = |raw: &*mut c_void| {
        // SAFETY: the lease keeps both alive.
        unsafe { windows::core::IUnknown::from_raw_borrowed(raw) }
            .cloned()
            .ok_or_else(|| SurfaceError::NoDevice("the renderer returned a null device".into()))
    };
    let device: ID3D12Device = borrowed(&lease.device)?
        .cast()
        .map_err(|e| platform("ID3D12Device", e))?;
    let renderer_queue: ID3D12CommandQueue = borrowed(&lease.queue)?
        .cast()
        .map_err(|e| platform("ID3D12CommandQueue", e))?;
    let gpu = Arc::new(Gpu {
        device,
        renderer_queue,
        generation: lease.generation,
        pipeline: OnceLock::new(),
        _lease: lease.keep_alive,
    });
    *cached = Some(gpu.clone());
    Ok(gpu)
}

fn gpu() -> Result<Arc<Gpu>, SurfaceError> {
    current().map_err(|e| e.unwrap_or_else(|| SurfaceError::NoDevice(REMOVED_DEVICE.into())))
}

/// For a present: a frame made while the device is removed was made on the old one.
fn gpu_for_frame() -> Result<Arc<Gpu>, SurfaceError> {
    current().map_err(|e| e.unwrap_or(SurfaceError::DeviceChanged))
}

pub(super) fn forget_device() {
    #[cfg(feature = "webgpu")]
    lock(&MAPPING).take();
    lock(&GPU).take();
}

#[cfg(feature = "webgpu")]
pub(super) fn check_generation(generation: u64) -> Result<(), SurfaceError> {
    if gpu_for_frame()?.generation != generation {
        return Err(SurfaceError::DeviceChanged);
    }
    Ok(())
}

pub(crate) struct Device(Arc<Gpu>);

impl Device {
    pub(crate) fn as_raw(&self) -> *mut c_void {
        self.0.device.as_raw()
    }

    pub(crate) fn queue(&self) -> *mut c_void {
        self.0.renderer_queue.as_raw()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.0.generation
    }
}

pub(super) fn device(state: &Mutex<State>) -> Result<Device, SurfaceError> {
    let gpu = gpu()?;
    lock(state).gpu.handed = gpu.generation;
    Ok(Device(gpu))
}

pub(crate) struct Fence(Arc<Queue>);

impl Fence {
    pub(crate) fn as_raw(&self) -> *mut c_void {
        self.0.fence.as_raw()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.0.gpu.generation
    }

    pub(crate) fn completed(&self) -> u64 {
        unsafe { self.0.fence.GetCompletedValue() }
    }

    pub(crate) fn wait(&self, value: u64, timeout: Duration) -> bool {
        if self.completed() >= value {
            return true;
        }
        let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
            return false;
        };
        let reached = unsafe { self.0.fence.SetEventOnCompletion(value, event) }.is_ok()
            && unsafe {
                WaitForSingleObject(
                    event,
                    timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32,
                )
            } == WAIT_OBJECT_0;
        unsafe {
            let _ = CloseHandle(event);
        }
        reached || self.completed() >= value
    }
}

pub(super) fn release_fence(state: &Mutex<State>) -> Result<Fence, SurfaceError> {
    let gpu = gpu()?;
    let mut state = lock(state);
    // Removed since `gpu()`: the surface has let go of its queue, and must not make another.
    if super::removed() {
        return Err(SurfaceError::NoDevice(REMOVED_DEVICE.into()));
    }
    state.gpu12.queue(&gpu).map(Fence)
}

pub(crate) struct SlotTexture {
    texture: ID3D12Resource,
    /// Only half-float frames can need an SDR view. HDR uses the original texture.
    sdr: Option<Mutex<Option<Mapped>>>,
    #[cfg(feature = "webgpu")]
    _owner: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

/// A half-float slot's 8-bit picture, the descriptors that draw it, and the release-fence value
/// its last draw signals, for the copy identified by `source_value`.
struct Mapped {
    texture: ID3D12Resource,
    targets: ID3D12DescriptorHeap,
    sources: ID3D12DescriptorHeap,
    source_value: u64,
    drawn: u64,
}

// SAFETY: D3D12 resources and descriptor heaps are free-threaded; SDR creation and drawing
// are serialized by the slot's mutex.
unsafe impl Send for SlotTexture {}
unsafe impl Sync for SlotTexture {}

impl SlotTexture {
    fn new(gpu: &Gpu, size: (u32, u32), format: SurfaceFormat) -> Result<Self, SurfaceError> {
        let texture = create_texture(gpu, size, dxgi_format(format))?;
        let sdr = (format == SurfaceFormat::Rgba16Float).then(|| Mutex::new(None));
        log::trace!(target: "sk_tree::surface::allocation", "slot-create ptr={:p} size={}x{} format={format:?}", texture.as_raw(), size.0, size.1);
        Ok(Self {
            texture,
            sdr,
            #[cfg(feature = "webgpu")]
            _owner: None,
        })
    }

    fn map_sdr(
        self: &Arc<Self>,
        queue: &Queue,
        size: (u32, u32),
        source_value: u64,
    ) -> Result<(ID3D12Resource, u64), SurfaceError> {
        let mut cache = lock(self.sdr.as_ref().expect("half-float slot"));
        let mapped = match cache.as_mut() {
            Some(mapped) => mapped,
            None => cache.insert(Mapped::new(&queue.gpu, &self.texture, size)?),
        };
        if mapped.source_value != source_value {
            mapped.drawn = draw_mapped(queue, self, mapped, size)?;
            mapped.source_value = source_value;
        }
        Ok((mapped.texture.clone(), mapped.drawn))
    }
}

#[cfg(feature = "webgpu")]
static MAPPING: Mutex<Option<Arc<Queue>>> = Mutex::new(None);

#[cfg(feature = "webgpu")]
pub(super) fn trim_mappings() {
    if let Some(queue) = lock(&MAPPING).as_ref() {
        let mut submit = lock(&queue.submit);
        if !submit.pending.is_empty() {
            queue.reclaim(&mut submit);
            if !submit.pending.is_empty() {
                sk_runtime::frames::wake_at(std::time::Instant::now() + Duration::from_millis(250));
            }
        }
    }
}

#[cfg(feature = "webgpu")]
pub struct HalfFloatTarget {
    slot: Arc<SlotTexture>,
    queue: Arc<Queue>,
    size: (u32, u32),
}

#[cfg(feature = "webgpu")]
impl HalfFloatTarget {
    /// # Safety
    /// The owner keeps this shader-readable RGBA16F render target alive on the given generation.
    pub unsafe fn new(
        texture: ID3D12Resource,
        size: (u32, u32),
        generation: u64,
        owner: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Result<Self, SurfaceError> {
        // Serialize transitions with HDR atlas reads of the same target in another window.
        let mut cached = lock(&MAPPING);
        let gpu = gpu_for_frame()?;
        if gpu.generation != generation {
            return Err(SurfaceError::DeviceChanged);
        }
        let queue = match cached.as_ref() {
            Some(q) if q.gpu.generation == generation => q.clone(),
            _ => cached
                .insert(Queue::on(&gpu, gpu.renderer_queue.clone())?)
                .clone(),
        };
        Ok(Self {
            slot: Arc::new(SlotTexture {
                texture,
                sdr: Some(Mutex::new(None)),
                _owner: Some(owner),
            }),
            queue,
            size,
        })
    }

    /// An atlas refusal can drop its lease while the conversion is still in flight.
    pub fn idle(&self) -> bool {
        if Arc::strong_count(&self.slot) > 1 {
            self.queue.reclaim(&mut lock(&self.queue.submit));
        }
        Arc::strong_count(&self.slot) == 1
    }

    /// # Safety
    /// The producer has finished writing this submission and left the resource in RENDER_TARGET.
    pub unsafe fn sdr(&self, value: u64) -> Result<gpui::D3D12TextureHandle, SurfaceError> {
        let (mapped, drawn) = self.slot.map_sdr(&self.queue, self.size, value)?;
        Ok(gpui::D3D12TextureHandle {
            resource: mapped.as_raw(),
            ready_fence: self.queue.fence.as_raw(),
            ready_value: drawn,
        })
    }
}

impl Drop for SlotTexture {
    fn drop(&mut self) {
        log::trace!(target: "sk_tree::surface::allocation", "slot-drop ptr={:p}", self.texture.as_raw());
    }
}

impl Mapped {
    fn new(gpu: &Gpu, frame: &ID3D12Resource, size: (u32, u32)) -> Result<Self, SurfaceError> {
        let texture = create_texture(gpu, size, DXGI_FORMAT_B8G8R8A8_UNORM)?;
        let heap = |kind, flags| -> Result<ID3D12DescriptorHeap, SurfaceError> {
            unsafe {
                gpu.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: kind,
                        NumDescriptors: 1,
                        Flags: flags,
                        NodeMask: 0,
                    })
            }
            .map_err(|e| platform("CreateDescriptorHeap", e))
        };
        let targets = heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV, Default::default())?;
        let sources = heap(
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        )?;
        unsafe {
            gpu.device.CreateRenderTargetView(
                &texture,
                None,
                targets.GetCPUDescriptorHandleForHeapStart(),
            );
            gpu.device.CreateShaderResourceView(
                frame,
                None,
                sources.GetCPUDescriptorHandleForHeapStart(),
            );
        }
        log::trace!(target: "sk_tree::surface::allocation", "sdr-create ptr={:p} slot={:p} size={}x{}", texture.as_raw(), frame.as_raw(), size.0, size.1);
        Ok(Self {
            texture,
            targets,
            sources,
            source_value: 0,
            drawn: 0,
        })
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        log::trace!(target: "sk_tree::surface::allocation", "sdr-drop ptr={:p}", self.texture.as_raw());
    }
}

struct Slot {
    texture: Arc<SlotTexture>,
    size: (u32, u32),
    format: SurfaceFormat,
    generation: u64,
    written: u64,
    /// The surface's `seq` and the frame id of the frame in the slot; `seq` is 0 while it holds
    /// none that may be shown.
    seq: u64,
    frame: u64,
}

#[derive(Default)]
pub(crate) struct SurfaceGpu {
    slots: Vec<Slot>,
    current: Option<usize>,
    queue: Option<Arc<Queue>>,
}

// SAFETY: see `Gpu`.
unsafe impl Send for SurfaceGpu {}

/// A frame for the atlas: the texture, the fence and the value its copy (or its mapping, once
/// [`Ready::for_atlas`] drew it) signals.
pub(crate) struct Ready {
    texture: Arc<SlotTexture>,
    queue: Arc<Queue>,
    value: u64,
    size: (u32, u32),
    mapped: Option<ID3D12Resource>,
    seq: u64,
    frame: u64,
}

impl Ready {
    /// Whether the copy into the texture has run; until then the atlas must not read it.
    pub(crate) fn done(&self) -> bool {
        unsafe { self.queue.fence.GetCompletedValue() >= self.value }
    }

    /// The surface's `seq` and frame id when this frame was presented, and its size.
    pub(crate) fn frame(&self) -> (u64, u64, (u32, u32)) {
        (self.seq, self.frame, self.size)
    }

    /// What the atlas copies: the texture, or for a half-float frame its 8-bit mapping, drawn on
    /// the surface's queue the first time it is asked for. Call once [`Self::done`].
    pub(crate) fn for_atlas(self) -> Result<Ready, SurfaceError> {
        if !self.is_half_float() || self.mapped.is_some() {
            return Ok(self);
        }
        let (resource, value) = self.texture.map_sdr(&self.queue, self.size, self.value)?;
        Ok(Ready {
            value,
            mapped: Some(resource),
            ..self
        })
    }

    /// A half-float frame, whose own texture an HDR window copies instead of its mapping.
    pub(crate) fn is_half_float(&self) -> bool {
        self.texture.sdr.is_some()
    }

    pub(crate) fn handle(&self) -> gpui::D3D12TextureHandle {
        let resource = self.mapped.as_ref().unwrap_or(&self.texture.texture);
        gpui::D3D12TextureHandle {
            resource: resource.as_raw(),
            ready_fence: self.queue.fence.as_raw(),
            ready_value: self.value,
        }
    }
}

pub(super) enum Latched {
    Copied(Ready),
    #[cfg(feature = "webgpu")]
    Native {
        seq: u64,
        id: u64,
        image: super::Native,
    },
}

impl super::SurfaceHandle {
    pub(super) fn latch(&self, seen: u64, window: Option<u64>) -> Option<Latched> {
        let mut st = self.lock_state();
        #[cfg(feature = "webgpu")]
        if st.seq > seen
            && let Some(Frame::Native(image)) = &st.frame
        {
            let (seq, id, image) = (st.seq, st.frame_id, image.clone());
            drop(st);
            // Probe the original texture without drawing an SDR mapping before output selection.
            image.frame.for_atlas(true).ok()??;
            if window.is_some() {
                let mut st = self.lock_state();
                if !st.accepts_native(seq) {
                    return None;
                }
                st.pin(id, window);
            }
            return Some(Latched::Native { seq, id, image });
        }
        st.latch_d3d12(seen, window).map(Latched::Copied)
    }
}

impl State {
    pub(super) fn frame_for_tick(
        &mut self,
        latched: Option<Latched>,
    ) -> (u64, u64, Option<Frame>, Option<Ready>) {
        let copied = match latched {
            #[cfg(feature = "webgpu")]
            Some(Latched::Native { seq, id, image }) if self.accepts_native(seq) => {
                if seq != self.seq {
                    sk_runtime::frames::wake();
                }
                return (seq, id, Some(Frame::Native(image)), None);
            }
            Some(Latched::Copied(ready)) => Some(ready),
            _ => None,
        };
        let ready = if matches!(self.frame, Some(Frame::D3D12 { .. })) {
            self.gpu12.for_tick(copied)
        } else {
            None
        };
        (self.seq, self.frame_id, self.frame.clone(), ready)
    }

    pub(super) fn latch_d3d12(&mut self, seen: u64, window: Option<u64>) -> Option<Ready> {
        if self.seq == seen || !matches!(self.frame, Some(Frame::D3D12 { .. })) {
            return None;
        }
        let ready = self.gpu12.ready().filter(|r| r.seq > seen && r.done())?;
        self.pin(ready.frame, window);
        Some(ready)
    }
}

impl SurfaceGpu {
    pub(super) fn for_tick(&mut self, latched: Option<Ready>) -> Option<Ready> {
        // Clearing the surface or losing its device withdraws even a latched slot.
        self.trim();
        latched
            .filter(|r| self.slots.iter().any(|slot| slot.seq == r.seq))
            .or_else(|| self.ready())
    }

    /// The newest frame whose copy has run; while none has, the newest frame.
    pub(crate) fn ready(&self) -> Option<Ready> {
        let queue = self.queue.clone()?;
        let current = self.current?;
        let completed = unsafe { queue.fence.GetCompletedValue() };
        let index = match self.slots[current].written <= completed {
            true => current,
            false => self.newest_done(completed).unwrap_or(current),
        };
        let slot = &self.slots[index];
        log::trace!(target: "sk_tree::surface::feedback", "{} copy-ready slot={index} frame={} completed={completed} required={}", super::monotonic_ns(), slot.frame, slot.written);
        Some(Ready {
            texture: slot.texture.clone(),
            queue,
            value: slot.written,
            size: slot.size,
            mapped: None,
            seq: slot.seq,
            frame: slot.frame,
        })
    }

    /// The slot of the newest frame copied by `completed` that may be shown.
    fn newest_done(&self, completed: u64) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.seq != 0 && s.written <= completed)
            .max_by_key(|(_, s)| s.written)
            .map(|(i, _)| i)
    }

    /// An old producer size or burst slot can retire once the copy queue, the latched frame and
    /// the atlas have all let go. Keep the newest completed picture while its successor waits.
    pub(super) fn trim(&mut self) -> bool {
        let Some(current) = self.current.map(|i| &self.slots[i]) else {
            return false;
        };
        let (size, format, written) = (current.size, current.format, current.written);
        let fits = |s: &Slot| s.size == size && s.format == format;
        if self.slots.len() <= STEADY_SLOTS && self.slots.iter().all(fits) {
            return false;
        }
        let queue = self.queue.as_ref().expect("a submitted slot has a queue");
        let completed = queue.reclaim(&mut lock(&queue.submit));
        let fallback = self.newest_done(completed).map(|i| self.slots[i].written);
        let held = |s: &Slot| {
            s.written == written || Some(s.written) == fallback || Arc::strong_count(&s.texture) > 1
        };
        let in_use = self.slots.iter().filter(|s| fits(s) && held(s)).count();
        // A spare avoids reallocating on the next present while the atlas still reads a slot.
        let mut spares = STEADY_SLOTS.saturating_sub(in_use).max(1);
        self.slots.retain(|s| {
            if held(s) {
                return true;
            }
            if fits(s) && spares > 0 {
                spares -= 1;
                return true;
            }
            false
        });
        self.current = self.slots.iter().position(|s| s.written == written);
        self.slots.len() > STEADY_SLOTS || self.slots.iter().any(|s| !fits(s))
    }

    pub(super) fn trim_withdrawn(&mut self) -> bool {
        if let Some(queue) = &self.queue {
            queue.reclaim(&mut lock(&queue.submit));
        }
        self.slots.retain(|s| Arc::strong_count(&s.texture) > 1);
        !self.slots.is_empty()
    }

    /// The frame was withdrawn: no slot's frame may be shown again.
    pub(crate) fn withdraw(&mut self) {
        self.current = None;
        for slot in &mut self.slots {
            slot.seq = 0;
        }
    }

    pub(crate) fn forget(&mut self) {
        self.slots.clear();
        self.current = None;
        self.queue = None;
    }

    fn queue(&mut self, gpu: &Arc<Gpu>) -> Result<Arc<Queue>, SurfaceError> {
        if let Some(queue) = self
            .queue
            .as_ref()
            .filter(|q| q.gpu.generation == gpu.generation)
        {
            return Ok(queue.clone());
        }
        if self.queue.is_some() {
            self.forget();
        }
        let queue = Queue::new(gpu)?;
        self.queue = Some(queue.clone());
        Ok(queue)
    }

    /// A slot holding neither the newest frame nor the newest copied one (which the tick shows
    /// while a newer copy runs), and not still copied into or read by the atlas (both hold its
    /// `Arc`).
    fn free_slot(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        format: SurfaceFormat,
    ) -> Result<usize, SurfaceError> {
        if self.slots.iter().any(|s| s.generation != gpu.generation) {
            self.slots.clear();
            self.current = None;
        }
        let completed = self
            .queue
            .as_ref()
            .map_or(0, |q| unsafe { q.fence.GetCompletedValue() });
        let shown = self.newest_done(completed);
        let free = |(i, s): &(usize, &Slot)| {
            Some(*i) != self.current && Some(*i) != shown && Arc::strong_count(&s.texture) == 1
        };
        let fits = |s: &Slot| s.size == size && s.format == format;
        let pick = self
            .slots
            .iter()
            .enumerate()
            .filter(free)
            .min_by_key(|(_, s)| !fits(s))
            .map(|(i, _)| i);
        let slot = || -> Result<Slot, SurfaceError> {
            Ok(Slot {
                texture: Arc::new(SlotTexture::new(gpu, size, format)?),
                size,
                format,
                generation: gpu.generation,
                written: 0,
                seq: 0,
                frame: 0,
            })
        };
        match pick {
            Some(i) if fits(&self.slots[i]) => Ok(i),
            Some(i) => {
                self.slots[i] = slot()?;
                Ok(i)
            }
            None if self.slots.len() < MAX_SLOTS => {
                self.slots.push(slot()?);
                Ok(self.slots.len() - 1)
            }
            None => Err(SurfaceError::Busy),
        }
    }
}

fn create_texture(
    gpu: &Gpu,
    (width, height): (u32, u32),
    format: DXGI_FORMAT,
) -> Result<ID3D12Resource, SurfaceError> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let mut texture: Option<ID3D12Resource> = None;
    unsafe {
        gpu.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            None,
            &mut texture,
        )
    }
    .map_err(|e| platform("creating the surface texture", e))?;
    texture.ok_or_else(|| SurfaceError::Platform("CreateCommittedResource returned nothing".into()))
}

fn describe(resource: &ID3D12Resource) -> Result<((u32, u32), SurfaceFormat), SurfaceError> {
    let desc = unsafe { resource.GetDesc() };
    let format = surface_format(desc.Format)
        .filter(|_| desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D)
        .ok_or_else(|| {
            SurfaceError::Format(format!(
                "a resource in DXGI format {}: a surface takes a 2D B8G8R8A8_UNORM texture (or \
                 its _UNORM_SRGB and _TYPELESS forms), or R16G16B16A16_FLOAT on a surface set \
                 to Rgba16Float",
                desc.Format.0
            ))
        })?;
    if desc.SampleDesc.Count != 1 {
        return Err(SurfaceError::Format(
            "a multisampled resource: resolve it to a single-sampled texture first".into(),
        ));
    }
    let width = u32::try_from(desc.Width).unwrap_or(u32::MAX);
    check_size(width, desc.Height)?;
    Ok(((width, desc.Height), format))
}

/// Draws a half-float slot into its 8-bit texture on the surface's queue, after the copy into it.
/// Returns the release-fence value the draw signals.
fn draw_mapped(
    queue: &Queue,
    slot: &Arc<SlotTexture>,
    mapped: &Mapped,
    size: (u32, u32),
) -> Result<u64, SurfaceError> {
    let pipeline = queue.gpu.pipeline()?;
    let mut submit = lock(&queue.submit);
    let (allocator, commands) = queue.commands(&mut submit)?;
    transition(
        &commands,
        &slot.texture,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    );
    unsafe {
        commands.SetGraphicsRootSignature(&pipeline.root);
        commands.SetPipelineState(&pipeline.state);
        commands.SetDescriptorHeaps(&[Some(mapped.sources.clone())]);
        commands
            .SetGraphicsRootDescriptorTable(0, mapped.sources.GetGPUDescriptorHandleForHeapStart());
        commands.RSSetViewports(&[D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size.0 as f32,
            Height: size.1 as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]);
        commands.RSSetScissorRects(&[RECT {
            left: 0,
            top: 0,
            right: size.0 as i32,
            bottom: size.1 as i32,
        }]);
        let target = mapped.targets.GetCPUDescriptorHandleForHeapStart();
        commands.OMSetRenderTargets(1, Some(&target), false, None);
        commands.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        commands.DrawInstanced(3, 1, 0, 0);
    }
    transition(
        &commands,
        &slot.texture,
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    unsafe { commands.Close() }.map_err(|e| platform("closing the mapping", e))?;
    let list: ID3D12CommandList = commands.cast().map_err(|e| platform("cast", e))?;
    let value = submit.next + 1;
    unsafe {
        queue.queue.ExecuteCommandLists(&[Some(list)]);
        queue
            .queue
            .Signal(&queue.fence, value)
            .map_err(|e| platform("signalling the release fence", e))?;
    }
    submit.next = value;
    submit.pending.push_back(Pending {
        value,
        commands: (allocator, commands),
        _held: Vec::new(),
        _slot: slot.clone(),
    });
    Ok(value)
}

fn transition(
    commands: &ID3D12GraphicsCommandList,
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    if before == after {
        return;
    }
    let mut barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    };
    unsafe {
        commands.ResourceBarrier(std::slice::from_ref(&barrier));
        ManuallyDrop::drop(&mut (*barrier.Anonymous.Transition).pResource);
    }
}

fn location(resource: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// Copies `source` (in `state`, left in it) into a free surface texture after `wait`, signals the
/// release fence (and `signal`), and makes the texture the frame. Returns the release value.
fn copy_in(
    gpu: &Arc<Gpu>,
    state: &mut State,
    source: &ID3D12Resource,
    source_state: D3D12_RESOURCE_STATES,
    wait: Option<(&ID3D12Fence, u64)>,
    signal: Option<(&ID3D12Fence, u64)>,
) -> Result<(u64, u64), SurfaceError> {
    state.accept_frame()?;
    // Removed since `gpu()`: the surface has let go of its textures, and must not make more.
    if super::removed() {
        return Err(SurfaceError::DeviceChanged);
    }
    let (size, format) = describe(source)?;
    check_format(state.format, format)?;
    let queue = state.gpu12.queue(gpu)?;
    // A finished copy's slot is held until reclaimed; nothing else reclaims while every slot is.
    queue.reclaim(&mut lock(&queue.submit));
    let index = state.gpu12.free_slot(gpu, size, format)?;
    let target = state.gpu12.slots[index].texture.clone();
    let mut submit = lock(&queue.submit);
    let (allocator, commands) = queue.commands(&mut submit)?;
    transition(
        &commands,
        source,
        source_state,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    transition(
        &commands,
        &target.texture,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let mut to = location(&target.texture);
    let mut from = location(source);
    let region = D3D12_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: size.0,
        bottom: size.1,
        back: 1,
    };
    unsafe {
        commands.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&region));
        ManuallyDrop::drop(&mut to.pResource);
        ManuallyDrop::drop(&mut from.pResource);
    }
    transition(
        &commands,
        source,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
        source_state,
    );
    transition(
        &commands,
        &target.texture,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    unsafe { commands.Close() }.map_err(|e| platform("closing the copy", e))?;
    let list: ID3D12CommandList = commands.cast().map_err(|e| platform("cast", e))?;
    let value = submit.next + 1;
    unsafe {
        if let Some((fence, at)) = wait {
            queue
                .queue
                .Wait(fence, at)
                .map_err(|e| platform("waiting on the producer's fence", e))?;
        }
        queue.queue.ExecuteCommandLists(&[Some(list)]);
        queue
            .queue
            .Signal(&queue.fence, value)
            .map_err(|e| platform("signalling the release fence", e))?;
        if let Some((fence, at)) = signal {
            queue
                .queue
                .Signal(fence, at)
                .map_err(|e| platform("signalling the producer's fence", e))?;
        }
    }
    submit.next = value;
    let mut held: Vec<windows::core::IUnknown> =
        vec![source.cast().map_err(|e| platform("cast", e))?];
    for (fence, _) in wait.into_iter().chain(signal) {
        held.push(fence.cast().map_err(|e| platform("cast", e))?);
    }
    submit.pending.push_back(Pending {
        value,
        commands: (allocator, commands),
        _held: held,
        _slot: target,
    });
    drop(submit);
    state.gpu12.current = Some(index);
    let frame = state.put(Frame::D3D12 {
        width: size.0,
        height: size.1,
    });
    let slot = &mut state.gpu12.slots[index];
    (slot.written, slot.seq, slot.frame) = (value, state.seq, frame);
    let completed = unsafe { queue.fence.GetCompletedValue() };
    log::trace!(target: "sk_tree::surface::feedback", "{} copy-submit slot={index} frame={frame} value={value} completed={completed}", super::monotonic_ns());
    if let Some(done) = state.gpu12.newest_done(completed) {
        let done = state.gpu12.slots[done].frame;
        state.settle(done);
    }
    state.gpu12.trim();
    Ok((frame, value))
}

/// # Safety
/// `raw` is null or a live `ID3D12Resource`; `ready` is a live `ID3D12Fence` and a value.
pub(super) unsafe fn present(
    state: &std::sync::Mutex<State>,
    raw: *mut c_void,
    resource_state: i32,
    ready: Option<(*mut c_void, u64)>,
) -> Result<(u64, u64), SurfaceError> {
    // SAFETY: the caller's.
    let source = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }
        .ok_or_else(|| SurfaceError::Size("a null resource".into()))?;
    let fence_raw = ready.map(|(raw, _)| raw);
    let fence = match (&fence_raw, ready) {
        (Some(raw), Some((_, value))) => Some((
            // SAFETY: the caller's.
            unsafe { ID3D12Fence::from_raw_borrowed(raw) }
                .ok_or_else(|| SurfaceError::Size("a null fence".into()))?,
            value,
        )),
        _ => None,
    };
    let gpu = gpu_for_frame()?;
    let mut owner: Option<ID3D12Device> = None;
    unsafe { source.GetDevice(&mut owner) }.map_err(|e| platform("GetDevice", e))?;
    let same = owner
        .and_then(|o| o.cast::<windows::core::IUnknown>().ok())
        .zip(gpu.device.cast::<windows::core::IUnknown>().ok())
        .is_some_and(|(a, b)| a == b);
    let mut state = lock(state);
    if !same {
        let handed = state.gpu.handed;
        return Err(if handed != 0 && handed != gpu.generation {
            SurfaceError::DeviceChanged
        } else {
            SurfaceError::WrongDevice
        });
    }
    copy_in(
        &gpu,
        &mut state,
        source,
        D3D12_RESOURCE_STATES(resource_state),
        fence,
        None,
    )
}

pub(crate) struct Opened {
    resource: ID3D12Resource,
    fence: Option<ID3D12Fence>,
    generation: u64,
    pub(super) size: (u32, u32),
    pub(super) format: SurfaceFormat,
}

// SAFETY: see `Gpu`.
unsafe impl Send for Opened {}

pub(super) fn open(handle: HANDLE) -> Result<Opened, SurfaceError> {
    let gpu = gpu()?;
    let mut resource: Option<ID3D12Resource> = None;
    unsafe { gpu.device.OpenSharedHandle(handle, &mut resource) }
        .map_err(|e| platform("opening the shared texture on D3D12", e))?;
    let resource = resource
        .ok_or_else(|| SurfaceError::Platform("OpenSharedHandle returned nothing".into()))?;
    let (size, format) = describe(&resource)?;
    Ok(Opened {
        resource,
        fence: None,
        generation: gpu.generation,
        size,
        format,
    })
}

impl Opened {
    pub(super) fn open_fence(&mut self, handle: HANDLE) -> Result<(), SurfaceError> {
        let gpu = gpu()?;
        let mut fence: Option<ID3D12Fence> = None;
        unsafe { gpu.device.OpenSharedHandle(handle, &mut fence) }
            .map_err(|e| platform("opening the shared fence", e))?;
        self.fence = fence;
        Ok(())
    }
}

/// Shared resources cross devices in the common state.
pub(super) fn present_shared(
    state: &Mutex<State>,
    opened: &Opened,
    values: Option<(u64, u64)>,
) -> Result<u64, SurfaceError> {
    let gpu = gpu_for_frame()?;
    if gpu.generation != opened.generation {
        return Err(SurfaceError::DeviceChanged);
    }
    let (wait, signal) = match (values, opened.fence.as_ref()) {
        (Some((wait, release)), Some(fence)) => (Some((fence, wait)), Some((fence, release))),
        (Some(_), None) => {
            return Err(SurfaceError::Format(
                "fence values were given for a shared texture opened without a fence".into(),
            ))
        }
        (None, _) => (None, None),
    };
    let mut state = lock(state);
    copy_in(
        &gpu,
        &mut state,
        &opened.resource,
        D3D12_RESOURCE_STATE_COMMON,
        wait,
        signal,
    )
    .map(|(frame, _)| frame)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12CreateDevice, D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_FENCE_FLAG_NONE,
        D3D12_HEAP_TYPE_CUSTOM, D3D12_HEAP_TYPE_READBACK, D3D12_MEMORY_POOL_L0,
        D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DIMENSION_BUFFER,
        D3D12_RESOURCE_FLAG_NONE, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};

    use super::*;
    use crate::surface::color::tests::{f32_to_half, ramp};
    use crate::surface::{install_d3d12_provider, surface};

    struct Renderer {
        device: ID3D12Device,
        queue: ID3D12CommandQueue,
    }

    // SAFETY: free-threaded D3D12 objects.
    unsafe impl Send for Renderer {}
    unsafe impl Sync for Renderer {}

    static RENDERER: OnceLock<Arc<Renderer>> = OnceLock::new();

    /// Install WARP like the host installs its renderer, or use the machine's adapter during
    /// a hardware regression run.
    fn renderer() -> Arc<Renderer> {
        RENDERER
            .get_or_init(|| {
                let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }.unwrap();
                let adapter: IDXGIAdapter =
                    if std::env::var("SK_TEST_D3D12_HARDWARE").as_deref() == Ok("1") {
                        unsafe { factory.EnumAdapters(0) }.unwrap()
                    } else {
                        unsafe { factory.EnumWarpAdapter() }.unwrap()
                    };
                let name = unsafe { adapter.GetDesc() }.unwrap().Description;
                eprintln!(
                    "D3D12 surface tests on {}",
                    String::from_utf16_lossy(
                        &name[..name.iter().position(|s| *s == 0).unwrap_or(name.len())]
                    )
                );
                let mut device: Option<ID3D12Device> = None;
                unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }
                    .unwrap();
                let device = device.unwrap();
                let queue = unsafe {
                    device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                        ..Default::default()
                    })
                }
                .unwrap();
                install_d3d12_provider(|| {
                    let r = RENDERER.get()?.clone();
                    Some(D3D12Lease {
                        device: r.device.as_raw(),
                        queue: r.queue.as_raw(),
                        generation: 1,
                        keep_alive: r,
                    })
                });
                Arc::new(Renderer { device, queue })
            })
            .clone()
    }

    #[cfg(feature = "webgpu")]
    #[derive(Debug)]
    struct Unpainted;

    #[cfg(feature = "webgpu")]
    // SAFETY: this frame never lends a native resource.
    unsafe impl super::super::NativeFrame for Unpainted {
        fn for_atlas(&self, _: bool) -> Result<Option<gpui::D3D12TextureHandle>, SurfaceError> {
            Ok(None)
        }
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn a_native_frame_keeps_its_format_until_a_matching_replacement_arrives() {
        let _renderer = renderer();
        let s = surface("tests:native-format");
        let generation = s.d3d12_device().unwrap().generation();
        let mut previous = None;
        for (format, other) in [
            (SurfaceFormat::Bgra8, SurfaceFormat::Rgba16Float),
            (SurfaceFormat::Rgba16Float, SurfaceFormat::Bgra8),
        ] {
            let frame = Arc::new(Unpainted);
            let id = s
                .present_native((8, 8), generation, format, frame.clone())
                .unwrap();
            assert!(previous.is_none_or(|old| id > old));
            previous = Some(id);
            s.set_format(other);
            assert_eq!(
                s.present_native((4, 4), generation, format, Arc::new(Unpainted)),
                Err(SurfaceError::FormatMismatch {
                    surface: other,
                    frame: format
                })
            );
            let st = s.lock_state();
            assert_eq!(st.frame_id, id);
            assert_eq!(
                st.has_half_float_frame(),
                format == SurfaceFormat::Rgba16Float
            );
            assert_eq!(Arc::strong_count(&frame), 2);
            assert!(st.gpu12.slots.is_empty());
        }
        s.clear();
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn a_stale_native_generation_cannot_replace_the_current_frame() {
        let _renderer = renderer();
        let s = surface("tests:native-generation");
        let generation = s.d3d12_device().unwrap().generation();
        let current = Arc::new(Unpainted);
        let frame = s
            .present_native((8, 8), generation, SurfaceFormat::Bgra8, current.clone())
            .unwrap();
        assert_eq!(
            s.present_native(
                (16, 16),
                generation - 1,
                SurfaceFormat::Bgra8,
                Arc::new(Unpainted)
            ),
            Err(SurfaceError::DeviceChanged)
        );
        assert_eq!(s.lock_state().frame_id, frame);
        assert_eq!(Arc::strong_count(&current), 2);
        s.device_lost();
        assert_eq!(Arc::strong_count(&current), 1);
        assert!(s.lock_state().frame.is_none());
    }

    #[cfg(feature = "webgpu")]
    struct NativeImage {
        texture: SlotTexture,
        queue: Arc<Queue>,
        value: u64,
    }

    #[cfg(feature = "webgpu")]
    impl NativeImage {
        fn publish(
            queue: &Arc<Queue>,
            s: &crate::surface::SurfaceHandle,
            size: (u32, u32),
            value: u64,
        ) -> u64 {
            let image = Arc::new(Self {
                texture: SlotTexture::new(&queue.gpu, size, s.format()).unwrap(),
                queue: queue.clone(),
                value,
            });
            s.present_native(size, queue.gpu.generation, s.format(), image)
                .unwrap()
        }
    }

    #[cfg(feature = "webgpu")]
    // SAFETY: the image owns its immutable render target and the queue's fence.
    unsafe impl super::super::NativeFrame for NativeImage {
        fn for_atlas(&self, _: bool) -> Result<Option<gpui::D3D12TextureHandle>, SurfaceError> {
            Ok(
                (unsafe { self.queue.fence.GetCompletedValue() } >= self.value).then(|| {
                    gpui::D3D12TextureHandle {
                        resource: self.texture.texture.as_raw(),
                        ready_fence: self.queue.fence.as_raw(),
                        ready_value: self.value,
                    }
                }),
            )
        }
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn a_native_publication_during_the_ui_wave_is_presented_next_refresh() {
        use crate::surface::{feedback, FrameEvent, FramePrecision};
        let _page = crate::surface::tests::page_lock();
        let _renderer = renderer();
        let s = surface("tests:native-late-tick");
        let queue = Queue::new(&gpu().unwrap()).unwrap();
        let window = u64::MAX - 2;
        let key = feedback::key(s.shared());
        s.lock_state().info.visible = true;
        let (send, receive) = std::sync::mpsc::channel();
        let _watch = s.on_frame(move |event| send.send(event).unwrap());
        let publish = |value| {
            // SAFETY: no GPU work writes this test image.
            unsafe { queue.fence.Signal(value) }.unwrap();
            NativeImage::publish(&queue, &s, (1, 1), value)
        };
        let mut next = publish(1);
        let mut seen = 0;
        for refresh in 1..=37 {
            let expected = next;
            let latched = s.latch(seen, Some(window));
            if refresh % 18 == 0 {
                next = publish(refresh + 1);
            }
            let (seq, id, Some(Frame::Native(image)), _) = s.lock_state().frame_for_tick(latched)
            else {
                panic!()
            };
            let handle = image.frame.for_atlas(false).unwrap().unwrap();
            let written = s
                .lock_state()
                .write_native(seq, id, Some(window), || Ok(handle.ready_value))
                .unwrap();
            seen = seq;
            feedback::with(|t| {
                t.carry(window, [(key, id)].into());
                t.queued(window, refresh);
                t.resolved(
                    window,
                    refresh,
                    gpui::present_feedback::PresentOutcome::Displayed {
                        at_ns: refresh * 16_666_667,
                        refresh_ns: 16_666_667,
                        timing: gpui::present_feedback::PresentTiming::Exact,
                    },
                    |_| None,
                );
            });
            feedback::deliver();
            let events = receive.try_iter().collect::<Vec<_>>();
            assert_eq!(
                events,
                [FrameEvent::Presented {
                    frame: expected,
                    shown_at: refresh * 16_666_667,
                    refresh_interval: Duration::from_nanos(16_666_667),
                    precision: FramePrecision::Exact,
                }],
                "refresh {refresh}"
            );
            assert_eq!(written, Some(refresh));
            if refresh % 18 != 0 && refresh < 37 {
                next = publish(refresh + 1);
            }
        }
        feedback::with(|t| t.window_closed(window));
        s.clear();
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn a_native_latch_requires_a_ready_image_and_expires_on_withdrawal() {
        let _renderer = renderer();
        let s = surface("tests:native-withdrawal");
        let queue = Queue::new(&gpu().unwrap()).unwrap();
        let publish = |width| NativeImage::publish(&queue, &s, (width, 1), 1);
        publish(1);
        assert!(s.latch(0, None).is_none());
        // SAFETY: no GPU work writes this test image.
        unsafe { queue.fence.Signal(1) }.unwrap();
        let check = |withdraw: &dyn Fn()| {
            let latched = s.latch(0, None).unwrap();
            let (seq, id) = {
                let st = s.lock_state();
                (st.seq, st.frame_id)
            };
            withdraw();
            let next = publish(1);
            let mut st = s.lock_state();
            assert_eq!(st.frame_for_tick(Some(latched)).1, next);
            assert_eq!(st.write_native::<()>(seq, id, None, || panic!()), Ok(None));
        };
        check(&|| s.clear());
        check(&|| s.device_lost());
        check(&|| {
            publish(2);
        });
        check(&|| {
            s.present_bgra(&[0; 4], 1, 1, 4).unwrap();
        });
        check(&|| {
            s.set_format(SurfaceFormat::Rgba16Float);
            publish(1);
            s.set_format(SurfaceFormat::Bgra8);
        });
        s.clear();
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn only_a_successful_native_write_advances_feedback_and_pins_the_frame() {
        use crate::surface::{feedback, FrameDropReason, FrameEvent};
        let _page = crate::surface::tests::page_lock();
        let _renderer = renderer();
        let s = surface("tests:native-feedback");
        let generation = s.d3d12_device().unwrap().generation();
        s.lock_state().info.visible = true;
        let (send, receive) = std::sync::mpsc::channel();
        let _watch = s.on_frame(move |event| send.send(event).unwrap());
        let first = s.present_bgra(&[0; 4], 1, 1, 4).unwrap();
        let next = s
            .present_native(
                (1, 1),
                generation,
                SurfaceFormat::Bgra8,
                Arc::new(Unpainted),
            )
            .unwrap();
        let seq = s.lock_state().seq;
        let window = u64::MAX - 1;
        {
            let mut state = s.lock_state();
            assert_eq!(state.settled, first);
            assert_eq!(
                state.write_native(seq - 1, first, Some(window), || Ok(())),
                Ok(None)
            );
            let refused =
                state.write_native::<()>(seq, next, Some(window), || Err("refused".into()));
            assert!(refused.is_err());
            assert_eq!(state.settled, first);
        }
        feedback::deliver();
        assert!(receive.try_recv().is_err());
        assert_eq!(
            s.lock_state()
                .write_native(seq, next, Some(window), || Ok(())),
            Ok(Some(()))
        );
        assert_eq!(s.lock_state().settled, next);
        s.clear();
        feedback::deliver();
        let dropped = |frame| FrameEvent::Dropped {
            frame,
            reason: FrameDropReason::Superseded,
        };
        assert_eq!(receive.try_recv().unwrap(), dropped(first));
        assert!(
            receive.try_recv().is_err(),
            "the tick still holds the accepted write"
        );
        feedback::with(|t| t.carry(window, Default::default()));
        feedback::deliver();
        assert_eq!(receive.try_recv().unwrap(), dropped(next));
        feedback::with(|t| t.window_closed(window));
        s.lock_state().info.visible = false;
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn hidden_native_frames_report_their_ids_and_keep_only_the_latest_lease() {
        use crate::surface::{feedback, FrameDropReason, FrameEvent};
        let _renderer = renderer();
        let s = surface("tests:native-hidden");
        let generation = s.d3d12_device().unwrap().generation();
        let (send, receive) = std::sync::mpsc::channel();
        let _watch = s.on_frame(move |event| send.send(event).unwrap());
        let first = Arc::new(Unpainted);
        let last = Arc::new(Unpainted);
        let a = s
            .present_native((8, 8), generation, SurfaceFormat::Bgra8, first.clone())
            .unwrap();
        let b = s
            .present_native((16, 16), generation, SurfaceFormat::Bgra8, last.clone())
            .unwrap();
        feedback::deliver();
        assert!(b > a);
        for frame in [a, b] {
            assert_eq!(
                receive.try_recv().unwrap(),
                FrameEvent::Dropped {
                    frame,
                    reason: FrameDropReason::Hidden
                }
            );
        }
        assert_eq!(s.stats().shown, 0);
        assert_eq!(Arc::strong_count(&first), 1);
        assert_eq!(Arc::strong_count(&last), 2);
        s.clear();
        assert_eq!(Arc::strong_count(&last), 1);
    }

    /// A texture the CPU writes, as a producer's finished frame.
    fn texture(r: &Renderer, format: DXGI_FORMAT, width: u32, texels: &[u8]) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(width),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let mut resource: Option<ID3D12Resource> = None;
        unsafe {
            r.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut resource,
            )
        }
        .unwrap();
        let resource = resource.unwrap();
        unsafe {
            resource.Map(0, None, None).unwrap();
            resource
                .WriteToSubresource(
                    0,
                    None,
                    texels.as_ptr().cast(),
                    texels.len() as u32,
                    texels.len() as u32,
                )
                .unwrap();
            resource.Unmap(0, None);
        }
        resource
    }

    fn halves(values: &[u16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Copies what the atlas would take for `ready` into a readback buffer, after its fence.
    fn readback(r: &Renderer, ready: &Ready, format: DXGI_FORMAT, pixel_bytes: usize) -> Vec<u8> {
        read_handle(r, ready.handle(), format, pixel_bytes)
    }

    fn read_handle(
        r: &Renderer,
        handle: gpui::D3D12TextureHandle,
        format: DXGI_FORMAT,
        pixel_bytes: usize,
    ) -> Vec<u8> {
        let source = unsafe { ID3D12Resource::from_raw_borrowed(&handle.resource) }.unwrap();
        let fence = unsafe { ID3D12Fence::from_raw_borrowed(&handle.ready_fence) }.unwrap();
        let desc = unsafe { source.GetDesc() };
        assert_eq!(desc.Format, format);
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0u64;
        unsafe {
            r.device.GetCopyableFootprints(
                &desc,
                0,
                1,
                0,
                Some(&mut footprint),
                None,
                None,
                Some(&mut total),
            )
        };
        let buffer_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: total,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        unsafe {
            r.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_READBACK,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &buffer_desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
        }
        .unwrap();
        let buffer = buffer.unwrap();
        let allocator: ID3D12CommandAllocator = unsafe {
            r.device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
        }
        .unwrap();
        let commands: ID3D12GraphicsCommandList = unsafe {
            r.device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        }
        .unwrap();
        transition(
            &commands,
            source,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        );
        let mut to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(buffer.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let mut from = location(source);
        unsafe {
            commands.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            ManuallyDrop::drop(&mut to.pResource);
            ManuallyDrop::drop(&mut from.pResource);
        }
        transition(
            &commands,
            source,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        );
        unsafe { commands.Close() }.unwrap();
        let done: ID3D12Fence = unsafe { r.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        unsafe {
            r.queue.Wait(fence, handle.ready_value).unwrap();
            r.queue
                .ExecuteCommandLists(&[Some(commands.cast::<ID3D12CommandList>().unwrap())]);
            r.queue.Signal(&done, 1).unwrap();
        }
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while unsafe { done.GetCompletedValue() } < 1 {
            assert!(std::time::Instant::now() < until, "the readback never ran");
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut data = std::ptr::null_mut();
        unsafe { buffer.Map(0, None, Some(&mut data)) }.unwrap();
        let row = unsafe {
            std::slice::from_raw_parts(data.cast::<u8>(), desc.Width as usize * pixel_bytes)
        };
        let pixels = row.to_vec();
        unsafe { buffer.Unmap(0, None) };
        pixels
    }

    fn shown(r: &Renderer, ready: &Ready) -> Vec<[u8; 4]> {
        readback(r, ready, DXGI_FORMAT_B8G8R8A8_UNORM, 4)
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect()
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn a_borrowed_target_maps_once_per_submission_and_preserves_its_highlights() {
        let r = renderer();
        let s = surface("tests:borrowed-half");
        s.set_format(SurfaceFormat::Rgba16Float);
        let texels = halves(&[f32_to_half(4.0), f32_to_half(0.5), 0, f32_to_half(0.5)]);
        let source = texture(&r, DXGI_FORMAT_R16G16B16A16_FLOAT, 1, &texels);
        let posted =
            unsafe { s.present_d3d12(source.as_raw(), D3D12_RESOURCE_STATE_COMMON.0, None) }
                .unwrap();
        assert!(s
            .release_fence()
            .unwrap()
            .wait(posted.release, Duration::from_secs(5)));
        let original = Arc::new(s.lock_state().gpu12.ready().unwrap());
        // SAFETY: the completed slot stays leased through every read.
        let target = unsafe {
            HalfFloatTarget::new(
                original.texture.texture.clone(),
                original.size,
                original.queue.gpu.generation,
                original.clone(),
            )
        }
        .unwrap();
        assert!(lock(target.slot.sdr.as_ref().unwrap()).is_none());
        let held = target.slot.clone();
        assert!(!target.idle());
        drop(held);
        assert!(target.idle());
        // SAFETY: the slot stays in RENDER_TARGET between reads on the renderer queue.
        let mapped = |value| unsafe { target.sdr(value) }.unwrap();
        let first = mapped(1);
        let again = mapped(1);
        assert_eq!(again.ready_value, first.ready_value);
        assert_eq!(
            read_handle(&r, first, DXGI_FORMAT_B8G8R8A8_UNORM, 4),
            [0, 188, 255, 128]
        );
        assert!(target.idle());
        let next = mapped(2);
        assert_eq!(next.resource, again.resource);
        assert!(next.ready_value > again.ready_value);
        assert_eq!(
            readback(&r, &original, DXGI_FORMAT_R16G16B16A16_FLOAT, 8),
            texels
        );
        assert!(target.idle());
    }

    #[test]
    fn hdr_uses_the_original_and_sdr_allocates_and_maps_only_on_demand() {
        let r = renderer();
        let s = surface("tests:d3d12-lazy-sdr");
        s.set_format(SurfaceFormat::Rgba16Float);
        let release = s.release_fence().unwrap();
        let texels = [
            halves(&[f32_to_half(2.0), 0, 0, f32_to_half(1.0)]),
            halves(&[0, f32_to_half(2.0), 0, f32_to_half(1.0)]),
        ];
        let sources = texels
            .each_ref()
            .map(|p| texture(&r, DXGI_FORMAT_R16G16B16A16_FLOAT, 1, p));
        let present = |i: usize| {
            let p = unsafe {
                s.present_d3d12(sources[i].as_raw(), D3D12_RESOURCE_STATE_COMMON.0, None)
            }
            .unwrap();
            assert!(release.wait(p.release, Duration::from_secs(5)));
        };
        let raw = || s.lock_state().gpu12.for_tick(None).unwrap();
        for i in [0, 1, 0] {
            present(i);
            assert_eq!(
                readback(&r, &raw(), DXGI_FORMAT_R16G16B16A16_FLOAT, 8),
                texels[i]
            );
        }
        {
            let state = s.lock_state();
            assert_eq!(state.gpu12.slots.len(), 2);
            assert!(state
                .gpu12
                .slots
                .iter()
                .all(|s| lock(s.texture.sdr.as_ref().unwrap()).is_none()));
        }
        // An SDR and an HDR window can consume the very same frame, in either order.
        for i in [1, 0, 0, 1] {
            present(i);
            let hdr = raw();
            let sdr = raw().for_atlas().unwrap();
            let pixel = [[0, 0, 255, 255], [0, 255, 0, 255]][i];
            assert_eq!(shown(&r, &sdr), [pixel]);
            assert_eq!(
                readback(&r, &hdr, DXGI_FORMAT_R16G16B16A16_FLOAT, 8),
                texels[i]
            );
            let again = raw().for_atlas().unwrap();
            assert_eq!(again.value, sdr.value);
            assert_eq!(again.handle().resource, sdr.handle().resource);
        }
    }

    #[test]
    fn a_burst_slot_retires_after_its_copy_fence_and_last_reader() {
        let r = renderer();
        let s = surface("tests:d3d12-retire-burst");
        let release = s.release_fence().unwrap();
        let source = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[1, 2, 3, 255]);
        let producer: ID3D12Fence =
            unsafe { r.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let present = |wait| {
            unsafe { s.present_d3d12(source.as_raw(), D3D12_RESOURCE_STATE_COMMON.0, wait) }
                .unwrap()
        };
        let first = present(None);
        assert!(release.wait(first.release, Duration::from_secs(5)));
        let last_reader = s.lock_state().gpu12.for_tick(None).unwrap();
        let gate = Some((producer.as_raw(), 1));
        present(gate);
        let last = present(gate);
        {
            let mut state = s.lock_state();
            assert_eq!(state.gpu12.for_tick(None).unwrap().frame, first.frame);
            assert_eq!(state.gpu12.slots.len(), 3);
        }
        unsafe { producer.Signal(1) }.unwrap();
        assert!(release.wait(last.release, Duration::from_secs(5)));
        assert_eq!(
            s.lock_state().gpu12.for_tick(None).unwrap().frame,
            last.frame
        );
        assert_eq!(shown(&r, &last_reader), [[1, 2, 3, 255]]);
        drop(last_reader);
        let mut state = s.lock_state();
        assert_eq!(state.gpu12.for_tick(None).unwrap().frame, last.frame);
        assert_eq!(state.gpu12.slots.len(), 2, "retire on an idle tick");
    }

    #[test]
    fn clearing_retires_all_slots_after_the_grace_period_and_copy_fence() {
        let r = renderer();
        let s = surface("tests:d3d12-cleared-slots");
        let release = s.release_fence().unwrap();
        let source = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[1, 2, 3, 255]);
        let producer: ID3D12Fence =
            unsafe { r.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let present = |wait| unsafe {
            s.present_d3d12(source.as_raw(), D3D12_RESOURCE_STATE_COMMON.0, wait)
                .unwrap()
        };
        let first = present(None);
        assert!(release.wait(first.release, Duration::from_secs(5)));
        s.clear();
        let at = s.lock_state().trim_cleared_at.unwrap();
        let resumed = present(None);
        assert!(release.wait(resumed.release, Duration::from_secs(5)));
        {
            let mut state = s.lock_state();
            state.trim_slots(at);
            assert!(state.trim_cleared_at.is_none());
            assert_eq!(state.gpu12.ready().unwrap().frame, resumed.frame);
        }
        let last_reader = s.lock_state().gpu12.ready().unwrap();
        let queued = present(Some((producer.as_raw(), 1)));
        s.clear();
        let mut state = s.lock_state();
        let at = state.trim_cleared_at.unwrap();
        state.trim_slots(at - Duration::from_millis(1));
        assert!(state.gpu12.ready().is_none());
        assert_eq!(state.gpu12.slots.len(), 2);
        state.trim_slots(at);
        assert_eq!(state.gpu12.slots.len(), 2);
        drop(state);
        unsafe { producer.Signal(1) }.unwrap();
        assert!(release.wait(queued.release, Duration::from_secs(5)));
        let mut state = s.lock_state();
        state.trim_slots(at);
        assert_eq!(state.gpu12.slots.len(), 1);
        drop(last_reader);
        state.trim_slots(at);
        assert!(state.gpu12.slots.is_empty());
        assert!(state.trim_cleared_at.is_none());
        drop(state);
        assert!(present(None).release > queued.release);
    }

    #[test]
    fn a_new_producer_size_retires_the_previous_size_after_present_and_readback() {
        let r = renderer();
        let s = surface("tests:d3d12-retire-size");
        let release = s.release_fence().unwrap();
        let old = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 2, &[13; 8]);
        let new = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[31; 4]);
        let present = |source: &ID3D12Resource, wait| {
            unsafe { s.present_d3d12(source.as_raw(), D3D12_RESOURCE_STATE_COMMON.0, wait) }
                .unwrap()
        };
        let first = present(&old, None);
        assert!(release.wait(first.release, Duration::from_secs(5)));
        let latched = s.lock_state().latch_d3d12(0, None).unwrap();
        let old_slot = Arc::downgrade(&latched.texture);
        let producer: ID3D12Fence =
            unsafe { r.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let small = present(&new, Some((producer.as_raw(), 1)));
        let ready = s.lock_state().gpu12.for_tick(None).unwrap();
        assert_eq!(ready.frame(), (latched.seq, first.frame, (2, 1)));
        drop(ready);
        unsafe { producer.Signal(1) }.unwrap();
        assert!(release.wait(small.release, Duration::from_secs(5)));
        let old_display = s.lock_state().gpu12.for_tick(Some(latched)).unwrap();
        assert_eq!(shown(&r, &old_display), [[13; 4]; 2]);
        let current = s.lock_state().gpu12.for_tick(None).unwrap();
        assert_eq!(current.size, (1, 1));
        assert_eq!(shown(&r, &current), [[31; 4]]);
        assert!(old_slot.upgrade().is_some());
        drop(old_display);
        let mut state = s.lock_state();
        state.gpu12.for_tick(None);
        assert!(old_slot.upgrade().is_none());
        assert!(state.gpu12.slots.iter().all(|s| s.size == (1, 1)));
    }

    #[test]
    fn a_half_float_resource_shows_every_srgb_code_unchanged_and_clamps_above_one() {
        let r = renderer();
        let s = surface("tests:d3d12-rgba16f");
        s.set_format(SurfaceFormat::Rgba16Float);
        let h = f32_to_half;
        let mut texels = ramp();
        texels.extend([h(8.0), h(1.5), h(-0.25), h(2.0)]);
        let source = texture(&r, DXGI_FORMAT_R16G16B16A16_FLOAT, 257, &halves(&texels));
        unsafe { s.present_d3d12(source.as_raw(), D3D12_RESOURCE_STATE_COMMON.0, None) }.unwrap();
        let ready = s.lock_state().gpu12.ready().unwrap();
        let ready = ready.for_atlas().unwrap();
        let pixels = shown(&r, &ready);
        for (code, px) in pixels[..256].iter().enumerate() {
            assert_eq!(px, &[code as u8; 4], "code {code}");
        }
        assert_eq!(pixels[256], [0, 255, 255, 255]);
        let again = s.lock_state().gpu12.ready().unwrap().for_atlas().unwrap();
        assert_eq!(again.value, ready.value, "a frame is mapped once");
    }

    #[test]
    fn a_fence_that_never_arrives_stalls_only_its_own_surface() {
        let r = renderer();
        let stalled = surface("tests:d3d12-stalled");
        let other = surface("tests:d3d12-other");
        let state = D3D12_RESOURCE_STATE_COMMON.0;
        let never: ID3D12Fence = unsafe { r.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let a = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[1, 2, 3, 255]);
        unsafe { stalled.present_d3d12(a.as_raw(), state, Some((never.as_raw(), 1))) }.unwrap();
        let b = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[4, 5, 6, 255]);
        let presented = unsafe { other.present_d3d12(b.as_raw(), state, None) }.unwrap();
        assert!(other
            .release_fence()
            .unwrap()
            .wait(presented.release, Duration::from_secs(5)));
        assert!(!stalled.lock_state().gpu12.ready().unwrap().done());
        unsafe { never.Signal(1) }.unwrap();
    }

    #[test]
    fn every_slot_queued_then_finished_takes_the_next_present() {
        let r = renderer();
        let s = surface("tests:d3d12-reclaim");
        let state = D3D12_RESOURCE_STATE_COMMON.0;
        let source = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[1, 2, 3, 255]);
        let producer: ID3D12Fence =
            unsafe { r.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let mut last = 0;
        for _ in 0..MAX_SLOTS {
            last = unsafe { s.present_d3d12(source.as_raw(), state, Some((producer.as_raw(), 1))) }
                .unwrap()
                .release;
        }
        unsafe { producer.Signal(1) }.unwrap();
        assert!(s
            .release_fence()
            .unwrap()
            .wait(last, Duration::from_secs(5)));
        assert!(unsafe { s.present_d3d12(source.as_raw(), state, None) }.is_ok());
    }

    #[test]
    fn while_newer_frames_copy_the_newest_copied_one_is_kept_and_ready() {
        let r = renderer();
        let s = surface("tests:d3d12-newest-copied");
        let state = D3D12_RESOURCE_STATE_COMMON.0;
        let a = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[1, 2, 3, 255]);
        let b = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[4, 5, 6, 255]);
        let release = s.release_fence().unwrap();
        let first = unsafe { s.present_d3d12(a.as_raw(), state, None) }.unwrap();
        assert!(release.wait(first.release, Duration::from_secs(5)));
        let producer: ID3D12Fence =
            unsafe { r.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let behind = || unsafe { s.present_d3d12(b.as_raw(), state, Some((producer.as_raw(), 1))) };
        let mut last = first;
        for _ in 1..MAX_SLOTS {
            last = behind().unwrap();
        }
        let ready = s.lock_state().gpu12.ready().unwrap();
        assert!(ready.done());
        assert_eq!(ready.frame().1, first.frame);
        assert_eq!(shown(&r, &ready), [[1, 2, 3, 255]]);
        assert_eq!(
            behind(),
            Err(SurfaceError::Busy),
            "the copied frame keeps its slot"
        );
        unsafe { producer.Signal(1) }.unwrap();
        assert!(release.wait(last.release, Duration::from_secs(5)));
        let ready = s.lock_state().gpu12.ready().unwrap();
        assert_eq!(ready.frame().1, last.frame);
        assert_eq!(shown(&r, &ready), [[4, 5, 6, 255]]);
    }

    #[test]
    fn a_resource_of_the_other_format_is_refused() {
        let r = renderer();
        let half = surface("tests:d3d12-mismatch-half");
        half.set_format(SurfaceFormat::Rgba16Float);
        let bgra = texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &[1, 2, 3, 4]);
        let state = D3D12_RESOURCE_STATE_COMMON.0;
        assert_eq!(
            unsafe { half.present_d3d12(bgra.as_raw(), state, None) },
            Err(SurfaceError::FormatMismatch {
                surface: SurfaceFormat::Rgba16Float,
                frame: SurfaceFormat::Bgra8
            })
        );
        let float = texture(&r, DXGI_FORMAT_R16G16B16A16_FLOAT, 1, &[0; 8]);
        let plain = surface("tests:d3d12-mismatch-bgra");
        assert!(matches!(
            unsafe { plain.present_d3d12(float.as_raw(), state, None) },
            Err(SurfaceError::FormatMismatch { .. })
        ));
        assert_eq!(half.stats().presented + plain.stats().presented, 0);
    }

    #[test]
    fn one_present_per_refresh_keeps_its_slot_through_a_late_ui_callback() {
        let r = renderer();
        let s = surface("tests:d3d12-late-tick");
        let pixels = [[10, 20, 30, 255], [60, 80, 90, 255]];
        let sources = pixels.map(|color| texture(&r, DXGI_FORMAT_B8G8R8A8_UNORM, 1, &color));
        let release = s.release_fence().unwrap();
        let mut n = 0;
        let mut present = || {
            let source = &sources[n % sources.len()];
            n += 1;
            let accepted =
                unsafe { s.present_d3d12(source.as_raw(), D3D12_RESOURCE_STATE_COMMON.0, None) }
                    .unwrap();
            assert!(release.wait(accepted.release, Duration::from_secs(5)));
            accepted.frame
        };
        let mut next = present();
        let mut seen = 0;
        for refresh in 1..=46 {
            let expected = next;
            let latched = s.lock_state().latch_d3d12(seen, None);
            if refresh % 15 == 0 {
                next = present();
            }
            let sampled = s.lock_state().gpu12.for_tick(latched).unwrap();
            assert_eq!(sampled.frame, expected, "refresh {refresh}");
            assert_eq!(shown(&r, &sampled), [pixels[(refresh - 1) % 2]]);
            seen = sampled.seq;
            drop(sampled);
            if refresh % 15 != 0 {
                next = present();
            }
        }
        let withdrawn = s.lock_state().latch_d3d12(seen, None).unwrap();
        s.clear();
        let after_clear = present();
        assert_eq!(
            s.lock_state()
                .gpu12
                .for_tick(Some(withdrawn))
                .unwrap()
                .frame,
            after_clear
        );
    }
}
