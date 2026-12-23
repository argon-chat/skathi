//! The `skathi:*` modules a host provides itself.
//! Their objects hang off the hidden global `__sk_std`, which the runtime's `std/*.ts` export.

use std::ffi::c_void;

use sk_runtime::redjs::webapi::domexception;
use sk_runtime::redjs::webapi::util::*;
use sk_runtime::{host, JsRuntime};

use support::std_fn;

mod app;
mod binary;
mod collections;
pub(crate) mod diagnostics;
mod encoding;
mod ffi;
mod fs;
mod gpu;
mod hid;
mod image;
mod intrinsics;
pub(crate) mod isolator;
pub(crate) mod memory;
mod network;
mod os;
mod power;
mod process;
mod runtime;
mod serial;
mod sqlite;
mod support;
pub(crate) use support::tasks::queued;
pub(crate) mod svg_image;
mod text;
mod time;
mod toml;
mod units;
mod usb;

#[cfg(all(feature = "webgpu", feature = "storages"))]
pub(crate) use gpu::apply_pipeline_cache;
pub(crate) use os::ARCH;
#[cfg(sk_debugger)]
pub(crate) use runtime::app_native;
#[cfg(feature = "native-aot")]
pub(crate) use runtime::set_app_native;

pub(crate) use diagnostics::{
    end_session as end_diagnostics_session, flush_at_exit as flush_diagnostics, lifecycle, set_gpu,
    Gpu,
};

/// The app's folder that holds its data folder, where the host keeps files of its own.
pub(crate) fn own_folder() -> Option<std::path::PathBuf> {
    Some(fs::dirs::layout()?.data.parent()?.to_path_buf())
}

/// Every `skathi:*` module of Skathi's own library, as `STD_MODULES` in packages/cli/runtime-path.ts.
/// Each is importable in every host; one whose part was left out throws NotSupportedError when used.
pub(crate) const MODULES: &[&str] = &[
    "app",
    "binary",
    "collections",
    "diagnostics",
    "encoding",
    "ffi",
    "fs",
    "gamepad",
    "gpu",
    "hid",
    "image",
    "intrinsics",
    "isolator",
    "memory",
    "network",
    "numeric",
    "os",
    "power",
    "process",
    "runtime",
    "serial",
    "sqlite",
    "text",
    "time",
    "toml",
    "units",
    "usb",
];

/// The modules of [`MODULES`] whose part this host was built with; the rest import as stand-ins.
pub(crate) fn carried() -> impl Iterator<Item = &'static str> {
    MODULES.iter().copied().filter(|name| match *name {
        "ffi" => cfg!(feature = "ffi"),
        "fs" => cfg!(feature = "fs"),
        "gamepad" => cfg!(feature = "gamepad"),
        "gpu" => cfg!(feature = "webgpu"),
        "hid" => cfg!(feature = "hid"),
        "network" => cfg!(any(feature = "network", feature = "sockets")),
        "power" => cfg!(feature = "power"),
        "process" => cfg!(feature = "process"),
        "sqlite" => cfg!(feature = "sqlite"),
        "serial" => cfg!(feature = "serial"),
        "usb" => cfg!(feature = "usb"),
        _ => true,
    })
}

/// The modules of [`MODULES`] a worker has, as `WORKER_STD_MODULES` in packages/cli/runtime-path.ts.
pub(crate) const WORKER_MODULES: &[&str] = &[
    "binary",
    "collections",
    "encoding",
    "ffi",
    "fs",
    "gpu",
    "image",
    "intrinsics",
    "memory",
    "network",
    "numeric",
    "os",
    "power",
    "process",
    "runtime",
    "sqlite",
    "text",
    "time",
    "toml",
    "units",
];

/// The property of `__sk_std` a module's TS part reads.
fn std_key(module: &str) -> &str {
    match module {
        "gamepad" => "gamepads",
        other => other,
    }
}

/// Which context `__sk_std` is made for: the window's has every module, a worker's those of
/// [`WORKER_MODULES`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    Main,
    Worker,
    Isolate,
}

pub(super) const ISOLATE_MODULES: &[&str] = &[
    "binary",
    "collections",
    "encoding",
    "image",
    "numeric",
    "power",
    "sqlite",
    "text",
    "time",
    "toml",
    "units",
];

/// Kills every child process `skathi:process` started.
#[cfg_attr(not(feature = "process"), allow(dead_code))]
pub(crate) fn end_processes() {
    process::end_all();
}

unsafe fn frozen(g: *mut c_void, object: u64) -> u64 {
    unsafe {
        let freeze = get(g, get(g, host::global(g), "Object"), "freeze");
        let _ = call(g, freeze, UNDEF, &[object]);
        object
    }
}

/// The window's `__sk_std`, and the hooks that give each worker its own.
pub(crate) fn install(rt: &JsRuntime) {
    let g = rt.raw();
    if let Some(id) = sk_runtime::redjs::context::id_of(g) {
        support::tasks::set_main(id);
    }
    use sk_runtime::redjs::webapi::worker;
    // SAFETY: the init hook runs on the worker's thread with its context locked, before its script.
    worker::set_worker_init(|info, g| unsafe {
        power::set_worker(info.id);
        install_profile(g, Profile::Worker, &[]);
        #[cfg(sk_devtools)]
        crate::devtools::worker_started(info, g);
    });
    // No JS runs here: the context's VM is destroyed right after, and the finalizers of its host
    // objects then close what a JS object owns.
    worker::set_worker_exit(|_, id| {
        #[cfg(sk_devtools)]
        crate::devtools::worker_ended(id);
        support::tasks::forget(id);
        power::worker_exit();
        runtime::gc::forget(id);
        sqlite::forget(id);
        fs::forget_thread();
        process::forget_thread();
        ffi::forget(id);
        network::forget(id);
    });
    unsafe { install_profile(g, Profile::Main, &[]) };
}

/// `__sk_std` in `g` with the modules of `profile`.
///
/// # Safety
/// `g` is a live context of the calling thread, which holds its lock.
pub(crate) unsafe fn install_profile(g: *mut c_void, profile: Profile, grants: &[String]) -> u64 {
    support::tasks::register();
    let main = profile == Profile::Main;
    unsafe {
        if profile == Profile::Isolate {
            let std = new_object(g, NULL);
            let granted = |name| {
                grants
                    .iter()
                    .any(|grant| grant.strip_prefix("skathi:") == Some(name))
            };
            if granted("fs") {
                fs::install(g, std, profile);
            }
            if granted("network") {
                network::install(g, std, profile);
            }
            if granted("time") || granted("units") {
                time::install(g, std);
            }
            for name in ISOLATE_MODULES.iter().copied().filter(|name| granted(name)) {
                match name {
                    "binary" => binary::install(g, std),
                    "collections" => collections::install(g, std),
                    "encoding" => encoding::install(g, std),
                    "image" => {
                        support::slot_set(g, std, "skathi.NativeBuffer", memory::install_buffer(g));
                        image::install(g, std);
                    }
                    "power" => power::install(g, std, profile),
                    "sqlite" => sqlite::install(g, std, profile),
                    "text" => text::install(g, std),
                    "toml" => toml::install(g, std),
                    "units" => units::install(g, std),
                    _ => {}
                }
            }
            return std;
        }
        let std = host::install_object(g, "__sk_std", UNDEF);
        sk_runtime::redjs::webapi::image::set_svg_image_resolver(
            g,
            svg_image::web_key,
            |_, _, key| svg_image::read(key),
        );
        if main {
            app::install(g, std);
            isolator::install(g, std);
        }
        os::install(g, std);
        runtime::install(g, std, profile);
        binary::install(g, std);
        collections::install(g, std);
        if main {
            diagnostics::install(g, std);
        }
        encoding::install(g, std);
        ffi::install(g, std);
        fs::install(g, std, profile);
        gpu::install(g, std);
        if main {
            hid::install(g, std);
        }
        image::install(g, std);
        intrinsics::install(g, std);
        memory::install(g, std);
        network::install(g, std, profile);
        power::install(g, std, profile);
        process::install(g, std);
        if main {
            serial::install(g, std);
        }
        sqlite::install(g, std, profile);
        text::install(g, std);
        time::install(g, std);
        units::install(g, std);
        if main {
            usb::install(g, std);
        }
        toml::install(g, std);
        if !main {
            for module in MODULES.iter().filter(|m| !WORKER_MODULES.contains(m)) {
                not_in_worker(g, std, std_key(module), &format!("skathi:{module}"));
            }
        }
        std
    }
}

/// `refuse_in_worker` naming `shown`.
unsafe fn refusal(g: *mut c_void, key: &str, shown: &str) -> Option<u64> {
    unsafe {
        let refuse = make_fn(g, key, 0, refuse_in_worker);
        call(
            g,
            get(g, refuse, "bind"),
            refuse,
            &[UNDEF, js_string(g, shown)],
        )
        .ok()
    }
}

std_fn!(fn refuse_in_worker(g, args) {
    let shown = read_string(g, args.arg(0).0).unwrap_or_default();
    Ok(domexception::throw(
        g,
        "NotSupportedError",
        &format!("{shown} is not available in a worker; use it in the window and send what the worker needs with postMessage"),
    ))
});

/// `__sk_std[key]` as a getter that throws, so importing the module in a worker fails at once.
unsafe fn not_in_worker(g: *mut c_void, std: u64, key: &str, shown: &str) {
    unsafe {
        let Some(getter) = refusal(g, key, shown) else {
            return;
        };
        let name = atom(g, key);
        sk_runtime::redjs::glue::rjs_define_accessor(g, std, name, getter, UNDEF, 0);
        sk_runtime::redjs::glue::rjs_atom_free(g, name);
    }
}

#[cfg(test)]
fn test_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(sk_windows::raw::CREATE_NO_WINDOW);
    }
    command.stdin(std::process::Stdio::null());
    command
}
