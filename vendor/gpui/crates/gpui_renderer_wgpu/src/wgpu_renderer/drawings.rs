//! Buffers that keep a [`gpui::VnDrawing`]'s items between frames.

use super::*;
use gpui::{
    VN_DRAWING_COPIED, VN_DRAWING_SLOTS, VN_DRAWING_VIEWS, VnDrawTexture, VnDrawView, VnDrawing,
    VnGlyphAtlas, VnImagePages, VnKept, VnPaintedDrawing,
};
use parking_lot::Mutex;
use std::sync::Weak;
use wgpu::util::DeviceExt as _;

/// Frames a drawing may be missing from before its buffers are freed.
const IDLE_FRAMES: u32 = 60;
const INDICES: u32 = VN_DRAWING_SLOTS * 6;

/// The bytes of a row of the buffer, which the shader reads as `uint4`.
const ROW: u64 = 16;

/// The place of one kind of records in the buffer of a drawing, in bytes.
#[derive(Clone, Copy, Default)]
struct Region {
    start: u64,
    room: u64,
    synced: u64,
}

impl Region {
    fn sync<T: Copy + Default + PartialEq>(
        &mut self,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        kept: &mut VnKept<T>,
    ) {
        for range in kept.take_changes(&mut self.synced) {
            let records = &kept.data()[range.start as usize..range.end as usize];
            // SAFETY: the records are `#[repr(C)]` words without padding.
            let bytes = unsafe { WgpuRendererCore::instance_bytes(records) };
            let at = u64::from(range.start) * size_of::<T>() as u64;
            queue.write_buffer(buffer, self.start + at, bytes);
        }
    }
}

struct Copied {
    drawing: Weak<VnDrawing>,
    buffer: Option<wgpu::Buffer>,
    /// The items, then the parts, the glyphs and the chunks.
    regions: [Region; 4],
    idle: u32,
}

/// Regions for records of these sizes, with room to grow unless `limit` leaves none.
fn regions(needed: [u64; 4], limit: u64) -> Result<([Region; 4], u64)> {
    let roomy = needed.map(|bytes| (bytes + bytes / 4).max(1).next_multiple_of(16384));
    let tight = needed.map(|bytes| bytes.max(1).next_multiple_of(ROW));
    let rooms = match roomy.iter().sum::<u64>() <= limit {
        true => roomy,
        false => tight,
    };
    let mut end = 0;
    let regions = rooms.map(|room| {
        let start = end;
        end += room;
        Region {
            start,
            room,
            synced: 0,
        }
    });
    anyhow::ensure!(end <= limit, "a drawing is too large for this GPU");
    Ok((regions, end))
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

struct Image {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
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
    images: FxHashMap<u64, Image>,
    images_synced: u64,
    /// Whose textures `images` are.
    image_pages: Weak<Mutex<VnImagePages>>,
    shared: Option<Shared>,
    /// The frame's drawings, by their place in the scene; `None` for one that is not copied yet.
    painted: Vec<Option<Painted>>,
    /// The bytes copied for this frame so far.
    copied: u64,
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

    /// Lets go of the textures no image is in any more.
    fn purge_images(&mut self) {
        if self.images.is_empty() {
            return;
        }
        let pages = self.image_pages.upgrade();
        let live: Vec<u64> = pages.map_or(Vec::new(), |pages| {
            pages.lock().pages().map(|page| page.id).collect()
        });
        self.images.retain(|id, _| live.contains(id));
    }

    fn meet_images(&mut self, pages: &Arc<Mutex<VnImagePages>>) {
        if self.image_pages.as_ptr() != Arc::as_ptr(pages) {
            self.image_pages = Arc::downgrade(pages);
            self.images.clear();
            self.images_synced = 0;
        }
    }

    /// Copies what this frame has to of the images.
    fn sync_images(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pages: &Arc<Mutex<VnImagePages>>,
    ) {
        let mut own = pages.lock();
        for page in own.pages() {
            self.images.entry(page.id).or_insert_with(|| {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("vn_drawing_images"),
                    size: wgpu::Extent3d {
                        width: page.width,
                        height: page.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: page.levels,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&Default::default());
                Image { texture, view }
            });
        }
        let images = &self.images;
        let done = own.take_changes(|rows| {
            let Some(image) = images.get(&rows.page) else {
                return Ok(());
            };
            let [x, y, width, height] = rows.rect;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &image.texture,
                    mip_level: rows.level,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                rows.bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(rows.pitch),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            Ok::<_, std::convert::Infallible>(())
        });
        done.unwrap_or_else(|never| match never {})
    }
}

impl WgpuRendererCore {
    /// Copies what changed in the drawings of this frame. wgpu orders these writes after the
    /// frames already submitted.
    pub(super) fn sync_drawings(&mut self, scene: &Scene) {
        let mut drawings = std::mem::take(&mut self.drawings);
        drawings.painted.clear();
        drawings.copied = 0;
        drawings.copies.retain(|_, copy| {
            copy.idle += 1;
            copy.idle < IDLE_FRAMES && copy.drawing.strong_count() > 0
        });
        drawings.purge_images();
        if scene.vn_drawings.is_empty() {
            if !drawings.copies.is_empty() {
                self.drawings = drawings;
            }
            return;
        }
        if self.vn_drawing_pipeline().is_none() {
            for painted in &scene.vn_drawings {
                painted.drawing.lock().give_up();
            }
            return;
        }
        for painted in &scene.vn_drawings {
            drawings.meet_images(&painted.images);
            let synced = &mut drawings.images_synced;
            painted.drawing.lock().follow_pictures(painted, synced);
        }
        let (device, queue) = (&*self.resources.device, &*self.resources.queue);
        drawings.sync_images(device, queue, &scene.vn_drawings[0].images);
        for painted in &scene.vn_drawings {
            let ready = self
                .sync_drawing(&mut drawings, painted)
                .unwrap_or_else(|error| {
                    // Without its copy it is not drawn, and the next frame starts from nothing.
                    log::error!("a drawing was not copied to the GPU: {error:#}");
                    drawings.copies.remove(&painted.drawing.id());
                    None
                });
            drawings.painted.push(ready);
        }
        self.drawings = drawings;
    }

    fn sync_drawing(
        &self,
        drawings: &mut Drawings,
        painted: &VnPaintedDrawing,
    ) -> Result<Option<Painted>> {
        let (device, queue) = (&*self.resources.device, &*self.resources.queue);
        let limits = device.limits();
        let limit = (limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        let id = painted.drawing.id();
        let mut state = painted.drawing.lock();
        let copy = drawings.copies.entry(id).or_insert_with(|| Copied {
            drawing: Arc::downgrade(&painted.drawing),
            buffer: None,
            regions: Default::default(),
            idle: 0,
        });
        copy.idle = 0;
        let needed = [
            size_of_val(state.items.data()) as u64,
            size_of_val(state.parts.data()) as u64,
            size_of_val(state.table.data()) as u64,
            size_of_val(state.chunks.data()) as u64,
        ];
        let fits = copy.buffer.is_some()
            && (needed.iter().zip(&copy.regions)).all(|(bytes, region)| *bytes <= region.room);
        let owed = match fits {
            true => {
                state.items.owed(copy.regions[0].synced)
                    + state.parts.owed(copy.regions[1].synced)
                    + state.table.owed(copy.regions[2].synced)
                    + state.chunks.owed(copy.regions[3].synced)
            }
            false => needed.iter().sum(),
        };
        if drawings.copied > 0 && drawings.copied + owed > VN_DRAWING_COPIED {
            state.put_off();
            return Ok(None);
        }
        drawings.copied += owed;
        if !fits {
            let (regions, size) = regions(needed, limit)?;
            copy.regions = regions;
            copy.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vn_drawing"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let buffer = copy.buffer.as_ref().context("drawing buffer missing")?;
        let [items, parts, glyphs, chunks] = &mut copy.regions;
        items.sync(queue, buffer, &mut state.items);
        parts.sync(queue, buffer, &mut state.parts);
        glyphs.sync(queue, buffer, &mut state.table);
        chunks.sync(queue, buffer, &mut state.chunks);

        // The shader declares a uniform array of all of them.
        let mut records = state.views(painted);
        records.resize(VN_DRAWING_VIEWS, VnDrawView::default());
        // SAFETY: the records are `#[repr(C)]` words without padding.
        let mut contents = unsafe { Self::instance_bytes(&records) }.to_vec();
        let rows = [parts.start, glyphs.start, chunks.start, 0].map(|at| (at / ROW) as u32);
        contents.extend_from_slice(bytemuck::bytes_of(&rows));
        let views = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("vn_drawing_views"),
            contents: &contents,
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
                wgpu::BindGroupEntry {
                    binding: slot::DRAWING_ITEMS,
                    resource: (copy.buffer.as_ref())
                        .context("drawing buffer missing")?
                        .as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: slot::DRAWING_VIEWS,
                    resource: views.as_entire_binding(),
                },
            ],
        });
        let runs = (state.runs.iter())
            .map(|run| {
                // A slot without an image is never read, so the glyphs fill it.
                let images = run.images.map(|texture| {
                    let view = texture.and_then(|texture| match texture {
                        VnDrawTexture::Atlas(id) => {
                            self.atlas.get_texture_info(id).map(|info| info.view)
                        }
                        VnDrawTexture::Page(id) => {
                            drawings.images.get(&id).map(|image| image.view.clone())
                        }
                    });
                    view.unwrap_or_else(|| glyphs.clone())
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
        Ok(Some(Painted { data, runs }))
    }

    pub(super) fn draw_drawing(&self, index: usize, pass: &mut wgpu::RenderPass<'_>) {
        let (Some(Some(painted)), Some(shared), Some(pipeline)) = (
            self.drawings.painted.get(index),
            &self.drawings.shared,
            self.vn_drawing_pipeline(),
        ) else {
            return;
        };
        pass.set_pipeline(pipeline);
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
    /// `None` on a GPU that refuses it: drawings are then left out, and the rest of the window is
    /// drawn.
    pub(super) fn vn_drawing_pipeline(&self) -> Option<&wgpu::RenderPipeline> {
        let resources = self.resources();
        let made = resources.pipelines.vn_drawings.get_or_init(|| {
            let scope = (resources.device).push_error_scope(wgpu::ErrorFilter::Validation);
            let internal = (resources.device).push_error_scope(wgpu::ErrorFilter::Internal);
            let name = "vn_drawing";
            let set = self.shaders.set().expect("wgpu renderer shader set");
            let (vertex, fragment) =
                PipelineShader::from_set(set, name).modules(&resources.device, name);
            let (data, textures) = layouts(&resources.device);
            let pipeline = Self::create_pipeline(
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
            );
            let (internal, validation) = (internal.pop(), scope.pop());
            match gpui::block_on(async move { internal.await.or(validation.await) }) {
                None => Some(pipeline),
                Some(error) => {
                    log::error!("this GPU cannot draw the pictures of native elements: {error}");
                    None
                }
            }
        });
        made.as_ref()
    }
}
