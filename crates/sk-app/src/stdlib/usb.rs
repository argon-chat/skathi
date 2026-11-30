//! `skathi:usb`: the USB devices "permissions.usb" allows, listed with their interfaces, watched
//! as they come and go, and opened for this app with their descriptors, interface claims, and
//! control, bulk and interrupt transfers. Each device has a thread of its own.

use std::ffi::c_void;

#[cfg(not(feature = "usb"))]
use sk_runtime::host;
#[cfg(not(feature = "usb"))]
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

#[cfg(not(feature = "usb"))]
use super::support::failure::Failure;
#[cfg(not(feature = "usb"))]
use super::support::*;

#[cfg(feature = "usb")]
mod device;
#[cfg(feature = "usb")]
mod rules;
#[cfg(feature = "usb")]
mod watch;

#[cfg(not(feature = "usb"))]
std_fn!(fn off(g, _args) {
    let f = Failure::new(
        "NotSupportedError",
        "ENOTSUP",
        "skathi:usb: this host was built without the \"usb\" feature; build it with that feature to open USB devices",
    );
    Ok(host::rejected_with(g, f.to_js(g)))
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let module = new_object(g, UNDEF);
        #[cfg(feature = "usb")]
        let usb = {
            device::install(g);
            watch::install(g)
        };
        #[cfg(not(feature = "usb"))]
        let usb = {
            let event_target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
            let usb = new_object(g, event_target);
            static_fn(g, usb, "open", 1, off);
            static_fn(g, usb, "list", 0, off);
            to_string_tag(g, usb, "Usb");
            usb
        };
        define(g, module, "usb", usb, 0);
        define(g, std, "usb", module, 0);
    }
}
