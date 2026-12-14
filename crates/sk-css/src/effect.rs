//! Interprets the `--shading` custom property (token list in, `EffectSpec` out). It is a custom
//! property so a browser stores and ignores it instead of dropping it; unlike browsers, it applies
//! to the declaring element only. `none` is a value so it can cancel an earlier rule, and every
//! degradation is an advisory. The effect schema lives in `sk-effects`; this module knows only the
//! grammar.

use gpui::EffectSpec;
use lightningcss::properties::custom::{Token, TokenList, TokenOrValue};
use lightningcss::values::color::CssColor;
use sk_effects::{EffectSchema, ParamKind, ParamSchema};

use crate::mapper::once;

pub const SHADING: &str = "--shading";

#[derive(Clone, Debug, PartialEq)]
enum Arg<'a> {
    Number(f32),
    Ident(&'a str),
    Percentage(f32),
    Length(f32),
    Color([f32; 4]),
    Colors(Vec<[f32; 4]>),
    /// `url(...)`, as `sk_effects::texture_source` numbered it.
    Texture(u32),
}

impl Arg<'_> {
    fn resolve(&self, param: &ParamSchema) -> Option<Self> {
        match (self, param.kind) {
            (Arg::Ident(name), ParamKind::Enum) => param
                .cases
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(name) || c.css.eq_ignore_ascii_case(name))
                .map(|c| Arg::Number(c.value)),
            (Arg::Number(value), ParamKind::Enum) => param
                .cases
                .iter()
                .any(|c| c.value == *value)
                .then_some(Arg::Number(*value)),
            // A custom property may serialize a hex colour as an identifier such as red.
            (Arg::Ident(name), ParamKind::Color | ParamKind::Colors) => {
                crate::parse_color(name).map(Arg::Color)
            }
            (Arg::Percentage(n), ParamKind::Number) => Some(Arg::Number(*n)),
            (Arg::Number(_), ParamKind::Number)
            | (Arg::Length(_), ParamKind::Length)
            | (Arg::Color(_), ParamKind::Color | ParamKind::Colors)
            | (Arg::Colors(_), ParamKind::Colors)
            | (Arg::Texture(_), ParamKind::Texture) => Some(self.clone()),
            (Arg::Number(0.0) | Arg::Percentage(0.0), ParamKind::Length) => Some(Arg::Length(0.0)),
            _ => None,
        }
    }

    fn kind_name(&self) -> &'static str {
        match self {
            Arg::Number(_) => "<number>",
            Arg::Ident(_) => "<ident>",
            Arg::Percentage(_) => "<percentage>",
            Arg::Length(_) => "<length>",
            Arg::Color(_) => "<color>",
            Arg::Colors(_) => "<color>+",
            Arg::Texture(_) => "url()",
        }
    }
}

pub fn parse(value: &TokenList, diagnostics: &mut Vec<String>) -> Option<EffectSpec> {
    let significant: Vec<&TokenOrValue> = value
        .0
        .iter()
        .filter(|t| !t.is_whitespace() && !matches!(t, TokenOrValue::Token(Token::Comment(_))))
        .collect();

    match significant.as_slice() {
        [] => {
            advise(
                diagnostics,
                "`--shading` is empty — expected `none` or an effect function",
            );
            None
        }
        [TokenOrValue::Token(Token::Ident(ident))] if ident.eq_ignore_ascii_case("none") => {
            Some(EffectSpec::NONE)
        }
        _ => {
            let functions: Vec<_> = significant
                .iter()
                .filter_map(|t| match t {
                    TokenOrValue::Function(f) => Some(f),
                    _ => None,
                })
                .collect();

            if functions.is_empty() {
                advise(
                    diagnostics,
                    &format!(
                        "`--shading` expects `none` or one of {} — got something else",
                        known_effects()
                    ),
                );
                return None;
            }

            if functions.len() > 1 {
                advise(
                    diagnostics,
                    &format!(
                        "`--shading`: only one effect function is applied (v1) — kept `{}()`, \
                         dropped {}",
                        functions[0].name.0.as_ref(),
                        functions[1..]
                            .iter()
                            .map(|f| format!("`{}()`", f.name.0.as_ref()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
            }

            let function = functions[0];
            let name = function.name.0.as_ref();
            let Some(schema) = sk_effects::lookup(name) else {
                // The registry is built-ins PLUS the app's own, so "unknown" here can mean either
                // "typo" or "this effect's shader did not make it into the app".
                advise(
                    diagnostics,
                    &format!(
                        "`--shading: {name}(…)` is not a known effect — available: {}. An app's \
                         own effect is a `shaders/<name>.slang` declaring [SkEffect(\"{name}\")]; \
                         sk build and sk dev compile it into the app.",
                        known_effects(),
                    ),
                );
                return None;
            };

            build(schema, &function.arguments, diagnostics)
        }
    }
}

fn build(
    schema: &'static EffectSchema,
    arguments: &TokenList,
    diagnostics: &mut Vec<String>,
) -> Option<EffectSpec> {
    let mut args = Vec::new();
    for group in split_on_commas(arguments) {
        match argument(&group) {
            Ok(arg) => args.push(arg),
            Err(reason) => {
                advise(
                    diagnostics,
                    &format!(
                        "`--shading: {}(…)`: {reason} — expected {}",
                        schema.name, schema.signature
                    ),
                );
                return None;
            }
        }
    }

    let mut spec = schema.defaults();
    let mut next = 0usize;
    for (index, param) in schema.params.iter().enumerate() {
        let Some(arg) = args.get(next) else {
            if param.required {
                advise(
                    diagnostics,
                    &format!(
                        "`--shading: {}(…)` is missing the required `{}` argument — expected {}",
                        schema.name, param.name, schema.signature
                    ),
                );
                return None;
            }
            continue;
        };

        let later = &schema.params[index + 1..];
        // A single colour can also be a list, and a number or named colour an enum.
        if !param.required
            && spec.discrete_mask != 0
            && args.len() - next == later.iter().filter(|p| p.required).count()
        {
            continue;
        }
        let Some(resolved) = arg.resolve(param) else {
            if !param.required
                && (param.kind != ParamKind::Enum
                    || (args.len() - next <= later.len()
                        && later.iter().any(|p| arg.resolve(p).is_some())))
            {
                continue;
            }
            if param.kind == ParamKind::Enum {
                let choices = param
                    .cases
                    .iter()
                    .map(|c| format!("{} ({})", c.css, c.value))
                    .collect::<Vec<_>>()
                    .join(", ");
                advise(
                    diagnostics,
                    &format!(
                        "`--shading: {}(…)`: choose one of {choices} for `{}`",
                        schema.name, param.name
                    ),
                );
                return None;
            }
            advise(
                diagnostics,
                &format!(
                    "`--shading: {}(…)`: argument {} (`{}`) must be {}, got {} — expected {}",
                    schema.name,
                    next + 1,
                    param.name,
                    param.kind.name(),
                    arg.kind_name(),
                    schema.signature
                ),
            );
            return None;
        };

        if param.kind == ParamKind::Colors {
            let colors = match &resolved {
                Arg::Color(color) => std::slice::from_ref(color),
                Arg::Colors(colors) => colors.as_slice(),
                _ => unreachable!(),
            };
            if colors.len() > usize::from(param.capacity) {
                advise(
                    diagnostics,
                    &format!(
                        "`--shading: {}(…)`: `{}` takes at most {} colours, got {}",
                        schema.name,
                        param.name,
                        param.capacity,
                        colors.len()
                    ),
                );
                return None;
            }
            let palette = std::sync::Arc::make_mut(spec.palette.as_mut()?);
            let (_, range) = palette.lists.iter().find(|(slot, _)| *slot == param.slot)?;
            let target = &mut palette.stops[range.clone()];
            target.fill([0.; 4]);
            target[..colors.len()].copy_from_slice(colors);
            spec.params[param.slot as usize] = colors.len() as f32;
        } else {
            write(&mut spec, param, resolved, schema, diagnostics);
        }
        next += 1;
    }

    if next < args.len() {
        if let Some(Arg::Ident(name)) = args.get(next) {
            if crate::parse_color(name).is_none() {
                advise(
                    diagnostics,
                    &format!(
                        "`--shading: {}(…)`: unknown name `{name}` — expected {}",
                        schema.name, schema.signature
                    ),
                );
                return None;
            }
        }
        advise(
            diagnostics,
            &format!(
                "`--shading: {}(…)` takes at most {} arguments, got {} — extra ones ignored, \
                 expected {}",
                schema.name,
                schema.params.len(),
                args.len(),
                schema.signature
            ),
        );
    }

    spec.animated = schema.is_animated(&spec.params);
    Some(spec)
}

/// Out-of-range is CLAMPED, not dropped: a browser would clamp a used value too, and dropping the
/// whole declaration over a `1.4` would be a far bigger surprise than saturating it.
fn write(
    spec: &mut EffectSpec,
    param: &ParamSchema,
    arg: Arg,
    schema: &EffectSchema,
    diagnostics: &mut Vec<String>,
) {
    let params = &mut spec.params;
    let slot = param.slot as usize;
    match arg {
        Arg::Colors(_) | Arg::Ident(_) | Arg::Percentage(_) => {
            unreachable!("resolved against the parameter type")
        }
        Arg::Texture(source) => {
            let texture = param
                .texture
                .and_then(|(index, _)| spec.textures.get_mut(index as usize)?.as_mut());
            if let Some(texture) = texture {
                texture.source = source;
            }
        }
        Arg::Color(rgba) => {
            for (offset, channel) in rgba.iter().enumerate() {
                if let Some(target) = params.get_mut(slot + offset) {
                    *target = *channel;
                }
            }
        }
        Arg::Number(value) | Arg::Length(value) => {
            let clamped = match param.range {
                Some((min, max)) if value < min || value > max => {
                    advise(
                        diagnostics,
                        &format!(
                            "`--shading: {}(…)`: `{}` is {value}, outside {min}..{max} — clamped",
                            schema.name, param.name
                        ),
                    );
                    value.clamp(min, max)
                }
                _ => value,
            };
            if let Some(target) = params.get_mut(slot) {
                *target = clamped;
            }
        }
    }
}

fn split_on_commas<'a, 'i>(arguments: &'a TokenList<'i>) -> Vec<Vec<&'a TokenOrValue<'i>>> {
    let mut groups = Vec::new();
    let mut current: Vec<&TokenOrValue> = Vec::new();
    for token in &arguments.0 {
        match token {
            TokenOrValue::Token(Token::Comma) => {
                groups.push(std::mem::take(&mut current));
            }
            t if t.is_whitespace() || matches!(t, TokenOrValue::Token(Token::Comment(_))) => {}
            t => current.push(t),
        }
    }
    if !current.is_empty() || !groups.is_empty() {
        groups.push(current);
    }
    groups
}

fn argument<'a>(group: &[&'a TokenOrValue]) -> Result<Arg<'a>, String> {
    match group {
        [] => Err("empty argument".to_string()),
        [token] => single_argument(token),
        tokens => tokens
            .iter()
            .map(|token| match single_argument(token)? {
                Arg::Color(color) => Ok(color),
                Arg::Ident(name) => {
                    crate::parse_color(name).ok_or_else(|| format!("unknown colour `{name}`"))
                }
                _ => Err("expected space-separated colours in a list".to_string()),
            })
            .collect::<Result<_, _>>()
            .map(Arg::Colors),
    }
}

fn single_argument<'a>(token: &'a TokenOrValue) -> Result<Arg<'a>, String> {
    match token {
        TokenOrValue::Color(color) => rgba(color)
            .map(Arg::Color)
            .ok_or_else(|| "a colour that does not resolve to concrete channels".to_string()),
        TokenOrValue::Token(Token::Ident(ident)) => Ok(Arg::Ident(ident)),
        TokenOrValue::UnresolvedColor(_) => Err(
            "a colour that does not resolve to concrete channels (currentColor / color-mix() \
             are not computed in v1)"
                .to_string(),
        ),
        TokenOrValue::Length(length) => length.to_px().map(Arg::Length).ok_or_else(|| {
            "a length in a relative unit (em/rem/vw/… are not resolved in v1)".to_string()
        }),
        TokenOrValue::Url(url) if url.url.trim().is_empty() => Err("an empty url()".to_string()),
        TokenOrValue::Url(url) => Ok(Arg::Texture(sk_effects::texture_source(url.url.trim()))),
        TokenOrValue::Token(Token::Number { value, .. }) => Ok(Arg::Number(*value)),
        TokenOrValue::Token(Token::Percentage { unit_value, .. }) => {
            Ok(Arg::Percentage(*unit_value))
        }
        TokenOrValue::Token(Token::Dimension { value, unit, .. }) => {
            match unit.as_ref().to_ascii_lowercase().as_str() {
                "px" => Ok(Arg::Length(*value)),
                other => Err(format!(
                    "a length in `{other}` (only absolute units are resolved in v1)"
                )),
            }
        }
        other => Err(format!("an unsupported value ({other:?})")),
    }
}

fn rgba(color: &CssColor) -> Option<[f32; 4]> {
    super::srgb(color)
}

fn known_effects() -> String {
    sk_effects::names()
        .map(|n| format!("`{n}()`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn advise(diagnostics: &mut Vec<String>, message: &str) {
    once(diagnostics, message.to_string());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gpui::effect_id;
    use lightningcss::declaration::DeclarationBlock;
    use lightningcss::properties::custom::{CustomProperty, CustomPropertyName};
    use lightningcss::properties::Property;
    use lightningcss::stylesheet::ParserOptions;

    fn shading(body: &str) -> (Option<EffectSpec>, Vec<String>) {
        let mut diagnostics = Vec::new();
        let block = DeclarationBlock::parse_string(body, ParserOptions::default())
            .expect("declaration block parses");
        for property in block.declarations.iter() {
            if let Property::Custom(CustomProperty {
                name: CustomPropertyName::Custom(name),
                value,
            }) = property
            {
                if name.0.as_ref() == SHADING {
                    return (parse(value, &mut diagnostics), diagnostics);
                }
            }
        }
        panic!("no --shading declaration in {body:?}");
    }

    fn spec(body: &str) -> EffectSpec {
        let (spec, diagnostics) = shading(body);
        assert!(
            diagnostics.is_empty(),
            "unexpected advisories: {diagnostics:?}"
        );
        spec.expect("parsed")
    }

    #[test]
    fn frost_with_every_argument() {
        let s = spec("--shading: frost(0.6, 14px, rgba(127, 212, 255, 0.25))");
        assert_eq!(s.id, effect_id::FROST);
        assert_eq!(s.params[0], 0.6);
        assert_eq!(s.params[1], 14.0);
        assert!((s.params[4] - 127.0 / 255.0).abs() < 1e-4);
        assert!((s.params[7] - 0.25).abs() < 2e-3, "{}", s.params[7]);
        assert_eq!(s.backdrop_blur_radius(), 14.0);
        assert_eq!(s.flags, gpui::EFFECT_FLAG_NEEDS_BACKDROP);
        assert!(!s.animated);
    }

    #[test]
    fn omitted_optional_arguments_keep_their_defaults() {
        let s = spec("--shading: frost(0.6)");
        assert_eq!(s.params[0], 0.6);
        assert_eq!(s.params[1], 12.0);
        assert_eq!(&s.params[4..8], &[1.0, 1.0, 1.0, 0.06]);
    }

    #[test]
    fn percentages_are_numbers() {
        assert_eq!(spec("--shading: frost(60%)").params[0], 0.6);
    }

    #[test]
    fn glow_skips_its_optional_leading_color() {
        let with = spec("--shading: glow(#7fd4ff, 24px, 0.9)");
        assert_eq!(with.id, effect_id::GLOW);
        assert_eq!(with.params[0], 24.0);
        assert_eq!(with.params[1], 0.9);
        assert!((with.params[4] - 127.0 / 255.0).abs() < 1e-3);
        assert_eq!(with.params[7], 1.0);
        assert_eq!(with.bleed(), 24.0);

        let without = spec("--shading: glow(24px, 0.9)");
        assert_eq!(without.params[0], 24.0);
        assert_eq!(without.params[1], 0.9);
        assert_eq!(&without.params[4..8], &[1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn noise_speed_marks_the_effect_animated() {
        assert!(!spec("--shading: noise(0.3)").animated);
        assert!(!spec("--shading: noise(0.3, 2px, 0)").animated);
        let animated = spec("--shading: noise(0.3, 2px, 24)");
        assert!(animated.animated);
        assert_eq!(animated.params[2], 24.0);
        assert_eq!(animated.flags, 0);
    }

    #[test]
    fn none_clears() {
        let s = spec("--shading: none");
        assert!(!s.is_some());
        assert_eq!(s, EffectSpec::NONE);
        assert_eq!(spec("--shading: NONE"), EffectSpec::NONE);
    }

    #[test]
    fn unitless_zero_is_a_valid_length() {
        assert_eq!(spec("--shading: glow(0, 0.5)").params[0], 0.0);
    }

    const USER_MANIFEST: &str = r#"{
      "schema": 17,
      "kind": "user",
      "effects": [
        {
          "name": "ripple",
          "backdrop": false,
          "signature": "ripple(<number:speed>, <length:wavelength>?, <color:tint>?)",
          "backdropRadiusParam": null,
          "bleedParam": null,
          "animatedParam": 0,
          "params": [
            { "name": "speed", "kind": "number", "slot": 0, "required": true,
              "default": [1.5, 0, 0, 0], "range": [0, 8] },
            { "name": "wavelength", "kind": "length", "slot": 1, "required": false,
              "default": [24, 0, 0, 0], "range": [1, 512] },
            { "name": "tint", "kind": "color", "slot": 4, "required": false,
              "default": [0.5, 0.8, 1, 1], "range": null }
          ]
        },
        {
          "name": "aurora",
          "backdrop": true,
          "signature": "aurora(<number:intensity>, <length:blur>?)",
          "backdropRadiusParam": 1,
          "bleedParam": null,
          "animatedParam": null,
          "params": [
            { "name": "intensity", "kind": "number", "slot": 0, "required": true,
              "default": [0.6, 0, 0, 0], "range": [0, 1] },
            { "name": "blur", "kind": "length", "slot": 1, "required": false,
              "default": [8, 0, 0, 0], "range": [0, 25] }
          ]
        },
        {
          "name": "grade",
          "backdrop": true,
          "signature": "grade(<texture:lut>, <number:amount>?, <texture:normals>?)",
          "backdropRadiusParam": null,
          "bleedParam": null,
          "animatedParam": null,
          "params": [
            { "name": "lut", "kind": "texture", "slot": 0, "required": true,
              "default": [0, 0, 0, 0], "range": null, "texture": 0, "linear": true },
            { "name": "amount", "kind": "number", "slot": 2, "required": false,
              "default": [1, 0, 0, 0], "range": [0, 1] },
            { "name": "normals", "kind": "texture", "slot": 4, "required": false,
              "default": [0.5, 0.5, 1, 1], "range": null, "texture": 1, "linear": false }
          ]
        },
        {
          "name": "pattern",
          "backdrop": false,
          "signature": "pattern(<number:amount>, <enum:shape>?, <color:tint>?)",
          "params": [
            { "name": "amount", "kind": "number", "slot": 0, "required": true, "default": [0,0,0,0] },
            { "name": "shape", "kind": "enum", "slot": 2, "required": false, "default": [3,0,0,0],
              "cases": [
                {"name":"Red","css":"red","value":-1},
                {"name":"Corners","css":"corners","value":3},
                {"name":"SoftDots","css":"soft-dots","value":7}
              ] },
            { "name": "tint", "kind": "color", "slot": 4, "required": false, "default": [0,0,0,0] }
          ]
        },
        {
          "name": "grain",
          "backdrop": false,
          "signature": "grain(<number>, <colors>?, <length>, <colors>?)",
          "params": [
            {"name":"amount","kind":"number","slot":0,"required":true,"default":[0,0,0,0]},
            {"name":"stops","kind":"colors","slot":1,"capacity":4,"required":false,
             "default":[2,0,0,0],"stops":[[1,0,0,1],[0,0,1,1]]},
            {"name":"size","kind":"length","slot":2,"required":true,"default":[0,0,0,0]},
            {"name":"other","kind":"colors","slot":3,"capacity":2,"required":false,
             "default":[1,0,0,0],"stops":[[0,1,0,1]]}
          ]
        },
        {
          "name": "tiles",
          "backdrop": false,
          "signature": "tiles(<enum:shape>?, <number:amount>)",
          "params": [
            { "name": "shape", "kind": "enum", "slot": 0, "required": false, "default": [1,0,0,0],
              "cases": [
                {"name":"Corners","css":"corners","value":0},
                {"name":"SoftDots","css":"soft-dots","value":1}
              ] },
            { "name": "amount", "kind": "number", "slot": 1, "required": true, "default": [0,0,0,0] }
          ]
        }
      ]
    }"#;

    pub(crate) fn with_user_effects() {
        static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        ONCE.get_or_init(|| {
            let user =
                sk_effects::parse_manifest(USER_MANIFEST, gpui::effect_id::COUNT, false, "<test>")
                    .expect("fixture manifest parses");
            sk_effects::install_user_effects(user);
        });
    }

    #[test]
    fn color_lists_count_defaults_and_limit_each_argument() {
        with_user_effects();
        let defaults = spec("--shading: grain(0.4, 12px)");
        assert_eq!(&defaults.params[..4], &[0.4, 2., 12., 1.]);
        assert_eq!(defaults.palette.unwrap().stops[1], [0., 0., 1., 1.]);
        let one = spec("--shading: grain(0.4, red, 12px)");
        assert_eq!(one.params[1], 1.);
        let many = spec("--shading: grain(0.4, #f00 lime rgb(0 0 255 / 50%), 12px, #fff #000)");
        assert_eq!(&many.params[..4], &[0.4, 3., 12., 2.]);
        let stops = many.palette.unwrap().stops.clone();
        let tint = spec("--shading: pattern(1, corners, rgb(0 0 255 / 50%))");
        assert_eq!(stops[2], tint.params[4..8]);
        assert_eq!(stops[4], [1.; 4]);
        let (bad, diagnostics) = shading("--shading: grain(1, red lime blue black white, 8px)");
        assert!(bad.is_none());
        assert!(!diagnostics.is_empty());
        assert!(shading("--shading: grain(1, red 3px, 8px)").0.is_none());
    }

    #[test]
    fn enum_cases_use_one_slot_and_resolve_by_parameter_type() {
        with_user_effects();
        let numeric = spec("--shading: pattern(1, 7)");
        for name in ["SoftDots", "softdots", "SOFT-DOTS"] {
            assert_eq!(spec(&format!("--shading: pattern(1, {name})")), numeric);
        }
        assert_eq!(numeric.params[2], 7.0);
        assert_eq!(numeric.discrete_mask, 1 << 2);
        assert_eq!(spec("--shading: pattern(1)").params[2], 3.0);
        let colors = spec("--shading: pattern(1, red, red)");
        assert_eq!(colors.params[2], -1.0);
        assert_eq!(&colors.params[4..8], &[1.0, 0.0, 0.0, 1.0]);
        let skipped = spec("--shading: pattern(1, blue)");
        assert_eq!(skipped.params[2], 3.0);
        assert_eq!(skipped.params[6], 1.0);
    }

    #[test]
    fn optional_enum_reserves_the_required_number() {
        with_user_effects();
        assert_eq!(&spec("--shading: tiles(0)").params[..2], &[1.0, 0.0]);
        assert_eq!(&spec("--shading: tiles(0, 1)").params[..2], &[0.0, 1.0]);
        assert!(shading("--shading: tiles(2, 1)").0.is_none());
    }

    #[test]
    fn invalid_enum_cases_drop_the_effect_and_list_the_choices() {
        with_user_effects();
        for arg in ["soft-dot", "0", "7.5", "8", "700%"] {
            let (effect, diagnostics) = shading(&format!("--shading: pattern(1, {arg})"));
            assert!(effect.is_none(), "{arg}");
            assert!(diagnostics.iter().any(|d| ["red", "corners", "soft-dots"]
                .iter()
                .all(|n| d.contains(n))));
        }
    }

    #[test]
    fn an_app_effect_parses_from_its_reflected_schema() {
        with_user_effects();
        let s = spec("--shading: ripple(2.5, 40px, #ff8800)");
        assert_eq!(s.id, effect_id::COUNT);
        assert_eq!(s.params[0], 2.5);
        assert_eq!(s.params[1], 40.0);
        assert_eq!(s.params[4], 1.0);
        assert!((s.params[5] - 136.0 / 255.0).abs() < 1e-3);
        assert_eq!(s.params[6], 0.0);
        assert_eq!(s.length_mask, 1 << 1);
        assert!(s.animated);
        assert_eq!(s.flags, 0);
    }

    #[test]
    fn an_app_effects_optional_arguments_default_from_the_shader() {
        with_user_effects();
        let s = spec("--shading: ripple(0)");
        assert_eq!(s.params[0], 0.0);
        assert_eq!(s.params[1], 24.0);
        assert_eq!(&s.params[4..8], &[0.5, 0.8, 1.0, 1.0]);
        assert!(!s.animated, "speed 0 must not pin the window at 60 fps");
    }

    #[test]
    fn an_app_effect_can_ask_for_the_backdrop() {
        with_user_effects();
        let s = spec("--shading: aurora(0.8, 20px)");
        assert_eq!(s.id, effect_id::COUNT + 1);
        assert_eq!(s.flags, gpui::EFFECT_FLAG_NEEDS_BACKDROP);
        assert_eq!(s.backdrop_blur_radius(), 20.0);
    }

    #[test]
    fn a_url_argument_names_the_image_for_its_texture_binding() {
        with_user_effects();
        let s = spec("--shading: grade(url(assets/lut.png), 0.25)");
        let lut = s.textures[0].expect("lut is declared");
        assert_eq!(lut.source, sk_effects::texture_source("assets/lut.png"));
        assert_eq!((lut.size_param, lut.linear), (0, true));
        assert_eq!(s.params[2], 0.25);
        let normals = s.textures[1].expect("normals is declared");
        assert_eq!(normals.source, 0, "an omitted image is missing");

        let both = spec("--shading: grade(url(\"assets/lut.png\"), url(assets/n.png))");
        assert_eq!(both.textures[0], s.textures[0]);
        assert_eq!(
            both.textures[1].unwrap().source,
            sk_effects::texture_source("assets/n.png")
        );
        assert_eq!(both.params[2], 1.0);
    }

    #[test]
    fn a_texture_parameter_takes_only_a_url() {
        with_user_effects();
        let (s, diagnostics) = shading("--shading: grade(0.5)");
        assert!(s.is_none());
        assert!(!diagnostics.is_empty());
        let (s, _) = shading("--shading: ripple(url(a.png))");
        assert!(s.is_none());
    }

    #[test]
    fn an_app_effect_validates_like_a_builtin() {
        with_user_effects();
        let (s, _) = shading("--shading: ripple(#ff0000)");
        assert!(s.is_none());

        let (clamped, _) = shading("--shading: ripple(99)");
        assert_eq!(clamped.unwrap().params[0], 8.0);
    }

    #[test]
    fn an_unknown_effect_is_dropped() {
        let (s, diagnostics) = shading("--shading: plasma(1)");
        assert!(s.is_none());
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    }

    #[test]
    fn a_missing_required_argument_is_refused() {
        let (s, _) = shading("--shading: glow(24px)");
        assert!(s.is_none());
    }

    #[test]
    fn a_wrong_argument_type_is_refused_not_coerced() {
        let (s, _) = shading("--shading: frost(#ff0000)");
        assert!(s.is_none());
    }

    #[test]
    fn out_of_range_values_are_clamped_with_an_advisory() {
        let (s, diagnostics) = shading("--shading: frost(1.4)");
        assert_eq!(s.unwrap().params[0], 1.0);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    }

    #[test]
    fn extra_arguments_are_ignored() {
        let (s, _) = shading("--shading: noise(0.3, 2px, 10, 4, 5)");
        assert!(s.is_some());
    }

    #[test]
    fn a_second_effect_function_is_dropped() {
        let (s, _) = shading("--shading: frost(0.5) noise(0.2)");
        assert_eq!(s.unwrap().id, effect_id::FROST);
    }

    #[test]
    fn a_relative_length_advises() {
        let (s, diagnostics) = shading("--shading: glow(2em, 0.5)");
        assert!(s.is_none());
        assert!(!diagnostics.is_empty());
    }
}
