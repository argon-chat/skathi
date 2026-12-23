//! Elements whose engine this build left out: they lay out as an empty box, and creating one
//! warns once naming what brings it back.

use std::ffi::c_void;

use sk_runtime::redjs::trim::{self, Part};

pub const LOTTIE: Part = Part {
    id: 130,
    name: "lottie",
    shown: "Lottie",
    names: &["<lottie>", "<sk-sticker>"],
};

#[cfg(not(all(feature = "lottie", feature = "video")))]
const MISSING: &[(&str, &str, &str)] = &[
    #[cfg(not(feature = "video"))]
    ("video", "video", "plays nothing"),
    #[cfg(not(feature = "lottie"))]
    ("lottie", "lottie", "draws nothing"),
    #[cfg(not(feature = "lottie"))]
    ("sk-sticker", "lottie", "draws nothing"),
];

#[cfg(not(all(feature = "lottie", feature = "video")))]
pub(crate) fn is_absent(tag: &str) -> bool {
    MISSING.iter().any(|m| m.0 == tag)
}

pub(crate) fn advise(g: *mut c_void, tag: u32) {
    if !trim::present::<{ LOTTIE.id }>() {
        let name = crate::tree::with_tree(|t| {
            let tag = format!("<{}>", t.name(tag));
            LOTTIE.names.iter().find(|n| **n == tag).copied()
        });
        if let Some(name) = name {
            say(g, name, &trim::message(name, &LOTTIE));
        }
    }
    #[cfg(not(all(feature = "lottie", feature = "video")))]
    if let Some(&(name, feature, effect)) =
        crate::tree::with_tree(|t| MISSING.iter().find(|m| m.0 == t.name(tag)))
    {
        let msg = format!(
            "<{name}> {effect}: this app's host was built without Skathi's `{feature}` feature. \
             Enable it in the `skathi` dependency's features to use <{name}>."
        );
        say(g, name, &msg);
    }
}

fn say(g: *mut c_void, name: &str, msg: &str) {
    // SAFETY: `g` is the live context of the host function that called `advise`.
    unsafe { sk_runtime::host::warn_compat(g, &format!("absent:{name}"), msg) };
}
