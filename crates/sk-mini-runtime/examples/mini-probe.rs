use sk_mini_runtime::aot::{entry::Instance, Image};
use std::fs;

#[cfg(windows)]
fn peak_commit() -> Option<usize> {
    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        size: u32,
        faults: u32,
        working_set: [usize; 2],
        quotas: [usize; 4],
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(
            process: isize,
            info: *mut ProcessMemoryCounters,
            size: u32,
        ) -> i32;
    }
    let mut info = ProcessMemoryCounters {
        size: size_of::<ProcessMemoryCounters>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo handle stays valid and the buffer matches PROCESS_MEMORY_COUNTERS.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut info, info.size) };
    (ok != 0).then_some(info.peak_pagefile)
}

fn main() -> Result<(), String> {
    let bytes = fs::read("entry.image").map_err(|e| e.to_string())?;
    let entry = fs::read_to_string("entry.image.entries")
        .map_err(|e| e.to_string())?
        .lines()
        .next()
        .and_then(|line| line.parse().ok())
        .ok_or("Missing AOT entry")?;
    let image = Image::parse(&bytes)?;
    let mut instance = Box::new(Instance::new(&image)?);
    // SAFETY: the test runner supplies a trusted SDK image and the owner stays pinned.
    unsafe {
        let context = instance.context();
        instance.evaluate(entry)?;
        instance.collect(true);
        redjs::web::checkpoint(context);
    }
    instance.after_wave();
    let mut args = std::env::args().skip(1);
    let inspect = args.next().as_deref() == Some("--inspect");
    if inspect && args.next().as_deref() == Some("--turns") {
        let turns = args
            .next()
            .and_then(|n| n.parse::<u32>().ok())
            .ok_or("Expected --turns <count>")?;
        let turn = instance
            .global("__sk_aot_turn")
            .ok_or("Missing turn callback")?;
        for _ in 0..turns {
            // SAFETY: the trusted probe supplies a synchronous, zero-argument callback.
            unsafe {
                instance.call(&turn, &[])?;
                let context = instance.context();
                redjs::glue::rjs_gc(context, 1);
                while redjs::glue::rjs_gc_timers_due_s(context) == 0.0 {
                    instance.after_wave();
                }
            }
        }
    }
    let value = instance
        .global("__sk_aot_probe")
        .ok_or("Missing mini probe")?;
    println!("{}", instance.text(&value)?);
    if inspect {
        #[cfg(windows)]
        let commit = peak_commit();
        #[cfg(not(windows))]
        let commit: Option<usize> = None;
        let mut stats = instance.stats();
        if let Some(commit) = commit {
            stats["peakCommitBytes"] = commit.into();
        }
        println!("{stats}");
    }
    Ok(())
}
