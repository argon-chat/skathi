//! Buffers that keep a [`gpui::VnDrawing`]'s items between frames.
//!
//! Changes are staged and copied on the frame's own command buffer: Metal tracks the hazards, so
//! a frame in flight finishes reading an item before it is overwritten.

use super::*;
use gpui::{
    VN_DRAWING_COPIED, VN_DRAWING_SLOTS, VnDrawTexture, VnDrawing, VnDrawingState, VnGlyphAtlas,
    VnImagePages, VnKept,
};
use objc2_metal::MTLIndexType;
use std::collections::HashMap;

/// Frames a drawing may be missing from before its buffers are freed.
const IDLE_FRAMES: u32 = 60;
const INDICES: usize = VN_DRAWING_SLOTS as usize * 6;

type MetalBuffer = Retained<ProtocolObject<dyn MTLBuffer>>;
type Blit = ProtocolObject<dyn MTLBlitCommandEncoder>;

#[derive(Default)]
struct Buffer {
    buffer: Option<MetalBuffer>,
    synced: u64,
}

impl Buffer {
    /// The bytes to copy before a draw.
    fn owed<T: Copy + Default + PartialEq>(&self, kept: &VnKept<T>) -> u64 {
        let whole = mem::size_of_val(kept.data());
        match (self.buffer.as_ref()).is_some_and(|buffer| buffer.length() >= whole) {
            true => kept.owed(self.synced),
            false => whole as u64,
        }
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

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

struct Atlas {
    texture: Texture,
    synced: u64,
}

/// A texture shaders read and copies fill.
fn texture(
    device: &ProtocolObject<dyn MTLDevice>,
    format: MTLPixelFormat,
    [width, height]: [usize; 2],
    levels: usize,
) -> Result<Texture> {
    let descriptor = MTLTextureDescriptor::new();
    descriptor.setPixelFormat(format);
    // SAFETY: the textures of drawings are never empty and stay within Metal's texture sizes.
    unsafe {
        descriptor.setWidth(width);
        descriptor.setHeight(height);
        descriptor.setMipmapLevelCount(levels);
    }
    descriptor.setUsage(MTLTextureUsage::ShaderRead);
    descriptor.setStorageMode(MTLStorageMode::Private);
    device
        .newTextureWithDescriptor(&descriptor)
        .context("creating a texture of drawings")
}

/// Copies a rectangle into a level of a texture, from rows without a gap.
fn copy_rows(
    blit: &Blit,
    writer: &mut InstanceBufferWriter,
    texture: &ProtocolObject<dyn MTLTexture>,
    level: usize,
    rect: [u32; 4],
    rows: &[u8],
) -> Result<()> {
    let staged = writer.write(rows)?;
    // SAFETY: the staged rows hold the whole rectangle, which lies in the level.
    unsafe {
        copy_staged(
            blit,
            (&staged.buffer, staged.offset),
            texture,
            level,
            rect,
            rows.len(),
        );
    }
    Ok(())
}

/// Copies `bytes` of rows without a gap from a buffer.
///
/// # Safety
/// The buffer holds them from the offset on, and the rectangle lies in the level.
unsafe fn copy_staged(
    blit: &Blit,
    (buffer, offset): (&ProtocolObject<dyn MTLBuffer>, usize),
    texture: &ProtocolObject<dyn MTLTexture>,
    level: usize,
    rect: [u32; 4],
    bytes: usize,
) {
    let [x, y, width, height] = rect.map(|v| v as usize);
    // SAFETY: as the caller says.
    unsafe {
        blit.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
            buffer,
            offset,
            bytes / height,
            bytes,
            MTLSize { width, height, depth: 1 },
            texture,
            0,
            level,
            MTLOrigin { x, y, z: 0 },
        );
    }
}

/// What a renderer holds for the drawings it shows. Empty until one is shown.
#[derive(Default)]
pub(super) struct Drawings {
    copies: HashMap<u64, Copied>,
    atlas: Option<Atlas>,
    images: HashMap<u64, Texture>,
    images_synced: u64,
    /// Whose textures `images` are.
    image_pages: Weak<Mutex<VnImagePages>>,
    /// Two triangles for each slot of an instance.
    indices: Option<MetalBuffer>,
    /// The frame's drawings and their views, by their place in the scene. The ones that are not
    /// copied yet have none.
    painted: Vec<Option<(Arc<VnDrawing>, InstanceBinding)>>,
}

fn sync_buffer<T: Copy + Default + PartialEq>(
    device: &ProtocolObject<dyn MTLDevice>,
    blit: &Blit,
    writer: &mut InstanceBufferWriter,
    buffer: &mut Buffer,
    kept: &mut VnKept<T>,
) -> Result<()> {
    let needed = mem::size_of_val(kept.data()).max(256);
    if (buffer.buffer.as_ref()).is_none_or(|buffer| buffer.length() < needed) {
        let capacity = (needed + needed / 4).next_multiple_of(65536);
        let created = device
            .newBufferWithLength_options(capacity, MTLResourceOptions::StorageModePrivate)
            .context("creating a drawing buffer")?;
        *buffer = Buffer {
            buffer: Some(created),
            synced: 0,
        };
    }
    let target = buffer.buffer.as_ref().context("drawing buffer missing")?;
    for range in kept.take_changes(&mut buffer.synced) {
        let records = &kept.data()[range.start as usize..range.end as usize];
        let staged = writer.write(records)?;
        // SAFETY: both ranges lie in their buffers, which the command buffer retains.
        unsafe {
            blit.copyFromBuffer_sourceOffset_toBuffer_destinationOffset_size(
                &staged.buffer,
                staged.offset,
                target,
                range.start as usize * mem::size_of::<T>(),
                mem::size_of_val(records),
            );
        }
    }
    Ok(())
}

impl Copied {
    fn owed(&self, state: &VnDrawingState) -> u64 {
        self.items.owed(&state.items)
            + self.parts.owed(&state.parts)
            + self.glyphs.owed(&state.table)
            + self.chunks.owed(&state.chunks)
    }

    fn sync(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        blit: &Blit,
        writer: &mut InstanceBufferWriter,
        state: &mut VnDrawingState,
    ) -> Result<()> {
        sync_buffer(device, blit, writer, &mut self.items, &mut state.items)?;
        sync_buffer(device, blit, writer, &mut self.parts, &mut state.parts)?;
        sync_buffer(device, blit, writer, &mut self.glyphs, &mut state.table)?;
        sync_buffer(device, blit, writer, &mut self.chunks, &mut state.chunks)
    }
}

impl Drawings {
    fn sync_atlas(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        blit: &Blit,
        writer: &mut InstanceBufferWriter,
        glyphs: &mut VnGlyphAtlas,
    ) -> Result<()> {
        let (width, height) = (VnGlyphAtlas::WIDTH as usize, glyphs.height() as usize);
        if (self.atlas.as_ref()).is_none_or(|atlas| atlas.texture.height() != height) {
            self.atlas = Some(Atlas {
                texture: texture(device, MTLPixelFormat::R8Unorm, [width, height], 1)?,
                synced: 0,
            });
        }
        let atlas = self.atlas.as_mut().context("glyph texture missing")?;
        for rect in glyphs.take_changes(&mut atlas.synced) {
            let [x, y, w, h] = rect.map(|v| v as usize);
            let rows: Vec<u8> = (y..y + h)
                .flat_map(|row| &glyphs.pixels()[row * width + x..][..w])
                .copied()
                .collect();
            copy_rows(blit, writer, &atlas.texture, 0, rect, &rows)?;
        }
        Ok(())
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

    /// Copies what this frame has to of the images. False if one has no room: the drawings have to
    /// follow the pictures again.
    fn sync_images(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        blit: &Blit,
        pages: &Arc<Mutex<VnImagePages>>,
    ) -> bool {
        let mut own = pages.lock();
        let missing: Vec<_> = (own.pages())
            .filter(|page| !self.images.contains_key(&page.id))
            .collect();
        let mut all = true;
        for page in missing {
            let size = [page.width as usize, page.height as usize];
            let levels = page.levels as usize;
            match texture(device, MTLPixelFormat::RGBA8Unorm, size, levels) {
                Ok(made) => drop(self.images.insert(page.id, made)),
                Err(error) => {
                    own.refuse(page.id, &error);
                    all = false;
                }
            }
        }
        if !all {
            return false;
        }
        let images = &self.images;
        let mut bytes = Vec::new();
        let mut copies = Vec::new();
        let all = own.take_changes(|rows| {
            let texture = images.get(&rows.page).context("image texture missing")?;
            bytes.resize(bytes.len().next_multiple_of(INSTANCE_BUFFER_ALIGNMENT), 0);
            let start = bytes.len();
            for line in 0..rows.rect[3] {
                let line = &rows.bytes[(line * rows.pitch) as usize..];
                bytes.extend_from_slice(&line[..rows.rect[2] as usize * 4]);
            }
            let range = start..bytes.len();
            copies.push((rows.page, texture, rows.level as usize, rows.rect, range));
            anyhow::Ok(())
        });
        if copies.is_empty() {
            return all;
        }
        // The command buffer keeps it until the copies are done. The frames' own buffers would stay
        // as large as the largest image.
        // SAFETY: Metal copies the bytes, whose length is given.
        let staged = unsafe {
            device.newBufferWithBytes_length_options(
                ptr::NonNull::from(&bytes[..]).cast(),
                bytes.len(),
                MTLResourceOptions::StorageModeShared,
            )
        };
        let Some(staged) = staged else {
            for (page, ..) in copies {
                own.refuse(page, &"no buffer to copy them from");
            }
            return false;
        };
        for (_, texture, level, rect, range) in copies {
            // SAFETY: `range` of the buffer holds the rows of `rect`, which lies in the level.
            unsafe {
                let from = (&*staged, range.start);
                copy_staged(blit, from, texture, level, rect, range.len());
            }
        }
        all
    }
}

impl MetalRenderer {
    /// Copies what changed in the drawings of this frame, ahead of its render passes.
    pub(super) fn sync_drawings(
        &mut self,
        scene: &Scene,
        writer: &mut InstanceBufferWriter,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    ) -> Result<()> {
        let drawings = &mut self.drawings;
        drawings.painted.clear();
        drawings.copies.retain(|_, copy| {
            copy.idle += 1;
            copy.idle < IDLE_FRAMES && copy.drawing.strong_count() > 0
        });
        drawings.purge_images();
        if scene.vn_drawings.is_empty() {
            if drawings.copies.is_empty() {
                drawings.atlas = None;
                drawings.images.clear();
                drawings.images_synced = 0;
            }
            return Ok(());
        }
        if drawings.indices.is_none() {
            let indices: Vec<u16> = (0..VN_DRAWING_SLOTS as u16)
                .flat_map(|slot| [0, 1, 2, 2, 1, 3].map(|corner| slot * 4 + corner))
                .collect();
            // SAFETY: Metal copies the indices, whose length is given.
            drawings.indices = unsafe {
                self.device.newBufferWithBytes_length_options(
                    ptr::NonNull::from(&indices[..]).cast(),
                    mem::size_of_val(&indices[..]),
                    MTLResourceOptions::StorageModeShared,
                )
            };
        }
        let blit = command_buffer
            .blitCommandEncoder()
            .context("creating the blit encoder of drawings")?;
        let mut sync = || -> Result<()> {
            let mut copied = 0;
            loop {
                for painted in &scene.vn_drawings {
                    drawings.meet_images(&painted.images);
                    let synced = &mut drawings.images_synced;
                    painted.drawing.lock().follow_pictures(painted, synced);
                }
                if drawings.sync_images(&self.device, &blit, &scene.vn_drawings[0].images) {
                    break;
                }
            }
            for painted in &scene.vn_drawings {
                let mut state = painted.drawing.lock();
                let id = painted.drawing.id();
                let copy = (drawings.copies).entry(id).or_insert_with(|| Copied {
                    drawing: Arc::downgrade(&painted.drawing),
                    items: Buffer::default(),
                    parts: Buffer::default(),
                    glyphs: Buffer::default(),
                    chunks: Buffer::default(),
                    idle: 0,
                });
                copy.idle = 0;
                let owed = copy.owed(&state);
                if copied > 0 && copied + owed > VN_DRAWING_COPIED {
                    state.put_off();
                    drawings.painted.push(None);
                    continue;
                }
                copied += owed;
                let device = &*self.device;
                if let Err(error) = copy.sync(device, &blit, writer, &mut state) {
                    // Without its copy it is not drawn, and the next frame starts from nothing.
                    log::error!("a drawing was not copied to the GPU: {error:#}");
                    drawings.copies.remove(&id);
                    drawings.painted.push(None);
                    continue;
                }
                let views = writer.write(&state.views(painted))?;
                drawings
                    .painted
                    .push(Some((painted.drawing.clone(), views)));
                drawings.sync_atlas(device, &blit, writer, &mut painted.glyphs.lock())?;
            }
            Ok(())
        };
        let result = sync();
        blit.endEncoding();
        result
    }

    pub(super) fn draw_drawing(
        &self,
        index: usize,
        viewport_size: Size<DevicePixels>,
        command_encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    ) {
        let drawings = &self.drawings;
        let Some(Some((drawing, views))) = drawings.painted.get(index) else {
            return;
        };
        let (Some(pipeline), Some(copy), Some(atlas), Some(indices)) = (
            &self.vn_drawings_pipeline_state,
            drawings.copies.get(&drawing.id()),
            &drawings.atlas,
            &drawings.indices,
        ) else {
            return;
        };
        let state = drawing.lock();
        command_encoder.setRenderPipelineState(pipeline);
        // SAFETY: the buffers hold the records the shader reads at these slots, every chunk of a
        // run was uploaded, and the index buffer holds `INDICES` entries. Metal retains them all.
        unsafe {
            for (buffer, offset, slot) in [
                (&copy.items.buffer, 0, VnDrawingInputIndex::Items),
                (&copy.parts.buffer, 0, VnDrawingInputIndex::Parts),
                (&copy.glyphs.buffer, 0, VnDrawingInputIndex::Glyphs),
                (&copy.chunks.buffer, 0, VnDrawingInputIndex::Chunks),
                (
                    &Some(views.buffer.clone()),
                    views.offset,
                    VnDrawingInputIndex::Views,
                ),
            ] {
                let slot = slot as usize;
                command_encoder.setVertexBuffer_offset_atIndex(buffer.as_deref(), offset, slot);
                command_encoder.setFragmentBuffer_offset_atIndex(buffer.as_deref(), offset, slot);
            }
            command_encoder.setVertexBytes_length_atIndex(
                ptr::NonNull::from(&viewport_size).cast(),
                mem::size_of_val(&viewport_size),
                VnDrawingInputIndex::ViewportSize as usize,
            );
            command_encoder.setFragmentTexture_atIndex(
                Some(&atlas.texture),
                VnDrawingInputIndex::GlyphTexture as usize,
            );
            for run in &state.runs {
                let slots = [
                    VnDrawingInputIndex::Image0,
                    VnDrawingInputIndex::Image1,
                    VnDrawingInputIndex::Image2,
                    VnDrawingInputIndex::Image3,
                ];
                for (image, slot) in run.images.into_iter().zip(slots) {
                    // A slot without an image is never read, so the glyphs fill it.
                    let texture = image.and_then(|image| match image {
                        VnDrawTexture::Atlas(id) => self.sprite_atlas.metal_texture(id),
                        VnDrawTexture::Page(id) => drawings.images.get(&id).cloned(),
                    });
                    command_encoder.setFragmentTexture_atIndex(
                        Some(texture.as_ref().unwrap_or(&atlas.texture)),
                        slot as usize,
                    );
                }
                command_encoder.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount_baseVertex_baseInstance(
                    MTLPrimitiveType::Triangle,
                    INDICES,
                    MTLIndexType::UInt16,
                    indices,
                    0,
                    run.chunks.len(),
                    0,
                    run.chunks.start as usize,
                );
            }
        }
    }
}
