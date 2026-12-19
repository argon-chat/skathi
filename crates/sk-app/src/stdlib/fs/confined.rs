#[cfg(feature = "fs")]
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

#[cfg(feature = "fs")]
use cap_fs_ext::OpenOptionsFollowExt;
use cap_primitives::fs;
#[cfg(feature = "fs")]
use cap_primitives::fs::FollowSymlinks;

#[cfg(feature = "fs")]
use super::access::Check;
#[cfg(feature = "fs")]
use super::error::{Access, Failure};
#[cfg(feature = "fs")]
use super::ops::{self, Open};

pub(super) struct Entry {
    pub parent: File,
    pub name: PathBuf,
}

impl Entry {
    pub fn at(path: &Path) -> io::Result<Self> {
        let parent = path.parent().unwrap_or(path);
        let mut components = parent.components().peekable();
        let mut base = PathBuf::new();
        while let Some(c @ (Component::Prefix(_) | Component::RootDir)) = components.peek() {
            base.push(c.as_os_str());
            components.next();
        }
        if !base.is_absolute() {
            return Err(io::Error::other(
                "Expected an absolute canonical filesystem path",
            ));
        }
        let mut dir = fs::open_ambient_dir(&base, cap_primitives::ambient_authority())?;
        // The policy has already resolved links. Walk those canonical names without following
        // a replacement link, then keep the parent handle through the operation on the leaf.
        for component in components {
            let Component::Normal(name) = component else {
                return Err(io::Error::other("Invalid canonical path component"));
            };
            dir = fs::open_dir_nofollow(&dir, Path::new(name))?;
        }
        Ok(Self {
            parent: dir,
            name: path.file_name().unwrap_or_else(|| ".".as_ref()).into(),
        })
    }

    pub fn dir(&self) -> io::Result<File> {
        fs::open_dir_nofollow(&self.parent, &self.name)
    }
}

pub(crate) fn prepare_owned(root: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    for ancestor in root.ancestors() {
        match Entry::at(ancestor).and_then(|entry| entry.dir()) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing.push(ancestor),
            Err(error) => return Err(error),
        }
    }
    let options = fs::DirOptions::new();
    #[cfg(unix)]
    let options = {
        use fs::DirBuilderExt;
        let mut options = options;
        options.mode(0o700);
        options
    };
    for path in missing.into_iter().rev() {
        let entry = Entry::at(path)?;
        match fs::create_dir(&entry.parent, &entry.name, &options) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                entry.dir()?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(feature = "fs")]
impl Entry {
    pub fn open(&self, how: Open) -> io::Result<File> {
        let mut o = fs::OpenOptions::new();
        o.follow(FollowSymlinks::No);
        match how {
            Open::Read => o.read(true),
            Open::Write { new } => o.write(true).create(!new).create_new(new),
            Open::Append => o.append(true).create(true),
            Open::Handle {
                read,
                write,
                append,
                create,
                new,
            } => o
                .read(read)
                .write(write && !append)
                .append(append)
                .create(create && !new)
                .create_new(new),
        };
        #[cfg(unix)]
        {
            use fs::OpenOptionsExt;
            o.custom_flags(libc::O_NONBLOCK);
        }
        fs::open(&self.parent, &self.name, &o)
    }

    /// The leaf opened again with its reparse point processed, relative to the held parent: a
    /// cloud placeholder or a deduplicated file the system fills in. One name, no `..`.
    #[cfg(windows)]
    pub fn open_processed(&self, how: Open) -> io::Result<File> {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        #[repr(C)]
        struct UnicodeString {
            length: u16,
            maximum_length: u16,
            buffer: *const u16,
        }
        #[repr(C)]
        struct ObjectAttributes {
            length: u32,
            root_directory: *mut c_void,
            object_name: *const UnicodeString,
            attributes: u32,
            security_descriptor: *mut c_void,
            security_quality_of_service: *mut c_void,
        }
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtCreateFile(
                handle: *mut *mut c_void,
                access: u32,
                attributes: *const ObjectAttributes,
                status: *mut [usize; 2],
                allocation: *const i64,
                file_attributes: u32,
                share: u32,
                disposition: u32,
                options: u32,
                ea: *const c_void,
                ea_length: u32,
            ) -> i32;
            fn RtlNtStatusToDosError(status: i32) -> u32;
        }
        const FILE_GENERIC_READ: u32 = 0x0012_0089;
        const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
        const FILE_WRITE_DATA: u32 = 0x0002;
        const SHARE_ALL: u32 = 0x7;
        const FILE_OPEN: u32 = 1;
        const FILE_OVERWRITE: u32 = 4;
        const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
        const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
        const OBJ_CASE_INSENSITIVE: u32 = 0x40;
        let name: Vec<u16> = self.name.as_os_str().encode_wide().collect();
        if name.is_empty()
            || name.len() > usize::from(u16::MAX / 2)
            || name
                .iter()
                .any(|&c| c == u16::from(b'\\') || c == u16::from(b'/'))
            || self.name == Path::new("..")
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let append = FILE_GENERIC_WRITE & !FILE_WRITE_DATA;
        let (access, disposition) = match how {
            Open::Read => (FILE_GENERIC_READ, FILE_OPEN),
            Open::Write { .. } => (FILE_GENERIC_WRITE, FILE_OVERWRITE),
            Open::Append => (append, FILE_OPEN),
            Open::Handle {
                read,
                write,
                append: appends,
                ..
            } => (
                (if read { FILE_GENERIC_READ } else { 0 })
                    | match (write, appends) {
                        (_, true) => append,
                        (true, false) => FILE_GENERIC_WRITE,
                        (false, false) => 0,
                    },
                FILE_OPEN,
            ),
        };
        let bytes = (name.len() * 2) as u16;
        let object_name = UnicodeString {
            length: bytes,
            maximum_length: bytes,
            buffer: name.as_ptr(),
        };
        let attributes = ObjectAttributes {
            length: size_of::<ObjectAttributes>() as u32,
            root_directory: self.parent.as_raw_handle(),
            object_name: &object_name,
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: std::ptr::null_mut(),
            security_quality_of_service: std::ptr::null_mut(),
        };
        let mut handle = std::ptr::null_mut();
        let mut status_block = [0usize; 2];
        // SAFETY: every pointer refers to a live local of the right layout; the parent handle is
        // open for the call, and a returned handle is owned by the File made from it.
        let status = unsafe {
            NtCreateFile(
                &mut handle,
                access,
                &attributes,
                &mut status_block,
                std::ptr::null(),
                0,
                SHARE_ALL,
                disposition,
                FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE,
                std::ptr::null(),
                0,
            )
        };
        if status < 0 {
            // SAFETY: a plain conversion of a status code.
            let code = unsafe { RtlNtStatusToDosError(status) };
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        // SAFETY: NtCreateFile succeeded and returned a handle nothing else owns.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    pub fn stat(&self) -> io::Result<fs::Metadata> {
        fs::stat(&self.parent, &self.name, FollowSymlinks::No)
    }

    pub fn create_dir(&self) -> io::Result<()> {
        fs::create_dir(&self.parent, &self.name, &fs::DirOptions::new())
    }

    /// Removes a file, a link or an empty folder.
    pub fn remove(&self) -> io::Result<()> {
        let meta = self.stat()?;
        if meta.is_dir() {
            fs::remove_dir(&self.parent, &self.name)
        } else {
            #[cfg(windows)]
            {
                use fs::MetadataExt;
                const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
                if meta.is_symlink() && meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
                    return fs::remove_dir(&self.parent, &self.name);
                }
            }
            fs::remove_file(&self.parent, &self.name)
        }
    }

    pub fn rename(&self, to: &Entry, overwrite: bool) -> io::Result<()> {
        if overwrite {
            return fs::rename(&self.parent, &self.name, &to.parent, &to.name);
        }
        #[cfg(windows)]
        {
            // cap-primitives directory handles deny DELETE sharing while MoveFileExW uses their names.
            let path = |e: &Entry| {
                super::access::held_path(&e.parent)
                    .map(|p| p.join(&e.name))
                    .ok_or_else(|| io::Error::other("The directory handle has no path"))
            };
            ops::rename_new(&path(self)?, &path(to)?)
        }
        #[cfg(unix)]
        {
            let (from, dest) = (self.c_name()?, to.c_name()?);
            let e = match self.rename_exclusive(&from, to, &dest) {
                Ok(()) => return Ok(()),
                Err(e) => e,
            };
            if !matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
            ) {
                return Err(e);
            }
            self.link_then_unlink(&from, to, &dest)
        }
    }

    #[cfg(unix)]
    pub(super) fn c_name(&self) -> io::Result<std::ffi::CString> {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::ffi::CString::new(self.name.as_os_str().as_bytes())?)
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn rename_exclusive(
        &self,
        from: &std::ffi::CStr,
        to: &Entry,
        dest: &std::ffi::CStr,
    ) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        // SAFETY: both directory descriptors and NUL-terminated names outlive the call.
        let r = unsafe {
            libc::renameat2(
                self.parent.as_raw_fd(),
                from.as_ptr(),
                to.parent.as_raw_fd(),
                dest.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(target_os = "macos")]
    fn rename_exclusive(
        &self,
        from: &std::ffi::CStr,
        to: &Entry,
        dest: &std::ffi::CStr,
    ) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        // SAFETY: both directory descriptors and NUL-terminated names outlive the call.
        let r = unsafe {
            libc::renameatx_np(
                self.parent.as_raw_fd(),
                from.as_ptr(),
                to.parent.as_raw_fd(),
                dest.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(all(
        unix,
        not(any(target_os = "linux", target_os = "android", target_os = "macos"))
    ))]
    fn rename_exclusive(
        &self,
        _: &std::ffi::CStr,
        _: &Entry,
        _: &std::ffi::CStr,
    ) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::ENOSYS))
    }

    /// A rename that keeps an existing target, where the file system has no exclusive rename: a
    /// hard link fails where the name is taken. A folder has none, and looking first would race.
    #[cfg(unix)]
    pub(super) fn link_then_unlink(
        &self,
        from: &std::ffi::CStr,
        to: &Entry,
        dest: &std::ffi::CStr,
    ) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        if self.stat()?.is_dir() {
            return Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP));
        }
        let (a, b) = (self.parent.as_raw_fd(), to.parent.as_raw_fd());
        // SAFETY: both directory descriptors and NUL-terminated names outlive the calls.
        unsafe {
            if libc::linkat(a, from.as_ptr(), b, dest.as_ptr(), 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::unlinkat(a, from.as_ptr(), 0) != 0 {
                let e = io::Error::last_os_error();
                libc::unlinkat(b, dest.as_ptr(), 0);
                return Err(e);
            }
        }
        Ok(())
    }
}

#[cfg(feature = "fs")]
pub(super) struct AtomicWrite {
    target: Entry,
    temporary: Entry,
    parent_path: PathBuf,
    pub file: File,
    exclusive: bool,
    committed: bool,
}

#[cfg(feature = "fs")]
impl AtomicWrite {
    /// The temporary file goes beside `path`, so the isolate must be able to write that folder.
    pub fn new(check: &Check, path: &Path, given: &Path, exclusive: bool) -> Result<Self, Failure> {
        let io = ops::io_err(check, Access::Write, given);
        let parent_path = path.parent().unwrap_or(path).to_owned();
        let name = format!(".skathi-{}.tmp", uuid::Uuid::new_v4());
        let beside = super::access::Resolved {
            existing: parent_path.components().count(),
            path: parent_path.join(&name),
        };
        if check.allow(given, &beside, Access::Write).is_err() {
            return Err(Failure::new(
                "NotAllowedError",
                "EFORBIDDEN",
                format!(
                    "{}: an atomic write of {:?} makes a temporary file in its folder, which the isolate may not write; grant the folder, or write without atomic",
                    check.what,
                    given.to_string_lossy()
                ),
            )
            .at(given));
        }
        let target = Entry::at(path).map_err(&io)?;
        let temporary = Entry {
            parent: target.parent.try_clone().map_err(&io)?,
            name: name.into(),
        };
        let file = temporary.open(Open::Write { new: true }).map_err(&io)?;
        Ok(Self {
            target,
            temporary,
            parent_path,
            file,
            exclusive,
            committed: false,
        })
    }

    pub fn close(mut self) -> io::Result<()> {
        self.file.sync_all()?;
        if super::access::held_path(&self.target.parent).as_ref() != Some(&self.parent_path)
            || ops::identity(&self.temporary.open(Open::Read)?)? != ops::identity(&self.file)?
        {
            return Err(io::Error::other(
                "The destination folder or temporary file changed during the atomic write",
            ));
        }
        self.temporary.rename(&self.target, !self.exclusive)?;
        self.committed = true;
        Ok(())
    }
}

#[cfg(feature = "fs")]
impl Drop for AtomicWrite {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temporary.parent, &self.temporary.name);
        }
    }
}

/// The deepest a recursive copy or remove of an isolate goes, so a hostile tree cannot exhaust a
/// worker's stack or hold a handle per level without end.
#[cfg(feature = "fs")]
pub(super) const MOST_DEPTH: usize = 256;

#[cfg(feature = "fs")]
fn too_deep(check: &Check, given: &Path) -> Failure {
    ops::coded(
        check,
        "ENAMETOOLONG",
        Access::Write,
        given,
        "the folders are nested more than 256 deep; work on the inner folders one by one",
    )
}

#[cfg(feature = "fs")]
fn gone(check: &Check) -> Failure {
    Failure::new(
        "AbortError",
        "ECANCELED",
        format!(
            "{}: the isolate ended while the call ran; the rest was not done",
            check.what
        ),
    )
}

#[cfg(feature = "fs")]
fn kind_of(t: &fs::FileType) -> ops::Kind {
    if t.is_symlink() {
        ops::Kind::Symlink
    } else if t.is_dir() {
        ops::Kind::Directory
    } else if t.is_file() {
        ops::Kind::File
    } else {
        ops::Kind::Other
    }
}

#[cfg(feature = "fs")]
struct Level {
    dir: File,
    names: std::vec::IntoIter<(OsString, ops::Kind)>,
    from: PathBuf,
    to: PathBuf,
    target: File,
}

/// Copies the folder `from` into `to`, walking both through held handles one level at a time.
#[cfg(feature = "fs")]
pub(super) fn copy_tree(
    check: &Check,
    from: &Path,
    to: &Path,
    overwrite: bool,
) -> Result<(), Failure> {
    let source = check.target(from, Access::Read)?;
    let dest = check.target(to, Access::Write)?;
    if source.path != from || dest.path != to {
        return Err(ops::coded(
            check,
            "ELOOP",
            Access::Write,
            to,
            "a link was put in its place",
        ));
    }
    let read = |at: &Path| ops::io_err(check, Access::Read, at);
    let write = |at: &Path| ops::io_err(check, Access::Write, at);
    let dir = Entry::at(from).and_then(|e| e.dir()).map_err(read(from))?;
    check.opened(&dir, from, Access::Read)?;
    let target = made_dir(check, &Entry::at(to).map_err(write(to))?, to, overwrite)?;
    let mut levels = vec![Level {
        names: list(&dir).map_err(read(from))?.into_iter(),
        dir,
        from: from.to_owned(),
        to: to.to_owned(),
        target,
    }];
    loop {
        let depth = levels.len();
        let Some(level) = levels.last_mut() else {
            break;
        };
        let Some((name, kind)) = level.names.next() else {
            levels.pop();
            continue;
        };
        if !check.alive() {
            return Err(gone(check));
        }
        let (source, dest) = (level.from.join(&name), level.to.join(&name));
        let inside = |parent: &File| -> io::Result<Entry> {
            Ok(Entry {
                parent: parent.try_clone()?,
                name: name.clone().into(),
            })
        };
        match kind {
            ops::Kind::Directory => {
                if depth >= MOST_DEPTH {
                    return Err(too_deep(check, &source));
                }
                let dir =
                    fs::open_dir_nofollow(&level.dir, Path::new(&name)).map_err(read(&source))?;
                check.opened(&dir, &source, Access::Read)?;
                let entry = inside(&level.target).map_err(write(&dest))?;
                let target = made_dir(check, &entry, &dest, overwrite)?;
                let names = list(&dir).map_err(read(&source))?.into_iter();
                levels.push(Level {
                    dir,
                    names,
                    from: source,
                    to: dest,
                    target,
                });
            }
            ops::Kind::File => {
                let from = inside(&level.dir).map_err(read(&source))?;
                let to = inside(&level.target).map_err(write(&dest))?;
                copy_file(check, (&from, &source), (&to, &dest), overwrite)?;
            }
            _ => {
                return Err(ops::coded(
                    check,
                    "ENOTSUP",
                    Access::Read,
                    &source,
                    "a recursive copy takes only files and folders",
                ));
            }
        }
    }
    Ok(())
}

/// The folder `entry` names, made unless `overwrite` lets an existing one take the copy.
#[cfg(feature = "fs")]
fn made_dir(check: &Check, entry: &Entry, given: &Path, overwrite: bool) -> Result<File, Failure> {
    let write = ops::io_err(check, Access::Write, given);
    match entry.create_dir() {
        Err(e) if overwrite && e.kind() == io::ErrorKind::AlreadyExists => {}
        made => made.map_err(&write)?,
    }
    let dir = entry.dir().map_err(&write)?;
    check.opened(&dir, given, Access::Write)?;
    Ok(dir)
}

#[cfg(feature = "fs")]
fn copy_file(
    check: &Check,
    (from, source): (&Entry, &Path),
    (to, dest): (&Entry, &Path),
    overwrite: bool,
) -> Result<(), Failure> {
    let write = ops::io_err(check, Access::Write, dest);
    let mut input = from
        .open(Open::Read)
        .map_err(ops::io_err(check, Access::Read, source))?;
    check.opened(&input, source, Access::Read)?;
    let mut output = to.open(Open::Write { new: !overwrite }).map_err(&write)?;
    check.opened(&output, dest, Access::Write)?;
    if ops::identity(&input).map_err(&write)? == ops::identity(&output).map_err(&write)? {
        return Err(ops::coded(
            check,
            "EINVAL",
            Access::Write,
            dest,
            "it is the same file as the source, which copying would empty",
        ));
    }
    let copied = output
        .set_len(0)
        .and_then(|()| io::copy(&mut input, &mut output))
        .and_then(|_| output.set_permissions(input.metadata()?.permissions()));
    if let Err(e) = copied {
        if !overwrite {
            drop(output);
            let _ = to.remove();
        }
        return Err(write(e));
    }
    Ok(())
}

/// Removes the folder `entry` and everything in it, one level at a time.
#[cfg(feature = "fs")]
pub(super) fn remove_tree(check: &Check, entry: Entry, given: &Path) -> Result<(), Failure> {
    struct Doomed {
        dir: File,
        names: std::vec::IntoIter<(OsString, ops::Kind)>,
        at: Entry,
    }
    let io = ops::io_err(check, Access::Write, given);
    let dir = entry.dir().map_err(&io)?;
    let mut levels = vec![Doomed {
        names: list(&dir).map_err(&io)?.into_iter(),
        dir,
        at: entry,
    }];
    while let Some(level) = levels.last_mut() {
        if !check.alive() {
            return Err(gone(check));
        }
        let Some((name, kind)) = level.names.next() else {
            let done = levels.pop().expect("a level is open");
            drop(done.dir);
            fs::remove_dir(&done.at.parent, &done.at.name).map_err(&io)?;
            continue;
        };
        let child = Entry {
            parent: level.dir.try_clone().map_err(&io)?,
            name: name.into(),
        };
        if kind != ops::Kind::Directory {
            child.remove().map_err(&io)?;
            continue;
        }
        if levels.len() >= MOST_DEPTH {
            return Err(too_deep(check, given));
        }
        let dir = child.dir().map_err(&io)?;
        levels.push(Doomed {
            names: list(&dir).map_err(&io)?.into_iter(),
            dir,
            at: child,
        });
    }
    Ok(())
}

#[cfg(feature = "fs")]
pub(super) fn stat(path: &Path, follow: bool) -> io::Result<ops::Info> {
    let m = Entry::at(path)?.stat()?;
    if follow && m.is_symlink() {
        return Err(io::Error::other("The entry changed during the operation"));
    }
    let kind = if m.is_symlink() {
        ops::Kind::Symlink
    } else if m.is_dir() {
        ops::Kind::Directory
    } else if m.is_file() {
        ops::Kind::File
    } else {
        ops::Kind::Other
    };
    Ok(ops::Info {
        kind,
        size: m.len(),
        readonly: m.permissions().readonly(),
        modified: ops::millis(m.modified().map(|t| t.into_std())).unwrap_or(0.0),
        created: ops::millis(m.created().map(|t| t.into_std())),
        accessed: ops::millis(m.accessed().map(|t| t.into_std())),
    })
}

#[cfg(feature = "fs")]
pub(super) fn list(dir: &File) -> io::Result<Vec<(OsString, ops::Kind)>> {
    fs::read_base_dir(dir)?
        .map(|e| {
            let e = e?;
            Ok((e.file_name(), kind_of(&e.file_type()?)))
        })
        .collect()
}

#[cfg(feature = "fs")]
pub(super) fn create_dir(check: &Check, path: &Path, recursive: bool) -> Result<(), Failure> {
    let make = |p: &Path| Entry::at(p).and_then(|e| e.create_dir());
    if recursive {
        let mut missing = Vec::new();
        for p in path.ancestors() {
            match Entry::at(p).and_then(|e| e.dir()) {
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    check.target(p, Access::Write)?;
                    missing.push(p);
                }
                Err(e) => return Err(ops::io_err(check, Access::Write, p)(e)),
            }
        }
        for p in missing.into_iter().rev() {
            match make(p) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    Entry::at(p).and_then(|e| e.dir()).map_err(ops::io_err(
                        check,
                        Access::Write,
                        p,
                    ))?;
                }
                made => made.map_err(ops::io_err(check, Access::Write, p))?,
            }
        }
        Ok(())
    } else {
        make(path).map_err(ops::io_err(check, Access::Write, path))
    }
}
