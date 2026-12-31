use serde_json::{json, Value};

pub(crate) fn distribution(ns: &[u64]) -> Value {
    let mut sorted = ns.to_vec();
    sorted.sort_unstable();
    let percentile = |p: usize| sorted.get((sorted.len() * p).div_ceil(100).saturating_sub(1));
    json!({
        "count": ns.len(), "total": ns.iter().sum::<u64>(),
        "p50": percentile(50), "p95": percentile(95), "p99": percentile(99),
        "max": sorted.last(),
    })
}

#[cfg(windows)]
pub(crate) fn process_memory() -> Value {
    use sk_windows::raw::{GetCurrentProcess, HANDLE};
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        faults: u32,
        peak_resident: usize,
        resident: usize,
        quotas: [usize; 4],
        commit: usize,
        peak_commit: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: HANDLE, info: *mut Counters, size: u32) -> i32;
    }
    let mut c = Counters {
        size: size_of::<Counters>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo handle stays valid and c matches PROCESS_MEMORY_COUNTERS.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.size) };
    assert_ne!(ok, 0);
    json!({
        "reserved_uncommitted": crate::engine::Image::reserved_uncommitted_bytes(),
        "resident": c.resident, "peak_resident": c.peak_resident,
        "commit": c.commit, "peak_commit": c.peak_commit,
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn process_memory() -> Value {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let bytes = |key: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(key))?;
        Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
    };
    json!({
        "resident": bytes("VmRSS:"), "peak_resident": bytes("VmHWM:"),
        "virtual": bytes("VmSize:"),
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn process_memory() -> Value {
    Value::Null
}
