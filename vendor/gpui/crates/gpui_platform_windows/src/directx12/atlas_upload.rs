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

#[derive(Default)]
pub(super) struct UploadBatch {
    active: Vec<Upload>,
    pool: Vec<(u64, Upload)>,
    #[cfg(test)]
    allocations: usize,
    copies: Vec<Copy>,
}

impl UploadBatch {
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
            let page = if let Some(i) = self
                .pool
                .iter()
                .position(|(fence, p)| *fence <= completed && length <= p.capacity)
            {
                self.pool.swap_remove(i).1
            } else {
                let capacity = length.max(PAGE_BYTES);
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
    }

    pub(super) fn flush(&mut self, gpu: &Device) -> Result<()> {
        // The submission retains its own references until the fence completes.
        self.pool.retain_mut(|(_, page)| {
            page.idle_flushes += 1;
            page.idle_flushes < IDLE_FLUSHES
        });
        if self.copies.is_empty() {
            return Ok(());
        }
        let _profile = gpui::native_profiling::current_span("native", "D3D12 flush atlas uploads");
        let mut owners: Vec<KeepAlive> = Vec::with_capacity(self.active.len() + self.copies.len());
        owners.extend(
            self.active
                .iter()
                .map(|p| Arc::new(p.resource.clone()) as KeepAlive),
        );
        // Batched tiles are distinct live allocations (`cancel` drops a freed
        // tile's copy before its space can be reused), so the copies never
        // overlap: transition each page once around all of them.
        let mut pages: Vec<&ID3D12Resource> = Vec::new();
        for copy in &self.copies {
            if !pages
                .iter()
                .any(|page| page.as_raw() == copy.destination.as_raw())
            {
                pages.push(&copy.destination);
            }
        }
        owners.extend(pages.iter().map(|p| Arc::new((*p).clone()) as KeepAlive));
        let fence = gpu.submit(owners, |commands| {
            transitions(
                commands,
                &pages,
                ATLAS_STATE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            for copy in &self.copies {
                let target = TextureLocation::subresource(&copy.destination, 0);
                let source =
                    TextureLocation::placed(&self.active[copy.upload].resource, copy.footprint);
                unsafe {
                    commands.CopyTextureRegion(
                        target.raw(),
                        copy.tile.bounds.left().0 as u32,
                        copy.tile.bounds.top().0 as u32,
                        0,
                        source.raw(),
                        None,
                    );
                }
            }
            transitions(
                commands,
                &pages,
                D3D12_RESOURCE_STATE_COPY_DEST,
                ATLAS_STATE,
            );
            Ok(())
        })?;
        self.copies.clear();
        for mut page in self.active.drain(..) {
            if page.capacity == PAGE_BYTES && self.pool.len() < MAX_IDLE_PAGES {
                page.used = 0;
                page.idle_flushes = 0;
                self.pool.push((fence, page));
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> (usize, usize) {
        (self.copies.len(), self.active.len())
    }

    #[cfg(test)]
    pub(super) fn pooled_pages(&self) -> usize {
        self.pool.len()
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
