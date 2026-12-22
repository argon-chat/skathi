//! `mesh-gradient(<columns> <rows> [in <space> [<hue> hue]]?, [<color> [<x> <y>]?]#)`.

use super::*;
use gpui::{VnMeshColorPoint, VnMeshGradient, VnMeshLayer, VnMeshLayers, VnMeshLength};

const FEWEST: u16 = 2;
const MOST: u16 = 16;

/// The arguments of the function, or what is wrong with them.
pub(super) fn parse(source: &str) -> Result<VnMeshGradient, String> {
    let mut parts = split(source).into_iter();
    let header = parts.next().unwrap_or_default().to_ascii_lowercase();
    let mut words: Vec<_> = header.split_ascii_whitespace().collect();
    let mut method = None;
    if let Some(at) = words.iter().position(|word| *word == "in") {
        let end = at
            + if words.get(at + 3) == Some(&"hue") {
                4
            } else {
                2
            };
        method = words.get(at + 1..end).and_then(Method::parse);
        if method.is_none() || (at != 0 && end != words.len()) {
            return Err(format!(
                "mesh-gradient(): `{}` is not a colour interpolation method. Write one like \
                 `in oklab` or `in oklch longer hue` beside the number of columns and rows",
                words[at..].join(" ")
            ));
        }
        words.drain(at..end);
    }
    let [columns, rows] = words[..] else {
        return Err(format!(
            "mesh-gradient() starts with its number of columns and rows, as in \
             `mesh-gradient(3 3, …)`, not with `{header}`"
        ));
    };
    let side = |word: &str| {
        word.parse::<u16>()
            .ok()
            .filter(|n| (FEWEST..=MOST).contains(n))
            .ok_or_else(|| {
                format!(
                    "mesh-gradient(): a grid has {FEWEST} to {MOST} columns and rows, not \
                     `{word}`. Use fewer points, they are joined smoothly, or layer several \
                     gradients"
                )
            })
    };
    let (columns, rows) = (side(columns)?, side(rows)?);
    let count = usize::from(columns) * usize::from(rows);
    let points: Vec<&str> = parts.collect();
    if points.len() != count {
        return Err(format!(
            "mesh-gradient({columns} {rows}) takes {count} points, row by row, and has {}",
            points.len()
        ));
    }
    let points = points
        .into_iter()
        .map(|point| {
            parse_point(point).ok_or_else(|| {
                format!(
                    "mesh-gradient(): `{point}` is not a point. A point is a colour, or a colour \
                     and its place in the box: `#6366f1 50% 0%`"
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let method = method.unwrap_or_else(|| {
        let modern = points.iter().any(|(color, _)| {
            matches!(
                color,
                CssColor::LAB(_) | CssColor::Predefined(_) | CssColor::Float(_)
            )
        });
        if modern {
            Method::oklab()
        } else {
            Method {
                space: ColorSpace::CssSrgb,
                tag: Space::Srgb,
                hue: 0,
            }
        }
    });
    let even = |i: usize, n: u16| VnMeshLength {
        fraction: i as f32 / f32::from(n - 1),
        pixels: 0.,
    };
    let mut light = 1f32;
    let points = points
        .into_iter()
        .enumerate()
        .map(|(i, (color, position))| {
            let unresolved = || {
                "mesh-gradient(): a system colour has no value here. Write the colour itself"
                    .to_owned()
            };
            let [r, g, b, _] = srgb(&color).ok_or_else(unresolved)?;
            light = light.max(r).max(g).max(b);
            let c = method.encode(&color).ok_or_else(unresolved)?;
            let across = usize::from(columns);
            Ok(VnMeshColorPoint {
                position: position
                    .unwrap_or_else(|| [even(i % across, columns), even(i / across, rows)]),
                color: [c.h, c.s, c.l, c.a],
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(VnMeshGradient {
        columns,
        rows,
        space: method.space,
        hue: method.hue,
        light,
        points,
    })
}

/// The arguments between the commas outside any brackets.
fn split(source: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (at, byte) in source.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(source[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(source[start..].trim());
    parts
}

fn parse_point(source: &str) -> Option<(CssColor, Option<[VnMeshLength; 2]>)> {
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    let color = CssColor::parse(&mut parser).ok()?;
    if parser.is_exhausted() {
        return Some((color, None));
    }
    let mut length = || {
        let length = LengthPercentage::parse(&mut parser).ok()?;
        let (fraction, pixels) = match stop_position_lp(&length)? {
            StopPosition::Fraction(fraction) => (fraction, 0.),
            StopPosition::Pixels(pixels) => (0., pixels),
            StopPosition::Calc(fraction, pixels) => (fraction, pixels),
        };
        Some(VnMeshLength { fraction, pixels })
    };
    let position = [length()?, length()?];
    parser.is_exhausted().then_some((color, Some(position)))
}

/// The gradient as `getComputedStyle()` reports it.
pub fn to_css(mesh: &VnMeshGradient) -> String {
    let number = |v: f32| {
        let text = format!("{v:.4}");
        match text.trim_end_matches('0').trim_end_matches('.') {
            "-0" => "0".to_owned(),
            text => text.to_owned(),
        }
    };
    let component = |v: f32| {
        if v < -1e19 {
            "none".to_owned()
        } else {
            number(v)
        }
    };
    let (space, function) = match mesh.space {
        ColorSpace::LinearSrgb => ("srgb-linear", "color(srgb-linear "),
        ColorSpace::Oklab | ColorSpace::CssOklab => ("oklab", "oklab("),
        ColorSpace::Lab => ("lab", "lab("),
        ColorSpace::Oklch => ("oklch", "oklch("),
        ColorSpace::Lch => ("lch", "lch("),
        ColorSpace::Hsl => ("hsl", "hsl("),
        ColorSpace::Hwb => ("hwb", "hwb("),
        ColorSpace::Srgb | ColorSpace::CssSrgb => ("srgb", "color(srgb "),
    };
    let legacy = space == "srgb"
        && mesh.light <= 1.
        && mesh.points.iter().flat_map(|p| p.color).all(|v| v > -1e19);
    let mut out = format!("mesh-gradient({} {}", mesh.columns, mesh.rows);
    if !legacy {
        out.push_str(" in ");
        out.push_str(space);
        out.push_str(match mesh.hue {
            1 => " longer hue",
            2 => " increasing hue",
            3 => " decreasing hue",
            _ => "",
        });
    }
    for point in &mesh.points {
        let [a, b, c, alpha] = point.color;
        out.push_str(", ");
        if legacy {
            out.push_str(&css_rgb(
                gpui::Rgba {
                    r: a,
                    g: b,
                    b: c,
                    a: alpha,
                }
                .into(),
            ));
        } else {
            out.push_str(function);
            let percent = |v: f32| match component(v) {
                none if none == "none" => none,
                v => v + "%",
            };
            let parts = match mesh.space {
                ColorSpace::Hsl | ColorSpace::Hwb => [component(c), percent(a), percent(b)],
                _ => [a, b, c].map(component),
            };
            out.push_str(&parts.join(" "));
            if alpha < 1. {
                out.push_str(" / ");
                out.push_str(&component(alpha));
            }
            out.push(')');
        }
        for length in point.position {
            out.push(' ');
            out.push_str(&match (length.fraction * 100., length.pixels) {
                (percent, 0.) => format!("{}%", number(percent)),
                (0., pixels) => format!("{}px", number(pixels)),
                (percent, pixels) => format!(
                    "calc({}% {} {}px)",
                    number(percent),
                    if pixels < 0. { '-' } else { '+' },
                    number(pixels.abs())
                ),
            });
        }
    }
    out.push(')');
    out
}

fn tag(space: ColorSpace) -> Space {
    match space {
        ColorSpace::LinearSrgb => Space::LinearSrgb,
        ColorSpace::Oklab | ColorSpace::CssOklab => Space::Oklab,
        ColorSpace::Lab => Space::Lab,
        ColorSpace::Oklch => Space::Oklch,
        ColorSpace::Lch => Space::Lch,
        ColorSpace::Hsl => Space::Hsl,
        ColorSpace::Hwb => Space::Hwb,
        ColorSpace::Srgb | ColorSpace::CssSrgb => Space::Srgb,
    }
}

pub(super) fn key_color(mesh: &VnMeshGradient) -> Option<Hsla> {
    let [h, s, l, a] = mesh.points.first()?.color;
    let method = Method {
        space: mesh.space,
        tag: tag(mesh.space),
        hue: mesh.hue,
    };
    Some(method.key(Hsla { h, s, l, a }))
}

/// `from` with its colours in the interpolation space of `to` and its hues within half a turn of
/// theirs, when the two lists hold the same grids at the same places and so interpolate point by
/// point.
pub(crate) fn matched(from: &VnMeshLayers, to: &VnMeshLayers) -> Option<VnMeshLayers> {
    let same = from.len() == to.len()
        && from.iter().zip(to.iter()).all(|(a, b)| {
            a.index == b.index && (a.mesh.columns, a.mesh.rows) == (b.mesh.columns, b.mesh.rows)
        });
    if !same {
        return None;
    }
    Some(
        from.iter()
            .zip(to.iter())
            .map(|(a, b)| VnMeshLayer {
                index: a.index,
                mesh: std::sync::Arc::new(convert(&a.mesh, &b.mesh)),
            })
            .collect::<Vec<_>>()
            .into(),
    )
}

fn convert(mesh: &VnMeshGradient, target: &VnMeshGradient) -> VnMeshGradient {
    let (from, to) = (tag(mesh.space), tag(target.space));
    let mut mesh = mesh.clone();
    if from != to {
        for point in &mut mesh.points {
            point.color = components(color_of(point.color, from), to);
        }
    }
    if matches!(to, Space::Oklch | Space::Lch | Space::Hsl | Space::Hwb) {
        for (point, target) in mesh.points.iter_mut().zip(&target.points) {
            let (hue, near) = (&mut point.color[2], target.color[2]);
            if *hue > -1e19 && near > -1e19 {
                *hue += ((near - *hue) / 360.).round() * 360.;
            }
        }
    }
    mesh.space = target.space;
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapper::{verdict, Verdict};

    fn meshes(declarations: &str) -> (VnMeshLayers, VnMeshLayers, Vec<String>) {
        let mut diagnostics = Vec::new();
        let style = parse_inline_style(declarations, &mut diagnostics);
        let refinement = style.refinement.unwrap_or_default();
        (
            refinement.vn_background_meshes.clone().unwrap_or_default(),
            refinement.vn_mask_meshes.clone().unwrap_or_default(),
            diagnostics,
        )
    }

    #[test]
    fn points_take_colours_places_or_the_even_grid() {
        let (background, _, diagnostics) = meshes(
            "background: mesh-gradient(3 2, red, rgb(0 0 255 / 50%) 40% calc(50% - 4px), \
             #0f0, hsl(0 0% 0%) -10px 2rem, white, black) center / 50% no-repeat, blue",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let mesh = &background[0].mesh;
        assert_eq!((background.len(), background[0].index), (1, 0));
        assert_eq!((mesh.columns, mesh.rows), (3, 2));
        assert_eq!(mesh.space, ColorSpace::CssSrgb);
        let at = |i: usize| mesh.points[i].position.map(|p| (p.fraction, p.pixels));
        assert_eq!(at(0), [(0., 0.), (0., 0.)]);
        assert_eq!(at(1), [(0.4, 0.), (0.5, -4.)]);
        assert_eq!(at(3), [(0., -10.), (0., 32.)]);
        assert_eq!(at(5), [(1., 0.), (1., 0.)]);
        assert_eq!(mesh.points[2].color, [0., 1., 0., 1.]);
        assert!((mesh.points[1].color[3] - 0.5).abs() < 0.01);
    }

    #[test]
    fn a_modern_colour_or_a_method_chooses_the_space() {
        for (header, color, space) in [
            ("2 2", "oklch(.6 .2 20)", ColorSpace::CssOklab),
            ("2 2 in lab", "red", ColorSpace::Lab),
            ("in oklch longer hue 2 2", "red", ColorSpace::Oklch),
        ] {
            let value = format!("mask-image: mesh-gradient({header}, {color}, red, red, red)");
            let (_, mask, diagnostics) = meshes(&value);
            assert!(diagnostics.is_empty(), "{value}: {diagnostics:?}");
            assert_eq!(mask[0].mesh.space, space, "{value}");
        }
    }

    #[test]
    fn the_computed_value_parses_back_to_the_same_mesh() {
        for value in [
            "2 2, red, rgb(0 0 255 / 50%) 40% calc(50% - 4px), #0f0, black 0% 12px",
            "2 2 in oklab, oklch(.6 .2 20), red, rgb(0 0 0 / 0), white",
            "2 2 in hsl longer hue, hsl(20 50% 50%), hsl(none 50% 50%), red, blue",
            "2 2 in srgb, color(srgb 2 1 .5), red, rgb(none 0 0), blue",
        ] {
            let read = |value: &str| {
                let (background, _, diagnostics) = meshes(&format!("background-image: {value}"));
                assert!(diagnostics.is_empty(), "{value}: {diagnostics:?}");
                background[0].mesh.clone()
            };
            let mesh = read(&format!("mesh-gradient({value})"));
            let css = to_css(&mesh);
            let again = read(&css);
            assert_eq!(css, to_css(&again), "{value}");
            assert_eq!((mesh.space, mesh.hue), (again.space, again.hue), "{css}");
        }
    }

    #[test]
    fn a_change_turns_hues_the_shorter_way() {
        let read = |hue: u32| {
            let color = format!("oklch(.6 .2 {hue})");
            let (background, ..) = meshes(&format!(
                "background: mesh-gradient(2 2 in oklch, {})",
                [color.as_str(); 4].join(", ")
            ));
            background
        };
        for (from, to, near) in [(350, 10, -10.), (10, 350, 370.), (90, 100, 90.)] {
            let start = matched(&read(from), &read(to)).unwrap();
            let hue = start[0].mesh.points[0].color[2];
            assert!((hue - near).abs() < 0.01, "{from} to {to}: {hue}");
        }
    }

    #[test]
    fn a_later_background_replaces_the_mesh() {
        let mesh = "mesh-gradient(2 2, red, red, red, red)";
        for later in [
            "background: red",
            "background-image: linear-gradient(red, blue)",
        ] {
            let (background, ..) = meshes(&format!("background: {mesh}; {later}"));
            assert!(background.is_empty(), "{later}");
        }
        let (background, ..) = meshes(&format!("background: {mesh}; background-color: red"));
        assert_eq!(background.len(), 1);
        let (background, ..) = meshes(&format!(
            "background-image: linear-gradient(red, blue), {mesh}"
        ));
        assert_eq!(background[0].index, 1);
    }

    #[test]
    fn supports_only_whole_grids() {
        let points = |n: usize| vec!["red"; n].join(", ");
        for (value, supported) in [
            (format!("mesh-gradient(2 2, {})", points(4)), true),
            (format!("MESH-GRADIENT(16 16, {})", points(256)), true),
            (format!("mesh-gradient(2 2, {})", points(3)), false),
            (format!("mesh-gradient(17 2, {})", points(34)), false),
            (format!("mesh-gradient(1 2, {})", points(2)), false),
            (format!("mesh-gradient(2, {})", points(4)), false),
            (format!("mesh-gradient(2 2 in rgb, {})", points(4)), false),
            ("mesh-gradient(2 2, red 0%, red, red, red)".into(), false),
            ("mesh-gradient(2 2, 0% 0% red, red, red, red)".into(), false),
        ] {
            for property in ["background", "background-image", "mask", "mask-image"] {
                assert_eq!(
                    verdict(property, &value) == Verdict::Applied,
                    supported,
                    "{property}: {value}: {:?}",
                    verdict(property, &value)
                );
            }
        }
    }

    #[test]
    fn hdr_colours_keep_their_light() {
        let (background, ..) = meshes(
            "background: mesh-gradient(2 2, color(srgb-linear 4 4 4), red, red, \
             color(display-p3 1 0 0))",
        );
        let light = background[0].mesh.light;
        assert!((light - gpui::vn_srgb_encode(4.)).abs() < 1e-3, "{light}");
    }

    #[test]
    fn different_spaces_meet_in_the_later_one() {
        let list = |css: &str| meshes(&format!("background: mesh-gradient(2 2, {css})")).0;
        let from = list("red, red, red, red");
        let to = list("oklch(.5 .1 20), red, red, red");
        let matched = matched(&from, &to).unwrap();
        assert_eq!(matched[0].mesh.space, ColorSpace::CssOklab);
        let red = matched[0].mesh.points[0].color;
        for (a, b) in red.iter().zip([0.628, 0.225, 0.126, 1.]) {
            assert!((a - b).abs() < 0.002, "{red:?}");
        }
        let taller = meshes("background: mesh-gradient(2 3, red, red, red, red, red, red)").0;
        assert!(super::matched(&from, &taller).is_none());
    }
}
