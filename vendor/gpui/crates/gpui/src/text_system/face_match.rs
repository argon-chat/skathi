use crate::FontStyle;

/// What tells the faces of one family apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceTraits {
    /// `font-stretch`, in percent
    pub width: f32,
    /// `font-style`
    pub style: FontStyle,
    /// `font-weight`
    pub weight: f32,
}

/// The index of the face that is drawn for `wanted`: CSS Fonts Level 3, section 5.2, steps 4a to 4c.
pub fn closest_face(faces: &[FaceTraits], wanted: FaceTraits) -> Option<usize> {
    let widths = faces.iter().map(|face| face.width);
    let width = closest(widths, wanted.width, wanted.width <= 100.0)?;
    let of_width = faces.iter().filter(|face| face.width == width);

    let styles = match wanted.style {
        FontStyle::Normal => [FontStyle::Normal, FontStyle::Oblique, FontStyle::Italic],
        FontStyle::Italic => [FontStyle::Italic, FontStyle::Oblique, FontStyle::Normal],
        FontStyle::Oblique => [FontStyle::Oblique, FontStyle::Italic, FontStyle::Normal],
    };
    let style = styles
        .into_iter()
        .find(|style| of_width.clone().any(|face| face.style == *style))?;

    let weights = of_width
        .filter(|face| face.style == style)
        .map(|face| face.weight);
    let has = |weight: f32| weights.clone().any(|other| other == weight);
    // Regular and medium stand in for each other before any other weight does.
    let weight = match wanted.weight {
        exact if has(exact) => exact,
        400.0..450.0 if has(500.0) => 500.0,
        450.0..=500.0 if has(400.0) => 400.0,
        other => closest(weights, other, other <= 500.0)?,
    };

    faces.iter().position(|face| {
        *face
            == FaceTraits {
                width,
                style,
                weight,
            }
    })
}

/// The nearest value on the preferred side of `wanted`, or on the other one if that side is empty.
fn closest(
    values: impl Iterator<Item = f32> + Clone,
    wanted: f32,
    lower_first: bool,
) -> Option<f32> {
    let below = values
        .clone()
        .filter(|value| *value <= wanted)
        .max_by(f32::total_cmp);
    let above = values
        .filter(|value| *value >= wanted)
        .min_by(f32::total_cmp);
    if lower_first {
        below.or(above)
    } else {
        above.or(below)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn face(width: f32, style: FontStyle, weight: f32) -> FaceTraits {
        FaceTraits {
            width,
            style,
            weight,
        }
    }

    #[test]
    fn width_goes_before_style_and_style_before_weight() {
        use FontStyle::{Italic, Normal, Oblique};
        let faces = [
            face(75.0, Italic, 700.0),
            face(100.0, Normal, 400.0),
            face(100.0, Normal, 700.0),
            face(100.0, Oblique, 300.0),
        ];
        for (wanted, expected) in [
            (face(100.0, Normal, 700.0), 2),
            (face(100.0, Italic, 700.0), 3),
            (face(87.5, Normal, 400.0), 0),
            (face(125.0, Normal, 600.0), 2),
        ] {
            assert_eq!(closest_face(&faces, wanted), Some(expected), "{wanted:?}");
        }
        assert_eq!(closest_face(&[], faces[0]), None);
    }

    #[test]
    fn weights_fall_back_away_from_the_middle() {
        let pick = |weights: &[f32], wanted: f32| {
            let faces: Vec<_> = weights
                .iter()
                .map(|weight| face(100.0, FontStyle::Normal, *weight))
                .collect();
            closest_face(&faces, face(100.0, FontStyle::Normal, wanted)).map(|index| weights[index])
        };
        assert_eq!(pick(&[300.0, 500.0, 700.0], 400.0), Some(500.0));
        assert_eq!(pick(&[300.0, 400.0, 700.0], 500.0), Some(400.0));
        assert_eq!(pick(&[300.0, 700.0], 400.0), Some(300.0));
        assert_eq!(pick(&[400.0, 900.0], 600.0), Some(900.0));
        assert_eq!(pick(&[400.0, 500.0], 900.0), Some(500.0));
        assert_eq!(pick(&[600.0, 800.0], 100.0), Some(600.0));
    }
}
