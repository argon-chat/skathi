//! Custom properties read by native code.

use crate::{mapper, Env, Vars};
use lightningcss::{traits::Parse as _, values::length::Length};

/// What the computed value of a custom property says.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Color(gpui::Hsla),
    /// CSS pixels.
    Length(f32),
    Number(f32),
    Text(String),
}

impl Token {
    /// `name` on an element whose font size is `font_size`; `None` when nothing sets it.
    pub fn read(vars: &Vars, name: &str, font_size: f32, env: &Env) -> Option<Self> {
        let raw = vars.get(name)?;
        let text = vars.resolve_value(raw, env)?;
        let text = text.trim();
        let numeric = text.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c));
        if let Some(number) = numeric.then(|| text.parse().ok()).flatten() {
            return Some(Token::Number(number));
        }
        let _scheme = mapper::ColorSchemeScope::enter(crate::used_dark(vars, env));
        if let Some([r, g, b, a]) = mapper::parse_color(text) {
            return Some(Token::Color(gpui::Rgba { r, g, b, a }.into()));
        }
        let length = Length::parse_string(text)
            .ok()
            .and_then(|l| mapper::with_font_basis(font_size, || mapper::css_length_px(&l)));
        Some(match length {
            Some(px) => Token::Length(px),
            None => Token::Text(text.to_owned()),
        })
    }

    pub fn color(&self) -> Option<gpui::Hsla> {
        match self {
            Token::Color(color) => Some(*color),
            _ => None,
        }
    }

    /// CSS pixels. A bare number counts as them.
    pub fn length(&self) -> Option<f32> {
        match self {
            Token::Length(value) | Token::Number(value) => Some(*value),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tests::box_node, Engine};

    #[test]
    fn a_token_is_a_colour_a_length_a_number_or_text() {
        let css = ".box { color-scheme: dark; --a: light-dark(red, #00f); --b: calc(2em + 4px); \
                   --c: 1.5; --d: solid thin; --e: var(--a); --f: 3 }";
        let states = Engine::compile(css).compute(box_node(), None, &Env::default());
        let read = |name| Token::read(&states.vars, name, 10., &Env::default());
        let blue = Token::Color(
            gpui::Rgba {
                r: 0.,
                g: 0.,
                b: 1.,
                a: 1.,
            }
            .into(),
        );
        assert_eq!(read("--a"), Some(blue.clone()));
        assert_eq!(read("--e"), Some(blue));
        assert_eq!(read("--b"), Some(Token::Length(24.)));
        assert_eq!(read("--c"), Some(Token::Number(1.5)));
        assert_eq!(read("--d"), Some(Token::Text("solid thin".into())));
        assert_eq!(read("--none"), None);
    }
}
