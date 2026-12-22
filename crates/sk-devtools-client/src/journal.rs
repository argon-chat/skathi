use crate::MAX_LOGS;
use sk_devtools_proto::reply::LogEntry;
use std::{
    collections::VecDeque,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(serde::Serialize, serde::Deserialize)]
struct Line {
    run: u64,
    entry: LogEntry,
}

/// The preserved log of a dev build, in a file beside it: the inspector F12 opens ends with its app,
/// and the one of the next run reads it here.
pub struct Journal {
    path: PathBuf,
    file: File,
    run: u64,
    lines: usize,
}

fn read(path: &Path) -> VecDeque<Line> {
    let mut lines = VecDeque::new();
    for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
        if let Ok(line) = serde_json::from_str(line) {
            lines.push_back(line);
            if lines.len() > MAX_LOGS {
                lines.pop_front();
            }
        }
    }
    lines
}

fn text<'a>(lines: impl IntoIterator<Item = &'a Line>) -> String {
    let mut out = String::new();
    for line in lines {
        if let Ok(json) = serde_json::to_string(line) {
            out.push_str(&json);
            out.push('\n')
        }
    }
    out
}

impl Journal {
    fn file(slot: &Path) -> PathBuf {
        slot.join("console.jsonl")
    }
    /// The journal of the build in `slot` for the app process `run`, and what earlier runs left in it.
    /// `None` for an app without a dev build.
    pub fn open(slot: &Path, run: u64) -> Option<(Self, Vec<LogEntry>)> {
        if !slot.join("manifest.json").exists() {
            return None;
        }
        let path = Self::file(slot);
        let mut lines = read(&path);
        lines.retain(|line| line.run != run);
        std::fs::write(&path, text(&lines)).ok()?;
        let file = File::options().append(true).open(&path).ok()?;
        let journal = Self {
            path,
            file,
            run,
            lines: lines.len(),
        };
        Some((journal, lines.into_iter().map(|l| l.entry).collect()))
    }
    pub fn append<'a>(&mut self, entries: impl IntoIterator<Item = &'a LogEntry>) {
        let lines: Vec<_> = entries
            .into_iter()
            .map(|entry| Line {
                run: self.run,
                entry: entry.clone(),
            })
            .collect();
        self.lines += lines.len();
        let _ = self.file.write_all(text(&lines).as_bytes());
        if self.lines > 2 * MAX_LOGS {
            let kept = read(&self.path);
            self.lines = kept.len();
            if std::fs::write(&self.path, text(&kept)).is_ok()
                && let Ok(file) = File::options().append(true).open(&self.path)
            {
                self.file = file
            }
        }
    }
    pub fn remove(slot: &Path) {
        let _ = std::fs::remove_file(Self::file(slot));
    }
}
