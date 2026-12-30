use super::*;
use gpui::{FontId, GlyphId, ImageId, RenderGlyphParams, RenderImageParams, px};

fn glyph(index: u32, subpixel: bool) -> AtlasKey {
    AtlasKey::Glyph(RenderGlyphParams {
        font_id: FontId(0),
        glyph_id: GlyphId(index),
        font_size: px(14.),
        subpixel_variant: Point { x: 0, y: 0 },
        scale_factor: 1.,
        is_emoji: false,
        subpixel_rendering: subpixel,
        dilation: 0,
    })
}

fn image(index: usize) -> AtlasKey {
    AtlasKey::Image(RenderImageParams {
        image_id: ImageId(index),
        frame_index: 0,
    })
}

fn size(width: i32, height: i32) -> Size<DevicePixels> {
    Size {
        width: DevicePixels(width),
        height: DevicePixels(height),
    }
}

fn cached(
    atlas: &Atlas,
    key: &AtlasKey,
    size: Size<DevicePixels>,
    bytes: &[u8],
) -> Result<AtlasTile> {
    atlas
        .get_or_insert_with(key.clone(), &mut || Ok(Some((size, Cow::Borrowed(bytes)))))?
        .context("Cached atlas tile refused")
}

fn submissions(device: &Device) -> u64 {
    let stats = device.command_stats();
    stats.created + stats.reused
}

fn read_tile(device: &Device, atlas: &Atlas, tile: AtlasTile, bpp: u32) -> Result<Vec<u8>> {
    let texture = atlas
        .get_texture(tile.texture_id)?
        .context("Atlas page missing")?;
    device.read_texture_for_test(
        &texture.resource,
        (tile.bounds.left().0 as u32, tile.bounds.top().0 as u32),
        (
            tile.bounds.size.width.0 as u32,
            tile.bounds.size.height.0 as u32,
        ),
        bpp,
        ATLAS_STATE,
    )
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_cold_atlas_batches_mixed_glyphs_with_aligned_rows_and_releases_staging() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    let before = submissions(&device);
    let mut tiles = Vec::new();
    for index in 0..128u32 {
        let subpixel = index % 2 == 1;
        let value = (index + 1) as u8;
        let bytes = vec![value; if subpixel { 60 } else { 15 }];
        let tile = cached(&atlas, &glyph(index, subpixel), size(5, 3), &bytes)?;
        tiles.push((tile, value));
    }
    assert_eq!(
        submissions(&device),
        before,
        "cache misses must stage without per-glyph submits"
    );
    assert_eq!(atlas.state.lock().backend.uploads.pending().0, 128);
    let mono = atlas
        .get_texture(tiles[0].0.texture_id)?
        .context("Monochrome page missing")?;
    assert_eq!(
        submissions(&device),
        before + 1,
        "all cold glyphs must share one upload submit"
    );
    assert_eq!(
        atlas.state.lock().backend.uploads.pending(),
        (0, 0),
        "idle atlases retain no CPU staging"
    );
    let rgba = atlas
        .get_texture(tiles[1].0.texture_id)?
        .context("Subpixel page missing")?;
    let mono_bytes = device.read_texture_for_test(
        &mono.resource,
        (0, 0),
        (mono.width, mono.height),
        1,
        ATLAS_STATE,
    )?;
    let rgba_bytes = device.read_texture_for_test(
        &rgba.resource,
        (0, 0),
        (rgba.width, rgba.height),
        4,
        ATLAS_STATE,
    )?;
    for (tile, value) in tiles {
        let bpp = if tile.texture_id.kind == AtlasTextureKind::Monochrome {
            1
        } else {
            4
        };
        let bytes = if bpp == 1 { &mono_bytes } else { &rgba_bytes };
        let width = if bpp == 1 { mono.width } else { rgba.width } as usize;
        for row in 0..3 {
            let start = ((tile.bounds.top().0 as usize + row) * width
                + tile.bounds.left().0 as usize)
                * bpp;
            assert_eq!(&bytes[start..start + 5 * bpp], vec![value; 5 * bpp]);
        }
    }
    let before_hit = submissions(&device);
    atlas.get_or_insert_with(glyph(0, false), &mut || panic!("cache hit rebuilt glyph"))?;
    assert_eq!(submissions(&device), before_hit);
    assert!(device.existing_video_bridge().is_none());
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_cold_atlas_full_writers_supersede_pending_copies() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    let tile = cached(&atlas, &image(1), size(5, 3), &[17; 60])?;
    let before_write = submissions(&device);
    let rewritten = atlas
        .write_bytes(&image(1), size(5, 3), &[99; 60])?
        .context("CPU write refused")?;
    assert_eq!(tile.bounds, rewritten.bounds);
    assert_eq!(
        submissions(&device),
        before_write + 1,
        "immediate writer replaces the staged tile"
    );
    assert_eq!(read_tile(&device, &atlas, tile, 4)?, vec![99; 60]);

    let gpu_tile = cached(&atlas, &image(2), size(5, 3), &[37; 60])?;
    let other = Atlas::new(device.clone());
    let other_tile = cached(&other, &image(2), size(5, 3), &[61; 60])?;
    let source = device.create_texture(
        5,
        3,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D12_RESOURCE_FLAG_NONE,
        ATLAS_STATE,
    )?;
    device.upload_texture(&source, (0, 0), (5, 3), 4, &[193; 60], ATLAS_STATE)?;
    let before_gpu = submissions(&device);
    let copied = atlas
        .upload_d3d12(
            &image(2),
            size(5, 3),
            &source,
            ATLAS_STATE,
            None,
            Arc::new(source.clone()),
            true,
        )?
        .context("GPU writer refused")?;
    assert_eq!(copied.bounds, gpu_tile.bounds);
    assert_eq!(
        (
            submissions(&device),
            atlas.state.lock().backend.uploads.pending()
        ),
        (before_gpu, (1, 0)),
        "GPU writer replaces the staged tile"
    );
    assert_eq!(read_tile(&device, &other, other_tile, 4)?, vec![61; 60]);
    assert_eq!(read_tile(&device, &atlas, gpu_tile, 4)?, vec![193; 60]);
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_cold_atlas_cancels_evictions_and_batches_oversized_tiles() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    assert!(cached(&atlas, &image(99), size(5, 3), &[0; 4]).is_err());
    assert_eq!(
        atlas.stats().unwrap().keys,
        0,
        "failed staging must not publish a cache key"
    );
    let before = submissions(&device);
    let mut tiles = Vec::new();
    for index in 0..300 {
        tiles.push(cached(
            &atlas,
            &glyph(index, false),
            size(1, 1),
            &[index as u8],
        )?);
    }
    assert_eq!(submissions(&device), before);
    assert_eq!(atlas.state.lock().backend.uploads.pending().0, 300);
    for index in 0..300 {
        atlas.remove(&glyph(index, false));
    }
    assert_eq!(atlas.state.lock().backend.uploads.pending(), (0, 0));
    assert_eq!(
        atlas.stats().unwrap().kinds[AtlasTextureKind::Monochrome as usize].pages,
        0
    );
    let replacement = cached(&atlas, &glyph(1000, false), size(7, 5), &[52; 35])?;
    assert_eq!(
        replacement.texture_id, tiles[0].texture_id,
        "exercise texture-id reuse after page eviction"
    );
    let before_large = submissions(&device);
    let large_bytes = vec![166; 513 * 513 * 4];
    let large = cached(&atlas, &image(100), size(513, 513), &large_bytes)?;
    assert_eq!(
        submissions(&device),
        before_large,
        "oversized tiles stay in the frame batch"
    );
    assert_eq!(read_tile(&device, &atlas, replacement, 1)?, vec![52; 35]);
    assert_eq!(read_tile(&device, &atlas, large, 4)?, large_bytes);
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_cold_atlas_reuses_small_uploads_and_grows_for_busy_frames() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    let pool = || {
        let state = atlas.state.lock();
        let uploads = &state.backend.uploads;
        (uploads.allocations(), uploads.pooled_bytes())
    };
    let tile = cached(&atlas, &glyph(0, false), size(5, 3), &[73; 15])?;
    assert_eq!(read_tile(&device, &atlas, tile, 1)?, vec![73; 15]);
    assert_eq!(pool(), (1, 256 * 1024));

    let pixels = vec![42; 256 * 1024];
    let first = cached(&atlas, &image(1), size(256, 256), &pixels)?;
    let next = cached(&atlas, &image(2), size(1, 1), &[19; 4])?;
    assert_eq!(read_tile(&device, &atlas, first, 4)?, pixels);
    assert_eq!(read_tile(&device, &atlas, next, 4)?, vec![19; 4]);
    assert_eq!(pool(), (2, 256 * 1024 + 4 * 1024 * 1024));

    let photo = vec![99; 512 * 512 * 4];
    for index in 3..8 {
        cached(&atlas, &image(index), size(512, 512), &photo)?;
    }
    atlas.snapshot(std::iter::empty())?;
    assert_eq!(pool(), (3, 8 * 1024 * 1024));
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_cold_atlas_one_submit_per_photo_frame_and_reuses_retired_pages() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    let mut allocations = 0;
    for frame in 0..2 {
        let before = submissions(&device);
        let mut tiles = Vec::new();
        for index in 0..40 {
            let bytes = vec![(index + frame) as u8; 512 * 512 * 4];
            tiles.push(cached(&atlas, &image(index), size(512, 512), &bytes)?);
        }
        assert_eq!(submissions(&device), before);
        atlas.snapshot(tiles.iter().map(|t| t.texture_id))?;
        assert_eq!(submissions(&device), before + 1);
        let count = atlas.state.lock().backend.uploads.allocations();
        assert_eq!(atlas.state.lock().backend.uploads.pooled_pages(), 2);
        if frame == 0 {
            allocations = count;
        } else {
            assert_eq!(count - allocations, allocations - 2);
        }
        for i in [0, 21, 39] {
            assert_eq!(
                read_tile(&device, &atlas, tiles[i], 4)?,
                vec![(i + frame) as u8; 512 * 512 * 4]
            );
        }
        for index in 0..40 {
            atlas.remove(&image(index));
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_cold_atlas_releases_pages_after_idle_flushes() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    let tile = cached(&atlas, &image(1), size(5, 3), &[73; 60])?;
    atlas.snapshot(std::iter::once(tile.texture_id))?;
    assert_eq!(atlas.state.lock().backend.uploads.pooled_pages(), 1);
    let before = submissions(&device);
    for _ in 0..4 {
        atlas.snapshot(std::iter::empty())?;
    }
    assert_eq!(submissions(&device), before);
    assert_eq!(atlas.state.lock().backend.uploads.pooled_pages(), 0);
    assert_eq!(read_tile(&device, &atlas, tile, 4)?, vec![73; 60]);
    Ok(())
}

const SIDE: u32 = 64;
const FRAME: usize = (SIDE * SIDE * 4) as usize;

fn frame(device: &Device, value: u8) -> Result<ID3D12Resource> {
    let source = device.create_texture(
        SIDE,
        SIDE,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D12_RESOURCE_FLAG_NONE,
        ATLAS_STATE,
    )?;
    let size = (SIDE, SIDE);
    device.upload_texture(&source, (0, 0), size, 4, &vec![value; FRAME], ATLAS_STATE)?;
    Ok(source)
}

fn present(
    atlas: &Atlas,
    surface: usize,
    source: &ID3D12Resource,
    ready: Option<(&ID3D12Fence, u64)>,
    owner: KeepAlive,
) -> Result<AtlasTile> {
    let side = SIDE as i32;
    atlas
        .upload_d3d12(
            &image(surface),
            size(side, side),
            source,
            ATLAS_STATE,
            ready,
            owner,
            true,
        )?
        .context("Surface frame refused")
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_surface_frames_of_a_draw_share_one_submit_and_keep_their_owners() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    let frames = (0..9)
        .map(|i| frame(&device, 10 + i))
        .collect::<Result<Vec<_>>>()?;
    let gates: Vec<ID3D12Fence> = (0..2)
        .map(|_| unsafe { device.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) })
        .collect::<windows::core::Result<_>>()?;
    let owners: Vec<Arc<u32>> = (0..9).map(Arc::new).collect();
    device.wait_idle()?;
    let before = submissions(&device);

    // Surface 0 is written twice, 7 and 8 show one picture, and all share a page.
    present(&atlas, 0, &frames[8], None, owners[8].clone())?;
    let mut tiles = Vec::new();
    for i in 0..8 {
        let ready = gates.get(i).map(|gate| (gate, 1));
        tiles.push(present(&atlas, i, &frames[i], ready, owners[i].clone())?);
    }
    tiles.push(present(&atlas, 8, &frames[7], None, owners[7].clone())?);
    assert!(tiles.iter().all(|t| t.texture_id == tiles[0].texture_id));
    assert_eq!(
        Arc::strong_count(&owners[8]),
        1,
        "a replaced frame is let go at once"
    );
    assert_eq!(submissions(&device), before);
    let texture = atlas.get_texture(tiles[0].texture_id)?.context("page")?;
    assert_eq!(submissions(&device), before + 1);

    std::thread::sleep(std::time::Duration::from_millis(50));
    unsafe { gates[0].Signal(1)? };
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(
        owners[..8].iter().all(|o| Arc::strong_count(o) > 1),
        "held until every producer is done and the copies ran"
    );
    unsafe { gates[1].Signal(1)? };
    device.wait_idle()?;
    assert!(owners.iter().all(|o| Arc::strong_count(o) == 1));
    for (i, tile) in tiles.iter().enumerate() {
        let origin = (tile.bounds.left().0 as u32, tile.bounds.top().0 as u32);
        let size = (SIDE, SIDE);
        let shown =
            device.read_texture_for_test(&texture.resource, origin, size, 4, ATLAS_STATE)?;
        assert_eq!(shown, vec![10 + i.min(7) as u8; FRAME], "surface {i}");
    }

    present(&atlas, 3, &frames[3], None, owners[3].clone())?;
    atlas.remove(&image(3));
    assert_eq!(Arc::strong_count(&owners[3]), 1);
    let before = submissions(&device);
    atlas.snapshot(std::iter::empty())?;
    assert_eq!(submissions(&device), before);
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_surface_frame_the_gpu_refuses_leaves_the_others_and_the_glyphs() -> Result<()> {
    let device = Device::new()?;
    let atlas = Atlas::new(device.clone());
    let good = [frame(&device, 21)?, frame(&device, 22)?];
    let small = device.create_texture(
        8,
        8,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D12_RESOURCE_FLAG_NONE,
        ATLAS_STATE,
    )?;
    let elsewhere = Device::new()?;
    let stranger: ID3D12Fence = unsafe { elsewhere.device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
    let first = present(&atlas, 0, &good[0], None, Arc::new(()))?;
    let bad = present(&atlas, 1, &good[0], None, Arc::new(()))?;
    if device.device.as_raw() != elsewhere.device.as_raw() {
        assert!(present(&atlas, 3, &good[0], Some((&stranger, 1)), Arc::new(())).is_err());
        assert!(!atlas.contains(&image(3)));
    }
    let second = present(&atlas, 2, &good[1], None, Arc::new(()))?;
    let text = cached(&atlas, &glyph(1, false), size(5, 3), &[7; 15])?;
    atlas.state.lock().backend.uploads.break_copy(bad, &small);
    let before = submissions(&device);
    atlas.snapshot(std::iter::empty())?;
    assert_eq!(
        submissions(&device),
        before + 3,
        "two frames and the glyphs, each alone"
    );
    assert_eq!(read_tile(&device, &atlas, first, 4)?, vec![21; FRAME]);
    assert_eq!(read_tile(&device, &atlas, second, 4)?, vec![22; FRAME]);
    assert_eq!(read_tile(&device, &atlas, text, 1)?, vec![7; 15]);
    assert_eq!(atlas.state.lock().backend.uploads.pending(), (0, 0));
    Ok(())
}
