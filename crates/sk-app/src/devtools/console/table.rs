//! `console.table` data, read without running the app's code: own data properties only, no `toJSON`,
//! and a Proxy by what it wraps.

use super::super::{eval::stringify, native::Scope};
use crate::js::Value;
use redjs::{
    glue::{self, brand},
    webapi::util,
};
use sk_devtools_proto::console::{Cell, Table, TableRow};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_ROWS: usize = 1000;
const MAX_COLUMNS: usize = 64;
const MAX_CELL: usize = 300;
/// Bytes of a whole table, about as it goes over the wire.
const MAX_TABLE: usize = 512 << 10;
/// How long the call may hold the app up; the rows read by then are the table.
const MAX_TIME: Duration = Duration::from_millis(250);
const PREVIEWED: usize = 5;

type Fields = Vec<(String, Option<Value>)>;

struct Reader<'a, 'b> {
    js: &'a Scope<'b>,
    /// The engine looks through all properties of an object to tell its brand.
    brands: RefCell<HashMap<u64, (u32, glue::RjsBrandInfo)>>,
    cells: HashMap<u64, Cell>,
    rows: HashMap<u64, Rc<Fields>>,
}

fn clip(mut text: String, most: usize) -> String {
    if let Some((end, _)) = text.char_indices().nth(most) {
        text.truncate(end);
        text.push('…');
    }
    text
}

impl Reader<'_, '_> {
    fn brand(&self, v: Value) -> (u32, glue::RjsBrandInfo) {
        let mut info = glue::RjsBrandInfo::default();
        if self.js.c.kind(v) < 8 {
            return (brand::NONE, info);
        }
        *self.brands.borrow_mut().entry(v.0).or_insert_with(|| {
            // SAFETY: a live value of the active context.
            let brand = unsafe { glue::rjs_brand(self.js.c.raw(), v.0, &mut info) };
            (brand, info)
        })
    }
    /// What a Proxy wraps in the end; undefined for a revoked one.
    fn plain(&self, mut v: Value) -> Value {
        for _ in 0..16 {
            if self.brand(v).0 != brand::PROXY {
                return v;
            }
            // SAFETY: a live value of the active context.
            v = self.js.keep(Value(unsafe {
                glue::rjs_proxy_target(self.js.c.raw(), v.0)
            }));
        }
        Value::undefined()
    }
    /// An own data property; `None` for an accessor. `obj` is not a Proxy.
    fn own(&self, obj: Value, key: &str) -> Option<Value> {
        let g = self.js.c.raw();
        let mut out = 0;
        // SAFETY: `obj` and the atom belong to the active context.
        let found = unsafe {
            let atom = util::atom(g, key);
            let found = glue::rjs_get_own_data(g, obj.0, atom, &mut out);
            glue::rjs_atom_free(g, atom);
            found
        };
        (found == 1).then(|| self.js.keep(Value(out)))
    }
    /// A data property of `obj` or of what it inherits from.
    fn find(&self, mut obj: Value, key: &str) -> Option<Value> {
        for _ in 0..16 {
            if self.js.c.kind(obj) < 8 || self.brand(obj).0 == brand::PROXY {
                return None;
            }
            if let Some(v) = self.own(obj, key) {
                return Some(self.plain(v));
            }
            obj = self.js.builtin("Object", "getPrototypeOf", &[obj]).ok()?;
        }
        None
    }
    fn found(&self, obj: Value, key: &str) -> String {
        let v = self.find(obj, key).filter(|v| self.js.c.kind(*v) == 5);
        v.map(|v| self.js.text(v)).unwrap_or_default()
    }
    fn length(&self, obj: Value) -> usize {
        let (kind, info) = self.brand(obj);
        if kind == brand::VIEW {
            return info.length as usize;
        }
        self.own(obj, "length")
            .and_then(|n| n.as_number())
            .unwrap_or_default() as usize
    }
    /// How many own enumerable keys there are, and the first `most` with their values.
    fn fields(&self, obj: Value, most: usize) -> (usize, Fields) {
        if matches!(self.brand(obj).0, brand::ARRAY | brand::VIEW) {
            let total = self.length(obj);
            let items = (0..total.min(most)).filter_map(|i| {
                let key = i.to_string();
                let v = self.own(obj, &key)?;
                Some((key, Some(v)))
            });
            return (total, items.collect());
        }
        let (mut total, mut out) = (0, 0);
        // SAFETY: an object of the active context that is not a Proxy.
        let read = unsafe {
            let g = self.js.c.raw();
            glue::rjs_first_own_keys(g, obj.0, most as u32, &mut total, &mut out)
        };
        if read != 0 {
            return (0, vec![]);
        }
        let (keys, total) = (self.js.keep(Value(out)), total as usize);
        let keys = (0..total.min(most)).map(|i| self.js.text(self.js.index(keys, i as u32)));
        let fields = keys.map(|key| {
            let v = self.own(obj, &key);
            (key, v)
        });
        (total, fields.collect())
    }
    fn size(&self, class: &str, v: Value) -> usize {
        let js = self.js;
        let proto = js.get(js.get(js.c.global(), class), "prototype");
        js.builtin("Reflect", "get", &[proto, js.str("size"), v])
            .ok()
            .and_then(|n| n.as_number())
            .unwrap_or_default() as usize
    }
    /// The first entries of a Map, or values of a Set.
    fn items(&self, class: &str, method: &str, v: Value) -> Vec<Value> {
        let js = self.js;
        let proto = js.get(js.get(js.c.global(), class), "prototype");
        let Ok(iterator) = js.c.call(js.get(proto, method), v, &[]) else {
            return vec![];
        };
        let iterator = js.keep(iterator);
        let mut out = vec![];
        while out.len() < MAX_ROWS
            && let Ok(step) = js.call(iterator, "next", &[])
            && js.get(step, "done").as_bool() == Some(false)
        {
            out.push(js.get(step, "value"))
        }
        out
    }

    fn error(&self, v: Value) -> String {
        let (name, message) = (self.found(v, "name"), self.found(v, "message"));
        let name = if name.is_empty() {
            "Error".into()
        } else {
            name
        };
        if message.is_empty() {
            name
        } else {
            format!("{name}: {message}")
        }
    }
    fn class(&self, v: Value) -> String {
        let made_by = self.find(v, "constructor");
        made_by
            .and_then(|c| self.own(c, "name"))
            .filter(|n| self.js.c.kind(*n) == 5)
            .map(|n| self.js.text(n))
            .unwrap_or_default()
    }
    /// An object in one line; what it holds only by kind when `within` another.
    fn object(&self, v: Value, within: bool) -> String {
        let js = self.js;
        let (kind, info) = self.brand(v);
        let (open, close, named) = match kind {
            brand::FUNCTION => return format!("ƒ {}", self.found(v, "name")),
            brand::ERROR => return self.error(v),
            brand::DATE if !info.number.is_finite() => return "Invalid Date".into(),
            brand::DATE => {
                let proto = js.get(js.get(js.c.global(), "Date"), "prototype");
                let text = js.c.call(js.get(proto, "toISOString"), v, &[]);
                return text.map(|t| js.text(js.keep(t))).unwrap_or_default();
            }
            brand::MAP => return format!("Map({})", self.size("Map", v)),
            brand::SET => return format!("Set({})", self.size("Set", v)),
            brand::VIEW => return format!("{}({})", self.class(v), info.length),
            brand::ARRAY if within => return format!("Array({})", self.length(v)),
            _ if within => return "{…}".into(),
            brand::ARRAY => ('[', ']', false),
            _ => ('{', '}', true),
        };
        let mut out = String::new();
        if named {
            let class = self.class(v);
            if !matches!(class.as_str(), "" | "Object") {
                out = class + " ";
            }
        }
        out.push(open);
        let (total, fields) = self.fields(v, PREVIEWED);
        for (i, (key, value)) in fields.iter().enumerate() {
            if i > 0 {
                out.push_str(", ")
            }
            if named {
                out.push_str(&clip(key.clone(), 40));
                out.push_str(": ")
            }
            match value.map(|v| self.plain(v)) {
                None => out.push('…'),
                Some(v) if js.c.kind(v) == 5 => {
                    out.push_str(&crate::json::quote(&clip(js.text(v), 40)))
                }
                Some(v) if js.c.kind(v) >= 8 => out.push_str(&clip(self.object(v, true), 60)),
                Some(v) => out.push_str(&clip(self.scalar(v), 40)),
            }
        }
        if total > fields.len() {
            out.push_str(if fields.is_empty() { "…" } else { ", …" })
        }
        out.push(close);
        out
    }
    fn scalar(&self, v: Value) -> String {
        if v.is_undefined() {
            "undefined".into()
        } else if v.is_null() {
            "null".into()
        } else {
            stringify(self.js, v).unwrap_or_default()
        }
    }
    fn cell(&mut self, v: Option<Value>) -> Cell {
        let Some(v) = v else {
            return Cell {
                kind: "object".into(),
                text: "(getter)".into(),
            };
        };
        let v = self.plain(v);
        let kind = match self.js.c.kind(v) {
            0 => "undefined",
            1 => "null",
            2 => "boolean",
            3 | 4 => "number",
            5 => "string",
            6 => "symbol",
            7 => "bigint",
            9 => "function",
            _ => "object",
        };
        // Rows often share a value, and a long string or a large object is slow to read each time.
        let shared = matches!(kind, "string" | "bigint" | "function" | "object");
        if let Some(cell) = self.cells.get(&v.0).filter(|_| shared) {
            return cell.clone();
        }
        let text = match kind {
            "function" | "object" => self.object(v, false),
            _ => self.scalar(v),
        };
        let cell = Cell {
            kind: kind.into(),
            text: clip(text, MAX_CELL),
        };
        if shared {
            self.cells.insert(v.0, cell.clone());
        }
        cell
    }
}

pub(super) fn read(js: &Scope, data: Value, only: Value) -> Option<Table> {
    let mut r = Reader {
        js,
        brands: RefCell::default(),
        cells: HashMap::new(),
        rows: HashMap::new(),
    };
    let data = r.plain(data);
    if js.c.kind(data) < 8 || js.c.kind(data) == 9 {
        return None;
    }
    let numbered = |items: Vec<Value>| {
        let items = items.into_iter().enumerate();
        items.map(|(i, v)| (i.to_string(), Some(v))).collect()
    };
    let map = r.brand(data).0 == brand::MAP;
    let (total, rows): (usize, Fields) = match r.brand(data).0 {
        brand::MAP => (
            r.size("Map", data),
            numbered(r.items("Map", "entries", data)),
        ),
        brand::SET => (
            r.size("Set", data),
            numbered(r.items("Set", "values", data)),
        ),
        _ => r.fields(data, MAX_ROWS),
    };
    let only = r.plain(only);
    let only: Option<Vec<String>> = (r.brand(only).0 == brand::ARRAY).then(|| {
        let names = r.fields(only, MAX_COLUMNS).1.into_iter();
        names
            .filter_map(|(_, v)| v.filter(|v| js.c.kind(*v) < 6))
            .map(|v| js.text(v))
            .collect()
    });
    let mut columns = only.clone().unwrap_or_default();
    let mut values = false;
    let mut read = Vec::new();
    let mut size = 0;
    let started = Instant::now();
    for (index, v) in rows {
        if size > MAX_TABLE || started.elapsed() > MAX_TIME {
            break;
        }
        let row = v.map(|v| r.plain(v));
        let inner = row
            .filter(|v| js.c.kind(*v) >= 8 && js.c.kind(*v) != 9 && r.brand(*v).0 != brand::ERROR);
        let mut cells = HashMap::new();
        let mut value = None;
        let index = clip(index, MAX_CELL);
        size += index.len() + 30 + 5 * columns.len();
        if let Some(row) = inner {
            let fields = if map {
                Rc::new(vec![
                    ("Key".to_owned(), Some(js.index(row, 0))),
                    ("Value".to_owned(), Some(js.index(row, 1))),
                ])
            } else if let Some(fields) = r.rows.get(&row.0) {
                fields.clone()
            } else {
                let fields = Rc::new(match &only {
                    Some(names) => names
                        .iter()
                        .filter_map(|name| Some((name.clone(), Some(r.own(row, name)?))))
                        .collect(),
                    None => r.fields(row, MAX_COLUMNS).1,
                });
                r.rows.insert(row.0, fields.clone());
                fields
            };
            for (key, v) in fields.iter() {
                if !columns.contains(key) {
                    if only.is_some() || columns.len() >= MAX_COLUMNS || key.len() > MAX_CELL {
                        continue;
                    }
                    columns.push(key.clone());
                }
                let cell = r.cell(*v);
                size += cell.kind.len() + cell.text.len() + 24;
                cells.insert(key.clone(), cell);
            }
        } else {
            values = true;
            let cell = r.cell(v);
            size += cell.kind.len() + cell.text.len() + 24;
            value = Some(cell);
        }
        read.push((index, cells, value));
    }
    let rows = read
        .into_iter()
        .map(|(index, mut cells, value)| TableRow {
            index,
            cells: columns
                .iter()
                .map(|key| cells.remove(key))
                .chain(values.then_some(value))
                .collect(),
        })
        .collect();
    if values {
        columns.push("Value".into());
    }
    Some(Table {
        columns,
        rows,
        total,
    })
}

/// The table for a terminal and for an inspector that draws none.
pub(super) fn written(table: &Table) -> String {
    const ROWS: usize = 50;
    const COLUMNS: usize = 10;
    let short = |text: &str| clip(text.replace(char::is_control, " "), 32);
    let head = std::iter::once("(index)")
        .chain(table.columns.iter().take(COLUMNS).map(String::as_str))
        .map(short)
        .collect();
    let mut lines: Vec<Vec<String>> = vec![head];
    lines.extend(table.rows.iter().take(ROWS).map(|row| {
        let cells = row.cells.iter().take(COLUMNS);
        std::iter::once(short(&row.index))
            .chain(cells.map(|c| c.as_ref().map_or(String::new(), |c| short(&c.text))))
            .collect()
    }));
    let widths: Vec<usize> = (0..lines[0].len())
        .map(|i| {
            lines
                .iter()
                .map(|l| l[i].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out: Vec<String> = lines
        .iter()
        .map(|line| {
            let cells = line.iter().zip(&widths);
            let text: String = cells.map(|(c, w)| format!("{c:<w$}  ")).collect();
            text.trim_end().to_owned()
        })
        .collect();
    let mut more = vec![];
    if table.total > ROWS.min(table.rows.len()) {
        more.push(format!(
            "{} more rows",
            table.total - ROWS.min(table.rows.len())
        ))
    }
    if table.columns.len() > COLUMNS {
        more.push(format!("{} more columns", table.columns.len() - COLUMNS))
    }
    if !more.is_empty() {
        out.push(format!("… {}", more.join(", ")))
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(f: impl FnOnce(&Scope, &dyn Fn(&str, &str) -> Option<Table>) + Send + 'static) {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                let js = Scope::new(rt.ctx());
                f(&js, &|data, only| {
                    let data = js.keep(js.c.eval(&format!("({data})")).unwrap());
                    let only = js.keep(js.c.eval(&format!("({only})")).unwrap());
                    read(&js, data, only)
                });
            })
        });
    }
    fn texts(t: &Table, row: usize) -> Vec<&str> {
        let cells = t.rows[row].cells.iter();
        cells
            .map(|c| c.as_ref().map_or("", |c| c.text.as_str()))
            .collect()
    }

    #[test]
    fn tables_take_their_columns_from_the_rows() {
        with(|_, read| {
            let rows = "[{a:1,b:'x'},{b:'y',c:{d:2,e:[1],f:'s'}},7]";
            let t = read(rows, "0").unwrap();
            assert_eq!(t.columns, ["a", "b", "c", "Value"]);
            assert_eq!(texts(&t, 0), ["1", "x", "", ""]);
            assert!(t.rows[0].cells[2].is_none());
            assert_eq!(texts(&t, 1)[2], r#"{d: 2, e: Array(1), f: "s"}"#);
            assert_eq!(texts(&t, 2)[3], "7");
            assert_eq!(read(rows, "['b']").unwrap().columns, ["b", "Value"]);
            let map = read("new Map([['k', 1]])", "0").unwrap();
            assert_eq!(map.columns, ["Key", "Value"]);
            assert_eq!(texts(&map, 0), ["k", "1"]);
            let set = read("new Set(['s'])", "0").unwrap();
            assert_eq!((set.total, texts(&set, 0)), (1, vec!["s"]));
            let mixed = read(
                "[[new Map([[1, 2]]), new Date(0), class A {}, new RangeError('no'), 5n, new (class B { x = 1 })]]",
                "0",
            )
            .unwrap();
            assert_eq!(
                texts(&mixed, 0),
                [
                    "Map(1)",
                    "1970-01-01T00:00:00.000Z",
                    "ƒ A",
                    "RangeError: no",
                    "5",
                    "B {x: 1}"
                ]
            );
            assert!(read("'text'", "0").is_none());
        });
    }

    #[test]
    fn reading_a_table_runs_none_of_the_apps_code() {
        with(|js, read| {
            js.c.eval(
                "globalThis.__ran = [];
                 const trap = new Proxy({}, { get: (_, name) => (...args) => { __ran.push(name); return Reflect[name](...args) } });
                 globalThis.__data = new Proxy([
                     { get a() { __ran.push('getter'); return 1 }, toJSON() { __ran.push('toJSON') }, n: 1 },
                     new Proxy({ n: 2, deep: new Proxy({ x: 1 }, trap) }, trap),
                     new (class { get name() { __ran.push('name') } n = 3 }),
                     Object.defineProperty(new Error('e'), 'name', { get() { __ran.push('error') } }),
                 ], trap); 0",
            )
            .unwrap();
            let t = read("__data", "0").unwrap();
            assert_eq!(js.text(js.c.eval("__ran.join()").unwrap()), "");
            let n = t.columns.iter().position(|c| c == "n").unwrap();
            let column: Vec<_> = (0..3).map(|i| texts(&t, i)[n]).collect();
            assert_eq!(column, ["1", "2", "3"]);
            assert_eq!(texts(&t, 0)[0], "(getter)");
            assert!(texts(&t, 1).contains(&"{x: 1}"));
            js.c.eval("delete globalThis.__ran; delete globalThis.__data")
                .unwrap();
        });
    }

    #[test]
    fn a_large_table_is_cut_and_read_quickly() {
        with(|js, read| {
            js.c.eval(
                "globalThis.__store = { items: Array.from({ length: 200000 }, (_, i) => ({ i, text: 'x'.repeat(50) })) };
                 for (let i = 0; i < 100000; i++) __store['k' + i] = { i }; 0",
            )
            .unwrap();
            for data in [
                "Array.from({ length: 1000 }, (_, i) => ({ i, store: __store }))",
                "new Array(1000).fill(__store)",
                "__store.items",
                "__store",
            ] {
                let data = js.keep(js.c.eval(data).unwrap());
                let started = Instant::now();
                let t = super::read(js, data, Value::undefined()).unwrap();
                let took = started.elapsed();
                let wire = serde_json::to_string(&t).unwrap().len();
                println!(
                    "{took:?}, {} of {} rows, {wire} bytes",
                    t.rows.len(),
                    t.total
                );
                assert!(took < Duration::from_secs(2), "{took:?}");
                assert!(wire < 2 * MAX_TABLE, "{wire}");
                assert!(t.rows.len() <= MAX_ROWS && t.total >= 1000);
            }
            let wide = "[Object.fromEntries(Array.from({ length: 5000 }, (_, i) => ['c' + i, 'y'.repeat(5000)]))]";
            let wide = read(wide, "0").unwrap();
            assert_eq!(wide.columns.len(), MAX_COLUMNS);
            assert!(written(&wide).len() < 1000);
            js.c.eval("delete globalThis.__store").unwrap();
        });
    }

    #[test]
    fn a_table_reads_in_a_terminal() {
        with(|_, read| {
            let t = read("[{a:'pear',b:1},{b:22}]", "0").unwrap();
            assert_eq!(
                written(&t),
                "(index)  a     b\n0        pear  1\n1              22"
            );
        });
    }
}
