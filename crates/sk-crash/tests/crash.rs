//! Each case crashes a child process of this test and reads the report it left.
//!
//! The child's allocator ends it with [`ALLOCATED`] once a case has begun, so a report that uses the
//! heap fails here and not on a user's broken one.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const ALLOCATED: i32 = 97;
const SECRET: &str = "sk-crash-secret-argument";

struct Strict;
static FORBIDDEN: AtomicBool = AtomicBool::new(false);

unsafe impl GlobalAlloc for Strict {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if FORBIDDEN.load(Ordering::Relaxed) {
            end(ALLOCATED);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Strict = Strict;

unsafe extern "C" {
    fn abort() -> !;
    fn _exit(code: i32) -> !;
}

fn end(code: i32) -> ! {
    unsafe { _exit(code) }
}

#[inline(never)]
fn outer(kind: &str) -> usize {
    black_box(middle(black_box(kind))) + 1
}

#[inline(never)]
fn middle(kind: &str) -> usize {
    black_box(inner(black_box(kind))) + 1
}

#[inline(never)]
fn inner(kind: &str) -> usize {
    match kind {
        "panic" | "thread" => panic!("lost /home/ann/secret/plan.txt for good"),
        #[cfg(unix)]
        "interrupted" => {
            interrupt_every_50_us();
            unsafe { black_box(std::ptr::dangling_mut::<usize>()).write_volatile(1) }
        }
        "null" => unsafe { black_box(std::ptr::dangling_mut::<usize>()).write_volatile(1) },
        "trap" => trap(),
        "abort" => unsafe { abort() },
        "overflow" => return deeper(black_box(1)),
        #[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
        "generated" => return through_generated_code(write_to_nowhere),
        #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
        "native" => return through_native_images(),
        #[cfg(all(windows, target_arch = "x86_64"))]
        "handled" => return through_generated_code(read_from_nowhere),
        _ => panic!("no case {kind}"),
    }
    black_box(1)
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[inline(never)]
fn through_native_images() -> usize {
    // push rbp; mov rbp, rsp; call +7; leave; ret
    // The second image has no frame pointer: sub rsp, 8; ud2.
    let code: [u8; 22] = [
        0x55, 0x48, 0x89, 0xe5, 0xe8, 7, 0, 0, 0, 0xc9, 0xc3, 0, 0, 0, 0, 0, 0x48, 0x83, 0xec, 8,
        0x0f, 0x0b,
    ];
    // SAFETY: this process owns the page and retains it until the fault terminates it.
    let images = unsafe {
        let memory = libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        assert_ne!(memory, libc::MAP_FAILED);
        memory.cast::<[u8; 22]>().write(code);
        assert_eq!(
            libc::mprotect(memory, 4096, libc::PROT_READ | libc::PROT_EXEC),
            0
        );
        std::slice::from_raw_parts(memory.cast::<u8>(), code.len())
    };
    sk_crash::set_native_images(vec![
        sk_crash::NativeImage::new(
            &images[16..],
            "sk/scripts/0001.image",
            Some([0xab; 16]),
            |_| (Some(8), 0),
        ),
        sk_crash::NativeImage::new(
            &images[..11],
            "sum.worker.image.so",
            Some(*b"0123456789abcdef"),
            |_| (None, 0),
        ),
    ]);
    assert!(sk_crash::locate(images.as_ptr().addr() + 11).is_none());
    FORBIDDEN.store(true, Ordering::Relaxed);
    // SAFETY: the two functions above use the x64 calling convention and end in a trap.
    unsafe { std::mem::transmute::<*const u8, extern "C" fn()>(images.as_ptr())() };
    black_box(1)
}

/// Signals that end a wait early, as a profiler's or a timer's do.
#[cfg(unix)]
fn interrupt_every_50_us() {
    extern "C" fn ignore(_: libc::c_int) {}
    let every = libc::timeval {
        tv_sec: 0,
        tv_usec: 50,
    };
    let timer = libc::itimerval {
        it_interval: every,
        it_value: every,
    };
    unsafe {
        libc::signal(
            libc::SIGALRM,
            ignore as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
        libc::setitimer(libc::ITIMER_REAL, &timer, std::ptr::null_mut());
    }
}

#[inline(never)]
fn trap() {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!("ud2")
    };
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!("udf #0")
    };
}

#[allow(unconditional_recursion)]
#[inline(never)]
fn deeper(n: usize) -> usize {
    let frame = black_box([n; 64]);
    deeper(black_box(n + 1)) + frame[n % 64]
}

/// Calls `f` from code made at run time, which has a frame pointer but no unwind records, like the
/// engine's.
#[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
#[inline(never)]
fn through_generated_code(f: extern "C" fn()) -> usize {
    let call = if cfg!(windows) { 0xd1 } else { 0xd7 };
    // push rbp; mov rbp, rsp; sub rsp, 32; call rcx or rdi; leave; ret
    let code = [
        0x55, 0x48, 0x89, 0xe5, 0x48, 0x83, 0xec, 0x20, 0xff, call, 0xc9, 0xc3,
    ];
    unsafe {
        #[cfg(windows)]
        let memory = VirtualAlloc(std::ptr::null_mut(), 4096, 0x3000, 0x40);
        #[cfg(unix)]
        let memory = libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        memory.cast::<[u8; 12]>().write(code);
        std::mem::transmute::<*mut std::ffi::c_void, extern "C" fn(extern "C" fn())>(memory)(f);
    }
    black_box(1)
}

#[cfg(windows)]
unsafe extern "system" {
    fn VirtualAlloc(
        at: *mut std::ffi::c_void,
        size: usize,
        kind: u32,
        protection: u32,
    ) -> *mut std::ffi::c_void;
    fn IsBadReadPtr(at: *const std::ffi::c_void, size: usize) -> i32;
}

#[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
extern "C" fn write_to_nowhere() {
    black_box(inner(black_box("null")));
}

/// `IsBadReadPtr` handles the fault it causes.
#[cfg(windows)]
extern "C" fn read_from_nowhere() {
    assert_ne!(unsafe { IsBadReadPtr(std::ptr::dangling(), 1) }, 0);
}

fn child(kind: &str, dir: PathBuf) {
    let hook_was_strict = kind != "thread";
    sk_crash::hook_panics();
    sk_crash::install();
    let while_preparing = kind.to_string();
    sk_crash::configure(move || {
        match while_preparing.as_str() {
            "prepare" => drop(black_box(outer("null"))),
            "prepare panics" => panic!("no details"),
            "late" => std::thread::sleep(Duration::from_millis(5600)),
            _ => {}
        }
        Some(sk_crash::Details {
            dir,
            lines: vec!["App: Tested 1.2.3".into()],
        })
    });
    std::thread::sleep(Duration::from_millis(300));
    for (name, at) in [
        ("inner", inner as fn(&str) -> usize as usize),
        ("middle", middle as fn(&str) -> usize as usize),
        ("outer", outer as fn(&str) -> usize as usize),
    ] {
        let (module, offset) = sk_crash::locate(at).unwrap();
        println!("{name} {module} {offset}");
    }
    match kind {
        "panic" => {
            // The second panic comes from the same place and is not another report.
            for _ in 0..2 {
                assert!(std::panic::catch_unwind(|| outer("panic")).is_err());
                sk_crash::javascript("save@sk://app.prod.js:1:20\n@file:///home/ann/x.js:2:1");
            }
            println!("went on");
        }
        "thread" => {
            assert!(std::thread::Builder::new()
                .name("worker 7".into())
                .spawn(|| outer("thread"))
                .unwrap()
                .join()
                .is_err());
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        "late" => {
            // Nobody takes this fault in time; the next one still gets its report.
            black_box(outer("handled"));
            std::thread::sleep(Duration::from_secs(1));
            FORBIDDEN.store(true, Ordering::Relaxed);
            black_box(outer("trap"));
        }
        // The reporting thread has ended the process by now.
        "prepare" => {}
        "prepare panics" => drop(black_box(outer("null"))),
        _ => {
            FORBIDDEN.store(hook_was_strict && kind != "native", Ordering::Relaxed);
            black_box(outer(kind));
        }
    }
}

/// Of a large reservation a core dump gets what was written to, and little else.
#[cfg(target_os = "linux")]
fn only_used_memory_is_dumped() {
    const SIZE: usize = 256 << 20;
    let used = unsafe {
        let start = libc::mmap(
            std::ptr::null_mut(),
            SIZE,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
            -1,
            0,
        );
        assert_ne!(start, libc::MAP_FAILED);
        start.cast::<u8>().add(SIZE / 2)
    };
    unsafe { used.write_volatile(1) };
    sk_crash::leave_out_unused_memory();
    let start = used as usize - SIZE / 2;
    let (mut dumped, mut mapping) = (Vec::new(), 0..0);
    for line in std::fs::read_to_string("/proc/self/smaps").unwrap().lines() {
        let first = line.split(' ').next().unwrap();
        if let Some((from, to)) = first.split_once('-') {
            let address = |text| usize::from_str_radix(text, 16).unwrap();
            mapping = address(from)..address(to);
        } else if first == "VmFlags:" && !line.split(' ').any(|flag| flag == "dd") {
            dumped.push(mapping.clone());
        }
    }
    dumped.retain(|m| m.start < start + SIZE && m.end > start);
    assert!(dumped.iter().any(|m| m.contains(&(used as usize))));
    // Transparent huge pages make the written one 2 MiB.
    let size: usize = dumped.iter().map(|m| m.len()).sum();
    assert!(size <= 8 << 20, "{size}");
}

struct Outcome {
    code: Option<i32>,
    stdout: String,
    reports: Vec<String>,
    took: Duration,
}

fn crash(kind: &str, dir: &Path) -> Outcome {
    let started = Instant::now();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--crash", kind])
        .arg(dir)
        .arg(SECRET)
        .env("SK_CRASH_SECRET", SECRET)
        .output()
        .unwrap();
    let reports = std::fs::read_dir(dir)
        .map(|d| {
            d.map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
                .collect()
        })
        .unwrap_or_default();
    Outcome {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        reports,
        took: started.elapsed(),
    }
}

/// The offsets of the test's own functions must show up in the stack, callee first.
fn check_stack(kind: &str, outcome: &Outcome, functions: &[&str]) {
    let report = &outcome.reports[0];
    let stack: Vec<(&str, usize)> = section(report, "Native stack:")
        .filter_map(|line| {
            let (module, offset) = line.trim().split_once(' ')?.1.rsplit_once("+0x")?;
            let offset = offset.trim_end_matches(" ?");
            Some((module, usize::from_str_radix(offset, 16).ok()?))
        })
        .collect();
    let starts: Vec<(&str, &str, usize)> = outcome
        .stdout
        .lines()
        .filter_map(|l| {
            let mut words = l.split(' ');
            Some((words.next()?, words.next()?, words.next()?.parse().ok()?))
        })
        .collect();
    let mut from = 0;
    for name in functions {
        let (_, module, start) = starts.iter().find(|(n, ..)| n == name).unwrap();
        let next = starts
            .iter()
            .map(|(.., s)| *s)
            .filter(|s| s > start)
            .min()
            .unwrap_or(usize::MAX)
            .min(start + 4096);
        let at = stack[from..]
            .iter()
            .position(|(m, o)| m == module && (*start..next).contains(o));
        let Some(at) = at else {
            panic!(
                "{kind}: {name} is not in the stack\n{report}\n{}",
                outcome.stdout
            );
        };
        from += at + 1;
    }
    assert!(
        section(report, "Modules:").any(|l| l
            .trim()
            .split(' ')
            .nth(1)
            .is_some_and(|id| id.len() > 32)),
        "{kind}: no module id\n{report}"
    );
}

fn section<'a>(report: &'a str, title: &str) -> impl Iterator<Item = &'a str> {
    report
        .split_once(&format!("\n{title}\n"))
        .map_or("", |(_, rest)| rest)
        .lines()
        .take_while(|l| !l.is_empty())
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--crash") {
        return child(&args[2], PathBuf::from(&args[3]));
    }
    let root = std::env::temp_dir().join(format!("sk-crash-test-{}", std::process::id()));
    let mut failed = false;
    #[cfg(all(windows, target_arch = "x86_64"))]
    let late = {
        let dir = root.join("late");
        std::thread::spawn(move || crash("late", &dir))
    };
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "panic",
            "Panic: lost <path> for good",
            &["inner", "middle", "outer"],
        ),
        (
            "thread",
            "Panic: lost <path> for good",
            &["inner", "middle", "outer"],
        ),
        ("null", "Fault: ", &["inner", "middle", "outer"]),
        #[cfg(unix)]
        ("interrupted", "Fault: ", &["inner", "middle", "outer"]),
        ("trap", "Fault: ", &["inner", "middle", "outer"]),
        ("abort", "Fault: ", &["inner", "middle", "outer"]),
        ("overflow", "Fault: ", &[]),
        #[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
        ("generated", "Fault: ", &["inner", "middle", "outer"]),
        #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
        ("native", "Fault: ", &["inner", "middle", "outer"]),
    ];
    for &(kind, cause, functions) in cases {
        let dir = root.join("a").join(kind);
        let ran = std::panic::catch_unwind(|| {
            let outcome = crash(kind, &dir);
            assert_ne!(outcome.code, Some(ALLOCATED), "the report used the heap");
            assert_eq!(outcome.reports.len(), 1, "{}", outcome.stdout);
            let report = &outcome.reports[0];
            assert!(report.contains(cause), "{report}");
            assert!(report.contains("App: Tested 1.2.3\n"), "{report}");
            for private in [SECRET, "/home/ann"] {
                assert!(!report.contains(private), "{report}");
            }
            assert!(outcome.took < Duration::from_secs(4), "{:?}", outcome.took);
            check_stack(kind, &outcome, functions);
            if kind == "native" {
                let mut stack = section(report, "Native stack:");
                assert_eq!(stack.next(), Some("  0 sk/scripts/0001.image+0x4"));
                assert_eq!(stack.next(), Some("  1 sum.worker.image.so+0x9"));
                assert!(
                    report.contains("sk/scripts/0001.image ABABABABABABABABABABABABABABABAB0"),
                    "{report}"
                );
                assert!(
                    report.contains("sum.worker.image.so 303132333435363738396162636465660"),
                    "{report}"
                );
            }
            match kind {
                "panic" => {
                    assert_eq!(outcome.code, Some(0));
                    assert!(outcome.stdout.contains("went on"));
                    let js: Vec<_> = section(report, "JavaScript stack:").collect();
                    assert_eq!(js, ["  save@sk://app.prod.js:1:20", "  @file://<path>"]);
                }
                "thread" => assert!(report.contains(" worker 7\n"), "{report}"),
                _ => assert_ne!(outcome.code, Some(0), "the crash was swallowed"),
            }
        });
        println!("{kind}: {}", if ran.is_ok() { "ok" } else { "FAILED" });
        failed |= ran.is_err();
    }

    // Without details there is no report, and the process ends as it would have without a reporter.
    for kind in ["prepare", "prepare panics"] {
        let outcome = crash(kind, &root.join(kind));
        let ok = outcome.code != Some(0)
            && outcome.reports.is_empty()
            && outcome.took < Duration::from_secs(4);
        println!("{kind}: {}", if ok { "ok" } else { "FAILED" });
        failed |= !ok;
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        let outcome = late.join().unwrap();
        let ok = outcome.code != Some(0) && outcome.reports.len() == 1;
        println!("late: {}", if ok { "ok" } else { "FAILED" });
        failed |= !ok;

        let outcome = crash("handled", &root.join("handled"));
        let ok = outcome.code == Some(0) && outcome.reports.is_empty();
        println!("handled: {}", if ok { "ok" } else { "FAILED" });
        failed |= !ok;
    }

    #[cfg(target_os = "linux")]
    only_used_memory_is_dumped();

    // The folder never holds more than its slots.
    let dir = root.join("slots");
    let mut last = 0;
    for _ in 0..10 {
        last = crash("trap", &dir).reports.len();
    }
    assert_eq!(last, 8);
    let _ = std::fs::remove_dir_all(&root);
    if failed {
        std::process::exit(1);
    }
}
