//! `symbols`: the functions of an image and the call sites in them, by offset (engine/symbols.cpp).

use core::ffi::c_void;
use redjs::api::Context;
use std::path::Path;

unsafe extern "C" {
    fn sk_aot_describe_image(
        global: *mut c_void,
        target: *mut c_void,
        write: unsafe extern "C" fn(*mut c_void, *const u8, usize),
    ) -> i32;
}

unsafe extern "C" fn append(target: *mut c_void, text: *const u8, length: usize) {
    unsafe {
        (*target.cast::<Vec<u8>>()).extend_from_slice(std::slice::from_raw_parts(text, length));
    }
}

pub fn write(image: &str, out: &str) -> Result<(), String> {
    let identity: [u8; 16] = std::fs::read(format!("{image}.identity"))
        .map_err(|error| format!("cannot read {image}.identity: {error}"))?
        .try_into()
        .map_err(|_| "the identity is not 16 bytes")?;
    // SAFETY: an image this compiler made, checked against its identity.
    unsafe { redjs::aot::load_image(Path::new(image), identity) }?;
    let context = Context::new();
    let mut text = Vec::new();
    // SAFETY: a live global, and a target that outlives the call.
    let failed = unsafe { sk_aot_describe_image(context.raw(), (&raw mut text).cast(), append) };
    if failed != 0 {
        return Err(format!("{image} was loaded but no function runs from it"));
    }
    std::fs::write(out, text).map_err(|error| format!("cannot write {out}: {error}"))
}
