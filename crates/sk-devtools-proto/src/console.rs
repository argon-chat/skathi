//! What the console shows beyond text: `console.table` data and stack frames.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<TableRow>,
    /// Rows the data had; more than `rows` when the host cut it.
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub index: String,
    /// One per column; absent where the row has no such key.
    pub cells: Vec<Option<Cell>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    /// `string`, `number`, `boolean`, `null`, `undefined`, `bigint`, `symbol`, `function` or `object`.
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    /// Absent for native code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub column: u32,
    /// Where a source map puts the frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Place>,
    /// Runtime or engine code, not the app's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internal: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// An absolute path.
    pub file: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stack {
    pub frames: Vec<Frame>,
}

fn location(s: &str) -> Option<(&str, u32, u32)> {
    let (rest, column) = s.rsplit_once(':')?;
    let (url, line) = rest.rsplit_once(':')?;
    let named = url.contains("://") || url.contains(['/', '\\']);
    Some((url, line.parse().ok()?, column.parse().ok()?)).filter(|_| named)
}

impl Frame {
    /// One line of an `Error.stack`: `fn@url:line:column` as JavaScriptCore writes it, or V8's
    /// `at fn (url:line:column)`.
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        let (function, place) = if let Some(rest) = line.strip_prefix("at ") {
            match rest.strip_suffix(')').and_then(|r| r.rsplit_once(" (")) {
                Some((function, place)) => (function, place),
                None => ("", rest),
            }
        } else {
            match line.split_once('@') {
                Some((function, place)) if !function.contains("://") => (function, place),
                _ => ("", line),
            }
        };
        let function = (!function.is_empty()).then(|| function.to_owned());
        // The engine's own JS functions have an empty place.
        let builtin = place.is_empty()
            && function
                .as_ref()
                .is_some_and(|f| !f.contains(char::is_whitespace));
        if place == "[native code]" || builtin {
            return Some(Self {
                function,
                internal: true,
                ..Self::default()
            });
        }
        let (url, line, column) = location(place)?;
        Some(Self {
            function,
            url: Some(url.to_owned()),
            line,
            column,
            ..Self::default()
        })
    }
}

/// Splits a message from the stack frames that end it.
pub fn split_stack(text: &str) -> (&str, Vec<Frame>) {
    let mut end = text.trim_end().len();
    let mut frames = Vec::new();
    while end > 0 {
        let start = text[..end].rfind('\n').map_or(0, |i| i + 1);
        // A whole message that reads like a frame is a message.
        let Some(frame) = Frame::parse(&text[start..end]).filter(|_| start > 0) else {
            break;
        };
        frames.push(frame);
        end = start - 1;
    }
    frames.reverse();
    if frames.is_empty() {
        (text, frames)
    } else {
        (&text[..end], frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_of_both_engines_and_scoped_packages() {
        let place = |line| {
            let f = Frame::parse(line).unwrap();
            (f.function, f.url, f.line, f.column)
        };
        let app = Some("sk://dev/3/src/App.vue".to_owned());
        assert_eq!(
            place("save@sk://dev/3/src/App.vue:12:7"),
            (Some("save".into()), app.clone(), 12, 7)
        );
        assert_eq!(
            place("    at save (sk://dev/3/src/App.vue:12:7)"),
            (Some("save".into()), app, 12, 7)
        );
        assert_eq!(
            place("sk://dev/3/@vueuse/core:1:2").1.as_deref(),
            Some("sk://dev/3/@vueuse/core")
        );
        assert!(Frame::parse("forEach@[native code]").unwrap().internal);
        assert!(Frame::parse("reduce@").unwrap().internal);
        assert!(Frame::parse("write to me@").is_none());
        assert!(Frame::parse("Mail bob@example.com:25:1").is_none());
    }

    #[test]
    fn a_stack_is_split_from_its_message() {
        let text = "Error: no\nmore\nsave@sk://a.js:1:2\n@sk://a.js:3:4\n";
        let (message, frames) = split_stack(text);
        assert_eq!(message, "Error: no\nmore");
        assert_eq!(frames.iter().map(|f| f.line).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(split_stack("x@http://host/a:1:2").1.len(), 0);
    }
}
