//! Animated values as lists of numbers that move independently, which is what a spring needs to
//! keep a velocity: colours are premultiplied, shadows weighted, corners in half corners.

use gpui::{Hsla, Rgba, TransformLength, TransformSpec, VnFilterFunction};

use super::{Animatable, Shadow};
use crate::registered::Value;

/// How close to its target a part has to be to look at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Unit {
    /// CSS pixels: a tenth of a device pixel.
    Length,
    /// Rems, by the same measure.
    Rem,
    /// Opacity and colour channels: half a step of 8 bits.
    Level,
    /// Scale, radians, and shares of a box, whose edge is taken to be 500 device pixels away.
    Share,
    /// A number in a unit of its own, with the step nobody sees.
    Step(f32),
}

impl Unit {
    pub fn tolerance(self, device_scale: f32) -> f32 {
        let pixel = 0.1 / device_scale.max(0.1);
        match self {
            Unit::Length => pixel,
            Unit::Rem => pixel / crate::rem_basis().max(1.0),
            Unit::Level => 0.5 / 255.0,
            Unit::Share => 2e-4,
            Unit::Step(step) => step,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Part {
    pub value: f32,
    pub unit: Unit,
}

/// A value a spring can move part by part.
pub(super) trait Parts: Clone + PartialEq {
    /// Empty when the value only moves as a whole.
    fn parts(&self) -> Vec<Part>;
    /// `self` with its parts replaced; `from` and `to` bound the brightness of a colour.
    fn with_parts(&self, parts: &[f32], from: &Self, to: &Self) -> Self;
    fn mix(from: &Self, to: &Self, t: f32) -> Self;
}

fn part(value: f32, unit: Unit) -> Part {
    Part { value, unit }
}

fn color_parts(out: &mut Vec<Part>, color: Hsla, weight: f32) {
    let c = Rgba::from(color);
    out.extend([c.r, c.g, c.b].map(|v| part(v * c.a * weight, Unit::Level)));
    out.push(part(c.a * weight, Unit::Level));
}

fn brightest(colors: &[Hsla]) -> f32 {
    colors
        .iter()
        .map(|&c| Rgba::from(c))
        .fold(1.0, |top, c| top.max(c.r).max(c.g).max(c.b))
}

fn color_from(parts: &[f32], weight: f32, was: Hsla, top: f32) -> Hsla {
    let sum = parts[3];
    if sum <= 0.0 || weight <= 0.0 {
        return Hsla { a: 0.0, ..was };
    }
    let channel = |v: f32| (v / sum).clamp(0.0, top);
    Hsla::from(Rgba {
        r: channel(parts[0]),
        g: channel(parts[1]),
        b: channel(parts[2]),
        a: (sum / weight).clamp(0.0, 1.0),
    })
}

fn transform_parts(t: &TransformSpec) -> Vec<Part> {
    let mut out: Vec<Part> = translation(t)
        .into_iter()
        .flat_map(|[px, x, y]| {
            [
                part(px, Unit::Length),
                part(x, Unit::Share),
                part(y, Unit::Share),
            ]
        })
        .collect();
    out.extend([t.rotate, t.scale.0, t.scale.1, t.shear].map(|v| part(v, Unit::Share)));
    out
}

fn translation(t: &TransformSpec) -> [[f32; 3]; 2] {
    let split = |v: TransformLength| match v {
        TransformLength::Pixels(v) => (v, 0.0),
        TransformLength::Fraction(v) => (0.0, v),
        TransformLength::Calc { fraction, pixels } => (pixels, fraction),
    };
    t.translation_basis.unwrap_or_else(|| {
        let ((x, w), (y, h)) = (split(t.translate.0), split(t.translate.1));
        [[x, w, 0.0], [y, 0.0, h]]
    })
}

fn transform_from(was: &TransformSpec, parts: &[f32]) -> TransformSpec {
    let row = |at: usize| [parts[at], parts[at + 1], parts[at + 2]];
    let rows = [row(0), row(3)];
    let mut out = *was;
    if was.translation_basis.is_some() || rows[0][2] != 0.0 || rows[1][1] != 0.0 {
        out.translation_basis = Some(rows);
    } else {
        let join = |pixels: f32, fraction: f32| match (pixels, fraction) {
            (_, 0.0) => TransformLength::Pixels(pixels),
            (0.0, _) => TransformLength::Fraction(fraction),
            _ => TransformLength::Calc { fraction, pixels },
        };
        out.translate = (join(rows[0][0], rows[0][1]), join(rows[1][0], rows[1][2]));
    }
    out.rotate = parts[6];
    out.scale = (parts[7], parts[8]);
    out.shear = parts[9];
    out
}

const TEXT_SHADOW_PARTS: usize = 7;
const BOX_SHADOW_PARTS: usize = 9;

fn filter_parts(out: &mut Vec<Part>, function: VnFilterFunction, current: Hsla) {
    match function {
        VnFilterFunction::Blur(radius) => out.push(part(radius.as_f32(), Unit::Length)),
        VnFilterFunction::Brightness(n)
        | VnFilterFunction::Grayscale(n)
        | VnFilterFunction::Saturate(n) => out.push(part(n, Unit::Level)),
        VnFilterFunction::DropShadow(shadow) => {
            color_parts(out, shadow.color.unwrap_or(current), 1.0);
            out.extend(
                [shadow.offset.x, shadow.offset.y, shadow.blur]
                    .map(|v| part(v.as_f32(), Unit::Length)),
            );
        }
    }
}

/// `was` with the first of `parts`, which it takes its own from.
fn filter_from(was: VnFilterFunction, parts: &mut &[f32]) -> VnFilterFunction {
    let mut next = || {
        let (value, rest) = parts.split_first().unwrap_or((&0.0, &[]));
        *parts = rest;
        *value
    };
    match was {
        VnFilterFunction::Blur(_) => VnFilterFunction::Blur(gpui::px(next().max(0.0))),
        VnFilterFunction::Brightness(_) => VnFilterFunction::Brightness(next().max(0.0)),
        VnFilterFunction::Grayscale(_) => VnFilterFunction::Grayscale(next().clamp(0.0, 1.0)),
        VnFilterFunction::Saturate(_) => VnFilterFunction::Saturate(next().max(0.0)),
        VnFilterFunction::DropShadow(shadow) => {
            let color: [f32; 4] = std::array::from_fn(|_| next());
            VnFilterFunction::DropShadow(gpui::VnDropShadow {
                color: (shadow.color).map(|c| color_from(&color, 1.0, c, brightest(&[c]))),
                offset: gpui::point(gpui::px(next()), gpui::px(next())),
                blur: gpui::px(next().max(0.0)),
            })
        }
    }
}

impl Parts for Animatable {
    fn parts(&self) -> Vec<Part> {
        use Animatable::*;
        let mut out = Vec::new();
        match self {
            Number(n) => out.push(part(*n, Unit::Level)),
            Pixels(p) => out.push(part(p.as_f32(), Unit::Length)),
            Rems(r) => out.push(part(r.0, Unit::Rem)),
            Color(c) => color_parts(&mut out, *c, 1.0),
            BorderColors(sides) => sides.iter().for_each(|c| color_parts(&mut out, *c, 1.0)),
            Transform(t) => out = transform_parts(t),
            Size(form) => out.extend([
                part(form.scale, Unit::Share),
                part(form.fraction, Unit::Share),
                part(form.pixels, Unit::Length),
            ]),
            ObjectPosition(p) => out.extend([
                part(p.x_fraction, Unit::Share),
                part(p.x_offset.as_f32(), Unit::Length),
                part(p.y_fraction, Unit::Share),
                part(p.y_offset.as_f32(), Unit::Length),
            ]),
            CornerShape(shape) => out.push(part(shape.half_corner(), Unit::Share)),
            Filters(list) => (list.functions.iter())
                .for_each(|function| filter_parts(&mut out, *function, list.current)),
            TextShadows(list) => {
                for s in list.list() {
                    color_parts(&mut out, s.color.unwrap_or(list.current), 1.0);
                    out.extend(
                        [s.offset.x, s.offset.y, s.blur_radius]
                            .map(|v| part(v.as_f32(), Unit::Length)),
                    );
                }
            }
            BoxShadows(list) => {
                for s in &list.shadows[..list.len] {
                    color_parts(&mut out, s.color, 1.0 - s.current_weight);
                    out.push(part(s.current_weight, Unit::Level));
                    out.extend(
                        [s.x, s.y, s.blur, s.spread].map(|v| part(v.as_f32(), Unit::Length)),
                    );
                }
            }
            Effect(spec) => out.extend(spec.params.iter().enumerate().map(|(slot, &v)| {
                let length = spec.length_mask & (1 << slot) != 0;
                part(v, if length { Unit::Length } else { Unit::Share })
            })),
            EffectFade(..) | Display(_) | ContentHidden(_) | Cursor(_) | FlexDirection(_)
            | FlexWrap(_) | Overflow(_) => {}
        }
        out
    }

    fn with_parts(&self, parts: &[f32], from: &Self, to: &Self) -> Self {
        use Animatable::*;
        let px = |at: usize| gpui::px(parts[at]);
        match self {
            Number(_) => Number(parts[0]),
            Pixels(_) => Pixels(px(0)),
            Rems(_) => Rems(gpui::Rems(parts[0])),
            Color(was) => {
                let ends = [from, to].map(|v| if let Color(c) = v { *c } else { *was });
                Color(color_from(parts, 1.0, *was, brightest(&ends)))
            }
            BorderColors(was) => BorderColors(std::array::from_fn(|side| {
                let ends = [from, to].map(|v| match v {
                    BorderColors(c) => c[side],
                    _ => was[side],
                });
                color_from(&parts[side * 4..], 1.0, was[side], brightest(&ends))
            })),
            Transform(t) => Transform(transform_from(t, parts)),
            Size(form) => Size(super::SizeForm {
                scale: parts[0],
                fraction: parts[1],
                pixels: parts[2],
                ..*form
            }),
            ObjectPosition(_) => ObjectPosition(gpui::ObjectPosition {
                x_fraction: parts[0],
                x_offset: px(1),
                y_fraction: parts[2],
                y_offset: px(3),
            }),
            CornerShape(_) => CornerShape(gpui::CornerShape::from_half_corner(parts[0])),
            Filters(was) => {
                let mut rest = parts;
                let functions = was.functions.iter();
                Filters(crate::filter::FilterList {
                    functions: functions.map(|was| filter_from(*was, &mut rest)).collect(),
                    current: was.current,
                })
            }
            TextShadows(was) => {
                let mut out = *was;
                for index in 0..was.len {
                    let parts = &parts[index * TEXT_SHADOW_PARTS..];
                    let shadow = &mut out.shadows[index];
                    shadow.color = shadow
                        .color
                        .map(|c| color_from(parts, 1.0, c, brightest(&[c])));
                    shadow.offset = gpui::point(gpui::px(parts[4]), gpui::px(parts[5]));
                    shadow.blur_radius = gpui::px(parts[6].max(0.0));
                }
                TextShadows(out)
            }
            BoxShadows(was) => {
                let mut out = *was;
                for index in 0..was.len {
                    let parts = &parts[index * BOX_SHADOW_PARTS..];
                    let shadow = &mut out.shadows[index];
                    let current_weight = parts[4].clamp(0.0, 1.0);
                    let px = |at: usize| gpui::px(parts[at]);
                    *shadow = Shadow {
                        color: color_from(
                            parts,
                            1.0 - current_weight,
                            shadow.color,
                            brightest(&[shadow.color]),
                        ),
                        current_weight,
                        x: px(5),
                        y: px(6),
                        blur: px(7).max(gpui::px(0.0)),
                        spread: px(8),
                        inset: shadow.inset,
                    };
                }
                BoxShadows(out)
            }
            Effect(was) => {
                let mut out = was.clone();
                for (slot, value) in out.params.iter_mut().enumerate() {
                    if was.discrete_mask & (1 << slot) == 0 {
                        *value = parts[slot];
                    }
                }
                Effect(out)
            }
            _ => self.clone(),
        }
    }

    fn mix(from: &Self, to: &Self, t: f32) -> Self {
        super::lerp(from.clone(), to.clone(), t)
    }
}

impl Parts for Value {
    fn parts(&self) -> Vec<Part> {
        match self {
            Value::Scalar(n, unit) => vec![part(
                *n,
                match *unit {
                    "px" => Unit::Length,
                    "%" => Unit::Step(0.02),
                    "deg" => Unit::Step(0.01),
                    "ms" => Unit::Step(0.1),
                    _ => Unit::Step(1e-3),
                },
            )],
            Value::Integer(n) => vec![part(*n as f32, Unit::Step(0.1))],
            Value::LengthPercentage(share, px) => {
                vec![part(*share, Unit::Step(0.02)), part(*px, Unit::Length)]
            }
            Value::Color([r, g, b, a]) => [r * a, g * a, b * a, *a]
                .map(|v| part(v, Unit::Level))
                .to_vec(),
            Value::Transform(t) => transform_parts(t),
            Value::List(items, _) => items.iter().flat_map(Self::parts).collect(),
            Value::Discrete(_) => Vec::new(),
        }
    }

    fn with_parts(&self, parts: &[f32], from: &Self, to: &Self) -> Self {
        match self {
            Value::Scalar(_, unit) => Value::Scalar(parts[0], unit),
            Value::Integer(_) => Value::Integer((parts[0] + 0.5).floor() as i32),
            Value::LengthPercentage(..) => Value::LengthPercentage(parts[0], parts[1]),
            Value::Color(_) => {
                let alpha = parts[3].clamp(0.0, 1.0);
                let channel = |i: usize| {
                    if alpha <= 0.0 {
                        0.0
                    } else {
                        parts[i] / parts[3]
                    }
                };
                Value::Color([channel(0), channel(1), channel(2), alpha])
            }
            Value::Transform(t) => Value::Transform(Box::new(transform_from(t, parts))),
            Value::List(items, separator) => {
                let mut rest = parts;
                let items = items
                    .iter()
                    .map(|item| {
                        let (own, after) = rest.split_at(item.parts().len());
                        rest = after;
                        item.with_parts(own, from, to)
                    })
                    .collect();
                Value::List(items, separator)
            }
            Value::Discrete(_) => self.clone(),
        }
    }

    fn mix(from: &Self, to: &Self, t: f32) -> Self {
        from.mix(to, t)
    }
}

/// Rewrites a velocity measured on `from` for a value [`super::unify`] turned into `into`.
pub(super) fn convert(velocity: Vec<f32>, from: &Animatable, into: &Animatable) -> Vec<f32> {
    use Animatable::*;
    let rem = crate::rem_basis();
    let scaled = |by: f32| velocity.iter().map(|v| v * by).collect::<Vec<_>>();
    match (from, into) {
        (Color(_), BorderColors(_)) => velocity.repeat(4),
        (Pixels(_), Rems(_)) => scaled(1.0 / rem),
        (Rems(_), Pixels(_)) => scaled(rem),
        (Pixels(_), Size(_)) if velocity.len() == 1 => vec![0.0, 0.0, velocity[0]],
        (Rems(_), Size(_)) if velocity.len() == 1 => vec![0.0, 0.0, velocity[0] * rem],
        _ => velocity,
    }
}
