use super::{VnDrawGlyph, VnDrawingState};
use crate::scheduler::Instant;
use crate::{
    DevicePixels, FontId, GlyphId, GlyphShadowParams, IsZero, RenderGlyphParams, Size,
    WindowTextSystem,
    color::f16_bits,
    point, px, size,
    support::collections::FxHashMap,
    text_system::{PHASE_DENOMINATOR, blur_glyph_coverage, phases_for},
};
use etagere::{AllocId, BucketedAtlasAllocator, size2};
use parking_lot::Mutex;
use std::{sync::Arc, time::Duration};

/// Table entries of one glyph: a picture per horizontal phase.
pub(super) const PHASES: u32 = 5;
/// How long a view holds still before its text is drawn at its exact size.
const REST: Duration = Duration::from_millis(200);
/// Glyph pictures for a new zoom are made for at most this long per frame; until its own is
/// ready, a glyph is drawn from the picture it had.
const FRAME_BUDGET: Duration = Duration::from_millis(3);
/// Between two size steps the GPU scales the picture.
const STEP: f32 = 1.25;
/// Glyphs beyond this size are scaled up from it.
const MAX_PPEM: f32 = 256.;
const MIN_PPEM: f32 = 2.;
/// With more glyphs than this, only those in sight are made.
const SMALL_SET: usize = 256;

const EXACT: u32 = 0x8_0000;
const COLOR: u32 = 0x10_0000;

const NO_TILE: u32 = u32::MAX;

/// A glyph as a drawing asks for it; `view` is the world whose zoom it follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct GlyphKey {
    pub font_id: FontId,
    pub glyph_id: GlyphId,
    pub font_size: u32,
    /// The standard deviation of a `text-shadow` in the world's units, as bits.
    pub shadow: Option<u32>,
    pub emoji: bool,
    pub dilation: u8,
    pub view: u32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Glyph {
    key: GlyphKey,
    /// Parts that show it.
    uses: u32,
    tiles: [u32; PHASES as usize],
    /// The scale asked for last, and whether that was an exact one.
    asked: Option<(f32, bool)>,
}

/// The glyphs of a drawing, each with [`PHASES`] entries in the table the shader reads.
#[derive(Debug, Default)]
pub(super) struct Glyphs {
    list: Vec<Glyph>,
    index: FxHashMap<GlyphKey, u32>,
    free: Vec<u32>,
}

impl Glyphs {
    pub fn hold(&mut self, key: GlyphKey) -> (u32, bool) {
        let mut added = false;
        let id = *self.index.entry(key).or_insert_with(|| {
            added = true;
            let glyph = Glyph {
                key,
                uses: 0,
                tiles: [NO_TILE; PHASES as usize],
                asked: None,
            };
            match self.free.pop() {
                Some(id) => {
                    self.list[id as usize] = glyph;
                    id
                }
                None => {
                    self.list.push(glyph);
                    self.list.len() as u32 - 1
                }
            }
        });
        self.list[id as usize].uses += 1;
        (id, added)
    }

    pub fn release(&mut self, id: u32, atlas: Option<&Arc<Mutex<VnGlyphAtlas>>>) {
        let glyph = &mut self.list[id as usize];
        glyph.uses -= 1;
        if glyph.uses > 0 {
            return;
        }
        let tiles = std::mem::replace(&mut glyph.tiles, [NO_TILE; PHASES as usize]);
        self.index.remove(&glyph.key);
        self.free.push(id);
        if let Some(atlas) = atlas {
            atlas.lock().release(&tiles);
        }
    }

    pub fn len(&self) -> u32 {
        self.list.len() as u32
    }

    pub fn release_tiles(&mut self, atlas: &Mutex<VnGlyphAtlas>) {
        let mut atlas = atlas.lock();
        for glyph in &mut self.list {
            atlas.release(&std::mem::replace(
                &mut glyph.tiles,
                [NO_TILE; PHASES as usize],
            ));
            glyph.asked = None;
        }
    }
}

/// How the text of one world stands to its zoom.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Zoom {
    /// Device pixels per unit of the world, the smaller axis.
    pub scale: f32,
    offset: [f32; 2],
    moved_at: Option<Instant>,
    /// The scale every glyph needed so far has been asked for at.
    served: Option<(f32, bool)>,
}

impl Zoom {
    pub fn at_rest(&self) -> bool {
        self.moved_at.is_none()
    }

    pub fn rests_at(&self) -> Option<Instant> {
        self.moved_at.map(|at| at + REST)
    }

    pub fn glyphs_changed(&mut self) {
        self.served = None;
    }

    /// Whether anything about this world's text may be due.
    fn follow(&mut self, scale: f32, offset: [f32; 2], now: Instant) -> Option<(f32, bool)> {
        if self.scale != scale || self.offset != offset {
            if self.scale != 0. {
                self.moved_at = Some(now);
            }
            self.scale = scale;
            self.offset = offset;
        }
        if self.moved_at.is_some_and(|at| now - at >= REST) {
            self.moved_at = None;
        }
        let want = if self.at_rest() {
            (scale, true)
        } else {
            (step_of(scale), false)
        };
        let served = self.served.is_some_and(|had| serves(had, want, scale));
        (!served).then_some(want)
    }
}

fn step_of(scale: f32) -> f32 {
    STEP.powf((scale.ln() / STEP.ln()).round())
}

/// Whether pictures made for `had` do for `want`: a pan keeps the exact ones.
fn serves(had: (f32, bool), want: (f32, bool), scale: f32) -> bool {
    had == want || (!want.1 && had.1 && had.0 == scale)
}

impl VnDrawingState {
    /// Follows the zoom of every world and makes the glyph pictures it needs.
    pub(crate) fn prepare_text(
        &mut self,
        unit: f32,
        in_sight: impl Fn(&Self, u32) -> bool,
        text: &WindowTextSystem,
        atlas: &Arc<Mutex<VnGlyphAtlas>>,
        now: Instant,
    ) {
        if !self
            .atlas
            .as_ref()
            .is_some_and(|own| Arc::ptr_eq(own, atlas))
        {
            if let Some(old) = self.atlas.replace(atlas.clone()) {
                self.glyphs.release_tiles(&old);
            }
            for world in &mut self.worlds {
                world.zoom.glyphs_changed();
            }
        }
        let started = Instant::now();
        let mut sight: Option<Vec<bool>> = None;
        self.unfinished = false;
        for view in 0..self.worlds.len() as u32 {
            let world = &mut self.worlds[view as usize];
            let scale = world.scale[0].min(world.scale[1]) * unit;
            if !(scale > 0. && scale.is_finite()) {
                continue;
            }
            let Some(want) = world.zoom.follow(scale, world.offset, now) else {
                continue;
            };
            let limited = self.glyphs.index.len() > SMALL_SET;
            if limited && sight.is_none() {
                let mut seen = vec![false; self.glyphs.list.len()];
                for part in &self.order {
                    if in_sight(self, *part) {
                        for id in &self.meta[*part as usize].glyphs {
                            seen[*id as usize] = true;
                        }
                    }
                }
                sight = Some(seen);
            }
            let mut complete = true;
            for id in 0..self.glyphs.list.len() {
                let glyph = self.glyphs.list[id];
                if glyph.uses == 0
                    || glyph.key.view != view
                    || glyph.asked.is_some_and(|had| serves(had, want, scale))
                {
                    continue;
                }
                if limited && !sight.as_ref().is_some_and(|sight| sight[id]) {
                    complete = false;
                    continue;
                }
                if glyph.asked.is_some() && started.elapsed() >= FRAME_BUDGET {
                    self.unfinished = true;
                    complete = false;
                    break;
                }
                self.make_glyph(id as u32, want, text, &mut atlas.lock());
            }
            if complete {
                self.worlds[view as usize].zoom.served = Some(want);
            }
        }
    }

    fn make_glyph(
        &mut self,
        id: u32,
        want: (f32, bool),
        text: &WindowTextSystem,
        atlas: &mut VnGlyphAtlas,
    ) {
        let glyph = &mut self.glyphs.list[id as usize];
        glyph.asked = Some(want);
        let key = glyph.key;
        let font_size = f32::from_bits(key.font_size);
        let ppem = font_size * want.0;
        let (scale, exact) = if (MIN_PPEM..=MAX_PPEM).contains(&ppem) {
            want
        } else {
            (ppem.clamp(MIN_PPEM, MAX_PPEM) / font_size, false)
        };
        let phases = match exact && !key.emoji {
            true => phases_for(font_size * scale),
            false => 1,
        };
        let info = u32::from(f16_bits(scale))
            | u32::from(phases) << 16
            | u32::from(exact) * EXACT
            | u32::from(key.emoji && key.shadow.is_none()) * COLOR;
        let mut entries = [VnDrawGlyph::default(); PHASES as usize];
        let mut tiles = [NO_TILE; PHASES as usize];
        for phase in 0..phases {
            let entry = &mut entries[phase as usize];
            entry.info = info;
            let params = RenderGlyphParams {
                font_id: key.font_id,
                glyph_id: key.glyph_id,
                font_size: px(font_size),
                subpixel_variant: point(phase * (PHASE_DENOMINATOR / phases), 0),
                scale_factor: scale,
                is_emoji: key.emoji,
                subpixel_rendering: false,
                dilation: key.dilation,
            };
            let sigma = key.shadow.map(|sigma| f32::from_bits(sigma) * scale);
            match atlas.hold(params, sigma, text) {
                Held::Tile(tile) => {
                    tiles[phase as usize] = tile;
                    *entry = atlas.entry(tile, info);
                }
                Held::Blank => {}
                Held::Full => {
                    atlas.release(&tiles);
                    return;
                }
            }
        }
        let old = std::mem::replace(&mut self.glyphs.list[id as usize].tiles, tiles);
        atlas.release(&old);
        self.table.write(id * PHASES, &entries);
        self.version += 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TileKey {
    glyph: RenderGlyphParams,
    sigma_quarters: Option<u16>,
}

#[derive(Debug)]
struct Tile {
    key: TileKey,
    alloc: Option<AllocId>,
    origin: [u32; 2],
    size: [u32; 2],
    offset: [i32; 2],
    uses: u32,
    /// When it was used last, for the ones nothing uses.
    freed_at: u64,
}

enum Held {
    Tile(u32),
    /// The glyph has no picture, like a space.
    Blank,
    Full,
}

/// A rectangle of the atlas in texels: origin, then size.
pub type VnAtlasRect = [u32; 4];

/// The glyph pictures of one window's drawings: a single-channel texture with a memory budget.
/// The page's own atlas is another one, so a zoom cannot push the page's text out of it.
pub struct VnGlyphAtlas {
    allocator: BucketedAtlasAllocator,
    height: u32,
    pixels: Vec<u8>,
    dirty: Vec<VnAtlasRect>,
    epoch: u64,
    tiles: Vec<Tile>,
    index: FxHashMap<TileKey, u32>,
    free: Vec<u32>,
    clock: u64,
}

impl std::fmt::Debug for VnGlyphAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VnGlyphAtlas")
            .field("height", &self.height)
            .field("tiles", &self.index.len())
            .finish()
    }
}

impl Default for VnGlyphAtlas {
    fn default() -> Self {
        Self {
            allocator: BucketedAtlasAllocator::new(size2(Self::WIDTH as i32, FIRST_HEIGHT as i32)),
            height: FIRST_HEIGHT,
            pixels: vec![0; (Self::WIDTH * FIRST_HEIGHT) as usize],
            dirty: Vec::new(),
            epoch: 1,
            tiles: Vec::new(),
            index: Default::default(),
            free: Vec::new(),
            clock: 0,
        }
    }
}

const FIRST_HEIGHT: u32 = 256;
/// The memory budget: 16 MB at [`VnGlyphAtlas::WIDTH`].
const MAX_HEIGHT: u32 = 8192;

impl VnGlyphAtlas {
    #[allow(missing_docs)]
    pub const WIDTH: u32 = 2048;

    #[allow(missing_docs)]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The rows of the texture, [`Self::WIDTH`] bytes each.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The rectangles a texture filled at `synced` lacks; a new one (0) or one of another height
    /// gets the whole atlas.
    pub fn take_changes(&mut self, synced: &mut u64) -> Vec<VnAtlasRect> {
        let whole = *synced != self.epoch;
        if self.dirty.is_empty() && !whole {
            return Vec::new();
        }
        let dirty = std::mem::take(&mut self.dirty);
        if !dirty.is_empty() {
            self.epoch += 1;
        }
        *synced = self.epoch;
        if whole {
            vec![[0, 0, Self::WIDTH, self.height]]
        } else {
            dirty
        }
    }

    fn entry(&self, tile: u32, info: u32) -> VnDrawGlyph {
        let tile = &self.tiles[tile as usize];
        VnDrawGlyph {
            origin: tile.origin[0] | tile.origin[1] << 16,
            size: tile.size[0] | tile.size[1] << 16,
            raster: (tile.offset[0] as u32 & 0xffff) | (tile.offset[1] as u32) << 16,
            info,
        }
    }

    fn release(&mut self, tiles: &[u32]) {
        self.clock += 1;
        for tile in tiles {
            if let Some(tile) = self.tiles.get_mut(*tile as usize) {
                tile.uses -= 1;
                tile.freed_at = self.clock;
            }
        }
    }

    fn hold(
        &mut self,
        glyph: RenderGlyphParams,
        sigma: Option<f32>,
        text: &WindowTextSystem,
    ) -> Held {
        let key = TileKey {
            glyph,
            sigma_quarters: sigma.map(GlyphShadowParams::quantize_sigma),
        };
        if let Some(id) = self.index.get(&key) {
            self.tiles[*id as usize].uses += 1;
            return Held::Tile(*id);
        }
        let Some((size, offset, planes, bytes)) = rasterize(&key, text) else {
            return Held::Blank;
        };
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        let Some(alloc) = self.place(width * planes, height) else {
            return Held::Full;
        };
        let min = alloc.rectangle.min;
        let origin = [min.x as u32, min.y as u32];
        self.store(origin, [width * planes, height], &bytes);
        let tile = Tile {
            key: key.clone(),
            alloc: Some(alloc.id),
            origin,
            size: [width, height],
            offset,
            uses: 1,
            freed_at: 0,
        };
        let id = match self.free.pop() {
            Some(id) => {
                self.tiles[id as usize] = tile;
                id
            }
            None => {
                self.tiles.push(tile);
                self.tiles.len() as u32 - 1
            }
        };
        self.index.insert(key, id);
        Held::Tile(id)
    }

    fn place(&mut self, width: u32, height: u32) -> Option<etagere::Allocation> {
        if width > Self::WIDTH || height > MAX_HEIGHT {
            return None;
        }
        let wanted = size2(width as i32, height as i32);
        loop {
            if let Some(alloc) = self.allocator.allocate(wanted) {
                return Some(alloc);
            }
            if self.height < MAX_HEIGHT {
                self.height *= 2;
                self.allocator
                    .grow(size2(Self::WIDTH as i32, self.height as i32));
                self.pixels.resize((Self::WIDTH * self.height) as usize, 0);
                self.dirty.clear();
                self.epoch += 1;
            } else if !self.evict() {
                return None;
            }
        }
    }

    /// Drops a quarter of the pictures nothing uses, the ones unused for longest.
    fn evict(&mut self) -> bool {
        let mut unused: Vec<u32> = (0..self.tiles.len() as u32)
            .filter(|id| {
                let tile = &self.tiles[*id as usize];
                tile.uses == 0 && tile.alloc.is_some()
            })
            .collect();
        unused.sort_unstable_by_key(|id| self.tiles[*id as usize].freed_at);
        unused.truncate(unused.len().div_ceil(4));
        for id in &unused {
            let tile = &mut self.tiles[*id as usize];
            if let Some(alloc) = tile.alloc.take() {
                self.allocator.deallocate(alloc);
            }
            self.index.remove(&tile.key);
            self.free.push(*id);
        }
        !unused.is_empty()
    }

    fn store(&mut self, origin: [u32; 2], size: [u32; 2], bytes: &[u8]) {
        let [x, y] = origin.map(|v| v as usize);
        let width = size[0] as usize;
        for (row, line) in bytes.chunks_exact(width).enumerate() {
            let at = (y + row) * Self::WIDTH as usize + x;
            self.pixels[at..at + width].copy_from_slice(line);
        }
        self.dirty.push([origin[0], origin[1], size[0], size[1]]);
    }
}

type Raster = (Size<DevicePixels>, [i32; 2], u32, Vec<u8>);

/// One byte a texel. A colour glyph becomes four pictures side by side: red, green, blue, alpha.
fn rasterize(key: &TileKey, text: &WindowTextSystem) -> Option<Raster> {
    let bounds = text.raster_bounds(&key.glyph).ok()?;
    if bounds.is_zero() {
        return None;
    }
    let (raster, bytes) = text.rasterize_glyph_with_bounds(&key.glyph, bounds).ok()?;
    let offset = [bounds.origin.x.0, bounds.origin.y.0];
    if let Some(sigma_quarters) = key.sigma_quarters {
        let shadow = GlyphShadowParams {
            glyph: key.glyph.clone(),
            sigma_quarters,
        };
        let padding = shadow.padding() as i32;
        let (raster, blurred) = blur_glyph_coverage(raster, &bytes, shadow.sigma());
        return Some((raster, offset.map(|v| v - padding), 1, blurred));
    }
    if !key.glyph.is_emoji {
        return Some((raster, offset, 1, bytes));
    }
    let width = raster.width.0 as usize;
    let mut planes = vec![0; bytes.len()];
    for (texel, bgra) in bytes.chunks_exact(4).enumerate() {
        let (row, column) = (texel / width, texel % width);
        for (plane, channel) in [2, 1, 0, 3].into_iter().enumerate() {
            planes[row * width * 4 + plane * width + column] = bgra[channel];
        }
    }
    Some((size(raster.width, raster.height), offset, 4, planes))
}
