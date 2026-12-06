//! The `skathi:*` modules a host provides itself.
//! Their objects hang off the hidden global `__sk_std`, which the runtime's `std/*.ts` export.

use std::ffi::c_void;

use sk_runtime::redjs::webapi::util::*;
use sk_runtime::{host, JsRuntime};

mod app;
mod binary;
mod collections;
mod diagnostics;
mod encoding;
mod ffi;
mod fs;
mod gpu;
mod hid;
mod image;
pub(crate) mod memory;
mod network;
mod os;
mod process;
mod runtime;
mod serial;
mod support;
mod text;
mod time;
mod toml;
mod units;
mod usb;

#[cfg(all(feature = "webgpu", feature = "storages"))]
pub(crate) use gpu::apply_pipeline_cache;
#[cfg(feature = "native-aot")]
pub(crate) use runtime::set_app_native;

pub(crate) use diagnostics::{
    end_session as end_diagnostics_session, flush_at_exit as flush_diagnostics, lifecycle, set_gpu,
    Gpu,
};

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
    "memory",
    "network",
    "numeric",
    "os",
    "process",
    "runtime",
    "serial",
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
        "process" => cfg!(feature = "process"),
        "serial" => cfg!(feature = "serial"),
        "usb" => cfg!(feature = "usb"),
        _ => true,
    })
}

/// Settles the promises of nonblocking FFI calls, file work, image work, child processes and differences
/// that finished on other threads.
pub(crate) fn pump() {
    ffi::pump();
    support::tasks::pump();
    image::pump();
    process::pump();
    text::pump();
}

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

pub(crate) fn install(rt: &JsRuntime) {
    unsafe {
        let g = rt.raw();
        let std = host::install_object(g, "__sk_std", UNDEF);
        app::install(g, std);
        os::install(g, std);
        runtime::install(g, std);
        binary::install(g, std);
        collections::install(g, std);
        diagnostics::install(g, std);
        encoding::install(g, std);
        ffi::install(g, std);
        fs::install(g, std);
        gpu::install(g, std);
        hid::install(g, std);
        image::install(g, std);
        memory::install(g, std);
        network::install(g, std);
        process::install(g, std);
        serial::install(g, std);
        text::install(g, std);
        time::install(g, std);
        units::install(g, std);
        usb::install(g, std);
        if let Err(e) = toml::install(rt.ctx(), crate::js::Value(std)) {
            eprintln!("[std] skathi:toml could not be installed: {e}");
        }
    }
}
