//! The report's text. It is read by packages/cli/cli/symbolicate.ts.

use std::fmt::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use super::platform::{self, Registers, Sink};
use super::{redact, State, FRAMES};

const MAX_MESSAGE: usize = 2048;
const MAX_JS_STACK: usize = 16 * 1024;
const MAX_MODULES: usize = 32;

pub enum Cause<'a> {
    Panic {
        message: &'a str,
        location: Option<(&'a str, u32, u32)>,
    },
    /// One line: the fault's name, code and address.
    Fault(&'a str),
}

/// A module on the stack: where it is loaded, its file name and the id its symbols go by.
#[derive(Clone, Copy)]
pub struct Module {
    pub base: usize,
    name: [u8; 80],
    name_len: usize,
    id: [u8; 41],
    id_len: usize,
}

impl Module {
    pub fn new(base: usize) -> Module {
        Module {
            base,
            name: [0; 80],
            name_len: 0,
            id: [0; 41],
            id_len: 0,
        }
    }

    pub fn push_name(&mut self, c: char) {
        let mut utf8 = [0; 4];
        let c = if c.is_control() { '?' } else { c };
        let bytes = c.encode_utf8(&mut utf8).as_bytes();
        if self.name_len + bytes.len() <= self.name.len() {
            self.name[self.name_len..self.name_len + bytes.len()].copy_from_slice(bytes);
            self.name_len += bytes.len();
        }
    }

    /// The id symbol files go by: 16 bytes and an age. The first three fields of a GUID are stored
    /// little-endian, and an ELF build id is read as one.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn set_guid(&mut self, mut guid: [u8; 16], age: u32) {
        guid[..4].reverse();
        guid[4..6].reverse();
        guid[6..8].reverse();
        self.set_uuid(guid, age);
    }

    pub fn set_uuid(&mut self, uuid: [u8; 16], age: u32) {
        let mut out = Text {
            to: &mut self.id,
            len: 0,
        };
        for byte in uuid {
            let _ = write!(out, "{byte:02X}");
        }
        let _ = write!(out, "{age:X}");
        self.id_len = out.len;
    }

    pub fn name(&self) -> &str {
        std::str::from_utf8(&self.name[..self.name_len]).unwrap_or("?")
    }

    fn id(&self) -> &str {
        std::str::from_utf8(&self.id[..self.id_len]).unwrap_or("")
    }
}

/// Text cut off at the end of its buffer.
pub struct Text<'a> {
    pub to: &'a mut [u8],
    pub len: usize,
}

impl Write for Text<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut take = s.len().min(self.to.len() - self.len);
        while !s.is_char_boundary(take) {
            take -= 1;
        }
        self.to[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

/// Written in pieces, so a report that is cut short still has what came before.
struct Out {
    sink: Sink,
    buffer: [u8; 512],
    len: usize,
}

impl Out {
    fn new(sink: Sink) -> Out {
        Out {
            sink,
            buffer: [0; 512],
            len: 0,
        }
    }

    fn flush(&mut self) {
        self.sink.write(&self.buffer[..self.len]);
        self.len = 0;
    }
}

impl Write for Out {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for piece in s.as_bytes().chunks(self.buffer.len()) {
            if self.len + piece.len() > self.buffer.len() {
                self.flush();
            }
            self.buffer[self.len..self.len + piece.len()].copy_from_slice(piece);
            self.len += piece.len();
        }
        Ok(())
    }
}

fn clip(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Opens the first free slot, else the oldest.
fn open(state: &State) -> Option<(usize, Sink)> {
    for folder in &state.folders {
        platform::make_folder(folder);
    }
    for (i, (path, _)) in state.slots.iter().enumerate() {
        if let Some(sink) = Sink::create_new(path) {
            return Some((i, sink));
        }
    }
    let oldest = (0..state.slots.len()).min_by_key(|&i| platform::modified(&state.slots[i].0))?;
    Some((oldest, Sink::replace(&state.slots[oldest].0)?))
}

pub fn write(
    state: &State,
    cause: &Cause<'_>,
    registers: &Registers,
    (thread, thread_name): (u64, &str),
) -> Option<usize> {
    let (slot, sink) = open(state)?;
    let mut out = Out::new(sink);
    let _ = write!(out, "{}", state.header);
    let _ = writeln!(out, "Time: {}", utc(SystemTime::now()));
    let _ = writeln!(out, "Uptime: {} s", state.started.elapsed().as_secs());
    let _ = write!(out, "Thread: {thread}");
    if !thread_name.is_empty() {
        let _ = write!(out, " {thread_name}");
    }
    let _ = out.write_str("\n");
    match cause {
        Cause::Panic { message, location } => {
            let _ = out.write_str("Panic: ");
            redact::write(clip(message, MAX_MESSAGE), &state.homes, &mut |s| {
                // A blank line ends a section, so the message's own lines are indented.
                for (i, line) in s.split('\n').enumerate() {
                    let _ = out.write_str(if i > 0 { "\n  " } else { "" });
                    let _ = out.write_str(line);
                }
            });
            let _ = out.write_str("\n");
            if let Some((file, line, column)) = location {
                let _ = writeln!(out, "At: {}:{line}:{column}", redact::source(file));
            }
        }
        Cause::Fault(line) => {
            let _ = writeln!(out, "Fault: {line}");
        }
    }
    let _ = out.write_str("\nNative stack:\n");
    out.flush();

    let mut modules = [const { None::<Module> }; MAX_MODULES];
    let mut frame = 0;
    platform::walk(registers, FRAMES, &mut |pc, certain| {
        let known = platform::module_at(pc);
        let _ = write!(out, "  {frame} ");
        match &known {
            Some(module) => {
                let _ = write!(out, "{}+0x{:x}", module.name(), pc - module.base);
            }
            None => {
                let _ = out.write_str("(generated code)");
            }
        }
        let _ = out.write_str(if certain { "\n" } else { " ?\n" });
        out.flush();
        frame += 1;
        if let Some(module) = known {
            let free = modules
                .iter_mut()
                .find(|m| m.as_ref().is_none_or(|m| m.base == module.base));
            if let Some(free) = free {
                *free = Some(module);
            }
        }
    });
    if frame == 0 {
        let _ = out.write_str("  (not available)\n");
    }
    let _ = out.write_str("\nModules:\n");
    for module in modules.iter().flatten() {
        let _ = writeln!(out, "  {} {}", module.name(), module.id());
    }
    out.flush();
    platform::to_stderr("[crash] report: ");
    platform::to_stderr(&state.slots[slot].1);
    platform::to_stderr("\n");
    Some(slot)
}

pub fn append_javascript(state: &State, slot: usize, stack: &str, script_start: u32) {
    let stack = stack.trim();
    if stack.is_empty() {
        return;
    }
    let Some(sink) = Sink::append(&state.slots[slot].0) else {
        return;
    };
    let mut out = Out::new(sink);
    let _ = out.write_str("\nJavaScript stack:\n");
    if script_start > 0 {
        let _ = writeln!(out, "  (the app's script starts after line {script_start})");
    }
    for line in clip(stack, MAX_JS_STACK).lines() {
        let _ = out.write_str("  ");
        redact::write(line, &state.homes, &mut |s| {
            let _ = out.write_str(s);
        });
        let _ = out.write_str("\n");
    }
    out.flush();
}

struct Civil(i64, i64, i64);

fn civil(days: i64) -> Civil {
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    Civil(
        yoe + era * 400 + i64::from(m <= 2),
        m,
        doy - (153 * mp + 2) / 5 + 1,
    )
}

/// `2026-12-22 14:03:11 UTC`; formatting it allocates nothing.
pub fn utc(t: SystemTime) -> impl fmt::Display {
    struct Utc(i64);
    impl fmt::Display for Utc {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let Civil(y, m, d) = civil(self.0.div_euclid(86_400));
            let rem = self.0.rem_euclid(86_400);
            write!(
                f,
                "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
                rem / 3600,
                rem % 3600 / 60,
                rem % 60
            )
        }
    }
    Utc(t
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64))
}
