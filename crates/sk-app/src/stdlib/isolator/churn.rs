use super::*;
use sk_runtime::JsRuntime;
#[cfg(any(windows, target_os = "macos"))]
use std::process::Command;

#[cfg(any(windows, target_os = "macos"))]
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
        let line = output("powershell.exe",&["-NoProfile","-Command",&format!(
            "$p = Get-Process -Id {pid}; Write-Output $p.Threads.Count; Write-Output $p.PrivateMemorySize64")]);
        let mut fields = line.split_whitespace();
        (
            fields.next().unwrap().parse().unwrap(),
            fields.next().unwrap().parse().unwrap(),
        )
    }
    #[cfg(target_os = "linux")]
    {
        let threads = std::fs::read_dir(format!("/proc/{pid}/task"))
            .unwrap()
            .count();
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let bytes = status
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<i64>()
            .unwrap()
            * 1024;
        (threads, bytes)
    }
    #[cfg(target_os = "macos")]
    {
        let pid = pid.to_string();
        let threads = output("ps", &["-M", "-p", &pid, "-o", "pid="])
            .lines()
            .count();
        let bytes = output("ps", &["-p", &pid, "-o", "rss="])
            .trim()
            .parse::<i64>()
            .unwrap()
            * 1024;
        (threads, bytes)
    }
}

fn run(rt: &JsRuntime, kind: &str, count: usize) {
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
    c.gc();
}

#[test]
#[ignore = "the end-to-end spec runs this alone to measure process-wide thread and callback counts"]
fn agent_lifetimes() {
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
        for kind in ["isolate", "worker"] {
            run(rt, kind, 30);
            std::thread::sleep(Duration::from_secs(2));
            let slots = redjs::trampoline::slots_used();
            let (before, base_bytes) = counters();
            run(rt, kind, 1000);
            let deadline = Instant::now() + Duration::from_secs(60);
            let (threads, bytes) = loop {
                let snapshot = counters();
                if snapshot.0 == before || Instant::now() >= deadline {
                    break snapshot;
                }
                std::thread::sleep(Duration::from_millis(250));
            };
            let after_slots = redjs::trampoline::slots_used();
            println!("{kind}: slots {slots} -> {after_slots}, threads {before} -> {threads}, {base_bytes} -> {bytes} bytes, {:.3} bytes per cycle",(bytes-base_bytes) as f64/1000.);
            assert_eq!(after_slots, slots);
            assert_eq!(threads, before);
        }
    });
}
