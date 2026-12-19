use super::*;
use crate::tree::{read_tree, with_tree};
use sk_runtime::{testing::on_js_thread, JsRuntime};

fn add(t: &mut Tree, tag: &str, parent: u32, props: &[(&str, &str)]) -> u32 {
    let name = t.intern(tag);
    let id = t.create_element(name);
    t.insert(id, parent, 0);
    for &(k, v) in props {
        write(t, id, k, Some(v.into()));
    }
    id
}

#[test]
fn incomplete_numbers_and_empty_fields_have_distinct_validity() {
    with_tree(|t| {
        let root = t.create_root();
        let id = add(t, "input", root, &[("type", "number"), ("min", "1")]);
        edit(t, id, Some(""), false);
        assert!(matches(t, id, ":valid", true));
        number_edit(t, id, true);
        assert!(evaluate(t, id).bad);
        assert!(matches(t, id, ":invalid", true));
        assert!(matches(t, id, ":in-range", true));
        number_edit(t, id, false);
        assert!(matches(t, id, ":valid", true));
        number_edit(t, id, true);
        assigned(t, id);
        assert!(!evaluate(t, id).bad);
    });
}

#[test]
fn composition_is_an_edit_until_blur() {
    with_tree(|t| {
        let root = t.create_root();
        let id = add(t, "input", root, &[("required", ""), ("minlength", "5")]);
        input(
            t,
            id,
            &crate::EventPayload {
                key: Some("字"),
                b: 1.,
                ..Default::default()
            },
        );
        assert!(evaluate(t, id).short);
        assert!(!matches(t, id, ":user-invalid", false));
        blur(t, id);
        assert!(matches(t, id, ":user-invalid", false));
    });
}

#[test]
fn bypassed_submission_marks_controls_and_reset_clears_their_edits() {
    on_js_thread(|| {
        JsRuntime::with(install);
        for (attr, button_attr) in [("novalidate", false), ("formnovalidate", true)] {
            let (form, id, button) = with_tree(|t| {
                let root = t.create_root();
                let form = add(t, "form", root, &[("id", "owner")]);
                let id = add(t, "input", root, &[("form", "owner"), ("minlength", "5")]);
                let button = add(t, "button", form, &[]);
                write(
                    t,
                    if button_attr { button } else { form },
                    attr,
                    Some(String::new()),
                );
                edit(t, id, Some("x"), false);
                (form, id, button)
            });
            JsRuntime::with(|rt| {
                let call =
                    format!("__sk_validate_submission({{__skId:{form}}},{{__skId:{button}}})");
                assert_eq!(rt.ctx().eval(&call).unwrap().as_bool(), Some(true));
                assert!(read_tree(|t| matches(t, id, ":user-invalid", false)));
                rt.ctx()
                    .eval(&format!("__sk_reset_validation({{__skId:{id}}})"))
                    .unwrap();
                read_tree(|t| {
                    assert!(!matches(t, id, ":user-invalid", false));
                    assert!(!flag(t, id, ":user-edited"));
                    assert_eq!(current(t, id), "");
                });
            });
        }
    });
}

#[test]
fn clock_text_does_not_evaluate_watched_radios() {
    with_tree(|t| {
        let root = t.create_root();
        let form = add(t, "form", root, &[("id", "choices")]);
        let clock = add(t, "span", root, &[]);
        let text = t.create_text();
        t.insert(text, clock, 0);
        let mut last = 0;
        for _ in 0..100 {
            last = add(
                t,
                "input",
                root,
                &[
                    ("type", "radio"),
                    ("form", "choices"),
                    ("name", "r"),
                    ("required", ""),
                ],
            );
            assert!(matches(t, last, ":invalid", true));
        }
        assert!(matches(t, form, ":invalid", true));
        changed(t);
        EVALUATIONS.set(0);
        t.set_text(text, "12:00".into());
        assert!(changed(t).is_empty());
        t.set_element_text(clock, "12:01".into());
        assert!(changed(t).is_empty());
        let tick = add(t, "span", clock, &[("value", "1")]);
        t.remove(tick);
        assert!(changed(t).is_empty());
        assert_eq!(EVALUATIONS.get(), 0);
        write(t, last, ":checked", Some(String::new()));
        assert_eq!(changed(t).len(), 101);
        assert_eq!(EVALUATIONS.get(), 100);
    });
}

#[test]
fn email_trims_ascii_whitespace_and_custom_messages_use_dom_strings() {
    on_js_thread(|| {
        let id = with_tree(|t| {
            let root = t.create_root();
            let id = add(
                t,
                "input",
                root,
                &[("type", "email"), ("required", ""), ("value", " a@b.co ")],
            );
            assert!(evaluate(t, id).valid());
            write(t, id, "value", Some("   ".into()));
            let v = evaluate(t, id);
            assert!(v.missing && !v.ty);
            id
        });
        JsRuntime::with(|rt| {
            install(rt);
            let result = rt
                .ctx()
                .eval(&format!(
                    r#"(() => {{
                const c = {{}}, input = Object.create(c), button = Object.create(c);
                __sk_validation_install(c, {{}}, input, button);
                const n = Object.assign(Object.create(input), {{__skId:{id}}});
                n.setCustomValidity(null);
                const converted = n.validationMessage === String(null);
                const reason = {{}};
                try {{ n.setCustomValidity({{toString(){{throw reason}}}}); }}
                catch (e) {{ return e === reason && converted && !("formNoValidate" in c)
                    && "formNoValidate" in input && "formNoValidate" in button; }}
                return false;
            }})()"#
                ))
                .unwrap();
            assert_eq!(result.as_bool(), Some(true));
        });
    });
}
