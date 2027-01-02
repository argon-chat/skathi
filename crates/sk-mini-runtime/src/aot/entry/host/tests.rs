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
    #[redjs::host_fn]
    unsafe fn line(_: *mut c_void, _: *mut c_void) -> u64 {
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

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn dynamic_global_names_reach_host_classes_absent_from_the_image() {
    fixture(
        r#"(name:string, method:string) {
            const ctor = Reflect.get(globalThis, name);
            const desc = Object.getOwnPropertyDescriptor(globalThis, name);
            return [typeof ctor, ctor === globalThis[name], desc?.value === ctor,
                desc?.writable, desc?.enumerable, desc?.configurable,
                typeof Object.getOwnPropertyDescriptor(ctor.prototype, method)?.value,
                Reflect.set(globalThis, name, 42), globalThis[name],
                Reflect.deleteProperty(globalThis, name), name in globalThis].join("|");
        }"#,
        |m, f| {
            m.import_host_globals().unwrap();
            m.collect(true);
            for (name, method) in [
                ("IDBDatabase", "transaction"),
                ("OfflineAudioContext", "startRendering"),
                ("GPUBuffer", "mapAsync"),
                ("Response", "text"),
            ] {
                let args = [m.string(name).unwrap(), m.string(method).unwrap()];
                // SAFETY: the fixture uses local, rooted keys in its own realm.
                let result = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(
                    m.text(&result).unwrap(),
                    "function|true|true|true|false|true|function|true|42|true|false",
                    "{name}.{method}"
                );
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn typed_views_keep_host_properties_and_native_indexing() {
    use redjs::webapi::util::{define, enc_i32, make_u8};
    fixture(
        r#"(view: Uint8Array & {tag: number}) {
            return [view.tag, "tag" in view, view[0], view[-1], view.length,
                    view.byteLength, view.buffer.byteLength, view.join()].join("|");
        }"#,
        |m, f| {
            // SAFETY: the host publishes the view in this instance before the image reads it.
            unsafe {
                let g = m.context();
                let view = make_u8(g, &[7, 8]);
                define(g, view, "tag", enc_i32(42), 0);
                define(g, view, "-1", enc_i32(33), 0);
                define(g, redjs::glue::rjs_global(g), "view", view, 0);
                m.import_global("view").unwrap();
                let view = m.global("view").unwrap();
                let result = m.call(f, &[view]).unwrap();
                assert_eq!(m.text(&result).unwrap(), "42|true|7||2|2|2|7,8");
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn typed_view_writes_reach_the_original_host_handle() {
    use redjs::webapi::util::{define, enc_i32, get, js_string, make_u8, read_string, UNDEF};
    fixture(
        r#"(view) {
            const symbol = Symbol("tag");
            view[symbol] = 9;
            view.tag = "new";
            view.extra = 42;
            view["01"] = 17;
            view[0] = 259;
            view[-1] = 33;
            view.temporary = 5;
            delete view.temporary;
            Object.defineProperty(view, "local", { value: 7 });
            return [view.tag, view.extra, view["01"], view.join(), view[-1],
                    view[symbol], Reflect.set(view, "local", 1), view.local,
                    Reflect.set(view, "locked", 1), view.locked].join("|");
        }"#,
        |m, f| {
            // SAFETY: the global keeps the original host handle live across the image call.
            unsafe {
                let g = m.context();
                let view = make_u8(g, &[7, 8]);
                define(g, view, "tag", js_string(g, "old"), 0);
                define(g, view, "locked", enc_i32(6), 1);
                define(g, redjs::glue::rjs_global(g), "view", view, 0);
                m.import_global("view").unwrap();
                let arg = m.global("view").unwrap();
                let result = m.call(f, &[arg]).unwrap();
                m.collect(true);
                assert_eq!(read_string(g, get(g, view, "tag")).as_deref(), Some("new"));
                assert_eq!(get(g, view, "extra"), enc_i32(42));
                assert_eq!(get(g, view, "01"), enc_i32(17));
                assert_eq!(get(g, view, "temporary"), UNDEF);
                assert_eq!(m.text(&result).unwrap(), "new|42|17|3,8||9|false|7|false|6");
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn host_constructs_and_transfers_buffers_through_image_intrinsics() {
    use redjs::webapi::util::{call, define, enc_i32, get, new_array, set_i, UNDEF};
    fixture(
        "(first: Uint8Array, next: Uint8Array) { return first.length === 0 && next.length === 2 && next[0] === 42; }",
        |m, f| {
            // SAFETY: the owner stays pinned and the host holds every value through the call.
            unsafe {
                let g = m.context();
                let global = redjs::glue::rjs_global(g);
                let reflect = get(g, global, "Reflect");
                let construct = get(g, reflect, "construct");
                let new = |name, arg| {
                    let list = new_array(g);
                    set_i(g, list, 0, arg);
                    call(g, construct, UNDEF, &[get(g, global, name), list]).unwrap()
                };
                let buffer = new("ArrayBuffer", enc_i32(256));
                let view = new("Uint8Array", buffer);
                set_i(g, view, 0, enc_i32(42));
                define(g, global, "first", view, 0);
                m.import_global("first").unwrap();
                let exact = call(g, get(g, buffer, "transfer"), buffer, &[enc_i32(2)]).unwrap();
                let next = new("Uint8Array", exact);
                define(g, global, "next", next, 0);
                m.import_global("next").unwrap();
                let values = [m.global("first").unwrap(), m.global("next").unwrap()];
                let result = m.call(f, &values).unwrap();
                assert_eq!(result.as_bool(), Some(true));
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn object_assign_updates_a_structured_clone_in_place() {
    fixture(
        r#"() {
            const base = { layer: { opacity: 1, visible: true } };
            const out = structuredClone(base);
            const source = structuredClone({ opacity: 0.5, colour: [1, 2, 3] });
            const assigned = Object.assign(out.layer, source);
            return assigned === out.layer && out.layer.opacity === 0.5 && out.layer.visible
                && assigned.colour === source.colour && assigned.colour[1] === 2
                && base.layer.opacity === 1;
        }"#,
        |m, f| {
            m.import_host_globals().unwrap();
            // SAFETY: the fixture owns the clone callback and its arguments.
            let result = unsafe { m.call(f, &[]) }.unwrap();
            assert_eq!(result.as_bool(), Some(true));
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn structured_clone_preserves_array_methods_holes_and_references() {
    fixture(
        r#"() {
            const size = [4, 8, 1];
            const sparse = new Array<number>(4);
            sparse[1] = 2;
            const loop: unknown[] = [];
            loop.push(loop);
            const copy = structuredClone({ size, alias: size, sparse, loop, empty: [] as number[] });
            copy.alias[1] = 5;
            return Array.isArray(copy.size) && copy.size !== size && copy.size === copy.alias
                && copy.size.map(v => v + 1).join() === "5,6,2" && size[1] === 8
                && copy.loop[0] === copy.loop && copy.empty.push(3) === 1
                && copy.sparse.length === 4 && copy.sparse[1] === 2
                && !(0 in copy.sparse) && !(3 in copy.sparse);
        }"#,
        |m, f| {
            m.import_host_globals().unwrap();
            // SAFETY: the fixture uses the installed synchronous structured clone callback.
            let result = unsafe { m.call(f, &[]) }.unwrap();
            assert_eq!(result.as_bool(), Some(true));
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_frames_keep_arguments_and_receiver_across_reentry() {
    use redjs::webapi::util as u;
    use std::ffi::c_void;

    #[redjs::host_fn]
    unsafe fn inspect(g: *mut c_void, frame: *mut c_void) -> u64 {
        // SAFETY: the owner keeps the frame and its arguments live across the nested call.
        unsafe {
            let count = u::cf_argc(frame);
            if count == 0 {
                return u::cf_this(frame);
            }
            let nested = u::call(
                g,
                u::cf_arg(frame, 0),
                u::UNDEF,
                &[u::enc_i32(count as i32)],
            );
            u::enc_bool(
                nested == Ok(u::cf_this(frame))
                    && u::cf_arg(frame, count - 1) == u::cf_this(frame)
                    && u::cf_arg(frame, count) == u::UNDEF,
            )
        }
    }

    fixture(
        r#"(inspect) {
            const receiver = {};
            const bound = inspect.bind(receiver);
            const check = (n) => (count) => count === n ? bound() : null;
            const proxy = new Proxy(bound, {});
            return bound() === receiver && bound(check(2), receiver)
                && proxy(check(8), 1, 2, 3, 4, 5, 6, receiver)
                && inspect.bind(receiver, check(9))(1, 2, 3, 4, 5, 6, 7, receiver);
        }"#,
        |m, f| {
            // SAFETY: the callback and its reentrant calls use this pinned instance.
            unsafe {
                let g = m.context();
                let fun = u::make_fn(g, "inspect", 0, inspect);
                u::define(g, redjs::glue::rjs_global(g), "inspect", fun, 0);
                m.import_global("inspect").unwrap();
                let arg = m.global("inspect").unwrap();
                m.collect(true);
                assert_eq!(m.call(f, &[arg]).unwrap().as_bool(), Some(true));
            }
        },
    );
}
