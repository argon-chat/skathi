//! Which GPU the renderer draws with.

use std::sync::RwLock;

/// Which kind of GPU a program wants its windows drawn on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GpuPreference {
    /// The system's choice. On Windows, the first GPU in DXGI's order, which follows the user's
    /// per-app graphics setting.
    #[default]
    Default,
    /// The GPU that uses the least power: the integrated one on a hybrid laptop.
    LowPower,
    /// The fastest GPU: the discrete one on a hybrid laptop.
    HighPerformance,
    /// The adapter with this [`GpuAdapter::luid`]. Windows only; the default elsewhere.
    Adapter(u64),
}

/// The GPU to look for, from the program or from the person starting it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuChoice {
    /// What the program prefers.
    Preference(GpuPreference),
    /// A place in the list of adapters. Windows only.
    Index(u32),
    /// A part of the adapter's name, in lower case; `warp` is Windows' software renderer.
    Name(String),
}

impl GpuChoice {
    /// What `SK_ADAPTER` or `--sk-adapter` asks for: an index below 100 or a part of a name, which
    /// may be a model's number.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        Some(match text.parse() {
            Ok(index) if index < 100 => Self::Index(index),
            _ => Self::Name(text.to_lowercase()),
        })
    }
}

/// What a [`GpuAdapter`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GpuAdapterKind {
    /// A GPU with memory of its own.
    Discrete,
    /// A GPU that shares the processor's memory.
    Integrated,
    /// A renderer on the CPU, such as WARP.
    Software,
}

/// A GPU, or a software renderer, of this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuAdapter {
    /// Its place in the list, which `--sk-adapter` and `SK_ADAPTER` take.
    pub index: u32,
    /// The driver's name for it.
    pub name: String,
    /// Discrete, integrated or software.
    pub kind: GpuAdapterKind,
    /// The PCI vendor: `0x10de` NVIDIA, `0x1002` AMD, `0x8086` Intel.
    pub vendor_id: u32,
    /// The PCI device, among its vendor's.
    pub device_id: u32,
    /// Windows' `AdapterLuid`, `HighPart << 32 | LowPart`. It lasts until the machine restarts or
    /// the driver is replaced: a saved setting should hold the name and the ids instead.
    pub luid: u64,
    /// Memory only the GPU uses, in bytes.
    pub dedicated_memory: u64,
    /// System memory the GPU may use, in bytes.
    pub shared_memory: u64,
}

/// The adapter the renderer draws with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveGpuAdapter {
    /// The adapter in use.
    pub adapter: GpuAdapter,
    /// Why it is not the one asked for, when it is not.
    pub fallback: Option<String>,
}

static CHOICE: RwLock<Option<GpuChoice>> = RwLock::new(None);

/// The GPU to make the renderer's device on. Set it before the platform starts.
pub fn set_gpu_choice(choice: GpuChoice) {
    *CHOICE.write().unwrap_or_else(|error| error.into_inner()) = Some(choice);
}

/// What [`set_gpu_choice`] set, or else what `SK_ADAPTER` asks for.
pub fn gpu_choice() -> GpuChoice {
    CHOICE
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
        .or_else(|| GpuChoice::parse(&std::env::var("SK_ADAPTER").ok()?))
        .unwrap_or(GpuChoice::Preference(GpuPreference::Default))
}
