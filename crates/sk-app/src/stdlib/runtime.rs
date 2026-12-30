//! `skathi:runtime`: what the host knows about itself, how the app reached it, and its JS heap.

use std::ffi::c_void;

use sk_runtime::host_fn;
use sk_runtime::redjs::webapi::util::*;

use crate::payload::{self, Source};

pub(super) mod gc;

/// The app needs no file beside the executable: the payload is inside it, with no packs, ICU data
/// or native image to load from disk. A macOS bundle ships and is signed as one thing.
fn single_file() -> bool {
    let Some(loaded) = payload::get() else {
        return false;
    };
    if matches!(loaded.source, Source::Bundled(_)) {
        return true;
    }
    if loaded.payload.is_file() || !loaded.meta.packs.is_empty() {
        return false;
    }
    #[cfg(feature = "mini")]
    if loaded.payload.scripts_native_manifest().is_some() {
        return false;
    }
    let wants_icu_pack =
        redjs::icu::LINKED == redjs::icu::Linked::Root && loaded.meta.intl != "invariant";
    !wants_icu_pack || loaded.payload.icu_data().is_some()
}

host_fn!(fn version(g, _args) {
    unsafe { js_string(g, env!("SK_PKG_VERSION")) }
});

host_fn!(fn is_aot(_g, _args) {
    enc_bool(cfg!(feature = "mini"))
});

host_fn!(fn is_single_file(_g, _args) {
    enc_bool(single_file())
});

host_fn!(fn memory_usage(g, _args) {
    unsafe { gc::memory_usage(g) }
});

pub(super) unsafe fn install(g: *mut c_void, std: u64, profile: super::Profile) {
    unsafe {
        let class = super::support::class(
            g,
            &ClassSpec {
                name: "Runtime",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[("memoryUsage", 0, memory_usage)],
                getters: &[("version", version)],
                accessors: &[],
            },
        );
        define(g, class.ctor, "isAot", make_fn(g, "isAot", 0, is_aot), 2);
        define(
            g,
            class.ctor,
            "isSingleFile",
            make_fn(g, "isSingleFile", 0, is_single_file),
            2,
        );
        let names = new_array(g);
        let on = payload::FEATURES
            .iter()
            .chain(crate::host_info::ENGINE)
            .chain(&[("devtools", cfg!(sk_devtools))])
            .filter(|(name, on)| *on && !crate::trimmed::feature_removed(name));
        for (i, (name, _)) in on.enumerate() {
            set_i(g, names, i as u32, js_string(g, name));
        }
        let global = sk_runtime::host::global(g);
        let construct = get(g, get(g, global, "Reflect"), "construct");
        let arguments = new_array(g);
        set_i(g, arguments, 0, names);
        let features =
            call(g, construct, UNDEF, &[get(g, global, "Set"), arguments]).unwrap_or(UNDEF);
        let instance = new_object(g, class.proto);
        define(g, instance, "features", features, 1 | 4);
        define(
            g,
            instance,
            "edition",
            js_string(g, crate::embed::edition()),
            1 | 4,
        );
        define(g, std, "Runtime", class.ctor, 0);
        define(g, std, "runtime", instance, 0);
        gc::install(g, std, profile);
    }
}
