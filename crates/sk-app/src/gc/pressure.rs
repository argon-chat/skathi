//! The OS's low-memory signal: Windows' low-memory resource notification (critical only), macOS's
//! memory-pressure dispatch source, Linux's PSI triggers on /proc/pressure/memory. Where the OS has
//! none or refuses it, nothing is reported.

use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    /// Windows reports only critical.
    #[cfg_attr(windows, allow(dead_code))]
    Moderate,
    Critical,
}

impl Level {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Level::Moderate => "moderate",
            Level::Critical => "critical",
        }
    }
}

/// A level is not reported again within this, unless it rises.
const REPEAT: Duration = Duration::from_secs(10);

static ON: OnceLock<fn(Level)> = OnceLock::new();
static LAST: Mutex<Option<(Instant, Level)>> = Mutex::new(None);

fn report(level: Level) {
    let now = Instant::now();
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|(at, was)| level <= was && now.duration_since(at) < REPEAT) {
            return;
        }
        *last = Some((now, level));
    }
    if let Some(on) = ON.get() {
        on(level);
    }
}

/// Starts the watch once per process. `on` is called on a thread of the watch's own.
pub(crate) fn watch(on: fn(Level)) {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let _ = ON.set(on);
        os::start();
    });
}

#[cfg(windows)]
mod os {
    use super::{report, Level, REPEAT};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMemoryResourceNotification(kind: i32) -> isize;
        fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    }

    const LOW_MEMORY_RESOURCE_NOTIFICATION: i32 = 0;
    const INFINITE: u32 = u32::MAX;
    const WAIT_OBJECT_0: u32 = 0;

    pub(super) fn start() {
        // SAFETY: no preconditions; the handle lives as long as the process.
        let handle = unsafe { CreateMemoryResourceNotification(LOW_MEMORY_RESOURCE_NOTIFICATION) };
        if handle == 0 {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("skathi-memory-pressure".into())
            .stack_size(64 * 1024)
            .spawn(move || loop {
                // SAFETY: a valid notification handle, never closed.
                if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0 {
                    return;
                }
                report(Level::Critical);
                // The object stays signalled while memory is low: it is reported again after this.
                std::thread::sleep(REPEAT);
            });
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::c_void;

    use super::{report, Level};

    #[repr(C)]
    struct SourceType {
        _private: [u8; 0],
    }

    unsafe extern "C" {
        static _dispatch_source_type_memorypressure: SourceType;
        fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
        fn dispatch_source_create(
            kind: *const SourceType,
            handle: usize,
            mask: usize,
            queue: *mut c_void,
        ) -> *mut c_void;
        fn dispatch_set_context(object: *mut c_void, context: *mut c_void);
        fn dispatch_source_set_event_handler_f(
            source: *mut c_void,
            handler: extern "C" fn(*mut c_void),
        );
        fn dispatch_source_get_data(source: *mut c_void) -> usize;
        fn dispatch_resume(object: *mut c_void);
    }

    const DISPATCH_MEMORYPRESSURE_WARN: usize = 0x02;
    const DISPATCH_MEMORYPRESSURE_CRITICAL: usize = 0x04;

    /// The context is the source itself.
    extern "C" fn fired(source: *mut c_void) {
        // SAFETY: called by the source, which is never released.
        let data = unsafe { dispatch_source_get_data(source) };
        if data & DISPATCH_MEMORYPRESSURE_CRITICAL != 0 {
            report(Level::Critical);
        } else if data & DISPATCH_MEMORYPRESSURE_WARN != 0 {
            report(Level::Moderate);
        }
    }

    pub(super) fn start() {
        // SAFETY: libdispatch's C API; the source lives as long as the process.
        unsafe {
            let source = dispatch_source_create(
                &raw const _dispatch_source_type_memorypressure,
                0,
                DISPATCH_MEMORYPRESSURE_WARN | DISPATCH_MEMORYPRESSURE_CRITICAL,
                dispatch_get_global_queue(0, 0),
            );
            if source.is_null() {
                return;
            }
            dispatch_set_context(source, source);
            dispatch_source_set_event_handler_f(source, fired);
            dispatch_resume(source);
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    use super::{report, Level};

    /// Stall in microseconds per window. A window that is a multiple of 2 s is what an
    /// unprivileged process may ask for.
    const TRIGGERS: [(Level, &str); 2] = [
        (Level::Moderate, "some 150000 2000000"),
        (Level::Critical, "full 100000 2000000"),
    ];

    fn trigger(spec: &str) -> Option<File> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/proc/pressure/memory")
            .ok()?;
        // The kernel reads the trigger with its terminating NUL.
        file.write_all(format!("{spec}\0").as_bytes()).ok()?;
        Some(file)
    }

    pub(super) fn start() {
        let watched: Vec<(Level, File)> = TRIGGERS
            .iter()
            .filter_map(|(level, spec)| Some((*level, trigger(spec)?)))
            .collect();
        if watched.is_empty() {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("skathi-memory-pressure".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut fds: Vec<libc::pollfd> = watched
                    .iter()
                    .map(|(_, file)| libc::pollfd {
                        fd: file.as_raw_fd(),
                        events: libc::POLLPRI,
                        revents: 0,
                    })
                    .collect();
                loop {
                    // SAFETY: `fds` holds descriptors `watched` keeps open.
                    let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
                    if n < 0 {
                        if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                        {
                            continue;
                        }
                        return;
                    }
                    let mut fired = None;
                    for (fd, (level, _)) in fds.iter().zip(&watched) {
                        if fd.revents & libc::POLLERR != 0 {
                            return;
                        }
                        if fd.revents & libc::POLLPRI != 0 {
                            fired = fired.max(Some(*level));
                        }
                    }
                    if let Some(level) = fired {
                        report(level);
                    }
                }
            });
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod os {
    pub(super) fn start() {}
}
