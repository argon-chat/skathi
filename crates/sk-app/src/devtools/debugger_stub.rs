//! `debug` in a host that cannot pause: another platform, or one built without the debugger.

use super::connection::Destination;
use super::request::Debug;
use sk_devtools_proto::debug as proto;
use std::sync::Weak;

const UNAVAILABLE: &str = if cfg!(feature = "mini") {
    "Mini AOT does not support the JavaScript debugger. Run sk dev to use breakpoints and stepping."
} else if cfg!(any(windows, target_os = "macos")) {
    "this host was built without the JavaScript debugger, the cargo feature `debugger`"
} else {
    "the JavaScript debugger works on Windows and macOS only"
};

pub(super) enum Heard {
    Answer(String),
    #[allow(dead_code)]
    Later,
    #[allow(dead_code)]
    Queue,
}

pub(super) fn hear(_: &Debug, _: u64, _: &Weak<()>, _: &Destination) -> Heard {
    Heard::Answer(super::unavailable(UNAVAILABLE))
}

pub(super) fn command(
    _: Debug,
    _: &super::Caller,
    _: &Destination,
) -> Result<(Option<proto::Reply>, ()), String> {
    Err(UNAVAILABLE.into())
}

pub(super) fn route(job: super::Job) -> Option<super::Job> {
    Some(job)
}

pub(super) fn why_not() -> Option<&'static str> {
    Some(UNAVAILABLE)
}

pub(super) fn paused() -> Option<u64> {
    None
}

pub(super) fn hushed<R>(f: impl FnOnce() -> R) -> R {
    f()
}

pub(super) fn running<R>(_: &Destination, _: &'static str, f: impl FnOnce() -> R) -> R {
    f()
}

pub(super) fn finished(_: &str, _: u64, _: &'static str, _: &str) {}
pub(super) fn wake() {}
pub(super) fn sweep() {}
pub(super) fn revoke() {}
pub(super) fn connection_ended() {}
pub(crate) fn close_answered(_: bool) {}
pub(crate) fn quitting() {}
pub(crate) fn reload_requested() {}
pub(crate) fn reloading() {}
pub(crate) fn files_changed() {}
pub(crate) fn quit_asked() {}
pub(crate) unsafe fn started(_: String, _: String, _: *mut std::ffi::c_void) {}
pub(crate) fn ended() {}
pub(crate) fn isolate_started(_: u64, _: &str, _: &str) {}
pub(crate) fn isolate_ended(_: u64) {}
pub(crate) fn realm_opened(_: &crate::js::Context) {}
