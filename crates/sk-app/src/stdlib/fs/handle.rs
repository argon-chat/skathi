//! `FileHandle`: a file kept open for reads and writes at a position of its own or at an offset.

use std::ffi::c_void;
use std::fs::File;
#[cfg(windows)]
use std::io::SeekFrom;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use sk_runtime::redjs::webapi::util::*;

use super::access::Check;
use super::error::{self, Access, Failure};
use super::live::{self, Bad, Lane};
use super::ops::{self, Info, Open, Payload, WHOLE_LIMIT};
use crate::stdlib::support::{self, *};

/// Handles open at once; past it `fs.open` rejects with `EMFILE`.
pub(crate) const LIMIT: usize = 256;

static OPEN_COUNT: AtomicUsize = AtomicUsize::new(0);

/// One of the [`LIMIT`] places, given back when the file closes or never opens.
pub(crate) struct Slot(live::Scope);

/// Handles one isolate may have open, and all isolates together, so the app always keeps 64.
const PER_ISOLATE: usize = 32;
const ALL_ISOLATES: usize = LIMIT - 64;
static ISOLATES_OPEN: AtomicUsize = AtomicUsize::new(0);

impl Slot {
    /// A place for the context whose scope is `scope`, within an isolate's share.
    pub fn take_for(scope: &live::Scope) -> Option<Slot> {
        if let Some(s) = scope {
            if !crate::permissions::take_place(
                &s.handles,
                PER_ISOLATE,
                &ISOLATES_OPEN,
                ALL_ISOLATES,
            ) {
                return None;
            }
        }
        if OPEN_COUNT
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < LIMIT).then_some(n + 1)
            })
            .is_err()
        {
            if let Some(s) = scope {
                crate::permissions::give_place(&s.handles, &ISOLATES_OPEN);
            }
            return None;
        }
        Some(Slot(scope.clone()))
    }

    /// Why [`Slot::take_for`] found no place, for `what`.
    pub fn exhausted(scope: &live::Scope, what: &str) -> String {
        match scope {
            Some(_) => format!("{what}: the isolate already has {PER_ISOLATE} files, devices and pipes open, or isolates together have the most the host allows them; close the ones you are done with"),
            None => format!("{what}: {LIMIT} files, devices and pipes are already open; close the ones you are done with (await using closes one at the end of its block)"),
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        OPEN_COUNT.fetch_sub(1, Ordering::AcqRel);
        if let Some(s) = &self.0 {
            crate::permissions::give_place(&s.handles, &ISOLATES_OPEN);
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Mode {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub create: bool,
    pub truncate: bool,
    pub exclusive: bool,
}

impl Mode {
    fn writes(self) -> bool {
        self.write || self.append
    }
}

pub(crate) struct Opened {
    pub file: File,
    /// A device or a pipe, whose reads may block.
    pub blocking: bool,
}

/// Opens `given` as `mode` says. A pipe is taken, unlike the whole-file calls: reading one is what
/// a handle is for. The open never blocks; whether reads may is in [`Opened::blocking`].
pub(crate) fn open(check: &Check, given: &Path, mode: Mode) -> Result<Opened, Failure> {
    let access = if mode.writes() {
        Access::Write
    } else {
        Access::Read
    };
    ops::land(check, given)?;
    let r = check.target(given, access)?;
    if mode.read && mode.writes() {
        check.allow(given, &r, Access::Read)?;
    }
    if r.exists() {
        if mode.exclusive {
            return Err(ops::coded(
                check,
                "EEXIST",
                access,
                given,
                "the file is already there",
            ));
        }
        if ops::kind_at(check, &r.path).is_ok_and(|k| k == ops::Kind::Directory) {
            return Err(ops::coded(
                check,
                "EISDIR",
                access,
                given,
                "it is a folder, not a file",
            ));
        }
    } else if !mode.create && !mode.exclusive {
        return Err(ops::missing(check, access, given));
    }
    let how = Open::Handle {
        read: mode.read,
        write: mode.write,
        append: mode.append,
        create: mode.create,
        new: mode.exclusive,
    };
    let file = ops::open_handle(check, &r.path, how, given, access)?;
    let m = file.metadata().map_err(ops::io_err(check, access, given))?;
    if mode.truncate && m.is_file() {
        file.set_len(0)
            .map_err(ops::io_err(check, Access::Write, given))?;
    }
    Ok(Opened {
        blocking: !m.is_file(),
        file,
    })
}

fn retry<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match f() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            r => return r,
        }
    }
}

pub(crate) fn read(
    file: &mut File,
    length: usize,
    at: Option<u64>,
    stop: &AtomicBool,
) -> io::Result<Vec<u8>> {
    let mut length = length;
    let m = file.metadata()?;
    if m.is_file() {
        let pos = match at {
            Some(at) => at,
            None => file.stream_position()?,
        };
        // Only a hint: `/proc` and `/sys` files report no size and still have content.
        length = match m.len().saturating_sub(pos) {
            0 => length.min(64 << 10),
            left => length.min(left as usize),
        };
    }
    let mut buf = vec![0u8; length];
    let n = match at {
        None => ops::Waiting { file, stop }.read(&mut buf)?,
        Some(at) => retry(|| read_at(file, &mut buf, at))?,
    };
    buf.truncate(n);
    if n < length / 2 {
        buf.shrink_to_fit();
    }
    Ok(buf)
}

#[cfg(unix)]
fn read_at(file: &mut File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, at)
}

/// Windows moves the position on a read at an offset; it is put back.
#[cfg(windows)]
fn read_at(file: &mut File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    let kept = file.stream_position()?;
    let n = std::os::windows::fs::FileExt::seek_read(file, buf, at);
    file.seek(SeekFrom::Start(kept))?;
    n
}

struct At<'a> {
    file: &'a mut File,
    at: u64,
}

impl Write for At<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::write_at(self.file, buf, self.at)?;
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_write(self.file, buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn write(
    file: &mut File,
    data: &Payload,
    at: Option<u64>,
    what: &str,
    given: &Path,
    stop: &AtomicBool,
) -> Result<u64, Failure> {
    ops::blob_source(what, data, given)?;
    match at {
        None => data.write_to(&mut ops::Waiting { file, stop }, what, given)?,
        Some(at) => {
            #[cfg(windows)]
            let kept = file
                .stream_position()
                .map_err(|e| error::from_io(&e, Access::Write, what, given))?;
            let wrote = data.write_to(&mut At { file, at }, what, given);
            #[cfg(windows)]
            file.seek(SeekFrom::Start(kept))
                .map_err(|e| error::from_io(&e, Access::Write, what, given))?;
            wrote?
        }
    }
    Ok(data.len())
}

struct Inner {
    file: Option<(File, Slot)>,
}

struct Shared {
    lane: Lane,
    given: PathBuf,
    /// Set on close, so a read or write waiting on a device gives up.
    stop: AtomicBool,
    inner: Mutex<Inner>,
}

impl Shared {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn close(self: &Arc<Self>) {
        self.stop.store(true, Ordering::Release);
        let shared = self.clone();
        self.lane.push(Box::new(move |_| {
            shared.inner().file = None;
        }));
    }
}

struct Handle {
    shared: Arc<Shared>,
    mode: Mode,
    closed: bool,
}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.closed {
            self.shared.close();
        }
    }
}

support::host_state!(handle, handle_new, Handle, FILE_HANDLE, "FileHandle");

unsafe fn mode(g: *mut c_void, bag: u64, what: &str) -> Result<Mode, Bad> {
    unsafe {
        let read = live::opt(g, bag, "read")?;
        let mode = Mode {
            read: read == UNDEF || to_bool(g, read),
            write: live::flag(g, bag, "write")?,
            append: live::flag(g, bag, "append")?,
            create: live::flag(g, bag, "create")?,
            truncate: live::flag(g, bag, "truncate")?,
            exclusive: live::flag(g, bag, "exclusive")?,
        };
        let problem = if !mode.read && !mode.writes() {
            Some("a handle reads, writes or appends; leave read out or set write or append")
        } else if (mode.create || mode.truncate || mode.exclusive) && !mode.writes() {
            Some("create, truncate and exclusive need write or append")
        } else if mode.truncate && mode.append {
            Some("truncate empties the file and append keeps it; pass one of them")
        } else {
            None
        };
        match problem {
            Some(p) => Err(Failure::argument("TypeError", format!("{what}: {p}")).into()),
            None => Ok(mode),
        }
    }
}

std_fn!(fn fs_open(g, args) {
    let what = "fs.open";
    let (v, bag) = (args.arg(0).0, args.arg(1).0);
    Ok(live::promised(g, || {
        let given = live::path_arg(g, v, what, "the path")?;
        let mode = mode(g, bag, what)?;
        let scope = live::scope_of(g);
        let Some(slot) = Slot::take_for(&scope) else {
            return Err(Failure::new("QuotaExceededError", "EMFILE", Slot::exhausted(&scope, what)).at(&given).into());
        };
        let ticket = live::admit(&scope, what, 0)?;
        let shared = Arc::new(Shared {
            lane: Lane::of(scope.clone()),
            given: given.clone(),
            stop: AtomicBool::new(false),
            inner: Mutex::new(Inner { file: None }),
        });
        let (s, lane) = (shared.clone(), shared.lane.clone());
        let (promise, job) = live::task(
            g,
            what,
            None,
            move || {
                let _ticket = ticket;
                let opened = live::checked(scope, what, |c| open(c, &given, mode))?;
                if opened.blocking {
                    live::detach(&s.lane, what)?;
                }
                s.inner().file = Some((opened.file, slot));
                Ok(())
            },
            move |g, ()| unsafe { Ok(handle_new(g, Handle { shared, mode, closed: false })) },
        );
        lane.push(job);
        Ok(promise)
    }))
});

type Work<R> = Box<dyn FnOnce(&mut File, &Path, &AtomicBool) -> Result<R, Failure> + Send>;

/// Queues `work` on the handle's file after what was asked before it; rejects at once when the
/// handle is closed or was not opened for it.
unsafe fn queue<R: Send + 'static>(
    g: *mut c_void,
    this: u64,
    what: &'static str,
    needs: Option<Access>,
    start: impl FnOnce(*mut c_void) -> Result<(Option<u64>, usize, Work<R>), Bad>,
    answer: impl FnOnce(*mut c_void, R) -> Js<u64> + Send + 'static,
) -> Js<u64> {
    unsafe {
        let h = handle(g, this)?;
        let (shared, mode, closed) = (h.shared.clone(), h.mode, h.closed);
        Ok(live::promised(g, || {
            if closed {
                return Err(Failure::new(
                    "InvalidStateError",
                    "EIO",
                    format!("{what}: the handle is closed; open the file again"),
                )
                .into());
            }
            match needs {
                Some(Access::Read) if !mode.read => {
                    return Err(Failure::new(
                        "NotAllowedError",
                        "EACCES",
                        format!("{what}: the handle was opened with read: false"),
                    )
                    .into());
                }
                Some(Access::Write) if !mode.writes() => {
                    return Err(Failure::new(
                        "NoModificationAllowedError",
                        "EACCES",
                        format!("{what}: the handle was opened without write or append"),
                    )
                    .into());
                }
                _ => {}
            }
            let (lent, bytes, work) = start(g)?;
            let ticket = live::admit(&shared.lane.scope(), what, bytes).inspect_err(|_| {
                support::tasks::returned(g, lent);
            })?;
            let s = shared.clone();
            let (promise, job) = live::task(
                g,
                what,
                lent,
                move || {
                    let _ticket = ticket;
                    let closed = || {
                        Failure::new(
                            "InvalidStateError",
                            "EIO",
                            format!("{what}: the handle is closed; open the file again"),
                        )
                    };
                    let mut inner = s.inner();
                    let Some((file, _)) = inner.file.as_mut() else {
                        return Err(closed());
                    };
                    let done = work(file, &s.given, &s.stop);
                    if done.is_err() && s.stop.load(Ordering::Acquire) {
                        return Err(closed());
                    }
                    done
                },
                answer,
            );
            shared.lane.push(job);
            Ok(promise)
        }))
    }
}

unsafe fn at(g: *mut c_void, bag: u64, what: &str) -> Result<Option<u64>, Bad> {
    unsafe {
        let v = live::opt(g, bag, "at")?;
        if v == UNDEF {
            return Ok(None);
        }
        Ok(Some(support::count(g, v, &format!("{what}: at"))? as u64))
    }
}

std_fn!(fn handle_read(g, args) {
    let what = "FileHandle.read";
    let (length, bag) = (args.arg(0).0, args.arg(1).0);
    queue(g, args.this().0, what, Some(Access::Read), |g| unsafe {
        let length = support::count(g, length, &format!("{what}: length"))?;
        if length == 0 {
            return Err(Failure::argument("RangeError", format!("{what}: length must be at least 1; an empty answer means the end")).into());
        }
        if length as u64 > WHOLE_LIMIT {
            return Err(Failure::argument("RangeError", format!("{what}: length is more than the 1 GiB one read takes; read in parts")).into());
        }
        let at = at(g, bag, what)?;
        Ok((None, 0, Box::new(move |file: &mut File, given: &Path, stop: &AtomicBool| {
            read(file, length, at, stop).map_err(|e| error::from_io(&e, Access::Read, what, given))
        }) as Work<Vec<u8>>))
    }, |g, bytes| unsafe { live::uint8_array(g, bytes) })
});

std_fn!(fn handle_write(g, args) {
    let what = "FileHandle.write";
    let (data, bag) = (args.arg(0).0, args.arg(1).0);
    let append = handle(g, args.this().0)?.mode.append;
    queue(g, args.this().0, what, Some(Access::Write), |g| unsafe {
        let at = at(g, bag, what)?;
        if at.is_some() && append {
            return Err(Failure::argument("TypeError", format!("{what}: a handle opened with append writes at the end; leave out at, or open it without append")).into());
        }
        let (data, lent) = live::payload(g, data, UNDEF, what)?;
        Ok((lent, data.copied(), Box::new(move |file: &mut File, given: &Path, stop: &AtomicBool| write(file, &data, at, what, given, stop))
            as Work<u64>))
    }, |_, n| Ok(enc_f64(n as f64)))
});

std_fn!(fn handle_truncate(g, args) {
    let what = "FileHandle.truncate";
    let size = args.arg(0).0;
    let append = handle(g, args.this().0)?.mode.append;
    queue(g, args.this().0, what, Some(Access::Write), |g| unsafe {
        if append {
            return Err(Failure::argument("TypeError", format!("{what}: a handle opened with append only adds to the end; open it with write to truncate")).into());
        }
        let size = support::count(g, size, &format!("{what}: size"))? as u64;
        Ok((None, 0, Box::new(move |file: &mut File, given: &Path, _: &AtomicBool| {
            file.set_len(size).map_err(|e| error::from_io(&e, Access::Write, what, given))
        }) as Work<()>))
    }, live::resolved_undefined)
});

std_fn!(fn handle_sync(g, args) {
    let what = "FileHandle.sync";
    let writes = handle(g, args.this().0)?.mode.writes();
    queue(g, args.this().0, what, None, |_| {
        Ok((None, 0, Box::new(move |file: &mut File, given: &Path, _: &AtomicBool| {
            if !writes {
                return Ok(());
            }
            file.sync_all().map_err(|e| error::from_io(&e, Access::Write, what, given))
        }) as Work<()>))
    }, live::resolved_undefined)
});

std_fn!(fn handle_stat(g, args) {
    let what = "FileHandle.stat";
    queue(g, args.this().0, what, None, |_| {
        Ok((None, 0, Box::new(move |file: &mut File, given: &Path, _: &AtomicBool| {
            file.metadata().map(|m| ops::info(&m)).map_err(|e| error::from_io(&e, Access::Read, what, given))
        }) as Work<Info>))
    }, |g, info| unsafe { live::info_object(g, info) })
});

std_fn!(fn handle_close(g, args) {
    let h = handle(g, args.this().0)?;
    if h.closed {
        return Ok(sk_runtime::host::resolved(g, UNDEF));
    }
    h.closed = true;
    let shared = h.shared.clone();
    shared.stop.store(true, Ordering::Release);
    let s = shared.clone();
    let (promise, job) = live::task(g, "FileHandle.close", None, move || {
        s.inner().file = None;
        Ok(())
    }, live::resolved_undefined);
    shared.lane.push(job);
    Ok(promise)
});

pub(super) const OPEN: (&str, HostFn) = ("open", fs_open);

pub(super) unsafe fn install(g: *mut c_void) {
    unsafe {
        let class = support::class(
            g,
            &ClassSpec {
                name: "FileHandle",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("read", 2, handle_read),
                    ("write", 2, handle_write),
                    ("truncate", 1, handle_truncate),
                    ("sync", 0, handle_sync),
                    ("stat", 0, handle_stat),
                    ("close", 0, handle_close),
                ],
                getters: &[],
                accessors: &[],
            },
        );
        super::symbol_method(
            g,
            class.proto,
            "asyncDispose",
            "[Symbol.asyncDispose]",
            handle_close,
        );
    }
}
