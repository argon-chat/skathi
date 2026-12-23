//! Stack frames of a dev build mapped to the files they were written in.

use super::maps::{self, Map};
use sk_devtools_proto::console::{Frame, Place, Stack};
use std::collections::HashMap;

/// `line` and `column` are one-based, as a stack has them.
fn place(map: &Map, line: u32, column: u32) -> Option<Place> {
    let at = map.before(line.checked_sub(1)?, column.saturating_sub(1))?;
    Some(Place {
        file: map.source(at)?.file.clone(),
        line: at.line + 1,
        column: at.column + 1,
    })
}

pub(super) fn command(args: &super::request::Stack) -> Result<Stack, String> {
    let text = args.text.as_deref().ok_or("stack needs a `text`")?;
    let mut read: HashMap<String, Option<Map>> = HashMap::new();
    let frames = text.lines().take(200).filter_map(|line| {
        let mut frame = Frame::parse(line)?;
        let url = frame.url.clone().unwrap_or_default();
        if maps::module_of(&url).is_none() {
            frame.internal |= maps::internal(&url);
        } else if let Some(name) = maps::name_of(&url) {
            let map = read
                .entry(name)
                .or_insert_with_key(|name| Map::read(&Map::path(name)?))
                .as_ref();
            frame.original = map.and_then(|m| place(m, frame.line, frame.column));
        }
        Some(frame)
    });
    Ok(Stack {
        frames: frames.collect(),
    })
}
