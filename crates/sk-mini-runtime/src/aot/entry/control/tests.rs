use super::*;
use crate::aot::{
    entry::{callbacks, tests::fixture},
    Value,
};

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn eval_handles_values_and_rejects_source_in_the_callers_realm() {
    let bytes = crate::aot::entry::tests::compile(
        r#"
        function probe(value: unknown) {
            try { return eval(value as string); }
            catch (e) { return e instanceof EvalError; }
        }
        Object.assign(globalThis,{unmodified:probe(42),disabled:probe("1+1")});
        const indirect = eval;
        globalThis.identity = indirect(42 as unknown as string);
        try { indirect("globalThis.ran = true"); }
        catch (e) { globalThis.blocked = e instanceof EvalError; }
        try { Promise.resolve.call(indirect, 1); }
        catch (e) { globalThis.nonConstructor = e instanceof TypeError; }
        globalThis.probe = probe;
    "#,
    );
    let image = crate::aot::Image::parse(&bytes).unwrap();
    assert!(image.uses(op::DIRECT_EVAL));
    let mut m = crate::aot::entry::Instance::new(&image).unwrap();
    // SAFETY: this module only tests the realm's disabled-evaluation behavior.
    unsafe { m.evaluate(1) }.unwrap();
    assert_eq!(m.global("unmodified").unwrap().as_number(), Some(42.));
    assert_eq!(m.global("disabled").unwrap().as_bool(), Some(true));
    assert_eq!(m.global("identity").unwrap().as_number(), Some(42.));
    assert_eq!(m.global("blocked").unwrap().as_bool(), Some(true));
    assert_eq!(m.global("nonConstructor").unwrap().as_bool(), Some(true));
    assert!(m.global("ran").is_none());
    let f = m.global("probe").unwrap();
    // SAFETY: the generic call entry accepts a single ordinary argument.
    assert_eq!(
        unsafe { m.call(&f, &[Value::number(7.)]) }
            .unwrap()
            .as_number(),
        Some(7.)
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn runtime_constructor_lookup_rejects_function_compilation() {
    fixture(
        r#"(name: string, construct: boolean) {
            const ctor = globalThis[name];
            try { return construct ? new ctor("42").valueOf() : ctor("42"); }
            catch (e) {
                if (!(e instanceof TypeError)) throw e;
                return e.message;
            }
        }"#,
        |m, f| {
            for construct in [false, true] {
                let mut args = [m.string("Function").unwrap(), Value::boolean(construct)];
                // SAFETY: the probe and its arguments belong to this instance.
                let error = unsafe { m.call(f, &args) }.unwrap();
                let message = m.text(&error).unwrap();
                assert!(
                    message.contains("Dynamic function compilation"),
                    "{message}"
                );
                args[0] = m.string("Number").unwrap();
                // SAFETY: the same entry accepts another rooted builtin name.
                assert_eq!(unsafe { m.call(f, &args) }.unwrap().as_number(), Some(42.));
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn template_arrays_are_frozen_and_reused_at_the_same_site() {
    fixture(
        r#"() {
        function tag(strings: TemplateStringsArray) {return strings;}
        function atSite(){return tag`foo\nbar`;}
        const a=atSite();
        return a===atSite() && Object.isFrozen(a) && Object.isFrozen(a.raw) && a.raw[0]==="foo\\nbar" && a[0]==="foo\nbar";
    }"#,
        |m, f| {
            assert!(m.image.uses(op::NEW_TEMPLATE_OBJECT));
            for _ in 0..2 {
                m.collect(true);
                // SAFETY: the image only constructs and compares immutable template literals.
                assert_eq!(unsafe { m.call(f, &[]) }.unwrap().as_bool(), Some(true));
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn numeric_sort_and_equal_keys_keep_order() {
    fixture(
        r#"(n:number) {
        const a=[3,n,2,1,-1]; a.sort((a,b)=>a-b);
        const b=[{x:2,i:3},{x:n,i:1},{x:2,i:4}]; b.sort((a,b)=>a.x-b.x);
        return a.join(",")+"|"+b.map(v=>v.i).join(",");
    }"#,
        |m, f| {
            // SAFETY: the compiled comparator uses numeric operands.
            let result = unsafe { m.call(f, &[Value::number(1.)]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "-1,1,1,2,3|1,3,4");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn reserved_operations_are_traps_and_restore_the_active_frame() {
    fixture("(value:number){return value;}", |m, _| {
        // SAFETY: this fixture remains pinned until all synchronous operations finish.
        unsafe { m.context() };
        callbacks::with_frame(&mut m.vm, |frame| {
            assert!(super::super::operations::ACTIVE.get().is_null());
            let error = frame
                .run_native(|_| {
                    // SAFETY: the trap has no arguments and borrows only this active context.
                    unsafe { reserved::<{ op::ARRAY_INDEX_OF_VALUE_INT32_OR_CONTIGUOUS }>() };
                    UNDEF
                })
                .unwrap_err();
            assert!(error.contains("reserved"));
            assert!(super::super::operations::ACTIVE.get().is_null());
            Ok(())
        })
        .unwrap();
    });
}
