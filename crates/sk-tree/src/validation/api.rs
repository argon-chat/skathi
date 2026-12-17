use super::*;
use crate::{
    native_dom::{accessor, method, node_by_id, node_id},
    tree,
};
use sk_runtime::redjs::{capi::JSClassRef, ffi::redjs_protect, glue, webapi::util::*};
use sk_runtime::{host::global, host_fn, JsRuntime};
use std::{cell::Cell, ffi::c_void};

struct State;
#[derive(Clone, Copy, Default)]
struct Class {
    cls: usize,
    proto: u64,
    node: usize,
    state: usize,
    regexp: u64,
    test: u64,
}
thread_local! {
    static CLASS: Cell<Class> = Cell::new(Class::default());
}

unsafe fn flag_of(g: *mut c_void, this: u64, read: impl FnOnce(&Validity) -> bool) -> u64 {
    unsafe {
        let c = CLASS.get();
        if host_data::<State>(g, c.cls as JSClassRef, this).is_none() {
            return throw_type_error(g, "Use a ValidityState object as the receiver");
        }
        let id = node_id(g, named_slot_get(g, this, c.node as *mut c_void)).unwrap_or(0);
        enc_bool(tree::read_tree(|t| read(&evaluate(t, id))))
    }
}

macro_rules! getter {
    ($name:ident, $f:expr) => {
        host_fn!(fn $name(g, args) {
            unsafe { flag_of(g, args.this().0, $f) }
        });
    };
}

getter!(missing, |v| v.missing);
getter!(type_mismatch, |v| v.ty);
getter!(pattern, |v| v.pattern);
getter!(too_long, |v| v.long);
getter!(too_short, |v| v.short);
getter!(underflow, |v| v.under);
getter!(overflow, |v| v.over);
getter!(mismatch, |v| v.step);
getter!(bad, |v| v.bad);
getter!(custom, |v| v.custom);
getter!(valid, Validity::valid);

host_fn!(fn validity(g, args) {
    unsafe {
        let this = args.this().0;
        if !is_cell(this) {
            return throw_type_error(g, "Read validity on a form control");
        }
        let c = CLASS.get();
        let slot = c.state as *mut c_void;
        let cached = named_slot_get(g, this, slot);
        if is_cell(cached) {
            return cached;
        }
        let obj = host_create(g, c.cls as JSClassRef, c.proto, State);
        named_slot_define(g, obj, c.node as *mut c_void, this);
        named_slot_define(g, this, slot, obj);
        obj
    }
});

host_fn!(fn will_validate(g, args) {
    let id = unsafe { node_id(g, args.this().0) }.unwrap_or(0);
    enc_bool(tree::read_tree(|t| evaluate(t, id).candidate))
});

host_fn!(fn message(g, args) {
    unsafe {
        let id = node_id(g, args.this().0).unwrap_or(0);
        js_string(g, &tree::read_tree(|t| evaluate(t, id).message(t, id)))
    }
});

host_fn!(fn set_custom(g, args) {
    unsafe {
        if args.argc() == 0 {
            return throw_type_error(
                g,
                "Pass a validation message, or an empty string to clear it",
            );
        }
        if let Some(id) = node_id(g, args.this().0) {
            let Some(value) = read_string(g, args.arg(0).0) else {
                return UNDEF;
            };
            let value = (!value.is_empty()).then_some(value);
            tree::with_tree(|t| write(t, id, ":custom-error", value));
        }
    }
    UNDEF
});

unsafe fn validate(g: *mut c_void, this: u64, report: bool, submitter: Option<u32>) -> bool {
    unsafe {
        let Some(id) = node_id(g, this) else {
            return true;
        };
        let invalid = tree::with_tree(|t| {
            if let Some(button) = submitter {
                if flag(t, id, "novalidate") || flag(t, button, "formnovalidate") {
                    return vec![];
                }
            }
            let ids = if tag(t, id) == "form" {
                controls(t, id).collect()
            } else {
                vec![id]
            };
            ids.into_iter()
                .filter(|&n| {
                    if submitter.is_some() && matches!(tag(t, n), "input" | "textarea" | "select") {
                        write(t, n, ":user-validity", Some(String::new()));
                    }
                    let v = evaluate(t, n);
                    v.candidate && !v.valid()
                })
                .collect::<Vec<_>>()
        });
        let mut target = None;
        for &n in &invalid {
            let el = node_by_id(g, n);
            if !is_cell(el) {
                continue;
            }
            let init = new_object(g, NULL);
            define(g, init, "cancelable", enc_bool(true), 0);
            let params = [js_string(g, "invalid"), init];
            let mut event = UNDEF;
            if glue::rjs_construct(
                g,
                get(g, global(g), "Event"),
                params.as_ptr(),
                2,
                &mut event,
            ) == 0
                && is_cell(event)
                && call(g, get(g, el, "dispatchEvent"), el, &[event]).is_ok_and(|v| to_bool(g, v))
                && target.is_none()
            {
                target = Some(n);
            }
        }
        if report && let Some(n) = target {
            let el = node_by_id(g, n);
            if is_cell(el) {
                let _ = call(g, get(g, el, "focus"), el, &[]);
                super::bubble::show(n);
            }
        }
        invalid.is_empty()
    }
}

host_fn!(fn check(g, args) {
    enc_bool(unsafe { validate(g, args.this().0, false, None) })
});
host_fn!(fn report(g, args) {
    enc_bool(unsafe { validate(g, args.this().0, true, None) })
});
host_fn!(fn submit(g, args) {
    enc_bool(unsafe {
        validate(
            g,
            args.arg(0).0,
            true,
            Some(node_id(g, args.arg(1).0).unwrap_or(0)),
        )
    })
});

fn bypass_attr(id: u32) -> Option<&'static str> {
    tree::read_tree(|t| match tag(t, id) {
        "form" => Some("novalidate"),
        "button" | "input" => Some("formnovalidate"),
        _ => None,
    })
}

host_fn!(fn bypass(g, args) {
    let Some(id) = (unsafe { node_id(g, args.this().0) }) else {
        return UNDEF;
    };
    let Some(name) = bypass_attr(id) else {
        return UNDEF;
    };
    enc_bool(tree::read_tree(|t| flag(t, id, name)))
});

host_fn!(fn set_bypass(g, args) {
    unsafe {
        let el = args.this().0;
        if let Some(name) = node_id(g, el).and_then(bypass_attr) {
            let _ = call(
                g,
                get(g, el, "toggleAttribute"),
                el,
                &[js_string(g, name), enc_bool(to_bool(g, args.arg(0).0))],
            );
        }
    }
    UNDEF
});

host_fn!(fn on_proto(g, args) {
    unsafe {
        let target = args.arg(0).0;
        method(g, target, "checkValidity", 0, check);
        method(g, target, "reportValidity", 0, report);
        if args.arg(1).as_bool().unwrap_or(false) {
            accessor(g, target, "noValidate", bypass, Some(set_bypass));
        } else {
            accessor(g, target, "formNoValidate", bypass, Some(set_bypass));
            method(g, target, "setCustomValidity", 1, set_custom);
            accessor(g, target, "willValidate", will_validate, None);
            accessor(g, target, "validity", validity, None);
            accessor(g, target, "validationMessage", message, None);
        }
    }
    UNDEF
});

pub(crate) unsafe fn pattern_changed(g: *mut c_void, id: u32) {
    let Some((pattern, value, multiple)) = tree::read_tree(|t| {
        if tag(t, id) != "input" {
            return None;
        }
        let pattern = t.prop(id, "pattern");
        if pattern.is_none() && !flag(t, id, ":pattern-mismatch") {
            return None;
        }
        Some((
            pattern.map(str::to_owned),
            current(t, id).to_owned(),
            flag(t, id, "multiple")
                && t.prop(id, "type")
                    .is_some_and(|s| s.eq_ignore_ascii_case("email")),
        ))
    }) else {
        return;
    };
    let failed = unsafe {
        let c = CLASS.get();
        pattern.is_some_and(|pattern| {
            if value.is_empty() {
                return false;
            }
            let compile = |s: &str| call(g, c.regexp, UNDEF, &[js_string(g, s), js_string(g, "v")]);
            if compile(&pattern).is_err() {
                return false;
            }
            let Ok(re) = compile(&format!("^(?:{pattern})$")) else {
                return false;
            };
            let matches =
                |s: &str| call(g, c.test, re, &[js_string(g, s)]).is_ok_and(|v| to_bool(g, v));
            if multiple {
                !emails(&value).all(matches)
            } else {
                !matches(&value)
            }
        })
    };
    tree::with_tree(|t| write(t, id, ":pattern-mismatch", failed.then(String::new)));
}

pub(crate) fn install(rt: &JsRuntime) {
    rt.register("__sk_validation_install", 2, on_proto as *const c_void);
    rt.register("__sk_validate_submission", 2, submit as *const c_void);
    unsafe {
        let g = rt.raw();
        let cls = make_host_class::<State>("ValidityState");
        let class = define_class(
            g,
            &ClassSpec {
                name: "ValidityState",
                arity: 0,
                construct: None,
                parent_proto: 0,
                getters: &[
                    ("valueMissing", missing),
                    ("typeMismatch", type_mismatch),
                    ("patternMismatch", pattern),
                    ("tooLong", too_long),
                    ("tooShort", too_short),
                    ("rangeUnderflow", underflow),
                    ("rangeOverflow", overflow),
                    ("stepMismatch", mismatch),
                    ("badInput", bad),
                    ("customError", custom),
                    ("valid", valid),
                ],
                methods: &[],
                accessors: &[],
            },
        );
        let regexp = get(g, global(g), "RegExp");
        let test = get(g, get(g, regexp, "prototype"), "test");
        for item in [class.proto, regexp, test] {
            redjs_protect(g, item);
        }
        CLASS.set(Class {
            cls: cls as usize,
            proto: class.proto,
            regexp,
            test,
            node: context_private_key(g, "validityOwner") as usize,
            state: context_private_key(g, "validityState") as usize,
        });
    }
}
