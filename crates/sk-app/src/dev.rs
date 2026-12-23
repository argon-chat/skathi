//! Dev boot and the file-based HMR transport (no HTTP server or WebSocket: the JS engine has
//! neither, and the host can read files).
//!
//! changes.json is written last by the watcher and is the only file looked at: once it is replaced,
//! every module script and the manifest are on disk. `crate::dev_watch` wakes the host for it; the
//! frames an app draws anyway look as well, in case the system reports nothing. Each changed module
//! script is re-evaluated (registering its new ES module source and CSS), then the changes go to
//! `__SK__.hmrApply`, which decides rerender / reload / css-only per entry.
//!
//! `sk dev` writes [`EFFECTS_CHANGED`] after it recompiled the app's shaders; the new `--shading`
//! effects replace the running ones (`gpui::reload_app_effects`) and every window restyles and redraws.
//!
//! Compiled out under `--features prod`, where the bundle is embedded (see `prod.rs`).

use sk_runtime::JsRuntime;

use crate::dev_watch::{stamp, Stamp};
use crate::json;

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_name_is_the_app_directory_of_the_entry_module() {
        // What names `%LOCALAPPDATA%\<app>\storage` in a dev host. Getting this
        // wrong would let two apps share one localStorage.
        assert_eq!(
            super::app_dir_of("apps/hello/src/main.js").as_deref(),
            Some("hello")
        );
        assert_eq!(
            super::app_dir_of("apps/elements/src/main.ts").as_deref(),
            Some("elements")
        );
        assert_eq!(
            super::app_dir_of("apps/imgperf/main.js").as_deref(),
            Some("imgperf")
        );
        assert_eq!(
            super::app_dir_of("apps\\hello\\src\\main.js").as_deref(),
            Some("hello")
        );
        assert_eq!(super::app_dir_of("main.js"), None);
        assert_eq!(super::app_dir_of(""), None);
        assert_eq!(super::app_dir_of("src/main.js"), None);
    }

    #[test]
    fn changes_of_a_build_the_poll_missed_are_applied_once() {
        let changes = crate::json::parse(
            r#"{"rev":4,"changed":[{"id":"b","kind":"rerender"}],"history":[
                {"id":"a","kind":"css-only","rev":2},
                {"id":"a","kind":"reload","rev":3},
                {"id":"b","kind":"rerender","rev":4}]}"#,
        )
        .unwrap();
        let kinds = |seen: f64| -> Vec<String> {
            super::changes_since(&changes, seen)
                .iter()
                .map(|c| c.get("kind").unwrap().as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(kinds(2.0), ["reload", "rerender"]);
        assert_eq!(kinds(3.0), ["rerender"]);
        assert!(kinds(4.0).is_empty());
        assert_eq!(kinds(9.0), ["css-only", "reload", "rerender"]);
    }
}

const LOOK_EVERY_FRAMES: u32 = 30;
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(500);
/// Until a build that could not be applied yet is tried again.
const RETRY: std::time::Duration = std::time::Duration::from_millis(50);

/// `{"dir": "<compiled effects>"}`, written by `sk dev` after the effect files.
const EFFECTS_CHANGED: &str = "effects-changed.json";

pub(crate) fn dist(rel: &str) -> std::path::PathBuf {
    crate::slot::path(rel)
}

fn module_path(id: &str) -> std::path::PathBuf {
    dist("modules").join(format!("{}.js", id.replace('/', "__")))
}

struct Manifest {
    rev: f64,
    vendor_rev: f64,
    entry: String,
    app_root: Option<std::path::PathBuf>,
    modules: Vec<String>,
    asset_files: std::collections::HashMap<String, std::path::PathBuf>,
    runtime_mismatch: Option<String>,
}

fn read_manifest() -> Option<Manifest> {
    let path = dist("manifest.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| {
            eprintln!(
                "[dev] read {}: {e} — run `bun build.ts` in packages/cli",
                path.display()
            )
        })
        .ok()?;
    let v = json::parse(&text)?;
    Some(Manifest {
        runtime_mismatch: v.get("runtime").and_then(crate::payload::runtime_mismatch),
        asset_files: match v.get("projectAssets").or_else(|| v.get("assetFiles")) {
            Some(json::Json::Obj(files)) => files
                .iter()
                .filter_map(|(key, value)| {
                    Some((key.clone(), std::path::PathBuf::from(value.as_str()?)))
                })
                .collect(),
            _ => Default::default(),
        },
        rev: v.get("rev").and_then(json::Json::as_f64).unwrap_or(0.0),
        vendor_rev: v
            .get("vendorRev")
            .and_then(json::Json::as_f64)
            .unwrap_or(0.0),
        entry: v.get("entry").and_then(json::Json::as_str)?.to_string(),
        app_root: v
            .get("appRoot")
            .and_then(json::Json::as_str)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute()),
        modules: v
            .get("modules")
            .and_then(json::Json::as_arr)?
            .iter()
            .filter_map(|m| m.as_str().map(str::to_string))
            .collect(),
    })
}

thread_local! {
    static CHANGES_STAMP: std::cell::Cell<Option<Stamp>> =
        const { std::cell::Cell::new(None) };
    /// The build revision the page runs.
    static REV: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    static VENDOR_REV: std::cell::Cell<f64> = const { std::cell::Cell::new(-1.0) };
    static EFFECTS_STAMP: std::cell::Cell<Option<Stamp>> =
        const { std::cell::Cell::new(None) };
}

fn eval_path(
    rt: &JsRuntime,
    path: &std::path::Path,
    url: &str,
    label: &'static str,
) -> Result<(), String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    crate::perf::boot_eval(label, || rt.eval(&src, url))
        .map_err(|e| format!("{url}: {}\n{}", e.header, e.stack))
}

fn eval_logged(rt: &JsRuntime, path: &std::path::Path, url: &str, label: &'static str) {
    if let Err(e) = eval_path(rt, path, url, label) {
        eprintln!("[dev] {e}");
    }
}

/// The base a relative `<img src>` resolves against: the app root the builder recorded, since one
/// dev host runs any app's dist. `SK_APP_ROOT` (read in `lib.rs`) wins.
fn publish_asset_base(app_root: Option<std::path::PathBuf>) {
    if std::env::var_os("SK_APP_ROOT").is_some_and(|v| !v.is_empty()) {
        return;
    }
    match app_root {
        Some(dir) => sk_tree::set_asset_base(dir),
        None => eprintln!(
            "[dev] the dev build names no app root, so the app's own files cannot be served: \
             rebuild it with the current builder, or set SK_APP_ROOT to the app's directory"
        ),
    }
}

/// The `window` block of `apps/<app>/sk.config.json`, which `build.ts` copies verbatim into
/// `dist/manifest.json`. Read before `cx.open_window`, since creation-time gpui options cannot be
/// applied afterwards without a visible flash.
pub fn window_config() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    let v = json::parse(&text)?;
    Some(v.get("window")?.to_json())
}

#[cfg(sk_devtools)]
pub fn devtools_published() -> bool {
    true
}

pub fn launch_config() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    let v = json::parse(&text)?;
    Some(v.get("launch")?.to_json())
}

/// A dev host cannot use its executable's name: one `sk-app.exe` runs every app `SK_DIST` points at,
/// and they must not share a `localStorage`.
pub fn app_name() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    let v = json::parse(&text)?;
    if let Some(n) = v
        .get("name")
        .and_then(json::Json::as_str)
        .filter(|n| !n.is_empty())
    {
        return Some(n.to_string());
    }
    app_dir_of(v.get("entry").and_then(json::Json::as_str)?)
}

/// The app's `"permissions"` as JSON, and the app's folder, which is `$APP` under `sk dev`.
pub fn permissions() -> Option<(String, std::path::PathBuf)> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    let v = json::parse(&text)?;
    Some((
        v.get("permissions")?.as_str()?.to_string(),
        v.get("appRoot")?.as_str()?.into(),
    ))
}

pub fn memory() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    Some(json::parse(&text)?.get("memory")?.as_str()?.to_string())
}

pub fn text_rendering() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    Some(
        json::parse(&text)?
            .get("textRendering")?
            .as_str()?
            .to_string(),
    )
}

/// `"gpu"` in sk.config.json.
pub fn gpu() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    Some(json::parse(&text)?.get("gpu")?.as_str()?.to_string())
}

/// `"windows": { "shaderModel": "6.5" }` in sk.config.json.
#[cfg(all(feature = "webgpu", target_os = "windows"))]
pub fn shader_model() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    Some(
        json::parse(&text)?
            .get("shaderModel")?
            .as_str()?
            .to_string(),
    )
}

/// The dxcompiler.dll `sk dev` hands the host: the one redslangc brought.
#[cfg(all(feature = "webgpu", target_os = "windows"))]
pub fn dxcompiler() -> Option<String> {
    std::env::var("SK_DXCOMPILER")
        .ok()
        .filter(|path| !path.is_empty())
}

pub fn app_version() -> Option<String> {
    let text = std::fs::read_to_string(dist("manifest.json")).ok()?;
    let version = json::parse(&text)?.get("version")?.as_str()?.to_string();
    (!version.is_empty()).then_some(version)
}

fn app_dir_of(entry: &str) -> Option<String> {
    let mut segs: Vec<&str> = entry.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    segs.pop()?; // the entry file itself
    if segs.last() == Some(&"src") {
        segs.pop();
    }
    segs.pop().filter(|s| !s.is_empty()).map(str::to_string)
}

/// Same seam as `prod.rs`, with the same key (`sk_payload::content_key`: percent-decoded, `.`/`..`
/// folded, never above the root): a URL that resolves here resolves to the same file once packaged,
/// and one that cannot be packaged cannot be read here either.
///
/// A miss is a 404, with one advisory when a file of that name exists relative to the cwd (a
/// packaged exe has no meaningful cwd; sk-runtime `NO_DISK_ROOT`).
fn install_asset_provider(rt: &JsRuntime) {
    // `boot` runs again on a cold restart, and the provider is process-wide and
    // set-once; re-registering would only print an advisory.
    static ONCE: std::sync::Once = std::sync::Once::new();
    let Some(base) = sk_tree::asset_base() else {
        return;
    };
    ONCE.call_once(move || {
        rt.set_content_provider(move |raw| {
            let key = sk_payload::content_key(raw)?;
            let path = sk_tree::dev_asset_file(raw)
                .unwrap_or_else(|| base.join(key.replace('/', std::path::MAIN_SEPARATOR_STR)));
            match std::fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(_) => {
                    if std::path::Path::new(raw).is_file() {
                        cwd_advisory(raw);
                    }
                    None
                }
            }
        });
    });
}

fn cwd_advisory(raw: &str) {
    use std::collections::HashSet;
    use std::sync::Mutex;
    static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.lock() else { return };
    let seen = seen.get_or_insert_with(HashSet::new);
    if seen.len() >= 32 || !seen.insert(raw.to_string()) {
        return;
    }
    eprintln!(
        "[skathi compat] fetch({raw:?}) is a 404: it is not under the app root. A file of that name \
         exists relative to the working directory, which is not a fallback: a packaged exe has none, so \
         neither does dev. Move it under the app (and into sk.config.json \"assets\") to have it served."
    );
}

pub(crate) fn install_module_loader(ctx: &crate::js::Context) -> crate::js::Result<()> {
    use crate::js::{function, Value};
    let provide = function(ctx, "__sk_provide_module", 2, |ctx, args| {
        let key = ctx.read_string(args.arg(0))?;
        let source = ctx.read_string(args.arg(1))?;
        ctx.provide_module(&key, &source)?;
        #[cfg(sk_devtools)]
        crate::devtools::maps::loaded(&key, &source);
        Ok(Value::undefined())
    })?;
    ctx.global_set("__sk_provide_module", provide)?;
    let forget = function(ctx, "__sk_forget_module", 1, |ctx, args| {
        ctx.forget_module(&ctx.read_string(args.arg(0))?);
        Ok(Value::undefined())
    })?;
    ctx.global_set("__sk_forget_module", forget)?;
    let import = function(ctx, "__sk_import_module", 1, |ctx, args| {
        ctx.import_module(&ctx.read_string(args.arg(0))?)
    })?;
    ctx.global_set("__sk_import_module", import)?;
    let restarted = function(ctx, "__sk_page_restarted", 1, |ctx, args| {
        let _reason = ctx.read_string(args.arg(0))?;
        #[cfg(sk_devtools)]
        crate::devtools::mark_reload(&format!("hard restart: {_reason}"));
        Ok(Value::undefined())
    })?;
    ctx.global_set("__sk_page_restarted", restarted)
}

fn eval_update(rt: &JsRuntime, script: &str, url: &str) -> Result<(), String> {
    rt.ctx()
        .eval_named(script, url)
        .and_then(|promise| crate::observe_entry(rt, promise))
        .map_err(|error| match error {
            crate::js::Error::Exception(value) => {
                let info = rt.describe(value);
                format!("{}\n{}", info.header, info.stack)
            }
            other => other.to_string(),
        })
}

/// The changes since the revision `seen`: a build published before the last poll leaves its own only in
/// `history`. Revisions are times, so a lower one than `seen` is of another `sk dev` that published at the same
/// moment, or of a clock set back: all its changes are applied rather than one missed.
fn changes_since(changes: &json::Json, seen: f64) -> Vec<json::Json> {
    let list = |key: &str| changes.get(key).and_then(json::Json::as_arr);
    let Some(history) = list("history") else {
        return list("changed").unwrap_or_default().to_vec();
    };
    let rev = |of: &json::Json| of.get("rev").and_then(json::Json::as_f64).unwrap_or(0.0);
    let seen = if rev(changes) < seen { 0.0 } else { seen };
    history.iter().filter(|c| rev(c) > seen).cloned().collect()
}

pub fn boot(rt: &JsRuntime) {
    crate::dev_watch::start(dist(""), &["changes.json", EFFECTS_CHANGED]);
    // Before the build is read: one published meanwhile is a change to the page.
    CHANGES_STAMP.with(|s| s.set(stamp(&dist("changes.json"))));
    let Some(manifest) = read_manifest() else {
        return;
    };
    REV.with(|r| r.set(manifest.rev));
    publish_asset_base(manifest.app_root.clone());
    sk_tree::set_dev_asset_files(manifest.asset_files);
    install_asset_provider(rt);
    crate::crash_window::entry_booting();
    if let Some(mismatch) = &manifest.runtime_mismatch {
        crate::crash_window::entry_threw(mismatch);
        return;
    }
    if let Err(e) = eval_path(rt, &dist("vendor.js"), "sk://vendor.js", "vendor.js") {
        crate::crash_window::entry_threw(&e);
        return;
    }
    for id in &manifest.modules {
        eval_logged(rt, &module_path(id), &format!("sk://{id}"), "modules");
    }
    let js = format!("__SK__.boot({});", json::quote(&manifest.entry));
    if let Err(e) =
        crate::perf::boot_eval("boot.js (mount)", || eval_update(rt, &js, "sk://boot.js"))
    {
        crate::crash_window::entry_threw(&e);
    }
    VENDOR_REV.with(|v| v.set(manifest.vendor_rev));
}

pub fn reboot(rt: &JsRuntime) {
    boot(rt);
}

fn cold_restart(rt: &JsRuntime) {
    eprintln!("[dev] vendor.js changed — cold restart (state is lost)");
    if let Err(e) = rt.eval(
        "globalThis.__SK_TEARDOWN__ && globalThis.__SK_TEARDOWN__();",
        "sk://teardown.js",
    ) {
        eprintln!("[dev] teardown: {}\n{}", e.header, e.stack);
    }
    // A new vendor.js is a new runtime that can never reach the old page's
    // captures and AudioContexts: end them, as a reload does.
    crate::reload::end_media(rt, "cold restart");
    crate::js::reload(rt.ctx());
    #[cfg(sk_devtools)]
    crate::devtools::mark_reload("cold restart: vendor.js changed");
    boot(rt);
}

/// Unlike `changes.json`, the message may first appear after the start: an app's first rebuild writes it, and
/// `sk dev` deletes the one of a previous run.
fn poll_effects() {
    let path = dist(EFFECTS_CHANGED);
    let current = stamp(&path);
    if current.is_none() || EFFECTS_STAMP.with(|s| s.replace(current)) == current {
        return;
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    if text.trim().is_empty() {
        // Created and not written yet.
        EFFECTS_STAMP.with(|s| s.set(None));
        look_again();
        return;
    }
    let dir = json::parse(&text).and_then(|message| {
        message
            .get("dir")
            .and_then(json::Json::as_str)
            .map(str::to_string)
    });
    let Some(dir) = dir else {
        eprintln!(
            "[dev] {} names no effects directory. Keeping the current CSS effects and finalColor.",
            path.display()
        );
        return;
    };
    match gpui::AppEffects::from_dir(std::path::Path::new(&dir)) {
        Ok(effects) => {
            gpui::reload_app_effects(effects);
            sk_tree::effects_changed();
        }
        Err(error) => {
            eprintln!("[dev] {error} — keeping the current CSS effects and finalColor")
        }
    }
}

fn look_again() {
    crate::dev_watch::put_back();
    sk_runtime::frames::wake_at(std::time::Instant::now() + RETRY);
}

pub fn poll_frame(frame_no: u32) {
    if crate::dev_watch::take() || frame_no % LOOK_EVERY_FRAMES == 0 {
        look();
    }
}

// A covered or hidden window can stop drawing while the watcher keeps publishing edits.
pub fn poll_background() {
    use std::time::Instant;
    thread_local! {
        static NEXT: std::cell::Cell<Instant> = std::cell::Cell::new(Instant::now());
    }
    let now = Instant::now();
    if crate::dev_watch::take() || now >= NEXT.with(std::cell::Cell::get) {
        NEXT.with(|next| next.set(now + LOOK_EVERY));
        look();
    }
}

fn look() {
    poll_effects();
    let changes_path = dist("changes.json");
    let current = stamp(&changes_path);
    let moved = CHANGES_STAMP.with(|s| {
        let prev = s.get();
        // Deleted output is built again, and what comes back is a change to the page.
        if prev == current || current.is_none() {
            return None;
        }
        s.set(current);
        prev.is_some().then_some(prev)
    });
    let Some(previous) = moved else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&changes_path) else {
        CHANGES_STAMP.with(|s| s.set(previous));
        look_again();
        return;
    };
    let Some(changes) = json::parse(&text) else {
        eprintln!("[dev] changes.json is not valid JSON");
        return;
    };
    let vendor_rev = changes
        .get("vendorRev")
        .and_then(json::Json::as_f64)
        .unwrap_or(0.0);

    if let Some(manifest) = read_manifest() {
        sk_tree::set_dev_asset_files(manifest.asset_files);
    }
    JsRuntime::with(|rt| {
        let restart = VENDOR_REV.with(|v| v.get()) != vendor_rev;
        let fresh = changes_since(&changes, REV.with(|r| r.get()));
        let rev = changes.get("rev").and_then(json::Json::as_f64);
        if !restart && fresh.is_empty() {
            return;
        }
        if !crate::stdlib::isolator::terminate_for_reload(rt.ctx()) {
            CHANGES_STAMP.with(|s| s.set(previous));
            look_again();
            return;
        }
        if restart {
            cold_restart(rt);
            return;
        }
        REV.with(|r| r.set(rev.unwrap_or(0.0)));
        let mut ids: Vec<&str> = Vec::new();
        for id in fresh
            .iter()
            .filter_map(|c| c.get("id").and_then(json::Json::as_str))
        {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        for id in ids {
            // After the first frame, so boot accounting has closed and this
            // label is never charged.
            eval_logged(rt, &module_path(id), &format!("sk://{id}"), "hmr");
        }
        let update = json::Json::obj(vec![("changed", json::Json::arr(fresh))]).to_json();
        if let Err(e) = eval_update(rt, &format!("__SK__.hmrApply({update});"), "sk://hmr.js") {
            eprintln!("[dev] hmrApply: {e}");
        }
        #[cfg(sk_devtools)]
        crate::devtools::debugger::files_changed();
    });
}
