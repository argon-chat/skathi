use super::*;
use pool::{Batch, Failure, Op, Statement, Strand};
use redjs::{
    capi,
    ffi::{redjs_protect, redjs_unprotect},
};
use std::sync::Arc;

const ARRAY: u32 = 10;
struct Client {
    strand: Arc<Strand>,
    next: Cell<u64>,
    safe: bool,
}
impl Client {
    fn id(&self) -> u64 {
        let id = self.next.get() + 1;
        self.next.set(id);
        id
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.strand.close(None, None)
    }
}
#[derive(Clone)]
struct Template {
    client: Rc<Client>,
    frame: u64,
}
struct Query {
    template: Template,
    id: u64,
    statement: Option<Statement>,
    arrays: bool,
    cancelled: bool,
    cursor: bool,
}
struct Cursor {
    template: Template,
    id: u64,
    size: usize,
    arrays: bool,
    first: Option<Statement>,
    done: bool,
}
impl Drop for Cursor {
    fn drop(&mut self) {
        if !self.done && self.first.is_none() {
            self.template
                .client
                .strand
                .submit(self.id, self.template.frame, Op::Release, |_| {})
        }
    }
}
enum Fragment {
    Name(String),
    List(Vec<Value>),
    Rows(Vec<String>, Vec<Value>),
}
host_state!(template_data, new_template, Template, TEMPLATE, "SQL");
host_state!(query_data, new_query, Query, QUERY, "Query");
host_state!(cursor_data, new_cursor, Cursor, CURSOR, "SQLCursor");
static FRAGMENT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

pub(super) fn install(g: G, module: u64) {
    // SAFETY: all prototypes and intrinsics are installed in the locked, unpublished context.
    unsafe {
        let global = host::global(g);
        let function = get(g, get(g, global, "Function"), "prototype");
        let promise = get(g, get(g, global, "Promise"), "prototype");
        let sql = class(
            g,
            &ClassSpec {
                name: "SQL",
                arity: 0,
                construct: Some(open),
                parent_proto: function,
                methods: &[("unsafe", 1, raw), ("begin", 1, begin), ("close", 0, close)],
                getters: &[],
                accessors: &[],
            },
        );
        symbol_method(g, sql.proto, "asyncDispose", "asyncDispose", close);
        define(g, module, "SQL", sql.ctor, 0);
        class(
            g,
            &ClassSpec {
                name: "TransactionSQL",
                arity: 0,
                construct: None,
                parent_proto: function,
                methods: &[("unsafe", 1, raw), ("savepoint", 1, savepoint)],
                getters: &[],
                accessors: &[],
            },
        );
        let query = class(
            g,
            &ClassSpec {
                name: "Query",
                arity: 0,
                construct: None,
                parent_proto: promise,
                methods: &[
                    ("then", 2, then),
                    ("values", 0, values),
                    ("execute", 0, execute),
                    ("cancel", 0, cancel),
                    ("cursor", 1, cursor),
                ],
                getters: &[],
                accessors: &[],
            },
        );
        slot_set(g, query.proto, "promiseThen", get(g, promise, "then"));
        class(
            g,
            &ClassSpec {
                name: "Fragment",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[],
                getters: &[],
                accessors: &[],
            },
        );
        let cursor = class(
            g,
            &ClassSpec {
                name: "SQLCursor",
                arity: 0,
                construct: None,
                parent_proto: glue::rjs_async_iterator_prototype(g),
                methods: &[("next", 0, next), ("return", 0, release)],
                getters: &[],
                accessors: &[],
            },
        );
        symbol_method(g, cursor.proto, "asyncIterator", "asyncIterator", iterator);
    }
}
fn callable(g: G, t: Template) -> u64 {
    // SAFETY: both objects are fresh in the calling context and the function roots its state.
    unsafe {
        let name = if t.frame == 0 {
            "SQL"
        } else {
            "TransactionSQL"
        };
        let f = make_fn(g, "sql", 1, tag);
        capi::JSObjectSetPrototype(g, f as _, prototype(g, name) as _);
        slot_set(g, f, "sqlTemplate", new_template(g, t));
        f
    }
}
fn template(g: G, f: u64) -> Js<Template> {
    // SAFETY: clone the checked state before any option or binding getter can reenter.
    unsafe {
        if !is_cell(f) {
            return type_error(g, "Use a SQL instance");
        }
        Ok(template_data(g, slot_get(g, f, "sqlTemplate"))?.clone())
    }
}
std_fn!(fn open(g, args) {
    let name = if args.arg(0).0 == UNDEF {
        String::new()
    } else {
        string(g, args.arg(0).0, "filename")?
    };
    let config = database::config(g, &name, args.arg(1).0, 5000)?;
    let path = js_string(
        g,
        if config.path == ":memory:" {
            ""
        } else {
            &config.path
        },
    );
    let client = Rc::new(Client {
        safe: config.safe,
        strand: Strand::new(g, config),
        next: Cell::new(0),
    });
    let f = callable(g, Template { client, frame: 0 });
    define(g, f, "filename", path, 1);
    Ok(f)
});

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}
fn placeholders(n: usize) -> String {
    format!(
        "({})",
        std::iter::repeat_n("?", n).collect::<Vec<_>>().join(", ")
    )
}
impl Fragment {
    fn append(&self, g: G, s: &mut Statement) -> Js<()> {
        match self {
            Self::Name(name) => s.text.push_str(&quoted(name)),
            Self::List(list) => {
                s.text.push_str(&placeholders(list.len()));
                s.bindings.extend_from_slice(list)
            }
            Self::Rows(columns, values) => {
                let names = columns.iter().map(|name| quoted(name));
                if pool::command(&s.text) == "UPDATE" {
                    if columns.len() != values.len() {
                        // SAFETY: the template call is on the JS thread.
                        return unsafe { type_error(g, "Use a single row for UPDATE") };
                    }
                    if !s
                        .text
                        .split_whitespace()
                        .next_back()
                        .is_some_and(|s| s.eq_ignore_ascii_case("set"))
                    {
                        s.text.push_str("SET ");
                    }
                    s.text.push_str(
                        &names
                            .map(|name| format!("{name} = ?"))
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                } else {
                    s.text.push('(');
                    s.text.push_str(&names.collect::<Vec<_>>().join(", "));
                    s.text.push_str(") VALUES ");
                    let group = placeholders(columns.len());
                    s.text.push_str(
                        &std::iter::repeat_n(group, values.len() / columns.len())
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
                s.bindings.extend_from_slice(values)
            }
        }
        Ok(())
    }
}
fn item(g: G, array: u64, i: u32) -> Js<u64> {
    // SAFETY: the input array is held by the native call.
    unsafe { try_option(g, array, &i.to_string()) }
}
fn fragment(g: G, args: &HostArgs) -> Js<Fragment> {
    let value = args.arg(0).0;
    // SAFETY: getters run on the owner thread. Only copied strings and values escape.
    unsafe {
        if kind(g, value) == KIND_STRING {
            return Ok(Fragment::Name(string(g, value, "identifier")?));
        }
        let array = kind(g, value) == ARRAY;
        let n = if array { array_len(g, value) } else { 1 };
        if array && n == 0 {
            return Ok(Fragment::List(Vec::new()));
        }
        let first = if array { item(g, value, 0)? } else { value };
        if array && glue::rjs_plain_object(g, first) == 0 {
            let mut list = vec![bind::value(g, first)?];
            for i in 1..n {
                list.push(bind::value(g, item(g, value, i)?)?)
            }
            return Ok(Fragment::List(list));
        }
        if glue::rjs_plain_object(g, first) == 0 {
            return type_error(g, "Use an identifier, list or row for a SQLite fragment");
        }
        let mut columns = Vec::new();
        if args.argc() > 1 {
            for i in 1..args.argc() {
                columns.push(string(g, args.arg(i).0, "column")?)
            }
        } else {
            let mut keys = UNDEF;
            if glue::rjs_enumerable_keys(g, first, &mut keys) != glue::OK {
                return Err(error::throw(g, keys));
            }
            for i in 0..array_len(g, keys) {
                columns.push(string(g, get_i(g, keys, i), "column")?)
            }
        }
        if columns.is_empty() {
            return type_error(g, "Supply at least one column");
        }
        let mut values = Vec::new();
        for i in 0..n {
            let row = if i == 0 { first } else { item(g, value, i)? };
            if glue::rjs_plain_object(g, row) == 0 {
                return type_error(g, "Use plain objects for SQLite rows");
            }
            for key in &columns {
                values.push(bind::value(g, try_option(g, row, key)?)?)
            }
        }
        Ok(Fragment::Rows(columns, values))
    }
}
std_fn!(fn tag(g, args) {
    let t = template(g, args.callee().0)?;
    let strings = args.arg(0).0;
    let class = host_class::<Fragment>(&FRAGMENT, "Fragment");
    if kind(g, strings) != ARRAY || kind(g, try_option(g, strings, "raw")?) != ARRAY {
        return Ok(host_create(
            g,
            class,
            prototype(g, "Fragment"),
            fragment(g, &args)?,
        ));
    }
    if array_len(g, strings) != args.argc() {
        return type_error(g, "Supply one value for each SQLite placeholder");
    }
    let mut s = Statement {
        text: string(g, item(g, strings, 0)?, "SQL")?,
        script:false,
        bindings: Vec::new(),
    };
    for i in 1..args.argc() {
        let value = args.arg(i).0;
        if let Some(part) = host_data::<Fragment>(g, class, value) {
            part.append(g, &mut s)?
        } else {
            s.text.push('?');
            s.bindings.push(bind::value(g, value)?);
        }
        s.text.push_str(&string(g, item(g, strings, i)?, "SQL")?)
    }
    Ok(query(g, t, s))
});
std_fn!(fn raw(g, args) {
    let t = template(g, args.this().0)?;
    let text = string(g, args.arg(0).0, "SQL")?;
    let list = args.arg(1).0;
    let mut bindings = Vec::new();
    if list != UNDEF {
        if kind(g, list) != ARRAY {
            return type_error(g, "Supply an array of positional bindings");
        }
        for i in 0..array_len(g, list) {
            bindings.push(bind::value(g, item(g, list, i)?)?)
        }
    }
    Ok(query(g, t, Statement { text, script:bindings.is_empty(), bindings }))
});
fn query(g: G, template: Template, s: Statement) -> u64 {
    // SAFETY: only this native promise can be settled through its private state.
    unsafe {
        let promise = glue::rjs_promise_pending(g);
        capi::JSObjectSetPrototype(g, promise as _, prototype(g, "Query") as _);
        let data = new_query(
            g,
            Query {
                id: template.client.id(),
                template,
                statement: Some(s),
                arrays: false,
                cancelled: false,
                cursor: false,
            },
        );
        slot_set(g, data, "sqlPromise", promise);
        slot_set(g, promise, "sqlQuery", data);
        promise
    }
}
fn checked(g: G, p: u64) -> Js<u64> {
    // SAFETY: reject inherited slots before using a receiver as a native promise.
    unsafe {
        if is_cell(p) {
            let data = slot_get(g, p, "sqlQuery");
            if is_cell(data) && slot_get(g, data, "sqlPromise") == p {
                return Ok(data);
            }
        }
        type_error(g, "Use a SQLite Query")
    }
}
fn reason(g: G, failure: Failure) -> u64 {
    match failure {
        Failure::Open(e) => error::value(g, e, true),
        Failure::Sql(e) => error::value(g, e, false),
        // SAFETY: errors are created only in owner completions.
        Failure::Invalid(msg) => unsafe { error_value(g, 1, msg) },
    }
}
fn result(g: G, b: Batch, safe: bool, arrays: bool) -> Js<u64> {
    let out = rows::batch(g, b.names, b.values, safe, arrays)?;
    // SAFETY: this is a fresh array on the owner thread.
    unsafe {
        define(g, out, "count", enc_f64(array_len(g, out) as f64), 3);
        define(g, out, "command", js_string(g, &b.command), 3);
        define(g, out, "affectedRows", enc_f64(b.affected as f64), 3);
        let id = match b.rowid {
            Some(n) => bind::integer(g, n, safe, true)?,
            None => NULL,
        };
        define(g, out, "lastInsertRowid", id, 3);
        Ok(out)
    }
}
fn settle(g: G, p: u64, out: Result<u64, u64>) {
    // SAFETY: p was created by rjs_promise_pending and protected for this one completion.
    unsafe {
        glue::rjs_promise_settle(g, p, out.unwrap_or_else(|e| e), out.is_err());
        redjs_unprotect(g, p);
    }
}
fn start(g: G, p: u64) -> Js<u64> {
    // SAFETY: checked verifies the promise identity. Its state is taken before calling JS.
    unsafe {
        let q = query_data(g, checked(g, p)?)?;
        if q.cursor {
            return type_error(g, "This query is already a cursor");
        }
        let Some(s) = q.statement.take() else {
            return Ok(p);
        };
        let safe = q.template.client.safe;
        let arrays = q.arrays;
        let context = g as usize;
        redjs_protect(g, p);
        if q.cancelled {
            settle(
                g,
                p,
                Err(error::value(
                    g,
                    sql::Error::new(9, "SQLite query interrupted"),
                    false,
                )),
            );
        } else {
            q.template
                .client
                .strand
                .submit(q.id, q.template.frame, Op::Run(s, None), move |out| {
                    let g = context as G;
                    let value = out.map_err(|e| reason(g, e)).and_then(|b| {
                        result(g, b, safe, arrays).map_err(|_| tasks::pending_exception(g))
                    });
                    settle(g, p, value)
                });
        }
        Ok(p)
    }
}
std_fn!(fn then(g, args) {
    let p = start(g, args.this().0)?;
    let f = slot_get(g, prototype(g, "Query"), "promiseThen");
    call(g, f, p, &[args.arg(0).0, args.arg(1).0]).map_err(|e| error::throw(g, e))
});
std_fn!(fn execute(g, args) {
    start(g, args.this().0)
});
std_fn!(fn values(g, args) {
    let p = args.this().0;
    let q = query_data(g, checked(g, p)?)?;
    if q.statement.is_none() {
        return type_error(g, "Call values before starting the query");
    }
    q.arrays = true;
    Ok(p)
});
std_fn!(fn cancel(g, args) {
    let q = query_data(g, checked(g, args.this().0)?)?;
    q.cancelled = true;
    q.template.client.strand.cancel(q.id);
    Ok(UNDEF)
});

std_fn!(fn cursor(g, args) {
    let size = count(g, args.arg(0).0, "cursor size")?;
    if size == 0 {
        return range_error(g, "Choose a positive cursor size");
    }
    let q = query_data(g, checked(g, args.this().0)?)?;
    let Some(s) = q.statement.take() else {
        return type_error(g, "Create a cursor before starting the query");
    };
    q.cursor = true;
    let c = Cursor {
        template: q.template.clone(),
        id: q.id,
        size,
        arrays: q.arrays,
        first: Some(s),
        done: false,
    };
    let obj = new_cursor(g, c);
    slot_set(g, obj, "sourceQuery", args.this().0);
    Ok(obj)
});
std_fn!(fn iterator(_g, args) {
    Ok(args.this().0)
});
fn iteration(g: G, value: u64) -> u64 {
    // SAFETY: the owner thread creates a fresh iterator result.
    unsafe {
        let obj = new_object(g, UNDEF);
        define(g, obj, "done", enc_bool(value == UNDEF), 0);
        define(g, obj, "value", value, 0);
        obj
    }
}
std_fn!(fn next(g, args) {
    let obj = args.this().0;
    let cancelled = query_data(g, checked(g, slot_get(g, obj, "sourceQuery"))?)?.cancelled;
    let c = cursor_data(g, obj)?;
    if c.done {
        return Ok(host::resolved(g, iteration(g, UNDEF)));
    }
    if cancelled {
        c.done = true;
        return Ok(host::rejected_with(
            g,
            error::value(g, sql::Error::new(9, "SQLite query interrupted"), false),
        ));
    }
    let op = match c.first.take() {
        Some(s) => Op::Run(s, Some(c.size)),
        None => Op::Next(c.size),
    };
    let safe = c.template.client.safe;
    let arrays = c.arrays;
    let id = c.id;
    let frame = c.template.frame;
    let strand = c.template.client.strand.clone();
    let (p, settler) = host::deferred(g);
    slot_set(g, p, "cursor", obj);
    let context = g as usize;
    let weak = Arc::downgrade(&strand);
    strand.submit(id, frame, op, move |out| {
        let g = context as G;
        let mut more = false;
        let value = out.map_err(|e| reason(g, e)).and_then(|b| {
            more = b.more;
            if b.values.is_empty() {
                return Ok(UNDEF);
            }
            rows::batch(g, b.names, b.values, safe, arrays).map_err(|_| tasks::pending_exception(g))
        });
        if value.is_err()
            && more
            && let Some(s) = weak.upgrade()
        {
            s.submit(id, frame, Op::Release, |_| {})
        }
        if (!more || value.is_err())
            && let Ok(c) = cursor_data(g, obj)
        {
            c.done = true
        }
        slot_set(g, p, "cursor", UNDEF);
        settler.settle(g, value.map(|v| iteration(g, v)))
    });
    Ok(p)
});
std_fn!(fn release(g, args) {
    let c = cursor_data(g, args.this().0)?;
    let skip = c.done || c.first.is_some();
    c.done = true;
    if skip {
        return Ok(host::resolved(g, iteration(g, UNDEF)));
    }
    let id = c.id;
    let frame = c.template.frame;
    let strand = c.template.client.strand.clone();
    let (p, settler) = host::deferred(g);
    let context = g as usize;
    strand.submit(id, frame, Op::Release, move |_| {
        let g = context as G;
        settler.resolve(g, iteration(g, UNDEF))
    });
    Ok(p)
});

std_fn!(fn close(g, args) {
    Ok(tasks::promised(g, || Ok(shutdown(g, &args)?)))
});
fn shutdown(g: G, args: &HostArgs) -> Js<u64> {
    let t = template(g, args.this().0)?;
    // SAFETY: resolve only in the completion queued to the promise's context.
    unsafe {
        if t.frame != 0 {
            return type_error(g, "Close the outer SQL connection");
        }
        let v = try_option(g, args.arg(0).0, "timeout")?;
        let delay = if v == UNDEF {
            if t.client.strand.in_callback() {
                return type_error(
                    g,
                    "Return from the transaction callback before closing SQL, or pass a timeout",
                );
            }
            None
        } else {
            let Ok(d) = Duration::try_from_secs_f64(number(g, v)?) else {
                return range_error(g, "Use a finite non-negative timeout in seconds");
            };
            Some(d)
        };
        let (p, settler) = host::deferred(g);
        let context = g as usize;
        t.client.strand.close(
            delay,
            Some(Box::new(move || settler.resolve(context as G, UNDEF))),
        );
        Ok(p)
    }
}
std_fn!(fn begin(g, args) {
    Ok(tasks::promised(g, || Ok(transaction(g, &args, false)?)))
});
std_fn!(fn savepoint(g, args) {
    Ok(tasks::promised(g, || Ok(transaction(g, &args, true)?)))
});
fn transaction(g: G, args: &HostArgs, nested: bool) -> Js<u64> {
    let t = template(g, args.this().0)?;
    let modes = ["deferred", "immediate", "exclusive"];
    // SAFETY: the pending promise roots the callback, transaction function and eventual result.
    unsafe {
        if nested != (t.frame != 0) {
            return type_error(g, "Use begin on SQL and savepoint on a transaction");
        }
        let i = u32::from(!nested && args.argc() > 1);
        let mode = if i == 0 {
            0
        } else {
            choice(g, args.arg(0).0, &modes, 0, "transaction mode")?
        };
        let f = args.arg(i).0;
        if kind(g, f) != KIND_FUNCTION {
            return type_error(g, "Supply a SQLite transaction callback");
        }
        let id = t.client.id();
        let tx = callable(
            g,
            Template {
                client: t.client.clone(),
                frame: id,
            },
        );
        let p = glue::rjs_promise_pending(g);
        redjs_protect(g, p);
        let state = new_object(g, NULL);
        slot_set(g, p, "transactionState", state);
        slot_set(g, state, "tx", tx);
        slot_set(g, state, "fn", f);
        let context = g as usize;
        let strand = Arc::downgrade(&t.client.strand);
        t.client
            .strand
            .submit(id, t.frame, Op::Begin(modes[mode]), move |out| {
                let g = context as G;
                if let Err(e) = out {
                    return conclude(g, p, Err(reason(g, e)));
                }
                let abort = move || {
                    let g = context as G;
                    conclude(
                        g,
                        p,
                        Err(error::value(
                            g,
                            sql::Error::new(9, "SQLite transaction interrupted"),
                            false,
                        )),
                    )
                };
                if !strand
                    .upgrade()
                    .is_some_and(|s| s.enter_callback(id, Box::new(abort)))
                {
                    return abort();
                }
                let callback = |success: bool| {
                    let handler = make_fn(g, "finish", 1, finish);
                    slot_set(g, handler, "transaction", p);
                    slot_set(g, handler, "commit", enc_bool(success));
                    handler
                };
                let result = call(g, f, UNDEF, &[tx]);
                slot_set(g, state, "fn", UNDEF);
                match result {
                    Ok(v) => {
                        let chain = glue::rjs_promise_chain(g, v, callback(true), callback(false));
                        slot_set(g, state, "chain", chain);
                    }
                    Err(e) => end(g, p, false, e),
                }
            });
        Ok(p)
    }
}
std_fn!(fn finish(g, args) {
    let f = args.callee().0;
    end(
        g,
        slot_get(g, f, "transaction"),
        slot_get(g, f, "commit") == TRUE,
        args.arg(0).0,
    );
    Ok(UNDEF)
});
fn conclude(g: G, p: u64, result: Result<u64, u64>) {
    // SAFETY: this is the protected transaction promise on the owner's thread.
    unsafe {
        let state = slot_get(g, p, "transactionState");
        for key in ["tx", "fn", "chain", "result"] {
            slot_set(g, state, key, UNDEF)
        }
    }
    settle(g, p, result)
}
fn end(g: G, p: u64, commit: bool, value: u64) {
    // SAFETY: the protected promise keeps the transaction and callback value live until End.
    unsafe {
        let state = slot_get(g, p, "transactionState");
        let f = slot_get(g, state, "tx");
        if f == UNDEF {
            return;
        }
        let Ok(tx) = template(g, f) else {
            return conclude(g, p, Err(tasks::pending_exception(g)));
        };
        if !tx.client.strand.leave_callback(tx.frame) {
            return;
        }
        slot_set(g, state, "result", value);
        let context = g as usize;
        tx.client
            .strand
            .submit(tx.client.id(), tx.frame, Op::End(commit), move |out| {
                let g = context as G;
                let result = if commit {
                    out.map(|_| value).map_err(|e| reason(g, e))
                } else {
                    Err(value)
                };
                conclude(g, p, result)
            })
    }
}
