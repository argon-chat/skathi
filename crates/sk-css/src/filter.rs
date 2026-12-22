//! CSS `filter` and `backdrop-filter` function lists.

use crate::mapper::{color, css_length_px, css_rgb};
use gpui::{px, Hsla, Interpolate as _, Pixels, VnDropShadow, VnFilterFunction};
use lightningcss::properties::effects::{DropShadow, Filter};
use lightningcss::values::percentage::NumberOrPercentage;
use std::rc::Rc;

/// What a declaration's list becomes, with the functions that are not applied.
#[derive(Default)]
pub(crate) struct Mapped {
    pub(crate) list: Vec<VnFilterFunction>,
    pub(crate) url: Option<Rc<str>>,
    pub(crate) dropped: Vec<&'static str>,
    /// A value outside a function's range makes the whole declaration invalid.
    pub(crate) invalid: bool,
}

/// `backdrop` tells the functions of the two properties apart.
pub(crate) fn map(filters: &[Filter<'_>], backdrop: bool) -> Mapped {
    let mut out = Mapped::default();
    let mut invalid = false;
    let mut factor = |value: &NumberOrPercentage| {
        let value: f32 = value.into();
        invalid |= value < 0.0;
        value.max(0.0)
    };
    for filter in filters {
        let has = |f: fn(&VnFilterFunction) -> bool| out.list.iter().any(f);
        let function = match filter {
            Filter::Blur(_) if has(|f| matches!(f, VnFilterFunction::Blur(_))) => {
                Err("a second blur()")
            }
            Filter::Blur(length) => css_length_px(length)
                .map(|radius| VnFilterFunction::Blur(px(radius.max(0.0))))
                .ok_or("blur() with a non-absolute length"),
            Filter::Brightness(value) => Ok(VnFilterFunction::Brightness(factor(value))),
            Filter::Grayscale(value) => Ok(VnFilterFunction::Grayscale(factor(value).min(1.0))),
            Filter::Saturate(value) if backdrop => Ok(VnFilterFunction::Saturate(factor(value))),
            Filter::DropShadow(_) if backdrop => Err("drop-shadow()"),
            Filter::DropShadow(_) if has(|f| matches!(f, VnFilterFunction::DropShadow(_))) => {
                Err("a second drop-shadow()")
            }
            Filter::DropShadow(shadow) => drop_shadow(shadow)
                .map(VnFilterFunction::DropShadow)
                .ok_or("drop-shadow() with a non-absolute length"),
            Filter::Url(_) if backdrop => Err("url() SVG filters"),
            Filter::Url(url) if filters.len() == 1 && url.url.starts_with('#') => {
                out.url = Some(Rc::from(url.url.as_ref()));
                continue;
            }
            Filter::Url(_) => Err("external or chained url() SVG filters"),
            Filter::Contrast(_) => Err("contrast()"),
            Filter::HueRotate(_) => Err("hue-rotate()"),
            Filter::Invert(_) => Err("invert()"),
            Filter::Opacity(_) => Err("opacity()"),
            Filter::Saturate(_) => Err("saturate()"),
            Filter::Sepia(_) => Err("sepia()"),
        };
        match function {
            Ok(function) => out.list.push(function),
            Err(what) => out.dropped.push(what),
        }
    }
    out.invalid = invalid;
    out
}

fn drop_shadow(shadow: &DropShadow) -> Option<VnDropShadow> {
    Some(VnDropShadow {
        offset: gpui::point(
            px(css_length_px(&shadow.x_offset)?),
            px(css_length_px(&shadow.y_offset)?),
        ),
        blur: px(css_length_px(&shadow.blur)?.max(0.0)),
        // `None` is `currentColor`, the one value `color()` cannot flatten.
        color: color(&shadow.color),
    })
}

/// A list as `getComputedStyle` writes it.
pub fn filter_css(list: &[VnFilterFunction], current: Hsla) -> String {
    if list.is_empty() {
        return "none".into();
    }
    let functions = list.iter().map(|function| match function {
        VnFilterFunction::Blur(radius) => format!("blur({}px)", f32::from(*radius)),
        VnFilterFunction::Brightness(factor) => format!("brightness({factor})"),
        VnFilterFunction::Grayscale(amount) => format!("grayscale({amount})"),
        VnFilterFunction::Saturate(factor) => format!("saturate({factor})"),
        VnFilterFunction::DropShadow(shadow) => format!(
            "drop-shadow({} {}px {}px {}px)",
            css_rgb(shadow.color.unwrap_or(current)),
            f32::from(shadow.offset.x),
            f32::from(shadow.offset.y),
            f32::from(shadow.blur)
        ),
    });
    functions.collect::<Vec<_>>().join(" ")
}

/// A list as an animated value, with the `color` its `currentColor` shadow takes when it is
/// interpolated against a concrete colour.
#[derive(Clone, Debug)]
pub(crate) struct FilterList {
    pub(crate) functions: Vec<VnFilterFunction>,
    pub(crate) current: Hsla,
}

impl PartialEq for FilterList {
    fn eq(&self, other: &Self) -> bool {
        self.functions == other.functions
    }
}

impl FilterList {
    /// Lists interpolate when the functions of one are, in order, the first of the other.
    pub(crate) fn interpolates_with(&self, other: &Self) -> bool {
        use std::mem::discriminant;
        (self.functions.iter().zip(&other.functions))
            .all(|(a, b)| discriminant(a) == discriminant(b))
    }

    pub(crate) fn lerp(self, to: Self, t: f32) -> Self {
        let len = self.functions.len().max(to.functions.len());
        let functions = (0..len).map(|index| {
            let pick = |mine: &Self, other: &Self| match mine.functions.get(index) {
                Some(function) => *function,
                None => match other.functions[index] {
                    VnFilterFunction::DropShadow(shadow) => {
                        let color = shadow.color.unwrap_or(other.current).opacity(0.0);
                        VnFilterFunction::DropShadow(VnDropShadow {
                            color: Some(color),
                            ..VnDropShadow::default()
                        })
                    }
                    function => function.initial(),
                },
            };
            self.lerp_function(pick(&self, &to), pick(&to, &self), &to, t)
        });
        Self {
            functions: functions.collect(),
            current: to.current,
        }
    }

    fn lerp_function(
        &self,
        from: VnFilterFunction,
        to: VnFilterFunction,
        target: &Self,
        t: f32,
    ) -> VnFilterFunction {
        use VnFilterFunction::*;
        let number = |a: f32, b: f32| f32::interpolate(a, b, t).max(0.0);
        let length = |a: Pixels, b: Pixels| Pixels::interpolate(a, b, t);
        match (from, to) {
            (Blur(a), Blur(b)) => Blur(length(a, b).max(px(0.0))),
            (Brightness(a), Brightness(b)) => Brightness(number(a, b)),
            (Grayscale(a), Grayscale(b)) => Grayscale(number(a, b).min(1.0)),
            (Saturate(a), Saturate(b)) => Saturate(number(a, b)),
            (DropShadow(a), DropShadow(b)) => DropShadow(VnDropShadow {
                offset: gpui::point(
                    length(a.offset.x, b.offset.x),
                    length(a.offset.y, b.offset.y),
                ),
                blur: length(a.blur, b.blur).max(px(0.0)),
                color: match (a.color, b.color) {
                    (None, None) => None,
                    (a, b) => Some(
                        a.unwrap_or(self.current)
                            .mix_premultiplied(b.unwrap_or(target.current), t),
                    ),
                },
            }),
            (_, to) => to,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(value: &str) -> gpui::StyleRefinement {
        let mut diagnostics = Vec::new();
        let style = crate::parse_inline(value, &mut diagnostics);
        assert!(diagnostics.is_empty(), "{value}: {diagnostics:?}");
        style
    }

    fn css(value: &str) -> String {
        let style = lists(&format!("filter: {value}"));
        filter_css(&style.vn_filter.expect(value), gpui::black())
    }

    #[test]
    fn a_list_keeps_the_order_and_values_it_was_written_with() {
        for (value, computed) in [
            ("none", "none"),
            ("grayscale()", "grayscale(1)"),
            (
                "grayscale(250%) brightness(150%)",
                "grayscale(1) brightness(1.5)",
            ),
            ("brightness(0) blur(4px)", "brightness(0) blur(4px)"),
            (
                "brightness(.5) brightness(2)",
                "brightness(0.5) brightness(2)",
            ),
            (
                "grayscale(40%) drop-shadow(1px 2px 3px red) brightness(2)",
                "grayscale(0.4) drop-shadow(rgb(255, 0, 0) 1px 2px 3px) brightness(2)",
            ),
            ("blur(2px); filter: grayscale(1)", "grayscale(1)"),
            ("grayscale(1); filter: none", "none"),
        ] {
            assert_eq!(css(value), computed, "{value}");
        }
    }

    #[test]
    fn a_backdrop_list_keeps_its_order_too() {
        for (value, computed) in [
            ("saturate(140%) blur(14px)", "saturate(1.4) blur(14px)"),
            ("blur(14px) saturate(1.4)", "blur(14px) saturate(1.4)"),
            (
                "brightness(2) grayscale(50%)",
                "brightness(2) grayscale(0.5)",
            ),
            ("blur(6px) saturate(0); backdrop-filter: none", "none"),
        ] {
            let style = lists(&format!("backdrop-filter: {value}"));
            let list = style.vn_backdrop_filter.expect(value);
            assert_eq!(filter_css(&list, gpui::black()), computed, "{value}");
        }
    }

    #[test]
    fn unsupported_functions_leave_the_rest_of_the_list() {
        for (property, value, computed) in [
            (
                "filter",
                "blur(4px) sepia(1) grayscale(1)",
                "blur(4px) grayscale(1)",
            ),
            ("filter", "saturate(2) brightness(2)", "brightness(2)"),
            (
                "backdrop-filter",
                "blur(8px) contrast(2) saturate(50%)",
                "blur(8px) saturate(0.5)",
            ),
            (
                "backdrop-filter",
                "drop-shadow(0 0 1px red) brightness(2)",
                "brightness(2)",
            ),
        ] {
            let mut diagnostics = Vec::new();
            let style = crate::parse_inline(&format!("{property}: {value}"), &mut diagnostics);
            assert_eq!(diagnostics.len(), 1, "{value}: {diagnostics:?}");
            let list = style.vn_filter.or(style.vn_backdrop_filter).expect(value);
            assert_eq!(filter_css(&list, gpui::black()), computed, "{value}");
        }
    }

    #[test]
    fn a_negative_value_drops_its_declaration() {
        for invalid in ["brightness(-1)", "blur(2px) grayscale(-10%)"] {
            let css = format!("filter: grayscale(1); filter: {invalid}");
            let css = format!("{css}; backdrop-filter: blur(4px); backdrop-filter: {invalid}");
            let mut diagnostics = Vec::new();
            let style = crate::parse_inline(&css, &mut diagnostics);
            assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
            assert_eq!(
                style.vn_filter,
                Some(vec![VnFilterFunction::Grayscale(1.0)])
            );
            assert_eq!(
                style.vn_backdrop_filter,
                Some(vec![VnFilterFunction::Blur(px(4.0))])
            );
        }
    }

    #[test]
    fn lists_interpolate_function_by_function() {
        let list = |value: &str| FilterList {
            functions: lists(&format!("filter: {value}")).vn_filter.unwrap(),
            current: gpui::white(),
        };
        for (from, to, half) in [
            ("none", "grayscale(1)", Some("grayscale(0.5)")),
            ("brightness(3)", "none", Some("brightness(2)")),
            (
                "none",
                "brightness(2) grayscale(1)",
                Some("brightness(1.5) grayscale(0.5)"),
            ),
            (
                "brightness(2)",
                "brightness(0) grayscale(1)",
                Some("brightness(1) grayscale(0.5)"),
            ),
            (
                "none",
                "drop-shadow(2px 4px 6px)",
                Some("drop-shadow(rgba(255, 255, 255, 0.5) 1px 2px 3px)"),
            ),
            ("brightness(2)", "grayscale(1)", None),
            (
                "brightness(2) grayscale(1)",
                "grayscale(1) brightness(2)",
                None,
            ),
        ] {
            let (a, b) = (list(from), list(to));
            let got = (a.interpolates_with(&b))
                .then(|| filter_css(&a.lerp(b, 0.5).functions, gpui::black()));
            assert_eq!(got.as_deref(), half, "{from} to {to}");
        }
        let past =
            list("grayscale(0.5) brightness(1)").lerp(list("grayscale(1) brightness(0)"), 2.);
        assert_eq!(
            filter_css(&past.functions, gpui::black()),
            "grayscale(1) brightness(0)"
        );
    }
}
