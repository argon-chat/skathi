use crate::aot::entry::tests::fixture;

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn dom_exception_preserves_host_slots_and_error_identity() {
    fixture(
        r#"() {
            const e = new DOMException("unavailable", "NotSupportedError");
            return [e instanceof DOMException, e instanceof Error, Error.isError(e),
                    e.name, e.message, e.code, Object.hasOwn(e, "message")].join("|");
        }"#,
        |m, f| {
            // SAFETY: this synchronous entry uses the installed DOMException constructor.
            let result = unsafe { m.call(f, &[]) }.unwrap();
            assert_eq!(
                m.text(&result).unwrap(),
                "true|true|true|NotSupportedError|unavailable|9|false"
            );
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_host_params_get_all_and_size() {
    fixture(
        r#"(query:string) {
            const p = new URLSearchParams(query);
            const all = p.getAll("v");
            return [p.size,all.length,all[0],all[1]].join("|");
        }"#,
        |m, f| {
            for _ in 0..2 {
                m.collect(true);
                let query = m.string("?v=one&k=test&v=two+words").unwrap();
                // SAFETY: the fixture uses the installed URLSearchParams constructor and methods.
                let result = unsafe { m.call(f, &[query]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), "3|2|one|two words");
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_host_accessor_and_static_method() {
    fixture(
        r#"(input:string) {
            const u = new URL(input);
            u.hash = "changed";
            return [URL.canParse(input),u.host,u.hash,u.href].join("|");
        }"#,
        |m, f| {
            m.collect(true);
            let input = m.string("https://example.test/").unwrap();
            // SAFETY: the URL accessor and static method receive rooted, local inputs.
            let result = unsafe { m.call(f, &[input]) }.unwrap();
            assert_eq!(
                m.text(&result).unwrap(),
                "true|example.test|#changed|https://example.test/#changed"
            );
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_host_text_codec_classes() {
    fixture(
        r#"(s:string) {
            const encoded = new TextEncoder().encode(s);
            return new TextDecoder().decode(encoded);
        }"#,
        |m, f| {
            m.collect(true);
            let s = m.string("Привет 🌎").unwrap();
            // SAFETY: both classes are installed by the host and use a local typed array.
            let result = unsafe { m.call(f, &[s]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "Привет 🌎");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_host_deferred_registration_preserves_intrinsics_and_lazy_accessors() {
    use redjs::webapi::util::{define_class, enc_i32, ClassSpec};
    use std::{
        ffi::c_void,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static READS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "sysv64" fn line(_: *mut c_void, _: *mut c_void) -> u64 {
        READS.fetch_add(1, Ordering::Relaxed);
        enc_i32(42)
    }

    fixture(
        r#"(name:string) {
            const ctor = globalThis[name];
            const proto = ctor.prototype;
            return proto.constructor === ctor ? proto.line : 0;
        }"#,
        |m, f| {
            let array = m.global("Array").unwrap();
            m.layout.intern(&m.image, "BuildMessage").unwrap();
            // SAFETY: this test owns the context and both registrations use static callbacks.
            unsafe {
                m.with_context(|g| {
                    for name in ["BuildMessage", "Array"] {
                        define_class(
                            g,
                            &ClassSpec {
                                name,
                                arity: 0,
                                construct: None,
                                parent_proto: 0,
                                methods: &[],
                                getters: &[("line", line)],
                                accessors: &[],
                            },
                        );
                    }
                });
            }
            m.import_host_globals().unwrap();
            m.import_host_globals().unwrap();
            assert_eq!(m.global("Array").unwrap().bits, array.bits);
            assert!(m.bindings.classes.contains_key("BuildMessage"));
            assert_eq!(READS.load(Ordering::Relaxed), 0);
            m.collect(true);
            let name = m.string("BuildMessage").unwrap();
            // SAFETY: the installed getter has no side effects on the VM.
            let result = unsafe { m.call(f, &[name]) }.unwrap();
            assert_eq!(result.as_number(), Some(42.));
            assert_eq!(READS.load(Ordering::Relaxed), 1);
        },
    );
}
