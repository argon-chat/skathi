//! Tells the host that a build was published. An idle window draws no frame that could look for one
//! (src/idle.rs), so a thread of its own waits for the system to report the files, and wakes the host.
//!
//! It asks for nothing of whoever builds: a host started by hand on a folder that something else
//! writes gets its edits too. Where the folder cannot be watched, the thread looks every [`LOOK`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

const LOOK: Duration = Duration::from_millis(500);

static PUBLISHED: AtomicBool = AtomicBool::new(false);

/// Tells a published file from the one before it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    modified: SystemTime,
    len: u64,
    /// File times move in steps of milliseconds on Linux; a file renamed over another is never the same one.
    #[cfg(unix)]
    inode: u64,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    let file = std::fs::metadata(path).ok()?;
    Some(Stamp {
        modified: file.modified().ok()?,
        len: file.len(),
        #[cfg(unix)]
        inode: std::os::unix::fs::MetadataExt::ino(&file),
    })
}

/// Whether a build may have been published since the last call.
pub fn take() -> bool {
    PUBLISHED.swap(false, Ordering::AcqRel)
}

/// Makes the next [`take`] true, for a build that could not be applied yet.
pub fn put_back() {
    PUBLISHED.store(true, Ordering::Release);
}

/// Watches `files` of the folder `dir` for the life of the process.
pub fn start(dir: PathBuf, files: &'static [&'static str]) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        // Here, not on the thread: a build published before the thread runs has moved them.
        let seen = stamps(&dir, files);
        let spawned = std::thread::Builder::new()
            .name("sk-dev-watch".into())
            .spawn(move || {
                run(&dir, files, seen, || {
                    put_back();
                    sk_runtime::frames::wake();
                    true
                })
            });
        if let Err(e) = spawned {
            eprintln!("[dev] cannot watch for new builds: {e} — an idle window applies an edit at its next frame");
        }
    });
}

fn stamps(dir: &Path, files: &[&str]) -> Vec<Option<Stamp>> {
    files.iter().map(|file| stamp(&dir.join(file))).collect()
}

/// Calls `published` when one of the files changed, until it returns false.
fn run(
    dir: &Path,
    files: &[&str],
    mut seen: Vec<Option<Stamp>>,
    mut published: impl FnMut() -> bool,
) {
    let mut look = || {
        let now = stamps(dir, files);
        if now == seen {
            return true;
        }
        seen = now;
        published()
    };
    let mut watch = Watch::new();
    loop {
        let armed = watch.arm(dir);
        // What was published while nothing watched.
        if !look() {
            return;
        }
        while armed && watch.wait(dir) {
            if !look() {
                return;
            }
        }
        std::thread::sleep(LOOK);
    }
}

#[cfg(feature = "fs")]
struct Watch(
    Option<(
        notify::RecommendedWatcher,
        std::sync::mpsc::Receiver<notify::Result<notify::Event>>,
    )>,
);

#[cfg(feature = "fs")]
impl Watch {
    fn new() -> Self {
        let (send, receive) = std::sync::mpsc::channel();
        Watch(
            notify::recommended_watcher(send)
                .ok()
                .map(|watcher| (watcher, receive)),
        )
    }

    fn arm(&mut self, dir: &Path) -> bool {
        use notify::{RecursiveMode, Watcher};
        let Some((watcher, _)) = &mut self.0 else {
            return false;
        };
        let _ = watcher.unwatch(dir);
        watcher.watch(dir, RecursiveMode::NonRecursive).is_ok()
    }

    /// Blocks until something in `dir` changed; false when the watch ended, as with a deleted `dir`.
    fn wait(&self, dir: &Path) -> bool {
        use notify::event::{EventKind, ModifyKind};
        let Some((_, events)) = &self.0 else {
            return false;
        };
        let Ok(Ok(event)) = events.recv() else {
            return false;
        };
        let ended = matches!(
            event.kind,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        ) && event.paths.iter().any(|path| path == dir);
        !ended && dir.is_dir()
    }
}

#[cfg(not(feature = "fs"))]
struct Watch;

#[cfg(not(feature = "fs"))]
impl Watch {
    fn new() -> Self {
        Watch
    }
    fn arm(&mut self, _dir: &Path) -> bool {
        false
    }
    fn wait(&self, _dir: &Path) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const FILE: &str = "changes.json";

    /// As the builder does it: a new file renamed over the old one.
    fn publish(dir: &Path, text: &str) {
        let tmp = dir.join("changes.json.tmp");
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(tmp, dir.join(FILE)).unwrap();
    }

    #[test]
    fn a_published_build_is_told_also_after_its_folder_was_deleted() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("dist");
        std::fs::create_dir(&dir).unwrap();
        publish(&dir, "1");
        let (send, told) = mpsc::channel();
        let (at, seen) = (dir.clone(), stamps(&dir, &[FILE]));
        let thread = std::thread::spawn(move || run(&at, &[FILE], seen, || send.send(()).is_ok()));
        let wait = || told.recv_timeout(Duration::from_secs(20)).unwrap();

        publish(&dir, "2");
        wait();
        std::fs::remove_dir_all(&dir).unwrap();
        wait();
        std::fs::create_dir(&dir).unwrap();
        publish(&dir, "3");
        wait();
        publish(&dir, "4");
        wait();

        drop(told);
        publish(&dir, "5");
        thread.join().unwrap();
    }
}
