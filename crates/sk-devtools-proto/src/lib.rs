//! Skathi DevTools protocol shared by the host and inspector.

pub mod allocations;
pub mod effects;
pub mod indexeddb;
pub mod memory;
pub mod network;
pub mod reply;
pub mod request;
pub mod trace;
pub use request::{Command, Request, COMMANDS};

use serde::{Deserialize, Serialize};
use serde_json::ser::{CharEscape, CompactFormatter, Formatter};
use std::io::{self, Write};

pub const PROTO: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply<T> {
    Error { ok: bool, error: String },
    Success { ok: bool, data: T },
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
