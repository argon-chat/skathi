//! One `session-<id>.json` per run, written `running` on the app's first use of `skathi:diagnostics`
//! and `exited` at a clean close, beside a `session-<id>.lock` the run holds locked until its process
//! ends. A run reads the files whose lock it can take: their runs are over, and one still `running`
//! ended some other way.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Session {
    pub id: String,
    pub started: u64,
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Previous {
    pub session: Session,
    pub exited: bool,
    pub ended: Option<u64>,
}

pub(super) struct Sessions {
    file: Option<PathBuf>,
    _lock: Option<fs::File>,
    ended: Option<u64>,
    pub current: Session,
    pub previous: Option<Previous>,
}

impl Sessions {
    /// Collects the runs that are over and starts this run's; `dir` `None` keeps it in memory.
    pub fn begin(dir: Option<&Path>, now_ms: u64) -> Sessions {
        let id = uuid::Uuid::new_v4().to_string();
        let previous = dir.and_then(collect);
        // Locked before the JSON exists, so no other launch ever reads this run as over.
        let lock = dir.and_then(|d| {
            let _ = fs::create_dir_all(d);
            let path = d.join(format!("session-{id}.lock"));
            let file = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path);
            match file.map(|f| f.try_lock().map(|()| f)) {
                Ok(Ok(f)) => Some(f),
                Ok(Err(e)) => {
                    eprintln!("[diagnostics] {} could not be locked: {e}", path.display());
                    None
                }
                Err(e) => {
                    eprintln!("[diagnostics] {} could not be created: {e}", path.display());
                    None
                }
            }
        });
        let sessions = Sessions {
            file: dir.map(|d| d.join(format!("session-{id}.json"))),
            _lock: lock,
            ended: None,
            current: Session {
                id,
                started: now_ms,
                data: Value::Null,
            },
            previous,
        };
        sessions.save();
        sessions
    }

    pub fn update(&mut self, data: Value) {
        self.current.data = data;
        self.save();
    }

    pub fn end(&mut self, now_ms: u64) {
        self.ended.get_or_insert(now_ms);
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let text = json!({
            "id": self.current.id,
            "started": self.current.started,
            "status": if self.ended.is_some() { "exited" } else { "running" },
            "ended": self.ended,
            "data": self.current.data,
        })
        .to_string();
        if let Err(e) = write_atomic(file, text.as_bytes()) {
            eprintln!(
                "[diagnostics] the session could not be written to {}: {e}",
                file.display()
            );
        }
    }
}

/// Removes the files of every run that is over and returns the latest abnormal one, else the latest.
fn collect(dir: &Path) -> Option<Previous> {
    let mut over = Vec::new();
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix("session-"))
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        let json = entry.path();
        let lock = dir.join(format!("session-{id}.lock"));
        let Ok(handle) = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock)
        else {
            continue;
        };
        if handle.try_lock().is_err() {
            continue;
        }
        // Read under the lock: whoever removes the files removes the JSON before letting go of it.
        let read = fs::read(&json).ok().and_then(|bytes| previous(&bytes));
        if json.exists() {
            let _ = fs::remove_file(&json);
            drop(handle);
            let _ = fs::remove_file(&lock);
        }
        over.extend(read);
    }
    over.into_iter()
        .max_by_key(|p| (!p.exited, p.session.started))
}

fn previous(bytes: &[u8]) -> Option<Previous> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let exited = v["status"] == "exited";
    Some(Previous {
        session: Session {
            id: v["id"].as_str()?.to_string(),
            started: v["started"].as_u64()?,
            data: v["data"].clone(),
        },
        exited,
        ended: exited.then(|| v["ended"].as_u64()).flatten(),
    })
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    let result = written.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_still_open_is_never_read_as_over_and_one_that_is_over_is_read_once() {
        let dir =
            std::env::temp_dir().join(format!("sk-session-{}", uuid::Uuid::new_v4().simple()));
        let a = Sessions::begin(Some(&dir), 1_000);
        let mut b = Sessions::begin(Some(&dir), 2_000);
        assert!(a.previous.is_none());
        assert!(b.previous.is_none());

        let a_id = a.current.id.clone();
        drop(a);
        let c = Sessions::begin(Some(&dir), 3_000);
        let previous = c.previous.clone().unwrap();
        assert_eq!(previous.session.id, a_id);
        assert!(!previous.exited);
        assert_eq!(previous.ended, None);

        b.update(json!({ "errors": 2 }));
        b.end(4_000);
        let b_id = b.current.id.clone();
        drop(b);
        let d = Sessions::begin(Some(&dir), 5_000);
        let previous = d.previous.clone().unwrap();
        assert_eq!(previous.session.id, b_id);
        assert!(previous.exited);
        assert_eq!(previous.ended, Some(4_000));
        assert_eq!(previous.session.data, json!({ "errors": 2 }));
        drop((c, d));
        let _ = fs::remove_dir_all(dir);
    }
}
