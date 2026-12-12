use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sk_desktop::fs::writable::{Data, Writable};
use sk_desktop::Fail;
use sk_runtime::redjs::webapi::blob::{CopyError, Range, Source};

use super::access::{covers, Check, Resolved};
use super::confined::Entry;
use super::dirs;
use super::error::{self, Access, Failure};
use crate::stdlib::memory::Region;

pub(crate) const WHOLE_LIMIT: u64 = 1 << 30;

pub(crate) enum Payload {
    Bytes(Vec<u8>),
    /// A `NativeBuffer`'s memory, lent for the write.
    Native(Region),
    Blob(Range),
}

impl Payload {
    /// The bytes copied out of JS for the call.
    pub fn copied(&self) -> usize {
        match self {
            Payload::Bytes(b) => b.len(),
            Payload::Native(_) | Payload::Blob(_) => 0,
        }
    }

    pub fn write_to(&self, out: &mut dyn Write, what: &str, given: &Path) -> Result<(), Failure> {
        let io = |e: io::Error| error::from_io(&e, Access::Write, what, given);
        match self {
            Payload::Bytes(b) => out.write_all(b).map_err(io),
            // SAFETY: the buffer is detached from JS while it is lent.
            Payload::Native(region) => out.write_all(unsafe { region.bytes() }).map_err(io),
            Payload::Blob(range) => match range.copy_into(out) {
                Ok(()) => Ok(()),
                Err(CopyError::Write(e)) => Err(io(e)),
                Err(CopyError::Read(r)) => Err(Failure {
                    name: r.name(),
                    code: Some("EIO"),
                    os_error: None,
                    path: None,
                    message: format!("{what}: the Blob could not be read: {}", r.message()),
                }),
            },
        }
    }

    pub fn len(&self) -> u64 {
        match self {
            Payload::Bytes(b) => b.len() as u64,
            Payload::Native(region) => region.len() as u64,
            Payload::Blob(range) => range.len,
        }
    }

    pub fn into_data(self) -> Data {
        match self {
            Payload::Bytes(b) => Data::Bytes(b),
            // SAFETY: as above.
            Payload::Native(region) => Data::Bytes(unsafe { region.bytes() }.to_vec()),
            Payload::Blob(range) => Data::Blob(range),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct WriteOptions {
    pub atomic: bool,
    pub exclusive: bool,
    pub sync: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Directory,
    Symlink,
    Other,
}

impl Kind {
    pub fn of(t: std::fs::FileType) -> Kind {
        if t.is_symlink() {
            Kind::Symlink
        } else if t.is_dir() {
            Kind::Directory
        } else if t.is_file() {
            Kind::File
        } else {
            Kind::Other
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::File => "file",
            Kind::Directory => "directory",
            Kind::Symlink => "symlink",
            Kind::Other => "other",
        }
    }
}

pub(crate) struct Info {
    pub kind: Kind,
    pub size: u64,
    pub modified: f64,
    pub created: Option<f64>,
    pub accessed: Option<f64>,
    pub readonly: bool,
}

pub(crate) struct Space {
    pub total: u64,
    pub free: u64,
    pub available: u64,
}

pub(super) fn millis(t: io::Result<SystemTime>) -> Option<f64> {
    let t = t.ok()?;
    Some(match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64() * 1000.0,
        Err(e) => -(e.duration().as_secs_f64() * 1000.0),
    })
}

pub(super) fn info(m: &Metadata) -> Info {
    Info {
        kind: Kind::of(m.file_type()),
        size: m.len(),
        modified: millis(m.modified()).unwrap_or(0.0),
        created: millis(m.created()),
        accessed: millis(m.accessed()),
        readonly: m.permissions().readonly(),
    }
}

pub(super) fn io_err(
    check: &Check,
    access: Access,
    given: &Path,
) -> impl Fn(io::Error) -> Failure + use<> {
    let what = check.what.to_string();
    let given = given.to_path_buf();
    move |e| error::from_io(&e, access, &what, &given)
}

pub(super) fn coded(
    check: &Check,
    code: &'static str,
    access: Access,
    given: &Path,
    detail: &str,
) -> Failure {
    error::from_code(code, None, access, check.what, given, detail)
}

pub(super) fn missing(check: &Check, access: Access, given: &Path) -> Failure {
    coded(
        check,
        "ENOENT",
        access,
        given,
        "there is no such file or folder",
    )
}

pub(super) fn from_desktop(check: &Check, f: Fail, access: Access, given: &Path) -> Failure {
    let fallback = match f.name {
        "NotFoundError" => "ENOENT",
        "TypeMismatchError" => "EISDIR",
        "QuotaExceededError" => "ENOSPC",
        "NotAllowedError" | "NoModificationAllowedError" => "EACCES",
        _ => "EIO",
    };
    error::from_os(f.os_error, fallback, access, check.what, given, &f.message)
}

/// Makes the own folder `given` lands in, if it is not there yet.
pub(super) fn land(check: &Check, given: &Path) -> Result<(), Failure> {
    if check.grants.isolate.is_some() {
        return Ok(());
    }
    match dirs::layout() {
        Some(layout) => dirs::prepare(given, layout).map_err(io_err(check, Access::Write, given)),
        None => Ok(()),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Open {
    Read,
    Write {
        new: bool,
    },
    Append,
    /// `FileHandle`: never truncates, which the caller does once the file is checked.
    Handle {
        read: bool,
        write: bool,
        append: bool,
        create: bool,
        new: bool,
    },
}

fn options(how: Open) -> OpenOptions {
    let mut o = OpenOptions::new();
    match how {
        Open::Read => o.read(true),
        Open::Write { new: true } => o.write(true).create_new(true),
        Open::Write { new: false } => o.write(true).create(true),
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
    o
}

/// Never follows a link in the last place, so one put there after the check is not opened through;
/// then where the file turned out to be is checked again.
pub(crate) fn open(
    check: &Check,
    path: &Path,
    how: Open,
    given: &Path,
    access: Access,
) -> Result<File, Failure> {
    open_with(check, path, how, given, access, false, false)
}

/// [`open`] for a stream: a device stays non-blocking, and is read and written through [`Waiting`].
pub(crate) fn open_stream(
    check: &Check,
    path: &Path,
    how: Open,
    given: &Path,
    access: Access,
) -> Result<File, Failure> {
    open_with(check, path, how, given, access, false, true)
}

pub(crate) fn open_handle(
    check: &Check,
    path: &Path,
    how: Open,
    given: &Path,
    access: Access,
) -> Result<File, Failure> {
    open_with(check, path, how, given, access, true, true)
}

fn open_with(
    check: &Check,
    path: &Path,
    how: Open,
    given: &Path,
    access: Access,
    pipes: bool,
    waits: bool,
) -> Result<File, Failure> {
    #[cfg(not(unix))]
    let _ = (pipes, waits);
    let mut first = options(how);
    // Non-blocking, so a pipe without a writer cannot hold a worker in `open`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        first.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        first.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let scoped = check.grants.isolate.is_some();
    let (opened, entry) = if scoped {
        let r = check.target(path, access)?;
        if r.path != path {
            return Err(link_in_place(check, access, given));
        }
        match Entry::at(path) {
            Ok(e) => (e.open(how), Some(e)),
            Err(e) => (Err(e), None),
        }
    } else {
        (first.open(path), None)
    };
    #[cfg(not(windows))]
    drop(entry);
    let file = match opened {
        Ok(file) => file,
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ENXIO) => {
            return Err(if pipes {
                coded(
                    check,
                    "ENOTSUP",
                    access,
                    given,
                    "it is a socket, or a pipe nothing reads from yet",
                )
            } else {
                not_a_file(check, access, given)
            })
        }
        Err(e) => return Err(io_err(check, access, given)(e)),
    };
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::FileTypeExt;
        let kind = file
            .metadata()
            .map_err(io_err(check, access, given))?
            .file_type();
        if kind.is_socket() || (kind.is_fifo() && !pipes) {
            return Err(not_a_file(check, access, given));
        }
        // A device or a pipe behind a handle or a stream stays non-blocking: its reads and writes
        // wait in `ready`, which `stop` can end.
        if kind.is_file() || !waits {
            // SAFETY: the descriptor is open for both calls.
            unsafe {
                let flags = libc::fcntl(file.as_raw_fd(), libc::F_GETFL);
                if flags == -1
                    || libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) == -1
                {
                    return Err(io_err(check, access, given)(io::Error::last_os_error()));
                }
            }
        }
    }
    // Other reparse points (cloud placeholders, deduplicated files) are opened again the normal
    // way, so the system can fill them in.
    #[cfg(windows)]
    let file = match reparse_tag(&file) {
        None => file,
        Some(IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT) => {
            return Err(coded(
                check,
                "ELOOP",
                access,
                given,
                "a link was put in its place",
            ));
        }
        Some(tag) if scoped && tag & NAME_SURROGATE != 0 => {
            return Err(link_in_place(check, access, given));
        }
        Some(_) => {
            drop(file);
            let again = match how {
                Open::Write { .. } => Open::Write { new: false },
                Open::Handle {
                    read,
                    write,
                    append,
                    create,
                    ..
                } => Open::Handle {
                    read,
                    write,
                    append,
                    create,
                    new: false,
                },
                other => other,
            };
            match &entry {
                Some(entry) => entry.open_processed(again),
                None => options(again).open(path),
            }
            .map_err(io_err(check, access, given))?
        }
    };
    check.opened(&file, given, access)?;
    Ok(file)
}

#[cfg(unix)]
fn not_a_file(check: &Check, access: Access, given: &Path) -> Failure {
    coded(
        check,
        "ENOTSUP",
        access,
        given,
        "it is a pipe or a socket; whole-file calls do not read or write those",
    )
}

/// Which file this is, whatever the name: hard links share it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Identity(u64, u64, u64);

pub(crate) fn identity(file: &File) -> io::Result<Identity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata()?;
        Ok(Identity(m.dev(), m.ino(), 0))
    }
    #[cfg(windows)]
    {
        let (volume, high, low) = file_id(file)?;
        Ok(Identity(volume.into(), high.into(), low.into()))
    }
}

fn same_file(a: &File, b: &File) -> io::Result<bool> {
    Ok(identity(a)? == identity(b)?)
}

/// Opens `path` to look at what is there; a pipe put there cannot hold the caller.
pub(super) fn probe(path: &Path) -> io::Result<File> {
    let mut probe = OpenOptions::new();
    probe.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        probe.custom_flags(libc::O_NONBLOCK);
    }
    probe.open(path)
}

/// The file a disk-backed `File` reads, opened without blocking; a path that is no longer a
/// regular file is refused before anything is written.
pub(super) fn blob_source(
    what: &str,
    data: &Payload,
    given: &Path,
) -> Result<Option<File>, Failure> {
    if let Payload::Blob(Range {
        source: Source::Scoped(f),
        ..
    }) = data
    {
        return (f.open)()
            .map(Some)
            .map_err(|e| error::from_io(&e, Access::Read, what, given));
    }
    let Payload::Blob(Range {
        source: Source::Disk(disk),
        ..
    }) = data
    else {
        return Ok(None);
    };
    let Ok(source) = probe(&disk.path) else {
        return Ok(None);
    };
    if !source.metadata().is_ok_and(|m| m.is_file()) {
        return Err(error::from_code(
            "ENOTSUP",
            None,
            Access::Write,
            what,
            given,
            "the data is a File whose path is no longer a regular file; write its bytes instead",
        ));
    }
    Ok(Some(source))
}

pub(super) fn same_source(
    what: &str,
    data: &Payload,
    target: &File,
    given: &Path,
) -> Result<(), Failure> {
    let Some(source) = blob_source(what, data, given)? else {
        return Ok(());
    };
    let same =
        same_file(&source, target).map_err(|e| error::from_io(&e, Access::Write, what, given))?;
    if same {
        return Err(error::from_code(
            "EINVAL",
            None,
            Access::Write,
            what,
            given,
            "the data is a File of this same file, which writing would empty first; write with { atomic: true } or to another file",
        ));
    }
    Ok(())
}

/// Waits until `file` takes a read, or a write, without blocking; `false` once `stop` is set.
/// Only a device or a pipe ever waits.
#[cfg(unix)]
pub(super) fn ready(
    file: &File,
    write: bool,
    stop: &std::sync::atomic::AtomicBool,
) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let events = if write { libc::POLLOUT } else { libc::POLLIN };
    loop {
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(false);
        }
        let mut p = libc::pollfd {
            fd: file.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: one pollfd that lives across the call. The timeout lets `stop` be seen.
        let n = unsafe { libc::poll(&mut p, 1, 100) };
        if n > 0 {
            return Ok(true);
        }
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
}

/// No path on Windows names a device or a pipe, so nothing there waits.
#[cfg(windows)]
pub(super) fn ready(
    _file: &File,
    _write: bool,
    stop: &std::sync::atomic::AtomicBool,
) -> io::Result<bool> {
    Ok(!stop.load(std::sync::atomic::Ordering::Acquire))
}

/// `file` read or written through [`ready`]: a device or a pipe stays non-blocking, so a call
/// that would block waits there, and fails once `stop` is set.
pub(super) struct Waiting<'a> {
    pub file: &'a File,
    pub stop: &'a std::sync::atomic::AtomicBool,
}

impl Waiting<'_> {
    fn again<T>(&self, write: bool, mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        loop {
            match f() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !ready(self.file, write, self.stop)? {
                        return Err(io::Error::other("closed"));
                    }
                }
                r => return r,
            }
        }
    }
}

impl Read for Waiting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut file = self.file;
        self.again(false, || file.read(buf))
    }
}

impl Write for Waiting<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut file = self.file;
        self.again(true, || file.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
fn file_id(file: &File) -> io::Result<(u32, u32, u32)> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct ByHandle {
        attributes: u32,
        times: [u32; 6],
        volume_serial: u32,
        size: [u32; 2],
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: *mut std::ffi::c_void, info: *mut ByHandle) -> i32;
    }
    let mut info = ByHandle::default();
    // SAFETY: the handle is open for the call and `info` is the structure it fills.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.volume_serial, info.index_high, info.index_low))
}

#[cfg(windows)]
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
/// The tag bit of links and mount points, whose target is another name.
#[cfg(windows)]
const NAME_SURROGATE: u32 = 0x2000_0000;
#[cfg(windows)]
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

/// `Some(0)` when the tag cannot be read: the file is then opened the normal way and checked.
#[cfg(windows)]
fn reparse_tag(file: &File) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    struct AttributeTag {
        attributes: u32,
        tag: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: *mut std::ffi::c_void,
            class: i32,
            info: *mut std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    const FILE_ATTRIBUTE_TAG_INFO: i32 = 9;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let mut info = AttributeTag {
        attributes: 0,
        tag: 0,
    };
    // SAFETY: the handle is open for the call and `info` is the size said.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_ATTRIBUTE_TAG_INFO,
            (&raw mut info).cast(),
            std::mem::size_of::<AttributeTag>() as u32,
        )
    };
    if ok == 0 {
        return Some(0);
    }
    (info.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0).then_some(info.tag)
}

pub(super) fn kind_at(check: &Check, path: &Path) -> io::Result<Kind> {
    if check.grants.isolate.is_some() {
        return super::confined::stat(path, true).map(|s| s.kind);
    }
    std::fs::metadata(path).map(|m| Kind::of(m.file_type()))
}

pub(super) fn existing_file(
    check: &Check,
    r: &Resolved,
    access: Access,
    given: &Path,
) -> Result<(), Failure> {
    if !r.exists() {
        return Err(missing(check, access, given));
    }
    if kind_at(check, &r.path).map_err(io_err(check, access, given))? == Kind::Directory {
        return Err(coded(
            check,
            "EISDIR",
            access,
            given,
            "it is a folder, not a file",
        ));
    }
    Ok(())
}

pub(crate) fn read_bytes(check: &Check, given: &Path) -> Result<Vec<u8>, Failure> {
    land(check, given)?;
    let r = check.target(given, Access::Read)?;
    existing_file(check, &r, Access::Read, given)?;
    let file = open(check, &r.path, Open::Read, given, Access::Read)?;
    let len = file
        .metadata()
        .map_err(io_err(check, Access::Read, given))?
        .len();
    let too_big = || {
        Failure::argument(
            "RangeError",
            format!(
                "{}: {:?} is more than the 1 GiB a whole read takes; read a file this large with fs.readable()",
                check.what,
                given.to_string_lossy()
            ),
        )
    };
    if len > WHOLE_LIMIT {
        return Err(too_big());
    }
    let mut out = Vec::with_capacity(len as usize);
    file.take(WHOLE_LIMIT + 1)
        .read_to_end(&mut out)
        .map_err(io_err(check, Access::Read, given))?;
    if out.len() as u64 > WHOLE_LIMIT {
        return Err(too_big());
    }
    Ok(out)
}

pub(crate) struct Snapshot {
    pub opener: Option<sk_runtime::redjs::webapi::blob::FileOpener>,
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// The content, read now, of a file that reports no size but has some, as `/proc` files do.
    pub bytes: Option<Vec<u8>>,
}

/// What a lazy `File` checks every read against, taken from the file opened as reads open it.
pub(crate) fn snapshot(check: &Check, given: &Path) -> Result<Snapshot, Failure> {
    land(check, given)?;
    let r = check.target(given, Access::Read)?;
    existing_file(check, &r, Access::Read, given)?;
    let file = open(check, &r.path, Open::Read, given, Access::Read)?;
    let m = file
        .metadata()
        .map_err(io_err(check, Access::Read, given))?;
    if !m.is_file() {
        return Err(coded(
            check,
            "ENOTSUP",
            Access::Read,
            given,
            "it is a device, which a File cannot stand for; read it with fs.open()",
        ));
    }
    let mut bytes = None;
    if m.len() == 0 {
        let mut out = Vec::new();
        (&file)
            .take(WHOLE_LIMIT + 1)
            .read_to_end(&mut out)
            .map_err(io_err(check, Access::Read, given))?;
        if out.len() as u64 > WHOLE_LIMIT {
            return Err(Failure::argument(
                "RangeError",
                format!(
                    "{}: the file reports no size and holds more than 1 GiB; read it with fs.readable()",
                    check.what
                ),
            ));
        }
        bytes = (!out.is_empty()).then_some(out);
    }
    let opener = check.grants.isolate.as_ref().map(|policy| {
        let policy = policy.clone();
        let path = r.path.clone();
        let reopen = move || {
            super::live::checked(Some(policy.clone()), "fs.file", |c| {
                let r = c.target(&path, Access::Read)?;
                open(c, &r.path, Open::Read, &path, Access::Read)
            })
            .map_err(|e| io::Error::other(e.message))
        };
        std::sync::Arc::new(reopen) as sk_runtime::redjs::webapi::blob::FileOpener
    });
    Ok(Snapshot {
        opener,
        name: given
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: r.path,
        size: m.len(),
        modified: m.modified().ok(),
        bytes,
    })
}

/// A byte order mark of `encoding` is dropped; with `fatal`, bytes that do not decode are `None`.
pub(crate) fn decode(
    bytes: &[u8],
    encoding: &'static encoding_rs::Encoding,
    fatal: bool,
) -> Option<String> {
    if fatal {
        encoding
            .decode_without_bom_handling_and_without_replacement(strip_bom(bytes, encoding))
            .map(|s| s.into_owned())
    } else {
        Some(encoding.decode_with_bom_removal(bytes).0.into_owned())
    }
}

fn strip_bom<'a>(bytes: &'a [u8], encoding: &'static encoding_rs::Encoding) -> &'a [u8] {
    match encoding_rs::Encoding::for_bom(bytes) {
        Some((found, len)) if found == encoding => &bytes[len..],
        _ => bytes,
    }
}

pub(crate) fn write(
    check: &Check,
    given: &Path,
    data: Payload,
    options: WriteOptions,
) -> Result<(), Failure> {
    land(check, given)?;
    blob_source(check.what, &data, given)?;
    let r = check.target(given, Access::Write)?;
    if r.exists() {
        if options.exclusive {
            return Err(coded(
                check,
                "EEXIST",
                Access::Write,
                given,
                "the file is already there",
            ));
        }
        if kind_at(check, &r.path).is_ok_and(|k| k == Kind::Directory) {
            return Err(coded(
                check,
                "EISDIR",
                Access::Write,
                given,
                "it is a folder, not a file",
            ));
        }
    }
    if options.atomic {
        if check.grants.isolate.is_some() {
            let mut w =
                super::confined::AtomicWrite::new(check, &r.path, given, options.exclusive)?;
            data.write_to(&mut w.file, check.what, given)?;
            return w.close().map_err(io_err(check, Access::Write, given));
        }
        let mut w = if options.exclusive {
            Writable::create_new(&r.path)
        } else {
            Writable::open(&r.path, false, false)
        }
        .map_err(|f| from_desktop(check, f, Access::Write, given))?;
        w.write(None, &data.into_data())
            .map_err(|f| from_desktop(check, f, Access::Write, given))?;
        return w
            .close()
            .map_err(|f| from_desktop(check, f, Access::Write, given));
    }
    let how = Open::Write {
        new: options.exclusive || !r.exists(),
    };
    let mut file = open(check, &r.path, how, given, Access::Write)?;
    same_source(check.what, &data, &file, given)?;
    // Truncated only after the check: a folder swapped for a link cannot cost a file outside.
    file.set_len(0)
        .map_err(io_err(check, Access::Write, given))?;
    data.write_to(&mut file, check.what, given)?;
    if options.sync {
        file.sync_all()
            .map_err(io_err(check, Access::Write, given))?;
    }
    Ok(())
}

pub(crate) fn append(
    check: &Check,
    given: &Path,
    data: Payload,
    sync: bool,
) -> Result<(), Failure> {
    land(check, given)?;
    blob_source(check.what, &data, given)?;
    let r = check.target(given, Access::Write)?;
    if r.exists() && kind_at(check, &r.path).is_ok_and(|k| k == Kind::Directory) {
        return Err(coded(
            check,
            "EISDIR",
            Access::Write,
            given,
            "it is a folder, not a file",
        ));
    }
    let mut file = open(check, &r.path, Open::Append, given, Access::Write)?;
    data.write_to(&mut file, check.what, given)?;
    if sync {
        file.sync_all()
            .map_err(io_err(check, Access::Write, given))?;
    }
    Ok(())
}

/// `path` as a folder, without following a link in its place.
fn open_dir_at(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        o.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    o.open(path)
}

/// The folder at `path` itself; `None` when a link or something other than a folder is there.
pub(crate) fn folder_identity(path: &Path) -> io::Result<Option<Identity>> {
    let file = open_dir_at(path)?;
    #[cfg(windows)]
    if matches!(
        reparse_tag(&file),
        Some(IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT)
    ) {
        return Ok(None);
    }
    if !file.metadata()?.is_dir() {
        return Ok(None);
    }
    identity(&file).map(Some)
}

fn link_in_place(check: &Check, access: Access, given: &Path) -> Failure {
    coded(check, "ELOOP", access, given, "a link was put in its place")
}

/// The folder at `path`, held open and checked as it is on disk; a link put there fails `ELOOP`.
pub(super) fn open_dir(check: &Check, path: &Path, given: &Path) -> Result<File, Failure> {
    let opened = if check.grants.isolate.is_some() {
        Entry::at(path).and_then(|e| e.dir())
    } else {
        open_dir_at(path)
    };
    let file = match opened {
        Ok(file) => file,
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(link_in_place(check, Access::Read, given));
        }
        Err(e) => return Err(io_err(check, Access::Read, given)(e)),
    };
    #[cfg(windows)]
    if matches!(
        reparse_tag(&file),
        Some(IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT)
    ) {
        return Err(link_in_place(check, Access::Read, given));
    }
    if !file
        .metadata()
        .map_err(io_err(check, Access::Read, given))?
        .is_dir()
    {
        return Err(coded(
            check,
            "ENOTDIR",
            Access::Read,
            given,
            "it is a file, not a folder",
        ));
    }
    check.opened(&file, given, Access::Read)?;
    Ok(file)
}

/// The entries of the folder at `path`, a name that is not a string left out. The folder is held
/// open while it is listed, and the listing is refused when what is at `path` by then is another
/// folder: `read_dir` follows a link put there in between.
pub(super) fn list_dir(
    check: &Check,
    path: &Path,
    given: &Path,
) -> Result<Vec<(String, Kind)>, Failure> {
    let (_, entries) = list_held(check, path, given)?;
    Ok(entries
        .into_iter()
        .filter_map(|(name, kind)| Some((name.into_string().ok()?, kind)))
        .collect())
}

/// [`list_dir`] with every name, and where the folder listed is on disk.
pub(super) fn list_held(
    check: &Check,
    path: &Path,
    given: &Path,
) -> Result<(PathBuf, Vec<(std::ffi::OsString, Kind)>), Failure> {
    let held = open_dir(check, path, given)?;
    if check.grants.isolate.is_some() {
        let listing = super::confined::list(&held).map_err(io_err(check, Access::Read, given))?;
        return Ok((path.to_owned(), listing));
    }
    let listing = std::fs::read_dir(path).map_err(io_err(check, Access::Read, given))?;
    let now = open_dir_at(path).and_then(|f| identity(&f));
    if now.ok() != identity(&held).ok() {
        return Err(link_in_place(check, Access::Read, given));
    }
    let Some(real) = super::access::held_path(&held) else {
        return Err(link_in_place(check, Access::Read, given));
    };
    let mut out = Vec::new();
    for entry in listing {
        let entry = entry.map_err(io_err(check, Access::Read, given))?;
        let kind = match entry.file_type() {
            Ok(t) => Kind::of(t),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Kind::Other,
            Err(e) => return Err(io_err(check, Access::Read, given)(e)),
        };
        out.push((entry.file_name(), kind));
    }
    Ok((real, out))
}

/// The entries of a folder by name; a name that is not a string is left out.
pub(crate) fn list(check: &Check, given: &Path) -> Result<Vec<(String, Kind)>, Failure> {
    land(check, given)?;
    let r = check.target(given, Access::Read)?;
    if !r.exists() {
        return Err(missing(check, Access::Read, given));
    }
    if kind_at(check, &r.path).map_err(io_err(check, Access::Read, given))? != Kind::Directory {
        return Err(coded(
            check,
            "ENOTDIR",
            Access::Read,
            given,
            "it is a file, not a folder",
        ));
    }
    let mut out = list_dir(check, &r.path, given)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

pub(crate) fn create_dir(check: &Check, given: &Path, recursive: bool) -> Result<(), Failure> {
    land(check, given)?;
    let r = check.target(given, Access::Write)?;
    if check.grants.isolate.is_some() {
        return super::confined::create_dir(check, &r.path, recursive);
    }
    let made = if recursive {
        std::fs::create_dir_all(&r.path)
    } else {
        std::fs::create_dir(&r.path)
    };
    made.map_err(io_err(check, Access::Write, given))
}

/// A new file or folder with a name no one else has, in `dirs.temp`.
pub(crate) fn create_temp(
    check: &Check,
    directory: bool,
    prefix: &str,
    suffix: &str,
) -> Result<PathBuf, Failure> {
    let Some(layout) = dirs::layout() else {
        return Err(coded(
            check,
            "ENOENT",
            Access::Write,
            Path::new(""),
            "this system has no folder for the app's temporary files",
        ));
    };
    let mut last = None;
    if check.grants.isolate.is_some() && check.target(&layout.temp, Access::Write).is_err() {
        return Err(Failure::new(
            "NotAllowedError",
            "EFORBIDDEN",
            "fs.createTemp requires an explicit fs.write grant for the app's temporary folder",
        ));
    }
    for _ in 0..16 {
        let random = uuid::Uuid::new_v4().simple().to_string();
        let path = layout
            .temp
            .join(format!("{prefix}{}{suffix}", &random[..16]));
        land(check, &path)?;
        let r = check.target(&path, Access::Write)?;
        let made = if directory {
            if check.grants.isolate.is_some() {
                super::confined::create_dir(check, &r.path, false)
            } else {
                std::fs::create_dir(&r.path).map_err(io_err(check, Access::Write, &path))
            }
        } else {
            open(
                check,
                &r.path,
                Open::Write { new: true },
                &path,
                Access::Write,
            )
            .map(drop)
        };
        match made {
            Ok(()) => return Ok(path),
            Err(f) if f.code == Some("EEXIST") => last = Some(f),
            Err(f) => return Err(f),
        }
    }
    Err(last.expect("sixteen attempts"))
}

pub(crate) fn stat(check: &Check, given: &Path, follow: bool) -> Result<Info, Failure> {
    land(check, given)?;
    if check.grants.isolate.is_some() {
        let r = if follow {
            check.target(given, Access::Read)?
        } else {
            check.entry(given, Access::Read)?
        };
        return super::confined::stat(&r.path, follow).map_err(io_err(check, Access::Read, given));
    }
    let m = if follow {
        let r = check.target(given, Access::Read)?;
        if !r.exists() {
            return Err(missing(check, Access::Read, given));
        }
        std::fs::metadata(&r.path)
    } else {
        let r = check.entry(given, Access::Read)?;
        std::fs::symlink_metadata(&r.path)
    };
    m.map(|m| info(&m))
        .map_err(io_err(check, Access::Read, given))
}

pub(crate) fn exists(check: &Check, given: &Path) -> Result<bool, Failure> {
    land(check, given)?;
    Ok(check.target(given, Access::Read)?.exists())
}

pub(crate) fn read_link(check: &Check, given: &Path) -> Result<PathBuf, Failure> {
    let r = check.entry(given, Access::Read)?;
    if check.grants.isolate.is_some() {
        return Entry::at(&r.path)
            .and_then(|e| cap_primitives::fs::read_link_contents(&e.parent, &e.name))
            .map(crate::permissions::plain)
            .map_err(io_err(check, Access::Read, given));
    }
    let m = std::fs::symlink_metadata(&r.path).map_err(io_err(check, Access::Read, given))?;
    if !m.file_type().is_symlink() {
        return Err(coded(
            check,
            "EINVAL",
            Access::Read,
            given,
            "it is not a link",
        ));
    }
    std::fs::read_link(&r.path)
        .map(crate::permissions::plain)
        .map_err(io_err(check, Access::Read, given))
}

pub(crate) fn real_path(check: &Check, given: &Path) -> Result<PathBuf, Failure> {
    land(check, given)?;
    let r = check.target(given, Access::Read)?;
    if !r.exists() {
        return Err(missing(check, Access::Read, given));
    }
    Ok(r.path)
}

pub(crate) fn space(check: &Check, given: &Path) -> Result<Space, Failure> {
    land(check, given)?;
    let r = check.target(given, Access::Read)?;
    let on_disk: PathBuf = r.path.components().take(r.existing).collect();
    if check.grants.isolate.is_some() {
        let query = || {
            let entry = Entry::at(&on_disk)?;
            let folder = if entry.stat()?.is_dir() {
                entry.dir()?
            } else {
                entry.parent
            };
            held_space(&folder)
        };
        return query().map_err(io_err(check, Access::Read, given));
    }
    disk_space(&on_disk).map_err(io_err(check, Access::Read, given))
}

#[cfg(windows)]
fn held_space(folder: &File) -> io::Result<Space> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct FullSize {
        total: i64,
        available: i64,
        free: i64,
        sectors: u32,
        sector_size: u32,
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryVolumeInformationFile(
            handle: *mut c_void,
            status: *mut [usize; 2],
            info: *mut FullSize,
            length: u32,
            class: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }
    const FILE_FS_FULL_SIZE_INFORMATION: u32 = 7;
    let mut info = FullSize::default();
    let mut iosb = [0; 2];
    // SAFETY: the synchronous directory handle and both correctly sized output buffers remain live.
    let status = unsafe {
        NtQueryVolumeInformationFile(
            folder.as_raw_handle(),
            &mut iosb,
            &mut info,
            size_of::<FullSize>() as u32,
            FILE_FS_FULL_SIZE_INFORMATION,
        )
    };
    if status < 0 {
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    let unit = u64::from(info.sectors) * u64::from(info.sector_size);
    Ok(Space {
        total: info.total as u64 * unit,
        free: info.free as u64 * unit,
        available: info.available as u64 * unit,
    })
}

#[cfg(unix)]
fn held_space(folder: &File) -> io::Result<Space> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor stays open and fstatvfs fills the output on success.
    let mut stats = std::mem::MaybeUninit::uninit();
    if unsafe { libc::fstatvfs(folder.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(space_from_stats(unsafe { stats.assume_init() }))
}

#[cfg(windows)]
fn disk_space(path: &Path) -> io::Result<Space> {
    let folder = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let wide = wide(folder);
    let (mut available, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: a NUL-terminated path and three out-values that live across the call.
    let ok = unsafe {
        sk_windows::raw::GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, &mut free)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Space {
        total,
        free,
        available,
    })
}

#[cfg(unix)]
fn disk_space(path: &Path) -> io::Result<Space> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: a zeroed statvfs is a valid out-value.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and an out-value that live across the call.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(space_from_stats(s))
}

#[cfg(unix)]
fn space_from_stats(s: libc::statvfs) -> Space {
    let unit = s.f_frsize as u64;
    Space {
        total: s.f_blocks as u64 * unit,
        free: s.f_bfree as u64 * unit,
        available: s.f_bavail as u64 * unit,
    }
}

/// A path for a direct Win32 call: `\\?\` in front of a long one, which std adds for its own calls.
#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    let s = p.as_os_str().to_string_lossy();
    let s = if s.len() >= 248 && !s.starts_with(r"\\?\") {
        match s.strip_prefix(r"\\") {
            Some(unc) => format!(r"\\?\UNC\{unc}"),
            None => format!(r"\\?\{s}"),
        }
    } else {
        s.into_owned()
    };
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (f, t) = (wide(from), wide(to));
    // SAFETY: two NUL-terminated paths that live across the call.
    if unsafe { sk_windows::raw::MoveFileExW(f.as_ptr(), t.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let f = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let t = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: two NUL-terminated paths that live across the call.
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    if !matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) {
        return Err(e);
    }
    // A file system without RENAME_NOREPLACE: a hard link fails where the name is taken, but a
    // folder has none, and looking first would race.
    if std::fs::symlink_metadata(from)?.is_dir() {
        return Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP));
    }
    std::fs::hard_link(from, to)?;
    if let Err(e) = std::fs::remove_file(from) {
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let f = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let t = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: two NUL-terminated paths that live across the call.
    if unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn rename(
    check: &Check,
    from: &Path,
    to: &Path,
    overwrite: bool,
) -> Result<(), Failure> {
    land(check, from)?;
    land(check, to)?;
    let a = check.entry(from, Access::Write)?;
    let b = check.entry(to, Access::Write)?;
    if !a.exists() {
        return Err(missing(check, Access::Write, from));
    }
    check.keeps_off_host(from, &a)?;
    check.keeps_off_host(to, &b)?;
    if check.grants.isolate.is_some() {
        return Entry::at(&a.path)
            .and_then(|src| src.rename(&Entry::at(&b.path)?, overwrite))
            .map_err(io_err(check, Access::Write, to));
    }
    let moved = if overwrite {
        std::fs::rename(&a.path, &b.path)
    } else {
        rename_new(&a.path, &b.path)
    };
    moved.map_err(io_err(check, Access::Write, to))
}

/// Both ends opened as `open` does, so neither is reached through a link put in its place.
fn copy_file(
    check: &Check,
    (from, given_from): (&Path, &Path),
    (to, given_to): (&Path, &Path),
    overwrite: bool,
) -> Result<(), Failure> {
    let mut source = open(check, from, Open::Read, given_from, Access::Read)?;
    let mut target = open(
        check,
        to,
        Open::Write { new: !overwrite },
        given_to,
        Access::Write,
    )?;
    if same_file(&source, &target).map_err(io_err(check, Access::Write, given_to))? {
        return Err(coded(
            check,
            "EINVAL",
            Access::Write,
            given_to,
            "it is the same file as the source, which copying would empty",
        ));
    }
    let copied = target
        .set_len(0)
        .and_then(|()| io::copy(&mut source, &mut target))
        .and_then(|_| target.set_permissions(source.metadata()?.permissions()));
    if let Err(e) = copied {
        if !overwrite {
            drop(target);
            if check.grants.isolate.is_some() {
                let _ = Entry::at(to).and_then(|e| e.remove());
            } else {
                let _ = std::fs::remove_file(to);
            }
        }
        return Err(io_err(check, Access::Write, given_to)(e));
    }
    Ok(())
}

fn no_link_at(check: &Check, path: &Path) -> Result<Option<Metadata>, Failure> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(coded(
            check,
            "ENOTSUP",
            Access::Write,
            path,
            "the copy would write through a link there",
        )),
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(check, Access::Write, path)(e)),
    }
}

/// A folder and what is in it, stopping at a link on either side or a name that is not a string:
/// a link in the source would carry files from elsewhere into the copy, one in the target would
/// write elsewhere.
fn copy_tree(check: &Check, from: &Path, to: &Path, overwrite: bool) -> Result<(), Failure> {
    if check.grants.isolate.is_some() {
        return super::confined::copy_tree(check, from, to, overwrite);
    }
    let fail = |at: &Path| io_err(check, Access::Write, at);
    match std::fs::create_dir(to) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && overwrite => {
            if !no_link_at(check, to)?.is_some_and(|m| m.is_dir()) {
                return Err(fail(to)(e));
            }
        }
        Err(e) => return Err(fail(to)(e)),
    }
    for entry in std::fs::read_dir(from).map_err(io_err(check, Access::Read, from))? {
        let entry = entry.map_err(io_err(check, Access::Read, from))?;
        let source = entry.path();
        let Ok(name) = entry.file_name().into_string() else {
            return Err(coded(
                check,
                "ENOTSUP",
                Access::Read,
                &source,
                "the name is not text, so it cannot be copied",
            ));
        };
        let target = to.join(&name);
        match entry.file_type().map(Kind::of) {
            Ok(Kind::Directory) => copy_tree(check, &source, &target, overwrite)?,
            Ok(Kind::File) => {
                no_link_at(check, &target)?;
                copy_file(check, (&source, &source), (&target, &target), overwrite)?
            }
            Ok(Kind::Symlink) => {
                return Err(coded(
                    check,
                    "ENOTSUP",
                    Access::Read,
                    &source,
                    "a recursive copy does not follow or copy links",
                ))
            }
            Ok(Kind::Other) => {
                return Err(coded(
                    check,
                    "ENOTSUP",
                    Access::Read,
                    &source,
                    "only files and folders are copied",
                ))
            }
            Err(e) => return Err(io_err(check, Access::Read, &source)(e)),
        }
    }
    Ok(())
}

pub(crate) fn copy(
    check: &Check,
    from: &Path,
    to: &Path,
    overwrite: bool,
    recursive: bool,
) -> Result<(), Failure> {
    land(check, from)?;
    land(check, to)?;
    let a = check.target(from, Access::Read)?;
    if !a.exists() {
        return Err(missing(check, Access::Read, from));
    }
    let b = check.target(to, Access::Write)?;
    let kind = kind_at(check, &a.path).map_err(io_err(check, Access::Read, from))?;
    if kind == Kind::Directory {
        if !recursive {
            return Err(coded(
                check,
                "EISDIR",
                Access::Read,
                from,
                "it is a folder; copy it with { recursive: true }",
            ));
        }
        if covers(&a, &b) {
            return Err(coded(
                check,
                "EINVAL",
                Access::Write,
                to,
                "a folder cannot be copied into itself",
            ));
        }
        check.keeps_off_host(from, &a)?;
        check.keeps_off_host(to, &b)?;
        return copy_tree(check, &a.path, &b.path, overwrite);
    }
    if kind != Kind::File {
        return Err(coded(
            check,
            "ENOTSUP",
            Access::Read,
            from,
            "only files and folders are copied",
        ));
    }
    if b.exists() && kind_at(check, &b.path).is_ok_and(|k| k == Kind::Directory) {
        return Err(coded(
            check,
            "EISDIR",
            Access::Write,
            to,
            "it is a folder; name the file to copy to",
        ));
    }
    copy_file(check, (&a.path, from), (&b.path, to), overwrite)
}

pub(crate) fn remove(
    check: &Check,
    given: &Path,
    recursive: bool,
    missing_ok: bool,
) -> Result<(), Failure> {
    let r = check.entry(given, Access::Write)?;
    if check.grants.isolate.is_some() {
        if recursive {
            check.keeps_off_host(given, &r)?;
        }
        let (entry, meta) = match Entry::at(&r.path).and_then(|e| e.stat().map(|m| (e, m))) {
            Err(e) if missing_ok && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            found => found.map_err(io_err(check, Access::Write, given))?,
        };
        if recursive && meta.is_dir() {
            return super::confined::remove_tree(check, entry, given);
        }
        return entry.remove().map_err(io_err(check, Access::Write, given));
    }
    let m = match std::fs::symlink_metadata(&r.path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound && missing_ok => return Ok(()),
        Err(e) => return Err(io_err(check, Access::Write, given)(e)),
    };
    let removed = if m.file_type().is_symlink() {
        remove_link(&r.path, &m)
    } else if m.is_dir() {
        if recursive {
            check.keeps_off_host(given, &r)?;
            std::fs::remove_dir_all(&r.path)
        } else {
            std::fs::remove_dir(&r.path)
        }
    } else {
        std::fs::remove_file(&r.path)
    };
    removed.map_err(io_err(check, Access::Write, given))
}

/// The link itself, never what it points at.
fn remove_link(path: &Path, m: &Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if m.file_type().is_symlink_dir() {
            return std::fs::remove_dir(path);
        }
    }
    #[cfg(not(windows))]
    let _ = m;
    std::fs::remove_file(path)
}
