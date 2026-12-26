use super::{
    glyphs::GlyphKey,
    images::{PictureUse, VnImage},
};
use crate::{
    Background, BorderStyle, Bounds, ColorSpace, ContentMask, Corners, DevicePixels, FontId,
    GlyphId, Hsla, Pixels, Point, PolychromeSprite, Primitive, Quad, RenderImage, Rgba,
    ScaledPixels, Shadow, Underline,
    color::{BackgroundTag, f16_bits},
    point, size,
};
use std::{ops::Range, sync::Arc};

/// 32 bytes of the item buffer.
pub(super) type Slot = [u32; 8];

/// Bounds beyond any picture, for content nothing clips.
pub(crate) const HUGE: f32 = 1e7;

pub(super) const GLYPH: u32 = 1;
pub(super) const BOX: u32 = 2;
pub(super) const TAIL: u32 = 3;
const SHADOW: u32 = 4;
const LINE: u32 = 5;
pub(super) const WIRE: u32 = 6;
pub(super) const WIDE_QUAD: u32 = 7;
const WIDE_SHADOW: u32 = 8;
const UNDERLINE: u32 = 9;
const IMAGE: u32 = 10;
const PICTURE: u32 = 11;
/// The slot of a picture's record with its place in a texture.
pub(super) const PICTURE_PLACE: u32 = 1;
const PICTURE_NEAREST: u32 = 0x100;

const BOX_CENTERED: u32 = 0x1000;
/// `ColorSpace::Srgb` in a box, whose 0 means a solid fill.
const PLAIN_SRGB: u32 = 15;
const END_JOINED: u32 = 1;
const START_JOINED: u32 = 2;
const SCOPE_CLIPPED: u32 = 1;
const SCOPE_PINNED: u32 = 2;

/// A width in the units of the world, or in pixels of the screen at any zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum VnWidth {
    World(f32),
    Screen(f32),
}

impl VnWidth {
    fn word(self) -> f32 {
        match self {
            VnWidth::World(width) => width.max(0.),
            VnWidth::Screen(width) => -width.max(0.),
        }
    }

    #[allow(missing_docs)]
    pub fn is_visible(self) -> bool {
        self.word() != 0. && self.word().is_finite()
    }
}

/// The colour and width of a stroke, and the directions of the strokes it is joined to: into its
/// start and out of its end.
#[derive(Clone, Copy, Debug)]
#[allow(missing_docs)]
pub struct VnStroke {
    pub width: VnWidth,
    pub color: Hsla,
    pub before: Option<Point<f32>>,
    pub after: Option<Point<f32>>,
}

/// What limits the items painted under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VnScope {
    /// In the coordinates of the items.
    pub clip: Option<ContentMask<Pixels>>,
    /// The point of the world the items stick to; their coordinates are pixels of the screen
    /// from there.
    pub pin: Option<Point<f32>>,
    /// The zooms at which the items show.
    pub scales: [f32; 2],
}

impl Default for VnScope {
    fn default() -> Self {
        Self {
            clip: None,
            pin: None,
            scales: [0., f32::INFINITY],
        }
    }
}

/// What `Window::vn_record` keeps instead of painting it.
#[derive(Clone)]
pub enum VnRecorded {
    #[allow(missing_docs)]
    Primitive(Primitive),
    #[allow(missing_docs)]
    Image {
        sprite: PolychromeSprite,
        /// The whole image in the atlas; the sprite may show a part of it.
        tile: Bounds<DevicePixels>,
        image: Arc<RenderImage>,
        frame: usize,
    },
    /// Glyphs that look the same, with the starts of their baselines.
    Glyphs(
        VnGlyphLook,
        ContentMask<Pixels>,
        Vec<(GlyphId, Point<Pixels>)>,
    ),
    /// Something a kept picture has no form for.
    Unsupported(&'static str),
    /// The place of content the caller adds itself (`Window::vn_record_mark`).
    Mark {
        #[allow(missing_docs)]
        id: u32,
        /// The clip in force there, if any.
        clip: Option<ContentMask<Pixels>>,
        #[allow(missing_docs)]
        opacity: f32,
    },
}

/// What the glyphs of a run share.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct VnGlyphLook {
    pub font_id: FontId,
    pub font_size: Pixels,
    pub color: Hsla,
    pub emoji: bool,
    /// The blur's standard deviation, for a `text-shadow`.
    pub shadow: Option<f32>,
    /// How the shader corrects coverage: 0 as the page does, 1 not at all, 2 by luminance.
    pub mode: u32,
    pub dilation: u8,
}

/// The look the last glyph was recorded with, and what it follows from besides the text styles in
/// force.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KnownLook {
    /// Before the opacity, the limit of light, the mode and the dilation.
    pub plain: VnGlyphLook,
    pub opacity: f32,
    pub light: Option<f32>,
    pub look: VnGlyphLook,
}

/// An image record in [`VnPartPaint::data`] and the item that shows it.
#[derive(Clone, Debug)]
pub(super) struct ImageUse {
    pub slot: u32,
    pub record: u32,
    pub image: Arc<RenderImage>,
    pub frame: usize,
    pub sprite: PolychromeSprite,
    pub whole: Bounds<DevicePixels>,
}

/// The items of one part, before they get their place in the buffers.
#[derive(Clone, Debug, Default)]
pub struct VnPartPaint {
    pub(super) items: Vec<Slot>,
    /// Records the items refer to, by their place in here until they are stored.
    pub(super) data: Vec<Slot>,
    pub(super) glyphs: Vec<(u32, GlyphKey)>,
    pub(super) images: Vec<ImageUse>,
    pub(super) pictures: Vec<PictureUse>,
    pub(super) bounds: Extent,
    scope: VnScope,
    scope_at: Option<u32>,
    unsupported: Vec<&'static str>,
}

/// The region the stored glyph at `slot` covers.
pub(super) fn glyph_bounds(items: &[Slot], slot: usize, key: &GlyphKey) -> Extent {
    let item = &items[slot];
    let mut bounds = Extent::default();
    let scope = (item[5] & 0xff_ffff) as usize;
    if scope != 0 && items[scope + 2][0] & SCOPE_PINNED != 0 {
        bounds.everything();
        return bounds;
    }
    let [line, y, along] = [item[2], item[3], item[4]].map(f32::from_bits);
    let reach = glyph_reach(
        f32::from_bits(key.font_size),
        key.shadow.map(f32::from_bits),
    );
    let at = [line + along, y];
    bounds.add(at.map(|v| v - reach), at.map(|v| v + reach));
    bounds
}

/// How far from its pen a glyph may paint.
fn glyph_reach(size: f32, shadow: Option<f32>) -> f32 {
    (size + shadow.unwrap_or(0.) * 3.) * 1.5
}

/// The region items cover, in the units of their world.
#[derive(Clone, Copy, Debug)]
pub(super) struct Extent {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Default for Extent {
    fn default() -> Self {
        Self {
            min: [f32::INFINITY; 2],
            max: [f32::NEG_INFINITY; 2],
        }
    }
}

impl Extent {
    fn add(&mut self, min: [f32; 2], max: [f32; 2]) {
        for axis in 0..2 {
            self.min[axis] = self.min[axis].min(min[axis]);
            self.max[axis] = self.max[axis].max(max[axis]);
        }
    }

    fn everything(&mut self) {
        self.add([-HUGE; 2], [HUGE; 2]);
    }
}

/// A renderer's record as slots of the item buffer.
pub(super) fn slots_of<T: Copy>(record: &T) -> Vec<Slot> {
    const { assert!(align_of::<T>() == 4) };
    let words = size_of::<T>() / 4;
    // SAFETY: the renderer's records are `repr(C)` with 4-byte fields and no padding.
    let words =
        unsafe { std::slice::from_raw_parts(std::ptr::from_ref(record).cast::<u32>(), words) };
    words
        .chunks(8)
        .map(|chunk| std::array::from_fn(|i| chunk.get(i).copied().unwrap_or(0)))
        .collect()
}

fn half_bits(value: f32) -> u32 {
    u32::from(f16_bits(value))
}

fn halves(a: f32, b: f32) -> u32 {
    half_bits(a) | half_bits(b) << 16
}

fn pack(color: [f32; 4]) -> [u32; 2] {
    [halves(color[0], color[1]), halves(color[2], color[3])]
}

fn pack_color(color: Hsla) -> [u32; 2] {
    let c = Rgba::from(color);
    pack([c.r, c.g, c.b, c.a])
}

fn rect_words(bounds: Bounds<ScaledPixels>) -> [u32; 4] {
    [
        bounds.origin.x.0,
        bounds.origin.y.0,
        bounds.size.width.0,
        bounds.size.height.0,
    ]
    .map(f32::to_bits)
}

/// The one value every nonzero entry has, and which entries have it.
fn one_value(values: [f32; 4]) -> Option<(f32, u32)> {
    let value = values.into_iter().fold(0f32, f32::max);
    let mut bits = 0;
    for (i, v) in values.into_iter().enumerate() {
        if v == value && v > 0. {
            bits |= 1 << i;
        } else if v != 0. {
            return None;
        }
    }
    Some((value, bits))
}

fn one_radius(radii: &Corners<ScaledPixels>) -> Option<(f32, u32)> {
    one_value([
        radii.top_left.0,
        radii.top_right.0,
        radii.bottom_right.0,
        radii.bottom_left.0,
    ])
}

fn everything() -> ContentMask<ScaledPixels> {
    ContentMask::rect(Bounds {
        origin: point(ScaledPixels(-HUGE), ScaledPixels(-HUGE)),
        size: size(ScaledPixels(HUGE * 2.), ScaledPixels(HUGE * 2.)),
    })
}

fn clip_of(mask: ContentMask<Pixels>) -> Option<ContentMask<Pixels>> {
    (mask.bounds.size.width.0 < HUGE || mask.is_rounded()).then_some(mask)
}

impl VnPartPaint {
    #[allow(missing_docs)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Item slots, then slots of data.
    pub fn len(&self) -> usize {
        self.items.len() + self.data.len()
    }

    /// What was recorded here that a kept picture cannot hold.
    pub fn unsupported(&self) -> &[&'static str] {
        &self.unsupported
    }

    /// What limits the items added from here on.
    pub fn set_scope(&mut self, scope: VnScope) {
        if self.scope != scope {
            self.scope = scope;
            self.scope_at = None;
        }
    }

    #[allow(missing_docs)]
    pub fn scope(&self) -> VnScope {
        self.scope
    }

    /// The place of the current scope in `data` plus one, 0 for no limits.
    fn scope_word(&mut self) -> u32 {
        if self.scope == VnScope::default() {
            return 0;
        }
        if let Some(at) = self.scope_at {
            return at;
        }
        let mask = self.scope.clip.map_or(everything(), |clip| clip.scale(1.));
        let pin = self.scope.pin.unwrap_or_default();
        let radii = [
            mask.corner_radii.top_left,
            mask.corner_radii.top_right,
            mask.corner_radii.bottom_right,
            mask.corner_radii.bottom_left,
        ]
        .map(|radius| radius.0.to_bits());
        let shapes = mask.corner_shapes;
        let flags = u32::from(self.scope.clip.is_some()) * SCOPE_CLIPPED
            | u32::from(self.scope.pin.is_some()) * SCOPE_PINNED;
        let at = self.data.len() as u32 + 1;
        let [x, y, w, h] = rect_words(mask.bounds);
        self.data
            .push([x, y, w, h, radii[0], radii[1], radii[2], radii[3]]);
        self.data.push([
            shapes.top_left,
            shapes.top_right,
            shapes.bottom_right,
            shapes.bottom_left,
            pin.x.to_bits(),
            pin.y.to_bits(),
            self.scope.scales[0].to_bits(),
            self.scope.scales[1].to_bits(),
        ]);
        self.data.push([flags, 0, 0, 0, 0, 0, 0, 0]);
        self.scope_at = Some(at);
        at
    }

    fn tail(&mut self) -> u32 {
        TAIL | self.scope_word() << 8
    }

    fn cover(&mut self, min: [f32; 2], max: [f32; 2], reach: f32) {
        if self.scope.pin.is_some() {
            self.bounds.everything();
        } else {
            self.bounds
                .add(min.map(|v| v - reach), max.map(|v| v + reach));
        }
    }

    fn cover_box(&mut self, bounds: Bounds<ScaledPixels>, reach: f32) {
        let (from, to) = (bounds.origin, bounds.bottom_right());
        self.cover([from.x.0, from.y.0], [to.x.0, to.y.0], reach);
    }

    fn wide<T: Copy>(&mut self, kind: u32, record: &T, bounds: Bounds<ScaledPixels>) -> u32 {
        let scope = self.scope_word();
        let at = self.data.len() as u32;
        self.data.extend(slots_of(record));
        self.cover_box(bounds, bounds.size.width.0.max(bounds.size.height.0));
        self.items.push([kind, at, scope, 0, 0, 0, 0, 0]);
        at
    }

    /// A box with its fill and border; lengths in the units of the world.
    pub fn quad(&mut self, quad: &Quad) {
        let background = &quad.background;
        let gradient = background.tag == BackgroundTag::LinearGradient
            && background.stop_count == 2
            && background.flags == 0
            && background.color_space != ColorSpace::Oklab;
        let borders = &quad.border_widths;
        let compact = one_radius(&quad.corner_radii)
            .zip(one_value([
                borders.top.0,
                borders.right.0,
                borders.bottom.0,
                borders.left.0,
            ]))
            .filter(|_| {
                quad.transformation.is_unit()
                    && quad.corner_shapes.is_round()
                    && (gradient || background.tag == BackgroundTag::Solid && background.flags == 0)
                    && quad.border_style == BorderStyle::Solid
            });
        let Some(((radius, corners), (border, sides))) = compact else {
            self.wide(WIDE_QUAD, quad, quad.bounds);
            return;
        };
        let flags = corners | sides << 4;
        self.push_box(
            quad.bounds,
            background,
            VnWidth::World(border),
            quad.border_color,
            radius,
            flags,
        );
    }

    fn push_box(
        &mut self,
        bounds: Bounds<ScaledPixels>,
        background: &Background,
        border: VnWidth,
        edge: Hsla,
        radius: f32,
        flags: u32,
    ) {
        let (fill, end, space) = if background.tag == BackgroundTag::LinearGradient {
            let plain = background.color_space == ColorSpace::Srgb;
            let stop = |i: usize| {
                let c = background.colors[i].color;
                match plain {
                    true => pack_color(c),
                    false => pack([c.h, c.s, c.l, c.a]),
                }
            };
            let space = match plain {
                true => PLAIN_SRGB,
                false => background.color_space as u32,
            };
            (stop(0), stop(1), space)
        } else {
            (pack_color(background.solid), [0; 2], 0)
        };
        let [x, y, w, h] = rect_words(bounds);
        let tail = self.tail();
        let edge = pack_color(edge);
        self.cover_box(bounds, border.word().abs());
        self.items
            .push([BOX, flags | space << 8, x, y, w, h, fill[0], fill[1]]);
        self.items.push([
            tail,
            halves(border.word(), background.gradient_angle_or_pattern_height),
            end[0],
            end[1],
            edge[0],
            edge[1],
            radius.to_bits(),
            halves(
                background.colors[0].percentage,
                background.colors[1].percentage,
            ),
        ]);
    }

    /// A filled round rectangle with one radius for all corners or, with four, as they are.
    pub fn fill_box(&mut self, bounds: Bounds<Pixels>, radii: Corners<Pixels>, fill: Background) {
        self.quad(&Quad {
            bounds: bounds.scale(1.),
            content_mask: everything(),
            background: fill,
            corner_radii: radii.scale(1.),
            transformation: crate::TransformationMatrix::unit(),
            ..Default::default()
        });
    }

    /// The outline of a round rectangle, its stroke centred on the edge.
    pub fn stroke_box(
        &mut self,
        bounds: Bounds<Pixels>,
        radius: Pixels,
        width: VnWidth,
        color: Hsla,
    ) {
        let corners = if radius.0 > 0. { 0xf } else { 0 };
        self.push_box(
            bounds.scale(1.),
            &Background::default(),
            width,
            color,
            radius.0,
            corners | 0xf0 | BOX_CENTERED,
        );
    }

    #[allow(missing_docs)]
    pub fn shadow(&mut self, shadow: &Shadow) {
        let compact = one_radius(&shadow.corner_radii)
            .zip(one_radius(&shadow.shape_corner_radii))
            .filter(|((_, a), (_, b))| {
                a == b && shadow.transformation.is_unit() && shadow.corner_shapes.is_round()
            });
        let Some(((radius, corners), (shape_radius, _))) = compact else {
            self.wide(WIDE_SHADOW, shadow, shadow.bounds);
            return;
        };
        let [x, y, w, h] = rect_words(shadow.shape_bounds);
        let [ex, ey, ew, eh] = rect_words(shadow.element_bounds);
        let color = pack_color(shadow.color);
        let tail = self.tail();
        self.cover_box(shadow.shape_bounds, shadow.blur_radius.0 * 3.);
        self.items.push([
            SHADOW,
            corners | shadow.inset << 4,
            x,
            y,
            w,
            h,
            color[0],
            color[1],
        ]);
        self.items.push([
            tail,
            shadow.blur_radius.0.to_bits(),
            ex,
            ey,
            ew,
            eh,
            radius.to_bits(),
            shape_radius.to_bits(),
        ]);
    }

    /// A straight stroke.
    pub fn line(&mut self, from: Point<f32>, to: Point<f32>, stroke: &VnStroke) {
        let color = pack_color(stroke.color);
        let (ends, before, after) = joints(stroke);
        let tail = self.tail();
        self.cover(
            [from.x.min(to.x), from.y.min(to.y)],
            [from.x.max(to.x), from.y.max(to.y)],
            stroke.width.word().abs(),
        );
        self.items.push([
            LINE | ends << 4,
            stroke.width.word().to_bits(),
            from.x.to_bits(),
            from.y.to_bits(),
            to.x.to_bits(),
            to.y.to_bits(),
            color[0],
            color[1],
        ]);
        self.items.push([tail, before, after, 0, 0, 0, 0, 0]);
    }

    /// A stroke along a cubic curve, which the GPU keeps smooth at any zoom.
    pub fn wire(&mut self, points: [Point<f32>; 4], stroke: &VnStroke) {
        let [p0, p1, p2, p3] = points;
        let color = pack_color(stroke.color);
        let (ends, before, after) = joints(stroke);
        let scope = self.scope_word();
        let span = |a: Point<f32>, b: Point<f32>| (b.x - a.x).hypot(b.y - a.y);
        // How far the curve is from a straight line decides how many pieces cover it closely.
        let bend = span(p0, p1) + span(p1, p2) + span(p2, p3);
        let pieces = match bend / span(p0, p3).max(1e-3) {
            straight if straight < 1.02 => 2,
            gentle if gentle < 2. => 4,
            _ => 8,
        };
        let xs = points.map(|p| p.x);
        let ys = points.map(|p| p.y);
        let least = |v: [f32; 4]| v.into_iter().fold(f32::INFINITY, f32::min);
        let most = |v: [f32; 4]| v.into_iter().fold(f32::NEG_INFINITY, f32::max);
        self.cover(
            [least(xs), least(ys)],
            [most(xs), most(ys)],
            stroke.width.word().abs(),
        );
        self.items.push([
            WIRE,
            stroke.width.word().to_bits(),
            p0.x.to_bits(),
            p0.y.to_bits(),
            p3.x.to_bits(),
            p3.y.to_bits(),
            color[0],
            color[1],
        ]);
        self.items.push([
            WIRE | 1 << 4,
            p1.x.to_bits(),
            p1.y.to_bits(),
            p2.x.to_bits(),
            p2.y.to_bits(),
            before,
            after,
            scope | pieces << 24 | ends << 28,
        ]);
        for piece in 2..pieces {
            self.items.push([WIRE | piece << 4, 0, 0, 0, 0, 0, 0, 0]);
        }
    }

    /// Glyphs with the starts of their baselines. `line` is where the text of the last one
    /// started.
    pub(super) fn glyphs(
        &mut self,
        line: &mut Point<Pixels>,
        view: u32,
        look: &VnGlyphLook,
        glyphs: &[(GlyphId, Point<Pixels>)],
    ) {
        let color = pack_color(look.color);
        let scope = self.scope_word();
        let view = if self.scope.pin.is_some() { 0 } else { view };
        let reach = glyph_reach(look.font_size.0, look.shadow);
        self.items.reserve(glyphs.len());
        self.glyphs.reserve(glyphs.len());
        for (glyph_id, origin) in glyphs {
            if origin.y != line.y || origin.x < line.x {
                *line = *origin;
            }
            self.glyphs.push((
                self.items.len() as u32,
                GlyphKey {
                    font_id: look.font_id,
                    glyph_id: *glyph_id,
                    font_size: look.font_size.0.to_bits(),
                    shadow: look.shadow.map(f32::to_bits),
                    emoji: look.emoji,
                    dilation: look.dilation,
                    view,
                },
            ));
            let (x, y) = (origin.x.0, origin.y.0);
            self.cover([x, y], [x, y], reach);
            self.items.push([
                GLYPH,
                0,
                line.x.0.to_bits(),
                y.to_bits(),
                (x - line.x.0).to_bits(),
                scope | look.mode << 30,
                color[0],
                color[1],
            ]);
        }
    }

    /// An image from the page's atlas.
    fn image(
        &mut self,
        sprite: &PolychromeSprite,
        whole: Bounds<DevicePixels>,
        image: &Arc<RenderImage>,
        frame: usize,
    ) {
        let slot = self.items.len() as u32;
        let record = self.wide(IMAGE, sprite, sprite.bounds);
        self.images.push(ImageUse {
            slot,
            record,
            image: image.clone(),
            frame,
            sprite: *sprite,
            whole,
        });
    }

    /// The part `source` of an image (origin, then size, in its pixels) over `bounds`. With
    /// `nearest` an enlarged pixel stays a square.
    pub fn picture(
        &mut self,
        image: &Arc<VnImage>,
        source: [f32; 4],
        bounds: Bounds<Pixels>,
        nearest: bool,
        opacity: f32,
    ) {
        let bounds = bounds.scale(1.);
        let scope = self.scope_word();
        let (slot, record) = (self.items.len() as u32, self.data.len() as u32);
        let [x, y, w, h] = rect_words(bounds);
        let [sx, sy, sw, sh] = source.map(f32::to_bits);
        self.data.push([x, y, w, h, sx, sy, sw, sh]);
        let [width, height] = image.size();
        let flags = u32::from(nearest) * PICTURE_NEAREST;
        let size = width | height << 16;
        self.data
            .push([0, size, flags, opacity.to_bits(), 0, 0, 0, 0]);
        self.cover_box(bounds, 0.);
        self.items.push([PICTURE, record, scope, 0, 0, 0, 0, 0]);
        self.pictures.push(PictureUse {
            slot,
            record,
            image: image.clone(),
            shown: None,
        });
    }

    /// Adds what `Window::vn_record` kept, painted at `scale` device pixels to a unit.
    pub fn record(&mut self, recorded: &[VnRecorded], scale: f32, view: u32) {
        let outer = self.scope;
        let unit = 1. / scale;
        let mut line = Point::default();
        for item in recorded {
            match item {
                VnRecorded::Mark { .. } => {}
                VnRecorded::Unsupported(what) => self.refuse(what),
                VnRecorded::Glyphs(look, mask, glyphs) => {
                    self.clip_within(outer, clip_of(*mask));
                    self.glyphs(&mut line, view, look, glyphs);
                }
                VnRecorded::Image {
                    sprite,
                    tile,
                    image,
                    frame,
                } => {
                    self.clip_within(outer, mask_in_units(&sprite.content_mask, unit));
                    let mut sprite = *sprite;
                    sprite.bounds = scaled(sprite.bounds, unit);
                    sprite.corner_radii = sprite.corner_radii.map(|r| ScaledPixels(r.0 * unit));
                    sprite.transformation.translation =
                        sprite.transformation.translation.map(|v| v * unit);
                    sprite.content_mask = everything();
                    self.image(&sprite, *tile, image, *frame);
                }
                VnRecorded::Primitive(primitive) => {
                    self.clip_within(outer, mask_in_units(primitive.content_mask(), unit));
                    match primitive {
                        Primitive::Quad(quad) => self.quad(&quad_in_units(quad, unit)),
                        Primitive::Shadow(shadow) => self.shadow(&shadow_in_units(shadow, unit)),
                        Primitive::Underline(line) => {
                            let line = underline_in_units(line, unit);
                            self.wide(UNDERLINE, &line, line.bounds);
                        }
                        Primitive::Path(_) => self.refuse("clip-path or border shapes"),
                        Primitive::VnMesh(_) => self.refuse("mesh-gradient()"),
                        Primitive::BackdropBlurRect(_) => self.refuse("backdrop-filter"),
                        Primitive::EffectQuad(..) => self.refuse("shader effects"),
                        _ => self.refuse("this content"),
                    }
                }
            }
        }
        self.set_scope(outer);
    }

    fn refuse(&mut self, what: &'static str) {
        if !self.unsupported.contains(&what) {
            self.unsupported.push(what);
        }
    }

    fn clip_within(&mut self, outer: VnScope, clip: Option<ContentMask<Pixels>>) {
        let clip = match (outer.clip, clip) {
            (Some(outer), Some(clip)) => Some(outer.intersect(&clip)),
            (outer, clip) => outer.or(clip),
        };
        self.set_scope(VnScope { clip, ..outer });
    }

    pub(super) fn item_range(&self) -> Range<usize> {
        0..self.items.len()
    }
}

/// Says in the words at [`PICTURE_PLACE`] where the picture is; without a place it does not show.
pub(super) fn place_picture(words: &mut Slot, origin: Option<[u32; 2]>, levels: u32) {
    let [x, y] = origin.unwrap_or_default();
    words[0] = x | y << 16;
    words[2] = (words[2] & PICTURE_NEAREST) | origin.map_or(0, |_| levels);
}

fn joints(stroke: &VnStroke) -> (u32, u32, u32) {
    let ends = u32::from(stroke.before.is_some()) * START_JOINED
        | u32::from(stroke.after.is_some()) * END_JOINED;
    let word = |direction: Option<Point<f32>>| {
        let d = direction.unwrap_or_default();
        let length = d.x.hypot(d.y).max(1e-6);
        halves(d.x / length, d.y / length)
    };
    (ends, word(stroke.before), word(stroke.after))
}

fn scaled(bounds: Bounds<ScaledPixels>, by: f32) -> Bounds<ScaledPixels> {
    bounds.map(|v| ScaledPixels(v.0 * by))
}

fn mask_in_units(mask: &ContentMask<ScaledPixels>, unit: f32) -> Option<ContentMask<Pixels>> {
    clip_of(ContentMask {
        bounds: mask.bounds.map(|v| Pixels(v.0 * unit)),
        corner_radii: mask.corner_radii.map(|v| Pixels(v.0 * unit)),
        corner_shapes: mask.corner_shapes.scale(unit),
    })
}

fn quad_in_units(quad: &Quad, unit: f32) -> Quad {
    let mut quad = *quad;
    quad.bounds = scaled(quad.bounds, unit);
    quad.background = quad.background.scale_lengths(unit);
    quad.corner_radii = quad.corner_radii.map(|v| ScaledPixels(v.0 * unit));
    quad.border_widths = quad.border_widths.map(|v| ScaledPixels(v.0 * unit));
    quad.transformation.translation = quad.transformation.translation.map(|v| v * unit);
    quad.content_mask = everything();
    quad
}

fn shadow_in_units(shadow: &Shadow, unit: f32) -> Shadow {
    let mut shadow = *shadow;
    shadow.bounds = scaled(shadow.bounds, unit);
    shadow.shape_bounds = scaled(shadow.shape_bounds, unit);
    shadow.element_bounds = scaled(shadow.element_bounds, unit);
    shadow.blur_radius = ScaledPixels(shadow.blur_radius.0 * unit);
    shadow.corner_radii = shadow.corner_radii.map(|v| ScaledPixels(v.0 * unit));
    shadow.shape_corner_radii = shadow.shape_corner_radii.map(|v| ScaledPixels(v.0 * unit));
    shadow.transformation.translation = shadow.transformation.translation.map(|v| v * unit);
    shadow.content_mask = everything();
    shadow
}

fn underline_in_units(line: &Underline, unit: f32) -> Underline {
    let mut line = *line;
    line.bounds = scaled(line.bounds, unit);
    line.thickness = ScaledPixels(line.thickness.0 * unit);
    line.transformation.translation = line.transformation.translation.map(|v| v * unit);
    line.content_mask = everything();
    line
}
