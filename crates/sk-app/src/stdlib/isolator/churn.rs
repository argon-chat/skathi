use super::*;
use sk_runtime::JsRuntime;
#[cfg(target_os = "macos")]
use std::process::Command;

#[cfg(target_os = "macos")]
fn output(program: &str, args: &[&str]) -> String {
    let result = Command::new(program).args(args).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn counters() -> (usize, i64) {
    let pid = std::process::id();
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: the snapshot stays open through enumeration and entry has the size the API expects.
        let threads = unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
            let mut item = Process32FirstW(snapshot, &mut entry);
            while item.is_ok() && entry.th32ProcessID != pid {
                item = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot).unwrap();
            item.unwrap();
            entry.cntThreads as usize
        };
        (
            threads,
            crate::gc::process_counters().unwrap().private_usage as i64,
        )
    }
    #[cfg(target_os = "linux")]
    {
        let threads = std::fs::read_dir(format!("/proc/{pid}/task"))
            .unwrap()
            .count();
        let memory = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
        // Each guest process has no forked children. Anonymous includes private copy-on-write pages,
        // even in file mappings. Clean executable pages change ownership when a sibling exits.
        let bytes = memory
            .lines()
            .filter_map(|line| {
                let (field, value) = line.split_once(':')?;
                matches!(field, "Anonymous" | "Swap" | "Private_Hugetlb").then(|| {
                    value
                        .split_whitespace()
                        .next()
                        .unwrap()
                        .parse::<i64>()
                        .unwrap()
                        * 1024
                })
            })
            .sum();
        assert!(bytes > 0);
        (threads, bytes)
    }
    #[cfg(target_os = "macos")]
    {
        let pid = pid.to_string();
        let threads = output("ps", &["-M", "-p", &pid, "-o", "pid="])
            .lines()
            .count();
        use mach2::{task_info::task_vm_info, vm_types::natural_t};
        let (info, count) = crate::gc::task_vm_info().unwrap();
        assert!(
            count as usize * size_of::<natural_t>()
                >= std::mem::offset_of!(task_vm_info, phys_footprint) + 8
        );
        let bytes = info.phys_footprint as i64;
        (threads, bytes)
    }
}

fn collect_and_pump(rt: &JsRuntime) {
    // Native finalizers enqueue work for the app's next pump.
    // SAFETY: the live context belongs to this thread and its current task has returned.
    unsafe { redjs::glue::rjs_release_memory(rt.ctx().raw()) };
    rt.pump(redjs::web::PUMP_MICROTASKS | redjs::web::PUMP_TIMERS);
}

fn collect(rt: &JsRuntime) {
    for _ in 0..3 {
        collect_and_pump(rt);
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn trim_allocators() {
    unsafe extern "C" {
        fn mi_collect(force: bool);
    }
    // SAFETY: this is the calling thread's allocator and all agent threads own their heaps.
    unsafe {
        mi_collect(true);
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: glibc trims free pages from its process-wide arenas and retains all live allocations.
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(windows)]
    trim_process_heaps();
}

#[cfg(windows)]
fn trim_process_heaps() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    use windows::Win32::System::SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    };
    let options = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: the null heap selects this process's heaps and the options match the information class.
    unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some((&raw const options).cast()),
            size_of_val(&options),
        )
        .unwrap();
    }
}

fn snapshot(rt: &JsRuntime, threads: Option<usize>) -> (usize, i64) {
    collect(rt);
    // Background pools retire independently of the VM threads. Release their unused pages at idle.
    // Linux JSC retires the helper pool after 10 s and the prefault thread after two idle periods.
    let idle_time = Duration::from_secs(if cfg!(target_os = "linux") { 25 } else { 90 });
    let start = Instant::now();
    let mut lowest = usize::MAX;
    let mut trimmed = false;
    loop {
        let sample = counters();
        if start.elapsed() >= Duration::from_secs(5) {
            lowest = lowest.min(sample.0);
            let idle = threads.unwrap_or(lowest);
            if start.elapsed() >= idle_time && sample.0 == idle {
                if trimmed {
                    return sample;
                }
                trim_allocators();
                trimmed = true;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(240),
            "idle thread count did not match {threads:?}: last {sample:?}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn run_batch(rt: &JsRuntime, kind: &str, count: usize) {
    let c = rt.ctx();
    let promise = c.eval(&format!("churn('{kind}',{count})")).unwrap();
    c.protect(promise);
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        let (state, result) = c.promise_info(promise).unwrap();
        match state {
            1 => break,
            2 => panic!("{}", c.to_rust_string(result).unwrap_or_default()),
            _ => {}
        }
        assert!(Instant::now() < deadline, "{kind} churn did not finish");
        rt.pump(
            redjs::web::PUMP_MICROTASKS
                | redjs::web::PUMP_TIMERS
                | redjs::web::PUMP_CHECKPOINT_PER_TASK,
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    c.unprotect(promise);
    collect_and_pump(rt);
}

fn run_thousand(rt: &JsRuntime, kind: &str) {
    // Fixed collection intervals give the app's native audio graph the same high-water mark in every block.
    let batch = if kind == "worklet" { 10 } else { 100 };
    for _ in 0..(1000 / batch) {
        run_batch(rt, kind, batch);
    }
}

fn agent_lifetimes(kind: &str, setup: impl FnOnce()) {
    if std::env::var("SKATHI_CHURN_GUEST").as_deref() != Ok(kind) {
        let test = std::thread::current();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test.name().unwrap(), "--exact", "--ignored", "--nocapture"])
            .env("SKATHI_CHURN_GUEST", kind)
            // Measure allocations in base pages, independently of transparent huge-page promotion.
            .env("MIMALLOC_ALLOW_THP", "0")
            .status()
            .unwrap();
        assert!(status.success(), "{kind} churn exited with {status}");
        return;
    }
    setup();
    JsRuntime::init();
    JsRuntime::with(|rt| {
        let c = rt.ctx();
        unsafe {
            let std = new_object(c.raw(), UNDEF);
            binding::install(c.raw(), std);
            c.global_set(
                "isolator",
                Value(get(c.raw(), get(c.raw(), std, "isolator"), "isolator")),
            )
            .unwrap();
        }
        c.eval(include_str!(
            "../../../../../packages/test/apps/isolator/churn.js"
        ))
        .unwrap();
        // A fixed byte budget over a longer interval separates page residency from a per-VM leak.
        let (default_blocks, byte_limit) = if cfg!(target_os = "linux") && kind != "worklet" {
            (10, 1536 * 1024)
        } else {
            (1, 4 * 1024 * 1024)
        };
        let blocks = std::env::var("SKATHI_CHURN_BLOCKS")
            .map_or(default_blocks, |s| s.parse::<usize>().unwrap());
        assert!(blocks > 0);
        // The app's audio graph reaches its steady private footprint over the first 10,000 processors.
        let warmup_blocks = if kind == "worklet" { 10 } else { 1 };
        for _ in 0..warmup_blocks {
            run_thousand(rt, kind);
        }
        let slots = redjs::trampoline::slots_used();
        let (baseline_threads, baseline_bytes) = snapshot(rt, None);
        println!("{kind} baseline {baseline_threads} threads and {baseline_bytes} private bytes");
        let mut growth_samples = Vec::new();
        for block in 1..=blocks {
            run_thousand(rt, kind);
            if block == 1 || block == blocks {
                let (threads, bytes) = snapshot(rt, Some(baseline_threads));
                let growth = bytes - baseline_bytes;
                println!("{kind} after {} cycles: private bytes {baseline_bytes} -> {bytes}, delta {growth}, threads {baseline_threads} -> {threads}, callback slots {slots} -> {}", block * 1000, redjs::trampoline::slots_used());
                assert_eq!(threads, baseline_threads, "{kind} threads");
                assert_eq!(
                    redjs::trampoline::slots_used(),
                    slots,
                    "{kind} callback slots"
                );
                growth_samples.push(growth);
            } else {
                collect(rt);
                trim_allocators();
                println!("{kind} after {} cycles: {:?}", block * 1000, counters());
            }
        }
        for growth in growth_samples {
            assert!(
                growth <= byte_limit,
                "{kind} private bytes grew by {growth} (limit {byte_limit})"
            );
        }
    });
}

#[test]
#[ignore = "the end-to-end spec runs each churn workload in its own process"]
fn isolate_lifetimes() {
    agent_lifetimes("isolate", || {});
}

#[test]
#[ignore = "the end-to-end spec runs each churn workload in its own process"]
fn worker_lifetimes() {
    agent_lifetimes("worker", || {});
}

#[cfg(feature = "audio")]
#[test]
#[ignore = "the end-to-end spec runs each churn workload in its own process"]
fn worklet_lifetimes() {
    use redjs::webapi::audio::{
        set_output_backend, OutputBackend, OutputOpen, OutputRequest, OutputStream, Renderer,
    };

    // Opening the physical device also starts driver-owned threads with independent idle timers.
    struct Sink;
    struct Stream(Renderer);
    impl OutputStream for Stream {
        fn poll(&mut self) -> Result<(), String> {
            self.0.render(&mut [0.0; 256], 2, 128);
            Ok(())
        }
    }
    impl OutputBackend for Sink {
        fn object_model(&self) -> &'static str {
            "stereo"
        }
        fn open(&self, request: &OutputRequest, renderer: Renderer) -> Result<OutputOpen, String> {
            Ok(OutputOpen {
                stream: Box::new(Stream(renderer)),
                sample_rate: request.sample_rate.unwrap_or(48_000),
                channels: 2,
                channel_mask: 3,
                max_block_frames: 128,
                max_objects: 0,
                label: "stereo".into(),
            })
        }
    }
    agent_lifetimes("worklet", || {
        assert!(set_output_backend(std::sync::Arc::new(Sink)));
    });
}
