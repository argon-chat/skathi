mod table;

use super::native::Scope;
use crate::js::{Context, Value};
use redjs::{
    context::{self, ContextId},
    glue,
};
use sk_devtools_proto::reply::LogEntry;
use sk_tree::log::{record_line, Entry, Line as Record};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    time::Instant,
};

/// What `console` keeps between calls, until the app starts over.
#[derive(Default)]
struct Page {
    depth: u32,
    counts: HashMap<String, u32>,
    timers: HashMap<String, Instant>,
}

thread_local! {
    static PAGES: RefCell<HashMap<ContextId, Page>> = RefCell::new(HashMap::new());
    static ASSERTING: Cell<bool> = const { Cell::new(false) };
}

fn page<T>(js: &Scope, f: impl FnOnce(&mut Page) -> T) -> T {
    PAGES.with(|pages| {
        f(pages.borrow_mut().entry(js.c.id()).or_insert_with(|| {
            context::on_forget(|_, id| {
                let _ = PAGES.try_with(|pages| pages.borrow_mut().remove(&id));
            });
            Page::default()
        }))
    })
}

pub(super) fn reloaded(cause: &str) {
    PAGES.with(|pages| pages.borrow_mut().clear());
    sk_tree::log::record("reload", format!("App restarted ({cause})"));
}

pub(super) fn entry(e: &Entry) -> LogEntry {
    let line = &e.line;
    LogEntry {
        seq: e.seq,
        at: e.at_ms,
        time: e
            .time
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|t| t.as_millis() as f64),
        source: line.source.clone(),
        kind: line.kind.into(),
        text: line.text.clone(),
        styles: line
            .styles
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok()),
        objects: line.objects.clone(),
        stack: line.stack.clone(),
        table: line
            .table
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok()),
        group: line.group.map(Into::into),
        depth: line.depth,
    }
}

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

/// The JS stack of the `console` call this runs in.
fn stack(js: &Scope) -> Option<String> {
    let e = js.keep(js.c.error(0, ""));
    let text = js.field(e, "stack");
    let text = text.strip_prefix("Error").unwrap_or(&text).trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Adds what a logpoint printed, an array of values, as `console.log` would.
#[cfg(sk_debugger)]
pub(super) fn logged(context: &Context, values: Value, stack: Option<String>) {
    let js = Scope::new(context);
    let length = js.c.array_length(values).unwrap_or(0);
    let values: Vec<Value> = (0..length)
        .filter_map(|i| Some(js.keep(js.c.get_index(values, i).ok()?)))
        .collect();
    let replacer = replacer(&js);
    if let Some(line) = call(&js, "log", &values, replacer) {
        record_line(Record { stack, ..line });
    }
}

fn elapsed(started: Instant) -> String {
    let ms = started.elapsed().as_secs_f64() * 1000.;
    if ms >= 1000. {
        format!("{:.2} s", ms / 1000.)
    } else {
        format!("{ms:.2} ms")
    }
}

const METHODS: [&str; 18] = [
    "log",
    "info",
    "warn",
    "error",
    "debug",
    "dir",
    "trace",
    "table",
    "group",
    "groupCollapsed",
    "groupEnd",
    "count",
    "countReset",
    "time",
    "timeLog",
    "timeEnd",
    "assert",
    "clear",
];

/// What a call adds to the log; `None` for one that only changes state or has nothing to say.
fn call(js: &Scope, method: &'static str, args: &[Value], replacer: Value) -> Option<Record> {
    let depth = page(js, |p| p.depth);
    let line = |kind: &'static str, args: &[Value]| {
        let line = format(js, args, replacer);
        Record {
            source: super::sources::name(js.c.raw()),
            kind,
            styles: (!line.styles.is_empty()).then(|| super::proto::to_wire(&line.styles)),
            objects: Some(line.objects),
            text: line.text,
            depth: Some(depth),
            ..Record::default()
        }
    };
    let said = |kind: &'static str, text: String, rest: &[Value]| {
        let mut args = vec![js.str("%s"), js.str(&text)];
        args.extend(rest);
        line(kind, &args)
    };
    let first = args.first().copied().unwrap_or(Value::undefined());
    let label = || {
        if first.is_undefined() {
            "default".to_owned()
        } else {
            js.text(first)
        }
    };
    let rest = args.get(1..).unwrap_or_default();
    Some(match method {
        "warn" | "error" => Record {
            stack: stack(js),
            ..line(method, args)
        },
        "trace" => Record {
            stack: stack(js),
            ..if args.is_empty() {
                said("log", "console.trace".into(), &[])
            } else {
                line("log", args)
            }
        },
        "assert" => {
            // SAFETY: a live value of the active context.
            if unsafe { glue::rjs_to_boolean(js.c.raw(), first.0) } != 0 {
                return None;
            }
            let mut out = match rest.first() {
                None => said("error", "Assertion failed".into(), &[]),
                Some(&format) if js.c.kind(format) == 5 => {
                    let mut args = vec![js.str(&format!("Assertion failed: {}", js.text(format)))];
                    args.extend(&rest[1..]);
                    line("error", &args)
                }
                Some(_) => said("error", "Assertion failed:".into(), rest),
            };
            out.stack = stack(js);
            out
        }
        "table" => {
            let only = args.get(1).copied().unwrap_or(Value::undefined());
            match table::read(js, first, only) {
                Some(table) => Record {
                    text: table::written(&table),
                    table: Some(super::proto::to_wire(&table)),
                    ..line("log", &[])
                },
                None => line("log", &args[..args.len().min(1)]),
            }
        }
        "group" | "groupCollapsed" => {
            page(js, |p| p.depth += 1);
            Record {
                group: Some(if method == "group" {
                    "open"
                } else {
                    "collapsed"
                }),
                ..if args.is_empty() {
                    said("log", method.into(), &[])
                } else {
                    line("log", args)
                }
            }
        }
        "groupEnd" => {
            page(js, |p| p.depth = p.depth.saturating_sub(1));
            return None;
        }
        "count" => {
            let label = label();
            let n = page(js, |p| {
                let n = p.counts.entry(label.clone()).or_default();
                *n += 1;
                *n
            });
            said("log", format!("{label}: {n}"), &[])
        }
        "countReset" => {
            let label = label();
            if page(js, |p| p.counts.remove(&label)).is_some() {
                return None;
            }
            said("warn", format!("Count for '{label}' does not exist"), &[])
        }
        "time" => {
            let label = label();
            let fresh = page(js, |p| match p.timers.entry(label.clone()) {
                std::collections::hash_map::Entry::Occupied(_) => false,
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(Instant::now());
                    true
                }
            });
            if fresh {
                return None;
            }
            said("warn", format!("Timer '{label}' already exists"), &[])
        }
        "timeLog" | "timeEnd" => {
            let label = label();
            let started = page(js, |p| {
                if method == "timeEnd" {
                    p.timers.remove(&label)
                } else {
                    p.timers.get(&label).copied()
                }
            });
            match started {
                Some(at) => {
                    let rest = if method == "timeLog" { rest } else { &[] };
                    said("log", format!("{label}: {}", elapsed(at)), rest)
                }
                None => said("warn", format!("Timer '{label}' does not exist"), &[]),
            }
        }
        "clear" => {
            page(js, |p| p.depth = 0);
            Record {
                depth: Some(0),
                ..said("clear", "Console was cleared".into(), &[])
            }
        }
        "dir" => line("log", &args[..args.len().min(1)]),
        _ => line(method, args),
    })
}

pub(super) fn install(c: &Context) {
    let js = Scope::new(c);
    let console = js.get(c.global(), "console");
    if c.kind(console) < 8 {
        return;
    }
    let replace = replacer(&js);
    for method in METHODS {
        if js
            .wrap(console, method, 0, move |js, args| {
                if ASSERTING.get() {
                    return js.forward(args);
                }
                let values: Vec<_> = (0..args.argc()).map(|i| args.arg(i)).collect();
                if let Some(line) = call(js, method, &values, js.slot(args.callee(), "replacer")) {
                    // The engine would write the data out whole.
                    let table = line.table.is_some().then(|| js.str(&line.text));
                    record_line(line);
                    if let Some(text) = table {
                        return js.forward_with(args, &[text]);
                    }
                }
                // The engine's `assert` reports through `console.error`, which this wraps as well.
                ASSERTING.set(method == "assert");
                let result = js.forward(args);
                ASSERTING.set(false);
                result
            })
            .is_ok()
        {
            let f = js.get(console, method);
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

    #[test]
    fn calls_become_lines_with_groups_timers_and_stacks() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                let js = Scope::new(rt.ctx());
                let say = |method, code: &str| {
                    let list = js.keep(js.c.eval(code).unwrap());
                    let args: Vec<_> = (0..js.c.array_length(list).unwrap())
                        .map(|i| js.index(list, i))
                        .collect();
                    call(&js, method, &args, replacer(&js))
                };
                let text = |method, code: &str| say(method, code).unwrap().text;

                assert_eq!(text("count", "[]"), "default: 1");
                assert_eq!(text("count", "['a']"), "a: 1");
                assert_eq!(text("count", "['a']"), "a: 2");
                assert!(say("countReset", "['a']").is_none());
                assert_eq!(text("count", "['a']"), "a: 1");
                assert_eq!(say("countReset", "['b']").unwrap().kind, "warn");

                assert!(say("time", "['t']").is_none());
                assert!(text("timeLog", "['t', 5]").ends_with(" ms 5"));
                assert_eq!(say("timeEnd", "['t']").unwrap().kind, "log");
                assert_eq!(say("timeEnd", "['t']").unwrap().kind, "warn");

                let outer = say("group", "['outer']").unwrap();
                let inner = say("groupCollapsed", "['inner']").unwrap();
                assert_eq!((outer.group, outer.depth), (Some("open"), Some(0)));
                assert_eq!((inner.group, inner.depth), (Some("collapsed"), Some(1)));
                assert_eq!(say("log", "['x']").unwrap().depth, Some(2));
                assert!(say("groupEnd", "[]").is_none());
                assert_eq!(say("log", "['x']").unwrap().depth, Some(1));
                reloaded("test");
                assert_eq!(say("log", "['x']").unwrap().depth, Some(0));

                assert!(say("assert", "[1, 'x']").is_none());
                assert_eq!(text("assert", "[0, 'n %d', 4]"), "Assertion failed: n 4");
                assert_eq!(text("assert", "[0, {a:1}]"), r#"Assertion failed: {"a":1}"#);
            })
        });
    }

    #[test]
    fn a_trace_names_its_caller() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                let js = Scope::new(rt.ctx());
                let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
                let out = seen.clone();
                let f = js.callback("probe", 0, move |js, _| {
                    *out.lock().unwrap() = stack(js);
                    Ok(Value::undefined())
                });
                js.set(js.c.global(), "probe", f).unwrap();
                js.c.eval_named("function outer() {\n  probe();\n}\nouter();", "sk://t.js")
                    .unwrap();
                let text = seen.lock().unwrap().take().unwrap();
                let frame = text
                    .lines()
                    .filter_map(sk_devtools_proto::console::Frame::parse)
                    .find(|f| f.url.is_some())
                    .unwrap();
                assert_eq!(frame.function.as_deref(), Some("outer"));
                assert_eq!((frame.url.as_deref(), frame.line), (Some("sk://t.js"), 2));
            })
        });
    }
}
