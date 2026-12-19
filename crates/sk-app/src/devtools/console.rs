use super::native::Scope;
use crate::js::{Context, Value};
use redjs::glue;

fn error_head(js: &Scope, v: Value) -> Option<String> {
    if js.c.kind(v) < 8 {
        return None;
    }
    let mut info = glue::RjsBrandInfo::default();
    // SAFETY: v is an object in the active context.
    let brand = unsafe { glue::rjs_brand(js.c.raw(), v.0, &mut info) };
    if brand != glue::brand::ERROR && !js.instance(v, "DOMException") {
        return None;
    }
    let mut head = js.field(v, "name");
    if head.is_empty() {
        head.push_str("Error")
    }
    let msg = js.field(v, "message");
    if !msg.is_empty() {
        head.push_str(": ");
        head.push_str(&msg)
    }
    Some(head)
}

fn show(js: &Scope, v: Value, replacer: Value) -> String {
    if js.c.kind(v) == 5 {
        return js.text(v);
    }
    if let Some(head) = error_head(js, v) {
        let stack = js.field(v, "stack");
        return if stack.is_empty() {
            head
        } else if stack.starts_with(&head) {
            stack
        } else {
            format!("{head}\n{stack}")
        };
    }
    if let Ok(s) = js.builtin("JSON", "stringify", &[v, replacer])
        && js.c.kind(s) == 5
    {
        return js.text(s);
    }
    super::eval::stringify(js, v).unwrap_or_default()
}

#[derive(Default)]
struct Line {
    text: String,
    styles: Vec<serde_json::Value>,
    objects: Vec<usize>,
}
impl Line {
    fn append(&mut self, js: &Scope, v: Value, replacer: Value, expand: bool) {
        let s = show(js, v, replacer);
        if expand && js.c.kind(v) >= 8 && s.starts_with(['[', '{']) {
            self.objects.push(self.text.encode_utf16().count())
        }
        self.text.push_str(&s);
    }
}

fn format(js: &Scope, args: &[Value], replacer: Value) -> Line {
    let mut line = Line::default();
    let mut next = 0;
    if args.len() > 1 && js.c.kind(args[0]) == 5 {
        next = 1;
        let fmt = js.text(args[0]);
        let mut chars = fmt.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                line.text.push(c);
                continue;
            }
            let Some(&spec) = chars.peek() else {
                line.text.push('%');
                break;
            };
            if spec == '%' {
                line.text.push('%');
                chars.next();
                continue;
            }
            if next >= args.len() || !"sdifoOjc".contains(spec) {
                line.text.push('%');
                continue;
            }
            chars.next();
            let v = args[next];
            next += 1;
            match spec {
                'c' => line.styles.push(
                    serde_json::json!({"at":line.text.encode_utf16().count(),"css":js.text(v)}),
                ),
                'd' | 'i' | 'f' => {
                    let n = match (spec, js.c.kind(v)) {
                        (_, 6) | ('d' | 'i', 7) => {
                            super::eval::stringify(js, v).unwrap_or_default()
                        }
                        _ => {
                            let f = if spec == 'f' {
                                "parseFloat"
                            } else {
                                "parseInt"
                            };
                            js.call(js.c.global(), f, &[v, Value::int32(10)])
                                .map(|v| js.text(v))
                                .unwrap_or_default()
                        }
                    };
                    line.text.push_str(&n)
                }
                _ => line.append(js, v, replacer, spec != 's'),
            }
        }
    }
    for (i, &v) in args.iter().enumerate().skip(next) {
        if i != 0 {
            line.text.push(' ')
        }
        line.append(js, v, replacer, true)
    }
    line
}

fn replacer(js: &Scope) -> Value {
    js.callback("preview", 2, |js, args| {
        let v = args.arg(1);
        Ok(if js.c.kind(v) == 7 {
            js.str(&format!("{}n", js.text(v)))
        } else if let Some(head) = error_head(js, v) {
            js.str(&head)
        } else {
            v
        })
    })
}

pub(super) fn install(c: &Context) {
    let js = Scope::new(c);
    let console = js.get(c.global(), "console");
    if c.kind(console) < 8 {
        return;
    }
    let replace = replacer(&js);
    for kind in ["log", "info", "warn", "error", "debug"] {
        if js
            .wrap(console, kind, 0, move |js, args| {
                let values: Vec<_> = (0..args.argc()).map(|i| args.arg(i)).collect();
                let line = format(js, &values, js.slot(args.callee(), "replacer"));
                let styles = (!line.styles.is_empty()).then(|| super::proto::to_wire(&line.styles));
                sk_tree::log::record_from(
                    &super::sources::name(js.c.raw()),
                    kind,
                    line.text,
                    styles,
                    Some(line.objects),
                );
                js.forward(args)
            })
            .is_ok()
        {
            let f = js.get(console, kind);
            if c.kind(f) == 9 {
                js.attach(f, "replacer", replace)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn styled_objects_use_utf16_offsets() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                let js = Scope::new(rt.ctx());
                let obj = js.keep(js.c.eval("({ n: 2n, cause: new Error('test') })").unwrap());
                let line = format(
                    &js,
                    &[
                        js.str("😀%c%% %o %i"),
                        js.str("color:red"),
                        obj,
                        js.str("12px"),
                    ],
                    replacer(&js),
                );
                assert_eq!(line.text, r#"😀% {"n":"2n","cause":"Error: test"} 12"#);
                assert_eq!(line.objects, [4]);
                assert_eq!(line.styles[0]["at"], 2);
            })
        });
    }
}
