//! The calls that record a picture.

use std::collections::HashSet;
use std::ops::{Bound, Range, RangeBounds};

use gpui::{
    point, px, App, Background, Bounds, BoxShadow, ContentMask, Corners, FontWeight, Hsla, Pixels,
    Point, ShapedLine, SharedString, VnPartPaint, VnRecorded, VnScope, VnStroke, VnWidth, Window,
};

use super::boxes::{Placed, Texts};
use super::images::{Drawn, ImageFilter};
use super::kept::{Kept, Part, PartKey, Reads, Source, Value, View};
use super::looks::StyledBox;
use super::{Rect, Token};
use crate::tree;

/// The width of a line: in the units of the world, or in CSS pixels at any zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    World(f32),
    Screen(f32),
}

impl From<f32> for Width {
    fn from(width: f32) -> Self {
        Self::World(width)
    }
}

/// Which side of its point a text starts from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// What of a text lies at its point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Baseline {
    Top,
    Middle,
    #[default]
    Alphabetic,
    Bottom,
}

/// The size of a text, from [`Canvas::measure_text`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub width: f32,
    /// How far the font reaches above the baseline, and below it.
    pub ascent: f32,
    pub descent: f32,
}

/// The shadow under a filled box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub color: Hsla,
    pub offset: Point<f32>,
    pub blur: f32,
}

#[derive(Clone)]
pub(super) struct State {
    origin: Point<f32>,
    scale: f32,
    pub(super) alpha: f32,
    /// `None` is the colour the element inherits.
    fill: Option<Background>,
    stroke: Option<Hsla>,
    shadow: Option<Shadow>,
    width: Width,
    dash: Vec<f32>,
    dash_offset: f32,
    family: Option<SharedString>,
    size: Option<f32>,
    weight: Option<f32>,
    italic: Option<bool>,
    align: Align,
    baseline: Baseline,
    pub(super) filter: ImageFilter,
    pub(super) scope: VnScope,
}

impl Default for State {
    fn default() -> Self {
        Self {
            origin: Point::default(),
            scale: 1.,
            alpha: 1.,
            fill: None,
            stroke: None,
            shadow: None,
            width: Width::World(1.),
            dash: Vec::new(),
            dash_offset: 0.,
            family: None,
            size: None,
            weight: None,
            italic: None,
            align: Align::Left,
            baseline: Baseline::Alphabetic,
            filter: ImageFilter::Smooth,
            scope: VnScope::default(),
        }
    }
}

impl State {
    pub(super) fn map(&self, at: Point<f32>) -> Point<f32> {
        point(
            at.x * self.scale + self.origin.x,
            at.y * self.scale + self.origin.y,
        )
    }

    pub(super) fn rect(&self, rect: Rect) -> Bounds<Pixels> {
        let origin = self.map(point(rect.x, rect.y));
        Rect::new(
            origin.x,
            origin.y,
            rect.width * self.scale,
            rect.height * self.scale,
        )
        .bounds()
    }

    fn line_width(&self) -> VnWidth {
        match self.width {
            Width::World(width) => VnWidth::World(width * self.scale),
            Width::Screen(width) => VnWidth::Screen(width),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Segment {
    Line(Point<f32>),
    Curve([Point<f32>; 3]),
}

enum Figure {
    /// A box with the radii of its corners, from the top left one clockwise.
    Box(Rect, [f32; 4]),
    Open {
        start: Point<f32>,
        segments: Vec<Segment>,
        closed: bool,
    },
}

fn is_finite_point(p: &Point<f32>) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn is_finite_box(b: &Bounds<Pixels>) -> bool {
    let size = [f32::from(b.size.width), b.size.height.into()];
    is_finite_point(&b.origin.map(f32::from)) && size.iter().all(|v| v.is_finite())
}

fn is_finite_scope(scope: &VnScope) -> bool {
    let clip = scope.clip.as_ref();
    clip.is_none_or(|clip| {
        is_finite_box(&clip.bounds) && f32::from(clip.corner_radii.top_left).is_finite()
    }) && scope.pin.as_ref().is_none_or(is_finite_point)
        && !scope.scales.iter().any(|v| v.is_nan())
}

impl Op {
    /// The GPU has no use for the others, and neither have the bounds of a part.
    fn is_finite(&self) -> bool {
        let finite = |radii: &Corners<Pixels>| {
            let radii = [
                radii.top_left,
                radii.top_right,
                radii.bottom_right,
                radii.bottom_left,
            ];
            radii.iter().all(|r| f32::from(*r).is_finite())
        };
        match self {
            Op::Fill(bounds, radii, _) => is_finite_box(bounds) && finite(radii),
            Op::Outline(bounds, radius, ..) => {
                is_finite_box(bounds) && f32::from(*radius).is_finite()
            }
            Op::Shadow(bounds, radii, shadow) => {
                is_finite_box(bounds)
                    && finite(radii)
                    && is_finite_point(&shadow.offset.map(f32::from))
                    && f32::from(shadow.blur_radius).is_finite()
            }
            Op::Line(from, to, _) => is_finite_point(from) && is_finite_point(to),
            Op::Wire(points, _) => points.iter().all(is_finite_point),
            Op::Image(image) => image.is_finite(),
            Op::Text(line, origin, _) => {
                is_finite_point(&origin.map(f32::from)) && f32::from(line.width).is_finite()
            }
        }
    }
}

/// One thing to paint, in the units of its world.
pub(super) enum Op {
    Fill(Bounds<Pixels>, Corners<Pixels>, Background),
    Outline(Bounds<Pixels>, Pixels, VnWidth, Hsla),
    Shadow(Bounds<Pixels>, Corners<Pixels>, BoxShadow),
    Line(Point<f32>, Point<f32>, VnStroke),
    Wire([Point<f32>; 4], VnStroke),
    Image(Drawn),
    /// The top left of the line's box.
    Text(Box<ShapedLine>, Point<Pixels>, f32),
}

/// Records the picture of an element. Coordinates are CSS pixels from the top left of the content
/// box, or the units of the [`Self::world`] they are in.
///
/// The calls are those of a web page's 2D canvas. What they paint is kept and drawn again without
/// them; [`Self::part`] keeps pieces apart, so that a change records one of them.
pub struct Canvas<'a> {
    pub(super) el: &'a mut Kept,
    pub(super) window: &'a mut Window,
    pub(super) app: &'a mut App,
    pub(super) world: u32,
    pub(super) state: State,
    saved: Vec<State>,
    path: Vec<Figure>,
    out: VnPartPaint,
    reads: Reads,
    /// The part being recorded.
    pub(super) part: Option<u32>,
    in_part: bool,
    /// The anchors recorded in it, or outside any part.
    pub(super) anchors: Vec<SharedString>,
    order: Vec<u32>,
    seen: HashSet<PartKey>,
    loose: usize,
    /// The boxes under construction, their canvas calls, and the ones still open.
    pub(super) boxes: Vec<Placed>,
    pub(super) ops: Vec<(VnScope, Op)>,
    open: Vec<u32>,
    recording: Vec<VnRecorded>,
    texts: Texts,
    font: Option<gpui::TextStyle>,
}

impl<'a> Canvas<'a> {
    pub(super) fn new(el: &'a mut Kept, window: &'a mut Window, app: &'a mut App) -> Self {
        Self {
            el,
            window,
            app,
            world: 0,
            state: State::default(),
            saved: Vec::new(),
            path: Vec::new(),
            out: VnPartPaint::default(),
            reads: Reads::default(),
            part: None,
            in_part: false,
            anchors: Vec::new(),
            order: Vec::new(),
            seen: HashSet::new(),
            loose: 0,
            boxes: Vec::new(),
            ops: Vec::new(),
            open: Vec::new(),
            recording: Vec::new(),
            texts: Texts::default(),
            font: None,
        }
    }

    /// The content box in CSS pixels.
    pub fn size(&mut self) -> gpui::Size<f32> {
        self.reads.size = true;
        let (width, height) = self.el.place.size;
        gpui::size(width, height)
    }

    /// The scale of the world being painted. What reads it is recorded again when it changes, so
    /// prefer [`Width::Screen`], [`Self::pinned`] and [`Self::scales`], which need no recording.
    pub fn zoom(&mut self) -> Point<f32> {
        self.reads.zoom = true;
        self.el.view(self.world).scale
    }

    /// The computed value of a CSS variable on the element.
    pub fn token(&mut self, name: &str) -> Option<Token> {
        let source = Source::Token(name.to_owned().into());
        match self.read(source) {
            Value::Token(token) => token,
            Value::Attribute(_) => None,
        }
    }

    pub fn attribute(&mut self, name: &str) -> Option<String> {
        let source = Source::Attribute(name.to_owned().into());
        match self.read(source) {
            Value::Attribute(value) => value,
            Value::Token(_) => None,
        }
    }

    fn read(&mut self, source: Source) -> Value {
        let (at, value) = tree::read_tree(|t| self.el.source(t, source));
        self.reads.source(at);
        value
    }

    /// The colour text inside the element inherits.
    pub fn inherited_color(&mut self) -> Hsla {
        self.text_style().color
    }

    /// Paints in the world `name`, which `ElementContext::set_view` pans and zooms. It starts from
    /// the default state. Worlds do not nest.
    pub fn world(&mut self, name: &str, paint: impl FnOnce(&mut Self)) {
        if self.world != 0 || self.in_part || !self.open.is_empty() {
            self.el.advise(
                "nested-world",
                "a world inside a world, a part or a box is not painted: open it at the top",
            );
            return;
        }
        self.flush();
        let Some(world) = self.el.world(name) else {
            return;
        };
        self.world = world;
        self.apart(paint);
        self.flush();
        self.world = 0;
    }

    /// Runs `paint` from the default state, which nothing it does outlives.
    fn apart(&mut self, paint: impl FnOnce(&mut Self)) {
        let state = std::mem::take(&mut self.state);
        let saved = std::mem::take(&mut self.saved);
        let path = std::mem::take(&mut self.path);
        paint(self);
        self.state = state;
        self.saved = saved;
        self.path = path;
    }

    /// Keeps what `paint` paints under `key`. `paint` runs again when `revision` is another, or
    /// when a token, an attribute, a style, a size or a scale it read has changed. It starts from
    /// the default state. A key that is not painted any more is dropped.
    pub fn part(&mut self, key: impl Into<PartKey>, revision: u64, paint: impl FnOnce(&mut Self)) {
        if self.in_part || !self.open.is_empty() {
            self.el.advise(
                "nested-part",
                "a part inside a part or a box is not kept by itself, but painted with it",
            );
            return paint(self);
        }
        let key = key.into();
        if self.seen.contains(&key) {
            let message = format!("the part {key:?} is painted twice: the second one is left out");
            self.el.advise("part-twice", &message);
            return;
        }
        self.flush();
        let known = self.el.parts.remove(&key);
        let known = match known {
            Some(part) if part.world != self.world => {
                // The order still holds it; the new place starts empty.
                self.el.loose.push(part);
                None
            }
            known => known,
        };
        if known.is_none() {
            if let Some(access) = &mut self.el.access {
                access.part_changed(&key);
            }
        }
        let mut part = known.unwrap_or_else(|| self.el.new_part(self.world));
        if part.stale || part.revision != revision {
            part.revision = revision;
            self.record(&mut part, paint);
        }
        self.order.push(part.index);
        self.el.parts.insert(key.clone(), part);
        self.seen.insert(key);
    }

    pub(super) fn record(&mut self, part: &mut Part, paint: impl FnOnce(&mut Self)) {
        let outside = std::mem::take(&mut self.reads);
        self.world = part.world;
        self.in_part = true;
        self.part = Some(part.index);
        self.el.anchors.forget(&mut part.anchors, self.part);
        let outside_anchors = std::mem::take(&mut self.anchors);
        let outside_texts = self.texts.replace(std::mem::take(&mut part.texts));
        self.apart(paint);
        part.texts = std::mem::replace(&mut self.texts, outside_texts).into_shaped();
        self.in_part = false;
        self.part = None;
        part.anchors = std::mem::replace(&mut self.anchors, outside_anchors);
        let reads = std::mem::replace(&mut self.reads, outside);
        self.el.store(part, &mut self.out, reads);
    }

    /// Moves what a part shows, in the units of its world. A move stays until the next one, also
    /// when the part is recorded again.
    pub fn move_part(&mut self, key: impl Into<PartKey>, offset: Point<f32>) {
        self.el.move_part(&key.into(), offset);
    }

    /// Keeps what was painted outside any part so far.
    fn flush(&mut self) {
        if self.out.is_empty() {
            return;
        }
        let at = self.loose;
        self.loose += 1;
        let fits = self.el.loose.get(at).is_some_and(|p| p.world == self.world);
        if !fits {
            let part = self.el.new_part(self.world);
            self.el.loose.insert(at, part);
        }
        let mut part = self.el.loose.remove(at);
        self.el.store(&mut part, &mut self.out, Reads::default());
        self.order.push(part.index);
        self.el.loose.insert(at, part);
    }

    /// Ends a paint of the whole picture: only what it painted is shown from now on.
    pub(super) fn finish(mut self) {
        self.flush();
        let Self {
            el,
            order,
            seen,
            loose,
            reads,
            anchors,
            ..
        } = self;
        el.anchors.keep(anchors);
        el.drawing.lock().set_order(&order);
        let mut gone = el.loose.split_off(loose);
        let keys: Vec<PartKey> = match el.parts.len() == seen.len() {
            true => Vec::new(),
            false => {
                let unseen = el.parts.keys().filter(|key| !seen.contains(*key));
                unseen.cloned().collect()
            }
        };
        gone.extend(keys.iter().filter_map(|key| el.parts.remove(key)));
        if let Some(access) = &mut el.access {
            keys.iter().for_each(|key| access.part_changed(key));
        }
        for part in gone {
            el.drop_part(part);
        }
        for look in &reads.looks {
            el.looks.hold(*look);
        }
        for look in std::mem::replace(&mut el.reads, reads).looks {
            el.looks.release(look);
        }
        el.looks.sweep();
        el.dirty = false;
        el.say_advice();
    }

    pub fn save(&mut self) {
        self.saved.push(self.state.clone());
    }

    pub fn restore(&mut self) {
        if let Some(state) = self.saved.pop() {
            self.state = state;
        }
    }

    pub fn translate(&mut self, by: Point<f32>) {
        self.state.origin = self.state.map(by);
    }

    pub fn scale(&mut self, by: f32) {
        self.state.scale *= by;
    }

    /// The opacity of what is painted from here on, item by item.
    pub fn set_alpha(&mut self, alpha: f32) {
        if !alpha.is_nan() {
            self.state.alpha = alpha.clamp(0., 1.);
        }
    }

    /// A colour or a gradient (`linear_gradient`). The default is the inherited text colour.
    pub fn set_fill(&mut self, fill: impl Into<Background>) {
        self.state.fill = Some(fill.into());
    }

    /// The default is the inherited text colour.
    pub fn set_stroke(&mut self, stroke: impl Into<Hsla>) {
        self.state.stroke = Some(stroke.into());
    }

    pub fn set_line_width(&mut self, width: impl Into<Width>) {
        self.state.width = width.into();
    }

    /// Lengths of strokes and gaps in turn, in the units of the path; empty for a solid line.
    pub fn set_line_dash(&mut self, dash: &[f32], offset: f32) {
        let usable = dash.iter().all(|v| v.is_finite() && *v >= 0.) && dash.iter().any(|v| *v > 0.);
        self.state.dash = match usable {
            true => dash.to_vec(),
            false => Vec::new(),
        };
        self.state.dash_offset = if offset.is_finite() { offset } else { 0. };
    }

    /// The shadow of the boxes filled from here on.
    pub fn set_shadow(&mut self, shadow: Option<Shadow>) {
        self.state.shadow = shadow;
    }

    /// `None` for the family the element inherits; so for the size, weight and style.
    pub fn set_font_family(&mut self, family: Option<impl Into<SharedString>>) {
        self.state.family = family.map(Into::into);
    }

    pub fn set_font_size(&mut self, size: Option<f32>) {
        self.state.size = size.filter(|size| size.is_finite() && *size >= 0.);
    }

    pub fn set_font_weight(&mut self, weight: Option<f32>) {
        self.state.weight = weight.filter(|weight| weight.is_finite());
    }

    pub fn set_font_italic(&mut self, italic: Option<bool>) {
        self.state.italic = italic;
    }

    pub fn set_text_align(&mut self, align: Align) {
        self.state.align = align;
    }

    pub fn set_text_baseline(&mut self, baseline: Baseline) {
        self.state.baseline = baseline;
    }

    /// Shows nothing outside `rect` until the state is restored. A further clip narrows it.
    pub fn clip_rect(&mut self, rect: Rect) {
        self.clip_round_rect(rect, 0.);
    }

    pub fn clip_round_rect(&mut self, rect: Rect, radius: f32) {
        let mut mask = ContentMask::rect(self.state.rect(rect));
        mask.corner_radii = Corners::all(px(radius * self.state.scale));
        let clip = match &self.state.scope.clip {
            Some(outer) => outer.intersect(&mask),
            None => mask,
        };
        self.state.scope.clip = Some(clip);
    }

    /// Keeps what `paint` paints at the same size on screen, stuck to `at`: its coordinates are CSS
    /// pixels from there. A clip set outside does not apply inside.
    pub fn pinned(&mut self, at: Point<f32>, paint: impl FnOnce(&mut Self)) {
        if self.state.scope.pin.is_some() {
            self.el.advise(
                "nested-pin",
                "pinned content inside pinned content is not painted",
            );
            return;
        }
        self.save();
        let depth = self.saved.len();
        self.state.scope.pin = Some(self.state.map(at));
        self.state.scope.clip = None;
        self.state.origin = Point::default();
        self.state.scale = 1.;
        paint(self);
        self.saved.truncate(depth);
        self.restore();
    }

    /// Shows what `paint` paints only while the world's scale is in `range`, such as `0.4..`.
    pub fn scales(&mut self, range: impl RangeBounds<f32>, paint: impl FnOnce(&mut Self)) {
        self.save();
        let depth = self.saved.len();
        let [from, to] = self.state.scope.scales;
        let bound = |bound: Bound<&f32>, open: f32| match bound {
            Bound::Included(v) | Bound::Excluded(v) => *v,
            Bound::Unbounded => open,
        };
        self.state.scope.scales = [
            from.max(bound(range.start_bound(), 0.)),
            to.min(bound(range.end_bound(), f32::INFINITY)),
        ];
        paint(self);
        self.saved.truncate(depth);
        self.restore();
    }

    pub fn begin_path(&mut self) {
        self.path.clear();
    }

    pub fn move_to(&mut self, to: Point<f32>) {
        let start = self.state.map(to);
        self.path.push(Figure::Open {
            start,
            segments: Vec::new(),
            closed: false,
        });
    }

    pub fn line_to(&mut self, to: Point<f32>) {
        let mapped = self.state.map(to);
        match self.path.last_mut() {
            Some(Figure::Open {
                segments, closed, ..
            }) if !*closed => segments.push(Segment::Line(mapped)),
            _ => self.move_to(to),
        }
    }

    /// A cubic curve with the control points `c1` and `c2`.
    pub fn bezier_curve_to(&mut self, c1: Point<f32>, c2: Point<f32>, to: Point<f32>) {
        let curve = Segment::Curve([c1, c2, to].map(|p| self.state.map(p)));
        if !matches!(self.path.last(), Some(Figure::Open { closed: false, .. })) {
            self.move_to(c1);
        }
        if let Some(Figure::Open { segments, .. }) = self.path.last_mut() {
            segments.push(curve);
        }
    }

    pub fn close_path(&mut self) {
        if let Some(Figure::Open { closed, .. }) = self.path.last_mut() {
            *closed = true;
        }
    }

    pub fn rect(&mut self, rect: Rect) {
        self.round_rect(rect, 0.);
    }

    /// `radii` is one number, or four from the top left corner clockwise.
    pub fn round_rect(&mut self, rect: Rect, radii: impl Into<Radii>) {
        let bounds = self.state.rect(rect);
        let most = f32::from(bounds.size.width).min(bounds.size.height.into()) / 2.;
        let radii = radii
            .into()
            .0
            .map(|r| (r * self.state.scale).clamp(0., most.max(0.)));
        self.path.push(Figure::Box(bounds.into(), radii));
    }

    pub fn circle(&mut self, center: Point<f32>, radius: f32) {
        let side = radius * 2.;
        let rect = Rect::new(center.x - radius, center.y - radius, side, side);
        self.round_rect(rect, radius);
    }

    /// Fills the rectangles, round rectangles and circles of the path.
    pub fn fill(&mut self) {
        let fill = self.fill_paint();
        let mut refused = false;
        for figure in std::mem::take(&mut self.path) {
            match &figure {
                Figure::Box(rect, radii) => self.fill_box(rect.bounds(), *radii, fill),
                Figure::Open { segments, .. } => refused |= !segments.is_empty(),
            }
            self.path.push(figure);
        }
        if refused {
            self.el.advise(
                "fill",
                "fill() paints rectangles, round rectangles and circles; other shapes can only be \
                 stroked",
            );
        }
    }

    pub fn fill_rect(&mut self, rect: Rect) {
        let fill = self.fill_paint();
        self.fill_box(self.state.rect(rect), [0.; 4], fill);
    }

    fn fill_paint(&mut self) -> Background {
        match self.state.fill {
            Some(fill) => fill,
            None => self.inherited_color().into(),
        }
    }

    fn stroke_paint(&mut self) -> Hsla {
        match self.state.stroke {
            Some(stroke) => stroke,
            None => self.inherited_color(),
        }
    }

    fn fill_box(&mut self, bounds: Bounds<Pixels>, radii: [f32; 4], fill: Background) {
        let [top_left, top_right, bottom_right, bottom_left] = radii.map(px);
        let corners = Corners {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        };
        let alpha = self.state.alpha;
        if let Some(shadow) = self.state.shadow {
            let by = self.state.scale;
            let shadow = BoxShadow {
                current_weight: 0.,
                color: shadow.color.opacity(alpha),
                offset: shadow.offset.map(|v| px(v * by)),
                // A blur is twice the deviation of the shadow; this field is the deviation.
                blur_radius: px(shadow.blur * by / 2.),
                spread_radius: px(0.),
                inset: false,
            };
            self.emit(Op::Shadow(bounds, corners, shadow));
        }
        self.emit(Op::Fill(bounds, corners, fill.opacity(alpha)));
    }

    /// Strokes the path. Lines are joined round and end where they end; a translucent line does not
    /// darken where it meets itself.
    pub fn stroke(&mut self) {
        let width = self.state.line_width();
        if !width.is_visible() {
            return;
        }
        let color = self.stroke_paint().opacity(self.state.alpha);
        let path = std::mem::take(&mut self.path);
        for figure in &path {
            match figure {
                Figure::Box(rect, radii)
                    if self.state.dash.is_empty() && radii.iter().all(|r| *r == radii[0]) =>
                {
                    self.emit(Op::Outline(rect.bounds(), px(radii[0]), width, color));
                }
                Figure::Box(rect, radii) => {
                    let (start, segments) = outline(*rect, *radii);
                    self.stroke_line(start, &segments, true, width, color);
                }
                Figure::Open {
                    start,
                    segments,
                    closed,
                } => self.stroke_line(*start, segments, *closed, width, color),
            }
        }
        self.path = path;
    }

    pub fn stroke_rect(&mut self, rect: Rect) {
        let path = std::mem::take(&mut self.path);
        self.rect(rect);
        self.stroke();
        self.path = path;
    }

    fn stroke_line(
        &mut self,
        start: Point<f32>,
        segments: &[Segment],
        closed: bool,
        width: VnWidth,
        color: Hsla,
    ) {
        let pieces = pieces(start, segments, closed);
        if self.state.dash.is_empty() {
            return self.stroke_pieces(&pieces, closed, width, color);
        }
        let by = f64::from(self.state.scale);
        let dash = self.state.dash.iter().map(|v| f64::from(*v) * by);
        let mut dash: Vec<f64> = dash.collect();
        if dash.len() % 2 == 1 {
            dash.extend_from_within(..);
        }
        match dashes(&pieces, &dash, f64::from(self.state.dash_offset) * by) {
            Some(runs) => {
                for run in runs {
                    self.stroke_pieces(&run, false, width, color);
                }
            }
            None => self.stroke_pieces(&pieces, closed, width, color),
        }
    }

    fn stroke_pieces(&mut self, pieces: &[Piece], closed: bool, width: VnWidth, color: Hsla) {
        let count = pieces.len();
        for (at, piece) in pieces.iter().enumerate() {
            let before = match at {
                0 if !closed => None,
                0 => pieces.last(),
                _ => pieces.get(at - 1),
            };
            let after = match at + 1 {
                next if next < count => pieces.get(next),
                _ if closed => pieces.first(),
                _ => None,
            };
            let stroke = VnStroke {
                width,
                color,
                before: before.map(|p| p.leaves()),
                after: after.map(|p| p.enters()),
            };
            self.emit(match piece {
                Piece::Line(from, to) => Op::Line(*from, *to, stroke),
                Piece::Curve(points) => Op::Wire(*points, stroke),
            });
        }
    }

    fn text_style(&mut self) -> gpui::TextStyle {
        self.reads.inherited = true;
        if let Some(font) = &self.font {
            return font.clone();
        }
        let inherited = self.el.looks.host().map(|host| host.text.clone());
        let mut style = None;
        self.recording = self
            .window
            .vn_record(std::mem::take(&mut self.recording), |window| {
                window.with_text_style(inherited, |window| style = Some(window.text_style()))
            });
        let style = style.unwrap_or_default();
        self.font = Some(style.clone());
        style
    }

    fn shape(&mut self, text: SharedString) -> ShapedLine {
        let mut style = self.text_style();
        let state = &self.state;
        if let Some(family) = &state.family {
            style.font_family = family.clone();
            style.font_fallbacks = None;
        }
        if let Some(weight) = state.weight {
            style.font_weight = FontWeight(weight);
        }
        if let Some(italic) = state.italic {
            style.font_style = match italic {
                true => gpui::FontStyle::Italic,
                false => gpui::FontStyle::Normal,
            };
        }
        let size = match state.size {
            Some(size) => px(size),
            None => style.font_size.to_pixels(self.window.rem_size()),
        };
        let size = px(f32::from(size) * state.scale);
        // A gradient paints boxes only.
        let fill = state.fill.and_then(|fill| fill.as_solid());
        style.color = fill.unwrap_or(style.color);
        style.underline = None;
        style.strikethrough = None;
        style.background_color = None;
        let text = match text.contains('\n') {
            true => text.replace('\n', " ").into(),
            false => text,
        };
        self.reads.text = true;
        let fonts = self.app.text_system();
        match &state.family {
            Some(family) => {
                let family = sk_css::FontCandidate::Web(family.to_string());
                let families = Some(std::rc::Rc::from([family]));
                crate::fonts::want_for_font(families.as_ref(), &style.font(), &text, fonts);
            }
            None => tree::read_tree(|t| {
                crate::fonts::want_for_text(t, self.el.id, &text, fonts);
            }),
        }
        let run = style.to_run(text.len());
        let system = self.window.text_system();
        system.shape_line(text, size, &[run], None)
    }

    /// Paints one line of text in the fill colour.
    pub fn fill_text(&mut self, text: impl Into<SharedString>, at: Point<f32>) {
        let line = self.shape(text.into());
        let at = self.state.map(at);
        let (ascent, height) = (line.ascent, line.ascent + line.descent);
        let left = match self.state.align {
            Align::Left => px(0.),
            Align::Center => line.width / 2.,
            Align::Right => line.width,
        };
        let top = match self.state.baseline {
            Baseline::Top => px(0.),
            Baseline::Middle => height / 2.,
            Baseline::Alphabetic => ascent,
            Baseline::Bottom => height,
        };
        let origin = point(px(at.x) - left, px(at.y) - top);
        self.emit(Op::Text(Box::new(line), origin, self.state.alpha));
    }

    pub fn measure_text(&mut self, text: impl Into<SharedString>) -> TextMetrics {
        let line = self.shape(text.into());
        let by = 1. / self.state.scale;
        TextMetrics {
            width: f32::from(line.width) * by,
            ascent: f32::from(line.ascent) * by,
            descent: f32::from(line.descent) * by,
        }
    }

    pub(super) fn emit(&mut self, op: Op) {
        let scope = self.state.scope;
        if !op.is_finite() || !is_finite_scope(&scope) {
            return self.say_not_finite();
        }
        match self.open.last() {
            Some(own) => {
                self.boxes[*own as usize].push_op(self.ops.len() as u32);
                self.ops.push((scope, op));
            }
            None => self.paint_op(scope, &op, 1.),
        }
    }

    pub(super) fn say_not_finite(&self) {
        self.el.advise(
            "not-finite",
            "something was given a coordinate or a size that is not a finite number: it is not \
             painted",
        );
    }

    pub(super) fn paint_op(&mut self, scope: VnScope, op: &Op, alpha: f32) {
        let limit = self.el.light.map(gpui::vn_srgb_encode);
        let faded = |color: &Hsla| match limit {
            Some(limit) => color.vn_clip_light(limit).opacity(alpha),
            None => color.opacity(alpha),
        };
        let out = &mut self.out;
        out.set_scope(scope);
        let stroked = |stroke: &VnStroke| VnStroke {
            color: faded(&stroke.color),
            ..*stroke
        };
        match op {
            Op::Fill(bounds, radii, fill) => {
                let mut fill = fill.opacity(alpha);
                if let Some(limit) = limit {
                    fill.vn_clip_light(limit);
                }
                return out.fill_box(*bounds, *radii, fill);
            }
            Op::Outline(bounds, radius, width, color) => {
                return out.stroke_box(*bounds, *radius, *width, faded(color));
            }
            Op::Line(from, to, stroke) => return out.line(*from, *to, &stroked(stroke)),
            Op::Wire(points, stroke) => return out.wire(*points, &stroked(stroke)),
            Op::Image(image) => return image.paint(out, alpha),
            Op::Shadow(..) | Op::Text(..) => {}
        }
        let scale = self.window.scale_factor();
        let recording = std::mem::take(&mut self.recording);
        let app = &mut *self.app;
        let paint = |window: &mut Window| match op {
            Op::Shadow(bounds, radii, shadow) => {
                window.with_element_opacity(Some(alpha), |window| {
                    window.paint_drop_shadows(*bounds, *radii, std::slice::from_ref(shadow))
                });
            }
            Op::Text(line, origin, own) => {
                window.with_element_opacity(Some(alpha * own), |window| {
                    let height = line.ascent + line.descent;
                    let align = gpui::TextAlign::Left;
                    if let Err(error) = line.paint(*origin, height, align, None, window, app) {
                        log::error!("text in a picture: {error:#}");
                    }
                });
            }
            _ => {}
        };
        self.recording = self
            .window
            .vn_record(recording, |window| window.vn_with_light_limit(limit, paint));
        self.out.record(&self.recording, scale, self.world);
    }

    /// Places a box styled by the page's stylesheet: `spec` is its classes, or a [`StyledBox`] with
    /// its tag, states and attributes. `inside` adds boxes, text and canvas calls over its
    /// background, clipped by its `overflow`.
    ///
    /// `rect` is its border box; the program places what is inside too. A box in no other box
    /// counts as an only child.
    pub fn element(
        &mut self,
        spec: impl Into<StyledBox>,
        rect: Rect,
        inside: impl FnOnce(&mut Self),
    ) {
        if self.state.scale != 1. {
            self.el.advise(
                "scaled-box",
                "scale() does not reach a styled box: it is painted at its own size",
            );
        }
        let origin = self.state.map(point(rect.x, rect.y));
        let bounds = Rect::new(origin.x, origin.y, rect.width, rect.height);
        if ![bounds.x, bounds.y, bounds.width, bounds.height]
            .iter()
            .all(|v| v.is_finite())
        {
            return self.say_not_finite();
        }
        let bounds = bounds.bounds();
        let number = self.boxes.len() as u32;
        self.boxes.push(Placed::new(spec.into(), bounds));
        let parent = self.open.last().copied();
        if let Some(parent) = parent {
            self.boxes[parent as usize].push_box(number);
        }
        self.open.push(number);
        self.save();
        let depth = self.saved.len();
        inside(self);
        self.saved.truncate(depth);
        self.restore();
        self.open.pop();
        if parent.is_none() {
            self.paint_boxes();
        }
    }

    /// The text of the box being placed, from its top left inside the border, laid out by its
    /// `line-height`, `text-align`, `white-space` and `text-overflow`.
    pub fn text(&mut self, text: impl Into<SharedString>) {
        match self.open.last() {
            Some(own) => self.boxes[*own as usize].push_text(text.into()),
            None => self.el.advise(
                "text",
                "text() belongs inside element(); outside a box, use fill_text()",
            ),
        }
    }

    fn paint_boxes(&mut self) {
        let mut numbers = Vec::new();
        let ready =
            tree::read_tree(|t| super::boxes::resolve(self.el, t, &mut self.boxes, &mut numbers));
        if ready {
            numbers.append(&mut self.reads.looks);
            numbers.sort_unstable();
            numbers.dedup();
            self.reads.looks = numbers;
            let boxes = std::mem::take(&mut self.boxes);
            let ops = std::mem::take(&mut self.ops);
            let painted = super::boxes::paint(
                self.el,
                &boxes,
                self.state.alpha,
                self.window,
                self.app,
                std::mem::take(&mut self.recording),
                &mut self.texts,
            );
            self.reads.loading |= painted.loading;
            self.reads.text |= painted.text;
            self.splice(&painted.recording, &painted.runs, &ops);
            self.recording = painted.recording;
        }
        self.boxes.clear();
        self.ops.clear();
    }

    /// Adds the boxes' items with the canvas calls inside them at their places.
    fn splice(&mut self, recording: &[VnRecorded], runs: &[Range<u32>], ops: &[(VnScope, Op)]) {
        let scope = self.state.scope;
        let scale = self.window.scale_factor();
        let mut from = 0;
        for (at, item) in recording.iter().enumerate() {
            let VnRecorded::Mark { id, clip, opacity } = item else {
                continue;
            };
            self.out.set_scope(scope);
            self.out.record(&recording[from..at], scale, self.world);
            from = at + 1;
            let run = runs[*id as usize].clone();
            for (own, op) in &ops[run.start as usize..run.end as usize] {
                // The box's clip is in the coordinates of the box, not of what is pinned in it.
                let clip = clip.filter(|_| own.pin == scope.pin);
                let clip = match (own.clip, clip) {
                    (Some(own), Some(clip)) => Some(clip.intersect(&own)),
                    (own, clip) => own.or(clip),
                };
                self.paint_op(VnScope { clip, ..*own }, op, *opacity);
            }
        }
        self.out.set_scope(scope);
        self.out.record(&recording[from..], scale, self.world);
    }
}

/// The radii of a box's corners ([`Canvas::round_rect`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii([f32; 4]);

impl From<f32> for Radii {
    fn from(radius: f32) -> Self {
        Self([radius; 4])
    }
}

impl From<[f32; 4]> for Radii {
    fn from(radii: [f32; 4]) -> Self {
        Self(radii)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    Line(Point<f32>, Point<f32>),
    Curve([Point<f32>; 4]),
}

impl Piece {
    /// The direction it starts in.
    fn enters(&self) -> Point<f32> {
        match self {
            Piece::Line(from, to) => *to - *from,
            Piece::Curve([a, b, c, d]) => first_apart(*a, [*b, *c, *d]),
        }
    }

    /// The direction it ends in.
    fn leaves(&self) -> Point<f32> {
        match self {
            Piece::Line(from, to) => *to - *from,
            Piece::Curve([a, b, c, d]) => {
                let back = first_apart(*d, [*c, *b, *a]);
                point(-back.x, -back.y)
            }
        }
    }

    fn at(&self, t: f32) -> Point<f32> {
        match self {
            Piece::Line(from, to) => *from + (*to - *from).map(|v| v * t),
            Piece::Curve([a, b, c, d]) => {
                let s = 1. - t;
                let mix = |w: f32, x: f32, y: f32, z: f32| {
                    s * s * s * w + 3. * s * s * t * x + 3. * s * t * t * y + t * t * t * z
                };
                point(mix(a.x, b.x, c.x, d.x), mix(a.y, b.y, c.y, d.y))
            }
        }
    }
}

fn first_apart(from: Point<f32>, others: [Point<f32>; 3]) -> Point<f32> {
    let mut away = others.into_iter().map(|p| p - from);
    away.find(|d| d.x.hypot(d.y) > 1e-4).unwrap_or_default()
}

/// The segments of a figure that have a length.
fn pieces(start: Point<f32>, segments: &[Segment], closed: bool) -> Vec<Piece> {
    let mut at = start;
    let mut out = Vec::with_capacity(segments.len() + 1);
    let back = closed.then_some(Segment::Line(start));
    for segment in segments.iter().chain(&back) {
        let piece = match *segment {
            Segment::Line(to) => Piece::Line(at, to),
            Segment::Curve([b, c, d]) => Piece::Curve([at, b, c, d]),
        };
        if piece.enters() != Point::default() {
            out.push(piece);
        }
        at = match *segment {
            Segment::Line(to) | Segment::Curve([_, _, to]) => to,
        };
    }
    out
}

/// A round box as a line around it.
fn outline(rect: Rect, radii: [f32; 4]) -> (Point<f32>, Vec<Segment>) {
    // The control points of a cubic quarter circle.
    const PULL: f32 = 0.552_285;
    let [tl, tr, br, bl] = radii;
    let (l, t, r, b) = (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
    let mut segments = Vec::with_capacity(8);
    let mut corner = |radius: f32, corner: Point<f32>, into: Point<f32>, out: Point<f32>| {
        let near = |to: Point<f32>, by: f32| corner + to.map(|v| v * by);
        segments.push(Segment::Line(near(into, radius)));
        if radius > 0. {
            let pull = radius * (1. - PULL);
            segments.push(Segment::Curve([
                near(into, pull),
                near(out, pull),
                near(out, radius),
            ]));
        }
    };
    corner(tr, point(r, t), point(-1., 0.), point(0., 1.));
    corner(br, point(r, b), point(0., -1.), point(-1., 0.));
    corner(bl, point(l, b), point(1., 0.), point(0., -1.));
    corner(tl, point(l, t), point(0., 1.), point(1., 0.));
    (point(l + tl, t), segments)
}

/// Lines a dashed stroke is made of at most.
const MAX_DASHES: f64 = 20_000.;

/// The strokes of a dashed line, each a line of its own. `None` for dashes too many to be told
/// from a solid line.
fn dashes(pieces: &[Piece], dash: &[f64], offset: f64) -> Option<Vec<Vec<Piece>>> {
    const CURVE_STEPS: usize = 24;
    let straight = pieces.iter().flat_map(|piece| {
        let steps = match piece {
            Piece::Line(..) => 1,
            Piece::Curve(_) => CURVE_STEPS,
        };
        (0..steps).map(move |i| {
            let at = |i: usize| piece.at(i as f32 / steps as f32);
            (at(i), at(i + 1))
        })
    });
    let length_of = |(from, to): (Point<f32>, Point<f32>)| {
        let along = (to - from).map(f64::from);
        along.x.hypot(along.y)
    };
    let length: f64 = straight.clone().map(length_of).sum();
    let whole: f64 = dash.iter().sum();
    let count = length / whole * dash.len() as f64;
    // Not a number is neither.
    if !(count <= MAX_DASHES && whole > 0.) {
        return None;
    }
    // A rest this short is rounding.
    let least = whole * 1e-6;
    let mut left = offset.rem_euclid(whole);
    let mut at = 0;
    while left >= dash[at] && at + 1 < dash.len() {
        left -= dash[at];
        at += 1;
    }
    left = (dash[at] - left).max(0.);
    let mut out = Vec::new();
    let mut run: Vec<Piece> = Vec::new();
    for (from, to) in straight {
        let length = length_of((from, to));
        let mut done = 0.;
        while length - done > least {
            let step = left.min(length - done);
            if at % 2 == 0 && step > 0. {
                let point_at = |along: f64| from + (to - from).map(|v| v * (along / length) as f32);
                run.push(Piece::Line(point_at(done), point_at(done + step)));
            }
            left -= step;
            done += step;
            while left <= least {
                at = (at + 1) % dash.len();
                left = dash[at];
                if at % 2 == 1 && !run.is_empty() {
                    out.push(std::mem::take(&mut run));
                }
            }
        }
    }
    if !run.is_empty() {
        out.push(run);
    }
    Some(out)
}

impl Kept {
    pub fn move_part(&mut self, key: &PartKey, offset: Point<f32>) {
        if let Some(part) = self.parts.get(key) {
            self.drawing.lock().move_part(part.index, offset);
            self.anchors.move_part(part.index, offset);
            if let Some(access) = &mut self.access {
                access.part_moved(key);
            }
        }
    }

    pub fn fade_part(&self, key: &PartKey, opacity: f32) {
        if let Some(part) = self.parts.get(key) {
            self.drawing.lock().fade_part(part.index, opacity);
        }
    }

    pub fn say_advice(&mut self) {
        for (what, message) in std::mem::take(&mut self.looks.advice) {
            self.advise(what, &message);
        }
    }

    pub fn view_of(&self, name: &str) -> View {
        self.worlds
            .get(name)
            .map_or_else(View::default, |(_, view)| *view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lengths(runs: &[Vec<Piece>]) -> Vec<f32> {
        let length = |piece: &Piece| {
            let d = piece.at(1.) - piece.at(0.);
            d.x.hypot(d.y)
        };
        runs.iter()
            .map(|run| (run.iter().map(length).sum::<f32>() * 100.).round() / 100.)
            .collect()
    }

    #[test]
    fn dashes_go_around_a_corner_and_start_at_the_offset() {
        let line = [
            Piece::Line(point(0., 0.), point(10., 0.)),
            Piece::Line(point(10., 0.), point(10., 10.)),
        ];
        let runs = dashes(&line, &[4., 4.], 0.).unwrap();
        assert_eq!(lengths(&runs), [4., 4., 4.]);
        assert_eq!(runs[1].len(), 2, "one stroke, joined in the corner");
        let from = |offset| lengths(&dashes(&line, &[4., 4.], offset).unwrap());
        assert_eq!(from(6.), [4., 4., 2.]);
        assert_eq!(from(-2.), [4., 4., 2.]);
        let gaps = dashes(&line, &[0., 5.], 0.).unwrap();
        assert!(gaps.is_empty());
    }

    #[test]
    fn dashes_end_for_any_input() {
        let line = |from: f32, to: f32| [Piece::Line(point(from, 0.), point(to, 0.))];
        for (line, dash) in [
            (line(0., f32::NAN), [4., 4.]),
            (line(0., f32::INFINITY), [4., 4.]),
            (line(-3e38, 3e38), [4., 4.]),
            (line(0., 100.), [1e-6, 1e-6]),
            (line(0., 100.), [1e-300, 1e-300]),
            (line(0., 100.), [f64::INFINITY, 1.]),
        ] {
            assert!(dashes(&line, &dash, 0.).is_none_or(|runs| runs.len() <= 1));
        }
        // Steps smaller than the numbers there can hold.
        let far = dashes(&line(1e9, 1e9 + 256.), &[8., 8.], 0.).unwrap();
        assert_eq!(far.len(), 16);
    }

    #[test]
    fn a_box_with_its_own_corners_is_one_closed_line() {
        let (start, segments) = outline(Rect::new(0., 0., 20., 10.), [2., 0., 3., 0.]);
        let line = pieces(start, &segments, true);
        for (piece, next) in line.iter().zip(line.iter().cycle().skip(1)) {
            assert_eq!(piece.at(1.), next.at(0.));
        }
        assert_eq!(line.len(), 6);
    }
}
