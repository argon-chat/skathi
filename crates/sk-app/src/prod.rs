//! Production boot: the app comes out of the payload stamped into this exe.
//!
//! Enabled by `--features prod`. There is no manifest, module registry, watcher or polling:
//! [`poll_frame`] is an empty inline function. Everything app-specific reads the payload
//! ([`crate::payload`]).

use sk_runtime::JsRuntime;

use crate::payload;

pub fn boot(rt: &JsRuntime) {
    let Some(loaded) = payload::get() else {
        eprintln!("[prod] no app payload — nothing to boot");
        return;
    };
    let meta = &loaded.meta;
    let from = match &loaded.source {
        payload::Source::Embedded => "embedded".to_string(),
        payload::Source::Bundled(p) => format!("the app bundle ({})", p.display()),
        payload::Source::File(p) => format!("SK_PAYLOAD={}", p.display()),
        payload::Source::Embedder(label) => format!("from the embedder ({label})"),
    };
    let packs: String = loaded
        .packs
        .iter()
        .map(|p| format!(" + {} {} KiB", p.name, p.payload.len() / 1024))
        .collect();
    eprintln!(
        "[prod] {} {} (\"{}\") — payload {from}, {} KiB{packs}, {} asset(s)",
        meta.product_name,
        meta.version,
        meta.name,
        loaded.payload.len() / 1024,
        loaded.asset_count()
    );
    if !cfg!(any(feature = "no-jit", feature = "mini"))
        && !meta.host_variant.is_empty()
        && wants_no_devtools(meta) == cfg!(sk_devtools)
    {
        let line = if cfg!(sk_devtools) {
            "[skathi compat] this app was published without devtools and runs on a host built with \
             them: they start off, but SK_DEVTOOLS=1 or appDevtools.enable() can turn them on. \
             Build the host with the no-devtools feature to leave them out."
        } else {
            "[skathi compat] this app was published with devtools (\"publishDevtools\": true) and \
             runs on a host built without them: it has none."
        };
        eprintln!("{line}");
    }
    // `fetch("assets/x")` and `new Image()`: redjs hands us its own cleaned key
    // (query cut, `./` and `/` trimmed) and we run it through the SAME
    // normaliser `<img>` uses, so the two cannot disagree about a URL.
    rt.set_content_provider(|key| {
        let Some(k) = sk_payload::content_key(key) else { return None };
        match payload::lookup(&k) {
            Some(bytes) => Some(bytes.to_vec()),
            None => {
                // A miss is not an error — redjs answers with a browser-shaped
                // 404. But a packaged app's author should hear WHY once per
                // key, instead of debugging a silent 404.
                let count = payload::get().map_or(0, payload::Loaded::asset_count);
                payload::advise_once(
                    &k,
                    &format!(
                        "fetch({key:?}): {k:?} is not in this app's package ({count} packaged asset(s)) — \
                         sk.config.json \"assets\" decides what is packaged (default: the assets/ directory)"
                    ),
                );
                None
            }
        }
    });

    let failed = |error: String| {
        crate::crash_window::entry_threw(&error);
        if sk_tree::devtools::document_is_empty() {
            crate::crash_window::entry_failed(error);
        }
    };
    if let Some(mismatch) = &meta.runtime_mismatch {
        failed(mismatch.clone());
        return;
    }
    #[cfg(feature = "native-aot")]
    if crate::native_aot::selected() {
        let ran = crate::perf::boot_eval("app native image (+mount)", || {
            crate::stdlib::set_app_native(true);
            sk_crash::script_starts_after(crate::native_aot::source_line_offset().unwrap_or(0));
            crate::native_aot::boot(rt)
        });
        if !matches!(ran, Ok(true)) {
            crate::stdlib::set_app_native(false);
        }
        if let Err(e) = ran {
            failed(format!("app.prod.js (native image): {e}"));
        }
        return;
    }
    #[cfg(feature = "mini")]
    {
        crate::stdlib::set_app_native(true);
        if let Err(e) = crate::perf::boot_eval("app mini image (+mount)", crate::mini::boot) {
            crate::stdlib::set_app_native(false);
            failed(e);
        }
    }
    #[cfg(feature = "no-interpreter")]
    eprintln!("[prod] the host has no interpreter and no native app image was selected");
    #[cfg(not(any(feature = "no-interpreter", feature = "mini")))]
    {
        let Some(script) = loaded.payload.script() else {
            eprintln!("[prod] the payload has no sk/app.js — nothing to run");
            return;
        };
        if let Err(e) = crate::bytecode::eval(rt, script) {
            failed(format!("app.prod.js: {}\n{}", e.header, e.stack));
        }
    }
}

#[cfg(not(any(feature = "no-interpreter", feature = "mini")))]
pub fn reboot(rt: &JsRuntime) {
    let Some(script) = payload::get().and_then(|l| l.payload.script()) else {
        eprintln!("[prod] reload: the payload has no sk/app.js — nothing to run");
        return;
    };
    // A native entry is a module: it evaluates once per process, so a reload runs the source.
    #[cfg(feature = "native-aot")]
    if crate::native_aot::selected() {
        eprintln!(
            "[native-aot] reload: running app.prod.js; the native entry runs once per process"
        );
        crate::stdlib::set_app_native(false);
    }
    if let Err(e) = crate::bytecode::eval(rt, script) {
        eprintln!("[prod] app.prod.js (reload): {}\n{}", e.header, e.stack);
    }
}

#[inline(always)]
pub fn poll_frame(_frame_no: u32) {}

pub fn window_config() -> Option<String> {
    payload::get()?.payload.window_json().map(str::to_string)
}

pub fn launch_config() -> Option<String> {
    payload::get()?.meta.launch.clone()
}

/// False for a payload published for the no-devtools host (`"publishDevtools"` unset or false).
#[cfg(sk_devtools)]
pub fn devtools_published() -> bool {
    payload::get().is_none_or(|l| !wants_no_devtools(&l.meta))
}

fn wants_no_devtools(meta: &payload::Meta) -> bool {
    if let Some(published) = meta.publish_devtools {
        return !published;
    }
    meta.host_variant == "aot-nojit"
        || meta
            .host_variant
            .split('+')
            .any(|part| part == "no-devtools")
}

#[cfg(all(sk_devtools, any(feature = "no-jit", feature = "mini")))]
pub fn devtools_allowed() -> bool {
    payload::get().is_some_and(|l| l.meta.publish_devtools == Some(true))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_payload_for_the_aot_nojit_workload_has_no_devtools() {
        let denied = |variant: &str, publish_devtools| {
            super::wants_no_devtools(&super::payload::Meta {
                host_variant: variant.to_string(),
                publish_devtools,
                ..Default::default()
            })
        };
        assert!(denied("aot-nojit", None));
        assert!(denied("no-devtools+no-webgpu", None));
        assert!(!denied("standard", None));
        assert!(denied("aot-nojit-devtools", Some(false)));
        assert!(!denied("aot-nojit-devtools", Some(true)));
    }
}

/// The payload's `name`, resolved by `sk build` with dev's own chain (`sk.config.json` `"name"`, else
/// the app directory). It beats the exe's file stem, so renaming `Hello.exe` does not lose a user's
/// data and prod apps do not share one storage folder. `SK_APP_NAME` still wins.
pub fn app_name() -> Option<String> {
    payload::get()
        .map(|l| l.meta.name.clone())
        .filter(|n| !n.is_empty())
}

/// The app's `"permissions"` as JSON, and `$APP`: the folder of the exe, or `Contents/Frameworks`
/// of a macOS bundle, where nested code is signed with it.
pub fn permissions() -> Option<(String, std::path::PathBuf)> {
    let text = payload::get()?.meta.permissions.clone();
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    let app_dir = match folder.parent() {
        Some(contents) if cfg!(target_os = "macos") => contents.join("Frameworks"),
        _ => folder.to_path_buf(),
    };
    (!text.is_empty()).then_some((text, app_dir))
}

pub fn memory() -> Option<String> {
    payload::get().map(|l| l.meta.memory.clone())
}

pub fn text_rendering() -> Option<String> {
    payload::get()
        .map(|l| l.meta.text_rendering.clone())
        .filter(|mode| !mode.is_empty())
}

/// `"gpu"` in sk.config.json.
pub fn gpu() -> Option<String> {
    payload::get()
        .map(|l| l.meta.gpu.clone())
        .filter(|preference| !preference.is_empty())
}

/// `"windows": { "shaderModel": "6.5" }` in sk.config.json.
#[cfg(all(feature = "webgpu", target_os = "windows"))]
pub fn shader_model() -> Option<String> {
    payload::get()
        .map(|l| l.meta.shader_model.clone())
        .filter(|model| !model.is_empty())
}

/// A built app compiles with the dxcompiler.dll beside it, if any.
#[cfg(all(feature = "webgpu", target_os = "windows"))]
pub fn dxcompiler() -> Option<String> {
    None
}

pub fn app_version() -> Option<String> {
    payload::get()
        .map(|l| l.meta.version.clone())
        .filter(|v| !v.is_empty())
}

/// `SK_APP_ROOT` is ignored in a packaged exe: the package is the document, and an env var pointing
/// `<img>` at a directory while `fetch()` read the payload would be a dev/prod split.
pub fn publish_asset_store() -> bool {
    if payload::get().is_none() {
        return false;
    }
    sk_tree::set_asset_store(payload::lookup);
    if std::env::var_os("SK_APP_ROOT").is_some_and(|v| !v.is_empty()) {
        eprintln!(
            "[prod] SK_APP_ROOT is ignored: this exe resolves relative URLs out of its own package"
        );
    }
    true
}

pub fn require_payload() {
    if payload::get().is_some() {
        return;
    }
    let msg = format!(
        "This is the Skathi {} host with no app inside.\n\nBuild one with `sk build <app>` \
         (bun packages/cli/cli/sk.ts build apps/hello), or run a payload directly with \
         SK_PAYLOAD=<app.skpk>.",
        env!("SK_PKG_VERSION")
    );
    eprintln!("[prod] {}", msg.replace("\n\n", " "));
    payload::message_box(&msg);
    std::process::exit(2);
}
