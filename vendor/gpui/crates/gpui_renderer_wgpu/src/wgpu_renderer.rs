mod backdrop;
mod final_color;
mod hdr;
mod output;
#[cfg(test)]
mod reference;
mod reload;
mod shader_bindings;
mod vn_effect;
mod vn_layer;

use self::shader_bindings as slot;
use crate::{CompositorGpuHint, DeviceErrorState, WgpuAtlas, WgpuContext};
use anyhow::{Context as _, Result};
use bytemuck::{Pod, Zeroable};
use gpui::support::collections::FxHashMap;
use gpui::{
    AtlasTextureId, DevicePixels, GpuSpecs, HdrOutput, PrimitiveBatch, Scene, Size, SurfaceBounds,
    VnBatch, get_gamma_correction_ratios,
};
#[cfg(test)]
use gpui::{Bounds, ScaledPixels};
use log::warn;
#[cfg(not(target_family = "wasm"))]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

const MAX_INSTANCE_BUFFER_SIZE: u64 = 256 * 1024 * 1024;

const INSTANCE_TEXTURE_TEXEL_SIZE: u64 = 16;

fn least_common_multiple(left: u64, right: u64) -> u64 {
    let mut first = left;
    let mut second = right;
    while second != 0 {
        let remainder = first % second;
        first = second;
        second = remainder;
    }
    left / first * right
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlobalParams {
    viewport_size: [f32; 2],
    premultiplied_alpha: u32,
    /// vue-native fork: where the frame's path tiles, curves and paints start,
    /// in words of the instance data; see `write_path_tiles`.
    path_tile_base: u32,
    path_curve_base: u32,
    path_paint_base: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GammaParams {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
    is_bgr: u32,
    _pad: u32,
}

gpui::assert_renderer_globals_layout!(WgpuGlobals, GlobalParams);
gpui::assert_renderer_globals_layout!(GammaParams, GammaParams);

pub struct WgpuSurfaceConfig {
    pub size: Size<DevicePixels>,
    pub transparent: bool,
    /// Preferred presentation mode. When `Some`, the renderer will use this
    /// mode if supported by the surface, falling back to `Fifo`.
    /// When `None`, defaults to `Fifo` (VSync).
    ///
    /// Mobile platforms may prefer `Mailbox` (triple-buffering) to avoid
    /// blocking in `get_current_texture()` during lifecycle transitions.
    pub preferred_present_mode: Option<wgpu::PresentMode>,
}

struct PipelineShader<'a> {
    vertex: wgpu::ShaderSource<'a>,
    fragment: Option<wgpu::ShaderSource<'a>>,
}

impl<'a> PipelineShader<'a> {
    fn new(vertex: &'a str, fragment: &'a str) -> Self {
        Self {
            vertex: wgpu::ShaderSource::Wgsl(vertex.into()),
            fragment: (!std::ptr::eq(vertex, fragment))
                .then(|| wgpu::ShaderSource::Wgsl(fragment.into())),
        }
    }

    fn from_set(set: &'a gpui::RenderShaderSet, texture: bool, name: &str) -> Self {
        let stage = |suffix| {
            set.wgsl(texture, &format!("{name}_{suffix}"))
                .expect("validated WGSL stage")
        };
        Self::new(stage("vertex"), stage("fragment"))
    }

    fn modules(
        self,
        device: &wgpu::Device,
        label: &str,
    ) -> (wgpu::ShaderModule, wgpu::ShaderModule) {
        let module = |source| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source,
            })
        };
        let vertex = module(self.vertex);
        let fragment = self.fragment.map(module).unwrap_or_else(|| vertex.clone());
        (vertex, fragment)
    }
}

struct WgpuPipelines {
    quads: wgpu::RenderPipeline,
    shadows: wgpu::RenderPipeline,
    path_tiles: wgpu::RenderPipeline,
    underlines: wgpu::RenderPipeline,
    mono_sprites: wgpu::RenderPipeline,
    subpixel_sprites: Option<wgpu::RenderPipeline>,
    poly_sprites: wgpu::RenderPipeline,
    #[allow(dead_code)]
    surfaces: wgpu::RenderPipeline,
}

/// One frame allocation of instance data, ready to bind.
struct InstanceBinding {
    bind_group: wgpu::BindGroup,
    /// Index of the allocation's first instance within the bound data. Always
    /// zero on the storage-buffer path, where the binding offset already
    /// positions the array; on the texture path the shader indexes the
    /// shared instance texture absolutely, so draws must offset their
    /// instance (or vertex) ranges by this value.
    first_instance: u32,
}

/// vue-native fork: all of the frame's path data in one allocation, so that
/// both transports find it from the word offsets in `GlobalParams`.
struct PathTileBinding {
    bind_group: wgpu::BindGroup,
    /// The first tile of each of `Scene::paths`, and one past the last.
    tile_starts: Vec<u32>,
    tile_base: u32,
    curve_base: u32,
    paint_base: u32,
}

impl PathTileBinding {
    fn tile_range(&self, paths: Range<usize>) -> Range<u32> {
        self.tile_starts[paths.start]..self.tile_starts[paths.end]
    }
}

struct InstanceBindings {
    quads: InstanceBinding,
    shadows: InstanceBinding,
    path_tiles: PathTileBinding,
    backdrop_blur_rects: InstanceBinding,
    effect_quads: InstanceBinding,
    effect_colors: Option<InstanceBinding>,
    underlines: InstanceBinding,
    monochrome_sprites: InstanceBinding,
    subpixel_sprites: InstanceBinding,
    polychrome_sprites: InstanceBinding,
    /// vue-native fork: `Scene::vn_underlays`, only in a frame where one has a picture.
    vn_underlays: Option<InstanceBinding>,
}

/// What every group of one frame draws from.
struct GroupDraw<'a> {
    queries: std::cell::RefCell<Option<&'a mut (dyn FrameQueries + 'static)>>,
    scene: &'a Scene,
    instances: &'a InstanceBindings,
    layers: Option<&'a InstanceBinding>,
    effects: &'a vn_effect::VnEffectFrame,
}

impl GroupDraw<'_> {
    fn begin_pass<'encoder>(
        &self,
        encoder: &'encoder mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        clear: Option<wgpu::Color>,
        label: &'static str,
    ) -> wgpu::RenderPass<'encoder> {
        let mut queries = self.queries.borrow_mut();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            timestamp_writes: queries.as_deref_mut().and_then(|q| q.timestamp_writes()),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        if let Some(queries) = queries.as_deref_mut() {
            queries.pass_began(&mut pass);
        }
        pass
    }

    fn end_pass(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(queries) = self.queries.borrow_mut().as_deref_mut() {
            queries.pass_ending(pass);
        }
    }
}

#[derive(Clone)]
struct WgpuBindGroupLayouts {
    globals: wgpu::BindGroupLayout,
    instances: wgpu::BindGroupLayout,
    texture: wgpu::BindGroupLayout,
    surfaces: wgpu::BindGroupLayout,
}

// Pipeline layout slices use the group number as the array index.
const _: () = {
    assert!(slot::GROUP_GLOBALS == 0);
    assert!(slot::GROUP_INSTANCES == slot::GROUP_GLOBALS + 1);
    assert!(slot::GROUP_TEXTURES == slot::GROUP_INSTANCES + 1);
    assert!(slot::GROUP_MASK == slot::GROUP_TEXTURES + 1);
};

/// Shared GPU context reference, used to coordinate device recovery across multiple windows.
pub type GpuContext = Rc<RefCell<Option<WgpuContext>>>;

enum InstanceData {
    Storage(wgpu::Buffer),
    // Used when storage buffers are unavailable. A uint texture keeps the records available to
    // both shader stages while preserving integer and floating-point bit patterns exactly.
    Texture {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        width: u32,
        height: u32,
    },
}

/// GPU resources that must be dropped together during device recovery.
struct WgpuResources {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pipelines: WgpuPipelines,
    bind_group_layouts: WgpuBindGroupLayouts,
    atlas_sampler: wgpu::Sampler,
    atlas_texture_bind_groups: FxHashMap<AtlasTextureId, CachedTextureBindGroup>,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    instance_data: InstanceData,
    backdrop: backdrop::BackdropState,
    vn_layers: vn_layer::VnLayerState,
}

struct CachedTextureBindGroup {
    texture_generation: u64,
    bind_group: wgpu::BindGroup,
}

impl WgpuResources {
    fn invalidate_intermediate_textures(&mut self) {
        self.backdrop.invalidate_targets();
        self.vn_layers.invalidate_targets();
    }
}

struct WgpuRendererCore {
    shaders: gpui::RenderShaders,
    #[cfg(target_family = "wasm")]
    pending_reload: Option<reload::Pending>,
    alpha_mode: wgpu::CompositeAlphaMode,
    resources: WgpuResources,
    atlas: Arc<WgpuAtlas>,
    gamma_offset: u64,
    instance_data_capacity: u64,
    max_instance_data_size: u64,
    instance_data_alignment: u64,
    uses_texture_instance_data: bool,
    rendering_params: RenderingParameters,
    is_bgr: bool,
    dual_source_blending: bool,
    adapter_info: wgpu::AdapterInfo,
    target_format: wgpu::TextureFormat,
    sdr_format: wgpu::TextureFormat,
    hdr: Option<Box<hdr::HdrState>>,
    final_color: Option<Box<final_color::State>>,
    /// vue-native fork: [`WgpuRenderer::vn_set_live_headroom`].
    live_headroom: Option<f32>,
    max_texture_size: u32,
}

/// GPU resources of a windowed renderer. A surface is only ever configured against the
/// device that owns `core`, so it cannot outlive it: there is no surface-only state.
enum RendererState {
    /// Frames can be drawn.
    Ready {
        surface: wgpu::Surface<'static>,
        core: WgpuRendererCore,
    },
    /// The native surface is gone (Android `TerminateWindow`, browser context loss) but
    /// the device, pipelines, and atlas remain so `replace_surface` can resume without
    /// re-uploading cached textures.
    Unconfigured { core: WgpuRendererCore },
    /// Released by `destroy`, or dropped for a device recovery that has not succeeded yet.
    Released,
}

pub struct WgpuRenderer {
    /// Shared GPU context for device recovery coordination (unused on WASM).
    #[allow(dead_code)]
    context: Option<GpuContext>,
    /// Compositor GPU hint for adapter selection (unused on WASM).
    #[allow(dead_code)]
    compositor_gpu: Option<CompositorGpuHint>,
    state: RendererState,
    surface_config: wgpu::SurfaceConfiguration,
    atlas: Arc<WgpuAtlas>,
    transparent_alpha_mode: wgpu::CompositeAlphaMode,
    opaque_alpha_mode: wgpu::CompositeAlphaMode,
    /// Whether the window clears to transparent or opaque black.
    transparent: bool,
    max_texture_size: u32,
    is_bgr: bool,
    failed_frame_count: u32,
    device_errors: Arc<DeviceErrorState>,
    observed_error_generation: u64,
    last_surface_error: Option<String>,
    needs_redraw: bool,
    sdr_format: wgpu::TextureFormat,
    /// The surface takes half float in extended linear sRGB.
    hdr_capable: bool,
    hdr: Option<HdrOutput>,
    live_headroom: Option<f32>,
}

impl WgpuRenderer {
    fn core(&self) -> Option<&WgpuRendererCore> {
        match &self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    fn core_mut(&mut self) -> Option<&mut WgpuRendererCore> {
        match &mut self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    /// Creates a new WgpuRenderer from raw window handles.
    ///
    /// The `gpu_context` is a shared reference that coordinates GPU context across
    /// multiple windows. The first window to create a renderer will initialize the
    /// context; subsequent windows will share it.
    ///
    /// # Safety
    /// The caller must ensure that the window handle remains valid for the lifetime
    /// of the returned renderer.
    #[cfg(not(target_family = "wasm"))]
    pub fn new<W>(
        gpu_context: GpuContext,
        window: &W,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
    ) -> anyhow::Result<Self>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            // Fall back to the display handle already provided via InstanceDescriptor::display.
            raw_display_handle: None,
            raw_window_handle: window_handle.as_raw(),
        };

        // Use the existing context's instance if available, otherwise create a new one.
        // The surface must be created with the same instance that will be used for
        // adapter selection, otherwise wgpu will panic.
        let instance = gpu_context
            .borrow()
            .as_ref()
            .map(|ctx| ctx.instance.clone())
            .unwrap_or_else(|| WgpuContext::instance(Some(Box::new(window.clone()))));

        // Safety: The caller guarantees that the window handle is valid for the
        // lifetime of this renderer. In practice, the RawWindow struct is created
        // from the native window handles and the surface is dropped before the window.
        let surface = unsafe {
            instance
                .create_surface_unsafe(target)
                .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?
        };

        let mut ctx_ref = gpu_context.borrow_mut();
        let surface_configured = ctx_ref.is_none();
        let context = match ctx_ref.as_mut() {
            Some(context) => {
                context.check_compatible_with_surface(&surface)?;
                context
            }
            None => ctx_ref.insert(WgpuContext::new(
                instance,
                &surface,
                &config,
                compositor_gpu,
            )?),
        };

        let atlas = Arc::new(WgpuAtlas::from_context(context));

        Self::new_internal(
            Some(Rc::clone(&gpu_context)),
            context,
            surface,
            config,
            surface_configured,
            compositor_gpu,
            atlas,
        )
    }

    #[cfg(target_family = "wasm")]
    pub fn new_from_canvas(
        context: &WgpuContext,
        canvas: &web_sys::HtmlCanvasElement,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let surface = context
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?;
        Self::new_from_surface(context, surface, config)
    }

    #[cfg(target_family = "wasm")]
    #[allow(clippy::arc_with_non_send_sync)]
    pub fn new_from_surface(
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let atlas = Arc::new(WgpuAtlas::from_context(context));
        Self::new_internal(None, context, surface, config, false, None, atlas)
    }

    /// Returns the surface configuration for `config`, along with the transparent and
    /// opaque alpha modes that the surface supports.
    pub(crate) fn surface_configuration(
        surface: &wgpu::Surface<'_>,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        config: &WgpuSurfaceConfig,
    ) -> anyhow::Result<(
        wgpu::SurfaceConfiguration,
        wgpu::CompositeAlphaMode,
        wgpu::CompositeAlphaMode,
    )> {
        let surface_caps = surface.get_capabilities(adapter);
        let preferred_formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ];
        let surface_format = preferred_formats
            .iter()
            .find(|f| surface_caps.formats.contains(f))
            .copied()
            .or_else(|| {
                surface_caps
                    .formats
                    .iter()
                    .find(|format| !format.has_srgb_suffix())
                    .copied()
            })
            .or_else(|| surface_caps.formats.first().copied())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Surface reports no supported texture formats for adapter {:?}",
                    adapter.get_info().name
                )
            })?;

        let pick_alpha_mode =
            |preferences: &[wgpu::CompositeAlphaMode]| -> anyhow::Result<wgpu::CompositeAlphaMode> {
                preferences
                    .iter()
                    .find(|p| surface_caps.alpha_modes.contains(p))
                    .copied()
                    .or_else(|| surface_caps.alpha_modes.first().copied())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Surface reports no supported alpha modes for adapter {:?}",
                            adapter.get_info().name
                        )
                    })
            };

        let transparent_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let opaque_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::Opaque,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let alpha_mode = if config.transparent {
            transparent_alpha_mode
        } else {
            opaque_alpha_mode
        };

        let max_texture_size = device.limits().max_texture_dimension_2d;

        let requested_width = config.size.width.0 as u32;
        let requested_height = config.size.height.0 as u32;
        let clamped_width = requested_width.min(max_texture_size);
        let clamped_height = requested_height.min(max_texture_size);

        if clamped_width != requested_width || clamped_height != requested_height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                requested_width, requested_height, max_texture_size, clamped_width, clamped_height
            );
        }

        // A copy source lets a backdrop blur snapshot the frame in place. GL
        // surfaces cannot be one; those frames render through an intermediate.
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | (surface_caps.usages & wgpu::TextureUsages::COPY_SRC);
        let surface_config = wgpu::SurfaceConfiguration {
            usage,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: clamped_width.max(1),
            height: clamped_height.max(1),
            present_mode: config
                .preferred_present_mode
                .filter(|mode| surface_caps.present_modes.contains(mode))
                .unwrap_or(wgpu::PresentMode::Fifo),
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };

        Ok((surface_config, transparent_alpha_mode, opaque_alpha_mode))
    }

    fn new_internal(
        gpu_context: Option<GpuContext>,
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
        surface_configured: bool,
        compositor_gpu: Option<CompositorGpuHint>,
        atlas: Arc<WgpuAtlas>,
    ) -> anyhow::Result<Self> {
        let (surface_config, transparent_alpha_mode, opaque_alpha_mode) =
            Self::surface_configuration(&surface, &context.adapter, &context.device, &config)?;
        // Adapter selection configures the surface with this same configuration when it
        // creates the context, so only configure it here when that did not happen.
        if !surface_configured {
            surface.configure(&context.device, &surface_config);
        }

        let surface_format = surface_config.format;
        let alpha_mode = surface_config.alpha_mode;
        let max_texture_size = context.device.limits().max_texture_dimension_2d;
        let hdr_capable = surface
            .get_capabilities(&context.adapter)
            .color_spaces(hdr::HDR_FORMAT)
            .contains(wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR);
        let core = WgpuRendererCore::new(
            context,
            atlas.clone(),
            surface_format,
            alpha_mode,
            context.uses_texture_instance_data(),
        );

        Ok(Self {
            context: gpu_context,
            compositor_gpu,
            state: RendererState::Ready { surface, core },
            surface_config,
            atlas,
            transparent_alpha_mode,
            opaque_alpha_mode,
            transparent: config.transparent,
            max_texture_size,
            is_bgr: false,
            failed_frame_count: 0,
            device_errors: Arc::clone(context.errors()),
            observed_error_generation: 0,
            last_surface_error: None,
            needs_redraw: false,
            sdr_format: surface_format,
            hdr_capable,
            hdr: None,
            live_headroom: None,
        })
    }

    /// vue-native fork: while the output is HDR, no channel is shown brighter than `headroom`, in
    /// units of SDR white: the display's current headroom. `None` bounds it by the headroom the
    /// output asked for (`HdrOutput::content_headroom`).
    pub fn vn_set_live_headroom(&mut self, headroom: Option<f32>) {
        self.live_headroom = headroom;
        if let Some(core) = self.core_mut() {
            core.live_headroom = headroom;
        }
    }

    /// Outputs half float in extended linear sRGB while `output` is set, when
    /// the surface can take it; `false` when it cannot.
    pub fn set_hdr_output(&mut self, output: Option<HdrOutput>) -> bool {
        if output.is_some() && !self.hdr_capable {
            return false;
        }
        let switch = output.is_some() != self.hdr.is_some();
        let alpha_mode = self.surface_config.alpha_mode;
        if let Some(core) = self.core_mut()
            && !core.set_hdr_output(output, alpha_mode)
        {
            return false;
        }
        self.hdr = output;
        if switch {
            let (format, color_space) = match output {
                Some(_) => (hdr::HDR_FORMAT, wgpu::SurfaceColorSpace::ExtendedSrgbLinear),
                None => (self.sdr_format, wgpu::SurfaceColorSpace::Auto),
            };
            self.surface_config.format = format;
            self.surface_config.color_space = color_space;
            if let RendererState::Ready { surface, core } = &mut self.state {
                core.resources.invalidate_intermediate_textures();
                surface.configure(&core.resources.device, &self.surface_config);
            }
        }
        true
    }
}

impl WgpuRendererCore {
    fn create_bind_group_layouts(
        device: &wgpu::Device,
        uses_texture_instance_data: bool,
    ) -> WgpuBindGroupLayouts {
        let globals =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("globals_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: slot::FRAME_GLOBALS,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GlobalParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: slot::FRAME_GAMMA,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GammaParams>() as u64
                            ),
                        },
                        count: None,
                    },
                ],
            });

        let instance_data_entry = wgpu::BindGroupLayoutEntry {
            binding: slot::INSTANCE_DATA,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: if uses_texture_instance_data {
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                }
            } else {
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                }
            },
            count: None,
        };

        let instances = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("instances_layout"),
            entries: &[instance_data_entry],
        });

        let texture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: slot::TEXTURE_SOURCE,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: slot::TEXTURE_SAMPLER,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let surfaces = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surfaces_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: slot::INSTANCE_DATA,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<SurfaceBounds>() as u64
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: slot::INSTANCE_Y_TEXTURE,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: slot::INSTANCE_CB_CR_TEXTURE,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: slot::INSTANCE_SAMPLER,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        WgpuBindGroupLayouts {
            globals,
            instances,
            texture,
            surfaces,
        }
    }

    fn create_instance_texture(
        device: &wgpu::Device,
        requested_capacity: u64,
        max_texture_dimension: u32,
    ) -> (InstanceData, u64) {
        let texel_count = requested_capacity.div_ceil(INSTANCE_TEXTURE_TEXEL_SIZE);
        let width = texel_count.min(u64::from(max_texture_dimension)).max(1) as u32;
        let height = texel_count
            .div_ceil(u64::from(width))
            .min(u64::from(max_texture_dimension))
            .max(1) as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("instance_texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let capacity = u64::from(width) * u64::from(height) * INSTANCE_TEXTURE_TEXEL_SIZE;
        (
            InstanceData::Texture {
                texture,
                view,
                width,
                height,
            },
            capacity,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_pipeline(
        device: &wgpu::Device,
        name: &str,
        (vs_entry, vertex): (&str, &wgpu::ShaderModule),
        (fs_entry, fragment): (&str, &wgpu::ShaderModule),
        globals_layout: &wgpu::BindGroupLayout,
        data_layout: &wgpu::BindGroupLayout,
        texture_layout: Option<&wgpu::BindGroupLayout>,
        color_targets: &[Option<wgpu::ColorTargetState>],
    ) -> wgpu::RenderPipeline {
        let mut bind_group_layouts = vec![Some(globals_layout), Some(data_layout)];
        bind_group_layouts.extend(texture_layout.map(Some));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(&format!("{name}_layout")),
            bind_group_layouts: &bind_group_layouts,
            immediate_size: 0,
        });

        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(name),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: vertex,
                entry_point: Some(vs_entry),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: fragment,
                entry_point: Some(fs_entry),
                targets: color_targets,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        })
    }

    #[cfg(not(target_family = "wasm"))]
    fn prepare_wgsl(
        shaders: &mut [(&str, PipelineShader<'_>)],
        features: wgpu::Features,
        flags: wgpu::DownlevelFlags,
    ) {
        use wgpu::naga::{front::wgsl, valid::ValidationFlags};
        use wgpu::wgc::device::{create_validator, features_to_naga_capabilities};

        let mut options = wgsl::Options::new();
        options.capabilities = features_to_naga_capabilities(features, flags);
        let mut parser = wgsl::Frontend::new_with_options(options);
        let mut validator = create_validator(features, flags, ValidationFlags::all());
        for source in shaders.iter_mut().flat_map(|(_, shader)| {
            std::iter::once(&mut shader.vertex).chain(shader.fragment.as_mut())
        }) {
            // Leave invalid WGSL intact so wgpu reports the original source and spans.
            if let wgpu::ShaderSource::Wgsl(code) = source
                && let Ok(module) = parser.parse(code)
                && validator.validate(&module).is_ok()
            {
                *source = wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module));
            }
        }
    }

    fn create_pipelines(
        device: &wgpu::Device,
        shaders: &gpui::RenderShaders,
        layouts: &WgpuBindGroupLayouts,
        surface_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        dual_source_blending: bool,
        uses_texture_instance_data: bool,
    ) -> WgpuPipelines {
        // Diagnostic guard: verify the device actually has
        // DUAL_SOURCE_BLENDING. We have a crash report (ZED-5G1) where a
        // feature mismatch caused a wgpu-hal abort, but we haven't
        // identified the code path that produces the mismatch. This
        // guard prevents the crash and logs more evidence.
        // Remove this check once:
        // a) We find and fix the root cause, or
        // b) There are no reports of this warning appearing for some time.
        let device_has_feature = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
        if dual_source_blending && !device_has_feature {
            log::error!(
                "BUG: dual_source_blending flag is true but device does not \
                 have DUAL_SOURCE_BLENDING enabled (device features: {:?}). \
                 Falling back to mono text rendering. Please report this at \
                 https://github.com/zed-industries/zed/issues",
                device.features(),
            );
        }
        let dual_source_blending = dual_source_blending && device_has_feature;

        let set = shaders.set().expect("wgpu renderer shader set");
        let shader = |name: &'static str| {
            (
                name,
                PipelineShader::from_set(set, uses_texture_instance_data, name),
            )
        };
        let pipeline = |(name, input): (&str, PipelineShader<'_>),
                        data: &wgpu::BindGroupLayout,
                        textured: bool,
                        target| {
            let (vertex, fragment) = input.modules(device, name);
            Self::create_pipeline(
                device,
                name,
                (&format!("{name}_vertex"), &vertex),
                (&format!("{name}_fragment"), &fragment),
                &layouts.globals,
                data,
                textured.then_some(&layouts.texture),
                &[Some(target)],
            )
        };

        let blend_mode = match alpha_mode {
            wgpu::CompositeAlphaMode::PreMultiplied => {
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
            }
            _ => wgpu::BlendState::ALPHA_BLENDING,
        };

        let color_target = wgpu::ColorTargetState {
            format: surface_format,
            blend: Some(blend_mode),
            write_mask: wgpu::ColorWrites::ALL,
        };

        let primitive = |input| pipeline(input, &layouts.instances, false, color_target.clone());
        let first = || (primitive(shader("quad")), primitive(shader("shadow")));
        let pending = [
            "path_tile",
            "underline",
            "monochrome_sprite",
            "polychrome_sprite",
        ]
        .map(shader);
        #[cfg(target_family = "wasm")]
        let (quads, shadows) = first();
        #[cfg(not(target_family = "wasm"))]
        let mut pending = pending;
        #[cfg(not(target_family = "wasm"))]
        let (quads, shadows) = if !wgpu::InstanceFlags::default()
            .contains(wgpu::InstanceFlags::DEBUG)
            && let Some(core) = device.as_core()
            && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1)
        {
            // Error scopes are thread-local. Only Naga runs on the worker.
            let features = device.features();
            let flags = core.downlevel().flags;
            std::thread::scope(|scope| {
                let _worker = std::thread::Builder::new()
                    .stack_size(8 * 1024 * 1024)
                    .spawn_scoped(scope, || Self::prepare_wgsl(&mut pending, features, flags));
                first()
            })
        } else {
            first()
        };
        let [path_tile, underline, monochrome, polychrome] = pending;
        let path_tiles = primitive(path_tile);
        let underlines = primitive(underline);
        let mono_sprites = pipeline(monochrome, &layouts.instances, true, color_target.clone());
        let poly_sprites = pipeline(polychrome, &layouts.instances, true, color_target.clone());
        let surfaces = pipeline(
            shader("surface"),
            &layouts.surfaces,
            false,
            color_target.clone(),
        );

        let subpixel_sprites = dual_source_blending.then(|| {
            let subpixel_blend = wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Src1,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            };

            pipeline(
                shader("subpixel_sprite"),
                &layouts.instances,
                true,
                wgpu::ColorTargetState {
                    blend: Some(subpixel_blend),
                    ..color_target
                },
            )
        });

        WgpuPipelines {
            quads,
            shadows,
            path_tiles,
            underlines,
            mono_sprites,
            subpixel_sprites,
            poly_sprites,
            surfaces,
        }
    }
}

impl WgpuRenderer {
    /// Records the new drawable size and reconfigures the surface when one is present.
    /// The size is kept even without GPU resources so that recovery restores it.
    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;

        if width == self.surface_config.width && height == self.surface_config.height {
            return;
        }

        let clamped_width = width.min(self.max_texture_size);
        let clamped_height = height.min(self.max_texture_size);
        if clamped_width != width || clamped_height != height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                width, height, self.max_texture_size, clamped_width, clamped_height
            );
        }
        self.surface_config.width = clamped_width.max(1);
        self.surface_config.height = clamped_height.max(1);

        let Some(core) = self.core_mut() else {
            return;
        };
        // The backdrop and layer targets are window-sized; they are recreated
        // lazily in draw() once the surface is known to be healthy.
        core.resources.invalidate_intermediate_textures();

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
        }
    }

    pub fn set_subpixel_layout(&mut self, is_bgr: bool) {
        self.is_bgr = is_bgr;
        if let Some(core) = self.core_mut() {
            core.is_bgr = is_bgr;
        }
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        self.transparent = transparent;
        let new_alpha_mode = if transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };
        if new_alpha_mode == self.surface_config.alpha_mode {
            return;
        }
        self.surface_config.alpha_mode = new_alpha_mode;
        let format = self.surface_config.format;

        let Some(core) = self.core_mut() else {
            return;
        };
        core.rebuild_pipelines(format, new_alpha_mode);

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
        }
    }

    #[allow(dead_code)]
    pub fn viewport_size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.surface_config.width as i32),
            height: DevicePixels(self.surface_config.height as i32),
        }
    }

    pub fn sprite_atlas(&self) -> &Arc<WgpuAtlas> {
        &self.atlas
    }

    pub fn supports_dual_source_blending(&self) -> bool {
        self.core().is_some_and(|core| core.dual_source_blending)
    }

    /// Whether captures are drawn and kept as snapshots
    /// (`PlatformWindow::vn_supports_snapshots`), and isolated layers
    /// composited (`PlatformWindow::vn_composites_layers`); not on WebGL2.
    pub fn supports_snapshots(&self) -> bool {
        self.core()
            .is_some_and(|core| !core.uses_texture_instance_data)
    }

    /// Returns `None` once GPU resources have been released by `destroy` or a pending
    /// device recovery.
    pub fn gpu_specs(&self) -> Option<GpuSpecs> {
        let adapter_info = &self.core()?.adapter_info;
        Some(GpuSpecs {
            is_software_emulated: adapter_info.device_type == wgpu::DeviceType::Cpu,
            device_name: adapter_info.name.clone(),
            driver_name: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
        })
    }

    pub fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    pub fn draw(&mut self, scene: &Scene) -> bool {
        #[cfg(target_family = "wasm")]
        if self.device_lost() {
            if matches!(self.state, RendererState::Ready { .. }) {
                log::error!(
                    "Browser graphics context was lost; rendering has stopped. Reload the page to recover."
                );
                self.unconfigure_surface();
            }
            return false;
        }

        // Bail out early if the surface has been unconfigured (e.g. during
        // Android background/rotation transitions).  Attempting to acquire
        // a texture from an unconfigured surface can block indefinitely on
        // some drivers (Adreno).
        let RendererState::Ready { surface, core } = &mut self.state else {
            return false;
        };

        if let Some(error) = self.last_surface_error.take().or_else(|| {
            self.device_errors
                .observe_error(&mut self.observed_error_generation)
        }) {
            self.failed_frame_count += 1;
            log::error!(
                "GPU error during frame (failure {} of 10): {error}",
                self.failed_frame_count
            );

            // TBD. Does retrying more actually help?
            if self.failed_frame_count > 10 {
                panic!("Too many consecutive GPU errors. Last error: {error}");
            } else if self.failed_frame_count > 5 {
                core.resources.invalidate_intermediate_textures();
                self.atlas.clear();
                self.needs_redraw = true;
                self.failed_frame_count = 0;
                return false;
            }
        } else {
            self.failed_frame_count = 0;
        }

        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                // Textures must be destroyed before the surface can be reconfigured.
                drop(frame);
                surface.configure(&core.resources.device, &self.surface_config);
                return false;
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                surface.configure(&core.resources.device, &self.surface_config);
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return false;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                self.last_surface_error = Some("Surface texture validation error".to_string());
                return false;
            }
        };

        // The acquired texture is the authority on frame dimensions; the surface
        // configuration is only a request.
        let size = Size {
            width: DevicePixels(frame.texture.width() as i32),
            height: DevicePixels(frame.texture.height() as i32),
        };
        let frame_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let premultiplied_alpha =
            self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        if let Err(error) = core.render_frame(
            scene,
            &frame.texture,
            &frame_view,
            size,
            premultiplied_alpha,
            if self.transparent {
                wgpu::Color::TRANSPARENT
            } else {
                wgpu::Color::BLACK
            },
            None,
        ) {
            log::error!("{error:#}");
            return false;
        }

        core.resources.queue.present(frame);
        #[cfg(target_family = "wasm")]
        if core.pending_reload.is_some() || core.final_color.as_ref().is_some_and(|s| s.pending()) {
            self.needs_redraw = true;
        }
        scene.vn_submit_underlays();
        #[cfg(not(target_family = "wasm"))]
        if core.atlas.take_dropped_textures() {
            core.atlas.schedule_reclaim_poll();
        }
        true
    }
}

impl WgpuRendererCore {
    fn new(
        context: &WgpuContext,
        atlas: Arc<WgpuAtlas>,
        target_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        uses_texture_instance_data: bool,
    ) -> Self {
        let device = Arc::clone(&context.device);
        let queue = Arc::clone(&context.queue);
        let rendering_params = RenderingParameters::new();
        let dual_source_blending = context.supports_dual_source_blending();
        let bind_group_layouts =
            Self::create_bind_group_layouts(&device, uses_texture_instance_data);
        let shaders = gpui::RenderShaders::for_wgpu();
        let pipelines = Self::create_pipelines(
            &device,
            &shaders,
            &bind_group_layouts,
            target_format,
            alpha_mode,
            dual_source_blending,
            uses_texture_instance_data,
        );
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_alignment = device.limits().min_uniform_buffer_offset_alignment as u64;
        let globals_size = std::mem::size_of::<GlobalParams>() as u64;
        let gamma_size = std::mem::size_of::<GammaParams>() as u64;
        let gamma_offset = globals_size.next_multiple_of(uniform_alignment);
        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals_buffer"),
            size: gamma_offset + gamma_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (
            instance_data,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
        ) = if uses_texture_instance_data {
            let max_texture_dimension = device.limits().max_texture_dimension_2d;
            let max_instance_data_size = (u64::from(max_texture_dimension).pow(2)
                * INSTANCE_TEXTURE_TEXEL_SIZE)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = (2 * 1024 * 1024).min(max_instance_data_size);
            let (instance_data, capacity) =
                Self::create_instance_texture(&device, initial_capacity, max_texture_dimension);
            (
                instance_data,
                capacity,
                max_instance_data_size,
                INSTANCE_TEXTURE_TEXEL_SIZE,
            )
        } else {
            let max_buffer_size = device
                .limits()
                .max_buffer_size
                .min(device.limits().max_storage_buffer_binding_size)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = (2 * 1024 * 1024).min(max_buffer_size);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instance_buffer"),
                size: initial_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (
                InstanceData::Storage(buffer),
                initial_capacity,
                max_buffer_size,
                device.limits().min_storage_buffer_offset_alignment as u64,
            )
        };
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals_bind_group"),
            layout: &bind_group_layouts.globals,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: slot::FRAME_GLOBALS,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: 0,
                        size: NonZeroU64::new(globals_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: slot::FRAME_GAMMA,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: gamma_offset,
                        size: NonZeroU64::new(gamma_size),
                    }),
                },
            ],
        });
        let max_texture_size = device.limits().max_texture_dimension_2d;

        let mut core = Self {
            shaders,
            #[cfg(target_family = "wasm")]
            pending_reload: None,
            alpha_mode,
            resources: WgpuResources {
                device,
                queue,
                pipelines,
                bind_group_layouts,
                atlas_sampler,
                atlas_texture_bind_groups: FxHashMap::default(),
                globals_buffer,
                globals_bind_group,
                instance_data,
                backdrop: backdrop::BackdropState::default(),
                vn_layers: vn_layer::VnLayerState::default(),
            },
            atlas,
            gamma_offset,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
            uses_texture_instance_data,
            rendering_params,
            is_bgr: false,
            dual_source_blending,
            adapter_info: context.adapter.get_info(),
            target_format,
            sdr_format: target_format,
            hdr: None,
            final_color: None,
            live_headroom: None,
            max_texture_size,
        };
        core.warm_backdrop();
        core
    }

    fn resources(&self) -> &WgpuResources {
        &self.resources
    }

    fn resources_mut(&mut self) -> &mut WgpuResources {
        &mut self.resources
    }

    fn rebuild_pipelines(
        &mut self,
        surface_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
    ) {
        #[cfg(target_family = "wasm")]
        {
            self.pending_reload = None;
        }
        self.alpha_mode = alpha_mode;
        self.resources.pipelines = Self::create_pipelines(
            &self.resources.device,
            &self.shaders,
            &self.resources.bind_group_layouts,
            surface_format,
            alpha_mode,
            self.dual_source_blending,
            self.uses_texture_instance_data,
        );
    }

    fn render_frame(
        &mut self,
        scene: &Scene,
        target: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        size: Size<DevicePixels>,
        premultiplied_alpha: bool,
        clear_color: wgpu::Color,
        queries: Option<&mut (dyn FrameQueries + 'static)>,
    ) -> Result<Option<wgpu::SubmissionIndex>> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.max_texture_size
                && size.height.0 as u32 <= self.max_texture_size,
            "render target size {size:?} exceeds maximum texture dimension {}",
            self.max_texture_size
        );

        if self.shaders.changed() {
            self.reload_shaders();
        }
        self.atlas.before_frame();

        let gamma_params = GammaParams {
            gamma_ratios: self.rendering_params.gamma_ratios,
            grayscale_enhanced_contrast: self.rendering_params.grayscale_enhanced_contrast,
            subpixel_enhanced_contrast: self.rendering_params.subpixel_enhanced_contrast,
            is_bgr: self.is_bgr as u32,
            _pad: 0,
        };
        let globals = GlobalParams {
            viewport_size: [size.width.0 as f32, size.height.0 as f32],
            premultiplied_alpha: premultiplied_alpha as u32,
            path_tile_base: 0,
            path_curve_base: 0,
            path_paint_base: 0,
        };
        self.resources.queue.write_buffer(
            &self.resources.globals_buffer,
            self.gamma_offset,
            bytemuck::bytes_of(&gamma_params),
        );

        let hdr_scene = self.hdr_scene(target.width(), target.height());
        let result = match &hdr_scene {
            Some(hdr_scene) => self.record_frame(
                scene,
                &hdr_scene.texture,
                &hdr_scene.view,
                globals,
                clear_color,
                Some((target_view, premultiplied_alpha)),
                queries,
            ),
            None => self.record_frame(
                scene,
                target,
                target_view,
                globals,
                clear_color,
                None,
                queries,
            ),
        };
        result.inspect_err(|_| {
            // Queue writes are staged before encoding; flush them even if the frame fails.
            self.resources.queue.submit(std::iter::empty());
        })
    }

    fn record_frame(
        &mut self,
        scene: &Scene,
        target: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        globals: GlobalParams,
        clear_color: wgpu::Color,
        hdr_output: Option<(&wgpu::TextureView, bool)>,
        queries: Option<&mut (dyn FrameQueries + 'static)>,
    ) -> Result<Option<wgpu::SubmissionIndex>> {
        let mut instance_offset = 0;
        let effects = self.prepare_vn_effects(scene);
        let instance_bindings = self
            .write_instances(scene, effects.effect_quads(scene), &mut instance_offset)
            .with_context(|| {
                format!(
                    "scene too large: {} paths, {} shadows, {} quads, {} backdrop blur rects, {} effect quads, {} underlines, {} monochrome sprites, {} subpixel sprites, {} polychrome sprites",
                    scene.paths.len(),
                    scene.shadows.len(),
                    scene.quads.len(),
                    scene.backdrop_blur_rects.len(),
                    scene.effect_quads.len(),
                    scene.underlines.len(),
                    scene.monochrome_sprites.len(),
                    scene.subpixel_sprites.len(),
                    scene.polychrome_sprites.len(),
                )
            })?;
        let globals = GlobalParams {
            path_tile_base: instance_bindings.path_tiles.tile_base,
            path_curve_base: instance_bindings.path_tiles.curve_base,
            path_paint_base: instance_bindings.path_tiles.paint_base,
            ..globals
        };
        self.resources().queue.write_buffer(
            &self.resources().globals_buffer,
            0,
            bytemuck::bytes_of(&globals),
        );
        let layers = self.write_vn_layers(scene, &mut instance_offset)?;
        self.prepare_texture_bind_groups(scene);
        let frame = match self.final_color_scene(scene.final_color.as_ref(), target) {
            Some(input) => self.prepare_frame_target(scene, &input.texture, &input.view),
            None => self.prepare_frame_target(scene, target, target_view),
        };

        let mut encoder =
            self.resources()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("main_encoder"),
                });

        let draw = GroupDraw {
            queries: std::cell::RefCell::new(queries),
            scene,
            instances: &instance_bindings,
            layers: layers.as_ref(),
            effects: &effects,
        };
        self.draw_vn_captures(&draw, &mut encoder, &frame, &mut instance_offset)?;
        self.draw_group(
            &draw,
            0,
            0,
            &mut encoder,
            &frame,
            Some(clear_color),
            &mut instance_offset,
        )?;
        self.finish_vn_layers();
        self.finish_vn_effects();
        self.finish_frame_target(&mut encoder, &frame);
        if let (Some(state), Some(hook)) = (&self.final_color, &scene.final_color) {
            state.draw(
                &self.resources.queue,
                &mut encoder,
                hook,
                target_view,
                self.hdr.is_some(),
            );
        }
        if let Some((output, premultiplied)) = hdr_output {
            self.draw_hdr_output(&mut encoder, output, premultiplied);
        }

        let submission = self
            .resources()
            .queue
            .submit(std::iter::once(encoder.finish()));
        Ok(submission)
    }

    /// One group's batches into `frame`, its isolated layers composited
    /// where they come (`Scene::vn_batches`); group 0 is the root.
    fn draw_group(
        &mut self,
        draw: &GroupDraw<'_>,
        group: usize,
        depth: usize,
        encoder: &mut wgpu::CommandEncoder,
        frame: &backdrop::FrameTarget,
        clear: Option<wgpu::Color>,
        instance_offset: &mut u64,
    ) -> Result<()> {
        let scene = draw.scene;
        let instance_bindings = draw.instances;
        // vue-native fork: the plain groups of this one's layers, all in one
        // pass before this group's (`Scene::vn_prerendered_layers`).
        let prerendered = self.prerender_vn_layers(draw, group, depth, encoder, frame)?;
        let shared = |index: usize| {
            scene
                .vn_layer_prerendered(index)
                .and_then(|set| prerendered[set].as_ref())
        };
        {
            let mut pass = draw.begin_pass(encoder, &frame.view, clear, "main_pass");

            for batch in scene.vn_batches(group) {
                let batch = match batch {
                    VnBatch::Primitives(batch) => batch,
                    VnBatch::Layers(range) => {
                        let mut index = range.start;
                        while index < range.end {
                            if let Some(source) = shared(index) {
                                self.composite_prerendered(draw, index, source, &mut pass);
                                index += 1;
                                continue;
                            }
                            let run_end = (index..range.end)
                                .find(|&index| shared(index).is_some())
                                .unwrap_or(range.end);
                            draw.end_pass(&mut pass);
                            drop(pass);
                            for index in index..run_end {
                                self.draw_vn_layer(
                                    draw,
                                    index,
                                    depth,
                                    encoder,
                                    frame,
                                    instance_offset,
                                )?;
                            }
                            pass =
                                draw.begin_pass(encoder, &frame.view, None, "main_pass_continued");
                            index = run_end;
                        }
                        continue;
                    }
                };
                let Some(batch) = self.draw_plain_batch(draw, batch, &mut pass)? else {
                    continue;
                };
                match batch {
                    // A backdrop reads what has been drawn so far, so the pass
                    // ends here and resumes after the composite.
                    PrimitiveBatch::BackdropBlurRects(range) => {
                        if !frame.backdrop || range.is_empty() {
                            continue;
                        }
                        draw.end_pass(&mut pass);
                        drop(pass);
                        self.draw_backdrop_blur_rects(draw, encoder, frame, range)?;
                        pass = draw.begin_pass(encoder, &frame.view, None, "main_pass_continued");
                    }
                    PrimitiveBatch::EffectQuads { effect_id, range } => {
                        let effect_quads = &scene.effect_quads[range.clone()];
                        match self.effect_pass(frame, effect_id, effect_quads) {
                            backdrop::EffectPass::Skip => {}
                            backdrop::EffectPass::Blended => self.draw_blended_effects(
                                effect_id,
                                effect_quads[0].texture_set(),
                                instance_bindings
                                    .effect_colors
                                    .as_ref()
                                    .filter(|_| effect_quads[0].has_colors()),
                                &instance_bindings.effect_quads,
                                instance_range(range),
                                &mut pass,
                            ),
                            backdrop::EffectPass::Backdrop => {
                                draw.end_pass(&mut pass);
                                drop(pass);
                                self.draw_backdrop_effects(draw, encoder, frame, effect_id, range)?;
                                pass = draw.begin_pass(
                                    encoder,
                                    &frame.view,
                                    None,
                                    "main_pass_continued",
                                );
                            }
                        }
                    }
                    // Surfaces are macOS-only for video playback and are not
                    // implemented by the WGPU renderer.
                    PrimitiveBatch::Surfaces(_surfaces) => {}
                    // Native views are only composited by the Metal renderer.
                    PrimitiveBatch::NativeViews(_) => {}
                    PrimitiveBatch::Quads(_)
                    | PrimitiveBatch::Shadows(_)
                    | PrimitiveBatch::Paths(_)
                    | PrimitiveBatch::Underlines(_)
                    | PrimitiveBatch::MonochromeSprites { .. }
                    | PrimitiveBatch::SubpixelSprites { .. }
                    | PrimitiveBatch::PolychromeSprites { .. } => {
                        unreachable!("drawn by draw_plain_batch")
                    }
                }
            }
            draw.end_pass(&mut pass);
        }
        Ok(())
    }

    /// vue-native fork: draws `batch` into `pass` when it is one of the kinds
    /// that only blend over the target, and hands back the others, which read
    /// it, replace it or end the pass.
    fn draw_plain_batch(
        &self,
        draw: &GroupDraw<'_>,
        batch: PrimitiveBatch,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<Option<PrimitiveBatch>> {
        let instance_bindings = draw.instances;
        match batch {
            PrimitiveBatch::Quads(range) => self.draw_instances(
                &instance_bindings.quads,
                &self.resources().pipelines.quads,
                instance_range(range),
                pass,
            ),
            PrimitiveBatch::Shadows(range) => self.draw_instances(
                &instance_bindings.shadows,
                &self.resources().pipelines.shadows,
                instance_range(range),
                pass,
            ),
            PrimitiveBatch::Paths(range) => {
                let tiles = instance_bindings.path_tiles.tile_range(range);
                if !tiles.is_empty() {
                    let resources = self.resources();
                    pass.set_pipeline(&resources.pipelines.path_tiles);
                    pass.set_bind_group(slot::GROUP_GLOBALS, &resources.globals_bind_group, &[]);
                    pass.set_bind_group(
                        slot::GROUP_INSTANCES,
                        &instance_bindings.path_tiles.bind_group,
                        &[],
                    );
                    pass.draw(0..4, tiles);
                }
            }
            PrimitiveBatch::Underlines(range) => self.draw_instances(
                &instance_bindings.underlines,
                &self.resources().pipelines.underlines,
                instance_range(range),
                pass,
            ),
            PrimitiveBatch::MonochromeSprites { texture_id, range } => {
                self.draw_sprites(
                    &instance_bindings.monochrome_sprites,
                    texture_id,
                    &self.resources().pipelines.mono_sprites,
                    instance_range(range),
                    pass,
                )?;
            }
            PrimitiveBatch::SubpixelSprites { texture_id, range } => {
                let resources = self.resources();
                self.draw_sprites(
                    &instance_bindings.subpixel_sprites,
                    texture_id,
                    resources
                        .pipelines
                        .subpixel_sprites
                        .as_ref()
                        .unwrap_or(&resources.pipelines.mono_sprites),
                    instance_range(range),
                    pass,
                )?;
            }
            PrimitiveBatch::PolychromeSprites { texture_id, range } => {
                self.draw_sprites(
                    &instance_bindings.polychrome_sprites,
                    texture_id,
                    &self.resources().pipelines.poly_sprites,
                    instance_range(range),
                    pass,
                )?;
            }
            batch => return Ok(Some(batch)),
        }
        Ok(None)
    }

    fn write_instances(
        &mut self,
        scene: &Scene,
        effect_quads: &[gpui::EffectQuad],
        instance_offset: &mut u64,
    ) -> Result<InstanceBindings> {
        Ok(InstanceBindings {
            quads: self.write_instance_binding(
                "quads_bind_group",
                instance_offset,
                &scene.quads,
            )?,
            shadows: self.write_instance_binding(
                "shadows_bind_group",
                instance_offset,
                &scene.shadows,
            )?,
            path_tiles: self.write_path_tiles(scene, instance_offset)?,
            backdrop_blur_rects: self.write_instance_binding(
                "backdrop_blur_rects_bind_group",
                instance_offset,
                &scene.backdrop_blur_rects,
            )?,
            effect_quads: self.write_instance_binding(
                "effect_quads_bind_group",
                instance_offset,
                effect_quads,
            )?,
            effect_colors: (!scene.effect_colors.is_empty())
                .then(|| {
                    self.write_instance_binding(
                        "effect_colors_bind_group",
                        instance_offset,
                        &scene.effect_colors,
                    )
                })
                .transpose()?,
            underlines: self.write_instance_binding(
                "underlines_bind_group",
                instance_offset,
                &scene.underlines,
            )?,
            monochrome_sprites: self.write_instance_binding(
                "monochrome_sprites_bind_group",
                instance_offset,
                &scene.monochrome_sprites,
            )?,
            subpixel_sprites: self.write_instance_binding(
                "subpixel_sprites_bind_group",
                instance_offset,
                &scene.subpixel_sprites,
            )?,
            polychrome_sprites: self.write_instance_binding(
                "polychrome_sprites_bind_group",
                instance_offset,
                &scene.polychrome_sprites,
            )?,
            vn_underlays: if scene.vn_underlays.iter().any(gpui::VnUnderlay::has_picture) {
                Some(self.write_instance_binding(
                    "vn_underlays_bind_group",
                    instance_offset,
                    &scene.vn_underlays,
                )?)
            } else {
                None
            },
        })
    }

    fn create_texture_bind_group(
        &self,
        label: &str,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let resources = self.resources();
        resources
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &resources.bind_group_layouts.texture,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: slot::TEXTURE_SOURCE,
                        resource: wgpu::BindingResource::TextureView(texture_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: slot::TEXTURE_SAMPLER,
                        resource: wgpu::BindingResource::Sampler(&resources.atlas_sampler),
                    },
                ],
            })
    }

    fn prepare_texture_bind_groups(&mut self, scene: &Scene) {
        let mut texture_ids = SmallVec::<[AtlasTextureId; 8]>::new();
        for batch in scene.batches() {
            let texture_id = match batch {
                PrimitiveBatch::MonochromeSprites { texture_id, .. }
                | PrimitiveBatch::SubpixelSprites { texture_id, .. }
                | PrimitiveBatch::PolychromeSprites { texture_id, .. } => texture_id,
                _ => continue,
            };
            if !texture_ids.contains(&texture_id) {
                texture_ids.push(texture_id);
            }
        }
        for underlay in scene.vn_underlays.iter().filter(|u| u.has_picture()) {
            if !texture_ids.contains(&underlay.tile.texture_id) {
                texture_ids.push(underlay.tile.texture_id);
            }
        }

        self.resources_mut()
            .atlas_texture_bind_groups
            .retain(|texture_id, _| texture_ids.contains(texture_id));

        for texture_id in texture_ids {
            let Some(texture_info) = self.atlas.get_texture_info(texture_id) else {
                self.resources_mut()
                    .atlas_texture_bind_groups
                    .remove(&texture_id);
                continue;
            };
            let is_current = self
                .resources()
                .atlas_texture_bind_groups
                .get(&texture_id)
                .is_some_and(|cached| cached.texture_generation == texture_info.generation);
            if is_current {
                continue;
            }

            let bind_group =
                self.create_texture_bind_group("atlas_texture_bind_group", &texture_info.view);
            self.resources_mut().atlas_texture_bind_groups.insert(
                texture_id,
                CachedTextureBindGroup {
                    texture_generation: texture_info.generation,
                    bind_group,
                },
            );
        }
    }

    fn draw_instances(
        &self,
        instances: &InstanceBinding,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(
            slot::GROUP_GLOBALS,
            &self.resources().globals_bind_group,
            &[],
        );
        pass.set_bind_group(slot::GROUP_INSTANCES, &instances.bind_group, &[]);
        pass.draw(
            0..4,
            instances.first_instance + range.start..instances.first_instance + range.end,
        );
    }

    fn draw_sprites(
        &self,
        sprite_instances: &InstanceBinding,
        texture_id: AtlasTextureId,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        // The atlas has released this texture; the batch belongs to a stale
        // paint that will be replaced once its view re-renders.
        let Some(texture) = resources.atlas_texture_bind_groups.get(&texture_id) else {
            return Ok(());
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(slot::GROUP_GLOBALS, &resources.globals_bind_group, &[]);
        pass.set_bind_group(slot::GROUP_INSTANCES, &sprite_instances.bind_group, &[]);
        pass.set_bind_group(slot::GROUP_TEXTURES, &texture.bind_group, &[]);
        pass.draw(
            0..4,
            sprite_instances.first_instance + range.start
                ..sprite_instances.first_instance + range.end,
        );
        Ok(())
    }

    unsafe fn instance_bytes<T>(instances: &[T]) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                instances.as_ptr() as *const u8,
                std::mem::size_of_val(instances),
            )
        }
    }

    /// vue-native fork: every path's tiles, then curves, then paints, as one
    /// allocation of words. Isolated groups draw their batches out of scene
    /// order, so a batch finds its tiles from `tile_starts` rather than a
    /// running cursor.
    fn write_path_tiles(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<PathTileBinding> {
        let mut paints = Vec::with_capacity(scene.paths.len());
        let mut curves = Vec::new();
        let mut tiles = Vec::new();
        let mut tile_starts = Vec::with_capacity(scene.paths.len() + 1);
        for path in &scene.paths {
            tile_starts.push(u32::try_from(tiles.len()).context("too many path tiles")?);
            path.append_to(&mut paints, &mut curves, &mut tiles);
        }
        tile_starts.push(u32::try_from(tiles.len()).context("too many path tiles")?);

        let tile_bytes = unsafe { Self::instance_bytes(&tiles) };
        let curve_bytes = unsafe { Self::instance_bytes(&curves) };
        let paint_bytes = unsafe { Self::instance_bytes(&paints) };
        let words = tile_bytes
            .chunks_exact(4)
            .chain(curve_bytes.chunks_exact(4))
            .chain(paint_bytes.chunks_exact(4))
            .map(|word| u32::from_ne_bytes([word[0], word[1], word[2], word[3]]))
            .collect::<Vec<_>>();
        let binding =
            self.write_instance_binding("path_tiles_bind_group", instance_offset, &words)?;
        let tile_base = binding.first_instance;
        let curve_base = tile_base + (tile_bytes.len() / 4) as u32;
        let paint_base = curve_base + (curve_bytes.len() / 4) as u32;
        Ok(PathTileBinding {
            bind_group: binding.bind_group,
            tile_starts,
            tile_base,
            curve_base,
            paint_base,
        })
    }

    fn write_instance_binding<T>(
        &mut self,
        label: &str,
        instance_offset: &mut u64,
        instances: &[T],
    ) -> Result<InstanceBinding> {
        let data = unsafe { Self::instance_bytes(instances) };
        // wgpu rejects zero-sized bindings, so empty primitive arrays still
        // reserve the 16-byte minimum.
        let size = (data.len() as u64).max(16);
        let stride = (std::mem::size_of::<T>() as u64).max(1);
        let (alignment, allocation_size) = if self.uses_texture_instance_data {
            // The texture transport has no binding offset: the shader indexes
            // the instance texture absolutely, so each allocation must start on
            // a whole instance (a stride multiple) and a whole texel, and must
            // end on a texel boundary so the zero padding of its final partial
            // texel cannot overlap the next allocation.
            (
                least_common_multiple(self.instance_data_alignment, stride),
                size.next_multiple_of(INSTANCE_TEXTURE_TEXEL_SIZE),
            )
        } else {
            (self.instance_data_alignment.max(1), size)
        };
        let mut offset = (*instance_offset).next_multiple_of(alignment);
        if offset + allocation_size > self.instance_data_capacity {
            self.grow_instance_data(allocation_size)?;
            offset = 0;
        }
        *instance_offset = offset + allocation_size;

        let first_instance = if self.uses_texture_instance_data {
            u32::try_from(offset / stride).context("instance index exceeds u32 range")?
        } else {
            0
        };

        let resources = self.resources();
        if !data.is_empty() {
            match &resources.instance_data {
                InstanceData::Storage(buffer) => resources.queue.write_buffer(buffer, offset, data),
                InstanceData::Texture { .. } => {
                    Self::write_instance_texture(resources, offset, data)
                }
            }
        }
        let bind_group = resources
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &resources.bind_group_layouts.instances,
                entries: &[wgpu::BindGroupEntry {
                    binding: slot::INSTANCE_DATA,
                    resource: match &resources.instance_data {
                        InstanceData::Storage(buffer) => {
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer,
                                offset,
                                size: NonZeroU64::new(size),
                            })
                        }
                        InstanceData::Texture { view, .. } => {
                            wgpu::BindingResource::TextureView(view)
                        }
                    },
                }],
            });
        Ok(InstanceBinding {
            bind_group,
            first_instance,
        })
    }

    fn write_instance_texture(resources: &WgpuResources, offset: u64, data: &[u8]) {
        let InstanceData::Texture {
            texture,
            width,
            height,
            ..
        } = &resources.instance_data
        else {
            return;
        };
        let mut byte_offset = 0usize;
        let mut texel_offset = offset / INSTANCE_TEXTURE_TEXEL_SIZE;
        while byte_offset < data.len() {
            let x = (texel_offset % u64::from(*width)) as u32;
            let y = (texel_offset / u64::from(*width)) as u32;
            if y >= *height {
                // The capacity check in write_instance_binding should make this
                // unreachable. Truncating silently would leave stale bytes in the
                // texture and draw garbage for the remaining instances.
                debug_assert!(
                    false,
                    "instance texture write out of bounds: row {y} >= height {}",
                    *height
                );
                log::error!(
                    "instance texture write out of bounds; dropping {} bytes of instance data",
                    data.len() - byte_offset
                );
                return;
            }
            let available_texels = u64::from(*width - x);
            let remaining_bytes = data.len() - byte_offset;
            let complete_texels = remaining_bytes as u64 / INSTANCE_TEXTURE_TEXEL_SIZE;
            let texels = complete_texels.min(available_texels);
            if texels > 0 {
                let byte_count = (texels * INSTANCE_TEXTURE_TEXEL_SIZE) as usize;
                resources.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &data[byte_offset..byte_offset + byte_count],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(byte_count as u32),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: texels as u32,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                );
                byte_offset += byte_count;
                texel_offset += texels;
                continue;
            }

            let mut final_texel = [0; INSTANCE_TEXTURE_TEXEL_SIZE as usize];
            final_texel[..remaining_bytes].copy_from_slice(&data[byte_offset..]);
            resources.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &final_texel,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(INSTANCE_TEXTURE_TEXEL_SIZE as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            break;
        }
    }

    fn grow_instance_data(&mut self, required: u64) -> Result<()> {
        let capacity = (self.instance_data_capacity * 2)
            .max(required.next_power_of_two())
            .min(self.max_instance_data_size);
        anyhow::ensure!(
            capacity >= required,
            "instance data needs {required} bytes, above the maximum of {}",
            self.max_instance_data_size
        );
        anyhow::ensure!(
            capacity > self.instance_data_capacity,
            "frame instance data exceeds the {}-byte maximum",
            self.max_instance_data_size
        );
        log::debug!(
            "instance data grown from {} to {capacity}",
            self.instance_data_capacity
        );
        // Bind groups created earlier in the frame keep the previous buffer or
        // texture alive, so allocations written before the grow remain valid;
        // only subsequent writes land in the new allocation.
        let uses_texture_instance_data = self.uses_texture_instance_data;
        let resources = self.resources_mut();
        if uses_texture_instance_data {
            let max_texture_dimension = resources.device.limits().max_texture_dimension_2d;
            let (instance_data, actual_capacity) =
                Self::create_instance_texture(&resources.device, capacity, max_texture_dimension);
            resources.instance_data = instance_data;
            self.instance_data_capacity = actual_capacity;
        } else {
            resources.instance_data =
                InstanceData::Storage(resources.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instance_buffer"),
                    size: capacity,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            self.instance_data_capacity = capacity;
        }
        Ok(())
    }
}

impl WgpuRenderer {
    /// Mark the surface as unconfigured so rendering is skipped until a new
    /// surface is provided via [`replace_surface`](Self::replace_surface).
    ///
    /// This does **not** drop the renderer — the device, queue, atlas, and
    /// pipelines stay alive.  Use this when the native window is destroyed
    /// (e.g. Android `TerminateWindow`) but you intend to re-create the
    /// surface later without losing cached atlas textures.
    pub fn unconfigure_surface(&mut self) {
        self.state = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready { core, surface } => {
                drop(surface);
                RendererState::Unconfigured { core }
            }
            state @ (RendererState::Unconfigured { .. } | RendererState::Released) => state,
        };
        // Drop intermediate textures since they reference the old surface size.
        if let Some(core) = self.core_mut() {
            core.resources.invalidate_intermediate_textures();
        }
    }

    /// Replace the wgpu surface with a new one (e.g. after Android destroys
    /// and recreates the native window).  Keeps the device, queue, atlas, and
    /// all pipelines intact so cached `AtlasTextureId`s remain valid.
    ///
    /// The `instance` **must** be the same [`wgpu::Instance`] that was used to
    /// create the adapter and device (i.e. from the [`WgpuContext`]).  Using a
    /// different instance will cause a "Device does not exist" panic because
    /// the wgpu device is bound to its originating instance.
    #[cfg(not(target_family = "wasm"))]
    pub fn replace_surface<W: HasWindowHandle>(
        &mut self,
        window: &W,
        config: WgpuSurfaceConfig,
        instance: &wgpu::Instance,
    ) -> anyhow::Result<()> {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let surface = create_surface(instance, window_handle.as_raw())?;

        let width = (config.size.width.0 as u32).max(1);
        let height = (config.size.height.0 as u32).max(1);

        let alpha_mode = if config.transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };
        self.transparent = config.transparent;
        let alpha_mode_changed = alpha_mode != self.surface_config.alpha_mode;

        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface_config.alpha_mode = alpha_mode;
        if let Some(mode) = config.preferred_present_mode {
            self.surface_config.present_mode = mode;
        }

        let mut core = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready {
                core,
                surface: old_surface,
            } => {
                drop(old_surface);
                core
            }
            RendererState::Unconfigured { core } => core,
            RendererState::Released => {
                anyhow::bail!("Cannot replace the surface: GPU resources have been released")
            }
        };
        if alpha_mode_changed {
            core.rebuild_pipelines(self.surface_config.format, alpha_mode);
        }
        surface.configure(&core.resources.device, &self.surface_config);
        core.resources.invalidate_intermediate_textures();
        self.state = RendererState::Ready { surface, core };

        Ok(())
    }

    pub fn destroy(&mut self) {
        // Release surface-bound GPU resources eagerly so the underlying native
        // window can be destroyed before the renderer itself is dropped.
        self.state = RendererState::Released;
    }

    /// Returns true if the GPU device was lost and recovery is needed.
    pub fn device_lost(&self) -> bool {
        self.device_errors.device_lost()
    }

    /// Returns true if a redraw is needed because GPU state was cleared.
    /// Calling this method clears the flag.
    pub fn needs_redraw(&mut self) -> bool {
        std::mem::take(&mut self.needs_redraw)
    }

    /// Recovers from a lost GPU device by recreating the renderer with a new context.
    ///
    /// Call this after detecting `device_lost()` returns true.
    ///
    /// This method coordinates recovery across multiple windows:
    /// - The first window to call this will recreate the shared context
    /// - Subsequent windows will adopt the already-recovered context
    #[cfg(not(target_family = "wasm"))]
    pub fn recover<W>(&mut self, window: &W) -> anyhow::Result<()>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let gpu_context = self.context.as_ref().expect("recover requires gpu_context");

        // Check if another window already recovered the context
        let needs_new_context = gpu_context
            .borrow()
            .as_ref()
            .is_none_or(|ctx| ctx.device_lost());

        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let config = WgpuSurfaceConfig {
            size: gpui::Size {
                width: gpui::DevicePixels(self.surface_config.width as i32),
                height: gpui::DevicePixels(self.surface_config.height as i32),
            },
            transparent: self.surface_config.alpha_mode != wgpu::CompositeAlphaMode::Opaque,
            preferred_present_mode: Some(self.surface_config.present_mode),
        };

        let surface = if needs_new_context {
            log::warn!("GPU device lost, recreating context...");

            // Drop old resources to release Arc<Device>/Arc<Queue> and GPU resources
            self.state = RendererState::Released;
            *gpu_context.borrow_mut() = None;

            // Wait briefly for the GPU driver to stabilize, then try to
            // recreate the context without software renderers. If this fails
            // the caller should request another frame and retry — the real GPU
            // may need more time to come back (e.g. after suspend/resume).
            std::thread::sleep(std::time::Duration::from_millis(350));

            let instance = WgpuContext::instance(Some(Box::new(window.clone())));
            let surface = create_surface(&instance, window_handle.as_raw())?;
            let new_context = WgpuContext::new_rejecting_software(
                instance,
                &surface,
                &config,
                self.compositor_gpu,
            )?;
            *gpu_context.borrow_mut() = Some(new_context);
            surface
        } else {
            let ctx_ref = gpu_context.borrow();
            let instance = &ctx_ref.as_ref().unwrap().instance;
            create_surface(instance, window_handle.as_raw())?
        };

        let gpu_context = Rc::clone(gpu_context);
        let ctx_ref = gpu_context.borrow();
        let context = ctx_ref.as_ref().expect("context should exist");

        self.state = RendererState::Released;
        self.atlas.handle_device_lost(context);

        let is_bgr = self.is_bgr;
        let hdr = self.hdr;
        let live_headroom = self.live_headroom;
        *self = Self::new_internal(
            Some(gpu_context.clone()),
            context,
            surface,
            config,
            needs_new_context,
            self.compositor_gpu,
            self.atlas.clone(),
        )?;
        self.set_subpixel_layout(is_bgr);
        self.set_hdr_output(hdr);
        self.vn_set_live_headroom(live_headroom);

        log::info!("GPU recovery complete");
        Ok(())
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "test-support")))]
struct HeadlessRenderTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "test-support")))]
impl HeadlessRenderTarget {
    fn size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.texture.width() as i32),
            height: DevicePixels(self.texture.height() as i32),
        }
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "test-support")))]
pub struct WgpuHeadlessRenderer {
    context: WgpuContext,
    core: WgpuRendererCore,
    render_target: Option<HeadlessRenderTarget>,
    observed_error_generation: u64,
    /// vue-native fork: what each frame starts from; tests of what shows through a page clear it.
    clear_color: wgpu::Color,
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "test-support")))]
impl WgpuHeadlessRenderer {
    /// vue-native fork: [`WgpuRenderer::vn_set_live_headroom`] for an offscreen test.
    #[cfg(test)]
    fn vn_set_live_headroom(&mut self, headroom: Option<f32>) {
        self.core.live_headroom = headroom;
    }

    pub fn new() -> anyhow::Result<Self> {
        let (context, target_format) = WgpuContext::new_headless()?;
        // The device may be shared with earlier renderers; observe only errors raised from
        // here on, including any while this renderer builds its pipelines.
        let observed_error_generation = context.errors().current_generation();

        let atlas = Arc::new(WgpuAtlas::from_context(&context));
        let core = WgpuRendererCore::new(
            &context,
            atlas,
            target_format,
            wgpu::CompositeAlphaMode::Opaque,
            context.uses_texture_instance_data(),
        );

        Ok(Self {
            context,
            core,
            render_target: None,
            observed_error_generation,
            clear_color: wgpu::Color::BLACK,
        })
    }

    fn ensure_render_target(&mut self, size: Size<DevicePixels>) -> anyhow::Result<()> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid headless render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.core.max_texture_size
                && size.height.0 as u32 <= self.core.max_texture_size,
            "headless render target size {size:?} exceeds maximum texture dimension {}",
            self.core.max_texture_size
        );
        if self
            .render_target
            .as_ref()
            .is_some_and(|target| target.size() == size)
        {
            return Ok(());
        }

        let texture = self
            .core
            .resources
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("headless_render_target"),
                size: wgpu::Extent3d {
                    width: size.width.0 as u32,
                    height: size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.core.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render_target = Some(HeadlessRenderTarget { texture, view });
        Ok(())
    }

    fn check_gpu_errors(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.context.device_lost(),
            "GPU device was lost during headless rendering"
        );
        if let Some(error) = self
            .context
            .errors()
            .observe_error(&mut self.observed_error_generation)
        {
            anyhow::bail!("GPU error during headless rendering: {error}");
        }
        Ok(())
    }

    fn render(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
        time_on_gpu: bool,
    ) -> anyhow::Result<()> {
        self.check_gpu_errors()?;
        self.ensure_render_target(size)?;
        let target = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
        let (texture, view) = (target.texture.clone(), target.view.clone());

        let queries = {
            _ = time_on_gpu;
            None
        };
        let result = self.core.render_frame(
            scene,
            &texture,
            &view,
            size,
            false,
            self.clear_color,
            queries,
        );

        result?;
        Ok(())
    }

    /// Copies the current render target back to the CPU. Dimensions come from the
    /// target texture itself, so the copy can never disagree with what was rendered.
    fn read_image(&mut self) -> anyhow::Result<image::RgbaImage> {
        let texture = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?
            .texture
            .clone();
        let mut pixels = self.read_texture(&texture, 4)?;
        if self.core.target_format == wgpu::TextureFormat::Bgra8Unorm {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }

        image::RgbaImage::from_raw(texture.width(), texture.height(), pixels)
            .ok_or_else(|| anyhow::anyhow!("Failed to create image from headless pixel data"))
    }

    fn read_texture(
        &mut self,
        texture: &wgpu::Texture,
        bytes_per_pixel: u32,
    ) -> anyhow::Result<Vec<u8>> {
        let width = texture.width();
        let height = texture.height();
        let bytes_per_row = width
            .checked_mul(bytes_per_pixel)
            .ok_or_else(|| anyhow::anyhow!("Headless render target row size overflowed"))?;
        let padded_bytes_per_row = bytes_per_row
            .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .ok_or_else(|| anyhow::anyhow!("Headless padded row size overflowed"))?;
        let buffer_size = u64::from(padded_bytes_per_row)
            .checked_mul(u64::from(height))
            .ok_or_else(|| anyhow::anyhow!("Headless readback buffer size overflowed"))?;
        anyhow::ensure!(
            buffer_size <= self.core.resources.device.limits().max_buffer_size,
            "Headless readback buffer size {buffer_size} exceeds maximum buffer size {}",
            self.core.resources.device.limits().max_buffer_size
        );
        let readback_buffer = self
            .core
            .resources
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("headless_readback_buffer"),
                size: buffer_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
        let mut encoder =
            self.core
                .resources
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("headless_readback_encoder"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let submission = self
            .core
            .resources
            .queue
            .submit(std::iter::once(encoder.finish()))
            .context("headless readback submission did not start")?;
        let (sender, receiver) = std::sync::mpsc::channel();
        readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                if sender.send(result).is_err() {
                    log::error!("Headless readback receiver was dropped before mapping completed");
                }
            });
        self.core
            .resources
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(|error| anyhow::anyhow!("Failed to wait for headless rendering: {error}"))?;
        receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .map_err(|error| anyhow::anyhow!("Failed to receive headless mapping result: {error}"))?
            .map_err(|error| anyhow::anyhow!("Failed to map headless readback buffer: {error}"))?;
        self.check_gpu_errors()?;

        let mapped_data = readback_buffer.slice(..).get_mapped_range()?;
        let pixel_capacity = usize::try_from(u64::from(bytes_per_row) * u64::from(height))
            .map_err(|_| anyhow::anyhow!("Headless image size exceeds addressable memory"))?;
        let mut pixels = Vec::with_capacity(pixel_capacity);
        for row in mapped_data
            .chunks_exact(padded_bytes_per_row as usize)
            .take(height as usize)
        {
            pixels.extend_from_slice(&row[..bytes_per_row as usize]);
        }
        drop(mapped_data);
        readback_buffer.unmap();
        Ok(pixels)
    }

    /// The scene in HDR on an `HDR_FORMAT` output: the scene target read as
    /// 8-bit, and the output's pixels.
    #[cfg(test)]
    fn render_hdr(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
        output: HdrOutput,
    ) -> anyhow::Result<(image::RgbaImage, Vec<[f32; 4]>)> {
        self.check_gpu_errors()?;
        anyhow::ensure!(
            self.core
                .set_hdr_output(Some(output), wgpu::CompositeAlphaMode::Opaque)
        );
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        let target = backdrop::create_target_texture(
            &self.core.resources.device,
            "headless_hdr_output",
            hdr::HDR_FORMAT,
            width,
            height,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        self.core.render_frame(
            scene,
            &target.texture,
            &target.view,
            size,
            false,
            wgpu::Color::BLACK,
            None,
        )?;
        let halves: Vec<u16> = self
            .read_texture(&target.texture, 8)?
            .chunks_exact(2)
            .map(|half| u16::from_le_bytes([half[0], half[1]]))
            .collect();
        let scene_target = self
            .core
            .hdr_scene(width, height)
            .context("the HDR scene target was not made")?;
        let encoded: Vec<u8> = self
            .read_texture(&scene_target.texture, 8)?
            .chunks_exact(2)
            .map(|half| {
                let value = gpui::half_to_f32(u16::from_le_bytes([half[0], half[1]]));
                (value.clamp(0.0, 1.0) * 255.0).round() as u8
            })
            .collect();
        self.core
            .set_hdr_output(None, wgpu::CompositeAlphaMode::Opaque);
        Ok((
            image::RgbaImage::from_raw(width, height, encoded)
                .context("the HDR scene read back short")?,
            gpui::hdr_test_scene::halves_to_pixels(&halves),
        ))
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "test-support")))]
impl gpui::PlatformHeadlessRenderer for WgpuHeadlessRenderer {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render(scene, size, false)?;
        self.read_image()
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.render(scene, size, true)
    }

    fn sprite_atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.core.atlas.clone()
    }
}

/// GPU queries a benchmark records around each render pass of a frame.
trait FrameQueries {
    /// Called before each render pass begins, for the pass's timestamp writes.
    fn timestamp_writes(&mut self) -> Option<wgpu::RenderPassTimestampWrites<'_>>;

    /// Called right after each of the frame's render passes begins.
    fn pass_began(&mut self, pass: &mut wgpu::RenderPass<'_>);

    /// Called right before each of the frame's render passes ends.
    fn pass_ending(&mut self, pass: &mut wgpu::RenderPass<'_>);
}

fn instance_range(range: Range<usize>) -> Range<u32> {
    range.start as u32..range.end as u32
}

/// Reopens the frame target after a batch that needed passes of its own.
fn continue_pass<'encoder>(
    encoder: &'encoder mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &str,
) -> wgpu::RenderPass<'encoder> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        ..Default::default()
    })
}

#[cfg(not(target_family = "wasm"))]
fn create_surface(
    instance: &wgpu::Instance,
    raw_window_handle: raw_window_handle::RawWindowHandle,
) -> anyhow::Result<wgpu::Surface<'static>> {
    unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                // Fall back to the display handle already provided via InstanceDescriptor::display.
                raw_display_handle: None,
                raw_window_handle,
            })
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

struct RenderingParameters {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
}

impl RenderingParameters {
    fn new() -> Self {
        use std::env;

        let gamma = env::var("GPUI_FONTS_GAMMA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.8_f32)
            .clamp(1.0, 2.2);
        let gamma_ratios = get_gamma_correction_ratios(gamma);

        let grayscale_enhanced_contrast = env::var("GPUI_FONTS_GRAYSCALE_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0_f32)
            .max(0.0);

        let subpixel_enhanced_contrast = env::var("GPUI_FONTS_SUBPIXEL_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.5_f32)
            .max(0.0);

        Self {
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::reference::*;
    use super::*;
    use gpui::{
        Background, BorderStyle, ColorSpace, ContentMask, CornerShapes, Corners, Edges, Hsla,
        MonochromeSprite, PathCurve, PathPaint, PathTile, Point, PolychromeSprite, Quad, Shadow,
        Size, SubpixelSprite, Underline, linear_color_stop, linear_gradient,
    };
    #[cfg(target_os = "linux")]
    use gpui::{DevicePixels, PlatformHeadlessRenderer, Scene};

    #[cfg(target_os = "linux")]
    fn device_size(width: i32, height: i32) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(width),
            height: DevicePixels(height),
        }
    }

    #[cfg(target_os = "linux")]
    fn solid_quad(x: f32, y: f32, width: f32, height: f32, color: Hsla) -> Quad {
        let bounds = Bounds {
            origin: Point {
                x: x.into(),
                y: y.into(),
            },
            size: Size {
                width: width.into(),
                height: height.into(),
            },
        };
        Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds,
            content_mask: ContentMask::rect(bounds),
            background: color.into(),
            border_color: color,
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
            transformation: Default::default(),
            corner_shapes: Default::default(),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_fills_rounded_bordered_quads() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        let mut quad = solid_quad(0.0, 0.0, 64.0, 32.0, gpui::red());
        quad.corner_radii = Corners::all(8.0.into());
        quad.border_widths = Edges::all(1.0.into());
        quad.border_color = gpui::blue();
        scene.insert_primitive(quad);
        scene.finish();

        let image = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        assert_pixel(&image, 32, 16, RED);
        assert_pixel(&image, 32, 0, BLUE);
        Ok(())
    }

    /// Channels are compared with a small tolerance so the assertions hold across
    /// drivers without pinning exact rasterizer output.
    #[cfg(target_os = "linux")]
    fn assert_pixel(image: &image::RgbaImage, x: u32, y: u32, expected: [u8; 4]) {
        let actual = image.get_pixel(x, y).0;
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 3),
            "pixel ({x}, {y}) was {actual:?}, expected {expected:?}"
        );
    }

    #[cfg(target_os = "linux")]
    const RED: [u8; 4] = [255, 0, 0, 255];
    #[cfg(target_os = "linux")]
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    #[cfg(target_os = "linux")]
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_draws_quads_with_distinct_colors() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0.0, 0.0, 32.0, 32.0, gpui::red()));
        scene.insert_primitive(solid_quad(32.0, 0.0, 32.0, 32.0, gpui::blue()));
        scene.finish();

        let image = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        assert_eq!(image.dimensions(), (64, 32));
        assert_pixel(&image, 8, 16, RED);
        assert_pixel(&image, 24, 16, RED);
        assert_pixel(&image, 40, 16, BLUE);
        assert_pixel(&image, 56, 16, BLUE);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_captures_each_requested_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(2.0, 2.0, 4.0, 3.0, gpui::red()));
        scene.finish();

        // 13 px rows are 52 bytes, forcing readback to strip copy-row padding.
        let image = renderer.render_scene_to_image(&scene, device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert_pixel(&image, 0, 0, BLACK);
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 12, 6, BLACK);

        let image = renderer.render_scene_to_image(&scene, device_size(17, 9))?;
        assert_eq!(image.dimensions(), (17, 9));
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 16, 8, BLACK);

        let image = renderer.render_scene_to_image(&Scene::default(), device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert!(image.pixels().all(|pixel| pixel.0 == BLACK));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_reuses_target_for_same_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let target_texture = |renderer: &WgpuHeadlessRenderer| {
            renderer
                .render_target
                .as_ref()
                .map(|target| target.texture.clone())
        };

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        let first = target_texture(&renderer);
        assert!(first.is_some());

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        assert_eq!(target_texture(&renderer), first);

        renderer.render_scene(&Scene::default(), device_size(16, 17))?;
        assert_ne!(target_texture(&renderer), first);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_rejects_invalid_sizes() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let too_large = renderer.core.max_texture_size as i32 + 1;

        for size in [
            device_size(0, 8),
            device_size(8, 0),
            device_size(-1, 8),
            device_size(too_large, 8),
        ] {
            assert!(
                renderer.render_scene(&Scene::default(), size).is_err(),
                "{size:?} should be rejected"
            );
            assert!(
                renderer
                    .render_scene_to_image(&Scene::default(), size)
                    .is_err(),
                "{size:?} should be rejected"
            );
        }

        // Rejection must leave the renderer usable.
        let image = renderer.render_scene_to_image(&Scene::default(), device_size(4, 4))?;
        assert_eq!(image.dimensions(), (4, 4));
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    fn frame_times(
        r: &mut WgpuHeadlessRenderer,
        scene: &Scene,
        size: Size<DevicePixels>,
        frames: usize,
    ) -> anyhow::Result<Vec<f64>> {
        struct Timer(wgpu::QuerySet);
        impl FrameQueries for Timer {
            fn timestamp_writes(&mut self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
                Some(wgpu::RenderPassTimestampWrites {
                    query_set: &self.0,
                    beginning_of_pass_write_index: Some(0),
                    end_of_pass_write_index: Some(1),
                })
            }
            fn pass_began(&mut self, _: &mut wgpu::RenderPass<'_>) {}
            fn pass_ending(&mut self, _: &mut wgpu::RenderPass<'_>) {}
        }
        r.ensure_render_target(size)?;
        let d = r.core.resources.device.clone();
        let q = r.core.resources.queue.clone();
        anyhow::ensure!(
            d.features().contains(wgpu::Features::TIMESTAMP_QUERY),
            "GPU timestamps unavailable"
        );
        let mut timer = Timer(d.create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        }));
        let buffer = |usage| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        let resolve = buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC);
        let read = buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
        let target = r.render_target.as_ref().unwrap();
        let mut samples = Vec::new();
        for frame in 0..frames + 10 {
            r.core.render_frame(
                scene,
                &target.texture,
                &target.view,
                size,
                false,
                r.clear_color,
                Some(&mut timer),
            )?;
            let mut enc = d.create_command_encoder(&Default::default());
            enc.resolve_query_set(&timer.0, 0..2, &resolve, 0);
            enc.copy_buffer_to_buffer(&resolve, 0, &read, 0, 16);
            let submission = q.submit([enc.finish()]).unwrap();
            read.slice(..)
                .map_async(wgpu::MapMode::Read, |status| status.unwrap());
            d.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })?;
            let buf = read.slice(..).get_mapped_range()?;
            let ts: &[u64] = bytemuck::cast_slice(&buf);
            if frame >= 10 {
                samples.push((ts[1] - ts[0]) as f64 * q.get_timestamp_period() as f64 * 1e-6);
            }
            drop(buf);
            read.unmap();
        }
        Ok(samples)
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    #[ignore = "requires a wgpu adapter and the renderer shader artifacts"]
    fn wgpu_slang_quads() -> anyhow::Result<()> {
        use gpui::PlatformHeadlessRenderer;
        use gpui::shader_fixture::{Case, cases, frame, report, shader_set};
        let shaders = shader_set("wgpu")?;
        let size = frame();
        let mut r = WgpuHeadlessRenderer::new()?;
        eprintln!("wgpu: {:?}", r.core.adapter_info);
        if cfg!(target_os = "linux") && std::env::var_os("CI").is_some() {
            assert_eq!(r.core.adapter_info.backend, wgpu::Backend::Vulkan);
        }
        let hardware = r.core.adapter_info.device_type != wgpu::DeviceType::Cpu;
        let scenes = cases(r.core.atlas.as_ref())?;
        for (texture, variant, source) in [
            (false, "storage", STORAGE_BUFFER_SHADERS),
            (true, "texture", WEBGL_SHADERS),
        ] {
            if !texture && r.context.uses_texture_instance_data() {
                continue;
            }
            if r.core.uses_texture_instance_data != texture {
                r.core = WgpuRendererCore::new(
                    &r.context,
                    r.core.atlas.clone(),
                    r.core.target_format,
                    wgpu::CompositeAlphaMode::Opaque,
                    texture,
                );
            }
            for (case, scene) in &scenes {
                let primitive = case.primitive();
                let label = case.label();
                let (legacy, textured) = match case {
                    Case::Monochrome => ("mono_sprite", true),
                    Case::Polychrome => ("poly_sprite", true),
                    _ => (primitive, false),
                };
                let vertex = format!("{primitive}_vertex");
                let fragment = format!("{primitive}_fragment");
                let candidate = PipelineShader::from_set(&shaders, texture, primitive);
                let mut reference: Option<Vec<u8>> = None;
                for (name, input, vertex, fragment) in [
                    (
                        "reference",
                        PipelineShader::new(source, source),
                        format!("vs_{legacy}"),
                        format!("fs_{legacy}"),
                    ),
                    ("Slang", candidate, vertex, fragment),
                ] {
                    let resources = &mut r.core.resources;
                    let layouts = &resources.bind_group_layouts;
                    let device = &resources.device;
                    let (vs, fs) = input.modules(device, variant);
                    let timed = hardware && case.timed();
                    let mut times = Vec::new();
                    for i in 0..if timed { 21 } else { 1 } {
                        let start = std::time::Instant::now();
                        let pipeline = WgpuRendererCore::create_pipeline(
                            device,
                            label,
                            (&vertex, &vs),
                            (&fragment, &fs),
                            &layouts.globals,
                            &layouts.instances,
                            textured.then_some(&layouts.texture),
                            &[Some(wgpu::ColorTargetState {
                                format: r.core.target_format,
                                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        );
                        if i > 0 {
                            times.push(start.elapsed().as_secs_f64() * 1e3);
                        }
                        let pipelines = &mut resources.pipelines;
                        *match case {
                            Case::Quads | Case::Solid | Case::Corners => &mut pipelines.quads,
                            Case::Shadows => &mut pipelines.shadows,
                            Case::Underlines => &mut pipelines.underlines,
                            Case::Monochrome => &mut pipelines.mono_sprites,
                            Case::Polychrome => &mut pipelines.poly_sprites,
                        } = pipeline;
                    }
                    let image = r.render_scene_to_image(scene, size)?;
                    let key = format!("wgpu {variant} {label} {name}");
                    if timed {
                        report(&format!("{key} pipeline"), times);
                        if r.core
                            .resources
                            .device
                            .features()
                            .contains(wgpu::Features::TIMESTAMP_QUERY)
                        {
                            report(
                                &format!("{key} GPU"),
                                frame_times(&mut r, scene, size, 100)?,
                            );
                        } else {
                            eprintln!("wgpu: timestamps unavailable");
                        }
                    }
                    if let Some(expected) = &reference {
                        case.compare(&key, expected, image.as_raw(), size.width.0 as u32)?;
                    } else {
                        reference = Some(image.into_raw());
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "GPU timestamp benchmark"]
    fn css_gpu_frame_cost() -> anyhow::Result<()> {
        let mut r = WgpuHeadlessRenderer::new()?;
        let size = device_size(1280, 720);
        for (name, style) in [
            ("solid", BorderStyle::Solid),
            ("dotted", BorderStyle::Dotted),
            ("double", BorderStyle::Double),
            ("gamut", BorderStyle::Solid),
        ] {
            let mut scene = Scene::default();
            if name == "gamut" {
                let mut quad = solid_quad(0., 0., 1280., 720., gpui::white());
                let stop = |l, pos| {
                    linear_color_stop(
                        Hsla {
                            h: 0.65,
                            s: 0.45,
                            l,
                            a: 1.,
                        },
                        pos,
                    )
                };
                quad.background = linear_gradient(90., stop(20., 0.), stop(160., 1.))
                    .vn_interpolation(ColorSpace::Oklch, 0);
                scene.insert_primitive(quad);
            } else {
                for i in 0..240 {
                    let mut quad = solid_quad(
                        (i % 20) as f32 * 64.,
                        (i / 20) as f32 * 60.,
                        64.,
                        60.,
                        gpui::white(),
                    );
                    quad.border_widths = Edges::all(4.0.into());
                    quad.border_style = style;
                    quad.border_color = gpui::black();
                    scene.insert_primitive(quad);
                }
            }
            scene.finish();
            let mut samples = frame_times(&mut r, &scene, size, 30)?;
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "{name} median {:.3} ms, p10 {:.3} ms, p90 {:.3} ms",
                samples[15], samples[3], samples[27]
            );
        }
        Ok(())
    }

    #[test]
    fn gradients_interpolate_in_gamma_encoded_srgb_and_in_oklab() -> anyhow::Result<()> {
        use gpui::{PlatformHeadlessRenderer as _, point, px};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        for (y, color_space) in [(0.0, ColorSpace::Srgb), (16.0, ColorSpace::Oklab)] {
            let bounds =
                Bounds::new(point(px(0.0), px(y)), gpui::size(px(64.0), px(16.0))).scale(1.0);
            scene.insert_primitive(Quad {
                bounds,
                content_mask: ContentMask::rect(bounds),
                background: linear_gradient(
                    90.0,
                    linear_color_stop(gpui::black(), 0.0),
                    linear_color_stop(gpui::white(), 1.0),
                )
                .color_space(color_space),
                ..Default::default()
            });
        }
        scene.finish();
        let image = renderer.render_scene_to_image(
            &scene,
            gpui::size(gpui::DevicePixels(64), gpui::DevicePixels(32)),
        )?;
        // Column 31 sits at t = 31.5 / 64; averaging the rows cancels the dither.
        let mean = |rows: std::ops::Range<u32>| {
            let n = rows.len() as f32;
            rows.map(|y| image.get_pixel(31, y).0[0] as f32)
                .sum::<f32>()
                / n
        };
        let srgb = mean(0..16);
        let oklab = mean(16..32);
        assert!((srgb - 125.5).abs() <= 2.0, "sRGB midpoint {srgb}");
        assert!((oklab - 96.9).abs() <= 2.0, "Oklab midpoint {oklab}");
        Ok(())
    }

    #[test]
    fn gradients_interpolate_around_hints_and_across_hard_stops() -> anyhow::Result<()> {
        use gpui::{PlatformHeadlessRenderer, point, px};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        let stop = |h, s, l, t| linear_color_stop(Hsla { h, s, l, a: 1. }, t);
        let red = stop(1., 0., 0., 0.);
        let blue = stop(0., 0., 1., 1.);
        let hint = gpui::linear_gradient_stops(90., &[red, stop(-2e20, 0., 0., 0.25), blue])
            .vn_interpolation(ColorSpace::CssSrgb, 0)
            .vn_with_hints();
        let hard =
            gpui::linear_gradient_stops(90., &[red, stop(0., 0., 1., 0.5), stop(0., 1., 0., 0.5)])
                .vn_interpolation(ColorSpace::CssSrgb, 0);
        let missing = linear_gradient(90., stop(0.65, 0.1, -1e20, 0.), stop(0.65, 0.1, -1e20, 1.))
            .vn_interpolation(ColorSpace::Oklch, 1);
        for (y, width, background) in [(0., 102., hint), (10., 101., hard), (20., 101., missing)] {
            let bounds =
                Bounds::new(point(px(0.), px(y)), gpui::size(px(width), px(10.))).scale(1.);
            scene.insert_primitive(Quad {
                bounds,
                content_mask: ContentMask::rect(bounds),
                background,
                ..Default::default()
            });
        }
        scene.finish();
        let image = renderer.render_scene_to_image(
            &scene,
            gpui::size(gpui::DevicePixels(102), gpui::DevicePixels(30)),
        )?;
        let sample = |x, y, expected: [u8; 4]| {
            let pixel = image.get_pixel(x, y).0;
            assert!(
                pixel
                    .into_iter()
                    .zip(expected)
                    .all(|(v, w)| v.abs_diff(w) <= 3),
                "{x},{y}: {pixel:?} vs {expected:?}"
            );
        };
        sample(25, 5, [128, 0, 128, 255]);
        sample(57, 5, [64, 0, 191, 255]);
        sample(50, 15, [0, 255, 0, 255]);
        sample(50, 25, image.get_pixel(0, 25).0);
        Ok(())
    }

    #[test]
    #[ignore = "installs a process-wide shader set; run this test in isolation"]
    fn rejected_shader_reload_keeps_drawing_until_a_valid_replacement() -> Result<()> {
        use gpui::{RenderShaderSet, reload_render_shaders};

        fn incompatible(bytes: &[u8], texture: bool, entry: &str) -> Result<RenderShaderSet> {
            let set = RenderShaderSet::parse(bytes.to_vec())?;
            let source = set.wgsl(texture, entry).context("missing test shader")?;
            let start = bytes
                .windows(source.len())
                .position(|w| w == source.as_bytes())
                .unwrap();
            let mut bytes = bytes.to_vec();
            // Valid WGSL, but the renderer layout does not supply this binding.
            bytes[start + source.find("@binding(").unwrap() + "@binding(".len()] = b'6';
            let set = RenderShaderSet::parse(bytes)?;
            validate_wgsl(
                set.wgsl(texture, entry).unwrap(),
                naga::valid::Capabilities::empty(),
            );
            Ok(set)
        }

        let original = std::fs::read(gpui::shader_fixture::generated("wgpu.skrs"))?;
        let mut muted = original.clone();
        let entry = b"fn hdr_output_fragment(";
        let start = muted.windows(entry.len()).position(|w| w == entry).unwrap();
        let source = std::str::from_utf8(&muted[start..])?;
        let body = start + source.find('{').unwrap() + 1;
        let end = start + source.find("\n}").unwrap();
        muted[body..end].fill(b' ');
        muted[body..body + 8].copy_from_slice(b"discard;");
        gpui::set_render_shaders(RenderShaderSet::parse(original.clone())?)?;
        let draw = |renderer: &mut WgpuHeadlessRenderer| -> Result<[f32; 4]> {
            let (_, pixels) = renderer.render_hdr(
                &Scene::default(),
                gpui::size(DevicePixels(4), DevicePixels(4)),
                HdrOutput {
                    sdr_white: 1.0,
                    content_headroom: 2.0,
                },
            )?;
            renderer.check_gpu_errors()?;
            Ok(pixels[0])
        };
        for texture in [false, true] {
            let mut renderer = WgpuHeadlessRenderer::new()?;
            if !texture && renderer.context.uses_texture_instance_data() {
                continue;
            }
            if renderer.core.uses_texture_instance_data != texture {
                renderer.core = WgpuRendererCore::new(
                    &renderer.context,
                    renderer.core.atlas.clone(),
                    renderer.core.target_format,
                    wgpu::CompositeAlphaMode::Opaque,
                    texture,
                );
            }
            let working = renderer.core.shaders.clone();
            let black = [0.0, 0.0, 0.0, 1.0];
            assert_eq!(draw(&mut renderer)?, black);
            let mut bad = vec![
                incompatible(&original, false, "hdr_output_fragment")?,
                incompatible(&muted, texture, "quad_vertex")?,
            ];
            if !texture {
                for entry in ["blur_rect_vertex", "noise_fragment", "vn_layer_vertex"] {
                    bad.push(incompatible(&muted, false, entry)?);
                }
            }
            for candidate in bad {
                reload_render_shaders(candidate)?;
                for _ in 0..2 {
                    assert_eq!(draw(&mut renderer)?, black);
                    assert!(!renderer.core.shaders.changed());
                    assert!(std::ptr::eq(
                        renderer.core.shaders.set().unwrap(),
                        working.set().unwrap()
                    ));
                }
            }
            reload_render_shaders(RenderShaderSet::parse(muted.clone())?)?;
            assert_eq!(draw(&mut renderer)?, [0.0; 4]);
            assert!(!renderer.core.shaders.changed());
            reload_render_shaders(RenderShaderSet::parse(original.clone())?)?;
            assert_eq!(draw(&mut renderer)?, black);
        }
        Ok(())
    }

    #[test]
    fn hdr_output_keeps_sdr_at_sdr_white_and_passes_hdr_tiles_to_their_headroom()
    -> anyhow::Result<()> {
        use gpui::PlatformHeadlessRenderer as _;
        use gpui::hdr_test_scene::{self as hdr_tests, HEIGHT, SDR_WHITE, WIDTH};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let scene = hdr_tests::scene(&*renderer.core.atlas)?;
        let size = gpui::size(
            gpui::DevicePixels(WIDTH as i32),
            gpui::DevicePixels(HEIGHT as i32),
        );
        let sdr = renderer.render_scene_to_image(&scene, size)?;
        let (encoded, output) = renderer.render_hdr(
            &scene,
            size,
            HdrOutput {
                sdr_white: SDR_WHITE,
                content_headroom: 4.0,
            },
        )?;
        hdr_tests::check(&sdr, &encoded, &output)?;
        let again = renderer.render_scene_to_image(&scene, size)?;
        assert!(again == sdr, "back on SDR, every pixel is as before");
        Ok(())
    }

    #[test]
    #[ignore = "requires a GPU adapter; run explicitly for renderer qualification"]
    fn hdr_output_is_bounded_by_the_live_headroom() -> anyhow::Result<()> {
        use gpui::hdr_test_scene::{self as hdr_tests, HEIGHT, SDR_WHITE, WIDTH};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let scene = hdr_tests::scene(&*renderer.core.atlas)?;
        let size = gpui::size(
            gpui::DevicePixels(WIDTH as i32),
            gpui::DevicePixels(HEIGHT as i32),
        );
        renderer.vn_set_live_headroom(Some(2.0));
        let (_, output) = renderer.render_hdr(
            &scene,
            size,
            HdrOutput {
                sdr_white: SDR_WHITE,
                content_headroom: 4.0,
            },
        )?;
        hdr_tests::check_live_bound(&output, 2.0)
    }

    #[test]
    fn hdr_output_preserves_signed_surfaces() -> anyhow::Result<()> {
        use gpui::PlatformHeadlessRenderer as _;
        use gpui::hdr_test_scene::{self as hdr_tests, HEIGHT, SDR_WHITE, SIGNED_WIDTH};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let scene = hdr_tests::signed_scene(&*renderer.core.atlas)?;
        let size = gpui::size(
            gpui::DevicePixels(SIGNED_WIDTH as i32),
            gpui::DevicePixels(HEIGHT as i32),
        );
        let sdr = renderer.render_scene_to_image(&scene, size)?;
        let (_, output) = renderer.render_hdr(
            &scene,
            size,
            HdrOutput {
                sdr_white: SDR_WHITE,
                content_headroom: 5.0,
            },
        )?;
        hdr_tests::check_signed(&sdr, &output)?;
        assert_eq!(renderer.render_scene_to_image(&scene, size)?, sdr);
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn wgsl_preparation_keeps_parse_and_validation_errors_for_wgpu() {
        let invalid = "invalid wgsl";
        let wrong_stage = "@compute @workgroup_size(1) fn main() { discard; }";
        let valid = "@compute @workgroup_size(1) fn main() {}";
        let mut shaders = [
            ("split", PipelineShader::new(invalid, wrong_stage)),
            ("shared", PipelineShader::new(valid, valid)),
        ];
        WgpuRendererCore::prepare_wgsl(
            &mut shaders,
            wgpu::Features::empty(),
            wgpu::DownlevelFlags::empty(),
        );
        let [(_, split), (_, shared)] = shaders;
        assert!(matches!(split.vertex, wgpu::ShaderSource::Wgsl(code) if code == invalid));
        assert!(
            matches!(split.fragment, Some(wgpu::ShaderSource::Wgsl(code)) if code == wrong_stage)
        );
        assert!(matches!(shared.vertex, wgpu::ShaderSource::Naga(_)));
        assert!(shared.fragment.is_none());
    }

    #[test]
    fn packed_wgsl_has_the_required_stages_on_both_transports() {
        use gpui::RenderShaderVariant::{Storage, Webgl};
        use naga::{AddressSpace, ShaderStage, valid::Capabilities};

        let shaders = gpui::RenderShaders::for_wgpu();
        let set = shaders.set().unwrap();
        for variant in [Storage, Webgl] {
            let mut modules = FxHashMap::default();
            for &entry in variant.required() {
                let source = set.wgsl(variant == Webgl, entry).unwrap();
                let module = modules.entry(source).or_insert_with(|| {
                    let caps = if entry.starts_with("subpixel_sprite_") {
                        Capabilities::DUAL_SOURCE_BLENDING
                    } else {
                        Capabilities::empty()
                    };
                    validate_wgsl(source, caps)
                });
                let stage = if entry.ends_with("_vertex") {
                    ShaderStage::Vertex
                } else {
                    ShaderStage::Fragment
                };
                assert!(
                    module
                        .entry_points
                        .iter()
                        .any(|ep| ep.name == entry && ep.stage == stage),
                    "{variant:?} {entry}"
                );
                if variant == Webgl || entry.starts_with("hdr_output_") {
                    assert!(
                        module
                            .global_variables
                            .iter()
                            .all(|(_, v)| !matches!(v.space, AddressSpace::Storage { .. })),
                        "{entry} requires storage buffers"
                    );
                }
            }
        }
    }

    #[test]
    fn webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(WEBGL_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(STORAGE_BUFFER_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn subpixel_storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(
            SUBPIXEL_STORAGE_BUFFER_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    #[test]
    fn subpixel_webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!SUBPIXEL_WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(
            SUBPIXEL_WEBGL_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    #[test]
    fn vn_layer_shader_is_valid_wgsl() {
        validate_wgsl(VN_LAYER_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn hdr_output_shader_is_valid_wgsl() {
        validate_wgsl(HDR_OUTPUT_SHADER, naga::valid::Capabilities::empty());
    }

    #[test]
    fn shader_binding_slots_match_wgsl() {
        use slot::*;
        use std::collections::BTreeSet;

        let expected = [
            ("globals", GROUP_GLOBALS, FRAME_GLOBALS),
            ("effect_globals", GROUP_GLOBALS, FRAME_GLOBALS),
            ("gamma_params", GROUP_GLOBALS, FRAME_GAMMA),
            ("b_instances", GROUP_INSTANCES, INSTANCE_DATA),
            ("t_instances", GROUP_INSTANCES, INSTANCE_DATA),
            ("effect_quads", GROUP_INSTANCES, INSTANCE_DATA),
            ("surface_locals", GROUP_INSTANCES, INSTANCE_DATA),
            ("t_y", GROUP_INSTANCES, INSTANCE_Y_TEXTURE),
            ("t_cb_cr", GROUP_INSTANCES, INSTANCE_CB_CR_TEXTURE),
            ("s_surface", GROUP_INSTANCES, INSTANCE_SAMPLER),
            ("t_sprite", GROUP_TEXTURES, TEXTURE_SOURCE),
            ("s_sprite", GROUP_TEXTURES, TEXTURE_SAMPLER),
            ("t_backdrop_page", GROUP_TEXTURES, TEXTURE_PAGE),
            ("effect_sampler", GROUP_TEXTURES, TEXTURE_SAMPLER),
            ("effect_content", GROUP_TEXTURES, TEXTURE_CONTENT),
            ("t_vn_mask", GROUP_MASK, TEXTURE_SOURCE),
            ("t_source", GROUP_GLOBALS, TEXTURE_SOURCE),
            ("s_clamp", GROUP_GLOBALS, TEXTURE_SAMPLER),
            ("params", GROUP_GLOBALS, OUTPUT_PARAMS),
            ("hdr_scene", GROUP_GLOBALS, OUTPUT_SCENE),
        ]
        .map(|(name, group, binding)| (name.to_owned(), group, binding));
        let mut actual = BTreeSet::new();
        for source in [
            STORAGE_BUFFER_SHADERS,
            WEBGL_SHADERS,
            SUBPIXEL_STORAGE_BUFFER_SHADERS,
            SUBPIXEL_WEBGL_SHADERS,
            BACKDROP_SHADERS,
            VN_LAYER_SHADERS,
            BLUR_SHADERS,
            EFFECT_VERTEX_SHADER,
            HDR_OUTPUT_SHADER,
        ] {
            let module = naga::front::wgsl::parse_str(source).expect("shader should parse");
            for (_, variable) in module.global_variables.iter() {
                if let Some(binding) = variable.binding {
                    let name = variable.name.clone().expect("named shader resource");
                    actual.insert((name, binding.group, binding.binding));
                }
            }
        }
        assert_eq!(actual, BTreeSet::from(expected));
    }

    fn validate_wgsl(source: &str, capabilities: naga::valid::Capabilities) -> naga::Module {
        let module = naga::front::wgsl::parse_str(source).expect("shader should parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities)
            .validate(&module)
            .expect("shader should validate");
        module
    }

    #[test]
    fn webgl_record_sizes_match_shader_word_strides() {
        // vue-native fork: Quad, Shadow, Underline and PolychromeSprite each
        // grew a 6-word `transformation` (CSS `transform`), so every stride
        // below moved by 6. `shaders_decode.wgsl`'s `load_*` cursors must move
        // with them or the loader reads the next record's bytes.
        //
        // `Background` then grew from 18 words to 57 (eight colour stops,
        // radial and conic geometry, repeat and tiling), which moved `Quad` and
        // `PathRasterizationVertex` by another 39 each.
        //
        // Then every content mask grew its four corner radii, which moved each
        // record below by 4, and the path vertex by 8: it carries the mask's
        // own rect as well as the clipped one.
        //
        // `PolychromeSprite` then grew its `tint` (4 words) after the
        // transformation.
        //
        // Upstream's path tiles replaced the path vertices and sprites, its
        // shadows grew a blurred shape, and its sprites an animation id; the
        // shadow also carries the element's own box here.
        assert_eq!(std::mem::size_of::<Background>(), 57 * 4);
        assert_eq!(std::mem::size_of::<Quad>(), 97 * 4);
        assert_eq!(std::mem::size_of::<Shadow>(), 50 * 4);
        assert_eq!(std::mem::size_of::<PathTile>(), 14 * 4);
        assert_eq!(std::mem::size_of::<PathCurve>(), 10 * 4);
        assert_eq!(std::mem::size_of::<PathPaint>(), 75 * 4);
        assert_eq!(std::mem::size_of::<Underline>(), 30 * 4);
        assert_eq!(std::mem::size_of::<MonochromeSprite>(), 38 * 4);
        assert_eq!(std::mem::size_of::<SubpixelSprite>(), 36 * 4);
        assert_eq!(std::mem::size_of::<PolychromeSprite>(), 46 * 4);
    }

    /// vue-native fork: the 97 words `shaders_decode.wgsl`'s `load_quad`
    /// reads, in its order.
    #[test]
    fn quad_words_match_the_shader_decoder() {
        let hsla = |h: f32| Hsla {
            h,
            s: h + 1.0,
            l: h + 2.0,
            a: h + 3.0,
        };
        let bounds = |x: f32| Bounds {
            origin: Point {
                x: x.into(),
                y: (x + 1.0).into(),
            },
            size: Size {
                width: (x + 2.0).into(),
                height: (x + 3.0).into(),
            },
        };
        let quad = Quad {
            order: 41,
            border_style: BorderStyle::Dashed,
            bounds: bounds(1.0),
            content_mask: ContentMask {
                bounds: bounds(5.0),
                corner_radii: Corners::all(9.0.into()),
                corner_shapes: CornerShapes {
                    top_left: 10,
                    top_right: 11,
                    bottom_right: 12,
                    bottom_left: 13,
                },
            },
            background: linear_gradient(
                11.0,
                linear_color_stop(hsla(12.0), 16.0),
                linear_color_stop(hsla(17.0), 21.0),
            )
            .color_space(ColorSpace::Oklab),
            border_color: hsla(22.0),
            corner_radii: Corners::all(26.0.into()),
            border_widths: Edges::all(30.0.into()),
            transformation: Default::default(),
            corner_shapes: CornerShapes {
                top_left: 31,
                top_right: 32,
                bottom_right: 33,
                bottom_left: 34,
            },
        };

        let bytes = unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&quad)) };
        let words: &[u32] = bytemuck::cast_slice(bytes);
        let f = |values: &[f32]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        let mut expected = vec![41, 1];
        expected.extend(f(&[
            1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 9.0, 9.0, 9.0,
        ]));
        expected.extend([10, 11, 12, 13]);
        // Background: tag, colour space, solid, angle, 8 stops, count, flags,
        // params, tile.
        expected.extend([1, 1, 0, 0, 0, 0]);
        expected.extend(f(&[
            11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0, 19.0, 20.0, 21.0,
        ]));
        expected.extend([0; 6 * 5]);
        expected.extend([2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        expected.extend(f(&[22.0, 23.0, 24.0, 25.0, 26.0, 26.0, 26.0, 26.0]));
        expected.extend(f(&[30.0, 30.0, 30.0, 30.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        expected.extend([31, 32, 33, 34]);
        assert_eq!(expected.len(), 97);
        assert_eq!(words, expected.as_slice());
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod line_tests {
    use super::*;
    use gpui::{
        BorderStyle, ContentMask, Corners, DecorationStyle, Edges, PlatformHeadlessRenderer, Quad,
        Underline, point, size,
    };

    #[test]
    fn border_dots_double_strokes_and_decorations() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        let bounds = |x, y, w, h| {
            Bounds::new(
                point(ScaledPixels(x), ScaledPixels(y)),
                size(ScaledPixels(w), ScaledPixels(h)),
            )
        };
        let frame = bounds(0., 0., 384., 320.);
        let mask = ContentMask::rect(frame);
        scene.insert_primitive(Quad {
            bounds: frame,
            background: gpui::white().into(),
            content_mask: mask,
            ..Default::default()
        });
        let widths = [1, 2, 4, 8];
        for (i, w) in widths.into_iter().enumerate() {
            for row in 0..4 {
                scene.insert_primitive(Quad {
                    bounds: bounds((i * 96) as f32, (row * 40) as f32, 88., 36.),
                    content_mask: mask,
                    border_widths: Edges::all(ScaledPixels(w as f32)),
                    corner_radii: Corners::all(ScaledPixels(if row % 2 == 0 { 0. } else { 14. })),
                    border_style: if row < 2 {
                        BorderStyle::Dotted
                    } else {
                        BorderStyle::Double.for_widths(Edges::all(gpui::px(w as f32)))
                    },
                    border_color: gpui::black(),
                    ..Default::default()
                });
            }
        }
        let styles = [
            DecorationStyle::Solid,
            DecorationStyle::Wavy,
            DecorationStyle::Dashed,
            DecorationStyle::Dotted,
            DecorationStyle::Double,
        ];
        for (i, style) in styles.into_iter().enumerate() {
            for (x, t, y, alpha) in [
                (0., 2., 160., 1.),
                (192., 4., 160., 1.),
                (0., 4., 240., 0.5),
            ] {
                scene.insert_primitive(Underline {
                    order: 0,
                    pad: 0,
                    bounds: bounds(
                        x,
                        y + 16. * i as f32,
                        176.,
                        if matches!(style, DecorationStyle::Double | DecorationStyle::Wavy) {
                            3. * t
                        } else {
                            t
                        },
                    ),
                    content_mask: mask,
                    color: gpui::black().opacity(alpha),
                    thickness: ScaledPixels(t),
                    style,
                    transformation: Default::default(),
                });
            }
        }
        let dashed_top = BorderStyle::sides(Edges {
            top: BorderStyle::Dashed,
            ..Edges::all(BorderStyle::Solid)
        });
        for (rect, style, top, left, bottom) in [
            (
                bounds(180., 244., 10., 20.),
                BorderStyle::Dotted,
                6.,
                0.,
                0.,
            ),
            (
                bounds(200., 244., 48., 52.),
                BorderStyle::Double,
                6.,
                18.,
                6.,
            ),
            (bounds(256., 244., 120., 32.), dashed_top, 2., 2., 8.),
            (bounds(256., 284., 120., 32.), dashed_top, 2., 2., 2.),
        ] {
            scene.insert_primitive(Quad {
                bounds: rect,
                content_mask: mask,
                border_widths: Edges {
                    left: ScaledPixels(left),
                    top: ScaledPixels(top),
                    right: ScaledPixels(left),
                    bottom: ScaledPixels(bottom),
                },
                border_style: style,
                border_color: gpui::black(),
                ..Default::default()
            });
        }
        scene.finish();
        let image =
            renderer.render_scene_to_image(&scene, size(DevicePixels(384), DevicePixels(320)))?;
        let dark = |x, y| image.get_pixel(x, y).0[0] < 128;
        let bands = |pixels: Vec<bool>| pixels.windows(2).filter(|p| p[0] != p[1]).count();
        for (i, w) in widths.into_iter().enumerate() {
            let x = i as u32 * 96;
            for y in [0, 40] {
                let changes = bands((16..72).map(|dx| dark(x + dx, y + w / 2)).collect());
                assert!(
                    (changes as i32 - 56 / w as i32).abs() <= 3,
                    "dots {x},{y} {changes}"
                );
                assert_eq!(dark(x, y), y == 0 && w <= 2);
            }
            for y in [80, 120] {
                let changes = bands((0..w).map(|dy| dark(x + 44, y + dy)).collect());
                assert_eq!(changes, if w < 3 { 0 } else { 2 }, "double {x},{y}");
                assert!(dark(x + 44, y));
            }
        }
        for (x, t) in [(0, 2), (192, 4)] {
            let transitions = |y| bands((0..176).map(|i| dark(x + i, y)).collect());
            assert_eq!(transitions(160), 0);
            assert!(transitions(176 + t) > 5);
            let dashes = transitions(192 + t / 2);
            assert!(dashes >= 12);
            assert!(transitions(208 + t / 2) > dashes * 2);
            for j in 0..3 * t {
                assert_eq!(dark(x + 32, 224 + j), j < t || j >= 2 * t);
            }
        }
        assert!(!dark(180, 246) && dark(185, 246) && !dark(189, 246));
        assert!(dark(202, 248) && !dark(207, 248) && dark(214, 248));
        for x in 262..370 {
            assert_eq!(dark(x, 244), dark(x, 284), "top dash at {x}");
        }
        for y in (240..320).step_by(16) {
            let min = (y..y + 16)
                .flat_map(|row| (0..176).map(move |x| (x, row)))
                .map(|(x, row)| image.get_pixel(x, row).0[0])
                .min()
                .unwrap();
            assert!((125..=130).contains(&min), "decoration {y}: {min}");
        }
        Ok(())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod text_shadow_tests {
    use super::*;
    use gpui::{
        AtlasKey, ContentMask, MonochromeSprite, PlatformHeadlessRenderer, Quad, RenderSvgParams,
        TransformationMatrix, blur_glyph_coverage, point, rgb, size,
    };
    use std::borrow::Cow;

    /// A blurred `text-shadow` tile is linear coverage and composites as it is: the glyph contrast
    /// and gamma correction would darken its tail.
    #[test]
    fn a_blurred_text_shadow_composites_its_coverage_unaltered() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let glyph = size(DevicePixels(6), DevicePixels(6));
        let (tile_size, coverage) = blur_glyph_coverage(glyph, &[255; 36], 2.5);
        let tile = renderer
            .sprite_atlas()
            .get_or_insert_with(
                AtlasKey::Svg(RenderSvgParams {
                    path: "text-shadow-coverage".into(),
                    size: tile_size,
                }),
                &mut || Ok(Some((tile_size, Cow::Borrowed(coverage.as_slice())))),
            )?
            .context("shadow tile was not allocated")?;
        let frame = Bounds::new(
            point(ScaledPixels(0.), ScaledPixels(0.)),
            size(ScaledPixels(32.), ScaledPixels(32.)),
        );
        let mut scene = Scene::default();
        scene.insert_primitive(Quad {
            bounds: frame,
            background: rgb(0xffffff).into(),
            content_mask: ContentMask::rect(frame),
            ..Default::default()
        });
        scene.insert_primitive(MonochromeSprite {
            order: 0,
            raw_coverage: true.into(),
            tile,
            bounds: Bounds::new(
                point(ScaledPixels(5.), ScaledPixels(5.)),
                tile_size.map(|side| ScaledPixels(side.0 as f32)),
            ),
            content_mask: ContentMask::rect(frame),
            color: rgb(0x000000).into(),
            transformation: TransformationMatrix::unit(),
            animation: gpui::SpriteAnimationId::NONE,
            pad: 0,
        });
        scene.finish();
        let image =
            renderer.render_scene_to_image(&scene, size(DevicePixels(32), DevicePixels(32)))?;

        let width = tile_size.width.0 as u32;
        for y in 0..tile_size.height.0 as u32 {
            for x in 0..width {
                let expected = 255 - coverage[(y * width + x) as usize];
                let actual = image.get_pixel(x + 5, y + 5).0;
                assert!(
                    actual[..3]
                        .iter()
                        .all(|channel| channel.abs_diff(expected) <= 2),
                    "({x}, {y}): {actual:?}, expected {expected}"
                );
            }
        }
        Ok(())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod sprite_gutter_tests {
    use super::*;
    use gpui::{
        AtlasKey, ContentMask, MonochromeSprite, PlatformHeadlessRenderer, Quad, RenderSvgParams,
        TransformationMatrix, point, rgb, size,
    };
    use std::borrow::Cow;

    /// Bilinear coverage of a run of full texels from `start` to `end` with transparent texels
    /// beyond, at pixel centre `c`.
    fn coverage(c: f32, start: f32, end: f32) -> f32 {
        let inside = |x: f32| (start..end).contains(&x);
        let u = c - start - 0.5;
        let (i, t) = (u.floor(), u - u.floor());
        let at = |k: f32| if inside(start + k + 0.5) { 1. } else { 0. };
        at(i) * (1. - t) + at(i + 1.) * t
    }

    /// A sprite moved by a fraction of a pixel is resampled whole: its edge texels fade out past
    /// the quad as they would over a transparent gutter, so the ink moves by exactly the shift.
    #[test]
    fn a_translated_sprite_draws_its_edges_as_bilinear_over_a_transparent_gutter() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let side = size(DevicePixels(4), DevicePixels(4));
        let tile = renderer
            .sprite_atlas()
            .get_or_insert_with(
                AtlasKey::Svg(RenderSvgParams {
                    path: "gutter-coverage".into(),
                    size: side,
                }),
                &mut || Ok(Some((side, Cow::Borrowed([255u8; 16].as_slice())))),
            )?
            .context("tile was not allocated")?;
        let frame = Bounds::new(
            point(ScaledPixels(0.), ScaledPixels(0.)),
            size(ScaledPixels(16.), ScaledPixels(16.)),
        );
        let shift = (0.3, 0.6);
        let mut scene = Scene::default();
        scene.insert_primitive(Quad {
            bounds: frame,
            background: rgb(0xffffff).into(),
            content_mask: ContentMask::rect(frame),
            ..Default::default()
        });
        scene.insert_primitive(MonochromeSprite {
            order: 0,
            raw_coverage: true.into(),
            tile,
            bounds: Bounds::new(
                point(ScaledPixels(5.), ScaledPixels(5.)),
                size(ScaledPixels(4.), ScaledPixels(4.)),
            ),
            content_mask: ContentMask::rect(frame),
            color: rgb(0x000000).into(),
            transformation: TransformationMatrix {
                rotation_scale: [[1., 0.], [0., 1.]],
                translation: [shift.0, shift.1],
            },
            animation: gpui::SpriteAnimationId::NONE,
            pad: 0,
        });
        scene.finish();
        let image =
            renderer.render_scene_to_image(&scene, size(DevicePixels(16), DevicePixels(16)))?;
        for y in 3..12u32 {
            for x in 3..12u32 {
                let expected = coverage(x as f32 + 0.5, 5. + shift.0, 9. + shift.0)
                    * coverage(y as f32 + 0.5, 5. + shift.1, 9. + shift.1);
                let actual = 1. - image.get_pixel(x, y).0[0] as f32 / 255.;
                assert!(
                    (actual - expected).abs() <= 0.02,
                    "({x}, {y}): coverage {actual:.3}, expected {expected:.3}"
                );
            }
        }
        Ok(())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod plain_rect_tests {
    use super::*;
    use gpui::{
        ContentMask, PlatformHeadlessRenderer, Quad, TransformationMatrix, point, rgb, size,
    };

    /// The share of pixel `[p, p + 1)` that `[start, end)` covers.
    fn overlap(p: f32, start: f32, end: f32) -> f32 {
        (end.min(p + 1.) - start.max(p)).clamp(0., 1.)
    }

    /// The coverage of each pixel of a 16x16 frame with a black 4x3 rectangle at (5, 5) under
    /// `translation`.
    fn draw(translation: [f32; 2]) -> Result<Vec<f32>> {
        let frame = Bounds::new(
            point(ScaledPixels(0.), ScaledPixels(0.)),
            size(ScaledPixels(16.), ScaledPixels(16.)),
        );
        let mut scene = Scene::default();
        scene.insert_primitive(Quad {
            bounds: frame,
            background: rgb(0xffffff).into(),
            content_mask: ContentMask::rect(frame),
            ..Default::default()
        });
        scene.insert_primitive(Quad {
            bounds: Bounds::new(
                point(ScaledPixels(5.), ScaledPixels(5.)),
                size(ScaledPixels(4.), ScaledPixels(3.)),
            ),
            background: rgb(0x000000).into(),
            content_mask: ContentMask::rect(frame),
            transformation: TransformationMatrix {
                rotation_scale: [[1., 0.], [0., 1.]],
                translation,
            },
            ..Default::default()
        });
        scene.finish();
        let image = WgpuHeadlessRenderer::new()?
            .render_scene_to_image(&scene, size(DevicePixels(16), DevicePixels(16)))?;
        Ok(image
            .pixels()
            .map(|pixel| 1. - pixel.0[0] as f32 / 255.)
            .collect())
    }

    /// A plain rectangle on the pixel grid is drawn without antialiasing, as before; off it, each
    /// pixel is covered by the share of it the rectangle overlaps, so the rectangle moves by
    /// fractions of a pixel with the text of its layer.
    #[test]
    fn a_plain_rectangle_is_exact_on_the_grid_and_antialiased_off_it() -> Result<()> {
        for translation in [[0., 0.], [2., -1.], [0.3, 0.6], [-0.25, 1.5]] {
            let image = draw(translation)?;
            for y in 0..16 {
                for x in 0..16 {
                    let expected = overlap(x as f32, 5. + translation[0], 9. + translation[0])
                        * overlap(y as f32, 5. + translation[1], 8. + translation[1]);
                    let actual = image[y * 16 + x];
                    let on_grid = translation.iter().all(|t| t.fract() == 0.);
                    let tolerance = if on_grid { 0. } else { 0.02 };
                    assert!(
                        (actual - expected).abs() <= tolerance,
                        "{translation:?} ({x}, {y}): coverage {actual:.3}, expected {expected:.3}"
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod corner_shape_tests {
    use super::*;
    use gpui::PlatformHeadlessRenderer;
    use gpui::corner_shape_fixture::{SIZE, expectations, scene};

    #[test]
    fn corner_shapes_cut_and_fill_where_their_curves_say() -> Result<()> {
        let image = WgpuHeadlessRenderer::new()?.render_scene_to_image(
            &scene(),
            gpui::size(DevicePixels(SIZE.0 as i32), DevicePixels(SIZE.1 as i32)),
        )?;
        for (x, y, expected, what) in expectations() {
            let actual = image.get_pixel(x, y).0;
            assert!(
                actual.iter().zip(expected).all(|(a, e)| a.abs_diff(e) <= 2),
                "{what}: ({x}, {y}) is {actual:?}, expected {expected:?}"
            );
        }
        Ok(())
    }
}
