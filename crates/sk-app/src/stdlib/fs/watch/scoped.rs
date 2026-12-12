use std::collections::BTreeMap;
use std::time::SystemTime;

use cap_primitives::fs::{self as cap, FollowSymlinks};

use super::*;
use crate::stdlib::fs::access::held_path;
use crate::stdlib::fs::confined::Entry;

/// What a change shows on: the kind, size, times and identity of an entry.
#[derive(Clone, PartialEq)]
struct Seen {
    kind: ops::Kind,
    size: u64,
    modified: Option<SystemTime>,
    /// The file's own number and, where the system has one, its status change time: a rewrite
    /// that keeps the size and puts the modification time back still changes one of them.
    marks: [i64; 3],
}

type Snapshot = BTreeMap<PathBuf, Seen>;

struct Subscription {
    watch: Weak<Watch>,
    previous: Snapshot,
    due: Instant,
}

/// The longest wait between two looks at a large tree.
const SLOWEST: Duration = Duration::from_secs(2);

fn seen(m: &cap::Metadata) -> Seen {
    let kind = if m.is_symlink() {
        ops::Kind::Symlink
    } else if m.is_dir() {
        ops::Kind::Directory
    } else if m.is_file() {
        ops::Kind::File
    } else {
        ops::Kind::Other
    };
    #[cfg(unix)]
    let marks = {
        use cap::MetadataExt;
        [m.ino() as i64, m.ctime(), m.ctime_nsec()]
    };
    #[cfg(windows)]
    let marks = {
        use cap::{_WindowsByHandle, MetadataExt};
        [
            m.file_index().unwrap_or(0) as i64,
            m.creation_time() as i64,
            0,
        ]
    };
    Seen {
        kind,
        size: m.len(),
        modified: m.modified().ok().map(|t| t.into_std()),
        marks,
    }
}

// Native watchers open the watched folder again by its path, which a link swapped in for an
// ancestor at that moment would lead elsewhere; isolate events are read from checked handles.
fn snapshot(watch: &Watch, check: &Check) -> Result<Option<Snapshot>, Failure> {
    let io = ops::io_err(check, Access::Read, &watch.shown);
    let root = match Entry::at(&watch.dir).and_then(|e| e.dir()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other.map_err(&io)?,
    };
    if ops::identity(&root).map_err(&io)? != watch.identity {
        return Ok(None);
    }
    let mut entries = Snapshot::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(rel) = pending.pop() {
        let path = watch.dir.join(&rel);
        let dir = if rel.as_os_str().is_empty() {
            root.try_clone().map_err(&io)?
        } else {
            match cap::open_dir_nofollow(&root, &rel) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                other => other.map_err(&io)?,
            }
        };
        let names = if let Some(name) = &watch.name {
            vec![name.clone()]
        } else {
            check.opened(&dir, &path, Access::Read)?;
            cap::read_base_dir(&dir)
                .map_err(&io)?
                .take(MOST_QUEUED + 1)
                .map(|r| r.map(|e| e.file_name()))
                .collect::<std::io::Result<Vec<_>>>()
                .map_err(&io)?
        };
        let too_large = || {
            Failure::new("QuotaExceededError", "ENOSPC", "fs.watch: the folder holds more entries than an isolate's watch follows; watch a smaller folder").at(&watch.shown)
        };
        if names.len() > MOST_QUEUED {
            return Err(too_large());
        }
        for name in names {
            let child = path.join(&name);
            let resolved = Resolved {
                existing: child.components().count(),
                path: child.clone(),
            };
            if watch.temporary(&child) || check.allow(&child, &resolved, Access::Read).is_err() {
                continue;
            }
            let meta = match cap::stat(&dir, Path::new(&name), FollowSymlinks::No) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                other => other.map_err(&io)?,
            };
            let seen = seen(&meta);
            if watch.recursive && seen.kind == ops::Kind::Directory {
                pending.push(rel.join(&name));
            }
            if let Some(shown) = watch.place(&child) {
                entries.insert(shown, seen);
            }
            if entries.len() > MOST_QUEUED {
                return Err(too_large());
            }
        }
        if held_path(&dir).as_deref() != Some(&path) {
            return Ok(None);
        }
    }
    Ok(Some(entries))
}

fn poll(watch: &Arc<Watch>, previous: &mut Snapshot) {
    let Some(grants) = &watch.grants else { return };
    let check = Check::new("fs.watch", grants);
    let next = match snapshot(watch, &check) {
        Ok(Some(entries)) => entries,
        Ok(None) => return watch.end(Batch::Changes(vec![watch.removed()])),
        Err(f) => return watch.end(Batch::Failed(f)),
    };
    let changed = next
        .iter()
        .filter_map(|(path, seen)| match previous.get(path) {
            None => Some((path, ChangeKind::Created)),
            Some(old) if old != seen => Some((path, ChangeKind::Modified)),
            _ => None,
        });
    let removed = previous
        .keys()
        .filter(|p| !next.contains_key(*p))
        .map(|p| (p, ChangeKind::Removed));
    let mut changes = changed
        .chain(removed)
        .take(MOST_CHANGES + 1)
        .map(|(p, kind)| Change {
            path: p.clone(),
            kind,
            from: None,
        })
        .collect::<Vec<_>>();
    if changes.len() > MOST_CHANGES {
        changes = vec![watch.rescan()];
    }
    if !changes.is_empty() {
        watch.push(Batch::Changes(changes));
    }
    *previous = next;
}

/// How long until the next look: a tree that takes long to read is read less often.
fn pause(took: Duration) -> Duration {
    took.saturating_mul(8).clamp(WINDOW, SLOWEST)
}

pub(super) fn start(watch: &Arc<Watch>, check: &Check) -> Result<(), Failure> {
    static SENDER: Mutex<Option<mpsc::Sender<Subscription>>> = Mutex::new(None);
    let began = Instant::now();
    let initial =
        snapshot(watch, check)?.ok_or_else(|| ops::missing(check, Access::Read, &watch.shown))?;
    let subscription = Subscription {
        watch: Arc::downgrade(watch),
        previous: initial,
        due: Instant::now() + pause(began.elapsed()),
    };
    let mut sender = lock(&SENDER);
    if sender.is_none() {
        let (send, receive) = mpsc::channel::<Subscription>();
        std::thread::Builder::new()
            .name("skathi-isolate-watch".into())
            .spawn(move || {
                let mut active: Vec<Subscription> = Vec::new();
                loop {
                    active.extend(receive.try_iter());
                    active.retain_mut(|s| {
                        let Some(w) = s.watch.upgrade().filter(|w| !w.is_closed()) else {
                            return false;
                        };
                        if Instant::now() >= s.due {
                            let began = Instant::now();
                            poll(&w, &mut s.previous);
                            s.due = Instant::now() + pause(began.elapsed());
                        }
                        !w.is_closed()
                    });
                    if active.is_empty() {
                        let mut guard = lock(&SENDER);
                        active.extend(receive.try_iter());
                        if active.is_empty() {
                            *guard = None;
                            return;
                        }
                    }
                    std::thread::sleep(WINDOW);
                }
            })
            .map_err(ops::io_err(check, Access::Read, &watch.shown))?;
        *sender = Some(send);
    }
    sender
        .as_ref()
        .expect("set above")
        .send(subscription)
        .map_err(|_| ops::missing(check, Access::Read, &watch.shown))
}
