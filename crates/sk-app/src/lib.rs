//! Skathi's window host and standalone executable entry point.

mod json;
#[cfg(target_os = "windows")]
mod pe_payload;
#[path = "stdlib/modules.rs"]
mod std_modules;

const PRELUDE_JS: &str = include_str!("prelude.js");
const WINDOW_PRELUDE_JS: &str = include_str!("window.prelude.js");

#[cfg(any(feature = "native-aot", feature = "mini"))]
#[path = "native_aot/manifest.rs"]
mod aot_manifest;

#[cfg(feature = "mini")]
mod mini;

#[cfg(feature = "mini")]
#[doc(hidden)]
pub fn run_standalone_exe() {
    if let Err(error) = mini::run() {
        eprintln!("Skathi: {error}");
        std::process::exit(1);
    }
}

cfg_select! {
    all(feature = "mini", test) => {}
    _ => {
        #[cfg(target_os = "macos")]
        mod app_menu;
        mod background;
        #[cfg(all(feature = "prod", not(any(feature = "no-interpreter", feature = "mini"))))]
        mod bytecode;
        #[cfg(not(feature = "prod"))]
        mod dev;
        #[cfg(not(feature = "prod"))]
        mod dev_watch;
        // `sk_devtools` is emitted by build.rs: every dev build, plus a release that asked for devtools.
        #[cfg(sk_devtools)]
        mod devtools;
        // `pub` for the exe's `#[global_allocator]` and for embedders, which declare the allocator themselves.
        #[cfg(sk_devtools)]
        pub mod heapcount;

        /// Allocator an embedder can install to enable native allocation recording.
        #[cfg(sk_devtools)]
        pub use heapcount::Counting as HostAllocator;
        #[cfg(not(sk_devtools))]
        pub use std::alloc::System as HostAllocator;

        // The unit tests are the library's own binary, and some read the counts.
        #[cfg(all(sk_devtools, test))]
        #[global_allocator]
        static GLOBAL: heapcount::Counting = heapcount::Counting;
        #[cfg(not(target_os = "windows"))]
        mod chrome_posix;
        #[cfg(target_os = "windows")]
        #[doc(hidden)]
        pub mod consent_window;
        #[cfg(target_os = "windows")]
        mod content_dialog;
        mod crash_report;
        #[doc(hidden)]
        pub mod crash_window;
        mod dialogs;
        mod effect_quality;
        mod effects_prewarm;
        pub mod embed;
        mod fault;
        mod frame;
        #[cfg(feature = "gamepad")]
        mod gamepad;
        mod gc;

        /// Native audio processors available through `audioContext.loadNativeAudioWorklet(name)`.
        #[cfg(feature = "audio")]
        pub mod audio {
            pub use sk_runtime::redjs::webapi::audio::{
                register_processor, AudioProcessor, ProcessIo, ProcessorSpec, MAX_MESSAGE_VALUES,
                MAX_PROCESSOR_PARAMS,
            };
        }
        mod gpu_setup;
        mod graphics;
        mod haptics;
        #[cfg(feature = "hotkeys")]
        pub mod hotkeys;
        mod idle;
        #[cfg(sk_devtools)]
        mod inspector;
        pub mod js;
        mod jsc;
        mod logger;
        mod main_window;
        mod mapped_file;
        mod memory;
        #[cfg(feature = "audio")]
        mod microphone;
        #[cfg(feature = "native-aot")]
        mod native_aot;
        #[cfg(feature = "notifications")]
        mod notifications;
        #[cfg(not(feature = "notifications"))]
        mod notifications {
            pub(crate) fn initialize() {}
            pub(crate) fn background_launch() -> bool {
                false
            }
            #[cfg(target_os = "linux")]
            pub(crate) fn set_display(_: &str) {}
        }
        #[path = "isolate_helper.rs"]
        pub mod isolator;
        mod media_preferences;
        mod occlusion;
        mod owner;
        mod payload;
        mod perf;
        mod permissions;
        mod placement;
        mod popout;
        mod popout_mac;
        mod popout_win;
        mod power;
        mod pressure_observer;
        #[cfg(feature = "prod")]
        mod prod;
        mod quiet;
        mod reclaim;
        mod reload;
        mod resource_loader;
        #[cfg(all(target_os = "macos", not(feature = "prod")))]
        mod responsible;
        #[cfg(all(feature = "webgpu", target_os = "windows"))]
        mod shared_gpu;
        mod shell;
        mod shutdown;
        mod slot;
        #[cfg(feature = "spatial-audio")]
        mod spatial_audio;
        mod startup;
        mod stdlib;
        mod text_rendering;
        mod transparency;
        #[cfg(feature = "tray")]
        pub mod tray;
        mod trimmed;
        mod wheel_scroll;
        mod window;

        #[cfg(not(feature = "prod"))]
        use dev as boot_mode;
        #[cfg(feature = "prod")]
        use prod as boot_mode;

        #[cfg(not(feature = "mini"))]
        pub use startup::{run_exe, run_standalone_exe};

        #[cfg(feature = "audio")]
        use frame::audio_busy;
        #[cfg(sk_devtools)]
        use frame::FRAME_NO;
        use frame::{after_wave, js_wave, pump_frame, Wave};
        #[cfg(not(feature = "mini"))]
        use jsc::observe_entry;
        #[cfg(feature = "webview")]
        use jsc::webview_dir;
        #[cfg(sk_devtools)]
        use shell::main_window_id;
        use shell::{main_window_display, notify_shell, refresh_main, MAIN_WINDOW};
        use startup::run_embedded;

        #[cfg(test)]
        #[test]
        fn devtools_are_in_every_build_that_did_not_opt_out() {
            assert_eq!(cfg!(sk_devtools), !cfg!(feature = "no-devtools"));
        }
    }
}
