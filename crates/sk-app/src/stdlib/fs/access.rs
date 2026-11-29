//! Whether a call may touch a path. Without the disk: the path is absolute, its names are names,
//! and a network share is one a root is on. Then on a worker: the path is walked from the root,
//! each link replaced by its target, and the result compared, component by component, with roots
//! resolved the same way at that moment.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::dirs;
use super::error::{self, Access, Failure};
use crate::permissions::{canonical, plain};

/// Links followed in one walk before it is `ELOOP`, as Linux counts.
const MAX_LINKS: u32 = 40;

#[derive(Clone)]
pub(crate) struct Grants {
    /// The app's own folders: read and write without a permission.
    pub own: Vec<PathBuf>,
    /// Folders the host keeps: closed whatever the permissions say, except the own ones.
    pub host: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
    /// Also readable.
    pub write: Vec<PathBuf>,
    pub embedded: bool,
}

impl Grants {
    /// The roots as written: enough for the check that needs no disk.
    pub fn listed() -> Grants {
        let permissions = crate::permissions::current();
        let expand = |list: &[String]| {
            list.iter()
                .filter_map(|entry| dirs::expand(entry))
                .filter(|p| p.is_absolute())
                .collect()
        };
        Grants {
            own: dirs::layout()
                .map(|l| l.all().map(Path::to_path_buf).to_vec())
                .unwrap_or_default(),
            host: Vec::new(),
            read: expand(&permissions.fs_read),
            write: expand(&permissions.fs_write),
            embedded: crate::embed::active(),
        }
    }

    /// With the host's folders, which a worker computes.
    pub fn current() -> Grants {
        Grants {
            host: dirs::host_roots(),
            ..Grants::listed()
        }
    }

    fn written(&self) -> impl Iterator<Item = &PathBuf> {
        self.own.iter().chain(&self.read).chain(&self.write)
    }
}

/// A path with every link replaced: its first `existing` components are on disk as written there,
/// the rest are not there yet.
#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    pub path: PathBuf,
    pub existing: usize,
}

impl Resolved {
    pub fn exists(&self) -> bool {
        self.existing == self.path.components().count()
    }
}

enum Part {
    Name(OsString),
    Up,
}

fn split(path: &Path) -> (PathBuf, Vec<Part>) {
    let mut base = PathBuf::new();
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => base.push(c.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => parts.push(Part::Up),
            Component::Normal(n) => parts.push(Part::Name(n.to_os_string())),
        }
    }
    (base, parts)
}

fn same_name(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// `root` or something under it. Names on disk compare exactly, since both sides carry them as
/// the disk has them; a name on disk on one side only is another entry (a case-sensitive folder
/// can hold both); names on neither side compare as the file system would.
pub(crate) fn covers(root: &Resolved, p: &Resolved) -> bool {
    let r: Vec<Component> = root.path.components().collect();
    let q: Vec<Component> = p.path.components().collect();
    q.len() >= r.len()
        && r.iter().zip(&q).enumerate().all(|(i, (a, b))| {
            if matches!(a, Component::Prefix(_)) {
                return same_name(a.as_os_str(), b.as_os_str());
            }
            match (i < root.existing, i < p.existing) {
                (true, true) => a == b,
                (false, false) => same_name(a.as_os_str(), b.as_os_str()),
                _ => false,
            }
        })
}

#[cfg(windows)]
fn share_of(path: &Path) -> Option<(String, String)> {
    use std::path::Prefix;
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => Some((
                server.to_string_lossy().to_lowercase(),
                share.to_string_lossy().to_lowercase(),
            )),
            _ => None,
        },
        _ => None,
    }
}

enum Shape {
    Fine,
    Bad(String),
    Network,
}

/// The rules that need no disk. A network path is refused here, before anything could open a
/// connection to the server and hand it the user's NTLM response.
fn shape(path: &Path, grants: &Grants) -> Shape {
    if path.as_os_str().to_string_lossy().contains('\0') {
        return Shape::Bad("has a NUL character".into());
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let mut parts = path.components();
        let absolute = match (parts.next(), parts.next()) {
            (Some(Component::Prefix(p)), Some(Component::RootDir)) => match p.kind() {
                Prefix::Disk(_) => true,
                Prefix::UNC(server, _) if server != "?" && server != "." => {
                    let share = share_of(path);
                    if !grants
                        .written()
                        .any(|root| share.is_some() && share_of(root) == share)
                    {
                        return Shape::Network;
                    }
                    true
                }
                _ => {
                    return Shape::Bad(
                        r"is a device path; write a drive path such as C:\folder\file".into(),
                    )
                }
            },
            _ => false,
        };
        if !absolute {
            return Shape::Bad(
                r"is not absolute; build it from dirs, e.g. Path.join(dirs.data, name)".into(),
            );
        }
        for c in path.components() {
            if let Component::Normal(name) = c {
                let name = name.to_string_lossy();
                if sk_desktop::fs::check_name(&name).is_err() {
                    return Shape::Bad(format!(
                        "has the name {name:?}, which Windows does not take as a file name: a device name, a stream after \":\", a trailing dot or space, or one of < > \" | ? *"
                    ));
                }
            }
        }
        Shape::Fine
    }
    #[cfg(not(windows))]
    {
        let _ = grants;
        if path.has_root() {
            Shape::Fine
        } else {
            Shape::Bad(
                "is not absolute; build it from dirs, e.g. Path.join(dirs.data, name)".into(),
            )
        }
    }
}

/// A suggestion for sk.config.json: the path under `$HOME` when it is there.
fn listed_form(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if let Some(home) = &dirs::user().home {
        let home = home.to_string_lossy().replace('\\', "/");
        let under = if cfg!(windows) {
            text.to_lowercase().starts_with(&home.to_lowercase())
        } else {
            text.starts_with(&home)
        };
        if under && (text.len() == home.len() || text[home.len()..].starts_with('/')) {
            return format!("$HOME{}", &text[home.len()..]);
        }
    }
    text
}

/// A walk that stopped: the failure, and the path as far as it got with the rest put on lexically.
pub(crate) struct Unresolved {
    pub failure: Failure,
    pub partial: Resolved,
}

struct Roots {
    own: Vec<Resolved>,
    host: Vec<Resolved>,
    read: Vec<Resolved>,
    write: Vec<Resolved>,
}

pub(crate) struct Check<'a> {
    pub what: &'a str,
    pub grants: &'a Grants,
    roots: std::cell::OnceCell<Roots>,
}

/// `cur` as it is on disk, then `tail` and the parts not walked yet, without the disk.
fn settle(cur: &Path, mut tail: Vec<OsString>, rest: impl IntoIterator<Item = Part>) -> Resolved {
    let (mut path, existing) = match canonical(cur) {
        Ok(p) => {
            let n = p.components().count();
            (p, n)
        }
        Err(_) => (dirs::lexical(cur), 0),
    };
    let mut existing = existing;
    for part in rest {
        match part {
            Part::Name(n) => tail.push(n),
            Part::Up => {
                if tail.pop().is_none() && path.pop() {
                    existing = existing.min(path.components().count());
                }
            }
        }
    }
    path.extend(tail);
    Resolved { path, existing }
}

#[derive(Debug, PartialEq, Eq)]
enum Why {
    Host,
    NotListed,
}

impl<'a> Check<'a> {
    pub fn new(what: &'a str, grants: &'a Grants) -> Check<'a> {
        Check {
            what,
            grants,
            roots: std::cell::OnceCell::new(),
        }
    }

    fn forbidden(&self, given: &Path, access: Access, why: Why) -> Failure {
        let what = self.what;
        let shown = given.to_string_lossy();
        let message = match why {
            Why::Host => format!(
                "{what}: {shown:?} is in a folder the host keeps for itself (storage, caches, the WebView profile), which no permission opens; keep the app's files in dirs.data, dirs.config, dirs.cache, dirs.logs or dirs.temp"
            ),
            Why::NotListed if self.grants.embedded => {
                let method = match access {
                    Access::Read => "allow_fs_read",
                    Access::Write => "allow_fs_write",
                };
                format!(
                    "{what}: {shown:?} is not allowed by the program this app is embedded in; it allows paths with Builder::{method}"
                )
            }
            Why::NotListed => {
                let key = match access {
                    Access::Read => "read",
                    Access::Write => "write",
                };
                format!(
                    "{what}: {shown:?} is not covered by \"permissions.fs\" of sk.config.json; add \"permissions\": {{ \"fs\": {{ \"{key}\": [{:?}] }} }}",
                    listed_form(given)
                )
            }
        };
        Failure::new("NotAllowedError", "EFORBIDDEN", message).at(given)
    }

    /// The check without the disk, on the JS thread: the path as the call will use it.
    pub fn path(&self, text: &str) -> Result<PathBuf, Failure> {
        let path = PathBuf::from(text);
        match shape(&path, self.grants) {
            Shape::Fine => Ok(path),
            Shape::Bad(why) => Err(Failure::argument(
                "TypeError",
                format!("{}: {text:?} {why}", self.what),
            )),
            Shape::Network => Err(Failure::new(
                "NotAllowedError",
                "EFORBIDDEN",
                format!(
                    "{}: {text:?} is on a network share no entry of \"permissions.fs\" names; list a path on that share to reach it",
                    self.what
                ),
            )
            .at(&path)),
        }
    }

    /// `path` with every link replaced, without deciding anything. A path under a file walks like
    /// a missing one, so every platform answers "not there" for it.
    pub fn resolve(&self, path: &Path) -> Result<Resolved, Unresolved> {
        let (mut cur, parts) = split(path);
        let mut pending: VecDeque<Part> = parts.into();
        let mut tail: Vec<OsString> = Vec::new();
        let mut links = 0;
        while let Some(part) = pending.pop_front() {
            let name = match part {
                Part::Up => {
                    if tail.pop().is_none() {
                        cur.pop();
                    }
                    continue;
                }
                Part::Name(name) if !tail.is_empty() => {
                    tail.push(name);
                    continue;
                }
                Part::Name(name) => name,
            };
            let candidate = cur.join(&name);
            let stop = |failure: Failure, pending: VecDeque<Part>| Unresolved {
                failure,
                partial: settle(&cur, vec![name.clone()], pending),
            };
            match std::fs::symlink_metadata(&candidate) {
                Ok(m) if m.file_type().is_symlink() => {
                    links += 1;
                    if links > MAX_LINKS {
                        let failure = error::from_code(
                            "ELOOP",
                            None,
                            Access::Read,
                            self.what,
                            path,
                            "too many links in a row",
                        );
                        return Err(stop(failure, pending));
                    }
                    let target = match std::fs::read_link(&candidate) {
                        Ok(t) => plain(t),
                        Err(e) => {
                            let failure = error::from_io(&e, Access::Read, self.what, path);
                            return Err(stop(failure, pending));
                        }
                    };
                    let (base, parts) = split(&target);
                    if !base.as_os_str().is_empty() {
                        if !matches!(shape(&target, self.grants), Shape::Fine) {
                            let failure = Failure::new(
                                "NotAllowedError",
                                "EFORBIDDEN",
                                format!(
                                    "{}: {:?} goes through a link to a path the module may not reach",
                                    self.what,
                                    path.to_string_lossy(),
                                ),
                            )
                            .at(path);
                            return Err(stop(failure, pending));
                        }
                        cur = base;
                    }
                    for p in parts.into_iter().rev() {
                        pending.push_front(p);
                    }
                }
                Ok(_) => cur = candidate,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    tail.push(name)
                }
                Err(e) => {
                    let failure = error::from_io(&e, Access::Read, self.what, path);
                    return Err(stop(failure, pending));
                }
            }
        }
        match canonical(&cur) {
            Ok(on_disk) => {
                let existing = on_disk.components().count();
                let mut resolved = on_disk;
                resolved.extend(tail);
                Ok(Resolved {
                    path: resolved,
                    existing,
                })
            }
            Err(e) => Err(Unresolved {
                failure: error::from_io(&e, Access::Read, self.what, path),
                partial: settle(&cur, tail, []),
            }),
        }
    }

    fn resolve_roots(&self) -> Roots {
        let all = |list: &[PathBuf]| {
            list.iter()
                .map(|r| match self.resolve(r) {
                    Ok(r) => r,
                    Err(u) => u.partial,
                })
                .collect()
        };
        Roots {
            own: all(&self.grants.own),
            host: all(&self.grants.host),
            read: all(&self.grants.read),
            write: all(&self.grants.write),
        }
    }

    /// Resolved once per call, at the time of the call.
    fn roots(&self) -> &Roots {
        self.roots.get_or_init(|| self.resolve_roots())
    }

    fn decide(&self, p: &Resolved, access: Access) -> Result<(), Why> {
        Self::decide_in(self.roots(), p, access)
    }

    fn decide_in(roots: &Roots, p: &Resolved, access: Access) -> Result<(), Why> {
        if roots.own.iter().any(|r| covers(r, p)) {
            return Ok(());
        }
        if roots.host.iter().any(|r| covers(r, p)) {
            return Err(Why::Host);
        }
        let readable: &[Resolved] = match access {
            Access::Read => &roots.read,
            Access::Write => &[],
        };
        if roots.write.iter().chain(readable).any(|r| covers(r, p)) {
            Ok(())
        } else {
            Err(Why::NotListed)
        }
    }

    pub fn allow(&self, given: &Path, p: &Resolved, access: Access) -> Result<(), Failure> {
        self.decide(p, access)
            .map_err(|why| self.forbidden(given, access, why))
    }

    /// Whether `p` is in a folder of the host by its names alone, written or resolved, and in no
    /// folder of the app's: for a path that may be gone or spelled short by the time it is checked.
    pub fn host_by_name(&self, p: &Path) -> bool {
        let under = |root: &Path| {
            let r: Vec<Component> = root.components().collect();
            let q: Vec<Component> = p.components().collect();
            q.len() >= r.len()
                && r.iter()
                    .zip(&q)
                    .all(|(a, b)| same_name(a.as_os_str(), b.as_os_str()))
        };
        let roots = self.roots();
        let host = self.grants.host.iter().map(PathBuf::as_path);
        let in_host = host
            .chain(roots.host.iter().map(|r| r.path.as_path()))
            .any(|r| under(r));
        let own = self.grants.own.iter().map(PathBuf::as_path);
        let in_own = own
            .chain(roots.own.iter().map(|r| r.path.as_path()))
            .any(|r| under(r));
        in_host && !in_own
    }

    /// For a call that moves or removes `p` with all it holds: refused when a folder of the host
    /// is inside.
    pub fn keeps_off_host(&self, given: &Path, p: &Resolved) -> Result<(), Failure> {
        if self.roots().host.iter().any(|h| covers(p, h)) {
            return Err(self.forbidden(given, Access::Write, Why::Host));
        }
        Ok(())
    }

    /// `given` resolved. A walk that stopped is refused as the path it was headed for, so a
    /// system error never tells about a path the call may not reach.
    fn reach(&self, given: &Path, access: Access) -> Result<Resolved, Failure> {
        match self.resolve(given) {
            Ok(r) => Ok(r),
            Err(u) => {
                self.allow(given, &u.partial, access)?;
                Err(u.failure)
            }
        }
    }

    /// The file or folder `given` leads to, links followed, if the call may touch it.
    pub fn target(&self, given: &Path, access: Access) -> Result<Resolved, Failure> {
        let resolved = self.reach(given, access)?;
        self.allow(given, &resolved, access)?;
        Ok(resolved)
    }

    /// The entry `given` names in its folder, itself and not what a link there points at.
    pub fn entry(&self, given: &Path, access: Access) -> Result<Resolved, Failure> {
        let Some(Component::Normal(name)) = given.components().next_back() else {
            return Err(Failure::argument(
                "TypeError",
                format!(
                    "{}: {:?} must end with the name of an entry",
                    self.what,
                    given.to_string_lossy()
                ),
            ));
        };
        let parent = given.parent().unwrap_or(given);
        let folder = match self.resolve(parent) {
            Ok(r) => r,
            Err(u) => {
                let mut partial = u.partial;
                partial.path.push(name);
                self.allow(given, &partial, access)?;
                return Err(u.failure);
            }
        };
        let path = folder.path.join(name);
        let here = folder.exists() && std::fs::symlink_metadata(&path).is_ok();
        let entry = Resolved {
            existing: folder.existing + usize::from(here),
            path,
        };
        self.allow(given, &entry, access)?;
        Ok(entry)
    }

    /// What `file` turned out to be once open: a link swapped in after the walk is caught here.
    pub fn opened(&self, file: &File, given: &Path, access: Access) -> Result<(), Failure> {
        let Some(real) = real_path(file) else {
            return Err(Failure::new(
                "NotAllowedError",
                "EFORBIDDEN",
                format!(
                    "{}: {:?} was opened, but the system did not say where the file is, so it is not used",
                    self.what,
                    given.to_string_lossy()
                ),
            )
            .at(given));
        };
        let real = plain(real);
        let opened = Resolved {
            existing: real.components().count(),
            path: real,
        };
        // A root that was not there before the call may be the file the call just made, which
        // the roots resolved at the start do not show; they are resolved again for that.
        self.decide(&opened, access)
            .or_else(|_| Self::decide_in(&self.resolve_roots(), &opened, access))
            .map_err(|why| self.forbidden(given, access, why))
    }
}

#[cfg(windows)]
fn real_path(file: &File) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: the handle is open for the call and the buffer is as long as said.
        let n = unsafe {
            sk_windows::raw::GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                sk_windows::raw::VOLUME_NAME_DOS,
            )
        } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            return Some(OsString::from_wide(&buf[..n]).into());
        }
        buf.resize(n + 1, 0);
    }
}

#[cfg(target_os = "linux")]
fn real_path(file: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

#[cfg(target_os = "macos")]
fn real_path(file: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes into the buffer.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
        return None;
    }
    let len = buf.iter().position(|&b| b == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..len])))
}
