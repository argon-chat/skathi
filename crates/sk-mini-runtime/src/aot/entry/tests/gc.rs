use super::{compile_files, env, fs, jsc_reference, Image, Instance, Value};
use redjs::webapi::events;
use redjs::webapi::util::{call, cf_arg, define, enc_f64, make_fn, new_object, UNDEF};
use std::ffi::c_void;

fn fixture(path: &str) -> String {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/test/fixtures/mini");
    fs::read_to_string(root.join(path)).expect("Run the GC tests from the Skathi SDK")
}

fn workload() -> String {
    fixture("gc-loop/src/workload.ts")
}

fn every_guard() -> bool {
    env::var_os("SK_GC_EVERY_GUARD").is_some()
}

fn callback_iterations() -> u64 {
    if every_guard() {
        16
    } else {
        8192
    }
}

#[redjs::host_fn]
unsafe fn collections(g: *mut c_void, _: *mut c_void) -> u64 {
    // SAFETY: this callback only reads counters from its current context.
    let stats = unsafe { redjs::api::Context::from_raw(g) }.gc_stats();
    enc_f64((stats.eden_collections + stats.full_collections) as f64)
}

#[redjs::host_fn]
unsafe fn reenter(g: *mut c_void, frame: *mut c_void) -> u64 {
    // SAFETY: the two arguments belong to this callback. Only this Rust frame
    // holds the result handle while the image runs again.
    unsafe {
        let result = new_object(g, UNDEF);
        define(g, result, "marker", cf_arg(frame, 0), 0);
        let sum = call(g, cf_arg(frame, 1), UNDEF, &[]).unwrap_or(UNDEF);
        define(g, result, "sum", sum, 0);
        result
    }
}

fn with_instance(bytes: &[u8], run: impl FnOnce(&mut Instance<'_>)) {
    let image = Image::parse(bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the owner stays pinned through the module and all callbacks.
    unsafe {
        let g = m.context();
        let global = redjs::glue::rjs_global(g);
        define(
            g,
            global,
            "collections",
            make_fn(g, "collections", 0, collections),
            0,
        );
        define(g, global, "reenter", make_fn(g, "reenter", 2, reenter), 0);
        m.import_host_globals().unwrap();
        m.evaluate(1).unwrap();
    }
    run(&mut m);
}

fn checksum(count: u64) -> f64 {
    let (mut left, mut right) = (3, 7);
    let mut total = 0;
    for i in 0..count {
        total += left * 3 + right * 7;
        (left, right) = (right, i + i % 5);
    }
    (total + left + right + count * 2 + 18) as f64
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn reflect_set_on_an_old_promise_keeps_young_properties_alive() {
    let bytes = compile_files(
        "entry.ts",
        r#"
        globalThis.promise = new Promise(() => {});
        globalThis.write = () => {
            const value = {};
            if (!Reflect.set(globalThis.promise, "item", value)) throw "write failed";
            return value;
        };
        globalThis.read = () => Reflect.get(globalThis.promise, "item");
        "#,
        &[],
    );
    with_instance(&bytes, |m| {
        let write = m.global("write").unwrap();
        let read = m.global("read").unwrap();
        let promise = m.global("promise").unwrap();
        m.collect(true);
        assert!(m.vm.native_survived_collection(promise.bits));
        for _ in 0..2 {
            // SAFETY: both zero-argument closures belong to this pinned instance.
            let value = unsafe { m.call(&write, &[]) }.unwrap().bits;
            m.collect(false);
            assert!(m.vm.native_cell(value).is_some());
            // SAFETY: the read closure stays rooted across collections.
            assert_eq!(unsafe { m.call(&read, &[]) }.unwrap().bits, value);
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn large_array_stores_preserve_inline_writes_moves_and_restrictions() {
    let bytes = compile_files(
        "entry.ts",
        r#"
        const a = new Array(8192);
        globalThis.warm = () => { a[1] = { n: 1 }; };
        globalThis.sparse = () => { a[8191] = { n: 2 }; };
        globalThis.dense = () => {
            for (let i = 0; i < 128; i++) a[i] = { n: i };
        };
        globalThis.move = () => {
            if (a[127].n !== 127 || a[8191].n !== 2) throw "lost dense store";
            a[5000] = { n: 3 };
            a.reverse();
            a.length = 4096;
        };
        globalThis.lock = () => {
            a[2] = { n: 4 };
            Object.defineProperty(a, 2, { writable: false });
            a[3] = { n: 5 };
            a[4] = { n: 6 };
            try { a[2] = { n: -1 }; } catch {}
        };
        globalThis.check = () => [a[0].n, a[3191].n, a[2].n, a[3].n, a[4].n].join(",");
        "#,
        &[],
    );
    with_instance(&bytes, |m| {
        m.collect(true);
        for name in ["warm", "sparse", "dense", "move", "lock", "check"] {
            let f = m.global(name).unwrap();
            // SAFETY: all functions take no arguments and belong to this pinned instance.
            let value = unsafe { m.call(&f, &[]) }.unwrap();
            m.collect(false);
            if name == "check" {
                assert_eq!(m.text(&value).unwrap(), "2,3,4,5,6");
            }
        }
    });
}

#[cfg(feature = "gc-profile")]
#[test]
#[ignore = "manual array barrier comparison with the SDK's sk-aot in SK_AOT_COMPILER"]
fn array_writes() {
    use crate::bench::{distribution, process_memory};
    use std::time::Instant;

    const MINORS: usize = 31;
    const EPOCHS: usize = 16;
    let bytes = compile_files(
        "entry.ts",
        r#"
        let frame = 0;
        const array = new Array(1_000_000);
        globalThis.write = () => {
            const previous = frame ? array[((frame - 1) * 17089 + 1) % array.length].id : -1;
            array[(frame * 17089 + 1) % array.length] = { id: frame++ };
            return previous;
        };
        globalThis.check = () => {
            for (let i = 0; i < frame; i++)
                if (array[(i * 17089 + 1) % array.length].id !== i) return false;
            return true;
        };
        "#,
        &[],
    );
    let before = process_memory();
    with_instance(&bytes, |m| {
        let write = m.global("write").unwrap();
        let check = m.global("check").unwrap();
        m.collect(true);
        let initial = m.stats();
        let setup = process_memory();
        let mut calls = Vec::with_capacity(MINORS * EPOCHS);
        let mut minor = Vec::with_capacity(MINORS * EPOCHS);
        let mut full = Vec::with_capacity(EPOCHS);
        let start = Instant::now();
        for frame in 0..MINORS * EPOCHS {
            let call = Instant::now();
            // SAFETY: both zero-argument functions belong to this pinned instance.
            let previous = unsafe { m.call(&write, &[]) }.unwrap();
            calls.push(call.elapsed().as_nanos() as u64);
            assert_eq!(previous.as_number(), Some(frame as f64 - 1.));
            let pause = Instant::now();
            m.collect(false);
            minor.push(pause.elapsed().as_nanos() as u64);
            if (frame + 1).is_multiple_of(MINORS) {
                let pause = Instant::now();
                m.collect(true);
                full.push(pause.elapsed().as_nanos() as u64);
            }
        }
        let elapsed = start.elapsed();
        let stats = m.stats();
        assert!(m.layout.lookup(&m.image, "17090").is_none());
        for (key, count) in [
            ("minorCollections", minor.len()),
            ("fullCollections", full.len()),
        ] {
            assert_eq!(
                stats[key].as_u64().unwrap() - initial[key].as_u64().unwrap(),
                count as u64
            );
        }
        // SAFETY: the owner stays pinned until the readback has finished.
        assert_eq!(
            unsafe { m.call(&check, &[]) }.unwrap().as_bool(),
            Some(true)
        );
        let whole = env::var_os("SK_GC_WHOLE_OWNER").is_some();
        let scans = stats["arrayRangeScans"].as_u64().unwrap();
        assert_eq!(stats["tenure"], 1);
        assert_eq!(stats["arrayRangeEdges"], scans);
        assert!(if whole {
            scans == 0
        } else {
            scans >= minor.len() as u64 - 1
        });
        let result = serde_json::json!({
            "bench": "array_writes", "elements": 1_000_000,
            "policy": if whole { "owner" } else { "range" }, "range_scans": scans,
            "allocation_and_write_ns": distribution(&calls),
            "minor_pause_ns": distribution(&minor), "full_pause_ns": distribution(&full),
            "frames_per_sec": minor.len() as f64 / elapsed.as_secs_f64(),
            "elapsed_ns": elapsed.as_nanos(), "before": before, "setup": setup, "after": process_memory()
        });
        println!("\n{result}");
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn frozen_cycles_and_barriers_survive_two_minors_then_clear() {
    let bytes = compile_files(
        "entry.ts",
        r#"
        import { freeze, update, verify, drop, audit } from "./other.ts";
        import { write, verify as check, release, audit as remaining } from "./nested.ts";
        globalThis.make = () => freeze();
        globalThis.store = () => { update(); return write(); };
        globalThis.read = () => {
            globalThis.result = "pending";
            check().then(value => { globalThis.result = value; }, e => { globalThis.result = String(e); });
            return verify();
        };
        globalThis.release = () => { drop(); return release(); };
        globalThis.audit = () => audit() + " / " + remaining();
        "#,
        &[
            ("other.ts", &fixture("gc-immutable/src/model.ts")),
            ("nested.ts", &fixture("gc-barriers/src/model.ts")),
        ],
    );
    with_instance(&bytes, |m| {
        fn run(m: &mut Instance<'_>, name: &str) -> String {
            let f = m.global(name).unwrap();
            // SAFETY: the owner stays boxed through this call and its queued reactions.
            let value = unsafe {
                let value = m.call(&f, &[]).unwrap();
                redjs::web::checkpoint(m.context());
                value
            };
            m.after_wave();
            m.text(&value).unwrap()
        }
        for revision in 1..=3 {
            assert_eq!(run(m, "make"), "Frozen AЯ🌍");
            m.collect(true);
            assert_eq!(run(m, "store"), "Stored 11");
            m.collect(false);
            m.collect(false);
            assert!(run(m, "read").ends_with(&format!("+{revision}")));
            let result = m.global("result").unwrap();
            assert_eq!(
                m.text(&result).unwrap(),
                "Live 11 / 20928 / 11,12,13,14,15,16,17,118,19,20,21,22"
            );
            assert_eq!(run(m, "release"), "Reset");
            m.collect(true);
            assert_eq!(run(m, "audit"), "Remaining 0 of 6 / Remaining 0");
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn synchronous_loop_reuses_slots_before_returning() {
    let bytes = compile_files(
        "entry.ts",
        r#"
        import { synchronous } from "./other.ts";
        declare const __SK_AOT_HOST__: { collections(): number };
        globalThis.run = (count: number) => {
            const before = __SK_AOT_HOST__.collections();
            const sum = synchronous(count);
            globalThis.during = __SK_AOT_HOST__.collections() - before;
            return sum;
        };
        "#,
        &[("other.ts", &workload())],
    );
    with_instance(&bytes, |m| {
        let run = m.global("run").unwrap();
        let mut first = None;
        let sizes = if every_guard() {
            [8, 24, 64]
        } else {
            [22_500, 225_000, 1_100_000]
        };
        for count in sizes {
            m.collect(true);
            let before = m.vm.stats();
            let budget = m.vm.replace_budget(1_500_001);
            // SAFETY: the boxed entry takes a single number and returns a checksum.
            let sum = unsafe { m.call(&run, &[Value::number(count as f64)]) }.unwrap();
            assert_eq!(sum.as_number(), Some(checksum(count)));
            assert_eq!(m.vm.replace_budget(budget), 1_500_001);
            let during = m.global("during").unwrap().as_number().unwrap();
            let after = m.vm.stats();
            let peak = after["peakSlots"].as_u64().unwrap();
            eprintln!("{count} iterations: {during} collections before return, peak {peak} slots");
            assert!(during > 0.);
            assert!(
                after["safepointCollections"].as_u64().unwrap()
                    > before["safepointCollections"].as_u64().unwrap()
            );
            assert!(
                after["scannedRoots"].as_u64().unwrap() > before["scannedRoots"].as_u64().unwrap()
            );
            assert!(peak < 65_536 && peak <= *first.get_or_insert(peak) + 8192);
            m.collect(true);
            assert!(
                m.vm.stats()["reclaimed"].as_u64().unwrap() - before["reclaimed"].as_u64().unwrap()
                    >= count * 6
            );
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn short_callbacks_reclaim_temporaries_between_iterations() {
    let calls = if every_guard() { 4 } else { 512 };
    let source = r#"
        import { synchronous } from "./other.ts";
        declare const __SK_AOT_HOST__: { collections(): number };
        const collections = __SK_AOT_HOST__.collections;
        const before = collections();
        let fromTotal = 0;
        const values = Array.from({ length: calls }, (_, i) => {
            const sum = synchronous(64);
            fromTotal += sum;
            return { i, sum };
        });
        const afterFrom = collections();
        let mapTotal = 0;
        const mapped = values.map((value, i, receiver) => {
            receiver[i] = { i, sum: -1 };
            if (i === 0) {
                receiver[1] = { i: 1, sum: 13 };
                receiver.push({ i: calls, sum: -1 });
            }
            const sum = synchronous(64) + value.sum;
            if (receiver !== values || value.i !== i) throw "array";
            mapTotal += sum;
            return { i, sum };
        });
        const afterMap = collections();
        const owners = new Map<number, { i: number; sum: number }>();
        for (let i = 0; i < mapped.length; i++) owners.set(i, mapped[i]!);
        const beforeEach = collections();
        let total = 0;
        owners.forEach((value, key, receiver) => {
            receiver.delete(key);
            if (key === 0) receiver.set(2, { i: 2, sum: 17 });
            total += synchronous(64) + value.sum;
            if (receiver !== owners || value.i !== key) throw "map";
        });
        globalThis.totals = [fromTotal, mapTotal, total, values.length, mapped.length, owners.size].join("|");
        globalThis.collected = afterFrom > before && afterMap > afterFrom && collections() > beforeEach;
    "#;
    let bytes = compile_files(
        "entry.ts",
        &format!("const calls = {calls};\n{source}"),
        &[("other.ts", &workload())],
    );
    with_instance(&bytes, |m| {
        let sum = checksum(64) as u64;
        let from = calls * sum;
        let mapped = 2 * from - sum + 13;
        let total = mapped + from - 2 * sum + 17;
        let totals = m.global("totals").unwrap();
        assert_eq!(
            m.text(&totals).unwrap(),
            format!("{from}|{mapped}|{total}|{}|{calls}|0", calls + 1)
        );
        assert_eq!(m.global("collected").unwrap().as_bool(), Some(true));
        let peak = m.vm.stats()["peakSlots"].as_u64().unwrap();
        assert!(peak < 65_536, "peak {peak} slots");
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn callbacks_and_continuations_match_jsc_across_safepoints() {
    let source = r#"
        declare const __SK_AOT_HOST__: { collections?: () => number };
        nested(count, __SK_AOT_HOST__.collections).then(
            result => { globalThis.__sk_aot_probe = JSON.stringify([result]); },
            reason => { globalThis.__sk_aot_probe = String(reason); }
        );
    "#;
    let count = callback_iterations();
    let (bytes, expected) = jsc_reference(
        &format!("{}\nconst count = {count};\n{source}", workload()),
        &[],
    );
    assert_eq!(expected.len(), 1);
    with_instance(&bytes, |m| {
        m.collect(true);
        // SAFETY: the owner stays pinned as the continuation resumes on this thread.
        unsafe { redjs::web::checkpoint(m.context()) };
        m.after_wave();
        let value = m.global("__sk_aot_probe").unwrap();
        let actual = m.text(&value).unwrap();
        assert_eq!(actual, serde_json::to_string(&expected).unwrap());
        let stats = m.vm.stats();
        assert!(stats["maxGcDepth"].as_u64().unwrap() > 1);
        assert!(stats["peakSlots"].as_u64().unwrap() < 65_536);
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn timer_idle_and_native_callbacks_keep_live_arguments() {
    let count = callback_iterations();
    let source = r#"
        import { synchronous } from "./other.ts";
        declare const __SK_AOT_HOST__: typeof globalThis & {
            collections(): number;
            reenter(marker: object, callback: () => number): { marker: object; sum: number };
            requestIdleCallback(callback: (deadline: { didTimeout: boolean }) => void): void;
        };
        const host = __SK_AOT_HOST__;
        function run() {
            const before = host.collections();
            const sum = synchronous(count);
            return host.collections() > before ? sum : -1;
        }
        const marker = { value: [13] };
        const reply = host.reenter(marker, run);
        globalThis.reentered = reply.marker === marker ? reply.sum : 0;
        host.setTimeout(value => {
            const sum = run();
            globalThis.timer = value === marker ? sum + value.value[0] : 0;
        }, 0, marker);
        host.requestIdleCallback(deadline => {
            const sum = run();
            globalThis.idle = deadline.didTimeout === false ? sum : 0;
        });
        host.document.addEventListener("custom", event => {
            const sum = run();
            globalThis.native = event.type === "custom" ? sum : 0;
        });
        "#;
    let bytes = compile_files(
        "entry.ts",
        &format!("const count = {count};\n{source}"),
        &[("other.ts", &workload())],
    );
    with_instance(&bytes, |m| {
        m.collect(true);
        // SAFETY: the context, document and registered callbacks belong to this pinned instance.
        unsafe {
            let g = m.context();
            redjs::web::pump(g, 15, std::ptr::null_mut());
            m.after_wave();
            m.collect(true);
            let doc = redjs::api::Context::from_raw(g)
                .global_get("document")
                .unwrap();
            let event = events::new_trusted_event(g, "custom");
            assert!(events::dispatch(g, doc.0, event));
        }
        m.after_wave();
        let sum = checksum(count);
        for (name, expected) in [
            ("timer", sum + 13.),
            ("idle", sum),
            ("native", sum),
            ("reentered", sum),
        ] {
            assert_eq!(
                m.global(name).and_then(|v| v.as_number()),
                Some(expected),
                "{name}"
            );
        }
    });
}
