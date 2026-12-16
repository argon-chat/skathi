use super::*;
use color::{ColorSpaceTag as Space, DynamicColor};
use gpui::ColorSpace;
use lightningcss::properties::custom::{Function, TokenList, TokenOrValue};
use lightningcss::traits::{IntoOwned, Parse, ParseWithOptions, ToCss};
use lightningcss::values::color::FloatColor;

// lightningcss serializes these three functions as hex, losing every explicit none.
fn floating(c: &FloatColor) -> (&'static str, String) {
    let (name, v) = match c {
        FloatColor::RGB(x) => ("rgb", [x.r, x.g, x.b, x.alpha]),
        FloatColor::HSL(x) => ("hsl", [x.h, x.s, x.l, x.alpha]),
        FloatColor::HWB(x) => ("hwb", [x.h, x.w, x.b, x.alpha]),
    };
    let component = |i: usize| {
        if v[i].is_nan() {
            "none".to_owned()
        } else if name != "rgb" && (i == 1 || i == 2) {
            format!("{}%", v[i])
        } else {
            v[i].to_string()
        }
    };
    (
        name,
        format!(
            "{} {} {} / {}",
            component(0),
            component(1),
            component(2),
            component(3)
        ),
    )
}

fn preserve_missing(tokens: &mut TokenList) -> Option<()> {
    for item in &mut tokens.0 {
        match item {
            TokenOrValue::Function(f) => preserve_missing(&mut f.arguments)?,
            TokenOrValue::Color(CssColor::Float(c)) => {
                let (name, args) = floating(c);
                let arguments =
                    TokenList::parse_string_with_options(&args, ParserOptions::default())
                        .ok()?
                        .into_owned();
                *item = TokenOrValue::Function(Function {
                    name: lightningcss::values::ident::Ident(name.into()),
                    arguments,
                });
            }
            _ => {}
        }
    }
    Some(())
}

use lightningcss_parser::{Parser, ParserInput, Token};

#[derive(Clone, Copy)]
pub(super) struct Method {
    pub space: ColorSpace,
    pub hue: u32,
    tag: Space,
}

impl Method {
    fn parse(words: &[&str]) -> Option<Self> {
        let (space, tag, polar) = match *words.first()? {
            "srgb" => (ColorSpace::CssSrgb, Space::Srgb, false),
            "srgb-linear" => (ColorSpace::LinearSrgb, Space::LinearSrgb, false),
            "oklab" => (ColorSpace::CssOklab, Space::Oklab, false),
            "lab" => (ColorSpace::Lab, Space::Lab, false),
            "oklch" => (ColorSpace::Oklch, Space::Oklch, true),
            "lch" => (ColorSpace::Lch, Space::Lch, true),
            "hsl" => (ColorSpace::Hsl, Space::Hsl, true),
            "hwb" => (ColorSpace::Hwb, Space::Hwb, true),
            _ => return None,
        };
        let hue = match &words[1..] {
            [] => 0,
            [m, "hue"] if polar => match *m {
                "shorter" => 0,
                "longer" => 1,
                "increasing" => 2,
                "decreasing" => 3,
                _ => return None,
            },
            _ => return None,
        };
        Some(Self { space, hue, tag })
    }

    pub fn default_for<P>(
        items: &[lightningcss::values::gradient::GradientItem<P>],
    ) -> Option<Self> {
        use lightningcss::values::gradient::GradientItem;
        items
            .iter()
            .any(|item| {
                matches!(item, GradientItem::ColorStop(s) if matches!(s.color,
            CssColor::LAB(_) | CssColor::Predefined(_) | CssColor::Float(_)))
            })
            .then_some(Self {
                space: ColorSpace::CssOklab,
                tag: Space::Oklab,
                hue: 0,
            })
    }

    pub fn encode(self, c: &CssColor) -> Option<Hsla> {
        let text = if let CssColor::Float(c) = c {
            let (name, args) = floating(c);
            format!("{name}({args})")
        } else {
            c.to_css_string(PrinterOptions::default()).ok()?
        };
        let source = color::parse_color(&text).ok().or_else(|| {
            Some(DynamicColor {
                cs: Space::Srgb,
                components: srgb(c)?,
                flags: Default::default(),
            })
        })?;
        let converted = source.convert(self.tag);
        let mut v = converted.components;
        let powerless = match self.tag {
            Space::Hsl => v[1].abs() <= 0.00001,
            Space::Hwb => v[1] + v[2] >= 100.,
            Space::Oklch => v[1].abs() <= 0.000004,
            Space::Lch => v[1].abs() <= 0.0015,
            _ => false,
        };
        // A middle stop can borrow different values from its left and right neighbours.
        for (i, x) in v.iter_mut().enumerate() {
            if converted.flags.missing().contains(i) {
                *x = -1e20;
            }
        }
        if matches!(self.tag, Space::Hsl | Space::Hwb) {
            v[..3].rotate_left(1);
        }
        if powerless {
            v[2] = -1e20;
        } else if matches!(
            self.tag,
            Space::Oklch | Space::Lch | Space::Hsl | Space::Hwb
        ) && v[2] > -1e19
        {
            v[2] = v[2].rem_euclid(360.);
            if v[2] >= 360. {
                v[2] = 0.;
            }
        }
        Some(Hsla {
            h: v[0],
            s: v[1],
            l: v[2],
            a: v[3],
        })
    }

    pub fn key(self, c: Hsla) -> Hsla {
        let mut components = [c.h, c.s, c.l, c.a].map(|v| if v < -1e19 { 0. } else { v });
        if matches!(self.tag, Space::Hsl | Space::Hwb) {
            components[..3].rotate_right(1);
        }
        let [r, g, b, a] = DynamicColor {
            cs: self.tag,
            components,
            flags: Default::default(),
        }
        .convert(Space::Srgb)
        .components;
        gpui::Rgba { r, g, b, a }.into()
    }
}

// lightningcss parses the geometry and stops once the interpolation method is removed.
pub(super) fn apply(
    u: &lightningcss::properties::custom::UnparsedProperty,
    r: &mut StyleRefinement,
    x: &mut Extras,
    diagnostics: &mut Vec<String>,
) -> Option<()> {
    let mut raw = u.clone();
    preserve_missing(&mut raw.value)?;
    let source = value_text(&Property::Unparsed(raw))?;
    let mut input = ParserInput::new(&source);
    let mut parser = Parser::new(&mut input);
    let mut out = String::new();
    let mut methods = vec![None];
    let mut start = parser.position();
    while !parser.is_exhausted() {
        match parser.next().ok()? {
            Token::Comma => methods.push(None),
            Token::Function(f) if f.to_ascii_lowercase().ends_with("-gradient") => {
                let open = parser.position();
                let result: Result<_, lightningcss_parser::ParseError<'_, ()>> = parser
                    .parse_nested_block(|p| {
                        let mut comma = None;
                        while let Ok(t) = p.next() {
                            if matches!(t, Token::Comma) {
                                comma = Some(p.position());
                                break;
                            }
                        }
                        while p.next().is_ok() {}
                        Ok(comma)
                    });
                let end = result.ok()??;
                let header = source[open.byte_index()..end.byte_index() - 1].to_ascii_lowercase();
                let mut words: Vec<_> = header.split_ascii_whitespace().collect();
                let Some(i) = words.iter().position(|w| *w == "in") else {
                    continue;
                };
                let n = if words.get(i + 3) == Some(&"hue") {
                    4
                } else {
                    2
                };
                if i != 0 && i + n != words.len() {
                    return None;
                }
                *methods.last_mut()? = Some(Method::parse(words.get(i + 1..i + n)?)?);
                words.drain(i..i + n);
                if !words.is_empty() && CssColor::parse_string(words[0]).is_ok() {
                    return None;
                }
                out.push_str(&source[start.byte_index()..open.byte_index()]);
                if !words.is_empty() {
                    out.push_str(&words.join(" "));
                    out.push(',');
                }
                start = end;
            }
            _ => {}
        }
    }
    if methods.iter().all(Option::is_none) {
        return None;
    }
    out.push_str(&source[start.byte_index()..]);
    let p = Property::parse_string(u.property_id.clone(), &out, ParserOptions::default()).ok()?;
    if matches!(p, Property::Unparsed(_)) {
        return None;
    }
    apply_with_interpolation(&p, r, x, diagnostics, &methods);
    Some(())
}

#[test]
fn interpolation_syntax() {
    for (s, yes) in [
        ("linear-gradient(in srgb red, blue)", false),
        ("linear-gradient(in lab, red, red)", true),
        (
            "radial-gradient(circle at center in hwb increasing hue,red,blue)",
            true,
        ),
        (
            "linear-gradient(to right in oklab longer hue, red, blue)",
            false,
        ),
        (
            "conic-gradient(in lch decreasing hue from 30deg,red,blue)",
            true,
        ),
    ] {
        assert_eq!(
            super::verdict("background-image", s) == super::Verdict::Applied,
            yes,
            "{s} {:?}",
            super::verdict("background-image", s)
        );
    }
}

#[test]
fn stops_borrow_missing_components_per_segment() {
    for (space, c, component) in [
        ("oklch", "oklch(.6 .2 none)", 2),
        ("oklch", "white", 2),
        ("hwb", "hwb(30 50% 50%)", 2),
        ("hsl", "gray", 2),
        ("srgb", "rgb(none 32 64)", 0),
        ("lab", "lab(60 none 10)", 1),
        ("srgb", "rgb(120 0 42 / none)", 3),
    ] {
        let mut d = Vec::new();
        let style = parse_inline_style(
            &format!("background:linear-gradient(to right in {space},red,{c},blue)"),
            &mut d,
        );
        let bg = style.extras.resolve_background_layers();
        assert_eq!(bg.len(), 1, "{c} {d:?}");
        let stop = bg[0].opacity(0.05).live_stops()[1].color;
        assert!(
            [stop.h, stop.s, stop.l, stop.a][component] < -1e19,
            "{c} {stop:?}"
        );
    }
}

#[test]
fn polar_stops_wrap_before_selecting_the_hue_arc() {
    for space in ["oklch", "lch", "hsl", "hwb"] {
        for method in ["shorter", "longer", "increasing", "decreasing"] {
            let m = Method::parse(&[space, method, "hue"]).unwrap();
            for (angle, expected) in [(400, 40.), (-350, 10.)] {
                let text = match space {
                    "oklch" => format!("oklch(.7 .15 {angle})"),
                    "lch" => format!("lch(70 40 {angle})"),
                    "hsl" => format!("hsl({angle} 100% 50%)"),
                    _ => format!("hwb({angle} 0% 0%)"),
                };
                let hue = m.encode(&CssColor::parse_string(&text).unwrap()).unwrap().l;
                assert!((hue - expected).abs() < 0.15, "{text} {method} got {hue}");
            }
        }
    }
}

#[test]
fn one_modern_stop_changes_the_default_space() {
    let gradient = |value: &str| {
        let style = parse_inline_style(&format!("background-image:{value}"), &mut Vec::new());
        style.extras.resolve_background_layers()[0]
    };
    let default = gradient("linear-gradient(to right,oklch(.64 .25 17),oklch(.51 .26 277))");
    assert_eq!(
        default,
        gradient("linear-gradient(to right in oklab,oklch(.64 .25 17),oklch(.51 .26 277))")
    );
    for kind in ["radial", "conic", "linear"] {
        for stop in [
            "lab(65 20 20)",
            "lch(50 30 30)",
            "color(srgb 1 0 0)",
            "oklab(.6 .1 .1)",
        ] {
            let bg = gradient(&format!("{kind}-gradient(blue,{stop})"));
            assert_eq!(bg, bg.color_space(ColorSpace::CssOklab));
        }
        let bg = gradient(&format!(
            "{kind}-gradient(red,#fff,hwb(40 10% 10%),hsl(80 50% 50%))"
        ));
        assert_eq!(bg, bg.color_space(ColorSpace::Srgb));
    }
}
