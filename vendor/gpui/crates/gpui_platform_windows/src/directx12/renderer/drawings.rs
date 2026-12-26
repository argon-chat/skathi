//! Buffers that keep a [`gpui::VnDrawing`]'s items between frames.
//!
//! Changes are copied on the frame's own command list, so the queue orders them after the draws
//! of the frames in flight: an item is never overwritten while one of those reads it.

use super::*;
use crate::directx12::device::transitions;
use gpui::{
    VN_DRAWING_COPIED, VN_DRAWING_IMAGES, VN_DRAWING_SLOTS, VnDrawTexture, VnDrawing,
    VnDrawingState, VnGlyphAtlas, VnImagePages, VnKept,
};
use parking_lot::Mutex;
use std::sync::Weak;

/// Frames a drawing may be missing from before its buffers are freed.
const IDLE_FRAMES: u32 = 60;
const INDICES: u32 = VN_DRAWING_SLOTS * 6;

#[derive(Default)]
struct Buffer {
    resource: Option<ID3D12Resource>,
    address: GpuAddress,
    capacity: u64,
    synced: u64,
}

impl Buffer {
    /// The bytes to copy before a draw.
    fn owed<T: std::marker::Copy + Default + PartialEq>(&self, kept: &VnKept<T>) -> u64 {
        match self.capacity < size_of_val(kept.data()) as u64 {
            true => size_of_val(kept.data()) as u64,
            false => kept.owed(self.synced),
        }
    }
}

struct Copy {
    drawing: Weak<VnDrawing>,
    /// Whether it holds what this frame shows.
    current: bool,
    items: Buffer,
    parts: Buffer,
    glyphs: Buffer,
    chunks: Buffer,
    idle: u32,
}

/// What a renderer holds for the drawings it shows. Empty until one is shown.
#[derive(Default)]
pub(super) struct Drawings {
    copies: HashMap<u64, Copy>,
    atlas: Option<AtlasTexture>,
    atlas_synced: u64,
    images: HashMap<u64, AtlasTexture>,
    images_synced: u64,
    /// Whose textures `images` are.
    image_pages: Weak<Mutex<VnImagePages>>,
    /// Two triangles for each slot of an instance.
    indices: Option<ID3D12Resource>,
}

impl Drawings {
    /// Forgets the drawings that are gone or have not been shown for a while.
    pub fn begin_frame(&mut self, shows_none: bool) {
        self.copies.retain(|_, copy| {
            copy.idle += 1;
            copy.idle < IDLE_FRAMES && copy.drawing.strong_count() > 0
        });
        if shows_none && self.copies.is_empty() && self.atlas.is_some() {
            *self = Self::default();
        }
        if !self.images.is_empty() {
            let pages = self.image_pages.upgrade();
            let live: Vec<u64> = pages.map_or(Vec::new(), |pages| {
                pages.lock().pages().map(|page| page.id).collect()
            });
            self.images.retain(|id, _| live.contains(id));
        }
    }
}

fn index_buffer(gpu: &Device) -> Result<ID3D12Resource> {
    let upload = UploadBuffer::new(gpu, u64::from(INDICES) * 2)?;
    let indices: Vec<u16> = (0..VN_DRAWING_SLOTS as u16)
        .flat_map(|slot| [0, 1, 2, 2, 1, 3].map(|corner| slot * 4 + corner))
        .collect();
    // SAFETY: the buffer was made for exactly these indices and stays mapped.
    unsafe { ptr::copy_nonoverlapping(indices.as_ptr(), upload.mapped.cast(), indices.len()) };
    Ok(upload.resource)
}

impl Encoding<'_> {
    /// Copies what changed in the drawings of this frame, ahead of every draw.
    pub(super) fn sync_drawings(&mut self) -> Result<()> {
        let scene = self.scene;
        let mut written = Vec::new();
        let mut copied = 0;
        while let Some(first) = scene.vn_drawings.first() {
            for painted in &scene.vn_drawings {
                self.meet_images(&painted.images);
                let synced = &mut self.drawings.images_synced;
                painted.drawing.lock().follow_pictures(painted, synced);
            }
            if self.sync_images(&first.images, &mut written) {
                break;
            }
        }
        for painted in &scene.vn_drawings {
            let mut state = painted.drawing.lock();
            let mut copy = (self.drawings.copies)
                .remove(&painted.drawing.id())
                .unwrap_or_else(|| Copy {
                    drawing: Arc::downgrade(&painted.drawing),
                    current: false,
                    items: Buffer::default(),
                    parts: Buffer::default(),
                    glyphs: Buffer::default(),
                    chunks: Buffer::default(),
                    idle: 0,
                });
            copy.idle = 0;
            let owed = copy.items.owed(&state.items)
                + copy.parts.owed(&state.parts)
                + copy.glyphs.owed(&state.table)
                + copy.chunks.owed(&state.chunks);
            copy.current = copied == 0 || copied + owed <= VN_DRAWING_COPIED;
            if copy.current {
                copied += owed;
                if let Err(error) = self.sync_copy(&mut copy, &mut state, &mut written) {
                    // Without its copy it is not drawn, and the next frame starts from nothing.
                    log::error!("a drawing was not copied to the GPU: {error:#}");
                    continue;
                }
                self.sync_atlas(&mut painted.glyphs.lock(), &mut written)?;
            } else {
                state.put_off();
            }
            self.drawings.copies.insert(painted.drawing.id(), copy);
        }
        transitions(
            self.list,
            written
                .iter()
                .map(|resource| (resource, D3D12_RESOURCE_STATE_COPY_DEST, SHADER_READ)),
        );
        Ok(())
    }

    fn sync_copy(
        &mut self,
        copy: &mut Copy,
        state: &mut VnDrawingState,
        written: &mut Vec<ID3D12Resource>,
    ) -> Result<()> {
        self.sync_buffer(&mut copy.items, &mut state.items, written)?;
        self.sync_buffer(&mut copy.parts, &mut state.parts, written)?;
        self.sync_buffer(&mut copy.glyphs, &mut state.table, written)?;
        self.sync_buffer(&mut copy.chunks, &mut state.chunks, written)
    }

    fn sync_buffer<T: std::marker::Copy + Default + PartialEq>(
        &mut self,
        buffer: &mut Buffer,
        kept: &mut VnKept<T>,
        written: &mut Vec<ID3D12Resource>,
    ) -> Result<()> {
        let stride = size_of::<T>() as u64;
        let needed = (size_of_val(kept.data()) as u64).max(256);
        if buffer.capacity < needed {
            let capacity = (needed + needed / 4).next_multiple_of(65536);
            let resource = self.gpu.create_buffer(
                capacity,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            )?;
            *buffer = Buffer {
                // SAFETY: the resource is a live buffer.
                address: unsafe { resource.GetGPUVirtualAddress() },
                resource: Some(resource),
                capacity,
                synced: 0,
            };
        }
        let resource = (buffer.resource.clone()).context("D3D12 drawing buffer missing")?;
        retain(&self.retained, resource.clone());
        let ranges = kept.take_changes(&mut buffer.synced);
        if ranges.is_empty() {
            return Ok(());
        }
        // Buffers decay to COMMON between command lists and are promoted by their first use.
        transition(
            self.list,
            &resource,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        for range in ranges {
            let records = &kept.data()[range.start as usize..range.end as usize];
            let address = upload(self.gpu, &self.retained, self.uploads, records)?;
            let source = (self.uploads.buffer.as_ref()).context("D3D12 upload buffer missing")?;
            // SAFETY: both ranges lie in their buffers, which this frame retains.
            unsafe {
                self.list.CopyBufferRegion(
                    &resource,
                    u64::from(range.start) * stride,
                    &source.resource,
                    address - source.address,
                    size_of_val(records) as u64,
                )
            };
        }
        written.push(resource);
        Ok(())
    }

    fn sync_atlas(
        &mut self,
        atlas: &mut VnGlyphAtlas,
        written: &mut Vec<ID3D12Resource>,
    ) -> Result<()> {
        let (width, height) = (VnGlyphAtlas::WIDTH, atlas.height());
        let fresh = !(self.drawings.atlas.as_ref()).is_some_and(|texture| texture.height == height);
        if fresh {
            self.drawings.atlas = Some(AtlasTexture {
                resource: self.gpu.create_texture(
                    width,
                    height,
                    DXGI_FORMAT_R8_UNORM,
                    D3D12_RESOURCE_FLAG_NONE,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )?,
                format: DXGI_FORMAT_R8_UNORM,
                width,
                height,
            });
            self.drawings.atlas_synced = 0;
        }
        let texture = (self.drawings.atlas.clone()).context("D3D12 glyph texture missing")?;
        let resource = texture.resource.clone();
        retain(&self.retained, resource.clone());
        let changes = atlas.take_changes(&mut self.drawings.atlas_synced);
        if changes.is_empty() && !fresh {
            return Ok(());
        }
        if !fresh {
            transition(
                self.list,
                &resource,
                SHADER_READ,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
        }
        for rect in changes {
            let at = (rect[1] * width + rect[0]) as usize;
            self.copy_rows(&texture, 0, rect, &atlas.pixels()[at..], width)?;
        }
        written.push(resource);
        Ok(())
    }

    /// Copies a rectangle into a level of a texture, from rows `stride` bytes apart.
    fn copy_rows(
        &mut self,
        texture: &AtlasTexture,
        level: u32,
        [x, y, w, h]: [u32; 4],
        bytes: &[u8],
        stride: u32,
    ) -> Result<()> {
        let row = w * if texture.format == DXGI_FORMAT_R8_UNORM {
            1
        } else {
            4
        };
        let pitch = row.next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let mut rows = Vec::with_capacity((pitch * h) as usize);
        for line in 0..h {
            rows.extend_from_slice(&bytes[(line * stride) as usize..][..row as usize]);
            rows.resize((pitch * (line + 1)) as usize, 0);
        }
        let alignment = u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT);
        if !self.uploads.cursor.is_multiple_of(alignment) {
            self.uploads.write(self.gpu, &self.retained, &[])?;
        }
        let address = self.uploads.write(self.gpu, &self.retained, &rows)?;
        let source = (self.uploads.buffer.as_ref()).context("D3D12 upload buffer missing")?;
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: address - source.address,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: texture.format,
                Width: w,
                Height: h,
                Depth: 1,
                RowPitch: pitch,
            },
        };
        let from = TextureLocation::placed(&source.resource, footprint);
        let to = TextureLocation::subresource(&texture.resource, level);
        // SAFETY: the rectangle lies in the level and its rows in the upload buffer.
        unsafe {
            self.list
                .CopyTextureRegion(to.raw(), x, y, 0, from.raw(), None)
        };
        Ok(())
    }

    fn meet_images(&mut self, pages: &Arc<Mutex<VnImagePages>>) {
        if self.drawings.image_pages.as_ptr() != Arc::as_ptr(pages) {
            self.drawings.image_pages = Arc::downgrade(pages);
            self.drawings.images.clear();
            self.drawings.images_synced = 0;
        }
    }

    /// Copies what this frame has to of the images. False if one has no room: the drawings have to
    /// follow the pictures again.
    fn sync_images(
        &mut self,
        pages: &Arc<Mutex<VnImagePages>>,
        written: &mut Vec<ID3D12Resource>,
    ) -> bool {
        let mut own = pages.lock();
        let missing: Vec<_> = (own.pages())
            .filter(|page| !self.drawings.images.contains_key(&page.id))
            .collect();
        let mut all = true;
        for page in missing {
            let (width, height) = (page.width, page.height);
            let format = DXGI_FORMAT_R8G8B8A8_UNORM;
            let made = (self.gpu).create_mipped_texture(width, height, page.levels as u16, format);
            let resource = match made {
                Ok(resource) => resource,
                Err(error) => {
                    own.refuse(page.id, &error);
                    all = false;
                    continue;
                }
            };
            retain(&self.retained, resource.clone());
            written.push(resource.clone());
            let texture = AtlasTexture {
                resource,
                format,
                width,
                height,
            };
            self.drawings.images.insert(page.id, texture);
        }
        if !all {
            return false;
        }
        own.take_changes(|rows| {
            let texture = self.drawings.images.get(&rows.page).cloned();
            let texture = texture.context("D3D12 image texture missing")?;
            if !written.contains(&texture.resource) {
                transition(
                    self.list,
                    &texture.resource,
                    SHADER_READ,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                );
                retain(&self.retained, texture.resource.clone());
                written.push(texture.resource.clone());
            }
            self.copy_rows(&texture, rows.level, rows.rect, rows.bytes, rows.pitch)
        })
    }

    pub(super) fn drawing(&mut self, index: usize) -> Result<()> {
        let scene = self.scene;
        let painted = &scene.vn_drawings[index];
        let state = painted.drawing.lock();
        if state.runs.is_empty() {
            return Ok(());
        }
        let copy = self.drawings.copies.get(&painted.drawing.id());
        let Some(copy) = copy.filter(|copy| copy.current) else {
            return Ok(());
        };
        let (items, parts, glyphs, chunks) = (
            copy.items.address,
            copy.parts.address,
            copy.glyphs.address,
            copy.chunks.address,
        );
        let atlas = self.drawings.atlas.clone();
        let views = upload(
            self.gpu,
            &self.retained,
            self.uploads,
            &state.views(painted),
        )?;
        if self.drawings.indices.is_none() {
            self.drawings.indices = Some(index_buffer(self.gpu)?);
        }
        let indices = (self.drawings.indices.clone()).context("D3D12 index buffer missing")?;
        retain(&self.retained, indices.clone());
        let pipeline = self
            .pipelines
            .pipeline(ShaderModule::VnDrawing, self.format, 1)?;
        retain(&self.retained, pipeline.clone());

        let list = self.list;
        for run in &state.runs {
            let images: [Option<&AtlasTexture>; VN_DRAWING_IMAGES] =
                run.images.map(|texture| match texture? {
                    VnDrawTexture::Atlas(id) => self.textures.get(&id),
                    VnDrawTexture::Page(id) => self.drawings.images.get(&id),
                });
            let textures = [atlas.as_ref(), images[0], images[1], images[2], images[3]];
            let (table, heap_changed) =
                self.descriptors
                    .textures(list, textures, self.uploads, self.work)?;
            if heap_changed {
                self.bound.table = 0;
                self.bound.effect_table = 0;
            }
            self.bind_root();
            let batch = [run.chunks.start, 0, 0, 0];
            // SAFETY: every address is a buffer this frame retains; the root signature has these
            // slots, and the index buffer holds `INDICES` entries.
            unsafe {
                list.SetPipelineState(&pipeline);
                list.SetGraphicsRoot32BitConstants(ROOT_BATCH, 4, batch.as_ptr().cast(), 0);
                list.SetGraphicsRootShaderResourceView(ROOT_INSTANCES, items);
                list.SetGraphicsRootShaderResourceView(ROOT_CLIP_SEGMENTS, views);
                list.SetGraphicsRootShaderResourceView(ROOT_TEXT_BACKGROUNDS, glyphs);
                list.SetGraphicsRootShaderResourceView(ROOT_PATH_CURVES, chunks);
                list.SetGraphicsRootShaderResourceView(ROOT_PATH_PAINTS, parts);
                list.SetGraphicsRootDescriptorTable(ROOT_TEXTURES, table);
                list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                list.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW {
                    BufferLocation: indices.GetGPUVirtualAddress(),
                    SizeInBytes: INDICES * 2,
                    Format: DXGI_FORMAT_R16_UINT,
                }));
                list.DrawIndexedInstanced(INDICES, run.chunks.len() as u32, 0, 0, 0);
            }
        }
        // The page's next draw binds its own arguments again.
        self.bound = BoundState {
            retained_pipelines: std::mem::take(&mut self.bound.retained_pipelines),
            ..Default::default()
        };
        Ok(())
    }
}
