//! The devtools hook Vue's dev build reports apps and components to. A dev bundle installs it with
//! `setDevtoolsHook(__sk_vue_hook(listener), globalThis)`; perf advice is the listener, and the
//! inspector taps it from Rust while it is attached.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use redjs::ffi::{redjs_context_id, redjs_protect, redjs_unprotect};
use redjs::webapi::util::*;

/// Sees every hook event's arguments, the event name first.
pub type Tap = fn(*mut c_void, &[u64]);

thread_local! {
    static LISTENER: Cell<(u64, u64)> = const { Cell::new((0, UNDEF)) };
    /// Mounted apps by context id, protected until `app:unmount`.
    static APPS: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
    static TAP: Cell<Option<Tap>> = const { Cell::new(None) };
}

fn context(g: *mut c_void) -> u64 {
    // SAFETY: `g` is the live context a host function was called in.
    unsafe { redjs_context_id(g) }
}

pub fn set_tap(tap: Option<Tap>) {
    TAP.with(|t| t.set(tap));
}

/// The Vue apps mounted in context `g`, oldest first.
pub fn apps(g: *mut c_void) -> Vec<u64> {
    let id = context(g);
    APPS.with(|apps| {
        apps.borrow()
            .iter()
            .filter(|(c, _)| *c == id)
            .map(|(_, app)| *app)
            .collect()
    })
}

crate::host_fn!(fn js_noop(_g, _args) { UNDEF });

crate::host_fn!(fn js_emit(g, args) {
    let argv: Vec<u64> = (0..args.argc()).map(|i| args.arg(i).0).collect();
    let (event, app) = (argv.first().copied().unwrap_or(UNDEF), argv.get(1).copied().unwrap_or(UNDEF));
    if is_cell(app) {
        // SAFETY: `event` is an argument of this call.
        match unsafe { read_string(g, event) }.as_deref() {
            Some("app:init") => {
                // SAFETY: kept until `app:unmount`; entries of a gone context never match again.
                unsafe { redjs_protect(g, app) };
                APPS.with(|apps| apps.borrow_mut().push((context(g), app)));
            }
            Some("app:unmount") => {
                let id = context(g);
                let gone = APPS.with(|apps| {
                    let mut apps = apps.borrow_mut();
                    let at = apps.iter().position(|&(c, a)| c == id && a == app)?;
                    Some(apps.remove(at).1)
                });
                if let Some(app) = gone {
                    // SAFETY: protected at `app:init` in this context.
                    unsafe { redjs_unprotect(g, app) };
                }
            }
            _ => {}
        }
    }
    let (owner, listener) = LISTENER.get();
    if is_cell(listener) && owner == context(g) {
        // SAFETY: protected while it is the listener of this context.
        let _ = unsafe { call(g, listener, UNDEF, &argv) };
    }
    if let Some(tap) = TAP.get() {
        tap(g, &argv);
    }
    UNDEF
});

crate::host_fn!(fn js_vue_hook(g, args) {
    let listener = args.arg(0).0;
    let listener = if is_cell(listener) { listener } else { UNDEF };
    // SAFETY: values of this live context; the old listener is released only in its own context.
    unsafe {
        if is_cell(listener) {
            redjs_protect(g, listener);
        }
        let (owner, old) = LISTENER.replace((context(g), listener));
        if is_cell(old) && owner == context(g) {
            redjs_unprotect(g, old);
        }
        make_hook(g)
    }
});

unsafe fn make_hook(g: *mut c_void) -> u64 {
    unsafe {
        let hook = new_object(g, UNDEF);
        define(g, hook, "enabled", TRUE, 0);
        define(g, hook, "appRecords", new_array(g), 0);
        let noop = make_fn(g, "on", 0, js_noop);
        for name in ["on", "once", "off"] {
            define(g, hook, name, noop, 2);
        }
        define(g, hook, "emit", make_fn(g, "emit", 1, js_emit), 2);
        hook
    }
}

/// Installs the hook Vue reads when creating a production renderer with DevTools enabled.
#[doc(hidden)]
pub fn install_global(rt: &crate::JsRuntime) {
    let g = rt.raw();
    // SAFETY: the runtime owns this thread's live context.
    unsafe {
        define(
            g,
            global(g),
            "__VUE_DEVTOOLS_GLOBAL_HOOK__",
            make_hook(g),
            2,
        )
    };
}

pub(crate) unsafe fn install(g: *mut c_void) {
    unsafe {
        define(
            g,
            global(g),
            "__sk_vue_hook",
            make_fn(g, "__sk_vue_hook", 1, js_vue_hook),
            2,
        );
    }
}

fn global(g: *mut c_void) -> u64 {
    // SAFETY: `g` is a live context.
    unsafe { crate::host::global(g) }
}
