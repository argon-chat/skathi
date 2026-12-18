use super::WgpuRendererCore;
use super::backdrop::{
    ShaderModules, TargetTexture, capture_validation, create_target_texture, pipeline_layout,
    render_pipeline,
};
use super::shader_bindings as slot;
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use gpui::HdrOutput;

/// The surface and scene format of an HDR window.
pub(super) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct HdrParams {
    sdr_white: f32,
    premultiplied: u32,
    /// The display's current headroom, sRGB-encoded; without one, the headroom the window asked
    /// for.
    light_limit: f32,
    pad: u32,
}

/// vue-native fork: the live headroom as the output pass takes it, sRGB-encoded; without one,
/// the headroom the window asked for. Never below SDR white, and SDR white for a headroom that is
/// not a finite number.
fn light_limit(live_headroom: Option<f32>, asked: f32) -> f32 {
    let headroom = live_headroom.unwrap_or(asked);
    gpui::vn_srgb_encode(if headroom.is_finite() {
        headroom.max(1.0)
    } else {
        1.0
    })
}

/// The scene blends into a half-float target in sRGB-encoded space, as on an
/// 8-bit surface, and one pass linearises it into the surface.
pub(super) struct HdrState {
    output: HdrOutput,
    layout: wgpu::BindGroupLayout,
    pub(super) pipeline: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    scene: Option<TargetTexture>,
}

impl HdrState {
    fn pipeline(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        shaders: &gpui::RenderShaders,
    ) -> Result<wgpu::RenderPipeline> {
        capture_validation(device, || {
            // The fullscreen HDR pass uses no instance data on either transport.
            let mut modules = ShaderModules::new(device, shaders);
            render_pipeline(
                device,
                "hdr_output",
                &pipeline_layout(device, "hdr_output_layout", &[layout]),
                &modules.stage("hdr_output_vertex"),
                &modules.stage("hdr_output_fragment"),
                HDR_FORMAT,
                None,
            )
        })
    }

    fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hdr_output_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: slot::OUTPUT_PARAMS,
                    visibility: fragment,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: slot::OUTPUT_SCENE,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        })
    }

    fn new(
        device: &wgpu::Device,
        output: HdrOutput,
        shaders: &gpui::RenderShaders,
    ) -> Result<Self> {
        let layout = Self::layout(device);
        let pipeline = Self::pipeline(device, &layout, shaders)?;
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hdr_output_params"),
            size: size_of::<HdrParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            output,
            layout,
            pipeline,
            params,
            scene: None,
        })
    }
}

impl WgpuRendererCore {
    pub(super) fn replacement_hdr_pipeline(
        &self,
        shaders: &gpui::RenderShaders,
    ) -> Result<Option<wgpu::RenderPipeline>> {
        let device = &self.resources.device;
        if let Some(state) = &self.hdr {
            return HdrState::pipeline(device, &state.layout, shaders).map(Some);
        }
        // A later SDR -> HDR switch must not discover a broken stage. WebGL2
        // need not support a half-float render target.
        if !self.uses_texture_instance_data {
            HdrState::pipeline(device, &HdrState::layout(device), shaders)?;
        }
        Ok(None)
    }

    /// Switches the frame between the surface's own format and half float;
    /// `false` leaves it as it was.
    pub(super) fn set_hdr_output(
        &mut self,
        output: Option<HdrOutput>,
        alpha_mode: wgpu::CompositeAlphaMode,
    ) -> bool {
        match (output, &mut self.hdr) {
            (Some(output), Some(state)) => {
                state.output = output;
                return true;
            }
            (None, None) => return true,
            _ => {}
        }
        self.hdr = match output {
            Some(output) => match HdrState::new(&self.resources.device, output, &self.shaders) {
                Ok(state) => Some(Box::new(state)),
                Err(error) => {
                    log::error!("HDR output is unavailable: {error:#}");
                    return false;
                }
            },
            None => None,
        };
        self.target_format = if self.hdr.is_some() {
            HDR_FORMAT
        } else {
            self.sdr_format
        };
        self.rebuild_pipelines(self.target_format, alpha_mode);
        self.resources.backdrop = Default::default();
        self.resources.vn_layers = Default::default();
        self.warm_backdrop();
        true
    }

    /// The target an HDR frame draws its scene into, sized like the output.
    pub(super) fn hdr_scene(&mut self, width: u32, height: u32) -> Option<TargetTexture> {
        let state = self.hdr.as_mut()?;
        if state
            .scene
            .as_ref()
            .is_none_or(|scene| scene.texture.width() != width || scene.texture.height() != height)
        {
            state.scene = Some(create_target_texture(
                &self.resources.device,
                "hdr_scene",
                HDR_FORMAT,
                width,
                height,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            ));
        }
        state.scene.clone()
    }

    pub(super) fn draw_hdr_output(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        output: &wgpu::TextureView,
        premultiplied: bool,
    ) {
        let Some(state) = &self.hdr else {
            return;
        };
        let device = &self.resources.device;
        self.resources.queue.write_buffer(
            &state.params,
            0,
            bytemuck::bytes_of(&HdrParams {
                sdr_white: state.output.sdr_white,
                premultiplied: premultiplied as u32,
                light_limit: light_limit(self.live_headroom, state.output.content_headroom),
                pad: 0,
            }),
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hdr_output"),
            layout: &state.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: slot::OUTPUT_PARAMS,
                    resource: state.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: slot::OUTPUT_SCENE,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("hdr_output"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&state.pipeline);
        pass.set_bind_group(slot::GROUP_GLOBALS, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
