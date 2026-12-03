//! What `context()` and `debugIds()` answer: the machine, the app and the engine, read once where
//! they cannot change.

use std::sync::OnceLock;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// The renderer's adapter, as the primary window first reports it.
pub(crate) struct Gpu {
    pub name: String,
    pub vendor: String,
    pub driver: String,
    pub software: bool,
}

static GPU: OnceLock<Gpu> = OnceLock::new();

pub(crate) fn set_gpu(gpu: Gpu) {
    let _ = GPU.set(gpu);
}

/// The UUID `sk publish` writes into `symbols/` for a script: the first 16 bytes of its SHA-256 as a
/// version 4 UUID.
pub(super) fn debug_id(script: &[u8]) -> String {
    let digest = Sha256::digest(script);
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).to_string()
}

pub(super) fn app_debug_id() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| {
        let script = crate::payload::get()?.payload.script()?;
        Some(debug_id(script.as_bytes()))
    })
    .as_deref()
}

fn payload_hash() -> Option<&'static str> {
    static HASH: OnceLock<Option<String>> = OnceLock::new();
    HASH.get_or_init(|| crate::payload::get().map(|l| crate::payload::pack_id(&l.payload)))
        .as_deref()
}

/// Lines of `sk://app.prod.js` in the native image's input, while the app runs from it.
pub(super) fn aot_app_lines() -> Option<(u32, u32)> {
    #[cfg(feature = "native-aot")]
    if crate::stdlib::runtime::app_native() {
        let offset = crate::native_aot::source_line_offset()?;
        let lines = crate::payload::get()?.payload.script()?.lines().count() as u32;
        return Some((offset, lines.max(1)));
    }
    None
}

struct Machine {
    cpu: Option<String>,
    memory: Option<u64>,
}

fn machine() -> &'static Machine {
    static MACHINE: OnceLock<Machine> = OnceLock::new();
    MACHINE.get_or_init(|| Machine {
        cpu: platform::cpu()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty()),
        memory: platform::memory(),
    })
}

/// Everything but `culture`, which the caller reads from the engine.
pub(super) fn context(start_ms: u64) -> Value {
    let os = crate::stdlib::os::summary();
    let mut os_ctx = Map::new();
    os_ctx.insert("name".into(), json!(os.name));
    os_ctx.insert("version".into(), json!(os.version));
    if let Some(kernel) = os.kernel {
        os_ctx.insert("kernelVersion".into(), json!(kernel));
    }

    let mut device = Map::new();
    device.insert("arch".into(), json!(os.arch));
    if let Some(cpu) = &machine().cpu {
        device.insert("cpu".into(), json!(cpu));
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    device.insert("cores".into(), json!(cores));
    if let Some(memory) = machine().memory {
        device.insert("memory".into(), json!(memory));
    }
    let (width, height, scale) = crate::window::screen();
    if width > 0.0 && height > 0.0 {
        device.insert(
            "screen".into(),
            json!({ "width": width, "height": height, "scale": scale }),
        );
    }

    let loaded = crate::payload::get();
    let name = loaded
        .map(|l| l.meta.product_name.clone())
        .filter(|n| !n.is_empty())
        .or_else(crate::boot_mode::app_name)
        .unwrap_or_default();
    let mut app = Map::new();
    app.insert("name".into(), json!(name));
    app.insert(
        "version".into(),
        json!(crate::boot_mode::app_version().unwrap_or_else(|| "0.0.0".into())),
    );
    app.insert("startTime".into(), json!(start_ms));
    if let Some(hash) = payload_hash() {
        app.insert("build".into(), json!(hash));
    }

    let engine = if crate::stdlib::runtime::app_native() {
        "aot"
    } else {
        "jit"
    };
    let mut out = Map::new();
    out.insert("os".into(), Value::Object(os_ctx));
    out.insert("device".into(), Value::Object(device));
    if let Some(gpu) = GPU.get() {
        let mut g = Map::new();
        g.insert("name".into(), json!(gpu.name));
        if !gpu.vendor.is_empty() {
            g.insert("vendor".into(), json!(gpu.vendor));
        }
        if !gpu.driver.is_empty() {
            g.insert("driver".into(), json!(gpu.driver));
        }
        g.insert("software".into(), json!(gpu.software));
        out.insert("gpu".into(), Value::Object(g));
    }
    out.insert("app".into(), Value::Object(app));
    out.insert(
        "runtime".into(),
        json!({
            "version": env!("SK_PKG_VERSION"),
            "edition": crate::embed::edition(),
            "engine": engine,
        }),
    );
    Value::Object(out)
}

#[cfg(target_os = "windows")]
mod platform {
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
    }

    pub(super) fn cpu() -> Option<String> {
        windows_registry::LOCAL_MACHINE
            .open(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
            .ok()?
            .get_string("ProcessorNameString")
            .ok()
    }

    pub(super) fn memory() -> Option<u64> {
        // SAFETY: a plain struct the call fills, its length set as the API requires.
        unsafe {
            let mut status: MemoryStatusEx = std::mem::zeroed();
            status.length = std::mem::size_of::<MemoryStatusEx>() as u32;
            (GlobalMemoryStatusEx(&mut status) != 0).then_some(status.total_phys)
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    fn sysctl(name: &std::ffi::CStr, out: &mut [u8]) -> Option<usize> {
        let mut len = out.len();
        // SAFETY: `out` is writable for `len` bytes; the call writes at most that many.
        let read = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                out.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (read == 0).then_some(len.min(out.len()))
    }

    pub(super) fn cpu() -> Option<String> {
        let mut buffer = [0u8; 128];
        let len = sysctl(c"machdep.cpu.brand_string", &mut buffer)?;
        let end = buffer[..len].iter().position(|&b| b == 0).unwrap_or(len);
        Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
    }

    pub(super) fn memory() -> Option<u64> {
        let mut buffer = [0u8; 8];
        (sysctl(c"hw.memsize", &mut buffer)? == 8).then(|| u64::from_ne_bytes(buffer))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    fn field(file: &str, key: &str) -> Option<String> {
        std::fs::read_to_string(file)
            .ok()?
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                (name.trim() == key).then(|| value.trim().to_string())
            })
    }

    pub(super) fn cpu() -> Option<String> {
        field("/proc/cpuinfo", "model name").or_else(|| field("/proc/cpuinfo", "Model"))
    }

    pub(super) fn memory() -> Option<u64> {
        let kb = field("/proc/meminfo", "MemTotal")?;
        kb.trim_end_matches("kB")
            .trim()
            .parse::<u64>()
            .ok()
            .map(|kb| kb * 1024)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_debug_id_is_the_one_sk_publish_writes() {
        assert_eq!(
            super::debug_id(b"console.log(1);\n"),
            "b603d946-eb2b-496c-a4ec-f65c223daff6"
        );
    }
}
