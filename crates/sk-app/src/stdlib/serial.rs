//! `skathi:serial`: the serial ports "permissions.serial" allows, listed, watched as they come and
//! go, and opened for this app alone, read and written with timeouts, with their modem lines.
//! Each port has a thread of its own.

use std::ffi::c_void;

#[cfg(not(feature = "serial"))]
use sk_runtime::host;
#[cfg(not(feature = "serial"))]
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

#[cfg(not(feature = "serial"))]
use super::support::failure::Failure;
#[cfg(not(feature = "serial"))]
use super::support::*;

#[cfg(feature = "serial")]
mod port;
#[cfg(feature = "serial")]
mod rules;
#[cfg(feature = "serial")]
mod watch;

#[cfg(not(feature = "serial"))]
std_fn!(fn off(g, _args) {
    let f = Failure::new(
        "NotSupportedError",
        "ENOTSUP",
        "skathi:serial: this host was built without the \"serial\" feature; build it with that feature to open serial ports",
    );
    Ok(host::rejected_with(g, f.to_js(g)))
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let module = new_object(g, UNDEF);
        #[cfg(feature = "serial")]
        let serial = {
            port::install(g);
            watch::install(g)
        };
        #[cfg(not(feature = "serial"))]
        let serial = {
            let event_target = get(g, get(g, glue::rjs_global(g), "EventTarget"), "prototype");
            let serial = new_object(g, event_target);
            static_fn(g, serial, "open", 2, off);
            static_fn(g, serial, "list", 0, off);
            to_string_tag(g, serial, "Serial");
            serial
        };
        define(g, module, "serial", serial, 0);
        define(g, std, "serial", module, 0);
    }
}
