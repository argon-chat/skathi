use super::{VnDrawGlyph, VnDrawingState, VnPaintedDrawing, record};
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
/// Glyph pictures for a new zoom are made for at most this long per frame; until its own is
/// ready, a glyph is drawn from the picture it had.
const FRAME_BUDGET: Duration = Duration::from_millis(3);
/// The same with fine steps, where the picture a glyph had is nearly its own.
const FINE_BUDGET: Duration = Duration::from_micros(600);
/// Up to this step a picture is so near the size wanted that it is drawn as it is, unscaled and on
/// the pixel grid.
const FINE_STEP: f32 = 1.05;
/// Glyphs beyond this size are scaled up from it.
const MAX_PPEM: f32 = 256.;
const MIN_PPEM: f32 = 2.;
/// With more glyphs than this, only those in sight are made.
const SMALL_SET: usize = 256;

const EXACT: u32 = 0x8_0000;
const COLOR: u32 = 0x10_0000;

const NO_TILE: u32 = u32::MAX;

/// How the text of a drawing follows a changing zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VnTextZoom {
    /// The ratio between two sizes glyphs are made at while the zoom changes: 1 for every size, 4 at
    /// most.
    pub step: f32,
    /// How long a view holds still before its picture is drawn exactly.
    pub rest: Duration,
}

impl Default for VnTextZoom {
    fn default() -> Self {
        Self {
            step: 1.25,
            rest: Duration::from_millis(200),
        }
    }
}

impl VnTextZoom {
    pub(super) fn is_fine(&self) -> bool {
        self.step <= FINE_STEP
    }

    /// How far from its own size a picture may be to be drawn unscaled: half a step, and what a
    /// glyph can be behind while the pictures of a step are made.
    pub(super) fn unscaled(&self) -> f32 {
        match self.is_fine() {
            true => (self.step - 1.) * 0.5 + 0.015,
            false => 0.,
        }
    }

    fn step_of(&self, scale: f32) -> f32 {
        match self.step > 1. {
            true => self.step.powf((scale.ln() / self.step.ln()).round()),
            false => scale,
        }
    }
}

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
    /// The scale its pictures were asked for at, and whether that was an exact one.
    asked: Option<(f32, bool)>,
    /// The table has something to draw it from, at whatever scale.
    made: bool,
}

/// The glyphs of a drawing, each with [`PHASES`] entries in the table the shader reads.
#[derive(Debug, Default)]
pub(super) struct Glyphs {
    list: Vec<Glyph>,
    index: FxHashMap<GlyphKey, u32>,
    free: Vec<u32>,
    /// The glyph the last frame had no time for.
    next: usize,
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
                made: false,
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
            glyph.made = false;
        }
    }

    /// Has the pictures made for a zoom in motion made again.
    pub fn forget_steps(&mut self) {
        for glyph in &mut self.list {
            glyph.asked = glyph.asked.filter(|(_, exact)| *exact);
        }
    }
}

/// How the text of one world stands to its zoom.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Zoom {
    /// Device pixels per unit of the world, the smaller axis.
    scale: f32,
    offset: [f32; 2],
    moved_at: Option<Instant>,
    /// The scale every glyph needed so far has been asked for at.
    served: Option<(f32, bool)>,
}

impl Zoom {
    pub fn at_rest(&self) -> bool {
        self.moved_at.is_none()
    }

    pub fn rests_at(&self, zoom: &VnTextZoom) -> Option<Instant> {
        self.moved_at.and_then(|at| at.checked_add(zoom.rest))
    }

    pub fn glyphs_changed(&mut self) {
        self.served = None;
    }

    /// Whether anything about this world's text may be due.
    fn follow(
        &mut self,
        scale: f32,
        offset: [f32; 2],
        text: &VnTextZoom,
        now: Instant,
    ) -> Option<(f32, bool)> {
        if self.scale != scale || self.offset != offset {
            if self.scale != 0. {
                self.moved_at = Some(now);
            }
            self.scale = scale;
            self.offset = offset;
        }
        if self.moved_at.is_some_and(|at| now - at >= text.rest) {
            self.moved_at = None;
        }
        let want = if self.at_rest() {
            (scale, true)
        } else {
            (text.step_of(scale), false)
        };
        let served = self.served.is_some_and(|had| serves(had, want, scale));
        (!served).then_some(want)
    }
}

/// Whether pictures made for `had` do for `want`: a pan keeps the exact ones.
fn serves(had: (f32, bool), want: (f32, bool), scale: f32) -> bool {
    had == want || (!want.1 && had.1 && had.0 == scale)
}

impl VnDrawingState {
    /// Follows the zoom of every world and makes the glyph pictures it needs.
    pub(super) fn prepare_text(
        &mut self,
        unit: f32,
        in_sight: impl Fn(&Self, u32, &record::Extent) -> bool,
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
        let zoom = self.text_zoom;
        let mut sight: Option<Vec<bool>> = None;
        self.unfinished = false;
        self.starved = false;
        for view in 0..self.worlds.len() as u32 {
            let world = &mut self.worlds[view as usize];
            let scale = world.device_scale(unit);
            if !(scale > 0. && scale.is_finite()) {
                continue;
            }
            let Some(want) = world.zoom.follow(scale, world.offset, &zoom, now) else {
                continue;
            };
            let mut limited = self.crowded || self.glyphs.index.len() > SMALL_SET;
            if limited && sight.is_none() {
                sight = Some(self.glyphs_in_sight(&in_sight));
            }
            let mut complete = true;
            let mut full = false;
            let budget = match zoom.is_fine() {
                true => FINE_BUDGET,
                false => FRAME_BUDGET,
            };
            let count = self.glyphs.list.len();
            let first = std::mem::take(&mut self.glyphs.next).min(count);
            for id in (first..count).chain(0..first) {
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
                if glyph.made && (full || started.elapsed() >= budget) {
                    if !full && !self.unfinished {
                        self.unfinished = true;
                        self.glyphs.next = id;
                    }
                    complete = false;
                    continue;
                }
                let mut held = atlas.lock();
                let atlas = &mut *held;
                let mut made = match full {
                    true => Err(Unfit::Full),
                    false => self.make_glyph(id as u32, want, text, atlas),
                };
                if made == Err(Unfit::Full) && !full {
                    if !self.crowded {
                        self.crowded = true;
                        limited = true;
                        sight = Some(self.glyphs_in_sight(&in_sight));
                    }
                    let sight = sight.get_or_insert_with(|| self.glyphs_in_sight(&in_sight));
                    if !sight[id] {
                        complete = false;
                        continue;
                    }
                    if self.free_unseen(sight, atlas) {
                        complete = false;
                        made = self.make_glyph(id as u32, want, text, atlas);
                    }
                }
                let Err(unfit) = made else { continue };
                if unfit == Unfit::Full {
                    full = true;
                    self.starved = true;
                    complete = false;
                }
                // Better a coarse picture than none.
                if !glyph.made {
                    let size = f32::from_bits(glyph.key.font_size);
                    let halves = std::iter::successors(Some(want.0 / 2.), |scale| Some(scale / 2.));
                    let mut halves = halves.take_while(|scale| scale * size >= MIN_PPEM);
                    halves.any(|scale| {
                        self.make_glyph(id as u32, (scale, false), text, atlas)
                            .is_ok()
                    });
                }
                self.glyphs.list[id].asked = (unfit == Unfit::Large).then_some(want);
            }
            self.worlds[view as usize].zoom.served = complete.then_some(want);
        }
    }

    /// Which glyphs can be seen. In a crowded atlas each one counts for itself, else with its part.
    fn glyphs_in_sight(
        &self,
        in_sight: &impl Fn(&Self, u32, &record::Extent) -> bool,
    ) -> Vec<bool> {
        let mut seen = vec![false; self.glyphs.list.len()];
        for part in &self.order {
            let meta = &self.meta[*part as usize];
            if meta.glyphs.is_empty() || !in_sight(self, *part, &meta.bounds) {
                continue;
            }
            if !self.crowded {
                for id in &meta.glyphs {
                    seen[*id as usize] = true;
                }
                continue;
            }
            let items = self.items.data();
            for slot in meta.span.start..meta.span.start + meta.items {
                let item = &items[slot as usize];
                if item[0] & 0xf != record::GLYPH {
                    continue;
                }
                let id = (item[1] / PHASES) as usize;
                seen[id] = seen[id] || {
                    let key = &self.glyphs.list[id].key;
                    in_sight(
                        self,
                        *part,
                        &record::glyph_bounds(items, slot as usize, key),
                    )
                };
            }
        }
        seen
    }

    /// Leaves the atlas to another drawing of the window, but for the glyphs in sight.
    pub(crate) fn yield_tiles(&mut self, painted: &VnPaintedDrawing) -> bool {
        let Some(atlas) = self.atlas.clone() else {
            return false;
        };
        self.crowded = true;
        let sight = self.glyphs_in_sight(&|state: &Self, part, bounds: &record::Extent| {
            state.in_sight(part, bounds, painted)
        });
        self.free_unseen(&sight, &mut atlas.lock())
    }

    /// Takes the pictures of glyphs that cannot be seen away from them.
    fn free_unseen(&mut self, sight: &[bool], atlas: &mut VnGlyphAtlas) -> bool {
        let mut freed = false;
        for (id, glyph) in self.glyphs.list.iter_mut().enumerate() {
            if sight[id] || glyph.tiles.iter().all(|tile| *tile == NO_TILE) {
                continue;
            }
            atlas.release(&std::mem::replace(
                &mut glyph.tiles,
                [NO_TILE; PHASES as usize],
            ));
            glyph.asked = None;
            glyph.made = false;
            let nothing = [VnDrawGlyph::default(); PHASES as usize];
            self.table.write(id as u32 * PHASES, &nothing);
            freed = true;
        }
        if freed {
            for world in &mut self.worlds {
                world.zoom.glyphs_changed();
            }
        }
        freed
    }

    /// Makes the pictures of a glyph for `want`. Without room for them it keeps the ones it has.
    fn make_glyph(
        &mut self,
        id: u32,
        want: (f32, bool),
        text: &WindowTextSystem,
        atlas: &mut VnGlyphAtlas,
    ) -> Result<(), Unfit> {
        let key = self.glyphs.list[id as usize].key;
        let font_size = f32::from_bits(key.font_size);
        let ppem = font_size * want.0;
        let fine = self.text_zoom.is_fine();
        let (scale, exact) = if (MIN_PPEM..=MAX_PPEM).contains(&ppem) {
            (want.0, want.1 || fine)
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
            match atlas.hold(params, sigma, text, fine) {
                Held::Tile(tile) => {
                    tiles[phase as usize] = tile;
                    *entry = atlas.entry(tile, info);
                }
                Held::Blank => {}
                Held::Not(unfit) => {
                    atlas.release(&tiles);
                    return Err(unfit);
                }
            }
        }
        let glyph = &mut self.glyphs.list[id as usize];
        glyph.asked = Some(want);
        glyph.made = true;
        let old = std::mem::replace(&mut glyph.tiles, tiles);
        atlas.release(&old);
        self.table.write(id * PHASES, &entries);
        self.version += 1;
        Ok(())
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
    planes: u32,
    offset: [i32; 2],
    uses: u32,
    /// When it was used last, for the ones nothing uses.
    freed_at: u64,
}

impl Tile {
    fn texels(&self) -> u64 {
        u64::from(self.size[0] * self.planes) * u64::from(self.size[1])
    }
}

enum Held {
    Tile(u32),
    /// The glyph has no picture, like a space.
    Blank,
    Not(Unfit),
}

/// Why a picture has no place in the atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unfit {
    Full,
    /// It would not fit an empty one.
    Large,
}

/// A rectangle of the atlas in texels: origin, then size.
pub type VnAtlasRect = [u32; 4];

/// The glyph pictures of one window's drawings: a single-channel texture with a memory budget.
/// The page's own atlas is another one, so a zoom cannot push the page's text out of it.
pub struct VnGlyphAtlas {
    allocator: BucketedAtlasAllocator,
    height: u32,
    max_height: u32,
    pixels: Vec<u8>,
    dirty: Vec<VnAtlasRect>,
    epoch: u64,
    tiles: Vec<Tile>,
    index: FxHashMap<TileKey, u32>,
    free: Vec<u32>,
    clock: u64,
    /// The texels of the pictures something shows.
    used: u64,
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
        Self::new(MAX_HEIGHT)
    }
}

const FIRST_HEIGHT: u32 = 256;
/// The memory budget: 16 MB at [`VnGlyphAtlas::WIDTH`].
const MAX_HEIGHT: u32 = 8192;

impl VnGlyphAtlas {
    #[allow(missing_docs)]
    pub const WIDTH: u32 = 2048;

    /// An atlas for a GPU with textures of up to `max_texture_size` rows.
    pub fn new(max_texture_size: u32) -> Self {
        Self {
            allocator: BucketedAtlasAllocator::new(size2(Self::WIDTH as i32, FIRST_HEIGHT as i32)),
            height: FIRST_HEIGHT,
            max_height: max_texture_size.clamp(FIRST_HEIGHT, MAX_HEIGHT),
            pixels: vec![0; (Self::WIDTH * FIRST_HEIGHT) as usize],
            dirty: Vec::new(),
            epoch: 1,
            tiles: Vec::new(),
            index: Default::default(),
            free: Vec::new(),
            clock: 0,
            used: 0,
        }
    }

    /// The bytes of the pictures shown, of the texture, and those it may grow to.
    pub fn usage(&self) -> [u64; 3] {
        let rows = |rows: u32| u64::from(Self::WIDTH) * u64::from(rows);
        [self.used, rows(self.height), rows(self.max_height)]
    }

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
                if tile.uses == 0 {
                    self.used -= tile.texels();
                }
            }
        }
    }

    fn hold(
        &mut self,
        glyph: RenderGlyphParams,
        sigma: Option<f32>,
        text: &WindowTextSystem,
        passing: bool,
    ) -> Held {
        let key = TileKey {
            glyph,
            sigma_quarters: sigma.map(GlyphShadowParams::quantize_sigma),
        };
        if let Some(id) = self.index.get(&key) {
            let tile = &mut self.tiles[*id as usize];
            tile.uses += 1;
            if tile.uses == 1 {
                self.used += tile.texels();
            }
            return Held::Tile(*id);
        }
        let Some((size, offset, planes, bytes)) = rasterize(&key, text) else {
            return Held::Blank;
        };
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        if width * planes > Self::WIDTH || height > self.max_height {
            return Held::Not(Unfit::Large);
        }
        let Some(alloc) = self.place(width * planes, height, passing) else {
            return Held::Not(Unfit::Full);
        };
        let min = alloc.rectangle.min;
        let origin = [min.x as u32, min.y as u32];
        self.store(origin, [width * planes, height], &bytes);
        let tile = Tile {
            key: key.clone(),
            alloc: Some(alloc.id),
            origin,
            size: [width, height],
            planes,
            offset,
            uses: 1,
            freed_at: 0,
        };
        self.used += tile.texels();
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

    /// With `passing` pictures, few of which are wanted again, room is made before the atlas grows.
    fn place(&mut self, width: u32, height: u32, passing: bool) -> Option<etagere::Allocation> {
        let wanted = size2(width as i32, height as i32);
        loop {
            if let Some(alloc) = self.allocator.allocate(wanted) {
                return Some(alloc);
            }
            if passing && self.evict() {
                continue;
            }
            if self.height < self.max_height {
                self.height = (self.height * 2).min(self.max_height);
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
    // The system would keep the bounds of every size a zoom goes through.
    let bounds = text.new_raster_bounds(&key.glyph).ok()?;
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

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::{
        Font, FontMetrics, FontRun, LineLayout, NoopTextSystem, PlatformTextSystem, ScaledPixels,
        TextRenderingMode, TextSystem, hsla,
    };

    /// Every glyph is a full em square.
    struct Squares(NoopTextSystem);

    impl PlatformTextSystem for Squares {
        fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> anyhow::Result<()> {
            self.0.add_fonts(fonts)
        }
        fn all_font_names(&self) -> Vec<String> {
            self.0.all_font_names()
        }
        fn font_id(&self, font: &Font) -> anyhow::Result<FontId> {
            self.0.font_id(font)
        }
        fn font_metrics(&self, font: FontId) -> FontMetrics {
            self.0.font_metrics(font)
        }
        fn typographic_bounds(&self, font: FontId, id: GlyphId) -> anyhow::Result<Bounds<f32>> {
            self.0.typographic_bounds(font, id)
        }
        fn advance(&self, font: FontId, id: GlyphId) -> anyhow::Result<Size<f32>> {
            self.0.advance(font, id)
        }
        fn glyph_for_char(&self, font: FontId, c: char) -> Option<GlyphId> {
            self.0.glyph_for_char(font, c)
        }
        fn glyph_raster_bounds(
            &self,
            glyph: &RenderGlyphParams,
        ) -> anyhow::Result<Bounds<DevicePixels>> {
            let side = DevicePixels((glyph.font_size.0 * glyph.scale_factor).ceil() as i32);
            Ok(Bounds::new(Point::default(), size(side, side)))
        }
        fn rasterize_glyph(
            &self,
            _: &RenderGlyphParams,
            bounds: Bounds<DevicePixels>,
        ) -> anyhow::Result<(Size<DevicePixels>, Vec<u8>)> {
            let texels = bounds.size.width.0 * bounds.size.height.0;
            Ok((bounds.size, vec![255; texels as usize]))
        }
        fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
            self.0.layout_line(text, size, runs)
        }
        fn recommended_rendering_mode(&self, font: FontId, size: Pixels) -> TextRenderingMode {
            self.0.recommended_rendering_mode(font, size)
        }
    }

    const SIDE: f32 = 14.;

    /// A line of glyphs, one em apart.
    fn line(ids: Range<u32>) -> VnPartPaint {
        let mut paint = VnPartPaint::default();
        let look = VnGlyphLook {
            font_id: FontId(1),
            font_size: px(SIDE),
            color: hsla(0., 0., 0., 1.),
            emoji: false,
            shadow: None,
            mode: 0,
            dilation: 0,
        };
        let place = |at: usize| point(px(at as f32 * SIDE), px(0.));
        let glyphs = ids.enumerate().map(|(at, id)| (GlyphId(id), place(at)));
        let glyphs: Vec<_> = glyphs.collect();
        paint.glyphs(&mut Point::default(), 1, &look, &glyphs);
        paint
    }

    struct Shown {
        painted: VnPaintedDrawing,
        text: WindowTextSystem,
        now: Instant,
    }

    impl Shown {
        /// A window of 1000 by 400 device pixels, two to a CSS pixel.
        fn new(rows: u32) -> Self {
            let bounds = Bounds::new(
                Point::default(),
                size(ScaledPixels(1000.), ScaledPixels(400.)),
            );
            let drawing = Arc::new(VnDrawing::default());
            drawing.lock().add_world();
            Self {
                painted: VnPaintedDrawing {
                    order: 0,
                    bounds,
                    content_mask: ContentMask::rect(bounds),
                    transformation: TransformationMatrix::unit(),
                    origin: Point::default(),
                    scale: 2.,
                    opacity: 1.,
                    drawing,
                    glyphs: Arc::new(Mutex::new(VnGlyphAtlas::new(rows))),
                    images: Default::default(),
                },
                text: WindowTextSystem::new(Arc::new(TextSystem::new(Arc::new(Squares(
                    NoopTextSystem,
                ))))),
                now: Instant::now(),
            }
        }

        /// Shows a line of glyphs per range, what it showed before unchanged.
        fn show(&self, lines: impl IntoIterator<Item = Range<u32>>) {
            let mut state = self.painted.drawing.lock();
            let mut parts = state.order.clone();
            for ids in lines.into_iter().skip(parts.len()) {
                let part = state.add_part(1);
                state.store_part(part, &mut line(ids)).unwrap();
                parts.push(part);
            }
            state.set_order(&parts);
        }

        fn frame(&mut self) {
            let mut state = self.painted.drawing.lock();
            let in_sight = |state: &VnDrawingState, part, bounds: &record::Extent| {
                state.in_sight(part, bounds, &self.painted)
            };
            loop {
                state.prepare_text(2., in_sight, &self.text, &self.painted.glyphs, self.now);
                if !state.unfinished {
                    break;
                }
            }
        }

        fn rest_at(&mut self, zoom: f32, x: f32) {
            let mut state = self.painted.drawing.lock();
            state.set_view(1, point(zoom, zoom), point(x, 20.));
            drop(state);
            self.frame();
            self.now += self.painted.drawing.lock().text_zoom.rest;
            self.frame();
        }

        /// The sizes of the glyphs in sight, as the shader decides them.
        fn sizes(&self) -> Vec<(u32, bool)> {
            let state = self.painted.drawing.lock();
            let view = state.views(&self.painted)[1];
            let items = state.items.data();
            let slots = state.order.iter().flat_map(|part| {
                let meta = &state.meta[*part as usize];
                (meta.span.start..meta.span.start + meta.items).map(|slot| (*part, slot as usize))
            });
            slots
                .filter(|(part, slot)| {
                    let key = &state.glyphs.list[(items[*slot][1] / PHASES) as usize].key;
                    let bounds = record::glyph_bounds(items, *slot, key);
                    state.in_sight(*part, &bounds, &self.painted)
                })
                .map(|(_, slot)| {
                    let entry = state.table.data()[items[slot][1] as usize];
                    let exact = entry.info & EXACT != 0 && entry.info & 0xffff == view.flags[1];
                    (entry.size & 0xffff, exact)
                })
                .collect()
        }
    }

    #[test]
    fn text_that_gave_its_tiles_to_new_text_is_there_again() {
        for (count, fresh) in (24..40).flat_map(|count| [(count, 1), (count, 4)]) {
            let mut shown = Shown::new(1024);
            shown.show([0..count]);
            shown.rest_at(8., 0.);
            shown.show([0..count, 1000..1000 + fresh]);
            shown.frame();
            shown.rest_at(8., count as f32 * SIDE * -8. + 480.);
            let sizes = shown.sizes();
            assert!(
                sizes.iter().all(|(size, _)| *size > 0),
                "{fresh} after {count}: {sizes:?}"
            );
        }
    }

    #[test]
    fn text_is_exact_again_at_the_zoom_it_had() {
        let mut shown = Shown::new(8192);
        shown.show((0..400).map(|id| id..id + 1));
        let parts = shown.painted.drawing.lock().order.clone();
        for (at, part) in parts.into_iter().enumerate() {
            let offset = point(at as f32 * SIDE, 0.);
            shown.painted.drawing.lock().move_part(part, offset);
        }
        for zoom in [0.08, 4., 0.08] {
            shown.rest_at(zoom, 0.);
            assert!(shown.sizes().iter().all(|(_, exact)| *exact), "at {zoom}");
        }
    }

    #[test]
    fn fine_steps_follow_a_long_zoom_in_a_small_atlas() {
        let mut shown = Shown::new(8192);
        shown.show([0..60]);
        let zoom = VnTextZoom {
            step: 1.02,
            rest: Duration::MAX,
        };
        shown.painted.drawing.lock().set_text_zoom(zoom);
        for frame in 0..1000 {
            let scale = 0.2 * 20f32.powf(frame as f32 / 1000.);
            let mut state = shown.painted.drawing.lock();
            state.set_view(1, point(scale, scale), Point::default());
            drop(state);
            shown.now += Duration::from_millis(6);
            shown.frame();
            let state = shown.painted.drawing.lock();
            assert!(!state.worlds[1].zoom.at_rest() || frame == 0);
            for glyph in state.glyphs.list.iter() {
                let (made, _) = glyph.asked.unwrap();
                let off = (made / (scale * 2.) - 1.).abs();
                assert!(off <= zoom.unscaled(), "{made} for {scale}");
            }
            let [used, size, _] = state.text_usage();
            assert!(used > 0 && size <= 2 << 20, "{used} of {size}");
        }
    }

    #[test]
    fn a_drawing_gets_the_tiles_another_one_does_not_show() {
        let mut first = Shown::new(1024);
        first.show([0..400]);
        first.rest_at(4., 0.);
        first.rest_at(4., 1e5);
        let mut second = Shown::new(1024);
        second.painted.glyphs = first.painted.glyphs.clone();
        second.show([1000..1400]);
        second.rest_at(9., 0.);
        assert!(second.painted.drawing.lock().is_starved());
        assert!(first.painted.drawing.lock().yield_tiles(&first.painted));
        second.frame();
        assert!(second.sizes().iter().all(|size| *size == (252, true)));
        first.rest_at(4., 0.);
        assert!(first.sizes().iter().all(|size| *size == (112, true)));
    }

    #[test]
    fn text_in_sight_is_exact_at_rest_when_the_atlas_was_full() {
        let mut shown = Shown::new(1024);
        shown.show([0..400]);
        shown.rest_at(1., 0.);
        shown.rest_at(4., 0.);
        for step in 0..40 {
            shown.rest_at(9., step as f32 * -1000.);
            let sizes = shown.sizes();
            assert!((4..9).contains(&sizes.len()));
            assert!(
                sizes.iter().all(|size| *size == (252, true)),
                "step {step}: {sizes:?}"
            );
        }
        // More text in sight than the atlas holds: what has no exact picture is not taken for exact.
        shown.rest_at(1., 0.);
        shown.painted.glyphs = Arc::new(Mutex::new(VnGlyphAtlas::new(256)));
        shown.painted.content_mask.bounds.size.width = ScaledPixels(1e6);
        shown.rest_at(3., 0.);
        let sizes = shown.sizes();
        assert_eq!(sizes.len(), 400);
        assert!(sizes.iter().all(|(size, exact)| !exact || *size == 84));
    }

    #[test]
    fn a_new_glyph_does_not_start_with_the_picture_of_a_removed_one() {
        let mut shown = Shown::new(1024);
        let mut state = shown.painted.drawing.lock();
        let part = state.add_part(1);
        state.store_part(part, &mut line(0..1)).unwrap();
        state.set_order(&[part]);
        drop(state);
        shown.rest_at(1., 0.);
        let mut state = shown.painted.drawing.lock();
        assert_ne!(state.table.data()[0], VnDrawGlyph::default());
        state.set_order(&[]);
        state.remove_part(part);
        let part = state.add_part(1);
        state.store_part(part, &mut line(7..8)).unwrap();
        assert_eq!(state.glyphs.len(), 1);
        assert_eq!(state.table.data()[0], VnDrawGlyph::default());
    }
}
