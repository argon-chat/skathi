#![cfg(any(feature = "c_api", feature = "c_api_dev"))]

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::Arc;

use sk_app::embed::{self, Builder, Handle, HostContext};

mod context;
mod js;
mod module;
mod render;
mod settings;
mod value;

use context::{context_generation, host_context, Context, Hooks};

const OK: i32 = 0;
const INVALID_ARGUMENT: i32 = 1;
const PAYLOAD_ERROR: i32 = 2;
const ALREADY_STARTED: i32 = 3;
const LAUNCH_EXIT: i32 = 4;
const START_ERROR: i32 = 5;
const UNCLEAN_EXIT: i32 = 6;
const PANIC: i32 = 7;
const CLOSED: i32 = 8;
const QUEUE_FULL: i32 = 9;
const JS_EXCEPTION: i32 = 10;

const HIDDEN: u32 = 1;
const NO_ACTIVATE: u32 = 2;
const DESKTOP_LAUNCH: u32 = 4;
const ENCRYPT_STORAGE: u32 = 8;
const PLAIN_STORAGE: u32 = 16;
const FLAGS: u32 = HIDDEN | NO_ACTIVATE | DESKTOP_LAUNCH | ENCRYPT_STORAGE | PLAIN_STORAGE;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Slice {
    data: *const u8,
    len: usize,
}

impl Slice {
    fn borrowed(bytes: &[u8]) -> Self {
        Self {
            data: bytes.as_ptr(),
            len: bytes.len(),
        }
    }

    unsafe fn bytes(&self) -> Result<&[u8], &'static str> {
        // SAFETY: the C caller lends all input buffers for the duration of this call.
        unsafe { input(self.data, self.len) }
    }

    unsafe fn utf8(&self) -> Result<&str, &'static str> {
        // SAFETY: same input lifetime as bytes.
        std::str::from_utf8(unsafe { self.bytes()? }).map_err(|_| "use UTF-8 for text")
    }

    unsafe fn text(&self) -> Result<&str, Report> {
        // SAFETY: same input lifetime as bytes.
        let text = unsafe { self.utf8()? };
        if text.contains('\0') {
            return Err(Report::invalid(
                "remove embedded NULs from names, paths and arguments",
            ));
        }
        Ok(text)
    }
}

unsafe fn input<'a, T>(data: *const T, len: usize) -> Result<&'a [T], &'static str> {
    if len == 0 {
        return Ok(&[]);
    }
    if data.is_null() || !data.is_aligned() || len > isize::MAX as usize / size_of::<T>() {
        return Err("pass a valid buffer and length");
    }
    // SAFETY: the caller guarantees len initialized elements for the duration of the call.
    Ok(unsafe { std::slice::from_raw_parts(data, len) })
}

#[repr(C)]
struct Report {
    status: i32,
    exit_code: i32,
    message: Slice,
}

impl From<&'static str> for Report {
    fn from(reason: &'static str) -> Self {
        Self::invalid(reason)
    }
}

impl Report {
    fn ok() -> Self {
        Self {
            status: OK,
            exit_code: 0,
            message: Slice::default(),
        }
    }

    fn new(status: i32, exit_code: i32, message: String) -> Self {
        let data = Box::into_raw(message.into_bytes().into_boxed_slice());
        Self {
            status,
            exit_code,
            message: Slice {
                data: data.cast(),
                len: data.len(),
            },
        }
    }

    fn invalid(reason: &str) -> Self {
        Self::new(INVALID_ARGUMENT, 0, reason.to_owned())
    }

    fn start_error(error: embed::Error) -> Self {
        use embed::Error;
        let (status, code) = match error {
            Error::MainThreadRequired => {
                return Self::new(
                    START_ERROR,
                    0,
                    "on macOS call skathi_run_on_main_thread from the process main thread".into(),
                )
            }
            Error::AlreadyStarted => (ALREADY_STARTED, 0),
            Error::Module(_) => (INVALID_ARGUMENT, 0),
            Error::Payload(_) | Error::NoPayload => (PAYLOAD_ERROR, 0),
            Error::LaunchExit(code) => (LAUNCH_EXIT, code),
            _ => (START_ERROR, 0),
        };
        Self::new(status, code, error.to_string())
    }
}

fn boundary(f: impl FnOnce() -> Result<Report, Report>) -> Report {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(report) | Err(report)) => report,
        Err(_) => Report::new(PANIC, 1, "the Skathi engine panicked".into()),
    }
}

#[unsafe(no_mangle)]
extern "C" fn skathi_run_isolate_helper_if_requested() {
    if catch_unwind(sk_app::isolator::run_helper_if_requested).is_err() {
        std::process::exit(1);
    }
}

#[unsafe(no_mangle)]
extern "C" fn skathi_run_inspector() {
    if catch_unwind(sk_app::run_exe).is_err() {
        std::process::exit(1);
    }
}

#[unsafe(no_mangle)]
extern "C" fn skathi_host_info() -> Report {
    boundary(|| Ok(Report::new(OK, 0, embed::host_info_json())))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_add_certificate_pin(origin: Slice, fingerprint: Slice) -> Report {
    boundary(|| {
        // SAFETY: the C caller lends both UTF-8 slices for this call.
        unsafe { embed::add_certificate_pin(origin.text()?, fingerprint.text()?)? };
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_remove_certificate_pin(origin: Slice, fingerprint: Slice) -> Report {
    boundary(|| {
        // SAFETY: the C caller lends both UTF-8 slices for this call.
        unsafe { embed::remove_certificate_pin(origin.text()?, fingerprint.text()?)? };
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_visit_certificate_pins(
    visit: Option<unsafe extern "C" fn(*mut c_void, Slice, Slice)>,
    user: *mut c_void,
) -> Report {
    boundary(|| {
        let visit = visit.ok_or("Pass a certificate pin visitor")?;
        for (origin, fingerprint) in embed::certificate_pins() {
            // SAFETY: both slices live until the synchronous visitor returns.
            unsafe {
                visit(
                    user,
                    Slice::borrowed(origin.as_bytes()),
                    Slice::borrowed(fingerprint.as_bytes()),
                )
            };
        }
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_result_free(report: Report) {
    let Slice { data, len } = report.message;
    if !data.is_null() {
        // SAFETY: exactly one free per report, with the original allocation and length.
        drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(data.cast_mut(), len)) });
    }
}

#[repr(C)]
struct Callbacks {
    setup: Option<unsafe extern "C" fn(*mut c_void, *const Context) -> i32>,
    release: Option<unsafe extern "C" fn(*mut c_void)>,
    user: *mut c_void,
}

// SAFETY: the caller permits moving these callbacks to the UI thread until release.
unsafe impl Send for Callbacks {}

impl Callbacks {
    fn run(self, host: &HostContext, hooks: Hooks) -> Result<(), String> {
        context::install(host, hooks);
        if let Some(setup) = self.setup {
            let code = context::scoped(host, |context| {
                // SAFETY: the registration and context outlive this callback.
                unsafe { setup(self.user, context) }
            });
            if code != 0 {
                context::abort();
                return Err(format!("the setup callback returned {code}"));
            }
        }
        Ok(())
    }
}

impl Drop for Callbacks {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            // SAFETY: start takes ownership of user once, even if validation fails.
            unsafe { release(self.user) };
        }
    }
}

#[repr(C)]
struct Options {
    payload_file: Slice,
    payload_bytes: Slice,
    data_dir: Slice,
    inspector_exe: Slice,
    args: *const Slice,
    arg_count: usize,
    flags: u32,
    callbacks: Callbacks,
    modules: *const module::Descriptor,
    module_count: usize,
    hooks: Hooks,
    settings: *const settings::Setting,
    setting_count: usize,
}

impl Options {
    unsafe fn take(options: *const Self) -> Result<Self, Report> {
        if options.is_null() || !options.is_aligned() {
            return Err(Report::invalid("supply Skathi options"));
        }
        // SAFETY: the caller passes initialized options and transfers the setup registration.
        Ok(unsafe { options.read() })
    }

    unsafe fn builder(self) -> Result<Builder, Report> {
        if self.flags & !FLAGS != 0
            || self.flags & (ENCRYPT_STORAGE | PLAIN_STORAGE) == (ENCRYPT_STORAGE | PLAIN_STORAGE)
        {
            return Err(Report::invalid(
                "use known flags and at most one storage mode",
            ));
        }
        if self.flags & DESKTOP_LAUNCH != 0 && self.arg_count != 0 {
            return Err(Report::invalid(
                "omit args when desktop launch reads the process command line",
            ));
        }
        // SAFETY: all views are borrowed from the caller and copied into the builder here.
        let (file, bytes, dir, inspector, args) = unsafe {
            (
                self.payload_file.text()?,
                self.payload_bytes.bytes()?,
                self.data_dir.text()?,
                self.inspector_exe.text()?,
                input(self.args, self.arg_count)?,
            )
        };
        let mut builder = match (cfg!(feature = "c_api"), file.is_empty(), bytes.is_empty()) {
            (true, false, true) => Builder::new().payload_file(file),
            (true, true, false) => Builder::new().payload_bytes(bytes),
            (false, true, true) if std::env::var_os("SK_DIST").is_some_and(|s| !s.is_empty()) => {
                Builder::new()
            }
            (false, ..) => {
                return Err(Report::invalid(
                    "the dev engine needs SK_DIST and no payload; start it with sk dev --exe",
                ))
            }
            _ => {
                return Err(Report::invalid(
                    "supply exactly one payload file or byte buffer",
                ))
            }
        };
        if !dir.is_empty() {
            builder = builder.data_dir(dir);
        }
        if !inspector.is_empty() {
            builder = builder.inspector_exe(inspector);
        }
        if self.flags & (ENCRYPT_STORAGE | PLAIN_STORAGE) != 0 {
            builder = builder.storage_encrypted(self.flags & ENCRYPT_STORAGE != 0);
        }
        // SAFETY: the option descriptors are borrowed and copied before startup.
        builder = unsafe { settings::apply(builder, self.settings, self.setting_count)? };
        let mut argv = Vec::with_capacity(args.len());
        for arg in args {
            // SAFETY: argument text is also borrowed until start returns.
            argv.push(unsafe { arg.text()? }.to_owned());
        }
        // SAFETY: module descriptors are copied during start. The callbacks have app lifetime.
        let modules = unsafe { input(self.modules, self.module_count)? };
        for module in modules {
            // SAFETY: every nested descriptor remains valid until start returns.
            builder = unsafe { module.register(builder)? };
        }
        let callbacks = self.callbacks;
        let hooks = self.hooks;
        Ok(builder
            .setup(move |host| callbacks.run(host, hooks))
            .args(argv)
            .visible(self.flags & HIDDEN == 0)
            .activate(self.flags & NO_ACTIVATE == 0)
            .desktop_launch(self.flags & DESKTOP_LAUNCH != 0))
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_start(options: *const Options, out: *mut *const Handle) -> Report {
    boundary(|| {
        if !out.is_null() {
            // SAFETY: out points to a writable handle slot when provided.
            unsafe { out.write(ptr::null()) };
        }
        // SAFETY: start takes the setup registration even if the caller omitted out.
        let options = unsafe { Options::take(options)? };
        if out.is_null() {
            return Err(Report::invalid("supply an output handle"));
        }
        // SAFETY: no input views escape this call.
        let builder = unsafe { options.builder()? };
        let handle = builder.spawn_in_process().map_err(Report::start_error)?;
        // SAFETY: the output slot was checked above. The caller owns one strong reference.
        unsafe { out.write(Arc::into_raw(Arc::new(handle))) };
        Ok(Report::ok())
    })
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_run_on_main_thread(
    options: *const Options,
    started: Option<unsafe extern "C" fn(*mut c_void, *const Handle)>,
    user: *mut c_void,
) -> Report {
    boundary(|| {
        // SAFETY: the same inputs and setup transfer as skathi_start.
        let builder = unsafe { Options::take(options)?.builder()? };
        let user = user.expose_provenance();
        builder
            .run_in_process_on_main_thread(move |handle| {
                if let Some(started) = started {
                    // SAFETY: the host lends user to the lifecycle thread. The handle is borrowed.
                    unsafe { started(ptr::with_exposed_provenance_mut(user), handle) };
                }
            })
            .map_err(Report::start_error)?;
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_wait_ready(handle: *const Handle) -> Report {
    boundary(|| {
        // SAFETY: callers keep the handle alive until all operations return.
        let handle =
            unsafe { handle.as_ref() }.ok_or_else(|| Report::invalid("supply a handle"))?;
        handle
            .wait_ready()
            .map_err(|exit| Report::new(START_ERROR, exit.exit_code, exit.summary))?;
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_wait(handle: *const Handle) -> Report {
    boundary(|| {
        // SAFETY: callers keep the handle alive until all operations return.
        let handle =
            unsafe { handle.as_ref() }.ok_or_else(|| Report::invalid("supply a handle"))?;
        let exit = handle.wait();
        let status = if exit.clean { OK } else { UNCLEAN_EXIT };
        Ok(Report::new(status, exit.exit_code, exit.summary))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_show(handle: *const Handle) -> i32 {
    // SAFETY: callers keep the handle alive until all operations return.
    catch_unwind(|| i32::from(unsafe { handle.as_ref() }.is_some_and(Handle::show))).unwrap_or(0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_close(handle: *const Handle) {
    let _ = catch_unwind(|| {
        // SAFETY: callers keep the handle alive until all operations return.
        if let Some(handle) = unsafe { handle.as_ref() } {
            handle.close();
        }
    });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_release(handle: *const Handle) {
    if !handle.is_null() {
        // SAFETY: the caller returns its one reference after the last operation.
        drop(unsafe { Arc::from_raw(handle) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn certificate_pins_roundtrip() {
        type Rows = Vec<(String, String)>;
        unsafe extern "C" fn visit(user: *mut c_void, name: Slice, fp: Slice) {
            // SAFETY: user points to the caller's rows and both slices live through this call.
            unsafe {
                (*user.cast::<Rows>())
                    .push((name.utf8().unwrap().into(), fp.utf8().unwrap().into()));
            }
        }
        let name = Slice::borrowed(b"https://media.invalid:8443");
        let digest = "AB".repeat(32);
        let fp = Slice::borrowed(digest.as_bytes());
        let mut rows = Rows::new();
        // SAFETY: inputs and visitor state outlive the calls.
        unsafe {
            assert_eq!(skathi_add_certificate_pin(name, fp).status, OK);
            assert_eq!(
                skathi_visit_certificate_pins(Some(visit), ptr::from_mut(&mut rows).cast()).status,
                OK
            );
            assert!(rows.contains(&(name.utf8().unwrap().to_owned(), digest.to_lowercase())));
            assert_eq!(skathi_remove_certificate_pin(name, fp).status, OK);
            assert!(!embed::certificate_pins()
                .iter()
                .any(|row| row.0 == "https://media.invalid:8443"));
        }
    }

    #[test]
    fn desktop_layout() {
        assert_eq!((size_of::<Slice>(), align_of::<Slice>()), (16, 8));
        assert_eq!((size_of::<Report>(), offset_of!(Report, message)), (24, 8));
        assert_eq!(offset_of!(Options, flags), 80);
        assert_eq!(offset_of!(Options, callbacks), 88);
        assert_eq!(offset_of!(Options, modules), 112);
        assert_eq!(offset_of!(Options, hooks), 128);
        assert_eq!(offset_of!(Options, settings), 168);
        assert_eq!(size_of::<Options>(), 184);
        assert_eq!(size_of::<module::Descriptor>(), 64);
    }

    #[test]
    fn panic_returns_an_owned_error() {
        let report = boundary(|| panic!("test panic"));
        assert_eq!(report.status, PANIC);
        assert_ne!(report.message.len, 0);
        // SAFETY: the report has not been freed.
        unsafe { skathi_result_free(report) };
    }
}
