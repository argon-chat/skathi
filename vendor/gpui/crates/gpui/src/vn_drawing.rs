//! vue-native fork: a picture whose items stay on the GPU between frames.
//!
//! A drawing is a list of parts in paint order. Each part keeps its items, compact records of
//! boxes, glyphs, lines and curves, in a range of one buffer. Parts lie in worlds; moving a world
//! or a part changes a constant or one small record, and the last scene is presented again.

mod glyphs;
mod images;
mod kept;
mod record;

pub use glyphs::{VnAtlasRect, VnGlyphAtlas, VnTextZoom};
pub use images::{
    VN_IMAGE_SIDE, VnImage, VnImagePage, VnImagePages, VnImageRows, vn_image_changes,
};
pub use kept::VnKept;
pub(crate) use record::HUGE;
pub(crate) use record::KnownLook;
pub use record::{VnGlyphLook, VnPartPaint, VnRecorded, VnScope, VnStroke, VnWidth};

use crate::scheduler::Instant;
use crate::{
    AtlasKey, AtlasTextureId, Bounds, ContentMask, Pixels, PlatformAtlas, Point, Primitive,
    RenderImageParams, ScaledPixels, TransformationMatrix, WindowTextSystem,
};
use glyphs::{Glyphs, PHASES, Zoom};
use images::PictureUse;
use kept::Freed;
use parking_lot::{Mutex, MutexGuard};
use record::{ImageUse, Slot};
use std::{
    borrow::Cow,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

/// Item slots one instance of the draw covers, four vertices each.
pub const VN_DRAWING_SLOTS: u32 = 16;
/// Views a drawing can have: the element's own and its worlds.
pub const VN_DRAWING_VIEWS: usize = 64;
/// Image textures one draw can bind.
pub const VN_DRAWING_IMAGES: usize = 4;
/// The bytes a frame copies for its drawings. A drawing that needs more is copied alone; the
/// others wait for the next frame.
pub const VN_DRAWING_COPIED: u64 = 128 << 20;
const MAX_SLOTS: u32 = 1 << 22;
const MAX_ITEMS: u32 = 2_000_000;

/// The place and strength of one part.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
#[allow(missing_docs)]
pub struct VnDrawPart {
    pub offset: [f32; 2],
    /// 0 for a part that is not shown.
    pub opacity: f32,
    pub view: u32,
}

/// A glyph picture: its place in the atlas, its size and its offset from the pen as 16-bit pairs,
/// then the scale it was made at (a half float) with the number of phases and flags above it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
#[allow(missing_docs)]
pub struct VnDrawGlyph {
    pub origin: u32,
    pub size: u32,
    pub raster: u32,
    pub info: u32,
}

/// The item slots one instance draws, at most [`VN_DRAWING_SLOTS`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
#[allow(missing_docs)]
pub struct VnDrawChunk {
    pub start: u32,
    pub count: u32,
}

/// How one world lies on the device in this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
#[allow(missing_docs)]
pub struct VnDrawView {
    /// Device pixels per unit on both axes, and where the world's origin lies.
    pub place: [f32; 4],
    /// What the element's transform does beyond scaling evenly.
    pub turn: [f32; 4],
    /// Its translation, the opacity, and device pixels per CSS pixel.
    pub shift: [f32; 4],
    pub clip: [f32; 4],
    pub clip_radii: [f32; 4],
    pub clip_shapes: [u32; 4],
    /// [`AT_REST`], [`TURNED`] and [`FLOORS_PHASES`], then the scales of this world and of pinned
    /// content and how far from them a glyph is drawn unscaled, as half floats.
    pub flags: [u32; 4],
}

const AT_REST: u32 = 1;
const TURNED: u32 = 2;
/// Pens are put on the phase grid as `quantize_glyph_origin` does on this platform.
const FLOORS_PHASES: u32 = 4;

/// A texture with images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VnDrawTexture {
    /// One of the page's atlas.
    Atlas(AtlasTextureId),
    /// A [`VnImagePage`] by its id.
    Page(u64),
}

/// One draw call: its instances and the image textures they read.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct VnDrawRun {
    pub chunks: Range<u32>,
    pub images: [Option<VnDrawTexture>; VN_DRAWING_IMAGES],
}

/// Why a part was not stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VnDrawingFull;

#[derive(Clone, Copy, Debug)]
struct World {
    scale: [f32; 2],
    offset: [f32; 2],
    zoom: Zoom,
}

impl Default for World {
    fn default() -> Self {
        Self {
            scale: [1.; 2],
            offset: [0.; 2],
            zoom: Zoom::default(),
        }
    }
}

impl World {
    fn device_scale(&self, unit: f32) -> f32 {
        self.scale[0].min(self.scale[1]) * unit
    }
}

/// A part's range: room for items, then room for the data they refer to.
#[derive(Clone, Copy, Debug, Default)]
struct Span {
    start: u32,
    items: u32,
    data: u32,
}

#[derive(Debug, Default)]
struct Part {
    span: Span,
    items: u32,
    glyphs: Vec<u32>,
    images: Vec<ImageUse>,
    pictures: Vec<PictureUse>,
    bounds: record::Extent,
}

/// What the renderers keep a copy of.
#[derive(Debug, Default)]
#[allow(missing_docs)]
pub struct VnDrawingState {
    pub items: VnKept<Slot>,
    pub parts: VnKept<VnDrawPart>,
    pub table: VnKept<VnDrawGlyph>,
    pub chunks: VnKept<VnDrawChunk>,
    pub runs: Vec<VnDrawRun>,
    worlds: Vec<World>,
    meta: Vec<Part>,
    free_parts: Vec<u32>,
    freed: Freed,
    order: Vec<u32>,
    order_changed: bool,
    image_count: usize,
    picture_count: usize,
    pictures_changed: bool,
    /// The textures, the changes of images and of their places the pictures were brought up to.
    pictures_seen: ((usize, u64), u64),
    used: u32,
    glyphs: Glyphs,
    text_zoom: VnTextZoom,
    atlas: Option<Arc<Mutex<VnGlyphAtlas>>>,
    /// The atlas was once full: only glyphs in sight keep their pictures.
    crowded: bool,
    /// Glyphs are left to make for a zoom that is shown already.
    unfinished: bool,
    /// Glyphs in sight found no room in the atlas.
    starved: bool,
    version: u64,
}

/// A retained picture. It belongs to one element; the windows that show it keep copies of its
/// buffers.
#[derive(Debug)]
pub struct VnDrawing {
    id: u64,
    state: Mutex<VnDrawingState>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static EXPECTED: AtomicBool = AtomicBool::new(false);

/// Says that this program will show drawings, so renderers made from now on prepare for them.
pub fn vn_expect_drawings() {
    EXPECTED.store(true, Ordering::Relaxed);
}

#[allow(missing_docs)]
pub fn vn_drawings_expected() -> bool {
    EXPECTED.load(Ordering::Relaxed)
}

impl Default for VnDrawing {
    fn default() -> Self {
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(VnDrawingState {
                worlds: vec![World::default()],
                ..Default::default()
            }),
        }
    }
}

impl Drop for VnDrawing {
    fn drop(&mut self) {
        let state = self.state.get_mut();
        if let Some(atlas) = state.atlas.take() {
            state.glyphs.release_tiles(&atlas);
        }
    }
}

impl VnDrawing {
    #[allow(missing_docs)]
    pub fn id(&self) -> u64 {
        self.id
    }

    #[allow(missing_docs)]
    pub fn lock(&self) -> MutexGuard<'_, VnDrawingState> {
        self.state.lock()
    }
}

impl VnDrawingState {
    /// Another number for every change a frame would show.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Adds a world; `None` beyond [`VN_DRAWING_VIEWS`]. World 0 is the element itself.
    pub fn add_world(&mut self) -> Option<u32> {
        (self.worlds.len() < VN_DRAWING_VIEWS).then(|| {
            self.worlds.push(World::default());
            self.worlds.len() as u32 - 1
        })
    }

    /// Shows `world` at `offset` in CSS pixels, each axis with its own scale.
    pub fn set_view(&mut self, world: u32, scale: Point<f32>, offset: Point<f32>) {
        let world = &mut self.worlds[world as usize];
        world.scale = [scale.x, scale.y];
        world.offset = [offset.x, offset.y];
        self.version += 1;
    }

    /// How text follows the zooms from now on.
    pub fn set_text_zoom(&mut self, zoom: VnTextZoom) {
        let zoom = VnTextZoom {
            step: match zoom.step.is_finite() {
                true => zoom.step.clamp(1., 4.),
                false => VnTextZoom::default().step,
            },
            ..zoom
        };
        if self.text_zoom == zoom {
            return;
        }
        self.text_zoom = zoom;
        self.glyphs.forget_steps();
        for world in &mut self.worlds {
            world.zoom.glyphs_changed();
        }
        self.version += 1;
    }

    /// The bytes of the glyph pictures shown, of their texture, and those it may grow to; the
    /// drawings of a window share them.
    pub fn text_usage(&self) -> [u64; 3] {
        (self.atlas.as_ref()).map_or([0; 3], |atlas| atlas.lock().usage())
    }

    /// A place for a part in `world`; it shows once it is in the order.
    pub fn add_part(&mut self, world: u32) -> u32 {
        let index = self.free_parts.pop().unwrap_or_else(|| {
            self.meta.push(Part::default());
            self.parts.grow(1)
        });
        self.parts.set(
            index,
            VnDrawPart {
                opacity: 1.,
                view: world,
                ..Default::default()
            },
        );
        index
    }

    #[allow(missing_docs)]
    pub fn move_part(&mut self, part: u32, offset: Point<f32>) {
        let mut record = self.parts.data()[part as usize];
        record.offset = [offset.x, offset.y];
        self.parts.set(part, record);
        self.version += 1;
    }

    #[allow(missing_docs)]
    pub fn fade_part(&mut self, part: u32, opacity: f32) {
        let mut record = self.parts.data()[part as usize];
        record.opacity = opacity.clamp(0., 1.);
        self.parts.set(part, record);
        self.version += 1;
    }

    /// Replaces what `part` shows. `paint` is left empty.
    pub fn store_part(&mut self, part: u32, paint: &mut VnPartPaint) -> Result<(), VnDrawingFull> {
        let mut meta = std::mem::take(&mut self.meta[part as usize]);
        let items = paint.items.len() as u32;
        let data = paint.data.len() as u32;
        let used = self.used - meta.items + items;
        let mut span = meta.span;
        if items > span.items || data > span.data {
            // What grew once grows again: it gets room to spare.
            let room = |now: u32, had: u32| match had {
                0 => now,
                _ if now > had => now + now / 8,
                _ => now,
            };
            let wanted = Span {
                start: 0,
                items: room(items, span.items).next_multiple_of(8),
                data: room(data, span.data).next_multiple_of(4),
            };
            let had = span.items + span.data;
            self.freed.put(span.start, had);
            let start = match used > MAX_ITEMS {
                true => None,
                false => self.room(wanted.items + wanted.data),
            };
            let Some(start) = start else {
                self.meta[part as usize] = meta;
                self.empty_part(part);
                return Err(VnDrawingFull);
            };
            span = Span { start, ..wanted };
            self.order_changed = true;
        }
        self.used = used;

        let mut held = Vec::with_capacity(meta.glyphs.len());
        let mut added = false;
        let entries = self.table.len();
        for (slot, key) in paint.glyphs.drain(..) {
            let (id, new) = self.glyphs.hold(key);
            added |= new;
            if new && id * PHASES < entries {
                let nothing = [VnDrawGlyph::default(); PHASES as usize];
                self.table.write(id * PHASES, &nothing);
            }
            paint.items[slot as usize][1] = id * PHASES;
            held.push(id);
        }
        if added {
            for world in &mut self.worlds {
                world.zoom.glyphs_changed();
            }
            let entries = self.glyphs.len() * PHASES;
            if entries > self.table.len() {
                self.table.grow(entries - self.table.len());
            }
        }
        for id in &meta.glyphs {
            self.glyphs.release(*id, self.atlas.as_ref());
        }
        meta.glyphs = held;

        if !meta.images.is_empty() || !paint.images.is_empty() {
            self.order_changed = true;
            self.image_count = self.image_count - meta.images.len() + paint.images.len();
        }
        meta.images = std::mem::take(&mut paint.images);
        if !meta.pictures.is_empty() || !paint.pictures.is_empty() {
            self.order_changed = true;
            self.picture_count = self.picture_count - meta.pictures.len() + paint.pictures.len();
        }
        meta.pictures = std::mem::take(&mut paint.pictures);
        meta.bounds = paint.bounds;
        meta.items = items;
        meta.span = span;

        let at = span.start + span.items;
        for index in paint.item_range() {
            relocate(&mut paint.items[index], part, at);
        }
        let unused = (span.items - items) as usize;
        paint.items.extend(std::iter::repeat_n([0; 8], unused));
        self.items.write(span.start, &paint.items);
        self.items.write(at, &paint.data);
        self.meta[part as usize] = meta;
        *paint = VnPartPaint::default();
        self.version += 1;
        Ok(())
    }

    fn room(&mut self, len: u32) -> Option<u32> {
        if let Some(start) = self.freed.take(len) {
            return Some(start);
        }
        let end = self.items.len();
        let (start, had) = self.freed.take_last(end).unwrap_or((end, 0));
        if start + len > MAX_SLOTS {
            self.freed.put(start, had);
            return None;
        }
        self.items.grow(len - had);
        Some(start)
    }

    /// Lets go of what `part` shows; its range was given back.
    fn empty_part(&mut self, part: u32) {
        let meta = std::mem::take(&mut self.meta[part as usize]);
        self.used -= meta.items;
        self.image_count -= meta.images.len();
        self.picture_count -= meta.pictures.len();
        for id in &meta.glyphs {
            self.glyphs.release(*id, self.atlas.as_ref());
        }
        self.order_changed = true;
        self.version += 1;
    }

    /// Drops a part that is in the order no more.
    pub fn remove_part(&mut self, part: u32) {
        let span = self.meta[part as usize].span;
        self.freed.put(span.start, span.items + span.data);
        self.empty_part(part);
        self.free_parts.push(part);
        debug_assert!(!self.order.contains(&part));
    }

    /// The parts to show, the last one on top.
    pub fn set_order(&mut self, order: &[u32]) {
        if self.order != order {
            self.order.clear();
            self.order.extend_from_slice(order);
            self.order_changed = true;
            self.version += 1;
        }
    }

    /// When a moving view will have been at rest long enough to be drawn exactly.
    pub fn rests_at(&self) -> Option<Instant> {
        self.worlds
            .iter()
            .filter_map(|world| world.zoom.rests_at(&self.text_zoom))
            .min()
    }

    /// Whether the next frame would look better though nothing changed.
    pub fn is_unfinished(&self) -> bool {
        self.unfinished
    }

    pub(crate) fn is_starved(&self) -> bool {
        self.starved
    }

    /// A renderer leaves this drawing for the next frame: too much has to be copied for this one.
    pub fn put_off(&mut self) {
        self.unfinished = true;
    }

    /// A renderer cannot draw it: further frames would not help.
    pub fn give_up(&mut self) {
        self.unfinished = false;
    }

    /// The images shown, for the window to keep in its atlas.
    pub(crate) fn images(
        &self,
    ) -> impl Iterator<Item = (&Arc<crate::RenderImage>, usize, AtlasTextureId)> {
        let order: &[u32] = if self.image_count > 0 {
            &self.order
        } else {
            &[]
        };
        order
            .iter()
            .flat_map(|part| &self.meta[*part as usize].images)
            .map(|image| (&image.image, image.frame, image.sprite.tile.texture_id))
    }

    /// Puts images back that the page's atlas dropped, and follows those that lie elsewhere now.
    pub(crate) fn refresh_images(&mut self, atlas: &dyn PlatformAtlas) {
        for part in &self.order {
            let meta = &mut self.meta[*part as usize];
            let data = meta.span.start + meta.span.items;
            for shown in &mut meta.images {
                let params = RenderImageParams {
                    image_id: shown.image.id,
                    frame_index: shown.frame,
                };
                let tile = atlas.get_or_insert_with(AtlasKey::Image(params), &mut || {
                    Ok(shown
                        .image
                        .as_bytes(shown.frame)
                        .map(|bytes| (shown.image.size(shown.frame), Cow::Borrowed(bytes))))
                });
                let Ok(Some(tile)) = tile else { continue };
                let old = shown.sprite.tile;
                if (old.texture_id, old.tile_id) == (tile.texture_id, tile.tile_id) {
                    continue;
                }
                // A cropped image keeps its place in the tile.
                let crop = old.bounds.origin - shown.whole.origin;
                shown.whole = tile.bounds;
                shown.sprite.tile = crate::AtlasTile {
                    bounds: Bounds {
                        origin: tile.bounds.origin + crop,
                        size: old.bounds.size,
                    },
                    ..tile
                };
                let slots = record::slots_of(&shown.sprite);
                self.items.write(data + shown.record, &slots);
                self.order_changed = true;
            }
        }
    }

    /// Lists the slots to draw in the order of the parts.
    pub(crate) fn refresh_order(&mut self) {
        if !std::mem::take(&mut self.order_changed) {
            return;
        }
        let mut list = List::default();
        for part in &self.order {
            let meta = &self.meta[*part as usize];
            let end = meta.span.start + meta.span.items;
            let mut at = meta.span.start;
            let images = (meta.images.iter()).map(|image| {
                let texture = VnDrawTexture::Atlas(image.sprite.tile.texture_id);
                (image.slot, texture)
            });
            let pictures = (meta.pictures.iter())
                .filter_map(|picture| Some((picture.slot, picture.texture()?)));
            let mut textures: Vec<_> = images.chain(pictures).collect();
            textures.sort_unstable_by_key(|(slot, _)| *slot);
            for (slot, texture) in textures {
                let slot = meta.span.start + slot;
                list.cover(at..slot);
                let index = list.bind(texture);
                at = slot;
                let mut words = self.items.data()[slot as usize];
                words[3] = index;
                self.items.set(slot, words);
            }
            list.cover(at..end);
        }
        list.close_run();
        self.runs = list.runs;
        self.chunks.replace(list.chunks);
    }

    /// Whether `bounds` in `part` can be seen.
    fn in_sight(&self, part: u32, bounds: &record::Extent, painted: &VnPaintedDrawing) -> bool {
        let record = self.parts.data()[part as usize];
        if record.opacity <= 0. {
            return false;
        }
        let world = &self.worlds[record.view as usize];
        let (unit, _) = painted.unit();
        let origin = [painted.origin.x.0, painted.origin.y.0].map(|v| v * unit / painted.scale);
        if painted.transformation.rotation_scale != TransformationMatrix::unit().rotation_scale {
            return true;
        }
        let clip = &painted.content_mask.bounds;
        let clip = [
            (clip.left().0, clip.right().0),
            (clip.top().0, clip.bottom().0),
        ];
        (0..2).all(|axis| {
            let place = |v: f32| {
                origin[axis]
                    + painted.transformation.translation[axis]
                    + (world.offset[axis] + (v + record.offset[axis]) * world.scale[axis]) * unit
            };
            place(bounds.min[axis]) <= clip[axis].1 && place(bounds.max[axis]) >= clip[axis].0
        })
    }

    /// Makes the drawing ready to be drawn as `painted` says.
    pub(crate) fn prepare(
        &mut self,
        painted: &VnPaintedDrawing,
        text: &WindowTextSystem,
        atlas: &dyn PlatformAtlas,
        now: Instant,
    ) {
        if self.image_count > 0 {
            self.refresh_images(atlas);
        }
        let (unit, _) = painted.unit();
        self.prepare_text(
            unit,
            |state, part, bounds| state.in_sight(part, bounds, painted),
            text,
            &painted.glyphs,
            now,
        );
        if self.picture_count > 0 {
            self.refresh_pictures(painted);
        }
        self.refresh_order();
    }

    /// The constants of a draw, one record per world.
    pub fn views(&self, painted: &VnPaintedDrawing) -> Vec<VnDrawView> {
        let (unit, turn) = painted.unit();
        let mask = &painted.content_mask;
        let radii = &mask.corner_radii;
        let shapes = &mask.corner_shapes;
        let turned = turn != [1., 0., 0., 1.];
        let even = unit / painted.scale;
        let shift = painted.transformation.translation;
        let fold = if turned { [0.; 2] } else { shift };
        // Text made for another scale is not exact here (`Glyphs`).
        let made_for = |world: &World| u32::from(crate::color::f16_bits(world.device_scale(unit)));
        let pinned = made_for(&self.worlds[0]);
        let floors = u32::from(crate::text_system::FLOORS_PHASES) * FLOORS_PHASES;
        let unscaled = match turned {
            true => 0.,
            false => self.text_zoom.unscaled(),
        };
        let unscaled = u32::from(crate::color::f16_bits(unscaled));
        self.worlds
            .iter()
            .map(|world| {
                let at_rest = world.zoom.at_rest() && !turned;
                let place = |axis: usize, origin: f32| {
                    let pan = world.offset[axis] * unit;
                    origin * even + fold[axis] + if at_rest { pan.round() } else { pan }
                };
                VnDrawView {
                    place: [
                        world.scale[0] * unit,
                        world.scale[1] * unit,
                        place(0, painted.origin.x.0),
                        place(1, painted.origin.y.0),
                    ],
                    turn,
                    shift: [shift[0], shift[1], painted.opacity, unit],
                    clip: [
                        mask.bounds.origin.x.0,
                        mask.bounds.origin.y.0,
                        mask.bounds.size.width.0,
                        mask.bounds.size.height.0,
                    ],
                    clip_radii: [
                        radii.top_left.0,
                        radii.top_right.0,
                        radii.bottom_right.0,
                        radii.bottom_left.0,
                    ],
                    clip_shapes: [
                        shapes.top_left,
                        shapes.top_right,
                        shapes.bottom_right,
                        shapes.bottom_left,
                    ],
                    flags: [
                        u32::from(at_rest) * AT_REST | u32::from(turned) * TURNED | floors,
                        made_for(world),
                        pinned,
                        unscaled,
                    ],
                }
            })
            .collect()
    }
}

/// Points an item at its part, and at its data from `at` on.
fn relocate(item: &mut Slot, part: u32, at: u32) {
    const SCOPE: u32 = 0xff_ffff;
    let scope = |word: u32| match word & SCOPE {
        0 => word,
        own => (word & !SCOPE) | (own - 1 + at),
    };
    match item[0] & 0xf {
        record::TAIL => {
            item[0] = record::TAIL | scope(item[0] >> 8) << 8;
            return;
        }
        record::GLYPH => item[5] = scope(item[5]),
        record::WIRE if item[0] >> 4 == 1 => item[7] = scope(item[7]),
        kind if kind >= record::WIDE_QUAD => {
            item[1] = (item[1] + at) * 8;
            item[2] = scope(item[2]);
        }
        _ => {}
    }
    item[0] |= part << 8;
}

/// Builds the instances: neighbouring ranges join, and a run ends where other textures begin.
#[derive(Default)]
struct List {
    chunks: Vec<VnDrawChunk>,
    runs: Vec<VnDrawRun>,
    open: Range<u32>,
    first: u32,
    bound: [Option<VnDrawTexture>; VN_DRAWING_IMAGES],
}

impl List {
    fn cover(&mut self, range: Range<u32>) {
        if range.is_empty() {
            return;
        }
        if self.open.end != range.start || self.open.is_empty() {
            self.flush();
            self.open = range;
        } else {
            self.open.end = range.end;
        }
    }

    fn flush(&mut self) {
        let mut start = self.open.start;
        while start < self.open.end {
            let count = (self.open.end - start).min(VN_DRAWING_SLOTS);
            self.chunks.push(VnDrawChunk { start, count });
            start += count;
        }
        self.open = 0..0;
    }

    /// Where in the run what is covered next finds `texture`.
    fn bind(&mut self, texture: VnDrawTexture) -> u32 {
        let place = |bound: &[Option<VnDrawTexture>]| {
            (bound.iter()).position(|own| own.is_none_or(|own| own == texture))
        };
        let index = place(&self.bound).unwrap_or_else(|| {
            self.close_run();
            0
        });
        self.bound[index] = Some(texture);
        index as u32
    }

    fn close_run(&mut self) {
        self.flush();
        let end = self.chunks.len() as u32;
        let images = std::mem::take(&mut self.bound);
        if end > self.first {
            let chunks = self.first..end;
            self.runs.push(VnDrawRun { chunks, images });
        }
        self.first = end;
    }
}

/// A [`VnDrawing`] in the page's order, at the place its element has.
#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub struct VnPaintedDrawing {
    pub order: u32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub transformation: TransformationMatrix,
    /// Where world 0 starts, in device pixels before the transform.
    pub origin: Point<ScaledPixels>,
    pub scale: f32,
    pub opacity: f32,
    pub drawing: Arc<VnDrawing>,
    pub glyphs: Arc<Mutex<VnGlyphAtlas>>,
    pub images: Arc<Mutex<VnImagePages>>,
}

impl VnPaintedDrawing {
    /// Device pixels per CSS pixel with the scale of the element's transform, and the rest of
    /// that transform.
    fn unit(&self) -> (f32, [f32; 4]) {
        let [[a, b], [c, d]] = self.transformation.rotation_scale;
        let even = (a * d - b * c).abs().sqrt();
        if !(even > 1e-6 && even.is_finite()) {
            return (self.scale, [a, b, c, d]);
        }
        let turn = [a / even, b / even, c / even, d / even];
        let near = |v: f32, to: f32| (v - to).abs() < 1e-6;
        let straight = near(turn[0], 1.) && near(turn[3], 1.) && turn[1] == 0. && turn[2] == 0.;
        let turn = if straight { [1., 0., 0., 1.] } else { turn };
        (self.scale * even, turn)
    }
}

impl From<VnPaintedDrawing> for Primitive {
    fn from(painted: VnPaintedDrawing) -> Self {
        Primitive::VnDrawing(Box::new(painted))
    }
}

/// Where a window puts a drawing: the box it is clipped to and where its coordinates start.
#[derive(Clone, Copy, Debug)]
#[allow(missing_docs)]
pub struct VnDrawingPlace {
    pub bounds: Bounds<Pixels>,
    pub origin: Point<Pixels>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Corners, hsla, point, px, size};

    fn part(boxes: usize) -> VnPartPaint {
        let mut paint = VnPartPaint::default();
        for i in 0..boxes {
            let bounds = Bounds::new(point(px(i as f32 * 10.), px(0.)), size(px(8.), px(8.)));
            paint.fill_box(bounds, Corners::default(), hsla(0., 0., 0.5, 1.).into());
        }
        paint
    }

    fn listed(state: &VnDrawingState) -> Vec<u32> {
        state
            .chunks
            .data()
            .iter()
            .flat_map(|chunk| chunk.start..chunk.start + chunk.count)
            .map(|slot| state.items.data()[slot as usize])
            .filter(|item| item[0] & 0xf == record::BOX)
            .map(|item| item[0] >> 8)
            .collect()
    }

    #[test]
    fn parts_draw_in_order_after_growing_raising_and_reusing_ranges() {
        let drawing = VnDrawing::default();
        let mut state = drawing.lock();
        let ids: Vec<u32> = (0..3).map(|_| state.add_part(0)).collect();
        for id in &ids {
            state.store_part(*id, &mut part(3)).unwrap();
        }
        state.set_order(&ids);
        state.refresh_order();
        assert_eq!(listed(&state), [0, 0, 0, 1, 1, 1, 2, 2, 2]);
        assert_eq!(state.chunks.data().len(), 2, "neighbours share instances");

        state.store_part(0, &mut part(9)).unwrap();
        state.set_order(&[1, 2, 0]);
        state.refresh_order();
        assert_eq!(
            listed(&state),
            [1, 1, 1, 2, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );

        let len = state.items.data().len();
        state.set_order(&[2, 0]);
        state.remove_part(1);
        let again = state.add_part(0);
        state.store_part(again, &mut part(2)).unwrap();
        state.set_order(&[2, again, 0]);
        state.refresh_order();
        assert_eq!(listed(&state).len(), 14);
        assert_eq!(
            state.items.data().len(),
            len,
            "a freed range is used before the buffer grows"
        );
    }

    #[test]
    fn a_part_that_grows_step_by_step_takes_room_in_proportion() {
        let drawing = VnDrawing::default();
        let mut state = drawing.lock();
        let [id, other] = [state.add_part(0), state.add_part(0)];
        state.set_order(&[id, other]);
        for boxes in 1..1500 {
            state.store_part(id, &mut part(boxes)).unwrap();
            state.store_part(other, &mut part(boxes % 7)).unwrap();
        }
        let slots = state.meta[id as usize].span.items;
        assert!(state.items.data().len() < 4 * slots as usize);
        state.refresh_order();
        assert_eq!(listed(&state).len(), 1499 + 1499 % 7);
    }

    #[test]
    fn a_smaller_part_leaves_no_items_behind() {
        let drawing = VnDrawing::default();
        let mut state = drawing.lock();
        let id = state.add_part(0);
        state.store_part(id, &mut part(4)).unwrap();
        state.store_part(id, &mut part(1)).unwrap();
        state.set_order(&[id]);
        state.refresh_order();
        assert_eq!(listed(&state), [0]);
    }
}
