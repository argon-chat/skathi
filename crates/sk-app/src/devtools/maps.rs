//! Source maps of a dev build: where the code the app runs was written.
//!
//! The builder keeps one map per version of a module and names it in the module's last line, so the
//! code of an old version finds its own. Nothing is read before something asks for a position.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

const DIRECTIVE: &str = "\n//# sourceMappingURL=";
const MODULE: &str = "sk://dev/";

/// The map each loaded module names, by the module's URL.
static LOADED: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

pub(crate) fn loaded(url: &str, code: &str) {
    if let Some((_, name)) = code.rsplit_once(DIRECTIVE) {
        let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
        loaded
            .get_or_insert_default()
            .insert(url.to_owned(), name.trim_end().to_owned());
    }
}

pub(super) fn name_of(url: &str) -> Option<String> {
    let loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    loaded.as_ref()?.get(url).cloned()
}

/// The module id in `sk://dev/<generation>/<id>`, the URL the dev loader gives a module.
pub(super) fn module_of(url: &str) -> Option<&str> {
    let (generation, id) = url.strip_prefix(MODULE)?.split_once('/')?;
    let plain = generation.bytes().all(|b| b.is_ascii_digit()) && !id.contains(['\\', ':']);
    plain.then_some(id)
}

/// Script of the runtime, not of the app.
pub(super) fn internal(url: &str) -> bool {
    module_of(url).is_none() && url.starts_with("sk://") && url != "sk://app.prod.js"
}

pub(super) struct Source {
    /// An absolute path.
    pub file: String,
    /// What the file said when this version was built.
    pub text: Option<String>,
    compared: Cell<Option<(SystemTime, bool)>>,
}

impl Source {
    /// Whether the file says something else by now.
    pub fn outdated(&self) -> bool {
        let Some(text) = &self.text else {
            return false;
        };
        let Some(modified) = modified(self.file.as_ref()) else {
            return true;
        };
        match self.compared.get() {
            Some((at, outdated)) if at == modified => outdated,
            _ => {
                let outdated = std::fs::read_to_string(&self.file).is_ok_and(|now| now != *text);
                self.compared.set(Some((modified, outdated)));
                outdated
            }
        }
    }
}

pub(super) fn modified(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// `[column, source, line, column]`, all zero-based; the columns count UTF-16 units.
type Segment = [u32; 4];

/// A place in one of the sources, zero-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Origin {
    pub source: u32,
    pub line: u32,
    pub column: u32,
}

impl From<Segment> for Origin {
    fn from([_, source, line, column]: Segment) -> Self {
        Self {
            source,
            line,
            column,
        }
    }
}

pub(super) struct Map {
    pub sources: Vec<Source>,
    /// By generated line.
    pub lines: Vec<Vec<Segment>>,
}

#[derive(serde::Deserialize)]
struct Raw {
    sources: Vec<Option<String>>,
    #[serde(default, rename = "sourcesContent")]
    texts: Vec<Option<String>>,
    mappings: String,
}

fn decode(mappings: &str) -> Option<Vec<Vec<Segment>>> {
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
    pub fn path(name: &str) -> Option<std::path::PathBuf> {
        let plain = name.ends_with(".map") && !name.contains(['/', '\\', ':']);
        plain.then(|| crate::slot::path("modules").join(name))
    }
    pub fn read(name: &str) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(Self::path(name)?).ok()?)
    }
    pub fn parse(text: &str) -> Option<Self> {
        let raw: Raw = serde_json::from_str(text).ok()?;
        let mut texts = raw.texts.into_iter();
        Some(Self {
            sources: raw
                .sources
                .into_iter()
                .map(|file| Source {
                    file: file.unwrap_or_default(),
                    text: texts.next().flatten(),
                    compared: Cell::new(None),
                })
                .collect(),
            lines: decode(&raw.mappings)?,
        })
    }
    pub fn segments(&self, line: u32) -> &[Segment] {
        self.lines.get(line as usize).map_or(&[], Vec::as_slice)
    }
    /// The origin of the token at or before a place in the line, zero-based.
    pub fn before(&self, line: u32, column: u32) -> Option<Origin> {
        let segments = self.segments(line);
        let after = segments.partition_point(|s| s[0] <= column);
        Some((*segments.get(after.checked_sub(1)?)?).into())
    }
    pub fn source(&self, at: Origin) -> Option<&Source> {
        let source = self.sources.get(at.source as usize)?;
        std::path::Path::new(&source.file)
            .is_absolute()
            .then_some(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_maps_through_the_segment_before_it() {
        // Generated 2:1 -> 1:1, 2:5 -> 3:3, 3:1 -> 2:1.
        let map = Map::parse(r#"{"sources":["a.ts"],"mappings":";AAAA,IAEE;AADF"}"#).unwrap();
        let at = |line, column| map.before(line, column).map(|at| (at.line, at.column));
        assert_eq!(at(0, 0), None);
        assert_eq!(at(1, 2), Some((0, 0)));
        assert_eq!(at(1, 39), Some((2, 2)));
        assert_eq!(at(2, 0), Some((1, 0)));
        assert!(decode("A?").is_none());
    }

    #[test]
    fn only_dev_modules_have_a_map() {
        assert_eq!(module_of("sk://dev/12/src/App.vue"), Some("src/App.vue"));
        assert_eq!(module_of("sk://vendor.js"), None);
        assert_eq!(module_of("sk://dev/1/C:/x"), None);
        assert!(Map::path("../secret.map").is_none());
        assert!(Map::path("a.js.12.map").is_some());
    }
}
