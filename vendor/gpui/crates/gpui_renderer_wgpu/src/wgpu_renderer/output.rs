use super::backdrop::{TargetTexture, create_target_texture};
use super::shader_bindings as slot;
use bytemuck::Pod;

/// One full-screen triangle sampling the frame in its working colour space.
pub(super) struct Output<P> {
    label: &'static str,
    pub(super) layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    input: Option<(TargetTexture, wgpu::BindGroup)>,
    marker: std::marker::PhantomData<P>,
}

impl<P: Pod> Output<P> {
    pub(super) fn layout(device: &wgpu::Device, label: &'static str) -> wgpu::BindGroupLayout {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: slot::OUTPUT_PARAMS,
                    visibility: fragment,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<P>() as u64),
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

    pub(super) fn new(device: &wgpu::Device, label: &'static str) -> Self {
        Self {
            label,
            layout: Self::layout(device, label),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<P>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            input: None,
            marker: std::marker::PhantomData,
        }
    }

    pub(super) fn scene(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> TargetTexture {
        if let Some((scene, _)) = &self.input
            && scene.texture.width() == width
            && scene.texture.height() == height
            && scene.texture.format() == format
        {
            return scene.clone();
        }
        let scene = create_target_texture(
            device,
            self.label,
            format,
            width,
            height,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(self.label),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: slot::OUTPUT_PARAMS,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: slot::OUTPUT_SCENE,
                    resource: wgpu::BindingResource::TextureView(&scene.view),
                },
            ],
        });
        self.input = Some((scene.clone(), bindings));
        scene
    }

    pub(super) fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        output: &wgpu::TextureView,
        params: &P,
    ) {
        let (_, bindings) = self.input.as_ref().expect("output pass needs its scene");
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(params));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(self.label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(slot::GROUP_GLOBALS, bindings, &[]);
        pass.draw(0..3, 0..1);
    }
}
