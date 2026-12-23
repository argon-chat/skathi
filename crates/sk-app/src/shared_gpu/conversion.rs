//! Converts a canvas's premultiplied RGBA/BGRA into the atlas's straight BGRA on the WebGPU device.
use sk_runtime::redjs_webgpu::precompiled;

pub(crate) static CANVAS_CONVERSION: precompiled::Precompiled = precompiled::Precompiled {
    label: "canvas atlas alpha conversion",
    wgsl: include_str!("canvas-conversion.wgsl"),
    dxil: include_bytes!("canvas-conversion.dxil"),
    entries: &["vertex", "opaque", "premultiplied"],
};

pub(crate) struct Conversion {
    pub layout: wgpu::BindGroupLayout,
    pub opaque: wgpu::RenderPipeline,
    pub premultiplied: wgpu::RenderPipeline,
}

impl Conversion {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let (opaque, premultiplied) = precompiled::build(device, &CANVAS_CONVERSION, |modules| {
            let pipeline = |entry| {
                let (vertex, vertex_entry) = modules.stage("vertex");
                let (fragment, fragment_entry) = modules.stage(entry);
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("GPU canvas -> straight BGRA atlas"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: vertex,
                        entry_point: Some(vertex_entry),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: fragment,
                        entry_point: Some(fragment_entry),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::Bgra8Unorm,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
            (pipeline("opaque"), pipeline("premultiplied"))
        });
        Self {
            layout,
            opaque,
            premultiplied,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use sk_runtime::redjs_webgpu::backend;
    use wgpu::util::DeviceExt;

    #[test]
    fn the_shipped_dxil_was_built_from_the_shipped_wgsl() {
        // Otherwise: bun run runtime-shaders.
        assert!(CANVAS_CONVERSION.is_current());
    }

    /// Taken by the tests that make D3D12 instances: one forces a shader model, and an instance with
    /// the debug layer removes the devices made before it.
    pub static DX12: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A D3D12 device that takes passthrough shaders, on an instance configured as `shaders` says.
    fn dx12_device(shaders: &backend::Dx12Shaders) -> Option<(wgpu::Device, wgpu::Queue)> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::DX12;
        backend::configure_dx12_with(&mut descriptor, shaders);
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::PASSTHROUGH_SHADERS,
            ..Default::default()
        }))
        .unwrap();
        let passthrough = device
            .features()
            .contains(wgpu::Features::PASSTHROUGH_SHADERS);
        passthrough.then_some((device, queue))
    }

    /// Whether the D3D12 device runs shader model 6.0, the model of the shipped DXIL.
    fn runs_shader_model_6_0(device: &wgpu::Device) -> bool {
        use windows::Win32::Graphics::Direct3D12 as d3d;
        // SAFETY: the raw device is only queried, and the guard keeps it alive meanwhile.
        let Some(hal) = (unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }) else {
            return false;
        };
        let mut data = d3d::D3D12_FEATURE_DATA_SHADER_MODEL {
            HighestShaderModel: d3d::D3D_SHADER_MODEL_6_0,
        };
        // SAFETY: `data` is the struct D3D12_FEATURE_SHADER_MODEL takes, with its size.
        let queried = unsafe {
            hal.raw_device().CheckFeatureSupport(
                d3d::D3D12_FEATURE_SHADER_MODEL,
                std::ptr::from_mut(&mut data).cast(),
                std::mem::size_of_val(&data) as u32,
            )
        };
        queried.is_ok() && data.HighestShaderModel.0 >= d3d::D3D_SHADER_MODEL_6_0.0
    }

    #[test]
    fn canvases_convert_from_the_precompiled_dxil() {
        let _dx12 = DX12.lock().unwrap_or_else(|e| e.into_inner());
        let shaders = backend::Dx12Shaders {
            dxc: None,
            shader_model: None,
        };
        let Some((device, queue)) = dx12_device(&shaders) else {
            eprintln!("skipped: no D3D12 adapter that takes passthrough shaders");
            return;
        };
        if !runs_shader_model_6_0(&device) {
            eprintln!("skipped: the D3D12 adapter does not run shader model 6.0");
            return;
        }
        assert!(precompiled::build(&device, &CANVAS_CONVERSION, |m| m.is_dxil()));
        assert_eq!(
            converted(&device, &queue),
            ([32, 64, 128, 128], [16, 32, 64, 255])
        );
    }

    #[test]
    fn canvases_convert_at_a_forced_shader_model_without_a_dxc() {
        let _dx12 = DX12.lock().unwrap_or_else(|e| e.into_inner());
        let _forced = backend::ForcedShaderModelReset::new();
        let shaders = backend::Dx12Shaders {
            dxc: None,
            shader_model: backend::shader_model("6.0"),
        };
        if !shaders.forces_shader_model() {
            eprintln!("skipped: a dxcompiler.dll is found, so no shader model is forced");
            return;
        }
        let Some((device, queue)) = dx12_device(&shaders) else {
            eprintln!("skipped: no D3D12 adapter that takes passthrough shaders");
            return;
        };
        assert_eq!(
            converted(&device, &queue),
            ([32, 64, 128, 128], [16, 32, 64, 255])
        );
    }

    /// The first pixel of a canvas of (64, 32, 16, 128), converted premultiplied and opaque.
    fn converted(device: &wgpu::Device, queue: &wgpu::Queue) -> ([u8; 4], [u8; 4]) {
        let conversion = Conversion::new(device);
        let size = wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        };
        let texture = |format, usage| wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        };
        let canvas = device.create_texture_with_data(
            queue,
            &texture(
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            ),
            Default::default(),
            &[64, 32, 16, 128].repeat(16),
        );
        let canvas_view = canvas.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &conversion.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&canvas_view),
            }],
        });
        let convert = |pipeline: &wgpu::RenderPipeline| {
            let output = device.create_texture(&texture(
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            ));
            let view = output.create_view(&Default::default());
            let read = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 256 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, Some(&group), &[]);
                pass.draw(0..3, 0..1);
            }
            encoder.copy_texture_to_buffer(
                output.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(256),
                        rows_per_image: None,
                    },
                },
                size,
            );
            queue.submit([encoder.finish()]);
            read.slice(..)
                .map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let pixels = read.slice(..).get_mapped_range().unwrap();
            [pixels[0], pixels[1], pixels[2], pixels[3]]
        };
        (
            convert(&conversion.premultiplied),
            convert(&conversion.opaque),
        )
    }
}
