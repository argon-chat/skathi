use super::*;
use crate::aot::MATH_TANH;
use std::{env, fs, process};

mod gc;

pub(crate) fn compile(source: &str) -> Vec<u8> {
    compile_named("entry.ts", source)
}

pub(super) fn compile_named(name: &str, source: &str) -> Vec<u8> {
    compile_files(name, source, &[])
}

pub(super) fn compile_files(name: &str, source: &str, modules: &[(&str, &str)]) -> Vec<u8> {
    compile_image(name, source, modules, &[], |_, _| ()).0
}

fn compile_image<T>(
    name: &str,
    source: &str,
    modules: &[(&str, &str)],
    options: &[&str],
    inspect: impl FnOnce(&std::path::Path, &std::ffi::OsStr) -> T,
) -> (Vec<u8>, T) {
    assert!(matches!(name, "entry.ts" | "entry.cjs"));
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let compiler = env::var_os("SK_AOT_COMPILER").expect("Set SK_AOT_COMPILER to the SDK's sk-aot");
    let dir = env::temp_dir().join(format!("sk-aot-entry-{}-{next}", process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(name), source).unwrap();
    for (file, contents) in modules {
        assert!(matches!(*file, "other.ts" | "other.cjs" | "nested.ts"));
        fs::write(dir.join(file), contents).unwrap();
    }
    let output = process::Command::new(&compiler)
        .current_dir(&dir)
        .args(["compile", name, "entry.ir", "entry.image"])
        .args(options)
        .output();
    let bytes = fs::read(dir.join("entry.image"));
    let inspected = output
        .as_ref()
        .is_ok_and(|o| o.status.success())
        .then(|| inspect(&dir, &compiler));
    fs::remove_dir_all(dir).unwrap();
    let output = output.unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (bytes.unwrap(), inspected.unwrap())
}

fn compare_with_jsc(source: &str, count: usize) {
    compare_with_jsc_options(source, count, &[]);
}

fn jsc_reference(source: &str, options: &[&str]) -> (Vec<u8>, Vec<String>) {
    let (bytes, output) = compile_image("entry.ts", source, &[], options, |dir, compiler| {
        // The pinned Unix JSC loaders cannot run Mini's narrow, position-independent image.
        #[cfg(unix)]
        let reference = {
            let option = if cfg!(target_os = "macos") {
                "references=wide"
            } else {
                "image-form=absolute"
            };
            let built = process::Command::new(compiler)
                .current_dir(dir)
                .args(["compile", "entry.ts", "reference.ir", "reference.image"])
                .args(options)
                .args(["--option", option])
                .output()?;
            if !built.status.success() {
                return Ok(built);
            }
            "reference.image"
        };
        #[cfg(windows)]
        let reference = "entry.image";
        process::Command::new(compiler)
            .current_dir(dir)
            .args(["run", reference])
            .output()
    });
    let output = output.unwrap();
    assert!(
        output.status.success(),
        "JSC: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let probe = stdout
        .trim_end()
        .strip_prefix("aot_active=true probe=")
        .expect("missing active JSC AOT probe");
    let expected: Vec<String> = serde_json::from_str(probe).expect("invalid JSC result");
    (bytes, expected)
}

pub(super) fn compare_with_jsc_options(source: &str, count: usize, options: &[&str]) {
    let (bytes, expected) = jsc_reference(source, options);
    assert_eq!(expected.len(), count, "incomplete JSC probe");
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: this test runs a trusted sk-aot image with the owner pinned.
    unsafe {
        let g = m.context();
        m.evaluate(1).unwrap();
        m.collect(true);
        redjs::web::checkpoint(g);
    }
    m.after_wave();
    let value = m.global("__sk_aot_probe").unwrap();
    let result = m.text(&value).unwrap();
    let actual: Vec<String> = serde_json::from_str(&result).expect("invalid mini result");
    assert_eq!(actual.len(), count, "incomplete mini probe");
    for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
        assert_eq!(a, b, "mini and JSC differ at case {i}");
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_plain_object_slots_beside_descriptors() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        function walk(o: {x: number, active: boolean}) {
            for (let i = 0; i < 256; ++i) if (o.active) o.x++;
            trace.push([o.x, o.active, Object.keys(o)].join());
        }
        const a = Object.create(null);
        const b = Object.create(null);
        for (const o of [a,b]) {
            o.x = 0; o.active = true;
            Object.defineProperty(o, 'hidden', { value: 5, configurable: true });
            walk(o);
        }
        Object.defineProperty(a, 'active', { get() { return false; }, configurable: true });
        walk(a);
        walk(b);
        const desc = new Proxy({value: 23, writable: true}, {
            has(t,k) { trace.push('has ' + String(k)); return Reflect.has(t,k); },
            get(t,k) { trace.push('get ' + String(k)); return Reflect.get(t,k); }
        });
        Object.defineProperty(b, 'hidden', desc);
        b.hidden++;
        trace.push([a.hidden, b.hidden, Reflect.set(a, 'hidden', 7)].join());
        Object.defineProperty(b, 'x', {writable: false});
        trace.push([Reflect.set(b, 'x', 2), b.x].join());
        globalThis.__sk_aot_probe = JSON.stringify(trace);
        "#,
        14,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_warm_additions_beside_side_properties() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        function make() {
            const o = Object.create(null);
            o.first = 1;
            return o;
        }
        function add(o: {last?: number}) { o.last = 2; }
        for (let i = 0; i < 2048; ++i) add(make());
        const setter = make();
        Object.defineProperty(setter, "last", {
            set(v: number) { trace.push([this === setter, v].join()); }
        });
        add(setter);
        const locked = make();
        Object.defineProperty(locked, "last", {value: 7, writable: false});
        try { add(locked); } catch (e) { trace.push(String(e instanceof TypeError)); }
        trace.push(String(locked.last));
        const ordered = make();
        Object.defineProperty(ordered, "middle", {value: 3, enumerable: true});
        add(ordered);
        trace.push([Object.keys(ordered), ordered.last].join());
        globalThis.__sk_aot_probe = JSON.stringify(trace);
        "#,
        4,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_warm_record_sites() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        function cycle(o: {value?: number}, n: number) {
            let total = 0;
            for (let i = 0; i < n; ++i) {
                total += o.value ?? -1;
                o.value = i;
            }
            trace.push([total, o.value, Object.keys(o)].join());
        }
        const one = {value: 1, other: 2};
        const two = {value: 3, other: 4};
        const proto = {value: 19};
        cycle(one, 10000);
        Object.setPrototypeOf(one, proto);
        Reflect.deleteProperty(one, "value");
        cycle(one, 2);
        let hits = 0;
        Object.defineProperty(one, "value", {
            get() { ++hits; return this.other; },
            set(v: number) { this.other = v + 1; }, configurable: true
        });
        cycle(one, 5);
        cycle(two, 10000);
        trace.push([hits, one.other, two.other].join());
        Object.freeze(two);
        try { cycle(two, 1); } catch (e) { trace.push([e instanceof TypeError, two.value].join()); }
        globalThis.__sk_aot_probe = JSON.stringify(trace);
        "#,
        6,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_dynamic_property_reads() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        let hits = 0;
        const proto = { label: "proto", get value() { hits++; return this.label; } };
        const target = Object.create(proto);
        const proxy = new Proxy(target, {});
        const child = Object.create(proxy);
        child.label = "child";
        const other = { label: "other" };
        for (const key of ["missing", "value"]) {
            trace.push([key in child, hits, child[key], Reflect.get(proxy, key, other), hits].join());
        }
        Object.defineProperty(target, "value", { value: 42, configurable: true });
        trace.push([child.value, hits, delete target.value, child.value, hits].join());
        const list = [1];
        const lengthKey = { [Symbol.toPrimitive]() { list.push(2); return "length"; } };
        trace.push([Reflect.get(list, lengthKey as unknown as string), list.length].join());
        const view = new Uint8Array([5]);
        const boxed = Object("ab");
        for (const key of ["0", "01", "+1", "-0", "4294967295", "length"]) {
            trace.push([key, list[key], view[key], boxed[key], key in list, key in view].join());
        }
        globalThis.__sk_aot_probe = JSON.stringify(trace);
        "#,
        10,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_property_writes_through_prototypes() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        const proto = { label: "proto", set x(v: number) { trace.push("set:" + v + ":" + this.label); }, y: 1 };
        const proxy = new Proxy(proto, {
            set(target, key, value, receiver) {
                trace.push("trap:" + String(key));
                return Reflect.set(target, key, value, receiver);
            }
        });
        const child = Object.create(proxy);
        Object.defineProperty(child, "label", { value: "child" });
        child.x = 7;
        child.y = 3;
        child.y++;
        trace.push([child.y, proto.y, Object.hasOwn(child, "y")].join());
        Object.freeze(child);
        trace.push([Reflect.set(child, "y", 9), child.y].join());
        const receiver = { label: "receiver" };
        trace.push(String(Reflect.set(proxy, "x", 4, receiver)));
        const forwarding = new Proxy(Object.create(proto), {});
        trace.push(String(Reflect.set(forwarding, "x", 5, receiver)));
        globalThis.__sk_aot_probe = JSON.stringify(trace);
        "#,
        10,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_enumeration_shadowing_and_key_order() {
    compare_with_jsc(
        r#"
        const proto = { hidden: 1, inherited: 2, shadow: 3 };
        const child = Object.create(proto);
        const trace: string[] = [];
        child.first = 0;
        child["11"] = 1;
        child["2"] = 2;
        child["01"] = 3;
        child.shadow = 4;
        child[Symbol("skip")] = 5;
        Object.defineProperty(child, "hidden", { value: 6, configurable: true });
        Object.defineProperty(child, "last", { enumerable: true, get() { trace.push("getter"); return 7; } });
        function visit(o: object) {
            const keys: string[] = [];
            for (const k in o) keys.push(k);
            return keys.join(",");
        }
        trace.push(visit(child));
        delete child.hidden;
        delete child.first;
        child.first = 8;
        trace.push(visit(child));
        const row = { other: 0, "20": 1, "5": 3, text: 4 };
        trace.push(visit(row));
        trace.push(visit(new Proxy(child, {})));
        globalThis.__sk_aot_probe = JSON.stringify(trace);
        "#,
        4,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_function_prototypes() {
    compare_with_jsc(
        r#"
        function Stable() {}
        const plain = new Stable();
        Stable.prototype.toString = function () { return "stable"; };
        function Fault(message: string) { this.message = message; }
        Fault.prototype.toString = function () { return this.message; };
        const error = new Fault("broken");
        const d = Object.getOwnPropertyDescriptor(Fault, "prototype");
        const back = Object.getOwnPropertyDescriptor(Fault.prototype, "constructor");
        const arrow = () => 1;
        const method = { f() {} }.f;
        globalThis.__sk_aot_probe = JSON.stringify([
            String(plain), String(Object.getPrototypeOf(plain) === Stable.prototype),
            String(error), String(Object.getPrototypeOf(error) === Fault.prototype),
            String(error.constructor === Fault), String(Fault.prototype === d?.value),
            [d?.writable, d?.enumerable, d?.configurable].join(),
            [back?.writable, back?.enumerable, back?.configurable].join(),
            [arrow, method, Fault.bind(null)].map(f => Object.hasOwn(f, "prototype")).join()
        ]);
        "#,
        9,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_array_concat_watchpoint() {
    compare_with_jsc(
        r#"
        const a = [1, 2, 3];
        const b = [4, 5, 6];
        globalThis.__sk_aot_probe = JSON.stringify([a.concat(b).join(), a.join(), b.join()]);
        "#,
        3,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_rethrow_after_cleanup() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        function fail(value: unknown) { throw value; }
        function cleanup(value: unknown) {
            try { fail(value); }
            finally { trace.push("finally"); }
        }
        for (const value of [null, undefined, -1, "error", {}]) {
            try { cleanup(value); }
            catch (e) { trace.push(e === value ? "same" : "different"); }
        }
        globalThis.__sk_aot_probe = JSON.stringify(trace);
    "#,
        10,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_sparse_array_mutations() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        for (let mask = 0; mask < 16; mask++) {
            for (let start = -5; start <= 5; start++) {
                for (const end of [-5, -1, 0, 3, 5]) {
                    const a = new Array<number>(4);
                    for (let i = 0; i < 4; i++) if (mask & (1 << i)) a[i] = i;
                    const same = a.fill(9, start, end).reverse() === a;
                    trace.push([mask, start, end, same, Object.keys(a).join(), a.join()].join("|"));
                }
            }
        }
        const p = Array.prototype;
        const o = {length: 1};
        trace.push([typeof p.reverse.call("x"), typeof p.fill.call("x", 1, 1),
            typeof p.reverse.call(42), p.fill.call(o, 7) === o, p.reverse.call(o) === o].join("|"));
        for (const late of [false, true]) {
            const a = new Array<number>(1);
            let writes = 0;
            const proto = Object.create(p, {0: {set(n: number) { writes += n; }}});
            if (!late) Object.setPrototypeOf(a, proto);
            const start = {valueOf() { if (late) Object.setPrototypeOf(a, proto); return 0; }};
            p.fill.call(a, 7, start as unknown as number);
            trace.push([late, writes, Object.hasOwn(a, "0")].join("|"));
        }
        globalThis.__sk_aot_probe = JSON.stringify(trace);
    "#,
        16 * 11 * 5 + 3,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_strings_and_typed_views() {
    compare_with_jsc(
        r#"
        const trace: string[] = [];
        function units(s: string) {
            const a: number[] = [];
            for (let i = 0; i < s.length; i++) a.push(s.charCodeAt(i));
            return a.join();
        }
        for (const unit of [0, 97, 255, 256, 0xd7ff, 0xd800, 0xdbff, 0xdc00, 0xdfff, 0xe000, 65535]) {
            const t = String.fromCharCode(unit);
            const s = " a" + t + "b:" + t + " ";
            trace.push([unit, units(s.trim()), units(s.toUpperCase()), units(s.repeat(2)),
                units(s.split(":")[0]), units(s.split(t).join("-"))].join("|"));
        }
        for (const len of [4, 8, 16, 252, 256, 1024, 65536]) {
            const bytes = new Uint8Array(len);
            const view = new DataView(bytes.buffer, 0, len);
            for (const n of [-1, 0, 255, 256, 65535, 65536, 0x7fffffff]) {
                view.setUint32(len - 4, n, true);
                const tail = bytes.subarray(-4);
                tail[0] ^= 0x80;
                trace.push([len, n, tail.join(), view.getUint32(len - 4, true),
                    view.getInt32(len - 4, false)].join("|"));
            }
        }
        globalThis.__sk_aot_probe = JSON.stringify(trace);
    "#,
        11 + 7 * 7,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn jsc_parity_large_views_of_one_buffer() {
    compare_with_jsc(
        r#"
        const buffer = new ArrayBuffer(65536 * 28);
        const floats = new Float32Array(buffer);
        const signed = new Int8Array(buffer);
        const bytes = new Uint8Array(buffer);
        const last = bytes.length - 1;
        signed[last] = -1;
        const trace = [String(bytes[last])];
        floats[floats.length - 1] = -2;
        trace.push([floats.length, signed.length, bytes.length, signed[last], bytes[last]].join());
        globalThis.__sk_aot_probe = JSON.stringify(trace);
    "#,
        2,
    );
}

pub(in crate::aot) fn fixture(source: &str, body: impl FnOnce(&mut Instance<'_>, &Value)) {
    let bytes = compile(&format!(
        "export function probe{source}\nObject.assign(globalThis, {{probe}});"
    ));
    let image = Image::parse(&bytes).unwrap();
    let mut instance = Instance::new(&image).unwrap();
    let probe = instance.closure(1, &[]).unwrap();
    body(&mut instance, &probe);
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn large_structure_tables_keep_property_offsets_and_aligned_ids() {
    fixture(
        "(o) { return [o.a,o.b,o.c,o.d,o.e,o.f,o.g,o.h,o.i,o.j,o.k,o.l]; }",
        |m, _| {
            let keys: Vec<_> = "abcdefghijkl"
                .chars()
                .map(|name| m.layout.key(&m.image, &name.to_string()).unwrap())
                .collect();
            for mask in 1..=2500 {
                let fields: Vec<_> = keys
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &key)| (mask & (1 << i) != 0).then_some(key))
                    .collect();
                let object = m
                    .layout
                    .object(None, fields.clone(), &vec![UNDEF; fields.len()])
                    .unwrap();
                let id = object[0] as u32;
                for (i, &key) in fields.iter().enumerate() {
                    assert_eq!(m.layout.slot(id, key), Some(i + 2));
                }
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn reflect_construct_keeps_new_target_out_of_plain_function_arguments() {
    let bytes = compile_named(
        "entry.cjs",
        r#"
        function Record(a, b) {
            this.args = [a, b, arguments.length, new.target === Record].join();
        }
        function Other() {}
        const own = Reflect.construct(Record, [2, 3]);
        const other = Reflect.construct(Record, [5, 6], Other);
        globalThis.result = [own.args, other.args, other instanceof Other].join("|");
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: the module constructs only its own local functions.
    unsafe { m.evaluate(1) }.unwrap();
    let result = m.global("result").unwrap();
    assert_eq!(m.text(&result).unwrap(), "2,3,2,true|5,6,2,false|true");
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn species_constructors_observe_array_and_regexp_operations() {
    fixture(
        r#"() {
        const values = [10, 20];
        function Bag(length) { this.size = length; }
        Object.defineProperty(values, "constructor", { value: { [Symbol.species]: Bag } });
        const copied = values.map(x => x + 1);
        const indices = [];
        function Splitter() {
            return { lastIndex: 0, exec() { indices.push(this.lastIndex++); return ["x"]; } };
        }
        const separator = { constructor: { [Symbol.species]: Splitter }, flags: "" };
        const fields = RegExp.prototype[Symbol.split].call(separator, "xxx");
        return [copied instanceof Bag, Reflect.get(copied, "size"), copied[1], fields.length, indices.join()].join("|");
    }"#,
        |m, f| {
            // SAFETY: the species constructors and all callbacks are local to the image.
            let result = unsafe { m.call(f, &[]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "true|2|21|4|0,1,2");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn sloppy_callbacks_receive_the_global_object() {
    let bytes = compile_named(
        "entry.cjs",
        r#"
        const seen = [];
        new Uint8Array(2).map(function() { seen.push(this); return 0; });
        globalThis.result = seen[0] === globalThis && seen[1] === globalThis;
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: the module runs its callbacks synchronously in this realm.
    unsafe { m.evaluate(1) }.unwrap();
    assert_eq!(m.global("result").unwrap().as_bool(), Some(true));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn array_accessors_survive_gc_and_respect_truncation() {
    fixture(
        r#"() {
        const a = [0, 1, 2, 3];
        Object.defineProperty(a, "1", { configurable: true, get() { a.length = 1; return 42; } });
        return () => {
            const b = a.with(2, 7);
            a[1] = 9;
            return b.join() + "|" + a.join();
        };
    }"#,
        |m, f| {
            // SAFETY: the fixture returns an image closure rooted across collection.
            let run = unsafe { m.call(f, &[]) }.unwrap();
            m.collect(true);
            // SAFETY: the closure and its captured array belong to the same instance.
            let result = unsafe { m.call(&run, &[]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "0,42,7,|0,9");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn missing_stack_arguments_keep_actual_count() {
    fixture(
        "(a,b,c,d,e,f) { return arguments.length * 10 + (e === undefined ? 1 : e) + (f === undefined ? 2 : f); }",
        |m, f| {
            for count in 0..=6 {
                let args = vec![Value::number(4.); count];
                // SAFETY: this boxed entry only reads its parameters and the argument count.
                let result = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(
                    result.as_number(),
                    Some([3., 13., 23., 33., 43., 56., 68.][count])
                );
            }
        },
    );
}

fn check_script(source: &str) {
    let bytes = compile(source);
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: the test module runs synchronously with a live image and instance.
    unsafe { m.evaluate(1) }.unwrap_or_else(|e| panic!("{e}: {source}"));
    let result = m.global("result").unwrap();
    assert_eq!(result.as_bool(), Some(true), "{source}");
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn constructor_and_function_prototypes() {
    check_script(
        r#"
        class C extends null {}
        const f = Function.prototype;
        const species = Object.getOwnPropertyDescriptor(Array, Symbol.species);
        globalThis.result = typeof f === 'function' && f() === undefined &&
            Object.getPrototypeOf(f) === Object.prototype && Object.getPrototypeOf(C.prototype) === null &&
            Array[Symbol.species] === Array && species?.get?.call(Map) === Map;
    "#,
    );
    check_script(
        r#"
        const Bound = Array.bind(null, 2);
        const a = Reflect.construct(Bound, []);
        const o = Reflect.construct(Object, [], Object.bind(null));
        globalThis.result = a.length === 2 && Array.isArray(a) && Object.getPrototypeOf(o) === Object.prototype;
    "#,
    );
    check_script(
        r#"
        function F() { return 1n; }
        function G() {}
        G.prototype = [];
        const a = Reflect.construct(F, [], G);
        const proto = G.prototype;
        G.prototype = 1;
        const b = Reflect.construct(F, [], G);
        const test = Function.prototype[Symbol.hasInstance];
        let caught = false;
        try { test.call(G, {}); } catch { caught = true; }
        globalThis.result = caught && !test.call(G, 1) && Object.getPrototypeOf(a) === proto &&
            Object.getPrototypeOf(b) === Object.prototype;
    "#,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn string_coercions_and_iterator_completion() {
    check_script(
        r#"
        const x = { [Symbol.toPrimitive](hint) { return hint === 'string' ? '10' : 2; } };
        const n = x as unknown as number;
        const s = x as unknown as string;
        const splitter = { [Symbol.split](s, limit) { return s === x && limit === x; } };
        const iter = 'a'[Symbol.iterator]();
        globalThis.result = parseInt(s, n) === 2 && parseFloat(s) === 10 && Symbol(s).description === '10' &&
            String({ toString() { return 42n; } }) === '42' && String.fromCharCode(n).charCodeAt(0) === 2 &&
            String.fromCodePoint(n).codePointAt(0) === 2 && 'abc'.charAt(n) === 'c' &&
            'abc'.slice(n) === 'c' && 'abc'.indexOf('a', n) === -1 && 'a'.padStart(3, s) === '10a' &&
            Reflect.apply(String.prototype.split, x, [splitter, x]) && iter.next().value === 'a' &&
            iter.next().done && iter.next().done;
    "#,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn json_keys_and_uris_preserve_lone_surrogates() {
    check_script(
        r#"
        const a = String.fromCharCode(0xd800);
        const b = String.fromCharCode(0xd801);
        const text = '{"\\ud800":1,"\\ud801":2}';
        const obj = JSON.parse(text, (key, value) => key === a ? 3 : value);
        const proxy = new Proxy({ x: 1 }, { ownKeys() { return []; } });
        globalThis.result = obj[a] === 3 && obj[b] === 2 && Object.keys(obj)[0] === a &&
            JSON.stringify(obj) === '{"\\ud800":3,"\\ud801":2}' && JSON.stringify(proxy) === '{}' &&
            decodeURI(a + '%41') === a + 'A' && decodeURIComponent('%2F' + b) === '/' + b;
    "#,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn collection_adders_consume_one_entry_at_a_time() {
    check_script(
        r#"
        const key = {};
        let closed = 0, step = 0;
        function* pairs() {
            const pair = {0: key, 1: "first"};
            yield pair;
            pair[1] = "last";
        }
        function* invalid() {
            try { yield 1; step++; } finally { closed++; }
        }
        const weak = Reflect.construct(WeakMap, [pairs()]);
        let failed = false;
        try { Reflect.construct(WeakSet, [invalid()]); } catch { failed = true; }
        globalThis.result = failed && closed === 1 && step === 0 && weak.get(key) === "first";
    "#,
    );
    check_script(
        r#"
        let closed = 0, step = 0;
        function* numbers() {
            try { yield "x"; step++; } finally { closed++; }
        }
        function* pairs() {
            const pair = ["key", "first"];
            yield pair;
            pair[1] = "last";
        }
        const obj = Reflect.apply(Object.fromEntries, Object, [pairs()]);
        let failed = false;
        try { Reflect.apply(Math.sumPrecise, Math, [numbers()]); } catch { failed = true; }
        globalThis.result = failed && closed === 1 && step === 0 && obj.key === "first";
    "#,
    );
    check_script(
        r#"
        let step = 0;
        const first = { get 0() { return step; }, 1: 'first' };
        const input = {
            [Symbol.iterator]() { return this; },
            next() { step++; return step === 1 ? { value: first } : { done: true }; }
        };
        const m = Reflect.construct(Map, [input]);
        globalThis.result = m.get(1) === 'first';
    "#,
    );
    fixture(
        r#"(C: SetConstructor) {
        const add = C.prototype.add;
        let calls = 0;
        Object.defineProperty(C.prototype, "add", {value: function (this: Set<number>, v: number) {
            calls++; return add.call(this, v);
        }});
        const s = Reflect.construct(C, [[1, 2, 1]]);
        return s.size === 2 && calls === 3;
    }"#,
        |m, f| {
            let ctor = m.bindings.intrinsics[&crate::aot::abi::builtin::Set.id].clone();
            // SAFETY: the fixture installs a temporary adder on its own Set prototype.
            assert_eq!(unsafe { m.call(f, &[ctor]) }.unwrap().as_bool(), Some(true));
        },
    );
    check_script(
        r#"
        const m = new Map([[1, 'a'], [2, 'b'], [1, 'c']]);
        globalThis.result = m.size === 2 && m.get(1) === 'c';
    "#,
    );
    check_script(
        r#"
        const entries = Array.from({length: 1024}, (_, i) => [i % 700, i] as const);
        const map = new Map(entries);
        let valid = map.size === 700;
        for (let i = 0; i < 700; i++) valid = valid && map.get(i) === (i < 324 ? i + 700 : i);
        globalThis.result = valid;
    "#,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_value_entry_calls_math_tanh() {
    let bytes = compile(
        "export function saturate(x:number,y:number){return Math.tanh(x+y);}\nObject.assign(globalThis,{saturate});",
    );
    let image = Image::parse(&bytes).unwrap();
    assert!(image.uses(MATH_TANH));
    let mut entries = value_entries(&image).filter(|entry| entry.parameters == 2);
    let saturate = entries.next().unwrap();
    assert!(entries.next().is_none());
    let mut instance = Instance::new(&image).unwrap();
    let function = instance.closure(saturate.closure, &[]).unwrap();
    assert!(!instance.table.missing(&image).contains(&MATH_TANH));
    let cases: [(f64, f64); 5] = [
        (1., -1.),
        (0.5, -1.),
        (0.125, 0.3),
        (i32::MAX as f64, 1.),
        (-0., -0.),
    ];
    for (x, y) in cases {
        // SAFETY: the fixed source's sole binary closure performs numeric addition
        // and calls the nonthrowing MathTanh slot. All storage outlives the call.
        let result = unsafe { instance.call(&function, &[Value::number(x), Value::number(y)]) }
            .unwrap()
            .as_number()
            .unwrap();
        assert_eq!(result.to_bits(), (x + y).tanh().to_bits());
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_flat_string_reads() {
    fixture(
        "(s:string, i:number) { return s.charCodeAt(i); }",
        |m, f| {
            for text in ["éÿ", "é\0🦀"] {
                let s = m.string(text).unwrap();
                for (i, c) in text.encode_utf16().enumerate() {
                    // SAFETY: this entry reads the flat string at a boxed integer index.
                    let result =
                        unsafe { m.call(f, &[s.clone(), Value::number(i as f64)]) }.unwrap();
                    assert_eq!(result.as_number(), Some(f64::from(c)));
                }
                // SAFETY: a positive out-of-range index loads the instance's boxed NaN.
                assert!(unsafe { m.call(f, &[s, Value::number(50.)]) }
                    .unwrap()
                    .as_number()
                    .unwrap()
                    .is_nan());
            }
        },
    );
    fixture("(a:string,b:string) { return a === b; }", |m, f| {
        for input in ["ü".repeat(90), "🦀".repeat(42)] {
            let a = m.string(&input).unwrap();
            let b = m.string(&input).unwrap();
            // SAFETY: both resolved strings are rooted for the comparison helper.
            assert_eq!(unsafe { m.call(f, &[a, b]) }.unwrap().as_bool(), Some(true));
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn aot_class_aliases_and_dynamic_methods_share_identity_after_gc() {
    fixture(
        r#"(trim: string, method: string, name: string) {
        const p = new URLSearchParams("id=mini");
        const values = new Set([1, 2]);
        const size = Object.getOwnPropertyDescriptor(Set.prototype, "size")!.get!;
        return [
            String.prototype[trim] === String.prototype.trimStart,
            "  x"[trim](),
            p[method] === URLSearchParams.prototype.get,
            p[method]("id"),
            values.keys === values.values,
            size.call(values),
            globalThis[name] === Uint8Array,
            Object.is(Uint8Array.from, Int16Array.from),
            Uint8Array.prototype.toString === Array.prototype.toString,
            Number.parseInt === parseInt
        ].join("|");
    }"#,
        |m, f| {
            let args = [
                m.string("trimLeft").unwrap(),
                m.string("get").unwrap(),
                m.string("Uint8Array").unwrap(),
            ];
            for _ in 0..2 {
                m.collect(true);
                // SAFETY: the methods and aliases are bound to this instance's rooted prototypes.
                let value = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(
                    m.text(&value).unwrap(),
                    "true|x|true|mini|true|2|true|true|true|true"
                );
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn class_methods_check_receivers_and_keep_hidden_state() {
    fixture(
        r#"(check:string, insert:string, compute:string) {
        const key={};
        const keys=new WeakSet([key]);
        const map=new WeakMap([[key,42]]);
        const err=new TypeError("test",{cause:key});
        return [
            keys.has(key),
            map[insert](key,7),
            map[compute]({},()=>9),
            Error[check](err),
            Error[check](Object.create(Error.prototype)),
            err.toString(),
            err.cause===key,
            Object.keys(err).length
        ].join("|");
    }"#,
        |m, f| {
            let args = [
                m.string("isError").unwrap(),
                m.string("getOrInsert").unwrap(),
                m.string("getOrInsertComputed").unwrap(),
            ];
            // SAFETY: the image constructs its own objects and uses only the supplied method names.
            let result = unsafe { m.call(f, &args) }.unwrap();
            assert_eq!(
                m.text(&result).unwrap(),
                "true|42|9|true|false|TypeError: test|true|0"
            );
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_inline_property_read_and_write() {
    fixture(
        "(o:{x:unknown}, v:unknown) { o.x=v; return o.x; }",
        |m, f| {
            let object = m.object(&[("x", Value::NULL)]).unwrap();
            m.collect(true);
            for i in 0..70 {
                let value = m.string(&format!("value {i}")).unwrap();
                let ptr = value.bits;
                // SAFETY: the single named property has a boxed inline slot in both front tables.
                let read = unsafe { m.call(f, &[object.clone(), value]) }.unwrap();
                assert_eq!(read.bits, ptr);
                drop(read);
                m.collect(false);
                assert!(m.vm.native_cell(ptr).is_some());
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn named_read_cache_distinguishes_layouts() {
    fixture("(o:{имя:string}) {return o.имя;}", |m, f| {
        let name = m.string("Москва").unwrap();
        let first = m.object(&[("имя", name.clone())]).unwrap();
        let second = m
            .object(&[("length", Value::NULL), ("имя", name.clone())])
            .unwrap();
        assert!(m
            .object(&[("имя", Value::NULL), ("имя", Value::NULL)])
            .is_err());
        m.collect(true);
        for object in [first, second].iter().cycle().take(128) {
            // SAFETY: both structures have the requested inline field at a known offset.
            let result = unsafe { m.call(f, std::slice::from_ref(object)) }.unwrap();
            assert_eq!(result.bits, name.bits);
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_array_lookup_preserves_values_and_checks_bounds() {
    fixture(
        "(xs:unknown[], index:number) { return xs[index]; }",
        |m, f| {
            let array = m.array(&[Value::number(-0.), Value::NULL]).unwrap();
            // SAFETY: this is a pristine array with a contiguous butterfly, and the index
            // is a non-negative int32. Past the end the stub uses the structure's pristine bit.
            unsafe {
                let zero = m.call(f, &[array.clone(), Value::number(0.)]).unwrap();
                assert!(zero.as_number().unwrap().is_sign_negative());
                assert!(m
                    .call(f, &[array.clone(), Value::number(1.)])
                    .unwrap()
                    .is_null());
                assert!(m
                    .call(f, &[array, Value::number(42.)])
                    .unwrap()
                    .is_undefined());
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_array_barrier_and_cycle_collection() {
    fixture(
        "(x:unknown[], i:number, v:unknown) {x[i]=v; return x[i];}",
        |m, f| {
            let a = m.array(&[Value::NULL, Value::NULL]).unwrap();
            m.collect(true);
            let x = m.string("child").unwrap();
            let ptr = x.bits;
            // SAFETY: both stores are in bounds in a writable contiguous array.
            unsafe {
                assert_eq!(
                    m.call(f, &[a.clone(), Value::number(0.), x]).unwrap().bits,
                    ptr
                );
                assert_eq!(
                    m.call(f, &[a.clone(), Value::number(1.), a.clone()])
                        .unwrap()
                        .bits,
                    a.bits
                );
            }
            m.collect(false);
            assert!(m.vm.native_cell(ptr).is_some());
            let owner = a.bits;
            drop(a);
            m.collect(true);
            assert!(m.vm.native_cell(ptr).is_none());
            assert!(m.vm.native_cell(owner).is_none());
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_writes_invalidate_partial_scans() {
    fixture("(x:unknown[], i:number, v:unknown) { x[i]=v; }", |m, f| {
        let a = m.array(&vec![Value::NULL; 16384]).unwrap();
        m.collect(true);
        m.vm.pause_native_scan(a.bits);
        let s = m.string("inserted after the first slice").unwrap();
        let ptr = s.bits;
        // SAFETY: index zero is in bounds and the write calls the native barrier.
        unsafe { m.call(f, &[a.clone(), Value::number(0.), s]) }.unwrap();
        m.vm.finish_native_scan();
        assert!(m.vm.native_cell(ptr).is_some());
        drop(a);
        m.collect(true);
        assert!(m.vm.native_cell(ptr).is_none());
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_constructor_and_method_use_image_builtin_keys() {
    let source = "(query:string,name:string) { return new URLSearchParams(query).get(name); }";
    fixture(source, |m, f| {
        for name in ["id", "other"] {
            let query = m.string("?id=from%20Rust&id=2").unwrap();
            let key = m.string(name).unwrap();
            // SAFETY: the two bound builtin cells call the redjs constructor and get
            // with rooted strings. Both paths return a flat string or null.
            let result = unsafe { m.call(f, &[query, key]) }.unwrap();
            m.collect(true);
            if name == "id" {
                assert_eq!(m.text(&result).unwrap(), "from Rust");
            } else {
                assert!(result.is_null());
            }
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_url_params_mutate_the_same_redjs_receiver() {
    let source = "(query:string,name:string,value:string) {
        const p = new URLSearchParams(query);
        p.set(name,value);
        return p.has(name) ? p.get(name) : null;
    }";
    fixture(source, |m, f| {
        let query = m.string("id=old&id=duplicate").unwrap();
        let key = m.string("id").unwrap();
        let value = m.string("Привет 🦀").unwrap();
        // SAFETY: all four native builtins take rooted string inputs or their
        // own receiver, and return a value of the type checked by the image.
        let result = unsafe { m.call(f, &[query, key, value]) }.unwrap();
        m.collect(true);
        assert_eq!(m.text(&result).unwrap(), "Привет 🦀");
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_url_params_calls_redjs() {
    fixture(
        "(params:URLSearchParams, name:string) { return params.get(name); }",
        |m, f| {
            let query = m
                .string("?id=hello+world&id=second&emoji=%F0%9F%A6%80")
                .unwrap();
            let params = m.construct("URLSearchParams", &[query]).unwrap();
            m.collect(true);
            for name in ["id", "emoji", "missing"].into_iter().cycle().take(72) {
                let key = m.string(name).unwrap();
                // SAFETY: the receiver is a rooted URLSearchParams with the get method
                // installed. The callback takes one flat string and returns a string or null.
                let result = unsafe { m.call(f, &[params.clone(), key]) }.unwrap();
                m.collect(false);
                match name {
                    "id" => assert_eq!(m.text(&result).unwrap(), "hello world"),
                    "emoji" => assert_eq!(m.text(&result).unwrap(), "🦀"),
                    _ => assert!(result.is_null()),
                }
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_factory_allocates_captured_function() {
    fixture(
        "(scale:number,bias:number) { return function apply(x:number){ return x*scale+bias; }; }",
        |m, f| {
            // SAFETY: this factory requests a slim closure with two boxed arguments through slot 53.
            let apply = unsafe { m.call(f, &[Value::number(2.5), Value::number(-4.)]) }.unwrap();
            m.collect(true);
            for x in [-1., 0.25, 99.] {
                // SAFETY: the returned function only reads its two numeric captures.
                let result = unsafe { m.call(&apply, &[Value::number(x)]) }.unwrap();
                assert_eq!(result.as_number(), Some(x * 2.5 - 4.));
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn full_constructor_closure_keeps_all_four_captures() {
    check_script(
        r#"
        export function make(a: number, b: number, c: number, d: number) {
            function Full(this: { value: number }, e: number) {
                this.value = a * 10000 + b * 1000 + c * 100 + d * 10 + e;
            }
            return Full;
        }
        const Full = Reflect.get({make}, "make")(1, 2, 3, 4);
        globalThis.result = new Full(5).value === 12345;
    "#,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn module_evaluates_once_and_keeps_static_state() {
    let bytes = compile(
        r#"
        export let n = 41;
        export function read() { return ++n; }
        globalThis.first = read();
        globalThis.next = read;
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: this linked module only writes two globals and a boxed numeric static.
    unsafe { m.evaluate(1) }.unwrap();
    assert_eq!(m.global("first").unwrap().as_number(), Some(42.));
    m.collect(true);
    let next = m.global("next").unwrap();
    for i in 43..50 {
        // SAFETY: the module's singleton function increments its own numeric static.
        unsafe {
            m.evaluate(1).unwrap();
            assert_eq!(m.call(&next, &[]).unwrap().as_number(), Some(f64::from(i)));
        }
        m.collect(false);
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn module_string_constants_and_static_root() {
    let bytes = compile(
        r#"
        export let n = "Привет 🦀";
        export function read() { return n; }
        globalThis.next = read;
        globalThis.name = "test";
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: all literals are flat strings and read returns a boxed static.
    unsafe { m.evaluate(1) }.unwrap();
    let name = m.global("name").unwrap();
    assert_eq!(m.text(&name).unwrap(), "test");
    m.collect(true);
    let read = m.global("next").unwrap();
    // SAFETY: the zero-argument closure only reads the initialized module variable.
    let result = unsafe { m.call(&read, &[]) }.unwrap();
    assert_eq!(m.text(&result).unwrap(), "Привет 🦀");
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn module_installs_skathi_prelude() {
    let source = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sk-app/src/prelude.js"
    ))
    .expect("Run the prelude test from the Skathi SDK");
    let bytes = compile(&format!(
        r#"
        declare const __SK_AOT_HOST__: typeof globalThis;
        (function(globalThis) {{
            const {{Object}} = globalThis;
            {source}
        }})(__SK_AOT_HOST__);
    "#
    ));
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    m.import_global("document").unwrap();
    // SAFETY: the SDK prelude installs globals and event delegates synchronously.
    unsafe { m.evaluate(1) }.unwrap();
    m.collect(true);
    assert_eq!(m.global("isSk").unwrap().as_bool(), Some(true));
    for name in ["addEventListener", "removeEventListener", "dispatchEvent"] {
        let fun = m.global(name).unwrap();
        assert!(matches!(
            m.vm.native_cell(fun.bits),
            Some(NativeCell::Closure(_))
        ));
    }
    let value = m.global("__SK_GLOBAL_EVENTS__").unwrap();
    assert!(matches!(
        m.vm.native_cell(value.bits),
        Some(NativeCell::Object(_))
    ));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn failed_entry_does_not_run_past_missing_operation() {
    fixture("(x:number){return Math.tanh(x);}", |m, f| {
        let handler = std::mem::replace(&mut m.table.handlers[MATH_TANH], std::ptr::null());
        // SAFETY: the numeric entry only invokes the guarded MathTanh operation.
        let error = unsafe { m.call(f, &[Value::number(1.)]) }.unwrap_err();
        assert!(error.contains("503"), "{error}");
        m.table.handlers[MATH_TANH] = handler;
        // SAFETY: the same path now has a bound numeric operation.
        assert_eq!(
            unsafe { m.call(f, &[Value::number(1.)]) }
                .unwrap()
                .as_number(),
            Some(1f64.tanh())
        );
    });
}
#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn module_uses_real_document() {
    let source = r#"
        declare const __SK_AOT_HOST__: typeof globalThis;
        const doc = __SK_AOT_HOST__.document;
        const view = doc.createElement("div");
        view.textContent = "Привет";
        globalThis.answer = view.textContent;
        globalThis.tag = view.tagName;
        globalThis.same = doc.createElement === doc.createElement;
    "#;
    let bytes = compile(source);
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    m.import_global("document").unwrap();
    m.collect(true);
    // SAFETY: this module uses synchronous DOM methods and boxed globals.
    unsafe { m.evaluate(1) }.unwrap();
    m.collect(true);
    let answer = m.global("answer").unwrap();
    let tag = m.global("tag").unwrap();
    assert_eq!(m.text(&answer).unwrap(), "Привет");
    assert_eq!(m.text(&tag).unwrap(), "DIV");
    assert_eq!(m.global("same").unwrap().as_bool(), Some(true));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn boxed_event_arguments_use_the_native_stack() {
    fixture(
        "(a:number,b:number,c:number,d:number,e:number,f:number,g:number,h:number,i:number,j:number,k:number){return a+e+f+h+k;}",
        |m, f| {
            let args = (1..=11)
                .map(|v| Value::number(v.into()))
                .collect::<Vec<_>>();
            // SAFETY: this entry reads boxed numbers from argument registers and the stack.
            let sum = unsafe { m.call(f, &args) }.unwrap();
            assert_eq!(sum.as_number(), Some(31.));
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn standard_methods_visible_through_computed_keys() {
    let groups = [
        (
            "Object",
            "assign getOwnPropertyDescriptor getOwnPropertyDescriptors getOwnPropertyNames getOwnPropertySymbols hasOwn is preventExtensions seal create defineProperties defineProperty freeze getPrototypeOf setPrototypeOf isExtensible isFrozen isSealed keys entries fromEntries values groupBy",
        ),
        (
            "Object.prototype",
            "hasOwnProperty isPrototypeOf propertyIsEnumerable toString valueOf toLocaleString",
        ),
        ("Array", "isArray from fromAsync of"),
        (
            "Array.prototype",
            "at concat copyWithin fill find findIndex findLast findLastIndex lastIndexOf pop push reverse shift unshift slice sort splice includes indexOf join keys entries values forEach filter flat flatMap map every some reduce reduceRight toReversed toSorted toSpliced with toLocaleString toString",
        ),
        ("String", "fromCharCode fromCodePoint raw"),
        ("String.prototype", "anchor at big blink bold charAt charCodeAt codePointAt concat endsWith fontcolor fontsize fixed includes indexOf isWellFormed italics lastIndexOf link localeCompare match matchAll normalize padEnd padStart repeat replace replaceAll search slice small split strike sub substr substring sup startsWith toString toWellFormed trim trimStart trimLeft trimEnd trimRight toLocaleLowerCase toLocaleUpperCase toLowerCase toUpperCase valueOf"),
        ("Number", "isFinite isInteger isNaN isSafeInteger parseFloat parseInt"),
        ("Number.prototype", "toExponential toFixed toPrecision toString valueOf toLocaleString"),
        ("Boolean.prototype", "toString valueOf"),
        ("Symbol", "for keyFor"),
        ("Symbol.prototype", "toString valueOf"),
        ("BigInt", "asUintN asIntN"),
        ("BigInt.prototype", "toLocaleString toString valueOf"),
        ("Function.prototype", "apply bind call toString"),
        ("Date", "now parse UTC"),
        ("Date.prototype", "toString toDateString toTimeString toISOString toUTCString toGMTString getDate setDate getDay getFullYear setFullYear getHours setHours getMilliseconds setMilliseconds getMinutes setMinutes getMonth setMonth getSeconds setSeconds getTime setTime getTimezoneOffset getUTCDate setUTCDate getUTCDay getUTCFullYear setUTCFullYear getUTCHours setUTCHours getUTCMilliseconds setUTCMilliseconds getUTCMinutes setUTCMinutes getUTCMonth setUTCMonth getUTCSeconds setUTCSeconds valueOf getYear setYear toJSON toLocaleString toLocaleDateString toLocaleTimeString"),
        ("Math", "abs acos acosh asin asinh atan atanh atan2 ceil cbrt expm1 clz32 cos cosh exp floor fround hypot imul log log1p log2 log10 max min pow random round sign sin sinh sqrt tan tanh trunc f16round"),
        ("JSON", "parse stringify rawJSON isRawJSON"),
        (
            "Reflect",
            "defineProperty deleteProperty apply construct get getOwnPropertyDescriptor getPrototypeOf has isExtensible ownKeys preventExtensions set setPrototypeOf",
        ),
        ("Proxy", "revocable"),
        (
            "Promise",
            "all allSettled allKeyed allSettledKeyed any race resolve reject withResolvers try",
        ),
        ("Promise.prototype", "then catch finally"),
        ("RegExp", "escape"),
        ("RegExp.prototype", "exec compile toString test"),
        ("Map", "groupBy"),
        (
            "Map.prototype",
            "get set has delete clear entries forEach keys values",
        ),
        (
            "Set.prototype",
            "has add delete difference clear entries forEach intersection isSubsetOf isSupersetOf isDisjointFrom symmetricDifference union values keys",
        ),
        ("WeakMap.prototype", "delete get set has"),
        ("WeakSet.prototype", "delete has add"),
        ("WeakRef.prototype", "deref"),
        ("FinalizationRegistry.prototype", "register unregister"),
        ("ArrayBuffer", "isView"),
        (
            "ArrayBuffer.prototype",
            "slice resize transfer transferToFixedLength",
        ),
        (
            "DataView.prototype",
            "getInt8 setInt8 getUint8 setUint8 getInt16 setInt16 getUint16 setUint16 getInt32 setInt32 getUint32 setUint32 getFloat32 setFloat32 getFloat64 setFloat64 getBigInt64 setBigInt64 getBigUint64 setBigUint64 getFloat16 setFloat16",
        ),
        (
            "Uint8Array.prototype",
            "entries keys values at copyWithin every fill filter find findIndex findLast findLastIndex forEach includes indexOf join lastIndexOf map reverse reduce reduceRight set slice some sort subarray toReversed toSorted with toLocaleString toString",
        ),
        ("Error", "isError"),
        ("Error.prototype", "toString"),
    ];
    fixture(
        "(type:string,proto:boolean,name:string){const obj=globalThis[type];return typeof (proto?obj.prototype:obj)[name]==='function';}",
        |m, f| {
            let mut missing = Vec::new();
            for (path, names) in groups {
                let (name, prototype) = path
                    .split_once('.')
                    .map_or((path, false), |(name, _)| (name, true));
                let holder = m.string(name).unwrap();
                for key in names.split_whitespace() {
                    let args = [
                        holder.clone(),
                        Value::boolean(prototype),
                        m.string(key).unwrap(),
                    ];
                    // SAFETY: the fixture only looks up properties on the instance's built-in objects.
                    let value =
                        unsafe { m.call(f, &args) }.unwrap_or_else(|e| panic!("{path}.{key}: {e}"));
                    if value.bits != redjs::webapi::util::TRUE {
                        missing.push(format!("{path}.{key}"));
                    }
                }
            }
            assert!(missing.is_empty(), "Missing methods: {missing:?}");
        },
    );
}
