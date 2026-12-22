//! Stack frames of a dev build mapped to the files they were written in.

use sk_devtools_proto::console::{Frame, Place, Stack};
use std::collections::HashMap;

/// `[column, source, line, column]` per segment, by generated line, all zero-based.
struct Map {
    sources: Vec<String>,
    lines: Vec<Vec<[u32; 4]>>,
}

#[derive(serde::Deserialize)]
struct Raw {
    sources: Vec<Option<String>>,
    mappings: String,
}

fn decode(mappings: &str) -> Option<Vec<Vec<[u32; 4]>>> {
    let (mut source, mut line, mut column) = (0i64, 0i64, 0i64);
    let mut out = Vec::new();
    for text in mappings.split(';') {
        let mut at = 0i64;
        let mut segments = Vec::new();
        for segment in text.split(',').filter(|s| !s.is_empty()) {
            let (mut fields, mut value, mut shift) = (Vec::with_capacity(5), 0i64, 0);
            for c in segment.bytes() {
                let digit = match c {
                    b'A'..=b'Z' => c - b'A',
                    b'a'..=b'z' => c - b'a' + 26,
                    b'0'..=b'9' => c - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return None,
                };
                value |= i64::from(digit & 31) << shift;
                shift += 5;
                if digit & 32 == 0 {
                    fields.push(if value & 1 == 1 {
                        -(value >> 1)
                    } else {
                        value >> 1
                    });
                    (value, shift) = (0, 0);
                } else if shift > 40 {
                    return None;
                }
            }
            at += fields.first()?;
            if let [_, s, l, c, ..] = fields[..] {
                source += s;
                line += l;
                column += c;
                segments.push([
                    at.try_into().ok()?,
                    source.try_into().ok()?,
                    line.try_into().ok()?,
                    column.try_into().ok()?,
                ]);
            }
        }
        out.push(segments);
    }
    Some(out)
}

impl Map {
    fn read(id: &str) -> Option<Self> {
        let path = crate::slot::path("modules").join(format!("{}.js.map", id.replace('/', "__")));
        Self::parse(&std::fs::read_to_string(path).ok()?)
    }
    fn parse(text: &str) -> Option<Self> {
        let raw: Raw = serde_json::from_str(text).ok()?;
        Some(Self {
            sources: raw
                .sources
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect(),
            lines: decode(&raw.mappings)?,
        })
    }
    /// `line` and `column` are one-based, as a stack has them.
    fn place(&self, line: u32, column: u32) -> Option<Place> {
        let segments = self.lines.get(line.checked_sub(1)? as usize)?;
        let column = column.saturating_sub(1);
        let after = segments.partition_point(|s| s[0] <= column);
        let [_, source, line, column] = *segments.get(after.saturating_sub(1))?;
        Some(Place {
            file: self.sources.get(source as usize)?.clone(),
            line: line + 1,
            column: column + 1,
        })
        .filter(|p| std::path::Path::new(&p.file).is_absolute())
    }
}

/// The module id in `sk://dev/<generation>/<id>`, the URL the dev loader gives a module.
pub(super) fn module_of(url: &str) -> Option<&str> {
    let (generation, id) = url.strip_prefix("sk://dev/")?.split_once('/')?;
    let plain = generation.bytes().all(|b| b.is_ascii_digit()) && !id.contains(['\\', ':']);
    plain.then_some(id)
}

/// Script of the runtime, not of the app.
pub(super) fn internal(url: &str) -> bool {
    module_of(url).is_none() && url.starts_with("sk://") && url != "sk://app.prod.js"
}

pub(super) fn command(args: &super::request::Stack) -> Result<Stack, String> {
    let text = args.text.as_deref().ok_or("stack needs a `text`")?;
    let mut maps: HashMap<String, Option<Map>> = HashMap::new();
    let frames = text.lines().take(200).filter_map(|line| {
        let mut frame = Frame::parse(line)?;
        let url = frame.url.clone().unwrap_or_default();
        match module_of(&url) {
            Some(id) => {
                let map = maps
                    .entry(id.to_owned())
                    .or_insert_with_key(|id| Map::read(id));
                frame.original = map.as_ref().and_then(|m| m.place(frame.line, frame.column));
            }
            None => frame.internal |= internal(&url),
        }
        Some(frame)
    });
    Ok(Stack {
        frames: frames.collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_maps_through_the_segment_before_it() {
        let file = if cfg!(windows) {
            "C:/app/a.ts"
        } else {
            "/app/a.ts"
        };
        // Generated 2:1 -> 1:1, 2:5 -> 3:3, 3:1 -> 2:1.
        let text = format!(r#"{{"sources":["{file}"],"mappings":";AAAA,IAEE;AADF"}}"#);
        let map = Map::parse(&text).unwrap();
        let at = |line, column| map.place(line, column).map(|p| (p.line, p.column));
        assert_eq!(at(1, 1), None);
        assert_eq!(at(2, 3), Some((1, 1)));
        assert_eq!(at(2, 40), Some((3, 3)));
        assert_eq!(at(3, 1), Some((2, 1)));
        assert!(decode("A?").is_none());
    }

    #[test]
    fn only_dev_modules_have_a_map() {
        assert_eq!(module_of("sk://dev/12/src/App.vue"), Some("src/App.vue"));
        assert_eq!(module_of("sk://vendor.js"), None);
        assert_eq!(module_of("sk://dev/1/C:/x"), None);
    }
}
