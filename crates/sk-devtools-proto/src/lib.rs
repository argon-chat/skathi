//! Skathi DevTools protocol shared by the host and inspector.

pub mod allocations;
pub mod components;
pub mod console;
pub mod debug;
pub mod effects;
pub mod har;
pub mod heap;
pub mod indexeddb;
pub mod issues;
pub mod memory;
pub mod network;
pub mod recording;
pub mod reply;
pub mod request;
pub mod trace;
pub use request::{Command, Request, COMMANDS};

use serde::{Deserialize, Serialize};
use serde_json::ser::{CharEscape, CompactFormatter, Formatter};
use std::io::{self, Write};

pub const PROTO: u32 = 2;
/// A host without JavaScriptCore advertises this instead of the JS-only features.
pub const MINI_AOT: &str = "mini-aot";
pub const MINI_NO_HEAP: &str = "Mini AOT does not support JavaScript heap snapshots. Use Memory overview for live heap statistics.";
pub const MINI_NO_EVAL: &str =
    "Mini AOT does not support JavaScript evaluation or autocomplete. Console logs are available.";
pub const MINI_NO_ISOLATES: &str = "Mini AOT does not support isolates.";
pub const MINI_NO_WS: &str =
    "Mini AOT cannot record WebSocket messages. Run sk dev to inspect them.";

/// A host that can be debugged also lists [`debug::FEATURE`].
pub const FEATURES: &[&str] = &[
    "ids",
    "sub",
    "tree-diff",
    "pick",
    "style-set",
    "style-toggle",
    "complete",
    "$0",
    "sources",
    "components",
    "issues",
    "dom-edit",
    "force-state",
    "emulate",
    "rendering",
    "clear-data",
    "stack",
    "net-conditions",
    "net-frames",
    "net-har",
    "heap",
];

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply<T> {
    Error {
        ok: bool,
        error: String,
        /// The command exists but this app or build cannot serve it: an expected state, not a failure.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unavailable: bool,
        /// The app is stopped at this pause of its debugger.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        paused: Option<u64>,
        /// The command itself led to the pause. It goes on after it, and a `debug` event of the type
        /// `finished` has its result.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pending: bool,
    },
    Success {
        ok: bool,
        data: T,
    },
}

// The original wire uses Display for doubles and long escapes for BS and FF.
struct Wire;
impl Formatter for Wire {
    fn write_f64<W: Write + ?Sized>(&mut self, w: &mut W, n: f64) -> io::Result<()> {
        if n == 0.0 {
            w.write_all(b"0")
        } else {
            write!(w, "{n}")
        }
    }
    fn write_f32<W: Write + ?Sized>(&mut self, w: &mut W, n: f32) -> io::Result<()> {
        self.write_f64(w, n.into())
    }
    fn write_char_escape<W: Write + ?Sized>(&mut self, w: &mut W, c: CharEscape) -> io::Result<()> {
        match c {
            CharEscape::Backspace => w.write_all(br"\u0008"),
            CharEscape::FormFeed => w.write_all(br"\u000c"),
            _ => CompactFormatter.write_char_escape(w, c),
        }
    }
}

pub fn to_wire(value: &impl Serialize) -> String {
    let mut bytes = Vec::new();
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut bytes, Wire,
        ))
        .expect("serializable devtools message");
    String::from_utf8(bytes).expect("JSON is UTF-8")
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Placement {
    pub parent: u32,
    pub index: usize,
    pub node: reply::Tree,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum TreeEvent {
    Tree {
        seq: u64,
        root: Option<reply::Tree>,
    },
    #[serde(rename = "tree-diff")]
    Diff {
        seq: u64,
        added: Vec<Placement>,
        removed: Vec<u32>,
        moved: Vec<Placement>,
        changed: Vec<reply::Tree>,
    },
    Restyled {
        seq: u64,
    },
}
