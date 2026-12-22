//! vue-native fork: CSS generic font families and the language they are chosen for. The platform
//! text system names the family: a generic one is asked for under [`GenericFamily::name`], in
//! [`Font::language`](crate::Font::language).

#[cfg(feature = "schemars")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

/// A CSS generic family the platform resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GenericFamily {
    /// `sans-serif`.
    SansSerif,
    /// `serif`.
    Serif,
    /// `monospace`.
    Monospace,
    /// `system-ui`, the font of the platform's own interface.
    SystemUi,
}

impl GenericFamily {
    /// The name a [`Font`](crate::Font) asks for this family by.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SansSerif => ".SansSerif",
            Self::Serif => ".Serif",
            Self::Monospace => ".Monospace",
            Self::SystemUi => ".SystemUIFont",
        }
    }

    /// The generic family [`Self::name`] is the name of.
    pub fn named(name: &str) -> Option<Self> {
        if !name.starts_with('.') {
            return None;
        }
        [
            Self::SansSerif,
            Self::Serif,
            Self::Monospace,
            Self::SystemUi,
        ]
        .into_iter()
        .find(|family| family.name() == name)
    }
}

/// The language of a text as far as its fonts depend on it: the language, script and region of a
/// BCP 47 tag. The default is an unknown one, for which the platform goes by the user's.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(JsonSchema))]
pub struct FontLanguage {
    language: [u8; 3],
    script: [u8; 4],
    region: [u8; 3],
}

/// The languages that write the same ideographs differently, so a font is made for one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(missing_docs)]
pub enum CjkLanguage {
    Japanese,
    Korean,
    SimplifiedChinese,
    TraditionalChinese,
}

impl CjkLanguage {
    /// A character every font made for the language has.
    pub const fn sample(self) -> char {
        match self {
            Self::Japanese => '\u{3042}',
            Self::Korean => '\u{D55C}',
            Self::SimplifiedChinese => '\u{8FD9}',
            Self::TraditionalChinese => '\u{9019}',
        }
    }
}

impl FontLanguage {
    /// The language of a BCP 47 tag; unknown for one that names none.
    pub fn parse(tag: &str) -> Self {
        fn copy<const N: usize>(part: &str, case: fn(&u8) -> u8) -> [u8; N] {
            let mut out = [0; N];
            for (to, from) in out.iter_mut().zip(part.as_bytes()) {
                *to = case(from);
            }
            out
        }
        let mut out = Self::default();
        let mut parts = tag.trim().split(['-', '_']);
        let alphabetic = |part: &str| part.bytes().all(|b| b.is_ascii_alphabetic());
        match parts.next() {
            Some(first) if matches!(first.len(), 2 | 3) && alphabetic(first) => {
                out.language = copy(first, u8::to_ascii_lowercase);
            }
            _ => return out,
        }
        for (i, part) in parts.enumerate() {
            match part.len() {
                // An extended language subtag (`zh-yue`) is the language itself.
                3 if i == 0 && alphabetic(part) => {
                    out.language = copy(part, u8::to_ascii_lowercase);
                }
                4 if alphabetic(part) && out.script == [0; 4] => {
                    out.script = copy(part, u8::to_ascii_lowercase);
                    out.script[0].make_ascii_uppercase();
                }
                2 if alphabetic(part) => out.region = copy(part, u8::to_ascii_uppercase),
                3 if part.bytes().all(|b| b.is_ascii_digit()) => out.region = copy(part, |b| *b),
                1 => break,
                _ => {}
            }
        }
        if out.language == *b"und" && out.script == [0; 4] {
            return Self::default();
        }
        out
    }

    /// Whether no language is known.
    pub fn is_unknown(&self) -> bool {
        *self == Self::default()
    }

    /// Which of the languages sharing ideographs this is, if one.
    pub fn cjk(&self) -> Option<CjkLanguage> {
        let chinese = || {
            let traditional = match &self.script {
                b"Hant" => true,
                b"Hans" => false,
                _ => {
                    matches!(&self.region, b"TW\0" | b"HK\0" | b"MO\0")
                        || (self.region == [0; 3] && self.language == *b"yue")
                }
            };
            if traditional {
                CjkLanguage::TraditionalChinese
            } else {
                CjkLanguage::SimplifiedChinese
            }
        };
        match (&self.language, &self.script) {
            (_, b"Latn" | b"Cyrl") => None,
            (_, b"Hans" | b"Hant") => Some(chinese()),
            (_, b"Jpan") => Some(CjkLanguage::Japanese),
            (_, b"Kore") => Some(CjkLanguage::Korean),
            (b"ja\0", _) => Some(CjkLanguage::Japanese),
            (b"ko\0", _) => Some(CjkLanguage::Korean),
            (b"zh\0" | b"cmn" | b"yue" | b"nan" | b"hak" | b"wuu" | b"gan" | b"hsn", _) => {
                Some(chinese())
            }
            _ => None,
        }
    }

    /// The language whose fonts draw `character` in text of this one, for a `user` of that one:
    /// theirs for an ideograph, when this language writes none and theirs does.
    pub fn drawing(self, character: char, user: Self) -> Self {
        let ideographic = matches!(character,
            '\u{2E80}'..='\u{303F}'
            | '\u{3400}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF00}'..='\u{FFEF}'
            | '\u{20000}'..='\u{3FFFF}');
        if ideographic && self.cjk().is_none() && user.cjk().is_some() {
            user
        } else {
            self
        }
    }

    /// The tag platforms know the language by; a Chinese one is `zh` with its script. Empty when
    /// the language is unknown.
    pub fn tag(&self) -> String {
        let text = |bytes: &[u8]| {
            bytes
                .iter()
                .take_while(|&&b| b != 0)
                .map(|&b| b as char)
                .collect::<String>()
        };
        let (mut tag, script) = match self.cjk() {
            Some(CjkLanguage::SimplifiedChinese) => ("zh".to_owned(), "Hans".to_owned()),
            Some(CjkLanguage::TraditionalChinese) => ("zh".to_owned(), "Hant".to_owned()),
            _ => (text(&self.language), text(&self.script)),
        };
        for part in [script, text(&self.region)] {
            if !part.is_empty() {
                tag.push('-');
                tag.push_str(&part);
            }
        }
        tag
    }
}

impl fmt::Debug for FontLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FontLanguage({:?})", self.tag())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_names_the_script_its_ideographs_are_written_in() {
        use CjkLanguage::*;
        for (tag, cjk, known_as) in [
            ("ja", Some(Japanese), "ja"),
            ("ja-JP", Some(Japanese), "ja-JP"),
            ("ko_KR", Some(Korean), "ko-KR"),
            ("zh", Some(SimplifiedChinese), "zh-Hans"),
            ("ZH-tw", Some(TraditionalChinese), "zh-Hant-TW"),
            ("zh-Hans-HK", Some(SimplifiedChinese), "zh-Hans-HK"),
            ("zh-yue", Some(TraditionalChinese), "zh-Hant"),
            ("cmn-Hant", Some(TraditionalChinese), "zh-Hant"),
            ("ja-Latn", None, "ja-Latn"),
            ("sr-cyrl-RS-x-ja", None, "sr-Cyrl-RS"),
            ("es-419", None, "es-419"),
            ("hy", None, "hy"),
        ] {
            let language = FontLanguage::parse(tag);
            assert_eq!(language.cjk(), cjk, "{tag}");
            assert_eq!(language.tag(), known_as, "{tag}");
        }
        for tag in ["", " ", "x-private", "und", "english"] {
            assert!(FontLanguage::parse(tag).is_unknown(), "{tag}");
        }
    }

    #[test]
    fn ideographs_in_a_language_without_them_are_drawn_in_the_users() {
        let language = FontLanguage::parse;
        for (text, user, latin, han) in [
            ("en", "zh-CN", "en", "zh-CN"),
            ("", "ja", "", "ja"),
            ("ja", "zh-CN", "ja", "ja"),
            ("en", "de", "en", "en"),
            ("en", "", "en", "en"),
        ] {
            for (character, drawn) in [('a', latin), ('\u{76F4}', han), ('\u{3002}', han)] {
                assert_eq!(
                    language(text).drawing(character, language(user)),
                    language(drawn),
                    "{character} of {text:?} for {user:?}"
                );
            }
        }
    }

    #[test]
    fn only_generic_families_are_named_as_such() {
        for family in [
            GenericFamily::SansSerif,
            GenericFamily::Serif,
            GenericFamily::Monospace,
            GenericFamily::SystemUi,
        ] {
            assert_eq!(GenericFamily::named(family.name()), Some(family));
        }
        assert_eq!(GenericFamily::named("serif"), None);
        assert_eq!(GenericFamily::named(".ZedSans"), None);
    }
}
