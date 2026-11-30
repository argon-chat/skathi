//! `skathi:hid`: the USB HID interfaces "permissions.hid" allows, listed with the collections the
//! rules open, watched as they come and go, and opened for this app, with input reports as events
//! and output and feature reports with timeouts. Each device has a thread of its own.

use std::ffi::c_void;

#[cfg(not(feature = "hid"))]
use sk_runtime::host;
#[cfg(not(feature = "hid"))]
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

#[cfg(not(feature = "hid"))]
use super::support::failure::Failure;
#[cfg(not(feature = "hid"))]
use super::support::*;

#[cfg(feature = "hid")]
mod device;
#[cfg(feature = "hid")]
mod rules;
#[cfg(feature = "hid")]
mod watch;

#[cfg(not(feature = "hid"))]
std_fn!(fn off(g, _args) {
    let f = Failure::new(
        "NotSupportedError",
        "ENOTSUP",
        "skathi:hid: this host was built without the \"hid\" feature; build it with that feature to open HID devices",
    );
    Ok(host::rejected_with(g, f.to_js(g)))
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let module = new_object(g, UNDEF);
        #[cfg(feature = "hid")]
        let hid = {
            device::install(g);
            watch::install(g)
        };
        #[cfg(not(feature = "hid"))]
        let hid = {
            let event_target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
            let hid = new_object(g, event_target);
            static_fn(g, hid, "open", 1, off);
            static_fn(g, hid, "list", 0, off);
            to_string_tag(g, hid, "Hid");
            hid
        };
        define(g, module, "hid", hid, 0);
        define(g, std, "hid", module, 0);
    }
}
