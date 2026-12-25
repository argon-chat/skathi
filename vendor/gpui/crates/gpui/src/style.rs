use smallvec::SmallVec;
use std::{
    hash::{Hash, Hasher},
    iter, mem,
    ops::Range,
    sync::Arc,
};

use crate::refineable::Refineable;
use crate::support::collections::FxHashSet;
use crate::{
    AbsoluteLength, App, Background, BackgroundTag, BorderStyle, Bounds, ContentMask, CornerShape,
    CornerShapes, Corners, CornersRefinement, CursorStyle, DefiniteLength, DevicePixels, Edges,
    EdgesRefinement, EffectCrossFade, EffectSpec, Font, FontFallbacks, FontFeatures, FontLanguage,
    FontStyle, FontVariations, FontWeight, FontWidth, GridLocation, Hsla, Length, ObliqueAngle,
    Pixels, Point, PointRefinement, Rgba, SharedString, Size, SizeRefinement, Styled, TextRun,
    TransformLength, TransformSpec, TransformationMatrix, VnClipOutline, VnFillRule, VnPathVerb,
    Window, black, phi, point, px, quad, rems, size,
};
#[cfg(feature = "schemars")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Use this struct for interfacing with the 'debug_below' styling from your own elements.
/// If a parent element has this style set on it, then this struct will be set as a global in
/// GPUI.
#[cfg(debug_assertions)]
pub struct DebugBelow;

#[cfg(debug_assertions)]
impl crate::Global for DebugBelow {}

/// How to fit the image into the bounds of the element.
pub enum ObjectFit {
    /// The image will be stretched to fill the bounds of the element.
    Fill,
    /// The image will be scaled to fit within the bounds of the element.
    Contain,
    /// The image will be scaled to cover the bounds of the element.
    Cover,
    /// The image will be scaled down to fit within the bounds of the element.
    ScaleDown,
    /// The image will maintain its original size.
    None,
}

impl ObjectFit {
    /// Get the bounds of the image within the given bounds.
    pub fn get_bounds(
        &self,
        bounds: Bounds<Pixels>,
        image_size: Size<DevicePixels>,
    ) -> Bounds<Pixels> {
        let fitted = self.get_bounds_at(bounds, image_size, ObjectPosition::default());
        match self {
            ObjectFit::None => Bounds {
                origin: bounds.origin,
                size: fitted.size,
            },
            _ => fitted,
        }
    }

    /// The bounds of the image within `bounds`, placed in the free space by `position`
    /// (CSS `object-fit` with `object-position`).
    pub fn get_bounds_at(
        &self,
        bounds: Bounds<Pixels>,
        image_size: Size<DevicePixels>,
        position: ObjectPosition,
    ) -> Bounds<Pixels> {
        let image_size = image_size.map(|dimension| Pixels::from(u32::from(dimension)));
        let image_ratio = image_size.width / image_size.height;
        let bounds_ratio = bounds.size.width / bounds.size.height;
        let contain = || {
            if bounds_ratio > image_ratio {
                size(
                    image_size.width * (bounds.size.height / image_size.height),
                    bounds.size.height,
                )
            } else {
                size(
                    bounds.size.width,
                    image_size.height * (bounds.size.width / image_size.width),
                )
            }
        };

        let new_size = match self {
            ObjectFit::Fill => bounds.size,
            ObjectFit::Contain => contain(),
            ObjectFit::ScaleDown => {
                if image_size.width > bounds.size.width || image_size.height > bounds.size.height {
                    contain()
                } else {
                    image_size
                }
            }
            ObjectFit::Cover => {
                if bounds_ratio > image_ratio {
                    size(
                        bounds.size.width,
                        image_size.height * (bounds.size.width / image_size.width),
                    )
                } else {
                    size(
                        image_size.width * (bounds.size.height / image_size.height),
                        bounds.size.height,
                    )
                }
            }
            ObjectFit::None => image_size,
        };
        Bounds {
            origin: point(
                bounds.origin.x
                    + (bounds.size.width - new_size.width) * position.x_fraction
                    + position.x_offset,
                bounds.origin.y
                    + (bounds.size.height - new_size.height) * position.y_fraction
                    + position.y_offset,
            ),
            size: new_size,
        }
    }
}

/// CSS `object-position`: per axis, a fraction of the free space (box minus content, which may be
/// negative) plus an offset. The default is centred.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct ObjectPosition {
    /// Fraction of the horizontal free space.
    pub x_fraction: f32,
    /// Added to the horizontal placement.
    pub x_offset: Pixels,
    /// Fraction of the vertical free space.
    pub y_fraction: f32,
    /// Added to the vertical placement.
    pub y_offset: Pixels,
}

impl Default for ObjectPosition {
    fn default() -> Self {
        Self {
            x_fraction: 0.5,
            x_offset: Pixels::ZERO,
            y_fraction: 0.5,
            y_offset: Pixels::ZERO,
        }
    }
}

/// The minimum size of a column or row in a grid layout
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum GridTemplateMinSize {
    /// The column or row size may be 0
    #[default]
    Zero,
    /// The column or row size can be determined by the min content
    MinContent,
    /// The column or row size can be determined by the max content
    MaxContent,
}

/// A simplified representation of the grid-template-* value
#[derive(
    Copy, Clone, Refineable, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct GridTemplate {
    /// How this template directive should be repeated
    pub repeat: u16,
    /// The minimum size in the repeat(<>, minmax(_, 1fr)) equation
    pub min_size: GridTemplateMinSize,
}

/// One end of a CSS grid track's sizing function — the `a` or the `b` in
/// `minmax(a, b)`.
///
/// This is the full set taffy can express for a *definite* track. `fit-content()`
/// and `calc()` are absent: the first has no caller and the second is resolved
/// before it reaches here.
#[derive(Copy, Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum GridTrackSize {
    /// `auto`
    #[default]
    Auto,
    /// `min-content`
    MinContent,
    /// `max-content`
    MaxContent,
    /// An absolute length, in logical pixels.
    Px(f32),
    /// A percentage of the container's track-axis size, as a FRACTION (`50%`
    /// is `0.5`) — taffy's unit, not CSS's.
    Percent(f32),
    /// `<flex>` — `1fr` is `Fr(1.0)`. Only valid as the MAX of a track; a `fr`
    /// minimum is invalid CSS and is normalised to `Auto` by the caller.
    Fr(f32),
}

/// One track in a `grid-template-columns` / `grid-template-rows` list.
///
/// Always stored in its `minmax()` normal form, which is what CSS says every
/// track sizing function means: a bare `1fr` is `minmax(auto, 1fr)`, a bare
/// `200px` is `minmax(200px, 200px)`.
#[derive(Copy, Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct GridTrack {
    /// The track's minimum size.
    pub min: GridTrackSize,
    /// The track's maximum size.
    pub max: GridTrackSize,
}

impl GridTrack {
    /// `minmax(size, size)` — the normal form of a bare, definite track.
    pub fn fixed(size: GridTrackSize) -> Self {
        Self {
            min: size,
            max: size,
        }
    }

    /// `minmax(auto, <flex>)` — the normal form of a bare `<flex>` track.
    pub fn fr(flex: f32) -> Self {
        Self {
            min: GridTrackSize::Auto,
            max: GridTrackSize::Fr(flex),
        }
    }
}

/// vue-native fork: CSS `repeat(auto-fill | auto-fit, <tracks>)` inside a
/// track list — as many repetitions as fit the container, which taffy counts
/// at layout time. The repeated tracks are a run of the track list it belongs
/// to ([`Style::vn_grid_cols`] / [`Style::vn_grid_rows`]); CSS allows one such
/// repetition per list, and every other track in that list must then have a
/// fixed size, which the caller checks.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct GridAutoRepeat {
    /// `auto-fit` (the empty repetitions collapse) rather than `auto-fill`
    /// (they keep their size).
    pub fit: bool,
    /// The index in the track list of the first repeated track.
    pub start: u16,
    /// How many tracks of the list one repetition holds.
    pub len: u16,
}

/// Track axis of a grid lanes container.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum GridLanesDirection {
    /// Use rows only when the template specifies rows alone.
    #[default]
    Normal,
    /// Row tracks with horizontal stacking.
    Row,
    /// Column tracks with vertical stacking.
    Column,
}

/// How far apart lane ends can be and still count as tied.
#[derive(Copy, Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum FitTolerance {
    /// One em.
    #[default]
    Normal,
    /// Always follow the placement cursor.
    Infinite,
    /// A distance or percentage of the grid-axis content size.
    Length(DefiniteLength),
}

/// CSS `grid-auto-flow`: which axis the auto-placement algorithm fills, and
/// whether it backfills holes.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum GridAutoFlow {
    /// Fill each row in turn, adding rows as needed.
    #[default]
    Row,
    /// Fill each column in turn, adding columns as needed.
    Column,
    /// `row dense`
    RowDense,
    /// `column dense`
    ColumnDense,
}

/// CSS `outline`: a ring painted just outside the border box, taking no layout
/// space. See [`Style::vn_outline`].
#[derive(Copy, Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct Outline {
    /// `outline-width`. Zero paints nothing.
    pub width: Pixels,
    /// `outline-offset` — the gap between the border box and the ring's INNER
    /// edge. May be negative, which pulls the ring inside the box.
    pub offset: Pixels,
    /// `outline-color`.
    pub color: Hsla,
    /// `outline-style`, reduced to what gpui's quad can draw.
    pub style: BorderStyle,
}

impl Outline {
    fn bounds(&self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        let grow = |extent: Pixels| self.width + self.offset.max(-extent / 2.);
        let x = grow(bounds.size.width);
        let y = grow(bounds.size.height);
        bounds.extend(Edges {
            top: y,
            right: x,
            bottom: y,
            left: x,
        })
    }
}

/// vue-native fork: one CSS `border-*-radius` corner, as its two radii. Each
/// is a length, a percentage of the box (`Fraction`), or a linear `calc()`
/// with one. See [`Style::vn_corner_radii`].
#[derive(Copy, Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct VnCornerRadius {
    /// The horizontal radius; a percentage is of the box's width.
    pub x: DefiniteLength,
    /// The vertical radius; a percentage is of the box's height.
    pub y: DefiniteLength,
}

static VN_ELLIPSE_DRAWN_AS_CIRCLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// vue-native fork: whether a corner was painted with a circle in place of
/// the ellipse CSS asks for, since the last call. vn-tree reads it to advise
/// once.
pub fn vn_take_ellipse_drawn_as_circle() -> bool {
    VN_ELLIPSE_DRAWN_AS_CIRCLE.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// vue-native fork: a box's painted corner radii, as CSS resolves them.
///
/// - A corner with a `relative` radius resolves it against `size`: the
///   horizontal radius against the width, the vertical against the height.
///   Any other corner takes its `lengths` radius on both axes.
/// - CSS's overlap rule (css-backgrounds-3 §5.5) applies: when the radii
///   along a side sum past its length, every radius is scaled by the
///   smallest such ratio. That is what makes Tailwind's `rounded-full`
///   (9999px) a pill.
/// - gpui's corners are circles, so a corner whose two radii still differ
///   takes the smaller one. `50%` on a box that is not square comes out as a
///   pill where a browser draws an ellipse, and
///   [`vn_take_ellipse_drawn_as_circle`] reports it.
pub fn vn_resolve_corner_radii(
    lengths: &Corners<AbsoluteLength>,
    relative: &Corners<Option<VnCornerRadius>>,
    size: Size<Pixels>,
    rem_size: Pixels,
) -> Corners<Pixels> {
    // Both resolving a percentage and adding two finite CSS radii can overflow f32.
    let width = f64::from(f32::from(size.width)).max(0.);
    let height = f64::from(f32::from(size.height)).max(0.);
    let absolute = |length: AbsoluteLength| match length {
        AbsoluteLength::Pixels(p) => f64::from(f32::from(p)),
        AbsoluteLength::Rems(r) => f64::from(r.0) * f64::from(f32::from(rem_size)),
    };
    let resolve = |length: DefiniteLength, side: f64| {
        match length {
            DefiniteLength::Absolute(a) => absolute(a),
            DefiniteLength::Fraction(f) => f64::from(f) * side,
            DefiniteLength::Calc { fraction, pixels } => {
                f64::from(fraction) * side + f64::from(f32::from(pixels))
            }
        }
        .max(0.)
    };
    let pair = |length: &AbsoluteLength, relative: &Option<VnCornerRadius>| match relative {
        Some(radius) => (resolve(radius.x, width), resolve(radius.y, height)),
        None => {
            let radius = absolute(*length).max(0.);
            (radius, radius)
        }
    };
    let top_left = pair(&lengths.top_left, &relative.top_left);
    let top_right = pair(&lengths.top_right, &relative.top_right);
    let bottom_right = pair(&lengths.bottom_right, &relative.bottom_right);
    let bottom_left = pair(&lengths.bottom_left, &relative.bottom_left);

    let ratio = |side: f64, a: f64, b: f64| if a + b > side { side / (a + b) } else { 1. };
    let factor = ratio(width, top_left.0, top_right.0)
        .min(ratio(width, bottom_left.0, bottom_right.0))
        .min(ratio(height, top_left.1, bottom_left.1))
        .min(ratio(height, top_right.1, bottom_right.1));

    let circle = |(x, y): (f64, f64)| {
        let (x, y) = ((x * factor) as f32, (y * factor) as f32);
        let radius = x.min(y);
        if radius > 0. && (x - y).abs() > 0.5 {
            VN_ELLIPSE_DRAWN_AS_CIRCLE.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        px(radius)
    };
    Corners {
        top_left: circle(top_left),
        top_right: circle(top_right),
        bottom_right: circle(bottom_right),
        bottom_left: circle(bottom_left),
    }
    .clamp_radii_for_quad_size(size)
}

/// CSS reference box for percentage translations and transform origins.
#[derive(Copy, Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnTransformBox {
    /// The content rectangle.
    Content,
    /// The outer border rectangle.
    Border,
    /// The fill bounds, mapped to content for layout boxes.
    Fill,
    /// The stroke bounds, mapped to the border for layout boxes.
    Stroke,
    /// The SVG viewport, mapped to the border for layout boxes.
    #[default]
    View,
}

/// vue-native fork: the box a `clip-path` is laid against (CSS Masking 1
/// §5.1, `<geometry-box>`). `fill-box` is the content box and `stroke-box` and
/// `view-box` the border box, as for any element with a CSS box.
#[derive(Copy, Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnClipBox {
    /// The margin box.
    Margin,
    /// The border box, the default.
    #[default]
    Border,
    /// The padding box.
    Padding,
    /// The content box.
    Content,
}

/// vue-native fork: a `<shape-radius>` of `circle()` or `ellipse()`.
#[derive(Copy, Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnShapeRadius {
    /// A length. A percentage is of the reference box's width for an
    /// ellipse's horizontal radius, of its height for the vertical one, and
    /// of `sqrt(width² + height²) / sqrt(2)` for a circle's.
    Length(DefiniteLength),
    /// The distance from the centre to the reference box's closest side
    /// (in the radius's own axis, for an ellipse).
    ClosestSide,
    /// The distance to the farthest side.
    FarthestSide,
}

/// vue-native fork: CSS `clip-path` (CSS Masking 1 §5). The shapes a rounded
/// content mask can carry are one ([`Style::vn_clip_mask`]); `polygon()`,
/// `path()` and an ellipse that is no circle are an isolated layer composited
/// through the shape ([`Style::vn_clip_outline`], [`crate::VnClipGeometry`]).
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnClipPath {
    /// `none`: no clip.
    #[default]
    None,
    /// A `<geometry-box>` alone: that box, rounded as `border-radius` rounds
    /// it.
    Box(VnClipBox),
    /// `inset()`: the reference box less `insets`, with `radii` (`round`).
    /// A percentage inset is of the box's width (left and right) or height
    /// (top and bottom), and a percentage radius of the box's size, as
    /// Chromium resolves them.
    Inset {
        /// The box the insets are taken from.
        reference: VnClipBox,
        /// The insets: top, right, bottom, left.
        insets: [DefiniteLength; 4],
        /// The `round` radii: top left, top right, bottom right, bottom
        /// left. Zero for a square corner.
        radii: [VnCornerRadius; 4],
    },
    /// `circle()`, or `ellipse()`: a centre in the reference box and two
    /// radii. A circle is a rounded mask; an ellipse whose radii differ is
    /// its outline, four cubics, in an isolated layer. Both are exact.
    Ellipse {
        /// The box the centre and the radii are resolved against.
        reference: VnClipBox,
        /// The centre, from the reference box's top left corner: x, y.
        center: [DefiniteLength; 2],
        /// The horizontal and vertical radii; the same for a circle.
        radius: [VnShapeRadius; 2],
        /// `circle()`: a percentage radius is of the box's diagonal over
        /// `sqrt(2)`, and the closest or farthest side is of all four.
        circle: bool,
    },
    /// `polygon()`: its vertices, x and y from the reference box's top left
    /// corner, a percentage of its width and height.
    Polygon {
        /// The box the vertices are laid against.
        reference: VnClipBox,
        /// `nonzero` or `evenodd`.
        fill_rule: VnFillRule,
        /// The vertices, in order.
        points: Arc<[[DefiniteLength; 2]]>,
    },
    /// `path()`: SVG path data, in pixels from the reference box's top left
    /// corner (CSS Shapes 1 §3.1).
    Path {
        /// The box the path is laid against.
        reference: VnClipBox,
        /// `nonzero` or `evenodd`.
        fill_rule: VnFillRule,
        /// The path, absolute ([`VnPathVerb`]).
        verbs: Arc<[VnPathVerb]>,
    },
}

/// vue-native fork: a `circle()` or `ellipse()` resolved against its reference
/// box `rect`: the centre and the two radii (CSS Shapes 1 §3.1).
fn vn_clip_ellipse(
    rect: Bounds<Pixels>,
    center: &[DefiniteLength; 2],
    radius: &[VnShapeRadius; 2],
    circle: bool,
    rem_size: Pixels,
) -> (Point<Pixels>, Pixels, Pixels) {
    let (w, h) = (rect.size.width, rect.size.height);
    let resolve = |length: &DefiniteLength, base: Pixels| {
        length.to_pixels(AbsoluteLength::Pixels(base), rem_size)
    };
    let cx = rect.left() + resolve(&center[0], w);
    let cy = rect.top() + resolve(&center[1], h);
    let (near_x, far_x) = ((cx - rect.left()).abs(), (rect.right() - cx).abs());
    let (near_y, far_y) = ((cy - rect.top()).abs(), (rect.bottom() - cy).abs());
    // A circle's sides are all four, and its percentage is of the box's
    // diagonal over sqrt(2).
    let diagonal = px((f32::from(w).powi(2) + f32::from(h).powi(2)).sqrt() / 2f32.sqrt());
    let one = |r: &VnShapeRadius, horizontal: bool| -> Pixels {
        let (a, b) = if circle {
            (
                near_x.min(far_x).min(near_y.min(far_y)),
                near_x.max(far_x).max(near_y.max(far_y)),
            )
        } else if horizontal {
            (near_x.min(far_x), near_x.max(far_x))
        } else {
            (near_y.min(far_y), near_y.max(far_y))
        };
        match r {
            VnShapeRadius::ClosestSide => a,
            VnShapeRadius::FarthestSide => b,
            VnShapeRadius::Length(l) => resolve(
                l,
                if circle {
                    diagonal
                } else if horizontal {
                    w
                } else {
                    h
                },
            )
            .max(px(0.)),
        }
    };
    (point(cx, cy), one(&radius[0], true), one(&radius[1], false))
}

/// vue-native fork: which of a box's baselines is its own when it is aligned in a line.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnBaselineSource {
    /// Its first line's, as for an inline-flex box.
    #[default]
    First,
    /// Its last line's, or its bottom margin edge without one, as for an inline-block.
    Last,
    /// Its bottom margin edge, as for an inline-block that clips its overflow.
    MarginEdge,
}

/// vue-native fork: the baseline a box in a line aligns by, down from its top edge: `own` times its
/// own baseline (its bottom edge when it has none), plus `height` times its height, plus `offset`.
#[derive(Copy, Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct VnBaselineShift {
    /// Which baseline is the box's own.
    #[serde(default)]
    pub source: VnBaselineSource,
    /// The weight of the box's own baseline.
    pub own: f32,
    /// The weight of the box's height.
    pub height: f32,
    /// A fixed distance.
    pub offset: Pixels,
}

/// The CSS styling that can be applied to an element via the `Styled` trait
#[derive(Clone, Refineable, Debug)]
#[refineable(Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", refineable(JsonSchema))]
pub struct Style {
    /// What layout strategy should be used?
    pub display: Display,
    /// Size the content area before adding padding and borders.
    pub vn_content_box: bool,
    /// Defer cross-axis alignment to the parent.
    pub vn_align_self_auto: bool,
    /// Defer inline grid alignment to the parent.
    pub vn_justify_self_auto: bool,

    /// Should the element be painted on screen?
    pub visibility: Visibility,

    // Overflow properties
    /// How children overflowing their container should affect layout
    #[refineable]
    pub overflow: Point<Overflow>,
    /// How much space (in points) should be reserved for the scrollbars of `Overflow::Scroll` and `Overflow::Auto` nodes.
    pub scrollbar_width: AbsoluteLength,
    /// Whether both x and y axis should be scrollable at the same time.
    pub allow_concurrent_scroll: bool,
    /// Whether scrolling should be restricted to the input gesture's axis.
    ///
    /// Pixel-based scroll gestures are locked to their initially dominant axis. The lock may be
    /// released when the gesture changes direction strongly. Touch phases delimit gestures when
    /// available, with a timeout fallback for platforms that only emit moved events.
    ///
    /// This also prevents input from being remapped to another axis. For example, horizontal input
    /// will not scroll a container that only has vertical overflow enabled. Mouse wheel platforms
    /// typically report ordinary wheel input on the Y axis and Shift-modified input on the X axis.
    ///
    /// ## Motivation
    ///
    /// On the web when scrolling with the mouse wheel, scrolling up and down will always scroll the Y axis, even when
    /// the mouse is over a horizontally-scrollable element.
    ///
    /// The only way to scroll horizontally is to hold down `Shift` while scrolling, which then changes the scroll axis
    /// to the X axis.
    ///
    /// Currently, GPUI operates differently from the web in that it will scroll an element in either the X or Y axis
    /// when scrolling with just the mouse wheel. This causes problems when scrolling in a vertical list that contains
    /// horizontally-scrollable elements, as when you get to the horizontally-scrollable elements the scroll will be
    /// hijacked.
    ///
    /// Ideally we would match the web's behavior and not have a need for this, but right now we're adding this opt-in
    /// style property to limit the potential blast radius.
    pub restrict_scroll_to_axis: bool,

    // Position properties
    /// What should the `position` value of this struct use as a base offset?
    pub position: Position,
    /// How should the position of this element be tweaked relative to the layout defined?
    #[refineable]
    pub inset: Edges<Length>,

    // Size properties
    /// Sets the initial size of the item
    #[refineable]
    pub size: Size<Length>,
    /// Controls the minimum size of the item
    #[refineable]
    pub min_size: Size<Length>,
    /// Controls the maximum size of the item
    #[refineable]
    pub max_size: Size<Length>,
    /// Sets the preferred aspect ratio for the item. The ratio is calculated as width divided by height.
    /// `0` is CSS `auto`, and a negative ratio is `auto <ratio>`: a replaced element's natural ratio wins.
    pub aspect_ratio: Option<f32>,

    // Spacing Properties
    /// How large should the margin be on each side?
    #[refineable]
    pub margin: Edges<Length>,
    /// How large should the padding be on each side?
    #[refineable]
    pub padding: Edges<DefiniteLength>,
    /// How large should the border be on each side?
    #[refineable]
    pub border_widths: Edges<AbsoluteLength>,

    // Alignment properties
    /// How this node's children aligned in the cross/block axis?
    pub align_items: Option<AlignItems>,
    /// How this node should be aligned in the cross/block axis. Falls back to the parents [`AlignItems`] if not set
    pub align_self: Option<AlignSelf>,
    /// How should content contained within this item be aligned in the cross/block axis
    pub align_content: Option<AlignContent>,
    /// How should contained within this item be aligned in the main/inline axis
    pub justify_content: Option<JustifyContent>,
    /// How large should the gaps between items in a flex container be?
    #[refineable]
    pub gap: Size<DefiniteLength>,

    // Flexbox properties
    /// Which direction does the main axis flow in?
    pub flex_direction: FlexDirection,
    /// Should elements wrap, or stay in a single line?
    pub flex_wrap: FlexWrap,
    /// Sets the initial main axis size of the item
    pub flex_basis: Length,
    /// The relative rate at which this item grows when it is expanding to fill space, 0.0 is the default value, and this value must be positive.
    pub flex_grow: f32,
    /// The relative rate at which this item shrinks when it is contracting to fit into space, 1.0 is the default value, and this value must be positive.
    pub flex_shrink: f32,
    /// CSS `order`: a flex or grid item is laid out in ascending order, ties in document order.
    /// Painting, hit-testing and focus order keep document order.
    pub vn_order: i32,
    /// vue-native fork: a border-box size laid out as given, not snapped to device pixels first,
    /// for a box standing in for one whose layout produced that size. Overrides `size`; on an axis
    /// whose `size` is `auto` it overrides the min instead, so the length is kept and stays indefinite
    /// for the box's children.
    pub vn_exact_size: Option<Size<Pixels>>,
    /// CSS `object-position` of an image painted in this box; `None` keeps
    /// [`ObjectFit::get_bounds`]'s placement.
    pub vn_object_position: Option<ObjectPosition>,

    /// The fill color of this element
    pub background: Option<Fill>,

    /// Extra background layers painted OVER [`Style::background`], bottom layer
    /// first — CSS's `background-image` stack, which sits above
    /// `background-color`.
    ///
    /// One quad per layer rather than a layer array inside the quad: painter's
    /// order already composites them in the right sequence, the scene's sort
    /// and cull need no new concept, and nothing about the shader changes. The
    /// cost is one extra primitive per layer, which is why a caller is expected
    /// to keep the stack short.
    ///
    /// CSS lists layers top-first; this vector is bottom-first, so the mapper
    /// reverses.
    pub background_layers: Vec<Background>,
    /// Color clip followed by the image clips in paint order. Empty uses the border box.
    pub vn_background_clips: Vec<VnClipBox>,
    /// The `background-origin` of each of `background_layers`. Empty uses the padding box.
    pub vn_background_origins: Vec<VnClipBox>,
    /// vue-native fork: the points of the `mesh-gradient()`s among `background_layers`.
    pub vn_background_meshes: crate::VnMeshLayers,
    /// vue-native fork: the points of the `mesh-gradient()`s of the CSS `mask`.
    pub vn_mask_meshes: crate::VnMeshLayers,
    /// vue-native fork: what the declared CSS `display` makes of the box in its parent. The embedder
    /// reads it; the layout does not.
    pub vn_outer_display: VnOuterDisplay,

    /// CSS color inheritance is resolved per longhand after the cascade.
    #[refineable]
    pub vn_inherit_border: Edges<bool>,
    /// Take the parent's computed background color.
    pub vn_inherit_background: bool,
    /// Take the parent's computed outline color.
    pub vn_inherit_outline: bool,

    /// The border color of this element
    pub border_color: Option<Hsla>,

    /// CSS side colours override the shared colour independently.
    #[refineable]
    pub vn_border_colors: Edges<Option<Hsla>>,

    /// The border style of this element
    pub border_style: BorderStyle,
    /// CSS longhands cascade independently.
    #[refineable]
    pub vn_border_styles: Edges<Option<crate::BorderSideStyle>>,

    /// The radius of the corners of this element
    #[refineable]
    pub corner_radii: Corners<AbsoluteLength>,

    /// vue-native fork: a CSS corner radius `corner_radii` cannot hold. That is a
    /// percentage of the box, a `calc()` with one, or an elliptical `a / b`
    /// corner. Where a corner has one, it replaces that corner's
    /// `corner_radii`, and it resolves against the box at paint
    /// ([`Style::corner_radii_for`]). vn-css writes both fields for every
    /// corner it maps, so the later declaration wins whichever it used.
    #[refineable]
    pub vn_corner_radii: Corners<Option<VnCornerRadius>>,

    /// vue-native fork: CSS `corner-shape`, the shape each corner's radius is drawn with.
    #[refineable]
    pub vn_corner_shapes: Corners<CornerShape>,

    /// Box shadow of the element
    pub box_shadow: Vec<BoxShadow>,

    /// vue-native fork: draw the outer shadows under the border box too.
    ///
    /// CSS clips an outer `box-shadow` to the outside of the border box (CSS
    /// Backgrounds 3 §7.1): the shadow is cast as if the box were opaque, so
    /// a translucent background shows what is behind the element, not the
    /// shadow. [`Window::paint_drop_shadows`] does that by default. This
    /// switch is for a shadow that stands in for the element's own painting:
    /// vue-native draws `filter: blur()` on a solid box as the box's own
    /// Gaussian shadow, whose middle must stay filled.
    pub vn_shadow_under_box: bool,

    /// CSS `backdrop-filter` behind the element's border box, empty for `none`.
    pub vn_backdrop_filter: Vec<crate::VnFilterFunction>,

    /// The `--shading: <effect>(<args>)` custom property: shade this element's
    /// border box with one of the built-in effect pipelines.
    ///
    /// `None` means the property was never declared. `--shading: none` is
    /// [`EffectSpec::NONE`] — a *value*, because a refinement cannot spell
    /// "explicitly nothing" and that is what has to cancel an effect declared
    /// by an earlier rule in the cascade. Same shape as `backdrop-filter: none`
    /// mapping to a 0px radius.
    ///
    /// Deliberate divergence from CSS, documented for authors: a browser
    /// *inherits* custom properties down the subtree. vue-native applies
    /// `--shading` to the declaring element only — inheriting a GPU effect into
    /// every descendant is never what an author means, and a browser ignores
    /// the property entirely anyway, so nothing renders differently there.
    pub vn_effect: Option<EffectSpec>,

    /// Local CSS quality selection for effects declaring [SkQuality].
    pub vn_effect_quality: crate::EffectQuality,

    /// A `--shading` transition between different effects: the outgoing one,
    /// painted beneath `vn_effect` while they cross-fade.
    pub vn_effect_fade: Option<EffectCrossFade>,

    /// CSS `transform`: rotate, scale and translate this element's PAINTED
    /// output — its background, borders, shadows, text and its whole subtree —
    /// about its own centre, changing no layout at all.
    ///
    /// `None` means the property was never declared; [`TransformSpec::IDENTITY`]
    /// is `transform: none`, a *value*, because a refinement cannot spell
    /// "explicitly nothing" and that is what has to cancel a transform declared
    /// by an earlier rule in the cascade. Same shape as `vn_effect` above, and
    /// as `backdrop-filter: none` mapping to a 0px radius.
    ///
    /// Layout is untouched on purpose, and that is the browser's rule rather
    /// than a shortcut: a transformed element still occupies exactly the box it
    /// laid out in, its siblings do not move, and its scroll container does not
    /// grow. It also means `translate()` here is NOT interchangeable with a
    /// margin offset — which is the divergence this field exists to retire.
    ///
    /// Hit-testing follows the picture: a hitbox records the matrix in force
    /// when it was inserted and the pointer is mapped back through the inverse,
    /// so a rotated button is clickable where it is *drawn*.
    pub vn_transform: Option<TransformSpec>,
    /// The reference box shared by the transform list and individual transforms.
    pub vn_transform_box: VnTransformBox,
    /// A declared `transform-origin`. Cascades on its own, so it outranks the origin carried by a
    /// `vn_transform` from a rule that did not declare one.
    pub vn_transform_origin: Option<(TransformLength, TransformLength)>,
    /// Independent CSS translation applied outside the transform list.
    pub vn_translate: Option<TransformSpec>,
    /// Independent CSS rotation applied outside the transform list.
    pub vn_rotate: Option<TransformSpec>,
    /// Independent scaling before the transform list. The inner None denotes CSS none.
    pub vn_scale: Option<Option<(f32, f32)>>,
    /// Whether the consumer omits this box's content while retaining the box itself.
    pub vn_content_hidden: Option<bool>,

    /// The text style of this element
    #[refineable]
    pub text: TextStyleRefinement,

    /// The mouse cursor style shown when the mouse pointer is over an element.
    pub mouse_cursor: Option<CursorStyle>,

    /// The opacity of this element
    pub opacity: Option<f32>,

    /// The grid columns of this element
    /// Roughly equivalent to the Tailwind `grid-cols-<number>`
    pub grid_cols: Option<GridTemplate>,

    /// The row span of this element
    /// Equivalent to the Tailwind `grid-rows-<number>`
    pub grid_rows: Option<GridTemplate>,

    /// The grid location of this element
    pub grid_location: Option<GridLocation>,

    /// CSS `grid-template-columns` as an ARBITRARY track list — `1fr auto`,
    /// `minmax(0, 1fr) 200px`, `repeat(3, 1fr)` (expanded by the caller).
    ///
    /// Takes precedence over [`Style::grid_cols`], which stays as the cheap
    /// `repeat(N, …)` shorthand the `Styled` helpers write. `None` means "this
    /// element declared no track list", not "no columns".
    pub vn_grid_cols: Option<Vec<GridTrack>>,

    /// CSS `grid-template-rows` as an arbitrary track list. See
    /// [`Style::vn_grid_cols`].
    pub vn_grid_rows: Option<Vec<GridTrack>>,

    /// The `repeat(auto-fill | auto-fit, …)` run of [`Style::vn_grid_cols`],
    /// if it has one. Meaningless without that list.
    pub vn_grid_cols_auto: Option<GridAutoRepeat>,

    /// The `repeat(auto-fill | auto-fit, …)` run of [`Style::vn_grid_rows`].
    pub vn_grid_rows_auto: Option<GridAutoRepeat>,

    /// CSS `grid-auto-columns`: a repeating pattern for implicit column tracks.
    pub vn_grid_auto_cols: Option<Vec<GridTrack>>,

    /// CSS `grid-auto-rows`: a repeating pattern for implicit row tracks.
    pub vn_grid_auto_rows: Option<Vec<GridTrack>>,

    /// CSS `grid-auto-flow` — the direction the auto-placement algorithm fills,
    /// and whether it packs densely.
    pub vn_grid_auto_flow: Option<GridAutoFlow>,

    /// Track axis for grid lanes.
    pub vn_grid_lanes_direction: Option<GridLanesDirection>,

    /// Placement tolerance for grid lanes.
    pub vn_fit_tolerance: Option<FitTolerance>,

    /// CSS `justify-items` — the inline-axis alignment this container gives its
    /// children. (`align_items` is the block axis; taffy honours both, gpui only
    /// ever exposed the second.)
    pub vn_justify_items: Option<AlignItems>,

    /// CSS `justify-self` — this item's own inline-axis alignment, overriding
    /// its container's `justify-items`.
    pub vn_justify_self: Option<AlignSelf>,

    /// CSS `outline` — a ring painted OUTSIDE the border box that takes no
    /// layout space at all, which is what makes it (and not a border) the right
    /// primitive for a focus indicator.
    ///
    /// gpui has no outline in its scene; this is painted as one extra
    /// border-only quad at dilated bounds, after the element's own border, so it
    /// lands on top of the element and outside it. `None` = never declared.
    pub vn_outline: Option<Outline>,

    /// vue-native fork: CSS `mask` in the one shape the paint path can cut,
    /// the gradient-border idiom. That is two opaque layers, the top one
    /// clipped to the content box, composited with `exclude`:
    /// `mask: linear-gradient(#fff 0 0) content-box, linear-gradient(#fff 0 0);
    /// mask-composite: exclude`. What is left visible is the ring of padding
    /// and border around the content box.
    ///
    /// When set, the background and its layers paint only in that ring, as one
    /// quad each whose border widths are the border plus the padding
    /// (`color::BG_RING`). The border lies inside the ring and paints as
    /// usual. Not painted at all: the outer shadows and the outline, which lie
    /// outside the border box and which the mask cuts entirely, and the inset
    /// shadows, backdrop blur and effect quads, which the ring would show only
    /// a strip of. The children are NOT masked. vn-tree says so when there
    /// are any. A
    /// percentage padding resolves against the element's own width here,
    /// not its containing block's.
    pub vn_mask_ring: bool,

    /// vue-native fork: CSS `clip-path`, in the shapes a rounded content
    /// mask carries ([`VnClipPath`]). It clips the element's whole painting,
    /// its shadows, background, border, outline and subtree, and its hit
    /// test, inside its `transform`.
    pub vn_clip_path: VnClipPath,

    /// SVG color filtering of the whole painted subtree.
    pub vn_color_matrix: Option<crate::VnColorMatrix>,

    /// vue-native fork: CSS `filter` over the element and its subtree, empty for `none`; it
    /// replaces `vn_color_matrix` when it has functions. The embedder draws `blur()`. A
    /// `drop-shadow()` is cast by the border box, and only when its background is opaque.
    pub vn_filter: Vec<crate::VnFilterFunction>,

    /// vue-native fork: the colour functions of a `filter` over the element's own box (its
    /// shadows, background, border and outline) and its backdrop, ahead of `vn_filter`. An element
    /// that draws its content through them itself leaves the box to these.
    pub vn_box_filter: Vec<crate::VnFilterFunction>,

    /// vue-native fork: the brightest the element and its subtree may paint a colour, in units of
    /// SDR white ([`Window::vn_with_light_limit`]); `None` keeps the limit around it.
    ///
    /// A draw deferred from the subtree takes the limit it had in prepaint, which knows no hover,
    /// active or drag-over refinement: set this in the base style, since such a refinement of it
    /// does not reach deferred descendants. A cached view under one is drawn again the frame after.
    pub vn_light_limit: Option<f32>,

    /// vue-native fork: paint this element into the snapshot of this id
    /// instead of the page ([`Window::vn_with_capture`]).
    pub vn_capture: Option<u64>,

    /// vue-native fork: paint the subtree into an isolated group, so a
    /// `plus-lighter` composite inside blends with the group only.
    pub vn_isolate: bool,

    /// vue-native fork: size containment, [`Style::CONTAIN_INLINE_SIZE`] and
    /// [`Style::CONTAIN_BLOCK_SIZE`]: the box is sized as if it were empty on that axis.
    pub vn_contain_size: u8,

    /// vue-native fork: an `Absolute` box is `position: fixed`: its containing block is the nearest
    /// ancestor with a [`Style::vn_fixed_block`], and it scrolls with nothing outside that one.
    /// Drawn there with [`crate::Deferred::in_fixed_block`].
    pub vn_fixed: bool,
    /// vue-native fork: whether the element contains the `vn_fixed` boxes inside it.
    pub vn_fixed_block: VnFixedBlock,

    /// CSS backgrounds painted through the descendant glyph alpha, not the box.
    pub vn_text_fill: Option<VnTextFill>,

    /// CSS `mask` over the element's whole painting, inside its `clip-path`.
    pub vn_mask: Option<VnMask>,

    /// Whether to draw a red debugging outline around this element
    #[cfg(debug_assertions)]
    pub debug: bool,

    /// Whether to draw a red debugging outline around this element and all of its conforming children
    #[cfg(debug_assertions)]
    pub debug_below: bool,
}

impl Styled for StyleRefinement {
    fn style(&mut self) -> &mut StyleRefinement {
        self
    }
}

impl StyleRefinement {
    /// The grid location of this element
    pub fn grid_location_mut(&mut self) -> &mut GridLocation {
        self.grid_location.get_or_insert_default()
    }
}

/// The value of the visibility property, similar to the CSS property `visibility`
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum Visibility {
    /// The element should be drawn as normal.
    #[default]
    Visible,
    /// The element should not be drawn, but should still take up space in the layout.
    Hidden,
}

/// The possible values of the box-shadow property
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct BoxShadow {
    /// Weight of the inherited or animated text color in this shadow.
    #[serde(default)]
    pub current_weight: f32,
    /// What color should the shadow have?
    pub color: Hsla,
    /// How should it be offset from its element?
    pub offset: Point<Pixels>,
    /// How much should the shadow be blurred?
    pub blur_radius: Pixels,
    /// How much should the shadow spread?
    pub spread_radius: Pixels,
    /// Whether this is an inset shadow (drawn inside the element's bounds).
    pub inset: bool,
}

/// One CSS `text-shadow`, painted beneath the glyphs it is attached to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct TextShadow {
    /// `None` is CSS `currentColor`: the color of the text it shadows.
    pub color: Option<Hsla>,
    /// The offset from the glyphs.
    pub offset: Point<Pixels>,
    /// The CSS blur radius: a Gaussian blur with a standard deviation of half of it.
    pub blur_radius: Pixels,
}

impl BoxShadow {
    /// The used color of this shadow.
    pub fn resolved_color(&self, current: impl FnOnce() -> Hsla) -> Hsla {
        match self.current_weight {
            0. => self.color,
            1. => current(),
            t => self.color.mix_premultiplied(current(), t),
        }
    }

    /// Creates a new [`BoxShadow`] with the given offset and color, matching the order
    /// of the CSS `box-shadow` property. Use the builder methods to set blur radius,
    /// spread radius, and inset.
    pub fn new(offset_x: Pixels, offset_y: Pixels, color: Hsla) -> Self {
        Self {
            color,
            current_weight: 0.,
            offset: point(offset_x, offset_y),
            blur_radius: px(0.),
            spread_radius: px(0.),
            inset: false,
        }
    }

    /// Sets the shadow blur radius.
    pub fn blur_radius(mut self, blur_radius: Pixels) -> Self {
        self.blur_radius = blur_radius;
        self
    }

    /// Sets the shadow spread radius.
    pub fn spread_radius(mut self, spread_radius: Pixels) -> Self {
        self.spread_radius = spread_radius;
        self
    }

    /// Marks the shadow as inset (drawn inside the element's bounds).
    pub fn inset(mut self) -> Self {
        self.inset = true;
        self
    }
}

/// How to handle whitespace in text
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum WhiteSpace {
    /// Normal line wrapping when text overflows the width of the element
    #[default]
    Normal,
    /// No line wrapping, text will overflow the width of the element
    Nowrap,
}

/// vue-native fork: CSS `overflow-wrap` (CSS Text 3 §5.5). May a line break
/// inside a word that does not fit on a line of its own?
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum OverflowWrap {
    /// Lines break only at soft wrap opportunities. A word wider than the
    /// line overflows it.
    #[default]
    Normal,
    /// A word that does not fit on a line of its own is broken where it
    /// overflows. The min-content size still counts the word whole.
    BreakWord,
    /// As `BreakWord`, and the min-content size counts those breaks too, so a
    /// flex item or a `min-content` box can be as narrow as one character.
    Anywhere,
}

/// vue-native fork: CSS `word-break` (CSS Text 3 §5.2).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum WordBreak {
    /// The usual soft wrap opportunities.
    #[default]
    Normal,
    /// A line may break between any two letters, and the min-content size
    /// counts those breaks.
    BreakAll,
    /// CJK letters are kept together like the letters of any other word: no
    /// break between two of them.
    KeepAll,
    /// The legacy keyword: `normal` with `overflow-wrap: anywhere`, whatever
    /// `overflow-wrap` says.
    BreakWord,
}

/// vue-native fork: CSS `hyphens` (CSS Text 3 §6.1). There is no hyphenation
/// dictionary, so `auto` is the caller's to map to `Manual`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum Hyphens {
    /// A soft hyphen (U+00AD) is no break opportunity.
    None,
    /// A line may break after a soft hyphen, and shows a hyphen there.
    #[default]
    Manual,
}

/// vue-native fork: CSS `tab-size`, the distance between tab stops.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum TabSize {
    /// This many advances of a space in the tab's font, letter and word spacing included.
    Spaces(f32),
    /// A fixed distance.
    Length(Pixels),
}

impl TabSize {
    /// The CSS initial value, 8.
    pub const INITIAL: Self = Self::Spaces(8.);
}

/// vue-native fork: CSS `font-smoothing`, how glyph coverage is antialiased.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum FontSmoothing {
    /// The platform's choice for the window: subpixel where the system has it on and the window
    /// is opaque.
    #[default]
    Auto,
    /// Grayscale coverage always; on macOS also without CoreGraphics' outline dilation.
    Antialiased,
    /// Subpixel coverage where the system has it on, whatever the window's backdrop.
    SubpixelAntialiased,
}

/// vue-native fork: CSS `font-dilation`, how much glyph coverage is darkened for the text colour.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum TextContrast {
    /// The platform's correction, which leaves light text thinner than dark text.
    #[default]
    Auto,
    /// More weight the lighter the text, in five steps of its luminance.
    Luminance,
}

/// vue-native fork: CSS `line-metrics`, what a font contributes to the height of a line.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum LineMetrics {
    /// Ascent, descent and line gap as CSS takes them.
    #[default]
    Auto,
    /// Ascent and descent rounded to whole pixels, no line gap, the descender never clipped.
    Snapped,
}

/// vue-native fork: CSS `line-leading`, where the difference between the line height and the
/// font's box goes.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum LineLeading {
    /// Half above the box and half below.
    #[default]
    Split,
    /// All of it above the box.
    Above,
}

/// vue-native fork: how each line box of a text is built, from its style.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct LineBoxRules {
    /// CSS `line-metrics`.
    pub metrics: LineMetrics,
    /// CSS `line-leading`.
    pub leading: LineLeading,
    /// The line height when it is CSS `normal`: a line then grows to fit the box of a fallback
    /// font taller than the first one.
    pub normal: Option<Pixels>,
}

/// vue-native fork: the font metric CSS `font-size-adjust` keeps in proportion to the font size.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum FontAspect {
    /// The x-height.
    #[default]
    ExHeight,
    /// The height of a capital letter.
    CapHeight,
    /// The advance of "0".
    ChWidth,
    /// The advance of "水", a CJK ideograph.
    IcWidth,
}

/// vue-native fork: CSS `font-size-adjust`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum FontSizeAdjust {
    /// `none`.
    #[default]
    None,
    /// `from-font`: every other font is sized so that its metric matches the first font's.
    FromFont(FontAspect),
    /// A number: every font is sized so that its metric is this fraction of the font size.
    Ratio(FontAspect, f32),
}

impl FontSizeAdjust {
    /// The metric the fonts of a text are matched by, unless `none`.
    pub fn aspect(self) -> Option<FontAspect> {
        match self {
            Self::None => None,
            Self::FromFont(aspect) | Self::Ratio(aspect, _) => Some(aspect),
        }
    }
}

impl Default for TabSize {
    fn default() -> Self {
        Self::INITIAL
    }
}

impl Eq for TabSize {}

impl std::hash::Hash for TabSize {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Spaces(n) => (0u8, n.to_bits()).hash(state),
            Self::Length(l) => (1u8, f32::from(*l).to_bits()).hash(state),
        }
    }
}

/// vue-native fork: the rules a text breaks its lines under, from its style
/// ([`TextStyle::wrap`]). Part of the line layout cache's key.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextWrap {
    /// Distribute spare width on soft-wrapped lines.
    pub justify: bool,
    /// Balance at most six soft lines.
    pub balance: bool,
    /// CSS `white-space: break-spaces`: the spaces at the end of a line take part in its width.
    pub break_spaces: bool,
    /// Offset of the first line in logical pixels.
    pub indent: Pixels,
    /// CSS `overflow-wrap`.
    pub overflow_wrap: OverflowWrap,
    /// CSS `word-break`.
    pub word_break: WordBreak,
    /// CSS `hyphens`.
    pub hyphens: Hyphens,
    /// CSS `tab-size`. Not a breaking rule, but it moves what follows a tab, and so the breaks.
    pub tab_size: TabSize,
    /// CSS `line-metrics` and `line-leading`. Not breaking rules either: they build each line's box.
    pub line_box: LineBoxRules,
    /// The metric of CSS `font-size-adjust`: a fallback font is shaped at the size that matches
    /// it to the first font's.
    pub font_size_adjust: Option<FontAspect>,
}

impl TextWrap {
    /// gpui's rules before the fork took CSS's: a word that does not fit on
    /// a line is broken where it overflows. What [`crate::WindowTextSystem::shape_text`]
    /// keeps for its callers, a text field among them (a `<textarea>` is
    /// `overflow-wrap: break-word` in every browser's UA sheet).
    pub const BREAK_WORD: Self = Self {
        justify: false,
        balance: false,
        break_spaces: false,
        indent: px(0.),
        overflow_wrap: OverflowWrap::BreakWord,
        word_break: WordBreak::Normal,
        hyphens: Hyphens::Manual,
        tab_size: TabSize::INITIAL,
        line_box: LineBoxRules {
            metrics: LineMetrics::Auto,
            leading: LineLeading::Split,
            normal: None,
        },
        font_size_adjust: None,
    };

    /// May a word that does not fit be broken where it overflows?
    pub(crate) fn breaks_words(&self) -> bool {
        self.overflow_wrap != OverflowWrap::Normal || self.word_break == WordBreak::BreakWord
    }

    /// Do those breaks count for the min-content size?
    pub(crate) fn min_content_breaks_words(&self) -> bool {
        self.overflow_wrap == OverflowWrap::Anywhere || self.word_break == WordBreak::BreakWord
    }
}

/// How to truncate text that overflows the width of the element
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum TextOverflow {
    /// Clip at the box edge without a truncation marker.
    Clip,
    /// Truncate the text at the end when it doesn't fit, and represent this truncation by
    /// displaying the provided string (e.g., "very long te…").
    Truncate(SharedString),
    /// Truncate the text at the start when it doesn't fit, and represent this truncation by
    /// displaying the provided string at the beginning (e.g., "…ong text here").
    /// Typically more adequate for file paths where the end is more important than the beginning.
    TruncateStart(SharedString),
    /// Truncate the text in the middle when it doesn't fit, preserving both the start and end
    /// of the string (e.g., "long fi…name.rs"). Useful for filenames where both the prefix
    /// and the extension are important context.
    TruncateMiddle(SharedString),
}

/// How to align text within the element
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum TextAlign {
    /// Align the text to the left of the element
    #[default]
    Left,

    /// Center the text within the element
    Center,

    /// Align the text to the right of the element
    Right,
    /// Spread words across each soft-wrapped line.
    Justify,
}

/// Paints a mask's layers into the border box it is given. With a tint (always
/// opaque), the layers paint in that colour as the element's whole picture
/// ([`VnMask::tint_leaf`]).
pub type VnMaskPainter = std::rc::Rc<dyn Fn(VnMaskBoxes, Option<Hsla>, &mut Window, &mut App)>;

/// Border, padding and content reference boxes at used size.
pub type VnMaskBoxes = [(Bounds<Pixels>, Corners<Pixels>); 3];

/// CSS `mask`: the element's painting, subtree included, is multiplied by the
/// alpha (or luminance) of what `paint` draws over its border box.
#[derive(Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct VnMask {
    /// `mask-mode: luminance`; alpha otherwise.
    pub luminance: bool,
    /// The element paints nothing but its background, and every layer can be
    /// drawn tinted: a solid background then paints as the mask in its colour,
    /// without an isolated layer.
    pub tint_leaf: bool,
    /// A no-clip layer can cover ink outside the border box.
    #[serde(default)]
    pub no_clip: bool,
    /// Identifies what `paint` draws, for comparing styles.
    pub key: u64,
    /// Draws the layers; no painter, no mask.
    #[serde(skip)]
    #[cfg_attr(feature = "schemars", schemars(skip))]
    pub paint: Option<VnMaskPainter>,
}

impl std::fmt::Debug for VnMask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VnMask")
            .field("luminance", &self.luminance)
            .field("tint_leaf", &self.tint_leaf)
            .field("no_clip", &self.no_clip)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl PartialEq for VnMask {
    fn eq(&self, other: &Self) -> bool {
        self.luminance == other.luminance
            && self.tint_leaf == other.tint_leaf
            && self.no_clip == other.no_clip
            && self.key == other.key
    }
}

/// A CSS background stack clipped to the element's descendant text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct VnTextFill {
    /// Stable element identity; reopened/deferred text shares one alpha mask.
    pub group_id: u64,
    /// Backgrounds, bottom first, retaining their gradient and tile parameters.
    pub backgrounds: Vec<Background>,
    /// The points of the `mesh-gradient()`s among them.
    pub meshes: crate::VnMeshLayers,
}

/// A text background resolved against its element, in logical CSS pixels.
/// Carried in TextStyle so deferred drawing and paint-cache keys retain it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct VnTextPaint {
    /// The authored stack.
    pub fill: VnTextFill,
    /// The background positioning box.
    pub bounds: [f32; 4],
    /// Inverse device-space element transform, row major followed by translation.
    pub inverse: [f32; 6],
    /// Device pixels per logical CSS pixel.
    pub scale_factor: f32,
    /// The owner scope's geometry, shared by every descendant glyph.
    #[serde(skip)]
    #[cfg_attr(feature = "schemars", schemars(skip))]
    pub geometry: Arc<crate::VnClipGeometry>,
    /// The owner scope's outer mask. Glyphs retain their local child masks.
    #[serde(skip)]
    #[cfg_attr(feature = "schemars", schemars(skip))]
    pub content_mask: ContentMask<crate::ScaledPixels>,
}

/// The properties that can be used to style text in GPUI
#[derive(Refineable, Clone, Debug, PartialEq)]
#[refineable(Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", refineable(JsonSchema))]
pub struct TextStyle {
    /// The color of the text
    pub color: Hsla,

    /// Background clipped to transparent glyphs in this text scope.
    pub vn_text_paint: Option<Arc<VnTextPaint>>,

    /// The font family to use
    pub font_family: SharedString,

    /// The font features to use
    pub font_features: FontFeatures,

    /// The fallback fonts to use
    pub font_fallbacks: Option<FontFallbacks>,

    /// The font size to use, in pixels or rems.
    pub font_size: AbsoluteLength,

    /// The line height to use, in pixels or fractions
    pub line_height: DefiniteLength,

    /// The font weight, e.g. bold
    pub font_weight: FontWeight,

    /// The font style, e.g. italic
    pub font_style: FontStyle,

    /// The font width, CSS `font-stretch`
    pub font_width: FontWidth,

    /// The angle of an oblique font style
    pub font_oblique_angle: ObliqueAngle,

    /// Variation axis coordinates, CSS `font-variation-settings`
    pub font_variations: FontVariations,

    /// The language of the text, which generic families and font fallback go by
    pub font_language: FontLanguage,

    /// The background color of the text
    pub background_color: Option<Hsla>,

    /// The underline style of the text
    pub underline: Option<UnderlineStyle>,

    /// The strikethrough style of the text
    pub strikethrough: Option<StrikethroughStyle>,

    /// How to handle whitespace in the text
    pub white_space: WhiteSpace,

    /// The text should be truncated if it overflows the width of the element
    pub text_overflow: Option<TextOverflow>,
    /// Use balanced line breaks for short paragraphs.
    pub vn_balance: bool,
    /// See [`TextWrap::break_spaces`].
    pub vn_break_spaces: bool,
    /// Indentation of the first formatted line.
    pub vn_text_indent: DefiniteLength,
    /// Explicit caret color, or the text color for CSS auto.
    pub vn_caret_color: Option<Option<Hsla>>,

    /// How the text should be aligned within the element
    pub text_align: TextAlign,

    /// The number of lines to display before truncating the text
    pub line_clamp: Option<usize>,

    /// Extra space after each typographic character unit — CSS
    /// `letter-spacing`. Already resolved to pixels: `em`-relative tracking is
    /// a function of the font size, which the caller has and this does not.
    pub letter_spacing: Pixels,

    /// Extra space after each word separator — CSS `word-spacing`.
    pub word_spacing: Pixels,

    /// vue-native fork: CSS `overflow-wrap`. Initial `normal`, as in CSS.
    pub overflow_wrap: OverflowWrap,

    /// vue-native fork: CSS `word-break`.
    pub word_break: WordBreak,

    /// vue-native fork: CSS `hyphens`.
    pub hyphens: Hyphens,

    /// vue-native fork: CSS `text-shadow`, first on top.
    pub text_shadow: Vec<TextShadow>,

    /// vue-native fork: CSS `tab-size`.
    pub tab_size: TabSize,

    /// vue-native fork: CSS `font-smoothing`.
    pub font_smoothing: FontSmoothing,

    /// vue-native fork: CSS `font-dilation`.
    pub text_contrast: TextContrast,

    /// vue-native fork: inside a `will-change: transform` box, whose text moves as a layer.
    pub will_change_transform: bool,

    /// vue-native fork: CSS `line-metrics`.
    pub line_metrics: LineMetrics,

    /// vue-native fork: CSS `line-leading`.
    pub line_leading: LineLeading,

    /// vue-native fork: CSS `font-size-adjust`.
    pub font_size_adjust: FontSizeAdjust,

    /// vue-native fork: `line_height` was CSS `normal`, resolved by [`crate::Window::text_style`].
    pub line_height_was_normal: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle {
            color: black(),
            vn_text_paint: None,
            // todo(linux) make this configurable or choose better default
            font_family: ".SystemUIFont".into(),
            font_features: FontFeatures::default(),
            font_fallbacks: None,
            font_size: rems(1.).into(),
            line_height: phi(),
            font_weight: FontWeight::default(),
            font_style: FontStyle::default(),
            font_width: FontWidth::default(),
            font_oblique_angle: ObliqueAngle::default(),
            font_variations: FontVariations::default(),
            font_language: FontLanguage::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
            white_space: WhiteSpace::Normal,
            text_overflow: None,
            vn_balance: false,
            vn_break_spaces: false,
            vn_text_indent: px(0.).into(),
            vn_caret_color: None,
            text_align: TextAlign::default(),
            line_clamp: None,
            letter_spacing: px(0.),
            word_spacing: px(0.),
            overflow_wrap: OverflowWrap::default(),
            word_break: WordBreak::default(),
            hyphens: Hyphens::default(),
            text_shadow: Vec::new(),
            tab_size: TabSize::INITIAL,
            font_smoothing: FontSmoothing::Auto,
            text_contrast: TextContrast::Auto,
            will_change_transform: false,
            line_metrics: LineMetrics::Auto,
            line_leading: LineLeading::Split,
            font_size_adjust: FontSizeAdjust::None,
            line_height_was_normal: false,
        }
    }
}

impl TextStyle {
    /// vue-native fork: the line-breaking rules of this style.
    pub fn wrap(&self) -> TextWrap {
        TextWrap {
            justify: self.text_align == TextAlign::Justify,
            balance: self.vn_balance,
            break_spaces: self.vn_break_spaces,
            indent: px(0.),
            overflow_wrap: self.overflow_wrap,
            word_break: self.word_break,
            hyphens: self.hyphens,
            tab_size: self.tab_size,
            line_box: self.line_box(),
            font_size_adjust: None,
        }
    }

    /// vue-native fork: how this style builds a line's box.
    pub fn line_box(&self) -> LineBoxRules {
        LineBoxRules {
            metrics: self.line_metrics,
            leading: self.line_leading,
            normal: None,
        }
    }

    /// Create a new text style with the given highlighting applied.
    pub fn highlight(mut self, style: impl Into<HighlightStyle>) -> Self {
        let style = style.into();
        if let Some(weight) = style.font_weight {
            self.font_weight = weight;
        }
        if let Some(style) = style.font_style {
            self.font_style = style;
        }

        if let Some(color) = style.color {
            self.color = self.color.blend(color);
        }

        if let Some(factor) = style.fade_out {
            self.color.fade_out(factor);
        }

        if let Some(background_color) = style.background_color {
            self.background_color = Some(background_color);
        }

        if let Some(underline) = style.underline {
            self.underline = Some(underline);
        }

        if let Some(strikethrough) = style.strikethrough {
            self.strikethrough = Some(strikethrough);
        }

        self
    }

    /// Get the font configured for this text style.
    pub fn font(&self) -> Font {
        Font {
            family: self.font_family.clone(),
            features: self.font_features.clone(),
            fallbacks: self.font_fallbacks.clone(),
            weight: self.font_weight,
            style: self.font_style,
            width: self.font_width,
            oblique_angle: self.font_oblique_angle,
            variations: self.font_variations.clone(),
            language: self.font_language,
        }
    }

    /// Returns the rounded line height in pixels.
    pub fn line_height_in_pixels(&self, rem_size: Pixels) -> Pixels {
        self.line_height.to_pixels(self.font_size, rem_size).round()
    }

    /// Convert this text style into a [`TextRun`], for the given length of the text.
    pub fn to_run(&self, len: usize) -> TextRun {
        TextRun {
            len,
            font: Font {
                family: self.font_family.clone(),
                features: self.font_features.clone(),
                fallbacks: self.font_fallbacks.clone(),
                weight: self.font_weight,
                style: self.font_style,
                width: self.font_width,
                oblique_angle: self.font_oblique_angle,
                variations: self.font_variations.clone(),
                language: self.font_language,
            },
            color: self.color,
            background_color: self.background_color,
            underline: self.underline,
            strikethrough: self.strikethrough,
            tracking: self.letter_spacing,
            word_spacing: self.word_spacing,
            text_shadow: self.text_shadow.clone(),
            font_size: None,
            inline_box: None,
        }
    }
}

/// A highlight style to apply, similar to a `TextStyle` except
/// for a single font, uniformly sized and spaced text.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct HighlightStyle {
    /// The color of the text
    pub color: Option<Hsla>,

    /// The font weight, e.g. bold
    pub font_weight: Option<FontWeight>,

    /// The font style, e.g. italic
    pub font_style: Option<FontStyle>,

    /// The background color of the text
    pub background_color: Option<Hsla>,

    /// The underline style of the text
    pub underline: Option<UnderlineStyle>,

    /// The underline style of the text
    pub strikethrough: Option<StrikethroughStyle>,

    /// Similar to the CSS `opacity` property, this will cause the text to be less vibrant.
    pub fade_out: Option<f32>,
}

impl Eq for HighlightStyle {}

impl Hash for HighlightStyle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.color.hash(state);
        self.font_weight.hash(state);
        self.font_style.hash(state);
        self.background_color.hash(state);
        self.underline.hash(state);
        self.strikethrough.hash(state);
        state.write_u32(u32::from_be_bytes(
            self.fade_out.map(|f| f.to_be_bytes()).unwrap_or_default(),
        ));
    }
}

/// The one colour that best stands in for a background — the fill itself when
/// it is solid, and a gradient's first live stop otherwise. Used for the
/// transparent border that keeps a fill's antialiased corner from seaming.
fn representative_color(background: &Background) -> Hsla {
    match background.tag {
        BackgroundTag::Solid | BackgroundTag::PatternSlash | BackgroundTag::Checkerboard => {
            background.solid
        }
        BackgroundTag::LinearGradient
        | BackgroundTag::RadialGradient
        | BackgroundTag::ConicGradient
        | BackgroundTag::MeshGradient => background
            .live_stops()
            .first()
            .map(|stop| stop.color)
            .unwrap_or_default(),
    }
}

/// vue-native fork: paints the decoration of an inline box line by line: `rows` are the border boxes
/// of its fragments. `paint` gets the box the decoration covers, under a mask that leaves the line's
/// slice of it; with `clone` (`box-decoration-break: clone`) every fragment is a box of its own.
pub fn vn_for_fragments(
    rows: &[Bounds<Pixels>],
    clone: bool,
    window: &mut Window,
    mut paint: impl FnMut(Bounds<Pixels>, &mut Window),
) {
    // What a shadow paints outside the box.
    const OUTSIDE: Pixels = px(1e4);
    let total = rows
        .iter()
        .fold(px(0.), |sum, fragment| sum + fragment.size.width);
    let mut offset = px(0.);
    for (i, slice) in rows.iter().enumerate() {
        // What is left of a box before or after a block, where the block is all there is.
        if slice.size == Size::default() {
            continue;
        }
        let mut fragment = *slice;
        let clip = if clone {
            None
        } else {
            let left = if i == 0 { OUTSIDE } else { px(0.) };
            let right = if i + 1 == rows.len() { OUTSIDE } else { px(0.) };
            fragment.origin.x -= offset;
            fragment.size.width = total;
            offset += slice.size.width;
            Some(ContentMask::rect(Bounds::from_corners(
                slice.origin - point(left, OUTSIDE),
                slice.bottom_right() + point(right, OUTSIDE),
            )))
        };
        window.with_content_mask(clip, |window| paint(fragment, window));
    }
}

impl Style {
    /// [`Style::vn_contain_size`]: the inline (horizontal) axis.
    pub const CONTAIN_INLINE_SIZE: u8 = 1;
    /// [`Style::vn_contain_size`]: the block (vertical) axis.
    pub const CONTAIN_BLOCK_SIZE: u8 = 2;

    /// Returns true if the style is visible and the background is opaque.
    pub fn has_opaque_background(&self) -> bool {
        self.background
            .as_ref()
            .is_some_and(|fill| fill.color().is_some_and(|color| !color.is_transparent()))
    }

    /// Get the text style in this element style.
    pub fn text_style(&self) -> Option<&TextStyleRefinement> {
        if self.text.is_some() {
            Some(&self.text)
        } else {
            None
        }
    }

    /// Text refinements with the background positioning box resolved for paint.
    /// Layout uses `text_style` because this scope must not change glyph shaping.
    pub fn text_style_for_bounds(
        &self,
        bounds: Bounds<Pixels>,
        window: &Window,
    ) -> Option<TextStyleRefinement> {
        let mut text = self.text.clone();
        if let Some(fill) = &self.vn_text_fill {
            let mut fill = fill.clone();
            self.vn_place_text_fill(&mut fill, bounds, window);
            text.vn_text_paint = Some(window.vn_text_paint(fill, bounds));
        }
        text.is_some().then_some(text)
    }

    /// Positions the images of `fill`, which come after its color, in their `background-origin`.
    fn vn_place_text_fill(&self, fill: &mut VnTextFill, bounds: Bounds<Pixels>, window: &Window) {
        let count = fill.backgrounds.len();
        let first = count.saturating_sub(self.vn_background_origins.len());
        for (i, background) in fill.backgrounds.iter_mut().enumerate() {
            let area = self.vn_background_area(i.saturating_sub(first), bounds, window);
            if area == bounds || background.as_solid().is_some() {
                continue;
            }
            let offset = area.origin - bounds.origin;
            *background = if area.is_empty() {
                Hsla::transparent_black().into()
            } else {
                background.positioned_in(
                    [offset.x.0, offset.y.0],
                    [area.size.width.0, area.size.height.0],
                )
            };
        }
    }

    /// vue-native fork: the corner radii this style paints on a box of `size`,
    /// percentages, the overlap rule and all. See [`vn_resolve_corner_radii`].
    pub fn corner_radii_for(&self, size: Size<Pixels>, rem_size: Pixels) -> Corners<Pixels> {
        vn_resolve_corner_radii(&self.corner_radii, &self.vn_corner_radii, size, rem_size)
    }

    /// Get the content mask for this element style, based on the given bounds.
    /// If the element does not hide its overflow, this will return `None`.
    pub fn overflow_mask(
        &self,
        bounds: Bounds<Pixels>,
        rem_size: Pixels,
    ) -> Option<ContentMask<Pixels>> {
        match self.overflow {
            Point {
                x: Overflow::Visible,
                y: Overflow::Visible,
            } => None,
            _ => {
                let mut min = bounds.origin;
                let mut max = bounds.bottom_right();
                let border_box = bounds;

                // vue-native fork: side by side, since each side can have its
                // own colour (`vn_border_colors`). Only the shared colour was
                // asked, so a box whose borders were all coloured per side
                // clipped to its border box and its content painted over them.
                let painted = self
                    .vn_resolved_border_colors()
                    .map(|color| !color.is_transparent());
                if painted.left {
                    min.x += self.border_widths.left.to_pixels(rem_size);
                }
                if painted.right {
                    max.x -= self.border_widths.right.to_pixels(rem_size);
                }
                if painted.top {
                    min.y += self.border_widths.top.to_pixels(rem_size);
                }
                if painted.bottom {
                    max.y -= self.border_widths.bottom.to_pixels(rem_size);
                }

                let bounds = match (
                    self.overflow.x == Overflow::Visible,
                    self.overflow.y == Overflow::Visible,
                ) {
                    // x and y both visible
                    (true, true) => return None,
                    // x visible, y hidden
                    (true, false) => Bounds::from_corners(
                        point(min.x, bounds.origin.y),
                        point(max.x, bounds.bottom_right().y),
                    ),
                    // x hidden, y visible
                    (false, true) => Bounds::from_corners(
                        point(bounds.origin.x, min.y),
                        point(bounds.bottom_right().x, max.y),
                    ),
                    // both hidden
                    (false, false) => Bounds::from_corners(min, max),
                };

                // vue-native fork: CSS clips overflow to the padding box's
                // ROUNDED shape, whose radii are the border radii less the
                // border widths. Each corner takes the larger of its two
                // borders off, a circle inside the elliptical corner CSS draws
                // for unequal ones. The insets are read off the mask's own
                // bounds, so a border the mask does not inset (a transparent
                // one, above) takes nothing off.
                let insets = Edges {
                    top: bounds.top() - border_box.top(),
                    right: border_box.right() - bounds.right(),
                    bottom: border_box.bottom() - bounds.bottom(),
                    left: bounds.left() - border_box.left(),
                };
                let outer = self.corner_radii_for(border_box.size, rem_size);
                let inner = |radius: Pixels, a: Pixels, b: Pixels| (radius - a.max(b)).max(px(0.));
                let corner_radii = Corners {
                    top_left: inner(outer.top_left, insets.top, insets.left),
                    top_right: inner(outer.top_right, insets.top, insets.right),
                    bottom_right: inner(outer.bottom_right, insets.bottom, insets.right),
                    bottom_left: inner(outer.bottom_left, insets.bottom, insets.left),
                }
                .clamp_radii_for_quad_size(bounds.size);

                Some(self.vn_shaped_mask(border_box, bounds, corner_radii, rem_size))
            }
        }
    }

    /// vue-native fork: the content mask for `rect` inside the border box `border_box`, whose
    /// round corners are `round_radii`. A corner with a CSS `corner-shape` is the inner edge of
    /// a border as wide as `rect`'s inset from the border box there (css-borders-4 §3.9.4).
    fn vn_shaped_mask(
        &self,
        border_box: Bounds<Pixels>,
        rect: Bounds<Pixels>,
        round_radii: Corners<Pixels>,
        rem_size: Pixels,
    ) -> ContentMask<Pixels> {
        let shapes = &self.vn_corner_shapes;
        if *shapes == Corners::default() {
            return ContentMask {
                bounds: rect,
                corner_radii: round_radii,
                corner_shapes: CornerShapes::default(),
            };
        }
        let outer = self.corner_radii_for(border_box.size, rem_size);
        let pick = |round: Pixels, outer: Pixels, shape: CornerShape| {
            if shape.is_round() { round } else { outer }
        };
        let corner_radii = Corners {
            top_left: pick(round_radii.top_left, outer.top_left, shapes.top_left),
            top_right: pick(round_radii.top_right, outer.top_right, shapes.top_right),
            bottom_right: pick(
                round_radii.bottom_right,
                outer.bottom_right,
                shapes.bottom_right,
            ),
            bottom_left: pick(
                round_radii.bottom_left,
                outer.bottom_left,
                shapes.bottom_left,
            ),
        };
        let inset = |a: Pixels, b: Pixels| f32::from(a - b).max(0.);
        let (left, top) = (
            inset(rect.left(), border_box.left()),
            inset(rect.top(), border_box.top()),
        );
        let (right, bottom) = (
            inset(border_box.right(), rect.right()),
            inset(border_box.bottom(), rect.bottom()),
        );
        let insets = Corners {
            top_left: (left, top),
            top_right: (right, top),
            bottom_right: (right, bottom),
            bottom_left: (left, bottom),
        };
        ContentMask {
            bounds: rect,
            corner_radii,
            corner_shapes: CornerShapes::new(shapes).with_insets(insets),
        }
    }

    /// vue-native fork: the mask `clip-path` cuts this element's painting and
    /// hit test to ([`Style::vn_clip_path`]), for the border box `bounds`, in
    /// the element's own frame. `None` without a clip.
    ///
    /// A shape that is no rounded rectangle ([`Style::vn_clip_outline`])
    /// gives the rectangle around its outline here, which culls and cuts the
    /// isolated layer the outline is then composited through.
    pub fn vn_clip_mask(
        &self,
        bounds: Bounds<Pixels>,
        rem_size: Pixels,
    ) -> Option<ContentMask<Pixels>> {
        let clip = &self.vn_clip_path;
        let reference = match clip {
            VnClipPath::None => return None,
            VnClipPath::Polygon { .. } | VnClipPath::Path { .. } => {
                let outline = self.vn_clip_outline(bounds, rem_size)?;
                let rect = outline.control_bounds().unwrap_or(Bounds {
                    origin: bounds.origin,
                    size: Size::default(),
                });
                return Some(ContentMask::rect(rect));
            }
            VnClipPath::Box(reference)
            | VnClipPath::Inset { reference, .. }
            | VnClipPath::Ellipse { reference, .. } => *reference,
        };
        let (rect, rounded) = self.vn_clip_box(reference, bounds, rem_size);
        let (w, h) = (rect.size.width, rect.size.height);
        let resolve = |length: &DefiniteLength, base: Pixels| {
            length.to_pixels(AbsoluteLength::Pixels(base), rem_size)
        };
        Some(match clip {
            VnClipPath::None | VnClipPath::Polygon { .. } | VnClipPath::Path { .. } => return None,
            VnClipPath::Box(VnClipBox::Margin) => ContentMask {
                bounds: rect,
                corner_radii: rounded,
                ..Default::default()
            },
            VnClipPath::Box(_) => self.vn_shaped_mask(bounds, rect, rounded, rem_size),
            VnClipPath::Inset { insets, radii, .. } => {
                // Chromium's `BasicShapeInset::GetPath`: the insets come off
                // the reference box, an empty side stays empty, and the radii
                // resolve against the reference box and are then scaled down
                // to fit the inset rectangle (css-backgrounds-3 §5.5).
                let [top, right, bottom, left] = insets;
                let (top, right) = (resolve(top, h), resolve(right, w));
                let (bottom, left) = (resolve(bottom, h), resolve(left, w));
                let shape = Bounds {
                    origin: point(rect.left() + left, rect.top() + top),
                    size: size(
                        (w - left - right).max(px(0.)),
                        (h - top - bottom).max(px(0.)),
                    ),
                };
                let pairs = radii.map(|r| {
                    let x = f32::from(resolve(&r.x, w)).max(0.);
                    let y = f32::from(resolve(&r.y, h)).max(0.);
                    (x, y)
                });
                let [tl, tr, br, bl] = pairs;
                let (sw, sh) = (f32::from(shape.size.width), f32::from(shape.size.height));
                let ratio =
                    |side: f32, a: f32, b: f32| if a + b > side { side / (a + b) } else { 1. };
                let factor = ratio(sw, tl.0, tr.0)
                    .min(ratio(sw, bl.0, br.0))
                    .min(ratio(sh, tl.1, bl.1))
                    .min(ratio(sh, tr.1, br.1));
                let circle = |(x, y): (f32, f32)| px(x.min(y) * factor);
                let corner_radii = Corners {
                    top_left: circle(tl),
                    top_right: circle(tr),
                    bottom_right: circle(br),
                    bottom_left: circle(bl),
                }
                .clamp_radii_for_quad_size(shape.size);
                ContentMask {
                    bounds: shape,
                    corner_radii,
                    ..Default::default()
                }
            }
            VnClipPath::Ellipse {
                center,
                radius,
                circle,
                ..
            } => {
                let (c, rx, ry) = vn_clip_ellipse(rect, center, radius, *circle, rem_size);
                let shape = Bounds {
                    origin: point(c.x - rx, c.y - ry),
                    size: size(rx * 2., ry * 2.),
                };
                // A circle is the rounded mask; an ellipse is its box here,
                // and its outline in an isolated layer.
                let corner_radii = if rx == ry {
                    Corners::all(rx)
                } else {
                    Corners::default()
                };
                ContentMask {
                    bounds: shape,
                    corner_radii,
                    ..Default::default()
                }
            }
        })
    }

    /// vue-native fork: the outline of a `clip-path` that is no rounded
    /// rectangle (`polygon()`, `path()`, an ellipse whose radii differ), laid
    /// against its reference box for the border box `bounds`, in the
    /// element's own frame. `None` for no clip and for a shape
    /// [`Style::vn_clip_mask`] carries alone. The element paints into an
    /// isolated layer composited through it ([`Window::vn_with_clip_shape`]).
    pub fn vn_clip_outline(
        &self,
        bounds: Bounds<Pixels>,
        rem_size: Pixels,
    ) -> Option<VnClipOutline> {
        let resolve = |length: &DefiniteLength, base: Pixels| {
            f32::from(length.to_pixels(AbsoluteLength::Pixels(base), rem_size))
        };
        match &self.vn_clip_path {
            VnClipPath::Polygon {
                reference,
                fill_rule,
                points,
            } => {
                let (rect, _) = self.vn_clip_box(*reference, bounds, rem_size);
                let (x0, y0) = (f32::from(rect.left()), f32::from(rect.top()));
                let (w, h) = (rect.size.width, rect.size.height);
                let mut verbs = Vec::with_capacity(points.len() + 1);
                for (i, [x, y]) in points.iter().enumerate() {
                    let p = [x0 + resolve(x, w), y0 + resolve(y, h)];
                    verbs.push(if i == 0 {
                        VnPathVerb::MoveTo(p)
                    } else {
                        VnPathVerb::LineTo(p)
                    });
                }
                if !verbs.is_empty() {
                    verbs.push(VnPathVerb::Close);
                }
                Some(VnClipOutline {
                    fill_rule: *fill_rule,
                    verbs,
                })
            }
            VnClipPath::Path {
                reference,
                fill_rule,
                verbs,
            } => {
                let (rect, _) = self.vn_clip_box(*reference, bounds, rem_size);
                let (x0, y0) = (f32::from(rect.left()), f32::from(rect.top()));
                let at = |p: [f32; 2]| [p[0] + x0, p[1] + y0];
                let verbs = verbs
                    .iter()
                    .map(|v| match *v {
                        VnPathVerb::MoveTo(p) => VnPathVerb::MoveTo(at(p)),
                        VnPathVerb::LineTo(p) => VnPathVerb::LineTo(at(p)),
                        VnPathVerb::QuadTo(c, p) => VnPathVerb::QuadTo(at(c), at(p)),
                        VnPathVerb::CubicTo(c1, c2, p) => {
                            VnPathVerb::CubicTo(at(c1), at(c2), at(p))
                        }
                        VnPathVerb::Close => VnPathVerb::Close,
                    })
                    .collect();
                Some(VnClipOutline {
                    fill_rule: *fill_rule,
                    verbs,
                })
            }
            VnClipPath::Ellipse {
                reference,
                center,
                radius,
                circle,
            } => {
                let (rect, _) = self.vn_clip_box(*reference, bounds, rem_size);
                let (c, rx, ry) = vn_clip_ellipse(rect, center, radius, *circle, rem_size);
                if rx == ry {
                    return None;
                }
                // Four cubics, one per quadrant, k = 4/3 (sqrt(2) - 1).
                let (cx, cy, rx, ry) =
                    (f32::from(c.x), f32::from(c.y), f32::from(rx), f32::from(ry));
                let (kx, ky) = (0.552_284_8 * rx, 0.552_284_8 * ry);
                use VnPathVerb::*;
                Some(VnClipOutline {
                    fill_rule: VnFillRule::NonZero,
                    verbs: vec![
                        MoveTo([cx + rx, cy]),
                        CubicTo([cx + rx, cy + ky], [cx + kx, cy + ry], [cx, cy + ry]),
                        CubicTo([cx - kx, cy + ry], [cx - rx, cy + ky], [cx - rx, cy]),
                        CubicTo([cx - rx, cy - ky], [cx - kx, cy - ry], [cx, cy - ry]),
                        CubicTo([cx + kx, cy - ry], [cx + rx, cy - ky], [cx + rx, cy]),
                        Close,
                    ],
                })
            }
            VnClipPath::None | VnClipPath::Box(_) | VnClipPath::Inset { .. } => None,
        }
    }

    /// Background painting area for a color or image layer.
    pub fn background_clip(
        &self,
        index: usize,
        bounds: Bounds<Pixels>,
        window: &Window,
    ) -> Option<ContentMask<Pixels>> {
        let clip = *self.vn_background_clips.get(index)?;
        if clip == VnClipBox::Border {
            return None;
        }
        let (inner, corner_radii) = self.vn_clip_box(clip, bounds, window.rem_size());
        Some(ContentMask {
            bounds: window.vn_mask_on_pixels(self.vn_snap_box(clip, bounds, inner, window)),
            corner_radii,
            corner_shapes: CornerShapes::new(&self.vn_corner_shapes),
        })
    }

    /// The `background-origin` box of image layer `index`, which sizes and positions it.
    pub fn vn_background_area(
        &self,
        index: usize,
        bounds: Bounds<Pixels>,
        window: &Window,
    ) -> Bounds<Pixels> {
        let origin = self.vn_background_origins.get(index).copied();
        let origin = origin.unwrap_or(VnClipBox::Padding);
        let borders = &self.border_widths;
        let bare = [borders.top, borders.right, borders.bottom, borders.left]
            .iter()
            .all(|width| *width == AbsoluteLength::default());
        if origin == VnClipBox::Border || (origin == VnClipBox::Padding && bare) {
            return bounds;
        }
        let (inner, _) = self.vn_clip_box(origin, bounds, window.rem_size());
        self.vn_snap_box(origin, bounds, inner, window)
    }

    /// `inner`, the `reference` box inside `bounds`, on whole device pixels: the padding box is
    /// what the painted border leaves.
    fn vn_snap_box(
        &self,
        reference: VnClipBox,
        bounds: Bounds<Pixels>,
        inner: Bounds<Pixels>,
        window: &Window,
    ) -> Bounds<Pixels> {
        let borders = (reference == VnClipBox::Padding)
            .then(|| self.border_widths.to_pixels(window.rem_size()));
        window.vn_snap_inside(bounds, inner, borders)
    }

    /// Border, padding and content rectangles with their inner corner radii.
    pub fn vn_mask_boxes(&self, bounds: Bounds<Pixels>, rem: Pixels) -> VnMaskBoxes {
        [VnClipBox::Border, VnClipBox::Padding, VnClipBox::Content]
            .map(|b| self.vn_clip_box(b, bounds, rem))
    }

    /// vue-native fork: a `clip-path` reference box and its rounded corners,
    /// for the border box `bounds`. Inside the border box a corner loses the
    /// larger of its two insets, as `overflow_mask` rounds the padding box;
    /// the margin box's grows by the larger margin, where it is rounded at
    /// all. A percentage padding or margin resolves against the element's own
    /// width, not its containing block's.
    fn vn_clip_box(
        &self,
        reference: VnClipBox,
        bounds: Bounds<Pixels>,
        rem_size: Pixels,
    ) -> (Bounds<Pixels>, Corners<Pixels>) {
        let outer = self.corner_radii_for(bounds.size, rem_size);
        let width = AbsoluteLength::Pixels(bounds.size.width);
        let edges = match reference {
            VnClipBox::Border => return (bounds, outer),
            VnClipBox::Margin => {
                let margin = |l: &Length| match l {
                    Length::Definite(l) => -l.to_pixels(width, rem_size),
                    Length::Auto | Length::VnCalcSize(_) => px(0.),
                };
                Edges {
                    top: margin(&self.margin.top),
                    right: margin(&self.margin.right),
                    bottom: margin(&self.margin.bottom),
                    left: margin(&self.margin.left),
                }
            }
            VnClipBox::Padding | VnClipBox::Content => {
                let border = self.border_widths.to_pixels(rem_size);
                if reference == VnClipBox::Padding {
                    border
                } else {
                    let padding = self.padding.to_pixels(size(width, width), rem_size);
                    Edges {
                        top: border.top + padding.top,
                        right: border.right + padding.right,
                        bottom: border.bottom + padding.bottom,
                        left: border.left + padding.left,
                    }
                }
            }
        };
        let rect = Bounds::from_corners(
            point(bounds.left() + edges.left, bounds.top() + edges.top),
            point(
                (bounds.right() - edges.right).max(bounds.left() + edges.left),
                (bounds.bottom() - edges.bottom).max(bounds.top() + edges.top),
            ),
        );
        // A negative inset is an outset (the margin box).
        let corner = |radius: Pixels, a: Pixels, b: Pixels| {
            if a < px(0.) || b < px(0.) {
                if radius > px(0.) {
                    radius - a.min(b)
                } else {
                    px(0.)
                }
            } else {
                (radius - a.max(b)).max(px(0.))
            }
        };
        let corner_radii = Corners {
            top_left: corner(outer.top_left, edges.top, edges.left),
            top_right: corner(outer.top_right, edges.top, edges.right),
            bottom_right: corner(outer.bottom_right, edges.bottom, edges.right),
            bottom_left: corner(outer.bottom_left, edges.bottom, edges.left),
        }
        .clamp_radii_for_quad_size(rect.size);
        (rect, corner_radii)
    }

    /// Resolves `transform-box` for an element with a CSS layout box.
    pub fn transform_reference_box(&self, bounds: Bounds<Pixels>, rem: Pixels) -> Bounds<Pixels> {
        match self.vn_transform_box {
            VnTransformBox::Content | VnTransformBox::Fill => {
                self.vn_clip_box(VnClipBox::Content, bounds, rem).0
            }
            _ => bounds,
        }
    }

    /// The computed `transform-origin`, relative to the reference box.
    pub fn transform_origin(&self) -> (TransformLength, TransformLength) {
        self.vn_transform_origin
            .or(self.vn_transform.map(|t| t.origin))
            .unwrap_or(TransformSpec::CENTRE_ORIGIN)
    }

    /// The device-space matrix this style's CSS `transform` produces for an
    /// element laid out at `bounds`, or the identity when there is none.
    ///
    /// Shared by paint (which pushes it onto the primitives) and prepaint
    /// (which records it on the hitbox), so the picture and the hit test can
    /// never disagree about where the element is.
    pub fn transform_matrix(
        &self,
        bounds: Bounds<Pixels>,
        scale_factor: f32,
    ) -> TransformationMatrix {
        self.transform_matrix_with_rem(bounds, scale_factor, px(16.))
    }

    pub(crate) fn transform_matrix_with_rem(
        &self,
        bounds: Bounds<Pixels>,
        scale_factor: f32,
        rem: Pixels,
    ) -> TransformationMatrix {
        let bounds = self.transform_reference_box(bounds, rem);
        let origin = self.transform_origin();
        let scale = self.vn_scale.flatten().map(|scale| TransformSpec {
            scale,
            ..TransformSpec::IDENTITY
        });
        [self.vn_translate, self.vn_rotate, scale, self.vn_transform]
            .into_iter()
            .flatten()
            .filter(|transform| !transform.is_identity())
            .fold(TransformationMatrix::unit(), |matrix, mut transform| {
                transform.origin = origin;
                matrix.compose(transform.to_matrix(bounds, scale_factor))
            })
    }

    /// Paints the background of an element styled with this style.
    pub fn paint(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        self.vn_paint_grouped(bounds, None, window, cx, continuation)
    }

    /// vue-native fork: [`Self::paint`], with `group` (the element's `opacity`,
    /// [`Self::vn_opacity_group`]) applied to what the element and its subtree
    /// paint as one group rather than to each primitive. The element's own
    /// backdrop and the shadows under it fade outside the group, which would
    /// otherwise hide the backdrop from them.
    pub fn vn_paint_grouped(
        &self,
        bounds: Bounds<Pixels>,
        group: Option<f32>,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        self.vn_paint_inline(bounds, group, None, window, cx, continuation)
    }

    pub(crate) fn vn_paint_inline(
        &self,
        bounds: Bounds<Pixels>,
        group: Option<f32>,
        inline: Option<(SmallVec<[Bounds<Pixels>; 1]>, bool)>,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        // CSS `transform` applies to this element's whole painted output AND
        // to its subtree, so it is pushed around everything below — including
        // `continuation`, which is where the children paint. Layout has already
        // happened at this point and is deliberately not consulted again: a
        // transform never moves a box, only its picture.
        //
        // vue-native fork: `clip-path` cuts everything below too, in the
        // element's transformed frame (`Style::vn_clip_mask`).
        //
        // A shape that is no rounded rectangle paints into an isolated layer
        // composited through it (`Window::vn_with_clip_shape`), inside its
        // box's mask.
        // A captured element paints untransformed; its transform travels with
        // the capture (`Window::vn_with_capture`).
        let transformation = if self.vn_capture.is_some() {
            TransformationMatrix::unit()
        } else {
            self.transform_matrix_with_rem(bounds, window.scale_factor(), window.rem_size())
        };
        let clip = self.vn_clip_mask(bounds, window.rem_size());
        let outline = self.vn_clip_outline(bounds, window.rem_size());
        let element = window.vn_take_effect_element();
        let paint = |window: &mut Window| {
            window.with_content_mask(clip, |window| {
                window.vn_with_clip_shape(outline.as_ref(), |window| {
                    if let Some(tint) = self.vn_mask_tint()
                        && let Some(paint) =
                            self.vn_mask.as_ref().and_then(|mask| mask.paint.clone())
                    {
                        return window.with_element_opacity(group, |window| {
                            if !tint.is_transparent() {
                                window.with_element_opacity(Some(tint.a), |window| {
                                    paint(
                                        self.vn_mask_boxes(bounds, window.rem_size()),
                                        Some(Hsla { a: 1., ..tint }),
                                        window,
                                        cx,
                                    )
                                });
                            }
                            continuation(window, cx)
                        });
                    }
                    window.vn_with_mask(self, bounds, cx, |window, cx| {
                        let rows = inline
                            .filter(|(fragments, _)| fragments.len() != 1)
                            .map(|(fragments, clone)| (fragments.into_vec(), clone));
                        let Some(filters) = self.vn_filter_layers(element, window) else {
                            return self.paint_isolated(
                                bounds,
                                group,
                                rows,
                                element,
                                false,
                                window,
                                cx,
                                continuation,
                            );
                        };
                        self.paint_outside_filters(bounds, group, &rows, element, window, cx);
                        let crate::VnFilterLayers {
                            outer,
                            shadow,
                            inner,
                        } = *filters;
                        // The shadow fades with the element, so the group is around both.
                        let opened = (group.filter(|_| shadow.is_some()))
                            .map(|opacity| window.vn_push_group_opacity(opacity, element));
                        let group = group.filter(|_| shadow.is_none());
                        window.vn_with_color_filter(outer, |window| {
                            if self.vn_filter.is_empty() {
                                self.paint_backdrop_in_matrix(bounds, group, &rows, window);
                            }
                            if let Some(shadow) = shadow {
                                self.paint_filter_shadow(bounds, &rows, shadow, window);
                            }
                            window.vn_with_color_filter(inner, |window| {
                                self.paint_isolated(
                                    bounds,
                                    group,
                                    rows,
                                    element,
                                    true,
                                    window,
                                    cx,
                                    continuation,
                                )
                            })
                        });
                        if let Some(opened) = opened {
                            window.vn_pop_group_opacity(opened);
                        }
                    })
                })
            })
        };
        window.vn_with_light_limit(self.vn_light_limit, |window| {
            if !transformation.is_unit() {
                return window.with_element_transform(transformation, paint);
            }
            paint(window)
        })
    }

    /// Drops what CSS does not apply to an inline box: overflow and transforms. Its size is not read.
    pub(crate) fn vn_clear_for_inline_box(&mut self) {
        self.overflow = Point::default();
        self.vn_transform = None;
        self.vn_translate = None;
        self.vn_rotate = None;
        self.vn_scale = None;
    }

    /// The element inside its filters. `backdrop_painted` when they left its backdrop outside.
    #[allow(clippy::too_many_arguments)]
    fn paint_isolated(
        &self,
        bounds: Bounds<Pixels>,
        group: Option<f32>,
        rows: Option<(Vec<Bounds<Pixels>>, bool)>,
        element: u64,
        backdrop_painted: bool,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        window.vn_with_isolation(self.vn_isolate, |window| {
            let Some((rows, clone)) = rows else {
                return self.paint_shaded(
                    bounds,
                    group,
                    element,
                    backdrop_painted,
                    window,
                    cx,
                    continuation,
                );
            };
            let opened = group.map(|opacity| window.vn_push_group_opacity(opacity, element));
            // An outline is no part of the sliced decoration: it closes round every line.
            let sliced = (!clone && self.vn_outline.is_some()).then(|| {
                let mut style = self.clone();
                style.vn_outline = None;
                style
            });
            let style = sliced.as_ref().unwrap_or(self);
            vn_for_fragments(&rows, clone, window, |fragment, window| {
                style.paint_shaded(
                    fragment,
                    None,
                    element,
                    backdrop_painted,
                    window,
                    cx,
                    |_, _| {},
                )
            });
            if sliced.is_some() {
                for fragment in rows.iter().filter(|row| row.size != Size::default()) {
                    let radii = self.corner_radii_for(fragment.size, window.rem_size());
                    self.paint_outline(*fragment, radii, window);
                }
            }
            continuation(window, cx);
            if let Some(opened) = opened {
                window.vn_pop_group_opacity(opened);
            }
        })
    }

    /// The element's backdrop is the page's, which a filter around the element would hide from
    /// it, so it paints under the filter's layers. The functions of `vn_filter` join those of the
    /// backdrop; what a colour matrix covers goes inside it ([`Self::paint_backdrop_in_matrix`]).
    fn paint_outside_filters(
        &self,
        bounds: Bounds<Pixels>,
        group: Option<f32>,
        rows: &Option<(Vec<Bounds<Pixels>>, bool)>,
        element: u64,
        window: &mut Window,
        cx: &mut App,
    ) {
        let effects = self.vn_effects(cx);
        if !self.vn_reads_backdrop(&effects) {
            return;
        }
        window.with_element_opacity(group, |window| {
            self.for_boxes(bounds, rows, window, |bounds, window| {
                let radii = self.corner_radii_for(bounds.size, window.rem_size());
                if !self.vn_filter.is_empty() {
                    self.paint_backdrop_filter(bounds, radii, false, window);
                }
                self.paint_effects(bounds, radii, window, cx, &effects, element, true);
            });
        });
    }

    /// The backdrop in the layer of `vn_color_matrix`, under all else there: a matrix may change
    /// alpha and add constants, so it applies to the element and its backdrop as one picture.
    fn paint_backdrop_in_matrix(
        &self,
        bounds: Bounds<Pixels>,
        group: Option<f32>,
        rows: &Option<(Vec<Bounds<Pixels>>, bool)>,
        window: &mut Window,
    ) {
        if !self.has_backdrop_filter() {
            return;
        }
        window.with_element_opacity(group, |window| {
            self.for_boxes(bounds, rows, window, |bounds, window| {
                let radii = self.corner_radii_for(bounds.size, window.rem_size());
                self.paint_backdrop_filter(bounds, radii, true, window);
            });
        });
    }

    /// A `drop-shadow()` that other functions of the list precede: it is cast by what they give,
    /// so they do not change its colour.
    fn paint_filter_shadow(
        &self,
        bounds: Bounds<Pixels>,
        rows: &Option<(Vec<Bounds<Pixels>>, bool)>,
        shadow: crate::VnDropShadow,
        window: &mut Window,
    ) {
        let shadow = [BoxShadow {
            color: (shadow.color.or(self.text.color)).unwrap_or_else(|| window.text_style().color),
            current_weight: 0.,
            offset: shadow.offset,
            blur_radius: shadow.blur,
            spread_radius: px(0.),
            inset: false,
        }];
        self.for_boxes(bounds, rows, window, |bounds, window| {
            let radii = self.corner_radii_for(bounds.size, window.rem_size());
            window.vn_paint_drop_shadows(
                bounds,
                radii,
                self.vn_corner_shapes,
                &shadow,
                None,
                false,
            );
        });
    }

    fn for_boxes(
        &self,
        bounds: Bounds<Pixels>,
        rows: &Option<(Vec<Bounds<Pixels>>, bool)>,
        window: &mut Window,
        mut paint: impl FnMut(Bounds<Pixels>, &mut Window),
    ) {
        match rows {
            Some((rows, clone)) => vn_for_fragments(rows, *clone, window, paint),
            None => paint(bounds, window),
        }
    }

    /// The colour a [`VnMask::tint_leaf`] mask paints in, when nothing but a
    /// solid background shows under it.
    fn vn_mask_tint(&self) -> Option<Hsla> {
        let mask = self.vn_mask.as_ref()?;
        if !mask.tint_leaf
            || mask.luminance
            || self.vn_color_matrix.is_some()
            || self
                .vn_filter
                .iter()
                .chain(&self.vn_box_filter)
                .any(|function| !function.is_identity())
            || !self.background_layers.is_empty()
            || !self.box_shadow.is_empty()
            || self.is_border_visible()
            || self.has_backdrop_filter()
            || self.vn_effect.is_some()
            || self.vn_effect_fade.is_some()
            || self.vn_mask_ring
            || self
                .vn_outline
                .is_some_and(|o| o.width > px(0.) && !o.color.is_transparent())
        {
            return None;
        }
        match self.background.as_ref().and_then(Fill::color) {
            None => Some(Hsla::transparent_black()),
            Some(background) => background.as_solid(),
        }
    }

    /// The `--shading` effects this style paints, the outgoing one of a
    /// cross-fade first, each with its share of the element's opacity.
    fn vn_effects(&self, cx: &App) -> [Option<(EffectSpec, f32)>; 2] {
        // An effect whose output moves with `time` (an animated grain) keeps
        // asking for the next frame. That is decorative motion, so it honours
        // `App::reduce_motion` here — clearing the flag stops the repaint
        // request, which freezes the effect on its current frame rather than
        // removing it. Same behaviour vn-css's animator gives transitions.
        let reduce_motion = cx.reduce_motion();
        let layer = |mut spec: EffectSpec, weight: f32| {
            (spec.is_some() && !self.vn_mask_ring && weight > 0.).then(|| {
                spec.quality = self.vn_effect_quality;
                spec.animated &= !reduce_motion;
                if reduce_motion {
                    spec.clock_mask = 0;
                }
                (spec, weight)
            })
        };
        let progress = self
            .vn_effect_fade
            .as_ref()
            .map_or(1., |fade| fade.progress.clamp(0., 1.));
        [
            self.vn_effect_fade
                .clone()
                .and_then(|fade| layer(fade.from, 1. - progress)),
            self.vn_effect
                .clone()
                .and_then(|spec| layer(spec, progress)),
        ]
    }

    /// An effect that reads the element's content (`[SkContent]`) takes
    /// everything the element paints, its subtree included, into a group it
    /// composites in its place; the element's own backdrop filter and
    /// backdrop effects read the page, so they paint before it.
    #[allow(clippy::too_many_arguments)]
    fn paint_shaded(
        &self,
        bounds: Bounds<Pixels>,
        group: Option<f32>,
        element: u64,
        backdrop_painted: bool,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        let effects = self.vn_effects(cx);
        let content = effects
            .iter()
            .flatten()
            .any(|(spec, _)| spec.flags & crate::EFFECT_FLAG_NEEDS_CONTENT != 0);
        if !content {
            return self.paint_untransformed(
                bounds,
                window,
                cx,
                continuation,
                &effects,
                element,
                backdrop_painted,
                group,
            );
        }
        let corner_radii = self.corner_radii_for(bounds.size, window.rem_size());
        if !backdrop_painted {
            self.paint_backdrop(bounds, corner_radii, window, cx, &effects, element);
        }
        let shaded: Vec<_> = effects
            .iter()
            .flatten()
            .map(|(spec, weight)| {
                let textures = crate::resolve_effect_textures(spec, window, cx);
                (spec.clone(), *weight, textures)
            })
            .collect();
        let shapes = self.vn_corner_shapes;
        window.vn_with_effect_content(
            bounds,
            corner_radii,
            shapes,
            &shaded,
            element,
            cx,
            |window, cx| {
                self.paint_untransformed(
                    bounds,
                    window,
                    cx,
                    continuation,
                    &effects,
                    element,
                    true,
                    None,
                )
            },
        )
    }

    /// Whether an effect of this style reads the element's content, whose
    /// deferred descendants then paint into it ([`Window::vn_with_defer_scope`]).
    pub fn vn_reads_content(&self) -> bool {
        [
            self.vn_effect.as_ref(),
            self.vn_effect_fade.as_ref().map(|fade| &fade.from),
        ]
        .into_iter()
        .flatten()
        .any(|spec| spec.is_some() && spec.flags & crate::EFFECT_FLAG_NEEDS_CONTENT != 0)
    }

    fn has_backdrop_filter(&self) -> bool {
        self.vn_backdrop_filter
            .iter()
            .any(|function| !function.is_identity())
    }

    /// The isolated layers the element's `filter` paints it through. `element` tells them from
    /// those of others.
    pub(crate) fn vn_filter_layers(
        &self,
        element: u64,
        window: &Window,
    ) -> Option<Box<crate::VnFilterLayers>> {
        if !self.vn_filter.is_empty() {
            let light = window.vn_filter_light();
            let casts = self.vn_casts_filter_shadow();
            return crate::VnFilterLayers::new(&self.vn_filter, element, casts, light)
                .map(Box::new);
        }
        self.vn_color_matrix.map(|matrix| {
            Box::new(crate::VnFilterLayers {
                outer: Some(Arc::new(matrix.into())),
                shadow: None,
                inner: None,
            })
        })
    }

    /// The layer of `vn_box_filter`, one of its own for each part of the box.
    fn vn_box_filter_layer(&self, window: &Window) -> Option<Arc<crate::VnColorFilter>> {
        if self.vn_box_filter.is_empty() {
            return None;
        }
        crate::VnFilterLayers::new(&self.vn_box_filter, 0, false, window.vn_filter_light())?.outer
    }

    /// Whether a `drop-shadow()` is painted. Gpui casts the shadow of the border box, which is the
    /// element's only when the box is opaque and whole.
    fn vn_casts_filter_shadow(&self) -> bool {
        (self.vn_filter.iter())
            .any(|function| matches!(function, crate::VnFilterFunction::DropShadow(_)))
            && !self.vn_mask_ring
            && (self.background.as_ref())
                .and_then(|fill| fill.color()?.as_solid())
                .is_some_and(|color| color.a >= 0.99)
    }

    fn vn_reads_backdrop(&self, effects: &[Option<(EffectSpec, f32)>; 2]) -> bool {
        (self.has_backdrop_filter() && !self.vn_mask_ring)
            || effects.iter().flatten().any(|(spec, _)| {
                spec.flags & (crate::EFFECT_FLAG_NEEDS_BACKDROP | crate::EFFECT_FLAG_NEEDS_CONTENT)
                    == crate::EFFECT_FLAG_NEEDS_BACKDROP
            })
    }

    /// vue-native fork: the `opacity` to apply to the element as a group
    /// ([`Self::vn_paint_grouped`]): when it paints more than one primitive that
    /// may overlap, so a child does not show its element through it, as CSS
    /// requires. A content effect or a mask already composites its element as a group.
    /// The group opens inside the element's colour matrix, in prepaint as in paint,
    /// so a deferred descendant reopens the two in the same order.
    pub fn vn_opacity_group(&self, has_children: bool) -> Option<f32> {
        self.opacity.filter(|&opacity| {
            opacity > 0.
                && opacity < 1.
                && !self.vn_reads_content()
                && self.vn_mask.is_none()
                && (has_children
                    || !self.box_shadow.is_empty()
                    || self.vn_casts_filter_shadow()
                    || self.vn_paints_overlapping_quads())
        })
    }

    /// Whether the element's own background colour, background layers and
    /// border paint more than one quad over the same pixels.
    fn vn_paints_overlapping_quads(&self) -> bool {
        let color = self
            .background
            .as_ref()
            .and_then(Fill::color)
            .is_some_and(|color| !color.is_transparent());
        let layers = self
            .background_layers
            .iter()
            .filter(|layer| !layer.is_transparent())
            .count();
        usize::from(color) + layers + usize::from(self.is_border_visible()) > 1
    }

    /// CSS paints the filtered backdrop underneath the element's own
    /// background, so the blur goes in between the drop shadows and the
    /// background quad. The tint stays transparent — `background-color` is
    /// the quad below.
    ///
    /// A BACKDROP effect (`frost`) replaces the pixels behind the element and
    /// so paints exactly where `backdrop-filter` does. It also *has* to: it
    /// draws with blending disabled and owns every pixel of its quad, so
    /// painting it later would erase the background quad.
    fn paint_backdrop(
        &self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        window: &mut Window,
        cx: &mut App,
        effects: &[Option<(EffectSpec, f32)>; 2],
        element: u64,
    ) {
        self.paint_backdrop_filter(bounds, corner_radii, false, window);
        self.paint_effects(bounds, corner_radii, window, cx, effects, element, true);
    }

    fn paint_backdrop_filter(
        &self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        behind_group: bool,
        window: &mut Window,
    ) {
        if !self.has_backdrop_filter() || self.vn_mask_ring {
            return;
        }
        let joined;
        let own = if self.vn_box_filter.is_empty() {
            &self.vn_filter
        } else {
            joined = [self.vn_box_filter.as_slice(), &self.vn_filter].concat();
            &joined
        };
        window.vn_paint_backdrop_filter(
            bounds,
            corner_radii,
            self.vn_corner_shapes,
            &crate::VnBackdropFilter {
                behind_group,
                ..crate::VnBackdropFilter::new(&self.vn_backdrop_filter, own)
            },
            Hsla::transparent_black(),
        );
    }

    /// The effects of one kind that do not read the element's content: the
    /// backdrop ones, or the source-over ones (`noise`, `glow`), which paint
    /// over the background but under the content — the only slot where film
    /// grain is visible on an opaque panel and where a glow's inner rim
    /// survives.
    #[allow(clippy::too_many_arguments)]
    fn paint_effects(
        &self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        window: &mut Window,
        cx: &mut App,
        effects: &[Option<(EffectSpec, f32)>; 2],
        element: u64,
        backdrop: bool,
    ) {
        for (spec, weight) in effects.iter().flatten() {
            if spec.flags & crate::EFFECT_FLAG_NEEDS_CONTENT == 0
                && (spec.flags & crate::EFFECT_FLAG_NEEDS_BACKDROP != 0) == backdrop
            {
                window.with_element_opacity((*weight < 1.).then_some(*weight), |window| {
                    window.vn_paint_textured_effect(
                        bounds,
                        corner_radii,
                        self.vn_corner_shapes,
                        spec.clone(),
                        element,
                        cx,
                    )
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_untransformed(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
        effects: &[Option<(EffectSpec, f32)>; 2],
        element: u64,
        backdrop_painted: bool,
        group: Option<f32>,
    ) {
        #[cfg(debug_assertions)]
        if self.debug_below {
            cx.set_global(DebugBelow)
        }

        #[cfg(debug_assertions)]
        if self.debug || cx.has_global::<DebugBelow>() {
            window.paint_quad(crate::outline(bounds, crate::red(), BorderStyle::default()));
        }

        let rem_size = window.rem_size();
        let corner_radii = self.corner_radii_for(bounds.size, rem_size);

        // vue-native fork: `vn_mask_ring` paints the background only in the
        // padding and border area. These are the border widths of the quads
        // that do it: the border plus the padding. A percentage padding
        // resolves against this box's width (see the field's doc).
        let ring_widths = self.vn_mask_ring.then(|| {
            let border = self.border_widths.to_pixels(rem_size);
            let width = AbsoluteLength::Pixels(bounds.size.width);
            let padding = self.padding.to_pixels(size(width, width), rem_size);
            Edges {
                top: border.top + padding.top,
                right: border.right + padding.right,
                bottom: border.bottom + padding.bottom,
                left: border.left + padding.left,
            }
        });
        let ring = ring_widths.is_some();

        let backdrop = !backdrop_painted && self.vn_reads_backdrop(effects);
        let mut opened = group
            .filter(|_| !backdrop)
            .map(|opacity| window.vn_push_group_opacity(opacity, element));
        let box_filter = self.vn_box_filter_layer(window);
        window.with_element_opacity(group.filter(|_| backdrop), |window| {
            if !ring {
                let filtered = window.vn_push_color_filter(box_filter.clone());
                window.vn_paint_drop_shadows(
                    bounds,
                    corner_radii,
                    self.vn_corner_shapes,
                    &self.box_shadow,
                    self.text.color,
                    self.vn_shadow_under_box,
                );
                window.vn_pop_color_filter(filtered);
            }

            if !backdrop_painted {
                self.paint_backdrop(bounds, corner_radii, window, cx, effects, element);
            }
        });
        if backdrop && let Some(opacity) = group {
            opened = Some(window.vn_push_group_opacity(opacity, element));
        }
        let filtered = window.vn_push_color_filter(box_filter.clone());
        // The background quads: the whole box, or only the ring.
        let fill = |background: Background| match ring_widths {
            Some(widths) => (background.ring(), widths),
            None => (background, Edges::default()),
        };

        let background_color = self.background.as_ref().and_then(Fill::color);
        if background_color.is_some_and(|color| !color.is_transparent()) {
            let color = background_color.unwrap_or_default();
            let mut border_color = representative_color(&color);
            border_color.a = 0.;
            let (color, widths) = fill(color);
            window.with_content_mask(self.background_clip(0, bounds, window), |window| {
                window.paint_quad(
                    quad(
                        bounds,
                        corner_radii,
                        color,
                        widths,
                        border_color,
                        self.border_style,
                    )
                    .corner_shapes(self.vn_corner_shapes),
                )
            });
        }

        // The `background-image` stack, bottom layer first, each one its own
        // quad over the colour below it. The AA-matching transparent border
        // trick above is deliberately NOT repeated per layer: it exists to stop
        // the bottom fill's antialiased corner showing a seam against the
        // border, and a second quad carrying it would double-blend that seam.
        for (i, layer) in self.background_layers.iter().enumerate() {
            if layer.is_transparent() {
                continue;
            }
            let area = self.vn_background_area(i, bounds, window);
            if area != bounds && area.is_empty() {
                continue;
            }
            let mut border_color = representative_color(layer);
            border_color.a = 0.;
            let mesh = self.vn_background_meshes.of(layer);
            let (layer, widths) = fill(*layer);
            window.with_content_mask(self.background_clip(i + 1, bounds, window), |window| {
                let quad = quad(
                    bounds,
                    corner_radii,
                    layer,
                    widths,
                    border_color,
                    self.border_style,
                )
                .corner_shapes(self.vn_corner_shapes);
                match mesh {
                    Some(mesh) => window.vn_paint_mesh(quad, area, mesh),
                    None => window.vn_paint_quad_in(quad, area),
                }
            });
        }

        if !ring {
            window.vn_paint_inset_shadows(
                bounds,
                corner_radii,
                self.vn_corner_shapes,
                &self.box_shadow,
                self.text.color,
            );
        }

        self.paint_effects(bounds, corner_radii, window, cx, effects, element, false);
        window.vn_pop_color_filter(filtered);

        continuation(window, cx);

        let filtered = window.vn_push_color_filter(box_filter);
        if self.is_border_visible() {
            let border_widths = self.border_widths.to_pixels(rem_size);
            let colors = self.vn_resolved_border_colors();
            let style = BorderStyle::sides(
                self.vn_border_styles
                    .map(|s| s.map_or(self.border_style, BorderStyle::from)),
            );
            // In a kept picture a square box needs no clip for its sides of no width; on the page
            // that would sharpen edges between two pixels.
            let square = window.vn_is_recording() && corner_radii == Corners::default();
            let mut shown = [
                (colors.top, border_widths.top),
                (colors.right, border_widths.right),
                (colors.bottom, border_widths.bottom),
                (colors.left, border_widths.left),
            ]
            .into_iter()
            .filter(|(_, width)| !square || *width > px(0.))
            .map(|(color, _)| color);
            let first = shown.next().unwrap_or_default();
            if shown.all(|color| color == first) {
                window.paint_quad(
                    quad(
                        bounds,
                        corner_radii,
                        Hsla::transparent_black(),
                        border_widths,
                        first,
                        style,
                    )
                    .corner_shapes(self.vn_corner_shapes),
                );
            } else {
                // Reuse the rounded/dashed border shader, partitioned along
                // the joins between outer and inner corners. Rectangular
                // strips would give rounded corners the wrong side colour.
                let clips = Self::vn_border_side_clips(bounds, border_widths);
                for (points, (color, width)) in clips.into_iter().zip([
                    (colors.top, border_widths.top),
                    (colors.right, border_widths.right),
                    (colors.bottom, border_widths.bottom),
                    (colors.left, border_widths.left),
                ]) {
                    if width <= px(0.) || color.is_transparent() || points.len() < 3 {
                        continue;
                    }
                    let mut verbs: Vec<_> = points
                        .into_iter()
                        .enumerate()
                        .map(|(index, point)| {
                            if index == 0 {
                                VnPathVerb::MoveTo(point)
                            } else {
                                VnPathVerb::LineTo(point)
                            }
                        })
                        .collect();
                    verbs.push(VnPathVerb::Close);
                    let outline = VnClipOutline {
                        fill_rule: VnFillRule::NonZero,
                        verbs,
                    };
                    window.vn_with_clip_shape(Some(&outline), |window| {
                        window.paint_quad(
                            quad(
                                bounds,
                                corner_radii,
                                Hsla::transparent_black(),
                                border_widths,
                                color,
                                style,
                            )
                            .corner_shapes(self.vn_corner_shapes),
                        );
                    });
                }
            }
        }

        if !ring {
            self.paint_outline(bounds, corner_radii, window);
        }
        window.vn_pop_color_filter(filtered);

        if let Some(opened) = opened {
            window.vn_pop_group_opacity(opened);
        }

        #[cfg(debug_assertions)]
        if self.debug_below {
            cx.remove_global::<DebugBelow>();
        }
    }

    /// `outline` LAST, and at dilated bounds: CSS paints it outside the
    /// border box, over everything, and it takes no layout space — so it is
    /// one extra border-only quad rather than anything the box itself knows
    /// about. `dilate` by (offset + width) puts the ring's INNER edge at
    /// `offset` from the border box and its outer edge `width` beyond that,
    /// which is what `outline-offset` means.
    ///
    /// The corner radius grows with the dilation, so the ring stays
    /// concentric with a rounded box — the same rule Chromium applies.
    fn paint_outline(
        &self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        window: &mut Window,
    ) {
        let Some(outline) = self
            .vn_outline
            .filter(|o| o.width > px(0.) && !o.color.is_transparent())
        else {
            return;
        };
        let grow = outline.offset + outline.width;
        // Per corner: a square corner stays square (CSS does not round an
        // outline the box did not round), a rounded one grows with the ring.
        let radii = corner_radii.map(|r| {
            if r.0 <= 0.0 {
                px(0.)
            } else {
                px((r.0 + grow.0).max(0.0))
            }
        });
        window.paint_quad(
            quad(
                outline.bounds(bounds),
                radii,
                Hsla::transparent_black(),
                Edges::all(outline.width),
                outline.color,
                outline.style,
            )
            .corner_shapes(self.vn_corner_shapes),
        );
    }

    fn vn_resolved_border_colors(&self) -> Edges<Hsla> {
        let shared = self.border_color.unwrap_or_default();
        self.vn_border_colors.map(|color| color.unwrap_or(shared))
    }

    fn vn_border_side_clips(bounds: Bounds<Pixels>, widths: Edges<Pixels>) -> [Vec<[f32; 2]>; 4] {
        let (left, top, right, bottom) = (
            f32::from(bounds.left()),
            f32::from(bounds.top()),
            f32::from(bounds.right()),
            f32::from(bounds.bottom()),
        );
        let widths = [widths.top, widths.right, widths.bottom, widths.left]
            .map(|width| f32::from(width).max(0.));
        let distances = [
            [0., 1., -top],
            [-1., 0., right],
            [0., -1., bottom],
            [1., 0., -left],
        ];
        std::array::from_fn(|side| {
            if widths[side] <= 0. {
                return Vec::new();
            }
            let mut polygon = vec![[left, top], [right, top], [right, bottom], [left, bottom]];
            // Partition the FULL quad by distance / border width. Stopping
            // at inner rectangular corners cuts holes out of rounded arcs.
            // These bisectors keep the CSS joins through the inner corners
            // while extending far enough to cover circles and large radii.
            for other in 0..4 {
                if other == side || widths[other] <= 0. {
                    continue;
                }
                let plane: [f32; 3] = std::array::from_fn(|index| {
                    distances[side][index] * widths[other] - distances[other][index] * widths[side]
                });
                let distance =
                    |point: [f32; 2]| plane[0] * point[0] + plane[1] * point[1] + plane[2];
                let Some(mut previous) = polygon.last().copied() else {
                    break;
                };
                let mut previous_distance = distance(previous);
                let mut clipped = Vec::with_capacity(polygon.len() + 1);
                for current in polygon {
                    let current_distance = distance(current);
                    if (previous_distance <= 0.) != (current_distance <= 0.) {
                        let fraction = previous_distance / (previous_distance - current_distance);
                        clipped.push([
                            previous[0] + fraction * (current[0] - previous[0]),
                            previous[1] + fraction * (current[1] - previous[1]),
                        ]);
                    }
                    if current_distance <= 0. {
                        clipped.push(current);
                    }
                    previous = current;
                    previous_distance = current_distance;
                }
                polygon = clipped;
            }
            polygon
        })
    }

    fn is_border_visible(&self) -> bool {
        self.vn_resolved_border_colors()
            .any(|color| !color.is_transparent())
            && self.border_widths.any(|length| !length.is_zero())
    }
}

impl Default for Style {
    fn default() -> Self {
        Style {
            display: Display::Block,
            visibility: Visibility::Visible,
            overflow: Point {
                x: Overflow::Visible,
                y: Overflow::Visible,
            },
            allow_concurrent_scroll: false,
            restrict_scroll_to_axis: false,
            scrollbar_width: AbsoluteLength::default(),
            position: Position::Relative,
            inset: Edges::auto(),
            margin: Edges::<Length>::zero(),
            padding: Edges::<DefiniteLength>::zero(),
            border_widths: Edges::<AbsoluteLength>::zero(),
            size: Size::auto(),
            min_size: Size::auto(),
            max_size: Size::auto(),
            aspect_ratio: None,
            gap: Size::default(),
            // Alignment
            align_items: None,
            align_self: None,
            vn_content_box: false,
            vn_align_self_auto: false,
            vn_justify_self_auto: false,
            align_content: None,
            justify_content: None,
            // Flexbox
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            vn_order: 0,
            vn_exact_size: None,
            vn_object_position: None,
            flex_basis: Length::Auto,
            background: None,
            background_layers: Vec::new(),
            vn_background_clips: Vec::new(),
            vn_background_origins: Vec::new(),
            vn_background_meshes: Default::default(),
            vn_mask_meshes: Default::default(),
            vn_outer_display: Default::default(),
            vn_inherit_border: Edges::default(),
            vn_inherit_background: false,
            vn_inherit_outline: false,
            border_color: None,
            vn_border_colors: Edges::default(),
            border_style: BorderStyle::default(),
            vn_border_styles: Edges::default(),
            corner_radii: Corners::default(),
            box_shadow: Default::default(),
            vn_shadow_under_box: false,
            vn_backdrop_filter: Vec::new(),
            vn_effect: None,
            vn_effect_quality: crate::EffectQuality::Auto,
            vn_effect_fade: None,
            vn_transform: None,
            vn_transform_box: VnTransformBox::View,
            vn_transform_origin: None,
            vn_translate: None,
            vn_rotate: None,
            vn_scale: None,
            vn_content_hidden: None,
            text: TextStyleRefinement::default(),
            mouse_cursor: None,
            opacity: None,
            grid_rows: None,
            grid_cols: None,
            grid_location: None,
            vn_grid_cols: None,
            vn_grid_rows: None,
            vn_grid_cols_auto: None,
            vn_grid_rows_auto: None,
            vn_grid_auto_cols: None,
            vn_grid_auto_rows: None,
            vn_grid_auto_flow: None,
            vn_grid_lanes_direction: None,
            vn_fit_tolerance: None,
            vn_justify_items: None,
            vn_justify_self: None,
            vn_outline: None,
            vn_mask_ring: false,
            vn_clip_path: VnClipPath::None,
            vn_color_matrix: None,
            vn_filter: Vec::new(),
            vn_box_filter: Vec::new(),
            vn_light_limit: None,
            vn_capture: None,
            vn_isolate: false,
            vn_contain_size: 0,
            vn_fixed: false,
            vn_fixed_block: VnFixedBlock::None,
            vn_text_fill: None,
            vn_mask: None,
            vn_corner_radii: Corners::default(),
            vn_corner_shapes: Corners::default(),

            #[cfg(debug_assertions)]
            debug: false,
            #[cfg(debug_assertions)]
            debug_below: false,
        }
    }
}

/// The edges decorated by an underline run.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum DecorationLines {
    /// Below the baseline.
    #[default]
    Under,
    /// Above the ascent.
    Over,
    /// Both edges.
    Both,
}

/// The properties that can be applied to an underline.
#[derive(Refineable, Copy, Clone, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct UnderlineStyle {
    /// The thickness of the underline.
    pub thickness: Pixels,

    /// The color of the underline.
    pub color: Option<Hsla>,

    /// The line pattern.
    #[serde(default)]
    pub style: crate::DecorationStyle,
    /// The decorated text edges.
    #[serde(default)]
    pub lines: DecorationLines,

    /// How far BELOW its default position the line sits — CSS
    /// `text-underline-offset`. Zero keeps the position the font's own metrics
    /// put it at, which is what every existing caller gets.
    pub offset: Pixels,
}

/// The properties that can be applied to a strikethrough.
#[derive(Refineable, Copy, Clone, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct StrikethroughStyle {
    /// The line pattern.
    #[serde(default)]
    pub style: crate::DecorationStyle,
    /// The thickness of the strikethrough.
    pub thickness: Pixels,

    /// The color of the strikethrough.
    pub color: Option<Hsla>,
}

/// The kinds of fill that can be applied to a shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum Fill {
    /// A solid color fill.
    Color(Background),
}

impl Fill {
    /// Unwrap this fill into a solid color, if it is one.
    ///
    /// If the fill is not a solid color, this method returns `None`.
    pub fn color(&self) -> Option<Background> {
        match self {
            Fill::Color(color) => Some(*color),
        }
    }
}

impl Default for Fill {
    fn default() -> Self {
        Self::Color(Background::default())
    }
}

impl From<Hsla> for Fill {
    fn from(color: Hsla) -> Self {
        Self::Color(color.into())
    }
}

impl From<Rgba> for Fill {
    fn from(color: Rgba) -> Self {
        Self::Color(color.into())
    }
}

impl From<Background> for Fill {
    fn from(background: Background) -> Self {
        Self::Color(background)
    }
}

impl From<TextStyle> for HighlightStyle {
    fn from(other: TextStyle) -> Self {
        Self::from(&other)
    }
}

impl From<&TextStyle> for HighlightStyle {
    fn from(other: &TextStyle) -> Self {
        Self {
            color: Some(other.color),
            font_weight: Some(other.font_weight),
            font_style: Some(other.font_style),
            background_color: other.background_color,
            underline: other.underline,
            strikethrough: other.strikethrough,
            fade_out: None,
        }
    }
}

impl HighlightStyle {
    /// Create a highlight style with just a color
    pub fn color(color: Hsla) -> Self {
        Self {
            color: Some(color),
            ..Default::default()
        }
    }
    /// Blend this highlight style with another.
    /// Non-continuous properties, like font_weight and font_style, are overwritten.
    #[must_use]
    pub fn highlight(self, other: HighlightStyle) -> Self {
        Self {
            color: other
                .color
                .map(|other_color| {
                    if let Some(color) = self.color {
                        color.blend(other_color)
                    } else {
                        other_color
                    }
                })
                .or(self.color),
            font_weight: other.font_weight.or(self.font_weight),
            font_style: other.font_style.or(self.font_style),
            background_color: other.background_color.or(self.background_color),
            underline: other.underline.or(self.underline),
            strikethrough: other.strikethrough.or(self.strikethrough),
            fade_out: other
                .fade_out
                .map(|source_fade| {
                    self.fade_out
                        .map(|dest_fade| (dest_fade * (1. + source_fade)).clamp(0., 1.))
                        .unwrap_or(source_fade)
                })
                .or(self.fade_out),
        }
    }
}

impl From<Hsla> for HighlightStyle {
    fn from(color: Hsla) -> Self {
        Self {
            color: Some(color),
            ..Default::default()
        }
    }
}

impl From<FontWeight> for HighlightStyle {
    fn from(font_weight: FontWeight) -> Self {
        Self {
            font_weight: Some(font_weight),
            ..Default::default()
        }
    }
}

impl From<FontStyle> for HighlightStyle {
    fn from(font_style: FontStyle) -> Self {
        Self {
            font_style: Some(font_style),
            ..Default::default()
        }
    }
}

impl From<Rgba> for HighlightStyle {
    fn from(color: Rgba) -> Self {
        Self {
            color: Some(color.into()),
            ..Default::default()
        }
    }
}

/// Combine and merge the highlights and ranges in the two iterators.
pub fn combine_highlights(
    a: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    b: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
) -> impl Iterator<Item = (Range<usize>, HighlightStyle)> {
    let mut endpoints = Vec::new();
    let mut highlights = Vec::new();
    for (range, highlight) in a.into_iter().chain(b) {
        if !range.is_empty() {
            let highlight_id = highlights.len();
            endpoints.push((range.start, highlight_id, true));
            endpoints.push((range.end, highlight_id, false));
            highlights.push(highlight);
        }
    }
    endpoints.sort_unstable_by_key(|(position, _, _)| *position);
    let mut endpoints = endpoints.into_iter().peekable();

    let mut active_styles = FxHashSet::default();
    let mut ix = 0;
    iter::from_fn(move || {
        while let Some((endpoint_ix, highlight_id, is_start)) = endpoints.peek() {
            let prev_index = mem::replace(&mut ix, *endpoint_ix);
            if ix > prev_index && !active_styles.is_empty() {
                let current_style = active_styles
                    .iter()
                    .fold(HighlightStyle::default(), |acc, highlight_id| {
                        acc.highlight(highlights[*highlight_id])
                    });
                return Some((prev_index..ix, current_style));
            }

            if *is_start {
                active_styles.insert(*highlight_id);
            } else {
                active_styles.remove(highlight_id);
            }
            endpoints.next();
        }
        None
    })
}

/// Used to control how child nodes are aligned.
/// For Flexbox it controls alignment in the cross axis
/// For Grid it controls alignment in the block axis
///
/// [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/align-items)
#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
// Copy of taffy::style type of the same name, to derive JsonSchema.
pub enum AlignItems {
    /// Items are packed toward the start of the axis
    Start,
    /// Items are packed toward the end of the axis
    End,
    /// Items are packed towards the flex-relative start of the axis.
    ///
    /// For flex containers with flex_direction RowReverse or ColumnReverse this is equivalent
    /// to End. In all other cases it is equivalent to Start.
    FlexStart,
    /// Items are packed towards the flex-relative end of the axis.
    ///
    /// For flex containers with flex_direction RowReverse or ColumnReverse this is equivalent
    /// to Start. In all other cases it is equivalent to End.
    FlexEnd,
    /// Items are packed along the center of the cross axis
    Center,
    /// Items are aligned such as their baselines align
    Baseline,
    /// Stretch to fill the container
    Stretch,
}
/// Used to control how child nodes are aligned.
/// Does not apply to Flexbox, and will be ignored if specified on a flex container
/// For Grid it controls alignment in the inline axis
///
/// [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/justify-items)
pub type JustifyItems = AlignItems;
/// Used to control how the specified nodes is aligned.
/// Overrides the parent Node's `AlignItems` property.
/// For Flexbox it controls alignment in the cross axis
/// For Grid it controls alignment in the block axis
///
/// [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/align-self)
pub type AlignSelf = AlignItems;
/// Used to control how the specified nodes is aligned.
/// Overrides the parent Node's `JustifyItems` property.
/// Does not apply to Flexbox, and will be ignored if specified on a flex child
/// For Grid it controls alignment in the inline axis
///
/// [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/justify-self)
pub type JustifySelf = AlignItems;

/// Sets the distribution of space between and around content items
/// For Flexbox it controls alignment in the cross axis
/// For Grid it controls alignment in the block axis
///
/// [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/align-content)
#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
// Copy of taffy::style type of the same name, to derive JsonSchema.
pub enum AlignContent {
    /// Items are packed toward the start of the axis
    Start,
    /// Items are packed toward the end of the axis
    End,
    /// Items are packed towards the flex-relative start of the axis.
    ///
    /// For flex containers with flex_direction RowReverse or ColumnReverse this is equivalent
    /// to End. In all other cases it is equivalent to Start.
    FlexStart,
    /// Items are packed towards the flex-relative end of the axis.
    ///
    /// For flex containers with flex_direction RowReverse or ColumnReverse this is equivalent
    /// to Start. In all other cases it is equivalent to End.
    FlexEnd,
    /// Items are centered around the middle of the axis
    Center,
    /// Items are stretched to fill the container
    Stretch,
    /// The first and last items are aligned flush with the edges of the container (no gap)
    /// The gap between items is distributed evenly.
    SpaceBetween,
    /// The gap between the first and last items is exactly THE SAME as the gap between items.
    /// The gaps are distributed evenly
    SpaceEvenly,
    /// The gap between the first and last items is exactly HALF the gap between items.
    /// The gaps are distributed evenly in proportion to these ratios.
    SpaceAround,
    /// vue-native fork: CSS `safe center`. Centred while the content fits, and
    /// packed toward the start when it would overflow. HTML lays a `<button>`'s
    /// content out this way.
    SafeCenter,
}

/// Sets the distribution of space between and around content items
/// For Flexbox it controls alignment in the main axis
/// For Grid it controls alignment in the inline axis
///
/// [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/justify-content)
pub type JustifyContent = AlignContent;

/// Sets the layout used for the children of this node
///
/// The default values depends on on which feature flags are enabled. The order of precedence is: Flex, Grid, Block, None.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
// Copy of taffy::style type of the same name, to derive JsonSchema.
pub enum Display {
    /// The children will follow the block layout algorithm
    Block,
    /// The children will follow the flexbox layout algorithm
    #[default]
    Flex,
    /// The children will follow the CSS Grid layout algorithm
    Grid,
    /// Size tracks on one axis and stack items in the shortest available lanes.
    GridLanes,
    /// vue-native fork: the lines of a [`crate::Paragraph`], or a text or an inline box in them.
    Inline,
    /// The children will not be laid out, and will follow absolute positioning
    None,
}

/// vue-native fork: the outer type of a CSS `display` value.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnOuterDisplay {
    /// The box starts a line of its own.
    #[default]
    Block,
    /// `inline-block`, `inline-flex` and the like: the box is in a line as a whole.
    Inline,
    /// `inline`: the content of the box is in the lines of its parent.
    InlineFlow,
}

/// Controls whether flex items are forced onto one line or can wrap onto multiple lines.
///
/// Defaults to [`FlexWrap::NoWrap`]
///
/// [Specification](https://www.w3.org/TR/css-flexbox-1/#flex-wrap-property)
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
// Copy of taffy::style type of the same name, to derive JsonSchema.
pub enum FlexWrap {
    /// Items will not wrap and stay on a single line
    #[default]
    NoWrap,
    /// Items will wrap according to this item's [`FlexDirection`]
    Wrap,
    /// Items will wrap in the opposite direction to this item's [`FlexDirection`]
    WrapReverse,
}

/// The direction of the flexbox layout main axis.
///
/// There are always two perpendicular layout axes: main (or primary) and cross (or secondary).
/// Adding items will cause them to be positioned adjacent to each other along the main axis.
/// By varying this value throughout your tree, you can create complex axis-aligned layouts.
///
/// Items are always aligned relative to the cross axis, and justified relative to the main axis.
///
/// The default behavior is [`FlexDirection::Row`].
///
/// [Specification](https://www.w3.org/TR/css-flexbox-1/#flex-direction-property)
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
// Copy of taffy::style type of the same name, to derive JsonSchema.
pub enum FlexDirection {
    /// Defines +x as the main axis
    ///
    /// Items will be added from left to right in a row.
    #[default]
    Row,
    /// Defines +y as the main axis
    ///
    /// Items will be added from top to bottom in a column.
    Column,
    /// Defines -x as the main axis
    ///
    /// Items will be added from right to left in a row.
    RowReverse,
    /// Defines -y as the main axis
    ///
    /// Items will be added from bottom to top in a column.
    ColumnReverse,
}

/// How children overflowing their container should affect layout
///
/// In CSS the primary effect of this property is to control whether contents of a parent container that overflow that container should
/// be displayed anyway, be clipped, or trigger the container to become a scroll container. However it also has secondary effects on layout,
/// the main ones being:
///
///   - The automatic minimum size Flexbox/CSS Grid items with non-`Visible` overflow is `0` rather than being content based
///   - `Overflow::Scroll` nodes have space in the layout reserved for a scrollbar (width controlled by the `scrollbar_width` property)
///
/// In Taffy, we only implement the layout related secondary effects as we are not concerned with drawing/painting. The amount of space reserved for
/// a scrollbar is controlled by the `scrollbar_width` property. If this is `0` then `Scroll` behaves identically to `Hidden`.
///
/// <https://developer.mozilla.org/en-US/docs/Web/CSS/overflow>
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
// Copy of taffy::style type of the same name, to derive JsonSchema.
pub enum Overflow {
    /// The automatic minimum size of this node as a flexbox/grid item should be based on the size of its content.
    /// Content that overflows this node *should* contribute to the scroll region of its parent.
    #[default]
    Visible,
    /// The automatic minimum size of this node as a flexbox/grid item should be based on the size of its content.
    /// Content that overflows this node should *not* contribute to the scroll region of its parent.
    Clip,
    /// The automatic minimum size of this node as a flexbox/grid item should be `0`.
    /// Content that overflows this node should *not* contribute to the scroll region of its parent.
    Hidden,
    /// The automatic minimum size of this node as a flexbox/grid item should be `0`. Additionally, space should be reserved
    /// for a scrollbar. The amount of space reserved is controlled by the `scrollbar_width` property.
    /// Content that overflows this node should *not* contribute to the scroll region of its parent.
    Scroll,
}

/// How an element contains `position: fixed` boxes ([`Style::vn_fixed_block`]).
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnFixedBlock {
    /// It does not.
    #[default]
    None,
    /// As the viewport does: they stay put when it scrolls, and it does not clip them.
    Viewport,
    /// As it contains `absolute` ones: they scroll with its content and are clipped with it.
    Box,
}

/// The positioning strategy for this item.
///
/// This controls both how the origin is determined for the [`Style::position`] field,
/// and whether or not the item will be controlled by flexbox's layout algorithm.
///
/// WARNING: this enum follows the behavior of [CSS's `position` property](https://developer.mozilla.org/en-US/docs/Web/CSS/position),
/// which can be unintuitive.
///
/// [`Position::Relative`] is the default value, in contrast to the default behavior in CSS.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
// Copy of taffy::style type of the same name, to derive JsonSchema.
pub enum Position {
    /// The offset is computed relative to the final position given by the layout algorithm.
    /// Offsets do not affect the position of any other items; they are effectively a correction factor applied at the end.
    #[default]
    Relative,
    /// The offset is computed relative to this item's closest positioned ancestor, if any.
    /// Otherwise, it is placed relative to the origin.
    /// No space is created for the item in the page layout, and its size will not be altered.
    ///
    /// WARNING: to opt-out of layouting entirely, you must use [`Display::None`] instead on your [`Style`] object.
    Absolute,
}

impl From<AlignItems> for taffy::style::AlignItems {
    fn from(value: AlignItems) -> Self {
        match value {
            AlignItems::Start => Self::START,
            AlignItems::End => Self::END,
            AlignItems::FlexStart => Self::FLEX_START,
            AlignItems::FlexEnd => Self::FLEX_END,
            AlignItems::Center => Self::CENTER,
            AlignItems::Baseline => Self::BASELINE,
            AlignItems::Stretch => Self::STRETCH,
        }
    }
}

impl From<AlignContent> for taffy::style::AlignContent {
    fn from(value: AlignContent) -> Self {
        match value {
            AlignContent::Start => Self::START,
            AlignContent::End => Self::END,
            AlignContent::FlexStart => Self::FLEX_START,
            AlignContent::FlexEnd => Self::FLEX_END,
            AlignContent::Center => Self::CENTER,
            AlignContent::Stretch => Self::STRETCH,
            AlignContent::SpaceBetween => Self::SPACE_BETWEEN,
            AlignContent::SpaceEvenly => Self::SPACE_EVENLY,
            AlignContent::SpaceAround => Self::SPACE_AROUND,
            AlignContent::SafeCenter => Self::SAFE_CENTER,
        }
    }
}

impl From<Display> for taffy::style::Display {
    fn from(value: Display) -> Self {
        match value {
            Display::Block => Self::Block,
            Display::Flex => Self::Flex,
            Display::Grid => Self::Grid,
            Display::GridLanes => Self::GridLanes,
            Display::Inline => Self::Inline,
            Display::None => Self::None,
        }
    }
}

impl From<FlexWrap> for taffy::style::FlexWrap {
    fn from(value: FlexWrap) -> Self {
        match value {
            FlexWrap::NoWrap => Self::NoWrap,
            FlexWrap::Wrap => Self::Wrap,
            FlexWrap::WrapReverse => Self::WrapReverse,
        }
    }
}

impl From<FlexDirection> for taffy::style::FlexDirection {
    fn from(value: FlexDirection) -> Self {
        match value {
            FlexDirection::Row => Self::Row,
            FlexDirection::Column => Self::Column,
            FlexDirection::RowReverse => Self::RowReverse,
            FlexDirection::ColumnReverse => Self::ColumnReverse,
        }
    }
}

impl From<Overflow> for taffy::style::Overflow {
    fn from(value: Overflow) -> Self {
        match value {
            Overflow::Visible => Self::Visible,
            Overflow::Clip => Self::Clip,
            Overflow::Hidden => Self::Hidden,
            Overflow::Scroll => Self::Scroll,
        }
    }
}

impl From<Position> for taffy::style::Position {
    fn from(value: Position) -> Self {
        match value {
            Position::Relative => Self::Relative,
            Position::Absolute => Self::Absolute,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{blue, green, px, red, yellow};

    use super::*;

    #[test]
    fn inset_outline_keeps_room_for_both_sides_on_each_axis() {
        let bounds = Bounds::new(crate::point(px(10.), px(10.)), size(px(40.), px(10.)));
        let mut outline = Outline {
            width: px(2.),
            offset: px(-4.),
            color: blue(),
            style: BorderStyle::Solid,
        };
        assert_eq!(outline.bounds(bounds), bounds.dilate(px(-2.)));
        outline.offset = px(-8.);
        let ring = outline.bounds(bounds);
        assert_eq!(ring.size, size(px(28.), px(4.)));
        assert_eq!(ring.center(), bounds.center());
        outline.offset = px(-100.);
        assert_eq!(outline.bounds(bounds).size, size(px(4.), px(4.)));
    }

    #[test]
    fn test_basic_highlight_style_combination() {
        let style_a = HighlightStyle::default();
        let style_b = HighlightStyle::default();
        let style_a = style_a.highlight(style_b);
        assert_eq!(
            style_a,
            HighlightStyle::default(),
            "Combining empty styles should not produce a non-empty style."
        );

        let style_b = HighlightStyle {
            color: Some(red()),
            strikethrough: Some(StrikethroughStyle {
                style: Default::default(),
                thickness: px(2.),
                color: Some(blue()),
            }),
            fade_out: Some(0.),
            font_style: Some(FontStyle::Italic),
            font_weight: Some(FontWeight(300.)),
            background_color: Some(yellow()),
            underline: Some(UnderlineStyle {
                thickness: px(2.),
                color: Some(red()),
                style: crate::DecorationStyle::Wavy,
                lines: Default::default(),
                offset: px(0.),
            }),
        };
        let expected_style = style_b;

        let style_a = style_a.highlight(style_b);
        assert_eq!(
            style_a, expected_style,
            "Blending an empty style with another style should return the other style"
        );

        let style_b = style_b.highlight(Default::default());
        assert_eq!(
            style_b, expected_style,
            "Blending a style with an empty style should not change the style."
        );

        let style_c = expected_style;

        let style_d = HighlightStyle {
            color: Some(blue().alpha(0.7)),
            strikethrough: Some(StrikethroughStyle {
                style: Default::default(),
                thickness: px(4.),
                color: Some(crate::red()),
            }),
            fade_out: Some(0.),
            font_style: Some(FontStyle::Oblique),
            font_weight: Some(FontWeight(800.)),
            background_color: Some(green()),
            underline: Some(UnderlineStyle {
                thickness: px(4.),
                color: None,
                style: crate::DecorationStyle::Solid,
                lines: Default::default(),
                offset: px(0.),
            }),
        };

        let expected_style = HighlightStyle {
            color: Some(red().blend(blue().alpha(0.7))),
            strikethrough: Some(StrikethroughStyle {
                style: Default::default(),
                thickness: px(4.),
                color: Some(red()),
            }),
            // TODO this does not seem right
            fade_out: Some(0.),
            font_style: Some(FontStyle::Oblique),
            font_weight: Some(FontWeight(800.)),
            background_color: Some(green()),
            underline: Some(UnderlineStyle {
                thickness: px(4.),
                color: None,
                style: crate::DecorationStyle::Solid,
                lines: Default::default(),
                offset: px(0.),
            }),
        };

        let style_c = style_c.highlight(style_d);
        assert_eq!(
            style_c, expected_style,
            "Blending styles should blend properties where possible and override all others"
        );
    }

    #[test]
    fn test_combine_highlights() {
        assert_eq!(
            combine_highlights(
                [
                    (0..5, green().into()),
                    (4..10, FontWeight::BOLD.into()),
                    (15..20, yellow().into()),
                ],
                [
                    (2..6, FontStyle::Italic.into()),
                    (1..3, blue().into()),
                    (21..23, red().into()),
                ]
            )
            .collect::<Vec<_>>(),
            [
                (
                    0..1,
                    HighlightStyle {
                        color: Some(green()),
                        ..Default::default()
                    }
                ),
                (
                    1..2,
                    HighlightStyle {
                        color: Some(blue()),
                        ..Default::default()
                    }
                ),
                (
                    2..3,
                    HighlightStyle {
                        color: Some(blue()),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    }
                ),
                (
                    3..4,
                    HighlightStyle {
                        color: Some(green()),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    }
                ),
                (
                    4..5,
                    HighlightStyle {
                        color: Some(green()),
                        font_weight: Some(FontWeight::BOLD),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    }
                ),
                (
                    5..6,
                    HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    }
                ),
                (
                    6..10,
                    HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    }
                ),
                (
                    15..20,
                    HighlightStyle {
                        color: Some(yellow()),
                        ..Default::default()
                    }
                ),
                (
                    21..23,
                    HighlightStyle {
                        color: Some(red()),
                        ..Default::default()
                    }
                )
            ]
        );
    }

    #[test]
    fn test_text_style_refinement() {
        let mut style = Style::default();
        style.refine(&StyleRefinement::default().text_size(px(20.0)));
        style.refine(&StyleRefinement::default().font_weight(FontWeight::SEMIBOLD));

        assert_eq!(
            Some(AbsoluteLength::from(px(20.0))),
            style.text_style().unwrap().font_size
        );

        assert_eq!(
            Some(FontWeight::SEMIBOLD),
            style.text_style().unwrap().font_weight
        );
    }
}

/// vue-native fork: `AlignContent::SafeCenter` reaches taffy as `safe center`.
/// A block container centres content that fits and starts content that
/// overflows.
#[cfg(test)]
mod vn_object_position_tests {
    use super::*;
    use crate::{px, size};

    #[test]
    fn the_position_places_the_fitted_image_in_the_free_space() {
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(100.), px(50.)));
        let square = size(DevicePixels(40), DevicePixels(40));
        let at = |fit: ObjectFit, x: (f32, f32), y: (f32, f32)| {
            let position = ObjectPosition {
                x_fraction: x.0,
                x_offset: px(x.1),
                y_fraction: y.0,
                y_offset: px(y.1),
            };
            let b = fit.get_bounds_at(bounds, square, position);
            (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            )
        };
        assert_eq!(
            at(ObjectFit::Contain, (0., 0.), (0., 0.)),
            (10., 20., 50., 50.)
        );
        assert_eq!(
            at(ObjectFit::Contain, (1., -5.), (0.5, 0.)),
            (55., 20., 50., 50.)
        );
        assert_eq!(
            at(ObjectFit::Cover, (0., 0.), (1., 0.)),
            (10., -30., 100., 100.)
        );
        assert_eq!(
            at(ObjectFit::None, (0.25, 0.), (0., 3.)),
            (25., 23., 40., 40.)
        );
        assert_eq!(
            at(ObjectFit::Fill, (0.5, 7.), (0.5, 0.)),
            (17., 20., 100., 50.)
        );
        let legacy = ObjectFit::None.get_bounds(bounds, square);
        assert_eq!(legacy.origin, bounds.origin);
    }
}

#[cfg(test)]
mod vn_safe_center_tests {
    use crate::{AlignContent, Context, TestAppContext, Window, div, prelude::*, px, size};

    struct Boxes;

    impl Render for Boxes {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let block = |name: &'static str, child_h: f32| {
                let mut d = div().w(px(100.)).h(px(100.));
                d.style().align_content = Some(AlignContent::SafeCenter);
                d.child(
                    div()
                        .debug_selector(move || name.into())
                        .w(px(10.))
                        .h(px(child_h)),
                )
            };
            div()
                .child(block("FITS", 20.))
                .child(block("OVERFLOWS", 200.))
        }
    }

    #[gpui::test]
    fn safe_center_centres_what_fits_and_starts_what_overflows(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(400.), px(600.)), |_, _| Boxes);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let at = |name: &str| {
                    window
                        .rendered_frame
                        .debug_bounds
                        .get(name)
                        .copied()
                        .unwrap()
                };
                assert_eq!(at("FITS").origin.y, px(40.), "(100 - 20) / 2");
                assert_eq!(
                    at("OVERFLOWS").origin.y,
                    px(100.),
                    "at the start of the second box"
                );
            })
            .unwrap();
    }
}

/// vue-native fork: `Style::vn_mask_ring`.
#[cfg(test)]
mod vn_mask_ring_tests {
    use crate::{
        BoxShadow, Context, Hsla, TestAppContext, Window, color::BG_RING, div, point, prelude::*,
        px, size,
    };

    struct Card {
        ring: bool,
    }

    impl Render for Card {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut d = div()
                .w(px(100.))
                .h(px(60.))
                .p(px(2.))
                .border_1()
                .border_color(Hsla::white())
                .bg(Hsla::red())
                .shadow(vec![BoxShadow {
                    current_weight: 0.,
                    color: Hsla::black(),
                    offset: point(px(0.), px(4.)),
                    blur_radius: px(8.),
                    spread_radius: px(0.),
                    inset: false,
                }]);
            d.style().vn_mask_ring = Some(self.ring);
            d
        }
    }

    /// The painted quads, and the frame's shadow count.
    fn paint(ring: bool, cx: &mut TestAppContext) -> (Vec<crate::Quad>, usize, f32) {
        let window = cx.open_window(size(px(300.), px(300.)), move |_, _| Card { ring });
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let shadows = window.rendered_frame.scene.shadows.len();
                (window.painted_quads(), shadows, window.scale_factor())
            })
            .unwrap()
    }

    #[gpui::test]
    fn a_ring_mask_paints_the_background_in_the_padding_and_border_only(cx: &mut TestAppContext) {
        let (quads, shadows, scale) = paint(false, cx);
        let background = quads
            .iter()
            .find(|q| q.background.as_solid() == Some(Hsla::red()));
        let background = background.expect("the background quad");
        assert_eq!(background.background.flags & BG_RING, 0);
        assert_eq!(
            background.border_widths.top.0, 0.0,
            "a plain background fills the box"
        );
        assert_eq!(shadows, 1);

        let (quads, shadows, _) = paint(true, cx);
        let background = quads
            .iter()
            .find(|q| q.background.flags & BG_RING != 0)
            .expect("the background quad, flagged");
        assert_eq!(background.background.as_solid(), Some(Hsla::red()));
        for width in [
            background.border_widths.top,
            background.border_widths.right,
            background.border_widths.bottom,
            background.border_widths.left,
        ] {
            assert_eq!(width.0, 3.0 * scale, "1px border + 2px padding");
        }
        // A plain border paints as four strips of its color, one border width deep.
        let strips: Vec<_> = quads
            .iter()
            .filter(|q| q.background.as_solid() == Some(Hsla::white()))
            .collect();
        assert_eq!(strips.len(), 4, "the border still paints");
        let top = strips
            .iter()
            .min_by(|a, b| {
                a.content_mask
                    .bounds
                    .origin
                    .y
                    .0
                    .total_cmp(&b.content_mask.bounds.origin.y.0)
            })
            .unwrap();
        assert_eq!(top.content_mask.bounds.size.height.0, 1.0 * scale);
        assert_eq!(shadows, 0, "the mask cuts the outer shadow");
    }
}

#[cfg(test)]
mod vn_gradient_scale_tests {
    use crate::{
        Background, Context, Hsla, TestAppContext, VnClipBox, Window, conic_gradient, div,
        linear_color_stop, linear_gradient_stops, prelude::*, px, radial_gradient,
    };

    /// Gradients with every length in pixels times `k`.
    fn layers(k: f32) -> Vec<Background> {
        let stops = |a, b| {
            [
                linear_color_stop(Hsla::black(), a),
                linear_color_stop(Hsla::white(), b),
            ]
        };
        let in_pixels = |background: Background| background.stop_in_pixels(0).stop_in_pixels(1);
        let stripes = |at| in_pixels(linear_gradient_stops(90., &stops(at * k, at * k)));
        let tiled = |background: Background, side| {
            let (full, start) = ((false, false), (0., 0.));
            background.tiled((side, side), full, start, full, (true, true))
        };
        let ramp = linear_gradient_stops(90., &stops(0.25, 0.75));
        vec![
            stripes(60.),
            tiled(stripes(10.), 20. * k),
            in_pixels(linear_gradient_stops(90., &stops(0., 10. * k))).repeating(true),
            ramp.stop_at_calc(1, 1., -20. * k),
            radial_gradient(&stops(0.25, 0.75))
                .at((10. * k, 12. * k), (true, true))
                .with_radii((8. * k, 6. * k), true),
            radial_gradient(&stops(0.25, 0.75))
                .at((0.25, 0.5), (false, false))
                .with_radii((0.5, 0.25), false),
            conic_gradient(45., &stops(0.25, 0.75)).at((10. * k, 12. * k), (true, true)),
            ramp.tiled(
                (20. * k, 0.5),
                (false, true),
                (30. * k, 0.25),
                (false, true),
                (true, true),
            ),
            ramp.tiled(
                (0.5, 20. * k),
                (true, false),
                (0.25, 30. * k),
                (true, false),
                (true, true),
            ),
        ]
    }

    struct Gradients;

    impl Render for Gradients {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut d = div().w(px(120.)).h(px(40.)).rounded(px(8.));
            d.style().background_layers = Some(layers(1.));
            d
        }
    }

    #[gpui::test]
    fn gradient_lengths_in_pixels_follow_the_display_scale(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Gradients);
        for scale in [1.5, 2.] {
            cx.simulate_window_scale_factor_change(window.into(), scale);
            cx.run_until_parked();
            let quads = window
                .update(cx, |_, window, _| window.painted_quads())
                .unwrap();
            let mut painted: Vec<_> = quads.iter().map(|q| q.background).collect();
            painted.dedup();
            assert_eq!(painted, layers(scale), "scale {scale}");
        }
    }

    struct Bordered(Vec<VnClipBox>);

    impl Render for Bordered {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut d = div().w(px(120.)).h(px(40.)).border_1().border_l_4().pt_2();
            d.style().background_layers = Some(vec![radial_gradient(&[
                linear_color_stop(Hsla::black(), 0.),
                linear_color_stop(Hsla::white(), 1.),
            ])]);
            d.style().vn_background_origins = Some(self.0.clone());
            d
        }
    }

    #[gpui::test]
    fn a_gradient_fills_its_origin_box_inside_the_painted_border(cx: &mut TestAppContext) {
        // Borders of 1.5px round down to one device pixel.
        for (origins, scale, tile) in [
            (vec![], 1., [115., 38., 4., 1.]),
            (vec![], 1.5, [173., 58., 6., 1.]),
            (vec![VnClipBox::Content], 1., [115., 30., 4., 9.]),
            (vec![VnClipBox::Border], 1.5, [0.; 4]),
        ] {
            let window = cx.add_window(|_, _| Bordered(origins.clone()));
            cx.simulate_window_scale_factor_change(window.into(), scale);
            cx.run_until_parked();
            let quads = window
                .update(cx, |_, window, _| window.painted_quads())
                .unwrap();
            let gradient = quads
                .iter()
                .find(|quad| quad.background.as_solid().is_none());
            let background = gradient.expect("the gradient").background;
            assert_eq!(background.tile, tile, "{origins:?} at {scale}");
        }
    }
}

/// vue-native fork: `overflow` under a `border-radius` clips to the rounded
/// padding box, and what is painted inside carries that mask.
#[cfg(test)]
mod vn_rounded_clip_tests {
    use crate::{
        Bounds, Context, Corners, DefiniteLength, Edges, Hsla, Overflow, Style, TestAppContext,
        VnCornerRadius, Window, div, point, prelude::*, px, size, vn_resolve_corner_radii,
        vn_take_ellipse_drawn_as_circle,
    };

    fn clipping(radius: f32, border: f32, border_color: Option<Hsla>) -> Style {
        Style {
            overflow: point(Overflow::Hidden, Overflow::Hidden),
            corner_radii: Corners::all(px(radius)).map(|radius| (*radius).into()),
            border_widths: Edges::all(px(border).into()),
            border_color,
            ..Style::default()
        }
    }

    #[test]
    fn an_overflow_clip_takes_the_padding_box_curve() {
        let rem = px(16.);
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(200.), px(160.)));

        let mask = clipping(24., 4., Some(Hsla::black()))
            .overflow_mask(bounds, rem)
            .unwrap();
        assert_eq!(
            mask.bounds,
            Bounds::new(point(px(14.), px(24.)), size(px(192.), px(152.)))
        );
        assert_eq!(
            mask.corner_radii,
            Corners::all(px(20.)),
            "the radius less the border"
        );

        let mask = clipping(24., 4., None).overflow_mask(bounds, rem).unwrap();
        assert_eq!(mask.bounds, bounds, "a transparent border is not inset");
        assert_eq!(
            mask.corner_radii,
            Corners::all(px(24.)),
            "so it takes nothing off"
        );

        let mask = clipping(3., 4., Some(Hsla::black()))
            .overflow_mask(bounds, rem)
            .unwrap();
        assert_eq!(
            mask.corner_radii,
            Corners::all(px(0.)),
            "a border wider than the radius"
        );

        let avatar = Bounds::new(point(px(0.), px(0.)), size(px(64.), px(64.)));
        let mask = clipping(9999., 0., None)
            .overflow_mask(avatar, rem)
            .unwrap();
        assert_eq!(
            mask.corner_radii,
            Corners::all(px(32.)),
            "a pill is a circle"
        );

        let mask = clipping(0., 0., None).overflow_mask(bounds, rem).unwrap();
        assert!(!mask.is_rounded(), "no radius, the plain rect");
    }

    fn resolve(
        lengths: [f32; 4],
        relative: [Option<(DefiniteLength, DefiniteLength)>; 4],
        w: f32,
        h: f32,
    ) -> [f32; 4] {
        let corner =
            |r: Option<(DefiniteLength, DefiniteLength)>| r.map(|(x, y)| VnCornerRadius { x, y });
        let radii = vn_resolve_corner_radii(
            &Corners {
                top_left: px(lengths[0]).into(),
                top_right: px(lengths[1]).into(),
                bottom_right: px(lengths[2]).into(),
                bottom_left: px(lengths[3]).into(),
            },
            &Corners {
                top_left: corner(relative[0]),
                top_right: corner(relative[1]),
                bottom_right: corner(relative[2]),
                bottom_left: corner(relative[3]),
            },
            size(px(w), px(h)),
            px(16.),
        );
        [
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ]
        .map(f32::from)
    }

    #[test]
    fn percentages_resolve_against_the_box_and_overlaps_scale() {
        let half = Some((DefiniteLength::Fraction(0.5), DefiniteLength::Fraction(0.5)));
        let _ = vn_take_ellipse_drawn_as_circle();

        assert_eq!(
            resolve([0.; 4], [half; 4], 64., 64.),
            [32.; 4],
            "50% of a square: a circle"
        );
        assert!(!vn_take_ellipse_drawn_as_circle());

        // 50% of 120x48 is a 60x24 ellipse at each corner; gpui draws the
        // 24px circle, a pill, and says so.
        assert_eq!(resolve([0.; 4], [half; 4], 120., 48.), [24.; 4]);
        assert!(vn_take_ellipse_drawn_as_circle());

        // `rounded-full`: 9999px on every corner of 100x40 scales by 40/19998.
        assert_eq!(resolve([9999.; 4], [None; 4], 100., 40.), [20.; 4]);
        // `rounded-l-full`: only the left side overruns; both its corners
        // scale, and the right stays square.
        assert_eq!(
            resolve([9999., 0., 0., 9999.], [None; 4], 100., 40.),
            [20., 0., 0., 20.]
        );
        // Radii that fit stay as written.
        assert_eq!(
            resolve([8., 4., 0., 12.], [None; 4], 100., 40.),
            [8., 4., 0., 12.]
        );
        // 40 + 40 across a 60px top: both scale by 60/80, to 30.
        assert_eq!(
            resolve([40., 40., 0., 0.], [None; 4], 60., 200.),
            [30., 30., 0., 0.]
        );

        // `calc(50% - 4px)` and an elliptical `10px / 20px`.
        let calc = DefiniteLength::Calc {
            fraction: 0.5,
            pixels: px(-4.),
        };
        assert_eq!(
            resolve([0.; 4], [Some((calc, calc)); 4], 64., 64.),
            [28.; 4]
        );
        let ellipse = Some((
            DefiniteLength::Absolute(px(10.).into()),
            DefiniteLength::Absolute(px(20.).into()),
        ));
        assert_eq!(resolve([0.; 4], [ellipse; 4], 100., 100.), [10.; 4]);
        assert!(vn_take_ellipse_drawn_as_circle());
    }

    #[test]
    fn a_percentage_radius_clips_overflow_too() {
        let mut avatar = clipping(0., 0., None);
        let half = Some(VnCornerRadius {
            x: DefiniteLength::Fraction(0.5),
            y: DefiniteLength::Fraction(0.5),
        });
        avatar.vn_corner_radii = Corners {
            top_left: half,
            top_right: half,
            bottom_right: half,
            bottom_left: half,
        };
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(40.), px(40.)));
        let mask = avatar.overflow_mask(bounds, px(16.)).unwrap();
        assert_eq!(mask.corner_radii, Corners::all(px(20.)));
    }

    /// reka's AvatarRoot around its image, and a rounded card around a list
    /// that scrolls.
    struct Clips;

    impl Render for Clips {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(
                    div()
                        .size(px(64.))
                        .rounded_full()
                        .overflow_hidden()
                        .child(div().size_full().bg(Hsla::red())),
                )
                .child(
                    div()
                        .w(px(200.))
                        .h(px(160.))
                        .rounded(px(24.))
                        .overflow_hidden()
                        .child(
                            div()
                                .id("list")
                                .size_full()
                                .overflow_y_scroll()
                                .child(div().w_full().h(px(400.)).bg(Hsla::green())),
                        ),
                )
        }
    }

    #[gpui::test]
    fn what_paints_inside_carries_the_rounded_mask(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(400.), px(400.)), |_, _| Clips);
        cx.run_until_parked();
        let (quads, scale) = window
            .update(cx, |_, window, _| {
                (window.painted_quads(), window.scale_factor())
            })
            .unwrap();
        let quad = |color: Hsla| {
            quads
                .iter()
                .find(|q| q.background.as_solid() == Some(color))
                .copied()
                .expect("the quad")
        };

        let avatar = quad(Hsla::red());
        assert_eq!(
            avatar.content_mask.corner_radii,
            Corners::all(px(32.)).scale(scale)
        );
        assert_eq!(
            avatar.corner_radii,
            Corners::default(),
            "the image itself is square"
        );

        // The scroller's own mask is square and fills the card, so its
        // corners are the card's: the rows clip at the card's curve.
        let rows = quad(Hsla::green());
        assert_eq!(
            rows.content_mask.corner_radii,
            Corners::all(px(24.)).scale(scale)
        );
        assert_eq!(
            rows.content_mask.bounds.size,
            size(px(200.), px(160.)).scale(scale)
        );
    }
}

/// vue-native fork: `clip-path` is a rounded mask around the element's whole
/// painting (`Style::vn_clip_path`, `Style::vn_clip_mask`).
#[cfg(test)]
mod vn_clip_path_tests {
    use crate::{
        Bounds, BoxShadow, Context, Corners, DefiniteLength, Edges, Hsla, Length, Pixels, Style,
        TestAppContext, VnClipBox, VnClipPath, VnCornerRadius, VnShapeRadius, Window, div, point,
        prelude::*, px, relative, size,
    };

    const BOX: VnClipBox = VnClipBox::Border;

    fn len(v: f32) -> DefiniteLength {
        px(v).into()
    }

    fn round(x: DefiniteLength, y: DefiniteLength) -> [VnCornerRadius; 4] {
        [VnCornerRadius { x, y }; 4]
    }

    /// The mask's bounds, as `[x, y, w, h]`, and its four radii, to 0.01px.
    fn mask(clip: VnClipPath, style: Style, bounds: [f32; 4]) -> ([f32; 4], [f32; 4]) {
        let bounds = Bounds::new(
            point(px(bounds[0]), px(bounds[1])),
            size(px(bounds[2]), px(bounds[3])),
        );
        let m = Style {
            vn_clip_path: clip,
            ..style
        }
        .vn_clip_mask(bounds, px(16.))
        .expect("a mask");
        let (b, r) = (m.bounds, m.corner_radii);
        let at = |v: Pixels| (f32::from(v) * 100.).round() / 100.;
        (
            [b.origin.x, b.origin.y, b.size.width, b.size.height].map(at),
            [r.top_left, r.top_right, r.bottom_right, r.bottom_left].map(at),
        )
    }

    fn inset(insets: [DefiniteLength; 4], radii: [VnCornerRadius; 4]) -> VnClipPath {
        VnClipPath::Inset {
            reference: BOX,
            insets,
            radii,
        }
    }

    fn ellipse(
        center: [DefiniteLength; 2],
        radius: [VnShapeRadius; 2],
        circle: bool,
    ) -> VnClipPath {
        VnClipPath::Ellipse {
            reference: BOX,
            center,
            radius,
            circle,
        }
    }

    #[test]
    fn inset_takes_its_insets_off_the_box_and_fits_its_radii() {
        let none = Style::default;
        let square = round(len(0.), len(0.));
        assert_eq!(
            Style::default().vn_clip_mask(Bounds::default(), px(16.)),
            None,
            "none is no mask"
        );
        // `inset(10px 20% round 8px)` on a 200x100 box at (10, 20).
        let insets = [len(10.), relative(0.2), len(10.), relative(0.2)];
        assert_eq!(
            mask(
                inset(insets, round(len(8.), len(8.))),
                none(),
                [10., 20., 200., 100.]
            ),
            ([50., 30., 120., 80.], [8.; 4])
        );
        // The screen-reader-only `inset(50%)` encloses nothing.
        let half = relative(0.5);
        assert_eq!(
            mask(inset([half; 4], square), none(), [0., 0., 30., 10.]).0,
            [15., 5., 0., 0.]
        );
        // Insets past the box leave it empty, not inside out.
        assert_eq!(
            mask(inset([len(80.); 4], square), none(), [0., 0., 100., 100.]).0,
            [80., 80., 0., 0.]
        );
        // `round 30px` on a 200x20 strip scales by 20 / (30 + 30). A
        // percentage radius is of the REFERENCE box: 10% of 200x100 is 20 by
        // 10, drawn as the 10px circle.
        let strip = [len(40.), len(0.), len(40.), len(0.)];
        assert_eq!(
            mask(
                inset(strip, round(len(30.), len(30.))),
                none(),
                [0., 0., 200., 100.]
            )
            .1,
            [10.; 4]
        );
        let ten = relative(0.1);
        assert_eq!(
            mask(
                inset([len(0.); 4], round(ten, ten)),
                none(),
                [0., 0., 200., 100.]
            )
            .1,
            [10.; 4]
        );
    }

    #[test]
    fn circle_and_ellipse_resolve_against_the_box() {
        let none = Style::default;
        let mid = [relative(0.5), relative(0.5)];
        // `circle(50%)` on a square is its disc.
        let circle = ellipse(mid, [VnShapeRadius::Length(relative(0.5)); 2], true);
        assert_eq!(
            mask(circle.clone(), none(), [0., 0., 60., 60.]),
            ([0., 0., 60., 60.], [30.; 4])
        );
        // On 200x100 the percentage is of sqrt(200^2 + 100^2) / sqrt(2), 158.11.
        assert_eq!(mask(circle, none(), [0., 0., 200., 100.]).1, [79.06; 4]);
        // `circle(closest-side at 25% 50%)`: 50 to the left, top and bottom.
        let at = [relative(0.25), relative(0.5)];
        assert_eq!(
            mask(
                ellipse(at, [VnShapeRadius::ClosestSide; 2], true),
                none(),
                [0., 0., 200., 100.]
            ),
            ([0., 0., 100., 100.], [50.; 4])
        );
        let far = ellipse(at, [VnShapeRadius::FarthestSide; 2], true);
        assert_eq!(mask(far, none(), [0., 0., 200., 100.]).1, [150.; 4]);
        // `ellipse(closest-side farthest-side)`: each radius in its own axis.
        // The mask is its box; the ellipse is the outline (an isolated
        // layer), so it is exact.
        let e = ellipse(
            mid,
            [VnShapeRadius::ClosestSide, VnShapeRadius::FarthestSide],
            false,
        );
        assert_eq!(
            mask(e.clone(), none(), [0., 0., 200., 100.]),
            ([0., 0., 200., 100.], [0.; 4])
        );
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(200.), px(100.)));
        let outline = Style {
            vn_clip_path: e,
            ..none()
        }
        .vn_clip_outline(bounds, px(16.))
        .expect("an outline");
        let g = crate::VnClipGeometry::new(&outline, 1., crate::TransformationMatrix::unit());
        assert!(g.contains([100., 50.]) && g.contains([2., 50.]) && g.contains([100., 2.]));
        assert!(!g.contains([20., 10.]), "the corner a capsule would keep");
        // `ellipse(10px 20% at right 10px center)`: `right 10px` is 100% - 10px.
        let right = [
            DefiniteLength::Calc {
                fraction: 1.,
                pixels: px(-10.),
            },
            relative(0.5),
        ];
        let e = ellipse(
            right,
            [
                VnShapeRadius::Length(len(10.)),
                VnShapeRadius::Length(relative(0.2)),
            ],
            false,
        );
        assert_eq!(
            mask(e, none(), [0., 0., 200., 100.]),
            ([180., 30., 20., 40.], [0.; 4])
        );
        // A circle has no outline: the rounded mask is all of it.
        let c = Style {
            vn_clip_path: ellipse(mid, [VnShapeRadius::ClosestSide; 2], true),
            ..none()
        };
        assert_eq!(c.vn_clip_outline(bounds, px(16.)), None);
    }

    #[test]
    fn a_box_alone_is_rounded_as_the_border_radius_rounds_it() {
        let style = || Style {
            corner_radii: Corners::all(px(24.)).map(|r| (*r).into()),
            border_widths: Edges::all(px(4.).into()),
            padding: Edges::all(px(6.).into()),
            margin: Edges {
                top: Length::Auto,
                ..Edges::all(len(8.).into())
            },
            ..Style::default()
        };
        let at = [0., 0., 100., 80.];
        assert_eq!(
            mask(VnClipPath::Box(VnClipBox::Border), style(), at),
            ([0., 0., 100., 80.], [24.; 4])
        );
        assert_eq!(
            mask(VnClipPath::Box(VnClipBox::Padding), style(), at),
            ([4., 4., 92., 72.], [20.; 4])
        );
        assert_eq!(
            mask(VnClipPath::Box(VnClipBox::Content), style(), at),
            ([10., 10., 80., 60.], [14.; 4])
        );
        // An `auto` margin is none; a rounded corner grows by the margin.
        assert_eq!(
            mask(VnClipPath::Box(VnClipBox::Margin), style(), at),
            ([-8., 0., 116., 88.], [32.; 4])
        );
        // An inset's reference box: the content box less 5px.
        let clip = VnClipPath::Inset {
            reference: VnClipBox::Content,
            insets: [len(5.); 4],
            radii: round(len(0.), len(0.)),
        };
        assert_eq!(mask(clip, style(), at), ([15., 15., 70., 50.], [0.; 4]));
    }

    /// A clipped box with a border and a shadow, and a child that overflows
    /// it.
    struct Clipped;

    impl Render for Clipped {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut d = div()
                .size(px(60.))
                .bg(Hsla::red())
                .border_2()
                .border_color(Hsla::white())
                .shadow(vec![BoxShadow {
                    current_weight: 0.,
                    color: Hsla::black(),
                    offset: point(px(0.), px(4.)),
                    blur_radius: px(8.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .child(div().size(px(100.)).bg(Hsla::green()));
            d.style().vn_clip_path = Some(VnClipPath::Ellipse {
                reference: VnClipBox::Border,
                center: [relative(0.5), relative(0.5)],
                radius: [VnShapeRadius::Length(relative(0.5)); 2],
                circle: true,
            });
            div().child(d)
        }
    }

    #[gpui::test]
    fn everything_the_element_paints_carries_the_mask(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Clipped);
        cx.run_until_parked();
        let (quads, shadows, scale) = window
            .update(cx, |_, window, _| {
                (
                    window.painted_quads(),
                    window.rendered_frame.scene.shadows.clone(),
                    window.scale_factor(),
                )
            })
            .unwrap();
        let disc = Bounds::new(point(px(0.), px(0.)), size(px(60.), px(60.))).scale(scale);
        let radius = Corners::all(px(30.)).scale(scale);
        for color in [Hsla::red(), Hsla::green()] {
            let q = quads
                .iter()
                .find(|q| q.background.as_solid() == Some(color))
                .expect("the quad");
            assert_eq!(
                (q.content_mask.bounds, q.content_mask.corner_radii),
                (disc, radius),
                "{color:?}"
            );
        }
        let border = quads
            .iter()
            .find(|q| q.border_color == Hsla::white())
            .expect("the border");
        assert_eq!(border.content_mask.bounds, disc);
        assert_eq!(shadows.len(), 1);
        assert_eq!(
            (
                shadows[0].content_mask.bounds,
                shadows[0].content_mask.corner_radii
            ),
            (disc, radius)
        );
    }

    fn polygon(
        reference: VnClipBox,
        fill_rule: crate::VnFillRule,
        points: &[[DefiniteLength; 2]],
    ) -> VnClipPath {
        VnClipPath::Polygon {
            reference,
            fill_rule,
            points: points.to_vec().into(),
        }
    }

    fn outline(clip: VnClipPath, style: Style, at: [f32; 4]) -> crate::VnClipOutline {
        let bounds = Bounds::new(point(px(at[0]), px(at[1])), size(px(at[2]), px(at[3])));
        Style {
            vn_clip_path: clip,
            ..style
        }
        .vn_clip_outline(bounds, px(16.))
        .expect("an outline")
    }

    #[test]
    fn a_polygon_resolves_its_percentages_against_the_reference_box() {
        use crate::{VnFillRule, VnPathVerb::*};
        // `polygon(50% 0, 100% 100%, 0 100%)` on a 200x100 box at (10, 20).
        let triangle = [
            [relative(0.5), len(0.)],
            [relative(1.), relative(1.)],
            [len(0.), relative(1.)],
        ];
        let o = outline(
            polygon(BOX, VnFillRule::NonZero, &triangle),
            Style::default(),
            [10., 20., 200., 100.],
        );
        assert_eq!(
            o.verbs,
            vec![
                MoveTo([110., 20.]),
                LineTo([210., 120.]),
                LineTo([10., 120.]),
                Close
            ]
        );
        // The mask is the box around it, which culls.
        assert_eq!(
            mask(
                polygon(BOX, VnFillRule::NonZero, &triangle),
                Style::default(),
                [10., 20., 200., 100.]
            ),
            ([10., 20., 200., 100.], [0.; 4])
        );
        // Against the content box: 4px border and 6px padding in.
        let style = || Style {
            border_widths: Edges::all(px(4.).into()),
            padding: Edges::all(px(6.).into()),
            ..Style::default()
        };
        let o = outline(
            polygon(VnClipBox::Content, VnFillRule::EvenOdd, &triangle),
            style(),
            [0., 0., 100., 100.],
        );
        assert_eq!(o.fill_rule, VnFillRule::EvenOdd);
        assert_eq!(o.verbs[0], MoveTo([50., 10.]));
        assert_eq!(o.verbs[1], LineTo([90., 90.]));
        // `calc()` and a value past the box.
        let past = [[
            DefiniteLength::Calc {
                fraction: 1.,
                pixels: px(-10.),
            },
            relative(1.5),
        ]];
        assert_eq!(
            outline(
                polygon(BOX, VnFillRule::NonZero, &past),
                Style::default(),
                [0., 0., 100., 40.]
            )
            .verbs[0],
            MoveTo([90., 60.])
        );
    }

    #[test]
    fn a_path_is_laid_from_the_reference_box_corner() {
        use crate::{VnFillRule, VnPathVerb::*};
        let verbs = vec![MoveTo([0., 0.]), QuadTo([10., 20.], [20., 0.]), Close];
        let path = |reference| VnClipPath::Path {
            reference,
            fill_rule: VnFillRule::NonZero,
            verbs: verbs.clone().into(),
        };
        let o = outline(path(BOX), Style::default(), [5., 7., 50., 50.]);
        assert_eq!(
            o.verbs,
            vec![MoveTo([5., 7.]), QuadTo([15., 27.], [25., 7.]), Close]
        );
        let style = Style {
            padding: Edges::all(px(3.).into()),
            ..Style::default()
        };
        let o = outline(path(VnClipBox::Content), style, [0., 0., 50., 50.]);
        assert_eq!(o.verbs[0], MoveTo([3., 3.]));
        // The mask is the control points' box, the curve inside it.
        assert_eq!(
            mask(path(BOX), Style::default(), [5., 7., 50., 50.]).0,
            [5., 7., 20., 20.]
        );
    }

    /// A box clipped to a triangle, with a child in flow and a deferred one.
    struct Triangle;

    impl Render for Triangle {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut d = div()
                .size(px(100.))
                .bg(Hsla::red())
                .cursor_pointer()
                .child(div().size(px(100.)).bg(Hsla::green()))
                .child(
                    crate::deferred(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size(px(50.))
                            .bg(Hsla::blue()),
                    )
                    .clip_to_ancestors(true),
                );
            d.style().vn_clip_path = Some(polygon(
                BOX,
                crate::VnFillRule::NonZero,
                &[
                    [len(0.), len(0.)],
                    [len(100.), len(0.)],
                    [len(0.), len(100.)],
                ],
            ));
            div().child(d)
        }
    }

    #[gpui::test]
    fn a_polygon_paints_into_an_isolated_layer_and_cuts_the_hit_test(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Triangle);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scale = window.scale_factor();
                let scene = &window.rendered_frame.scene;
                // One layer for the box and its child in flow, one re-opened
                // for the deferred child; each composites one group.
                assert_eq!(scene.vn_layers.len(), 2, "{:?}", scene.vn_layers);
                assert_eq!(scene.vn_group_count(), 3);
                let root: Vec<_> = scene.vn_batches(0).collect();
                assert!(
                    root.iter().all(|b| matches!(b, crate::VnBatch::Layers(_))),
                    "{root:?}"
                );
                let colors = |group: usize| -> Vec<Hsla> {
                    scene
                        .vn_batches(group)
                        .filter_map(|b| match b {
                            crate::VnBatch::Primitives(crate::PrimitiveBatch::Quads(r)) => Some(r),
                            _ => None,
                        })
                        .flat_map(|r| {
                            scene.quads[r]
                                .iter()
                                .filter_map(|q| q.background.as_solid())
                                .collect::<Vec<_>>()
                        })
                        .collect()
                };
                let mut groups: Vec<Vec<Hsla>> = scene
                    .vn_layers
                    .iter()
                    .map(|l| colors(l.group as usize))
                    .collect();
                groups.sort_by_key(|g| g.len());
                assert_eq!(
                    groups,
                    vec![vec![Hsla::blue()], vec![Hsla::red(), Hsla::green()]]
                );
                // Each composite is the triangle's box out to whole pixels
                // and a pixel more for the edge, with the triangle's edges.
                for layer in &scene.vn_layers {
                    assert_eq!(layer.segment_count, 3);
                    assert_eq!(layer.fill_rule, 0);
                    assert!(layer.bounds.size.width.0 >= 100. * scale);
                }
                assert_eq!(scene.vn_clip_segments.len(), 6);
                // A renderer without layers still gets every primitive.
                let flat = scene.batches().count();
                assert!(flat >= 2, "{flat}");

                // The hitbox: in the triangle, and not past its hypotenuse.
                let frame = &window.rendered_frame;
                let clipped: Vec<_> = frame
                    .hitboxes
                    .iter()
                    .filter(|h| h.vn_clip.is_some())
                    .collect();
                assert_eq!(clipped.len(), 1);
                let id = clipped[0].id;
                let hits =
                    |x: f32, y: f32| frame.hit_test(point(px(x), px(y)), scale).ids.contains(&id);
                assert!(hits(10., 10.));
                assert!(hits(40., 40.));
                assert!(!hits(60., 60.), "inside the box, outside the triangle");
                assert!(!hits(150., 10.));
            })
            .unwrap();
    }

    /// A translucent box with a child over its background, and a translucent leaf.
    struct Faded;

    impl Render for Faded {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(
                    div()
                        .size(px(100.))
                        .bg(Hsla::red())
                        .opacity(0.5)
                        .child(div().size(px(50.)).bg(Hsla::green())),
                )
                .child(div().size(px(20.)).bg(Hsla::blue()).opacity(0.5))
        }
    }

    #[gpui::test]
    fn opacity_fades_a_box_and_its_children_as_one_group(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Faded);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scale = window.scale_factor();
                let scene = &window.rendered_frame.scene;
                let colors = |group: usize| -> Vec<Hsla> {
                    scene
                        .vn_batches(group)
                        .filter_map(|b| match b {
                            crate::VnBatch::Primitives(crate::PrimitiveBatch::Quads(r)) => Some(r),
                            _ => None,
                        })
                        .flat_map(|r| {
                            scene.quads[r]
                                .iter()
                                .filter_map(|q| q.background.as_solid())
                                .collect::<Vec<_>>()
                        })
                        .collect()
                };
                assert_eq!(scene.vn_layers.len(), 1, "{:?}", scene.vn_layers);
                let layer = scene.vn_layers[0];
                assert_eq!(layer.opacity, 0.5);
                // Inside the group the box and its child paint at full opacity,
                // so the child covers the box's background as it would opaque.
                assert_eq!(
                    colors(layer.group as usize),
                    vec![Hsla::red(), Hsla::green()]
                );
                // The composite covers what the group painted, not the window.
                assert_eq!(layer.bounds.size.width.0, (100. * scale).ceil());
                // A box that paints one thing keeps the opacity in its colour.
                assert_eq!(
                    colors(0),
                    vec![Hsla {
                        a: 0.5,
                        ..Hsla::blue()
                    }]
                );
            })
            .unwrap();
    }

    /// A faded box in an overflow-hidden parent whose deferred child escapes it,
    /// and a childless box whose border paints over its background.
    struct FadedEscape;

    impl Render for FadedEscape {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let escaped = crate::deferred(
                div()
                    .absolute()
                    .top(px(120.))
                    .left_0()
                    .size(px(20.))
                    .bg(Hsla::black()),
            );
            div()
                .child(
                    div().size(px(50.)).overflow_hidden().child(
                        div()
                            .id("faded")
                            .size(px(40.))
                            .bg(Hsla::red())
                            .opacity(0.5)
                            .child(div().size(px(10.)).bg(Hsla::green()))
                            .child(escaped),
                    ),
                )
                .child(
                    div()
                        .size(px(20.))
                        .bg(Hsla::blue())
                        .border_2()
                        .border_color(Hsla::white())
                        .opacity(0.5),
                )
        }
    }

    #[gpui::test]
    fn a_deferred_child_joins_its_faded_ancestor_outside_its_overflow(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| FadedEscape);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scale = window.scale_factor();
                let scene = &window.rendered_frame.scene;
                let colors = |group: usize| -> Vec<Hsla> {
                    scene
                        .vn_batches(group)
                        .filter_map(|b| match b {
                            crate::VnBatch::Primitives(crate::PrimitiveBatch::Quads(r)) => Some(r),
                            _ => None,
                        })
                        .flat_map(|r| {
                            scene.quads[r]
                                .iter()
                                .filter_map(|q| q.background.as_solid())
                                .collect::<Vec<_>>()
                        })
                        .collect()
                };
                assert_eq!(scene.vn_layers.len(), 2, "{:?}", scene.vn_layers);
                assert!(scene.vn_layers.iter().all(|layer| layer.opacity == 0.5));
                let faded = scene
                    .vn_layers
                    .iter()
                    .find(|layer| colors(layer.group as usize).contains(&Hsla::red()))
                    .expect("the faded box's group");
                assert_eq!(
                    colors(faded.group as usize),
                    vec![Hsla::red(), Hsla::green(), Hsla::black()]
                );
                // Cut to what it painted, and grown by the deferred child that joined it.
                let bottom = faded.bounds.origin.y.0 + faded.bounds.size.height.0;
                assert!(bottom >= 140. * scale, "{:?}", faded.bounds);
                assert!(bottom <= (140. * scale).ceil(), "{:?}", faded.bounds);
                assert_eq!(faded.bounds.size.width.0, (40. * scale).ceil());
                assert!(
                    scene
                        .vn_layers
                        .iter()
                        .any(|layer| colors(layer.group as usize).contains(&Hsla::blue()))
                );
            })
            .unwrap();
    }

    /// A dimming backdrop and a filter on the same translucent box, a filtered box that casts a
    /// shadow, and filters that change nothing.
    struct Filtered;

    impl Render for Filtered {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            use crate::VnFilterFunction::{Brightness, DropShadow, Grayscale};
            let filtered = |filter: &[crate::VnFilterFunction]| {
                let mut element = div();
                element.style().vn_filter = Some(filter.to_vec());
                element
            };
            let escaped = crate::deferred(
                div()
                    .absolute()
                    .top(px(60.))
                    .left_0()
                    .size(px(20.))
                    .bg(Hsla::black()),
            );
            let mut glass = filtered(&[Grayscale(1.), Brightness(2.)])
                .id("glass")
                .size(px(40.))
                .bg(Hsla::red().opacity(0.5))
                .child(escaped);
            glass.style().vn_backdrop_filter = Some(vec![Brightness(0.5)]);
            let shadow = DropShadow(crate::VnDropShadow {
                offset: point(px(4.), px(4.)),
                blur: px(0.),
                color: Some(Hsla::blue()),
            });
            div()
                .child(glass)
                .child(
                    filtered(&[Grayscale(1.), shadow, Brightness(0.5)])
                        .id("casting")
                        .size(px(20.))
                        .bg(Hsla::green()),
                )
                .child(
                    filtered(&[Grayscale(0.), Brightness(1.)])
                        .size(px(20.))
                        .bg(Hsla::white()),
                )
        }
    }

    /// Filtered and faded boxes: not displayed, scrolled away, holding only a deferred child, and
    /// cut by rounded corners.
    struct Unseen;

    impl Render for Unseen {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let gray = |mut element: crate::Div| {
                element.style().vn_filter = Some(vec![crate::VnFilterFunction::Grayscale(1.)]);
                element
            };
            let filled = || {
                div()
                    .size(px(20.))
                    .bg(Hsla::red())
                    .child(div().size(px(10.)).bg(Hsla::green()))
            };
            let away = |element: crate::Div| element.absolute().top(px(500.));
            let escaped = crate::deferred(div().absolute().size(px(10.)).bg(Hsla::blue()));
            div()
                .size(px(100.))
                .overflow_hidden()
                .rounded(px(20.))
                .child(gray(filled()).hidden())
                .child(filled().opacity(0.5).hidden())
                .child(gray(away(filled())))
                .child(away(filled()).opacity(0.5))
                .child(gray(div()).id("holder").child(escaped))
                .child(gray(div().size(px(30.)).bg(Hsla::black())))
        }
    }

    #[gpui::test]
    fn a_group_that_shows_nothing_composites_nothing(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Unseen);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                assert_eq!(scene.vn_layers.len(), 2, "{:?}", scene.vn_layers);
                for layer in &scene.vn_layers {
                    // The corners are cut in what the layer holds, not again in its composite.
                    assert_eq!(layer.content_mask.corner_radii, Default::default());
                }
                assert!(
                    (scene.quads.iter()).any(|quad| quad.content_mask.corner_radii.top_left.0 > 0.)
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn filters_open_layers_only_where_they_change_colours(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Filtered);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scale = window.scale_factor();
                let scene = &window.rendered_frame.scene;
                let quads = |group: usize| -> Vec<Hsla> {
                    scene
                        .vn_batches(group)
                        .filter_map(|batch| match batch {
                            crate::VnBatch::Primitives(crate::PrimitiveBatch::Quads(range)) => {
                                Some(range)
                            }
                            _ => None,
                        })
                        .flat_map(|range| scene.quads[range].iter())
                        .filter_map(|quad| quad.background.as_solid())
                        .collect()
                };
                let holding = |color: Hsla| {
                    let mut layers = (scene.vn_layers.iter())
                        .filter(|layer| quads(layer.group as usize).contains(&color));
                    let layer = layers.next().expect("a layer around the colour");
                    assert!(layers.next().is_none());
                    layer
                };
                assert_eq!(scene.vn_layers.len(), 3, "{:?}", scene.vn_layers);
                assert_eq!(quads(0), vec![Hsla::white()]);

                let glass = holding(Hsla::red().opacity(0.5));
                assert_eq!(
                    quads(glass.group as usize),
                    vec![Hsla::red().opacity(0.5), Hsla::black()]
                );
                assert_eq!(glass.filter_count, 1);
                assert_eq!(glass.bounds.size.width.0, (40. * scale).ceil());
                let bottom = glass.bounds.origin.y.0 + glass.bounds.size.height.0;
                assert_eq!(bottom, (80. * scale).ceil());
                let backdrops: Vec<_> = scene
                    .vn_batches(0)
                    .filter(|batch| {
                        matches!(
                            batch,
                            crate::VnBatch::Primitives(crate::PrimitiveBatch::BackdropBlurRects(_))
                        )
                    })
                    .collect();
                assert_eq!(
                    backdrops.len(),
                    1,
                    "the backdrop is the page under the filter"
                );
                // `brightness(0.5) grayscale(1) brightness(2)`, none but the last of which clips.
                let backdrop = &scene.backdrop_blur_rects[0];
                let gain = scene.vn_clip_segments[backdrop.vn_filter_records()][0];
                assert_eq!(backdrop.vn_filter_records().len(), 5);
                assert!((gain[0] - 0.2126).abs() < 1e-4, "{gain:?}");

                // The shadow lies between the layer of what precedes it and that of what follows.
                let casting = holding(Hsla::green());
                let outer = (scene.vn_layers.iter())
                    .find(|layer| ![glass.group, casting.group].contains(&layer.group))
                    .expect("the layer of the last function");
                let shadows = scene.vn_batches(outer.group as usize).any(|batch| {
                    matches!(
                        batch,
                        crate::VnBatch::Primitives(crate::PrimitiveBatch::Shadows(_))
                    )
                });
                assert!(shadows);
            })
            .unwrap();
    }

    /// A faded box that casts a filter's shadow, and one a mask leaves only the ring of.
    struct Casting;

    impl Render for Casting {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let casting = |color| {
                let mut element = div().size(px(40.)).bg(color);
                element.style().vn_filter = Some(vec![crate::VnFilterFunction::DropShadow(
                    crate::VnDropShadow {
                        offset: point(px(4.), px(4.)),
                        ..Default::default()
                    },
                )]);
                element
            };
            let mut ring = casting(Hsla::green()).p(px(2.));
            ring.style().vn_mask_ring = Some(true);
            div().child(casting(Hsla::red()).opacity(0.5)).child(ring)
        }
    }

    #[gpui::test]
    fn a_filter_shadow_fades_with_its_box_and_is_not_cast_by_a_ring(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Casting);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                assert_eq!(scene.vn_layers.len(), 1);
                assert_eq!(scene.vn_layers[0].opacity, 0.5);
                assert_eq!(scene.shadows.len(), 1);
                assert_eq!(scene.shadows[0].color.a, 1.);
            })
            .unwrap();
    }

    /// 48 cards, each a box with a border and two children, at `opacity`.
    struct Cards(f32);

    impl Render for Cards {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let opacity = self.0;
            div().flex().flex_wrap().children((0..48).map(move |index| {
                div()
                    .id(index)
                    .size(px(140.))
                    .m(px(8.))
                    .bg(Hsla::blue())
                    .border_1()
                    .border_color(Hsla::white())
                    .opacity(opacity)
                    .child(div().size(px(32.)).bg(Hsla::white()))
                    .child(div().w(px(100.)).h(px(12.)).bg(Hsla::green()))
            }))
        }
    }

    /// `cargo test --release -p skathi-gpui --features test-support --lib cards_window_cost -- --ignored --nocapture`
    #[gpui::test]
    #[ignore = "a benchmark"]
    fn faded_cards_window_cost(cx: &mut TestAppContext) {
        for opacity in std::env::var("CARDS_OPACITY")
            .map_or(vec![1., 0.5, 1., 0.5, 1., 0.5, 1., 0.5, 1., 0.5], |v| {
                vec![v.parse::<f32>().unwrap()]
            })
        {
            let window = cx.open_window(size(px(1280.), px(800.)), move |_, _| Cards(opacity));
            cx.run_until_parked();
            let frames = std::env::var("CARDS_FRAMES").map_or(2000, |v| v.parse().unwrap());
            let start = std::time::Instant::now();
            for _ in 0..frames {
                cx.update_window(window.into(), |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                })
                .unwrap();
            }
            let layers = window
                .update(cx, |_, window, _| {
                    window.rendered_frame.scene.vn_layers.len()
                })
                .unwrap();
            println!(
                "opacity {opacity}: layers {layers}, {:.1} us per frame",
                start.elapsed().as_secs_f64() * 1e6 / frames as f64
            );
        }
    }

    /// A faded box with a punched hole in it, as an iframe's box is.
    struct FadedPunch;

    impl Render for FadedPunch {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size(px(100.)).bg(Hsla::white()).child(
                div()
                    .id("faded")
                    .size(px(40.))
                    .bg(Hsla::red())
                    .opacity(0.5)
                    .child(
                        crate::canvas(
                            |_, _, _| (),
                            |bounds, (), window, _| {
                                window.vn_paint_punch(bounds, Corners::default())
                            },
                        )
                        .size(px(20.)),
                    ),
            )
        }
    }

    #[gpui::test]
    fn a_punch_erases_through_its_faded_ancestor(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| FadedPunch);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                let punches = |group: usize| -> Vec<(f32, crate::DrawOrder)> {
                    scene
                        .vn_batches(group)
                        .filter_map(|b| match b {
                            crate::VnBatch::Primitives(crate::PrimitiveBatch::EffectQuads {
                                effect_id: crate::effect_id::PUNCH,
                                range,
                            }) => Some(range),
                            _ => None,
                        })
                        .flat_map(|r| scene.effect_quads[r].iter().map(|q| (q.opacity, q.order)))
                        .collect()
                };
                assert_eq!(scene.vn_layers.len(), 1, "{:?}", scene.vn_layers);
                let layer = scene.vn_layers[0];
                // Inside the group it erases the box's background, at full strength.
                assert_eq!(
                    punches(layer.group as usize)
                        .iter()
                        .map(|p| p.0)
                        .collect::<Vec<_>>(),
                    vec![1.]
                );
                // Outside it erases the page at the group's opacity, before the
                // group composites over it.
                let outside = punches(0);
                assert_eq!(outside.len(), 1);
                assert_eq!(outside[0].0, 0.5);
                // A composite sorts after an effect quad that shares its order.
                assert!(outside[0].1 <= layer.order, "{outside:?} {:?}", layer.order);
            })
            .unwrap();
    }

    #[test]
    fn mask_clipping_participates_in_style_equality() {
        let mask = quad_mask(false);
        let mut unclipped = mask.clone();
        unclipped.no_clip = true;
        assert_ne!(mask, unclipped);
    }

    fn quad_mask(tint_leaf: bool) -> crate::VnMask {
        crate::VnMask {
            luminance: false,
            tint_leaf,
            no_clip: false,
            key: 1,
            paint: Some(std::rc::Rc::new(
                |boxes, tint, window: &mut Window, _: &mut crate::App| {
                    let bounds = boxes[0].0;
                    let half = Bounds::new(
                        bounds.origin,
                        size(bounds.size.width / 2., bounds.size.height),
                    );
                    window.paint_quad(crate::fill(half, tint.unwrap_or_else(Hsla::white)));
                },
            )),
        }
    }

    /// A masked box off the device pixel grid.
    struct OffGrid;

    impl Render for OffGrid {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut boxed = div().mt(px(10.3)).h(px(20.4)).w(px(40.)).bg(Hsla::red());
            boxed.style().vn_mask = Some(crate::VnMask {
                paint: Some(std::rc::Rc::new(|boxes, _, window: &mut Window, _| {
                    window.vn_mask_layers(vec![crate::VnMaskLayer {
                        background: Hsla::white().into(),
                        image: None,
                        bounds: boxes[0].0,
                        clip: Some(boxes[0]),
                        composite: 0,
                        luminance: false,
                        more: false,
                    }]);
                })),
                ..quad_mask(false)
            });
            div().child(boxed)
        }
    }

    #[gpui::test]
    fn a_mask_in_the_composite_covers_the_device_pixels_its_box_paints(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| OffGrid);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                let mask = &scene.vn_text_backgrounds[0];
                let painted = scene.quads[0].bounds;
                let scale = mask.scale_factor;
                let clip = mask.background.solid;
                for (css, device) in [
                    (mask.bounds.top().0, painted.top().0),
                    (mask.bounds.bottom().0, painted.bottom().0),
                    (clip.s, painted.top().0),
                    (clip.a, painted.bottom().0),
                ] {
                    assert!((css * scale - device).abs() < 1e-3, "{css} {device}");
                }
            })
            .unwrap();
    }

    /// A translucent box with a child and a deferred child under a mask, and an icon-like leaf.
    struct Masked;

    impl Render for Masked {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let deferred = crate::deferred(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(20.))
                    .bg(Hsla::black()),
            );
            let mut boxed = div()
                .size(px(40.))
                .bg(Hsla::red())
                .opacity(0.5)
                .child(div().size(px(10.)).bg(Hsla::green()))
                .child(deferred.clip_to_ancestors(true));
            boxed.style().vn_mask = Some(quad_mask(false));
            let mut icon = div().size(px(20.)).bg(Hsla::blue());
            icon.style().vn_mask = Some(quad_mask(true));
            div().child(boxed).child(icon)
        }
    }

    #[gpui::test]
    fn a_mask_composites_its_group_through_the_mask_group_and_a_leaf_is_tinted(
        cx: &mut TestAppContext,
    ) {
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Masked);
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                assert_eq!(
                    scene.vn_layers.len(),
                    2,
                    "the box, the deferred child, and no layer for the leaf"
                );
                let colors = |group: usize| -> Vec<Hsla> {
                    scene
                        .vn_batches(group)
                        .filter_map(|b| match b {
                            crate::VnBatch::Primitives(crate::PrimitiveBatch::Quads(r)) => Some(r),
                            _ => None,
                        })
                        .flat_map(|r| {
                            scene.quads[r]
                                .iter()
                                .filter_map(|q| q.background.as_solid())
                                .collect::<Vec<_>>()
                        })
                        .collect()
                };
                let mut groups = Vec::new();
                for layer in &scene.vn_layers {
                    assert_eq!(layer.fill_rule, 1 << 1, "an alpha mask over a nonzero box");
                    let content = colors(layer.group as usize);
                    assert!(
                        content.iter().all(|c| (c.a - 0.5).abs() < 1e-3),
                        "{content:?}"
                    );
                    assert_eq!(
                        colors(layer.group as usize + 1),
                        vec![Hsla::white()],
                        "the mask is not faded"
                    );
                    groups.push(content.len());
                }
                groups.sort();
                assert_eq!(
                    groups,
                    vec![1, 2],
                    "the deferred child paints through the mask again"
                );
                let root = colors(0);
                assert_eq!(
                    root,
                    vec![Hsla::blue()],
                    "the leaf paints the mask in its colour"
                );
                let leaf = scene
                    .quads
                    .iter()
                    .find(|q| q.background.as_solid() == Some(Hsla::blue()))
                    .unwrap();
                assert_eq!(leaf.bounds.size.width.0, 10. * window.scale_factor());
            })
            .unwrap();
    }
}

#[cfg(test)]
mod vn_border_color_tests {
    use super::*;

    #[test]
    fn independent_border_colors_keep_shared_fallback_and_transparent_sides() {
        let mut style = Style {
            border_color: Some(Hsla::red()),
            ..Default::default()
        };
        style.vn_border_colors.left = Some(Hsla::transparent_black());
        style.vn_border_colors.top = Some(Hsla::blue());
        let colors = style.vn_resolved_border_colors();
        assert_eq!(colors.top, Hsla::blue());
        assert_eq!(colors.right, Hsla::red());
        assert!(colors.left.is_transparent());
    }

    /// A border coloured side by side, with no shared colour, still takes its
    /// width off the box its overflow is clipped to.
    #[test]
    fn overflow_is_clipped_inside_borders_coloured_per_side() {
        let mut style = Style::default();
        style.overflow = Point {
            x: Overflow::Hidden,
            y: Overflow::Hidden,
        };
        style.border_widths = Edges::all(px(4.).into());
        style.vn_border_colors.top = Some(Hsla::blue());
        style.vn_border_colors.left = Some(Hsla::red());
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let mask = style.overflow_mask(bounds, px(16.)).unwrap();
        assert_eq!(
            mask.bounds,
            Bounds::from_corners(point(px(4.), px(4.)), point(px(100.), px(100.)))
        );
    }

    #[test]
    fn colored_border_partitions_cover_rounded_arcs_with_width_weighted_joins() {
        let clips = Style::vn_border_side_clips(
            Bounds::new(point(px(0.), px(0.)), size(px(80.), px(80.))),
            Edges::all(px(8.)),
        );
        let contains = |polygon: &Vec<[f32; 2]>, point: [f32; 2]| {
            let mut sign = 0.;
            for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
                let cross = (b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0]);
                if cross.abs() < 0.0001 {
                    continue;
                }
                if sign != 0. && cross.signum() != sign {
                    return false;
                }
                sign = cross.signum();
            }
            polygon.len() >= 3
        };
        assert!(
            contains(&clips[0], [15., 13.]),
            "top rounded arc extends below the rectangular inner top"
        );
        assert!(
            contains(&clips[3], [13., 15.]),
            "left rounded arc extends beyond the rectangular inner left"
        );
        for y in 0..80 {
            for x in 0..80 {
                assert!(
                    clips
                        .iter()
                        .any(|polygon| contains(polygon, [x as f32 + 0.25, y as f32 + 0.25])),
                    "coloured side clips must cover the entire quad, including rounded corners"
                );
            }
        }
        let clips = Style::vn_border_side_clips(
            Bounds::new(point(px(0.), px(0.)), size(px(100.), px(60.))),
            Edges {
                top: px(4.),
                right: px(8.),
                bottom: px(6.),
                left: px(2.),
            },
        );
        assert!(contains(&clips[0], [2., 3.]));
        assert!(
            contains(&clips[3], [2., 5.]),
            "top/left join uses their2:4width ratio"
        );
    }
}

/// vue-native fork: `Style::vn_light_limit` and `Window::vn_set_light_base`.
#[cfg(test)]
mod vn_light_limit_tests {
    use crate::{
        Context, Hsla, Rgba, TestAppContext, Window, deferred, div, prelude::*, px, size,
        vn_srgb_encode,
    };

    /// A colour `light` times SDR white, as the scene holds it.
    fn light(light: f32) -> Hsla {
        let v = vn_srgb_encode(light);
        Rgba {
            r: v,
            g: v,
            b: v,
            a: 1.,
        }
        .into()
    }

    struct Page {
        base: Option<f32>,
    }

    impl Render for Page {
        fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            window.vn_set_light_base(self.base);
            let limited = |limit: Option<f32>, child: Option<crate::AnyElement>| {
                let mut d = div().size(px(20.)).bg(light(8.)).children(child);
                d.style().vn_light_limit = limit;
                d
            };
            div()
                .size(px(200.))
                .bg(light(8.))
                .child(
                    limited(
                        Some(1.),
                        Some(
                            div()
                                .size(px(10.))
                                .bg(light(3.))
                                .child(deferred(div().size(px(4.)).bg(light(6.))))
                                .into_any_element(),
                        ),
                    )
                    .border_1()
                    .border_color(light(3.)),
                )
                .child(limited(
                    Some(2.),
                    Some(limited(Some(16.), None).into_any_element()),
                ))
                .child(div().size(px(5.)).bg(Hsla::red()))
        }
    }

    /// Each quad in paint order: its background's red channel as light in units of SDR white,
    /// its background and its border colour.
    fn quads(base: Option<f32>, cx: &mut TestAppContext) -> Vec<(f32, Hsla, Hsla)> {
        let window = cx.open_window(size(px(300.), px(300.)), move |_, _| Page { base });
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                let mut quads = window.painted_quads();
                quads.sort_by_key(|q| q.order);
                quads
                    .iter()
                    .map(|q| {
                        let r = Rgba::from(q.background.solid).r;
                        let light = if r <= 0.04045 {
                            r / 12.92
                        } else {
                            ((r + 0.055) / 1.055).powf(2.4)
                        };
                        (light, q.background.solid, q.border_color)
                    })
                    .collect()
            })
            .unwrap()
    }

    #[gpui::test]
    fn colours_are_clipped_at_the_limit_of_the_element_that_paints_them(cx: &mut TestAppContext) {
        let quads = quads(Some(4.), cx);
        let lights: Vec<f32> = quads.iter().map(|q| q.0).collect();
        let near = |got: f32, want: f32| (got - want).abs() < 2e-3 * want;
        // The page at the base; the limit-1 box, its four border edges and its child at white;
        // the limit-2 box; its limit-16 child, whose own limit replaces the one around it; the
        // red box; last, the grandchild deferred from inside the limit-1 box, still at white.
        let want = [4., 1., 1., 1., 1., 1., 1., 2., 8., 1., 1.];
        assert_eq!(lights.len(), want.len(), "{lights:?}");
        assert!(
            lights.iter().zip(want).all(|(&l, w)| near(l, w)),
            "{lights:?}"
        );
        assert_eq!(quads[9].1, Hsla::red(), "an SDR colour is not touched");
        let border = quads
            .iter()
            .map(|q| Rgba::from(q.2))
            .find(|b| b.a > 0.)
            .unwrap();
        assert!((border.r - 1.).abs() < 1e-5, "{border:?}");
    }

    struct CachedOuter {
        inner: crate::Entity<CachedInner>,
    }

    impl Render for CachedOuter {
        fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            window.vn_set_light_base(Some(16.));
            let mut held = div().size(px(100.)).child(
                self.inner
                    .clone()
                    .cached(crate::StyleRefinement::default().size(px(20.))),
            );
            held.style().vn_light_limit = Some(2.);
            held
        }
    }

    struct CachedInner {
        renders: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl Render for CachedInner {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let mut own = div().size(px(20.)).bg(light(8.));
            own.style().vn_light_limit = Some(8.);
            own
        }
    }

    /// A cached view with a limit above its parent's paints at its own limit on the frame that
    /// renders it and on the frame that replays it.
    #[gpui::test]
    fn a_cached_view_replays_at_its_own_limit(cx: &mut TestAppContext) {
        let renders = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = renders.clone();
        let window = cx.open_window(size(px(300.), px(300.)), move |_, cx| CachedOuter {
            inner: cx.new(|_| CachedInner { renders: counted }),
        });
        cx.run_until_parked();
        let brightest = |cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, _| {
                    window
                        .painted_quads()
                        .iter()
                        .map(|q| Rgba::from(q.background.solid).r)
                        .fold(0., f32::max)
                })
                .unwrap()
        };
        let want = vn_srgb_encode(8.);
        assert!((brightest(cx) - want).abs() < 1e-4, "{}", brightest(cx));
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.run_until_parked();
        assert_eq!(renders.get(), 1, "the inner view is replayed, not rendered");
        assert!((brightest(cx) - want).abs() < 1e-4, "{}", brightest(cx));
    }

    struct HoverOuter {
        inner: crate::Entity<Plain>,
    }

    impl Render for HoverOuter {
        fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            window.vn_set_light_base(Some(16.));
            div()
                .size(px(100.))
                .hover(|mut style| {
                    style.vn_light_limit = Some(1.);
                    style
                })
                .child(
                    self.inner
                        .clone()
                        .cached(crate::StyleRefinement::default().size(px(20.))),
                )
        }
    }

    struct Plain;

    impl Render for Plain {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size(px(20.)).bg(light(8.))
        }
    }

    /// The brightest red channel the window painted on a frame drawn now.
    fn draw_brightest(window: crate::WindowHandle<HoverOuter>, cx: &mut TestAppContext) -> f32 {
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            window
                .painted_quads()
                .iter()
                .map(|q| Rgba::from(q.background.solid).r)
                .fold(0., f32::max)
        })
        .unwrap()
    }

    /// A cached view without a limit of its own, under an ancestor whose hover style sets one:
    /// the hover applies only in paint, so the frame that replays the view under it draws again.
    #[gpui::test]
    fn a_cached_view_follows_a_limit_its_ancestor_sets_in_paint(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(300.), px(300.)), |_, cx| HoverOuter {
            inner: cx.new(|_| Plain),
        });
        cx.run_until_parked();
        let near = |got: f32, light: f32| (got - vn_srgb_encode(light)).abs() < 1e-4;
        assert!(near(draw_brightest(window, cx), 8.));
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_mouse_move(crate::point(px(10.), px(10.)), cx)
        })
        .unwrap();
        // Prepaint saw no hover and replays the recording, and asks for the next frame.
        let replayed = draw_brightest(window, cx);
        assert!(near(replayed, 8.), "{replayed}");
        let hovered = draw_brightest(window, cx);
        assert!(near(hovered, 1.), "{hovered}");
    }

    struct Brushes {
        checked: std::rc::Rc<std::cell::Cell<bool>>,
    }

    impl Render for Brushes {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let checked = self.checked.clone();
            crate::canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let fill = || crate::VnTextFill {
                        group_id: 1,
                        meshes: Default::default(),
                        backgrounds: vec![light(8.).into()],
                    };
                    let red = |paint: std::sync::Arc<crate::VnTextPaint>| {
                        Rgba::from(paint.fill.backgrounds[0].as_solid().unwrap()).r
                    };
                    let owner =
                        window.vn_with_light_limit(Some(2.), |w| w.vn_text_paint(fill(), bounds));
                    assert!((red(owner) - vn_srgb_encode(2.)).abs() < 1e-5);
                    let free = window.vn_text_paint(fill(), bounds);
                    assert!((red(free) - vn_srgb_encode(8.)).abs() < 1e-5);
                    checked.set(true);
                },
            )
            .size(px(10.))
        }
    }

    /// The text brush belongs to its owner, so it is clipped at the owner's limit.
    #[gpui::test]
    fn a_text_brush_is_clipped_at_its_owners_limit(cx: &mut TestAppContext) {
        let checked = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = checked.clone();
        cx.open_window(size(px(100.), px(100.)), move |_, _| Brushes {
            checked: seen,
        });
        cx.run_until_parked();
        assert!(checked.get());
    }

    /// A base that bounds nothing (infinite) is stored as none, so the finite base a later
    /// `render` sets bounds that very frame.
    #[gpui::test]
    fn a_finite_base_after_an_infinite_one_applies_on_its_frame(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(300.), px(300.)), |_, _| Page {
            base: Some(f32::INFINITY),
        });
        cx.run_until_parked();
        // Sets the page's base and draws one frame, in one go, so no other frame comes between.
        let page_light = |base: Option<f32>, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |root, window, cx| {
                root.downcast::<Page>().unwrap().update(cx, |page, cx| {
                    page.base = base;
                    cx.notify();
                });
                window.draw(cx).clear(cx);
                let mut quads = window.painted_quads();
                quads.sort_by_key(|q| q.order);
                Rgba::from(quads[0].background.solid).r
            })
            .unwrap()
        };
        let free = page_light(Some(f32::INFINITY), cx);
        assert!((free - vn_srgb_encode(8.)).abs() < 1e-4, "{free}");
        let bound = page_light(Some(1.), cx);
        assert!((bound - 1.).abs() < 1e-5, "{bound}");
    }

    struct BaseInPaint;

    impl Render for BaseInPaint {
        fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            window.vn_set_light_base(Some(4.));
            div()
                .size(px(100.))
                .child(div().size(px(10.)).bg(light(8.)))
                .child(
                    crate::canvas(
                        |_, _, _| (),
                        |bounds, (), window, _| {
                            window.vn_set_light_base(Some(1.));
                            window.paint_quad(crate::fill(bounds, light(8.)));
                        },
                    )
                    .size(px(10.)),
                )
                .child(div().size(px(10.)).bg(light(8.)))
        }
    }

    /// A base set while the frame paints starts with the next frame: this one paints at one base.
    #[gpui::test]
    fn a_base_set_in_paint_waits_for_the_next_frame(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(300.), px(300.)), |_, _| BaseInPaint);
        cx.run_until_parked();
        let lights = cx
            .update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                let mut quads = window.painted_quads();
                quads.sort_by_key(|q| q.order);
                quads
                    .iter()
                    .map(|q| Rgba::from(q.background.solid).r)
                    .collect::<Vec<_>>()
            })
            .unwrap();
        assert_eq!(lights.len(), 3, "{lights:?}");
        let four = vn_srgb_encode(4.);
        assert!(lights.iter().all(|l| (l - four).abs() < 1e-4), "{lights:?}");
    }

    struct BaseInScope;

    impl Render for BaseInScope {
        fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            window.vn_set_light_base(Some(4.));
            let mut scope = div()
                .size(px(100.))
                .child(crate::canvas(
                    |_, window, _| window.vn_set_light_base(Some(1.)),
                    |_, (), _, _| (),
                ))
                .child(deferred(div().size(px(10.)).bg(light(8.))));
            scope.style().vn_light_limit = Some(4.);
            scope
        }
    }

    /// An element's own limit stays its own when it equals the base and the base then changes:
    /// what is deferred from inside it afterwards still paints under the element's.
    #[gpui::test]
    fn a_base_set_inside_an_equal_limit_leaves_that_limit(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(300.), px(300.)), |_, _| BaseInScope);
        cx.run_until_parked();
        let lights = cx
            .update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                window
                    .painted_quads()
                    .iter()
                    .map(|q| Rgba::from(q.background.solid).r)
                    .collect::<Vec<_>>()
            })
            .unwrap();
        assert_eq!(lights.len(), 1, "{lights:?}");
        assert!((lights[0] - vn_srgb_encode(4.)).abs() < 1e-4, "{lights:?}");
    }

    #[gpui::test]
    fn without_a_limit_colours_reach_the_scene_as_painted(cx: &mut TestAppContext) {
        let quads = quads(None, cx);
        assert!((quads[0].0 - 8.).abs() < 2e-2, "{quads:?}");
    }
}
