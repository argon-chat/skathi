//! Buffers that keep a [`gpui::VnDrawing`]'s items between frames.

use super::*;
use gpui::{
    VN_DRAWING_SLOTS, VN_DRAWING_VIEWS, VnDrawView, VnDrawing, VnGlyphAtlas, VnKept,
    VnPaintedDrawing,
};
use std::sync::Weak;
use wgpu::util::DeviceExt as _;

/// Frames a drawing may be missing from before its buffers are freed.
const IDLE_FRAMES: u32 = 60;
const INDICES: u32 = VN_DRAWING_SLOTS * 6;

#[derive(Default)]
struct Buffer {
    buffer: Option<wgpu::Buffer>,
    synced: u64,
}

impl Buffer {
    fn sync<T: Copy + Default + PartialEq>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        limit: u64,
        kept: &mut VnKept<T>,
    ) -> Result<()> {
        let needed = (size_of_val(kept.data()) as u64).max(256);
        anyhow::ensure!(needed <= limit, "a drawing is too large for this GPU");
        if (self.buffer.as_ref()).is_none_or(|buffer| buffer.size() < needed) {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vn_drawing"),
                size: ((needed + needed / 4).next_multiple_of(65536)).min(limit),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.synced = 0;
        }
        let buffer = self.buffer.as_ref().context("drawing buffer missing")?;
        for range in kept.take_changes(&mut self.synced) {
            let records = &kept.data()[range.start as usize..range.end as usize];
            // SAFETY: the records are `#[repr(C)]` words without padding.
            let bytes = unsafe { WgpuRendererCore::instance_bytes(records) };
            queue.write_buffer(
                buffer,
                u64::from(range.start) * size_of::<T>() as u64,
                bytes,
            );
        }
        Ok(())
    }

    fn entry(&self, binding: u32) -> Result<wgpu::BindGroupEntry<'_>> {
        let buffer = self.buffer.as_ref().context("drawing buffer missing")?;
        Ok(wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        })
    }
}

struct Copied {
    drawing: Weak<VnDrawing>,
    items: Buffer,
    parts: Buffer,
    glyphs: Buffer,
    chunks: Buffer,
    idle: u32,
}

struct Run {
    textures: wgpu::BindGroup,
    chunks: Range<u32>,
}

struct Painted {
    data: wgpu::BindGroup,
    runs: Vec<Run>,
}

struct Atlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    synced: u64,
}

struct Shared {
    data_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    /// Two triangles for each slot of an instance.
    indices: wgpu::Buffer,
}

/// What a renderer holds for the drawings it shows. Empty until one is shown.
#[derive(Default)]
pub(super) struct Drawings {
    copies: FxHashMap<u64, Copied>,
    atlas: Option<Atlas>,
    shared: Option<Shared>,
    /// The frame's drawings, by their place in the scene.
    painted: Vec<Painted>,
}

fn layouts(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::BindGroupLayout) {
    let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let storage = wgpu::BufferBindingType::Storage { read_only: true };
    let data = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("vn_drawing_layout"),
        entries: &[
            buffer(slot::DRAWING_ITEMS, storage),
            buffer(slot::DRAWING_PARTS, storage),
            buffer(slot::DRAWING_GLYPHS, storage),
            buffer(slot::DRAWING_CHUNKS, storage),
            buffer(slot::DRAWING_VIEWS, wgpu::BufferBindingType::Uniform),
        ],
    });
    let texture = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let textures = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("vn_drawing_textures_layout"),
        entries: &[
            texture(slot::DRAWING_TEXTURE_GLYPHS),
            wgpu::BindGroupLayoutEntry {
                binding: slot::DRAWING_TEXTURE_SAMPLER,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            texture(slot::DRAWING_TEXTURE_IMAGE0),
            texture(slot::DRAWING_TEXTURE_IMAGE1),
            texture(slot::DRAWING_TEXTURE_IMAGE2),
            texture(slot::DRAWING_TEXTURE_IMAGE3),
        ],
    });
    (data, textures)
}

impl Drawings {
    fn shared(&mut self, device: &wgpu::Device) -> &Shared {
        self.shared.get_or_insert_with(|| {
            let (data_layout, texture_layout) = layouts(device);
            let indices: Vec<u16> = (0..VN_DRAWING_SLOTS as u16)
                .flat_map(|slot| [0, 1, 2, 2, 1, 3].map(|corner| slot * 4 + corner))
                .collect();
            Shared {
                data_layout,
                texture_layout,
                indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("vn_drawing_indices"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX,
                }),
            }
        })
    }

    fn sync_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        glyphs: &mut VnGlyphAtlas,
    ) -> wgpu::TextureView {
        let (width, height) = (VnGlyphAtlas::WIDTH, glyphs.height());
        let atlas = match self.atlas.take() {
            Some(atlas) if atlas.texture.height() == height => atlas,
            _ => {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("vn_drawing_glyphs"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&Default::default());
                Atlas {
                    texture,
                    view,
                    synced: 0,
                }
            }
        };
        let atlas = self.atlas.insert(atlas);
        for [x, y, w, h] in glyphs.take_changes(&mut atlas.synced) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &atlas.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &glyphs.pixels()[(y * width + x) as usize..],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        atlas.view.clone()
    }
}

impl WgpuRendererCore {
    /// Copies what changed in the drawings of this frame. wgpu orders these writes after the
    /// frames already submitted.
    pub(super) fn sync_drawings(&mut self, scene: &Scene) -> Result<()> {
        let mut drawings = std::mem::take(&mut self.drawings);
        drawings.painted.clear();
        drawings.copies.retain(|_, copy| {
            copy.idle += 1;
            copy.idle < IDLE_FRAMES && copy.drawing.strong_count() > 0
        });
        if scene.vn_drawings.is_empty() {
            if !drawings.copies.is_empty() {
                self.drawings = drawings;
            }
            return Ok(());
        }
        for painted in &scene.vn_drawings {
            let ready = self.sync_drawing(&mut drawings, painted)?;
            drawings.painted.push(ready);
        }
        self.drawings = drawings;
        self.vn_drawing_pipeline();
        Ok(())
    }

    fn sync_drawing(&self, drawings: &mut Drawings, painted: &VnPaintedDrawing) -> Result<Painted> {
        let (device, queue) = (&*self.resources.device, &*self.resources.queue);
        let limits = device.limits();
        let limit = (limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        let id = painted.drawing.id();
        let mut state = painted.drawing.lock();
        let copy = drawings.copies.entry(id).or_insert_with(|| Copied {
            drawing: Arc::downgrade(&painted.drawing),
            items: Buffer::default(),
            parts: Buffer::default(),
            glyphs: Buffer::default(),
            chunks: Buffer::default(),
            idle: 0,
        });
        copy.idle = 0;
        copy.items.sync(device, queue, limit, &mut state.items)?;
        copy.parts.sync(device, queue, limit, &mut state.parts)?;
        copy.glyphs.sync(device, queue, limit, &mut state.table)?;
        copy.chunks.sync(device, queue, limit, &mut state.chunks)?;

        // The shader declares a uniform array of all of them.
        let mut records = state.views(painted);
        records.resize(VN_DRAWING_VIEWS, VnDrawView::default());
        let views = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("vn_drawing_views"),
            // SAFETY: the records are `#[repr(C)]` words without padding.
            contents: unsafe { Self::instance_bytes(&records) },
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let glyphs = drawings.sync_atlas(device, queue, &mut painted.glyphs.lock());
        drawings.shared(device);
        let shared = drawings
            .shared
            .as_ref()
            .context("drawing layouts missing")?;
        let copy = &drawings.copies[&id];
        let data = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vn_drawing_bind_group"),
            layout: &shared.data_layout,
            entries: &[
                copy.items.entry(slot::DRAWING_ITEMS)?,
                copy.parts.entry(slot::DRAWING_PARTS)?,
                copy.glyphs.entry(slot::DRAWING_GLYPHS)?,
                copy.chunks.entry(slot::DRAWING_CHUNKS)?,
                wgpu::BindGroupEntry {
                    binding: slot::DRAWING_VIEWS,
                    resource: views.as_entire_binding(),
                },
            ],
        });
        let runs = (state.runs.iter())
            .map(|run| {
                // A slot without an image is never read, so the glyphs fill it.
                let images = run.images.map(|id| {
                    id.and_then(|id| self.atlas.get_texture_info(id))
                        .map_or_else(|| glyphs.clone(), |info| info.view)
                });
                let texture = |binding, view| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                };
                Run {
                    textures: device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("vn_drawing_textures"),
                        layout: &shared.texture_layout,
                        entries: &[
                            texture(slot::DRAWING_TEXTURE_GLYPHS, &glyphs),
                            wgpu::BindGroupEntry {
                                binding: slot::DRAWING_TEXTURE_SAMPLER,
                                resource: wgpu::BindingResource::Sampler(
                                    &self.resources.atlas_sampler,
                                ),
                            },
                            texture(slot::DRAWING_TEXTURE_IMAGE0, &images[0]),
                            texture(slot::DRAWING_TEXTURE_IMAGE1, &images[1]),
                            texture(slot::DRAWING_TEXTURE_IMAGE2, &images[2]),
                            texture(slot::DRAWING_TEXTURE_IMAGE3, &images[3]),
                        ],
                    }),
                    chunks: run.chunks.clone(),
                }
            })
            .collect();
        Ok(Painted { data, runs })
    }

    pub(super) fn draw_drawing(&self, index: usize, pass: &mut wgpu::RenderPass<'_>) {
        let (Some(painted), Some(shared)) =
            (self.drawings.painted.get(index), &self.drawings.shared)
        else {
            return;
        };
        pass.set_pipeline(self.vn_drawing_pipeline());
        pass.set_bind_group(
            slot::GROUP_GLOBALS,
            &self.resources().globals_bind_group,
            &[],
        );
        pass.set_bind_group(slot::GROUP_INSTANCES, &painted.data, &[]);
        pass.set_index_buffer(shared.indices.slice(..), wgpu::IndexFormat::Uint16);
        for run in &painted.runs {
            pass.set_bind_group(slot::GROUP_TEXTURES, &run.textures, &[]);
            pass.draw_indexed(0..INDICES, 0, run.chunks.clone());
        }
    }

    /// Built with the renderer when the program has elements that draw, else by the first drawing.
    pub(super) fn vn_drawing_pipeline(&self) -> &wgpu::RenderPipeline {
        let resources = self.resources();
        resources.pipelines.vn_drawings.get_or_init(|| {
            let name = "vn_drawing";
            let set = self.shaders.set().expect("wgpu renderer shader set");
            let (vertex, fragment) =
                PipelineShader::from_set(set, name).modules(&resources.device, name);
            let (data, textures) = layouts(&resources.device);
            Self::create_pipeline(
                &resources.device,
                name,
                (&format!("{name}_vertex"), &vertex),
                (&format!("{name}_fragment"), &fragment),
                &resources.bind_group_layouts.globals,
                &data,
                Some(&textures),
                &[Some(Self::color_target(
                    self.target_format,
                    self.alpha_mode,
                ))],
                wgpu::PrimitiveTopology::TriangleList,
            )
        })
    }
}
