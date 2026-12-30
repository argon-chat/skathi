//! Frame-local atlas copies backed by fence-retired upload pages.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use gpui::AtlasTile;
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

use super::{
    atlas::ATLAS_STATE,
    device::{Device, KeepAlive, TextureLocation, transitions},
};

const SMALL_PAGE_BYTES: usize = 256 * 1024;
const PAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_IDLE_PAGES: usize = 2;
const IDLE_FLUSHES: u8 = 4;
const COPY_ALIGNMENT: usize = D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize;
const ROW_ALIGNMENT: usize = D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize;

struct Upload {
    resource: ID3D12Resource,
    used: usize,
    capacity: usize,
    idle_flushes: u8,
}

struct Copy {
    upload: usize,
    tile: AtlasTile,
    destination: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

/// A frame its producer finishes on the GPU by `ready`, copied whole into `tile`.
/// The producer may not write `source` again before `owner` drops.
pub(super) struct TextureCopy {
    pub(super) tile: AtlasTile,
    pub(super) source: ID3D12Resource,
    pub(super) source_state: D3D12_RESOURCE_STATES,
    pub(super) destination: ID3D12Resource,
    pub(super) ready: Option<(ID3D12Fence, u64)>,
    pub(super) owner: KeepAlive,
}

#[derive(Default)]
pub(super) struct UploadBatch {
    active: Vec<Upload>,
    pool: Vec<(u64, Upload)>,
    #[cfg(test)]
    allocations: usize,
    copies: Vec<Copy>,
    textures: Vec<TextureCopy>,
    superseded: Vec<KeepAlive>,
}

impl UploadBatch {
    /// Copies `copy` with the next [`Self::flush`], in place of what waits for its tile.
    pub(super) fn queue_texture(&mut self, copy: TextureCopy) {
        self.cancel(copy.tile);
        self.textures.push(copy);
    }

    pub(super) fn queue(
        &mut self,
        gpu: &Device,
        tile: AtlasTile,
        destination: &ID3D12Resource,
        bytes_per_pixel: u32,
        pixels: &[u8],
    ) -> Result<()> {
        let size = (
            tile.bounds.size.width.0 as u32,
            tile.bounds.size.height.0 as u32,
        );
        let origin = (tile.bounds.left().0 as u32, tile.bounds.top().0 as u32);
        let descriptor = unsafe { destination.GetDesc() };
        let expected_pixel_size = match descriptor.Format {
            DXGI_FORMAT_R8_UNORM => 1,
            DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM => 4,
            DXGI_FORMAT_R16G16B16A16_FLOAT => 8,
            _ => 0,
        };
        ensure!(
            descriptor.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                && descriptor.SampleDesc.Count == 1
                && size.0 != 0
                && size.1 != 0
                && bytes_per_pixel != 0
                && bytes_per_pixel == expected_pixel_size
                && u64::from(origin.0) + u64::from(size.0) <= descriptor.Width
                && u64::from(origin.1) + u64::from(size.1) <= u64::from(descriptor.Height),
            "Invalid cached atlas upload dimensions or format"
        );
        let row_bytes = (size.0 as usize)
            .checked_mul(bytes_per_pixel as usize)
            .context("Atlas upload row size overflow")?;
        let packed_bytes = row_bytes
            .checked_mul(size.1 as usize)
            .context("Atlas upload pixel size overflow")?;
        ensure!(
            pixels.len() >= packed_bytes,
            "Atlas upload pixels are too short"
        );
        let row_pitch = align(row_bytes, ROW_ALIGNMENT)?;
        let length = row_pitch
            .checked_mul(size.1 as usize)
            .context("Atlas upload staging size overflow")?;
        let mut offset = align(self.active.last().map_or(0, |p| p.used), COPY_ALIGNMENT)?;
        if self
            .active
            .last()
            .is_none_or(|p| length > p.capacity.saturating_sub(offset))
        {
            let completed = gpu.completed_value();
            let capacity = if self.active.is_empty() && length <= SMALL_PAGE_BYTES {
                SMALL_PAGE_BYTES
            } else {
                length.max(PAGE_BYTES)
            };
            let page = if let Some(i) = self
                .pool
                .iter()
                .position(|(fence, p)| *fence <= completed && capacity <= p.capacity)
            {
                self.pool.swap_remove(i).1
            } else {
                let resource = gpu.create_buffer(
                    capacity as u64,
                    D3D12_HEAP_TYPE_UPLOAD,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                )?;
                #[cfg(test)]
                {
                    self.allocations += 1;
                }
                Upload {
                    resource,
                    capacity,
                    used: 0,
                    idle_flushes: 0,
                }
            };
            self.active.push(page);
            offset = 0;
        }
        let upload = self.active.len() - 1;
        let page = &mut self.active[upload];
        let mut mapped = std::ptr::null_mut();
        let empty = D3D12_RANGE { Begin: 0, End: 0 };
        unsafe { page.resource.Map(0, Some(&empty), Some(&mut mapped))? };
        if mapped.is_null() {
            unsafe { page.resource.Unmap(0, Some(&empty)) };
            anyhow::bail!("Atlas staging buffer mapping returned a null pointer");
        }
        // SAFETY: the aligned region fits this page and no submitted list can
        // still read it. Both row lengths were checked against the source.
        unsafe {
            let dst = mapped.cast::<u8>().add(offset);
            if row_pitch == row_bytes {
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), dst, packed_bytes);
            } else {
                for row in 0..size.1 as usize {
                    std::ptr::copy_nonoverlapping(
                        pixels.as_ptr().add(row * row_bytes),
                        dst.add(row * row_pitch),
                        row_bytes,
                    );
                }
            }
            page.resource.Unmap(
                0,
                Some(&D3D12_RANGE {
                    Begin: offset,
                    End: offset + length,
                }),
            );
        }
        page.used = offset + length;
        self.copies.push(Copy {
            upload,
            tile,
            // This clone remains valid across page removal and texture-id reuse.
            destination: destination.clone(),
            footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: offset as u64,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: descriptor.Format,
                    Width: size.0,
                    Height: size.1,
                    Depth: 1,
                    RowPitch: row_pitch as u32,
                },
            },
        });
        Ok(())
    }

    pub(super) fn cancel(&mut self, tile: AtlasTile) {
        self.copies.retain(|copy| {
            copy.tile.texture_id != tile.texture_id || copy.tile.tile_id != tile.tile_id
        });
        if self.copies.is_empty() {
            self.active.clear();
        }
        let dropped = self.textures.extract_if(.., |copy| {
            copy.tile.texture_id == tile.texture_id && copy.tile.tile_id == tile.tile_id
        });
        self.superseded.extend(dropped.map(|copy| copy.owner));
    }

    /// The owners of canceled copies, to drop once the atlas is unlocked: they run
    /// their producers' code.
    pub(super) fn take_superseded(&mut self) -> Vec<KeepAlive> {
        std::mem::take(&mut self.superseded)
    }

    pub(super) fn flush(&mut self, gpu: &Device) -> Result<()> {
        // The submission retains its own references until the fence completes.
        self.pool.retain_mut(|(_, page)| {
            page.idle_flushes += 1;
            page.idle_flushes < IDLE_FLUSHES
        });
        if self.copies.is_empty() && self.textures.is_empty() {
            return Ok(());
        }
        let _profile = gpui::native_profiling::current_span("native", "D3D12 flush atlas uploads");
        let textures = Arc::new(std::mem::take(&mut self.textures));
        // The GPU may be done with them before this returns.
        self.superseded.push(textures.clone());
        let fence = match self.submit(gpu, &self.copies, &textures, 0..textures.len()) {
            Err(error) if !textures.is_empty() && gpu.usable() => {
                log::warn!(
                    "D3D12 refused a batch of surface frames, copying each alone: {error:#}"
                );
                for i in 0..textures.len() {
                    if let Err(error) = self.submit(gpu, &[], &textures, i..i + 1) {
                        log::error!("D3D12 could not copy a surface frame: {error:#}");
                    }
                }
                self.submit(gpu, &self.copies, &textures, 0..0)?
            }
            submitted => submitted?,
        };
        self.copies.clear();
        for mut page in self.active.drain(..) {
            if page.capacity > PAGE_BYTES {
                continue;
            }
            if self.pool.len() == MAX_IDLE_PAGES {
                let Some(i) = self
                    .pool
                    .iter()
                    .position(|(_, p)| p.capacity < page.capacity)
                else {
                    continue;
                };
                self.pool.swap_remove(i);
            }
            page.used = 0;
            page.idle_flushes = 0;
            self.pool.push((fence, page));
        }
        Ok(())
    }

    /// One list with `copies` and `textures[range]`, whose tiles are all distinct live
    /// allocations (`cancel` drops a freed or rewritten tile's copy), so nothing overlaps:
    /// each page and source is transitioned once around all of them.
    fn submit(
        &self,
        gpu: &Device,
        copies: &[Copy],
        textures: &Arc<Vec<TextureCopy>>,
        range: std::ops::Range<usize>,
    ) -> Result<u64> {
        let mut owners: Vec<KeepAlive> = Vec::with_capacity(self.active.len() + copies.len() + 1);
        owners.extend(
            self.active
                .iter()
                .map(|p| Arc::new(p.resource.clone()) as KeepAlive),
        );
        owners.push(textures.clone());
        let textures = &textures[range];
        let mut pages: Vec<&ID3D12Resource> = Vec::new();
        let destinations = copies.iter().map(|copy| &copy.destination);
        for page in destinations.chain(textures.iter().map(|copy| &copy.destination)) {
            if !pages.iter().any(|known| known.as_raw() == page.as_raw()) {
                pages.push(page);
            }
        }
        owners.extend(pages.iter().map(|p| Arc::new((*p).clone()) as KeepAlive));
        let mut sources: Vec<(&ID3D12Resource, D3D12_RESOURCE_STATES)> = Vec::new();
        let mut ready: Vec<(&ID3D12Fence, u64)> = Vec::new();
        for copy in textures {
            if !sources
                .iter()
                .any(|(known, _)| known.as_raw() == copy.source.as_raw())
            {
                sources.push((&copy.source, copy.source_state));
            }
            if let Some((fence, value)) = &copy.ready {
                match ready
                    .iter_mut()
                    .find(|(known, _)| known.as_raw() == fence.as_raw())
                {
                    Some((_, latest)) => *latest = (*latest).max(*value),
                    None => ready.push((fence, *value)),
                }
            }
        }
        gpu.submit_after(owners, ready, |commands| {
            const TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;
            const FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
            transitions(
                commands,
                pages
                    .iter()
                    .map(|&page| (page, ATLAS_STATE, TO))
                    .chain(sources.iter().map(|&(source, state)| (source, state, FROM))),
            );
            let copy_to = |tile: &AtlasTile, page, source: TextureLocation, region| unsafe {
                commands.CopyTextureRegion(
                    TextureLocation::subresource(page, 0).raw(),
                    tile.bounds.left().0 as u32,
                    tile.bounds.top().0 as u32,
                    0,
                    source.raw(),
                    region,
                );
            };
            for copy in copies {
                let staged = &self.active[copy.upload].resource;
                let source = TextureLocation::placed(staged, copy.footprint);
                copy_to(&copy.tile, &copy.destination, source, None);
            }
            for copy in textures {
                let region = D3D12_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: copy.tile.bounds.size.width.0 as u32,
                    bottom: copy.tile.bounds.size.height.0 as u32,
                    back: 1,
                };
                let source = TextureLocation::subresource(&copy.source, 0);
                copy_to(
                    &copy.tile,
                    &copy.destination,
                    source,
                    Some(&raw const region),
                );
            }
            transitions(
                commands,
                pages
                    .iter()
                    .map(|&page| (page, TO, ATLAS_STATE))
                    .chain(sources.iter().map(|&(source, state)| (source, FROM, state))),
            );
            Ok(())
        })
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> (usize, usize) {
        (self.copies.len() + self.textures.len(), self.active.len())
    }

    /// Points the copy waiting for `tile` at a texture too small for it.
    #[cfg(test)]
    pub(super) fn break_copy(&mut self, tile: AtlasTile, small: &ID3D12Resource) {
        let copy = self.textures.iter_mut().find(|copy| copy.tile == tile);
        copy.expect("a copy waits").source = small.clone();
    }

    #[cfg(test)]
    pub(super) fn pooled_pages(&self) -> usize {
        self.pool.len()
    }

    #[cfg(test)]
    pub(super) fn pooled_bytes(&self) -> usize {
        self.pool.iter().map(|(_, p)| p.capacity).sum()
    }

    #[cfg(test)]
    pub(super) fn allocations(&self) -> usize {
        self.allocations
    }
}

fn align(value: usize, alignment: usize) -> Result<usize> {
    value
        .checked_add(alignment - 1)
        .map(|value| value & !(alignment - 1))
        .context("Atlas upload alignment overflow")
}
