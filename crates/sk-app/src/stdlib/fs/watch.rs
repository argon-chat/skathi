//! `fs.watch`: changes under a path, gathered for 50 ms and handed to JS as one batch. One
//! `notify` watcher serves every `FileWatcher`, since each would cost an inotify instance and
//! Linux allows 128 a user.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{c_void, OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RenameMode};
use notify::{EventKind, RecursiveMode, WatchPathConfig, Watcher};
use sk_desktop::fs::writable::is_swap_of;
use sk_runtime::host::{self, Settler};
use sk_runtime::redjs::context::ContextId;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::events;
use sk_runtime::redjs::webapi::util::*;

use super::access::{Check, Grants, Resolved};
use super::error::{self, Access, Failure};
use super::live;
use super::ops::{self, Identity};
use crate::stdlib::support::{self, *};

mod scoped;

const WINDOW: Duration = Duration::from_millis(50);
/// Watchers open at once; past it `fs.watch` rejects with `EMFILE`.
pub(crate) const LIMIT: usize = 64;
/// Changes one window keeps; past it the window is one `rescan`.
const MOST_CHANGES: usize = 4096;
/// Batches a watcher holds until JS takes them; past it they are one `rescan`.
const MOST_BATCHES: usize = 64;

static OPEN: AtomicUsize = AtomicUsize::new(0);
/// Watchers one isolate may have open, and all isolates together, so the app always keeps 16.
const PER_ISOLATE: usize = 8;
const ALL_ISOLATES: usize = LIMIT - 16;
static ISOLATES_OPEN: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    Created,
    Modified,
    Removed,
    Renamed,
    Rescan,
}

impl ChangeKind {
    fn name(self) -> &'static str {
        match self {
            ChangeKind::Created => "created",
            ChangeKind::Modified => "modified",
            ChangeKind::Removed => "removed",
            ChangeKind::Renamed => "renamed",
            ChangeKind::Rescan => "rescan",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub kind: ChangeKind,
    pub path: PathBuf,
    pub from: Option<PathBuf>,
}

pub(crate) enum Batch {
    Changes(Vec<Change>),
    Failed(Failure),
}

pub(crate) struct Watch {
    id: u64,
    owner: ContextId,
    /// The folder the system watches: the path itself, or the folder of a watched file.
    dir: PathBuf,
    /// A watched file's name: a file is watched through its folder, so a save that replaces it
    /// does not end the watch.
    name: Option<OsString>,
    /// The path as the app named it, which every reported path starts with.
    shown: PathBuf,
    recursive: bool,
    /// `None`: each batch is checked against the permissions of that moment.
    grants: Option<Grants>,
    /// The folder the system watches follows it when it is moved, so a folder moved away or
    /// put in its place ends the watch.
    identity: Identity,
    tag: OnceLock<u64>,
    /// Takes no more batches.
    closed: AtomicBool,
    /// Closed by the app: what is waiting is not delivered either.
    dropped: AtomicBool,
    ready: Mutex<VecDeque<Batch>>,
    posted: AtomicBool,
}

impl Watch {
    /// Where `real`, a path under `dir`, is for the app; `None` when the watch does not cover it.
    fn show(&self, real: &Path) -> Option<PathBuf> {
        let rel = real.strip_prefix(&self.dir).ok()?;
        let depth = rel.components().count();
        if let Some(name) = &self.name {
            return match depth {
                0 => self.shown.parent().map(Path::to_path_buf),
                1 if real.file_name() == Some(name.as_os_str()) => Some(self.shown.clone()),
                1 => Some(self.shown.parent()?.join(rel)),
                _ => None,
            };
        }
        if depth > 1 && !self.recursive {
            return None;
        }
        Some(if depth == 0 {
            self.shown.clone()
        } else {
            self.shown.join(rel)
        })
    }

    /// [`Watch::show`] for what the app asked about: a watched file only by its own name.
    fn place(&self, real: &Path) -> Option<PathBuf> {
        if let Some(name) = &self.name {
            if real.parent() != Some(self.dir.as_path()) || real.file_name() != Some(name) {
                return None;
            }
        }
        self.show(real)
    }

    /// Whether `raw` can matter: a file watch keeps its file, its folder, its swap files and
    /// the sources of renames, which may end at the file.
    fn wants(&self, raw: &Raw) -> bool {
        let real = raw.path();
        let Some(name) = &self.name else {
            return self.show(real).is_some();
        };
        if real == self.dir {
            return true;
        }
        if real.parent() != Some(self.dir.as_path()) {
            return false;
        }
        real.file_name().is_some_and(|n| {
            n == name.as_os_str() || matches!(raw, Raw::From(..)) || swap_name_of(n, name)
        })
    }

    /// The temporary file of an atomic write, unless it is the file this watch was asked for.
    fn temporary(&self, real: &Path) -> bool {
        swap_of(real).is_some()
            && !(self.name.is_some()
                && real.parent() == Some(self.dir.as_path())
                && real.file_name() == self.name.as_deref())
    }

    fn tag(&self) -> u64 {
        self.tag.get().copied().unwrap_or(0)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn is_dropped(&self) -> bool {
        self.dropped.load(Ordering::Acquire)
    }

    /// Closes it for new batches and frees its place; `false` when it was closed before.
    fn shut(&self) -> bool {
        if self.closed.swap(true, Ordering::AcqRel) {
            return false;
        }
        lock(&ROUTES).retain(|w| w.id != self.id);
        OPEN.fetch_sub(1, Ordering::AcqRel);
        if let Some(scope) = self.grants.as_ref().and_then(|g| g.isolate.as_ref()) {
            crate::permissions::give_place(&scope.watchers, &ISOLATES_OPEN);
        }
        true
    }

    /// Stops delivery at once; the system's watch is let go on a worker.
    pub fn close(self: &Arc<Self>) {
        self.dropped.store(true, Ordering::Release);
        let first = self.shut();
        lock(&self.ready).clear();
        if first {
            let watch = self.clone();
            live::submit(Box::new(move |_| unroot(&watch)));
        }
    }

    /// [`Watch::close`] on this thread.
    pub fn discard(&self) {
        self.dropped.store(true, Ordering::Release);
        if self.shut() {
            unroot(self);
        }
        lock(&self.ready).clear();
    }

    /// The batches not taken yet.
    #[cfg(test)]
    pub fn take(&self) -> Vec<Batch> {
        lock(&self.ready).drain(..).collect()
    }

    fn push(self: &Arc<Self>, batch: Batch) {
        {
            let mut ready = lock(&self.ready);
            if self.is_closed() {
                return;
            }
            if ready.len() >= MOST_BATCHES {
                fold_backlog(&mut ready, self.rescan());
            }
            ready.push_back(batch);
        }
        self.post();
    }

    fn post(self: &Arc<Self>) {
        if !self.posted.swap(true, Ordering::AcqRel) {
            let watch = self.clone();
            live::finish(self.owner, Box::new(move || deliver(&watch)));
        }
    }

    /// Ended by the system's side: `last` is still delivered.
    fn end(self: &Arc<Self>, last: Batch) {
        {
            let mut ready = lock(&self.ready);
            if self.is_closed() {
                return;
            }
            ready.push_back(last);
        }
        if self.shut() {
            unroot(self);
            self.post();
        }
    }

    fn rescan(&self) -> Change {
        Change {
            kind: ChangeKind::Rescan,
            path: self.shown.clone(),
            from: None,
        }
    }

    fn removed(&self) -> Change {
        Change {
            kind: ChangeKind::Removed,
            path: self.shown.clone(),
            from: None,
        }
    }
}

/// Too many batches waiting become one `rescan`; the last error among them is kept after it.
pub(crate) fn fold_backlog(queue: &mut VecDeque<Batch>, rescan: Change) {
    let last = queue
        .drain(..)
        .filter_map(|b| match b {
            Batch::Failed(f) => Some(f),
            Batch::Changes(_) => None,
        })
        .last();
    queue.push_back(Batch::Changes(vec![rescan]));
    queue.extend(last.map(Batch::Failed));
}

struct Root {
    tag: u64,
    identity: Identity,
    flat: usize,
    deep: usize,
}

impl Root {
    fn mode(&self) -> Option<RecursiveMode> {
        if self.deep > 0 {
            Some(RecursiveMode::Recursive)
        } else if self.flat > 0 {
            Some(RecursiveMode::NonRecursive)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct Hub {
    watcher: Option<notify::RecommendedWatcher>,
    roots: HashMap<PathBuf, Root>,
}

/// Lock order: `HUB`, then `ROUTES`.
static HUB: Mutex<Option<Hub>> = Mutex::new(None);
static ROUTES: Mutex<Vec<Arc<Watch>>> = Mutex::new(Vec::new());

/// Events on their way from the system's thread to ours; past it they are counted as lost.
const MOST_QUEUED: usize = 16384;

/// Errors kept while the queue is full; more are counted as lost events.
const MOST_LOST_ERRORS: usize = 16;

/// Events that did not fit, each with the count of events queued before it, so it is acted on
/// only once those have been taken: a `rescan` never comes before a change older than it.
#[derive(Default)]
struct Lost {
    /// The tag of the system watch, `None` for an untagged event.
    events: Vec<(Option<u64>, u64)>,
    errors: Vec<(notify::Error, u64)>,
}

static LOST: Mutex<Option<Lost>> = Mutex::new(None);
static QUEUED: AtomicU64 = AtomicU64::new(0);

/// Hands the system's events on without ever making its thread wait.
struct Feed(mpsc::SyncSender<notify::Result<notify::Event>>);

impl notify::EventHandler for Feed {
    fn handle_event(&mut self, event: notify::Result<notify::Event>) {
        let event = match self.0.try_send(event) {
            Ok(()) => {
                QUEUED.fetch_add(1, Ordering::AcqRel);
                return;
            }
            Err(mpsc::TrySendError::Full(event)) => event,
            Err(mpsc::TrySendError::Disconnected(_)) => return,
        };
        let at = QUEUED.load(Ordering::Acquire);
        let mut lost = lock(&LOST);
        let lost = lost.get_or_insert_with(Lost::default);
        match event {
            Err(e) if lost.errors.len() < MOST_LOST_ERRORS => lost.errors.push((e, at)),
            Err(e) => lost.events.push((e.user_data(), at)),
            Ok(e) => {
                let tag = e.user_data();
                if !lost.events.contains(&(tag, at)) {
                    lost.events.push((tag, at));
                }
            }
        }
    }
}

fn started(hub: &mut Hub) -> Result<&mut notify::RecommendedWatcher, notify::Error> {
    if hub.watcher.is_none() {
        let (send, receive) = mpsc::sync_channel(MOST_QUEUED);
        let config = notify::Config::default().with_follow_symlinks(false);
        let watcher = notify::RecommendedWatcher::new(Feed(send), config)?;
        std::thread::Builder::new()
            .name("skathi-fs-watch".into())
            .spawn(move || run(receive))
            .map_err(notify::Error::io)?;
        hub.watcher = Some(watcher);
    }
    Ok(hub.watcher.as_mut().expect("started above"))
}

enum Unadded {
    System(notify::Error),
    /// The folder at the path is no longer the one this watch was set up for.
    Moved,
}

fn add(watch: &Arc<Watch>) -> Result<(), Unadded> {
    let mut stale = None;
    let added = {
        let mut guard = lock(&HUB);
        let hub = guard.get_or_insert_with(Hub::default);
        if let Some(old) = hub.roots.get(&watch.dir) {
            if old.identity != watch.identity {
                // Only the folder there now may take the place of the one watched before.
                if folder(&watch.dir) != Some(watch.identity) {
                    return Err(Unadded::Moved);
                }
                stale = Some(old.tag);
                hub.roots.remove(&watch.dir);
                if let Some(w) = hub.watcher.as_mut() {
                    let _ = w.unwatch(&watch.dir);
                }
            }
        }
        attach(hub, watch).map_err(Unadded::System)
    };
    if let Some(tag) = stale {
        end_all(tag, None);
    }
    added
}

fn attach(hub: &mut Hub, watch: &Arc<Watch>) -> Result<(), notify::Error> {
    let root = hub.roots.entry(watch.dir.clone()).or_insert_with(|| Root {
        tag: NEXT.fetch_add(1, Ordering::Relaxed),
        identity: watch.identity,
        flat: 0,
        deep: 0,
    });
    let before = root.mode();
    if watch.recursive {
        root.deep += 1;
    } else {
        root.flat += 1;
    }
    let (after, tag) = (root.mode(), root.tag);
    let _ = watch.tag.set(tag);
    if before != after {
        let config = WatchPathConfig::new(after.expect("counted above")).with_user_data(tag);
        let armed = started(hub).and_then(|w| w.watch_with(&watch.dir, config));
        if let Err(e) = armed {
            let root = hub.roots.get_mut(&watch.dir).expect("entered above");
            if watch.recursive {
                root.deep -= 1;
            } else {
                root.flat -= 1;
            }
            match root.mode() {
                None => {
                    hub.roots.remove(&watch.dir);
                    if let Some(w) = hub.watcher.as_mut() {
                        let _ = w.unwatch(&watch.dir);
                    }
                }
                Some(m) => {
                    if let Some(w) = hub.watcher.as_mut() {
                        let _ =
                            w.watch_with(&watch.dir, WatchPathConfig::new(m).with_user_data(tag));
                    }
                }
            }
            return Err(e);
        }
    }
    lock(&ROUTES).push(watch.clone());
    Ok(())
}

/// Takes `watch` off the system watch of its folder, which goes when nothing else uses it.
fn unroot(watch: &Watch) {
    let mut guard = lock(&HUB);
    let Some(hub) = guard.as_mut() else { return };
    let Some(root) = hub
        .roots
        .get_mut(&watch.dir)
        .filter(|r| r.tag == watch.tag())
    else {
        return;
    };
    let before = root.mode();
    if watch.recursive {
        root.deep = root.deep.saturating_sub(1);
    } else {
        root.flat = root.flat.saturating_sub(1);
    }
    let (after, tag) = (root.mode(), root.tag);
    if after == before {
        return;
    }
    if after.is_none() {
        hub.roots.remove(&watch.dir);
    }
    if let Some(w) = hub.watcher.as_mut() {
        let _ = match after {
            None => w.unwatch(&watch.dir),
            Some(m) => w.watch_with(&watch.dir, WatchPathConfig::new(m).with_user_data(tag)),
        };
    }
}

/// Ends every watch on the system watch `tag`, which no longer watches what was checked.
fn retire(tag: u64, dir: &Path, failure: Option<Failure>) {
    {
        let mut guard = lock(&HUB);
        if let Some(hub) = guard.as_mut() {
            if hub.roots.get(dir).is_some_and(|r| r.tag == tag) {
                hub.roots.remove(dir);
                if let Some(w) = hub.watcher.as_mut() {
                    let _ = w.unwatch(dir);
                }
            }
        }
    }
    end_all(tag, failure);
}

fn end_all(tag: u64, failure: Option<Failure>) {
    let watches: Vec<Arc<Watch>> = lock(&ROUTES)
        .iter()
        .filter(|w| w.tag() == tag)
        .cloned()
        .collect();
    for w in watches {
        w.end(match &failure {
            Some(f) => Batch::Failed(f.clone()),
            None => Batch::Changes(vec![w.removed()]),
        });
    }
}

/// Whether the system still watches the folder of `watch`: it drops a watch it cannot read.
fn alive(watch: &Watch) -> bool {
    let guard = lock(&HUB);
    let Some(w) = guard.as_ref().and_then(|h| h.watcher.as_ref()) else {
        return false;
    };
    w.watched_paths()
        .map_or(true, |paths| paths.iter().any(|p| p.path == watch.dir))
}

/// Whether the system is asked to watch `dir`.
#[cfg(test)]
pub(crate) fn watched(dir: &Path) -> bool {
    lock(&HUB)
        .as_ref()
        .is_some_and(|h| h.roots.contains_key(dir))
}

fn limit_failure(what: &str, given: &Path) -> Failure {
    let message = if cfg!(target_os = "linux") {
        format!(
            "{what}: the system's limit on inotify watches is reached, and a folder takes one for every folder under it; raise fs.inotify.max_user_watches (sysctl), or watch a smaller folder"
        )
    } else {
        format!(
            "{what}: the system's limit on watched folders is reached; close watchers you are done with, or watch a folder that holds the others"
        )
    };
    let code = if cfg!(target_os = "linux") {
        "ENOSPC"
    } else {
        "EMFILE"
    };
    Failure::new("QuotaExceededError", code, message).at(given)
}

fn from_notify(e: notify::Error, what: &str, given: &Path) -> Failure {
    match e.kind {
        notify::ErrorKind::MaxFilesWatch => limit_failure(what, given),
        #[cfg(target_os = "linux")]
        notify::ErrorKind::Io(io) if io.raw_os_error() == Some(libc::ENOSPC) => {
            limit_failure(what, given)
        }
        #[cfg(target_os = "linux")]
        notify::ErrorKind::Io(io) if io.raw_os_error() == Some(libc::EMFILE) => Failure::new(
            "QuotaExceededError",
            "EMFILE",
            format!("{what}: the system's limit on inotify instances is reached; raise fs.inotify.max_user_instances (sysctl), or end other programs that watch files"),
        )
        .at(given),
        notify::ErrorKind::Io(io) => error::from_io(&io, Access::Read, what, given),
        notify::ErrorKind::PathNotFound => error::from_code(
            "ENOENT",
            None,
            Access::Read,
            what,
            given,
            "there is no such file or folder",
        ),
        other => Failure::new(
            "InvalidStateError",
            "EIO",
            format!("{what}: the system did not watch {given:?} ({other:?}); try again"),
        )
        .at(given),
    }
}

fn folder(dir: &Path) -> Option<Identity> {
    ops::folder_identity(dir).ok().flatten()
}

/// Whether `dir` is still the folder `watch` was set on, reached without a link.
fn still_there(watch: &Watch, check: &Check) -> Option<Resolved> {
    let r = check.resolve(&watch.dir).ok()?;
    (r.exists() && r.path == watch.dir && folder(&watch.dir) == Some(watch.identity)).then_some(r)
}

enum Verdict {
    Same,
    Gone,
    Refused(Failure),
}

fn verify(watch: &Watch, check: &Check) -> Verdict {
    let Some(r) = still_there(watch, check) else {
        return Verdict::Gone;
    };
    let target = match &watch.name {
        Some(name) => {
            let path = watch.dir.join(name);
            let here = path.symlink_metadata().is_ok();
            Resolved {
                path,
                existing: r.existing + usize::from(here),
            }
        }
        None => r,
    };
    match check.allow(&watch.shown, &target, Access::Read) {
        Ok(()) => Verdict::Same,
        Err(f) => Verdict::Refused(f),
    }
}

/// Starts watching `given` with the permissions of `check`; changes after this returns are not
/// lost.
#[cfg(test)]
pub(crate) fn arm(check: &Check, given: &Path, recursive: bool) -> Result<Arc<Watch>, Failure> {
    arm_with(
        check,
        given,
        recursive,
        Some(check.grants.clone()),
        ContextId(0),
    )
}

fn arm_with(
    check: &Check,
    given: &Path,
    recursive: bool,
    grants: Option<Grants>,
    owner: ContextId,
) -> Result<Arc<Watch>, Failure> {
    let what = check.what;
    ops::land(check, given)?;
    let r = check.target(given, Access::Read)?;
    if !r.exists() {
        return Err(ops::missing(check, Access::Read, given));
    }
    let scoped = check.grants.isolate.is_some();
    let directory = if scoped {
        super::confined::stat(&r.path, true).map(|s| s.kind == ops::Kind::Directory)
    } else {
        std::fs::metadata(&r.path).map(|m| m.is_dir())
    }
    .map_err(ops::io_err(check, Access::Read, given))?;
    let (dir, name) = if directory {
        (r.path.clone(), None)
    } else {
        match (r.path.parent(), r.path.file_name()) {
            (Some(dir), Some(name)) => (dir.to_path_buf(), Some(name.to_os_string())),
            _ => return Err(ops::missing(check, Access::Read, given)),
        }
    };
    let folder_id = if scoped {
        super::confined::Entry::at(&dir)
            .and_then(|e| e.dir())
            .and_then(|f| ops::identity(&f))
            .map(Some)
    } else {
        ops::folder_identity(&dir)
    };
    let identity = match folder_id {
        Ok(Some(identity)) => identity,
        Ok(None) => return Err(ops::missing(check, Access::Read, given)),
        Err(e) => return Err(ops::io_err(check, Access::Read, given)(e)),
    };
    let isolate = grants.as_ref().and_then(|g| g.isolate.clone());
    if let Some(scope) = &isolate {
        if !crate::permissions::take_place(
            &scope.watchers,
            PER_ISOLATE,
            &ISOLATES_OPEN,
            ALL_ISOLATES,
        ) {
            return Err(Failure::new(
                "QuotaExceededError",
                "EMFILE",
                format!("{what}: the isolate already has {PER_ISOLATE} watchers open, or isolates together have the most the host allows them; close the ones you are done with"),
            )
            .at(given));
        }
    }
    if OPEN
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < LIMIT).then_some(n + 1)
        })
        .is_err()
    {
        if let Some(scope) = &isolate {
            crate::permissions::give_place(&scope.watchers, &ISOLATES_OPEN);
        }
        return Err(Failure::new(
            "QuotaExceededError",
            "EMFILE",
            format!("{what}: {LIMIT} watchers are already open; close the ones you are done with (await using closes one at the end of its block)"),
        )
        .at(given));
    }
    let watch = Arc::new(Watch {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        owner,
        recursive: recursive && name.is_none(),
        dir,
        name,
        shown: live::shown(given),
        grants,
        identity,
        tag: OnceLock::new(),
        closed: AtomicBool::new(false),
        dropped: AtomicBool::new(false),
        ready: Mutex::new(VecDeque::new()),
        posted: AtomicBool::new(false),
    });
    if scoped {
        if let Err(e) = scoped::start(&watch, check) {
            watch.shut();
            return Err(e);
        }
        return Ok(watch);
    }
    if let Err(e) = add(&watch) {
        OPEN.fetch_sub(1, Ordering::AcqRel);
        return Err(match e {
            Unadded::System(e) => from_notify(e, what, given),
            Unadded::Moved => ops::missing(check, Access::Read, given),
        });
    }
    // The system opens the folder by its path again, which a link put there meanwhile would lead
    // elsewhere.
    if still_there(&watch, check).is_none() {
        watch.discard();
        return Err(ops::missing(check, Access::Read, given));
    }
    Ok(watch)
}

/// A watch on its way to the context that asked for it, closed if that context ends first.
struct Armed(Option<Arc<Watch>>);

impl Armed {
    fn take(mut self) -> Arc<Watch> {
        self.0.take().expect("taken once")
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        if let Some(watch) = self.0.take() {
            watch.close();
        }
    }
}

/// What the system said, before it is matched to a watch.
#[derive(Clone)]
enum Raw {
    Created(PathBuf),
    Modified(PathBuf),
    Removed(PathBuf),
    /// A rename whose other side the system did not name (FSEvents).
    Renamed(PathBuf),
    From(PathBuf, Option<usize>),
    To(PathBuf, Option<usize>),
}

impl Raw {
    fn path(&self) -> &Path {
        match self {
            Raw::Created(p)
            | Raw::Modified(p)
            | Raw::Removed(p)
            | Raw::Renamed(p)
            | Raw::From(p, _)
            | Raw::To(p, _) => p,
        }
    }
}

fn raws(event: notify::Event) -> Vec<Raw> {
    let tracker = event.tracker();
    let one = |make: fn(PathBuf) -> Raw| event.paths.iter().cloned().map(make).collect();
    match event.kind {
        EventKind::Create(_) => one(Raw::Created),
        EventKind::Remove(_) => one(Raw::Removed),
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => event
            .paths
            .into_iter()
            .map(|p| Raw::From(p, tracker))
            .collect(),
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => event
            .paths
            .into_iter()
            .map(|p| Raw::To(p, tracker))
            .collect(),
        // inotify sends `From` and `To` with the same tracker before this.
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => Vec::new(),
        EventKind::Modify(ModifyKind::Name(_)) => one(Raw::Renamed),
        EventKind::Modify(_) | EventKind::Any | EventKind::Other => one(Raw::Modified),
        EventKind::Access(_) => Vec::new(),
    }
}

#[derive(Default)]
struct Window {
    started: Option<Instant>,
    raws: Vec<Raw>,
    rescan: bool,
    failure: Option<Failure>,
}

fn window<'a>(
    windows: &'a mut HashMap<u64, (Arc<Watch>, Window)>,
    watch: &Arc<Watch>,
) -> &'a mut Window {
    let (_, w) = windows
        .entry(watch.id)
        .or_insert_with(|| (watch.clone(), Window::default()));
    w.started.get_or_insert_with(Instant::now);
    w
}

/// `p` is in the watched folder or holds it, as the paths of an untagged notice may be.
fn related(watch: &Watch, p: &Path) -> bool {
    p.starts_with(&watch.dir) || watch.dir.starts_with(p)
}

fn route(event: notify::Result<notify::Event>, windows: &mut HashMap<u64, (Arc<Watch>, Window)>) {
    let watches = lock(&ROUTES).clone();
    match event {
        Err(e) => {
            let tag = e.user_data();
            for watch in &watches {
                let mine = match tag {
                    Some(tag) => tag == watch.tag(),
                    None => e.paths.is_empty() || e.paths.iter().any(|p| related(watch, p)),
                };
                if mine {
                    let w = window(windows, watch);
                    if w.failure.is_none() {
                        w.failure = Some(failure(&e, &watch.shown));
                    }
                }
            }
        }
        Ok(event) => {
            // The system reports a change once for each of its watches that sees it, with that
            // watch's tag.
            let tag = event.user_data();
            let ours = |watch: &Watch| tag.is_none_or(|t| t == watch.tag());
            if event.need_rescan() {
                for watch in watches.iter().filter(|w| ours(w)) {
                    if tag.is_some()
                        || event.paths.is_empty()
                        || event.paths.iter().any(|p| related(watch, p))
                    {
                        window(windows, watch).rescan = true;
                    }
                }
                return;
            }
            for raw in raws(event) {
                for watch in watches.iter().filter(|w| ours(w) && w.wants(&raw)) {
                    let w = window(windows, watch);
                    if w.raws.len() < MOST_CHANGES {
                        w.raws.push(raw.clone());
                    } else {
                        w.rescan = true;
                    }
                }
            }
        }
    }
}

fn failure(e: &notify::Error, shown: &Path) -> Failure {
    let what = "fs.watch";
    match &e.kind {
        notify::ErrorKind::MaxFilesWatch => limit_failure(what, shown),
        notify::ErrorKind::Io(io) => error::from_io(io, Access::Read, what, shown),
        other => Failure::new(
            "InvalidStateError",
            "EIO",
            format!("{what}: the system stopped reporting some changes ({other:?}); read the folder again"),
        )
        .at(shown),
    }
}

fn swap_name_of(candidate: &OsStr, name: &OsStr) -> bool {
    matches!((candidate.to_str(), name.to_str()), (Some(c), Some(n)) if is_swap_of(c, n))
}

/// The name of the file whose atomic write `path` is the temporary of.
fn swap_of(path: &Path) -> Option<OsString> {
    let name = path.file_name()?.to_str()?;
    let target = &name[..name.rfind(".vnswap")?];
    is_swap_of(name, target).then(|| OsString::from(target))
}

/// Same-path changes of one batch as one: repeats once, created then removed not at all,
/// removed then created as modified. With `gone`, the paths not on disk when the batch settles,
/// the flags of a change may be stale: a path ends `removed` exactly when it is gone.
pub(crate) fn coalesce(changes: Vec<Change>, gone: Option<&HashSet<PathBuf>>) -> Vec<Change> {
    let mut out: Vec<Option<Change>> = Vec::new();
    let mut last: HashMap<PathBuf, usize> = HashMap::new();
    for c in changes {
        if c.kind == ChangeKind::Renamed || c.kind == ChangeKind::Rescan {
            if out.last().and_then(|o| o.as_ref()) == Some(&c) {
                continue;
            }
            last.remove(&c.path);
            if let Some(from) = &c.from {
                last.remove(from);
            }
            out.push(Some(c));
            continue;
        }
        let Some(&i) = last.get(&c.path) else {
            last.insert(c.path.clone(), out.len());
            out.push(Some(c));
            continue;
        };
        let prev = out[i].as_ref().map(|p| p.kind);
        use ChangeKind::*;
        match (prev, c.kind) {
            (Some(Removed), Created) => {
                out[i] = Some(Change {
                    kind: Modified,
                    ..c
                })
            }
            (Some(Created), Removed) if gone.is_some() => out[i] = Some(c),
            (Some(Created), Removed) => {
                out[i] = None;
                last.remove(&c.path);
            }
            (Some(Modified), Removed) => out[i] = Some(c),
            (Some(Removed), Modified) => out[i] = Some(c),
            (None, _) => {
                last.insert(c.path.clone(), out.len());
                out.push(Some(c));
            }
            _ => {}
        }
    }
    let mut out: Vec<Change> = out.into_iter().flatten().collect();
    if let Some(gone) = gone {
        for c in &mut out {
            match c.kind {
                ChangeKind::Removed if !gone.contains(&c.path) => c.kind = ChangeKind::Modified,
                ChangeKind::Created | ChangeKind::Modified if gone.contains(&c.path) => {
                    c.kind = ChangeKind::Removed
                }
                _ => {}
            }
        }
    }
    out
}

/// Decides on the paths of one batch, each folder resolved on disk once.
struct Judge<'c, 'g> {
    check: &'c Check<'g>,
    folders: HashMap<PathBuf, Resolved>,
}

impl Judge<'_, '_> {
    fn allows(&mut self, real: &Path, shown: &Path) -> bool {
        let r = self.on_disk(real);
        self.check.allow(shown, &r, Access::Read).is_ok()
    }

    /// `real` with its folder as it is on disk now, which may be gone, then its own name.
    fn on_disk(&mut self, real: &Path) -> Resolved {
        let (Some(parent), Some(name)) = (real.parent(), real.file_name()) else {
            return Resolved {
                path: real.to_path_buf(),
                existing: real.components().count(),
            };
        };
        let check = self.check;
        let folder = self
            .folders
            .entry(parent.to_path_buf())
            .or_insert_with(|| match check.resolve(parent) {
                Ok(r) => r,
                Err(u) => u.partial,
            })
            .clone();
        let meta = real.symlink_metadata();
        let here = folder.exists() && meta.is_ok();
        // ReadDirectoryChangesW may name an entry by its short name.
        #[cfg(windows)]
        if here
            && name.to_string_lossy().contains('~')
            && !meta.as_ref().is_ok_and(|m| m.file_type().is_symlink())
        {
            if let Ok(r) = check.resolve(real) {
                return r;
            }
        }
        Resolved {
            path: folder.path.join(name),
            existing: folder.existing + usize::from(here),
        }
    }
}

/// Where the app sees `real`, when it may and it is not the temporary file of an atomic write.
fn visible(watch: &Watch, judge: &mut Judge, real: &Path) -> Option<PathBuf> {
    if watch.temporary(real) {
        return None;
    }
    let shown = watch.place(real)?;
    judge.allows(real, &shown).then_some(shown)
}

/// Entries one window looks at in the folders that appeared; past it the watch is a `rescan`.
const MOST_LISTED: usize = 4096;

/// What the folders that appeared in a recursive watch hold, as `created`: no system reports
/// what a folder moved in holds, and inotify watches a new folder only after reporting it, so
/// what is put in it at once is missed. Links are listed and not entered, and nothing the app may
/// not read is listed or entered.
fn list_appeared(
    watch: &Watch,
    check: &Check,
    mut appeared: Vec<(PathBuf, PathBuf)>,
    told: &HashSet<PathBuf>,
    out: &mut Vec<Change>,
) {
    appeared.sort();
    let mut listed: Vec<PathBuf> = Vec::new();
    let mut budget = MOST_LISTED;
    let mut found = Vec::new();
    for (dir, shown) in appeared {
        if listed.iter().any(|d| dir.starts_with(d)) {
            continue;
        }
        listed.push(dir.clone());
        let mut pending = vec![(dir, shown)];
        while let Some((d, at)) = pending.pop() {
            let (real, entries) = match ops::list_held(check, &d, &at) {
                Ok(listing) => listing,
                Err(f) if f.code == Some("EFORBIDDEN") || f.code == Some("ENOENT") => continue,
                Err(_) => {
                    found.push(Change {
                        kind: ChangeKind::Rescan,
                        path: at,
                        from: None,
                    });
                    continue;
                }
            };
            let existing = real.components().count() + 1;
            for (name, kind) in entries {
                if budget == 0 {
                    out.push(watch.rescan());
                    return;
                }
                budget -= 1;
                let path = d.join(&name);
                if watch.temporary(&path) {
                    continue;
                }
                let Some(shown) = watch.place(&path) else {
                    continue;
                };
                let on_disk = Resolved {
                    path: real.join(&name),
                    existing,
                };
                if check.allow(&shown, &on_disk, Access::Read).is_err() {
                    continue;
                }
                if kind == ops::Kind::Directory {
                    pending.push((path, shown.clone()));
                }
                if !told.contains(&shown) {
                    found.push(Change {
                        kind: ChangeKind::Created,
                        path: shown,
                        from: None,
                    });
                }
            }
        }
    }
    out.extend(found);
}

/// A path JS cannot hold exactly is not named, since its lossy spelling may name another file:
/// the nearest folder that can be named is to be read again instead.
fn representable(watch: &Watch, changes: Vec<Change>) -> Vec<Change> {
    let mut out = Vec::with_capacity(changes.len());
    for mut c in changes {
        if c.from.as_ref().is_some_and(|f| f.to_str().is_none()) {
            c.from = None;
        }
        if c.path.to_str().is_some() {
            out.push(c);
            continue;
        }
        // The source of a rename to such a name is gone all the same.
        if let Some(from) = c.from.take() {
            out.push(Change {
                kind: ChangeKind::Removed,
                path: from,
                from: None,
            });
        }
        let path = c
            .path
            .ancestors()
            .find(|a| a.to_str().is_some() && a.starts_with(&watch.shown))
            .map_or_else(|| watch.shown.clone(), Path::to_path_buf);
        out.push(Change {
            kind: ChangeKind::Rescan,
            path,
            from: None,
        });
    }
    out
}

/// The window's changes as the app sees them: paired renames, the app's spelling, nothing the
/// grants do not cover and no temporary file of an atomic write. `true` when the watched folder
/// left, after which nothing is kept.
fn settle(watch: &Watch, check: &Check, w: Window) -> (Vec<Change>, bool) {
    let mut real: Vec<Option<(ChangeKind, PathBuf, Option<PathBuf>)>> = Vec::new();
    let mut froms: Vec<(Option<usize>, PathBuf, usize)> = Vec::new();
    let mut swapped: HashSet<PathBuf> = HashSet::new();
    for raw in &w.raws {
        if let Some(name) = swap_of(raw.path()) {
            if let Some(dir) = raw.path().parent() {
                swapped.insert(dir.join(name));
            }
        }
    }
    for raw in w.raws {
        match raw {
            Raw::Created(p) => real.push(Some((ChangeKind::Created, p, None))),
            Raw::Modified(p) => real.push(Some((ChangeKind::Modified, p, None))),
            Raw::Removed(p) => real.push(Some((ChangeKind::Removed, p, None))),
            Raw::Renamed(p) => {
                let kind = if p.symlink_metadata().is_ok() {
                    ChangeKind::Created
                } else {
                    ChangeKind::Removed
                };
                real.push(Some((kind, p, None)));
            }
            Raw::From(p, t) => {
                froms.push((t, p, real.len()));
                real.push(None);
            }
            Raw::To(q, t) => match froms.iter().rposition(|(ft, _, _)| *ft == t) {
                Some(i) => {
                    let (_, p, at) = froms.remove(i);
                    real[at] = Some((ChangeKind::Renamed, q, Some(p)));
                }
                None => real.push(Some((ChangeKind::Created, q, None))),
            },
        }
    }
    for (_, p, at) in froms {
        real[at] = Some((ChangeKind::Removed, p, None));
    }
    let mut judge = Judge {
        check,
        folders: HashMap::new(),
    };
    let mut appeared = Vec::new();
    let mut gone: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for (kind, path, from) in real.into_iter().flatten() {
        let left = match (kind, &from) {
            (ChangeKind::Removed, _) => Some(&path),
            (ChangeKind::Renamed, Some(from)) => Some(from),
            _ => None,
        };
        if left == Some(&watch.dir) {
            return (representable(watch, coalesce(out, sticky(&gone))), true);
        }
        let new = matches!(kind, ChangeKind::Created | ChangeKind::Renamed);
        if watch.recursive && new && path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            if let Some(shown) = visible(watch, &mut judge, &path) {
                appeared.push((path.clone(), shown));
            }
        }
        if kind != ChangeKind::Renamed {
            let Some(shown) = visible(watch, &mut judge, &path) else {
                continue;
            };
            let kind = if kind == ChangeKind::Created && swapped.contains(&path) {
                ChangeKind::Modified
            } else {
                kind
            };
            if STICKY_FLAGS && path.symlink_metadata().is_err() {
                gone.insert(shown.clone());
            }
            out.push(Change {
                kind,
                path: shown,
                from: None,
            });
            continue;
        }
        let from = from.expect("a rename has its source");
        match (
            visible(watch, &mut judge, &path),
            visible(watch, &mut judge, &from),
        ) {
            (Some(shown), _) if watch.temporary(&from) => out.push(Change {
                kind: ChangeKind::Modified,
                path: shown,
                from: None,
            }),
            (Some(shown), _) => {
                let source = match watch.show(&from) {
                    Some(s) if !watch.temporary(&from) && judge.allows(&from, &s) => Some(s),
                    _ => None,
                };
                out.push(Change {
                    kind: ChangeKind::Renamed,
                    path: shown,
                    from: source,
                });
            }
            (None, Some(shown)) => {
                if STICKY_FLAGS && from.symlink_metadata().is_err() {
                    gone.insert(shown.clone());
                }
                out.push(Change {
                    kind: ChangeKind::Removed,
                    path: shown,
                    from: None,
                })
            }
            (None, None) => {}
        }
    }
    let told: HashSet<PathBuf> = out
        .iter()
        .flat_map(|c| [Some(&c.path), c.from.as_ref()])
        .flatten()
        .cloned()
        .collect();
    list_appeared(watch, check, appeared, &told, &mut out);
    (representable(watch, coalesce(out, sticky(&gone))), false)
}

/// FSEvents sends a path's earlier flags again with a new change, so a file made a moment ago and
/// now removed comes as made and removed at once; there the batch ends as the disk does.
const STICKY_FLAGS: bool = cfg!(target_os = "macos");

fn sticky(gone: &HashSet<PathBuf>) -> Option<&HashSet<PathBuf>> {
    STICKY_FLAGS.then_some(gone)
}

fn flush(watch: &Arc<Watch>, mut w: Window) {
    if watch.is_closed() {
        return;
    }
    let grants = watch.grants.clone().unwrap_or_else(Grants::current);
    let check = Check::new("fs.watch", &grants);
    match verify(watch, &check) {
        Verdict::Same => {}
        Verdict::Gone => return retire(watch.tag(), &watch.dir, None),
        Verdict::Refused(f) => return watch.end(Batch::Failed(f)),
    }
    let failure = w.failure.take();
    if failure.is_some() && !alive(watch) {
        return retire(watch.tag(), &watch.dir, failure);
    }
    let rescan = w.rescan;
    let (changes, gone) = settle(watch, &check, w);
    if let Some(f) = failure {
        watch.push(Batch::Failed(f));
    }
    if rescan {
        watch.push(Batch::Changes(vec![watch.rescan()]));
    } else if !changes.is_empty() {
        watch.push(Batch::Changes(changes));
    }
    if gone {
        retire(watch.tag(), &watch.dir, None);
    }
}

/// The losses whose earlier events have all been routed: a `rescan` for the watches of each lost
/// event, and each kept error as if it had come through.
fn mark_lost(windows: &mut HashMap<u64, (Arc<Watch>, Window)>, taken: u64) {
    let (events, errors) = {
        let mut guard = lock(&LOST);
        let Some(lost) = guard.as_mut() else {
            return;
        };
        let (ready, kept) = lost.events.drain(..).partition(|(_, at)| *at <= taken);
        lost.events = kept;
        let (failed, kept): (Vec<_>, Vec<_>) =
            lost.errors.drain(..).partition(|(_, at)| *at <= taken);
        lost.errors = kept;
        (ready, failed)
    };
    let events: Vec<(Option<u64>, u64)> = events;
    for (e, _) in errors {
        route(Err(e), windows);
    }
    if events.is_empty() {
        return;
    }
    let watches = lock(&ROUTES).clone();
    for watch in &watches {
        if events
            .iter()
            .any(|(tag, _)| tag.is_none_or(|t| t == watch.tag()))
        {
            window(windows, watch).rescan = true;
        }
    }
}

fn run(receive: mpsc::Receiver<notify::Result<notify::Event>>) {
    // A loss recorded after the last event in the queue is seen at the next wake.
    const IDLE: Duration = Duration::from_millis(500);
    let mut windows: HashMap<u64, (Arc<Watch>, Window)> = HashMap::new();
    let mut taken = 0u64;
    loop {
        let due = windows
            .values()
            .filter_map(|(_, w)| w.started)
            .min()
            .map_or(IDLE, |t| {
                (t + WINDOW).saturating_duration_since(Instant::now())
            });
        match receive.recv_timeout(due.min(IDLE)) {
            Ok(event) => {
                taken += 1;
                route(event, &mut windows);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        mark_lost(&mut windows, taken);
        let now = Instant::now();
        let ripe: Vec<u64> = windows
            .iter()
            .filter(|(_, (_, w))| w.started.is_some_and(|t| t + WINDOW <= now))
            .map(|(id, _)| *id)
            .collect();
        for id in ripe {
            if let Some((watch, w)) = windows.remove(&id) {
                flush(&watch, w);
            }
        }
    }
}

struct WatchState {
    watch: Arc<Watch>,
    /// Kept alive while something listens or waits on `next()`, so batches have somewhere to go.
    protected: bool,
    /// Batches are also kept for `next()` once it has been called.
    iterating: bool,
    queue: VecDeque<Batch>,
    waiting: VecDeque<Settler>,
}

impl Drop for WatchState {
    fn drop(&mut self) {
        self.watch.close();
    }
}

support::host_state!(
    watch_state,
    watch_state_new,
    WatchState,
    FILE_WATCHER,
    "FileWatcher"
);

thread_local! {
    /// The watchers that are kept alive, by id: only those are touched from a delivery.
    static LISTENED: RefCell<HashMap<u64, (usize, u64)>> = Default::default();
    /// Every watcher made on this thread, which a reload closes.
    static MADE: RefCell<Vec<Weak<Watch>>> = const { RefCell::new(Vec::new()) };
    /// Counts this thread's reloads: a watch set up across one belongs to no page.
    static PAGE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

unsafe fn changes_array(g: *mut c_void, changes: &[Change]) -> u64 {
    unsafe {
        let arr = new_array(g);
        for (i, c) in changes.iter().enumerate() {
            let o = new_object(g, UNDEF);
            define(g, o, "kind", js_string(g, c.kind.name()), 0);
            define(g, o, "path", super::path_string(g, &c.path), 0);
            if let Some(from) = &c.from {
                define(g, o, "from", super::path_string(g, from), 0);
            }
            set_i(g, arr, i as u32, o);
        }
        arr
    }
}

unsafe fn step(g: *mut c_void, value: u64, done: bool) -> u64 {
    unsafe {
        let o = new_object(g, UNDEF);
        define(g, o, "value", value, 0);
        define(g, o, "done", enc_bool(done), 0);
        o
    }
}

unsafe fn error_event(g: *mut c_void, f: &Failure) -> u64 {
    unsafe {
        let error = f.to_js(g);
        let class = get(g, glue::rjs_global(g), "ErrorEvent");
        if is_cell(class) {
            let init = new_object(g, UNDEF);
            define(g, init, "error", error, 0);
            define(g, init, "message", js_string(g, &f.message), 0);
            if let Ok(event) = support::construct(g, class, &[js_string(g, "error"), init]) {
                return event;
            }
        }
        let event = events::new_trusted_event(g, "error");
        define(g, event, "error", error, 0);
        define(g, event, "message", js_string(g, &f.message), 0);
        event
    }
}

/// Answers the waiting `next()` calls that can be answered, in order. An error ends the
/// iteration, and with it the watcher, since `for await` does not call `return()` after one.
unsafe fn settle_next(g: *mut c_void, st: &mut WatchState) {
    unsafe {
        while !st.waiting.is_empty() {
            match st.queue.pop_front() {
                Some(Batch::Changes(c)) => {
                    let s = st.waiting.pop_front().expect("one is waiting");
                    s.resolve(g, step(g, changes_array(g, &c), false));
                }
                Some(Batch::Failed(f)) => {
                    let s = st.waiting.pop_front().expect("one is waiting");
                    s.reject(g, f.to_js(g));
                    st.watch.close();
                    st.queue.clear();
                }
                None if st.watch.is_closed() && lock(&st.watch.ready).is_empty() => {
                    let s = st.waiting.pop_front().expect("one is waiting");
                    s.resolve(g, step(g, UNDEF, true));
                }
                None => return,
            }
        }
    }
}

/// Keeps the watcher alive exactly while batches may still reach it and something listens or
/// waits on `next()`.
unsafe fn refresh(g: *mut c_void, this: u64, st: &mut WatchState) {
    unsafe {
        // `closed` first: a last batch is queued before the watch is closed.
        let closed = st.watch.is_closed();
        let pending = !lock(&st.watch.ready).is_empty();
        let open = !st.watch.is_dropped() && (!closed || pending);
        let wanted = open
            && (!st.waiting.is_empty()
                || events::has_listener(g, this, "change")
                || events::has_listener(g, this, "error"));
        if wanted == st.protected {
            return;
        }
        st.protected = wanted;
        let id = st.watch.id;
        if wanted {
            redjs_protect(g, this);
            LISTENED.with(|l| l.borrow_mut().insert(id, (g as usize, this)));
            if pending {
                st.watch.post();
            }
        } else {
            LISTENED.with(|l| l.borrow_mut().remove(&id));
            redjs_unprotect(g, this);
        }
    }
}

/// On the JS thread: the batches waiting for a watcher that is listened to.
fn deliver(watch: &Arc<Watch>) {
    watch.posted.store(false, Ordering::Release);
    let Some((g, this)) = LISTENED.with(|l| l.borrow().get(&watch.id).copied()) else {
        return;
    };
    let g = g as *mut c_void;
    // SAFETY: on the JS thread, in the pump; `this` is protected while it is in `LISTENED`, and
    // stays so across the dispatches, which may close it.
    unsafe {
        redjs_protect(g, this);
        while !watch.is_dropped() {
            let Some(batch) = lock(&watch.ready).pop_front() else {
                break;
            };
            let event = match &batch {
                Batch::Changes(c) => {
                    let event = events::new_trusted_event(g, "change");
                    define(g, event, "changes", changes_array(g, c), 0);
                    event
                }
                Batch::Failed(f) => error_event(g, f),
            };
            let Ok(st) = watch_state(g, this) else { break };
            if st.iterating {
                if st.queue.len() >= MOST_BATCHES {
                    fold_backlog(&mut st.queue, watch.rescan());
                }
                st.queue.push_back(match &batch {
                    Batch::Changes(c) => Batch::Changes(c.clone()),
                    Batch::Failed(f) => Batch::Failed(f.clone()),
                });
            }
            events::dispatch(g, this, event);
        }
        if let Ok(st) = watch_state(g, this) {
            settle_next(g, st);
            refresh(g, this, st);
        }
        redjs_unprotect(g, this);
    }
}

unsafe fn close_state(g: *mut c_void, this: u64, st: &mut WatchState) {
    unsafe {
        st.watch.close();
        st.queue.clear();
        settle_next(g, st);
        refresh(g, this, st);
    }
}

/// Closes every watcher of this thread's page, which is going away.
fn close_all() {
    PAGE.with(|p| p.set(p.get() + 1));
    let listened: Vec<(usize, u64)> = LISTENED.with(|l| l.borrow().values().copied().collect());
    for (g, this) in listened {
        let g = g as *mut c_void;
        // SAFETY: on the JS thread; `this` is protected while it is in `LISTENED`.
        unsafe {
            if let Ok(st) = watch_state(g, this) {
                close_state(g, this, st);
            }
        }
    }
    let made = MADE.with(|m| std::mem::take(&mut *m.borrow_mut()));
    for watch in made.iter().filter_map(Weak::upgrade) {
        watch.close();
    }
}

std_fn!(fn watcher_close(g, args) {
    let this = args.this().0;
    let st = watch_state(g, this)?;
    close_state(g, this, st);
    Ok(UNDEF)
});

std_fn!(fn watcher_next(g, args) {
    let this = args.this().0;
    let st = watch_state(g, this)?;
    let (promise, settler) = host::deferred(g);
    st.waiting.push_back(settler);
    st.iterating = true;
    settle_next(g, st);
    refresh(g, this, st);
    Ok(promise)
});

std_fn!(fn watcher_return(g, args) {
    let this = args.this().0;
    let st = watch_state(g, this)?;
    close_state(g, this, st);
    Ok(host::resolved(g, step(g, args.arg(0).0, true)))
});

std_fn!(fn watcher_self(_g, args) { Ok(args.this().0) });

unsafe fn handler(g: *mut c_void, this: u64, name: &'static str) -> u64 {
    unsafe {
        let v = support::slot_get(g, this, name);
        if events::is_callable(g, v) {
            v
        } else {
            NULL
        }
    }
}

unsafe fn set_handler(g: *mut c_void, this: u64, name: &'static str, v: u64) -> Js<u64> {
    unsafe {
        let st = watch_state(g, this)?;
        support::slot_set(
            g,
            this,
            name,
            if events::is_callable(g, v) { v } else { NULL },
        );
        refresh(g, this, st);
        Ok(UNDEF)
    }
}

std_fn!(fn get_onchange(g, args) { Ok(handler(g, args.this().0, "onchange")) });
std_fn!(fn set_onchange(g, args) { set_handler(g, args.this().0, "onchange", args.arg(0).0) });
std_fn!(fn get_onerror(g, args) { Ok(handler(g, args.this().0, "onerror")) });
std_fn!(fn set_onerror(g, args) { set_handler(g, args.this().0, "onerror", args.arg(0).0) });

/// `EventTarget`'s own method on this watcher, then whether it is still listened to.
unsafe fn listeners(g: *mut c_void, this: u64, method: &str, args: &[u64]) -> Js<u64> {
    unsafe {
        let target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
        if let Err(e) = call(g, get(g, target, method), this, args) {
            glue::rjs_throw(g, e);
            return Err(Thrown);
        }
        let st = watch_state(g, this)?;
        refresh(g, this, st);
        Ok(UNDEF)
    }
}

std_fn!(fn watcher_listen(g, args) {
    listeners(g, args.this().0, "addEventListener", &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

std_fn!(fn watcher_unlisten(g, args) {
    listeners(g, args.this().0, "removeEventListener", &[args.arg(0).0, args.arg(1).0, args.arg(2).0])
});

std_fn!(fn fs_watch(g, args) {
    let what = "fs.watch";
    let (v, bag) = (args.arg(0).0, args.arg(1).0);
    Ok(live::promised(g, || {
        let given = live::path_arg(g, v, what, "the path")?;
        let recursive = live::flag(g, bag, "recursive")?;
        let page = PAGE.with(|p| p.get());
        let owner = live::owner(g);
        Ok(live::run(g, what, None, move |c| arm_with(c, &given, recursive, c.grants.isolate.as_ref().map(|_| c.grants.clone()), owner).map(|w| Armed(Some(w))), move |g, armed| unsafe {
            let watch = armed.take();
            if PAGE.with(|p| p.get()) != page {
                watch.close();
                let f = Failure::new(
                    "AbortError",
                    "ECANCELED",
                    format!("{what}: the page reloaded before the watch was set"),
                );
                return Ok(host::rejected_with(g, f.to_js(g)));
            }
            MADE.with(|m| {
                let mut m = m.borrow_mut();
                m.retain(|w| w.strong_count() > 0);
                m.push(Arc::downgrade(&watch));
            });
            Ok(watch_state_new(g, WatchState {
                watch,
                protected: false,
                iterating: false,
                queue: VecDeque::new(),
                waiting: VecDeque::new(),
            }))
        }))
    }))
});

pub(super) const WATCH: (&str, HostFn) = ("watch", fs_watch);

/// The thread's watches stop; no JS runs, so nothing that waits on one is settled.
pub(super) fn forget_thread() {
    PAGE.with(|p| p.set(p.get() + 1));
    LISTENED.with(|l| l.borrow_mut().clear());
    let made = MADE.with(|m| std::mem::take(&mut *m.borrow_mut()));
    for watch in made.iter().filter_map(Weak::upgrade) {
        watch.close();
    }
}

/// [`forget_thread`] for the watches of context `g`, which is going away.
pub(super) fn forget_context(g: *mut c_void, owner: ContextId) {
    LISTENED.with(|l| l.borrow_mut().retain(|_, (at, _)| *at != g as usize));
    let made = MADE.with(|m| {
        let mut m = m.borrow_mut();
        m.retain(|w| w.strong_count() > 0);
        let (theirs, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *m)
            .into_iter()
            .partition(|w| w.upgrade().is_some_and(|w| w.owner == owner));
        *m = rest;
        theirs
    });
    for watch in made.iter().filter_map(Weak::upgrade) {
        watch.close();
    }
}

pub(super) unsafe fn install(g: *mut c_void, profile: crate::stdlib::Profile) {
    unsafe {
        let event_target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
        let class = support::class(
            g,
            &ClassSpec {
                name: "FileWatcher",
                arity: 0,
                construct: None,
                parent_proto: event_target,
                methods: &[
                    ("close", 0, watcher_close),
                    ("next", 0, watcher_next),
                    ("return", 1, watcher_return),
                    ("addEventListener", 2, watcher_listen),
                    ("removeEventListener", 2, watcher_unlisten),
                ],
                getters: &[],
                accessors: &[
                    ("onchange", get_onchange, set_onchange),
                    ("onerror", get_onerror, set_onerror),
                ],
            },
        );
        super::symbol_method(
            g,
            class.proto,
            "asyncIterator",
            "[Symbol.asyncIterator]",
            watcher_self,
        );
        super::symbol_method(g, class.proto, "dispose", "[Symbol.dispose]", watcher_close);
    }
    if profile == crate::stdlib::Profile::Main {
        crate::js::on_reload(|_| close_all());
        crate::js::on_shutdown(|_| close_all());
    }
}
