//! Registered custom properties and percentage animations.

use crate::{mapper, vars, Decls, Env, Extras, Half, Vars};
use gpui::{Refineable, StyleRefinement};
use lightningcss::{
    traits::ToCss,
    values::syntax::{Multiplier, ParsedComponent, SyntaxComponentKind, SyntaxString},
};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub struct Registration {
    pub(crate) layer: u16,
    pub(crate) name: String,
    pub(crate) inherits: bool,
    pub(crate) syntax: SyntaxString,
    pub(crate) initial: Option<String>,
    pub(crate) viewport_initial: Option<String>,
}
impl Eq for Registration {}

pub(crate) type Registry = std::collections::BTreeMap<String, Rc<Registration>>;

impl Registration {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn new(name: &str, syntax: &str, inherits: bool, initial: Option<&str>) -> Option<Self> {
        if !name.starts_with("--")
            || name.len() == 2
            || name
                .chars()
                .any(|c| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        {
            return None;
        }
        let syntax = SyntaxString::parse_string(syntax).ok()?;
        let mut viewport_initial = None;
        let initial = match initial {
            Some(raw) if independent(raw) => {
                let (computed, viewport) = mapper::noting_viewport_units(|| compute(&syntax, raw));
                if viewport {
                    viewport_initial = Some(raw.to_owned());
                }
                Some(computed?)
            }
            Some(_) => return None,
            None if syntax == SyntaxString::Universal => None,
            None => return None,
        };
        Some(Self {
            layer: u16::MAX,
            name: name.to_string(),
            syntax,
            inherits,
            initial,
            viewport_initial,
        })
    }

    pub(crate) fn animated(&self) -> Option<PercentageRegistration> {
        if !matches!(
            &self.syntax,
            SyntaxString::Components(parts) if parts.len()==1
                && parts[0].kind==SyntaxComponentKind::Percentage
                && parts[0].multiplier==Multiplier::None
        ) {
            return None;
        }
        Some(PercentageRegistration {
            layer: self.layer,
            name: self.name.clone(),
            initial: percentage(self.initial.as_deref()?)?,
        })
    }
}

pub(crate) fn independent(raw: &str) -> bool {
    use lightningcss_parser::{Parser, ParserInput, Token};
    fn check(input: &mut Parser) -> bool {
        while let Ok(token) = input.next() {
            match token {
                Token::Dimension { unit, .. }
                    if matches!(
                        unit.to_ascii_lowercase().as_str(),
                        "em" | "rem"
                            | "lh"
                            | "rlh"
                            | "ex"
                            | "rex"
                            | "ch"
                            | "rch"
                            | "cap"
                            | "rcap"
                            | "ic"
                            | "ric"
                            | "cqw"
                            | "cqh"
                            | "cqi"
                            | "cqb"
                            | "cqmin"
                            | "cqmax"
                    ) =>
                {
                    return false
                }
                Token::Function(name)
                    if matches!(
                        name.to_ascii_lowercase().as_str(),
                        "var"
                            | "attr"
                            | "anchor"
                            | "anchor-size"
                            | "sibling-index"
                            | "sibling-count"
                    ) || name.starts_with("--") =>
                {
                    return false
                }
                Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock => {
                    let result: Result<_, lightningcss_parser::ParseError<'_, ()>> =
                        input.parse_nested_block(|inner| Ok(check(inner)));
                    if !matches!(result, Ok(true)) {
                        return false;
                    }
                }
                _ => {}
            }
        }
        true
    }
    check(&mut Parser::new(&mut ParserInput::new(raw)))
}

pub(crate) fn compute(syntax: &SyntaxString, raw: &str) -> Option<String> {
    if *syntax == SyntaxString::Universal {
        return Some(raw.to_string());
    }
    let mut input = lightningcss_parser::ParserInput::new(raw.trim());
    let value = lightningcss_parser::Parser::new(&mut input)
        .parse_entirely(|p| syntax.parse_value(p))
        .ok()?;
    serialize(&value)
}

pub(crate) fn serialize(value: &ParsedComponent) -> Option<String> {
    use ParsedComponent as P;
    match value {
        P::Length(l) => Some(format!(
            "{}px",
            mapper::css_length_px(l).or_else(|| l.to_px())?
        )),
        P::LengthPercentage(l) if mapper::lp_leaf_px(l).is_some() => {
            Some(format!("{}px", mapper::lp_leaf_px(l)?))
        }
        P::Color(
            lightningcss::values::color::CssColor::CurrentColor
            | lightningcss::values::color::CssColor::System(_),
        ) => value.to_css_string(Default::default()).ok(),
        P::Color(c) => {
            let [r, g, b, a] = mapper::srgb(c)?;
            Some(format!(
                "rgba({} {} {} / {})",
                r * 255.,
                g * 255.,
                b * 255.,
                a
            ))
        }
        P::Repeated {
            components,
            multiplier,
        } => Some(
            components
                .iter()
                .map(serialize)
                .collect::<Option<Vec<_>>>()?
                .join(if *multiplier == Multiplier::Comma {
                    ", "
                } else {
                    " "
                }),
        ),
        _ => value.to_css_string(Default::default()).ok(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PercentageRegistration {
    pub layer: u16,
    pub name: String,
    pub initial: f32,
}

pub(crate) fn percentage(raw: &str) -> Option<f32> {
    let value = raw.trim().strip_suffix('%')?.trim().parse::<f32>().ok()?;
    value.is_finite().then_some(value / 100.)
}

#[derive(Clone, Debug, PartialEq)]
struct CascadeHalf {
    refinement: Option<Rc<StyleRefinement>>,
    font: Option<mapper::FontDecls>,
    dynamic: Option<Rc<Decls>>,
    extras: Extras,
}
impl CascadeHalf {
    fn new(half: Half<'_>, extras: &Extras) -> Self {
        Self {
            refinement: half.refinement.cloned(),
            font: half.font.cloned(),
            dynamic: half.dynamic.map(|d| Rc::new(d.to_vec())),
            extras: extras.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomAnimationContext {
    pub(crate) registrations: Vec<PercentageRegistration>,
    pub(crate) vars: Rc<Vars>,
    pub(crate) important_custom: Vec<String>,
    cascade: Vec<CascadeHalf>,
    base: Rc<StyleRefinement>,
    extras: Extras,
    env: Env,
    font_size: f32,
    parent_font_size: f32,
    font: gpui::Font,
    parent_font: gpui::Font,
}
impl CustomAnimationContext {
    pub(crate) fn new(
        registrations: Vec<PercentageRegistration>,
        states: &crate::ComputedStates,
        matched: &[&crate::RuleEntry],
        inline: Option<&crate::InlineStyle>,
        env: Env,
        parent_font_size: f32,
        parent_font: &gpui::Font,
    ) -> Self {
        let mut cascade = Vec::new();
        for important in [false, true] {
            for rule in crate::cascade(matched, important) {
                if rule.pseudo.is_some() || rule.states != 0 || rule.ancestor.is_some() {
                    continue;
                }
                cascade.push(CascadeHalf::new(
                    rule.half(important),
                    if important {
                        &rule.important_extras
                    } else {
                        &rule.normal_extras
                    },
                ));
            }
            if let Some(inline) = inline {
                if let Some(priority) = &inline.priority {
                    let half = &priority[important as usize];
                    cascade.push(CascadeHalf::new(
                        Half {
                            refinement: half.refinement.as_ref(),
                            font: half.font.as_ref(),
                            dynamic: half.dynamic.as_ref().map(|list| list.as_slice()),
                            outline: half.extras.outline,
                        },
                        &half.extras,
                    ));
                } else if !important {
                    cascade.push(CascadeHalf::new(Half::of_inline(inline), &inline.extras));
                }
            }
        }
        let mut important_custom: Vec<String> = matched
            .iter()
            .filter(|r| r.pseudo.is_none() && r.states == 0 && r.ancestor.is_none())
            .filter_map(|r| r.important_custom.as_ref())
            .flat_map(|list| list.iter().map(|(name, _)| name.clone()))
            .collect();
        if let Some(priority) = inline.and_then(|inline| inline.priority.as_ref()) {
            if let Some(custom) = &priority[1].custom {
                important_custom.extend(custom.iter().map(|(name, _)| name.clone()));
            }
        }
        Self {
            registrations,
            vars: states.vars.clone(),
            important_custom,
            cascade,
            base: states.base.clone(),
            extras: states.extras.clone(),
            env,
            font_size: states.font_size,
            parent_font_size,
            font: states.computed_font.clone(),
            parent_font: parent_font.clone(),
        }
    }

    pub(crate) fn sample(&self, samples: &[(String, f32)]) -> (StyleRefinement, Extras) {
        let declarations: Vec<(String, String)> = samples
            .iter()
            .map(|(name, value)| (name.clone(), format!("{}%", value * 100.)))
            .collect();
        let refs: Vec<_> = declarations.iter().collect();
        let mut quiet = Vec::new();
        let vars = vars::resolve(&self.vars, &refs, &self.env, &mut quiet);
        let mut style = (*self.base).clone();
        let mut extras = self.extras.clone();
        for half in &self.cascade {
            extras.refine(&half.extras);
            Half {
                refinement: half.refinement.as_ref(),
                font: half.font.as_ref(),
                dynamic: half.dynamic.as_ref().map(|d| d.as_slice()),
                outline: half.extras.outline,
            }
            .apply(
                &vars,
                &self.env,
                self.font_size,
                self.parent_font_size,
                &self.font,
                &self.parent_font,
                &mut style,
                &mut extras,
                &mut quiet,
            );
        }
        (style.subtract(&self.base), extras)
    }

    pub(crate) fn keyframe_value(&self, step: &crate::Keyframe, name: &str) -> Option<f32> {
        let raw = step
            .custom
            .as_ref()?
            .iter()
            .rev()
            .find(|(key, _)| key == name)?
            .1
            .as_str();
        let raw = vars::substitute_with(raw, &self.vars, &self.env).ok()?;
        percentage(&raw)
    }
}
