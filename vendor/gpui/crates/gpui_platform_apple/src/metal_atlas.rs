use crate::metal_renderer::CommandErrors;
use anyhow::{Context as _, Result, ensure};
use block2::RcBlock;
use etagere::AtlasAllocator;
use gpui::{
    AtlasBackend, AtlasInvalidationFlag, AtlasKey, AtlasState, AtlasStats, AtlasTextureId,
    AtlasTextureKind, AtlasTextureList, AtlasTile, Bounds, DevicePixels, GpuTextureHandle,
    PlatformAtlas, Point, Size, TileId,
};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue, MTLDevice,
    MTLOrigin, MTLPixelFormat, MTLRegion, MTLResource, MTLResourceOptions, MTLSharedEvent, MTLSize,
    MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};
use parking_lot::Mutex;
use std::{any::Any, borrow::Cow, ptr::NonNull, sync::Arc};

const DEFAULT_ATLAS_SIZE: Size<DevicePixels> = Size {
    width: DevicePixels(1024),
    height: DevicePixels(1024),
};

const MAX_ATLAS_SIZE: Size<DevicePixels> = Size {
    width: DevicePixels(16384),
    height: DevicePixels(16384),
};

const DEDICATED_TEXTURE_THRESHOLD: i32 = 512;
const MAX_PACKED_TILES_PER_TEXTURE: u32 = 16_384;

fn is_dedicated_size(size: Size<DevicePixels>) -> bool {
    size.width.0 > DEDICATED_TEXTURE_THRESHOLD || size.height.0 > DEDICATED_TEXTURE_THRESHOLD
}

pub(crate) struct MetalAtlasFrameGuard {
    atlas: Arc<MetalAtlas>,
    frame: u64,
}

impl Drop for MetalAtlasFrameGuard {
    fn drop(&mut self) {
        self.atlas.finish_frame(self.frame);
    }
}

pub struct MetalAtlas {
    state: Mutex<AtlasState<MetalAtlasTextures>>,
    glyphs_invalidated: AtlasInvalidationFlag,
}

impl MetalAtlas {
    pub(crate) fn new(
        device: Retained<ProtocolObject<dyn MTLDevice>>,
        command_queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
        errors: Arc<CommandErrors>,
        supports_shared_storage: bool,
    ) -> Self {
        let state = AtlasState::new(MetalAtlasTextures {
            device,
            command_queue,
            errors,
            supports_shared_storage,
            monochrome_textures: AtlasTextureList::default(),
            polychrome_textures: AtlasTextureList::default(),
            polychrome_hdr_textures: AtlasTextureList::default(),
            next_texture_generation: 0,
            next_frame_id: 0,
            in_flight_frames: Vec::new(),
            pending_deallocations: Vec::new(),
        });
        let glyphs_invalidated = state.glyphs_invalidated_flag();
        MetalAtlas {
            state: Mutex::new(state),
            glyphs_invalidated,
        }
    }

    pub(crate) fn begin_frame(self: &Arc<Self>) -> MetalAtlasFrameGuard {
        let frame = {
            let mut lock = self.state.lock();
            lock.backend.next_frame_id = lock.backend.next_frame_id.saturating_add(1);
            let frame = lock.backend.next_frame_id;
            lock.backend.in_flight_frames.push(frame);
            frame
        };
        MetalAtlasFrameGuard {
            atlas: Arc::clone(self),
            frame,
        }
    }

    pub(crate) fn finish_frame(&self, frame: u64) {
        self.state.lock().backend.finish_frame(frame);
    }

    fn write_bytes_as(
        &self,
        key: &AtlasKey,
        size: Size<DevicePixels>,
        kind: AtlasTextureKind,
        bytes: &[u8],
    ) -> Result<Option<AtlasTile>> {
        let Some(layout) = upload_layout(kind, size, bytes.len()) else {
            return Ok(None);
        };
        let mut state = self.state.lock();
        let existing = state.tile(key);
        let tile = match existing {
            Some(tile) if tile.bounds.size == size && tile.texture_id.kind == kind => tile,
            _ => {
                if existing.is_some() {
                    state.remove(key);
                }
                let tile = state.backend.allocate(size, kind, true)?;
                state.insert_tile(key.clone(), tile);
                tile
            }
        };
        let Some(texture) = state.backend.texture(tile.texture_id) else {
            return Ok(None);
        };
        // Callers write before encoding the next scene. Uploads use the SAME
        // queue as that renderer, ordering prior reads -> blit -> next draw.
        // replace_region would instead race CPU writes against in-flight GPU
        // reads of this live tile on shared/managed atlas pages.
        texture.upload_queued(
            &state.backend.device,
            &state.backend.command_queue,
            &state.backend.errors,
            tile.bounds,
            bytes,
            layout,
        )?;
        Ok(Some(tile))
    }

    /// Returns the GPU texture backing `id`, or `None` once every tile in it
    /// has been removed. A scene can still reference such a texture when a
    /// cached view replays a paint from before the image was dropped, so
    /// callers must skip those sprites rather than assume the texture exists.
    pub(crate) fn metal_texture(
        &self,
        id: AtlasTextureId,
    ) -> Option<Retained<ProtocolObject<dyn MTLTexture>>> {
        Some(self.state.lock().backend.texture(id)?.metal_texture.clone())
    }
}

struct PendingTileDeallocation {
    required_frame: u64,
    texture_id: AtlasTextureId,
    texture_generation: u64,
    tile_id: TileId,
}

struct MetalAtlasTextures {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    /// vue-native fork: the renderer's queue, for `write_bytes` blits.
    command_queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    errors: Arc<CommandErrors>,
    supports_shared_storage: bool,
    monochrome_textures: AtlasTextureList<MetalAtlasTexture>,
    polychrome_textures: AtlasTextureList<MetalAtlasTexture>,
    polychrome_hdr_textures: AtlasTextureList<MetalAtlasTexture>,
    next_texture_generation: u64,
    next_frame_id: u64,
    in_flight_frames: Vec<u64>,
    pending_deallocations: Vec<PendingTileDeallocation>,
}

impl PlatformAtlas for MetalAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        self.state.lock().get_or_insert_with(key, build)
    }

    fn remove(&self, key: &AtlasKey) {
        self.state.lock().remove(key);
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
        self.state.lock().remove_where(predicate);
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.state.lock().texture_bytes(texture_id)
    }

    fn take_glyphs_invalidated(&self) -> bool {
        self.glyphs_invalidated.take()
    }

    fn tile(&self, key: &AtlasKey) -> Option<AtlasTile> {
        self.state.lock().tile(key)
    }

    fn write_bytes(
        &self,
        key: &AtlasKey,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<Option<AtlasTile>> {
        self.write_bytes_as(key, size, key.texture_kind(), bytes)
    }

    fn write_hdr_bytes(
        &self,
        key: &AtlasKey,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<Option<AtlasTile>> {
        if key.texture_kind() != AtlasTextureKind::Polychrome {
            return Ok(None);
        }
        self.write_bytes_as(key, size, AtlasTextureKind::PolychromeHdr, bytes)
    }

    fn upload_from_metal(
        &self,
        key: &AtlasKey,
        size: Size<DevicePixels>,
        texture: GpuTextureHandle,
        ready: Option<(*mut std::ffi::c_void, u64)>,
        owner: Arc<dyn Any + Send + Sync>,
    ) -> Result<Option<AtlasTile>> {
        if texture.is_null() || key.texture_kind() != AtlasTextureKind::Polychrome {
            return Ok(None);
        }
        // SAFETY: the caller passes a live `id<MTLTexture>`; retaining it keeps it alive here.
        let Some(source) =
            (unsafe { Retained::retain(texture.0.cast::<ProtocolObject<dyn MTLTexture>>()) })
        else {
            return Ok(None);
        };
        let mut state = self.state.lock();
        let device: *const ProtocolObject<dyn MTLDevice> = &*state.backend.device;
        let (source, kind) = match source.pixelFormat() {
            MTLPixelFormat::BGRA8Unorm => (source, AtlasTextureKind::Polychrome),
            MTLPixelFormat::BGRA8Unorm_sRGB => {
                match source.newTextureViewWithPixelFormat(MTLPixelFormat::BGRA8Unorm) {
                    Some(view) => (view, AtlasTextureKind::Polychrome),
                    None => return Ok(None),
                }
            }
            MTLPixelFormat::RGBA16Float => (source, AtlasTextureKind::PolychromeHdr),
            _ => return Ok(None),
        };
        if !std::ptr::eq(Retained::as_ptr(&source.device()), device)
            || size.width.0 <= 0
            || size.height.0 <= 0
            || source.width() < size.width.0 as usize
            || source.height() < size.height.0 as usize
            || source.sampleCount() != 1
        {
            return Ok(None);
        }
        let existing = state.tile(key);
        let tile = match existing {
            Some(tile) if tile.bounds.size == size && tile.texture_id.kind == kind => tile,
            _ => {
                if existing.is_some() {
                    state.remove(key);
                }
                let tile = state.backend.allocate(size, kind, true)?;
                state.insert_tile(key.clone(), tile);
                tile
            }
        };
        let Some(target) = state.backend.texture(tile.texture_id) else {
            return Ok(None);
        };
        // The renderer's own queue, as in `write_bytes`: earlier reads of this tile, then the
        // copy, then the next draw.
        state.backend.errors.check_capacity()?;
        let command = state
            .backend
            .command_queue
            .commandBuffer()
            .context("creating atlas copy command buffer")?;
        // SAFETY: the caller passes a live `id<MTLSharedEvent>`; retained until the copy completes.
        let ready = match ready {
            Some((event, value)) => Some((
                unsafe { Retained::retain(event.cast::<ProtocolObject<dyn MTLSharedEvent>>()) }
                    .context("a null ready event")?,
                value,
            )),
            None => None,
        };
        if let Some((event, value)) = &ready {
            command.encodeWaitForEvent_value(ProtocolObject::from_ref(&**event), *value);
        }
        let encoder = command
            .blitCommandEncoder()
            .context("creating atlas copy blit encoder")?;
        // SAFETY: both textures have the tile's pixel format on this device, the region lies inside the source,
        // and `tile.bounds` is a tile allocated inside the target.
        unsafe {
            encoder.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                &source,
                0,
                0,
                MTLOrigin { x: 0, y: 0, z: 0 },
                MTLSize {
                    width: size.width.0 as usize,
                    height: size.height.0 as usize,
                    depth: 1,
                },
                &target.metal_texture,
                0,
                0,
                MTLOrigin {
                    x: tile.bounds.origin.x.0 as usize,
                    y: tile.bounds.origin.y.0 as usize,
                    z: 0,
                },
            );
        }
        encoder.endEncoding();
        let owner = Mutex::new(Some((owner, ready)));
        let release = RcBlock::new(move |_: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
            owner.lock().take();
        });
        // SAFETY: Metal retains the block until it has run.
        unsafe { command.addCompletedHandler(RcBlock::as_ptr(&release)) };
        state.backend.errors.observe(&command);
        command.commit();
        Ok(Some(tile))
    }

    #[cfg(any(test, feature = "test-support"))]
    fn contains(&self, key: &AtlasKey) -> bool {
        self.state.lock().contains(key)
    }

    fn stats(&self) -> Option<AtlasStats> {
        let state = self.state.lock();
        let mut stats = AtlasStats::default();
        state.count_keys(&mut stats);
        for (kind, list) in [
            (
                AtlasTextureKind::Monochrome,
                &state.backend.monochrome_textures,
            ),
            (
                AtlasTextureKind::Polychrome,
                &state.backend.polychrome_textures,
            ),
            (
                AtlasTextureKind::PolychromeHdr,
                &state.backend.polychrome_hdr_textures,
            ),
        ] {
            let out = &mut stats.kinds[kind as usize];
            for texture in list.textures.iter().flatten() {
                let size = texture.allocator.size();
                out.pages += 1;
                out.bytes += (size.width.max(0) as u64)
                    * (size.height.max(0) as u64)
                    * u64::from(texture.bytes_per_pixel());
                out.tiles += texture.live_atlas_keys;
            }
        }
        Some(stats)
    }
}

impl AtlasBackend for MetalAtlasTextures {
    fn insert(
        &mut self,
        kind: AtlasTextureKind,
        is_image: bool,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<AtlasTile> {
        let upload = AtlasUpload::new(kind, size, bytes)?;
        let tile = self.allocate(size, kind, is_image)?;
        let texture = self
            .texture(tile.texture_id)
            .context("looking up allocated atlas texture")?;
        texture.upload(tile.bounds.origin, &upload)?;
        Ok(tile)
    }

    fn remove(&mut self, tile: AtlasTile) {
        let id = tile.texture_id;
        let required_frame = self.in_flight_frames.last().copied();

        let textures = match id.kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
            AtlasTextureKind::PolychromeHdr => &mut self.polychrome_hdr_textures,
            AtlasTextureKind::Subpixel => unreachable!(),
        };

        let Some(texture_slot) = textures.textures.get_mut(id.index as usize) else {
            return;
        };

        let mut dropped_generation = None;
        let mut deferred_deallocation = None;

        if let Some(mut texture) = texture_slot.take() {
            if texture.id != id {
                *texture_slot = Some(texture);
                return;
            }
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                textures.free_list.push(id.index as usize);
                dropped_generation = Some(texture.generation);
            } else {
                if let Some(required_frame) = required_frame {
                    deferred_deallocation = Some(PendingTileDeallocation {
                        required_frame,
                        texture_id: id,
                        texture_generation: texture.generation,
                        tile_id: tile.tile_id,
                    });
                } else {
                    texture.deallocate_tile(tile.tile_id);
                }
                *texture_slot = Some(texture);
            }
        }

        if let Some(generation) = dropped_generation {
            self.pending_deallocations
                .retain(|entry| entry.texture_id != id || entry.texture_generation != generation);
        } else if let Some(entry) = deferred_deallocation {
            self.pending_deallocations.push(entry);
        }
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.texture(texture_id)
            .map_or(0, |texture| texture.byte_size)
    }
}

impl MetalAtlasTextures {
    fn finish_frame(&mut self, frame: u64) {
        if let Some(position) = self
            .in_flight_frames
            .iter()
            .position(|&active| active == frame)
        {
            self.in_flight_frames.remove(position);
        }
        let min_in_flight = self
            .in_flight_frames
            .iter()
            .copied()
            .min()
            .unwrap_or(u64::MAX);
        let mut ready = Vec::new();
        let mut index = 0;
        while index < self.pending_deallocations.len() {
            if self.pending_deallocations[index].required_frame < min_in_flight {
                ready.push(self.pending_deallocations.swap_remove(index));
            } else {
                index += 1;
            }
        }
        for entry in ready {
            let textures = match entry.texture_id.kind {
                AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
                AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
                AtlasTextureKind::PolychromeHdr => &mut self.polychrome_hdr_textures,
                AtlasTextureKind::Subpixel => unreachable!(),
            };
            if let Some(texture) = textures
                .textures
                .get_mut(entry.texture_id.index as usize)
                .and_then(Option::as_mut)
                && texture.generation == entry.texture_generation
            {
                texture.deallocate_tile(entry.tile_id);
            }
        }
    }

    fn allocate(
        &mut self,
        size: Size<DevicePixels>,
        texture_kind: AtlasTextureKind,
        is_image: bool,
    ) -> Result<AtlasTile> {
        ensure!(
            size.width.0 > 0
                && size.height.0 > 0
                && size.width <= MAX_ATLAS_SIZE.width
                && size.height <= MAX_ATLAS_SIZE.height,
            "atlas tile dimensions {size:?} exceed maximum texture size {MAX_ATLAS_SIZE:?}"
        );
        let dedicated = is_dedicated_size(size);
        if !dedicated {
            let textures = match texture_kind {
                AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
                AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
                AtlasTextureKind::PolychromeHdr => &mut self.polychrome_hdr_textures,
                AtlasTextureKind::Subpixel => unreachable!(),
            };

            if let Some(tile) = textures
                .iter_mut()
                .rev()
                .filter(|texture| !texture.dedicated && texture.is_image == is_image)
                .find_map(|texture| texture.allocate(size))
            {
                return Ok(tile);
            }
        }

        let texture = self.push_texture(size, texture_kind, dedicated, is_image)?;
        texture.allocate(size).context("allocating atlas tile")
    }

    fn push_texture(
        &mut self,
        min_size: Size<DevicePixels>,
        kind: AtlasTextureKind,
        dedicated: bool,
        is_image: bool,
    ) -> Result<&mut MetalAtlasTexture> {
        let size = if dedicated {
            min_size.min(&MAX_ATLAS_SIZE)
        } else {
            DEFAULT_ATLAS_SIZE
        };
        let texture_descriptor = MTLTextureDescriptor::new();
        // SAFETY: Both dimensions are clamped to the existing 1024..=16384 atlas size limits.
        unsafe {
            texture_descriptor.setWidth(size.width.0 as usize);
            texture_descriptor.setHeight(size.height.0 as usize);
        }
        let pixel_format;
        let usage;
        let bytes_per_pixel;
        match kind {
            AtlasTextureKind::Monochrome => {
                pixel_format = MTLPixelFormat::A8Unorm;
                usage = MTLTextureUsage::ShaderRead;
                bytes_per_pixel = 1usize;
            }
            AtlasTextureKind::Polychrome => {
                pixel_format = MTLPixelFormat::BGRA8Unorm;
                usage = MTLTextureUsage::ShaderRead;
                bytes_per_pixel = 4usize;
            }
            AtlasTextureKind::PolychromeHdr => {
                pixel_format = MTLPixelFormat::RGBA16Float;
                usage = MTLTextureUsage::ShaderRead;
                bytes_per_pixel = 8usize;
            }
            AtlasTextureKind::Subpixel => unreachable!(),
        }
        let pixel_bytes = (size.width.0 as usize)
            .saturating_mul(size.height.0 as usize)
            .saturating_mul(bytes_per_pixel);
        texture_descriptor.setPixelFormat(pixel_format);
        texture_descriptor.setUsage(usage);
        // Shared memory mode can be used only on Apple GPU families
        // https://developer.apple.com/documentation/metal/mtlresourceoptions/storagemodeshared
        texture_descriptor.setStorageMode(if self.supports_shared_storage {
            MTLStorageMode::Shared
        } else {
            MTLStorageMode::Managed
        });
        let metal_texture = self
            .device
            .newTextureWithDescriptor(&texture_descriptor)
            .context("allocating atlas texture")?;
        let byte_size = metal_texture.allocatedSize().max(pixel_bytes);

        let texture_list = match kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
            AtlasTextureKind::PolychromeHdr => &mut self.polychrome_hdr_textures,
            AtlasTextureKind::Subpixel => unreachable!(),
        };

        let index = texture_list.free_list.pop().unwrap_or_else(|| {
            let index = texture_list.textures.len();
            texture_list.textures.push(None);
            index
        });

        let generation = self.next_texture_generation;
        self.next_texture_generation = self.next_texture_generation.wrapping_add(1);

        let atlas_texture = MetalAtlasTexture {
            id: AtlasTextureId {
                index: index as u32,
                kind,
            },
            generation,
            dedicated,
            is_image,
            byte_size,
            allocator: AtlasAllocator::new(size_to_etagere(size)),
            metal_texture,
            live_atlas_keys: 0,
            allocated_tiles: 0,
        };

        Ok(texture_list.textures[index].insert(atlas_texture))
    }

    fn texture(&self, id: AtlasTextureId) -> Option<&MetalAtlasTexture> {
        let textures = match id.kind {
            AtlasTextureKind::Monochrome => &self.monochrome_textures,
            AtlasTextureKind::Polychrome => &self.polychrome_textures,
            AtlasTextureKind::PolychromeHdr => &self.polychrome_hdr_textures,
            AtlasTextureKind::Subpixel => unreachable!(),
        };
        textures.textures.get(id.index as usize)?.as_ref()
    }
}

struct MetalAtlasTexture {
    id: AtlasTextureId,
    generation: u64,
    dedicated: bool,
    is_image: bool,
    byte_size: usize,
    allocator: AtlasAllocator,
    metal_texture: Retained<ProtocolObject<dyn MTLTexture>>,
    live_atlas_keys: u32,
    allocated_tiles: u32,
}

impl MetalAtlasTexture {
    fn allocate(&mut self, size: Size<DevicePixels>) -> Option<AtlasTile> {
        if !self.dedicated && self.allocated_tiles >= MAX_PACKED_TILES_PER_TEXTURE {
            return None;
        }
        let allocation = self.allocator.allocate(size_to_etagere(size))?;
        let tile = AtlasTile {
            texture_id: self.id,
            tile_id: allocation.id.into(),
            bounds: Bounds {
                origin: point_from_etagere(allocation.rectangle.min),
                size,
            },
            padding: 0,
        };
        self.live_atlas_keys += 1;
        self.allocated_tiles += 1;
        Some(tile)
    }

    fn deallocate_tile(&mut self, tile_id: TileId) {
        self.allocator.deallocate(tile_id.into());
        self.allocated_tiles -= 1;
    }

    fn upload(&self, origin: Point<DevicePixels>, upload: &AtlasUpload<'_>) -> Result<()> {
        ensure!(
            self.id.kind == upload.kind,
            "atlas upload kind does not match texture"
        );
        ensure!(
            origin.x.0 >= 0
                && origin.y.0 >= 0
                && (origin.x.0 as usize)
                    .checked_add(upload.size.width.0 as usize)
                    .is_some_and(|end| end <= self.metal_texture.width())
                && (origin.y.0 as usize)
                    .checked_add(upload.size.height.0 as usize)
                    .is_some_and(|end| end <= self.metal_texture.height()),
            "atlas upload is outside texture bounds"
        );
        let region = MTLRegion {
            origin: MTLOrigin {
                x: origin.x.0 as usize,
                y: origin.y.0 as usize,
                z: 0,
            },
            size: MTLSize {
                width: upload.size.width.0 as usize,
                height: upload.size.height.0 as usize,
                depth: 1,
            },
        };
        // SAFETY: Validated bytes cover every row of the checked region in this CPU-accessible texture.
        // The borrowed bytes remain live for the copy; GPU ordering is a separate caller requirement.
        unsafe {
            self.metal_texture
                .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                    region,
                    0,
                    NonNull::from(upload.bytes).cast(),
                    upload.bytes_per_row,
                );
        }
        Ok(())
    }

    /// vue-native fork: `write_bytes`'s upload, a blit on the renderer's
    /// queue instead of `replaceRegion` (see the comment there).
    fn upload_queued(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        queue: &ProtocolObject<dyn MTLCommandQueue>,
        errors: &Arc<CommandErrors>,
        bounds: Bounds<DevicePixels>,
        bytes: &[u8],
        layout: UploadLayout,
    ) -> Result<()> {
        let mut padded = vec![0u8; layout.upload_len];
        for (input, output) in bytes[..layout.input_len]
            .chunks_exact(layout.row_bytes)
            .zip(padded.chunks_exact_mut(layout.row_stride))
        {
            output[..layout.row_bytes].copy_from_slice(input);
        }
        // SAFETY: Metal copies the live `padded` vector using its exact byte length.
        let staging = unsafe {
            device.newBufferWithBytes_length_options(
                NonNull::from(padded.as_slice()).cast(),
                padded.len(),
                MTLResourceOptions::StorageModeShared,
            )
        }
        .context("allocating atlas staging buffer")?;
        // commandBuffer (unlike commandBufferWithUnretainedReferences) retains
        // both staging and destination resources through GPU completion.
        errors.check_capacity()?;
        let command = queue
            .commandBuffer()
            .context("creating atlas upload command buffer")?;
        let encoder = command
            .blitCommandEncoder()
            .context("creating atlas upload blit encoder")?;
        // SAFETY: `upload_layout` sized `staging` as `row_stride` (256-byte
        // aligned) × height, and `bounds` is a tile allocated inside this texture.
        unsafe {
            encoder.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                &staging,
                0,
                layout.row_stride,
                layout.upload_len,
                MTLSize {
                    width: bounds.size.width.0 as usize,
                    height: bounds.size.height.0 as usize,
                    depth: 1,
                },
                &self.metal_texture,
                0,
                0,
                MTLOrigin {
                    x: bounds.origin.x.0 as usize,
                    y: bounds.origin.y.0 as usize,
                    z: 0,
                },
            );
        }
        encoder.endEncoding();
        errors.observe(&command);
        command.commit();
        Ok(())
    }

    fn bytes_per_pixel(&self) -> u8 {
        match self.id.kind {
            AtlasTextureKind::Monochrome => 1,
            AtlasTextureKind::Polychrome => 4,
            AtlasTextureKind::PolychromeHdr => 8,
            AtlasTextureKind::Subpixel => unreachable!(),
        }
    }

    fn decrement_ref_count(&mut self) {
        self.live_atlas_keys -= 1;
    }

    fn is_unreferenced(&mut self) -> bool {
        self.live_atlas_keys == 0
    }
}

#[derive(Clone, Copy, Debug)]
struct UploadLayout {
    row_bytes: usize,
    row_stride: usize,
    input_len: usize,
    upload_len: usize,
}

fn upload_layout(
    kind: AtlasTextureKind,
    size: Size<DevicePixels>,
    bytes_len: usize,
) -> Option<UploadLayout> {
    // Mirrors the maximum page size; reject before mutating the old mapping.
    if size.width.0 <= 0 || size.height.0 <= 0 || size.width.0 > 16384 || size.height.0 > 16384 {
        return None;
    }
    let pixel_bytes = match kind {
        AtlasTextureKind::Monochrome => 1,
        AtlasTextureKind::Polychrome => 4,
        AtlasTextureKind::PolychromeHdr => 8,
        AtlasTextureKind::Subpixel => return None,
    };
    let row_bytes = (size.width.0 as usize).checked_mul(pixel_bytes)?;
    let input_len = row_bytes.checked_mul(size.height.0 as usize)?;
    if bytes_len < input_len {
        return None;
    }
    // 256-byte rows satisfy Metal's buffer-to-texture blit alignment on Macs,
    // including narrow monochrome glyphs and non-aligned BGRA image widths.
    let row_stride = row_bytes.checked_add(255)? & !255;
    let upload_len = row_stride.checked_mul(size.height.0 as usize)?;
    Some(UploadLayout {
        row_bytes,
        row_stride,
        input_len,
        upload_len,
    })
}

struct AtlasUpload<'a> {
    kind: AtlasTextureKind,
    size: Size<DevicePixels>,
    bytes: &'a [u8],
    bytes_per_row: usize,
}

impl<'a> AtlasUpload<'a> {
    fn new(kind: AtlasTextureKind, size: Size<DevicePixels>, bytes: &'a [u8]) -> Result<Self> {
        ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "atlas dimensions must be positive"
        );
        let bytes_per_pixel = match kind {
            AtlasTextureKind::Monochrome => 1,
            AtlasTextureKind::Polychrome => 4,
            AtlasTextureKind::PolychromeHdr => 8,
            AtlasTextureKind::Subpixel => unreachable!(),
        };
        let bytes_per_row = (size.width.0 as usize)
            .checked_mul(bytes_per_pixel)
            .context("calculating atlas row byte count")?;
        let byte_count = bytes_per_row
            .checked_mul(size.height.0 as usize)
            .context("calculating atlas byte count")?;
        ensure!(
            bytes.len() >= byte_count,
            "atlas upload byte length is {}, expected at least {byte_count}",
            bytes.len()
        );
        Ok(Self {
            kind,
            size,
            bytes,
            bytes_per_row,
        })
    }
}

fn size_to_etagere(size: Size<DevicePixels>) -> etagere::Size {
    etagere::Size::new(size.width.into(), size.height.into())
}

fn point_from_etagere(value: etagere::Point) -> Point<DevicePixels> {
    Point {
        x: DevicePixels::from(value.x),
        y: DevicePixels::from(value.y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{PlatformAtlas, point, size};
    use objc2_metal::{
        MTLBuffer, MTLCommandBufferStatus, MTLCreateSystemDefaultDevice, MTLGPUFamily,
    };
    use std::borrow::Cow;

    #[test]
    fn test_remove_clears_stale_keys_from_tiles_by_key() {
        let Some(atlas) = create_atlas() else {
            return;
        };

        let small = Size {
            width: DevicePixels(64),
            height: DevicePixels(64),
        };

        let key_a = make_image_key(1, 0);
        let key_b = make_image_key(2, 0);
        let key_c = make_image_key(3, 0);

        let tile_a = insert_tile(&atlas, key_a.clone(), small);
        let tile_b = insert_tile(&atlas, key_b.clone(), small);
        let tile_c = insert_tile(&atlas, key_c.clone(), small);

        assert_eq!(tile_a.texture_id, tile_b.texture_id);
        assert_eq!(tile_b.texture_id, tile_c.texture_id);

        // Remove A: texture still has B and C, so it stays.
        // The key for A must be removed from tiles_by_key.
        atlas.remove(&key_a);

        // Remove B: texture still has C.
        atlas.remove(&key_b);

        // Remove C: texture becomes unreferenced and is deleted.
        atlas.remove(&key_c);

        // Re-inserting A must allocate a fresh tile on a new texture,
        // NOT return a stale tile referencing the deleted texture.
        let tile_a2 = insert_tile(&atlas, key_a, small);
        assert_eq!(tile_a2.texture_id, tile_a.texture_id);

        // The texture must actually exist — this would panic before the fix.
        assert!(atlas.metal_texture(tile_a2.texture_id).is_some());
    }

    #[test]
    fn test_metal_texture_is_none_after_last_tile_removed() {
        let Some(atlas) = create_atlas() else {
            return;
        };

        let key = make_image_key(1, 0);
        let tile = insert_tile(
            &atlas,
            key.clone(),
            Size {
                width: DevicePixels(64),
                height: DevicePixels(64),
            },
        );
        assert!(atlas.metal_texture(tile.texture_id).is_some());

        // A scene built before the removal may still carry `tile`; looking its
        // texture up must report the gap instead of panicking.
        atlas.remove(&key);
        assert!(atlas.metal_texture(tile.texture_id).is_none());
    }

    #[test]
    fn test_remove_deallocates_tile_space_for_reuse() {
        let Some(atlas) = create_atlas() else {
            return;
        };

        let small = Size {
            width: DevicePixels(64),
            height: DevicePixels(64),
        };
        let medium = Size {
            width: DevicePixels(500),
            height: DevicePixels(500),
        };

        let keeper_key = make_image_key(1, 0);
        let medium_key_a = make_image_key(2, 0);
        let medium_key_b = make_image_key(3, 0);
        let medium_key_c = make_image_key(4, 0);

        let keeper_tile = insert_tile(&atlas, keeper_key, small);
        let tile_a = insert_tile(&atlas, medium_key_a.clone(), medium);
        let tile_b = insert_tile(&atlas, medium_key_b, medium);
        assert_eq!(keeper_tile.texture_id, tile_a.texture_id);
        assert_eq!(keeper_tile.texture_id, tile_b.texture_id);

        atlas.remove(&medium_key_a);
        let tile_c = insert_tile(&atlas, medium_key_c, medium);
        assert_eq!(tile_c.texture_id, keeper_tile.texture_id);
    }

    #[test]
    fn test_remove_nonexistent_key_is_noop() {
        let Some(atlas) = create_atlas() else {
            return;
        };
        let key = make_image_key(999, 0);
        atlas.remove(&key);
    }

    #[test]
    fn test_invalid_upload_does_not_allocate() {
        let Some(atlas) = create_atlas() else {
            return;
        };
        let mut state = atlas.state.lock();
        for (kind, short_bytes, short_error) in [
            (
                AtlasTextureKind::Monochrome,
                &[][..],
                "atlas upload byte length is 0, expected at least 1",
            ),
            (
                AtlasTextureKind::Polychrome,
                &[0][..],
                "atlas upload byte length is 1, expected at least 4",
            ),
        ] {
            for (width, height, bytes, expected_error) in [
                (1, 1, short_bytes, short_error),
                (0, 1, &[][..], "atlas dimensions must be positive"),
                (1, 0, &[][..], "atlas dimensions must be positive"),
                (i32::MIN, 1, &[][..], "atlas dimensions must be positive"),
                (1, i32::MIN, &[][..], "atlas dimensions must be positive"),
            ] {
                assert_eq!(
                    state
                        .backend
                        .insert(
                            kind,
                            true,
                            size(DevicePixels(width), DevicePixels(height)),
                            bytes,
                        )
                        .err()
                        .map(|error| error.to_string()),
                    Some(expected_error.to_owned())
                );
                for textures in [
                    &state.backend.monochrome_textures,
                    &state.backend.polychrome_textures,
                ] {
                    assert_eq!((textures.textures.len(), textures.free_list.len()), (0, 0));
                }
            }
        }
    }

    fn snapshot(atlas: &MetalAtlas, tile: AtlasTile) -> Retained<ProtocolObject<dyn MTLBuffer>> {
        let state = atlas.state.lock();
        let texture = state.backend.texture(tile.texture_id).unwrap();
        let layout = upload_layout(tile.texture_id.kind, tile.bounds.size, usize::MAX).unwrap();
        let buffer = state
            .backend
            .device
            .newBufferWithLength_options(layout.upload_len, MTLResourceOptions::StorageModeShared)
            .unwrap();
        let command = state.backend.command_queue.commandBuffer().unwrap();
        let encoder = command.blitCommandEncoder().unwrap();
        unsafe {
            encoder.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                &texture.metal_texture,
                0,
                0,
                MTLOrigin {
                    x: tile.bounds.origin.x.0 as usize,
                    y: tile.bounds.origin.y.0 as usize,
                    z: 0,
                },
                MTLSize {
                    width: tile.bounds.size.width.0 as usize,
                    height: tile.bounds.size.height.0 as usize,
                    depth: 1,
                },
                &buffer,
                0,
                layout.row_stride,
                layout.upload_len,
            );
        }
        encoder.endEncoding();
        command.commit();
        buffer
    }

    fn finish_uploads(atlas: &MetalAtlas) {
        let state = atlas.state.lock();
        let command = state.backend.command_queue.commandBuffer().unwrap();
        command.commit();
        command.waitUntilCompleted();
        assert_eq!(command.status(), MTLCommandBufferStatus::Completed);
    }

    fn assert_snapshot(
        buffer: &ProtocolObject<dyn MTLBuffer>,
        kind: AtlasTextureKind,
        size: Size<DevicePixels>,
        value: u8,
    ) {
        let layout = upload_layout(kind, size, usize::MAX).unwrap();
        // The caller waited for the final command on the same queue; every
        // readback buffer is shared CPU/GPU storage and no writer remains.
        let bytes = unsafe {
            std::slice::from_raw_parts(buffer.contents().cast::<u8>().as_ptr(), layout.upload_len)
        };
        for row in bytes.chunks_exact(layout.row_stride) {
            assert!(row[..layout.row_bytes].iter().all(|byte| *byte == value));
        }
    }

    #[test]
    fn live_uploads_reuse_tiles_and_preserve_gpu_read_order() {
        let Some(atlas) = create_atlas() else { return };
        let size = Size {
            width: DevicePixels(3),
            height: DevicePixels(2),
        };
        for key in [
            make_image_key(500, 0),
            AtlasKey::Svg(gpui::RenderSvgParams {
                path: "test-live-mask".into(),
                size,
            }),
        ] {
            let kind = key.texture_kind();
            let len = upload_layout(kind, size, usize::MAX).unwrap().input_len;
            let first = atlas
                .write_bytes(&key, size, &vec![1; len])
                .unwrap()
                .unwrap();
            let mut snapshots = Vec::new();
            // A prior GPU read must see its frame even when later writes have
            // already been queued. Staging buffers are dropped by each call.
            snapshots.push((snapshot(&atlas, first), 1));
            for value in 2..=12 {
                let tile = atlas
                    .write_bytes(&key, size, &vec![value; len])
                    .unwrap()
                    .unwrap();
                assert_eq!(tile, first);
                snapshots.push((snapshot(&atlas, tile), value));
            }
            finish_uploads(&atlas);
            for (buffer, value) in snapshots {
                assert_snapshot(&buffer, kind, size, value);
            }
            atlas.remove(&key);
            assert!(atlas.tile(&key).is_none());
            assert!(atlas.metal_texture(first.texture_id).is_none());
        }
    }

    #[test]
    fn metal_textures_land_in_their_tile_and_are_released_after_the_copy() {
        let Some(atlas) = create_atlas() else { return };
        let size = Size {
            width: DevicePixels(3),
            height: DevicePixels(2),
        };
        let source = |format| {
            let state = atlas.state.lock();
            let desc = MTLTextureDescriptor::new();
            desc.setPixelFormat(format);
            unsafe {
                desc.setWidth(3);
                desc.setHeight(2);
            }
            desc.setStorageMode(if state.backend.supports_shared_storage {
                MTLStorageMode::Shared
            } else {
                MTLStorageMode::Managed
            });
            let texture = state
                .backend
                .device
                .newTextureWithDescriptor(&desc)
                .unwrap();
            unsafe {
                texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                    MTLRegion {
                        origin: MTLOrigin { x: 0, y: 0, z: 0 },
                        size: MTLSize {
                            width: 3,
                            height: 2,
                            depth: 1,
                        },
                    },
                    0,
                    NonNull::from([7u8; 24].as_slice()).cast(),
                    12,
                );
            }
            texture
        };
        let handle = |texture: &Retained<ProtocolObject<dyn MTLTexture>>| {
            GpuTextureHandle(Retained::as_ptr(texture).cast_mut().cast())
        };
        let key = make_image_key(700, 0);
        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        let bgra = source(MTLPixelFormat::BGRA8Unorm);
        let tile = atlas
            .upload_from_metal(&key, size, handle(&bgra), None, owner.clone())
            .unwrap()
            .unwrap();
        let shot = snapshot(&atlas, tile);
        finish_uploads(&atlas);
        assert_snapshot(&shot, AtlasTextureKind::Polychrome, size, 7);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while Arc::strong_count(&owner) > 1 {
            assert!(
                std::time::Instant::now() < until,
                "the owner outlived the copy"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(
            atlas
                .upload_from_metal(&key, size, handle(&bgra), None, owner.clone())
                .unwrap(),
            Some(tile),
            "a second frame overwrites the tile in place"
        );
        let rgba = source(MTLPixelFormat::RGBA8Unorm);
        assert!(
            atlas
                .upload_from_metal(&make_image_key(701, 0), size, handle(&rgba), None, owner)
                .unwrap()
                .is_none()
        );
        finish_uploads(&atlas);
    }

    #[test]
    fn live_upload_validation_resize_and_stats_preserve_other_tiles() {
        let Some(atlas) = create_atlas() else { return };
        let key = make_image_key(600, 0);
        let neighbor = make_image_key(601, 0);
        let small = Size {
            width: DevicePixels(3),
            height: DevicePixels(2),
        };
        let big = Size {
            width: DevicePixels(7),
            height: DevicePixels(4),
        };
        let first = atlas.write_bytes(&key, small, &[7; 24]).unwrap().unwrap();
        let next = atlas
            .write_bytes(&neighbor, small, &[9; 24])
            .unwrap()
            .unwrap();
        assert_eq!(first.texture_id, next.texture_id);
        // Rejected input must not remove or mutate the working mapping.
        assert!(atlas.write_bytes(&key, small, &[0; 23]).unwrap().is_none());
        assert_eq!(atlas.tile(&key), Some(first));
        let before = snapshot(&atlas, first);
        let resized = atlas.write_bytes(&key, big, &[8; 112]).unwrap().unwrap();
        assert_eq!(resized.bounds.size, big);
        assert_ne!(resized, first);
        let after = snapshot(&atlas, resized);
        let beside = snapshot(&atlas, next);
        finish_uploads(&atlas);
        assert_snapshot(&before, AtlasTextureKind::Polychrome, small, 7);
        assert_snapshot(&after, AtlasTextureKind::Polychrome, big, 8);
        assert_snapshot(&beside, AtlasTextureKind::Polychrome, small, 9);
        let stats = atlas.stats().unwrap();
        assert_eq!(stats.image_keys, 2);
        assert_eq!(stats.image_pixels, 34);
        assert_eq!(stats.kinds[AtlasTextureKind::Polychrome as usize].tiles, 2);
        atlas.remove(&key);
        assert!(atlas.tile(&key).is_none());
        assert_eq!(atlas.tile(&neighbor), Some(next));
        assert_eq!(atlas.stats().unwrap().image_keys, 1);
        atlas.remove(&neighbor);
        let stats = atlas.stats().unwrap();
        assert_eq!(stats.keys, 0);
        assert_eq!(stats.kinds[AtlasTextureKind::Polychrome as usize].pages, 0);
    }

    #[test]
    fn live_upload_layout_rejects_invalid_sizes_and_short_rows() {
        let size = Size {
            width: DevicePixels(3),
            height: DevicePixels(2),
        };
        let mono = upload_layout(AtlasTextureKind::Monochrome, size, 6).unwrap();
        let color = upload_layout(AtlasTextureKind::Polychrome, size, 24).unwrap();
        assert_eq!(
            (mono.row_bytes, mono.row_stride, mono.upload_len),
            (3, 256, 512)
        );
        assert_eq!(
            (color.row_bytes, color.row_stride, color.upload_len),
            (12, 256, 512)
        );
        assert!(upload_layout(AtlasTextureKind::Monochrome, size, 5).is_none());
        assert!(upload_layout(AtlasTextureKind::Polychrome, size, 23).is_none());
        assert!(upload_layout(AtlasTextureKind::Subpixel, size, usize::MAX).is_none());
        for width in [-1, 0, 16385, i32::MAX] {
            assert!(
                upload_layout(
                    AtlasTextureKind::Polychrome,
                    Size {
                        width: DevicePixels(width),
                        ..size
                    },
                    usize::MAX
                )
                .is_none()
            );
        }
    }

    #[test]
    fn test_texture_upload_preserves_pixel_layout() -> Result<()> {
        let Some(atlas) = create_atlas() else {
            return Ok(());
        };
        let mut state = atlas.state.lock();
        for (kind, bytes_per_pixel) in [
            (AtlasTextureKind::Monochrome, 1),
            (AtlasTextureKind::Polychrome, 4),
        ] {
            let texture = state.backend.push_texture(
                size(DevicePixels(8), DevicePixels(8)),
                kind,
                false,
                true,
            )?;
            texture.upload(
                Point::default(),
                &AtlasUpload::new(
                    kind,
                    size(DevicePixels(8), DevicePixels(8)),
                    &vec![0; 8 * 8 * bytes_per_pixel],
                )?,
            )?;
            let pixels = (1..=3 * 2 * bytes_per_pixel)
                .map(|value| value as u8)
                .collect::<Vec<_>>();
            texture.upload(
                point(DevicePixels(2), DevicePixels(3)),
                &AtlasUpload::new(kind, size(DevicePixels(3), DevicePixels(2)), &pixels)?,
            )?;
            let mut actual = vec![0; 8 * 8 * bytes_per_pixel];
            unsafe {
                texture
                    .metal_texture
                    .getBytes_bytesPerRow_fromRegion_mipmapLevel(
                        NonNull::from(actual.as_mut_slice()).cast(),
                        8 * bytes_per_pixel,
                        MTLRegion {
                            origin: MTLOrigin { x: 0, y: 0, z: 0 },
                            size: MTLSize {
                                width: 8,
                                height: 8,
                                depth: 1,
                            },
                        },
                        0,
                    );
            }
            let mut expected = vec![0; actual.len()];
            for row in 0..2 {
                let start = ((row + 3) * 8 + 2) * bytes_per_pixel;
                let source = row * 3 * bytes_per_pixel;
                expected[start..start + 3 * bytes_per_pixel]
                    .copy_from_slice(&pixels[source..source + 3 * bytes_per_pixel]);
            }
            assert_eq!(actual, expected);
        }
        Ok(())
    }

    #[test]
    fn test_oversized_tiles_use_dedicated_exact_size_textures() {
        let Some(atlas) = create_atlas() else {
            return;
        };

        let wide = size(DevicePixels(1400), DevicePixels(300));
        let small = size(DevicePixels(32), DevicePixels(32));

        let wide_key = make_image_key(1, 0);
        let small_key = make_image_key(2, 0);

        let wide_tile = insert_tile(&atlas, wide_key.clone(), wide);
        let small_tile = insert_tile(&atlas, small_key, small);

        assert_ne!(wide_tile.texture_id, small_tile.texture_id);
        let wide_texture = atlas
            .metal_texture(wide_tile.texture_id)
            .expect("wide texture should exist");
        assert_eq!(wide_texture.width(), 1400);
        assert_eq!(wide_texture.height(), 300);
        assert_eq!(
            atlas.texture_bytes(wide_tile.texture_id),
            wide_texture.allocatedSize().max(1400 * 300 * 4)
        );

        atlas.remove(&wide_key);
        assert!(atlas.metal_texture(wide_tile.texture_id).is_none());
        assert!(atlas.metal_texture(small_tile.texture_id).is_some());
    }

    #[test]
    fn test_in_flight_packed_tile_deallocation_waits_for_frame_completion() {
        let Some(atlas) = create_atlas().map(Arc::new) else {
            return;
        };

        let small = size(DevicePixels(64), DevicePixels(64));
        let medium = size(DevicePixels(500), DevicePixels(500));

        let keeper_tile = insert_tile(&atlas, make_image_key(1, 0), small);
        let key_a = make_image_key(2, 0);
        let tile_a = insert_tile(&atlas, key_a.clone(), medium);
        let tile_b = insert_tile(&atlas, make_image_key(3, 0), medium);
        assert_eq!(keeper_tile.texture_id, tile_a.texture_id);
        assert_eq!(keeper_tile.texture_id, tile_b.texture_id);

        let frame_guard = atlas.begin_frame();
        atlas.remove(&key_a);

        let key_in_flight = make_image_key(4, 0);
        let tile_while_in_flight = insert_tile(&atlas, key_in_flight.clone(), medium);
        assert_ne!(tile_while_in_flight.texture_id, keeper_tile.texture_id);
        atlas.remove(&key_in_flight);

        drop(frame_guard);

        let tile_after_complete = insert_tile(&atlas, make_image_key(5, 0), medium);
        assert_eq!(tile_after_complete.texture_id, keeper_tile.texture_id);
    }

    #[test]
    fn test_cancelled_frame_does_not_retire_earlier_in_flight_frame() {
        let Some(atlas) = create_atlas().map(Arc::new) else {
            return;
        };

        let small = size(DevicePixels(64), DevicePixels(64));
        let medium = size(DevicePixels(500), DevicePixels(500));

        let keeper_tile = insert_tile(&atlas, make_image_key(1, 0), small);
        let key_a = make_image_key(2, 0);
        let tile_a = insert_tile(&atlas, key_a.clone(), medium);
        let tile_b = insert_tile(&atlas, make_image_key(3, 0), medium);
        assert_eq!(keeper_tile.texture_id, tile_a.texture_id);
        assert_eq!(keeper_tile.texture_id, tile_b.texture_id);

        let frame_one = atlas.begin_frame();
        atlas.remove(&key_a);
        let frame_two = atlas.begin_frame();
        drop(frame_two);

        let key_while_frame_one_active = make_image_key(4, 0);
        let tile_while_active = insert_tile(&atlas, key_while_frame_one_active.clone(), medium);
        assert_ne!(tile_while_active.texture_id, keeper_tile.texture_id);
        atlas.remove(&key_while_frame_one_active);

        drop(frame_one);

        let tile_after_frame_one = insert_tile(&atlas, make_image_key(5, 0), medium);
        assert_eq!(tile_after_frame_one.texture_id, keeper_tile.texture_id);
    }

    #[test]
    fn test_tiny_tile_churn_does_not_overlap_live_tile() {
        let Some(atlas) = create_atlas() else {
            return;
        };

        let total = 65_535usize;
        let tiny = size(DevicePixels(1), DevicePixels(1));
        let mut tiles = Vec::with_capacity(total);
        for index in 0..total {
            tiles.push(insert_tile(&atlas, make_image_key(index + 1, 0), tiny));
        }

        let keeper_tile = *tiles.last().expect("keeper tile should exist");
        for index in 0..(total - 1) {
            atlas.remove(&make_image_key(index + 1, 0));
        }

        let replacement = insert_tile(&atlas, make_image_key(total + 1, 0), tiny);
        if replacement.texture_id == keeper_tile.texture_id {
            assert_ne!(replacement.bounds.origin, keeper_tile.bounds.origin);
        }

        let mono_size = size(DevicePixels(1), DevicePixels(8));
        let mono_bytes = [255u8; 8];
        let mut mono_tiles = Vec::with_capacity(total);
        for index in 0..total {
            let key = AtlasKey::Svg(gpui::RenderSvgParams {
                path: gpui::SharedString::from(format!("g{index}")),
                size: mono_size,
            });
            let tile = atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((mono_size, Cow::Borrowed(&mono_bytes))))
                })
                .expect("monochrome allocation should succeed")
                .expect("callback returns Some");
            mono_tiles.push(tile);
        }

        let mono_keeper = *mono_tiles.last().expect("mono keeper should exist");
        for index in 0..(total - 1) {
            atlas.remove(&AtlasKey::Svg(gpui::RenderSvgParams {
                path: gpui::SharedString::from(format!("g{index}")),
                size: mono_size,
            }));
        }

        let mono_replacement = atlas
            .get_or_insert_with(
                AtlasKey::Svg(gpui::RenderSvgParams {
                    path: gpui::SharedString::from("g_replacement"),
                    size: mono_size,
                }),
                &mut || Ok(Some((mono_size, Cow::Borrowed(&mono_bytes)))),
            )
            .expect("monochrome replacement allocation should succeed")
            .expect("callback returns Some");
        if mono_replacement.texture_id == mono_keeper.texture_id {
            assert_ne!(mono_replacement.bounds.origin, mono_keeper.bounds.origin);
        }
    }

    #[test]
    fn test_transient_and_small_keeper_cycles_do_not_fragment_pages() {
        let Some(atlas) = create_atlas() else {
            return;
        };

        for (base_id, transient_side) in [(0usize, 1000i32), (100usize, 500i32)] {
            let transient_size = size(DevicePixels(transient_side), DevicePixels(transient_side));
            let keeper_size = size(DevicePixels(8), DevicePixels(8));
            for step in 0..17 {
                let transient_key = make_image_key(base_id + step * 2, 0);
                let keeper_key = make_image_key(base_id + step * 2 + 1, 0);
                insert_tile(&atlas, transient_key.clone(), transient_size);
                insert_tile(&atlas, keeper_key, keeper_size);
                atlas.remove(&transient_key);
            }
        }

        let live_polychrome_textures = atlas
            .state
            .lock()
            .backend
            .polychrome_textures
            .textures
            .iter()
            .filter(|slot| slot.is_some())
            .count();
        assert_eq!(live_polychrome_textures, 1);
    }

    fn create_atlas() -> Option<MetalAtlas> {
        let device = MTLCreateSystemDefaultDevice()?;
        let command_queue = device.newCommandQueue()?;
        let supports_shared_storage =
            cfg!(target_os = "ios") || device.supportsFamily(MTLGPUFamily::Apple1);
        Some(MetalAtlas::new(
            device,
            command_queue,
            Arc::default(),
            supports_shared_storage,
        ))
    }

    fn make_image_key(image_id: usize, frame_index: usize) -> AtlasKey {
        AtlasKey::Image(gpui::RenderImageParams {
            image_id: gpui::ImageId(image_id),
            frame_index,
        })
    }

    fn insert_tile(atlas: &MetalAtlas, key: AtlasKey, size: Size<DevicePixels>) -> AtlasTile {
        atlas
            .get_or_insert_with(key, &mut || {
                let byte_count = (size.width.0 as usize) * (size.height.0 as usize) * 4;
                Ok(Some((size, Cow::Owned(vec![0u8; byte_count]))))
            })
            .expect("inserting atlas tile")
            .expect("retrieving inserted atlas tile")
    }
}
