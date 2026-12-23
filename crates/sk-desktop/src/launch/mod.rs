//! How this process was launched, and the one-instance rule.
//!
//! `start` runs right after the argv parse, before the inspector, logger or gpui, so a second launch never
//! creates a window. It either runs as the app, becomes the instance (pipe server), or forwards
//! argv/url/cwd to the running one and exits (0 forwarded, 2 no answer, 3 pipe not ours).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use serde_json::{json, Value as Json};

use crate::args::Args;

#[cfg(target_os = "windows")]
mod instance_win;
#[cfg(target_os = "windows")]
use instance_win as instance;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod instance_unix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use instance_unix as instance;

pub mod protocol;
#[cfg(target_os = "macos")]
mod protocol_mac;
#[cfg(target_os = "windows")]
pub mod protocol_win;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchConfig {
    /// `"id"` — reverse-DNS, `gl.argon.notes`. `None`: the app name stands in.
    pub id: Option<String>,
    pub single_instance: bool,
    pub raise: bool,
    pub protocols: Vec<String>,
}

impl Default for LaunchConfig {
    fn default() -> Self {
        LaunchConfig {
            id: None,
            single_instance: false,
            raise: true,
            protocols: Vec::new(),
        }
    }
}

impl LaunchConfig {
    /// A key of the wrong type is ignored with a line on stderr: a hand-edited manifest should still start.
    pub fn parse(text: Option<&str>) -> LaunchConfig {
        let mut cfg = LaunchConfig::default();
        let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else {
            return cfg;
        };
        let v: Json = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[launch] the launch block is not JSON ({e}); using the defaults");
                return cfg;
            }
        };
        let bad = |k: &str, want: &str| eprintln!("[launch] `{k}` must be {want}; ignored");
        match v.get("id") {
            None | Some(Json::Null) => {}
            Some(Json::String(s)) if !s.trim().is_empty() => cfg.id = Some(s.trim().to_string()),
            Some(_) => bad("id", "a non-empty string"),
        }
        match v.get("singleInstance") {
            None | Some(Json::Null) => {}
            Some(Json::Bool(b)) => cfg.single_instance = *b,
            Some(_) => bad("singleInstance", "true or false"),
        }
        match v.get("raiseOnSecondInstance") {
            None | Some(Json::Null) => {}
            Some(Json::Bool(b)) => cfg.raise = *b,
            Some(_) => bad("raiseOnSecondInstance", "true or false"),
        }
        match v.get("protocols") {
            None | Some(Json::Null) => {}
            Some(Json::Array(list)) => {
                for p in list {
                    match p.as_str() {
                        Some(s) if !s.trim().is_empty() => {
                            cfg.protocols.push(s.trim().to_ascii_lowercase())
                        }
                        _ => bad("protocols[…]", "a scheme string"),
                    }
                }
            }
            Some(_) => bad("protocols", "an array of scheme strings"),
        }
        cfg
    }
}

/// The app's name and id. The name chain is sk-storage's so the two never disagree; the id defaults to the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub id: String,
}

/// The storage folder name (sk-storage's `sanitize`), lowercased: part of the instance key, so two processes
/// that would share a storage folder (and its IndexedDB lock) share the instance too.
pub fn storage_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    let trimmed = cleaned.trim_matches(['-', '.'].as_slice());
    if trimmed.is_empty() {
        "vue-native-app".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub fn resolve_identity(cfg: &LaunchConfig, build_name: Option<String>) -> Identity {
    let name = std::env::var("SK_APP_NAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or(build_name.filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        })
        .unwrap_or_else(|| "vue-native-app".to_string());
    let id = cfg.id.clone().unwrap_or_else(|| name.clone());
    Identity { name, id }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchInfo {
    pub argv: Vec<String>,
    pub cwd: String,
    pub url: Option<String>,
    pub paths: Vec<String>,
}

impl LaunchInfo {
    pub fn to_json(&self) -> Json {
        json!({ "argv": self.argv, "cwd": self.cwd, "url": self.url, "paths": self.paths })
    }
}

pub fn existing_paths(args: &[String], cwd: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for a in args {
        if a.is_empty()
            || a.starts_with('-')
            || crate::shell::scheme_of(a).is_some_and(|s| s.len() > 1)
        {
            continue;
        }
        let p = Path::new(a);
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        };
        let abs = std::path::absolute(&joined).unwrap_or(joined);
        if std::fs::symlink_metadata(&abs).is_ok() {
            out.push(abs.to_string_lossy().into_owned());
        }
    }
    out
}

/// `LaunchParams.files`: one File System Access handle per launch path, granted here because the user
/// named it on the command line.
pub(crate) fn handles_for(paths: &[String]) -> Vec<Json> {
    paths
        .iter()
        .filter_map(|p| {
            let meta = std::fs::metadata(p).ok()?;
            let kind = if meta.is_dir() {
                crate::fs::Kind::Directory
            } else {
                crate::fs::Kind::File
            };
            Some(crate::fs::granted_handle_json(PathBuf::from(p), kind, true))
        })
        .collect()
}

struct Boot {
    identity: Identity,
    config: LaunchConfig,
    info: LaunchInfo,
    single_instance: bool,
    dev_slot: Option<String>,
}

static BOOT: OnceLock<Boot> = OnceLock::new();

pub fn identity() -> Option<&'static Identity> {
    BOOT.get().map(|b| &b.identity)
}

pub fn config() -> Option<&'static LaunchConfig> {
    BOOT.get().map(|b| &b.config)
}

pub fn info_json() -> String {
    info_json_with(&OPENED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// [`info_json`] for the runtime's `appLaunch`: from here on a file or link the system opens the
/// app with is a `launch` event, not part of this launch.
pub(crate) fn take_info_json() -> String {
    let mut opened = OPENED.lock().unwrap_or_else(|e| e.into_inner());
    opened.taken = true;
    info_json_with(&opened)
}

fn info_json_with(opened: &Opened) -> String {
    let (mut v, mut paths) = match BOOT.get() {
        Some(b) => {
            let mut v = b.info.to_json();
            v["singleInstance"] = Json::Bool(b.single_instance);
            v["id"] = Json::String(b.identity.id.clone());
            v["name"] = Json::String(b.identity.name.clone());
            (v, b.info.paths.clone())
        }
        None => (
            json!({ "argv": [], "cwd": "", "url": null, "singleInstance": false }),
            Vec::new(),
        ),
    };
    paths.extend(opened.paths.iter().cloned());
    if v["url"].is_null() {
        if let Some(url) = &opened.url {
            v["url"] = Json::String(url.clone());
        }
    }
    v["handles"] = Json::Array(handles_for(&paths));
    v["paths"] = json!(paths);
    v.to_string()
}

/// Files and links the system opened the app with (macOS `application:openURLs:`), before the
/// runtime read this launch.
struct Opened {
    taken: bool,
    paths: Vec<String>,
    url: Option<String>,
}

static OPENED: std::sync::Mutex<Opened> = std::sync::Mutex::new(Opened {
    taken: false,
    paths: Vec::new(),
    url: None,
});

/// The path of a `file:` URL, percent-decoded; `None` for any other URL.
pub fn file_url_path(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("file://")
        .or_else(|| url.strip_prefix("FILE://"))?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let path = String::from_utf8_lossy(&out).into_owned();
    Some(if path.len() > 1 {
        path.trim_end_matches('/').to_string()
    } else {
        path
    })
}

/// Files and links the system asked this running app to open (macOS: Finder, Open With, the Dock,
/// a `myapp://` link). Before the runtime has read the launch they join `appLaunch.paths` / `url`;
/// after it, each is a `launch` event with `source` `"open-file"` or `"open-url"`.
pub fn open_urls(urls: &[String]) {
    let launch_url = BOOT.get().and_then(|b| b.info.url.as_deref());
    let (paths, links) = absorb(
        &mut OPENED.lock().unwrap_or_else(|e| e.into_inner()),
        urls,
        launch_url,
    );
    let event = |source: &str, url: Option<String>, paths: Vec<String>| {
        json!({
            "kind": "launch",
            "source": source,
            "argv": [],
            "cwd": "",
            "url": url,
            "handles": handles_for(&paths),
            "paths": paths,
        })
        .to_string()
    };
    if !paths.is_empty() {
        crate::emit(event("open-file", None, paths));
    }
    for link in links {
        crate::emit(event("open-url", Some(link), Vec::new()));
    }
    crate::wake();
}

/// Keeps what belongs to this launch; returns the files and links left for `launch` events.
/// A launch that already has a link from its arguments keeps it, and the others become events.
fn absorb(
    opened: &mut Opened,
    urls: &[String],
    launch_url: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let mut paths = Vec::new();
    let mut links = Vec::new();
    for url in urls {
        match file_url_path(url) {
            Some(path) => paths.push(path),
            None => links.push(url.clone()),
        }
    }
    if !opened.taken {
        opened.paths.append(&mut paths);
        match launch_url {
            Some(url) => links.retain(|link| link != url),
            None if opened.url.is_none() && !links.is_empty() => {
                opened.url = Some(links.remove(0));
            }
            None => {}
        }
    }
    (paths, links)
}

pub const MAX_MESSAGE: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    pub argv: Vec<String>,
    pub args: Vec<String>,
    pub cwd: String,
    pub url: Option<String>,
    /// `false` when the second launch is itself quiet (`SK_WINDOW_FOCUS=never`). Absent means `true`.
    pub raise: bool,
}

impl Forward {
    pub fn encode(&self) -> Vec<u8> {
        json!({ "v": 1, "argv": self.argv, "args": self.args, "cwd": self.cwd, "url": self.url, "raise": self.raise })
            .to_string()
            .into_bytes()
    }

    /// Strict: exact keys and types, `v == 1`, at most [`MAX_MESSAGE`] bytes; anything else is refused whole.
    pub fn decode(bytes: &[u8]) -> Result<Forward, String> {
        if bytes.len() > MAX_MESSAGE {
            return Err(format!(
                "message is {} bytes, over the {MAX_MESSAGE}-byte cap",
                bytes.len()
            ));
        }
        let v: Json = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
        let obj = v.as_object().ok_or("not a JSON object")?;
        for k in obj.keys() {
            if !matches!(k.as_str(), "v" | "argv" | "args" | "cwd" | "url" | "raise") {
                return Err(format!("unknown key {k:?}"));
            }
        }
        if obj.get("v").and_then(Json::as_u64) != Some(1) {
            return Err("`v` must be 1".into());
        }
        let strings = |k: &str| -> Result<Vec<String>, String> {
            obj.get(k)
                .and_then(Json::as_array)
                .ok_or(format!("`{k}` must be an array"))?
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_string)
                        .ok_or(format!("`{k}` must hold strings"))
                })
                .collect()
        };
        let cwd = obj
            .get("cwd")
            .and_then(Json::as_str)
            .ok_or("`cwd` must be a string")?
            .to_string();
        let url = match obj.get("url") {
            None | Some(Json::Null) => None,
            Some(Json::String(s)) => Some(s.clone()),
            Some(_) => return Err("`url` must be a string or null".into()),
        };
        let raise = match obj.get("raise") {
            None => true,
            Some(Json::Bool(b)) => *b,
            Some(_) => return Err("`raise` must be true or false".into()),
        };
        Ok(Forward {
            argv: strings("argv")?,
            args: strings("args")?,
            cwd,
            url,
            raise,
        })
    }
}

pub fn quiet() -> bool {
    std::env::var("SK_WINDOW_FOCUS").is_ok_and(|v| v == "never")
}

/// Why a forwarded launch leaves the window where it is (reasons `; `-joined), or `None` when it raises it.
fn raise_refusal(
    app_raises: bool,
    sender_raises: bool,
    quiet_here: bool,
    disabled: bool,
) -> Option<String> {
    let reasons: Vec<&str> = [
        (!app_raises, "\"raiseOnSecondInstance\" is false"),
        (quiet_here, "this instance is quiet (SK_WINDOW_FOCUS=never)"),
        (
            !sender_raises,
            "the second launch did not request activation",
        ),
        (disabled, "SK_LAUNCH_RAISE=off"),
    ]
    .into_iter()
    .filter_map(|(holds, why)| holds.then_some(why))
    .collect();
    (!reasons.is_empty()).then(|| reasons.join("; "))
}

/// The link this launch carries: the one after `--sk-protocol-launch`, else a plain argument with a declared scheme.
fn launch_url(args: &Args, protocols: &[String]) -> Option<String> {
    if args.protocol_launch {
        return args.url.clone();
    }
    protocol::declared_url(&args.app_args, protocols)
}

pub(crate) fn deliver(mut msg: Forward) {
    // COM will invoke the toast class factory in the primary process.
    #[cfg(target_os = "windows")]
    if !msg.raise
        && crate::args::is_toast_activation(&msg.argv)
        && sk_permissions::package::app_user_model_id().is_some()
    {
        return;
    }
    if msg.url.is_none() {
        let declared = config().map(|c| c.protocols.as_slice()).unwrap_or_default();
        msg.url = protocol::declared_url(&msg.args, declared);
    }
    let paths = existing_paths(&msg.args, Path::new(&msg.cwd));
    let refusal = raise_refusal(
        config().is_none_or(|c| c.raise),
        msg.raise,
        quiet(),
        raise_disabled(),
    );
    let raised = match refusal {
        None if raise() => "the window was raised".to_string(),
        None => "no window to raise yet".to_string(),
        Some(why) => format!("not raised: {why}"),
    };
    let event = json!({
        "kind": "launch",
        "source": if msg.url.is_some() { "open-url" } else { "second-instance" },
        "argv": msg.argv,
        "cwd": msg.cwd,
        "url": msg.url,
        "handles": handles_for(&paths),
        "paths": paths,
    });
    crate::emit(event.to_string());
    crate::log_later(
        "launch",
        format!(
            "[launch] a second launch was forwarded here ({} argument(s){}); {raised}",
            msg.args.len(),
            if msg.url.is_some() { ", a URL" } else { "" }
        ),
    );
}

static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The app is shutting down. From now on a second launch is answered "closing", waits for this
/// process to exit and becomes the new instance, rather than being handed to a dying process.
pub fn closing() {
    CLOSING.store(true, Ordering::Relaxed);
}

pub(crate) fn is_closing() -> bool {
    CLOSING.load(Ordering::Relaxed)
}

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn set_window(hwnd: isize) {
    MAIN_HWND.store(hwnd, Ordering::Relaxed);
}

fn raise_disabled() -> bool {
    std::env::var("SK_LAUNCH_RAISE").is_ok_and(|v| v.eq_ignore_ascii_case("off") || v == "0")
}

static RAISER: OnceLock<fn()> = OnceLock::new();
static RAISE_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where no window handle can be raised from another thread: `raise` runs on the main thread, from [`crate::pump`].
pub fn set_raiser(raise: fn()) {
    let _ = RAISER.set(raise);
}

pub(crate) fn pump() {
    if RAISE_ASKED.swap(false, Ordering::AcqRel) {
        if let Some(raise) = RAISER.get() {
            raise();
        }
    }
}

fn raise() -> bool {
    let hwnd = MAIN_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        #[cfg(target_os = "windows")]
        instance::raise(hwnd);
        return true;
    }
    if RAISER.get().is_none() {
        return false;
    }
    RAISE_ASKED.store(true, Ordering::Release);
    crate::wake();
    true
}

fn sender_requests_raise(activate: bool, quiet_sender: bool) -> bool {
    activate && !quiet_sender
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Run,
    Exit(i32),
}

pub const FORWARD_TIMEOUT_MS: u64 = 5_000;

/// How long a second launch waits for a closing instance to exit: longer than the host's teardown deadline.
pub const CLOSING_PATIENCE_MS: u64 = 6_000;

/// Resolves who we are and what this launch is, and, when `singleInstance` is on, either becomes THE
/// instance or forwards to it. The instance key ignores `dev_slot`: two dev hosts of one app share a
/// storage folder, so they are one instance.
pub fn start(
    args: &Args,
    config_json: Option<&str>,
    build_name: Option<String>,
    dev_slot: Option<PathBuf>,
) -> Outcome {
    start_with_activation(args, config_json, build_name, dev_slot, true)
}

pub fn start_with_activation(
    args: &Args,
    config_json: Option<&str>,
    build_name: Option<String>,
    dev_slot: Option<PathBuf>,
    activate: bool,
) -> Outcome {
    start_with_profile(args, config_json, build_name, dev_slot, activate, None)
}

/// An explicit data directory scopes the instance key; `None` keeps the app-name storage scope.
pub fn start_with_profile(
    args: &Args,
    config_json: Option<&str>,
    build_name: Option<String>,
    dev_slot: Option<PathBuf>,
    activate: bool,
    profile_override: Option<&Path>,
) -> Outcome {
    start_with_instance_id(
        args,
        config_json,
        build_name,
        dev_slot,
        activate,
        profile_override,
        None,
    )
}

/// Replaces only the instance key's ID component; app identity, storage/profile scoping and launch policy stay intact.
/// `instance_id` compares verbatim and should be non-blank and free of control characters.
pub fn start_with_instance_id(
    args: &Args,
    config_json: Option<&str>,
    build_name: Option<String>,
    dev_slot: Option<PathBuf>,
    activate: bool,
    profile_override: Option<&Path>,
    instance_id: Option<&str>,
) -> Outcome {
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    let _ = (instance_id, profile_override);
    let config = LaunchConfig::parse(config_json);
    let identity = resolve_identity(&config, build_name);
    if !args.ignored.is_empty() {
        // A protocol launch honours nothing but `--sk-dist`: anything else came from an edited registry command.
        let msg = format!(
            "[skathi compat] a protocol launch ignores host flags in front of --sk-protocol-launch: {}",
            args.ignored.join(" ")
        );
        eprintln!("{msg}");
        crate::log_later("advisory", msg);
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let info = LaunchInfo {
        argv: args.argv.clone(),
        cwd: cwd.to_string_lossy().into_owned(),
        url: launch_url(args, &config.protocols),
        paths: existing_paths(&args.app_args, &cwd),
    };
    if args.host.unregister_protocols {
        #[cfg(target_os = "windows")]
        for scheme in protocol_win::unregister_all(&protocol_win::Hive::user(), &identity.id) {
            println!("unregistered {scheme}:");
        }
        return Outcome::Exit(0);
    }
    let skip = !config.single_instance
        || args.host.devtools
        || args.host.unregister_protocols
        || args.host.host_info
        || std::env::var("SK_SINGLE_INSTANCE")
            .is_ok_and(|v| v == "0" || v.eq_ignore_ascii_case("off"));
    let mut outcome = Outcome::Run;
    let mut holds = false;
    if !skip {
        #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
        {
            let storage = instance_storage(&identity.name, profile_override);
            let mut argv = info.argv.clone();
            if args.host.toast_activation {
                argv.truncate(1);
                argv.push(crate::args::TOAST_ACTIVATION.to_owned());
            }
            let fwd = Forward {
                argv,
                args: args.app_args.clone(),
                cwd: info.cwd.clone(),
                url: info.url.clone(),
                raise: sender_requests_raise(activate && !args.host.toast_activation, quiet()),
            };
            match instance::claim(instance_id.unwrap_or(&identity.id), &storage, &fwd) {
                instance::Claim::Primary => holds = true,
                instance::Claim::Unavailable(why) => {
                    eprintln!("[skathi compat] singleInstance is declared but could not be enforced: {why}; running as a separate instance");
                }
                instance::Claim::Forwarded => {
                    eprintln!(
                        "[launch] {} is already running; this launch was handed to it",
                        identity.name
                    );
                    outcome = Outcome::Exit(0);
                }
                instance::Claim::NoAnswer => {
                    eprintln!(
                        "[launch] {} is already running but did not answer within {} s; not starting a second copy",
                        identity.name,
                        FORWARD_TIMEOUT_MS / 1000
                    );
                    outcome = Outcome::Exit(2);
                }
                instance::Claim::StillClosing => {
                    eprintln!(
                        "[launch] {} is closing and had not exited within {} s; not starting a second copy",
                        identity.name,
                        FORWARD_TIMEOUT_MS / 1000
                    );
                    outcome = Outcome::Exit(2);
                }
                instance::Claim::Impostor(why) => {
                    eprintln!(
                        "[skathi compat] the single-instance pipe for {} is owned by a process that is not this app ({why}) — forwarding refused",
                        identity.name
                    );
                    outcome = Outcome::Exit(3);
                }
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        {
            let _ = &dev_slot;
            eprintln!("[skathi compat] singleInstance is not implemented on this platform yet; running as a separate instance");
        }
    }
    let dev_slot = dev_slot.map(|p| {
        std::path::absolute(&p)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    });
    let _ = BOOT.set(Boot {
        identity,
        config,
        info,
        single_instance: holds,
        dev_slot,
    });
    outcome
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
fn instance_storage(name: &str, override_dir: Option<&Path>) -> String {
    let Some(path) = override_dir else {
        return storage_name(name);
    };
    let path = normalized_instance_dir(path);
    let hash = path
        .iter()
        .fold(0x6c62272e07bb014262b821756295c58d_u128, |hash, byte| {
            (hash ^ u128::from(*byte)).wrapping_mul(0x0000000001000000000000000000013B)
        });
    format!("profile:{hash:032x}")
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
fn normalized_instance_dir(path: &Path) -> Vec<u8> {
    let path = canonical_profile_dir(path);
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        if let Some(path) = path.to_str() {
            return path.trim_end_matches('\\').to_lowercase().into_bytes();
        }
        // Preserve unpaired UTF-16 surrogates instead of merging them into replacement characters.
        let mut wide = Vec::new();
        for character in char::decode_utf16(path.as_os_str().encode_wide()) {
            match character {
                Ok(character) => {
                    for lower in character.to_lowercase() {
                        wide.extend_from_slice(lower.encode_utf16(&mut [0; 2]));
                    }
                }
                Err(error) => wide.push(error.unpaired_surrogate()),
            }
        }
        while wide.last() == Some(&u16::from(b'\\')) {
            wide.pop();
        }
        std::ffi::OsString::from_wide(&wide)
            .as_encoded_bytes()
            .to_vec()
    }
    #[cfg(target_os = "macos")]
    {
        let mut parent = PathBuf::new();
        let mut normalized = PathBuf::new();
        // A mount point's name follows its parent volume, not the mounted volume.
        for component in path.components() {
            let name = component.as_os_str();
            if let Some(name) = name
                .to_str()
                .filter(|_| matches!(component, std::path::Component::Normal(_)))
            {
                normalized.push(normalized_macos_profile_name(
                    name,
                    profile_volume_case_sensitive(&parent) != Some(false),
                    profile_volume_normalization(&parent),
                ));
            } else {
                normalized.push(name);
            }
            parent.push(name);
        }
        normalized.as_os_str().as_encoded_bytes().to_vec()
    }
    #[cfg(target_os = "linux")]
    {
        path.as_os_str().as_encoded_bytes().to_vec()
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileNormalization {
    None,
    Apfs,
    Hfs,
}

#[cfg(target_os = "macos")]
fn normalized_macos_profile_name(
    name: &str,
    case_sensitive: bool,
    normalization: ProfileNormalization,
) -> String {
    use objc2_foundation::{ns_string, NSLocale, NSString, NSStringCompareOptions};

    let mut name = NSString::from_str(name);
    if !case_sensitive {
        let locale = NSLocale::localeWithLocaleIdentifier(ns_string!("en_US_POSIX"));
        name = name.stringByFoldingWithOptions_locale(
            NSStringCompareOptions::CaseInsensitiveSearch,
            Some(&locale),
        );
    }
    match normalization {
        ProfileNormalization::None => name.to_string(),
        ProfileNormalization::Apfs => name.precomposedStringWithCanonicalMapping().to_string(),
        ProfileNormalization::Hfs => hfs_profile_name(&name.to_string()),
    }
}

#[cfg(target_os = "macos")]
fn hfs_profile_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    let mut start = 0;
    // HFS+ leaves surrogate pairs unchanged; UTF-8-MAC truncates non-BMP scalars.
    for (index, ch) in name.char_indices() {
        if ch.len_utf16() == 2 {
            normalized.push_str(&hfs_bmp_profile_name(&name[start..index]));
            normalized.push(ch);
            start = index + ch.len_utf8();
        }
    }
    normalized.push_str(&hfs_bmp_profile_name(&name[start..]));
    normalized
}

#[cfg(target_os = "macos")]
fn hfs_bmp_profile_name(name: &str) -> String {
    use std::ffi::{c_char, c_int, c_void};

    #[link(name = "iconv")]
    unsafe extern "C" {
        fn iconv_open(to: *const c_char, from: *const c_char) -> *mut c_void;
        fn iconv(
            converter: *mut c_void,
            input: *mut *mut c_char,
            input_left: *mut usize,
            output: *mut *mut c_char,
            output_left: *mut usize,
        ) -> usize;
        fn iconv_close(converter: *mut c_void) -> c_int;
    }

    if name.is_ascii() {
        return name.to_owned();
    }
    // UTF-8-MAC retains HFS+'s Unicode 3.2 tables, including its decomposition exclusions.
    let mut buffer = vec![0u8; name.len().saturating_mul(4)];
    let mut input = name.as_ptr().cast_mut().cast();
    let mut input_left = name.len();
    let mut output = buffer.as_mut_ptr().cast();
    let mut output_left = buffer.len();
    // SAFETY: iconv reads the input and writes within the supplied lengths; the handle is closed
    // after conversion and flushing on both success and failure.
    let converted = unsafe {
        let converter = iconv_open(c"UTF-8-MAC".as_ptr(), c"UTF-8".as_ptr());
        if converter == usize::MAX as *mut c_void {
            return name.to_owned();
        }
        let converted = iconv(
            converter,
            &mut input,
            &mut input_left,
            &mut output,
            &mut output_left,
        );
        let flushed = iconv(
            converter,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut output,
            &mut output_left,
        );
        iconv_close(converter);
        converted != usize::MAX && flushed != usize::MAX && input_left == 0
    };
    if !converted {
        return name.to_owned();
    }
    buffer.truncate(buffer.len() - output_left);
    String::from_utf8(buffer).unwrap_or_else(|_| name.to_owned())
}

#[cfg(target_os = "macos")]
fn profile_volume_normalization(path: &Path) -> ProfileNormalization {
    path.ancestors()
        .find_map(|ancestor| {
            let path = std::ffi::CString::new(ancestor.as_os_str().as_encoded_bytes()).ok()?;
            let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
            // SAFETY: path is NUL-terminated and statfs initializes info on success.
            let info = unsafe {
                if libc::statfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
                    return None;
                }
                info.assume_init()
            };
            let kind: Vec<u8> = info
                .f_fstypename
                .iter()
                .take_while(|&&byte| byte != 0)
                .map(|&byte| byte as u8)
                .collect();
            Some(match kind.as_slice() {
                b"apfs" => ProfileNormalization::Apfs,
                b"hfs" => ProfileNormalization::Hfs,
                _ => ProfileNormalization::None,
            })
        })
        .unwrap_or(ProfileNormalization::None)
}

#[cfg(target_os = "macos")]
fn profile_volume_case_sensitive(path: &Path) -> Option<bool> {
    use objc2_foundation::{NSNumber, NSString, NSURLVolumeSupportsCaseSensitiveNamesKey, NSURL};

    path.ancestors().find_map(|ancestor| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(ancestor.to_str()?));
        let mut value = None;
        // SAFETY: this resource key returns an NSNumber; the output owns the returned object.
        unsafe {
            url.getResourceValue_forKey_error(&mut value, NSURLVolumeSupportsCaseSensitiveNamesKey)
        }
        .ok()?;
        value?
            .downcast_ref::<NSNumber>()
            .map(|value| value.boolValue())
    })
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
fn canonical_profile_dir(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    // The profile may be new, so resolve aliases through its nearest existing ancestor.
    for ancestor in absolute.ancestors() {
        if let Ok(mut canonical) = ancestor.canonicalize() {
            for component in absolute
                .strip_prefix(ancestor)
                .expect("ancestor is a prefix")
                .components()
            {
                match component {
                    std::path::Component::CurDir => {}
                    std::path::Component::ParentDir => {
                        canonical.pop();
                    }
                    _ => {
                        canonical.push(component.as_os_str());
                        if let Ok(resolved) = canonical.canonicalize() {
                            canonical = resolved;
                        }
                    }
                }
            }
            return canonical;
        }
    }
    absolute
}

#[cfg(windows)]
pub fn same_profile_dir(a: &Path, b: &Path) -> bool {
    a.is_absolute() && b.is_absolute() && normalized_profile_dir(a) == normalized_profile_dir(b)
}

#[cfg(windows)]
pub fn normalized_profile_dir(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    // The profile may be new, so resolve aliases through its nearest existing ancestor.
    for ancestor in absolute.ancestors() {
        if let Ok(mut canonical) = ancestor.canonicalize() {
            canonical.push(
                absolute
                    .strip_prefix(ancestor)
                    .expect("ancestor is a prefix"),
            );
            return canonical
                .to_string_lossy()
                .trim_end_matches('\\')
                .to_lowercase();
        }
    }
    absolute
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase()
}

fn own_exe() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The declared `protocols`, at startup: a PACKAGED app (re-)registers each per-user and idempotently. A
/// dev host never does, since that would point the scheme at a dev slot. On macOS the bundle declares them, and
/// which app opens one stays the user's choice. Main thread, before the window.
pub fn register_declared() {
    let Some(b) = BOOT.get() else { return };
    if cfg!(target_os = "macos") || b.config.protocols.is_empty() {
        return;
    }
    if !b.config.single_instance {
        crate::advise_later(&format!(
            "\"protocols\" is declared without \"singleInstance\": every {}:// link starts a new instance of the app",
            b.config.protocols[0]
        ));
    }
    if b.dev_slot.is_some() {
        crate::log_later(
            "launch",
            format!(
                "[launch] a dev host does not register the declared protocols ({}); a packaged exe does at startup, \
                 and appLaunch.registerProtocol() does here",
                b.config.protocols.join(", ")
            ),
        );
        return;
    }
    #[cfg(target_os = "windows")]
    {
        if sk_permissions::package::has_identity() {
            crate::advise_later(
                "this app runs with MSIX package identity: per-user protocol registration is virtualised there and \
                 would register nothing — declare the protocols in AppxManifest (uap:Protocol) instead; skipped",
            );
            return;
        }
        let hive = protocol_win::Hive::user();
        let exe = own_exe();
        for raw in &b.config.protocols {
            let result = protocol::validate_scheme(raw).and_then(|s| {
                protocol_win::register(&hive, &s, &b.identity.id, &exe, None).map(|w| (s, w))
            });
            match result {
                Ok((s, true)) => {
                    crate::log_later("launch", format!("[launch] registered {s}:// → {exe}"))
                }
                Ok((_, false)) => {}
                Err(why) => {
                    crate::advise_later(&format!("protocol \"{raw}\" was not registered: {why}"))
                }
            }
        }
    }
}

pub fn js_register(raw: &str) -> Result<(), crate::Fail> {
    let fail = |m: String| Err(crate::Fail::type_error(format!("registerProtocol: {m}")));
    let scheme = match protocol::validate_scheme(raw) {
        Ok(s) => s,
        Err(m) => return fail(m),
    };
    #[cfg(target_os = "macos")]
    match protocol_mac::register(&scheme) {
        Err(m) => fail(m),
        Ok(opens) => {
            if !opens {
                crate::advise(&format!(
                    "registerProtocol(\"{scheme}\"): {scheme}:// links do not open this app yet. macOS may be asking \
                     the user, or it opens another copy of the app with the same bundle identifier"
                ));
            } else if BOOT.get().is_some_and(|b| b.dev_slot.is_some()) {
                crate::advise(&format!(
                    "registerProtocol(\"{scheme}\") in a DEV host makes the development app open {scheme}:// links; \
                     unregister it when done"
                ));
            }
            Ok(())
        }
    }
    #[cfg(not(target_os = "macos"))]
    let Some(b) = BOOT.get() else {
        return fail("the launch state is not initialised".into());
    };
    #[cfg(target_os = "windows")]
    {
        if sk_permissions::package::has_identity() {
            return fail("this app runs with MSIX package identity; declare the protocol in AppxManifest (uap:Protocol)".into());
        }
        if b.dev_slot.is_some() {
            crate::advise(&format!(
                "registerProtocol(\"{scheme}\") in a DEV host points {scheme}:// at this dev slot ({}) — a packaged \
                 exe registers its declared protocols itself; unregister this one when done",
                b.dev_slot.as_deref().unwrap_or_default()
            ));
        }
        match protocol_win::register(
            &protocol_win::Hive::user(),
            &scheme,
            &b.identity.id,
            &own_exe(),
            b.dev_slot.as_deref(),
        ) {
            Ok(_) => Ok(()),
            Err(m) => fail(m),
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (b, scheme);
        Err(crate::Fail::new(
            "NotSupportedError",
            "registerProtocol is not implemented on this platform yet",
        ))
    }
}

pub fn js_unregister(raw: &str) -> bool {
    #[cfg(target_os = "macos")]
    return protocol::validate_scheme(raw).is_ok_and(|scheme| protocol_mac::unregister(&scheme));
    #[cfg(not(target_os = "macos"))]
    let (Ok(scheme), Some(b)) = (protocol::validate_scheme(raw), BOOT.get()) else {
        return false;
    };
    #[cfg(target_os = "windows")]
    {
        protocol_win::unregister(
            &protocol_win::Hive::user(),
            &scheme,
            &b.identity.id,
            &own_exe(),
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (b, scheme);
        false
    }
}

pub fn js_is_registered(raw: &str) -> bool {
    #[cfg(target_os = "macos")]
    return protocol::validate_scheme(raw).is_ok_and(|scheme| protocol_mac::is_registered(&scheme));
    #[cfg(not(target_os = "macos"))]
    let (Ok(scheme), Some(b)) = (protocol::validate_scheme(raw), BOOT.get()) else {
        return false;
    };
    #[cfg(target_os = "windows")]
    {
        protocol_win::is_registered(
            &protocol_win::Hive::user(),
            &scheme,
            &b.identity.id,
            &own_exe(),
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (b, scheme);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launch_block_parses_with_defaults_and_ignores_wrong_types() {
        assert_eq!(LaunchConfig::parse(None), LaunchConfig::default());
        assert!(LaunchConfig::default().raise, "raising is on by default");
        let c = LaunchConfig::parse(Some(
            r#"{"id":"gl.argon.notes","singleInstance":true,"raiseOnSecondInstance":false,"protocols":["Notes","x-y"]}"#,
        ));
        assert_eq!(c.id.as_deref(), Some("gl.argon.notes"));
        assert!(c.single_instance);
        assert!(!c.raise);
        assert_eq!(c.protocols, vec!["notes", "x-y"]);
        let c = LaunchConfig::parse(Some(
            r#"{"singleInstance":"yes","protocols":"notes","id":3}"#,
        ));
        assert_eq!(c, LaunchConfig::default());
        assert_eq!(
            LaunchConfig::parse(Some("not json")),
            LaunchConfig::default()
        );
    }

    #[test]
    fn a_forward_round_trips_and_the_decoder_is_strict() {
        let f = Forward {
            argv: vec!["C:\\a\\Notes.exe".into(), "x.txt".into()],
            args: vec!["x.txt".into()],
            cwd: "C:\\work".into(),
            url: Some("notes://a?b=\"c d\"".into()),
            raise: true,
        };
        assert_eq!(Forward::decode(&f.encode()), Ok(f.clone()));
        let none = Forward {
            url: None,
            raise: false,
            ..f.clone()
        };
        assert_eq!(Forward::decode(&none.encode()), Ok(none));
        let old = Forward::decode(br#"{"v":1,"argv":[],"args":[],"cwd":"","url":null}"#).unwrap();
        assert!(old.raise);
        for bad in [
            &br#"[]"#[..],
            br#"{"v":2,"argv":[],"args":[],"cwd":""}"#,
            br#"{"v":1,"argv":[1],"args":[],"cwd":""}"#,
            br#"{"v":1,"argv":[],"args":[],"cwd":"","url":5}"#,
            br#"{"v":1,"argv":[],"args":[],"cwd":"","extra":true}"#,
            br#"{"v":1,"argv":[],"args":[],"cwd":"","raise":"yes"}"#,
            br#"{"v":1,"argv":[],"cwd":""}"#,
            b"\xff\xfe",
        ] {
            assert!(
                Forward::decode(bad).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
        let huge = vec![b' '; MAX_MESSAGE + 1];
        assert!(Forward::decode(&huge).is_err());
    }

    #[test]
    fn a_declared_link_is_a_protocol_launch_with_or_without_the_flag() {
        let declared = vec!["notes".to_string()];
        let url = |argv: &[&str]| {
            let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
            launch_url(&crate::args::parse(&argv, None), &declared)
        };
        assert_eq!(url(&["Notes", "notes://a"]).as_deref(), Some("notes://a"));
        assert_eq!(url(&["Notes", "/home/me/a.note"]), None);
        assert_eq!(url(&["Notes", "--", "other://a"]), None);
        assert_eq!(
            url(&["Notes", "--sk-protocol-launch", "--", "other://a"]).as_deref(),
            Some("other://a"),
            "the flag also carries a scheme registered at run time"
        );
    }

    #[test]
    fn files_and_links_the_system_opens_join_the_launch_until_the_runtime_reads_it() {
        assert_eq!(
            file_url_path("file:///Users/me/My%20Film.mkv").as_deref(),
            Some("/Users/me/My Film.mkv")
        );
        assert_eq!(
            file_url_path("file://localhost/tmp/%D1%84.txt").as_deref(),
            Some("/tmp/ф.txt")
        );
        assert_eq!(
            file_url_path("file:///Users/me/Dir/").as_deref(),
            Some("/Users/me/Dir")
        );
        assert_eq!(file_url_path("file:///a%2").as_deref(), Some("/a%2"));
        assert_eq!(file_url_path("notes://a"), None);
        assert_eq!(file_url_path("file://server/share"), None);

        let mut opened = Opened {
            taken: false,
            paths: Vec::new(),
            url: None,
        };
        let urls = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let left = absorb(
            &mut opened,
            &urls(&["file:///a.mkv", "notes://one", "notes://two"]),
            None,
        );
        assert_eq!(left, (vec![], vec!["notes://two".to_string()]));
        assert_eq!(opened.paths, vec!["/a.mkv"]);
        assert_eq!(opened.url.as_deref(), Some("notes://one"));
        opened.taken = true;
        let left = absorb(
            &mut opened,
            &urls(&["file:///b.mkv", "notes://three"]),
            None,
        );
        assert_eq!(
            left,
            (
                vec!["/b.mkv".to_string()],
                vec!["notes://three".to_string()]
            )
        );
        assert_eq!(opened.paths, vec!["/a.mkv"]);

        let mut opened = Opened {
            taken: false,
            paths: Vec::new(),
            url: None,
        };
        let left = absorb(
            &mut opened,
            &urls(&["notes://argv", "notes://other"]),
            Some("notes://argv"),
        );
        assert_eq!(left, (vec![], vec!["notes://other".to_string()]));
        assert_eq!(opened.url, None);
    }

    #[test]
    fn the_storage_name_is_the_folder_name() {
        assert_eq!(storage_name("argon-vue-native"), "argon-vue-native");
        assert_eq!(storage_name("Argon-Vue-Native"), "argon-vue-native");
        assert_eq!(storage_name("my app"), storage_name("my-app"));
        assert_eq!(storage_name("..x.."), "x");
        assert_eq!(storage_name("///"), "vue-native-app");
        assert_eq!(storage_name(&"a".repeat(80)).len(), 64);
    }

    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    #[test]
    fn explicit_profiles_cannot_take_the_default_instance_slot() {
        let first = std::env::temp_dir().join("first");
        let second = std::env::temp_dir().join("second");
        let default = instance_storage("Notes", None);
        assert_eq!(default, "notes");
        assert_ne!(instance_storage("Notes", Some(&first)), default);
        assert_ne!(instance_storage("Notes", Some(&second)), default);
        assert_ne!(
            instance_storage("Notes", Some(&first)),
            instance_storage("Notes", Some(&second))
        );
        assert_eq!(
            instance_storage("Notes", Some(&first)),
            instance_storage("Other name", Some(&first))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_profile_aliases_share_an_instance_slot_before_and_after_creation() {
        assert!(!same_profile_dir(
            &std::env::current_dir().unwrap(),
            Path::new(".")
        ));
        let dir = std::env::temp_dir().join(format!("sk-profile-slot-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let profile = dir.join("NewProfile");
        let alias = dir.canonicalize().unwrap().join("newPROFILE");
        assert!(same_profile_dir(&profile, &alias));
        let key = instance_storage("Notes", Some(&profile));
        std::fs::create_dir(&profile).unwrap();
        assert!(same_profile_dir(&profile, &alias));
        assert_eq!(instance_storage("Notes", Some(&alias)), key);
        assert_eq!(
            key,
            format!(
                "profile:{:032x}",
                instance::fnv128(&[normalized_profile_dir(&profile).as_bytes()])
            ),
            "existing MSIX profile keys remain compatible"
        );
        std::fs::remove_dir(&profile).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    #[test]
    fn profile_keys_preserve_non_unicode_paths() {
        #[cfg(windows)]
        let names = {
            use std::os::windows::ffi::OsStringExt;
            [
                std::ffi::OsString::from_wide(&[0xd800]),
                std::ffi::OsString::from_wide(&[0xd801]),
            ]
        };
        #[cfg(unix)]
        let names = {
            use std::os::unix::ffi::OsStringExt;
            [
                std::ffi::OsString::from_vec(vec![0xfe]),
                std::ffi::OsString::from_vec(vec![0xff]),
            ]
        };
        let root = std::env::temp_dir().join(format!("sk-profile-encoding-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let paths = names.map(|name| root.join(name));
        assert_eq!(paths[0].to_string_lossy(), paths[1].to_string_lossy());
        assert_ne!(
            instance_storage("Notes", Some(&paths[0])),
            instance_storage("Notes", Some(&paths[1]))
        );
        // macOS rejects these filenames with EILSEQ.
        #[cfg(not(target_os = "macos"))]
        for path in paths {
            let key = instance_storage("Notes", Some(&path));
            std::fs::create_dir(&path).unwrap();
            assert_eq!(key, instance_storage("Notes", Some(&path)));
            assert_eq!(
                key,
                instance_storage("Notes", Some(&path.canonicalize().unwrap()))
            );
            std::fs::remove_dir(&path).unwrap();
        }
        std::fs::remove_dir(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_profile_aliases_follow_volume_case_and_survive_creation() {
        let root = std::env::temp_dir().join(format!("sk-unix-profiles-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let directory = root.join("directory");
        std::fs::create_dir(&directory).unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&directory, &alias).unwrap();
        let probe = directory.join("CaseProbe");
        std::fs::create_dir(&probe).unwrap();
        let case_sensitive = !directory.join("caseprobe").exists();
        std::fs::remove_dir(&probe).unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(
            profile_volume_case_sensitive(&directory),
            Some(case_sensitive)
        );
        let profile = directory.join("Profile-α");
        let case_alias = directory.join("profile-Α");
        let key = instance_storage("Notes", Some(&profile));
        let alias_key = instance_storage("Notes", Some(&case_alias));
        assert_eq!(
            key == alias_key,
            !case_sensitive,
            "missing profiles follow the volume's case behavior"
        );
        assert_eq!(
            key,
            instance_storage("Notes", Some(&alias.join("Profile-α")))
        );
        std::fs::create_dir(&profile).unwrap();
        assert_eq!(alias_key, instance_storage("Notes", Some(&case_alias)));
        assert_eq!(
            key,
            instance_storage("Notes", Some(&alias.join("./Profile-α/")))
        );
        assert_eq!(
            key,
            instance_storage("Notes", Some(&profile.join("../Profile-α")))
        );
        assert_eq!(
            key,
            instance_storage("Notes", Some(&root.join("alias/../directory/Profile-α")))
        );
        std::fs::remove_dir(&profile).unwrap();
        std::fs::remove_file(&alias).unwrap();
        std::fs::remove_dir(&directory).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn profile_symlinks_after_a_missing_parent_keep_their_key_after_creation() {
        let root = std::env::temp_dir().join(format!("sk-profile-tail-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let missing = root.join("missing");
        let through_missing = missing.join("../link/app");
        let profile = real.join("app");
        let key = instance_storage("Notes", Some(&profile));
        assert_eq!(key, instance_storage("Notes", Some(&through_missing)));
        std::fs::create_dir(&missing).unwrap();
        assert_eq!(key, instance_storage("Notes", Some(&through_missing)));
        std::fs::create_dir(&profile).unwrap();
        assert_eq!(key, instance_storage("Notes", Some(&through_missing)));
        std::fs::remove_dir(&profile).unwrap();
        std::fs::remove_dir(&missing).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_dir(&real).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn profile_unicode_equivalence_is_independent_of_case_equivalence() {
        for case_sensitive in [false, true] {
            for normalization in [ProfileNormalization::Apfs, ProfileNormalization::Hfs] {
                let composed = normalized_macos_profile_name("Café", case_sensitive, normalization);
                assert_eq!(
                    composed,
                    normalized_macos_profile_name("Cafe\u{301}", case_sensitive, normalization)
                );
                assert_eq!(
                    composed
                        == normalized_macos_profile_name("café", case_sensitive, normalization),
                    !case_sensitive
                );
            }
            assert_ne!(
                normalized_macos_profile_name("Café", case_sensitive, ProfileNormalization::None),
                normalized_macos_profile_name(
                    "Cafe\u{301}",
                    case_sensitive,
                    ProfileNormalization::None
                )
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn hfs_profile_names_preserve_decomposition_exclusions() {
        for (excluded, equivalent) in [
            ("\u{212b}", "\u{00c5}"),
            ("\u{f900}", "\u{8c48}"),
            ("\u{2f800}", "\u{4e3d}"),
            ("\u{1b06}", "\u{1b05}\u{1b35}"),
            ("\u{1d15e}", "\u{1d157}\u{1d165}"),
            ("\u{1d1bb}", "\u{1d1b9}\u{1d165}"),
        ] {
            assert_eq!(
                normalized_macos_profile_name(excluded, true, ProfileNormalization::Hfs),
                excluded
            );
            assert_ne!(
                normalized_macos_profile_name(excluded, true, ProfileNormalization::Hfs),
                normalized_macos_profile_name(equivalent, true, ProfileNormalization::Hfs)
            );
            assert_eq!(
                normalized_macos_profile_name(excluded, true, ProfileNormalization::Apfs),
                normalized_macos_profile_name(equivalent, true, ProfileNormalization::Apfs)
            );
        }
        assert_eq!(
            hfs_profile_name("Café\u{1f600}Café"),
            "Cafe\u{301}\u{1f600}Cafe\u{301}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_profile_unicode_aliases_keep_their_key_after_creation() {
        let temporary = std::env::temp_dir();
        if profile_volume_normalization(&temporary) == ProfileNormalization::None {
            return;
        }
        let root = temporary.join(format!("sk-profile-unicode-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let composed = root.join("Café");
        let decomposed = root.join("Cafe\u{301}");
        let key = instance_storage("Notes", Some(&composed));
        assert_eq!(key, instance_storage("Notes", Some(&decomposed)));
        std::fs::create_dir(&decomposed).unwrap();
        assert!(composed.exists());
        assert_eq!(key, instance_storage("Notes", Some(&composed)));
        assert_eq!(key, instance_storage("Notes", Some(&decomposed)));
        std::fs::remove_dir(&decomposed).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn paths_are_the_arguments_that_exist() {
        let dir = std::env::temp_dir().join(format!("sk-desktop-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x.txt"), "x").unwrap();
        let args: Vec<String> = [
            "x.txt",
            "missing.txt",
            "--flag",
            "https://example.com/",
            ".",
            dir.join("x.txt").to_str().unwrap(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let got = existing_paths(&args, &dir);
        let x = dir.join("x.txt").to_string_lossy().into_owned();
        assert_eq!(got, vec![x.clone(), dir.to_string_lossy().into_owned(), x]);
        let missing = dir.join("gone.txt").to_string_lossy().into_owned();
        let hs = handles_for(&[got[0].clone(), got[1].clone(), missing]);
        assert_eq!(hs.len(), 2, "a path that vanished has no handle");
        assert_eq!(
            (hs[0]["name"].as_str(), hs[0]["kind"].as_str()),
            (Some("x.txt"), Some("file"))
        );
        assert_eq!(hs[1]["kind"].as_str(), Some("directory"));
        for h in &hs {
            assert!(
                !h.to_string().contains(&*dir.to_string_lossy()),
                "no path in {h}"
            );
            crate::fs::release(h["h"].as_u64().unwrap());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
