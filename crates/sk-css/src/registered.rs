//! Registered custom properties and typed interpolation.

use crate::{mapper, vars, Decls, Env, Extras, Half, Vars};
use gpui::{Refineable, StyleRefinement};
use lightningcss::{
    traits::ToCss,
    values::syntax::{Multiplier, ParsedComponent, SyntaxString},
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
pub(crate) enum Value {
    Scalar(f32, &'static str),
    Integer(i32),
    LengthPercentage(f32, f32),
    Color([f32; 4]),
    Transform(Box<gpui::TransformSpec>),
    List(Vec<Value>, &'static str),
    Discrete(String),
}

impl Value {
    pub fn parse(vars: &Vars, name: &str, raw: &str) -> Option<Self> {
        let Some(reg) = vars.registration(name) else {
            return Some(Self::Discrete(raw.to_owned()));
        };
        let mut input = lightningcss_parser::ParserInput::new(raw.trim());
        let component = lightningcss_parser::Parser::new(&mut input)
            .parse_entirely(|p| reg.syntax.parse_value(p))
            .ok()?;
        Self::component(&component).or_else(|| Some(Self::Discrete(raw.to_owned())))
    }

    fn component(value: &ParsedComponent) -> Option<Self> {
        use ParsedComponent as P;
        let transform = |list: &lightningcss::properties::transform::TransformList| {
            let mut style = StyleRefinement::default();
            let mut dropped = Vec::new();
            mapper::apply_transform(list, &mut style, &mut dropped);
            if !dropped.is_empty() {
                return None;
            }
            style.vn_transform.map(|t| Self::Transform(Box::new(t)))
        };
        Some(match value {
            P::Number(n) => Self::Scalar(*n, ""),
            P::Integer(n) => Self::Integer(*n),
            P::Length(l) => Self::Scalar(mapper::css_length_px(l).or_else(|| l.to_px())?, "px"),
            P::Percentage(p) => Self::Scalar(p.0 * 100., "%"),
            P::LengthPercentage(l) => {
                let (fraction, px) = mapper::lp_linear(l)?;
                Self::LengthPercentage(fraction * 100., px)
            }
            P::Time(time) => Self::Scalar(time.to_ms(), "ms"),
            P::Angle(angle) => Self::Scalar(angle.to_degrees(), "deg"),
            P::Color(color) => Self::Color(mapper::srgb(color)?),
            P::TransformFunction(f) => {
                transform(&lightningcss::properties::transform::TransformList(vec![
                    f.clone()
                ]))?
            }
            P::TransformList(list) => transform(list)?,
            P::Repeated {
                components,
                multiplier,
            } => Self::List(
                components
                    .iter()
                    .map(Self::component)
                    .collect::<Option<_>>()?,
                if *multiplier == Multiplier::Comma {
                    ", "
                } else {
                    " "
                },
            ),
            _ => return None,
        })
    }

    pub fn mix(&self, to: &Self, t: f32) -> Self {
        self.interpolate(to, t)
            .unwrap_or_else(|| if t < 0.5 { self } else { to }.clone())
    }

    pub fn interpolate(&self, to: &Self, t: f32) -> Option<Self> {
        use Value::*;
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        Some(match (self, to) {
            (Scalar(a, u), Scalar(b, v)) if u == v => Scalar(lerp(*a, *b), u),
            (Integer(a), Integer(b)) => Integer((lerp(*a as f32, *b as f32) + 0.5).floor() as i32),
            (LengthPercentage(a, x), LengthPercentage(b, y)) => {
                LengthPercentage(lerp(*a, *b), lerp(*x, *y))
            }
            (Color(a), Color(b)) => {
                let alpha = lerp(a[3], b[3]);
                let channel = |i: usize| {
                    if alpha <= 0. {
                        0.
                    } else {
                        lerp(a[i] * a[3], b[i] * b[3]) / alpha
                    }
                };
                Color([channel(0), channel(1), channel(2), alpha.clamp(0., 1.)])
            }
            (Transform(a), Transform(b)) => Transform(Box::new(a.interpolate(**b, t))),
            (List(a, u), List(b, v)) if u == v && a.len() == b.len() => List(
                a.iter()
                    .zip(b)
                    .map(|(x, y)| x.interpolate(y, t))
                    .collect::<Option<_>>()?,
                u,
            ),
            _ => return None,
        })
    }

    pub fn css(&self) -> String {
        match self {
            Self::Scalar(n, u) => format!("{n}{u}"),
            Self::Integer(n) => n.to_string(),
            Self::LengthPercentage(p, x) if *x == 0. => format!("{p}%"),
            Self::LengthPercentage(p, x) if *p == 0. => format!("{x}px"),
            Self::LengthPercentage(p, x) => format!(
                "calc({p}% {} {}px)",
                if *x < 0. { "-" } else { "+" },
                x.abs()
            ),
            Self::Color([r, g, b, a]) => {
                format!("rgba({} {} {} / {a})", r * 255., g * 255., b * 255.)
            }
            Self::Transform(t) if t.is_identity() => "matrix(1, 0, 0, 1, 0, 0)".into(),
            Self::Transform(t) => mapper::transform_css(**t),
            Self::List(parts, sep) => parts.iter().map(Self::css).collect::<Vec<_>>().join(sep),
            Self::Discrete(s) => s.clone(),
        }
    }
}

#[cfg(test)]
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

#[derive(Clone)]
pub struct CustomAnimationContext {
    functions: Rc<crate::functions::Table>,
    parent_vars: Rc<Vars>,
    chain: crate::container::Chain,
    pub(crate) registrations: Vec<String>,
    pub(crate) vars: Rc<Vars>,
    pub(crate) important_custom: Vec<String>,
    dependent: Vec<(String, String)>,
    cascade: Vec<CascadeHalf>,
    base: Rc<StyleRefinement>,
    extras: Extras,
    env: Env,
    font_size: f32,
    line: crate::LineBasis,
    parent_font_size: f32,
    parent_line: crate::LineBasis,
    font: gpui::Font,
    parent_font: gpui::Font,
}
#[cfg(test)]
thread_local! {pub(crate) static BUILDS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};}

impl std::fmt::Debug for CustomAnimationContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomAnimationContext")
            .field("registrations", &self.registrations)
            .finish_non_exhaustive()
    }
}

impl PartialEq for CustomAnimationContext {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl CustomAnimationContext {
    pub(crate) fn new(
        functions: Rc<crate::functions::Table>,
        parent_vars: Rc<Vars>,
        registrations: Vec<String>,
        dependent: &[Option<&(String, String)>],
        states: &crate::ComputedStates,
        matched: &[&crate::RuleEntry],
        inline: Option<&crate::InlineStyle>,
        env: Env,
        parent_font_size: f32,
        parent_line: crate::LineBasis,
        parent_font: &gpui::Font,
    ) -> Self {
        #[cfg(test)]
        BUILDS.set(BUILDS.get() + 1);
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
                            extras: &half.extras,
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
            functions,
            parent_vars,
            registrations,
            chain: crate::container::current_chain(),
            vars: states.vars.clone(),
            dependent: dependent.iter().flatten().copied().cloned().collect(),
            important_custom,
            cascade,
            base: states.base.clone(),
            extras: states.extras.clone(),
            env,
            font_size: states.font_size,
            line: states.line_basis,
            parent_font_size,
            parent_line,
            font: states.computed_font.clone(),
            parent_font: parent_font.clone(),
        }
    }

    pub(crate) fn inheritable(&self, name: &str) -> bool {
        self.vars.registration(name).is_some_and(|r| r.inherits)
    }

    pub(crate) fn sample(
        &self,
        samples: &[(String, String)],
    ) -> (StyleRefinement, Extras, Rc<Vars>) {
        let _functions = crate::functions::Scope::enter(&self.functions, Some(&self.parent_vars));
        let refs: Vec<_> = self.dependent.iter().chain(samples).collect();
        let mut quiet = Vec::new();
        let vars = vars::resolve_from(
            &self.vars,
            &refs,
            &self.env,
            &mut quiet,
            &self.vars,
            samples,
            &mut Vec::new(),
        );
        let _line = mapper::LineScope::enter(self.parent_line, self.parent_font_size);
        let mut style = (*self.base).clone();
        let mut extras = self.extras.clone();
        for half in &self.cascade {
            extras.refine(&half.extras);
            Half {
                refinement: half.refinement.as_ref(),
                font: half.font.as_ref(),
                dynamic: half.dynamic.as_ref().map(|d| d.as_slice()),
                extras: &half.extras,
            }
            .apply(
                &vars,
                &self.env,
                self.font_size,
                self.parent_font_size,
                &self.font,
                &self.parent_font,
                self.line,
                &mut style,
                &mut extras,
                &mut quiet,
            );
        }
        (style.subtract(&self.base), extras, vars)
    }

    pub(crate) fn keyframe_value(&self, step: &crate::Keyframe, name: &str) -> Option<Value> {
        let raw = step
            .custom
            .as_ref()?
            .iter()
            .rev()
            .find(|(key, _)| key == name)?
            .1
            .as_str();
        let _functions = crate::functions::Scope::enter(&self.functions, Some(&self.parent_vars));
        let raw = vars::substitute_with(raw, &self.vars, &self.env).ok()?;
        let raw = if raw.trim().eq_ignore_ascii_case("initial") {
            self.vars.registration(name)?.initial.as_deref()?
        } else {
            &raw
        };
        let _line = mapper::LineScope::enter(self.line, self.font_size);
        crate::container::with_chain(&self.chain, || {
            mapper::with_own_font_size(self.font_size, || {
                mapper::with_font_face(&self.font, || {
                    mapper::with_font_basis(self.font_size, || Value::parse(&self.vars, name, raw))
                })
            })
        })
    }
}
