//! Raw FFI declarations for the [ThorVG] C API, with no safe wrapper: the only consumer is
//! `sk-lottie`'s ThorVG backend, which owns the lifetimes.
//!
//! `src/bindings.rs` is checked in and `build.rs` never runs `bindgen`; regenerate it with
//! `tools/regen-bindings` after moving the `thorvg/` submodule (see `build.rs`).
//!
//! [ThorVG]: https://github.com/thorvg/thorvg

#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case)]

include!("bindings.rs");

#[cfg(feature = "expressions")]
unsafe extern "C" {
    /// Consume the calling thread's timeout after a synchronous Lottie load or frame update.
    pub fn sk_thorvg_take_timeout() -> bool;
}

/// The ThorVG release the bindings were generated from, as `(major, minor, micro)`.
pub const THORVG_VERSION: (u32, u32, u32) =
    (TVG_VERSION_MAJOR, TVG_VERSION_MINOR, TVG_VERSION_MICRO);

impl Tvg_Result {
    pub fn ok(self) -> Result<(), Self> {
        if matches!(self, Self::TVG_RESULT_SUCCESS) {
            Ok(())
        } else {
            Err(self)
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TVG_RESULT_SUCCESS => "SUCCESS",
            Self::TVG_RESULT_INVALID_ARGUMENT => "INVALID_ARGUMENT",
            Self::TVG_RESULT_INSUFFICIENT_CONDITION => "INSUFFICIENT_CONDITION",
            Self::TVG_RESULT_FAILED_ALLOCATION => "FAILED_ALLOCATION",
            Self::TVG_RESULT_MEMORY_CORRUPTION => "MEMORY_CORRUPTION",
            Self::TVG_RESULT_NOT_SUPPORTED => "NOT_SUPPORTED",
            Self::TVG_RESULT_SYSTEM_ERROR => "SYSTEM_ERROR",
            Self::TVG_RESULT_UNKNOWN => "UNKNOWN",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_archive_only_loads_from_memory() {
        use object::{read::archive::ArchiveFile, Object, ObjectSymbol};

        let lib = if cfg!(target_env = "msvc") {
            "thorvg.lib"
        } else {
            "libthorvg.a"
        };
        let bytes = std::fs::read(std::path::Path::new(env!("OUT_DIR")).join(lib)).unwrap();
        let archive = ArchiveFile::parse(&*bytes).unwrap();
        let mut memory_loader = false;
        for member in archive.members() {
            let file = object::File::parse(member.unwrap().data(&*bytes).unwrap()).unwrap();
            for symbol in file.symbols().filter(|s| s.is_global()) {
                let raw = symbol.name().unwrap();
                let name = raw
                    .strip_prefix("__imp_")
                    .unwrap_or(raw)
                    .trim_start_matches('_');
                memory_loader |= name == "tvg_picture_load_data" && symbol.is_definition();
                assert!(
                    !matches!(
                        name,
                        "tvg_picture_load"
                            | "tvg_font_load"
                            | "fopen"
                            | "fopen_s"
                            | "fopen64"
                            | "wfopen"
                            | "wfopen_s"
                    ) && !name.contains("jpeg_decoder_file_stream")
                        && !name.ends_with("4loadEPKc")
                        && !(name.starts_with("?load@") && name.ends_with("PEBD@Z")),
                    "file loader in {lib}: {raw}"
                );
            }
        }
        assert!(memory_loader);
    }

    /// A stale `src/bindings.rs` after a version bump fails here rather than at a wrong struct offset.
    #[test]
    fn the_linked_engine_is_the_version_the_bindings_were_generated_from() {
        let (mut major, mut minor, mut micro) = (0, 0, 0);
        let mut version: *const ::core::ffi::c_char = core::ptr::null();
        unsafe { tvg_engine_version(&mut major, &mut minor, &mut micro, &mut version) }
            .ok()
            .expect("tvg_engine_version");
        assert_eq!((major, minor, micro), THORVG_VERSION);
    }

    #[test]
    fn a_software_canvas_initialises_and_destroys() {
        unsafe {
            tvg_engine_init(0).ok().expect("engine init");
            let canvas = tvg_swcanvas_create(Tvg_Engine_Option::TVG_ENGINE_OPTION_DEFAULT);
            assert!(!canvas.is_null());
            let mut buffer = vec![0u32; 16 * 16];
            tvg_swcanvas_set_target(
                canvas,
                buffer.as_mut_ptr(),
                16,
                16,
                16,
                Tvg_Colorspace::TVG_COLORSPACE_ARGB8888,
            )
            .ok()
            .expect("set target");
            tvg_canvas_destroy(canvas).ok().expect("destroy");
            tvg_engine_term().ok().expect("engine term");
        }
    }
}
