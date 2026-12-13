use super::{boundary, embed, input, js, HostContext, Report, Slice, CLOSED, START_ERROR};
use sk_app::js::{JsDispatcher, PostError};
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

#[repr(C)]
pub(super) struct Context {
    storage_dir: Slice,
    generation: u64,
}

type Hook = unsafe extern "C" fn(*mut c_void, *const Context);

#[repr(C)]
pub(super) struct Hooks {
    frame: Option<Hook>,
    reload: Option<Hook>,
    shutdown: Option<Hook>,
    release: Option<unsafe extern "C" fn(*mut c_void)>,
    user: *mut c_void,
}

// SAFETY: the caller lends these hooks to the UI thread until release.
unsafe impl Send for Hooks {}

impl Drop for Hooks {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            // SAFETY: options transfer one registration, including on startup failure.
            unsafe { release(self.user) };
        }
    }
}

struct State {
    dispatcher: JsDispatcher,
    directory: String,
}

static STATE: OnceLock<State> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Default)]
struct Borrow {
    context: *const Context,
    host: *const c_void,
}

thread_local! {
    static CURRENT: Cell<Borrow> = Cell::default();
}

struct Restore(Borrow);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

pub(super) unsafe fn host_context<'a>(
    context: *const Context,
) -> Result<&'a HostContext<'a>, Report> {
    let current = CURRENT.get();
    if context.is_null() || current.context != context {
        return Err(Report::invalid(
            "use the current Skathi context on its callback thread",
        ));
    }
    // SAFETY: scoped installs this borrow only until the callback returns.
    Ok(unsafe { &*current.host.cast::<HostContext<'a>>() })
}

pub(super) unsafe fn context_generation(context: *const Context) -> u64 {
    if !context.is_null() && context == CURRENT.get().context {
        // SAFETY: the thread's current context is still borrowed by scoped.
        unsafe { (*context).generation }
    } else {
        0
    }
}

pub(super) fn generation_is_live(generation: u64) -> bool {
    generation != 0 && GENERATION.load(Ordering::Acquire) == generation
}

pub(super) fn scoped<R>(host: &HostContext<'_>, invoke: impl FnOnce(*const Context) -> R) -> R {
    let context = Context {
        storage_dir: Slice::borrowed(STATE.get().expect("installed").directory.as_bytes()),
        generation: GENERATION.load(Ordering::Acquire),
    };
    let _restore = Restore(CURRENT.replace(Borrow {
        context: &context,
        host: ptr::from_ref(host).cast(),
    }));
    js::with_scope(host, context.generation, || invoke(&context))
}

fn invoke(hook: Hook, user: *mut c_void) {
    embed::with_host_context(|host| {
        scoped(host, |context| {
            // SAFETY: the registration and context remain live throughout this call.
            unsafe { hook(user, context) };
        })
    });
}

pub(super) fn install(host: &HostContext<'_>, hooks: Hooks) {
    STATE.get_or_init(|| State {
        dispatcher: host.dispatcher(),
        directory: host
            .storage_dir()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    });
    GENERATION.store(1, Ordering::Release);
    let hooks = Rc::new(hooks);
    if let Some(frame) = hooks.frame {
        let registration = hooks.clone();
        host.on_frame(move || {
            if GENERATION.load(Ordering::Acquire) != 0 {
                invoke(frame, registration.user);
            }
        });
    }
    let reload = hooks.clone();
    host.on_reload(move |_| {
        GENERATION.fetch_add(1, Ordering::AcqRel);
        super::render::clear_frames();
        js::reset();
        if let Some(hook) = reload.reload {
            invoke(hook, reload.user);
        }
    });
    host.on_shutdown(move |_| {
        if GENERATION.load(Ordering::Acquire) != 0 {
            if let Some(shutdown) = hooks.shutdown {
                invoke(shutdown, hooks.user);
            }
            abort();
        }
    });
}

pub(super) fn abort() {
    GENERATION.store(0, Ordering::Release);
    super::render::clear_frames();
    js::reset();
}

struct Work {
    callback: Option<Hook>,
    user: *mut c_void,
}

// SAFETY: only the UI callback or a single cancellation may consume user.
unsafe impl Send for Work {}

impl Work {
    fn deliver(mut self, generation: u64) {
        if generation_is_live(generation) {
            embed::with_host_context(|host| {
                scoped(host, |context| {
                    let callback = self.callback.take().expect("single delivery");
                    // SAFETY: the callback borrows the UI context until it returns.
                    unsafe { callback(self.user, context) };
                })
            });
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        if let Some(cancel) = self.callback.take() {
            // SAFETY: the queue rejected or discarded this item before delivery.
            unsafe { cancel(self.user, ptr::null()) };
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_dispatch(
    generation: u64,
    callback: Option<Hook>,
    user: *mut c_void,
) -> Report {
    boundary(|| {
        let work = Work { callback, user };
        if callback.is_none() {
            return Err(Report::invalid("supply a dispatch callback"));
        }
        let closed = || Report::new(CLOSED, 0, "the page is no longer active".into());
        let state = STATE.get().ok_or_else(closed)?;
        if !generation_is_live(generation) {
            return Err(closed());
        }
        state
            .dispatcher
            .post(move |_| work.deliver(generation))
            .map_err(|error| match error {
                PostError::Full => Report::new(super::QUEUE_FULL, 0, error.to_string()),
                PostError::Closed => closed(),
            })?;
        Ok(Report::ok())
    })
}

#[repr(C)]
struct Cookie {
    url: Slice,
    name: Slice,
    value: Slice,
    domain: Slice,
    path: Slice,
    expires: i64,
    flags: u32,
    same_site: u32,
}

fn service_error(message: String) -> Report {
    Report::new(START_ERROR, 0, message)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_set_cookie(context: *const Context, cookie: *const Cookie) -> Report {
    boundary(|| {
        // SAFETY: the caller lends the structure and all strings until return.
        let (host, cookie) = unsafe {
            let host = host_context(context)?;
            let cookie = &input(cookie, 1)?[0];
            if cookie.flags & !7 != 0 {
                return Err(Report::invalid("use known cookie flags"));
            }
            let optional = |text: &str| (!text.is_empty()).then(|| text.to_owned());
            let expires = if cookie.flags & 4 == 0 {
                None
            } else {
                let time = std::time::UNIX_EPOCH;
                let seconds = std::time::Duration::from_secs(cookie.expires.unsigned_abs());
                Some(
                    if cookie.expires >= 0 {
                        time.checked_add(seconds)
                    } else {
                        time.checked_sub(seconds)
                    }
                    .ok_or(
                        "cookie expiry is out of range. Supply a valid Unix timestamp in seconds \
                         or omit SKATHI_COOKIE_EXPIRES for a session cookie",
                    )?,
                )
            };
            (
                host,
                embed::HostCookie {
                    url: cookie.url.text()?.to_owned(),
                    name: cookie.name.text()?.to_owned(),
                    value: cookie.value.text()?.to_owned(),
                    domain: optional(cookie.domain.text()?),
                    path: optional(cookie.path.text()?),
                    secure: cookie.flags & 1 != 0,
                    http_only: cookie.flags & 2 != 0,
                    same_site: match cookie.same_site {
                        0 => embed::SameSite::Unspecified,
                        1 => embed::SameSite::None,
                        2 => embed::SameSite::Lax,
                        3 => embed::SameSite::Strict,
                        _ => return Err(Report::invalid("use a known SameSite value")),
                    },
                    expires,
                },
            )
        };
        host.set_cookie(cookie).map_err(service_error)?;
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_read_secret(context: *const Context, name: Slice) -> Report {
    boundary(|| {
        // SAFETY: the name remains valid throughout the call.
        let (host, name) = unsafe { (host_context(context)?, name.text()?) };
        match host.read_secret(name).map_err(service_error)? {
            Some(secret) => Ok(Report::new(super::OK, 0, secret)),
            None => Ok(Report::ok()),
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_write_secret(
    context: *const Context,
    name: Slice,
    value: Slice,
) -> Report {
    boundary(|| {
        // SAFETY: the strings remain valid throughout the call.
        let (host, name, value) = unsafe { (host_context(context)?, name.text()?, value.utf8()?) };
        host.write_secret(name, value).map_err(service_error)?;
        Ok(Report::ok())
    })
}
