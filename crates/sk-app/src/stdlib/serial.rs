//! `skathi:serial`: the serial ports "permissions.serial" allows, opened for this app alone, read
//! and written with timeouts, with their modem lines. Each port has a thread of its own.

use std::ffi::c_void;

#[cfg(not(feature = "serial"))]
use sk_runtime::host;
use sk_runtime::redjs::webapi::util::*;

#[cfg(not(feature = "serial"))]
use super::support::failure::Failure;
use super::support::*;

#[cfg(feature = "serial")]
mod port;
#[cfg(feature = "serial")]
mod rules;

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
        let serial = new_object(g, UNDEF);
        to_string_tag(g, serial, "Serial");
        #[cfg(feature = "serial")]
        {
            port::install(g);
            static_fn(g, serial, "open", 2, port::OPEN_FN);
        }
        #[cfg(not(feature = "serial"))]
        static_fn(g, serial, "open", 2, off);
        define(g, module, "serial", super::frozen(g, serial), 0);
        define(g, std, "serial", module, 0);
    }
}
