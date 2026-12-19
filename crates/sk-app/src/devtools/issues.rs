//! The Issues panel's findings: what `sk dev` found in the sources (with file and line) joined
//! with what the host reported while running (with the elements it was seen on).

use sk_devtools_proto::issues::{Issue, Issues};
use sk_runtime::issues::Kind;

const DOCS: &str = "https://skathi.land/sk-check/";

#[derive(serde::Deserialize)]
struct Written {
    diagnostics: Vec<Diagnostic>,
}

#[derive(serde::Deserialize)]
struct Diagnostic {
    code: String,
    severity: String,
    message: String,
    #[serde(default)]
    help: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    column: Option<u32>,
}

fn written() -> Vec<Diagnostic> {
    std::fs::read_to_string(crate::slot::path("diagnostics.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Written>(&text).ok())
        .map(|w| w.diagnostics)
        .unwrap_or_default()
}

/// The first sentence, without a `[tag]` prefix.
fn title(message: &str) -> String {
    let text = message.trim();
    let text = match text.strip_prefix('[') {
        Some(rest) => rest.split_once("] ").map_or(text, |(_, after)| after),
        None => text,
    };
    let end = [". ", "; ", " — "]
        .iter()
        .filter_map(|sep| text.find(sep))
        .min()
        .unwrap_or(text.len());
    text[..end].trim_end_matches('.').to_owned()
}

fn css_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c == '-' || c.is_ascii_digit())
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '-')
}

/// The first backticked name that reads as a CSS property, else a trailing `: name`.
fn property(message: &str) -> Option<String> {
    message
        .split('`')
        .skip(1)
        .step_by(2)
        .find(|s| css_name(s))
        .or_else(|| {
            message
                .rsplit_once(": ")
                .map(|(_, s)| s.trim())
                .filter(|s| css_name(s))
        })
        .map(str::to_owned)
}

fn kind_of_code(code: &str) -> &'static str {
    if code.starts_with("SK4") {
        "css"
    } else if code.starts_with("SK5") {
        "framework"
    } else {
        "compat"
    }
}

fn same(a: &str, b: &str) -> bool {
    let strip = |s: &str| {
        s.trim()
            .trim_start_matches("[skathi compat] ")
            .trim_end_matches('.')
            .to_owned()
    };
    strip(a) == strip(b)
}

pub(super) fn snapshot() -> Issues {
    let mut issues: Vec<Issue> = written()
        .into_iter()
        .map(|d| Issue {
            id: format!(
                "{}:{}:{}:{}",
                d.code,
                d.file.as_deref().unwrap_or(""),
                d.line.unwrap_or(0),
                d.column.unwrap_or(0)
            ),
            kind: kind_of_code(&d.code).into(),
            severity: if d.severity == "error" {
                "error"
            } else {
                "warning"
            }
            .into(),
            title: title(&d.message),
            property: property(&d.message),
            docs: Some(format!("{DOCS}{}/", d.code.to_ascii_lowercase())),
            message: d.message,
            code: Some(d.code),
            help: d.help,
            file: d.file,
            line: d.line,
            column: d.column,
            nodes: Vec::new(),
        })
        .collect();
    for found in sk_runtime::issues::snapshot() {
        let nodes: Vec<u32> = found
            .nodes
            .iter()
            .copied()
            .filter(|&id| sk_tree::devtools::position(id).is_some())
            .collect();
        if found.unattached == 0 && nodes.is_empty() {
            continue;
        }
        let found_property = (found.kind == Kind::Css)
            .then(|| property(&found.message))
            .flatten();
        let known = issues.iter_mut().find(|i| {
            same(&i.message, &found.message)
                || (i.kind == "css" && found_property.is_some() && i.property == found_property)
        });
        if let Some(known) = known {
            for id in nodes {
                if !known.nodes.contains(&id) {
                    known.nodes.push(id);
                }
            }
            continue;
        }
        let kind = match found.kind {
            Kind::Css => "css",
            Kind::Compat => "compat",
            Kind::Deprecation => "deprecation",
        };
        issues.push(Issue {
            id: format!("host:{}", found.key),
            kind: kind.into(),
            severity: "warning".into(),
            title: title(&found.message),
            property: found_property,
            message: found.message,
            code: None,
            help: None,
            file: None,
            line: None,
            column: None,
            nodes,
            docs: None,
        });
    }
    Issues {
        revision: revision(),
        issues,
    }
}

thread_local! {
    static STAMP: std::cell::Cell<(Option<std::time::Instant>, u64)> =
        const { std::cell::Cell::new((None, 0)) };
}

/// Moves with every new finding or node, and when `sk dev` rewrites its findings (checked at
/// most twice a second).
pub(super) fn revision() -> u64 {
    let now = std::time::Instant::now();
    let (checked, mut stamp) = STAMP.with(std::cell::Cell::get);
    if checked.is_none_or(|t| now.duration_since(t).as_millis() >= 500) {
        stamp = std::fs::metadata(crate::slot::path("diagnostics.json"))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        STAMP.with(|s| s.set((Some(now), stamp)));
    }
    sk_runtime::issues::revision().wrapping_add(stamp << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_drop_the_tag_and_keep_the_first_sentence() {
        assert_eq!(
            title("[css] `float` is not supported. Use flex or grid."),
            "`float` is not supported"
        );
        assert_eq!(property("`float: left` uses `float`"), Some("float".into()));
    }
}
