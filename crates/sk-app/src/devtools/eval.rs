use super::native::Scope;
use crate::js::{Context, Error, Value};
use std::sync::{Arc, Mutex};

fn node(js: &Scope, id: f64) -> crate::js::Result<Value> {
    js.call(
        js.c.global(),
        "__sk_devtools_node",
        &[Value::number(id as u32 as f64)],
    )
}

pub(super) fn evaluate(
    context: &Context,
    source: &str,
    selected: Option<f64>,
) -> Result<String, String> {
    with_selected(context, selected, |context| run(context, source))
}

fn run(context: &Context, source: &str) -> crate::js::Result<Value> {
    context.eval_named(source, "sk://devtools-eval.js")
}

/// Answers `call` with what `source` makes. With `settle` that waits until it settles, and is an
/// error if it is collected first.
pub(super) fn answer(
    context: &Context,
    source: &str,
    selected: Option<f64>,
    settle: bool,
    call: super::Evaluation,
) {
    if !settle {
        return call.finish(evaluate(context, source, selected));
    }
    let call = Arc::new(Mutex::new(Some(call)));
    let mut waits = false;
    let result = with_selected(context, selected, |context| {
        let js = Scope::new(context);
        let on = |rejected: bool| {
            let call = call.clone();
            js.callback("settled", 1, move |js, args| {
                let value = args.arg(0).0;
                if let Some(call) = call.lock().unwrap().take() {
                    call.settled(js.c, if rejected { Err(value) } else { Ok(value) });
                }
                Ok(Value::undefined())
            })
        };
        let (fulfilled, rejected) = (on(false), on(true));
        let made = js.keep(run(context, source)?);
        // SAFETY: the values are of this context and rooted by `js`.
        unsafe {
            redjs::glue::rjs_promise_chain(context.raw(), made.0, fulfilled.0, rejected.0);
        }
        waits = true;
        Ok(Value::undefined())
    });
    if !waits && let Some(call) = call.lock().unwrap().take() {
        call.finish(result);
    }
    context.drain_microtasks();
}

/// The answer to an `eval` that `run` does with `$0` set to the `selected` node.
pub(super) fn with_selected(
    context: &Context,
    selected: Option<f64>,
    run: impl FnOnce(&Context) -> crate::js::Result<Value>,
) -> Result<String, String> {
    let js = Scope::new(context);
    let global = context.global();
    let binding = if let Some(id) = selected {
        let key = js.str("$0");
        let old = js
            .builtin("Object", "getOwnPropertyDescriptor", &[global, key])
            .map_err(|e| js.error(e))?;
        let value = node(&js, id).map_err(|e| js.error(e))?;
        context
            .define(global, &context.atom("$0"), value, 1 | 2)
            .map_err(|e| js.error(e))?;
        Some((old, key))
    } else {
        None
    };
    let result = run(context);
    if let Some((old, key)) = binding {
        match &result {
            Ok(v) | Err(Error::Exception(v)) => {
                js.keep(*v);
            }
            _ => {}
        }
        if old.is_undefined() {
            js.builtin("Reflect", "deleteProperty", &[global, key])
        } else {
            js.builtin("Object", "defineProperty", &[global, key, old])
        }
        .map_err(|e| js.error(e))?;
    }
    match result {
        Ok(v) => format_value(context, v, false),
        Err(Error::Exception(v)) => format_value(context, v, true),
        Err(e) => Err(js.error(e)),
    }
}

pub(super) fn stringify(js: &Scope, v: Value) -> crate::js::Result<String> {
    if js.c.kind(v) == 6 {
        let string = js.read(js.c.global(), "String")?;
        return js
            .c
            .to_rust_string(js.keep(js.c.call(string, Value::undefined(), &[v])?));
    }
    js.c.to_rust_string(v)
}

fn describe(js: &Scope, thrown: Value) -> crate::js::Result<String> {
    let name = js.field(thrown, "name");
    if name.is_empty() {
        stringify(js, thrown)
    } else {
        Ok(format!("{name}: {}", js.field(thrown, "message")))
    }
}

/// What script threw, on one line.
#[cfg(sk_debugger)]
pub(super) fn thrown(context: &Context, value: Value) -> String {
    let js = Scope::new(context);
    describe(&js, js.keep(value)).unwrap_or_else(|e| js.error(e))
}

pub(super) fn format_value(
    context: &Context,
    value: Value,
    thrown: bool,
) -> Result<String, String> {
    let js = Scope::new(context);
    let value = js.keep(value);
    let exception = |v: Value| -> Result<String, String> {
        let v = js.keep(v);
        Ok(super::proto::to_wire(&super::wire::Eval::Exception {
            exception: describe(&js, v).map_err(|e| js.error(e))?,
            stack: js.field(v, "stack"),
        }))
    };
    if thrown {
        return exception(value);
    }
    let kind = match context.kind(value) {
        0 => "undefined",
        2 => "boolean",
        3 | 4 => "number",
        5 => "string",
        6 => "symbol",
        7 => "bigint",
        9 => "function",
        _ => "object",
    };
    let json = match js.builtin("JSON", "stringify", &[value]) {
        Ok(s) if context.kind(s) == 5 => context.read_string(s).map_err(|e| js.error(e))?,
        _ if value.is_undefined() => "null".into(),
        _ => match stringify(&js, value) {
            Ok(s) => crate::json::quote(&s),
            Err(Error::Exception(v)) => return exception(v),
            Err(e) => return Err(js.error(e)),
        },
    };
    Ok(format!(r#"{{"value":{json},"type":"{kind}"}}"#))
}

fn properties(
    js: &Scope,
    receiver: Option<&str>,
    prefix: &str,
    selected: Option<f64>,
) -> crate::js::Result<Vec<String>> {
    let mut value = js.c.global();
    if let Some(path) = receiver {
        for (i, key) in path.split('.').enumerate() {
            let key = key.trim_end_matches('?');
            if key.is_empty()
                || !key
                    .chars()
                    .all(|c| c == '$' || c == '_' || c.is_alphanumeric())
            {
                return Ok(vec![]);
            }
            if i == 0
                && key == "$0"
                && let Some(id) = selected
            {
                value = node(js, id)?;
                continue;
            }
            if i == 0 && matches!(key, "globalThis" | "this") {
                continue;
            }
            let name = js.str(key);
            let mut found = None;
            // A proxy can return itself from getPrototypeOf.
            for _ in 0..128 {
                if value.is_null() || value.is_undefined() {
                    break;
                }
                let desc = js.builtin("Object", "getOwnPropertyDescriptor", &[value, name])?;
                if !desc.is_undefined() {
                    if js
                        .builtin("Object", "hasOwn", &[desc, js.str("value")])?
                        .as_bool()
                        == Some(true)
                    {
                        found = Some(js.read(desc, "value")?);
                    }
                    break;
                }
                value = js.builtin("Object", "getPrototypeOf", &[value])?;
            }
            let Some(v) = found else { return Ok(vec![]) };
            value = v;
        }
    }
    let mut names = Vec::new();
    if receiver.is_none() && selected.is_some() && "$0".starts_with(prefix) {
        names.push("$0".into())
    }
    for _ in 0..128 {
        if value.is_null() || value.is_undefined() {
            break;
        }
        let list = js.builtin("Object", "getOwnPropertyNames", &[value])?;
        for i in 0..js.c.array_length(list)? {
            let key = js.c.read_string(js.c.get_index(list, i)?)?;
            if key.starts_with(prefix) {
                names.push(key)
            }
        }
        let proto = js.builtin("Object", "getPrototypeOf", &[value])?;
        if proto == value {
            break;
        }
        value = proto;
    }
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names.dedup();
    Ok(names)
}

pub(super) fn complete(args: super::request::Complete) -> Result<super::wire::Completion, String> {
    let text = args.text.ok_or("complete needs text")?;
    let cursor = args
        .cursor
        .filter(|n| *n >= 0. && n.fract() == 0.)
        .ok_or("complete needs a cursor offset")? as usize;
    let units: Vec<_> = text.encode_utf16().collect();
    let src = String::from_utf16(
        units
            .get(..cursor)
            .ok_or("cursor is past the end of text")?,
    )
    .map_err(|_| "cursor splits a UTF-16 pair")?;
    let identifier = |c: char| c == '$' || c == '_' || c.is_alphanumeric();
    let before = src.trim_end_matches(identifier);
    let prefix = &src[before.len()..];
    let receiver = before
        .trim_end()
        .strip_suffix('.')
        .map(|s| s.trim_end_matches('?').trim());
    sk_runtime::JsRuntime::with(|rt| {
        let js = Scope::new(rt.ctx());
        Ok(super::wire::Completion {
            items: properties(&js, receiver, prefix, args.node).map_err(|e| js.error(e))?,
            from: before.encode_utf16().count(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use redjs::ffi;
    use sk_runtime::JsRuntime;

    struct RestoreEval<'a>(&'a Context, Value);
    impl Drop for RestoreEval<'_> {
        fn drop(&mut self) {
            let _ = self.0.global_set("eval", self.1);
        }
    }
    fn run(context: &Context, source: &str) -> serde_json::Value {
        serde_json::from_str(
            &evaluate(context, source, None).expect("host evaluation/serialization failed"),
        )
        .expect("invalid protocol JSON")
    }

    #[test]
    fn completion_lists_inherited_names_without_invoking_accessors() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                rt.ctx().eval("globalThis.__dtRead = 0; globalThis.__dtObj = Object.create({get probe(){ ++__dtRead; return 'x' }});").unwrap();
            });
            let items = |text: &str| {
                complete(super::super::request::Complete {
                    text: Some(text.into()),
                    cursor: Some(text.encode_utf16().count() as f64),
                    node: None,
                })
                .unwrap()
                .items
            };
            assert_eq!(items("__dtObj.pro"), ["probe", "propertyIsEnumerable"]);
            assert!(items("__dtObj.probe.").is_empty());
            assert!(items("Object.create(null).").is_empty());
            assert!(items("(++__dtRead).").is_empty());
            assert!(items("__dtObj?.probe.").is_empty());
            assert!(items("Math.sq").contains(&"sqrt".into()));
            assert!(items("Mat").contains(&"Math".into()));
            JsRuntime::with(|rt| {
                assert_eq!(run(rt.ctx(), "__dtRead")["value"], 0);
                rt.ctx()
                    .eval("delete globalThis.__dtRead;delete globalThis.__dtObj")
                    .unwrap();
            });
        });
    }

    #[test]
    fn selected_node_restores_the_original_descriptor_even_on_throw() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                let c = rt.ctx();
                c.eval("globalThis.__sk_devtools_node = id => ({id}); Object.defineProperty(globalThis,'$0',{configurable:true,get(){return 'old'}})").unwrap();
                let result = evaluate(c, "throw new Error(String($0.id))", Some(13.)).unwrap();
                assert!(result.contains("Error: 13"));
                assert_eq!(run(c, "$0")["value"], "old");
                c.eval("delete globalThis.$0; delete globalThis.__sk_devtools_node")
                    .unwrap();
            })
        });
    }

    #[test]
    fn completion_values_preserve_the_eval_wire_shape() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|runtime| {
                let context = runtime.ctx();
                assert_eq!(
                    run(context, "20 + 22"),
                    serde_json::json!({"value":42,"type":"number"})
                );
                assert_eq!(
                    run(context, "undefined"),
                    serde_json::json!({"value":null,"type":"undefined"})
                );
                assert_eq!(
                    run(context, "null"),
                    serde_json::json!({"value":null,"type":"object"})
                );
                assert_eq!(
                    run(context, "123n"),
                    serde_json::json!({"value":"123","type":"bigint"})
                );
                assert_eq!(
                    run(
                        context,
                        "(() => { const cycle = {}; cycle.self = cycle; return cycle; })()"
                    ),
                    serde_json::json!({"value":"[object Object]","type":"object"})
                );
                assert_eq!(
                    run(
                        context,
                        "var __sk_eval_statement_probe = 41; ++__sk_eval_statement_probe"
                    ),
                    serde_json::json!({"value":42,"type":"number"})
                );
            })
        });
    }

    #[test]
    fn thrown_values_and_syntax_errors_keep_exception_and_stack_fields() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|runtime| {
                let context = runtime.ctx();
                let error = run(context, "throw new TypeError('probe')");
                assert_eq!(error["exception"], "TypeError: probe");
                assert!(error["stack"].as_str().is_some());
                let syntax = run(context, "const = invalid");
                assert!(syntax["exception"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("SyntaxError:")));
                assert_eq!(
                    run(context, "throw null"),
                    serde_json::json!({"exception":"null","stack":""})
                );
            })
        });
    }

    #[test]
    fn formatting_keeps_values_rooted_through_gc() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|runtime| {
                let context = runtime.ctx();
                let collect = context
                    .function("__sk_eval_collect", 0, |global, _frame| {
                        // SAFETY: this fixture runs on the owning VM thread.
                        unsafe {
                            ffi::redjs_gc(global, 0);
                        }
                        Value::undefined().0
                    })
                    .expect("cannot create collection fixture");
                context
                    .global_set("__sk_eval_collect", collect)
                    .expect("cannot publish collection fixture");
                let value = run(context, "__sk_eval_collect(); ({ toJSON() { __sk_eval_collect(); return { answer: 42 }; } })");
                context
                    .global_set("__sk_eval_collect", Value::undefined())
                    .expect("cannot clear collection fixture");
                assert_eq!(
                    value,
                    serde_json::json!({"value":{"answer":42},"type":"object"})
                );
                let failed_fallback = run(context, "({ toJSON() { throw new Error('stringify'); }, toString() { throw new TypeError('fallback'); } })");
                assert_eq!(failed_fallback["exception"], "TypeError: fallback");
            })
        });
    }
    #[test]
    fn host_evaluation_does_not_depend_on_the_js_indirect_eval_function() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|runtime| {
                let context = runtime.ctx();
                let original = context.global_get("eval").expect("eval missing");
                let js = Scope::new(context);
                let _restore = RestoreEval(context, js.keep(original));
                context.eval_named("globalThis.eval = function () { throw new EvalError('disabled eval probe'); };", "eval-test-setup").expect("cannot replace JIT eval");
                let actual = run(context, "({ answer: 42 })");

                assert_eq!(
                    actual,
                    serde_json::json!({"value":{"answer":42},"type":"object"})
                );
            })
        });
    }
}
