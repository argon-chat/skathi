//! Programmatic control of a running dev host over a local TCP port.
//!
//! The listener thread never touches JSC, gpui or the retained tree: it queues `(request, reply
//! channel)` and blocks. [`pump`] runs on the gpui main thread inside the frame pump's commit
//! publication and executes one command per frame, so every command sees a committed tree.
//!
//! Discovery is `<dist>/devtools.json` (`{port, pid, token}`) via [`crate::slot`]. The same port
//! also answers HTTP/1.1 (`POST /`, one command per connection) so JS can reach it with `fetch()`.

mod allocations;
mod effects;
mod eval;
mod indexeddb;
mod leases;
#[cfg(windows)]
mod mem;
#[cfg(target_os = "macos")]
#[path = "mem_mac.rs"]
mod mem;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "mem_stub.rs"]
mod mem;
#[cfg(any(windows, target_os = "macos"))]
mod mem_common;
#[cfg(any(target_os = "macos", all(test, windows)))]
mod mem_fold;
mod net;
mod picker;
mod screenshot;
pub(crate) mod trace;
pub mod ws;

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, Window};
use sk_runtime::{with_commit, JsRuntime};

use crate::json::{self, Json};
use sk_devtools_proto::{self as proto, reply as wire, request, Command, Reply, Request};

/// Backstop so a wedged pump cannot leak listener threads blocked forever on a channel.
const REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

struct Job {
    generation: u64,
    connection: std::sync::Weak<()>,
    req: Result<Request, String>,
    reply: Sender<String>,
}

static QUEUE: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());
static TOKEN: Mutex<String> = Mutex::new(String::new());

// Disabled means the listener is gone, not just that F12 is refused: the port carries `eval`.
// `enable()` binds a fresh port and token; `disable()` closes the listener, drops every push
// socket, blanks the token and deletes the handshake file. Precedence: default on, then
// `"devtools": false` in sk.config.json or a payload published without devtools, then
// `appDevtools.enable()/disable()`; `SK_DEVTOOLS=1` overrides them all and locks (see `resolve_initial`).

static ENABLED: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);
/// `0` when not listening; also how [`stop_listener`] wakes a blocked `accept()`.
static PORT: AtomicU16 = AtomicU16::new(0);
/// Bumped by every stop; the accept loop returns when it differs from the one it started with.
static ACCEPT_GEN: AtomicU64 = AtomicU64::new(0);
/// Installed on the first enable, so an app that starts disabled keeps the engine's own
/// `console` and `fetch`.
static TEES_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Starts the log ring and rule-text capture. Unconditional: a disabled app can `enable()` later
/// and neither can be recovered after the fact.
pub fn arm() {
    sk_tree::log::enable();
    sk_css::set_capture_rule_text(true);
    // Every painted node gets a gpui hitbox so `pick` can use gpui's own hit test; it cannot be
    // armed on demand because the inspector attaches to an already-running host.
    sk_tree::enable_pick_hitboxes();
}

/// Resolves the initial state and starts the listener if on. Call after `window::load_config`
/// and before the app bundle evaluates. `published` is false for a payload published without devtools.
pub fn boot(config_enabled: bool, published: bool) {
    let (on, locked) = resolve_initial(config_enabled && published);
    LOCKED.store(locked, Ordering::SeqCst);
    ENABLED.store(on, Ordering::SeqCst);
    if on {
        start_listener();
    } else {
        let why = if !published {
            "the app was published without them (`\"publishDevtools\"` in sk.config.json)"
        } else if config_enabled {
            "SK_DEVTOOLS=0"
        } else {
            "`\"devtools\": false` in sk.config.json"
        };
        let msg = format!(
            "[devtools] disabled at boot ({why}) — no port, no handshake, F12 declined. \
             `appDevtools.enable()` starts them."
        );
        eprintln!("{msg}");
        sk_tree::log::record("dev", msg);
    }
}

/// `SK_DEVTOOLS=1|on|true|yes` forces the devtools on and locks them against `disable()`;
/// `0|off|false|no` only sets the initial state. An empty value counts as unset.
fn resolve_initial(config_enabled: bool) -> (bool, bool) {
    match std::env::var("SK_DEVTOOLS")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "" => (config_enabled, false),
        "1" | "on" | "true" | "yes" => (true, true),
        "0" | "off" | "false" | "no" => (false, false),
        other => {
            eprintln!(
                "[devtools] SK_DEVTOOLS={other:?} is not one of 1/on/true/yes or 0/off/false/no \
                 — ignored"
            );
            (config_enabled, false)
        }
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

pub fn locked() -> bool {
    LOCKED.load(Ordering::SeqCst)
}

pub fn port() -> Option<u16> {
    match PORT.load(Ordering::SeqCst) {
        0 => None,
        p => Some(p),
    }
}

/// `appDevtools.enable()` / `.disable()`. `Err` names why it was refused. Idempotent: enabling a
/// listening host keeps its port.
pub fn set_enabled(on: bool) -> Result<bool, String> {
    if !on && LOCKED.load(Ordering::SeqCst) {
        return Err(
            "SK_DEVTOOLS=1 is set in this process's environment, which holds the devtools on — \
             `disable()` is refused. Unset it to let the app's own choice stand."
                .into(),
        );
    }
    if ENABLED.load(Ordering::SeqCst) == on {
        return Ok(on);
    }
    ENABLED.store(on, Ordering::SeqCst);
    if on {
        start_listener();
    } else {
        stop_listener();
    }
    Ok(on)
}

/// Port and token are fresh every time so a client dropped at `disable()` cannot walk back in.
/// Failures are reported and ignored.
fn start_listener() {
    if PORT.load(Ordering::SeqCst) != 0 {
        return;
    }
    let listener = match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[devtools] cannot bind 127.0.0.1:0: {e} — devtools disabled");
            return;
        }
    };
    let port = match listener.local_addr() {
        Ok(a) => a.port(),
        Err(e) => {
            eprintln!("[devtools] cannot read the bound port: {e} — devtools disabled");
            return;
        }
    };
    let token = fresh_token();
    *TOKEN.lock().unwrap() = token.clone();

    let path = crate::slot::path("devtools.json");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let doc = Json::obj(vec![
        ("port", Json::n(f64::from(port))),
        ("pid", Json::n(std::process::id() as f64)),
        ("token", Json::s(&token)),
    ]);
    if let Err(e) = std::fs::write(&path, format!("{}\n", doc.to_json())) {
        eprintln!(
            "[devtools] cannot write {}: {e} — devtools disabled",
            path.display()
        );
        return;
    }
    PORT.store(port, Ordering::SeqCst);
    let generation = ACCEPT_GEN.load(Ordering::SeqCst);
    eprintln!(
        "[devtools] listening on 127.0.0.1:{port} — {} (pid {})",
        path.display(),
        std::process::id()
    );
    sk_tree::log::record("dev", format!("[devtools] listening on 127.0.0.1:{port}"));

    std::thread::Builder::new()
        .name("sk-devtools".into())
        .spawn(move || accept_loop(listener, generation))
        .ok();
}

/// `accept()` cannot be interrupted by a flag, so the generation is bumped and we connect to
/// ourselves: the loop wakes, sees the new generation and returns.
fn stop_listener() {
    gpui::PointerControl::revoke_all();
    leases::clear();
    picker::stop();
    trace::cancel_recording();
    allocations::cancel_recording();
    let port = PORT.swap(0, Ordering::SeqCst);
    // A blank token never matches (`handle_request` refuses an empty one).
    TOKEN.lock().unwrap().clear();
    ws::close_all();
    let path = crate::slot::path("devtools.json");
    let _ = std::fs::remove_file(&path);
    // Blocked clients get a disconnected channel rather than the 60 s timeout.
    QUEUE.lock().unwrap().clear();
    if port != 0 {
        ACCEPT_GEN.fetch_add(1, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            std::time::Duration::from_millis(500),
        );
    }
    let msg = "[devtools] disabled — the listener is closed, the handshake is gone and F12 is \
               declined. `appDevtools.enable()` starts a new port.";
    eprintln!("{msg}");
    sk_tree::log::record("dev", msg);
}

const CONSOLE_TEE_JS: &str = r#"
(function () {
  if (!globalThis.console) return;

  // Errors print as header plus stack (JSON.stringify gives `{}`: their fields are
  // non-enumerable). JSC's `stack` lacks V8's "Name: message" line, so the header is added here.
  var isError = function (v) {
    if (!v || typeof v !== "object") return false;
    if (v instanceof Error) return true;
    var tag = Object.prototype.toString.call(v);
    return tag === "[object Error]" || tag === "[object DOMException]";
  };
  var errorHead = function (e) {
    var name = String(e.name || "Error");
    return e.message ? name + ": " + e.message : name;
  };
  var show = function (v) {
    if (typeof v === "string") return v;
    if (isError(v)) {
      var head = errorHead(v);
      var stack = typeof v.stack === "string" ? v.stack : "";
      return !stack ? head : stack.indexOf(head) === 0 ? stack : head + "\n" + stack;
    }
    try {
      var s = JSON.stringify(v, function (_k, x) {
        if (typeof x === "bigint") return x + "n";
        return isError(x) ? errorHead(x) : x;
      });
      return s === undefined ? String(v) : s;
    }
    catch (e) { return String(v); }
  };

  // WHATWG Console formatter: %s %d %i %f %o %O %j, %% for a literal percent, and %c, which
  // consumes its argument as CSS and prints nothing. Leftover arguments are appended.
  var SPEC = /%([sdifoOjc%])/g;
  var format = function (args) {
    if (typeof args[0] !== "string" || args.length < 2 || !/%[sdifoOjc%]/.test(args[0])) {
      return { text: args.map(show).join(" "), runs: null };
    }
    var next = 1;
    var runs = [];
    var out = args[0].replace(SPEC, function (whole, kind) {
      if (kind === "%") return "%";
      if (next >= args.length) return whole;
      var arg = args[next++];
      switch (kind) {
        case "c":
          // NUL placeholder, resolved in a second pass: `replace` cannot know the output offset.
          runs.push({ at: -1, css: String(arg == null ? "" : arg) });
          return "\u0000";
        case "d":
        case "i":
          return typeof arg === "symbol" || typeof arg === "bigint"
            ? String(arg)
            : String(parseInt(arg, 10));
        case "f":
          return typeof arg === "symbol" ? String(arg) : String(parseFloat(arg));
        case "s":
          return typeof arg === "string" ? arg : show(arg);
        default:
          return show(arg);
      }
    });
    if (runs.length) {
      var placed = "";
      var i = 0;
      var r = 0;
      for (; i < out.length; i++) {
        if (out.charCodeAt(i) === 0) {
          if (r < runs.length) runs[r++].at = placed.length;
          continue;
        }
        placed += out[i];
      }
      out = placed;
    }
    for (; next < args.length; next++) out += " " + show(args[next]);
    return { text: out, runs: runs.length ? runs : null };
  };

  ["log", "info", "warn", "error", "debug"].forEach(function (name) {
    var orig = console[name];
    if (typeof orig !== "function") return;
    console[name] = function () {
      var args = Array.prototype.slice.call(arguments);
      try {
        var f = format(args);
        __sk_devtools_console(name, f.text, f.runs ? JSON.stringify(f.runs) : "");
      } catch (e) {}
      return orig.apply(console, args);
    };
  });
})();
"#;

sk_runtime::host_fn!(fn sk_devtools_console(g, args) {
    let level = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(0).0) }
        .unwrap_or_default();
    let text = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(1).0) }
        .unwrap_or_default();
    let kind: &'static str = match level.as_str() {
        "warn" => "warn",
        "error" => "error",
        "debug" => "debug",
        "info" => "info",
        _ => "log",
    };
    // Third argument: style runs as JSON, present only when the call carried `%c`.
    let styles = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(2).0) }
        .filter(|s| !s.is_empty() && s != "undefined");
    sk_tree::log::record_styled(kind, text, styles);
    sk_runtime::redjs::api::Value::undefined().0
});

// Includes each target's token; the calling JS already has eval-level trust over its own process.
sk_runtime::host_fn!(fn sk_devtools_targets(_g, _args) {
    let payload = targets_json();
    JsRuntime::with(|rt| rt.ctx().string(&payload).0)
});

struct AppDevtools;

impl sk_runtime::app_devtools::DevtoolsHost for AppDevtools {
    fn info(&self) -> sk_runtime::app_devtools::DevtoolsInfo {
        sk_runtime::app_devtools::DevtoolsInfo {
            enabled: enabled(),
            locked: locked(),
            port: port(),
            pid: std::process::id(),
            key: crate::window::devtools_key_enabled(),
            inspectors: crate::inspector::children().len(),
            slot: crate::slot::dir().display().to_string(),
        }
    }

    fn set_enabled(&self, on: bool) -> Result<bool, String> {
        set_enabled(on)?;
        if on {
            install_tees_once();
        }
        Ok(enabled())
    }

    // Same entry point as the key (debounce, raise-existing), so a menu item and F12 agree.
    fn open(&self) -> Result<bool, String> {
        let open_ns = sk_tree::surface::monotonic_ns();
        if !enabled() {
            return Err(
                "the devtools are disabled in this process — call appDevtools.enable() first"
                    .into(),
            );
        }
        let window = crate::main_window_id();
        sk_runtime::with_app(|cx| crate::inspector::open_for_window(window, open_ns, cx))
            .map(|()| true)
            .ok_or_else(|| "appDevtools.open(): called outside a published phase".into())
    }
}

fn read_target(dir: &std::path::Path) -> Option<Json> {
    let text = std::fs::read_to_string(dir.join("devtools.json")).ok()?;
    let doc = json::parse(&text)?;
    let port = doc.get("port").and_then(Json::as_f64)? as u16;
    let token = doc.get("token").and_then(Json::as_str)?.to_string();
    let pid = doc.get("pid").and_then(Json::as_f64).unwrap_or(0.0);
    let alive = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        std::time::Duration::from_millis(150),
    )
    .is_ok();
    Some(Json::obj(vec![
        (
            "slot",
            Json::s(dir.file_name().map_or_else(
                || dir.display().to_string(),
                |n| n.to_string_lossy().to_string(),
            )),
        ),
        ("dir", Json::s(dir.display().to_string())),
        ("port", Json::n(f64::from(port))),
        ("pid", Json::n(pid)),
        ("token", Json::s(token)),
        ("alive", Json::Bool(alive)),
        ("self", Json::Bool(pid as u32 == std::process::id())),
    ]))
}

/// Where handshakes may live: beside our own dist, the e2e slot pool, and each packaged app's
/// instance directories (see `crate::slot`).
fn scan_roots() -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    let own = crate::slot::path("devtools.json");
    if let Some(parent) = own.parent().and_then(|d| d.parent()) {
        roots.push(parent.to_path_buf());
        if let Some(packages) = parent.parent() {
            roots.push(packages.join("test").join(".sk-test").join("slots"));
        }
    }
    if let Ok(apps) = std::fs::read_dir(crate::slot::apps_root()) {
        for app in apps.flatten() {
            let path = app.path();
            if path.is_dir() && !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    roots
}

fn collect_targets_json() -> String {
    let preferred = crate::inspector::mode()
        .and_then(|m| m.target.clone())
        .or_else(|| std::env::var("SK_DEVTOOLS_TARGET").ok())
        .unwrap_or_default();
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if !preferred.is_empty() {
        dirs.push(std::path::PathBuf::from(&preferred));
    }
    for root in scan_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("devtools.json").is_file() && !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    let targets: Vec<Json> = dirs.iter().filter_map(|d| read_target(d)).collect();
    Json::obj(vec![
        (
            "preferred",
            if preferred.is_empty() {
                Json::Null
            } else {
                Json::s(preferred)
            },
        ),
        (
            "self",
            Json::obj(vec![
                ("pid", Json::n(std::process::id() as f64)),
                ("dir", Json::s(crate::slot::dir().display().to_string())),
            ]),
        ),
        ("targets", Json::arr(targets)),
    ])
    .to_json()
}

#[derive(Default)]
struct TargetScan {
    running: bool,
    ready: Option<String>,
}

/// Discovery probes stale loopback ports. On Windows each refused connection
/// can consume its whole timeout; none of that may run on the JS/UI thread.
#[derive(Clone, Default)]
struct TargetDiscovery(Arc<Mutex<TargetScan>>);

impl TargetDiscovery {
    fn poll(
        &self,
        collect: impl FnOnce() -> String + Send + 'static,
    ) -> std::io::Result<Option<String>> {
        let mut scan = self.0.lock().unwrap();
        if let Some(result) = scan.ready.take() {
            return Ok(Some(result));
        }
        if scan.running {
            return Ok(None);
        }
        scan.running = true;
        drop(scan);
        let shared = self.0.clone();
        let worker = std::thread::Builder::new()
            .name("sk-devtools-discovery".into())
            .spawn(move || {
                let result = collect();
                let mut scan = shared.lock().unwrap();
                scan.ready = Some(result);
                scan.running = false;
            });
        if let Err(error) = worker {
            self.0.lock().unwrap().running = false;
            return Err(error);
        }
        Ok(None)
    }
}

fn targets_json() -> String {
    static DISCOVERY: OnceLock<TargetDiscovery> = OnceLock::new();
    match DISCOVERY
        .get_or_init(TargetDiscovery::default)
        .poll(collect_targets_json)
    {
        Ok(Some(result)) => result,
        Ok(None) => "{\"pending\":true}".into(),
        Err(error) => Json::obj(vec![(
            "error",
            Json::s(format!("target discovery: {error}")),
        )])
        .to_json(),
    }
}

// These controls must not use host_fn!: begin returns an open child span,
// whose lifetime deliberately extends beyond this native call into JS.
sk_runtime::raw_host_fn! { fn sk_trace_callback_begin(g, cf) { unsafe {
    use sk_runtime::redjs::{api::{HostArgs, Value}, profiling};
    if !profiling::enabled() { return Value::int32(0).0; }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let args = HostArgs::new(cf);
        Value::number(profiling::external_callback_begin(g, args.arg(0).0) as f64).0
    })) {
        Ok(value) => value,
        Err(_) => { log::error!("Frame profiler callback begin failed"); Value::int32(0).0 }
    }
}} }
sk_runtime::raw_host_fn! { fn sk_trace_callback_end(_g, cf) { unsafe {
    use sk_runtime::redjs::{api::{HostArgs, Value}, profiling};
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let token = HostArgs::new(cf).arg(0).as_number().filter(|value| value.is_finite() && *value > 0. && value.fract() == 0.).unwrap_or(0.) as u64;
        profiling::external_callback_end(token);
    })).is_err() { log::error!("Frame profiler callback end failed"); }
    Value::undefined().0
}} }

/// Call before the app bundle boots. Unconditional so `appDevtools` can answer while devtools are
/// off; the JS tees are not (see [`install_tees_once`]).
pub fn install(rt: &JsRuntime) {
    rt.register(
        "__sk_trace_callback_begin",
        1,
        sk_trace_callback_begin as *const _,
    );
    rt.register(
        "__sk_trace_callback_end",
        1,
        sk_trace_callback_end as *const _,
    );
    rt.register("__sk_devtools_console", 3, sk_devtools_console as *const _);
    rt.register("__sk_devtools_targets", 0, sk_devtools_targets as *const _);
    unsafe { sk_runtime::app_devtools::install(rt.raw(), Some(Box::new(AppDevtools))) };
    net::install(rt);
    if enabled() {
        install_tees_once();
    }
}

/// Wraps `console.*`, `fetch` and `WebSocket` once, when the devtools are first on, so a host that
/// starts disabled keeps the engine's own. Never unwrapped: code may have captured the wrappers.
fn install_tees_once() {
    if TEES_INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    JsRuntime::with(|rt| {
        if let Err(e) = rt.eval(CONSOLE_TEE_JS, "sk://devtools-console.js") {
            eprintln!("[devtools] console tee failed: {}\n{}", e.header, e.stack);
        }
        net::install_tee(rt);
    });
}

/// Puts a `kind: "reload"` marker (with `cause`) in the Network ring when the host reruns the
/// app in the same JS realm. No-op while the tees are off.
pub fn mark_reload(cause: &str) {
    if TEES_INSTALLED.load(Ordering::SeqCst) {
        net::mark_reload(cause);
    }
}

/// A Network row for a load the host made (gpui's loaders for `<img>`, CSS `url()`,
/// `@font-face`, `<lottie>`), which no script tee sees. Inert while the devtools are off.
pub struct LoaderRow(Option<(String, String, f64, std::time::Instant)>);

impl LoaderRow {
    pub fn start(method: &str, url: &str) -> LoaderRow {
        if !enabled() {
            return LoaderRow(None);
        }
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        LoaderRow(Some((
            method.to_string(),
            url.to_string(),
            at,
            std::time::Instant::now(),
        )))
    }

    pub fn finish(
        self,
        result: &Result<
            sk_runtime::redjs::webapi::http::Response,
            sk_runtime::redjs::webapi::http::HttpError,
        >,
    ) {
        if let Some((method, url, at, t0)) = self.0 {
            net::record_loader(
                &method,
                &url,
                at,
                t0.elapsed().as_secs_f64() * 1000.0,
                result,
            );
        }
    }
}

/// `net_cache`: the HTTP cache's counters and folder, or `op: "clear"` to empty it. `null`
/// stats: no cache is installed.
fn cmd_net_cache(op: Option<&str>) -> String {
    use sk_runtime::redjs::webapi::http::cache;
    match op.unwrap_or("stats") {
        // Flush queued writes (at most 2 s) so stats show what is on disk.
        "stats" => {
            cache::flush();
            ok(proto::network::CacheReply::Stats(net::cache_json()))
        }
        "clear" => match cache::clear() {
            Ok(freed) => ok(proto::network::CacheReply::Clear {
                freed: freed as f64,
                now: net::cache_json(),
            }),
            Err(e) => err(format!("net_cache clear: {e}")),
        },
        other => err(format!(
            "net_cache: unknown op {other:?} — \"stats\" (default) or \"clear\""
        )),
    }
}

/// 128 bits of process-local entropy, hex. No `rand` dependency: the token only has to stop an
/// unrelated local process from driving the app.
fn fresh_token() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let mut h = RandomState::new().build_hasher();
    h.write_u64(std::process::id() as u64);
    h.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    );
    let a = h.finish();
    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(a);
    h2.write_usize(&h as *const _ as usize);
    format!("{a:016x}{:016x}", h2.finish())
}

fn accept_loop(listener: TcpListener, generation: u64) {
    loop {
        let accepted = listener.accept();
        // Checked before serving so `stop_listener`'s wake-up connect is never handed to `serve`.
        if ACCEPT_GEN.load(Ordering::SeqCst) != generation {
            return;
        }
        match accepted {
            Ok((s, _)) => {
                std::thread::Builder::new()
                    .name("sk-devtools-conn".into())
                    .spawn(move || serve(s))
                    .ok();
            }
            Err(e) => {
                eprintln!("[devtools] accept failed: {e}");
                return;
            }
        }
    }
}

/// Newline-delimited JSON (pipelining allowed) or HTTP/1.1 (one `POST /` per connection), told
/// apart by the first line: JSON starts with `{`, an HTTP request line ends with ` HTTP/1.x`.
fn serve(stream: TcpStream) {
    let Ok(write_half) = stream.try_clone() else {
        return;
    };
    let mut out = write_half;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    if http_request_line(&line).is_some() {
        serve_http(&line, reader, out);
        return;
    }
    let connection = Arc::new(());
    loop {
        if !line.trim().is_empty() {
            let response = handle_request(&line, Arc::downgrade(&connection));
            if out.write_all(response.as_bytes()).is_err() || out.write_all(b"\n").is_err() {
                return;
            }
            let _ = out.flush();
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

fn parse_request(req: &Json) -> Result<Request, String> {
    serde_json::from_value(req.into()).map_err(|_| match req.get("cmd").and_then(Json::as_str) {
        None | Some("") => "no `cmd` in the request".to_owned(),
        Some(cmd) => format!("unknown command `{cmd}`"),
    })
}

/// One request line of JSON to one reply line. The token check lives here so both framings
/// share it.
fn handle_request(line: &str, connection: std::sync::Weak<()>) -> String {
    match json::parse(line) {
        None => err("request is not valid JSON"),
        Some(req) => {
            let generation = ACCEPT_GEN.load(Ordering::SeqCst);
            // A blank token never matches, so a request on a socket accepted just before
            // `disable()` is refused.
            let want = TOKEN.lock().unwrap().clone();
            let ok_token = !want.is_empty()
                && req
                    .get("token")
                    .and_then(Json::as_str)
                    .is_some_and(|t| t == want);
            if !ok_token {
                err("bad or missing token — read it from <dist>/devtools.json")
            } else {
                // Read-only inspection and aggregation own no JSC/Window values; keep them off the
                // UI frame pump.
                let parsed = parse_request(&req);
                match parsed.as_ref().map(|r| &r.command) {
                    Ok(Command::IndexedDb(args)) => indexeddb::command(args).map_or_else(err, ok),
                    Ok(Command::Allocations(args)) => {
                        let result = allocations::command_authenticated(args, generation);
                        if result.is_ok() && args.op.as_deref() == Some("start") {
                            if let Some(ms) = args.lease_ms {
                                leases::arm(ms as u64);
                            }
                        }
                        result.map_or_else(err, ok)
                    }
                    Ok(Command::CaptureHeartbeat(_)) => {
                        leases::refresh();
                        ok(wire::Heartbeat { renewed: true })
                    }
                    _ => submit(parsed, generation, connection),
                }
            }
        }
    }
}

const MAX_HTTP_BODY: usize = 4 << 20;

fn http_request_line(line: &str) -> Option<(String, String)> {
    let line = line.trim_end();
    let rest = line
        .strip_suffix(" HTTP/1.1")
        .or_else(|| line.strip_suffix(" HTTP/1.0"))?;
    let (method, target) = rest.split_once(' ')?;
    if !method.chars().all(|c| c.is_ascii_uppercase()) || method.is_empty() {
        return None;
    }
    Some((method.to_string(), target.to_string()))
}

fn serve_http(request_line: &str, mut reader: BufReader<TcpStream>, mut out: TcpStream) {
    let Some((method, target)) = http_request_line(request_line) else {
        return;
    };
    // `Transfer-Encoding: chunked` is refused by name rather than mis-framed. The header count
    // is bounded so a client that never sends the blank line cannot hold this thread.
    let mut headers: Vec<(String, String)> = Vec::new();
    for _ in 0..200 {
        let mut header = String::new();
        match reader.read_line(&mut header) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    let head = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    };
    let length: Option<usize> = head("content-length").parse::<usize>().ok();
    let chunked = head("transfer-encoding").eq_ignore_ascii_case("chunked");

    if method == "GET"
        && head("upgrade").eq_ignore_ascii_case("websocket")
        && head("connection").to_ascii_lowercase().contains("upgrade")
    {
        ws::serve(&target, &headers, out, reader);
        return;
    }

    let mut reply = |status: &str, body: String| http_reply(&mut out, status, &body);
    match method.as_str() {
        "OPTIONS" => reply("204 No Content", String::new()),
        "POST" => {
            if chunked {
                return reply(
                    "411 Length Required",
                    err("chunked request bodies are not read — send a Content-Length"),
                );
            }
            let Some(n) = length else {
                return reply("411 Length Required", err("POST needs a Content-Length"));
            };
            if n > MAX_HTTP_BODY {
                return reply(
                    "413 Payload Too Large",
                    err(format!("request body is {n} bytes — the cap is {MAX_HTTP_BODY}")),
                );
            }
            let mut body = vec![0u8; n];
            if std::io::Read::read_exact(&mut reader, &mut body).is_err() {
                return reply("400 Bad Request", err("the request body arrived short"));
            }
            match String::from_utf8(body) {
                Err(_) => reply("400 Bad Request", err("the request body is not UTF-8")),
                Ok(text) => reply("200 OK", handle_request(&text, std::sync::Weak::new())),
            }
        }
        _ => reply(
            "405 Method Not Allowed",
            err(format!(
                "{method} {target} — this port speaks two things over HTTP: POST / with the                  command object as the body, and GET / with `Upgrade: websocket` for the push                  channel"
            )),
        ),
    }
}

/// Writes one HTTP response; the caller drops the socket. CORS is open because the token, not
/// the origin, guards the port.
fn http_reply(out: &mut TcpStream, status: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Headers: content-type\r\n\
         Access-Control-Allow-Methods: POST, OPTIONS\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = out.write_all(head.as_bytes());
    let _ = out.write_all(body.as_bytes());
    let _ = out.flush();
}

fn submit(
    req: Result<Request, String>,
    generation: u64,
    connection: std::sync::Weak<()>,
) -> String {
    let (tx, rx): (Sender<String>, Receiver<String>) = mpsc::channel();
    {
        let mut queue = QUEUE.lock().unwrap();
        if !enabled() || generation != ACCEPT_GEN.load(Ordering::SeqCst) {
            return err("the app revoked this devtools session");
        }
        queue.push_back(Job {
            generation,
            connection,
            req,
            reply: tx,
        });
    }
    sk_runtime::frames::wake();
    match rx.recv_timeout(REPLY_TIMEOUT) {
        Ok(reply) => reply,
        // Disconnected means `stop_listener` cleared the queue (`appDevtools.disable()`), which
        // is a different diagnosis from a wedged app.
        Err(mpsc::RecvTimeoutError::Disconnected) => err(
            "the app disabled its devtools while this command was queued \
             (appDevtools.disable()) — the listener is closed",
        ),
        Err(mpsc::RecvTimeoutError::Timeout) => err(
            "the app's frame pump did not run a queued command within 60s — the main thread is \
             wedged (a modal drag loop, a blocked JS call, or a caught native panic)",
        ),
    }
}

fn err(msg: impl Into<String>) -> String {
    proto::to_wire(&Reply::<()>::Error {
        ok: false,
        error: msg.into(),
    })
}
fn ok(data: impl serde::Serialize) -> String {
    proto::to_wire(&Reply::Success { ok: true, data })
}

thread_local! {
    /// A command that could not finish in its frame ([`Pending`]); while one is parked no new
    /// command is dequeued.
    static PENDING: std::cell::RefCell<Option<Pending>> = const { std::cell::RefCell::new(None) };
}

/// `type` and `key` need the target focused and painted before keystrokes can reach it (gpui
/// installs the input handler during paint), so they focus on frame N and send on frame N+1.
struct Pending {
    generation: u64,
    node: u32,
    text: Option<String>,
    keys: Vec<String>,
    reply: Sender<String>,
    waited: u32,
    /// The command's `window` argument; `TARGET_WINDOW` is reset by the time this resumes.
    /// `None` = the primary window.
    window: Option<u64>,
}

/// Frames to wait for focus before giving up (~0.5 s at 60 fps).
const PENDING_MAX_FRAMES: u32 = 30;

/// A command is queued or parked: keeps the frame clock at display rate.
pub fn busy() -> bool {
    PENDING.with(|p| p.borrow().is_some()) || !QUEUE.lock().unwrap().is_empty()
}

/// Runs one command per frame. Call inside the commit publication so `with_commit` resolves.
pub fn pump() {
    if leases::expired() {
        let _ = trace::recording_stop();
        allocations::stop_recording();
    }
    let resumed = PENDING.with(|p| p.borrow_mut().take()).map(resume_pending);
    if let Some(still_pending) = resumed {
        PENDING.with(|p| *p.borrow_mut() = still_pending);
        return;
    }
    let Some(job) = QUEUE.lock().unwrap().pop_front() else {
        return;
    };
    let Job {
        generation,
        connection,
        req,
        reply,
    } = job;
    if !enabled() || generation != ACCEPT_GEN.load(Ordering::SeqCst) {
        let _ = reply.send(err("the app revoked this devtools session"));
        return;
    }
    let response = match req {
        Ok(req) => run(req, &reply, generation, connection),
        Err(message) => Outcome::Done(err(message)),
    };
    TARGET_WINDOW.with(|c| c.set(None));
    match response {
        Outcome::Background => {}
        Outcome::Done(text) => {
            let _ = reply.send(text);
        }
        Outcome::Parked(mut pending) => {
            pending.generation = generation;
            PENDING.with(|p| *p.borrow_mut() = Some(pending));
        }
    }
}

enum Outcome {
    Background,
    Done(String),
    Parked(Pending),
}

fn resume_pending(mut p: Pending) -> Option<Pending> {
    if !enabled() || p.generation != ACCEPT_GEN.load(Ordering::SeqCst) {
        let _ = p.reply.send(err("the app revoked this devtools session"));
        return None;
    }
    // Re-publish the command's window for the resume: focus and keystrokes are per window.
    let _scope = TargetScope::new(p.window);
    let focused = with_node_window(p.node, |window, cx| {
        sk_tree::devtools::is_focused(p.node, window, cx)
    })
    .unwrap_or(false);
    if !focused {
        p.waited += 1;
        if p.waited < PENDING_MAX_FRAMES {
            return Some(p);
        }
        let _ = p.reply.send(err(format!(
            "node {} never took focus within {PENDING_MAX_FRAMES} frames — is it disabled, or \
             detached from the painted tree?",
            p.node
        )));
        return None;
    }
    let reply = with_node_window(p.node, |window, cx| {
        let mut delivered = 0usize;
        if let Some(text) = &p.text {
            for ch in text.chars() {
                if !type_char(ch, window, cx) {
                    break;
                }
                delivered += 1;
            }
        }
        for k in &p.keys {
            match parse_keystroke(k) {
                Ok(ks) => {
                    send_keystroke(ks, window, cx);
                    delivered += 1;
                }
                Err(e) => return err(e),
            }
        }
        // The edit path reports `input` on a `Window::defer`; flush so the next command sees it.
        if sk_tree::flush_changes() {
            window.refresh();
        }
        ok(wire::Input {
            node: p.node,
            delivered,
            value: sk_tree::devtools::input_value(p.node, cx),
        })
    })
    .unwrap_or_else(|| err("not in a commit phase"));
    let _ = p.reply.send(reply);
    None
}

fn run(
    req: Request,
    reply: &Sender<String>,
    generation: u64,
    connection: std::sync::Weak<()>,
) -> Outcome {
    let window_arg = req.window.map(|w| w as u64);
    TARGET_WINDOW.with(|c| c.set(window_arg));
    let text = match req.command {
        Command::Ping(_) => ok(wire::Ping {
            pid: std::process::id(),
            root: sk_tree::devtools::root_id(),
            entry_error: crate::crash_window::entry_error(),
        }),
        Command::Query(a) => match a.selector {
            None => err("query needs a `selector`"),
            Some(sel) => cmd_query(&sel, a.quiet.unwrap_or(false), a.ids.unwrap_or(false)),
        },
        Command::Text(a) => match a.selector {
            None => err("text needs a `selector`"),
            Some(sel) => cmd_text(&sel, a.index),
        },
        Command::Tree(a) => cmd_tree(
            a.selector.as_deref(),
            a.depth,
            a.node.or_else(|| {
                window_arg
                    .map(|id| f64::from(window_root(id)))
                    .filter(|r| *r > 0.0)
            }),
        ),
        Command::Styles(a) => cmd_styles(a.selector.as_deref(), a.index, a.node),
        Command::Rules(a) => cmd_rules(a.selector.as_deref(), a.index, a.node),
        Command::Highlight(a) => cmd_highlight(
            a.selector.as_deref(),
            a.index,
            a.node,
            a.clear.unwrap_or(false),
            a.ttl_ms,
            a.label,
            window_arg,
        ),
        Command::Pick(a) => match a.op {
            Some(op) => picker::command(&op),
            None => cmd_pick(window_arg),
        },
        Command::Pinch(a) => cmd_pinch(
            a.selector.as_deref(),
            a.index,
            a.x,
            a.y,
            a.kind.as_deref().unwrap_or("gesture"),
            a.scale,
            gpui::Modifiers {
                control: a.ctrl.unwrap_or(false),
                shift: a.shift.unwrap_or(false),
                alt: a.alt.unwrap_or(false),
                platform: a.meta.unwrap_or(false),
                ..Default::default()
            },
        ),
        Command::Wheel(a) => cmd_wheel(
            connection,
            a.selector.as_deref(),
            a.index,
            a.x,
            a.y,
            a.dx,
            a.dy,
            a.lines.unwrap_or(false),
            gpui::Modifiers {
                control: a.ctrl.unwrap_or(false),
                shift: a.shift.unwrap_or(false),
                alt: a.alt.unwrap_or(false),
                ..Default::default()
            },
        ),
        Command::Click(a) => match a.selector {
            None => err("click needs a `selector`"),
            Some(sel) => cmd_click(&sel, a.index, a.button),
        },
        Command::Scroll(a) => match a.selector {
            None => err("scroll needs a `selector`"),
            Some(sel) => cmd_scroll(&sel, a.index, a.dx, a.dy),
        },
        Command::Focus(a) => match a.selector {
            None => err("focus needs a `selector`"),
            Some(sel) => cmd_focus(&sel, a.index),
        },
        Command::Ime(a) => match (a.selector, a.text) {
            (Some(sel), Some(text)) => {
                let commit = a.commit.unwrap_or(false);
                cmd_ime(&sel, a.index, &text, commit)
            }
            _ => err("ime needs a `selector` and a `text` (\"\" cancels the composition)"),
        },
        Command::MousePressure(a) => cmd_mouse_pressure(
            a.selector.as_deref(),
            a.index,
            a.x,
            a.y,
            a.stage,
            a.pressure,
        ),
        Command::Mouse(a) if a.kind.as_deref() == Some("release") => {
            with_target(|window, _| window.vn_pointer_control().release(&connection));
            ok(None::<wire::Mouse>)
        }
        Command::Mouse(a) => cmd_mouse(
            connection,
            a.selector.as_deref(),
            a.index,
            a.x,
            a.y,
            a.kind.as_deref(),
            a.button,
            MouseExtras {
                held: a.held.unwrap_or(false),
                clicks: a.clicks.map_or(1, |n| n.clamp(1.0, 3.0) as usize),
                shift: a.shift.unwrap_or(false),
            },
        ),
        Command::DragFiles(a) => cmd_drag_files(&a, false),
        Command::DragDocument(a) => cmd_drag_files(&a.into(), true),
        Command::Pen(a) => cmd_pen(
            a.selector.as_deref(),
            a.index,
            a.x,
            a.y,
            a.kind.as_deref(),
            PenExtras {
                pressure: a.pressure.map_or(0.5, |p| p.clamp(0.0, 1.0)) as f32,
                tilt_x: a.tilt_x.unwrap_or(0.0) as f32,
                tilt_y: a.tilt_y.unwrap_or(0.0) as f32,
                twist: a.twist.unwrap_or(0.0) as f32,
                eraser: a.eraser.unwrap_or(false),
                barrel: a.barrel.unwrap_or(false),
                from: a.from_x.zip(a.from_y).map(|(x, y)| (x as f32, y as f32)),
                from_pressure: a.from_pressure.map(|p| p.clamp(0.0, 1.0) as f32),
                steps: a.steps.map_or(1, |n| n.clamp(1.0, 64.0) as usize),
                interval: a.interval.map_or(4.0, |ms| ms.clamp(0.0, 1000.0)),
            },
        ),
        Command::Touch(a) => cmd_touch(
            a.selector.as_deref(),
            a.index,
            a.x,
            a.y,
            a.kind.as_deref(),
            TouchExtras {
                id: a.id.map_or(1, |n| n.clamp(0.0, 1e9) as u64),
                pressure: a.pressure.map(|p| p.clamp(0.0, 1.0) as f32),
                width: a.width.map(|w| w.max(0.0) as f32),
                height: a.height.map(|h| h.max(0.0) as f32),
                time: a.time.filter(|t| t.is_finite()),
            },
        ),
        Command::Eval(a) => match a.js {
            None => err("eval needs `js`"),
            Some(js) => cmd_eval(&js),
        },
        Command::Logs(a) => cmd_logs(a.since),
        Command::Net(a) => cmd_net(a.since),
        Command::NetDetail(a) => match a.seq {
            None => err("net_detail needs a `seq` — a row's `seq` from `net`"),
            Some(seq) => cmd_net_detail(seq),
        },
        Command::NetCache(a) => cmd_net_cache(a.op.as_deref()),
        Command::Perf(_) => ok(perf_data()),
        Command::Mem(a) => {
            let gc = a.gc.unwrap_or(false);
            let regions = a.regions.unwrap_or(false);
            let code = a.code.unwrap_or(false);
            match with_target(|window, cx| mem::report(gc, code, regions, window, cx)) {
                Some(report) => {
                    let data = proto::memory::Memory::new(report);
                    #[cfg(feature = "webgpu")]
                    let data = {
                        let mut data = data;
                        let sets = sk_runtime::redjs_webgpu::shader_set::stats();
                        data.webgpu_shader_sets = Some(proto::memory::ShaderSets {
                            blob_pipelines: sets.blob_pipelines as f64,
                            wgsl_pipelines: sets.wgsl_pipelines as f64,
                            fallbacks: sets.fallbacks as f64,
                        });
                        let cache = sk_runtime::redjs_webgpu::pipeline_cache::stats();
                        data.webgpu_pipeline_cache = Some(proto::memory::PipelineCache {
                            supported: cache.supported as f64,
                            devices: cache.devices as f64,
                            loaded_bytes: cache.loaded_bytes as f64,
                            saved_bytes: cache.saved_bytes as f64,
                            rejected: cache.rejected as f64,
                        });
                        data
                    };
                    ok(data)
                }
                None => err("no such window"),
            }
        }
        Command::Trace(a)
            if matches!(
                a.op.as_deref(),
                Some(
                    "recording-start" | "recording-stop" | "recording-status" | "frames" | "frame"
                )
            ) =>
        {
            let result = match a.op.as_deref() {
                Some("recording-start") => {
                    #[cfg(target_os = "windows")]
                    {
                        let native = with_target(|window, _| crate::window::capture_hwnd(window))
                            .flatten()
                            .unwrap_or(0);
                        trace::set_recording_native_window(native as usize);
                    }
                    let result = trace::recording_start(a.cap.map(|n| n.max(0.0) as usize));
                    if result.is_ok() {
                        if let Some(ms) = a.lease_ms {
                            leases::arm(ms as u64);
                        }
                        if let Some(key) = with_target(|window, _| sk_tree::windows::key(window)) {
                            trace::set_recording_window_id(key);
                        }
                    }
                    result
                }
                Some("recording-stop") => trace::recording_stop(),
                Some("recording-status") => trace::recording_status(),
                Some("frames") => trace::frame_page(
                    a.offset.unwrap_or(0.0).max(0.0) as usize,
                    a.limit.unwrap_or(240.0).clamp(1.0, 240.0) as usize,
                ),
                Some("frame") => match a.frame_id {
                    Some(id) if id.is_finite() && id >= 0.0 && id.fract() == 0.0 => {
                        trace::frame_detail(
                            id as u64,
                            a.offset.unwrap_or(0.0).max(0.0) as usize,
                            a.limit.unwrap_or(1000.0).clamp(1.0, 1000.0) as usize,
                        )
                    }
                    _ => Err("trace frame needs an integer frameId".into()),
                },
                _ => unreachable!(),
            };
            result.map_or_else(err, ok)
        }
        Command::Trace(a) => cmd_trace(
            a.op.as_deref(),
            a.frames.unwrap_or(false),
            a.label.as_deref(),
            a.cap,
        ),
        Command::Windows(a) => cmd_windows(a.native == Some(true)),
        Command::Raise(_) => cmd_raise(),
        Command::Storage(a) => cmd_storage(
            a.area.as_deref(),
            a.op.as_deref(),
            a.key.as_deref(),
            a.value.as_deref(),
        ),
        Command::Screenshot(a) => cmd_screenshot(a.path.as_deref(), a.backend.as_deref()),
        Command::Dialog(a) => cmd_dialog(
            a.op.as_deref(),
            a.id,
            a.paths.as_ref(),
            a.button.map(|b| match b {
                request::Button::Label(label) => label,
                request::Button::Index(n) => (n as i64).to_string(),
            }),
        ),
        cmd @ (Command::Isolates(_) | Command::Permissions(_))
            if cmd.schedule() == request::Schedule::IsolatePool =>
        {
            let describe = crate::stdlib::isolator::describe();
            let permissions = matches!(cmd, Command::Permissions(_)).then(permission_states);
            let reply = reply.clone();
            crate::embed::pool_run(Box::new(move || {
                let isolates = describe();
                let response = if let Some(mut states) = permissions {
                    states.isolates = Some(isolates);
                    ok(states)
                } else {
                    ok(isolates)
                };
                let _ = reply.send(
                    if enabled() && generation == ACCEPT_GEN.load(Ordering::SeqCst) {
                        response
                    } else {
                        err("the app revoked this devtools session")
                    },
                );
            }));
            return Outcome::Background;
        }
        Command::Permissions(a) => cmd_permissions(a.op.as_deref(), a.name.as_deref()),
        Command::Effects(a) => {
            effects::command(a.op.as_deref(), a.node, a.value.as_deref()).map_or_else(err, ok)
        }
        Command::Media(a) => crate::media_preferences::command(
            &a.feature.unwrap_or_default(),
            &a.value.unwrap_or_default(),
        )
        .map_or_else(err, ok),
        Command::Power(a) => {
            crate::power::command(a.scheme.as_deref(), a.pressure.as_deref()).map_or_else(err, ok)
        }
        Command::Type(a) => {
            let Some(text) = a.text else {
                return Outcome::Done(err("type needs a `text`"));
            };
            return start_input_command(
                a.selector.as_deref(),
                a.index,
                Some(text),
                Vec::new(),
                reply,
            );
        }
        Command::Key(a) => {
            let Some(key) = a.key else {
                return Outcome::Done(err("key needs a `key` (e.g. \"Enter\", \"Shift+Tab\")"));
            };
            return start_input_command(a.selector.as_deref(), a.index, None, vec![key], reply);
        }
        Command::Isolates(_)
        | Command::IndexedDb(_)
        | Command::Allocations(_)
        | Command::CaptureHeartbeat(_) => unreachable!(),
    };
    Outcome::Done(text)
}

thread_local! {
    static TARGET_WINDOW: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` against the window that paints `node`, unless the command named a window itself.
fn with_node_window<R>(node: u32, f: impl FnOnce(&mut Window, &mut App) -> R) -> Option<R> {
    let id = TARGET_WINDOW
        .get()
        .unwrap_or_else(|| sk_tree::windows::window_of_node(node));
    with_window_id(id, f)
}

/// Scopes a `window` argument, restoring the previous one on drop (a parked command resumes a
/// frame after the argument was cleared).
struct TargetScope(Option<u64>);

impl TargetScope {
    fn new(window: Option<u64>) -> Self {
        TargetScope(TARGET_WINDOW.with(|c| c.replace(window)))
    }
}

impl Drop for TargetScope {
    fn drop(&mut self) {
        TARGET_WINDOW.with(|c| c.set(self.0));
    }
}

/// Runs `f` against the window the current command addressed (the pump publishes only the
/// primary one).
pub(crate) fn with_target<R>(f: impl FnOnce(&mut Window, &mut App) -> R) -> Option<R> {
    match TARGET_WINDOW.with(|c| c.get()) {
        None => with_commit(f),
        Some(id) => with_window_id(id, f),
    }
}

fn with_window_id<R>(id: u64, f: impl FnOnce(&mut Window, &mut App) -> R) -> Option<R> {
    if crate::main_window_id() == Some(id) {
        return with_commit(f);
    }
    if sk_tree::popup_windows().iter().any(|p| p.0 == id) {
        return with_commit(|_, cx| {
            let handle = cx
                .windows()
                .into_iter()
                .find(|h| h.window_id().as_u64() == id)?;
            handle.update(cx, |_, window, cx| f(window, cx)).ok()
        })
        .flatten();
    }
    with_commit(|_, cx| crate::popout::with_window(id, cx, f)).flatten()
}

/// The node a window paints as its root: `0` for the primary window. Key of the per-window
/// bounds maps (`sk_tree::bounds_in`).
fn window_root(id: u64) -> u32 {
    if crate::main_window_id() == Some(id) {
        return 0;
    }
    crate::popout::list()
        .into_iter()
        .find(|(w, _, _)| *w == id)
        .map_or(0, |(_, node, _)| node)
}

fn window_ids() -> Vec<u64> {
    let mut ids: Vec<u64> = crate::main_window_id().into_iter().collect();
    ids.extend(crate::popout::list().into_iter().map(|(id, _, _)| id));
    ids.extend(sk_tree::popup_windows().into_iter().map(|(id, _, _)| id));
    ids
}

fn resolve_one(selector: &str, index: Option<f64>) -> Result<u32, String> {
    let (ids, _warnings) = sk_tree::devtools::query(selector)?;
    match (ids.len(), index) {
        (0, _) => Err(format!("`{selector}` matched no nodes")),
        (_, Some(i)) => {
            let i = i as usize;
            ids.get(i).copied().ok_or_else(|| {
                format!(
                    "--index {i} is out of range: `{selector}` matched {} nodes",
                    ids.len()
                )
            })
        }
        (1, None) => Ok(ids[0]),
        (n, None) => Err(format!(
            "`{selector}` matched {n} nodes — pass --index to pick one: {}",
            ids.iter()
                .enumerate()
                .map(|(i, &id)| format!("[{i}] {}", short(id)))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn short(id: u32) -> String {
    match sk_tree::devtools::node_info(id) {
        None => format!("#{id}"),
        Some(n) => {
            let mut s = n.tag;
            for c in &n.classes {
                s.push('.');
                s.push_str(c);
            }
            format!("{s} (id {id})")
        }
    }
}

fn bounds((x, y, w, h): (f32, f32, f32, f32)) -> wire::Bounds {
    wire::Bounds { x, y, w, h }
}
fn node_match(id: u32, with_text: bool) -> wire::NodeMatch {
    let Some(n) = sk_tree::devtools::node_info(id) else {
        return wire::NodeMatch::Gone { id, gone: true };
    };
    wire::NodeMatch::Live(wire::Node {
        id,
        tag: n.tag,
        classes: n.classes,
        text: with_text.then(|| sk_tree::devtools::text_content(id).unwrap_or_default()),
        bounds: n.bounds.map(bounds),
        scopes: n.scopes,
        group_anchor: n.group_anchor,
    })
}

/// `quiet`: an invalid selector is only the reply's error, not an advisory in the app's log (the
/// inspector's search sends one per keystroke). `ids`: the matches as bare ids.
fn cmd_query(selector: &str, quiet: bool, ids_only: bool) -> String {
    match sk_tree::devtools::query(selector) {
        Err(advisory) => {
            if !quiet {
                sk_tree::log::record("advisory", format!("[query] {advisory}"));
            }
            err(advisory)
        }
        Ok((ids, warnings)) => {
            let count = ids.len();
            let matches = if ids_only {
                wire::Matches::Ids { ids }
            } else {
                wire::Matches::Nodes {
                    nodes: ids.into_iter().map(|id| node_match(id, true)).collect(),
                }
            };
            ok(wire::Query {
                count,
                matches,
                warnings,
            })
        }
    }
}

fn cmd_text(selector: &str, index: Option<f64>) -> String {
    match resolve_one(selector, index) {
        Err(e) => err(e),
        Ok(id) => {
            // A native <input>'s content lives in the widget, not in a child text node.
            let live = with_commit(|_, cx| sk_tree::devtools::input_value(id, cx)).flatten();
            let text = live
                .clone()
                .or_else(|| sk_tree::devtools::text_content(id))
                .unwrap_or_default();
            ok(wire::Text {
                id,
                text,
                source: if live.is_some() {
                    "input-widget"
                } else {
                    "textContent"
                }
                .into(),
            })
        }
    }
}

fn cmd_tree(selector: Option<&str>, depth: Option<f64>, node: Option<f64>) -> String {
    let root = match (selector, node) {
        (None, None) => sk_tree::devtools::root_id(),
        (sel, node) => match resolve_target(sel, None, node) {
            Ok(id) => id,
            Err(e) => return err(e),
        },
    };
    if root == 0 {
        return err("nothing is mounted yet");
    }
    let max = depth.map(|d| d as i32).unwrap_or(6);
    fn dump(id: u32, left: i32) -> Option<wire::Tree> {
        let n = sk_tree::devtools::node_info(id)?;
        Some(wire::Tree {
            id,
            kind: n.kind.into(),
            tag: n.tag,
            classes: n.classes,
            props: n.props.into_iter().collect(),
            scopes: n.scopes,
            listeners: n.listeners.into_iter().map(str::to_owned).collect(),
            text: n.text,
            bounds: n.bounds.map(bounds),
            truncated: (left <= 0 && !n.children.is_empty()).then_some(n.children.len()),
            children: if left <= 0 {
                Vec::new()
            } else {
                n.children.into_iter().map(|c| dump(c, left - 1)).collect()
            },
        })
    }
    ok(dump(root, max))
}

fn painted_text_lines(id: u32) -> Vec<wire::Bounds> {
    let Some((x, y, w, h)) = sk_tree::devtools::overlay_bounds(id) else {
        return Vec::new();
    };
    let lines = with_target(|window, _| {
        let scale = window.scale_factor();
        window
            .vn_painted_text_lines()
            .iter()
            .filter_map(|line| {
                let b = line.bounds.intersect(&line.content_mask.bounds);
                let left = (b.left().0 / scale).max(x);
                let top = (b.top().0 / scale).max(y);
                let right = (b.right().0 / scale).min(x + w);
                let bottom = (b.bottom().0 / scale).min(y + h);
                if right <= left || bottom <= top || line.color.a <= 0. || line.thickness.0 <= 0. {
                    return None;
                }
                Some(bounds((left, top, right - left, bottom - top)))
            })
            .collect()
    });
    lines.unwrap_or_default()
}

fn cmd_styles(selector: Option<&str>, index: Option<f64>, node: Option<f64>) -> String {
    match resolve_target(selector, index, node) {
        Err(e) => err(e),
        Ok(id) => match sk_tree::devtools::computed_styles(id) {
            None => err(format!(
                "node {id} has no computed style — it is a text/anchor node, or the cascade has \
                 not run since it was created"
            )),
            Some(buckets) => ok(wire::Styles {
                id,
                hovered: sk_tree::devtools::is_hovered(id),
                painted_text_lines: painted_text_lines(id),
                computed: buckets
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v.lines().map(str::to_owned).collect()))
                    .collect(),
            }),
        },
    }
}

/// The rules that produced the values `styles` reports, in cascade order: selector, `@media`,
/// specificity, source order, state bucket, declarations as written, and sk-css's advisories.
fn cmd_rules(selector: Option<&str>, index: Option<f64>, node: Option<f64>) -> String {
    let id = match resolve_target(selector, index, node) {
        Ok(id) => id,
        Err(e) => return err(e),
    };
    let Some(rules) = sk_tree::devtools::matched_rules(id) else {
        return err(format!(
            "node {id} has no matched rules to report — it is gone, or no stylesheet is installed"
        ));
    };
    let note = (!rules.is_empty() && rules.iter().all(|r| r.declarations.is_empty())).then(|| {
        "no declaration text: this host's stylesheet was compiled with rule-text capture \
                 off — the selectors and their cascade order are still exact"
            .into()
    });
    let rules: Vec<_> = rules
        .into_iter()
        .map(|r| wire::Rule {
            selector: r.selector,
            specificity: r.specificity,
            order: r.order,
            state: r.state.into(),
            declarations: r
                .declarations
                .into_iter()
                .map(|(property, value, important)| wire::Declaration {
                    property,
                    value,
                    important,
                })
                .collect(),
            layer: r.layer,
            media: r.media,
            ancestor_state: r.ancestor_state,
            pseudo: r.pseudo.map(str::to_owned),
            diagnostics: r.diagnostics,
        })
        .collect();
    ok(wire::Rules {
        id,
        count: rules.len(),
        rules,
        note,
    })
}

struct Highlight {
    node: u32,
    /// Which window paints the outline; `None` = the primary one.
    window: Option<u64>,
    /// When the overlay expires; `None` = until cleared. A polling client sets a short one so a
    /// crashed inspector leaves nothing behind.
    until: Option<std::time::Instant>,
    label: Option<String>,
}

static HIGHLIGHT: Mutex<Option<Highlight>> = Mutex::new(None);

/// The outline overlay for the highlighted node. Re-read from the bounds map every frame; it has
/// no hitbox, so it cannot intercept input.
pub fn highlight_overlay() -> Option<gpui::Deferred> {
    overlay_for(crate::main_window_id(), 0)
}

pub fn popout_highlight_overlay(window: u64, root: u32) -> Option<gpui::Deferred> {
    overlay_for(Some(window), root)
}

fn overlay_for(window: Option<u64>, root: u32) -> Option<gpui::Deferred> {
    use gpui::prelude::*;
    use gpui::{div, px, rgba};
    let mut slot = HIGHLIGHT.lock().unwrap();
    let expired = slot
        .as_ref()
        .and_then(|h| h.until)
        .is_some_and(|until| std::time::Instant::now() >= until);
    if expired {
        *slot = None;
    }
    let h = slot.as_ref()?;
    let wanted = h.window.or_else(crate::main_window_id);
    if wanted != window {
        return None;
    }
    // Not `node_info().bounds`: during render the live bounds map is cleared and not yet refilled.
    let (x, y, w, height) = sk_tree::painted_bounds_in(root, h.node)?;
    let mut tracks = div().absolute().inset_0().overflow_hidden();
    if let Some(lanes) = sk_tree::devtools::grid_lanes(root, h.node) {
        for track in lanes.positions.into_iter().filter(|t| t.end > t.start) {
            let stripe = div().absolute().border_color(rgba(0x8855ffff));
            tracks = tracks.child(if lanes.columns {
                stripe
                    .left(px(track.start - 1.))
                    .w(px(track.end - track.start))
                    .h_full()
                    .border_x_1()
            } else {
                stripe
                    .top(px(track.start - 1.))
                    .h(px(track.end - track.start))
                    .w_full()
                    .border_y_1()
            });
        }
    }
    let label = h
        .label
        .clone()
        .unwrap_or_else(|| describe(h.node, w, height));
    let overlay = div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(height))
        .bg(rgba(0x6cb6ff30))
        .border_1()
        .border_color(rgba(0x6cb6ffcc))
        .child(tracks)
        .child(
            div()
                .absolute()
                .top(px(if y >= 20.0 { -19.0 } else { 1.0 }))
                .left(px(0.))
                .px(px(5.))
                .py(px(1.))
                .bg(rgba(0x1b2838f2))
                .border_1()
                .border_color(rgba(0x6cb6ffcc))
                .rounded(px(3.))
                .text_size(px(11.))
                .text_color(rgba(0xdceaffff))
                // An absolutely positioned box has no width of its own; without this the chip wraps.
                .whitespace_nowrap()
                .child(label),
        );
    Some(gpui::deferred(overlay).with_priority(usize::MAX))
}

fn describe(id: u32, w: f32, h: f32) -> String {
    let head = match sk_tree::devtools::node_info(id) {
        None => format!("#{id}"),
        Some(n) => {
            let mut s = n.tag;
            for c in n.classes.iter().take(3) {
                s.push('.');
                s.push_str(c);
            }
            s
        }
    };
    format!("{head} · {}×{}", w.round(), h.round())
}

fn resolve_target(
    selector: Option<&str>,
    index: Option<f64>,
    node: Option<f64>,
) -> Result<u32, String> {
    match (selector, node) {
        (Some(sel), _) => resolve_one(sel, index),
        (None, Some(id)) => {
            let id = id as u32;
            match sk_tree::devtools::node_info(id) {
                Some(_) => Ok(id),
                None => Err(format!("no node {id} in the tree")),
            }
        }
        (None, None) => Err("needs a `selector` or a `node` id".into()),
    }
}

fn cmd_highlight(
    selector: Option<&str>,
    index: Option<f64>,
    node: Option<f64>,
    clear: bool,
    ttl_ms: Option<f64>,
    label: Option<String>,
    window: Option<u64>,
) -> String {
    if clear || (selector.is_none() && node.is_none()) {
        *HIGHLIGHT.lock().unwrap() = None;
        let _ = with_target(|window, _| window.refresh());
        return ok(wire::Highlight::Cleared { cleared: true });
    }
    let id = match resolve_target(selector, index, node) {
        Ok(id) => id,
        Err(e) => return err(e),
    };
    let ttl = ttl_ms
        .filter(|ms| *ms > 0.0)
        .map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms as u64));
    *HIGHLIGHT.lock().unwrap() = Some(Highlight {
        node: id,
        window,
        until: ttl,
        label,
    });
    // Refresh the window that paints it; a pop-out does not repaint off the primary's refresh.
    let _ = with_target(|window, _| window.refresh());
    let rect = sk_tree::devtools::node_info(id).and_then(|n| n.bounds);
    ok(wire::Highlight::Node {
        id,
        bounds: rect.map(bounds),
        painted: rect.is_some(),
    })
}

/// A poll, not a mode. Without `window` every window is asked and the one the pointer is over
/// wins. The hit test is gpui's own and must run inside the window whose frame owns the hitboxes.
fn cmd_pick(window_arg: Option<u64>) -> String {
    let candidates: Vec<u64> = match window_arg {
        Some(id) => vec![id],
        None => window_ids(),
    };
    if candidates.is_empty() {
        return err("this process has no window to pick in");
    }
    type Facts = (u64, f32, f32, bool, f32, f32, Vec<u32>);
    let mut chosen: Option<Facts> = None;
    for id in candidates {
        let root = window_root(id);
        let Some(facts) = with_window_id(id, |window, _| {
            let p = window.mouse_position();
            let size = window.viewport_size();
            (
                f32::from(p.x),
                f32::from(p.y),
                window.is_window_hovered(),
                f32::from(size.width),
                f32::from(size.height),
                sk_tree::devtools::hit_test_in(root, f32::from(p.x), f32::from(p.y), window),
            )
        }) else {
            continue;
        };
        let (x, y, inside, vw, vh, path) = facts;
        if inside || chosen.is_none() {
            chosen = Some((id, x, y, inside, vw, vh, path));
        }
        if inside {
            break;
        }
    }
    let Some((id, x, y, inside, vw, vh, path)) = chosen else {
        return err("no such window");
    };
    let node = path.last().map(|&id| node_match(id, false));
    ok(wire::Pick {
        x,
        y,
        inside_window: inside,
        window: id,
        viewport: wire::Viewport { w: vw, h: vh },
        path,
        node,
    })
}

fn cmd_click(selector: &str, index: Option<f64>, button: Option<f64>) -> String {
    let id = match resolve_one(selector, index) {
        Ok(id) => id,
        Err(e) => return err(e),
    };
    let Some(info) = sk_tree::devtools::node_info(id) else {
        return err(format!(
            "node {id} vanished between the query and the click"
        ));
    };
    let Some((x, y, w, h)) = info.bounds else {
        return err(format!(
            "node {id} has no bounds — it was not painted in the last frame (detached, or parked \
             in a <KeepAlive> cache), so there is no point to click"
        ));
    };
    // Must match what `mouse` would aim at; the raw centre is the fallback for a node gpui would not hit.
    let (cx_, cy) = with_node_window(id, |window, _| sk_tree::devtools::aim_point(id, window))
        .flatten()
        .unwrap_or((x + w / 2.0, y + h / 2.0));
    // The listener chain belongs to the window that paints the node.
    let proceed = with_node_window(id, |window, app| {
        sk_tree::devtools::click(id, cx_, cy, button.unwrap_or(0.0), window, app)
    });
    match proceed {
        None => err("not in a commit phase"),
        Some(proceed) => ok(wire::Click {
            id,
            at: wire::Point { x: cx_, y: cy },
            default_prevented: !proceed,
        }),
    }
}

fn cmd_scroll(selector: &str, index: Option<f64>, dx: Option<f64>, dy: Option<f64>) -> String {
    let id = match resolve_one(selector, index) {
        Ok(id) => id,
        Err(e) => return err(e),
    };
    let out = with_node_window(id, |window, app| {
        sk_tree::devtools::scroll(
            id,
            dx.unwrap_or(0.0) as f32,
            dy.unwrap_or(0.0) as f32,
            window,
            app,
        )
    });
    match out {
        None => err("not in a commit phase"),
        Some(Err(e)) => err(e),
        Some(Ok((left, top))) => ok(wire::Scroll {
            id,
            scroll_left: left,
            scroll_top: top,
        }),
    }
}

fn cmd_focus(selector: &str, index: Option<f64>) -> String {
    let id = match resolve_one(selector, index) {
        Ok(id) => id,
        Err(e) => return err(e),
    };
    // Focus is per window: the handle goes on the painting window's focus path, where keystrokes travel.
    match with_node_window(id, |window, app| sk_tree::devtools::focus(id, window, app)) {
        None => err("not in a commit phase"),
        Some(Err(e)) => err(e),
        Some(Ok(())) => ok(wire::Focus { id }),
    }
}

/// A text field's IME: `text` is the composition's new pre-edit, or with `commit` its committed
/// text. The field need not be focused.
fn cmd_ime(selector: &str, index: Option<f64>, text: &str, commit: bool) -> String {
    let id = match resolve_one(selector, index) {
        Ok(id) => id,
        Err(e) => return err(e),
    };
    let out = with_node_window(id, |window, app| {
        let done = sk_tree::devtools::ime(id, text, commit, window, app);
        if sk_tree::flush_changes() {
            window.refresh();
        }
        done.map(|()| sk_tree::devtools::input_value(id, app))
    });
    match out {
        None => err("not in a commit phase"),
        Some(Err(e)) => err(e),
        Some(Ok(value)) => ok(wire::Ime { node: id, value }),
    }
}

/// What a `mouse` gesture carries besides position and button: a move with the button held (a
/// drag), the press's click count (2 and 3 select a word and a paragraph) and Shift.
struct MouseExtras {
    held: bool,
    clicks: usize,
    shift: bool,
}

/// Input stream for one mouse command. The move before a release still has the button held; an
/// unpressed move first would cancel a captured drag.
fn mouse_inputs(
    kind: &str,
    button: gpui::MouseButton,
    position: gpui::Point<gpui::Pixels>,
    modifiers: gpui::Modifiers,
    extras: &MouseExtras,
) -> Vec<gpui::PlatformInput> {
    let mut events = Vec::with_capacity(3);
    events.push(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position,
        pressed_button: (extras.held || kind == "up").then_some(button),
        modifiers,
    }));
    if matches!(kind, "down" | "click") {
        events.push(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: extras.clicks,
            first_mouse: false,
        }));
    }
    if matches!(kind, "up" | "click") {
        events.push(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: extras.clicks,
        }));
    }
    events
}

/// One window for aim and dispatch: a selector names the window that paints the node, bare x/y
/// use the command's window.
fn in_window<R>(node: Option<u32>, f: impl FnOnce(&mut Window, &mut App) -> R) -> Option<R> {
    match node {
        Some(id) => with_node_window(id, f),
        None => with_target(f),
    }
}

/// The node a gesture is aimed at, if a selector named one, and the window point it lands on.
fn aim(
    selector: Option<&str>,
    index: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    cmd: &str,
) -> Result<(Option<u32>, (f32, f32)), String> {
    let node = selector.map(|sel| resolve_one(sel, index)).transpose()?;
    let point = match (node, x, y) {
        (Some(id), _, _) => {
            // Not the centre of `bounds` (untransformed): gpui's matrix maps it, and gpui's hit
            // test then confirms the point lands on the node, so an unreachable control is reported.
            match in_window(Some(id), |window, _| {
                sk_tree::devtools::aim_point(id, window)
            }) {
                None => return Err("not in a commit phase".into()),
                Some(Some(p)) => p,
                Some(None) => {
                    return Err(format!(
                        "node {id} is not reachable at its own centre — either it was not painted \
                         in the last frame (detached, or parked in a <KeepAlive> cache), or gpui's \
                         hit test says something else is there: an overlay above it, a clipping \
                         scroll container it has scrolled out of, `scale(0)`. Aim with x/y to send \
                         the gesture at a window coordinate anyway"
                    ))
                }
            }
        }
        (None, Some(x), Some(y)) => (x as f32, y as f32),
        _ => {
            return Err(format!(
                "{cmd} needs either a `selector` or both `x` and `y` (window coordinates)"
            ))
        }
    };
    Ok((node, point))
}

/// What a `pen` gesture carries besides its kind and position.
struct PenExtras {
    pressure: f32,
    tilt_x: f32,
    tilt_y: f32,
    twist: f32,
    eraser: bool,
    barrel: bool,
    /// Readings before this one, from `from` to the position, each its own sample: the move's
    /// coalesced events.
    from: Option<(f32, f32)>,
    /// The pressure at `from`; the readings ramp from it. Defaults to `pressure`.
    from_pressure: Option<f32>,
    steps: usize,
    /// Milliseconds between the readings; the last is taken now.
    interval: f64,
}

fn pen_input(
    kind: &str,
    position: gpui::Point<gpui::Pixels>,
    extras: &PenExtras,
) -> gpui::PlatformInput {
    let contact = matches!(kind, "down" | "move");
    let button = if extras.barrel {
        gpui::MouseButton::Right
    } else {
        gpui::MouseButton::Left
    };
    let now = std::time::Instant::now();
    let reading = |position, pressure, before: usize| gpui::PenSample {
        position,
        pressure,
        tilt_x: extras.tilt_x,
        tilt_y: extras.tilt_y,
        twist: extras.twist,
        time: now.checked_sub(std::time::Duration::from_secs_f64(
            extras.interval * before as f64 / 1000.0,
        )),
        ..Default::default()
    };
    let pressure = if contact { extras.pressure } else { 0.0 };
    let history = match extras.from {
        Some((fx, fy)) if extras.steps > 1 => {
            let n = extras.steps;
            (1..n)
                .map(|i| {
                    let t = i as f32 / n as f32;
                    let at = gpui::point(
                        gpui::px(fx + (f32::from(position.x) - fx) * t),
                        gpui::px(fy + (f32::from(position.y) - fy) * t),
                    );
                    let start = if contact {
                        extras.from_pressure.unwrap_or(pressure)
                    } else {
                        0.0
                    };
                    reading(at, start + (pressure - start) * t, n - i)
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let modifiers = gpui::Modifiers::default();
    let action = match kind {
        "down" => gpui::PenAction::Down(gpui::MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        "up" => gpui::PenAction::Up(gpui::MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        }),
        "leave" => gpui::PenAction::Exited(gpui::MouseExitEvent {
            position,
            pressed_button: None,
            modifiers,
        }),
        _ => gpui::PenAction::Move(gpui::MouseMoveEvent {
            position,
            pressed_button: contact.then_some(button),
            modifiers,
        }),
    };
    gpui::PlatformInput::Pen(gpui::PenEvent {
        action,
        pen: gpui::PenInput {
            pointer_id: 1,
            eraser: extras.eraser,
            barrel: extras.barrel,
            in_contact: contact,
            sample: reading(position, pressure, 0),
            history,
        },
    })
}

/// A pen gesture through gpui's dispatch, the way a platform reports a stylus. No OS input.
fn cmd_pen(
    selector: Option<&str>,
    index: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    kind: Option<&str>,
    extras: PenExtras,
) -> String {
    let (node, point) = match aim(selector, index, x, y, "pen") {
        Ok(aimed) => aimed,
        Err(e) => return err(e),
    };
    let kind = kind.unwrap_or("hover");
    if !matches!(kind, "hover" | "down" | "move" | "up" | "leave") {
        return err(format!(
            "unknown pen kind `{kind}` — hover | down | move | up | leave"
        ));
    }
    let position = gpui::Point::new(gpui::px(point.0), gpui::px(point.1));
    let done = in_window(node, |window, app| {
        window.dispatch_event(pen_input(kind, position, &extras), app);
        window.refresh();
    });
    match done {
        None => err("not in a commit phase"),
        Some(()) => ok(wire::Pen {
            x: point.0,
            y: point.1,
            kind: kind.into(),
        }),
    }
}

/// What a `touch` contact carries besides its kind and position: which finger, and what the
/// digitizer reports of it (nothing, unless given).
struct TouchExtras {
    id: u64,
    pressure: Option<f32>,
    width: Option<f32>,
    height: Option<f32>,
    /// When it happened, in ms on the caller's clock.
    time: Option<f64>,
}

thread_local! {
    /// The caller's touch clock pinned to the host's: (host instant, caller ms) at the pin, and the
    /// caller's last reading.
    static TOUCH_CLOCK: std::cell::Cell<Option<(std::time::Instant, f64, f64)>> =
        const { std::cell::Cell::new(None) };
}

/// The host instant of `ms` on the caller's clock. A reading no later than the last one starts the
/// clock again, pinned to now.
fn touch_instant(ms: f64) -> std::time::Instant {
    TOUCH_CLOCK.with(|c| match c.get() {
        Some((at, from, last)) if ms > last => {
            c.set(Some((at, from, ms)));
            at + std::time::Duration::from_secs_f64((ms - from) / 1e3)
        }
        _ => {
            let now = std::time::Instant::now();
            c.set(Some((now, ms, ms)));
            now
        }
    })
}

/// A touch contact through gpui's dispatch, the way a platform reports a finger. No OS input.
fn cmd_touch(
    selector: Option<&str>,
    index: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    kind: Option<&str>,
    extras: TouchExtras,
) -> String {
    let (node, point) = match aim(selector, index, x, y, "touch") {
        Ok(aimed) => aimed,
        Err(e) => return err(e),
    };
    let kind = kind.unwrap_or("move");
    let phase = match kind {
        "start" => gpui::TouchPhase::Started,
        "move" => gpui::TouchPhase::Moved,
        "end" => gpui::TouchPhase::Ended,
        "cancel" => gpui::TouchPhase::Cancelled,
        _ => {
            return err(format!(
                "unknown touch kind `{kind}` — start | move | end | cancel"
            ))
        }
    };
    let size = match (extras.width, extras.height) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some(gpui::size(gpui::px(w), gpui::px(h))),
        _ => None,
    };
    let event = gpui::TouchEvent {
        id: gpui::TouchId(extras.id),
        phase,
        position: gpui::point(gpui::px(point.0), gpui::px(point.1)),
        predicted_position: None,
        force: extras.pressure,
        size,
        orientation: None,
    };
    let at = extras.time.map(touch_instant);
    let done = in_window(node, |window, app| {
        sk_tree::devtools::stamp_touch(at);
        window.dispatch_event(gpui::PlatformInput::Touch(event), app);
        sk_tree::devtools::stamp_touch(None);
        window.refresh();
    });
    match done {
        None => err("not in a commit phase"),
        Some(()) => ok(wire::Touch {
            x: point.0,
            y: point.1,
            kind: kind.into(),
            id: extras.id,
        }),
    }
}

fn cmd_drag_files(a: &request::DragFiles, document: bool) -> String {
    let kind = a.kind.as_deref().unwrap_or("drop");
    let driven = if document {
        match kind {
            "arm" => {
                return if sk_tree::devtools::arm_document_drag() {
                    ok(wire::Drag::Acknowledged(true))
                } else {
                    err("another document drag is pending")
                }
            }
            "cancel" => {
                return if sk_tree::devtools::finish_document_drag(gpui::DropOperation::None) {
                    ok(wire::Drag::Acknowledged(true))
                } else {
                    err("no document drag to cancel")
                }
            }
            _ => match sk_tree::devtools::document_drag_offer() {
                Some(offer) => Some(offer),
                None => return err("no document drag has started"),
            },
        }
    } else {
        None
    };
    let (node, (x, y)) = match aim(a.selector.as_deref(), a.index, a.x, a.y, "drag-files") {
        Ok(v) => v,
        Err(e) => return err(e),
    };
    let at = gpui::point(gpui::px(x), gpui::px(y));
    let paths = match &a.paths {
        Some(request::Paths::List(paths)) => paths.iter().map(std::path::PathBuf::from).collect(),
        _ => Default::default(),
    };
    let enter = gpui::FileDropEvent::Entered {
        position: at,
        paths: gpui::ExternalPaths(paths),
    };
    let submit = gpui::FileDropEvent::Submit { position: at };
    let sequence = match kind {
        "drop"
            if a.paths.is_some() || a.text.as_deref().is_some() || a.url.as_deref().is_some() =>
        {
            vec![enter, submit]
        }
        "enter" => vec![enter],
        "over" => vec![gpui::FileDropEvent::Pending { position: at }],
        "leave" => vec![gpui::FileDropEvent::Exited],
        "drop" => vec![submit],
        _ => return err("drag-files kind must be enter, over, leave or drop"),
    };
    let offer = driven.unwrap_or_else(|| gpui::DragOffer {
        allowed: a.allowed.map_or(7, |mask| mask.clamp(0., 7.) as u8),
        modifiers: gpui::Modifiers {
            control: a.ctrl.unwrap_or(false),
            shift: a.shift.unwrap_or(false),
            alt: a.alt.unwrap_or(false),
            platform: a.meta.unwrap_or(false),
            ..Default::default()
        },
        strings: [
            (a.text.as_deref(), "text/plain"),
            (a.url.as_deref(), "text/uri-list"),
        ]
        .into_iter()
        .filter_map(|(key, mime)| Some((mime.into(), key?.into())))
        .collect(),
    });
    in_window(node, |window, cx| {
        let mut op = gpui::DropOperation::None;
        for event in sequence {
            op = window
                .dispatch_event(gpui::PlatformInput::ExternalDrop(event, offer.clone()), cx)
                .drop_operation
                .unwrap_or_default();
        }
        if document && kind == "drop" {
            sk_tree::devtools::finish_document_drag(op);
        }
        let effect = match op {
            gpui::DropOperation::None => "none",
            gpui::DropOperation::Move => "move",
            gpui::DropOperation::Link => "link",
            gpui::DropOperation::Copy => "copy",
        };
        ok(wire::Drag::Effect {
            drop_effect: effect.into(),
        })
    })
    .unwrap_or_else(|| err("drag-files has no active window"))
}

fn cmd_mouse_pressure(
    selector: Option<&str>,
    index: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    stage: Option<f64>,
    pressure: Option<f64>,
) -> String {
    let stage = match stage {
        Some(0.0) => gpui::PressureStage::Zero,
        Some(1.0) => gpui::PressureStage::Normal,
        Some(2.0) => gpui::PressureStage::Force,
        _ => return err("mouse_pressure needs stage 0, 1 or 2"),
    };
    let Some(pressure) = pressure else {
        return err("mouse_pressure needs pressure");
    };
    let (node, (x, y)) = match aim(selector, index, x, y, "mouse_pressure") {
        Ok(aimed) => aimed,
        Err(e) => return err(e),
    };
    match in_window(node, |window, app| {
        window.dispatch_event(
            gpui::PlatformInput::MousePressure(gpui::MousePressureEvent {
                stage,
                pressure: pressure as f32,
                position: gpui::point(gpui::px(x), gpui::px(y)),
                modifiers: Default::default(),
            }),
            app,
        );
    }) {
        Some(()) => ok(true),
        None => err("not in a commit phase"),
    }
}

/// Unlike `click` (synthesized into JS from a node id), content masks, paint order,
/// `pointer-events` and hover all apply. No OS cursor moves.
fn cmd_mouse(
    connection: std::sync::Weak<()>,
    selector: Option<&str>,
    index: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    kind: Option<&str>,
    button: Option<f64>,
    extras: MouseExtras,
) -> String {
    let (node, point) = match aim(selector, index, x, y, "mouse") {
        Ok(aimed) => aimed,
        Err(e) => return err(e),
    };
    let kind = kind.unwrap_or("move");
    if !matches!(kind, "move" | "down" | "up" | "click") {
        return err(format!(
            "unknown mouse kind `{kind}` — move | down | up | click"
        ));
    }
    let button = match button.unwrap_or(0.0) as i64 {
        0 => gpui::MouseButton::Left,
        1 => gpui::MouseButton::Middle,
        2 => gpui::MouseButton::Right,
        other => {
            return err(format!(
                "unknown mouse button {other} — 0 left, 1 middle, 2 right"
            ))
        }
    };
    let position = gpui::Point::new(gpui::px(point.0), gpui::px(point.1));
    let modifiers = gpui::Modifiers {
        shift: extras.shift,
        ..Default::default()
    };
    // Not `with_commit`: a coordinate needs its window, and a pop-out has its own client space.
    let done = in_window(node, |window, app| {
        if cfg!(windows) {
            window.vn_pointer_control().drive(connection);
        }
        for input in mouse_inputs(kind, button, position, modifiers, &extras) {
            window.dispatch_event(input, app);
        }
        // Hover is read at paint time, so ask for the frame.
        window.refresh();
        sk_tree::devtools::focused_node(window, app)
    });
    match done {
        None => err("not in a commit phase"),
        Some(focused) => ok(wire::Mouse {
            x: point.0,
            y: point.1,
            kind: kind.into(),
            focused,
        }),
    }
}

fn cmd_eval(src: &str) -> String {
    evaluate(src).map_or_else(err, ok)
}
fn evaluate(src: &str) -> Result<wire::Eval, String> {
    let result = JsRuntime::with(|runtime| eval::evaluate(runtime.ctx(), src));
    match result {
        Err(e) => Err(format!("eval helper failed: {e}")),
        Ok(text) => {
            let _ = with_commit(|_window, cx| {
                if sk_tree::flush_changes() {
                    // Preserve unaffected cached subtrees, as after_wave does for the same DOM change.
                    crate::notify_shell(cx);
                    crate::popout::notify_all(cx);
                }
            });
            Ok(json::parse(&text)
                .and_then(|v| serde_json::from_value((&v).into()).ok())
                .unwrap_or(wire::Eval::Raw(text)))
        }
    }
}

fn cmd_logs(since: Option<f64>) -> String {
    let since = since.unwrap_or(0.0).max(0.0) as u64;
    let (entries, missed) = sk_tree::log::since(since);
    ok(wire::Logs {
        entries: entries
            .into_iter()
            .map(|e| wire::LogEntry {
                seq: e.seq,
                at: e.at_ms,
                kind: e.kind.into(),
                text: e.text,
                styles: e.styles.and_then(|s| serde_json::from_str(&s).ok()),
            })
            .collect(),
        next: sk_tree::log::next_seq(),
        status: sk_tree::log::status(),
        dropped: (missed > 0).then_some(missed),
    })
}

/// Both focus first and finish on the NEXT frame (see [`Pending`]); `key` without a selector goes
/// to the focused element and does not wait.
fn start_input_command(
    selector: Option<&str>,
    index: Option<f64>,
    text: Option<String>,
    keys: Vec<String>,
    reply: &Sender<String>,
) -> Outcome {
    // Validate the keystroke before spending a frame on focus.
    for k in &keys {
        if let Err(e) = parse_keystroke(k) {
            return Outcome::Done(err(e));
        }
    }

    let node = match selector {
        Some(sel) => match resolve_one(sel, index) {
            Ok(id) => id,
            Err(e) => return Outcome::Done(err(e)),
        },
        None if text.is_none() => {
            let out = with_target(|window, app| {
                for k in &keys {
                    match parse_keystroke(k) {
                        Ok(ks) => send_keystroke(ks, window, app),
                        Err(e) => return err(e),
                    }
                }
                if sk_tree::flush_changes() {
                    window.refresh();
                }
                ok(wire::Key::Delivered {
                    delivered: keys.len(),
                })
            });
            return Outcome::Done(out.unwrap_or_else(|| err("not in a commit phase")));
        }
        None => return Outcome::Done(err("type needs a `selector`")),
    };
    let focus = with_node_window(node, |window, app| {
        sk_tree::devtools::focus(node, window, app)
    });
    match focus {
        None => return Outcome::Done(err("not in a commit phase")),
        Some(Err(e)) => return Outcome::Done(err(e)),
        Some(Ok(())) => {}
    }
    // Keystrokes wait a frame (see [`Pending`]); the window rides along because the next command
    // resets `TARGET_WINDOW`.
    Outcome::Parked(Pending {
        generation: ACCEPT_GEN.load(Ordering::SeqCst),
        node,
        text,
        keys,
        reply: reply.clone(),
        waited: 0,
        window: TARGET_WINDOW.with(|c| c.get()),
    })
}

/// One printable character as a real key press: `keydown` (honoring `preventDefault()`) via the
/// input's `intercept_keystrokes` hook, then the input handler inserts it and fires `input`.
fn type_char(ch: char, window: &mut Window, cx: &mut App) -> bool {
    let key = match ch {
        ' ' => "space".to_string(),
        '\n' | '\r' => "enter".to_string(),
        '\t' => "tab".to_string(),
        c => c.to_string(),
    };
    let ks = gpui::Keystroke {
        modifiers: gpui::Modifiers::none(),
        key,
        key_char: Some(ch.to_string()),
    };
    send_keystroke(ks, window, cx);
    true
}

fn send_keystroke(ks: gpui::Keystroke, window: &mut Window, cx: &mut App) {
    // `dispatch_keystroke` covers key-down plus the character; key-up has no wrapper, so it goes
    // through `dispatch_event` for `@keyup` handlers.
    window.dispatch_keystroke(ks.clone(), cx);
    window.dispatch_event(
        gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
            keystroke: ks,
            native: None,
        }),
        cx,
    );
}

/// `Enter`, `Shift+Tab`, `Ctrl+A`, `ArrowDown` to a gpui [`gpui::Keystroke`]. Accepts DOM
/// `KeyboardEvent.key` spellings as well as gpui's, with `+` or `-` as the separator.
fn parse_keystroke(spec: &str) -> Result<gpui::Keystroke, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("empty key".into());
    }
    let parts: Vec<&str> = spec.split(['+', '-']).filter(|p| !p.is_empty()).collect();
    // A bare "-" or "+" IS the key, not a separator.
    let parts = if parts.is_empty() { vec![spec] } else { parts };
    let (mods, key) = parts.split_at(parts.len() - 1);
    let mut modifiers = gpui::Modifiers::none();
    for m in mods {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers.control = true,
            "shift" => modifiers.shift = true,
            "alt" | "option" => modifiers.alt = true,
            "cmd" | "meta" | "super" | "win" => modifiers.platform = true,
            other => return Err(format!("unknown modifier `{other}` in `{spec}`")),
        }
    }
    let raw = key[0];
    let name = match raw.to_ascii_lowercase().as_str() {
        // DOM `KeyboardEvent.key` to gpui names; the inverse of `render::dom_key`.
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        "pageup" => "pageup",
        "pagedown" => "pagedown",
        // gpui calls VK_APPS "menu"; the DOM calls it "ContextMenu".
        "contextmenu" => "menu",
        " " => "space",
        lower => lower,
    }
    .to_string();
    // A printable single character needs `key_char`, or gpui delivers the binding but not the text.
    let key_char = (raw.chars().count() == 1 && !modifiers.control && !modifiers.platform)
        .then(|| raw.to_string())
        .or_else(|| (name == "space").then(|| " ".to_string()));
    Ok(gpui::Keystroke {
        modifiers,
        key: name,
        key_char,
    })
}

/// Unlike `scroll` (which drives a `ScrollHandle` directly). Deltas are the DOM's: `dy > 0` scrolls down.
fn cmd_wheel(
    connection: std::sync::Weak<()>,
    selector: Option<&str>,
    index: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    dx: Option<f64>,
    dy: Option<f64>,
    lines: bool,
    modifiers: gpui::Modifiers,
) -> String {
    let (point, node) = match (selector, x, y) {
        (Some(sel), _, _) => match resolve_one(sel, index) {
            Err(e) => return err(e),
            Ok(id) => match sk_tree::devtools::node_info(id).and_then(|n| n.bounds) {
                Some((bx, by, bw, bh)) => ((bx + bw / 2.0, by + bh / 2.0), Some(id)),
                None => {
                    return err(format!(
                        "`{sel}` is not painted, so it has no centre to aim at"
                    ))
                }
            },
        },
        (None, Some(x), Some(y)) => ((x as f32, y as f32), None),
        _ => {
            return err("wheel needs either a `selector` or both `x` and `y` (window coordinates)")
        }
    };
    let (dx, dy) = (dx.unwrap_or(0.0) as f32, dy.unwrap_or(0.0) as f32);
    if dx == 0.0 && dy == 0.0 {
        return err("wheel needs a `dx` or a `dy` (DOM signs: dy > 0 scrolls down)");
    }
    let position = gpui::Point::new(gpui::px(point.0), gpui::px(point.1));
    let wheel = |window: &mut Window, app: &mut App| {
        if cfg!(windows) {
            window.vn_pointer_control().drive(connection);
        }
        window.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers,
            }),
            app,
        );
        window.dispatch_event(
            gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                position,
                // Negated: gpui's sign is the platform's, the DOM's is the opposite.
                delta: if lines {
                    gpui::ScrollDelta::Lines(gpui::Point::new(-dx, -dy))
                } else {
                    gpui::ScrollDelta::Pixels(gpui::Point::new(gpui::px(-dx), gpui::px(-dy)))
                },
                modifiers,
                touch_phase: gpui::TouchPhase::Moved,
                // A wheel as `gpui_platform_windows` reports one, not a touch pan (which goes through the gesture recognizer).
                source: gpui::ScrollSource::Pointer,
                direction_inverted_from_device: None,
            }),
            app,
        );
        if sk_tree::flush_changes() {
            window.refresh();
        }
        true
    };
    let done = match node {
        Some(id) => with_node_window(id, wheel),
        None => with_target(wheel),
    };
    match done {
        None => err("no such window"),
        Some(_) => ok(wire::Wheel {
            x: point.0,
            y: point.1,
            dx,
            dy,
        }),
    }
}

fn cmd_pinch(
    selector: Option<&str>,
    index: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    kind: &str,
    scale: Option<f64>,
    modifiers: gpui::Modifiers,
) -> String {
    use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};
    let phases: &[_] = match kind {
        "gesture" => &[Started, Moved, Ended],
        "start" => &[Started],
        "change" => &[Moved],
        "end" => &[Ended],
        "cancel" => &[Cancelled],
        _ => return err("pinch kind must be gesture, start, change, end or cancel"),
    };
    let scale = match scale {
        Some(scale) if scale > 0.0 && (scale as f32).is_finite() && (scale as f32 - 1.0) > -1.0 => {
            scale as f32
        }
        None if !phases.contains(&Moved) => 1.0,
        _ => return err("pinch needs a finite positive scale for each change"),
    };
    let (node, (x, y)) = match aim(selector, index, x, y, "pinch") {
        Ok(point) => point,
        Err(e) => return err(e),
    };
    let position = gpui::point(gpui::px(x), gpui::px(y));
    match in_window(node, |window, app| {
        let mut prevented = false;
        for &phase in phases {
            let event = gpui::PinchEvent {
                position,
                modifiers,
                phase,
                delta: if phases.len() == 1 || phase == Moved {
                    scale - 1.0
                } else {
                    0.0
                },
            };
            prevented |= window
                .dispatch_event(gpui::PlatformInput::Pinch(event), app)
                .default_prevented;
        }
        prevented
    }) {
        Some(prevented) => ok(wire::Pinch {
            x,
            y,
            default_prevented: prevented,
        }),
        None => err("pinch needs a live target window"),
    }
}

fn cmd_windows(native: bool) -> String {
    let main = crate::main_window_id();
    let popouts = crate::popout::list();
    let mut out = Vec::new();
    for id in window_ids() {
        let root = window_root(id);
        let title = if Some(id) == main {
            crate::window::config().title
        } else {
            popouts
                .iter()
                .find(|(w, _, _)| *w == id)
                .map_or_else(String::new, |(_, _, t)| t.clone())
        };
        let facts = with_window_id(id, |window, _| {
            let size = window.viewport_size();
            (
                f32::from(size.width),
                f32::from(size.height),
                window.is_window_active(),
                window.is_window_hovered(),
                window.scale_factor(),
                window.bounds(),
            )
        });
        let (w, h, active, hovered, scale, bounds) =
            facts.unwrap_or((0.0, 0.0, false, false, 1.0, gpui::Bounds::default()));
        let popup = sk_tree::popup_windows().into_iter().find(|p| p.0 == id);
        let kind = match (Some(id) == main, popup) {
            (true, _) => "main",
            (false, Some(_)) => "popup",
            (false, None) => "popout",
        };
        let mut entry = wire::Window {
            id,
            kind: kind.into(),
            title,
            root,
            viewport: wire::Viewport { w, h },
            scale,
            focused: active,
            hovered,
            screen: wire::Bounds {
                x: bounds.origin.x.into(),
                y: bounds.origin.y.into(),
                w: bounds.size.width.into(),
                h: bounds.size.height.into(),
            },
            native: None,
            appearance: None,
            owner: popup.map(|p| p.1),
            margin: popup.map(|p| p.2),
        };
        if native {
            entry.native = with_window_id(id, |w, _| w.platform_debug_state());
            #[cfg(target_os = "macos")]
            if let Some(a) = crate::window::appearance::debug(crate::popout_mac::view_of(
                crate::window::native_window(Some(id)),
            )) {
                entry.appearance = Some(wire::Appearance {
                    window: a.window,
                    effective: a.effective,
                    app: a.app,
                });
            }
        }
        out.push(entry);
    }
    ok(wire::Windows {
        windows: out,
        pid: std::process::id(),
        inspectors: crate::inspector::children()
            .into_iter()
            .map(|(window, pid)| wire::Inspector { window, pid })
            .collect(),
    })
}

/// Brings this window to the front; the only command that deliberately takes focus.
fn cmd_raise() -> String {
    // A test host stays behind the person's windows (src/quiet.rs).
    if crate::quiet::never_focus() {
        return ok(wire::Raise {
            raised: false,
            why: Some("SK_WINDOW_FOCUS=never".into()),
        });
    }
    let done = with_target(|window, _| {
        window.activate_window();
        true
    });
    match done {
        Some(_) => ok(wire::Raise {
            raised: true,
            why: None,
        }),
        None => err("no such window"),
    }
}

fn cmd_trace(op: Option<&str>, frames: bool, label: Option<&str>, cap: Option<f64>) -> String {
    let result = match op.unwrap_or("peek") {
        "start" => trace::start(cap.map(|c| c.max(0.0) as usize)),
        "stop" => trace::report(true, frames),
        "peek" => trace::report(false, frames),
        "mark" => {
            trace::mark(label.unwrap_or(""));
            Ok(proto::trace::Trace::Marked { marked: true })
        }
        other => Err(format!(
            "trace: unknown op `{other}` — start, stop, peek or mark"
        )),
    };
    match result {
        Ok(data) => ok(data),
        Err(e) => err(e),
    }
}

/// The samples a `perf` reply carries: the tail of the ring, since the push channel sends this
/// four times a second.
const PERF_SAMPLES: usize = 240;

fn perf_data() -> wire::Perf {
    let snap = crate::perf::snapshot();
    let (avg, p50, p95, max, fps) = snap.stats();
    let (work_p50, work_p95, work_max) = snap.work_stats();
    let round2 = |v: f32| f64::from((v * 100.0).round() / 100.0);
    let skip = snap.samples.len().saturating_sub(PERF_SAMPLES);
    let share = |flag: u8| (snap.share(flag) * 1000.0).round() / 1000.0;
    let (builds, presents) = sk_tree::devtools::frame_counts();
    let (container_relayouts, containers_moved) = sk_tree::devtools::container_query_counts();
    wire::Perf {
        frames: snap.frames,
        process_replies: snap.process.count,
        process_reply_frames: snap.process.frames,
        max_process_reply_frames: snap.process.max_frames,
        uptime_ms: snap.uptime_ms.round(),
        boot_ms: snap
            .boot_to_first_frame_ms
            .map(|ms| (ms * 10.).round() / 10.),
        boot_js: crate::perf::boot_js()
            .into_iter()
            .map(|(label, scripts, ms)| wire::BootScript {
                label: label.into(),
                scripts,
                ms: round2(ms),
            })
            .collect(),
        avg_ms: round2(avg),
        p50_ms: round2(p50),
        p95_ms: round2(p95),
        max_ms: round2(max),
        fps: (fps * 10.).round() / 10.,
        budget_ms: crate::window::frame_budget_ms().map(|ms| (f64::from(ms) * 100.).round() / 100.),
        samples: snap.samples[skip..].iter().copied().map(round2).collect(),
        work: snap.work[skip..].iter().copied().map(round2).collect(),
        flags: snap.flags[skip..].to_vec(),
        work_p50_ms: round2(work_p50),
        work_p95_ms: round2(work_p95),
        work_max_ms: round2(work_max),
        paced_share: share(crate::perf::FLAG_PACED),
        drew_share: share(crate::perf::FLAG_DREW),
        throttled_share: share(crate::perf::FLAG_THROTTLED),
        idle: crate::idle::status(),
        nodes: sk_tree::devtools::node_count(),
        builds,
        presents,
        container_relayouts,
        containers_moved,
        scroll_chain: sk_tree::devtools::scroll_chain_count(),
        windows: window_ids().len(),
        phases: sk_tree::perf::env_enabled(),
        inspector_ms: crate::inspector::timing(),
    }
}

pub(crate) fn perf_json() -> String {
    #[derive(serde::Serialize)]
    struct Push {
        t: &'static str,
        #[serde(flatten)]
        data: wire::Perf,
    }
    proto::to_wire(&Push {
        t: "perf",
        data: perf_data(),
    })
}

/// Goes through the app's own JS (`eval`), not `sk-storage`, so pending writes are included.
fn cmd_storage(
    area: Option<&str>,
    op: Option<&str>,
    key: Option<&str>,
    value: Option<&str>,
) -> String {
    let area = area.unwrap_or("local");
    let global = match area {
        "local" | "localStorage" => "localStorage",
        "session" | "sessionStorage" => "sessionStorage",
        other => {
            return err(format!(
                "unknown storage area {other:?} — use \"local\" or \"session\""
            ))
        }
    };
    let action = match op.unwrap_or("list") {
        "list" => String::from(
            "const entries = [];
             for (let i = 0; i < a.length; i++) {
                 const k = a.key(i);
                 entries.push({key: show(k), value: show(a.getItem(k))});
             }
             return {area, length: a.length, entries};",
        ),
        "set" => {
            let Some(k) = key else {
                return err("storage set needs a `key`");
            };
            let k = json::quote(k);
            let v = json::quote(value.unwrap_or(""));
            format!(
                "const k = read({k}); a.setItem(k, read({v}));
                     return {{area, key: show(k), value: show(a.getItem(k))}};"
            )
        }
        "remove" => {
            let Some(k) = key else {
                return err("storage remove needs a `key`");
            };
            let k = json::quote(k);
            format!(
                "const k = read({k}); a.removeItem(k);
                     return {{area, key: show(k), removed: true}};"
            )
        }
        "clear" => String::from("a.clear(); return {area, cleared: true, length: a.length};"),
        other => {
            return err(format!(
                "unknown storage op {other:?} — use \"list\", \"set\", \"remove\" or \"clear\""
            ))
        }
    };
    // Escape before eval's JSON result crosses the UTF-8 boundary. Double literal
    // backslashes only where they could be mistaken for a surrogate escape.
    let js = format!(
        r#"(function(a, area) {{
        if (!a) return null;
        function show(s) {{
            return s.replace(/(?<!\\)(\\*)([\ud800-\udfff]|u[dD][89a-fA-F][0-9a-fA-F]{{2}})/gu,
                (_, slashes, c) => slashes.repeat(2) + (c.length === 1 ? "\\u" + c.charCodeAt(0).toString(16) : c));
        }}
        function read(s) {{
            return s.replace(/(?<!\\)(\\+)u([dD][89a-fA-F][0-9a-fA-F]{{2}})/g,
                (_, slashes, hex) => "\\".repeat(slashes.length >> 1) +
                    (slashes.length % 2 ? String.fromCharCode(parseInt(hex, 16)) : "u" + hex));
        }}
        {action}
    }})(globalThis.{global}, {})"#,
        json::quote(area)
    );
    match evaluate(&js) {
        Err(e) => err(e),
        Ok(wire::Eval::Result { value, .. }) if !value.is_null() => {
            ok(serde_json::from_value::<wire::Storage>(value)
                .expect("storage result or arbitrary JSON"))
        }
        _ => err(format!(
            "this host has no `{global}` — it was built without the `storages` feature"
        )),
    }
}

/// Scripted answers for waiting dialogs; only under `SK_DIALOGS=scripted` (the devtools never
/// answer a real dialog). `list` (default); `answer` with `paths` (a JSON array, or one string
/// split by `|`); `choose` a question's `button` (label or index); `cancel`.
fn cmd_dialog(
    op: Option<&str>,
    id: Option<f64>,
    paths: Option<&request::Paths>,
    button: Option<String>,
) -> String {
    use sk_desktop::dialog::{scripted, scripted_mode};
    if !scripted_mode() {
        return err(
            "dialog needs the app started with SK_DIALOGS=scripted — without it every dialog is a \
             real one, which is the user's to answer",
        );
    }
    fn embed(v: serde_json::Value) -> wire::Dialog {
        serde_json::from_value(v).expect("scripted dialog response")
    }
    let id: Option<u64> = id.filter(|n| n.is_finite() && *n > 0.0).map(|n| n as u64);
    match op.unwrap_or("list") {
        "list" => ok(embed(scripted::list())),
        "answer" => {
            let Some(id) = id else {
                return err("dialog answer needs the dialog's `id` (see `dialog list`)");
            };
            let list: Vec<std::path::PathBuf> = match paths {
                Some(request::Paths::List(items)) => items.iter().map(Into::into).collect(),
                Some(request::Paths::Text(s)) => s.split('|').map(str::trim).filter(|p| !p.is_empty()).map(Into::into).collect(),
                _ => return err("dialog answer needs `paths`: an array of absolute paths, or one string split by `|`"),
            };
            match scripted::answer(id, list) {
                Ok(v) => ok(embed(v)),
                Err(e) => err(e),
            }
        }
        "choose" => {
            let Some(id) = id else {
                return err("dialog choose needs the dialog's `id` (see `dialog list`)");
            };
            let Some(button) = button else {
                return err("dialog choose needs a `button`: its label or its index");
            };
            match scripted::choose(id, &button) {
                Ok(v) => ok(embed(v)),
                Err(e) => err(e),
            }
        }
        "cancel" => {
            let Some(id) = id else {
                return err("dialog cancel needs the dialog's `id` (see `dialog list`)");
            };
            match scripted::cancel(id) {
                Ok(v) => ok(embed(v)),
                Err(e) => err(e),
            }
        }
        other => err(format!(
            "unknown dialog op {other:?} — use \"list\", \"answer\", \"choose\" or \"cancel\""
        )),
    }
}

/// `list` (default) gives each capability's `state` and the stored `decisions`; `reset` forgets
/// the answer for `name`, or all, so the next request asks again. Works on any host, unlike `dialog`.
fn permission_states() -> wire::Permissions {
    serde_json::from_str(&sk_permissions::describe_json()).expect("permissions response")
}

fn cmd_permissions(op: Option<&str>, name: Option<&str>) -> String {
    match op.unwrap_or("list") {
        "reset" => match sk_permissions::reset(name) {
            Ok(names) => ok(wire::Reset {
                reset: names.into_iter().map(Into::into).collect(),
                now: permission_states(),
            }),
            Err(e) => err(e),
        },
        other => err(format!(
            "unknown permissions op {other:?} — use \"list\" or \"reset\""
        )),
    }
}

fn cmd_net(since: Option<f64>) -> String {
    let since = since.unwrap_or(0.0).max(0.0) as u64;
    let (entries, next, dropped) = net::since(since);
    ok(proto::network::Net {
        entries: entries.into_iter().map(|t| net::entry(&t)).collect(),
        next,
        dropped,
        pool: net::pool_json(),
    })
}

/// Everything behind one Network row (headers, bodies, cookies, timing, socket counts). Asked
/// per row so bodies never ride the feed.
fn cmd_net_detail(seq: f64) -> String {
    if !seq.is_finite() || seq < 1.0 {
        return err(format!("net_detail: {seq} is not a row's seq"));
    }
    match net::detail(seq as u64) {
        Ok(data) => ok(data),
        Err(e) => err(e),
    }
}

fn cmd_screenshot(path: Option<&str>, backend: Option<&str>) -> String {
    if let Some(id) = TARGET_WINDOW.with(|c| c.get()) {
        if !window_ids().contains(&id) {
            return err(format!(
                "no window {id} in this process — `windows` lists the ids"
            ));
        }
    }
    let target = match path {
        Some(p) if !p.is_empty() => std::path::PathBuf::from(p),
        _ => screenshot::next_default_path(),
    };
    let backend = match backend {
        None => screenshot::Backend::default(),
        Some(name) => match screenshot::Backend::parse(name) {
            Some(b) => b,
            None => {
                return err(format!(
                    "unknown backend {name:?} — use \"auto\", \"render_to_image\" or \
                     \"print_window\""
                ));
            }
        },
    };
    match screenshot::capture(&target, backend) {
        Err(e) => err(e),
        Ok(shot) => ok(wire::Screenshot {
            path: shot.path.to_string_lossy().to_string(),
            width: shot.width,
            height: shot.height,
            hwnd: format!("{:#x}", shot.hwnd),
            backend: shot.backend.into(),
            client_x: shot.client_origin.0,
            client_y: shot.client_origin.1,
            scale: shot.scale,
            fallback: shot
                .fallback
                .map(|why| format!("render_to_image unavailable ({why}) — used PrintWindow")),
            has_alpha: shot.has_alpha,
            note: shot.has_alpha.then(|| {
                "the capture has transparent pixels: this window uses a mica/acrylic \
                         backdrop, which DWM composites UNDER the app and render_to_image \
                         therefore cannot see — pass backend=\"print_window\" for the composed \
                         image"
                    .into()
            }),
            iconic: shot.iconic,
            warning: shot.iconic.then(|| {
                if shot.backend == "render_to_image" {
                    "the window is minimized — gpui keeps the render target, so this is a \
                         re-render of the last scene the app painted before it was minimized"
                } else {
                    "the window is minimized — PrintWindow can only return whatever the \
                         compositor last held, which may be stale or blank"
                }
                .into()
            }),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::http_request_line;

    #[test]
    fn invalid_arguments_keep_the_command_errors() {
        let (tx, _) = std::sync::mpsc::channel();
        for (src, message) in [
            (r#"{}"#, "no `cmd` in the request"),
            (r#"{"cmd":"other"}"#, "unknown command `other`"),
            (
                r#"{"cmd":"query","selector":1}"#,
                "query needs a `selector`",
            ),
            (
                r#"{"cmd":"net-detail"}"#,
                "net_detail needs a `seq` — a row's `seq` from `net`",
            ),
            (
                r#"{"cmd":"storage","op":"set"}"#,
                "storage set needs a `key`",
            ),
        ] {
            let text = match super::parse_request(&crate::json::parse(src).unwrap()) {
                Ok(req) => match super::run(req, &tx, 0, std::sync::Weak::new()) {
                    super::Outcome::Done(s) => s,
                    _ => panic!("unexpected deferred response"),
                },
                Err(e) => super::err(e),
            };
            assert_eq!(text, format!(r#"{{"ok":false,"error":"{message}"}}"#));
        }
    }

    #[test]
    fn storage_length_survives_the_eval_json_reader() {
        let src = r#"{"area":"local","length":1,"entries":[{"key":"a","value":"b"}]}"#;
        let v = crate::json::parse(src).unwrap();
        let data: super::wire::Storage = serde_json::from_value((&v).into()).unwrap();
        assert!(matches!(data, super::wire::Storage::List { length: 1, .. }));
        assert_eq!(super::proto::to_wire(&data), src);
    }

    #[test]
    fn mouse_release_does_not_insert_an_unpressed_move_into_a_captured_drag() {
        use gpui::{MouseButton, PlatformInput};
        let at = gpui::point(gpui::px(120.0), gpui::px(-10.0));
        let extras = super::MouseExtras {
            held: false,
            clicks: 2,
            shift: false,
        };
        let events = super::mouse_inputs("up", MouseButton::Left, at, Default::default(), &extras);
        assert_eq!(events.len(), 2);
        let PlatformInput::MouseMove(before_up) = &events[0] else {
            panic!("move must precede release")
        };
        assert_eq!(before_up.pressed_button, Some(MouseButton::Left));
        assert_eq!(
            before_up.position, at,
            "outside-window coordinates are preserved"
        );
        let PlatformInput::MouseUp(up) = &events[1] else {
            panic!("the button must release next")
        };
        assert_eq!(up.button, MouseButton::Left);
        assert_eq!(up.click_count, 2);
        let events =
            super::mouse_inputs("move", MouseButton::Left, at, Default::default(), &extras);
        let PlatformInput::MouseMove(hover) = &events[0] else {
            unreachable!()
        };
        assert_eq!(
            hover.pressed_button, None,
            "an ordinary hover still reports no held button"
        );
        let held = super::MouseExtras {
            held: true,
            ..extras
        };
        let events = super::mouse_inputs("move", MouseButton::Left, at, Default::default(), &held);
        let PlatformInput::MouseMove(drag) = &events[0] else {
            unreachable!()
        };
        assert_eq!(drag.pressed_button, Some(MouseButton::Left));
    }

    #[test]
    fn target_discovery_does_not_block_or_duplicate_a_running_scan() {
        let discovery = super::TargetDiscovery::default();
        let owner = std::thread::current().id();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        assert!(discovery
            .poll(move || {
                assert_ne!(std::thread::current().id(), owner);
                started_tx.send(()).unwrap();
                release_rx
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
                "snapshot".into()
            })
            .unwrap()
            .is_none());
        started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(discovery
            .poll(|| panic!("a running scan must be shared"))
            .unwrap()
            .is_none());
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Some(result) = discovery
                .poll(|| panic!("consume the finished scan first"))
                .unwrap()
            {
                assert_eq!(result, "snapshot");
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn http_and_json_framings_are_told_apart_by_the_first_line() {
        assert_eq!(
            http_request_line("POST / HTTP/1.1\r\n"),
            Some(("POST".into(), "/".into()))
        );
        assert_eq!(
            http_request_line("OPTIONS /any/path HTTP/1.0\r\n"),
            Some(("OPTIONS".into(), "/any/path".into()))
        );
        assert_eq!(
            http_request_line("{\"token\":\"x\",\"cmd\":\"ping\"}"),
            None
        );
        assert_eq!(
            http_request_line("{\"cmd\":\"eval\",\"js\":\"'GET / HTTP/1.1'\"}"),
            None
        );
        assert_eq!(http_request_line(""), None);
        assert_eq!(http_request_line("POST /"), None);
        assert_eq!(http_request_line("post / HTTP/1.1"), None);
        assert_eq!(http_request_line("HTTP/1.1"), None);
    }
}
