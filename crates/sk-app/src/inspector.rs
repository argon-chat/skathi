//! The embedded inspector: `F12`, `--devtools` mode, and the child registry.
//!
//! F12 re-spawns this executable as `sk-app.exe --devtools --target <slot> --window <id> --parent
//! <pid>`, which inflates and runs the inspector bundle embedded in it. A second process rather
//! than a panel, so a wedged frame pump or poisoned JS bridge in the app cannot take the inspector
//! down with it; the same binary, so nothing extra ships.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::App;
use sk_runtime::JsRuntime;
use sk_tree::surface::monotonic_ns;

struct Timing {
    origin_ns: u64,
    marks: Vec<(&'static str, f64)>,
}

thread_local! {
    static TIMING: std::cell::RefCell<Option<Timing>> = const { std::cell::RefCell::new(None) };
    static TREE_PAINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn print_timing() -> bool {
    std::env::var_os("SK_DEVTOOLS_TIMING").as_deref() == Some(OsStr::new("1"))
}

pub fn start_timing(process_ns: u64, open_ns: Option<u64>) {
    let origin_ns = open_ns.filter(|&t| t <= process_ns).unwrap_or(process_ns);
    TIMING.with(|t| {
        *t.borrow_mut() = Some(Timing {
            origin_ns,
            marks: Vec::new(),
        });
    });
    mark_at("processStart", process_ns);
}

fn mark_at(name: &'static str, ns: u64) {
    TIMING.with(|t| {
        let mut t = t.borrow_mut();
        let Some(t) = t.as_mut() else { return };
        if t.marks.iter().any(|&(key, _)| key == name) {
            return;
        }
        let ms = ns.saturating_sub(t.origin_ns) as f64 / 1_000_000.0;
        t.marks.push((name, ms));
        if print_timing() {
            eprintln!("[devtools] {name} {ms:.3} ms");
        }
    });
}

pub fn mark(name: &'static str) {
    mark_at(name, monotonic_ns());
}

pub fn timing() -> Option<std::collections::BTreeMap<String, f64>> {
    TIMING.with(|t| {
        Some(
            t.borrow()
                .as_ref()?
                .marks
                .iter()
                .map(|&(k, ms)| (k.to_owned(), ms))
                .collect(),
        )
    })
}

pub fn take_tree_paint() -> bool {
    TREE_PAINT.replace(false)
}

sk_runtime::host_fn!(fn sk_devtools_mark(g, args) {
    // SAFETY: the argument belongs to this callback's live JS global.
    let name = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(0).0) };
    match name.as_deref() {
        Some("connected") => mark("connected"),
        Some("treeReceived") => mark("treeReceived"),
        // Vue has patched the rows. The shell timestamps the end of the ensuing draw.
        Some("treePaint") => TREE_PAINT.set(true),
        _ => {}
    }
    sk_runtime::redjs::api::Value::undefined().0
});

const INSPECTOR_JS_DEFLATE: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/devtools/app.prod.js.deflate"));

pub(crate) fn inspector_js() -> std::io::Result<String> {
    use std::io::Read;
    let mut js = String::with_capacity(INSPECTOR_JS_DEFLATE.len() * 4);
    flate2::read::DeflateDecoder::new(INSPECTOR_JS_DEFLATE).read_to_string(&mut js)?;
    Ok(js)
}

const INSPECTOR_WINDOW_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/devtools/window.json"));

pub struct Mode {
    pub target: Option<String>,
    pub window: Option<u64>,
    pub parent: Option<u32>,
}

static MODE: std::sync::OnceLock<Option<Mode>> = std::sync::OnceLock::new();

/// `None` in an ordinary host. Read off the one argv parser (`sk_desktop::args`), which honours
/// `--devtools` only as a leading host flag and never in a protocol launch.
pub fn mode() -> Option<&'static Mode> {
    MODE.get_or_init(|| {
        let host = &sk_desktop::args::process().host;
        if !host.devtools {
            return None;
        }
        Some(Mode {
            target: host.target.clone(),
            window: host.window.as_deref().and_then(|v| v.parse().ok()),
            parent: host.parent.as_deref().and_then(|v| v.parse().ok()),
        })
    })
    .as_ref()
}

pub fn native() -> bool {
    std::env::var_os("SK_DEVTOOLS_UI").as_deref() == Some(OsStr::new("native"))
}

pub fn run_native() {
    let mode = mode().unwrap();
    if let Some(pid) = mode.parent {
        crate::owner::watch_pid(pid)
    }
    let Some(target) = mode
        .target
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("SK_DEVTOOLS_TARGET").map(PathBuf::from))
    else {
        eprintln!("Pass --target <app slot> to inspect a running app.");
        return;
    };
    let slot = sk_desktop::args::process()
        .host
        .sk_dist
        .as_ref()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("SK_DIST")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        })
        .filter(|path| {
            path != &target
                && !path
                    .canonicalize()
                    .is_ok_and(|p| Some(p) == target.canonicalize().ok())
        })
        .unwrap_or_else(|| child_slot(std::process::id(), None));
    sk_devtools_ui::run(
        target,
        slot,
        mode.window,
        sk_devtools_ui::Hooks {
            mark,
            timing,
            contrast: || {
                !matches!(
                    crate::media_preferences::environment().contrast,
                    sk_css::Contrast::None
                )
            },
            prepare: |window| {
                crate::quiet::send_to_back(window);
                crate::window::capture_hwnd(window).unwrap_or_default()
            },
            paint: crate::popout_win::paint_now,
            shown: crate::quiet::send_hwnd_to_back,
        },
    );
}

pub fn is_devtools_host() -> bool {
    mode().is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnginePolicy {
    Auto,
    Native,
    Jit,
}
pub(crate) fn engine_policy(value: Option<&OsStr>) -> Result<EnginePolicy, String> {
    match value.and_then(OsStr::to_str) {
        None if value.is_none() => Ok(EnginePolicy::Auto),
        Some("auto") => Ok(EnginePolicy::Auto),
        Some("native") => Ok(EnginePolicy::Native),
        Some("jit") => Ok(EnginePolicy::Jit),
        _ => Err("SK_DEVTOOLS_ENGINE must be auto, native or jit".into()),
    }
}

#[cfg(not(feature = "native-aot"))]
pub(crate) fn engine_without_native(
    policy: Option<&std::ffi::OsStr>,
    external: bool,
) -> Result<(), String> {
    match engine_policy(policy)? {
        EnginePolicy::Jit => Ok(()),
        EnginePolicy::Auto if !external => Ok(()),
        _ => Err("native inspector requested, but this host was built without native-aot".into()),
    }
}

pub fn boot(rt: &JsRuntime) -> Result<(), String> {
    rt.register("__sk_devtools_mark", 1, sk_devtools_mark as *const _);
    let mode = mode();
    let args = crate::json::Json::obj(vec![
        (
            "target",
            match mode.and_then(|m| m.target.as_deref()) {
                Some(t) => crate::json::Json::s(t),
                None => crate::json::Json::Null,
            },
        ),
        (
            "window",
            match mode.and_then(|m| m.window) {
                Some(w) => crate::json::Json::n(w as f64),
                None => crate::json::Json::Null,
            },
        ),
        (
            "parent",
            match mode.and_then(|m| m.parent) {
                Some(p) => crate::json::Json::n(f64::from(p)),
                None => crate::json::Json::Null,
            },
        ),
        ("embedded", crate::json::Json::Bool(true)),
    ])
    .to_json();
    let js = format!("globalThis.__SK_DEVTOOLS_ARGS__ = {args};");
    if let Err(e) = rt.eval(&js, "sk://devtools-args.js") {
        eprintln!("[devtools-host] args: {}\n{}", e.header, e.stack);
    }
    #[cfg(feature = "native-aot")]
    match crate::native_aot::boot(rt, crate::native_aot::Kind::Inspector) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(error) => {
            return Err(format!(
                "native inspector: {error}; restart a fresh inspector with SK_DEVTOOLS_ENGINE=jit"
            ));
        }
    }
    let js = match inspector_js() {
        Ok(js) => js,
        Err(e) => {
            eprintln!("[devtools-host] inspector bundle: cannot inflate the embedded copy: {e}");
            return Ok(());
        }
    };
    if let Err(e) = rt.eval(&js, "sk://devtools.prod.js") {
        eprintln!(
            "[devtools-host] inspector bundle: {}\n{}",
            e.header, e.stack
        );
    }
    Ok(())
}

pub fn window_config() -> Option<String> {
    Some(INSPECTOR_WINDOW_JSON.to_string())
}

fn child_slot(parent_pid: u32, window: Option<u64>) -> PathBuf {
    let leaf = match window {
        Some(w) => format!("{parent_pid}-w{w}"),
        None => format!("{parent_pid}"),
    };
    std::env::temp_dir()
        .join("skathi")
        .join("devtools")
        .join(leaf)
}

struct Child {
    window: Option<u64>,
    slot: PathBuf,
    pid: u32,
    proc: std::process::Child,
}

thread_local! {
    static CHILDREN: std::cell::RefCell<Vec<Child>> = const { std::cell::RefCell::new(Vec::new()) };
}

static OPTOUT_SAID: AtomicBool = AtomicBool::new(false);
static KEY_OFF_SAID: AtomicBool = AtomicBool::new(false);

/// How long after an F12 the next one is ignored: holding F12 auto-repeats at ~30 Hz, and one
/// synthesized keystroke has been seen reaching the interceptor twice (gpui's key path).
const F12_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(500);

thread_local! {
    static LAST_F12: std::cell::Cell<Option<(Option<u64>, std::time::Instant)>> =
        const { std::cell::Cell::new(None) };
}

/// An interceptor rather than a key binding, so an app cannot accidentally eat it: it runs before
/// action resolution and every element's key listener, in whichever window has focus. The app still
/// sees the `keydown`, as in a browser.
pub fn install_hotkey(cx: &mut App) {
    if is_devtools_host() {
        return;
    }
    let sub = cx.intercept_keystrokes(|event, window, cx| {
        if !is_f12(&event.keystroke) {
            return;
        }
        let open_ns = monotonic_ns();
        let id = window.window_handle().window_id().as_u64();
        if crate::window::devtools_key_enabled() || !native() {
            open_for_window(Some(id), open_ns, cx);
        } else {
            key_off();
        }
    });
    std::mem::forget(sub);
}

fn is_f12(k: &gpui::Keystroke) -> bool {
    k.key == "f12"
        && !k.modifiers.control
        && !k.modifiers.alt
        && !k.modifiers.platform
        && !k.modifiers.shift
}

pub fn open_for_window(window: Option<u64>, open_ns: u64, cx: &mut App) {
    let now = std::time::Instant::now();
    let repeat = LAST_F12.with(|c| match c.get() {
        Some((w, at)) if w == window && now.duration_since(at) < F12_DEBOUNCE => true,
        _ => {
            c.set(Some((window, now)));
            false
        }
    });
    if repeat {
        return;
    }
    // Two gates (see `crate::window::Config`): the master switch first (the app turned its devtools
    // off, so there is no listener to attach to), then the key, which a harness can turn off alone.
    if !crate::devtools::enabled() {
        if !OPTOUT_SAID.swap(true, Ordering::Relaxed) {
            let msg = "F12: this app has its devtools disabled (`appDevtools.disable()`, or \
                       `\"devtools\": false` in sk.config.json), so the inspector is not opened \
                       and there is no port for it to attach to. `appDevtools.enable()` — or \
                       SK_DEVTOOLS=1 in the environment — turns them back on.";
            eprintln!("[devtools] {msg}");
            sk_tree::log::record("dev", format!("[devtools] {msg}"));
        }
        return;
    }
    if !native() && !crate::window::devtools_key_enabled() {
        key_off();
        return;
    }
    if let Some(existing) = raise_existing(window, cx) {
        let msg = format!(
            "F12: raising the inspector already open on window {window:?} (pid {existing})"
        );
        eprintln!("[devtools] {msg}");
        sk_tree::log::record("dev", format!("[devtools] {msg}"));
        return;
    }
    open_child(window, open_ns);
}

fn key_off() {
    if !KEY_OFF_SAID.swap(true, Ordering::Relaxed) {
        let msg = "F12: SK_DEVTOOLS_KEY=off, so the inspector is not opened. (The devtools \
                       protocol itself is unaffected — the port is still there for ctl.ts and \
                       sk-test, and `appDevtools.open()` still works.)";
        eprintln!("[devtools] {msg}");
        sk_tree::log::record("dev", format!("[devtools] {msg}"));
    }
}
fn open_child(window: Option<u64>, open_ns: u64) {
    match spawn(window, open_ns) {
        Ok(pid) => {
            let msg = format!(
                "F12: opened the inspector (pid {pid}) on window {} — it did not take focus",
                window.map_or_else(|| "main".into(), |w| w.to_string())
            );
            eprintln!("[devtools] {msg}");
            sk_tree::log::record("dev", format!("[devtools] {msg}"));
        }
        Err(e) => {
            let msg = format!("F12: could not start the inspector: {e}");
            eprintln!("[devtools] {msg}");
            sk_tree::log::record("error", format!("[devtools] {msg}"));
        }
    }
}

pub fn selected(pid: u32, window: Option<u64>) {
    if native() {
        CHILDREN.with(|c| {
            if let Some(child) = c.borrow_mut().iter_mut().find(|c| c.pid == pid) {
                child.window = window
            }
        });
    }
}

fn reap() {
    CHILDREN.with(|c| {
        c.borrow_mut()
            .retain_mut(|child| match child.proc.try_wait() {
                Ok(Some(_)) => false,
                _ => true,
            })
    });
}

fn raise_existing(window: Option<u64>, _cx: &mut App) -> Option<u32> {
    reap();
    let (pid, slot) = CHILDREN.with(|c| {
        c.borrow()
            .iter()
            .find(|child| native() || child.window == window)
            .map(|child| (child.pid, child.slot.clone()))
    })?;
    // We are the foreground process, so we may hand the foreground to the child; otherwise its
    // `SetForegroundWindow` is refused and its taskbar button flashes.
    allow_foreground(pid);
    #[cfg(target_os = "linux")]
    if native() {
        if let Some(handle) = _cx
            .windows()
            .into_iter()
            .find(|h| Some(h.window_id().as_u64()) == window)
        {
            _cx.defer(move |cx| {
                let _ = handle.update(cx, move |_, w, _| {
                    w.request_activation_token(Box::new(move |token| {
                        forward(slot, window, pid, token)
                    }))
                });
            });
            return Some(pid);
        }
    }
    forward(slot, window, pid, None);
    Some(pid)
}

fn forward(slot: PathBuf, window: Option<u64>, pid: u32, activation: Option<String>) {
    // Off-thread: a TCP round trip on the frame pump's thread would hitch the app being debugged.
    std::thread::Builder::new()
        .name("sk-devtools-raise".into())
        .spawn(move || {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let Err(e) = send_raise(&slot, window, pid, activation.as_deref()) else {
                    break;
                };
                if !native() || std::time::Instant::now() >= until {
                    eprintln!("[devtools] could not raise the inspector: {e}");
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        })
        .ok();
}

fn send_raise(
    slot: &Path,
    window: Option<u64>,
    pid: u32,
    activation: Option<&str>,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};

    // `SK_DEVTOOLS_RAISE=off`, for automated runs on a machine somebody is using: everything but
    // the window coming forward still happens.
    let raise = !std::env::var("SK_DEVTOOLS_RAISE").is_ok_and(|v| v == "off");
    if !raise && !native() {
        return Ok(());
    }
    let text = std::fs::read_to_string(slot.join("devtools.json"))
        .map_err(|e| format!("{}: {e}", slot.join("devtools.json").display()))?;
    let doc = crate::json::parse(&text).ok_or("the inspector's handshake is not JSON")?;
    let port = doc
        .get("port")
        .and_then(crate::json::Json::as_f64)
        .ok_or("the inspector's handshake has no port")? as u16;
    let token = doc
        .get("token")
        .and_then(crate::json::Json::as_str)
        .ok_or("the inspector's handshake has no token")?;
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    let mut sock =
        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(400))
            .map_err(|e| format!("connect {port}: {e}"))?;
    sock.set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .ok();
    if doc.get("pid").and_then(crate::json::Json::as_f64) != Some(f64::from(pid)) {
        return Err("Inspector is starting".into());
    }
    let req = if native() {
        serde_json::json!({
            "cmd": if raise { "raise" } else { "select-window" },
            "token": token,
            "window": window,
            "activationToken": activation,
        })
    } else {
        serde_json::json!({"cmd": "raise", "token": token})
    }
    .to_string();
    sock.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    sock.write_all(b"\n").map_err(|e| e.to_string())?;
    sock.flush().ok();
    let mut line = String::new();
    BufReader::new(&sock)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let reply: serde_json::Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if reply["ok"] != true {
        return Err(reply["error"].to_string());
    }
    Ok(())
}

fn allow_foreground(pid: u32) {
    #[cfg(target_os = "windows")]
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = pid;
}

fn spawn(window: Option<u64>, open_ns: u64) -> Result<u32, String> {
    let exe = if crate::embed::active() {
        crate::embed::inspector_exe().ok_or(
            "Skathi is embedded, so there is no host exe to start as the inspector; \
             name one with embed::Builder::inspector_exe (a sk-app.exe of this Skathi version)",
        )?
    } else {
        std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?
    };
    let target = crate::slot::dir();
    let slot = child_slot(std::process::id(), if native() { None } else { window });
    std::fs::create_dir_all(&slot).map_err(|e| format!("{}: {e}", slot.display()))?;
    crate::slot::prune_dead_slots(&slot);

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("--devtools")
        .arg("--devtools-open-ns")
        .arg(open_ns.to_string())
        .arg("--target")
        .arg(&target)
        .arg("--parent")
        .arg(std::process::id().to_string());
    if let Some(w) = window {
        cmd.arg("--window").arg(w.to_string());
    }
    // Every inherited setting here would make the child the wrong host (our dist slot, window size,
    // scenario pin). `SK_DIST` is replaced, not removed, to keep its handshake out of the target's slot.
    cmd.env("SK_DIST", &slot);
    cmd.env("SK_DEVTOOLS_TARGET", &target);
    // The inspector needs a port of its own (the parent raises it through it), so this is forced:
    // `SK_DEVTOOLS=0` in the shell would otherwise leave an unreachable child.
    cmd.env("SK_DEVTOOLS", "1");
    for name in ["SK_WINDOW", "SK_SCENARIO", "SK_APP_ROOT", "SK_PERF"] {
        cmd.env_remove(name);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::null());
    if !print_timing() {
        cmd.stderr(std::process::Stdio::null());
    }

    let proc = cmd.spawn().map_err(|e| format!("{}: {e}", exe.display()))?;
    let pid = proc.id();
    CHILDREN.with(|c| {
        c.borrow_mut().push(Child {
            window,
            slot,
            pid,
            proc,
        })
    });
    Ok(pid)
}

pub fn close_children() {
    CHILDREN.with(|c| {
        for child in c.borrow_mut().iter_mut() {
            let _ = child.proc.kill();
        }
        c.borrow_mut().clear();
    });
}

pub fn children() -> Vec<(Option<u64>, u32)> {
    reap();
    CHILDREN.with(|c| {
        c.borrow()
            .iter()
            .map(|child| (child.window, child.pid))
            .collect()
    })
}

static PARENT_GONE: AtomicBool = AtomicBool::new(false);

/// It probes the target's devtools port rather than the pid, which can be recycled. Three
/// consecutive refusals are required, so a host mid-restart does not make the inspector vanish.
pub fn watch_parent() {
    let Some(mode) = mode() else { return };
    let Some(target) = mode.target.clone() else {
        return;
    };
    let expect_pid = mode.parent;
    std::thread::Builder::new()
        .name("sk-devtools-parent".into())
        .spawn(move || {
            let dir = PathBuf::from(&target);
            let mut misses = 0u32;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(2000));
                if parent_alive(&dir, expect_pid) {
                    misses = 0;
                    continue;
                }
                misses += 1;
                if misses >= 3 {
                    eprintln!(
                        "[devtools-host] the app being inspected ({}) is gone — closing",
                        dir.display()
                    );
                    PARENT_GONE.store(true, Ordering::Relaxed);
                    return;
                }
            }
        })
        .ok();
}

fn parent_alive(slot: &Path, expect_pid: Option<u32>) -> bool {
    let Ok(text) = std::fs::read_to_string(slot.join("devtools.json")) else {
        return false;
    };
    let Some(doc) = crate::json::parse(&text) else {
        return false;
    };
    let Some(port) = doc.get("port").and_then(crate::json::Json::as_f64) else {
        return false;
    };
    // A handshake rewritten by a DIFFERENT process on the same slot means the
    // app we were opened for is gone even though a host is listening.
    if let (Some(want), Some(have)) = (
        expect_pid,
        doc.get("pid").and_then(crate::json::Json::as_f64),
    ) {
        if have as u32 != want {
            return false;
        }
    }
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port as u16));
    std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(400)).is_ok()
}

pub fn poll_frame(cx: &mut App) {
    if PARENT_GONE.load(Ordering::Relaxed) {
        cx.quit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_marks_use_the_first_sample_and_a_shared_origin() {
        assert!(timing().is_none());
        start_timing(11_500_000, Some(10_000_000));
        mark_at("connected", 14_000_000);
        mark_at("connected", 18_000_000);
        let marks = timing().unwrap();
        assert_eq!(marks.get("processStart"), Some(&1.5));
        assert_eq!(marks.get("connected"), Some(&4.0));
        assert_eq!(marks.get("treePaint"), None);

        start_timing(11_500_000, None);
        assert_eq!(timing().unwrap().get("processStart"), Some(&0.0));
    }
}
