use sk_runtime::redjs::webapi::util::*;
use sk_runtime::{host, host_fn};
use std::ffi::c_void;

const REASON: &str =
    "Mini AOT cannot run isolate source. Build the app with the standard host to use skathi:isolator.";

host_fn!(fn unsupported(g, _args) {
    unsafe { host::throw(g, "NotSupportedError", REASON) }
});

host_fn!(fn reject(g, _args) {
    unsafe { host::rejected(g, "NotSupportedError", REASON) }
});

host_fn!(fn supports(g, _args) {
    unsafe {
        let info = new_object(g, UNDEF);
        for key in ["available", "jit", "wasm", "taskTime", "shared"] {
            define(g, info, key, FALSE, 0);
        }
        define(g, info, "reason", js_string(g, REASON), 0);
        define(g, info, "memoryLimit", js_string(g, "none"), 0);
        info
    }
});

host_fn!(fn list(g, _args) {
    // SAFETY: the callback owns the context and the array has no other references.
    unsafe {
        sk_mini_runtime::Vm::fresh_array_result(g, new_array(g))
            .unwrap_or_else(|error| host::throw(g, "Error", &error))
    }
});

pub(crate) unsafe fn install(g: *mut c_void, std: u64) {
    // SAFETY: the window owns the locked context and its unpublished module.
    unsafe {
        let module = new_object(g, NULL);
        for (name, arity) in [
            ("Isolate", 0),
            ("IsolateModule", 0),
            ("IsolateError", 1),
            ("SharedPool", 1),
            ("Slot", 0),
        ] {
            let class = define_class_unpublished(
                g,
                &ClassSpec {
                    name,
                    arity,
                    construct: Some(unsupported),
                    parent_proto: 0,
                    methods: &[],
                    getters: &[],
                    accessors: &[],
                },
            );
            define(g, module, name, class.ctor, 1 | 4);
        }
        let levels = new_object(g, NULL);
        for (key, level) in [("Low", "realm"), ("Moderate", "vm"), ("Max", "process")] {
            define(g, levels, key, js_string(g, level), 1 | 4);
        }
        define(g, module, "IsolateLevel", levels, 1 | 4);
        let api = new_object(g, UNDEF);
        to_string_tag(g, api, "isolator");
        host::method(g, api, "supports", 1, supports);
        host::method(g, api, "list", 0, list);
        host::method(g, api, "create", 1, reject);
        host::method(g, api, "partition", 1, unsupported);
        host::method(g, api, "partitions", 0, reject);
        define(g, module, "isolator", api, 1 | 4);
        define(g, std, "isolator", module, 0);
    }
}
