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
    #[cfg(windows)]
    {
        let threads = win::list().iter().filter(|t| !t.system).count();
        (
            threads,
            crate::gc::process_counters().unwrap().private_usage as i64,
        )
    }
    #[cfg(target_os = "linux")]
    {
        let threads = std::fs::read_dir("/proc/self/task").unwrap().count();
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
        let pid = std::process::id().to_string();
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

/// Each thread of this process by name, or by the module its start address is in.
fn threads() -> Vec<String> {
    #[cfg(windows)]
    {
        win::list()
            .into_iter()
            .map(|t| {
                let system = if t.system { " (system)" } else { "" };
                format!("{} {:?} {}{system}", t.id, t.name, t.module)
            })
            .collect()
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|t| {
                let t = t.ok()?;
                let comm = std::fs::read_to_string(t.path().join("comm")).ok()?;
                Some(format!(
                    "{} {}",
                    t.file_name().to_string_lossy(),
                    comm.trim()
                ))
            })
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        Vec::new()
    }
}

/// Threads that start in ntdll are the system's own (thread-pool and loader workers): it starts
/// and retires them on its own schedule, whoever queued the work, so the counts leave them out.
#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL, HMODULE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };
    use windows::Win32::System::Threading::{
        GetThreadDescription, OpenThread, THREAD_QUERY_INFORMATION,
    };

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationThread(
            thread: HANDLE,
            class: u32,
            info: *mut c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
    }

    pub struct Thread {
        pub id: u32,
        pub name: String,
        pub module: String,
        pub system: bool,
    }

    /// SAFETY: `thread` is a handle with query access.
    unsafe fn start_of(thread: HANDLE) -> usize {
        const START_ADDRESS: u32 = 9;
        let mut start = 0usize;
        // SAFETY: the buffer is a usize, the size this class writes.
        let status = unsafe {
            NtQueryInformationThread(
                thread,
                START_ADDRESS,
                (&raw mut start).cast(),
                size_of::<usize>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status == 0 {
            start
        } else {
            0
        }
    }

    pub fn list() -> Vec<Thread> {
        let pid = std::process::id();
        let mut out = Vec::new();
        // SAFETY: the snapshot and each thread handle are closed before returning, and the
        // description is freed with LocalFree as GetThreadDescription requires.
        unsafe {
            let ntdll = GetModuleHandleW(w!("ntdll.dll")).unwrap();
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).unwrap();
            let mut entry = THREADENTRY32 {
                dwSize: size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut item = Thread32First(snapshot, &mut entry);
            while item.is_ok() {
                if entry.th32OwnerProcessID == pid {
                    let mut thread = Thread {
                        id: entry.th32ThreadID,
                        name: String::new(),
                        module: String::new(),
                        system: false,
                    };
                    if let Ok(handle) = OpenThread(THREAD_QUERY_INFORMATION, false, thread.id) {
                        if let Ok(name) = GetThreadDescription(handle) {
                            thread.name = name.to_string().unwrap_or_default();
                            let _ = LocalFree(Some(HLOCAL(name.0.cast())));
                        }
                        let start = start_of(handle);
                        let mut module = HMODULE::default();
                        if GetModuleHandleExW(
                            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                                | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            PCWSTR(start as *const u16),
                            &mut module,
                        )
                        .is_ok()
                        {
                            thread.system = module == ntdll;
                            let mut path = [0u16; 260];
                            let n = GetModuleFileNameW(Some(module), &mut path) as usize;
                            let path = String::from_utf16_lossy(&path[..n]);
                            let file = path.rsplit('\\').next().unwrap_or(&path);
                            thread.module = format!("{file}+{:#x}", start - module.0 as usize);
                        }
                        let _ = CloseHandle(handle);
                    }
                    out.push(thread);
                }
                item = Thread32Next(snapshot, &mut entry);
            }
            let _ = CloseHandle(snapshot);
        }
        out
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
        #[cfg(target_os = "macos")]
        fn malloc_zone_pressure_relief(zone: *mut libc::malloc_zone_t, goal: usize) -> usize;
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
    #[cfg(target_os = "macos")]
    // SAFETY: null selects every malloc zone and zero asks each to release all unused pages.
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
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

#[cfg(target_os = "linux")]
fn sweep_idle_pages() {
    unsafe extern "C" {
        fn mi_on_thread_idle();
        fn mi_on_thread_idle_pending() -> bool;
    }
    // mi_collect releases empty pages. The idle sweep also releases free blocks on
    // partially live pages, once a full 100 ms sweep epoch has passed without reuse.
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(110));
        // SAFETY: this thread owns its heaps and has not handed them to the scavenger.
        unsafe {
            mi_on_thread_idle();
            if !mi_on_thread_idle_pending() {
                break;
            }
        }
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
                #[cfg(target_os = "linux")]
                sweep_idle_pages();
                trimmed = true;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(240),
            "idle thread count did not match {threads:?}: last {sample:?}, threads {:?}",
            self::threads()
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[test]
fn exit_with_live_realms() {
    if std::env::var_os("SK_TEST_LIVE_REALM").is_none() {
        let status = crate::stdlib::test_command(std::env::current_exe().unwrap())
            .args([
                std::thread::current().name().unwrap(),
                "--exact",
                "--nocapture",
            ])
            .env("SK_TEST_LIVE_REALM", "1")
            .env("RUST_BACKTRACE", "1")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(23));
        return;
    }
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
        let p = c
            .eval("isolator.create({level:'realm'}).then(i=>i.evaluate('1'))")
            .unwrap();
        c.protect(p);
        for _ in 0..100 {
            rt.pump(redjs::web::PUMP_MICROTASKS | redjs::web::PUMP_TIMERS);
            if c.promise_info(p).unwrap().0 == 1 {
                std::process::exit(23)
            }
        }
        panic!("realm did not answer");
    });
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
        let mut guest = crate::stdlib::test_command(std::env::current_exe().unwrap());
        // Let the idle sweep discard all free blocks instead of caching up to 4 MiB.
        #[cfg(target_os = "linux")]
        if kind == "realm" {
            guest.env("MIMALLOC_PURGE_HOLES_LARGE_FLOOR", "0");
        }
        let status = guest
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
        #[cfg(all(feature = "storages", feature = "indexeddb"))]
        if matches!(kind, "isolate" | "realm") {
            let folder =
                std::env::temp_dir().join(format!("sk-storage-churn-{}", std::process::id()));
            sk_storage::set_storage_folder(&folder, Some(false)).unwrap();
            sk_storage::install(rt, Some(format!("sk-storage-churn-{}", std::process::id())));
            c.global_set("storageChurn", Value(TRUE)).unwrap();
        }
        unsafe {
            let std = new_object(c.raw(), UNDEF);
            binding::install(c.raw(), std);
            let ns = get(c.raw(), std, "isolator");
            c.global_set("isolator", Value(get(c.raw(), ns, "isolator")))
                .unwrap();
            c.global_set("SharedPool", Value(get(c.raw(), ns, "SharedPool")))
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
        #[cfg(all(feature = "storages", feature = "indexeddb"))]
        if matches!(kind, "isolate" | "realm") {
            crate::embed::isolate_partition("churn")
                .unwrap()
                .delete()
                .unwrap();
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
#[ignore = "long-running memory and thread checks run separately in CI"]
fn isolate_lifetimes() {
    agent_lifetimes("isolate", || {});
}

#[test]
#[ignore = "long-running memory and thread checks run separately in CI"]
fn realm_lifetimes() {
    agent_lifetimes("realm", || {});
}

#[test]
#[ignore = "long-running memory and thread checks run separately in CI"]
fn pool_lifetimes() {
    agent_lifetimes("pool-vm", || {});
}

#[test]
#[ignore = "long-running memory and thread checks run separately in CI"]
fn realm_pool_lifetimes() {
    agent_lifetimes("pool-realm", || {});
}

#[test]
#[ignore = "long-running memory and thread checks run separately in CI"]
fn worker_lifetimes() {
    agent_lifetimes("worker", || {});
}

#[cfg(feature = "audio")]
#[test]
#[ignore = "long-running memory and thread checks run separately in CI"]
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
