//! vue-native: CSS filter function lists, and the colour matrices they are drawn with.

use crate::{Hsla, Pixels, Point, VnColorMatrix, px};
#[cfg(feature = "schemars")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Four rows of five coefficients over unpremultiplied RGBA, the last of each its bias.
pub type VnColorStage = [f32; 20];

/// CSS `drop-shadow()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct VnDropShadow {
    /// How far the shadow lies from what casts it.
    pub offset: Point<Pixels>,
    /// The Gaussian's sigma.
    pub blur: Pixels,
    /// `None` is `currentColor`.
    pub color: Option<Hsla>,
}

/// One function of a CSS `filter` or `backdrop-filter` list.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub enum VnFilterFunction {
    /// `blur()`, by its sigma.
    Blur(Pixels),
    /// `brightness()`: a factor, 0 or more.
    Brightness(f32),
    /// `grayscale()`: an amount from 0 to 1.
    Grayscale(f32),
    /// `saturate()`: a factor, 0 or more.
    Saturate(f32),
    /// `drop-shadow()`.
    DropShadow(VnDropShadow),
}

impl VnFilterFunction {
    /// The function that changes nothing, which a shorter list is extended with.
    pub fn initial(self) -> Self {
        match self {
            Self::Blur(_) => Self::Blur(px(0.)),
            Self::Brightness(_) => Self::Brightness(1.),
            Self::Grayscale(_) => Self::Grayscale(0.),
            Self::Saturate(_) => Self::Saturate(1.),
            Self::DropShadow(shadow) => Self::DropShadow(VnDropShadow {
                color: shadow.color.map(|color| color.opacity(0.)),
                ..VnDropShadow::default()
            }),
        }
    }

    /// Whether the function changes no pixel.
    pub fn is_identity(self) -> bool {
        match self {
            Self::Blur(radius) => radius <= px(0.),
            Self::Brightness(factor) | Self::Saturate(factor) => factor == 1.,
            Self::Grayscale(amount) => amount == 0.,
            Self::DropShadow(_) => false,
        }
    }

    fn color_stage(self) -> Option<VnColorStage> {
        // Filter Effects 1 gives `grayscale()` finer luma weights than `saturate()`.
        let (keep, [r, g, b]) = match self {
            Self::Brightness(k) => {
                let mut stage = VnColorMatrix::IDENTITY;
                (stage[0], stage[6], stage[12]) = (k, k, k);
                return Some(stage);
            }
            Self::Grayscale(amount) => (1. - amount, [0.2126, 0.7152, 0.0722]),
            Self::Saturate(factor) => (factor, [0.213, 0.715, 0.072]),
            Self::Blur(_) | Self::DropShadow(_) => return None,
        };
        let rest = 1. - keep;
        Some([
            r + (1. - r) * keep,
            g * rest,
            b * rest,
            0.,
            0., //
            r * rest,
            g + (1. - g) * keep,
            b * rest,
            0.,
            0., //
            r * rest,
            g * rest,
            b + (1. - b) * keep,
            0.,
            0., //
            0.,
            0.,
            0.,
            1.,
            0.,
        ])
    }

    /// Whether no colour within the range leaves it, so that nothing is clamped after the function.
    fn keeps_range(self) -> bool {
        match self {
            Self::Brightness(factor) | Self::Saturate(factor) => factor <= 1.,
            _ => true,
        }
    }
}

/// The colour functions of `list` in order, as matrices whose results are clamped one by one.
pub fn vn_color_stages(list: &[VnFilterFunction]) -> Vec<VnColorStage> {
    color_stages(list).0
}

/// The colour functions of `list` in order, as the fewest matrices that clamp where the list does.
fn color_stages(list: &[VnFilterFunction]) -> (Vec<VnColorStage>, bool) {
    let mut stages: Vec<VnColorStage> = Vec::new();
    let mut keeps_range = true;
    for function in list.iter().filter(|function| !function.is_identity()) {
        let Some(stage) = function.color_stage() else {
            continue;
        };
        match stages.last_mut().filter(|_| keeps_range) {
            Some(last) => *last = compose(&stage, last),
            None => stages.push(stage),
        }
        keeps_range = function.keeps_range();
    }
    (stages, keeps_range)
}

/// `after` applied to what `before` gives.
fn compose(after: &VnColorStage, before: &VnColorStage) -> VnColorStage {
    std::array::from_fn(|index| {
        let (row, column) = (index / 5 * 5, index % 5);
        let bias = if column == 4 { after[row + 4] } else { 0. };
        (0..4).fold(bias, |sum, k| sum + after[row + k] * before[k * 5 + column])
    })
}

/// Colour matrices an isolated layer is composited through.
#[derive(Clone, Debug, PartialEq)]
pub struct VnColorFilter {
    /// Stable identity of the filtered element within this window's scene, as
    /// [`VnColorMatrix::group_id`].
    pub group_id: u64,
    /// Applied in order, each result clamped before the next reads it.
    pub stages: Vec<VnColorStage>,
    /// Whether the matrices are over linear RGB.
    pub linear_rgb: bool,
    /// Whether every stage leaves alpha as it is, so that only what was painted changes.
    pub keeps_alpha: bool,
    /// The most a channel may hold after a stage, sRGB-encoded: 1 is SDR white.
    pub light: f32,
}

impl From<VnColorMatrix> for VnColorFilter {
    fn from(matrix: VnColorMatrix) -> Self {
        Self {
            group_id: matrix.group_id,
            stages: vec![matrix.values],
            linear_rgb: matrix.linear_rgb,
            keeps_alpha: false,
            light: 1.,
        }
    }
}

/// The isolated layers a `filter` list paints its element through, the outermost first.
#[derive(Clone, Debug)]
pub(crate) struct VnFilterLayers {
    pub(crate) outer: Option<Arc<VnColorFilter>>,
    /// Cast by the element after `inner`, under it.
    pub(crate) shadow: Option<VnDropShadow>,
    pub(crate) inner: Option<Arc<VnColorFilter>>,
}

impl VnFilterLayers {
    /// `None` for a list that needs no layer. `blur()` is not drawn here, nor is a shadow unless
    /// the element `casts` one.
    pub(crate) fn new(
        list: &[VnFilterFunction],
        element: u64,
        casts: bool,
        light: f32,
    ) -> Option<Self> {
        let shadow =
            list.iter().enumerate().filter(|_| casts).find_map(
                |(index, function)| match function {
                    VnFilterFunction::DropShadow(shadow) => Some((index, *shadow)),
                    _ => None,
                },
            );
        let filter = |list: &[VnFilterFunction], part: u64| {
            let (stages, _) = color_stages(list);
            (!stages.is_empty()).then(|| {
                // Two elements that share a key but not a filter never share a group.
                let group_id = match element {
                    0 => 0,
                    element => stages
                        .iter()
                        .flatten()
                        .fold(element ^ part, |key, value| {
                            (key ^ u64::from(value.to_bits()))
                                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                                .rotate_left(23)
                        })
                        .max(1),
                };
                Arc::new(VnColorFilter {
                    group_id,
                    stages,
                    linear_rgb: false,
                    keeps_alpha: true,
                    light,
                })
            })
        };
        let (before, after) = match shadow {
            Some((index, _)) => (&list[..index], &list[index + 1..]),
            None => (&list[..0], list),
        };
        let layers = Self {
            outer: filter(after, 1),
            shadow: shadow.map(|(_, shadow)| shadow),
            inner: filter(before, 2),
        };
        (layers.outer.is_some() || layers.shadow.is_some() || layers.inner.is_some())
            .then_some(layers)
    }
}

/// What a `backdrop-filter` list does to the pixels behind an element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VnBackdropFilter {
    /// The sigma of its `blur()`, 0 without one.
    pub blur: Pixels,
    /// The colour matrices ahead of the blur: only those that clip, since the others give the same
    /// after it.
    pub before: Vec<VnColorStage>,
    /// The colour matrices after the blur.
    pub after: Vec<VnColorStage>,
    /// Whether it goes into the isolated layer being painted, under all of its content, and shows
    /// what is behind that layer. The layer's own filter then covers it.
    pub behind_group: bool,
}

impl VnBackdropFilter {
    /// What an element with the `backdrop-filter` `list` and the `filter` `own` paints of its
    /// backdrop, which its `filter` covers as it does the rest of the element. The first `blur()`
    /// counts. `drop-shadow()` does not apply to a backdrop here.
    pub fn new(list: &[VnFilterFunction], own: &[VnFilterFunction]) -> Self {
        let joined;
        let blurs = list.len();
        let list = if own.is_empty() {
            list
        } else {
            joined = [list, own].concat();
            &joined
        };
        let blur =
            (list[..blurs].iter().enumerate()).find_map(|(index, function)| match function {
                VnFilterFunction::Blur(radius) if *radius > px(0.) => Some((index, *radius)),
                _ => None,
            });
        if let Some((index, blur)) = blur {
            let (before, keeps_range) = color_stages(&list[..index]);
            if before.len() > 1 || !keeps_range {
                return Self {
                    blur,
                    before,
                    after: color_stages(&list[index + 1..]).0,
                    behind_group: false,
                };
            }
        }
        Self {
            blur: blur.map_or(px(0.), |(_, blur)| blur),
            before: Vec::new(),
            after: color_stages(list).0,
            behind_group: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter_test_scene::reference;
    use VnFilterFunction::*;

    fn apply(stages: &[VnColorStage], color: [f32; 3], light: f32) -> [f32; 3] {
        stages.iter().fold(color, |[r, g, b], stage| {
            std::array::from_fn(|row| {
                let m = &stage[row * 5..row * 5 + 5];
                (m[0] * r + m[1] * g + m[2] * b + m[3] + m[4]).clamp(0., light)
            })
        })
    }

    #[test]
    fn merged_stages_give_what_the_functions_give_one_by_one() {
        let lists: [(&[VnFilterFunction], usize); 9] = [
            (&[Grayscale(1.), Brightness(2.)], 1),
            (&[Brightness(2.), Grayscale(1.)], 2),
            (&[Brightness(2.), Brightness(0.5)], 2),
            (&[Brightness(0.5), Brightness(2.)], 1),
            (&[Brightness(0.)], 1),
            (&[Saturate(3.), Grayscale(0.4), Brightness(1.5)], 2),
            (&[Grayscale(0.3), Saturate(0.5), Brightness(0.8)], 1),
            (&[Brightness(1.), Grayscale(0.), Saturate(1.)], 0),
            (&[Brightness(3.), Saturate(2.), Brightness(0.5)], 3),
        ];
        for (list, count) in lists {
            let (stages, _) = color_stages(list);
            assert_eq!(stages.len(), count, "{list:?}");
            for color in [[1., 0., 0.], [0.9, 0.6, 0.2], [0.1, 0.4, 0.8], [1., 1., 1.]] {
                for light in [1., 4.] {
                    let (got, want) = (apply(&stages, color, light), reference(list, color, light));
                    for (got, want) in got.into_iter().zip(want) {
                        assert!(
                            (got - want).abs() < 1e-5,
                            "{list:?} {color:?}: {got} {want}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_function_that_clips_keeps_its_place_ahead_of_the_blur() {
        let blur = Blur(px(8.));
        let split = |list: &[VnFilterFunction]| {
            let filter = VnBackdropFilter::new(list, &[]);
            assert_eq!(filter.blur, px(8.));
            (filter.before.len(), filter.after.len())
        };
        assert_eq!(split(&[blur, Brightness(2.)]), (0, 1));
        assert_eq!(split(&[Brightness(2.), blur]), (1, 0));
        assert_eq!(split(&[Grayscale(1.), blur, Brightness(2.)]), (0, 1));
        assert_eq!(
            split(&[Brightness(2.), Grayscale(1.), blur, Saturate(0.5)]),
            (2, 1)
        );
        assert_eq!(split(&[blur, Brightness(1.)]), (0, 0));

        let own = VnBackdropFilter::new(&[Brightness(2.)], &[blur, Grayscale(1.)]);
        assert_eq!((own.blur, own.after.len()), (px(0.), 2));
    }

    #[test]
    fn a_shadow_splits_a_filter_into_what_it_is_cast_after_and_what_covers_both() {
        let shadow = DropShadow(VnDropShadow::default());
        let parts = |list: &[VnFilterFunction]| {
            VnFilterLayers::new(list, 7, true, 1.).map(|layers| {
                (
                    layers.outer.is_some(),
                    layers.shadow.is_some(),
                    layers.inner.is_some(),
                )
            })
        };
        assert_eq!(parts(&[]), None);
        assert!(VnFilterLayers::new(&[shadow], 7, false, 1.).is_none());
        assert_eq!(parts(&[Blur(px(4.)), Brightness(1.)]), None);
        assert_eq!(parts(&[Grayscale(1.)]), Some((true, false, false)));
        assert_eq!(parts(&[Grayscale(1.), shadow]), Some((false, true, true)));
        assert_eq!(
            parts(&[Grayscale(1.), shadow, Brightness(2.)]),
            Some((true, true, true))
        );
        let layers =
            VnFilterLayers::new(&[Grayscale(1.), shadow, Grayscale(1.)], 7, true, 1.).unwrap();
        assert_ne!(
            layers.outer.unwrap().group_id,
            layers.inner.unwrap().group_id
        );
    }
}
