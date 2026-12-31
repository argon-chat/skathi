//! Skathi as a library: another program runs the whole engine on a thread of its own and gives
//! the app native modules (`import { … } from "native:<name>"`): typed functions, tasks and
//! events. On macOS, AppKit owns the process main thread: use `Builder::run_on_main_thread` with
//! an application cleanup callback instead.
//!
//! **One per process, once.** The JS realm cannot be torn down and gpui is one `Application`, so
//! [`Builder::spawn`] works once; after the app closes its thread sleeps for the rest of the process.
//!
//! **A module function runs on the Skathi thread**, inside the JS call, so one that blocks
//! freezes the UI: slow work is a [`Module::task`], which runs on a worker and returns a promise.
//!
//! The exe keeps the host command-line flags, `singleInstance`, protocol handling and ending the
//! process. Use [`Builder::inspector_exe`] to specify the inspector launcher.
//!
//! **`skathi:gpu` shader sets run their precompiled blobs** only on a wgpu device with
//! `Features::PASSTHROUGH_SHADERS`, which Skathi requests where the adapter has it, and from their
//! WGSL elsewhere. `SK_GPU_PASSTHROUGH=0` in the environment runs them from WGSL everywhere.
//!
//! **A Vulkan WebGPU device keeps a pipeline cache** in `cache/shaders/pipelines` of the data
//! folder ([`Builder::data_dir`]), one file per GPU. `SK_GPU_PIPELINE_CACHE=0` keeps none.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use sk_runtime::redjs::api::Value;
use sk_runtime::{host_fn, JsRuntime};

pub mod bytes;
#[cfg_attr(not(sk_debugger), allow(dead_code))]
pub(crate) mod debugger;
pub(crate) mod elements;
mod host_context;
mod host_file;
mod marshal;
mod module;
#[cfg(not(feature = "mini"))]
pub(crate) use module::{call_from_isolate, forget_isolate, isolate_exports};
mod native_buffer;
mod partition;
#[cfg(feature = "types")]
mod types;
#[cfg(all(windows, feature = "webgpu"))]
mod wgpu_surface;
pub use crate::gpu_setup::{gpu_capture, gpu_debug_layer, GpuCaptureTool, GpuDebug, GpuToolError};
pub use crate::permissions::{HidRule, ProcessArg, ProcessArgs, SerialUsb, UsbClass, UsbRule};
pub use bytes::Bytes;
use elements::Element;
pub use host_context::{HostContext, HostCookie, IsolateCookies, SameSite};
pub use host_file::HostFile;
pub(crate) use module::pool_run;
pub use module::{Caller, Declared, Function, IntoModule, Job, Module, Task, Typed};
pub use native_buffer::NativeBuffer;
#[cfg(not(feature = "mini"))]
pub(crate) use partition::PartitionClaim;
pub use partition::{
    isolate_partition, isolate_partitions, IsolateLocal, IsolatePartition, PartitionKind,
    PartitionUsage,
};
#[cfg(all(feature = "storages", not(feature = "mini")))]
pub(crate) use partition::{Disk, Folders, Quotas, RemoteStorage, StorageOp, StorageReply};
pub use serde;
pub use serde_json;
pub use sk_runtime::redjs::webapi::crypto;
pub use sk_runtime::redjs::webapi::http::tls::{
    add_certificate_pin, certificate_pins, remove_certificate_pin,
};
pub use sk_runtime::runtime::set_crypto_registry;
#[cfg(all(windows, feature = "webgpu"))]
pub use wgpu_surface::{
    LimitShortfall, WgpuContext, WgpuRequestError, WgpuRequirements, WgpuShortfall, WgpuTarget,
};

/// Install a complete platform `.skrs` before calling `spawn`, `spawn_in_process` or `run_on_main_thread`.
/// The host selects shaders at startup. A static slice such as `include_bytes!(...).as_slice()` is used in place.
pub fn set_render_shaders(bytes: impl Into<Cow<'static, [u8]>>) -> Result<(), String> {
    gpui::RenderShaderSet::for_host(bytes)
        .and_then(gpui::set_render_shaders)
        .map_err(|error| format!("{error:#}"))
}

/// Publishes a validated set for each window to try on its next frame.
/// A window keeps drawing with its current shaders if the device rejects the replacement.
pub fn reload_render_shaders(bytes: impl Into<Cow<'static, [u8]>>) -> Result<(), String> {
    gpui::RenderShaderSet::for_host(bytes)
        .and_then(gpui::reload_render_shaders)
        .map_err(|error| format!("{error:#}"))
}

/// What `#[skathi::module]` and `#[skathi::data]` expand to; not an API.
#[doc(hidden)]
pub mod __private {
    pub use super::module::private::*;
}

pub use gpui::gpu_adapter::{ActiveGpuAdapter, GpuAdapter, GpuAdapterKind, GpuPreference};
/// What [`InputEvent`] is made of.
pub use gpui::{Modifiers, Point, SharedString};
/// [`SurfaceInfo::dynamic_range_limit`]'s type.
pub use sk_css::DynamicRangeLimit;
pub use sk_tree::element;
pub use sk_tree::layer::{Composition, Layer, LayerFrame, LayerHost, Placement as LayerPlacement};
pub use sk_tree::surface::{
    monotonic_ns, surface, D3D11Device, D3D12Device, D3D12Fence, FocusScope, FrameDropReason,
    FrameEvent, FramePrecision, FramePresent, FrameWatch, InputEvent, InputWatch, KeyCode,
    MetalDevice, MetalEvent, SharedTexture, SurfaceDisplay, SurfaceError, SurfaceEvent,
    SurfaceFormat, SurfaceHandle, SurfaceInfo, SurfaceInput, SurfaceStats, SurfaceWatch, WheelUnit,
};
pub use sk_tree::window_frames::{
    EstimateReason, PresentTiming, WindowFrameEvent, WindowFrameWatch,
};
#[cfg(feature = "types")]
pub use specta::{self, Type};

/// The GPUs of this machine and its software renderers, in the order Windows lists them for this
/// program. It may be called before [`Builder::spawn`] and makes no device. Empty on macOS and Linux.
pub fn gpu_adapters() -> Vec<GpuAdapter> {
    #[cfg(windows)]
    {
        gpui_platform_windows::gpu_adapters().unwrap_or_else(|error| {
            log::warn!("[gpu] the adapters could not be listed: {error:#}");
            Vec::new()
        })
    }
    #[cfg(not(windows))]
    Vec::new()
}

/// The adapter the renderer draws with now, and why it is not the one asked for, if it is not.
/// `None` until the main window exists ([`Builder::setup`] is late enough), while a lost device is
/// replaced, and on macOS and Linux.
pub fn active_gpu_adapter() -> Option<ActiveGpuAdapter> {
    #[cfg(windows)]
    return gpui_platform_windows::active_gpu_adapter();
    #[cfg(not(windows))]
    None
}

type Setup = Box<dyn FnOnce(&HostContext) -> Result<(), String> + Send + 'static>;
type PrepareDataDir = Box<dyn FnOnce(&Path) -> Result<(), String> + Send + 'static>;

#[derive(Default)]
struct SetupHook(Mutex<Option<Setup>>);

impl SetupHook {
    fn discard(&self) {
        let unused = self.0.lock().unwrap_or_else(|p| p.into_inner()).take();
        drop(unused);
    }

    fn run(&self, context: &HostContext) -> Result<(), String> {
        let setup = self
            .0
            .lock()
            .map_err(|_| "host setup lock was poisoned".to_string())?
            .take();
        let Some(setup) = setup else { return Ok(()) };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| setup(context)))
            .unwrap_or_else(|_| Err("host setup panicked".into()))
    }
}

/// The exe's own stack size (`/STACK` in build.rs), which JSC's recursion limit is sized for.
#[cfg(not(target_os = "macos"))]
const STACK: usize = 8 * 1024 * 1024;

const DRAIN_CAP: usize = 16;

#[cfg(feature = "c_api")]
#[doc(hidden)]
pub use crate::payload::{host_info_json, FEATURES};

#[cfg(feature = "c_api")]
#[doc(hidden)]
pub fn with_host_context<R>(callback: impl FnOnce(&HostContext<'_>) -> R) -> R {
    sk_runtime::JsRuntime::with(|runtime| callback(&HostContext::installed(Some(runtime))))
}

pub(crate) const HOST_TYPES_FLAG: &str = "--sk-host-types";

#[cfg(feature = "types")]
fn host_types(modules: &[Module], elements: &[Element]) -> Result<String, String> {
    types::declarations(modules, elements)
}

#[cfg(not(feature = "types"))]
fn host_types(modules: &[Module], elements: &[Element]) -> Result<String, String> {
    if modules.is_empty() && elements.is_empty() {
        return Ok(String::new());
    }
    Err("this program was built without skathi's types feature: turn it on to type its native modules and elements".into())
}

/// A host function: called with the [`Call`] on the Skathi thread.
pub type Handler = Arc<dyn Fn(Call) + Send + Sync + 'static>;

#[cfg(all(feature = "c_api", not(feature = "mini")))]
type PageLoader = std::rc::Rc<dyn sk_runtime::redjs::module_loader::ModuleLoader>;

#[cfg(all(feature = "c_api", not(feature = "mini")))]
type Loader = fn() -> PageLoader;

#[cfg(all(feature = "c_api", not(feature = "mini")))]
pub(crate) fn page_loader() -> Option<PageLoader> {
    CONFIG.get()?.page_loader.map(|create| create())
}

struct Config {
    data_dir: Option<PathBuf>,
    #[cfg(windows)]
    #[cfg_attr(not(feature = "notifications"), allow(dead_code))]
    profile_overridden: bool,
    #[cfg(feature = "storages")]
    storage_encrypted: Option<bool>,
    visible: bool,
    desktop_launch: bool,
    setup: SetupHook,
    #[cfg(all(feature = "c_api", not(feature = "mini")))]
    page_loader: Option<Loader>,
    functions: HashMap<String, Handler>,
    modules: Vec<Module>,
    executor: Option<module::Executor>,
    activate: bool,
    #[cfg_attr(not(sk_devtools), allow(dead_code))]
    inspector_exe: Option<PathBuf>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    app_menu: bool,
    desktop_id: Option<String>,
    ffi: Vec<(String, String)>,
    ffi_address: bool,
    process: Vec<crate::permissions::ProcessEntry>,
    fs_read: Vec<String>,
    fs_write: Vec<String>,
    serial: Vec<crate::permissions::SerialRule>,
    hid: Vec<HidRule>,
    usb: Vec<UsbRule>,
    network: Vec<NetworkRule>,
    media: Vec<String>,
    backdrop: Option<String>,
    text_rendering: Option<TextRendering>,
    gpu_preference: Option<GpuPreference>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    open_urls: Option<OpenUrls>,
    debugger: Option<debugger::Hooks>,
}

static CONFIG: OnceLock<Config> = OnceLock::new();
static EDITION: OnceLock<String> = OnceLock::new();
static STD_MODULES: OnceLock<Vec<String>> = OnceLock::new();
/// The modules of a host exe started by [`Builder::run_host_exe`].
static EXE_MODULES: OnceLock<(Vec<Module>, Option<module::Executor>)> = OnceLock::new();

/// The names `runtime.edition` is typed with in `skathi:runtime`.
const EDITIONS: &[&str] = &["desktop", "iot", "mobile"];

/// The edition this host reports: `"desktop"` unless the embedder named another.
pub(crate) fn edition() -> &'static str {
    EDITION.get().map_or("desktop", String::as_str)
}

/// The `skathi:*` modules the embedder registered, by name.
pub(crate) fn std_modules() -> &'static [String] {
    STD_MODULES.get().map_or(&[], Vec::as_slice)
}
static STARTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn active() -> bool {
    CONFIG.get().is_some()
}

/// `spawn` already prepared the desktop launch policy.
pub(crate) fn desktop_launch_prepared() -> bool {
    CONFIG.get().is_some_and(|config| config.desktop_launch)
}

/// Always, unless embedded with [`Builder::activate`]`(false)`.
pub(crate) fn activates() -> bool {
    CONFIG
        .get()
        .is_none_or(|c| requests_activation(c.activate, c.visible))
}

/// The standard macOS menu bar, unless embedded with [`Builder::app_menu`]`(false)`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn app_menu() -> bool {
    CONFIG.get().is_none_or(|c| c.app_menu)
}

pub(crate) fn visible() -> bool {
    CONFIG.get().is_none_or(|c| c.visible)
}

/// The main window's backdrop when the embedder fixed it with [`Builder::backdrop`].
pub(crate) fn pinned_backdrop() -> Option<&'static str> {
    CONFIG.get()?.backdrop.as_deref()
}

/// The text rendering mode when the embedder fixed it with [`Builder::text_rendering`].
pub(crate) fn pinned_text_rendering() -> Option<gpui::TextRendering> {
    Some(match CONFIG.get()?.text_rendering? {
        TextRendering::SkathiMode => gpui::TextRendering::SkathiMode,
        TextRendering::Optimized => gpui::TextRendering::Optimized,
    })
}

/// The adapter preference when the embedder set one with [`Builder::gpu_preference`].
pub(crate) fn pinned_gpu_preference() -> Option<GpuPreference> {
    CONFIG.get()?.gpu_preference
}

/// Seals a dormant profile's localStorage with the OS provider, no plaintext fallback.
pub fn encrypt_local_storage_at(directory: &Path) -> Result<bool, String> {
    #[cfg(feature = "storages")]
    {
        sk_storage::encrypt_local_storage_at(directory)
    }
    #[cfg(not(feature = "storages"))]
    {
        let _ = directory;
        Err("enable the storages feature to encrypt localStorage".into())
    }
}

#[cfg(feature = "storages")]
pub(crate) fn storage_encrypted() -> Option<bool> {
    CONFIG.get()?.storage_encrypted
}

static STANDALONE_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn data_dir() -> Option<&'static Path> {
    match CONFIG.get() {
        Some(config) => config.data_dir.as_deref(),
        None => STANDALONE_DATA_DIR.get().map(PathBuf::as_path),
    }
}

/// `SK_DATA_DIR` for the host's own exe, which has no `Builder::data_dir`.
pub(crate) fn adopt_data_dir_override() -> Result<Option<&'static Path>, String> {
    let Some(directory) = resolve_data_dir(None, data_dir_override().map(PathBuf::into_os_string))
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    prepare_directory(Some(&directory), None).map_err(|e| e.to_string())?;
    Ok(Some(STANDALONE_DATA_DIR.get_or_init(|| directory)))
}

/// The environment's profile override, if this launch uses it.
pub fn data_dir_override() -> Option<PathBuf> {
    std::env::var_os("SK_DATA_DIR")
        .filter(|path| !path.is_empty() && !sk_desktop::args::process_toast_activation())
        .map(PathBuf::from)
}

#[cfg(windows)]
#[cfg_attr(not(feature = "notifications"), allow(dead_code))]
pub(crate) fn profile_overridden() -> bool {
    match CONFIG.get() {
        Some(config) => config.profile_overridden,
        None => STANDALONE_DATA_DIR.get().is_some(),
    }
}

fn resolve_data_dir(
    configured: Option<PathBuf>,
    override_dir: Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>, Error> {
    let directory = override_dir
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or(configured);
    if let Some(path) = &directory {
        if !path.is_absolute() {
            return Err(Error::DataDirectory(format!(
                "data directory must be absolute: {}",
                path.display()
            )));
        }
    }
    Ok(directory)
}

fn prepare_directory(
    directory: Option<&Path>,
    prepare: Option<PrepareDataDir>,
) -> Result<(), Error> {
    let Some(directory) = directory else {
        return if prepare.is_some() {
            Err(Error::DataDirectory(
                "prepare_data_dir requires a data directory".into(),
            ))
        } else {
            Ok(())
        };
    };
    if let Some(prepare) = prepare {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| prepare(directory)))
            .unwrap_or_else(|_| Err("data directory preparation panicked".into()))
            .map_err(Error::DataDirectory)?;
    }
    std::fs::create_dir_all(directory).map_err(|error| {
        Error::DataDirectory(format!("could not create {}: {error}", directory.display()))
    })
}

fn requests_activation(activate: bool, visible: bool) -> bool {
    activate && visible
}

#[cfg_attr(not(sk_devtools), allow(dead_code))]
pub(crate) fn inspector_exe() -> Option<PathBuf> {
    CONFIG.get()?.inspector_exe.clone()
}

pub(crate) fn permissions() -> crate::permissions::Permissions {
    let config = CONFIG.get();
    crate::permissions::Permissions {
        ffi: config.map(|c| c.ffi.clone()).unwrap_or_default(),
        ffi_address: config.is_some_and(|c| c.ffi_address),
        process: config.map(|c| c.process.clone()).unwrap_or_default(),
        fs_read: config.map(|c| c.fs_read.clone()).unwrap_or_default(),
        fs_write: config.map(|c| c.fs_write.clone()).unwrap_or_default(),
        serial: config.map(|c| c.serial.clone()).unwrap_or_default(),
        hid: config.map(|c| c.hid.clone()).unwrap_or_default(),
        usb: config.map(|c| c.usb.clone()).unwrap_or_default(),
        tcp: config
            .map(|c| {
                c.network
                    .iter()
                    .filter_map(|NetworkRule::Tcp(rule)| {
                        crate::permissions::AddressRule::parse(rule)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        media: config.map(|c| c.media.clone()).unwrap_or_default(),
        app_dir: std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(PathBuf::from))
            .unwrap_or_default(),
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn desktop_id() -> Option<String> {
    CONFIG.get()?.desktop_id.clone()
}

// A dev build has no payload loader; it only refuses one.
#[cfg_attr(not(feature = "prod"), allow(dead_code))]
enum PayloadSource {
    File(PathBuf),
    Bytes(Vec<u8>),
    Static(&'static [u8]),
}

#[cfg(any(feature = "prod", test))]
impl PayloadSource {
    /// The bytes, a label, and the folder of its asset packs (`None`: the executable's).
    fn load(self) -> Result<(crate::payload::PayloadBytes, String, Option<PathBuf>), Error> {
        use crate::payload::PayloadBytes;
        match self {
            Self::File(path) => {
                let file = crate::mapped_file::MappedFile::open(&path)
                    .map_err(|e| Error::Payload(format!("{}: {e}", path.display())))?;
                let dir = path.parent().map(Path::to_path_buf);
                Ok((PayloadBytes::File(file), path.display().to_string(), dir))
            }
            Self::Bytes(bytes) => Ok((PayloadBytes::Owned(bytes), "bytes".into(), None)),
            Self::Static(bytes) => Ok((PayloadBytes::Embedded(bytes), "static bytes".into(), None)),
        }
    }
}

/// Why [`Builder::spawn`] did not start Skathi.
#[derive(Debug)]
pub enum Error {
    /// It runs once per process.
    AlreadyStarted,
    /// A `--features prod` build with no payload given, stamped in, or in `SK_PAYLOAD`.
    NoPayload,
    /// A dev build boots the dev dist and has no payload loader.
    PayloadNeedsProd,
    /// The payload could not be read or parsed.
    Payload(String),
    /// Something read this process's arguments before `spawn`.
    ArgsAlreadyRead,
    /// Desktop launch policy forwarded this invocation or refused a duplicate: the embedding main
    /// should return this exit code (0 means forwarded).
    LaunchExit(i32),
    /// The configured profile directory could not be prepared.
    DataDirectory(String),
    /// [`Builder::override_instance_id`] was given a blank ID or one containing control characters.
    InstanceId,
    /// A native module is misdeclared (a bad or repeated name), or [`Builder::edition`] names no edition.
    Module(String),
    /// [`Builder::backdrop`] was given a name that is not a backdrop.
    Backdrop(String),
    Spawn(std::io::Error),
    /// AppKit needs the process main thread: use `run_on_main_thread`.
    MainThreadRequired,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::AlreadyStarted => write!(f, "Skathi already ran in this process; it runs once"),
            Error::NoPayload => write!(
                f,
                "no app: give the builder a payload (`sk publish --payload-only` writes dist/release/.sk/app.skpk)"
            ),
            Error::PayloadNeedsProd => {
                write!(
                    f,
                    "a payload needs sk-app's `prod` feature; a dev build boots the dev dist instead"
                )
            }
            Error::Payload(e) => write!(f, "{e}"),
            Error::ArgsAlreadyRead => write!(f, "Skathi's arguments were read before spawn"),
            Error::LaunchExit(code) => write!(f, "desktop launch finished with exit code {code}"),
            Error::DataDirectory(e) => write!(f, "data directory: {e}"),
            Error::InstanceId => write!(
                f,
                "invalid instance ID: pass a non-blank string without control characters to Builder::override_instance_id"
            ),
            Error::Module(e) => write!(f, "{e}"),
            Error::Backdrop(name) => write!(
                f,
                "unknown backdrop {name:?}: expected mica, mica-alt, tabbed, acrylic, blur, transparent or none"
            ),
            Error::Spawn(e) => write!(f, "the Skathi thread did not start: {e}"),
            Error::MainThreadRequired => write!(
                f,
                "AppKit requires the process main thread; call Builder::run_on_main_thread from main"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// Configures and starts an embedded Skathi.
///
/// ```no_run
/// let ui = sk_app::embed::Builder::new()
///     .payload_file("apps/hello/dist/release/.sk/app.skpk")
///     .module("db", |m: &mut sk_app::embed::Module| {
///         m.task("query", |sql: String| -> Result<Vec<String>, String> { Ok(vec![sql]) });
///         m.event::<bool>("online");
///     })
///     .spawn()?;
/// ui.emit_to("db", "online", &true)?;
/// let exit = ui.wait();
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Builder {
    data_dir: Option<PathBuf>,
    storage_encrypted: Option<bool>,
    prepare_data_dir: Option<PrepareDataDir>,
    visible: bool,
    desktop_launch: bool,
    instance_id: Option<String>,
    setup: Option<Setup>,
    #[cfg(all(feature = "c_api", not(feature = "mini")))]
    page_loader: Option<Loader>,
    payload: Option<PayloadSource>,
    args: Vec<String>,
    functions: HashMap<String, Handler>,
    modules: Vec<Module>,
    elements: Vec<Element>,
    executor: Option<module::Executor>,
    activate: bool,
    inspector_exe: Option<PathBuf>,
    desktop_id: Option<String>,
    exact_frame_feedback: bool,
    app_menu: bool,
    ffi: Vec<(String, String)>,
    ffi_address: bool,
    process: Vec<crate::permissions::ProcessEntry>,
    fs_read: Vec<String>,
    fs_write: Vec<String>,
    serial: Vec<crate::permissions::SerialRule>,
    hid: Vec<HidRule>,
    usb: Vec<UsbRule>,
    network: Vec<NetworkRule>,
    media: Vec<String>,
    edition: Option<String>,
    backdrop: Option<String>,
    display_change: Option<DisplayChange>,
    metal_frame_source: MetalFrameSource,
    text_rendering: Option<TextRendering>,
    gpu_preference: Option<GpuPreference>,
    gpu_debug: GpuDebug,
    open_urls: Option<OpenUrls>,
    debugger: Option<debugger::Hooks>,
}

/// The check `TcpSocket.connect()` makes before it resolves a name: the app's `"permissions.network"`,
/// or the [`Builder::allow_network`] rules. A native module passes it to `sk_net::connect`.
#[cfg(feature = "sockets")]
pub fn network_allow() -> sk_net::Allow {
    use crate::permissions::Dest;
    Box::new(|t: &sk_net::Target| {
        let dest = match &t.host {
            sk_net::Host::Ip(ip) => Dest::Ip(*ip),
            sk_net::Host::Name(n) => Dest::Name(n),
        };
        let rules = &crate::permissions::current().tcp;
        rules.iter().any(|r| r.allows(dest, t.port))
    })
}

/// A rule of [`Builder::allow_network`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NetworkRule {
    /// `host:port` for `TcpSocket.connect()`: an IP address, a subnet (`10.20.0.0/16`, `[fd00::/8]`),
    /// a name, `*.` and a name for every name under it, or `*`; a port, a range `5000-5010`, or `*`.
    Tcp(String),
}

/// Which rasterizer draws text ([`Builder::text_rendering`]), as `"textRendering"` in sk.config.json.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRendering {
    /// `"skathi-mode"`: grayscale glyphs drawn from unhinted outlines, emboldened for light text,
    /// as macOS draws them. The default on Windows and Linux; the same as `Optimized` on macOS.
    SkathiMode,
    /// `"optimized"`: the platform's rasterizer (DirectWrite with ClearType, CoreText, swash).
    Optimized,
}

/// macOS: where a window's frames get their Metal drawables ([`Builder::metal_frame_source`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MetalFrameSource {
    /// `CAMetalDisplayLink` paces frames; a resize, an activation, a surface frame after a pause,
    /// a covered window and a stalled link draw with `nextDrawable` instead.
    #[default]
    Auto,
    /// Only `CAMetalDisplayLink` (macOS 14+; `nextDrawable` where it does not exist).
    DisplayLink,
    /// `CVDisplayLink` paces draws into `nextDrawable`. Frames present with their Core Animation transaction.
    NextDrawable,
}

type DisplayChange = Box<dyn Fn(u64, SurfaceDisplay) + Send + Sync>;
type OpenUrls = Box<dyn Fn(Vec<String>) + Send + Sync>;

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl Builder {
    pub fn new() -> Self {
        Builder {
            data_dir: None,
            storage_encrypted: None,
            prepare_data_dir: None,
            visible: true,
            desktop_launch: false,
            instance_id: None,
            setup: None,
            #[cfg(all(feature = "c_api", not(feature = "mini")))]
            page_loader: None,
            payload: None,
            args: Vec::new(),
            functions: HashMap::new(),
            modules: Vec::new(),
            elements: Vec::new(),
            executor: None,
            activate: true,
            inspector_exe: None,
            desktop_id: None,
            exact_frame_feedback: false,
            app_menu: true,
            ffi: Vec::new(),
            ffi_address: false,
            process: Vec::new(),
            fs_read: Vec::new(),
            fs_write: Vec::new(),
            serial: Vec::new(),
            hid: Vec::new(),
            usb: Vec::new(),
            network: Vec::new(),
            media: Vec::new(),
            edition: None,
            backdrop: None,
            display_change: None,
            metal_frame_source: MetalFrameSource::Auto,
            text_rendering: None,
            gpu_preference: None,
            gpu_debug: GpuDebug::new(),
            open_urls: None,
            debugger: None,
        }
    }

    /// Sets the absolute profile root for storage, cookies, `cache/http`, `cache/jsc` and desktop single-instance scoping.
    /// `SK_DATA_DIR` overrides it.
    pub fn data_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.data_dir = Some(directory.into());
        self
    }

    /// Sets storage encryption before any cookie, database or app code runs. `true` requires an OS
    /// provider and seals existing plaintext localStorage before boot.
    pub fn storage_encrypted(mut self, encrypted: bool) -> Self {
        self.storage_encrypted = Some(encrypted);
        self
    }

    /// Prepares or migrates the profile after single-instance handling, before any storage or VM
    /// initialization. An error or panic stops startup.
    pub fn prepare_data_dir<F>(mut self, prepare: F) -> Self
    where
        F: FnOnce(&Path) -> Result<(), String> + Send + 'static,
    {
        self.prepare_data_dir = Some(Box::new(prepare));
        self
    }

    /// Lets this binary own the payload's single-instance and protocol policy, using the real command
    /// line (a deep link's raw URL included). A forwarded launch returns `Error::LaunchExit(0)`.
    pub fn desktop_launch(mut self, enabled: bool) -> Self {
        self.desktop_launch = enabled;
        self
    }

    /// Replaces only the desktop-launch instance ID; storage/profile scoping and `singleInstance` still apply.
    /// IDs compare verbatim; blank IDs or control characters fail startup with [`Error::InstanceId`].
    pub fn override_instance_id(mut self, id: impl Into<String>) -> Self {
        self.instance_id = Some(id.into());
        self
    }

    /// Overrides the instance ID when `condition` is true; otherwise preserves the current setting.
    pub fn override_instance_id_if(self, condition: bool, id: impl Into<String>) -> Self {
        if condition {
            self.override_instance_id(id)
        } else {
            self
        }
    }

    /// Runs once on the Skathi thread after storage and the main window exist, before any app JS. An
    /// error or panic prevents startup. Keep it short.
    pub fn setup<F>(mut self, setup: F) -> Self
    where
        F: FnOnce(&HostContext) -> Result<(), String> + Send + 'static,
    {
        self.setup = Some(Box::new(setup));
        self
    }

    #[cfg(all(feature = "c_api", not(feature = "mini")))]
    #[doc(hidden)]
    pub fn page_loader(mut self, create: Loader) -> Result<Self, &'static str> {
        if !sk_runtime::redjs::backend::SOURCE {
            return Err("Use a source-capable Skathi engine to load managed ES modules");
        }
        self.page_loader = Some(create);
        Ok(self)
    }

    /// The `.skpk` file `sk build` writes (`--features prod` only), mapped read-only for the app's
    /// lifetime: replace it atomically, never modify it in place.
    pub fn payload_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.payload = Some(PayloadSource::File(path.into()));
        self
    }

    /// Owned `.skpk` bytes. Prefer [`Self::payload_static`] for `include_bytes!`.
    pub fn payload_bytes(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.payload = Some(PayloadSource::Bytes(bytes.into()));
        self
    }

    /// A static `.skpk`, borrowed without copying.
    pub fn payload_static(mut self, bytes: &'static [u8]) -> Self {
        self.payload = Some(PayloadSource::Static(bytes));
        self
    }

    /// `appLaunch.argv` after the exe; none of it is read as a host flag.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    /// A native module the app imports as `native:<name>`: a value of a `#[skathi::module]` type,
    /// or a closure `|m: &mut Module| …` that registers its functions, tasks and events.
    pub fn module(mut self, name: impl Into<String>, exports: impl IntoModule) -> Self {
        let mut module = Module::new(name.into());
        exports.register(&mut module);
        self.modules.push(module);
        self
    }

    /// A module the app imports as `skathi:<name>`, made as for [`Self::module`]; a name Skathi's own library uses is refused.
    pub fn std_module(self, name: impl Into<String>, exports: impl IntoModule) -> Self {
        self.module(format!("skathi:{}", name.into()), exports)
    }

    /// Registers the element `tag`: in the page `<node-graph>` is a `<div>` whose picture and input
    /// come from the [`element::NativeElement`] that `make` returns for it. The name needs a hyphen
    /// and may not start with `sk-`. `sk types` tells the app's build about it.
    ///
    /// Unstable: this API may change in a minor release.
    ///
    /// ```no_run
    /// use sk_app::embed::element::{at, Canvas, NativeElement, Rect, StyledBox};
    ///
    /// struct Label;
    ///
    /// impl NativeElement for Label {
    ///     fn paint(&mut self, canvas: &mut Canvas) {
    ///         let size = canvas.size();
    ///         canvas.element("label", Rect::new(0., 0., size.width, 24.), |c| c.text("Hello"));
    ///     }
    /// }
    ///
    /// let builder = sk_app::embed::Builder::new()
    ///     .element("big-label", |_| Box::new(Label))
    ///     .event::<u32>("big-label", "press");
    /// # let _ = (at(0., 0.), StyledBox::new(""), builder);
    /// ```
    pub fn element<F>(mut self, tag: impl Into<String>, make: F) -> Self
    where
        F: Fn(&mut element::ElementContext) -> Box<dyn element::NativeElement>
            + Send
            + Sync
            + 'static,
    {
        self.element_entry(tag.into()).make(make);
        self
    }

    /// Declares the DOM event `name` of the element `tag`, whose `detail` is a `T`:
    /// [`element::ElementContext::emit`] sends it.
    pub fn event<T: serde::Serialize + Typed + 'static>(
        mut self,
        tag: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        self.element_entry(tag.into()).event::<T>(&name.into());
        self
    }

    fn element_entry(&mut self, tag: String) -> &mut Element {
        let known = self.elements.iter().position(|e| e.tag == tag);
        let at = known.unwrap_or_else(|| {
            self.elements.push(Element::new(tag));
            self.elements.len() - 1
        });
        &mut self.elements[at]
    }

    /// The edition `--sk-host-info` and `runtime.edition` of `skathi:runtime` report (default `"desktop"`);
    /// a name outside `runtime.edition`'s type fails the start with [`Error::Module`].
    pub fn edition(mut self, name: impl Into<String>) -> Self {
        self.edition = Some(name.into());
        self
    }

    /// Grants a capture permission (`"microphone"`, `"camera"`) without asking, in a host built
    /// without the `dialogs` feature; the rest are denied. The payload's list is not read.
    pub fn allow_media(mut self, name: impl Into<String>) -> Self {
        self.media.push(name.into());
        self
    }

    /// Lets the JavaScript debugger of the devtools pause the app, which it never does without this.
    /// Needs the `debugger` feature.
    ///
    /// `pause` is asked before every pause, those that end a step included; `false` lets the app run
    /// on. `resume` follows each allowed pause when it is over, the end of the app included, and
    /// nothing is called once [`Handle::wait`] has returned. Both get what pauses: `main`, the thread
    /// of the app's windows, or `worker:<id>` or `isolate:<id>`.
    ///
    /// They run on the paused thread, inside its JavaScript, and on macOS that of `main` is the main
    /// thread of the program. [`Handle::close`], [`Handle::show`], the `emit` methods and
    /// [`Reply`] work there and from any thread during a pause; what they send arrives after it. Do
    /// not wait there for the app or for a thread that does, and do not call its JavaScript.
    pub fn allow_debugger<P, R>(mut self, pause: P, resume: R) -> Self
    where
        P: Fn(&str) -> bool + Send + Sync + 'static,
        R: Fn(&str) + Send + Sync + 'static,
    {
        self.debugger = Some(debugger::Hooks {
            pause: Box::new(pause),
            resume: Box::new(resume),
        });
        self
    }

    /// Runs module tasks on the embedder's own executor (a tokio or rayon pool) instead of
    /// Skathi's four worker threads. A job it drops unrun rejects its promise.
    pub fn task_executor<F>(mut self, executor: F) -> Self
    where
        F: Fn(Job) + Send + Sync + 'static,
    {
        self.executor = Some(Arc::new(executor));
        self
    }

    /// A function the app calls as `appHost.call(name, ...args)`; the handler gets the arguments
    /// as a JSON array and answers through the [`Call`].
    #[deprecated(
        since = "0.4.0",
        note = "use native modules: `Builder::module` and `import { … } from \"native:<name>\"`"
    )]
    pub fn function<F>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(Call) + Send + Sync + 'static,
    {
        self.functions.insert(name.into(), Arc::new(handler));
        self
    }

    /// Whether the primary window is shown at startup (default true). Hidden apps still boot JS and
    /// pump background work, and do not activate or raise an already running instance.
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Whether the app's window takes the foreground when it opens (default `true`).
    pub fn activate(mut self, on: bool) -> Self {
        self.activate = on;
        self
    }

    /// Executable for F12 and `appDevtools.open()`. Use this app if it routes `--devtools` to
    /// [crate::run_exe] (.NET does this by default), or a matching sk-app executable.
    pub fn inspector_exe(mut self, path: impl Into<PathBuf>) -> Self {
        self.inspector_exe = Some(path.into());
        self
    }

    /// The app's desktop entry id on Linux (`gl.example.App`): the Wayland app id of
    /// its windows, which the desktop matches to the entry's icon and dock slot. Ignored elsewhere.
    pub fn desktop_id(mut self, id: impl Into<String>) -> Self {
        self.desktop_id = Some(id.into());
        self
    }

    /// On Windows, reads frame feedback once the compositor has finished each refresh (default
    /// `false`): more `FrameEvent::Presented` are `Exact` and no frame misses its refresh to another
    /// application's update, but every window present reaches the screen one refresh later. Best
    /// effort: each event's `precision` says whether it is exact.
    pub fn exact_frame_feedback(mut self, on: bool) -> Self {
        self.exact_frame_feedback = on;
        self
    }

    /// Fixes the main window's backdrop (`"transparent"`, `"acrylic"`, the names of sk.config.json):
    /// it replaces the payload's `window.backdrop`, and the page's `appWindow.backdrop = …` is not
    /// applied. For an embedder that composes its own content under the window.
    pub fn backdrop(mut self, name: impl Into<String>) -> Self {
        self.backdrop = Some(name.into());
        self
    }

    /// Fixes the text rendering mode over the payload's `"textRendering"`; `SK_TEXT_RENDERING`
    /// still decides over it.
    pub fn text_rendering(mut self, mode: TextRendering) -> Self {
        self.text_rendering = Some(mode);
        self
    }

    /// Which GPU the windows, WebGPU and the shared devices use, over the payload's `"gpu"`;
    /// `--sk-adapter` and `SK_ADAPTER` still decide over it. When that GPU is not available the
    /// system's choice is used, and [`active_gpu_adapter`] says so. Windows and Linux.
    pub fn gpu_preference(mut self, preference: GpuPreference) -> Self {
        self.gpu_preference = Some(preference);
        self
    }

    /// Windows: turns on GPU debugging tools for this launch, before the first device exists.
    /// [`gpu_debug_layer`] and [`gpu_capture`] say what came of it.
    pub fn gpu_debug(mut self, debug: GpuDebug) -> Self {
        self.gpu_debug = debug;
        self
    }

    /// macOS: where every window's frames get their drawables. [`MetalFrameSource::Auto`] (the
    /// default) switches between the display link and `nextDrawable`; a pinned source never takes
    /// the other path. Elsewhere it does nothing.
    pub fn metal_frame_source(mut self, source: MetalFrameSource) -> Self {
        self.metal_frame_source = source;
        self
    }

    /// Hears the display of each window, by its Skathi ID: when it is first known, when its HDR
    /// state or levels change, and when the window moves to another display. Runs on the UI
    /// thread; keep it short. A shown window's display is then read four times a second while
    /// nothing draws.
    pub fn on_display_change<F>(mut self, changed: F) -> Self
    where
        F: Fn(u64, SurfaceDisplay) + Send + Sync + 'static,
    {
        self.display_change = Some(Box::new(changed));
        self
    }

    /// macOS: takes the files and links the system opens the app with (`file://` and other URLs,
    /// from Finder, the Dock or a `myapp://` link), at launch and while it runs, instead of the app's
    /// `appLaunch`. Runs on the main thread; keep it short. Elsewhere it is never called.
    pub fn on_open_urls<F>(mut self, open: F) -> Self
    where
        F: Fn(Vec<String>) + Send + Sync + 'static,
    {
        self.open_urls = Some(Box::new(open));
        self
    }

    /// macOS: install the standard menu bar (Quit, Hide, Close, Minimize, Full Screen; default `true`).
    /// `false` leaves the menu bar to the embedder.
    pub fn app_menu(mut self, on: bool) -> Self {
        self.app_menu = on;
        self
    }

    /// Lets the app's `skathi:ffi` load one library under `name`. `path` is `$APP/<path>`, from the
    /// folder of this executable, or `$SYSTEM/<name>`, as in `"permissions.ffi"` of sk.config.json.
    /// The payload's own list is not read: an embedded app loads what is allowed here and nothing else.
    pub fn allow_ffi(mut self, name: impl Into<String>, path: impl Into<String>) -> Self {
        self.ffi.push((name.into(), path.into()));
        self
    }

    /// Registers an audio processor written in Rust under `name`, for every window of the
    /// process. A name that is taken keeps its first processor.
    #[cfg(feature = "audio")]
    pub fn audio_processor(self, name: &str, spec: crate::audio::ProcessorSpec) -> Self {
        crate::audio::register_processor(name, spec);
        self
    }

    /// Lets the app make a `NativePointer` from a bare address (default `false`).
    pub fn allow_ffi_address(mut self, on: bool) -> Self {
        self.ffi_address = on;
        self
    }

    /// Lets the app's `skathi:process` start one program under `name`. `path` is `$APP/<path>`,
    /// `$SYSTEM/<name>`, `$PATH/<name>` or an absolute path, as in `"permissions.process"` of sk.config.json.
    /// The payload's own list is not read: an embedded app starts what is allowed here and nothing else.
    pub fn allow_process(
        mut self,
        name: impl Into<String>,
        path: impl Into<String>,
        args: ProcessArgs,
    ) -> Self {
        self.process.push(crate::permissions::ProcessEntry {
            name: name.into(),
            path: path.into(),
            args,
        });
        self
    }

    /// Lets the app's `skathi:fs` read `path` and everything under it: an absolute path, or one
    /// starting with `$HOME`, `$DOCUMENTS`, `$DOWNLOADS` or `$DESKTOP`. The payload's list is not read.
    pub fn allow_fs_read(mut self, path: impl Into<String>) -> Self {
        self.fs_read.push(path.into());
        self
    }

    /// Lets the app's `skathi:fs` write and read `path` and everything under it, written as for
    /// [`Self::allow_fs_read`].
    pub fn allow_fs_write(mut self, path: impl Into<String>) -> Self {
        self.fs_write.push(path.into());
        self
    }

    /// Lets the app's `skathi:serial` open the ports `rule` names: a path (`/dev/ttyUSB0`,
    /// `/dev/serial/by-id/…`) or a name (`COM3`), `*` standing for the rest of a name, or `"*"`
    /// for any serial port. The payload's list is not read.
    pub fn allow_serial(mut self, rule: impl Into<String>) -> Self {
        self.serial
            .push(crate::permissions::SerialRule::Port(rule.into()));
        self
    }

    /// Lets the app's `skathi:serial` open the ports of a USB device, wherever it is plugged in:
    /// `SerialUsb::new(0x0403).product_id(0x6001).serial_number("A50285BI")`. The ids are
    /// checked before the port opens. The payload's list is not read.
    pub fn allow_serial_usb(mut self, device: SerialUsb) -> Self {
        self.serial
            .push(crate::permissions::SerialRule::Usb(device));
        self
    }

    /// Lets the app's `skathi:hid` open a USB HID interface:
    /// `HidRule::new(0x1209).product_id(0x0001).usage_page(0xff00)`. With a usage page, and a
    /// usage, only the collections that have them open. The payload's list is not read.
    pub fn allow_hid(mut self, rule: HidRule) -> Self {
        self.hid.push(rule);
        self
    }

    /// Lets the app's `skathi:usb` open a USB device:
    /// `UsbRule::new(0x1209).product_id(0x0001).interfaces([3])`. Interfaces of a protected class
    /// (`UsbClass`) are claimed only when the rule names the class. The payload's list is not read.
    pub fn allow_usb(mut self, rule: UsbRule) -> Self {
        self.usb.push(rule);
        self
    }

    /// Lets the app's `skathi:network` connect where `rule` says: `NetworkRule::Tcp("192.168.1.50:502")`,
    /// written as in `"permissions.network"` of sk.config.json. A malformed rule allows nothing.
    /// The payload's list is not read.
    pub fn allow_network(mut self, rule: NetworkRule) -> Self {
        self.network.push(rule);
        self
    }

    /// Starts Skathi on a thread of its own and returns at once; events emitted before the app
    /// is ready wait for it. On macOS this returns `Error::MainThreadRequired`: use
    /// `Self::run_on_main_thread` instead.
    pub fn spawn(self) -> Result<Handle, Error> {
        self.answer_host_query();
        self.spawn_thread()
    }

    /// Like `spawn`, leaving process arguments and host queries entirely to the caller.
    pub fn spawn_in_process(self) -> Result<Handle, Error> {
        self.publish_identity();
        self.spawn_thread()
    }

    fn spawn_thread(self) -> Result<Handle, Error> {
        #[cfg(target_os = "macos")]
        {
            Err(Error::MainThreadRequired)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let handle = self.prepare()?;
            std::thread::Builder::new()
                .name("skathi".into())
                .stack_size(STACK)
                .spawn(run_thread)
                .map_err(|error| {
                    if let Some(config) = CONFIG.get() {
                        config.setup.discard();
                    }
                    Error::Spawn(error)
                })?;
            Ok(handle)
        }
    }

    /// Runs AppKit and JSC on the process main thread until the app closes, then owns the rest of the
    /// process: the cleanup callback runs on a separate lifecycle thread after shutdown hooks (or the
    /// deadline), should stop workers and flush logs, and returns the exit code. A panic in it exits
    /// with code 1. Startup validation errors return normally; calls from a background thread fail
    /// before consuming the one-run state.
    #[cfg(target_os = "macos")]
    pub fn run_on_main_thread<F>(self, on_exit: F) -> Result<(), Error>
    where
        F: FnOnce(Exit) -> i32 + Send + 'static,
    {
        self.answer_host_query();
        self.run_main(|handle| on_exit(handle.wait()))
    }

    /// AppKit entry point for an external host that owns its command line.
    #[cfg(all(target_os = "macos", feature = "c_api"))]
    #[doc(hidden)]
    pub fn run_in_process_on_main_thread(
        self,
        started: impl FnOnce(&Handle) + Send + 'static,
    ) -> Result<(), Error> {
        self.publish_identity();
        self.run_main(move |handle| {
            started(&handle);
            let exit = handle.wait();
            if !exit.clean && exit.exit_code == 0 {
                1
            } else {
                exit.exit_code
            }
        })
    }

    #[cfg(target_os = "macos")]
    fn run_main(self, lifecycle: impl FnOnce(Handle) -> i32 + Send + 'static) -> Result<(), Error> {
        require_main_thread()?;
        let handle = self.prepare()?;
        std::thread::Builder::new()
            .name("skathi-lifecycle".into())
            .spawn(move || {
                let code =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lifecycle(handle)))
                        .unwrap_or_else(|_| {
                            eprintln!("[embed] the application shutdown callback panicked");
                            1
                        });
                std::process::exit(code);
            })
            .map_err(|error| {
                if let Some(config) = CONFIG.get() {
                    config.setup.discard();
                }
                Error::Spawn(error)
            })?;
        run_thread();
        Ok(())
    }

    /// Runs this process as the Skathi host exe itself, as sk-app's own `main` does: its command
    /// line, single instance, the app's sk.config.json permissions, F12 and the exit code. Only the
    /// builder's edition and modules apply. Returns only for a startup error or a host query.
    pub fn run_host_exe(mut self) -> Result<(), Error> {
        crate::isolator::run_helper_if_requested();
        if let Some(problem) = self.module_problem() {
            return Err(Error::Module(problem));
        }
        self.publish_identity();
        let types_query = std::env::args_os()
            .nth(1)
            .is_some_and(|a| a == HOST_TYPES_FLAG);
        let declares = !self.modules.is_empty() || !self.elements.is_empty();
        if types_query && declares && !crate::payload::embedded_present() {
            let types = host_types(&self.modules, &self.elements).map_err(Error::Module)?;
            print!("{types}");
            return Ok(());
        }
        elements::register(std::mem::take(&mut self.elements)).map_err(Error::Module)?;
        let _ = EXE_MODULES.set((std::mem::take(&mut self.modules), self.executor.take()));
        crate::run_standalone_exe();
        Ok(())
    }

    fn publish_identity(&self) {
        if let Some(edition) = self
            .edition
            .as_ref()
            .filter(|e| EDITIONS.contains(&e.as_str()))
        {
            let _ = EDITION.set(edition.clone());
        }
        let _ = STD_MODULES.set(
            self.modules
                .iter()
                .filter_map(|m| m.name.strip_prefix("skathi:").map(str::to_owned))
                .collect(),
        );
    }

    fn answer_host_query(&self) {
        self.publish_identity();
        let Some(arg) = std::env::args_os().nth(1) else {
            return;
        };
        if arg == "--sk-host-info" {
            if self
                .edition
                .as_deref()
                .is_some_and(|e| !EDITIONS.contains(&e))
            {
                eprintln!("{}", self.module_problem().unwrap_or_default());
                std::process::exit(1);
            }
            println!("{}", crate::payload::host_info_json());
            std::process::exit(0);
        }
        // `sk types` looks for the flag's bytes in the exe before it runs it.
        if arg != std::hint::black_box(HOST_TYPES_FLAG) {
            return;
        }
        let result = self
            .module_problem()
            .map_or_else(|| host_types(&self.modules, &self.elements), Err);
        match result {
            Ok(text) => {
                print!("{text}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }

    fn module_problem(&self) -> Option<String> {
        if let Some(e) = self.edition.as_deref().filter(|e| !EDITIONS.contains(e)) {
            return Some(format!(
                "{e:?} is not an edition: pass one of {} to Builder::edition",
                EDITIONS.join(", ")
            ));
        }
        for (i, m) in self.modules.iter().enumerate() {
            if let Some(problem) = m.problem() {
                return Some(problem.to_owned());
            }
            if let Some(name) = m.name.strip_prefix("skathi:") {
                if crate::stdlib::MODULES.contains(&name) {
                    return Some(format!(
                        "skathi:{name} is one of Skathi's own modules; register yours under another name"
                    ));
                }
            }
            if self.modules[..i].iter().any(|other| other.name == m.name) {
                return Some(format!("{} is registered twice", module::spec(&m.name)));
            }
        }
        self.elements.iter().find_map(Element::problem)
    }

    fn prepare(mut self) -> Result<Handle, Error> {
        if let Some(problem) = self.module_problem() {
            return Err(Error::Module(problem));
        }
        if self
            .instance_id
            .as_deref()
            .is_some_and(|id| id.trim().is_empty() || id.chars().any(char::is_control))
        {
            return Err(Error::InstanceId);
        }
        let profile_override = data_dir_override();
        #[cfg(windows)]
        let profile_overridden = profile_override.is_some();
        #[cfg(windows)]
        let profile_overridden = profile_overridden
            && !self
                .data_dir
                .as_deref()
                .zip(profile_override.as_deref())
                .is_some_and(|(configured, override_dir)| {
                    sk_desktop::launch::same_profile_dir(configured, override_dir)
                });
        let profile_override = profile_override.map(PathBuf::into_os_string);
        let data_dir = resolve_data_dir(self.data_dir.take(), profile_override)?;
        #[cfg(not(feature = "storages"))]
        if self.storage_encrypted.is_some() {
            return Err(Error::DataDirectory(
                "storage_encrypted requires the storages feature".into(),
            ));
        }
        if STARTED.swap(true, Ordering::SeqCst) {
            return Err(Error::AlreadyStarted);
        }
        if let Err(e) = self.load_payload() {
            STARTED.store(false, Ordering::SeqCst);
            return Err(e);
        }
        if self.desktop_launch {
            // Preserve GetCommandLineW protocol recovery; rejoining Builder.args
            // would corrupt quotes and repeated spaces inside a deep link.
            let args = sk_desktop::args::process();
            let launch = crate::boot_mode::launch_config();
            if let sk_desktop::launch::Outcome::Exit(code) =
                sk_desktop::launch::start_with_instance_id(
                    args,
                    launch.as_deref(),
                    crate::boot_mode::app_name(),
                    None,
                    requests_activation(self.activate, self.visible)
                        && !crate::notifications::background_launch(),
                    data_dir.as_deref(),
                    self.instance_id.as_deref(),
                )
            {
                return Err(Error::LaunchExit(code));
            }
            sk_desktop::launch::register_declared();
        } else {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !sk_desktop::args::set_embedded(exe, self.args) {
                return Err(Error::ArgsAlreadyRead);
            }
        }
        prepare_directory(data_dir.as_deref(), self.prepare_data_dir.take())?;
        if let Some(name) = self
            .backdrop
            .as_deref()
            .filter(|n| !crate::window::Backdrop::known(n))
        {
            return Err(Error::Backdrop(name.to_string()));
        }
        gpui::metal_frame_source::set_metal_frame_source(match self.metal_frame_source {
            MetalFrameSource::Auto => gpui::metal_frame_source::MetalFrameSource::Auto,
            MetalFrameSource::DisplayLink => {
                gpui::metal_frame_source::MetalFrameSource::DisplayLink
            }
            MetalFrameSource::NextDrawable => {
                gpui::metal_frame_source::MetalFrameSource::NextDrawable
            }
        });
        elements::register(std::mem::take(&mut self.elements)).map_err(Error::Module)?;
        gpui::present_feedback::set_feedback_after_composition(self.exact_frame_feedback);
        crate::gpu_setup::turn_on(&self.gpu_debug);
        match self.display_change.take() {
            Some(changed) => sk_tree::surface::watch_displays(true, changed),
            None => sk_tree::surface::watch_displays(false, |_, _| {}),
        }
        let config = Config {
            data_dir,
            #[cfg(windows)]
            profile_overridden,
            #[cfg(feature = "storages")]
            storage_encrypted: self.storage_encrypted,
            visible: self.visible,
            desktop_launch: self.desktop_launch,
            setup: SetupHook(Mutex::new(self.setup)),
            #[cfg(all(feature = "c_api", not(feature = "mini")))]
            page_loader: self.page_loader,
            functions: self.functions,
            modules: self.modules,
            executor: self.executor,
            activate: self.activate,
            inspector_exe: self.inspector_exe,
            desktop_id: self.desktop_id,
            ffi: self.ffi,
            ffi_address: self.ffi_address,
            process: self.process,
            fs_read: self.fs_read,
            fs_write: self.fs_write,
            serial: self.serial,
            hid: self.hid,
            usb: self.usb,
            network: self.network,
            media: self.media,
            app_menu: self.app_menu,
            backdrop: self.backdrop,
            text_rendering: self.text_rendering,
            gpu_preference: self.gpu_preference,
            open_urls: self.open_urls,
            debugger: self.debugger,
        };
        if CONFIG.set(config).is_err() {
            return Err(Error::AlreadyStarted);
        }
        Ok(Handle { _private: () })
    }

    #[cfg(feature = "prod")]
    fn load_payload(&mut self) -> Result<(), Error> {
        let Some(source) = self.payload.take() else {
            return if crate::payload::get().is_some() {
                Ok(())
            } else {
                Err(Error::NoPayload)
            };
        };
        let (bytes, label, dir) = source.load()?;
        crate::payload::set_external(bytes, label, dir.as_deref()).map_err(Error::Payload)
    }

    #[cfg(not(feature = "prod"))]
    fn load_payload(&self) -> Result<(), Error> {
        match self.payload {
            Some(_) => Err(Error::PayloadNeedsProd),
            None => Ok(()),
        }
    }
}

#[cfg(target_os = "macos")]
fn require_main_thread() -> Result<(), Error> {
    unsafe extern "C" {
        fn pthread_main_np() -> std::ffi::c_int;
    }
    if unsafe { pthread_main_np() } == 0 {
        Err(Error::MainThreadRequired)
    } else {
        Ok(())
    }
}

fn run_thread() {
    // `run_embedded` ends in `shutdown::finish`, which never returns; only a panic out of gpui's
    // loop gets past it. The thread must not end even then (its thread-locals are the JS realm).
    if let Err(p) = std::panic::catch_unwind(crate::run_embedded) {
        let why = p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".into());
        eprintln!("[embed] the Skathi thread panicked: {why}");
        finished(false, format!("panicked: {why}"));
    }
    loop {
        std::thread::park();
    }
}

/// How the app ended.
#[derive(Debug, Clone)]
pub struct Exit {
    /// `false` when the teardown ran past its deadline or the Skathi thread panicked.
    pub clean: bool,
    /// What closed it and how long each teardown step took (the exe's `[shutdown]` line).
    pub summary: String,
    /// What the app passed to `app.quit({ exitCode })`, 0 without one; 1 when the app could not go on.
    pub exit_code: i32,
}

/// Why [`Handle::wait_ready_timeout`] returned without a ready app.
#[derive(Debug, Clone)]
pub enum WaitError {
    /// The app is still booting; it may yet become ready.
    TimedOut,
    /// The app ended before it was ready.
    Exited(Exit),
}

impl std::fmt::Display for WaitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WaitError::TimedOut => write!(f, "the app was not ready in time"),
            WaitError::Exited(exit) => {
                write!(f, "the app ended before it was ready: {}", exit.summary)
            }
        }
    }
}

impl std::error::Error for WaitError {}

struct Lifecycle {
    ready: bool,
    exit: Option<Exit>,
}

static LIFECYCLE: Mutex<Lifecycle> = Mutex::new(Lifecycle {
    ready: false,
    exit: None,
});
static CHANGED: Condvar = Condvar::new();
static CLOSE: AtomicBool = AtomicBool::new(false);
static SHOW: AtomicBool = AtomicBool::new(false);

pub(crate) fn ready() {
    if active() {
        let mut state = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        if state.exit.is_none() {
            state.ready = true;
            CHANGED.notify_all();
        }
    }
}

/// The first report wins.
pub(crate) fn finished(clean: bool, summary: String) {
    debugger::closed();
    if let Some(config) = CONFIG.get() {
        config.setup.discard();
    }
    let mut state = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
    if state.exit.is_none() {
        state.exit = Some(Exit {
            clean,
            summary,
            exit_code: crate::shutdown::exit_code(),
        });
        CHANGED.notify_all();
    }
}

/// Why [`Handle::emit_to`] did not queue an event.
#[derive(Debug, PartialEq, Eq)]
pub enum EmitError {
    /// `data` is not one JSON value.
    NotJson,
    /// The app has closed.
    Closed,
    /// No module of that name declared that event with `Module::event`.
    NotDeclared,
}

impl std::fmt::Display for EmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EmitError::NotJson => write!(f, "the event's data is not JSON"),
            EmitError::Closed => write!(f, "the app has closed"),
            EmitError::NotDeclared => write!(
                f,
                "no native module declares that event: declare it with Module::event"
            ),
        }
    }
}

impl std::error::Error for EmitError {}

/// The embedder's side of a running Skathi. Cheap to clone; every method works from any thread.
#[derive(Clone)]
pub struct Handle {
    _private: (),
}

impl Handle {
    /// Borrow the main window’s raw handle on its UI thread. Closing or recreating the window invalidates it.
    /// Changing native styles, frame, level, delegate or lifecycle can break the host or crash the process.
    #[deprecated(
        note = "Use appWindow when possible. Raw window handles are used at your own risk. Skathi does not accept issues related to their use."
    )]
    pub fn unsafe_window_handle(&self) -> Option<raw_window_handle::RawWindowHandle> {
        crate::window::native_window(None)
    }

    /// Same lifetime and thread restrictions as [`Self::unsafe_window_handle`], for an open window’s Skathi ID.
    #[deprecated(
        note = "Use appWindow when possible. Raw window handles are used at your own risk. Skathi does not accept issues related to their use."
    )]
    pub fn unsafe_window_handle_for(&self, id: u64) -> Option<raw_window_handle::RawWindowHandle> {
        crate::window::native_window(Some(id))
    }

    /// The main window's display as last read: `None` before the window first drew. Without
    /// [`Builder::on_display_change`] it is read only as the window draws.
    pub fn display(&self) -> Option<SurfaceDisplay> {
        sk_tree::surface::watched_display(None)
    }

    /// [`Self::display`] for an open window's Skathi ID.
    pub fn display_for(&self, id: u64) -> Option<SurfaceDisplay> {
        sk_tree::surface::watched_display(Some(id))
    }

    /// Hears when each frame the app's windows present reached the screen, how that time is known,
    /// and how many refreshes the window missed before it, until the returned guard drops. Windows
    /// and macOS; elsewhere it is never called. It runs on a thread of its own; after a panic it is
    /// not called again.
    ///
    /// Unstable: this API may change in a minor release.
    pub fn on_window_frame(
        &self,
        hear: impl FnMut(WindowFrameEvent) + Send + 'static,
    ) -> WindowFrameWatch {
        sk_tree::window_frames::on_window_frame(hear)
    }

    /// Asks the main window to draw HDR on a display that can, whatever the page shows: for HDR
    /// content the page does not paint, such as a native layer under it. `false` withdraws it,
    /// and the window returns to 8-bit once no surface needs HDR either. [`Self::display`] says
    /// what the window draws (`output_hdr`).
    pub fn request_hdr_output(&self, on: bool) {
        sk_tree::surface::request_hdr_output(None, on);
    }

    /// [`Self::request_hdr_output`] for an open window's Skathi ID.
    pub fn request_hdr_output_for(&self, id: u64, on: bool) {
        sk_tree::surface::request_hdr_output(Some(id), on);
    }

    /// Delivers `data` to the `on(event)` handlers of `native:<module>` in the app's next frame.
    /// The event must be declared with [`Module::event`].
    pub fn emit_to<T: serde::Serialize + ?Sized>(
        &self,
        module: &str,
        event: &str,
        data: &T,
    ) -> Result<(), EmitError> {
        self.emit_with(module, event, || module::event_data(data))
    }

    /// [`Self::emit_to`] with data given away: a `NativeBuffer` in it reaches the app in its own
    /// memory, where `emit_to` copies it.
    pub fn emit_into<T: serde::Serialize>(
        &self,
        module: &str,
        event: &str,
        data: T,
    ) -> Result<(), EmitError> {
        self.emit_with(module, event, || module::event_data_moved(data))
    }

    fn emit_with(
        &self,
        module: &str,
        event: &str,
        data: impl FnOnce() -> Option<marshal::Owned>,
    ) -> Result<(), EmitError> {
        if self.is_closed() {
            return Err(EmitError::Closed);
        }
        let Some((module, event)) = CONFIG.get().and_then(|c| {
            let m = c.modules.iter().find(|m| m.name == module)?;
            Some((m.name.as_str(), m.declared(event)?))
        }) else {
            return Err(EmitError::NotDeclared);
        };
        module::emit(module, event, data().ok_or(EmitError::NotJson)?);
        Ok(())
    }

    /// Delivers `data` (one JSON value) to `appHost.on(event)` handlers in the app's next frame.
    #[deprecated(
        since = "0.4.0",
        note = "declare the event on a native module and send it with `Handle::emit_to`"
    )]
    pub fn emit(&self, event: &str, data: &str) -> Result<(), EmitError> {
        if self.is_closed() {
            return Err(EmitError::Closed);
        }
        if crate::json::parse(data).is_none() {
            return Err(EmitError::NotJson);
        }
        let json = format!(
            "{{\"event\":{},\"data\":{data}}}",
            crate::json::quote(event)
        );
        push(Item::Event { json });
        Ok(())
    }

    /// Queues a show/activation on the UI thread, including the first show of an initially hidden
    /// window. Returns whether it was accepted.
    pub fn show(&self) -> bool {
        if self.is_closed() || crate::shutdown::is_closing() || CLOSE.load(Ordering::Acquire) {
            return false;
        }
        SHOW.store(true, Ordering::Release);
        wake();
        true
    }

    /// Closes the app as `appWindow.close()` does: the windows go at once, the teardown runs behind them.
    pub fn close(&self) {
        CLOSE.store(true, Ordering::SeqCst);
        wake();
        #[cfg(sk_devtools)]
        crate::devtools::debugger::quit_asked();
    }

    pub fn is_closed(&self) -> bool {
        LIFECYCLE.lock().is_ok_and(|state| state.exit.is_some())
    }

    /// Waits for the initial application boot or returns the exit that prevented it. Never call on the UI thread.
    pub fn wait_ready(&self) -> Result<(), Exit> {
        let mut state = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        while !state.ready {
            if let Some(exit) = &state.exit {
                return Err(exit.clone());
            }
            state = CHANGED.wait(state).unwrap_or_else(|p| p.into_inner());
        }
        Ok(())
    }

    /// [`Handle::wait_ready`], for at most `timeout`. Never call on the UI thread.
    pub fn wait_ready_timeout(&self, timeout: Duration) -> Result<(), WaitError> {
        let state = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        let (state, _) = CHANGED
            .wait_timeout_while(state, timeout, |s| !s.ready && s.exit.is_none())
            .unwrap_or_else(|p| p.into_inner());
        match &state.exit {
            _ if state.ready => Ok(()),
            Some(exit) => Err(WaitError::Exited(exit.clone())),
            None => Err(WaitError::TimedOut),
        }
    }

    pub fn wait(&self) -> Exit {
        let mut state = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(e) = state.exit.as_ref() {
                return e.clone();
            }
            state = CHANGED.wait(state).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// [`Handle::wait`], for at most `timeout`.
    pub fn wait_timeout(&self, timeout: Duration) -> Option<Exit> {
        let state = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        let (state, _) = CHANGED
            .wait_timeout_while(state, timeout, |s| s.exit.is_none())
            .unwrap_or_else(|p| p.into_inner());
        state.exit.clone()
    }
}

/// One `appHost.call(name, ...args)`.
pub struct Call {
    name: String,
    args: String,
    reply: Reply,
}

impl Call {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// One JSON array.
    pub fn args(&self) -> &str {
        &self.args
    }

    /// Resolves the call's promise with `json` (one JSON value).
    pub fn resolve(self, json: impl Into<String>) {
        self.reply.resolve(json)
    }

    /// Rejects the call's promise with an `AppHostError` saying `message`.
    pub fn reject(self, message: impl Into<String>) {
        self.reply.reject(message)
    }

    pub fn into_reply(self) -> Reply {
        self.reply
    }
}

/// Settles one call's promise, from any thread. Dropped unanswered, it rejects, so a promise never hangs.
pub struct Reply {
    token: u32,
    settled: bool,
}

impl Reply {
    /// Resolves with `json` (one JSON value); text that is not JSON rejects.
    pub fn resolve(mut self, json: impl Into<String>) {
        self.settled = true;
        let json = json.into();
        if crate::json::parse(&json).is_some() {
            push(Item::Settle {
                token: self.token,
                ok: true,
                text: json,
            });
        } else {
            push(Item::Settle {
                token: self.token,
                ok: false,
                text: "the host answered with text that is not JSON".into(),
            });
        }
    }

    pub fn reject(mut self, message: impl Into<String>) {
        self.settled = true;
        push(Item::Settle {
            token: self.token,
            ok: false,
            text: message.into(),
        });
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let why = if std::thread::panicking() {
            "the host function panicked"
        } else {
            "the host dropped this call without answering"
        };
        push(Item::Settle {
            token: self.token,
            ok: false,
            text: why.into(),
        });
    }
}

enum Item {
    Settle { token: u32, ok: bool, text: String },
    Event { json: String },
}

static QUEUE: Mutex<VecDeque<Item>> = Mutex::new(VecDeque::new());
static QUEUED: AtomicUsize = AtomicUsize::new(0);
/// Calls made and not yet settled: the event loop's in-flight work.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static NEXT_TOKEN: AtomicU32 = AtomicU32::new(1);
static RT_G: AtomicUsize = AtomicUsize::new(0);
static RT_ID: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static DISPATCHER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn push(item: Item) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push_back(item);
        QUEUED.fetch_add(1, Ordering::AcqRel);
    }
    wake();
}

fn wake() {
    let id = RT_ID.load(Ordering::Acquire);
    if id != 0 {
        sk_runtime::redjs::web::wake(sk_runtime::redjs::context::ContextId(id));
    }
    sk_runtime::frames::wake();
    crate::background::prompt();
}

/// A call's answer, a module task's result or a native event is waiting for JS.
pub(crate) fn queued() -> bool {
    QUEUED.load(Ordering::Acquire) != 0 || module::queued()
}

fn is_ours(g: *mut c_void) -> bool {
    !g.is_null() && g as usize == RT_G.load(Ordering::Acquire)
}

unsafe fn src_inflight(g: *mut c_void) -> bool {
    is_ours(g) && IN_FLIGHT.load(Ordering::Acquire) != 0
}

unsafe fn src_ready(g: *mut c_void) -> bool {
    is_ours(g) && QUEUED.load(Ordering::Acquire) != 0 && DISPATCHER.with(|d| d.get()) != 0
}

unsafe fn src_drain(g: *mut c_void) -> usize {
    if !unsafe { src_ready(g) } {
        return 0;
    }
    let budget = Duration::from_micros(sk_runtime::redjs::web::pump_budget_us() as u64);
    let start = std::time::Instant::now();
    let mut n = 0;
    while n < DRAIN_CAP {
        let Some(item) = QUEUE.lock().ok().and_then(|mut q| q.pop_front()) else {
            break;
        };
        QUEUED.fetch_sub(1, Ordering::AcqRel);
        match item {
            Item::Settle { token, ok, text } => {
                IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
                deliver(token, ok, &text);
            }
            Item::Event { json } => deliver(0, true, &json),
        }
        n += 1;
        if start.elapsed() >= budget {
            break;
        }
    }
    n
}

fn deliver(token: u32, ok: bool, text: &str) {
    let dispatcher = DISPATCHER.with(|d| d.get());
    if dispatcher == 0 {
        return;
    }
    JsRuntime::with(|rt| {
        let a = [
            Value::number(f64::from(token)),
            Value::boolean(ok),
            rt.ctx().string(text),
        ];
        if let Err(sk_runtime::redjs::api::Error::Exception(e)) =
            rt.ctx().call(Value(dispatcher), Value::undefined(), &a)
        {
            let err = rt.describe(e);
            eprintln!("[appHost dispatch] {}\n{}", err.header, err.stack);
        }
    });
}

pub(crate) fn setup(runtime: &JsRuntime) -> Result<(), String> {
    let Some(config) = CONFIG.get() else {
        return Ok(());
    };
    config.setup.run(&HostContext::installed(Some(runtime)))
}

/// Dock click with no window visible (`applicationShouldHandleReopen:`): as [`Handle::show`].
#[cfg(target_os = "macos")]
pub(crate) fn reopen() {
    let _accepted = Handle { _private: () }.show();
}

/// `application:openURLs:`: the embedder's [`Builder::on_open_urls`], else the app's `appLaunch`.
#[cfg(target_os = "macos")]
pub(crate) fn open_urls(urls: Vec<String>) {
    match CONFIG.get().and_then(|c| c.open_urls.as_ref()) {
        Some(open) => open(urls),
        None => sk_desktop::launch::open_urls(&urls),
    }
}

/// Whether a [`Handle::close`] waits for the app.
#[cfg(sk_debugger)]
pub(crate) fn close_waits() -> bool {
    CLOSE.load(Ordering::SeqCst)
}

/// Applies a show or close the embedder asked for, from the frame's JS wave.
pub(crate) fn pump() {
    let show = SHOW.swap(false, Ordering::AcqRel);
    if CLOSE.swap(false, Ordering::AcqRel) {
        sk_tree::log::record("embed", "[embed] the embedder closed the app");
        crate::window::request_close();
    } else if show && !crate::shutdown::is_closing() {
        crate::window::request_activate();
    }
}

host_fn!(fn sk_host_set_dispatcher(g, args) {
    let f = args.arg(0);
    unsafe { sk_runtime::redjs::ffi::redjs_protect(g, f.0) };
    let old = DISPATCHER.with(|d| d.replace(f.0));
    if old != 0 {
        unsafe { sk_runtime::redjs::ffi::redjs_unprotect(g, old) };
    }
    wake();
    Value::undefined().0
});

// Returns a token, 0 for a name the embedder did not register (the shim rejects with the list it did).
host_fn!(fn sk_host_call(g, args) {
    let name = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(0).0) }.unwrap_or_default();
    let call_args = unsafe { sk_runtime::redjs::webapi::util::read_string(g, args.arg(1).0) }
        .filter(|a| crate::json::parse(a).is_some())
        .unwrap_or_else(|| "[]".into());
    let Some(handler) = CONFIG.get().and_then(|c| c.functions.get(&name)).cloned() else {
        return Value::number(0.0).0;
    };
    let token = loop {
        let t = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        if t != 0 {
            break t;
        }
    };
    IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    let call = Call { name, args: call_args, reply: Reply { token, settled: false } };
    // A panic in the embedder's code rejects this call (via Reply's drop) rather than poisoning the runtime.
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(call))).is_err() {
        eprintln!("[embed] the host function behind appHost.call panicked");
    }
    Value::number(f64::from(token)).0
});

host_fn!(fn sk_host_functions(_g, _args) {
    let mut names: Vec<&String> = CONFIG.get().map(|c| c.functions.keys().collect()).unwrap_or_default();
    names.sort();
    let json = crate::json::Json::arr(names.into_iter().map(|n| crate::json::Json::s(n.as_str())).collect()).to_json();
    JsRuntime::with(|rt| rt.ctx().string(&json)).0
});

/// The native modules, embedded or from [`Builder::run_host_exe`]; `__sk_host_*` only when embedded, so in the
/// exe `appHost.available` is `false`.
pub(crate) fn install(rt: &JsRuntime) {
    if !active() {
        if let Some((modules, executor)) = EXE_MODULES.get() {
            if let Err(e) = module::install(rt.ctx(), modules, executor.clone()) {
                eprintln!("[embed] the native modules could not be installed: {e}");
            }
        }
        return;
    }
    rt.register(
        "__sk_host_set_dispatcher",
        1,
        sk_host_set_dispatcher as *const _,
    );
    rt.register("__sk_host_call", 2, sk_host_call as *const _);
    rt.register("__sk_host_functions", 0, sk_host_functions as *const _);
    let g = rt.raw();
    RT_G.store(g as usize, Ordering::Release);
    if let Some(id) = sk_runtime::redjs::context::id_of(g) {
        RT_ID.store(id.0, Ordering::Release);
        let _ = sk_runtime::redjs::web::waker(id);
    }
    sk_runtime::redjs::web::register_pump_source(sk_runtime::redjs::web::PumpSource {
        inflight: src_inflight,
        ready: src_ready,
        drain: src_drain,
    });
    if let Some(config) = CONFIG.get() {
        if let Err(e) = module::install(rt.ctx(), &config.modules, config.executor.clone()) {
            eprintln!("[embed] the native modules could not be installed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_instance_ids_fail_before_startup() {
        for id in [
            "",
            "  ",
            "\u{2003}",
            "notes\0profile",
            "notes\nprofile",
            "notes\u{7f}",
        ] {
            assert!(matches!(
                Builder::new().override_instance_id(id).prepare(),
                Err(Error::InstanceId)
            ));
        }
    }

    #[test]
    fn an_instance_id_override_is_independent_of_storage_and_desktop_identity() {
        let directory = std::env::temp_dir().join("notes-profile");
        let builder = Builder::new()
            .data_dir(&directory)
            .desktop_id("gl.example.Notes")
            .override_instance_id("old")
            .override_instance_id("Notes: profile-α");
        assert_eq!(builder.instance_id.as_deref(), Some("Notes: profile-α"));
        assert_eq!(builder.data_dir.as_ref(), Some(&directory));
        assert_eq!(builder.desktop_id.as_deref(), Some("gl.example.Notes"));
        assert!(!builder.desktop_launch);
        assert!(Builder::new().instance_id.is_none());
    }

    #[test]
    fn an_unknown_edition_or_a_builtin_std_name_is_refused() {
        assert!(Builder::new().edition("mobile").module_problem().is_none());
        assert!(Builder::new().edition("tv").module_problem().is_some());
        let own = Builder::new().std_module("gpio", |m: &mut Module| {
            m.function("read", |pin: u8| pin);
        });
        assert!(own.module_problem().is_none());
        let clash = Builder::new().std_module("fs", |m: &mut Module| {
            m.function("read", |pin: u8| pin);
        });
        assert!(clash.module_problem().is_some());
    }

    fn drain_queue() -> Vec<(u32, bool, String)> {
        let mut q = QUEUE.lock().unwrap();
        let out = q
            .drain(..)
            .map(|i| match i {
                Item::Settle { token, ok, text } => (token, ok, text),
                Item::Event { json } => (0, true, json),
            })
            .collect();
        QUEUED.store(0, Ordering::Release);
        out
    }

    #[test]
    fn payload_source_moves_builder_bytes_and_maps_files_without_cloning() {
        let bytes = vec![1, 2, 3, 4];
        let pointer = bytes.as_ptr();
        let mut builder = Builder::new().payload_bytes(bytes);
        let (owned, _, _) = builder.payload.take().unwrap().load().unwrap();
        let crate::payload::PayloadBytes::Owned(owned) = owned else {
            panic!("owned bytes expected")
        };
        assert_eq!(owned.as_ptr(), pointer);
        assert!(builder.payload.is_none());
        static STATIC_PAYLOAD: &[u8] = b"static payload bytes";
        let mut builder = Builder::new().payload_static(STATIC_PAYLOAD);
        let (borrowed, _, _) = builder.payload.take().unwrap().load().unwrap();
        let crate::payload::PayloadBytes::Embedded(borrowed) = borrowed else {
            panic!("static bytes expected")
        };
        assert_eq!(borrowed.as_ptr(), STATIC_PAYLOAD.as_ptr());
        assert_eq!(borrowed.len(), STATIC_PAYLOAD.len());
        let mut files = crate::mapped_file::tests::Files::new();
        let path = files.write("app.skpk", b"file bytes");
        let mut builder = Builder::new().payload_file(&path);
        let (mapped, _, dir) = builder.payload.take().unwrap().load().unwrap();
        let crate::payload::PayloadBytes::File(mapped) = mapped else {
            panic!("mapped file expected")
        };
        assert_eq!(mapped.as_bytes(), b"file bytes");
        assert_eq!(dir.as_deref(), path.parent());
        assert!(builder.payload.is_none());
        #[cfg(target_os = "windows")]
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err());
        drop(mapped);
        std::fs::write(&path, b"released").unwrap();
    }

    #[test]
    fn data_directory_override_and_preparation_precede_storage() {
        let base = std::env::temp_dir().join(format!(
            "sk-data-dir-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let configured = base.join("configured");
        let overridden = base.join("override");
        assert_eq!(
            resolve_data_dir(Some(configured.clone()), None).unwrap(),
            resolve_data_dir(None, Some(configured.clone().into_os_string())).unwrap(),
            "Builder and environment directories reach launch with the same effective profile"
        );
        assert_eq!(
            resolve_data_dir(
                Some(configured.clone()),
                Some(overridden.clone().into_os_string())
            )
            .unwrap(),
            Some(overridden)
        );
        assert_eq!(
            resolve_data_dir(Some(configured.clone()), Some("".into())).unwrap(),
            Some(configured.clone())
        );
        assert_eq!(resolve_data_dir(None, None).unwrap(), None);
        assert!(resolve_data_dir(Some(PathBuf::from("relative")), None).is_err());
        assert!(prepare_directory(None, Some(Box::new(|_| Ok(())))).is_err());
        let refused = base.join("refused");
        assert!(prepare_directory(
            Some(&refused),
            Some(Box::new(|_| Err("migration refused".into())))
        )
        .is_err());
        assert!(!refused.exists());
        prepare_directory(
            Some(&configured),
            Some(Box::new(|path| {
                assert!(!path.exists());
                std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
                std::fs::write(path.join("prepared"), "profile").map_err(|e| e.to_string())
            })),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(configured.join("prepared")).unwrap(),
            "profile"
        );
        std::fs::remove_file(configured.join("prepared")).unwrap();
        std::fs::remove_dir(configured).unwrap();
        std::fs::remove_dir(base).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn appkit_rejects_worker_entry_before_startup_state_changes() {
        std::thread::spawn(|| {
            assert!(matches!(
                require_main_thread(),
                Err(Error::MainThreadRequired)
            ));
            assert!(matches!(
                Builder::new().spawn(),
                Err(Error::MainThreadRequired)
            ));
            assert!(matches!(
                Builder::new().run_on_main_thread(|_| 0),
                Err(Error::MainThreadRequired)
            ));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn setup_receives_installed_context_once_and_propagates_failure() {
        let called = Arc::new(AtomicUsize::new(0));
        let observed = called.clone();
        let hook = SetupHook(Mutex::new(Some(Box::new(move |ctx| {
            assert_eq!(
                ctx.storage_dir().ok(),
                HostContext::installed(None).storage_dir().ok()
            );
            observed.fetch_add(1, Ordering::SeqCst);
            Err("bootstrap refused".into())
        }))));
        assert_eq!(
            hook.run(&HostContext::installed(None)),
            Err("bootstrap refused".into())
        );
        assert!(hook.run(&HostContext::installed(None)).is_ok());
        assert_eq!(called.load(Ordering::SeqCst), 1);
        let panic = SetupHook(Mutex::new(Some(Box::new(|_| panic!("plugin panic")))));
        assert!(panic.run(&HostContext::installed(None)).is_err());
    }

    // One test, because the queue is the process's.
    #[test]
    #[allow(deprecated)]
    fn replies_settle_once_and_a_dropped_one_rejects() {
        drain_queue();
        Reply {
            token: 7,
            settled: false,
        }
        .resolve(r#"{"a":1}"#);
        Reply {
            token: 8,
            settled: false,
        }
        .resolve("not json");
        Reply {
            token: 9,
            settled: false,
        }
        .reject("nope");
        drop(Reply {
            token: 10,
            settled: false,
        });
        let got = drain_queue();
        assert_eq!(got[0], (7, true, r#"{"a":1}"#.to_string()));
        assert_eq!(got[1].0, 8);
        assert!(!got[1].1);
        assert_eq!(got[2], (9, false, "nope".to_string()));
        assert_eq!(got[3].0, 10);
        assert!(!got[3].1);

        let h = Handle { _private: () };
        assert_eq!(h.emit("x", "{bad"), Err(EmitError::NotJson));
        h.emit("status", r#"{"online":true}"#).unwrap();
        assert_eq!(
            drain_queue()[0].2,
            r#"{"event":"status","data":{"online":true}}"#
        );

        // Here rather than in a test of its own: an exited app refuses the events above.
        let wait = || h.wait_ready_timeout(Duration::from_millis(1));
        assert!(matches!(wait(), Err(WaitError::TimedOut)));
        LIFECYCLE.lock().unwrap().exit = Some(Exit {
            clean: false,
            summary: "failed".into(),
            exit_code: 1,
        });
        assert!(matches!(wait(), Err(WaitError::Exited(exit)) if exit.exit_code == 1));
        LIFECYCLE.lock().unwrap().ready = true;
        assert!(wait().is_ok());
        *LIFECYCLE.lock().unwrap() = Lifecycle {
            ready: false,
            exit: None,
        };
    }
}
