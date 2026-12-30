//! A small text report for a Rust panic, a fault or a C++ abort: what happened and the native stack
//! as module and offset, which `sk symbolicate` turns back into names.
//!
//! Everything a handler needs is prepared by [`configure`]. Writing a report allocates nothing, takes
//! no lock and is bounded in time: a fault is written by a thread that waits for it, with a stack of
//! its own, while the faulting thread waits for a limited time and then ends as it would have.

use std::cell::Cell;
use std::panic::PanicHookInfo;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod redact;
mod report;
#[cfg(any(windows, unix))]
mod slot;

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(unix)]
#[path = "unix.rs"]
mod platform;
#[cfg(not(any(windows, unix)))]
#[path = "unsupported.rs"]
mod platform;

pub use report::utc;

/// The file name of the module `address` is in, and its offset there, as a report's stack has it.
#[doc(hidden)]
pub fn locate(address: usize) -> Option<(String, usize)> {
    platform::module_at(address).map(|m| (m.name().to_string(), address - m.base))
}

/// Leaves memory that was reserved and never used out of this process's core dump, as a fault does.
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use platform::core_dump::leave_out_unused_memory;

// The ELF loader's program headers do not describe the appended application image.
#[cfg(target_os = "linux")]
static NATIVE_IMAGE: std::sync::OnceLock<&[u8]> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
#[doc(hidden)]
pub fn set_native_image(image: &'static [u8]) {
    let _ = NATIVE_IMAGE.set(image);
}

/// Reports kept in the folder; the next one replaces the oldest.
const SLOTS: usize = 8;
/// A panic in a loop must not push out the reports of other runs.
const MAX_PANICS: usize = 4;
const FRAMES: usize = 128;
/// How long a faulting thread waits for its report.
const FAULT_LIMIT: Duration = Duration::from_secs(5);

/// What every report of this process says about it.
pub struct Details {
    /// Made when the first report is written.
    pub dir: PathBuf,
    /// The lines a report starts with, `Name: value` each.
    pub lines: Vec<String>,
}

struct State {
    folders: Vec<platform::NativePath>,
    slots: Vec<(platform::NativePath, String)>,
    header: String,
    homes: Vec<String>,
    started: Instant,
}

type Prepare = Box<dyn FnOnce() -> Option<Details> + Send>;
static STATE: AtomicPtr<State> = AtomicPtr::new(std::ptr::null_mut());
static PENDING: Mutex<Option<Prepare>> = Mutex::new(None);
static STARTED: Mutex<Option<Instant>> = Mutex::new(None);

fn state() -> Option<&'static State> {
    // SAFETY: null or a leaked `State`, published once complete.
    unsafe { STATE.load(Ordering::Acquire).as_ref() }
}

/// Catches faults and aborts from here on. Whatever was installed before still runs after the report.
pub fn install() {
    started();
    platform::install();
}

fn started() -> Instant {
    *STARTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Instant::now)
}

/// Where reports go and what they say about the process. `details` runs on the reporting thread, so
/// it costs the caller nothing; without [`install`] it runs here. `None` writes no reports.
pub fn configure(details: impl FnOnce() -> Option<Details> + Send + 'static) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(details));
    if !platform::wake_to_prepare() {
        prepare();
    }
}

static PREPARING: AtomicBool = AtomicBool::new(false);

/// [`prepare`] on the reporting thread, where a fault in it is not one of a report.
#[cfg(any(windows, unix))]
fn prepare_as_reporter() {
    PREPARING.store(true, Ordering::Release);
    // A panic must not end the thread that later faults wait for.
    let _ = std::panic::catch_unwind(prepare);
    PREPARING.store(false, Ordering::Release);
}

/// Runs what [`configure`] left. Before it has run a report has nowhere to go.
fn prepare() {
    let Some(details) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let Some(details) = details() else {
        return;
    };
    let mut folders: Vec<_> = details
        .dir
        .ancestors()
        .filter(|p| p.parent().is_some())
        .map(platform::native_path)
        .collect();
    folders.reverse();
    let slots = (1..=SLOTS)
        .map(|n| {
            let path = details.dir.join(format!("crash-{n}.txt"));
            (platform::native_path(&path), path.display().to_string())
        })
        .collect();
    let mut header = String::from("Skathi crash report 1\n");
    for line in &details.lines {
        header.extend(line.chars().filter(|c| !c.is_control()));
        header.push('\n');
    }
    let state = Box::new(State {
        folders,
        slots,
        header,
        homes: redact::homes(),
        started: started(),
    });
    STATE.store(Box::into_raw(state), Ordering::Release);
}

thread_local! {
    /// The slot of the last report this thread's panic wrote.
    static LAST: Cell<Option<usize>> = const { Cell::new(None) };
}

static WRITING: AtomicBool = AtomicBool::new(false);
static PANICS: AtomicUsize = AtomicUsize::new(0);
static SEEN: [AtomicUsize; MAX_PANICS] = [const { AtomicUsize::new(0) }; MAX_PANICS];

/// Reports panics from here on, after the hook that is installed now has run.
pub fn hook_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        panicked(info);
    }));
}

/// Writes the report of a panic, caught later or not. One place is reported once.
#[inline(never)]
fn panicked(info: &PanicHookInfo<'_>) {
    LAST.set(None);
    let Some(state) = state() else {
        return;
    };
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)");
    // The panic these follow has its own report, with the reason in it.
    if message.starts_with("panic in a ") {
        return;
    }
    let place = info
        .location()
        .map_or(1, |l| l.file().as_ptr() as usize ^ (l.line() as usize) << 1);
    if SEEN.iter().any(|s| s.load(Ordering::Relaxed) == place) {
        return;
    }
    let count = PANICS.fetch_add(1, Ordering::Relaxed);
    let Some(seen) = SEEN.get(count) else {
        return;
    };
    seen.store(place, Ordering::Relaxed);
    let registers = platform::capture();
    let thread = std::thread::current();
    if !begin_writing() {
        return;
    }
    let slot = report::write(
        state,
        &report::Cause::Panic {
            message,
            location: info.location().map(|l| (l.file(), l.line(), l.column())),
        },
        &registers,
        (platform::thread_id(), thread.name().unwrap_or("")),
    );
    WRITING.store(false, Ordering::Release);
    LAST.set(slot);
}

/// Two threads can panic at once; each waits for the other's report, for a while.
fn begin_writing() -> bool {
    for _ in 0..200 {
        if !WRITING.swap(true, Ordering::Acquire) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

static SCRIPT_START: AtomicU32 = AtomicU32::new(0);

/// The app's script is compiled behind `lines` lines of other code, by which its frames are numbered.
pub fn script_starts_after(lines: u32) {
    SCRIPT_START.store(lines, Ordering::Relaxed);
}

/// Adds the JavaScript stack to the report of the panic this thread just caught. The caller read it
/// from the engine after the unwinding, where that is safe.
pub fn javascript(stack: &str) {
    let (Some(slot), Some(state)) = (LAST.take(), state()) else {
        return;
    };
    report::append_javascript(state, slot, stack, SCRIPT_START.load(Ordering::Relaxed));
}
