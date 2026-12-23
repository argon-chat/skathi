//! What is decided about the GPU before the renderer makes its device: the adapter, and the
//! debugging tools of [`Builder::gpu_debug`](crate::embed::Builder::gpu_debug).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use gpui::gpu_adapter::{set_gpu_choice, GpuChoice, GpuPreference};

fn preference(name: &str) -> Option<GpuPreference> {
    match name {
        "default" => Some(GpuPreference::Default),
        "low-power" => Some(GpuPreference::LowPower),
        "high-performance" => Some(GpuPreference::HighPerformance),
        _ => None,
    }
}

/// `--sk-adapter` decides over `SK_ADAPTER`, that over the embedder, the embedder over the app.
fn choose(
    flag: Option<&str>,
    from_env: Option<&str>,
    pinned: Option<GpuPreference>,
    configured: Option<&str>,
) -> GpuChoice {
    flag.and_then(GpuChoice::parse)
        .or_else(|| from_env.and_then(GpuChoice::parse))
        .unwrap_or_else(|| {
            let preference = pinned.or_else(|| configured.and_then(preference));
            GpuChoice::Preference(preference.unwrap_or_default())
        })
}

/// Before the platform starts: the renderer makes its device with the first window.
pub(crate) fn choose_adapter() {
    set_gpu_choice(choose(
        sk_desktop::args::process().host.adapter.as_deref(),
        std::env::var("SK_ADAPTER").ok().as_deref(),
        crate::embed::pinned_gpu_preference(),
        crate::boot_mode::gpu().as_deref(),
    ));
}

/// GPU debugging tools for this launch, for [`Builder::gpu_debug`](crate::embed::Builder::gpu_debug).
/// All of them are Windows tools; elsewhere they are reported as unavailable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuDebug {
    layer: bool,
    gpu_validation: bool,
    capture: Option<PathBuf>,
}

impl GpuDebug {
    /// Nothing turned on.
    pub fn new() -> Self {
        Self::default()
    }

    /// Turns on the Direct3D 12 debug layer for the whole process. It comes with Windows' optional
    /// feature "Graphics Tools". Its messages go to the debugger and to `log` as `d3d12`; on
    /// Windows 10 as `wgpu_hal`, while a wgpu device is alive.
    pub fn debug_layer(mut self, on: bool) -> Self {
        self.layer = on;
        self
    }

    /// Also checks shaders and resource states as the GPU runs them. Turns the debug layer on.
    /// Everything draws several times slower.
    pub fn gpu_validation(mut self, on: bool) -> Self {
        self.gpu_validation = on;
        self
    }

    /// Loads RenderDoc's `renderdoc.dll` or PIX's `WinPixGpuCapturer.dll` from this absolute path.
    pub fn capture_library(mut self, path: impl Into<PathBuf>) -> Self {
        self.capture = Some(path.into());
        self
    }
}

/// The frame capture tool in this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GpuCaptureTool {
    /// `wgpu::Device::start_graphics_debugger_capture` starts a capture.
    RenderDoc,
    /// PIX attaches to the process, or the program calls the PIX event runtime.
    Pix,
}

/// Why a tool of [`GpuDebug`] is not there.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GpuToolError {
    /// Nobody asked for it.
    NotRequested,
    /// It was asked for and could not be turned on; the message says why.
    Unavailable(String),
}

impl std::fmt::Display for GpuToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRequested => f.write_str("it was not asked for; use Builder::gpu_debug"),
            Self::Unavailable(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for GpuToolError {}

struct Tools {
    layer: Result<(), GpuToolError>,
    #[cfg_attr(not(all(windows, feature = "webgpu")), allow(dead_code))]
    gpu_validation: bool,
    capture: Result<GpuCaptureTool, GpuToolError>,
}

static TOOLS: OnceLock<Tools> = OnceLock::new();

/// Must run before anything makes a D3D12 device: the debug layer removes a device it did not see
/// made, and a capture library records only devices made after it.
pub(crate) fn turn_on(debug: &GpuDebug) {
    TOOLS.get_or_init(|| {
        let capture = capture(debug.capture.as_deref());
        let layer = if debug.layer || debug.gpu_validation {
            platform::enable_debug_layer(debug.gpu_validation).map_err(GpuToolError::Unavailable)
        } else {
            Err(GpuToolError::NotRequested)
        };
        Tools {
            gpu_validation: debug.gpu_validation && layer.is_ok(),
            layer,
            capture,
        }
    });
}

/// Which capture tool can record this process, or why none can.
pub fn gpu_capture() -> Result<GpuCaptureTool, GpuToolError> {
    TOOLS
        .get()
        .map_or(Err(GpuToolError::NotRequested), |tools| {
            tools.capture.clone()
        })
}

/// Whether the Direct3D 12 debug layer is on, or why it is not.
pub fn gpu_debug_layer() -> Result<(), GpuToolError> {
    TOOLS
        .get()
        .map_or(Err(GpuToolError::NotRequested), |tools| tools.layer.clone())
}

/// The flags of an instance that joins `renderer` under the debug layer. wgpu reports the layer's
/// messages only where the renderer, without `ID3D12InfoQueue1`, does not.
#[cfg(all(windows, feature = "webgpu"))]
pub(crate) fn wgpu_flags(
    renderer: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
) -> wgpu::InstanceFlags {
    use windows::{core::Interface, Win32::Graphics::Direct3D12::ID3D12InfoQueue1};
    let Some(tools) = TOOLS.get().filter(|tools| tools.layer.is_ok()) else {
        return wgpu::InstanceFlags::empty();
    };
    let mut flags = wgpu::InstanceFlags::DEBUG;
    if renderer.cast::<ID3D12InfoQueue1>().is_err() {
        flags |= wgpu::InstanceFlags::VALIDATION;
        if tools.gpu_validation {
            flags |= wgpu::InstanceFlags::GPU_BASED_VALIDATION;
        }
    }
    flags
}

const LIBRARIES: [(&str, GpuCaptureTool); 2] = [
    ("renderdoc.dll", GpuCaptureTool::RenderDoc),
    ("WinPixGpuCapturer.dll", GpuCaptureTool::Pix),
];

/// A tool that started this process has already put its library there.
fn capture(library: Option<&Path>) -> Result<GpuCaptureTool, GpuToolError> {
    let loaded = library.map(|path| load(path).map_err(GpuToolError::Unavailable));
    match loaded {
        Some(Ok(tool)) => Ok(tool),
        failed => LIBRARIES
            .into_iter()
            .find(|(name, _)| platform::is_loaded(name))
            .map(|(_, tool)| tool)
            .ok_or_else(|| match failed {
                Some(Err(error)) => error,
                _ => GpuToolError::NotRequested,
            }),
    }
}

fn load(path: &Path) -> Result<GpuCaptureTool, String> {
    let name = path.file_name().and_then(|name| name.to_str());
    let tool = LIBRARIES
        .into_iter()
        .find(|(library, _)| name.is_some_and(|name| name.eq_ignore_ascii_case(library)))
        .map(|(_, tool)| tool);
    let shown = path.display();
    let Some(tool) = tool else {
        return Err(format!(
            "{shown} is not a capture library: name renderdoc.dll or WinPixGpuCapturer.dll"
        ));
    };
    if !path.is_absolute() {
        return Err(format!("{shown} is not an absolute path"));
    }
    platform::load(path).map_err(|error| format!("{shown} could not be loaded: {error}"))?;
    Ok(tool)
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    use windows::core::{Interface, HSTRING};
    use windows::Win32::Graphics::Direct3D12::{D3D12GetDebugInterface, ID3D12Debug, ID3D12Debug1};
    use windows::Win32::System::LibraryLoader::{
        GetModuleHandleW, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    };

    pub fn enable_debug_layer(gpu_validation: bool) -> Result<(), String> {
        let mut debug: Option<ID3D12Debug> = None;
        // SAFETY: an out-pointer to a live option.
        let found = unsafe { D3D12GetDebugInterface(&mut debug) };
        let debug = match (found, debug) {
            (Ok(()), Some(debug)) => debug,
            (found, _) => {
                let error = found.err().map(|e| format!(" ({e})")).unwrap_or_default();
                return Err(format!(
                    "the Direct3D 12 debug layer is not installed{error}: add the optional \
                     feature \"Graphics Tools\" in Windows settings"
                ));
            }
        };
        // SAFETY: called before this process makes a D3D12 device.
        unsafe {
            debug.EnableDebugLayer();
            if gpu_validation {
                debug
                    .cast::<ID3D12Debug1>()
                    .map_err(|e| format!("GPU-based validation is not available ({e})"))?
                    .SetEnableGPUBasedValidation(true);
            }
        }
        Ok(())
    }

    pub fn is_loaded(name: &str) -> bool {
        // SAFETY: a null-terminated name; the handle is not used.
        unsafe { GetModuleHandleW(&HSTRING::from(name)) }.is_ok()
    }

    /// The library stays loaded until the process ends.
    pub fn load(path: &Path) -> Result<(), String> {
        // SAFETY: the program names a library to run in its own process.
        unsafe {
            LoadLibraryExW(
                &HSTRING::from(path),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        }
        .map(drop)
        .map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn enable_debug_layer(_gpu_validation: bool) -> Result<(), String> {
        Err("the Direct3D 12 debug layer exists only on Windows".into())
    }

    pub fn is_loaded(_name: &str) -> bool {
        false
    }

    pub fn load(_path: &std::path::Path) -> Result<(), String> {
        Err("capture libraries are loaded only on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launch_decides_over_the_embedder_and_the_app() {
        use GpuPreference::*;
        let warp = GpuChoice::Name("warp".into());
        let low = Some(LowPower);
        let high = Some("high-performance");
        assert_eq!(
            choose(Some("1"), Some("WARP"), low, high),
            GpuChoice::Index(1)
        );
        assert_eq!(choose(Some(" "), Some("WARP"), low, high), warp);
        assert_eq!(
            choose(None, Some(""), low, high),
            GpuChoice::Preference(LowPower)
        );
        assert_eq!(
            choose(None, None, None, high),
            GpuChoice::Preference(HighPerformance)
        );
        assert_eq!(
            choose(None, None, Some(Default), high),
            GpuChoice::Preference(Default)
        );
        assert_eq!(
            choose(None, None, None, Some("bogus")),
            GpuChoice::Preference(Default)
        );
    }

    #[test]
    fn only_a_capture_library_named_in_full_is_loaded() {
        let system = std::env::temp_dir().join("kernel32.dll");
        assert!(load(&system).is_err());
        assert!(load(Path::new("renderdoc.dll")).is_err());
        assert!(load(&std::env::temp_dir().join("sk-none/RenderDoc.dll")).is_err());
    }
}
