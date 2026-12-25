//! The transition animator: diffs the cascade's output, runs the clock and produces a per-frame
//! overlay `StyleRefinement` applied on top of the computed base. An interrupted transition
//! retargets from the value it is showing, not from the old computed value.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AbsoluteLength, DefiniteLength, EffectCrossFade, EffectSpec, Hsla, Interpolate, Length, Pixels,
    Rems, StyleRefinement, TransformSpec,
};

pub use self::box_motion::BoxMotion;
use self::parts::Parts;
use self::spring::SpringRun;
pub use self::tween::Tween;
use crate::filter::FilterList;
use crate::keyframes::{AnimationSpec, FillMode, Keyframes, Phase, PlayState};
use crate::transition::{covered, spec_for, Delay, Easing, TransitionProperty, TransitionSpec};
use crate::ComputedStates;

#[derive(Clone, Debug, PartialEq)]
enum Animatable {
    Number(f32),
    Color(Hsla),
    BorderColors([Hsla; 4]),
    Pixels(Pixels),
    Rems(Rems),
    /// The whole spec travels together because only the `params` interpolate; between two specs of
    /// different effects [`lerp`] cross-fades instead.
    Effect(EffectSpec),
    /// A cross-fade between different effects: the first at `1 - t` beneath the second at `t`.
    EffectFade(EffectSpec, EffectSpec, f32),
    Transform(TransformSpec),
    /// The outer type is `None` for the display an element has without a declaration.
    Display(gpui::Display, Option<gpui::VnOuterDisplay>),
    ContentHidden(bool),
    Cursor(gpui::CursorStyle),
    FlexDirection(gpui::FlexDirection),
    FlexWrap(gpui::FlexWrap),
    Overflow(gpui::Overflow),
    ObjectPosition(gpui::ObjectPosition),
    CornerShape(gpui::CornerShape),
    Meshes(gpui::VnMeshLayers),
    TextShadows(TextShadows),
    BoxShadows(BoxShadows),
    Filters(FilterList),
    /// A sizing length with a `calc-size()` or an intrinsic keyword on one side.
    Size(SizeForm),
}

/// `scale * size + fraction% + pixels`, `size` being the basis's intrinsic size: the form both a
/// `calc-size()` and a plain length take, so the two interpolate.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SizeForm {
    basis: Option<gpui::VnSizeBasis>,
    scale: f32,
    fraction: f32,
    pixels: f32,
}

impl SizeForm {
    fn of(length: Length) -> Self {
        let plain = |fraction: f32, pixels: f32| SizeForm {
            basis: None,
            scale: 0.,
            fraction,
            pixels,
        };
        let definite = |d: DefiniteLength| match d {
            DefiniteLength::Absolute(a) => {
                plain(0., a.to_pixels(gpui::px(crate::rem_basis())).into())
            }
            DefiniteLength::Fraction(f) => plain(f, 0.),
            DefiniteLength::Calc { fraction, pixels } => plain(fraction, pixels.into()),
        };
        match length {
            Length::Definite(d) => definite(d),
            Length::Auto => SizeForm {
                basis: Some(gpui::VnSizeBasis::Auto),
                scale: 1.,
                ..plain(0., 0.)
            },
            Length::VnCalcSize(c) => SizeForm {
                basis: Some(c.basis),
                scale: c.scale,
                ..definite(c.offset)
            },
        }
    }

    fn length(self) -> Length {
        let offset = match (self.fraction, self.pixels) {
            (f, p) if f == 0. => DefiniteLength::Absolute(gpui::px(p).into()),
            (f, p) if p == 0. => DefiniteLength::Fraction(f),
            (fraction, p) => DefiniteLength::Calc {
                fraction,
                pixels: gpui::px(p),
            },
        };
        match self.basis {
            Some(basis) if self.scale != 0. => Length::VnCalcSize(gpui::VnCalcSize {
                basis,
                scale: self.scale,
                offset,
            }),
            _ => Length::Definite(offset),
        }
    }

    fn lerp(a: Self, b: Self, t: f32) -> Self {
        SizeForm {
            basis: a.basis.or(b.basis),
            scale: f32::interpolate(a.scale, b.scale, t),
            fraction: f32::interpolate(a.fraction, b.fraction, t),
            pixels: f32::interpolate(a.pixels, b.pixels, t),
        }
    }
}

fn is_sizing(p: &TransitionProperty) -> bool {
    use TransitionProperty::*;
    matches!(
        p,
        Width | Height | MinWidth | MinHeight | MaxWidth | MaxHeight
    )
}

/// Turns a pair of sizing slots into a pair that interpolates when one side is a `calc-size()`,
/// or, with `interpolate-size: allow-keywords`, `auto`. `None` leaves the pair as it was.
fn size_pair(
    from: &Slot,
    to: &Slot,
    p: &TransitionProperty,
    keywords: bool,
) -> Option<(Slot, Slot)> {
    if !is_sizing(p) {
        return None;
    }
    use TransitionProperty::*;
    let calc = |s: &Slot| matches!(s, Slot::Value(Animatable::Size(_)));
    // `auto` meets a `calc-size()` as `calc-size(auto, size)`, which needs no opt-in.
    let auto =
        matches!(p, Width | Height | MinWidth | MinHeight) && (keywords || calc(from) || calc(to));
    let lift = |s: &Slot| -> Option<SizeForm> {
        match *s {
            Slot::Value(Animatable::Size(form)) => Some(form),
            Slot::Value(Animatable::Pixels(px)) => Some(SizeForm::of(Length::Definite(px.into()))),
            Slot::Value(Animatable::Rems(r)) => Some(SizeForm::of(Length::Definite(r.into()))),
            Slot::Opaque(Opaque::Fraction(f)) => {
                Some(SizeForm::of(Length::Definite(DefiniteLength::Fraction(f))))
            }
            Slot::Opaque(Opaque::Calc(fraction, pixels)) => {
                Some(SizeForm::of(Length::Definite(DefiniteLength::Calc {
                    fraction,
                    pixels: gpui::px(pixels),
                })))
            }
            Slot::Opaque(Opaque::Auto) if auto => Some(SizeForm::of(Length::Auto)),
            Slot::Missing if auto => Some(SizeForm::of(Length::Auto)),
            _ => None,
        }
    };
    let sized = |s: &Slot| match s {
        Slot::Value(Animatable::Size(_)) => true,
        Slot::Opaque(Opaque::Auto) | Slot::Missing => auto,
        _ => false,
    };
    if !sized(from) && !sized(to) {
        return None;
    }
    let (a, b) = (lift(from)?, lift(to)?);
    if a.basis.is_some() && b.basis.is_some() && a.basis != b.basis {
        return None;
    }
    Some((
        Slot::Value(Animatable::Size(a)),
        Slot::Value(Animatable::Size(b)),
    ))
}

/// A longer `text-shadow` list snaps instead of interpolating.
const MAX_ANIMATED_TEXT_SHADOWS: usize = 4;

/// A `text-shadow` list as a `Copy` value, with the `color` its `currentColor` entries take when
/// one is interpolated against a concrete colour.
#[derive(Clone, Copy, Debug)]
struct TextShadows {
    shadows: [gpui::TextShadow; MAX_ANIMATED_TEXT_SHADOWS],
    len: usize,
    current: Hsla,
}

impl TextShadows {
    fn new(list: &[gpui::TextShadow], current: Hsla) -> Option<Self> {
        if list.len() > MAX_ANIMATED_TEXT_SHADOWS {
            return None;
        }
        let mut shadows = [gpui::TextShadow::default(); MAX_ANIMATED_TEXT_SHADOWS];
        shadows[..list.len()].copy_from_slice(list);
        Some(Self {
            shadows,
            len: list.len(),
            current,
        })
    }

    fn list(&self) -> &[gpui::TextShadow] {
        &self.shadows[..self.len]
    }
}

/// `current` is not part of the value: a change of `color` alone does not transition `text-shadow`.
impl PartialEq for TextShadows {
    fn eq(&self, other: &Self) -> bool {
        self.list() == other.list()
    }
}

/// A longer `box-shadow` list snaps instead of interpolating.
const MAX_ANIMATED_BOX_SHADOWS: usize = 6;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Shadow {
    color: Hsla,
    current_weight: f32,
    x: Pixels,
    y: Pixels,
    blur: Pixels,
    spread: Pixels,
    inset: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct BoxShadows {
    shadows: [Shadow; MAX_ANIMATED_BOX_SHADOWS],
    len: usize,
}

impl BoxShadows {
    fn new(list: &[gpui::BoxShadow]) -> Option<Self> {
        if list.len() > MAX_ANIMATED_BOX_SHADOWS {
            return None;
        }
        let mut shadows = [Shadow::default(); MAX_ANIMATED_BOX_SHADOWS];
        for (slot, s) in shadows.iter_mut().zip(list) {
            *slot = Shadow {
                color: s.color,
                current_weight: s.current_weight,
                x: s.offset.x,
                y: s.offset.y,
                blur: s.blur_radius,
                spread: s.spread_radius,
                inset: s.inset,
            };
        }
        Some(Self {
            shadows,
            len: list.len(),
        })
    }

    fn list(&self) -> Vec<gpui::BoxShadow> {
        self.shadows[..self.len]
            .iter()
            .map(|s| gpui::BoxShadow {
                current_weight: s.current_weight,
                color: s.color,
                offset: gpui::point(s.x, s.y),
                blur_radius: s.blur,
                spread_radius: s.spread,
                inset: s.inset,
            })
            .collect()
    }

    /// The shorter list is padded with transparent zero shadows of the longer one's `inset`, so
    /// only a pair that disagrees on `inset` at some index cannot interpolate.
    fn interpolates_with(&self, other: &Self) -> bool {
        (0..self.len.min(other.len)).all(|i| self.shadows[i].inset == other.shadows[i].inset)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Opaque {
    Auto,
    /// Known only once the box is placed; [`Animator::anchor_length`] takes it from there.
    Anchor,
    Fraction(f32),
    Calc(f32, f32),
    NonSolidFill,
    /// CSS does not interpolate `none` with a paint either, so the pair is discrete and snaps.
    UnpaintedSvg,
    /// A concrete `fill` / `stroke` colour. sk-tree draws it into the serialized `<svg>` document,
    /// which an overlay refinement cannot reach, so a change of one snaps (and says so).
    SvgColour(Hsla),
    /// A `text-shadow` list longer than [`MAX_ANIMATED_TEXT_SHADOWS`].
    LongTextShadowList,
    /// A `box-shadow` list longer than [`MAX_ANIMATED_BOX_SHADOWS`].
    LongBoxShadowList,
    /// `filter: url(#id)`, which interpolates with no list of functions.
    ReferencedFilter,
}

#[derive(Clone, Debug, PartialEq)]
enum Slot {
    Missing,
    Value(Animatable),
    Opaque(Opaque),
}

fn from_absolute(a: AbsoluteLength) -> Animatable {
    match a {
        AbsoluteLength::Pixels(p) => Animatable::Pixels(p),
        AbsoluteLength::Rems(r) => Animatable::Rems(r),
    }
}

fn to_absolute(v: &Animatable) -> Option<AbsoluteLength> {
    match *v {
        Animatable::Pixels(p) => Some(AbsoluteLength::Pixels(p)),
        Animatable::Rems(r) => Some(AbsoluteLength::Rems(r)),
        _ => None,
    }
}

fn slot_absolute(v: Option<AbsoluteLength>) -> Slot {
    v.map_or(Slot::Missing, |a| Slot::Value(from_absolute(a)))
}

fn slot_definite(v: Option<DefiniteLength>) -> Slot {
    match v {
        None => Slot::Missing,
        Some(DefiniteLength::Absolute(a)) => Slot::Value(from_absolute(a)),
        Some(DefiniteLength::Fraction(f)) => Slot::Opaque(Opaque::Fraction(f)),
        Some(DefiniteLength::Calc { fraction, pixels }) => {
            Slot::Opaque(Opaque::Calc(fraction, f32::from(pixels)))
        }
    }
}

fn slot_length(v: Option<Length>) -> Slot {
    match v {
        None => Slot::Missing,
        Some(Length::Auto) => Slot::Opaque(Opaque::Auto),
        pending if crate::anchor::is_pending(pending) => Slot::Opaque(Opaque::Anchor),
        Some(Length::Definite(d)) => slot_definite(Some(d)),
        Some(c @ Length::VnCalcSize(_)) => Slot::Value(Animatable::Size(SizeForm::of(c))),
    }
}

fn slot_shape(v: Option<gpui::CornerShape>) -> Slot {
    v.map_or(Slot::Missing, |s| Slot::Value(Animatable::CornerShape(s)))
}

fn slot_meshes(v: &Option<gpui::VnMeshLayers>) -> Slot {
    match v {
        Some(meshes) if !meshes.is_empty() => Slot::Value(Animatable::Meshes(meshes.clone())),
        _ => Slot::Missing,
    }
}

fn slot_color(v: Option<Hsla>) -> Slot {
    v.map_or(Slot::Missing, |c| Slot::Value(Animatable::Color(c)))
}

fn slot_text_shadow(r: &StyleRefinement, current: Hsla) -> Slot {
    match &r.text.text_shadow {
        None => Slot::Missing,
        Some(list) => TextShadows::new(list, current)
            .map_or(Slot::Opaque(Opaque::LongTextShadowList), |shadows| {
                Slot::Value(Animatable::TextShadows(shadows))
            }),
    }
}

fn slot_filters(list: &Option<Vec<gpui::VnFilterFunction>>, current: Hsla) -> Slot {
    list.as_ref().map_or(Slot::Missing, |list| {
        Slot::Value(Animatable::Filters(FilterList {
            functions: list.clone(),
            current,
        }))
    })
}

fn slot_box_shadow(r: &StyleRefinement) -> Slot {
    match &r.box_shadow {
        None => Slot::Missing,
        Some(list) => BoxShadows::new(list)
            .map_or(Slot::Opaque(Opaque::LongBoxShadowList), |shadows| {
                Slot::Value(Animatable::BoxShadows(shadows))
            }),
    }
}

fn declares_keyframe(step: &crate::Keyframe, p: &TransitionProperty) -> bool {
    match p {
        TransitionProperty::OutlineColor => step.outline.color.is_some(),
        TransitionProperty::OutlineWidth => step.outline.width.is_some(),
        TransitionProperty::OutlineOffset => step.outline.offset.is_some(),
        _ => slot_of(&step.style, p) != Slot::Missing,
    }
}

fn keyframe_slot(step: &crate::Keyframe, p: &TransitionProperty, base: &StyleRefinement) -> Slot {
    let r = &step.style;
    let current = || r.text.color.or(base.text.color).unwrap_or_else(gpui::black);
    match p {
        TransitionProperty::OutlineColor if step.outline.color == Some(None) => {
            slot_color(Some(current()))
        }
        TransitionProperty::BoxShadow => slot_box_shadow(r),
        TransitionProperty::TextShadow => slot_text_shadow(r, current()),
        TransitionProperty::Filter if step.filter_url => Slot::Opaque(Opaque::ReferencedFilter),
        TransitionProperty::Filter => slot_filters(&r.vn_filter, current()),
        _ => slot_of(r, p),
    }
}

fn slot_of(r: &StyleRefinement, p: &TransitionProperty) -> Slot {
    use TransitionProperty::*;
    match p {
        Opacity => r
            .opacity
            .map_or(Slot::Missing, |o| Slot::Value(Animatable::Number(o))),
        Color => slot_color(r.text.color),
        BackgroundColor => match &r.background {
            None => Slot::Missing,
            Some(gpui::Fill::Color(bg)) => match bg.as_solid() {
                Some(c) => Slot::Value(Animatable::Color(c)),
                None => Slot::Opaque(Opaque::NonSolidFill),
            },
        },
        BackgroundImage => slot_meshes(&r.vn_background_meshes),
        MaskImage => slot_meshes(&r.vn_mask_meshes),
        OutlineColor => slot_color(r.vn_outline.map(|ring| ring.color)),
        OutlineWidth => r.vn_outline.map_or(Slot::Missing, |ring| {
            Slot::Value(Animatable::Pixels(ring.width))
        }),
        OutlineOffset => r.vn_outline.map_or(Slot::Missing, |ring| {
            Slot::Value(Animatable::Pixels(ring.offset))
        }),
        BorderColor => {
            let side_colors = [
                &r.vn_border_colors.top,
                &r.vn_border_colors.right,
                &r.vn_border_colors.bottom,
                &r.vn_border_colors.left,
            ];
            if r.border_color.is_none() && side_colors.iter().all(|color| color.is_none()) {
                Slot::Missing
            } else {
                let fallback = r.border_color.unwrap_or_default();
                let colors = side_colors.map(|color| color.flatten().unwrap_or(fallback));
                if colors.iter().all(|color| *color == colors[0]) {
                    Slot::Value(Animatable::Color(colors[0]))
                } else {
                    Slot::Value(Animatable::BorderColors(colors))
                }
            }
        }
        TextDecorationColor => slot_color(
            r.text
                .underline
                .as_ref()
                .and_then(|u| u.color)
                .or_else(|| r.text.strikethrough.as_ref().and_then(|st| st.color)),
        ),
        TextShadow => slot_text_shadow(r, r.text.color.unwrap_or_else(gpui::black)),
        BoxShadow => slot_box_shadow(r),
        BackdropFilter => slot_filters(&r.vn_backdrop_filter, gpui::black()),
        Filter => slot_filters(&r.vn_filter, r.text.color.unwrap_or_else(gpui::black)),
        // A refinement carries no SVG paint; `slot_inherited` answers these from the node's
        // `Extras`.
        Fill | Stroke => Slot::Missing,
        Width => slot_length(r.size.width),
        Height => slot_length(r.size.height),
        MinWidth => slot_length(r.min_size.width),
        MinHeight => slot_length(r.min_size.height),
        MaxWidth => slot_length(r.max_size.width),
        MaxHeight => slot_length(r.max_size.height),
        PaddingTop => slot_definite(r.padding.top),
        PaddingRight => slot_definite(r.padding.right),
        PaddingBottom => slot_definite(r.padding.bottom),
        PaddingLeft => slot_definite(r.padding.left),
        MarginTop => slot_length(r.margin.top),
        MarginRight => slot_length(r.margin.right),
        MarginBottom => slot_length(r.margin.bottom),
        MarginLeft => slot_length(r.margin.left),
        Top => slot_length(r.inset.top),
        Right => slot_length(r.inset.right),
        Bottom => slot_length(r.inset.bottom),
        Left => slot_length(r.inset.left),
        BorderTopLeftRadius => slot_absolute(r.corner_radii.top_left),
        BorderTopRightRadius => slot_absolute(r.corner_radii.top_right),
        BorderBottomRightRadius => slot_absolute(r.corner_radii.bottom_right),
        BorderBottomLeftRadius => slot_absolute(r.corner_radii.bottom_left),
        CornerTopLeftShape => slot_shape(r.vn_corner_shapes.top_left),
        CornerTopRightShape => slot_shape(r.vn_corner_shapes.top_right),
        CornerBottomRightShape => slot_shape(r.vn_corner_shapes.bottom_right),
        CornerBottomLeftShape => slot_shape(r.vn_corner_shapes.bottom_left),
        BorderTopWidth => slot_absolute(r.border_widths.top),
        BorderRightWidth => slot_absolute(r.border_widths.right),
        BorderBottomWidth => slot_absolute(r.border_widths.bottom),
        BorderLeftWidth => slot_absolute(r.border_widths.left),
        Display => r.display.map_or(Slot::Missing, |display| {
            Slot::Value(Animatable::Display(display, r.vn_outer_display))
        }),
        ContentVisibility => r.vn_content_hidden.map_or(Slot::Missing, |hidden| {
            Slot::Value(Animatable::ContentHidden(hidden))
        }),
        Cursor => r
            .mouse_cursor
            .map_or(Slot::Missing, |v| Slot::Value(Animatable::Cursor(v))),
        FlexDirection => r
            .flex_direction
            .map_or(Slot::Missing, |v| Slot::Value(Animatable::FlexDirection(v))),
        FlexWrap => r
            .flex_wrap
            .map_or(Slot::Missing, |v| Slot::Value(Animatable::FlexWrap(v))),
        OverflowX => r
            .overflow
            .x
            .map_or(Slot::Missing, |o| Slot::Value(Animatable::Overflow(o))),
        OverflowY => r
            .overflow
            .y
            .map_or(Slot::Missing, |o| Slot::Value(Animatable::Overflow(o))),
        RowGap => slot_definite(r.gap.height),
        ColumnGap => slot_definite(r.gap.width),
        FontSize => slot_absolute(r.text.font_size),
        ObjectPosition => r.vn_object_position.map_or(Slot::Missing, |o| {
            Slot::Value(Animatable::ObjectPosition(o))
        }),
        // `auto` is 0 and `auto <ratio>` negative (the mapper's encoding); neither interpolates.
        AspectRatio => match r.aspect_ratio {
            None => Slot::Missing,
            Some(ratio) if ratio > 0.0 => Slot::Value(Animatable::Number(ratio.ln())),
            Some(_) => Slot::Opaque(Opaque::Auto),
        },
        Shading => r
            .vn_effect
            .clone()
            .map_or(Slot::Missing, |e| Slot::Value(Animatable::Effect(e))),
        Translate | Rotate | Scale | Transform => match p {
            Translate => r.vn_translate,
            Rotate => r.vn_rotate,
            Scale => r.vn_scale.map(|scale| TransformSpec {
                scale: scale.unwrap_or((1., 1.)),
                ..TransformSpec::IDENTITY
            }),
            _ => r.vn_transform,
        }
        .map_or(Slot::Missing, |t| Slot::Value(Animatable::Transform(t))),
        All | Other(_) => Slot::Missing,
    }
}

/// `color` is the one animatable property that inherits, so "this rung declares none" is the
/// parent's colour, not unset; the cascade threads it down (`ComputedStates::color`). Tailwind's
/// `transition-colors` on a wrapper relies on it.
fn slot_inherited(
    r: &StyleRefinement,
    p: &TransitionProperty,
    inherited: Option<Hsla>,
    extras: &crate::Extras,
) -> Slot {
    use TransitionProperty::*;
    match p {
        Color => match slot_of(r, p) {
            Slot::Missing => slot_color(inherited),
            slot => slot,
        },
        // `fill` / `stroke` live in `Extras`, and what they animate is the colour the sprite is
        // tinted with — which is the element's own `color`, because that is the only colour an SVG
        // has here.
        Fill => slot_paint(extras.fill, r.text.color.or(inherited)),
        Stroke => slot_paint(extras.stroke, r.text.color.or(inherited)),
        TextDecorationColor => match slot_of(r, p) {
            Slot::Missing if r.text.underline.is_some() || r.text.strikethrough.is_some() => {
                slot_color(r.text.color.or(inherited))
            }
            slot => slot,
        },
        BoxShadow => slot_box_shadow(r),
        TextShadow => slot_text_shadow(r, r.text.color.or(inherited).unwrap_or_else(gpui::black)),
        Filter if extras.filter_url().is_some() => Slot::Opaque(Opaque::ReferencedFilter),
        Filter => slot_filters(
            &r.vn_filter,
            r.text.color.or(inherited).unwrap_or_else(gpui::black),
        ),
        _ => slot_of(r, p),
    }
}

fn slot_paint(paint: Option<crate::SvgPaint>, color: Option<Hsla>) -> Slot {
    match paint {
        None => Slot::Missing,
        Some(crate::SvgPaint::None) => Slot::Opaque(Opaque::UnpaintedSvg),
        Some(crate::SvgPaint::Color(c)) => Slot::Opaque(Opaque::SvgColour(c)),
        Some(_) => slot_color(color),
    }
}

fn can_be_negative(p: &TransitionProperty) -> bool {
    use TransitionProperty::*;
    matches!(
        p,
        MarginTop | MarginRight | MarginBottom | MarginLeft | OutlineOffset
    )
}

fn install(r: &mut StyleRefinement, base: &StyleRefinement, p: &TransitionProperty, v: Animatable) {
    use TransitionProperty::*;
    // A curve that overshoots must not turn a size, a padding or a width of a border negative.
    let v = if can_be_negative(p) {
        v
    } else {
        match v {
            Animatable::Pixels(px) => Animatable::Pixels(px.max(gpui::px(0.0))),
            Animatable::Rems(rems) => Animatable::Rems(Rems(rems.0.max(0.0))),
            Animatable::Size(form) if form.basis.is_none() && form.fraction == 0.0 => {
                Animatable::Size(SizeForm {
                    pixels: form.pixels.max(0.0),
                    ..form
                })
            }
            v => v,
        }
    };
    let definite = || to_absolute(&v).map(DefiniteLength::Absolute);
    let length = || match v {
        Animatable::Size(form) => Some(form.length()),
        _ => to_absolute(&v).map(|a| Length::Definite(DefiniteLength::Absolute(a))),
    };
    let color = || match v {
        Animatable::Color(c) => Some(c),
        _ => None,
    };
    match p {
        Opacity => {
            if let Animatable::Number(n) = v {
                // CSS clamps the used value; an overshooting easing must not paint a negative or >1
                // alpha.
                r.opacity = Some(n.clamp(0.0, 1.0));
            }
        }
        Color => r.text.color = color(),
        BackgroundColor => r.background = color().map(|c| gpui::Fill::Color(c.into())),
        BackgroundImage | MaskImage => {
            if let Animatable::Meshes(meshes) = v {
                *(if *p == BackgroundImage {
                    &mut r.vn_background_meshes
                } else {
                    &mut r.vn_mask_meshes
                }) = Some(meshes);
            }
        }
        OutlineColor | OutlineWidth | OutlineOffset => {
            if let Some(mut ring) = r.vn_outline.or(base.vn_outline) {
                match (p, v) {
                    (OutlineColor, Animatable::Color(c)) => ring.color = c,
                    (OutlineWidth, Animatable::Pixels(w)) => ring.width = w.max(gpui::px(0.)),
                    (OutlineOffset, Animatable::Pixels(d)) => ring.offset = d,
                    _ => return,
                }
                r.vn_outline = Some(ring);
            }
        }
        BorderColor => match v {
            Animatable::BorderColors(colors) => {
                r.border_color = Some(colors[0]);
                r.vn_border_colors.top = Some(Some(colors[0]));
                r.vn_border_colors.right = Some(Some(colors[1]));
                r.vn_border_colors.bottom = Some(Some(colors[2]));
                r.vn_border_colors.left = Some(Some(colors[3]));
            }
            Animatable::Color(color) => {
                r.border_color = Some(color);
                r.vn_border_colors = gpui::EdgesRefinement {
                    top: Some(None),
                    right: Some(None),
                    bottom: Some(None),
                    left: Some(None),
                };
            }
            _ => {}
        },
        // The decoration is a whole struct in gpui: carry a complete one (thickness, waviness and
        // offset from the base, colour replaced), since a bare `UnderlineStyle { color }` would
        // paint a hairline.
        TextDecorationColor => {
            if let Some(c) = color() {
                if let Some(mut u) = r
                    .text
                    .underline
                    .clone()
                    .or_else(|| base.text.underline.clone())
                {
                    u.color = Some(c);
                    r.text.underline = Some(u);
                }
                if let Some(mut st) = r
                    .text
                    .strikethrough
                    .clone()
                    .or_else(|| base.text.strikethrough.clone())
                {
                    st.color = Some(c);
                    r.text.strikethrough = Some(st);
                }
            }
        }
        TextShadow => {
            if let Animatable::TextShadows(shadows) = v {
                r.text.text_shadow = Some(shadows.list().to_vec());
            }
        }
        BoxShadow => {
            if let Animatable::BoxShadows(shadows) = v {
                r.box_shadow = Some(shadows.list());
            }
        }
        BackdropFilter => {
            if let Animatable::Filters(filters) = v {
                r.vn_backdrop_filter = Some(filters.functions);
            }
        }
        Filter => {
            if let Animatable::Filters(filters) = v {
                r.vn_filter = Some(filters.functions);
            }
        }
        Fill | Stroke => r.text.color = color().or(r.text.color),
        Width => r.size.width = length(),
        Height => r.size.height = length(),
        MinWidth => r.min_size.width = length(),
        MinHeight => r.min_size.height = length(),
        MaxWidth => r.max_size.width = length(),
        MaxHeight => r.max_size.height = length(),
        PaddingTop => r.padding.top = definite(),
        PaddingRight => r.padding.right = definite(),
        PaddingBottom => r.padding.bottom = definite(),
        PaddingLeft => r.padding.left = definite(),
        MarginTop => r.margin.top = length(),
        MarginRight => r.margin.right = length(),
        MarginBottom => r.margin.bottom = length(),
        MarginLeft => r.margin.left = length(),
        Top => r.inset.top = length(),
        Right => r.inset.right = length(),
        Bottom => r.inset.bottom = length(),
        Left => r.inset.left = length(),
        BorderTopLeftRadius => r.corner_radii.top_left = to_absolute(&v),
        BorderTopRightRadius => r.corner_radii.top_right = to_absolute(&v),
        BorderBottomRightRadius => r.corner_radii.bottom_right = to_absolute(&v),
        BorderBottomLeftRadius => r.corner_radii.bottom_left = to_absolute(&v),
        CornerTopLeftShape
        | CornerTopRightShape
        | CornerBottomRightShape
        | CornerBottomLeftShape => {
            if let Animatable::CornerShape(shape) = v {
                let s = &mut r.vn_corner_shapes;
                *match p {
                    CornerTopLeftShape => &mut s.top_left,
                    CornerTopRightShape => &mut s.top_right,
                    CornerBottomRightShape => &mut s.bottom_right,
                    _ => &mut s.bottom_left,
                } = Some(shape);
            }
        }
        BorderTopWidth => r.border_widths.top = to_absolute(&v),
        BorderRightWidth => r.border_widths.right = to_absolute(&v),
        BorderBottomWidth => r.border_widths.bottom = to_absolute(&v),
        BorderLeftWidth => r.border_widths.left = to_absolute(&v),
        Display => {
            if let Animatable::Display(display, outer) = v {
                r.display = Some(display);
                r.vn_outer_display = outer;
            }
        }
        ContentVisibility => {
            if let Animatable::ContentHidden(hidden) = v {
                r.vn_content_hidden = Some(hidden);
            }
        }
        Cursor => {
            if let Animatable::Cursor(cursor) = v {
                r.mouse_cursor = Some(cursor);
            }
        }
        FlexDirection => {
            if let Animatable::FlexDirection(direction) = v {
                r.flex_direction = Some(direction);
            }
        }
        FlexWrap => {
            if let Animatable::FlexWrap(wrap) = v {
                r.flex_wrap = Some(wrap);
            }
        }
        OverflowX | OverflowY => {
            if let Animatable::Overflow(o) = v {
                if matches!(p, OverflowX) {
                    r.overflow.x = Some(o);
                } else {
                    r.overflow.y = Some(o);
                }
            }
        }
        RowGap => r.gap.height = definite(),
        ColumnGap => r.gap.width = definite(),
        FontSize => r.text.font_size = to_absolute(&v),
        ObjectPosition => {
            if let Animatable::ObjectPosition(o) = v {
                r.vn_object_position = Some(o);
            }
        }
        AspectRatio => {
            if let Animatable::Number(log) = v {
                r.aspect_ratio = Some(log.exp());
            }
        }
        Shading => match v {
            Animatable::Effect(spec) => {
                r.vn_effect = Some(spec);
                r.vn_effect_fade = None;
            }
            Animatable::EffectFade(from, to, progress) => {
                r.vn_effect = Some(to);
                r.vn_effect_fade = Some(EffectCrossFade { from, progress });
            }
            _ => {}
        },
        Translate | Rotate | Scale | Transform => {
            if let Animatable::Transform(spec) = v {
                match p {
                    Translate => r.vn_translate = Some(spec),
                    Rotate => r.vn_rotate = Some(spec),
                    Scale => r.vn_scale = Some(Some(spec.scale)),
                    _ => r.vn_transform = Some(spec),
                }
            }
        }
        All | Other(_) => {}
    }
}

fn clear(r: &mut StyleRefinement, p: &TransitionProperty) {
    use TransitionProperty::*;
    match p {
        Opacity => r.opacity = None,
        Color => r.text.color = None,
        TextShadow => r.text.text_shadow = None,
        BoxShadow => r.box_shadow = None,
        BackdropFilter => r.vn_backdrop_filter = None,
        Filter => r.vn_filter = None,
        // The whole line is one gpui field: without its colour, a removed line would paint a hairline
        // and a line the rung adds the text colour. One a rung does colour therefore snaps.
        TextDecorationColor => {}
        // Take a transitioned property out of a state rung so gpui cannot snap it.
        // `fill`/`stroke` paint `color`, which only `transition: color` may animate, so stripping
        // it here would leave a hover colour painted by nobody.
        Fill | Stroke => {}
        BackgroundColor => r.background = None,
        BackgroundImage => r.vn_background_meshes = None,
        MaskImage => r.vn_mask_meshes = None,
        OutlineColor | OutlineWidth | OutlineOffset => r.vn_outline = None,
        BorderColor => {
            r.border_color = None;
            r.vn_border_colors = Default::default();
        }
        Width => r.size.width = None,
        Height => r.size.height = None,
        MinWidth => r.min_size.width = None,
        MinHeight => r.min_size.height = None,
        MaxWidth => r.max_size.width = None,
        MaxHeight => r.max_size.height = None,
        PaddingTop => r.padding.top = None,
        PaddingRight => r.padding.right = None,
        PaddingBottom => r.padding.bottom = None,
        PaddingLeft => r.padding.left = None,
        MarginTop => r.margin.top = None,
        MarginRight => r.margin.right = None,
        MarginBottom => r.margin.bottom = None,
        MarginLeft => r.margin.left = None,
        Top => r.inset.top = None,
        Right => r.inset.right = None,
        Bottom => r.inset.bottom = None,
        Left => r.inset.left = None,
        BorderTopLeftRadius => r.corner_radii.top_left = None,
        BorderTopRightRadius => r.corner_radii.top_right = None,
        BorderBottomRightRadius => r.corner_radii.bottom_right = None,
        BorderBottomLeftRadius => r.corner_radii.bottom_left = None,
        CornerTopLeftShape => r.vn_corner_shapes.top_left = None,
        CornerTopRightShape => r.vn_corner_shapes.top_right = None,
        CornerBottomRightShape => r.vn_corner_shapes.bottom_right = None,
        CornerBottomLeftShape => r.vn_corner_shapes.bottom_left = None,
        BorderTopWidth => r.border_widths.top = None,
        BorderRightWidth => r.border_widths.right = None,
        BorderBottomWidth => r.border_widths.bottom = None,
        BorderLeftWidth => r.border_widths.left = None,
        Display => {
            r.display = None;
            r.vn_outer_display = None;
        }
        ContentVisibility => r.vn_content_hidden = None,
        Cursor => r.mouse_cursor = None,
        FlexDirection => r.flex_direction = None,
        FlexWrap => r.flex_wrap = None,
        OverflowX => r.overflow.x = None,
        OverflowY => r.overflow.y = None,
        RowGap => r.gap.height = None,
        ColumnGap => r.gap.width = None,
        FontSize => r.text.font_size = None,
        ObjectPosition => r.vn_object_position = None,
        AspectRatio => r.aspect_ratio = None,
        Shading => {
            r.vn_effect = None;
            r.vn_effect_fade = None;
        }
        Translate => r.vn_translate = None,
        Rotate => r.vn_rotate = None,
        Scale => r.vn_scale = None,
        Transform => r.vn_transform = None,
        All | Other(_) => {}
    }
}

fn copy_property(dst: &mut StyleRefinement, src: &StyleRefinement, p: &TransitionProperty) {
    use TransitionProperty::*;
    match p {
        Opacity => dst.opacity = src.opacity,
        Color => dst.text.color = src.text.color,
        TextDecorationColor => {
            dst.text.underline = src.text.underline.clone();
            dst.text.strikethrough = src.text.strikethrough.clone();
        }
        TextShadow => dst.text.text_shadow = src.text.text_shadow.clone(),
        BoxShadow => dst.box_shadow = src.box_shadow.clone(),
        BackdropFilter => dst.vn_backdrop_filter = src.vn_backdrop_filter.clone(),
        Filter => dst.vn_filter = src.vn_filter.clone(),
        Fill | Stroke => {}
        BackgroundColor => dst.background = src.background.clone(),
        BackgroundImage => dst.vn_background_meshes = src.vn_background_meshes.clone(),
        MaskImage => dst.vn_mask_meshes = src.vn_mask_meshes.clone(),
        OutlineColor | OutlineWidth | OutlineOffset => dst.vn_outline = src.vn_outline,
        BorderColor => {
            dst.border_color = src.border_color;
            dst.vn_border_colors = src.vn_border_colors.clone();
        }
        Width => dst.size.width = src.size.width,
        Height => dst.size.height = src.size.height,
        MinWidth => dst.min_size.width = src.min_size.width,
        MinHeight => dst.min_size.height = src.min_size.height,
        MaxWidth => dst.max_size.width = src.max_size.width,
        MaxHeight => dst.max_size.height = src.max_size.height,
        PaddingTop => dst.padding.top = src.padding.top,
        PaddingRight => dst.padding.right = src.padding.right,
        PaddingBottom => dst.padding.bottom = src.padding.bottom,
        PaddingLeft => dst.padding.left = src.padding.left,
        MarginTop => dst.margin.top = src.margin.top,
        MarginRight => dst.margin.right = src.margin.right,
        MarginBottom => dst.margin.bottom = src.margin.bottom,
        MarginLeft => dst.margin.left = src.margin.left,
        Top => dst.inset.top = src.inset.top,
        Right => dst.inset.right = src.inset.right,
        Bottom => dst.inset.bottom = src.inset.bottom,
        Left => dst.inset.left = src.inset.left,
        BorderTopLeftRadius => dst.corner_radii.top_left = src.corner_radii.top_left,
        BorderTopRightRadius => dst.corner_radii.top_right = src.corner_radii.top_right,
        BorderBottomRightRadius => dst.corner_radii.bottom_right = src.corner_radii.bottom_right,
        BorderBottomLeftRadius => dst.corner_radii.bottom_left = src.corner_radii.bottom_left,
        CornerTopLeftShape => dst.vn_corner_shapes.top_left = src.vn_corner_shapes.top_left,
        CornerTopRightShape => dst.vn_corner_shapes.top_right = src.vn_corner_shapes.top_right,
        CornerBottomRightShape => {
            dst.vn_corner_shapes.bottom_right = src.vn_corner_shapes.bottom_right
        }
        CornerBottomLeftShape => {
            dst.vn_corner_shapes.bottom_left = src.vn_corner_shapes.bottom_left
        }
        BorderTopWidth => dst.border_widths.top = src.border_widths.top,
        BorderRightWidth => dst.border_widths.right = src.border_widths.right,
        BorderBottomWidth => dst.border_widths.bottom = src.border_widths.bottom,
        BorderLeftWidth => dst.border_widths.left = src.border_widths.left,
        Display => {
            dst.display = src.display;
            dst.vn_outer_display = src.vn_outer_display;
        }
        ContentVisibility => dst.vn_content_hidden = src.vn_content_hidden,
        Cursor => dst.mouse_cursor = src.mouse_cursor,
        FlexDirection => dst.flex_direction = src.flex_direction,
        FlexWrap => dst.flex_wrap = src.flex_wrap,
        OverflowX => dst.overflow.x = src.overflow.x,
        OverflowY => dst.overflow.y = src.overflow.y,
        RowGap => dst.gap.height = src.gap.height,
        ColumnGap => dst.gap.width = src.gap.width,
        FontSize => dst.text.font_size = src.text.font_size,
        ObjectPosition => dst.vn_object_position = src.vn_object_position,
        AspectRatio => dst.aspect_ratio = src.aspect_ratio,
        Shading => {
            dst.vn_effect = src.vn_effect.clone();
            dst.vn_effect_fade = src.vn_effect_fade.clone();
        }
        Translate => dst.vn_translate = src.vn_translate,
        Rotate => dst.vn_rotate = src.vn_rotate,
        Scale => dst.vn_scale = src.vn_scale,
        Transform => dst.vn_transform = src.vn_transform,
        All | Other(_) => {}
    }
}

#[derive(Default, PartialEq)]
struct Hold {
    style: StyleRefinement,
    /// The element's colour in the state, for a shadow in `currentColor`: a `color` with no
    /// transition is not in `style`.
    color: Option<Hsla>,
}

impl Hold {
    /// [`slot_inherited`] for `r`, a style with this hold over it.
    fn slot(
        &self,
        r: &StyleRefinement,
        p: &TransitionProperty,
        inherited: Option<Hsla>,
        extras: &crate::Extras,
    ) -> Slot {
        match (p, self.color) {
            (TransitionProperty::TextShadow, Some(color)) => slot_text_shadow(r, color),
            (TransitionProperty::Filter, Some(color)) if extras.filter_url().is_none() => {
                slot_filters(&r.vn_filter, color)
            }
            _ => slot_inherited(r, p, inherited, extras),
        }
    }
}

fn refined(base: &StyleRefinement, over: &StyleRefinement) -> StyleRefinement {
    use gpui::Refineable as _;
    let mut style = base.clone();
    style.refine(over);
    style
}

pub fn strip_transitioned(
    rung: &StyleRefinement,
    transitions: &[TransitionSpec],
) -> Option<StyleRefinement> {
    if transitions.is_empty() {
        return None;
    }
    let properties = covered(transitions);
    let mut out = rung.clone();
    let mut touched = false;
    for p in &properties {
        if !matches!(slot_of(rung, p), Slot::Missing) {
            clear(&mut out, p);
            touched = true;
        }
    }
    touched.then_some(out)
}

fn initial(p: &TransitionProperty) -> Option<Animatable> {
    use TransitionProperty::*;
    match p {
        Opacity => Some(Animatable::Number(1.0)),
        BackgroundColor => Some(Animatable::Color(Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: 0.0,
        })),
        PaddingTop
        | PaddingRight
        | PaddingBottom
        | PaddingLeft
        | MarginTop
        | MarginRight
        | MarginBottom
        | MarginLeft
        | Top
        | Right
        | Bottom
        | Left
        | BorderTopLeftRadius
        | BorderTopRightRadius
        | BorderBottomRightRadius
        | BorderBottomLeftRadius
        | OutlineOffset
        | OutlineWidth
        | BorderTopWidth
        | BorderRightWidth
        | BorderBottomWidth
        | BorderLeftWidth
        | RowGap
        | ColumnGap => Some(Animatable::Pixels(Pixels::from(0.0))),
        Display => Some(Animatable::Display(gpui::Display::default(), None)),
        ContentVisibility => Some(Animatable::ContentHidden(false)),
        Cursor => Some(Animatable::Cursor(gpui::CursorStyle::Arrow)),
        FlexDirection => Some(Animatable::FlexDirection(gpui::FlexDirection::Row)),
        FlexWrap => Some(Animatable::FlexWrap(gpui::FlexWrap::NoWrap)),
        OverflowX | OverflowY => Some(Animatable::Overflow(gpui::Overflow::Visible)),
        Translate | Rotate | Scale | Transform => {
            Some(Animatable::Transform(TransformSpec::IDENTITY))
        }
        ObjectPosition => Some(Animatable::ObjectPosition(gpui::ObjectPosition::default())),
        CornerTopLeftShape
        | CornerTopRightShape
        | CornerBottomRightShape
        | CornerBottomLeftShape => Some(Animatable::CornerShape(gpui::CornerShape::ROUND)),
        Shading => Some(Animatable::Effect(EffectSpec::NONE)),
        TextShadow => TextShadows::new(&[], gpui::black()).map(Animatable::TextShadows),
        BoxShadow => BoxShadows::new(&[]).map(Animatable::BoxShadows),
        BackdropFilter | Filter => Some(Animatable::Filters(FilterList {
            functions: Vec::new(),
            current: gpui::black(),
        })),
        _ => None,
    }
}

fn unify(a: Animatable, b: Animatable) -> Option<(Animatable, Animatable)> {
    use Animatable::*;
    match (&a, &b) {
        (Number(_), Number(_))
        | (Color(_), Color(_))
        | (Pixels(_), Pixels(_))
        | (Rems(_), Rems(_)) => Some((a, b)),
        (BorderColors(_), BorderColors(_)) => Some((a, b)),
        (Color(color), BorderColors(colors)) => {
            Some((BorderColors([*color; 4]), BorderColors(*colors)))
        }
        (BorderColors(colors), Color(color)) => {
            Some((BorderColors(*colors), BorderColors([*color; 4])))
        }
        (Effect(_), Effect(_)) | (EffectFade(..), Effect(_)) => Some((a, b)),
        (Transform(_), Transform(_)) => Some((a, b)),
        (Filters(x), Filters(y)) if x.interpolates_with(y) => Some((a, b)),
        (ObjectPosition(_), ObjectPosition(_)) => Some((a, b)),
        (CornerShape(_), CornerShape(_)) => Some((a, b)),
        (Meshes(from), Meshes(to)) => Some((Meshes(crate::mapper::matched_meshes(from, to)?), b)),
        (TextShadows(_), TextShadows(_)) => Some((a, b)),
        (BoxShadows(x), BoxShadows(y)) if x.interpolates_with(y) => Some((a, b)),
        (Size(x), Size(y)) if x.basis.is_none() || y.basis.is_none() || x.basis == y.basis => {
            Some((a, b))
        }
        (Pixels(p), Rems(r)) if r.0 == 0.0 => Some((Pixels(*p), Pixels(gpui::Pixels::from(0.0)))),
        (Pixels(p), Rems(r)) if p.as_f32() == 0.0 => Some((Rems(gpui::Rems(0.0)), Rems(*r))),
        (Rems(r), Pixels(p)) if p.as_f32() == 0.0 => Some((Rems(*r), Rems(gpui::Rems(0.0)))),
        (Rems(r), Pixels(p)) if r.0 == 0.0 => Some((Pixels(gpui::Pixels::from(0.0)), Pixels(*p))),
        _ => None,
    }
}

fn keyframe_pair(
    from: Slot,
    to: Slot,
    t: f32,
    out: &mut StyleRefinement,
    base: &StyleRefinement,
    property: &TransitionProperty,
) -> Option<(Animatable, Animatable)> {
    let value = match (from, to) {
        (Slot::Value(a), Slot::Value(b)) => {
            if let Some(pair) = unify(a.clone(), b.clone()) {
                return Some(pair);
            }
            if t < 0.5 {
                a
            } else {
                b
            }
        }
        (Slot::Value(v), _) | (_, Slot::Value(v)) => v,
        _ => return None,
    };
    install(out, base, property, value);
    None
}

fn lerp(from: Animatable, to: Animatable, t: f32) -> Animatable {
    use Animatable::*;
    match (from, to) {
        (Number(a), Number(b)) => Number(f32::interpolate(a, b, t)),
        (Color(a), Color(b)) => Color(lerp_color(a, b, t)),
        (BorderColors(a), BorderColors(b)) => BorderColors(std::array::from_fn(|index| {
            lerp_color(a[index], b[index], t)
        })),
        (Pixels(a), Pixels(b)) => Pixels(gpui::Pixels::interpolate(a, b, t)),
        (Rems(a), Rems(b)) => Rems(gpui::Rems::interpolate(a, b, t)),
        (Effect(a), Effect(b)) if a.interpolates_with(&b) => Effect(lerp_effect(a, b, t)),
        (Effect(a), Effect(b)) => EffectFade(a, b, t),
        // Retargeted mid-fade: back to (or on to) one of the two keeps fading from where it was;
        // a third effect fades in over the one showing more.
        (EffectFade(x, y, s), Effect(c)) if c.interpolates_with(&y) => {
            EffectFade(x, lerp_effect(y, c, t), s + (1.0 - s) * t)
        }
        (EffectFade(x, y, s), Effect(c)) if c.interpolates_with(&x) => {
            EffectFade(y, lerp_effect(x, c, t), (1.0 - s) + s * t)
        }
        (EffectFade(x, y, s), Effect(c)) => {
            lerp(Effect(if s >= 0.5 { y } else { x }), Effect(c), t)
        }
        (Transform(a), Transform(b)) => Transform(a.interpolate(b, t)),
        (Filters(a), Filters(b)) => Filters(a.lerp(b, t)),
        (ObjectPosition(a), ObjectPosition(b)) => ObjectPosition(gpui::ObjectPosition {
            x_fraction: f32::interpolate(a.x_fraction, b.x_fraction, t),
            x_offset: gpui::Pixels::interpolate(a.x_offset, b.x_offset, t),
            y_fraction: f32::interpolate(a.y_fraction, b.y_fraction, t),
            y_offset: gpui::Pixels::interpolate(a.y_offset, b.y_offset, t),
        }),
        (CornerShape(a), CornerShape(b)) => CornerShape(a.interpolate(b, t)),
        (Meshes(a), Meshes(b)) => Meshes(a.vn_lerp(&b, t).unwrap_or(b)),
        (TextShadows(a), TextShadows(b)) => TextShadows(lerp_text_shadows(a, b, t)),
        (BoxShadows(a), BoxShadows(b)) => BoxShadows(lerp_box_shadows(a, b, t)),
        (Size(a), Size(b)) => Size(SizeForm::lerp(a, b, t)),
        (_, to) => to,
    }
}

/// CSS pads the shorter list with transparent shadows at zero offset and blur.
fn lerp_text_shadows(from: TextShadows, to: TextShadows, t: f32) -> TextShadows {
    let len = from.len.max(to.len);
    let mut out = to;
    out.len = len;
    for index in 0..len {
        let pick = |shadows: &TextShadows, other: &TextShadows| match shadows.list().get(index) {
            Some(shadow) => (*shadow, shadow.color.unwrap_or(shadows.current)),
            None => {
                let color = other.list()[index]
                    .color
                    .unwrap_or(other.current)
                    .opacity(0.0);
                (gpui::TextShadow::default(), color)
            }
        };
        let (a, a_color) = pick(&from, &to);
        let (b, b_color) = pick(&to, &from);
        out.shadows[index] = gpui::TextShadow {
            color: match (from.list().get(index), to.list().get(index)) {
                (Some(x), Some(y)) if x.color.is_none() && y.color.is_none() => None,
                _ => Some(lerp_color(a_color, b_color, t)),
            },
            offset: gpui::point(
                Pixels::interpolate(a.offset.x, b.offset.x, t),
                Pixels::interpolate(a.offset.y, b.offset.y, t),
            ),
            blur_radius: Pixels::interpolate(a.blur_radius, b.blur_radius, t).max(gpui::px(0.)),
        };
    }
    out
}

fn lerp_box_shadows(from: BoxShadows, to: BoxShadows, t: f32) -> BoxShadows {
    let len = from.len.max(to.len);
    let mut out = to;
    out.len = len;
    for index in 0..len {
        let pad = |longer: &BoxShadows| {
            let s = longer.shadows[index];
            Shadow {
                color: s.color.opacity(0.0),
                inset: s.inset,
                ..Shadow::default()
            }
        };
        let a = if index < from.len {
            from.shadows[index]
        } else {
            pad(&to)
        };
        let b = if index < to.len {
            to.shadows[index]
        } else {
            pad(&from)
        };
        let px = |x: Pixels, y: Pixels| Pixels::interpolate(x, y, t);
        let current_weight = f32::interpolate(a.current_weight, b.current_weight, t);
        // Keep the fixed part normalized so interrupted transitions can interpolate it again.
        let fixed_t = if current_weight == 1. {
            0.
        } else {
            t * (1. - b.current_weight) / (1. - current_weight)
        };
        out.shadows[index] = Shadow {
            current_weight,
            color: lerp_color(a.color, b.color, fixed_t),
            x: px(a.x, b.x),
            y: px(a.y, b.y),
            blur: px(a.blur, b.blur).max(gpui::px(0.)),
            spread: px(a.spread, b.spread),
            inset: b.inset,
        };
    }
    out
}

fn lerp_effect(a: EffectSpec, mut b: EffectSpec, t: f32) -> EffectSpec {
    if let (Some(from), Some(to)) = (&a.palette, &mut b.palette) {
        if from.lists == to.lists && from.stops != to.stops {
            let out = std::sync::Arc::make_mut(to);
            for (slot, range) in &out.lists {
                let slot = usize::from(*slot);
                let target = &mut out.stops[range.clone()];
                let source = &from.stops[range.clone()];
                if a.params[slot] == b.params[slot] {
                    for (left, right) in source.iter().zip(target) {
                        for (a, b) in left.iter().zip(right.iter_mut()) {
                            *b = f32::interpolate(*a, *b, t);
                        }
                        right[3] = right[3].clamp(0., 1.);
                    }
                } else if t < 0.5 {
                    target.copy_from_slice(source);
                }
            }
        }
    }
    for (slot, value) in b.params.iter_mut().enumerate() {
        if b.discrete_mask & (1 << slot) == 0 {
            *value = f32::interpolate(a.params[slot], *value, t);
        } else if t < 0.5 {
            *value = a.params[slot];
        }
    }
    // Keep repainting for as long as EITHER endpoint wants to, or an animated grain would freeze
    // the moment a transition starts.
    b.animated |= a.animated;
    b
}

fn lerp_color(from: Hsla, to: Hsla, t: f32) -> Hsla {
    from.mix_premultiplied(to, t)
}

#[derive(Clone, Debug)]
struct Track {
    property: TransitionProperty,
    from: Animatable,
    to: Animatable,
    clock: TransitionClock,
}

#[derive(Clone, Debug)]
struct TransitionClock {
    start: Instant,
    delay: Delay,
    duration: Duration,
    easing: Easing,
    /// Set for a `spring()` over a value with parts; `duration` is then the time it settles in.
    spring: Option<Box<SpringRun>>,
    started: bool,
}

impl TransitionClock {
    /// `velocity` is what the value moves with now, per second; only a spring takes it over.
    fn new<T: Parts>(
        spec: &TransitionSpec,
        now: Instant,
        from: &T,
        to: &T,
        velocity: Vec<f32>,
        device_scale: f32,
    ) -> Self {
        let mut clock = TransitionClock {
            start: now,
            delay: spec.delay,
            duration: spec.easing.run_time(spec.duration),
            easing: spec.easing,
            spring: None,
            started: false,
        };
        // The value stands still while a delay runs, so there is no speed left to carry over.
        let velocity = if spec.delay.wait().is_zero() {
            velocity
        } else {
            Vec::new()
        };
        if let Some((run, duration)) = SpringRun::start(spec, from, to, velocity, device_scale) {
            clock.duration = duration;
            clock.spring = Some(Box::new(run));
        }
        clock
    }

    /// The share of the way covered at `now`, past 1 where the curve overshoots.
    fn fraction(&self, now: Instant) -> f32 {
        let Some(active) = self.elapsed(now) else {
            return 0.0;
        };
        if active >= self.duration {
            return 1.0;
        }
        match &self.spring {
            Some(run) => run.fraction(active),
            None => self
                .easing
                .eval(active.as_secs_f32() / self.duration.as_secs_f32()),
        }
    }

    fn value<T: Parts>(&self, from: &T, to: &T, now: Instant) -> T {
        let mixed = T::mix(from, to, self.fraction(now));
        match (&self.spring, self.elapsed(now)) {
            (Some(run), Some(active)) if active < self.duration => {
                run.carried(mixed, from, to, active)
            }
            _ => mixed,
        }
    }

    /// Per part and second; empty while the value stands still.
    fn velocity<T: Parts>(&self, from: &T, to: &T, now: Instant) -> Vec<f32> {
        match self.elapsed(now) {
            Some(active) if active < self.duration => match &self.spring {
                Some(run) => run.velocity(from, to, active),
                None => {
                    let duration = self.duration.as_secs_f64();
                    let rate = self.easing.slope(active.as_secs_f64() / duration) / duration;
                    spring::differences(from, to)
                        .into_iter()
                        .map(|(a, b)| (rate * f64::from(b.value - a.value)) as f32)
                        .collect()
                }
            },
            _ => Vec::new(),
        }
    }

    pub fn end(&self) -> Instant {
        self.start + self.delay.end_after(self.duration).unwrap_or(self.duration)
    }

    fn elapsed(&self, now: Instant) -> Option<Duration> {
        self.delay.active(now.saturating_duration_since(self.start))
    }

    fn event(&self, node: u32, name: &str, kind: AnimEventKind, elapsed: Duration) -> AnimEvent {
        AnimEvent {
            node,
            kind,
            name: name.to_owned(),
            elapsed: elapsed.min(self.duration).as_secs_f32(),
        }
    }

    fn advance(
        &mut self,
        node: u32,
        name: &str,
        now: Instant,
        events: &mut Vec<AnimEvent>,
    ) -> bool {
        if !self.started && self.elapsed(now).is_some() {
            self.started = true;
            events.push(self.event(
                node,
                name,
                AnimEventKind::TransitionStart,
                self.delay.skip(),
            ));
        }
        if now >= self.end() {
            events.push(self.event(node, name, AnimEventKind::TransitionEnd, self.duration));
            return false;
        }
        true
    }

    pub(super) fn cancel(
        &mut self,
        node: u32,
        name: &str,
        now: Instant,
        events: &mut Vec<AnimEvent>,
    ) {
        if self.advance(node, name, now, events) {
            events.push(self.event(
                node,
                name,
                AnimEventKind::TransitionCancel,
                self.elapsed(now).unwrap_or_default(),
            ));
        }
    }
}

impl Track {
    fn value(&self, now: Instant) -> Animatable {
        if now.saturating_duration_since(self.clock.start) < self.clock.delay.wait() {
            return self.from.clone();
        }
        match (&self.from, &self.to) {
            (Animatable::Display(gpui::Display::None, _), Animatable::Display(..))
            | (Animatable::ContentHidden(true), Animatable::ContentHidden(false)) => {
                self.to.clone()
            }
            (Animatable::Display(..), Animatable::Display(gpui::Display::None, _))
            | (Animatable::ContentHidden(false), Animatable::ContentHidden(true)) => {
                if self.finished(now) {
                    self.to.clone()
                } else {
                    self.from.clone()
                }
            }
            _ if self.property.is_discrete() => {
                if self.clock.fraction(now) < 0.5 {
                    self.from.clone()
                } else {
                    self.to.clone()
                }
            }
            _ => self.clock.value(&self.from, &self.to, now),
        }
    }

    fn velocity(&self, now: Instant) -> Vec<f32> {
        self.clock.velocity(&self.from, &self.to, now)
    }

    fn end(&self) -> Instant {
        self.clock.end()
    }

    fn cancel(&mut self, node: u32, now: Instant, events: &mut Vec<AnimEvent>) {
        self.clock.cancel(node, self.property.name(), now, events);
    }

    fn finished(&self, now: Instant) -> bool {
        now >= self.end()
    }
}

#[derive(Default)]
pub struct Animator {
    nodes: HashMap<u32, Vec<Track>>,
    anims: HashMap<u32, Vec<AnimRun>>,
    variables: HashMap<u32, custom::Transitions>,
    inherited_sources: HashSet<u32>,
    registered_samples: RefCell<
        HashMap<
            u32,
            (
                Instant,
                Rc<(StyleRefinement, crate::Extras, Rc<crate::Vars>)>,
            ),
        >,
    >,
    events: Vec<AnimEvent>,
    /// The held value of a settled state-driven track: the host strips the transitioned properties
    /// out of the rung it hands gpui, so this is all that keeps the hovered value on screen.
    states: HashMap<u32, Hold>,
    scripts: HashMap<u32, Vec<script::ScriptAnim>>,
    script_nodes: HashMap<u32, u32>,
    /// A script animation's clock is in timeline milliseconds, so without it nothing a script
    /// started can be sampled.
    timeline_origin: Option<Instant>,
    warned: HashSet<String>,
    diagnostics: Vec<String>,
    reduce_motion: bool,
    /// Nodes under `interpolate-size: allow-keywords`.
    keywords: HashSet<u32>,
    /// The densest screen the document is on, `None` for 1.
    device_scale: Option<f32>,
    /// Nodes with an animation on a scroll or view timeline.
    scroll_nodes: BTreeSet<u32>,
    /// The ones of `scroll_nodes` whose animations have transforms.
    displacing: BTreeSet<u32>,
    /// Nodes with a CSS animation on the document timeline.
    timed: HashSet<u32>,
    script_moves: Vec<(u32, bool)>,
    scroll_rev: u64,
}

mod box_motion;
mod custom;
mod parts;
mod script;
mod script_scroll;
mod scroll;
mod spring;
#[cfg(test)]
mod spring_tests;
mod tween;
pub use script::{
    script_keyframes, ScriptClock, ScriptFrame, ScriptKeyframeNotes, ScriptSample, ScriptTiming,
};
pub use scroll::{Attachment, Moved, Sampled, ScrollKey};

impl Animator {
    pub fn new() -> Animator {
        Animator::default()
    }

    /// Mirrors `gpui::App::reduce_motion()`. While set, values snap instead of animating (gpui's
    /// own animations behave the same way); turning it on also cancels whatever is running.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        if reduce_motion && !self.reduce_motion {
            self.registered_samples.get_mut().clear();
            let now = Instant::now();
            for (node, tracks) in self.nodes.drain() {
                for mut track in tracks {
                    track.cancel(node, now, &mut self.events);
                }
            }
            for (node, mut group) in self.variables.drain() {
                for track in &mut group.tracks {
                    track.clock.cancel(node, &track.name, now, &mut self.events);
                }
            }
            for (node, runs) in std::mem::take(&mut self.anims) {
                for run in runs {
                    self.cancel_event(node, &run, now);
                }
                self.note_scroll_runs(node);
            }
        }
        self.reduce_motion = reduce_motion;
    }

    pub fn reduces_motion(&self) -> bool {
        self.reduce_motion
    }

    /// Device pixels per CSS pixel: a spring has settled when what is left cannot be seen.
    pub fn set_device_scale(&mut self, scale: f32) {
        self.device_scale = Some(scale);
    }

    /// The node's inherited `interpolate-size`: whether `auto` sizes interpolate with lengths.
    pub fn set_interpolate_keywords(&mut self, node: u32, allow: bool) {
        if allow {
            self.keywords.insert(node);
        } else {
            self.keywords.remove(&node);
        }
    }

    /// [`Animator::on_restyle`] for an element in no interaction state.
    pub fn on_computed(
        &mut self,
        node: u32,
        old: Option<&ComputedStates>,
        new: &ComputedStates,
        now: Instant,
    ) {
        self.on_restyle(node, old, new, now, &|_| None, &|_| None);
    }

    /// Compares rendered before-change style, or the new style with starting rules applied.
    /// `held` folds the buckets of the states that hold over a style, and is `None` when none does;
    /// `was_held` those of the states `old` was painted in.
    pub fn on_restyle(
        &mut self,
        node: u32,
        old: Option<&ComputedStates>,
        new: &ComputedStates,
        now: Instant,
        held: &dyn Fn(&ComputedStates) -> Option<StyleRefinement>,
        was_held: &dyn Fn(&ComputedStates) -> Option<StyleRefinement>,
    ) {
        if self.reduce_motion {
            self.cancel_tracks(node, now);
            self.hold(node, new, held);
            return;
        }
        let before = old.filter(|old| {
            self.display_at(node, now).or(old.base.display) != Some(gpui::Display::None)
        });
        if before.is_none() {
            self.cancel_transitions(node);
            self.states.remove(&node);
        }
        let Some(old) = before.or(new.starting_style.as_deref()) else {
            self.hold(node, new, held);
            return;
        };

        self.transition_variables(node, old, new, now);
        for spec in new.transitions.iter() {
            let name = match &spec.property {
                TransitionProperty::Other(name) if name.starts_with("--") => continue,
                TransitionProperty::Other(name) => name,
                inset if inset.is_inset() && new.extras.anchor.is_none() => inset.name(),
                _ => continue,
            };
            self.warn_once(format!("transition of {name} not animatable yet"));
        }

        if new.transitions.is_empty() {
            self.on_state(node, new, None, now);
            return;
        }

        // The hold is what `old` painted, also when a state has changed since; it only has the
        // properties `old` transitioned.
        let previous = self.states.remove(&node).unwrap_or_default();
        let was_covered = (before.is_some() && old.transitions != new.transitions)
            .then(|| covered(&old.transitions));
        let raw = if before.is_none() {
            held(old)
        } else if was_covered.is_some() {
            was_held(old)
        } else {
            None
        };
        let drawn = refined(&old.base, &previous.style);
        let from = |p: &TransitionProperty| {
            let raw = raw
                .as_ref()
                .filter(|_| was_covered.as_ref().is_none_or(|c| !c.contains(p)));
            match raw {
                Some(raw) => slot_inherited(raw, p, old.color, &old.extras),
                None => previous.slot(&drawn, p, old.color, &old.extras),
            }
        };
        self.hold(node, new, held);
        self.retarget_all(node, new, now, &from);
    }

    /// Aims every transitioned property at the style `new` has under its hold.
    fn retarget_all(
        &mut self,
        node: u32,
        new: &ComputedStates,
        now: Instant,
        from: &dyn Fn(&TransitionProperty) -> Slot,
    ) {
        let properties = covered(&new.transitions);
        let target = match self.states.get(&node) {
            Some(hold) => std::borrow::Cow::Owned(refined(&new.base, &hold.style)),
            None => std::borrow::Cow::Borrowed(&*new.base),
        };
        let mut tracks = self.nodes.remove(&node).unwrap_or_default();
        tracks.retain_mut(|t| {
            if properties.contains(&t.property)
                || (t.property.is_inset()
                    && spec_for(&new.transitions, &t.property).is_some()
                    && new.base.position == Some(gpui::Position::Absolute))
            {
                return true;
            }
            t.cancel(node, now, &mut self.events);
            false
        });

        for property in &properties {
            let Some(spec) = spec_for(&new.transitions, property) else {
                continue;
            };
            let track = tracks.iter().find(|t| t.property == *property);
            let from_slot = match track {
                Some(track) => Slot::Value(track.value(now)),
                None => from(property),
            };
            let velocity = match (track, spec.easing) {
                (Some(track), Easing::Spring(_)) => track.velocity(now),
                _ => Vec::new(),
            };
            let to_slot = match self.states.get(&node) {
                Some(hold) => hold.slot(&target, property, new.color, &new.extras),
                None => slot_inherited(&target, property, new.color, &new.extras),
            };

            if [&from_slot, &to_slot].contains(&&Slot::Opaque(Opaque::Anchor)) {
                continue;
            }
            let shown = match &from_slot {
                Slot::Value(value) if !velocity.is_empty() => Some(value.clone()),
                _ => None,
            };
            let endpoints = match (&shown, &to_slot) {
                // Passing its target at speed: a spring still has to turn around.
                (Some(value), Slot::Value(to)) if value == to => {
                    Endpoints::Pair(value.clone(), to.clone())
                }
                _ => self.endpoints(node, from_slot, to_slot, property),
            };
            let velocity = match (&shown, &endpoints) {
                (Some(value), Endpoints::Pair(from, _)) => parts::convert(velocity, value, from),
                _ => Vec::new(),
            };
            self.retarget(node, now, &mut tracks, property, spec, endpoints, velocity);
        }

        if !tracks.is_empty() {
            self.nodes.insert(node, tracks);
        }
    }

    pub fn transitions(&self, node: u32, property: &TransitionProperty) -> bool {
        self.nodes
            .get(&node)
            .is_some_and(|tracks| tracks.iter().any(|t| t.property == *property))
    }

    /// Takes a length that read an anchor, before or now, from `from` px to `to` px through the
    /// transition `cs` gives the property. True when one runs.
    pub fn anchor_length(
        &mut self,
        node: u32,
        cs: &ComputedStates,
        property: &TransitionProperty,
        (from, to): (f32, f32),
        now: Instant,
    ) -> bool {
        let mut tracks = self.nodes.remove(&node).unwrap_or_default();
        let running = tracks.iter().position(|t| t.property == *property);
        match spec_for(&cs.transitions, property).filter(|_| !self.reduce_motion) {
            Some(spec) => {
                let track = running.map(|i| &tracks[i]);
                let from = track.map_or(Animatable::Pixels(gpui::px(from)), |t| t.value(now));
                let velocity = match (track, spec.easing) {
                    (Some(track), Easing::Spring(_)) => track.velocity(now),
                    _ => Vec::new(),
                };
                let to = Animatable::Pixels(gpui::px(to));
                let velocity = parts::convert(velocity, &from, &from);
                let endpoints = Endpoints::Pair(from, to);
                self.retarget(node, now, &mut tracks, property, spec, endpoints, velocity);
            }
            None => {
                if let Some(i) = running {
                    tracks.remove(i).cancel(node, now, &mut self.events);
                }
            }
        }
        let runs = tracks.iter().any(|t| t.property == *property);
        if !tracks.is_empty() {
            self.nodes.insert(node, tracks);
        }
        runs
    }

    fn retarget(
        &mut self,
        node: u32,
        now: Instant,
        tracks: &mut Vec<Track>,
        property: &TransitionProperty,
        spec: &TransitionSpec,
        endpoints: Endpoints,
        velocity: Vec<f32>,
    ) {
        if let Some(i) = tracks.iter().position(|t| t.property == *property) {
            if matches!(&endpoints, Endpoints::Pair(_, to) if &tracks[i].to == to) {
                return;
            }
            tracks.remove(i).cancel(node, now, &mut self.events);
        }
        if let Endpoints::Pair(from, to) = endpoints {
            if (from != to || !velocity.is_empty()) && !spec.is_instant() {
                let mut clock = TransitionClock::new(
                    spec,
                    now,
                    &from,
                    &to,
                    velocity,
                    self.device_scale.unwrap_or(1.0),
                );
                self.events.push(clock.event(
                    node,
                    property.name(),
                    AnimEventKind::TransitionRun,
                    clock.delay.skip(),
                ));
                if clock.advance(node, property.name(), now, &mut self.events) {
                    tracks.push(Track {
                        property: property.clone(),
                        from,
                        to,
                        clock,
                    });
                }
            }
        }
    }

    fn cancel_tracks(&mut self, node: u32, now: Instant) {
        if let Some(tracks) = self.nodes.remove(&node) {
            for mut track in tracks {
                track.cancel(node, now, &mut self.events);
            }
        }
    }

    /// `node`, changed to `display: none` by `new`, is still shown until its own transition ends.
    pub fn display_lingers(
        &self,
        node: u32,
        old: Option<&ComputedStates>,
        new: &ComputedStates,
        now: Instant,
    ) -> bool {
        let shown = self
            .display_at(node, now)
            .or_else(|| old.and_then(|old| old.base.display));
        old.is_some() && shown != Some(gpui::Display::None) && self.transitions_display(new)
    }

    /// Whether an element that changes to `display: none` is shown until a transition ends.
    pub fn transitions_display(&self, computed: &ComputedStates) -> bool {
        !self.reduce_motion
            && covered(&computed.transitions).contains(&TransitionProperty::Display)
            && spec_for(&computed.transitions, &TransitionProperty::Display)
                .is_some_and(|spec| !spec.is_instant())
    }

    pub fn display_at(&self, node: u32, now: Instant) -> Option<gpui::Display> {
        self.displays_at(node, now).map(|(display, _)| display)
    }

    /// [`Animator::display_at`] with the outer type, `None` for a display nothing declared.
    pub fn displays_at(
        &self,
        node: u32,
        now: Instant,
    ) -> Option<(gpui::Display, Option<gpui::VnOuterDisplay>)> {
        self.nodes.get(&node)?.iter().find_map(|track| {
            if track.property == TransitionProperty::Display && !track.finished(now) {
                if let Animatable::Display(display, outer) = track.value(now) {
                    return Some((display, outer));
                }
            }
            None
        })
    }

    /// Ends the running transitions at the style the element has, in the states that hold.
    pub fn cancel_transitions(&mut self, node: u32) {
        let now = Instant::now();
        self.remove_variables(node, now);
        self.cancel_tracks(node, now);
    }

    /// [`Animator::on_state`] for an element that is not rendered: it runs no transition.
    pub fn apply_state(
        &mut self,
        node: u32,
        computed: &ComputedStates,
        target: Option<&StyleRefinement>,
    ) {
        self.cancel_transitions(node);
        self.set_hold(node, computed, target);
    }

    /// The element's states may have changed under the same rules; `target` is the style with the
    /// buckets of those that hold folded in. Says whether they did.
    pub fn on_state(
        &mut self,
        node: u32,
        computed: &ComputedStates,
        target: Option<&StyleRefinement>,
        now: Instant,
    ) -> bool {
        let previous = self.states.remove(&node);
        self.set_hold(node, computed, target);
        if computed.transitions.is_empty() || self.reduce_motion {
            self.cancel_tracks(node, now);
        }
        if self.states.get(&node) == previous.as_ref() {
            return false;
        }
        if !self.reduce_motion {
            let previous = previous.unwrap_or_default();
            let drawn = refined(&computed.base, &previous.style);
            self.retarget_all(node, computed, now, &|p| {
                previous.slot(&drawn, p, computed.color, &computed.extras)
            });
        }
        true
    }

    fn hold(
        &mut self,
        node: u32,
        computed: &ComputedStates,
        held: &dyn Fn(&ComputedStates) -> Option<StyleRefinement>,
    ) {
        let target = (!computed.transitions.is_empty()).then(|| held(computed));
        self.set_hold(node, computed, target.flatten().as_ref());
    }

    /// Keeps the transitioned properties `target` changes: the host leaves them out of the buckets
    /// it paints ([`strip_transitioned`]).
    fn set_hold(&mut self, node: u32, computed: &ComputedStates, target: Option<&StyleRefinement>) {
        let base = &*computed.base;
        let mut hold = StyleRefinement::default();
        let mut color = None;
        let mut holds_anything = false;
        if let Some(target) = target {
            for p in &covered(&computed.transitions) {
                let to = slot_of(target, p);
                let shadowed = match p {
                    TransitionProperty::TextShadow => target.text.text_shadow.is_some(),
                    TransitionProperty::Filter => target.vn_filter.is_some(),
                    _ => false,
                };
                if shadowed && target.text.color != base.text.color {
                    color = target.text.color;
                }
                if matches!(
                    p,
                    TransitionProperty::OutlineColor
                        | TransitionProperty::OutlineWidth
                        | TransitionProperty::OutlineOffset
                ) && target.vn_outline.is_some()
                    && target.vn_outline != base.vn_outline
                {
                    hold.vn_outline = target.vn_outline;
                    holds_anything = true;
                }
                if matches!(to, Slot::Missing) {
                    continue;
                }
                // Two values a slot cannot tell apart may still differ: gradients, long lists.
                let same = if matches!(to, Slot::Opaque(_)) {
                    let only = |style| {
                        let mut out = StyleRefinement::default();
                        copy_property(&mut out, style, p);
                        out
                    };
                    only(target) == only(base)
                } else {
                    to == slot_inherited(base, p, computed.color, &computed.extras)
                };
                if same {
                    continue;
                }
                match to {
                    Slot::Value(v) => install(&mut hold, base, p, v),
                    _ => copy_property(&mut hold, target, p),
                }
                holds_anything = true;
            }
        }
        if holds_anything || color.is_some() {
            self.states.insert(node, Hold { style: hold, color });
        } else {
            self.states.remove(&node);
        }
    }

    pub fn has_overlay(&self, node: u32) -> bool {
        self.nodes.contains_key(&node)
            || self.anims.contains_key(&node)
            || self.variables.contains_key(&node)
            || self.states.contains_key(&node)
            || self.scripts.contains_key(&node)
    }

    pub fn holds_state(&self, node: u32) -> bool {
        self.states.contains_key(&node)
    }

    pub fn overlay(
        &self,
        node: u32,
        base: &StyleRefinement,
        now: Instant,
    ) -> Option<StyleRefinement> {
        let mut r = self.animation_overlay(node, base, now);
        if let Some(hold) = self.states.get(&node) {
            use gpui::Refineable as _;
            r.get_or_insert_with(StyleRefinement::default)
                .refine(&hold.style);
        }
        if let Some(tracks) = self.nodes.get(&node).filter(|t| !t.is_empty()) {
            let out = r.get_or_insert_with(StyleRefinement::default);
            for track in tracks {
                install(out, base, &track.property, track.value(now));
            }
        }
        // Script animations last, so above both: Web Animations sorts script animations after CSS
        // animations and transitions in the effect stack.
        self.script_overlay(node, base, now, &mut r);
        r
    }

    pub fn any_active(&self, now: Instant) -> bool {
        self.nodes
            .values()
            .any(|tracks| tracks.iter().any(|t| !t.finished(now)))
            || self
                .variables
                .values()
                .any(|v| v.tracks.iter().any(|t| t.end() > now))
    }

    pub fn settles_at(&self) -> Option<Instant> {
        self.nodes
            .values()
            .flat_map(|tracks| tracks.iter())
            .map(Track::end)
            .chain(
                self.variables
                    .values()
                    .flat_map(|v| v.tracks.iter().map(custom::VariableTrack::end)),
            )
            .max()
    }

    /// Drops tracks that have reached their target, and says whether any did: the last frame that
    /// painted one showed a value short of its end, so one more frame must be drawn.
    pub fn finish_settled(&mut self, now: Instant) -> bool {
        let mut settled = false;
        self.nodes.retain(|&node, tracks| {
            tracks.retain_mut(|t| {
                let active = t
                    .clock
                    .advance(node, t.property.name(), now, &mut self.events);
                settled |= !active;
                active
            });
            !tracks.is_empty()
        });
        self.settle_variables(now) || settled
    }

    pub fn gc(&mut self, alive: &dyn Fn(u32) -> bool) {
        self.nodes.retain(|&id, _| alive(id));
        self.variables.retain(|&id, _| alive(id));
        self.anims.retain(|&id, _| alive(id));
        self.timed.retain(|&id| alive(id));
        let scrolled = self.scroll_nodes.len();
        self.scroll_nodes.retain(|&id| alive(id));
        self.displacing.retain(|&id| alive(id));
        self.scroll_rev += u64::from(self.scroll_nodes.len() != scrolled);
        self.registered_samples.get_mut().retain(|&id, _| alive(id));
        self.inherited_sources.retain(|&id| alive(id));
        self.states.retain(|&id, _| alive(id));
        self.events.retain(|e| alive(e.node));
        // A script animation outlives its target in a browser (its clock and its promises are the
        // script's), and that half lives in JS; only the painting half goes with the node.
        for (_, list) in self.scripts.iter().filter(|(node, _)| !alive(**node)) {
            let driven = list.iter().filter(|a| a.scroll.is_some());
            self.script_moves.extend(driven.map(|a| (a.id, true)));
        }
        self.scripts.retain(|&id, _| alive(id));
        self.script_nodes.retain(|_, node| alive(*node));
        self.keywords.retain(|&id| alive(id));
    }

    /// Detached targets lose CSS motion; script effects keep their clocks for reinsertion.
    pub fn retain_attached(&mut self, mut attached: impl FnMut(u32) -> bool, now: Instant) {
        self.events.retain(|event| {
            matches!(
                event.kind,
                AnimEventKind::AnimationCancel | AnimEventKind::TransitionCancel
            ) || attached(event.node)
        });
        self.nodes.retain(|&id, tracks| {
            if attached(id) {
                return true;
            }
            for track in tracks {
                track.cancel(id, now, &mut self.events);
            }
            false
        });
        self.variables.retain(|&id, group| {
            if attached(id) {
                return true;
            }
            for track in &mut group.tracks {
                track.clock.cancel(id, &track.name, now, &mut self.events);
            }
            false
        });
        self.states.retain(|&id, _| attached(id));
        self.registered_samples
            .get_mut()
            .retain(|&id, _| attached(id));
        let detached: Vec<_> = self
            .anims
            .keys()
            .copied()
            .filter(|&id| !attached(id))
            .collect();
        for id in detached {
            self.cancel_animations(id, now);
        }
        self.keywords
            .retain(|&id| attached(id) || self.scripts.contains_key(&id));
    }

    /// Explicitly resets CSS motion state. A stylesheet replacement instead rebinds its keyframes
    /// through `on_computed_animations`, preserving clocks.
    pub fn clear(&mut self) {
        self.registered_samples.get_mut().clear();
        self.nodes.clear();
        self.states.clear();
        self.variables.clear();
        self.anims.clear();
        self.timed.clear();
        self.displacing.clear();
        let scripts = &self.scripts;
        self.scroll_nodes.retain(|node| {
            let list = scripts.get(node).into_iter().flatten();
            list.into_iter().any(|a| a.scroll.is_some())
        });
        let scripted: Vec<u32> = self.scroll_nodes.iter().copied().collect();
        scripted.into_iter().for_each(|n| self.note_scroll_runs(n));
        self.scroll_rev += 1;
        self.events.clear();
    }

    pub fn is_idle(&self) -> bool {
        self.nodes.is_empty()
            && self.variables.is_empty()
            && self.anims.is_empty()
            && self.scripts.is_empty()
    }

    pub fn take_diagnostics(&mut self) -> Vec<String> {
        std::mem::take(&mut self.diagnostics)
    }

    fn warn_once(&mut self, message: String) {
        if self.warned.insert(message.clone()) {
            self.diagnostics.push(message);
        }
    }

    fn endpoints(
        &mut self,
        node: u32,
        from: Slot,
        to: Slot,
        property: &TransitionProperty,
    ) -> Endpoints {
        if from == to {
            return Endpoints::Snap;
        }
        let keywords = self.keywords.contains(&node);
        let (from, to) = size_pair(&from, &to, property, keywords).unwrap_or((from, to));
        if from == to {
            return Endpoints::Snap;
        }
        let (from, to) = match (from, to) {
            (Slot::Value(a), Slot::Value(b)) => (a, b),
            // Any other image is discrete, and a transition of it does not run.
            (Slot::Missing, Slot::Value(Animatable::Meshes(_)))
            | (Slot::Value(Animatable::Meshes(_)), Slot::Missing) => return Endpoints::Snap,
            (Slot::Missing, Slot::Value(b)) => match initial(property) {
                Some(a) => (a, b),
                None => {
                    self.warn_once(format!(
                        "transition of {} from an unset value is not animatable yet (v1) — snapping",
                        property.name()
                    ));
                    return Endpoints::Snap;
                }
            },
            (Slot::Value(a), Slot::Missing) => match initial(property) {
                Some(b) => (a, b),
                None => {
                    self.warn_once(format!(
                        "transition of {} to an unset value is not animatable yet (v1) — snapping",
                        property.name()
                    ));
                    return Endpoints::Snap;
                }
            },
            (Slot::Opaque(Opaque::LongTextShadowList), _)
            | (_, Slot::Opaque(Opaque::LongTextShadowList)) => {
                self.warn_once(format!(
                    "transition of {} with more than {MAX_ANIMATED_TEXT_SHADOWS} shadows is not \
                     animatable — snapping. Animate a shorter list",
                    property.name()
                ));
                return Endpoints::Snap;
            }
            (Slot::Opaque(Opaque::LongBoxShadowList), _)
            | (_, Slot::Opaque(Opaque::LongBoxShadowList)) => {
                self.warn_once(format!(
                    "transition of {} with more than {MAX_ANIMATED_BOX_SHADOWS} shadows is not \
                     animatable — snapping. Animate a shorter list",
                    property.name()
                ));
                return Endpoints::Snap;
            }
            (Slot::Opaque(Opaque::SvgColour(_)), _) | (_, Slot::Opaque(Opaque::SvgColour(_))) => {
                self.warn_once(format!(
                    "transition of {} to or from a concrete SVG paint colour is not animatable \
                     yet (v1) — snapping",
                    property.name()
                ));
                return Endpoints::Snap;
            }
            _ => {
                self.warn_once(format!(
                    "transition of {} between percentage/auto endpoints is not animatable yet \
                     (v1) — snapping",
                    property.name()
                ));
                return Endpoints::Snap;
            }
        };
        if property.is_discrete() {
            return Endpoints::Pair(from, to);
        }
        match unify(from.clone(), to.clone()) {
            Some((from, to)) => Endpoints::Pair(from, to),
            // `inset` against an outer shadow is discrete in CSS: a transition does not run.
            None if matches!(
                (from, to),
                (Animatable::BoxShadows(_), Animatable::BoxShadows(_))
            ) =>
            {
                Endpoints::Snap
            }
            None if matches!(
                property,
                TransitionProperty::BackgroundImage | TransitionProperty::MaskImage
            ) =>
            {
                self.warn_once(format!(
                    "transition of {} between `mesh-gradient()`s of different sizes snaps. Give \
                     both the same number of columns and rows, in the same layers",
                    property.name()
                ));
                Endpoints::Snap
            }
            None => {
                self.warn_once(format!(
                    "transition of {} between different length units is not animatable yet (v1) \
                     — snapping",
                    property.name()
                ));
                Endpoints::Snap
            }
        }
    }
}

enum Endpoints {
    Pair(Animatable, Animatable),
    Snap,
}

impl Animator {
    #[cfg(test)]
    fn overlay_test(&self, node: u32, now: Instant) -> Option<StyleRefinement> {
        self.overlay(node, &StyleRefinement::default(), now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, relative, rems, Rgba};
    use std::rc::Rc;

    fn states(base: StyleRefinement, css: &str) -> ComputedStates {
        let transitions = if css.is_empty() {
            Vec::new()
        } else {
            let mut diagnostics = Vec::new();
            let (_, t) = crate::parse_inline_with_transitions(css, &mut diagnostics);
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            t
        };
        ComputedStates {
            base: Rc::new(base),
            transitions: Rc::new(transitions),
            ..Default::default()
        }
    }

    fn with_opacity(v: f32) -> StyleRefinement {
        let mut r = StyleRefinement::default();
        r.opacity = Some(v);
        r
    }

    fn with_width(w: Length) -> StyleRefinement {
        let mut r = StyleRefinement::default();
        r.size.width = Some(w);
        r
    }

    fn with_radius(radius: AbsoluteLength) -> StyleRefinement {
        let mut r = StyleRefinement::default();
        r.corner_radii.top_left = Some(radius);
        r
    }

    fn with_opacity_and_radius(o: f32, radius: f32) -> StyleRefinement {
        let mut r = with_radius(px(radius).into());
        r.opacity = Some(o);
        r
    }

    fn opacity_of(r: &StyleRefinement) -> f32 {
        r.opacity.expect("overlay carries opacity")
    }

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn starting_style_animates_entry_and_display_remains_visible_until_exit_ends() {
        let css = ".box { display: block; opacity: 1; translate: 0 0; \
                          transition: opacity 1s linear, translate 1s linear, display 1s allow-discrete; \
                          @starting-style { display: none; opacity: 0; translate: 0 12px } }";
        let visible = crate::tests::box_node();
        let engine = crate::Engine::compile(css);
        let shown = engine.compute(visible, None, &crate::Env::default());
        let hidden = states(
            crate::parse_inline("display: none; opacity: 0; translate: 0 12px", &mut vec![]),
            "transition: opacity 1s linear, translate 1s linear, display 1s allow-discrete",
        );
        let start = t0();
        let sample = start + Duration::from_millis(500);
        let mut animator = Animator::new();
        animator.on_computed(1, Some(&hidden), &shown, start);
        let style = animator.overlay(1, &shown.base, sample).unwrap();
        assert_eq!(style.display, Some(gpui::Display::Block));
        assert_eq!(style.opacity, Some(0.5));
        assert_eq!(
            style.vn_translate.unwrap().translate.1,
            gpui::TransformLength::Pixels(6.0)
        );

        let exit = start + Duration::from_secs(1);
        animator.on_computed(1, Some(&shown), &hidden, exit);
        let before_end = animator
            .overlay(1, &hidden.base, exit + Duration::from_millis(999))
            .unwrap();
        assert_eq!(before_end.display, Some(gpui::Display::Block));
        let settled = exit + Duration::from_secs(1);
        assert_eq!(animator.display_at(1, settled), None);
        assert_eq!(hidden.base.display, Some(gpui::Display::None));
    }

    #[test]
    fn discrete_overflow_switches_halfway_and_hidden_content_switches_at_the_end() {
        let transition = "transition: overflow 1s linear, content-visibility 1s linear; \
                          transition-behavior: allow-discrete";
        let from = states(
            crate::parse_inline(
                "overflow: visible; content-visibility: visible",
                &mut vec![],
            ),
            transition,
        );
        let to = states(
            crate::parse_inline("overflow: hidden; content-visibility: hidden", &mut vec![]),
            transition,
        );
        let start = t0();
        let mut animator = Animator::new();
        animator.on_computed(1, Some(&from), &to, start);
        let overlay = |ms| {
            animator
                .overlay(1, &to.base, start + Duration::from_millis(ms))
                .unwrap()
        };
        assert_eq!(overlay(499).overflow.x, Some(gpui::Overflow::Visible));
        assert_eq!(overlay(500).overflow.x, Some(gpui::Overflow::Hidden));
        assert_eq!(overlay(999).vn_content_hidden, Some(false));
        assert_eq!(to.base.vn_content_hidden, Some(true));
    }

    #[test]
    fn all_can_transition_flex_flow_and_cursor_with_a_later_normal_override() {
        let from = states(
            crate::parse_inline("flex-flow: row nowrap; cursor: default", &mut vec![]),
            "",
        );
        let run = |transition| {
            let to = states(
                crate::parse_inline("flex-flow: column wrap; cursor: pointer", &mut vec![]),
                transition,
            );
            let start = t0();
            let mut animator = Animator::new();
            animator.on_computed(1, Some(&from), &to, start);
            let sample = |ms| {
                animator
                    .overlay(1, &to.base, start + Duration::from_millis(ms))
                    .unwrap()
            };
            (sample(499), sample(500))
        };
        let (early, late) = run("transition: all 1s linear allow-discrete");
        assert_eq!(early.flex_direction, Some(gpui::FlexDirection::Row));
        assert_eq!(late.flex_direction, Some(gpui::FlexDirection::Column));
        assert_eq!(early.flex_wrap, Some(gpui::FlexWrap::NoWrap));
        assert_eq!(late.flex_wrap, Some(gpui::FlexWrap::Wrap));
        assert_eq!(early.mouse_cursor, Some(gpui::CursorStyle::Arrow));
        assert_eq!(late.mouse_cursor, Some(gpui::CursorStyle::PointingHand));

        let (early, _) = run("transition: all 1s linear allow-discrete, cursor 1s normal");
        assert_eq!(early.mouse_cursor, None);
    }

    #[test]
    fn first_computation_does_not_animate() {
        let mut a = Animator::new();
        let now = t0();
        let new = states(with_opacity(0.0), "transition: opacity 1s linear");
        a.on_computed(1, None, &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());
        assert!(!a.any_active(now));
    }

    #[test]
    fn backdrop_filter_transitions_blur_and_saturation_together() {
        let state = |value: &str| {
            states(
                crate::parse_inline(&format!("backdrop-filter: {value}"), &mut vec![]),
                "transition: backdrop-filter 1s linear",
            )
        };
        for (from, to, half) in [
            ("saturate(0)", "saturate(150%)", Some("saturate(0.75)")),
            (
                "blur(4px) saturate(0)",
                "blur(12px) saturate(1.5)",
                Some("blur(8px) saturate(0.75)"),
            ),
            ("saturate(2)", "none", Some("saturate(1.5)")),
            ("blur(8px)", "saturate(0)", None),
        ] {
            let mut animator = Animator::new();
            let start = t0();
            animator.on_computed(1, Some(&state(from)), &state(to), start);
            let got = animator
                .overlay_test(1, start + Duration::from_millis(500))
                .and_then(|style| style.vn_backdrop_filter)
                .map(|list| crate::filter_css(&list, gpui::black()));
            assert_eq!(got.as_deref(), half, "{from} to {to}");
        }
    }

    #[test]
    fn a_filter_transitions_from_none_but_snaps_from_a_referenced_one() {
        let computed = |filter: &str| {
            let css = format!(".box {{ filter: {filter}; transition: filter 1s linear }}");
            let node = crate::tests::box_node();
            crate::Engine::compile(&css).compute(node, None, &crate::Env::default())
        };
        let to = computed("grayscale(1) brightness(2)");
        for (from, half) in [
            ("none", Some("grayscale(0.5) brightness(1.5)")),
            ("url(#f)", None),
        ] {
            let mut animator = Animator::new();
            let start = t0();
            animator.on_computed(1, Some(&computed(from)), &to, start);
            let got = animator
                .overlay_test(1, start + Duration::from_millis(500))
                .and_then(|style| style.vn_filter)
                .map(|list| crate::filter_css(&list, gpui::black()));
            assert_eq!(got.as_deref(), half, "from {from}");
        }
    }

    #[test]
    fn diff_start_interpolate_settle() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: opacity 1s linear");
        let new = states(with_opacity(1.0), "transition: opacity 1s linear");

        a.on_computed(1, Some(&old), &new, now);
        assert!(a.any_active(now));
        assert!(
            (opacity_of(&a.overlay(1, &StyleRefinement::default(), now).unwrap()) - 0.0).abs()
                < 1e-6
        );

        let half = now + Duration::from_millis(500);
        assert!(
            (opacity_of(&a.overlay(1, &StyleRefinement::default(), half).unwrap()) - 0.5).abs()
                < 1e-3
        );

        let end = now + Duration::from_millis(1000);
        assert!(
            (opacity_of(&a.overlay(1, &StyleRefinement::default(), end).unwrap()) - 1.0).abs()
                < 1e-6
        );
        assert!(!a.any_active(end));

        a.finish_settled(end);
        assert!(a.overlay(1, &StyleRefinement::default(), end).is_none());
        assert!(a.is_idle());
    }

    #[test]
    fn delay_holds_the_start_value() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: opacity 1s linear 500ms");
        let new = states(with_opacity(1.0), "transition: opacity 1s linear 500ms");
        a.on_computed(1, Some(&old), &new, now);

        for at in [0, 200, 499] {
            let v = opacity_of(&a.overlay_test(1, now + Duration::from_millis(at)).unwrap());
            assert!(
                v.abs() < 1e-6,
                "value moved during the delay at {at}ms: {v}"
            );
        }
        let v = opacity_of(
            &a.overlay_test(1, now + Duration::from_millis(1000))
                .unwrap(),
        );
        assert!((v - 0.5).abs() < 1e-3, "{v}");
        assert!(a.any_active(now + Duration::from_millis(1000)));
        assert!(!a.any_active(now + Duration::from_millis(1500)));
    }

    #[test]
    fn a_negative_delay_starts_part_way_through() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: opacity 1s linear -250ms");
        let new = states(with_opacity(1.0), "transition: opacity 1s linear -250ms");
        a.on_computed(1, Some(&old), &new, now);

        let v = opacity_of(&a.overlay_test(1, now).unwrap());
        assert!((v - 0.25).abs() < 1e-3, "{v}");
        assert!(a.any_active(now + Duration::from_millis(700)));
        assert!(!a.any_active(now + Duration::from_millis(750)));

        let mut b = Animator::new();
        let skipped = "transition: opacity 1s linear -1s";
        b.on_computed(
            1,
            Some(&states(with_opacity(0.0), skipped)),
            &states(with_opacity(1.0), skipped),
            now,
        );
        assert!(b.overlay(1, &StyleRefinement::default(), now).is_none());
    }

    #[test]
    fn zero_combined_duration_snaps() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: opacity 0s");
        let new = states(with_opacity(1.0), "transition: opacity 0s");
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());
    }

    #[test]
    fn zero_duration_with_delay_jumps_after_the_delay() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: opacity 0s 300ms");
        let new = states(with_opacity(1.0), "transition: opacity 0s 300ms");
        a.on_computed(1, Some(&old), &new, now);
        assert!(opacity_of(&a.overlay_test(1, now + Duration::from_millis(100)).unwrap()) < 1e-6);
        assert!(
            (opacity_of(&a.overlay_test(1, now + Duration::from_millis(400)).unwrap()) - 1.0).abs()
                < 1e-6
        );
    }

    #[test]
    fn retarget_preserves_visual_continuity() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: opacity 1s linear";
        let zero = states(with_opacity(0.0), css);
        let one = states(with_opacity(1.0), css);

        a.on_computed(1, Some(&zero), &one, now);
        let mid = now + Duration::from_millis(400);
        let at_interrupt = opacity_of(&a.overlay(1, &StyleRefinement::default(), mid).unwrap());
        assert!((at_interrupt - 0.4).abs() < 1e-3, "{at_interrupt}");

        a.on_computed(1, Some(&one), &zero, mid);
        let resumed = opacity_of(&a.overlay(1, &StyleRefinement::default(), mid).unwrap());
        assert!(
            (resumed - at_interrupt).abs() < 1e-4,
            "jumped on retarget: {at_interrupt} -> {resumed}"
        );

        let later = mid + Duration::from_millis(200);
        let v = opacity_of(&a.overlay(1, &StyleRefinement::default(), later).unwrap());
        assert!(v < at_interrupt, "{v} should be below {at_interrupt}");
        assert!((v - 0.32).abs() < 1e-2, "{v}");
        let done = mid + Duration::from_millis(1000);
        assert!(opacity_of(&a.overlay(1, &StyleRefinement::default(), done).unwrap()).abs() < 1e-6);
    }

    #[test]
    fn restyle_with_the_same_target_does_not_restart() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: opacity 1s linear";
        let zero = states(with_opacity(0.0), css);
        let one = states(with_opacity(1.0), css);
        a.on_computed(1, Some(&zero), &one, now);

        let mid = now + Duration::from_millis(500);
        a.on_computed(1, Some(&one), &one, mid);
        let v = opacity_of(&a.overlay(1, &StyleRefinement::default(), mid).unwrap());
        assert!((v - 0.5).abs() < 1e-3, "restarted: {v}");
        assert!(!a.any_active(now + Duration::from_millis(1000)));
    }

    #[test]
    fn colors_interpolate_in_srgb() {
        let mut a = Animator::new();
        let now = t0();
        let red: Hsla = Rgba {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        }
        .into();
        let blue: Hsla = Rgba {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        }
        .into();
        fn mk(c: Hsla) -> StyleRefinement {
            let mut r = StyleRefinement::default();
            r.background = Some(gpui::Fill::Color(c.into()));
            r
        }
        let old = states(mk(red), "transition: background-color 1s linear");
        let new = states(mk(blue), "transition: background-color 1s linear");
        a.on_computed(1, Some(&old), &new, now);

        let half = a.overlay_test(1, now + Duration::from_millis(500)).unwrap();
        let c = half
            .background
            .unwrap()
            .color()
            .unwrap()
            .as_solid()
            .unwrap();
        // Half of each channel: `rgb(128 0 128)`, the purple a browser shows, not the
        // full-brightness magenta of the hue arc between them.
        let c = Rgba::from(c);
        assert!(
            (c.r - 0.5).abs() < 1e-3 && c.g < 1e-3 && (c.b - 0.5).abs() < 1e-3,
            "{c:?}"
        );
    }

    /// A transition from SDR white to a colour above it rises all the way, without holding at
    /// white and jumping at the end.
    #[test]
    fn a_transition_to_a_colour_above_white_rises_without_a_step() {
        let mut a = Animator::new();
        let now = t0();
        let enc = gpui::vn_srgb_encode;
        let white: Hsla = Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        }
        .into();
        let bright: Hsla = Rgba {
            r: enc(4.0),
            g: enc(2.0),
            b: enc(1.0),
            a: 1.0,
        }
        .into();
        fn mk(c: Hsla) -> StyleRefinement {
            StyleRefinement {
                background: Some(gpui::Fill::Color(c.into())),
                ..Default::default()
            }
        }
        let css = "transition: background-color 1s linear";
        a.on_computed(
            1,
            Some(&states(mk(white), css)),
            &states(mk(bright), css),
            now,
        );
        let at = |ms: u64| {
            let c = a
                .overlay_test(1, now + Duration::from_millis(ms))
                .unwrap()
                .background
                .unwrap()
                .color()
                .unwrap()
                .as_solid()
                .unwrap();
            Rgba::from(c).r
        };
        let reds: Vec<f32> = (0..=10).map(|i| at(i * 100)).collect();
        let step = (enc(4.0) - 1.0) / 10.0;
        for (i, w) in reds.windows(2).enumerate() {
            assert!((w[1] - w[0] - step).abs() < 1e-3, "step {i}: {reds:?}");
        }
        assert!((reds[10] - enc(4.0)).abs() < 1e-3, "{reds:?}");
    }

    /// Mixed unpremultiplied, a background fading in from it is gray at half alpha part way; a
    /// browser shows the colour it is heading for, at a growing alpha.
    #[test]
    fn a_colour_fading_in_from_transparent_keeps_its_colour() {
        let white: Hsla = Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        }
        .into();
        let clear = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: 0.0,
        };
        let quarter = Rgba::from(lerp_color(clear, white, 0.25));
        assert!((quarter.a - 0.25).abs() < 1e-3, "{quarter:?}");
        assert!(
            quarter.r > 0.999 && quarter.g > 0.999 && quarter.b > 0.999,
            "{quarter:?}"
        );
        let gray: Hsla = Rgba {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            a: 1.0,
        }
        .into();
        let blue: Hsla = Rgba {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        }
        .into();
        let half = Rgba::from(lerp_color(gray, blue, 0.5));
        assert!(
            (half.r - 0.25).abs() < 1e-3 && (half.g - 0.25).abs() < 1e-3,
            "{half:?}"
        );
        assert!((half.b - 0.75).abs() < 1e-3, "{half:?}");
        let over = lerp_color(gray, blue, 1.4);
        assert!((0.0..=1.0).contains(&over.l) && (0.0..=1.0).contains(&over.a));
    }

    #[test]
    fn pixel_lengths_interpolate() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_width(px(100.0).into()), "transition: width 1s linear");
        let new = states(with_width(px(200.0).into()), "transition: width 1s linear");
        a.on_computed(1, Some(&old), &new, now);
        let overlay = a.overlay_test(1, now + Duration::from_millis(250)).unwrap();
        assert_eq!(overlay.size.width, Some(px(125.0).into()));
    }

    #[test]
    fn object_position_interpolates_from_its_centred_initial_value() {
        let css = "transition: object-position 1s linear";
        let at = |x_fraction: f32, x_offset: f32| {
            let mut r = StyleRefinement::default();
            r.vn_object_position = Some(gpui::ObjectPosition {
                x_fraction,
                x_offset: px(x_offset),
                ..Default::default()
            });
            r
        };
        let mut a = Animator::new();
        let now = t0();
        a.on_computed(
            1,
            Some(&states(at(0.0, 0.0), css)),
            &states(at(1.0, -20.0), css),
            now,
        );
        let quarter = a.overlay_test(1, now + Duration::from_millis(250)).unwrap();
        assert_eq!(
            quarter.vn_object_position,
            Some(at(0.25, -5.0).vn_object_position.unwrap())
        );

        let mut a = Animator::new();
        a.on_computed(
            1,
            Some(&states(StyleRefinement::default(), css)),
            &states(at(1.0, 0.0), css),
            now,
        );
        let half = a.overlay_test(1, now + Duration::from_millis(500)).unwrap();
        assert_eq!(half.vn_object_position.map(|p| p.x_fraction), Some(0.75));
    }

    #[test]
    fn text_shadows_interpolate_pairwise_and_pad_with_transparent() {
        fn shadowed(shadows: &[gpui::TextShadow]) -> StyleRefinement {
            let mut r = StyleRefinement::default();
            r.text.text_shadow = Some(shadows.to_vec());
            r
        }
        let shadow = |x: f32, blur: f32, color: Option<Hsla>| gpui::TextShadow {
            color,
            offset: gpui::point(px(x), px(x)),
            blur_radius: px(blur),
        };
        let red = Hsla::from(Rgba {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        });
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: text-shadow 1s linear";
        let old = states(shadowed(&[shadow(0.0, 0.0, None)]), css);
        let new = states(
            shadowed(&[shadow(4.0, 8.0, Some(red)), shadow(2.0, 2.0, Some(red))]),
            css,
        );
        a.on_computed(1, Some(&old), &new, now);
        let half = a
            .overlay_test(1, now + Duration::from_millis(500))
            .and_then(|r| r.text.text_shadow)
            .expect("text-shadow transitions");
        assert_eq!(half.len(), 2);
        assert_eq!(half[0].offset.x, px(2.0));
        assert_eq!(half[0].blur_radius, px(4.0));
        let first = half[0].color.expect("currentColor meets red");
        assert!(
            first.h != red.h || first.l != red.l,
            "mixed with black: {first:?}"
        );
        assert_eq!(
            half[1].offset.x,
            px(1.0),
            "the shorter list is padded with zeros"
        );
        assert_eq!(half[1].blur_radius, px(1.0));
        let second = half[1].color.expect("a padded shadow is transparent red");
        assert!(
            (second.a - 0.5).abs() < 1e-3 && second.h == red.h,
            "{second:?}"
        );
    }

    #[test]
    fn box_shadows_interpolate_pairwise_pad_with_transparent_and_snap_on_inset_mismatch() {
        fn shadowed(shadows: &[gpui::BoxShadow]) -> StyleRefinement {
            let mut r = StyleRefinement::default();
            r.box_shadow = Some(shadows.to_vec());
            r
        }
        let shadow = |x: f32, blur: f32, spread: f32, color: Hsla, inset: bool| gpui::BoxShadow {
            current_weight: 0.,
            color,
            offset: gpui::point(px(x), px(2.0 * x)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset,
        };
        let red = Hsla::from(Rgba {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        });
        let blue = Hsla::from(Rgba {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        });
        let css = "transition: box-shadow 1s linear";
        let now = t0();
        let mut a = Animator::new();
        let old = states(shadowed(&[shadow(0.0, 0.0, 0.0, red, false)]), css);
        let new = states(
            shadowed(&[
                shadow(4.0, 8.0, -2.0, blue, false),
                shadow(2.0, 2.0, 4.0, blue, true),
            ]),
            css,
        );
        a.on_computed(1, Some(&old), &new, now);
        let half = a
            .overlay_test(1, now + Duration::from_millis(500))
            .and_then(|r| r.box_shadow)
            .expect("box-shadow transitions");
        assert_eq!(half.len(), 2);
        assert_eq!(half[0].offset, gpui::point(px(2.0), px(4.0)));
        assert_eq!(half[0].blur_radius, px(4.0));
        assert_eq!(half[0].spread_radius, px(-1.0));
        assert!(!half[0].inset);
        let mixed = Rgba::from(half[0].color);
        assert!(
            (mixed.r - 0.5).abs() < 0.01 && (mixed.b - 0.5).abs() < 0.01,
            "{mixed:?}"
        );
        assert!(half[1].inset, "the padding takes the longer list's inset");
        assert_eq!(half[1].offset, gpui::point(px(1.0), px(2.0)));
        assert_eq!(half[1].spread_radius, px(2.0));
        let padded = Rgba::from(half[1].color);
        assert!(
            (padded.a - 0.5).abs() < 1e-3 && padded.b > 0.99,
            "{padded:?}"
        );

        let mut a = Animator::new();
        let outer = states(shadowed(&[shadow(4.0, 4.0, 0.0, red, false)]), css);
        let inset = states(shadowed(&[shadow(4.0, 4.0, 0.0, red, true)]), css);
        a.on_computed(1, Some(&outer), &inset, now);
        assert_eq!(
            a.overlay_test(1, now + Duration::from_millis(500))
                .and_then(|r| r.box_shadow),
            None
        );

        let mut a = Animator::new();
        a.on_computed(
            1,
            Some(&states(StyleRefinement::default(), css)),
            &states(shadowed(&[shadow(4.0, 8.0, 0.0, red, false)]), css),
            now,
        );
        let from_none = a
            .overlay_test(1, now + Duration::from_millis(250))
            .and_then(|r| r.box_shadow)
            .expect("from `none`");
        assert_eq!(from_none[0].offset.x, px(1.0));
        assert!((from_none[0].color.a - 0.25).abs() < 1e-3);
    }

    #[test]
    fn padding_from_unset_uses_the_css_initial_zero() {
        let mut a = Animator::new();
        let now = t0();
        let mut to = StyleRefinement::default();
        to.padding.top = Some(px(20.0).into());
        let old = states(StyleRefinement::default(), "transition: padding 1s linear");
        let new = states(to, "transition: padding 1s linear");
        a.on_computed(1, Some(&old), &new, now);
        let overlay = a.overlay_test(1, now + Duration::from_millis(500)).unwrap();
        assert_eq!(overlay.padding.top, Some(px(10.0).into()));
        assert!(a.take_diagnostics().is_empty());
    }

    #[test]
    fn percentage_endpoints_snap() {
        let mut a = Animator::new();
        let now = t0();
        let from = with_width(px(100.0).into());
        let to = with_width(Length::Definite(relative(0.5)));
        let old = states(from, "transition: width 1s linear");
        let new = states(to, "transition: width 1s linear");
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());
    }

    #[test]
    fn auto_endpoint_snaps() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_width(Length::Auto), "transition: width 1s linear");
        let new = states(with_width(px(200.0).into()), "transition: width 1s linear");
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());
        assert_eq!(a.take_diagnostics().len(), 1);
    }

    #[test]
    fn unchanged_non_animatable_value_is_silent() {
        let mut a = Animator::new();
        let now = t0();
        let auto = states(with_width(Length::Auto), "transition: width 1s linear");
        a.on_computed(1, Some(&auto), &auto, now);
        assert!(a.take_diagnostics().is_empty());
    }

    #[test]
    fn an_unsupported_property_does_not_animate() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: filter 1s");
        let new = states(with_opacity(1.0), "transition: filter 1s");
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());
    }

    #[test]
    fn all_covers_every_animatable_property() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(
            with_opacity_and_radius(0.0, 0.0),
            "transition: all 1s linear",
        );
        let new = states(
            with_opacity_and_radius(1.0, 8.0),
            "transition: all 1s linear",
        );
        a.on_computed(1, Some(&old), &new, now);
        let overlay = a.overlay_test(1, now + Duration::from_millis(500)).unwrap();
        assert!((overlay.opacity.unwrap() - 0.5).abs() < 1e-3);
        assert_eq!(overlay.corner_radii.top_left, Some(px(4.0).into()));
    }

    #[test]
    fn removing_the_transition_cancels_running_tracks() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: opacity 1s linear";
        let old = states(with_opacity(0.0), css);
        let new = states(with_opacity(1.0), css);
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.any_active(now));

        let mid = now + Duration::from_millis(300);
        let bare = states(with_opacity(1.0), "");
        a.on_computed(1, Some(&new), &bare, mid);
        assert!(a.overlay(1, &StyleRefinement::default(), mid).is_none());
        assert!(!a.any_active(mid));
    }

    fn focused(base: f32, focus: f32, css: &str) -> ComputedStates {
        let mut cs = states(with_opacity(base), css);
        cs.focus = Some(Rc::new(with_opacity(focus)));
        cs
    }

    fn focus_fold(cs: &ComputedStates) -> Option<StyleRefinement> {
        use gpui::Refineable as _;
        let mut target = (*cs.base).clone();
        target.refine(cs.focus.as_ref()?);
        Some(target)
    }

    fn drawn(a: &Animator, cs: &ComputedStates, now: Instant) -> f32 {
        let overlay = a.overlay(1, &cs.base, now).and_then(|o| o.opacity);
        overlay.or(cs.base.opacity).unwrap()
    }

    #[test]
    fn a_shadow_in_the_current_color_has_the_one_of_its_state() {
        let blue = gpui::blue();
        let style = |color, shadow| {
            let mut r = StyleRefinement::default();
            r.text.color = Some(color);
            r.text.text_shadow = Some(vec![gpui::TextShadow {
                color: shadow,
                offset: Default::default(),
                blur_radius: px(2.),
            }]);
            r
        };
        let css = "transition: text-shadow 1s linear";
        let mut cs = states(style(gpui::black(), Some(blue)), css);
        cs.focus = Some(Rc::new(style(gpui::red(), None)));
        let mut later = cs.clone();
        later.base = Rc::new(style(gpui::black(), Some(gpui::white())));
        later.focus = Some(Rc::new(style(gpui::red(), Some(blue))));
        let at = |ms| t0() + Duration::from_millis(ms);
        let mid = |a: &Animator, ms| {
            let overlay = a.overlay(1, &cs.base, at(ms)).unwrap();
            overlay.text.text_shadow.unwrap()[0].color
        };
        let purple = |color: Option<Hsla>| {
            let color = Rgba::from(color.unwrap());
            (color.r - 0.5).abs() < 1e-3 && color.g < 1e-3 && (color.b - 0.5).abs() < 1e-3
        };

        let mut a = Animator::new();
        a.on_state(1, &cs, focus_fold(&cs).as_ref(), at(0));
        assert!(purple(mid(&a, 500)));
        a.finish_settled(at(1000));
        assert_eq!(mid(&a, 1000), None);

        a.on_restyle(1, Some(&cs), &later, at(1000), &focus_fold, &focus_fold);
        assert!(purple(mid(&a, 1500)));
        a.on_restyle(1, None, &cs, at(2000), &focus_fold, &focus_fold);
        a.on_state(1, &cs, None, at(2000));
        assert!(purple(mid(&a, 2500)));
    }

    #[test]
    fn a_filter_shadow_in_the_current_color_has_the_one_of_its_state() {
        use gpui::VnFilterFunction::DropShadow;
        let style = |color, shadow| {
            let mut r = StyleRefinement::default();
            r.text.color = Some(color);
            r.vn_filter = Some(vec![DropShadow(gpui::VnDropShadow {
                color: shadow,
                ..Default::default()
            })]);
            r
        };
        let css = "transition: filter 1s linear";
        let mut cs = states(style(gpui::black(), Some(gpui::blue())), css);
        cs.focus = Some(Rc::new(style(gpui::red(), None)));
        let mut a = Animator::new();
        a.on_state(1, &cs, focus_fold(&cs).as_ref(), t0());
        let overlay = a.overlay(1, &cs.base, t0() + Duration::from_millis(500));
        let filter = overlay.unwrap().vn_filter.unwrap();
        let [DropShadow(shadow)] = filter[..] else {
            panic!("{filter:?}");
        };
        let color = Rgba::from(shadow.color.unwrap());
        assert!((color.r - 0.5).abs() < 1e-3 && (color.b - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_restyle_in_a_state_starts_from_the_value_drawn_there() {
        let css = "transition: opacity 1s linear";
        let at = |ms| t0() + Duration::from_millis(ms);
        let (shown, hidden) = (focused(1., 0.5, css), focused(0., 0., css));
        let mut a = Animator::new();
        a.on_state(1, &shown, focus_fold(&shown).as_ref(), at(0));
        a.finish_settled(at(1000));
        assert_eq!(drawn(&a, &shown, at(1000)), 0.5);

        a.on_restyle(1, Some(&shown), &hidden, at(1000), &focus_fold, &focus_fold);
        assert!((drawn(&a, &hidden, at(1500)) - 0.25).abs() < 1e-3);
        a.on_restyle(1, Some(&hidden), &shown, at(1500), &focus_fold, &focus_fold);
        assert!((drawn(&a, &shown, at(1500)) - 0.25).abs() < 1e-3);
        assert!((drawn(&a, &shown, at(2000)) - 0.375).abs() < 1e-3);

        a.on_state(1, &shown, None, at(2000));
        assert!((drawn(&a, &shown, at(2000)) - 0.375).abs() < 1e-3);
        a.finish_settled(at(3000));
        assert_eq!(drawn(&a, &shown, at(3000)), 1.);
        assert!(!a.has_overlay(1));
    }

    #[test]
    fn a_restyle_in_a_state_reads_what_the_old_rules_did_not_transition() {
        let css = "transition: opacity 1s linear";
        let (old, new) = (focused(1., 0.5, ""), focused(0., 0., css));
        let mut a = Animator::new();
        a.on_restyle(1, Some(&old), &new, t0(), &focus_fold, &focus_fold);
        let half = t0() + Duration::from_millis(500);
        assert!((drawn(&a, &new, half) - 0.25).abs() < 1e-3);
    }

    #[test]
    fn a_restyle_the_state_hides_runs_no_transition() {
        let css = "transition: opacity 1s linear";
        let (old, new) = (focused(1., 0.5, css), focused(0., 0.5, css));
        let mut a = Animator::new();
        a.on_state(1, &old, focus_fold(&old).as_ref(), t0());
        let settled = t0() + Duration::from_secs(1);
        a.finish_settled(settled);
        a.take_events();
        a.on_restyle(1, Some(&old), &new, settled, &focus_fold, &focus_fold);
        assert!(!a.any_active(settled));
        assert!(a.take_events().is_empty());
        assert_eq!(drawn(&a, &new, settled), 0.5);
    }

    #[test]
    fn the_first_style_in_a_state_applies_at_once() {
        let cs = focused(1., 0.5, "transition: opacity 1s linear");
        let mut a = Animator::new();
        a.on_restyle(1, None, &cs, t0(), &focus_fold, &focus_fold);
        assert!(!a.any_active(t0()));
        assert_eq!(drawn(&a, &cs, t0()), 0.5);

        a.set_reduce_motion(true);
        let next = focused(0., 0.2, "transition: opacity 1s linear");
        a.on_restyle(1, Some(&cs), &next, t0(), &focus_fold, &focus_fold);
        assert!(!a.any_active(t0()));
        assert_eq!(drawn(&a, &next, t0()), 0.2);
    }

    #[test]
    fn a_current_color_paint_follows_the_color_of_the_state() {
        let red = gpui::red();
        for css in ["all", "color, fill", "text-decoration-color, color"] {
            let state = |base: Hsla| {
                let mut cs = states(
                    StyleRefinement::default(),
                    &format!("transition-property: {css}; transition-duration: 1s"),
                );
                let text = &mut Rc::make_mut(&mut cs.base).text;
                text.color = Some(base);
                text.underline = Some(gpui::UnderlineStyle::default());
                cs.extras.fill = Some(crate::SvgPaint::Current);
                let mut focus = StyleRefinement::default();
                focus.text.color = Some(red);
                cs.focus = Some(Rc::new(focus));
                cs
            };
            let (old, new) = (state(gpui::black()), state(gpui::white()));
            let mut a = Animator::new();
            a.on_state(1, &old, focus_fold(&old).as_ref(), t0());
            let settled = t0() + Duration::from_secs(1);
            a.finish_settled(settled);
            a.on_restyle(1, Some(&old), &new, settled, &focus_fold, &focus_fold);
            assert!(!a.any_active(settled), "{css}");
            let text = a.overlay(1, &new.base, settled).unwrap().text;
            assert_eq!(text.color, Some(red), "{css}");
        }
    }

    #[test]
    fn narrowing_transition_property_cancels_the_dropped_one() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(
            with_opacity_and_radius(0.0, 0.0),
            "transition: all 1s linear",
        );
        let new = states(
            with_opacity_and_radius(1.0, 8.0),
            "transition: all 1s linear",
        );
        a.on_computed(1, Some(&old), &new, now);
        let mid = now + Duration::from_millis(200);
        assert!(a
            .overlay(1, &StyleRefinement::default(), mid)
            .unwrap()
            .corner_radii
            .top_left
            .is_some());

        let narrowed = states(
            with_opacity_and_radius(1.0, 8.0),
            "transition: opacity 1s linear",
        );
        a.on_computed(1, Some(&new), &narrowed, mid);
        let overlay = a.overlay(1, &StyleRefinement::default(), mid).unwrap();
        assert!(overlay.corner_radii.top_left.is_none());
        assert!(overlay.opacity.is_some());
    }

    #[test]
    fn gc_and_clear_drop_node_state() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: opacity 1s linear";
        let old = states(with_opacity(0.0), css);
        let new = states(with_opacity(1.0), css);
        a.on_computed(1, Some(&old), &new, now);
        a.on_computed(2, Some(&old), &new, now);
        assert!(a.overlay(2, &StyleRefinement::default(), now).is_some());

        a.gc(&|id| id == 1);
        assert!(a.overlay(2, &StyleRefinement::default(), now).is_none());
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_some());

        a.clear();
        assert!(a.is_idle());
    }

    #[test]
    fn reduce_motion_snaps_and_cancels() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: opacity 1s linear";
        let old = states(with_opacity(0.0), css);
        let new = states(with_opacity(1.0), css);
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.any_active(now));

        a.set_reduce_motion(true);
        assert!(a.is_idle());
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());

        a.set_reduce_motion(false);
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_some());
    }

    #[test]
    fn settles_at_reports_the_last_end() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: opacity 1s linear");
        let new = states(with_opacity(1.0), "transition: opacity 1s linear");
        a.on_computed(1, Some(&old), &new, now);
        let settle = a.settles_at().unwrap();
        assert!(settle >= now + Duration::from_millis(999));
        assert!(settle <= now + Duration::from_millis(1001));
    }

    #[test]
    fn zero_px_and_zero_rem_unify() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(
            with_radius(AbsoluteLength::Rems(rems(0.0))),
            "transition: border-radius 1s linear",
        );
        let new = states(
            with_radius(px(10.0).into()),
            "transition: border-radius 1s linear",
        );
        a.on_computed(1, Some(&old), &new, now);
        let overlay = a.overlay_test(1, now + Duration::from_millis(500)).unwrap();
        assert_eq!(overlay.corner_radii.top_left, Some(px(5.0).into()));
        assert!(a.take_diagnostics().is_empty());
    }

    #[test]
    fn mixed_px_rem_endpoints_snap() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(
            with_radius(AbsoluteLength::Rems(rems(1.0))),
            "transition: border-radius 1s linear",
        );
        let new = states(
            with_radius(px(10.0).into()),
            "transition: border-radius 1s linear",
        );
        a.on_computed(1, Some(&old), &new, now);
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());
        assert_eq!(a.take_diagnostics().len(), 1);
    }

    #[test]
    fn per_property_specs_use_their_own_timing() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: opacity 1s linear, border-top-left-radius 2s linear";
        let old = states(with_opacity_and_radius(0.0, 0.0), css);
        let new = states(with_opacity_and_radius(1.0, 100.0), css);
        a.on_computed(1, Some(&old), &new, now);

        let at = now + Duration::from_millis(1000);
        let overlay = a.overlay(1, &StyleRefinement::default(), at).unwrap();
        assert!((overlay.opacity.unwrap() - 1.0).abs() < 1e-6);
        assert_eq!(overlay.corner_radii.top_left, Some(px(50.0).into()));
        assert!(a.any_active(at));
        assert!(!a.any_active(now + Duration::from_millis(2000)));
    }

    #[test]
    fn easing_shapes_the_curve() {
        let mut a = Animator::new();
        let now = t0();
        let old = states(with_opacity(0.0), "transition: opacity 1s ease-in");
        let new = states(with_opacity(1.0), "transition: opacity 1s ease-in");
        a.on_computed(1, Some(&old), &new, now);
        let v = opacity_of(&a.overlay_test(1, now + Duration::from_millis(500)).unwrap());
        assert!((v - 0.3154).abs() < 2e-3, "{v}");
    }

    #[test]
    fn overshooting_easing_is_clamped_for_opacity() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: opacity 1s cubic-bezier(0.34, 1.8, 0.64, 1)";
        let old = states(with_opacity(0.0), css);
        let new = states(with_opacity(1.0), css);
        a.on_computed(1, Some(&old), &new, now);
        for step in 0..=20 {
            let v = opacity_of(
                &a.overlay_test(1, now + Duration::from_millis(step * 50))
                    .unwrap(),
            );
            assert!((0.0..=1.0).contains(&v), "opacity left 0..1: {v}");
        }
    }

    fn with_shading(value: &str) -> StyleRefinement {
        let mut diagnostics = Vec::new();
        let r = crate::parse_inline(&format!("--shading: {value}"), &mut diagnostics);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert!(r.vn_effect.is_some(), "--shading: {value} did not map");
        r
    }

    fn shading_of(r: &StyleRefinement) -> EffectSpec {
        r.vn_effect.clone().expect("overlay carries --shading")
    }

    #[test]
    fn overshooting_shading_clamps_palette_alpha() {
        crate::mapper::effect::tests::with_user_effects();
        let from = shading_of(&with_shading("grain(0, #fff0 #fff, 2px, #fff)"));
        let to = shading_of(&with_shading("grain(1, #fff #fff0, 2px, #fff)"));
        let sample = lerp_effect(from, to, 1.4);
        let stops = &sample.palette.unwrap().stops;
        assert_eq!(stops[0][3], 1.);
        assert_eq!(stops[1][3], 0.);
    }

    #[test]
    fn palette_interpolates_each_channel_and_switches_only_lists_that_change_length() {
        crate::mapper::effect::tests::with_user_effects();
        let mut animator = Animator::new();
        let start = t0();
        let css = "transition: --shading 1s linear";
        let from = states(with_shading("grain(0, #f00 #fff, 2px, #fff)"), css);
        let to = states(with_shading("grain(1, #00f0 #fff, 6px, #000 #f00)"), css);
        animator.on_computed(1, Some(&from), &to, start);
        for ms in [250, 500, 750] {
            let at = start + Duration::from_millis(ms);
            let sample = shading_of(&animator.overlay_test(1, at).unwrap());
            let t = ms as f32 / 1000.;
            let stops = &sample.palette.as_ref().unwrap().stops;
            assert_eq!(stops[0], [1. - t, 0., t, 1. - t]);
            assert_eq!(stops[1], [1.; 4]);
            assert_eq!(sample.params[3], if ms < 500 { 1. } else { 2. });
            assert_eq!(stops[4], if ms < 500 { [1.; 4] } else { [0., 0., 0., 1.] });
            assert_eq!(sample.params[0], t);
            assert_eq!(sample.params[2], 2. + 4. * t);
        }
    }

    #[test]
    fn enum_switches_at_half_while_other_slots_interpolate() {
        crate::mapper::effect::tests::with_user_effects();
        let mut animator = Animator::new();
        let start = t0();
        let css = "transition: --shading 1s linear";
        let from = states(with_shading("pattern(0, red)"), css);
        let to = states(with_shading("pattern(1, soft-dots)"), css);
        animator.on_computed(1, Some(&from), &to, start);
        for (ms, shape) in [(250, -1.0), (500, 7.0), (750, 7.0)] {
            let at = start + Duration::from_millis(ms);
            let sample = shading_of(&animator.overlay_test(1, at).unwrap());
            assert_eq!(sample.params[2], shape);
            assert!((sample.params[0] - ms as f32 / 1000.).abs() < 1e-3);
        }
    }

    #[test]
    fn effect_params_interpolate() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: --shading 1s linear";
        let old = states(with_shading("frost(0.2, 8px)"), css);
        let new = states(with_shading("frost(0.8, 20px)"), css);
        a.on_computed(1, Some(&old), &new, now);

        let half = shading_of(&a.overlay_test(1, now + Duration::from_millis(500)).unwrap());
        assert_eq!(half.id, gpui::effect_id::FROST);
        assert!((half.params[0] - 0.5).abs() < 1e-3, "{}", half.params[0]);
        assert!((half.params[1] - 14.0).abs() < 1e-3, "{}", half.params[1]);
        assert_eq!(half.backdrop_blur_radius(), half.params[1]);
        assert!(a.take_diagnostics().is_empty());

        let end = shading_of(
            &a.overlay_test(1, now + Duration::from_millis(1000))
                .unwrap(),
        );
        assert_eq!(end.params[0], 0.8);
        assert_eq!(end.params[1], 20.0);
    }

    #[test]
    fn effect_color_params_interpolate_componentwise() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: --shading 1s linear";
        let old = states(with_shading("glow(#000000, 10px, 0)"), css);
        let new = states(with_shading("glow(#ffffff, 30px, 1)"), css);
        a.on_computed(1, Some(&old), &new, now);
        let half = shading_of(&a.overlay_test(1, now + Duration::from_millis(500)).unwrap());
        assert!((half.params[0] - 20.0).abs() < 1e-3);
        assert!((half.params[1] - 0.5).abs() < 1e-3);
        for channel in 4..7 {
            assert!((half.params[channel] - 0.5).abs() < 1e-3, "slot {channel}");
        }
        assert!((half.bleed() - 20.0).abs() < 1e-3);
    }

    #[test]
    fn the_same_effect_with_another_image_cross_fades() {
        crate::mapper::effect::tests::with_user_effects();
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: --shading 1s linear";
        let old = states(with_shading("grade(url(a.png), 0)"), css);
        let new = states(with_shading("grade(url(b.png), 1)"), css);
        a.on_computed(1, Some(&old), &new, now);
        let half = a.overlay_test(1, now + Duration::from_millis(500)).unwrap();
        let fade = half
            .vn_effect_fade
            .as_ref()
            .expect("a different image cross-fades");
        let source = |spec: &EffectSpec| spec.textures[0].unwrap().source;
        assert_eq!(source(&fade.from), sk_effects::texture_source("a.png"));
        assert_eq!(
            source(&shading_of(&half)),
            sk_effects::texture_source("b.png")
        );
        assert_eq!(
            fade.from.params[2], 0.0,
            "each side keeps its own parameters"
        );

        let same = states(with_shading("grade(url(b.png), 0.5)"), css);
        a.on_computed(2, Some(&new), &same, now);
        let r = a.overlay_test(2, now + Duration::from_millis(500)).unwrap();
        assert!(r.vn_effect_fade.is_none(), "the same image interpolates");
        assert!((shading_of(&r).params[2] - 0.75).abs() < 1e-3);
    }

    #[test]
    fn different_effects_cross_fade() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: --shading 1s linear";
        let old = states(with_shading("frost(0.5)"), css);
        let new = states(with_shading("glow(10px, 0.5)"), css);
        a.on_computed(1, Some(&old), &new, now);
        let half = a.overlay_test(1, now + Duration::from_millis(250)).unwrap();
        let fade = half.vn_effect_fade.as_ref().expect("a cross-fade");
        assert_eq!(fade.from.id, gpui::effect_id::FROST);
        assert_eq!(shading_of(&half).id, gpui::effect_id::GLOW);
        assert!((fade.progress - 0.25).abs() < 1e-3);
        assert!(a.take_diagnostics().is_empty());

        // Back to frost halfway in: frost grows from the share it had, glow is what fades.
        let back = states(with_shading("frost(0.5)"), css);
        a.on_computed(1, Some(&new), &back, now + Duration::from_millis(250));
        let r = a.overlay_test(1, now + Duration::from_millis(750)).unwrap();
        let fade = r.vn_effect_fade.as_ref().expect("still a cross-fade");
        assert_eq!(fade.from.id, gpui::effect_id::GLOW);
        assert_eq!(shading_of(&r).id, gpui::effect_id::FROST);
        assert!((fade.progress - 0.875).abs() < 1e-3);
    }

    #[test]
    fn all_does_not_cover_shading_but_naming_it_does() {
        let mut a = Animator::new();
        let now = t0();
        let all = "transition: all 1s linear";
        let old = states(with_shading("frost(0.2)"), all);
        let new = states(with_shading("frost(0.8)"), all);
        a.on_computed(1, Some(&old), &new, now);
        assert!(
            a.overlay(1, &StyleRefinement::default(), now).is_none(),
            "`all` must not cover --shading"
        );
        assert!(a.take_diagnostics().is_empty());

        let named = "transition: all 1s linear, --shading 1s linear";
        let old = states(with_shading("frost(0.2)"), named);
        let new = states(with_shading("frost(0.8)"), named);
        a.on_computed(2, Some(&old), &new, now);
        assert!(a.overlay(2, &StyleRefinement::default(), now).is_some());
    }

    #[test]
    fn transitioning_to_none_fades_out() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: --shading 1s linear";
        let old = states(with_shading("frost(0.5)"), css);
        let new = states(with_shading("none"), css);
        a.on_computed(1, Some(&old), &new, now);
        let r = a.overlay_test(1, now + Duration::from_millis(500)).unwrap();
        assert!(!shading_of(&r).is_some());
        assert_eq!(
            r.vn_effect_fade.map(|f| f.from.id),
            Some(gpui::effect_id::FROST)
        );
    }

    #[test]
    fn an_effect_fades_in_from_and_out_to_an_unset_value() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: --shading 1s linear";
        let unset = states(StyleRefinement::default(), css);
        let glow = states(with_shading("glow(10px, 0.5)"), css);

        a.on_computed(1, Some(&unset), &glow, now);
        let r = a.overlay_test(1, now + Duration::from_millis(250)).unwrap();
        assert_eq!(shading_of(&r).id, gpui::effect_id::GLOW);
        let fade = r.vn_effect_fade.as_ref().expect("appearing fades in");
        assert!(!fade.from.is_some());
        assert!((fade.progress - 0.25).abs() < 1e-3);

        let mut a = Animator::new();
        a.on_computed(1, Some(&glow), &unset, now);
        let r = a.overlay_test(1, now + Duration::from_millis(250)).unwrap();
        assert!(!shading_of(&r).is_some());
        let fade = r.vn_effect_fade.as_ref().expect("disappearing fades out");
        assert_eq!(fade.from.id, gpui::effect_id::GLOW);
        assert!((fade.progress - 0.25).abs() < 1e-3);
    }

    #[test]
    fn an_animated_endpoint_keeps_the_whole_transition_animated() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: --shading 1s linear";
        let old = states(with_shading("noise(0.1, 2px, 0)"), css);
        let new = states(with_shading("noise(0.6, 2px, 24)"), css);
        a.on_computed(1, Some(&old), &new, now);
        let half = shading_of(&a.overlay_test(1, now + Duration::from_millis(500)).unwrap());
        assert!(half.animated, "grain must not freeze mid-transition");
        assert!((half.params[0] - 0.35).abs() < 1e-3);
        assert!((half.params[2] - 12.0).abs() < 1e-3);
    }

    fn rgb(r: f32, g: f32, b: f32) -> Hsla {
        Rgba { r, g, b, a: 1.0 }.into()
    }

    fn svg_states(c: Hsla, paint: Option<crate::SvgPaint>, css: &str) -> ComputedStates {
        let mut base = StyleRefinement::default();
        base.text.color = Some(c);
        let mut s = states(base, css);
        s.extras = crate::Extras {
            fill: paint,
            stroke: paint,
            ..Default::default()
        };
        s.color = Some(c);
        s
    }

    #[test]
    fn a_fill_track_follows_the_colour_the_sprite_is_tinted_with() {
        for css in ["transition: fill 1s linear", "transition: stroke 1s linear"] {
            let mut a = Animator::new();
            let now = t0();
            let (red, blue) = (rgb(1.0, 0.0, 0.0), rgb(0.0, 0.0, 1.0));
            let old = svg_states(red, Some(crate::SvgPaint::Current), css);
            let new = svg_states(blue, Some(crate::SvgPaint::Current), css);

            a.on_computed(1, Some(&old), &new, now);
            assert!(a.any_active(now), "{css} must start a track");

            let at = |ms: u64| {
                a.overlay_test(1, now + Duration::from_millis(ms))
                    .and_then(|r| r.text.color)
                    .unwrap_or_else(|| panic!("{css}: no tint at {ms}ms"))
            };
            let same = |a: Hsla, b: Hsla| {
                (a.h - b.h).abs() < 1e-4
                    && (a.s - b.s).abs() < 1e-4
                    && (a.l - b.l).abs() < 1e-4
                    && (a.a - b.a).abs() < 1e-4
            };
            assert!(same(at(0), red), "{css} starts where it was: {:?}", at(0));
            assert!(
                same(at(1000), blue),
                "{css} ends where it is going: {:?}",
                at(1000)
            );
            let half = at(500);
            assert!(
                !same(half, red) && !same(half, blue),
                "{css} interpolates: {half:?}"
            );
        }
    }

    #[test]
    fn an_svg_paint_of_none_snaps_instead_of_interpolating() {
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: fill 1s linear";
        let old = svg_states(rgb(1.0, 0.0, 0.0), Some(crate::SvgPaint::None), css);
        let new = svg_states(rgb(0.0, 0.0, 1.0), Some(crate::SvgPaint::Current), css);

        a.on_computed(1, Some(&old), &new, now);
        assert!(
            !a.any_active(now),
            "an unpainted endpoint has nothing to interpolate"
        );
        assert!(a.overlay_test(1, now).is_none());

        let bare = svg_states(rgb(0.0, 0.0, 1.0), None, css);
        a.on_computed(2, Some(&bare), &bare, now);
        assert!(a.overlay_test(2, now).is_none());
    }

    #[test]
    fn outline_longhands_share_a_ring_at_mid_transition() {
        let ring = |width, offset, color| StyleRefinement {
            vn_outline: Some(gpui::Outline {
                width: px(width),
                offset: px(offset),
                color,
                style: gpui::BorderStyle::Dashed,
            }),
            ..Default::default()
        };
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: outline-color 1s linear, outline-width 1s linear, outline-offset 1s linear";
        let (red, blue) = (rgb(1., 0., 0.), rgb(0., 0., 1.));
        let old = states(ring(2., -2., red), css);
        let new = states(ring(6., 4., blue), css);
        a.on_computed(1, Some(&old), &new, now);
        let half = a
            .overlay(1, &new.base, now + Duration::from_millis(500))
            .unwrap()
            .vn_outline
            .unwrap();
        assert_eq!(
            (half.width, half.offset, half.style),
            (px(4.), px(1.), gpui::BorderStyle::Dashed)
        );
        assert_eq!(half.color, lerp_color(red, blue, 0.5));
    }

    #[test]
    fn text_decoration_color_animates_without_refining_the_line_away() {
        fn decorated(c: Hsla) -> StyleRefinement {
            let mut r = StyleRefinement::default();
            r.text.underline = Some(gpui::UnderlineStyle {
                thickness: px(3.0),
                color: Some(c),
                style: gpui::DecorationStyle::Wavy,
                lines: Default::default(),
                offset: px(2.0),
            });
            r
        }
        let mut a = Animator::new();
        let now = t0();
        let css = "transition: text-decoration-color 1s linear";
        let (red, blue) = (rgb(1.0, 0.0, 0.0), rgb(0.0, 0.0, 1.0));
        let old = states(decorated(red), css);
        let new = states(decorated(blue), css);

        a.on_computed(1, Some(&old), &new, now);
        assert!(a.any_active(now));
        let base = decorated(red);
        let half = a
            .overlay(1, &base, now + Duration::from_millis(500))
            .unwrap();
        let u = half
            .text
            .underline
            .clone()
            .expect("the overlay carries a decoration");
        assert_eq!(
            u.thickness,
            px(3.0),
            "the base's thickness survives the overlay"
        );
        assert_eq!(u.style, gpui::DecorationStyle::Wavy);
        assert_eq!(u.offset, px(2.0), "…and its offset");
        let c = u.color.expect("with a colour of its own");
        assert!(c != red && c != blue, "interpolated, not snapped: {c:?}");

        let end = a
            .overlay(1, &base, now + Duration::from_millis(1000))
            .unwrap();
        let ended = end
            .text
            .underline
            .and_then(|u| u.color)
            .expect("a colour at the end");
        assert!(
            (ended.h - blue.h).abs() < 1e-4 && (ended.l - blue.l).abs() < 1e-4,
            "{ended:?}"
        );
    }
}

/// It holds its own `Rc<Keyframes>` rather than a name, because `overlay()` is called from the
/// render walk — which has a node id and a clock and no engine.
struct AnimRun {
    spec: AnimationSpec,
    frames: Rc<Keyframes>,
    properties: Box<[TransitionProperty]>,
    custom_context: Option<Rc<crate::CustomAnimationContext>>,
    start: Instant,
    pending: bool,
    started: bool,
    ended: bool,
    paused_for: Duration,
    paused_at: Option<Instant>,
    /// On a scroll or view timeline: what replaces the clock.
    scroll: Option<Box<scroll::Scrolled>>,
}

impl AnimRun {
    fn properties(frames: &Keyframes) -> Box<[TransitionProperty]> {
        TransitionProperty::keyframed()
            .filter(|property| {
                frames
                    .steps
                    .iter()
                    .any(|step| declares_keyframe(step, property))
            })
            .collect()
    }

    fn elapsed(&self, now: Instant) -> Duration {
        let raw = now.saturating_duration_since(self.start);
        let paused = self.paused_for
            + self
                .paused_at
                .map(|at| now.saturating_duration_since(at))
                .unwrap_or_default();
        raw.saturating_sub(paused)
    }

    fn phase(&self, now: Instant) -> Phase {
        self.spec.phase(self.elapsed(now))
    }

    /// Whether the clock still moves it.
    fn moving(&self, now: Instant) -> bool {
        self.scroll.is_none()
            && self.paused_at.is_none()
            && !matches!(self.phase(now), Phase::Finished { .. })
    }

    fn paint_progress(&self, now: Instant) -> Option<f32> {
        if let Some(scroll) = &self.scroll {
            return scroll.progress();
        }
        match self.phase(now) {
            Phase::Running { progress, .. } => Some(progress),
            Phase::Delayed if matches!(self.spec.fill, FillMode::Backwards | FillMode::Both) => {
                Some(self.spec.phase(self.spec.delay.wait()).progress_or(0.0))
            }
            Phase::Finished { progress }
                if matches!(self.spec.fill, FillMode::Forwards | FillMode::Both) =>
            {
                Some(progress)
            }
            _ => None,
        }
    }

    fn elapsed_seconds(&self, now: Instant) -> f32 {
        if self.scroll.is_some() {
            return 0.0;
        }
        self.spec.active_time(self.elapsed(now)).as_secs_f32()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimEventKind {
    TransitionRun,
    TransitionStart,
    TransitionCancel,
    TransitionEnd,
    AnimationStart,
    AnimationEnd,
    AnimationCancel,
}

#[derive(Clone, Debug)]
pub struct AnimEvent {
    pub node: u32,
    pub kind: AnimEventKind,
    pub name: String,
    /// `elapsedTime` in SECONDS, excluding the delay — the DOM's definition.
    pub elapsed: f32,
}

impl Animator {
    pub fn on_computed_animations(
        &mut self,
        node: u32,
        new: &ComputedStates,
        now: Instant,
        resolve: &dyn Fn(&str) -> Option<Rc<Keyframes>>,
    ) {
        self.registered_samples.get_mut().remove(&node);
        let wanted: Vec<AnimationSpec> = if self.reduce_motion {
            Vec::new()
        } else {
            new.animations
                .iter()
                .filter(|s| !s.is_inert())
                .cloned()
                .collect()
        };

        if wanted.is_empty() {
            if let Some(runs) = self.anims.remove(&node) {
                for run in runs {
                    self.cancel_event(node, &run, now);
                }
                self.note_scroll_runs(node);
            }
            return;
        }

        let mut previous = self.anims.remove(&node).unwrap_or_default();
        let mut runs: Vec<AnimRun> = Vec::with_capacity(wanted.len());
        for spec in wanted {
            // CSS restarts an animation when its NAME changes at that position in the list, and
            // only then: changing the duration or the easing retargets a RUNNING animation rather
            // than replaying it.
            let existing = previous.iter().position(|r| r.spec.name == spec.name);
            let Some(frames) = new.with_text_basis(|| resolve(&spec.name)) else {
                self.warn_once(format!(
                    "`animation-name: {}` names no @keyframes block in the stylesheet — \
                     nothing animates (a browser behaves the same way)",
                    spec.name
                ));
                continue;
            };
            match existing {
                Some(i) => {
                    let mut run = previous.remove(i);
                    match (run.paused_at, spec.play_state) {
                        (None, PlayState::Paused) => run.paused_at = Some(now),
                        (Some(at), PlayState::Running) => {
                            run.paused_for += now.saturating_duration_since(at);
                            run.paused_at = None;
                        }
                        _ => {}
                    }
                    let through = run.scroll.as_ref().map(|s| s.through(&run.spec));
                    run.spec = spec;
                    let known = match &run.scroll {
                        Some(scroll) => scroll.is_for(&frames),
                        None => Rc::ptr_eq(&run.frames, &frames),
                    };
                    if !known {
                        run.properties = AnimRun::properties(&frames);
                    }
                    Self::attach_run(&mut run, &frames, through, now);
                    if !known && run.scroll.is_none() {
                        run.frames = frames;
                    }
                    run.custom_context = new.custom_animation.clone();
                    run.follow(node, &mut self.events);
                    runs.push(run);
                }
                None => {
                    runs.push(AnimRun {
                        scroll: spec
                            .scroll_driven()
                            .then(|| Box::new(scroll::Scrolled::new(frames.clone()))),
                        paused_at: (spec.play_state == PlayState::Paused).then_some(now),
                        spec,
                        properties: AnimRun::properties(&frames),
                        frames,
                        custom_context: new.custom_animation.clone(),
                        start: now,
                        pending: true,
                        started: false,
                        ended: false,
                        paused_for: Duration::ZERO,
                    });
                }
            }
        }
        let leftovers: Vec<AnimRun> = previous;
        for run in leftovers {
            self.cancel_event(node, &run, now);
        }
        if runs.is_empty() {
            self.anims.remove(&node);
        } else {
            if runs.iter().any(|r| {
                r.custom_context
                    .as_ref()
                    .is_some_and(|scope| scope.registrations.iter().any(|k| scope.inheritable(k)))
            }) {
                self.inherited_sources.insert(node);
            }
            self.anims.insert(node, runs);
        }
        self.note_scroll_runs(node);
    }

    pub fn cancel_animations(&mut self, node: u32, now: Instant) {
        self.registered_samples.get_mut().remove(&node);
        if let Some(runs) = self.anims.remove(&node) {
            for run in runs {
                self.cancel_event(node, &run, now);
            }
            self.note_scroll_runs(node);
        }
    }

    pub fn has_animations(&self, node: u32) -> bool {
        self.anims.contains_key(&node)
    }

    /// No CSS animation of `node` is still to finish; a paused one is not finished, and one a
    /// scroll drives is not waited for.
    pub fn animations_finished(&self, node: u32, now: Instant) -> bool {
        self.anims.get(&node).is_none_or(|runs| {
            runs.iter().all(|run| {
                run.scroll.is_some()
                    || run.paused_at.is_none() && matches!(run.phase(now), Phase::Finished { .. })
            })
        })
    }

    fn cancel_event(&mut self, node: u32, run: &AnimRun, now: Instant) {
        // A run that already reported `animationend` finished; it was not cancelled, and the DOM
        // fires only one of the two.
        if run.ended || run.scroll.as_ref().is_some_and(|s| s.idle()) {
            return;
        }
        self.events.push(AnimEvent {
            node,
            kind: AnimEventKind::AnimationCancel,
            name: run.spec.name.to_string(),
            elapsed: run.elapsed_seconds(now).max(0.0),
        });
    }

    pub fn tick(&mut self, now: Instant) {
        if self.timed.is_empty() {
            return;
        }
        let mut events = Vec::new();
        for (&node, runs) in self.anims.iter_mut() {
            for run in runs.iter_mut().filter(|run| run.scroll.is_none()) {
                if run.pending {
                    run.pending = false;
                    run.start = now;
                    if run.paused_at.is_some() {
                        run.paused_at = Some(now);
                    }
                }
                let phase = run.phase(now);
                if !run.started && !matches!(phase, Phase::Delayed) {
                    run.started = true;
                    events.push(AnimEvent {
                        node,
                        kind: AnimEventKind::AnimationStart,
                        name: run.spec.name.to_string(),
                        elapsed: run.spec.active_time(Duration::ZERO).as_secs_f32(),
                    });
                }
                if !run.ended && matches!(phase, Phase::Finished { .. }) {
                    run.ended = true;
                    events.push(AnimEvent {
                        node,
                        kind: AnimEventKind::AnimationEnd,
                        name: run.spec.name.to_string(),
                        elapsed: run
                            .spec
                            .total()
                            .map(|t| run.spec.active_time(t).as_secs_f32())
                            .unwrap_or(0.0),
                    });
                }
            }
        }
        self.events.append(&mut events);
    }

    pub fn take_events(&mut self) -> Vec<AnimEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn moving_nodes(&self, now: Instant) -> impl Iterator<Item = u32> + '_ {
        let tracks = self
            .nodes
            .iter()
            .filter(move |(_, tracks)| tracks.iter().any(|t| !t.finished(now)))
            .map(|(&node, _)| node);
        let runs = self
            .timed_runs()
            .filter(move |(_, runs)| runs.iter().any(|run| run.moving(now)))
            .map(|(node, _)| node);
        let timeline = self.timeline_ms(now);
        let scripts = self
            .scripts
            .iter()
            .filter(move |(_, list)| list.iter().any(|a| a.running(timeline)))
            .map(|(&node, _)| node);
        let variables = self
            .variables
            .iter()
            .filter(move |(_, group)| group.tracks.iter().any(|t| t.end() > now))
            .map(|(&id, _)| id);
        tracks.chain(variables).chain(runs).chain(scripts)
    }

    fn timed_runs(&self) -> impl Iterator<Item = (u32, &Vec<AnimRun>)> {
        self.timed
            .iter()
            .filter_map(|&node| Some((node, self.anims.get(&node)?)))
    }

    pub fn any_animation(&self, now: Instant) -> bool {
        let css = self
            .timed_runs()
            .any(|(_, runs)| runs.iter().any(|run| run.moving(now)));
        css || {
            let timeline = self.timeline_ms(now);
            self.scripts.values().flatten().any(|a| a.running(timeline))
        }
    }

    /// The sample used for layout. A fresh clock read here can run a frame ahead of the box.
    pub fn frame_variable(&self, node: u32, name: &str) -> Option<String> {
        let samples = self.registered_samples.borrow();
        let (_, sample) = samples.get(&node)?;
        sample.2.get(name).map(str::to_owned)
    }

    /// Retire cancelled sources after the tree has restored their underlying values.
    pub fn inherited_samples(&mut self, now: Instant) -> Vec<(u32, Option<Rc<crate::Vars>>)> {
        if self.inherited_sources.is_empty() {
            return Vec::new();
        }
        let mut sources = std::mem::take(&mut self.inherited_sources);
        let mut samples = Vec::new();
        sources.retain(|&node| {
            let active = self.variables.contains_key(&node) || self.anims.contains_key(&node);
            let sample = if active {
                self.registered_overlay(node, now).map(|s| s.2.clone())
            } else {
                None
            };
            samples.push((node, sample));
            active
        });
        self.inherited_sources = sources;
        samples
    }

    pub fn animated_variable(&self, node: u32, name: &str, now: Instant) -> Option<String> {
        self.registered_overlay(node, now)?
            .2
            .get(name)
            .map(str::to_owned)
    }

    pub fn animated_extras(&self, node: u32, now: Instant) -> Option<crate::Extras> {
        self.registered_overlay(node, now)
            .map(|sample| sample.1.clone())
    }

    fn registered_overlay(
        &self,
        node: u32,
        now: Instant,
    ) -> Option<Rc<(StyleRefinement, crate::Extras, Rc<crate::Vars>)>> {
        if self.anims.is_empty() && self.variables.is_empty() {
            return None;
        }
        if let Some((at, sample)) = self.registered_samples.borrow().get(&node) {
            if *at == now {
                return Some(sample.clone());
            }
        }
        let runs = self.anims.get(&node).into_iter().flatten();
        let mut context = None;
        let mut samples = Vec::new();
        for run in runs {
            let Some(scope) = &run.custom_context else {
                continue;
            };
            let Some(progress) = run.paint_progress(now) else {
                continue;
            };
            for name in &scope.registrations {
                if scope.important_custom.contains(name) {
                    continue;
                }
                let declares = |step: &crate::Keyframe| {
                    step.custom
                        .as_ref()
                        .is_some_and(|list| list.iter().any(|(key, _)| key == name))
                };
                let Some(segment) = run.frames.segment_steps(&declares, progress) else {
                    continue;
                };
                let endpoint = |step: Option<&crate::Keyframe>| {
                    step.and_then(|s| scope.keyframe_value(s, name))
                        .or_else(|| {
                            crate::registered::Value::parse(
                                &scope.vars,
                                name,
                                scope.vars.get(name)?,
                            )
                        })
                };
                let (Some(from), Some(to)) = (endpoint(segment.from), endpoint(segment.to)) else {
                    continue;
                };
                let t = segment
                    .easing
                    .unwrap_or(run.spec.easing)
                    .eval(segment.t.clamp(0., 1.));
                samples.push((name.clone(), from.mix(&to, t).css()));
                context = Some(scope);
            }
        }
        if let Some(group) = self.variables.get(&node) {
            for track in &group.tracks {
                samples.push((track.name.clone(), track.value(now).css()));
            }
            context = Some(&group.scope);
        }
        if context.is_none() && !self.registered_samples.borrow().is_empty() {
            self.registered_samples.borrow_mut().remove(&node);
        }
        context.map(|scope| {
            let sample = Rc::new(scope.sample(&samples));
            self.registered_samples
                .borrow_mut()
                .insert(node, (now, sample.clone()));
            sample
        })
    }

    fn animation_overlay(
        &self,
        node: u32,
        base: &StyleRefinement,
        now: Instant,
    ) -> Option<StyleRefinement> {
        if self.anims.is_empty() && self.variables.is_empty()
            || !self.anims.contains_key(&node) && !self.variables.contains_key(&node)
        {
            return None;
        }
        let runs = self.anims.get(&node).into_iter().flatten();
        let mut out = self
            .registered_overlay(node, now)
            .map(|sample| sample.0.clone());
        for run in runs {
            let Some(progress) = run.paint_progress(now) else {
                continue;
            };
            let r = out.get_or_insert_with(StyleRefinement::default);
            let keywords = self.keywords.contains(&node);
            apply_keyframes(r, base, run, progress, keywords);
        }
        out
    }
}

impl Phase {
    fn progress_or(self, default: f32) -> f32 {
        match self {
            Phase::Running { progress, .. } | Phase::Finished { progress } => progress,
            Phase::Delayed => default,
        }
    }
}

fn apply_keyframes(
    out: &mut StyleRefinement,
    base: &StyleRefinement,
    run: &AnimRun,
    progress: f32,
    keywords: bool,
) {
    for property in &run.properties {
        let Some(segment) = run
            .frames
            .segment_steps(&|step| declares_keyframe(step, property), progress)
        else {
            continue;
        };
        // Needed for Tailwind's `pulse` (`50% { opacity: .5 }` only): without the fallback both
        // ends are unset and the animation sits at 0.5.
        let implicit = || match slot_of(base, property) {
            Slot::Missing => initial(property).map_or(Slot::Missing, Slot::Value),
            slot => slot,
        };
        let from = segment
            .from
            .map(|k| keyframe_slot(k, property, base))
            .unwrap_or_else(implicit);
        let to = segment
            .to
            .map(|k| keyframe_slot(k, property, base))
            .unwrap_or_else(implicit);
        let (from, to) = size_pair(&from, &to, property, keywords).unwrap_or((from, to));
        let Some((a, b)) = keyframe_pair(from, to, segment.t, out, base, property) else {
            continue;
        };
        let easing = segment.easing.unwrap_or(run.spec.easing);
        install(
            out,
            base,
            property,
            lerp(a, b, easing.eval(segment.t.clamp(0.0, 1.0))),
        );
    }
}

#[cfg(test)]
mod border_colors_regressions {
    use super::*;
    #[test]
    fn transition_interpolates_each_border_side_and_uniform_shorthand_resets_it() {
        let mut before = StyleRefinement::default();
        before.border_color = Some(gpui::red());
        before.vn_border_colors.left = Some(Some(gpui::blue()));
        let mut after = StyleRefinement::default();
        after.border_color = Some(gpui::green());
        let (Slot::Value(a), Slot::Value(b)) = (
            slot_of(&before, &TransitionProperty::BorderColor),
            slot_of(&after, &TransitionProperty::BorderColor),
        ) else {
            panic!("border endpoints missing")
        };
        let (a, b) = unify(a, b).expect("uniform and per-side colours interpolate");
        let mut overlay = StyleRefinement::default();
        install(
            &mut overlay,
            &after,
            &TransitionProperty::BorderColor,
            lerp(a, b, 0.5),
        );
        assert_ne!(overlay.vn_border_colors.left, overlay.vn_border_colors.top);
        install(
            &mut overlay,
            &before,
            &TransitionProperty::BorderColor,
            Animatable::Color(gpui::green()),
        );
        assert_eq!(overlay.vn_border_colors.left, Some(None));
        clear(&mut overlay, &TransitionProperty::BorderColor);
        assert_eq!(overlay.vn_border_colors.left, None);
        assert_eq!(overlay.border_color, None);
    }
}

#[cfg(test)]
mod size_interpolation {
    use super::*;
    use gpui::{px, VnCalcSize, VnSizeBasis};
    use std::rc::Rc;

    fn computed(style: &str) -> ComputedStates {
        let mut diagnostics = Vec::new();
        let inline = crate::parse_inline_style(
            &format!("{style}; transition: height 1s linear"),
            &mut diagnostics,
        );
        let mut base = inline.refinement.map(|r| (*r).clone()).unwrap_or_default();
        let transitions = inline.transitions.map(|t| (*t).clone()).unwrap_or_default();
        for (name, value) in inline.dynamic.iter() {
            crate::mapper::apply_dynamic(
                name,
                value,
                &crate::Vars::default(),
                &crate::Env::default(),
                &mut base,
                &mut crate::Extras::default(),
                &mut diagnostics,
            );
        }
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        ComputedStates {
            base: Rc::new(base),
            transitions: Rc::new(transitions),
            ..Default::default()
        }
    }

    fn height_at(keywords: bool, from: &str, to: &str, ms: u64) -> Option<Length> {
        let mut a = Animator::new();
        a.set_interpolate_keywords(1, keywords);
        let now = Instant::now();
        a.on_computed(1, Some(&computed(from)), &computed(to), now);
        a.overlay(
            1,
            &StyleRefinement::default(),
            now + Duration::from_millis(ms),
        )
        .and_then(|r| r.size.height)
    }

    fn auto_times(scale: f32, pixels: f32) -> Option<Length> {
        Some(Length::VnCalcSize(VnCalcSize {
            basis: VnSizeBasis::Auto,
            scale,
            offset: px(pixels).into(),
        }))
    }

    #[test]
    fn allow_keywords_interpolates_auto_with_a_length() {
        assert_eq!(
            height_at(true, "height: 0px", "height: auto", 250),
            auto_times(0.25, 0.)
        );
        assert_eq!(
            height_at(true, "height: auto", "height: 40px", 250),
            auto_times(0.75, 10.)
        );
        assert_eq!(
            height_at(true, "height: 10px", "width: 1px", 500),
            auto_times(0.5, 5.),
            "an unset height is auto"
        );
    }

    #[test]
    fn numeric_only_snaps_between_auto_and_a_length() {
        assert_eq!(height_at(false, "height: 0px", "height: auto", 250), None);
    }

    #[test]
    fn calc_size_interpolates_without_allow_keywords() {
        assert_eq!(
            height_at(false, "height: 0px", "height: calc-size(auto, size)", 500),
            auto_times(0.5, 0.)
        );
        assert_eq!(
            height_at(
                false,
                "height: calc-size(auto, size + 20px)",
                "height: 100px",
                500
            ),
            auto_times(0.5, 60.)
        );
        assert_eq!(
            height_at(
                false,
                "height: calc-size(auto, size * 0.5)",
                "height: auto",
                500
            ),
            auto_times(0.75, 0.)
        );
        assert_eq!(
            height_at(false, "height: 50%", "height: calc-size(auto, size)", 500),
            Some(Length::VnCalcSize(VnCalcSize {
                basis: VnSizeBasis::Auto,
                scale: 0.5,
                offset: DefiniteLength::Fraction(0.25),
            }))
        );
    }

    #[test]
    fn different_bases_do_not_interpolate() {
        assert_eq!(
            height_at(
                true,
                "height: calc-size(fit-content, size)",
                "height: calc-size(min-content, size)",
                500
            ),
            None
        );
    }

    #[test]
    fn a_script_animation_to_auto_interpolates_under_allow_keywords() {
        let frames = [
            ScriptFrame {
                offset: 0.,
                range: None,
                easing: None,
                decls: vec![("height".into(), "0px".into())],
            },
            ScriptFrame {
                offset: 1.,
                range: None,
                easing: None,
                decls: vec![("height".into(), "auto".into())],
            },
        ];
        let (frames, notes) =
            script_keyframes(&frames, &crate::Vars::default(), &crate::Env::default());
        assert!(notes.diagnostics.is_empty(), "{notes:?}");
        let mut a = Animator::new();
        let t0 = Instant::now();
        a.set_timeline_origin(t0);
        a.set_interpolate_keywords(7, true);
        a.script_set(
            1,
            7,
            frames,
            ScriptTiming {
                duration: 1000.,
                ..ScriptTiming::default()
            },
        );
        a.script_clock(
            1,
            ScriptClock {
                start: Some(0.),
                hold: None,
                rate: 1.,
            },
        );
        let height = a
            .overlay(
                7,
                &StyleRefinement::default(),
                t0 + Duration::from_millis(400),
            )
            .and_then(|r| r.size.height);
        assert_eq!(height, auto_times(0.4, 0.));
        a.retain_attached(|_| false, t0 + Duration::from_millis(400));
        let detached_height = a
            .overlay(
                7,
                &StyleRefinement::default(),
                t0 + Duration::from_millis(600),
            )
            .and_then(|r| r.size.height);
        assert_eq!(detached_height, auto_times(0.6, 0.));
    }
}
