//! HTML text-assistance attributes → gpui's [`TextInputConfiguration`]. A pure parser: attribute
//! strings in, one configuration out, plus values HTML does not define so the caller can advise.
//!
//! An absent attribute keeps gpui's default (the platform's), not the browser's (spellcheck,
//! sentence autocapitalize); an app that wants those writes them. On Windows only the input mode
//! and the type's mode are used, as the touch keyboard's input scopes.
//!
//! `type="search"` / `inputmode="search"` make the confirm key a Search key unless `enterkeyhint`
//! says otherwise. `type="password"` forces all assistance off, overriding explicit attributes.

use gpui::{Autocapitalize, TextInputAction, TextInputConfiguration, TextInputMode};

/// The text-assistance attributes of one field as they arrived: `None` absent, `Some("")` bare.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputAttributes<'a> {
    pub autocorrect: Option<&'a str>,
    pub autocapitalize: Option<&'a str>,
    pub spellcheck: Option<&'a str>,
    pub enterkeyhint: Option<&'a str>,
    pub inputmode: Option<&'a str>,
    pub input_type: Option<&'a str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MappedConfiguration {
    pub config: TextInputConfiguration,
    /// `(attribute, value)` for each value outside HTML's set; the attribute keeps its default.
    pub unsupported: Vec<(&'static str, String)>,
}

pub fn configuration(attributes: InputAttributes<'_>) -> MappedConfiguration {
    let mut config = TextInputConfiguration::default();
    let mut unsupported = Vec::new();
    let fold = |value: &str| value.trim().to_ascii_lowercase();

    if let Some(raw) = attributes.autocorrect {
        match fold(raw).as_str() {
            "on" | "" => config.autocorrect = true,
            "off" => config.autocorrect = false,
            _ => unsupported.push(("autocorrect", raw.to_string())),
        }
    }

    if let Some(raw) = attributes.autocapitalize {
        match fold(raw).as_str() {
            // Unlike the others, the empty string is the default (inherit), not "on".
            "" => {}
            "off" | "none" => config.autocapitalize = Autocapitalize::None,
            "on" | "sentences" => config.autocapitalize = Autocapitalize::Sentences,
            "words" => config.autocapitalize = Autocapitalize::Words,
            "characters" => config.autocapitalize = Autocapitalize::Characters,
            _ => unsupported.push(("autocapitalize", raw.to_string())),
        }
    }

    if let Some(raw) = attributes.spellcheck {
        match fold(raw).as_str() {
            "true" | "" => config.suggestions = true,
            "false" => config.suggestions = false,
            _ => unsupported.push(("spellcheck", raw.to_string())),
        }
    }

    let mut action_from_attribute = false;
    if let Some(raw) = attributes.enterkeyhint {
        let action = match fold(raw).as_str() {
            "enter" => Some(TextInputAction::Enter),
            "done" => Some(TextInputAction::Done),
            "go" => Some(TextInputAction::Go),
            "next" => Some(TextInputAction::Next),
            "previous" => Some(TextInputAction::Previous),
            "search" => Some(TextInputAction::Search),
            "send" => Some(TextInputAction::Send),
            _ => None,
        };
        match action {
            Some(action) => {
                config.input_action = action;
                action_from_attribute = true;
            }
            None => unsupported.push(("enterkeyhint", raw.to_string())),
        }
    }

    let input_type = attributes.input_type.map(fold);
    let inputmode = attributes.inputmode.map(fold);
    let searching =
        input_type.as_deref() == Some("search") || inputmode.as_deref() == Some("search");
    if searching && !action_from_attribute {
        config.input_action = TextInputAction::Search;
    }

    let mode = match inputmode.as_deref() {
        None | Some("") => None,
        Some(value) => {
            let mode = mode_named(value);
            if mode.is_none() {
                unsupported.push((
                    "inputmode",
                    attributes.inputmode.unwrap_or_default().to_string(),
                ));
            }
            mode
        }
    };
    config.input_type = match input_type.as_deref() {
        Some("number") => TextInputMode::Decimal,
        Some("tel") => TextInputMode::Tel,
        Some("search") => TextInputMode::Search,
        Some("email") => TextInputMode::Email,
        Some("url") => TextInputMode::Url,
        Some("password") => TextInputMode::Password,
        _ => TextInputMode::Text,
    };
    config.input_mode = mode.unwrap_or(config.input_type);

    if input_type.as_deref() == Some("password") {
        config.autocorrect = false;
        config.autocapitalize = Autocapitalize::None;
        config.suggestions = false;
    }

    MappedConfiguration {
        config,
        unsupported,
    }
}

/// HTML's `inputmode` keyword, already folded.
pub fn mode_named(value: &str) -> Option<TextInputMode> {
    Some(match value {
        "text" => TextInputMode::Text,
        "none" => TextInputMode::None,
        "decimal" => TextInputMode::Decimal,
        "numeric" => TextInputMode::Numeric,
        "tel" => TextInputMode::Tel,
        "search" => TextInputMode::Search,
        "email" => TextInputMode::Email,
        "url" => TextInputMode::Url,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attrs<'a>() -> InputAttributes<'a> {
        InputAttributes::default()
    }

    #[test]
    fn each_attribute_maps_to_its_field() {
        let mapped = configuration(InputAttributes {
            autocorrect: Some("on"),
            autocapitalize: Some("words"),
            spellcheck: Some("true"),
            enterkeyhint: Some("send"),
            ..attrs()
        });
        assert_eq!(
            mapped.config,
            TextInputConfiguration {
                autocorrect: true,
                autocapitalize: Autocapitalize::Words,
                suggestions: true,
                input_action: TextInputAction::Send,
                ..Default::default()
            }
        );
        assert!(mapped.unsupported.is_empty());
    }

    #[test]
    fn bare_attribute_is_the_on_keyword() {
        let mapped = configuration(InputAttributes {
            autocorrect: Some(""),
            spellcheck: Some(""),
            ..attrs()
        });
        assert!(mapped.config.autocorrect);
        assert!(mapped.config.suggestions);
        assert!(mapped.unsupported.is_empty());
    }

    #[test]
    fn bare_autocapitalize_stays_at_the_default() {
        let mapped = configuration(InputAttributes {
            autocapitalize: Some(""),
            ..attrs()
        });
        assert_eq!(mapped.config.autocapitalize, Autocapitalize::None);
        assert!(mapped.unsupported.is_empty());
    }

    #[test]
    fn off_and_none_both_disable_autocapitalize() {
        for value in ["off", "none", "OFF"] {
            let mapped = configuration(InputAttributes {
                autocapitalize: Some(value),
                ..attrs()
            });
            assert_eq!(
                mapped.config.autocapitalize,
                Autocapitalize::None,
                "{value}"
            );
            assert!(mapped.unsupported.is_empty(), "{value}");
        }
    }

    #[test]
    fn values_are_case_insensitive_and_trimmed() {
        let mapped = configuration(InputAttributes {
            autocorrect: Some(" ON "),
            enterkeyhint: Some("Search"),
            ..attrs()
        });
        assert!(mapped.config.autocorrect);
        assert_eq!(mapped.config.input_action, TextInputAction::Search);
        assert!(mapped.unsupported.is_empty());
    }

    #[test]
    fn a_value_outside_the_set_is_reported_and_ignored() {
        let mapped = configuration(InputAttributes {
            autocorrect: Some("yes"),
            autocapitalize: Some("title"),
            spellcheck: Some("maybe"),
            enterkeyhint: Some("submit"),
            ..attrs()
        });
        assert_eq!(mapped.config, TextInputConfiguration::default());
        assert_eq!(
            mapped.unsupported,
            vec![
                ("autocorrect", "yes".to_string()),
                ("autocapitalize", "title".to_string()),
                ("spellcheck", "maybe".to_string()),
                ("enterkeyhint", "submit".to_string()),
            ]
        );
    }

    #[test]
    fn search_fields_get_a_search_confirm_key() {
        for attributes in [
            InputAttributes {
                input_type: Some("search"),
                ..attrs()
            },
            InputAttributes {
                inputmode: Some("search"),
                ..attrs()
            },
        ] {
            let mapped = configuration(attributes);
            assert_eq!(mapped.config.input_action, TextInputAction::Search);
        }
    }

    #[test]
    fn enterkeyhint_wins_over_the_type_derived_action() {
        let mapped = configuration(InputAttributes {
            input_type: Some("search"),
            enterkeyhint: Some("go"),
            ..attrs()
        });
        assert_eq!(mapped.config.input_action, TextInputAction::Go);
    }

    #[test]
    fn a_password_field_refuses_assistance_it_was_told_to_use() {
        let mapped = configuration(InputAttributes {
            input_type: Some("password"),
            autocorrect: Some("on"),
            autocapitalize: Some("characters"),
            spellcheck: Some("true"),
            enterkeyhint: Some("done"),
            ..attrs()
        });
        assert_eq!(
            mapped.config,
            TextInputConfiguration {
                autocorrect: false,
                autocapitalize: Autocapitalize::None,
                suggestions: false,
                input_action: TextInputAction::Done,
                input_mode: TextInputMode::Password,
                input_type: TextInputMode::Password,
                multiline: false,
            }
        );
        assert!(mapped.unsupported.is_empty());
    }

    #[test]
    fn inputmode_picks_the_keyboard_and_the_type_fills_in() {
        let mode = |input_type: Option<&'static str>, inputmode: Option<&'static str>| {
            configuration(InputAttributes {
                input_type,
                inputmode,
                ..attrs()
            })
            .config
            .input_mode
        };
        assert_eq!(
            mode(Some("email"), Some(" Numeric ")),
            TextInputMode::Numeric
        );
        assert_eq!(mode(Some("number"), None), TextInputMode::Decimal);
        assert_eq!(mode(Some("tel"), Some("")), TextInputMode::Tel);
        assert_eq!(mode(Some("url"), Some("text")), TextInputMode::Text);
        assert_eq!(
            mode(Some("password"), Some("numeric")),
            TextInputMode::Numeric
        );
        assert_eq!(mode(Some("password"), Some("none")), TextInputMode::None);
        let password = configuration(InputAttributes {
            input_type: Some("password"),
            inputmode: Some("numeric"),
            ..attrs()
        });
        assert_eq!(password.config.input_type, TextInputMode::Password);
        assert_eq!(mode(None, None), TextInputMode::Text);

        let unknown = configuration(InputAttributes {
            input_type: Some("email"),
            inputmode: Some("latin"),
            ..attrs()
        });
        assert_eq!(unknown.config.input_mode, TextInputMode::Email);
        assert_eq!(
            unknown.unsupported,
            vec![("inputmode", "latin".to_string())]
        );
    }

    #[test]
    fn an_ordinary_type_leaves_the_mapping_alone() {
        let mapped = configuration(InputAttributes {
            input_type: Some("email"),
            inputmode: Some("numeric"),
            spellcheck: Some("true"),
            ..attrs()
        });
        assert!(mapped.config.suggestions);
        assert_eq!(mapped.config.input_action, TextInputAction::Unspecified);
        assert!(mapped.unsupported.is_empty());
    }
}
