use std::ffi::c_void;

#[cfg(not(feature = "sockets"))]
use sk_runtime::host;
use sk_runtime::redjs::webapi::util::*;

#[cfg(not(feature = "sockets"))]
use super::support::failure::Failure;
#[cfg(not(feature = "sockets"))]
use super::support::*;

#[cfg(feature = "sockets")]
mod socket;

#[cfg(not(feature = "sockets"))]
std_fn!(fn off(g, _args) {
    let f = Failure::new(
        "NotSupportedError",
        "ENOTSUP",
        "skathi:network: this host was built without the \"sockets\" feature; build it with that feature to open sockets",
    );
    Ok(host::rejected_with(g, f.to_js(g)))
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let module = new_object(g, UNDEF);
        #[cfg(feature = "sockets")]
        let tcp = socket::install(g);
        #[cfg(not(feature = "sockets"))]
        let tcp = {
            let class = class(
                g,
                &ClassSpec {
                    name: "TcpSocket",
                    arity: 0,
                    construct: None,
                    parent_proto: 0,
                    methods: &[],
                    getters: &[],
                    accessors: &[],
                },
            );
            static_fn(g, class.ctor, "connect", 1, off);
            class.ctor
        };
        define(g, module, "TcpSocket", tcp, 0);
        define(g, std, "network", module, 0);
    }
}
