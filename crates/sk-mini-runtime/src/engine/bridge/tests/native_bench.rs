use super::*;
use crate::bench::{distribution, process_memory};
use std::time::Instant;

#[test]
#[ignore = "manual native class sweep benchmark"]
fn native_class_sweep() {
    const OLD: usize = 100_000;
    const MINORS: usize = 31;
    const EPOCHS: usize = 16;
    let strategy = std::env::var("SK_GC_NATIVE_SCAN").unwrap_or_else(|_| "auto".into());
    let young = std::env::var("SK_GC_NATIVE_YOUNG")
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(64);
    let stride = std::env::var("SK_GC_NATIVE_STRIDE")
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(1);
    assert!((1..=OLD).contains(&young));
    assert!(stride != 0);

    let mut m = empty_vm();
    m.bridge.classes.force_sparse = match strategy.as_str() {
        "auto" => None,
        "sparse" => Some(true),
        "table" => Some(false),
        _ => panic!("Set SK_GC_NATIVE_SCAN to auto, sparse or table."),
    };
    m.collect(true);
    let baseline = m.bridge.classes.len();
    let before = process_memory();
    // SAFETY: the owner thread holds this class through the last allocation.
    let class = unsafe { classes::JSClassCreate(&JSClassDefinition::empty()) };
    let make = |m: &mut Vm| {
        // SAFETY: the VM is active and no instance has external data.
        let object = unsafe { classes::JSObjectMake(m.red_ctx(), class, null_mut()) };
        assert!(!object.is_null());
        dec(object as V)
    };
    let instances = (0..OLD).map(|_| make(&mut m)).collect();
    let owners = m.array(instances);
    let mut allocations = Vec::with_capacity(EPOCHS * MINORS);
    let mut pauses = Vec::with_capacity(EPOCHS * MINORS);
    let mut sweeps = Vec::with_capacity(EPOCHS * MINORS);
    let mut full = Vec::with_capacity(EPOCHS);
    let (setup, elapsed) = m.scoped_roots(&[owners], |m| {
        m.collect(true);
        assert_eq!(m.bridge.classes.len(), baseline + OLD);
        let setup = process_memory();
        let start = Instant::now();
        for _ in 0..EPOCHS {
            let mut survivors = [U; MINORS];
            for frame in 0..MINORS {
                let begin = Instant::now();
                survivors[frame] = make(m);
                for i in 1..young {
                    if i.is_multiple_of(stride) {
                        make(m);
                    } else {
                        m.object(None);
                    }
                }
                allocations.push(begin.elapsed().as_nanos() as u64);
                let (pause, sweep) = (m.gc.minor_time, m.gc.sweep_time);
                m.scoped_roots(&survivors[..=frame], |m| m.collect(false));
                pauses.push((m.gc.minor_time - pause).as_nanos() as u64);
                sweeps.push((m.gc.sweep_time - sweep).as_nanos() as u64);
                assert_eq!(m.bridge.classes.len(), baseline + OLD + frame + 1);
                assert!(m.bridge.classes.contains(survivors[frame]));
            }
            let pause = m.gc.full_time;
            m.collect(true);
            full.push((m.gc.full_time - pause).as_nanos() as u64);
            assert_eq!(m.bridge.classes.len(), baseline + OLD);
        }
        (setup, start.elapsed())
    });
    // SAFETY: instances retain the class independently of the caller.
    unsafe { classes::JSClassRelease(class) };
    let after = process_memory();
    m.collect(true);
    assert_eq!(m.bridge.classes.len(), baseline);
    let stats = serde_json::json!({
        "bench": "native_class_sweep", "policy": strategy,
        "old_wrappers": OLD, "young_per_minor": young, "survivors_per_minor": 1,
        "wrappers_per_minor": young.div_ceil(stride), "stride": stride,
        "allocation_batch_ns": distribution(&allocations),
        "minor_pause_ns": distribution(&pauses), "minor_sweep_ns": distribution(&sweeps),
        "full_pause_ns": distribution(&full), "elapsed_ns": elapsed.as_nanos(),
        "objects_per_second": (young * pauses.len()) as f64 / elapsed.as_secs_f64(),
        "before": before, "setup": setup, "after": after, "released": process_memory()
    });
    println!("\n{stats}");
}
