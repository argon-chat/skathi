use super::*;
use crate::aot::entry::callbacks::with_frame;
use crate::aot::entry::tests::{compile, compile_files};

const COUNTER: &str = "export let a = 37; export function b() { return ++a; }";

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn rejected_module_keeps_the_original_throw() {
    let bytes = compile_files(
        "entry.ts",
        "import('./other.ts').catch(reason => { globalThis.reason = reason });",
        &[("other.ts", "export const x = 1; throw 42;")],
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: this fixture holds the owning instance until the rejection callback runs.
    unsafe {
        let context = m.context();
        m.evaluate(1).unwrap();
        m.collect(true);
        redjs::web::checkpoint(context);
    }
    assert_eq!(m.global("reason").unwrap().as_number(), Some(42.));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn literal_and_computed_blob_imports_reject_without_aborting_the_image() {
    let bytes = compile_files(
        "entry.cjs",
        r#"
        import("blob:sk://app/example").catch(e => { globalThis.literal = e.message; });
        globalThis.load = path => import(path).catch(e => { globalThis.computed = e.message; });
        "#,
        &[],
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: this fixture holds the owning instance until both import jobs finish.
    unsafe {
        let context = m.context();
        m.evaluate(1).unwrap();
        let load = m.global("load").unwrap();
        let path = m.string("blob:sk://app/example").unwrap();
        m.call(&load, &[path]).unwrap();
        assert!(m.global("literal").is_none() && m.global("computed").is_none());
        m.collect(true);
        redjs::web::checkpoint(context);
    }
    for key in ["literal", "computed"] {
        let error = m.global(key).unwrap();
        let message = m.text(&error).unwrap();
        assert!(message.contains("blob:sk://app/example"), "{message}");
        assert!(message.contains("Include it in the bundle"), "{message}");
    }
    assert!(!m.vm.failed());
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn dynamic_import_rejects_an_unbundled_file() {
    let bytes = compile(
        r#"
        export function run(specifier: string) {
            import(specifier).then(
                () => { globalThis.outcome = 'resolved' },
                error => { globalThis.outcome = error.message },
            );
        }
        Object.assign(globalThis, { run });
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    assert!(image.uses(op::IMPORT_DYNAMIC));
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: this fixture holds the owning instance until all import jobs finish.
    unsafe {
        let context = m.context();
        m.evaluate(1).unwrap();
        let run = m.global("run").unwrap();
        let missing = m.string("./missing.ts").unwrap();
        m.call(&run, &[missing]).unwrap();
        m.collect(true);
        redjs::web::checkpoint(context);
    }
    let error = m.global("outcome").unwrap();
    assert!(m.text(&error).unwrap().contains("./missing.ts"));
    assert!(!m.vm.failed());
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn mock_module_keeps_exports_rooted_and_skips_body() {
    let bytes = compile_files(
        "entry.ts",
        "import('./other.ts').then(ns => { globalThis.namespace = ns });",
        &[("other.ts", "globalThis.ran = true; export const a = 0;")],
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    let mock = m.object(&[("a", Value::number(42.))]).unwrap();
    let identity = mock.bits;
    m.mock_module(1, &mock).unwrap();
    drop(mock);
    m.collect(true);
    // SAFETY: all imported values stay in this pinned instance through the checkpoint.
    unsafe {
        let context = m.context();
        m.evaluate(1).unwrap();
        redjs::web::checkpoint(context);
    }
    assert_eq!(m.global("namespace").unwrap().bits, identity);
    assert!(m.global("ran").is_none());
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn bundled_commonjs_returns_the_exported_object() {
    let bytes = compile_files(
        "entry.ts",
        "const api = require('./other.cjs'); globalThis.result = api.answer;",
        &[("other.cjs", "module.exports = { answer: 42 };")],
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: these synchronous modules export and consume a numeric literal.
    unsafe { m.evaluate(1) }.unwrap();
    assert_eq!(m.global("result").unwrap().as_number(), Some(42.));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn static_import_uses_compiled_module_start() {
    let bytes = compile_files(
        "entry.ts",
        "import * as other from './other.ts'; Object.assign(globalThis, {other, n:other.b()});",
        &[("other.ts", COUNTER)],
    );
    let image = Image::parse(&bytes).unwrap();
    assert!(image.uses(op::GET_MODULE_NAMESPACE));
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: the two synchronous modules share the image's static slots.
    unsafe { m.evaluate(1) }.unwrap();
    assert_eq!(m.global("n").unwrap().as_number(), Some(38.));
    let other = m.global("other").unwrap();
    assert_eq!(m.globals.loader.owners[&other.bits], 1);
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn bundled_import_exposes_live_bindings_across_collections() {
    let bytes = compile_files(
        "entry.ts",
        r#"
        async function run(specifier: string) {
            const ns = await import('./other.ts');
            globalThis.before = ns.a;
            ns.b();
            globalThis.after = ns.a;
            globalThis.same = ns === await import('./other.ts');
            globalThis.dynamic = ns === await import(specifier);
        }
        globalThis.run = run;
    "#,
        &[("other.ts", COUNTER)],
    );
    let image = Image::parse(&bytes).unwrap();
    assert!(image.uses(op::IMPORT_MODULE));
    assert!(image.uses(op::IMPORT_DYNAMIC));
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: this bundled fixture retains the owning instance until jobs drain.
    unsafe {
        let context = m.context();
        m.evaluate(1).unwrap();
        let run = m.global("run").unwrap();
        let specifier = m.string("./other.ts").unwrap();
        m.call(&run, &[specifier]).unwrap();
        m.collect(true);
        redjs::web::checkpoint(context);
    }
    assert!(!m.vm.failed());
    assert_eq!(m.global("before").unwrap().as_number(), Some(37.));
    assert_eq!(m.global("after").unwrap().as_number(), Some(38.));
    assert_eq!(m.global("same").unwrap().as_bool(), Some(true));
    assert_eq!(m.global("dynamic").unwrap().as_bool(), Some(true));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn require_caches_bundled_namespace_and_resolves_sibling() {
    let bytes = compile_files(
        "entry.ts",
        r#"
        function probe(name: string) {
            const ns = require('./other.ts');
            return [ns.b(), ns.a, ns === require(name)].join('|');
        }
        Object.assign(globalThis, {probe});
    "#,
        &[("other.ts", COUNTER)],
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    assert!(image.uses(op::REQUIRE_DYNAMIC) || image.uses(op::REQUIRE_DYNAMIC_WITH_REQUIRER));
    // SAFETY: both modules are synchronous and use the same boxed entry ABI.
    unsafe { m.evaluate(1) }.unwrap();
    let probe = m.global("probe").unwrap();
    let specifier = m.string("./other.ts").unwrap();
    for want in ["38|38|true", "39|39|true"] {
        m.collect(true);
        // SAFETY: the callee and its string argument are rooted by this instance.
        let result = unsafe { m.call(&probe, std::slice::from_ref(&specifier)) }.unwrap();
        assert_eq!(m.text(&result).unwrap(), want);
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn meta_binding_is_stable_and_includes_entry_path() {
    let bytes = compile(
        "const meta = import.meta; Object.assign(globalThis, {meta, same: meta === import.meta});",
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    assert!(image.uses(op::MODULE_BUILTIN_CELL));
    // SAFETY: this fixture reads only the entry module's import metadata.
    unsafe { m.evaluate(1) }.unwrap();
    let meta = m.global("meta").unwrap();
    m.collect(true);
    assert_eq!(m.global("same").unwrap().as_bool(), Some(true));
    assert_eq!(m.globals.loader.metadata[&(0, 0)].bits, meta.bits);
    assert!(image.module_path(0).unwrap().ends_with("entry.ts"));
    assert!(image.module_data(u32::MAX).is_err());
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn module_bindings_and_link_constants_share_the_realm() {
    let bytes = compile("globalThis.value = Array.isArray;");
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: this test pins the owner until all module callbacks finish.
    unsafe {
        m.context();
        m.evaluate(1).unwrap();
    }
    let value = m.global("value").unwrap();
    m.bind_native(1, &value).unwrap();
    m.bind_runtime_module(3, &value).unwrap();
    m.collect(true);
    with_frame(&mut m.vm, |c| {
        let array_test = crate::aot::abi::LINK_TIME_CONSTANTS
            .iter()
            .position(|&s| s == "isArray")
            .unwrap();
        assert_eq!(bindings::link_constant(c, array_test as u32)?, value.bits);
        assert_eq!(bindings::builtin_module(c, 3)?, value.bits);
        assert!(bindings::builtin_module(c, u32::MAX).is_err());
        assert_eq!(c.globals.loader.native_bindings[&1].bits, value.bits);
        let meta = bindings::import_meta(c, 0, 0)?;
        assert_eq!(get(c, meta, "main")?, TRUE);
        let url = get(c, meta, "url")?;
        let url = String::from_utf16_lossy(&c.primitive_units(url)?);
        assert!(
            url.starts_with("file:///") && url.ends_with("/entry.ts"),
            "{url}"
        );
        Ok(())
    })
    .unwrap();
}
