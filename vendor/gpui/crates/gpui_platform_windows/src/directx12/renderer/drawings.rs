//! Buffers that keep a [`gpui::VnDrawing`]'s items between frames.
//!
//! Changes are copied on the frame's own command list, so the queue orders them after the draws
//! of the frames in flight: an item is never overwritten while one of those reads it.

use super::*;
use crate::directx12::device::transitions;
use gpui::{
    VN_DRAWING_COPIED, VN_DRAWING_IMAGES, VN_DRAWING_SLOTS, VnDrawing, VnDrawingState,
    VnGlyphAtlas, VnKept,
};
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
    /// Two triangles for each slot of an instance.
    indices: Option<ID3D12Resource>,
}

impl Drawings {
    /// Forgets the drawings that are gone or have not been shown for a while.
    pub fn begin_frame(&mut self) {
        self.copies.retain(|_, copy| {
            copy.idle += 1;
            copy.idle < IDLE_FRAMES && copy.drawing.strong_count() > 0
        });
        if self.copies.is_empty() && self.atlas.is_some() {
            *self = Self::default();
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
        let texture = (self.drawings.atlas.as_ref()).context("D3D12 glyph texture missing")?;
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
        for [x, y, w, h] in changes {
            let pitch = w.next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
            let mut rows = vec![0u8; (pitch * h) as usize];
            for (row, line) in rows.chunks_exact_mut(pitch as usize).enumerate() {
                let at = (y as usize + row) * width as usize + x as usize;
                line[..w as usize].copy_from_slice(&atlas.pixels()[at..at + w as usize]);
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
                    Format: DXGI_FORMAT_R8_UNORM,
                    Width: w,
                    Height: h,
                    Depth: 1,
                    RowPitch: pitch,
                },
            };
            let from = TextureLocation::placed(&source.resource, footprint);
            let to = TextureLocation::subresource(&resource, 0);
            // SAFETY: the rectangle lies in the texture and its rows in the upload buffer.
            unsafe {
                self.list
                    .CopyTextureRegion(to.raw(), x, y, 0, from.raw(), None)
            };
        }
        written.push(resource);
        Ok(())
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
                run.images.map(|id| self.textures.get(&id?));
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
