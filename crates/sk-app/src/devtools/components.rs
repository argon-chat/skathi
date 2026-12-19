//! The Components panel's view of Vue and Svelte apps, read from the live instances through the
//! engine's object API. Vue's apps come from the host's devtools hook, Svelte's components from the
//! elements' `__svelte_meta`.

use redjs::glue::{self, brand};
use redjs::webapi::util as js;
use redjs::webapi::util::{NULL, UNDEF};
use sk_devtools_proto::components::{
    Component, Components, Detail, Emitted, Entry, Owner, Reply, Section, Store, Stores,
    Value as Shown,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_ENTRIES: usize = 50;
const MAX_LISTED: usize = 200;
const MAX_DEPTH: u32 = 2;
const MAX_EVENTS: usize = 200;
const MAX_STRING: usize = 200;
const MAX_COMPONENTS: usize = 5000;
const MAX_NODES: usize = 50_000;
const OPS: &str = "use tree, detail, edit, stores, store-edit or owner";

static CHANGED: AtomicBool = AtomicBool::new(false);

/// A key and its value, or what its getter threw.
type Pair = (String, Result<u64, String>);

thread_local! {
    static EVENTS: RefCell<VecDeque<(u64, Emitted)>> = const { RefCell::new(VecDeque::new()) };
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    static NEXT_SVELTE: Cell<u64> = const { Cell::new(1) };
    static SVELTE_KEY: Cell<(u64, usize)> = const { Cell::new((0, 0)) };
    static SVELTE_FILES: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
}

/// A component changed since the last call.
pub(super) fn take_changed() -> bool {
    CHANGED.swap(false, Ordering::Relaxed)
}

/// Taps Vue's hook while anyone watches; untapped, the hook only keeps the app list.
pub(super) fn watch(on: bool) {
    if WATCHING.with(Cell::get) == on {
        return;
    }
    WATCHING.with(|w| w.set(on));
    sk_runtime::vue_hook::set_tap(on.then_some(tap as sk_runtime::vue_hook::Tap));
}

/// The engine's object API over one context. Every value is a live value of that context, held on
/// the stack or reachable from the app for as long as it is used.
#[derive(Clone, Copy)]
struct Js(*mut c_void);

impl Js {
    fn kind(self, v: u64) -> u32 {
        // SAFETY: a value of this live context.
        unsafe { glue::rjs_kind(self.0, v) }
    }

    fn object(self, v: u64) -> bool {
        js::is_cell(v) && self.kind(v) >= 8
    }

    fn function(self, v: u64) -> bool {
        js::is_cell(v) && self.kind(v) == 9
    }

    fn brand(self, v: u64) -> (u32, f64) {
        let mut info = glue::RjsBrandInfo::default();
        // SAFETY: a value of this live context.
        let b = unsafe { glue::rjs_brand(self.0, v, &mut info) };
        (b, info.number)
    }

    fn atom<T>(self, name: &str, f: impl FnOnce(*mut c_void) -> T) -> Option<T> {
        // SAFETY: the atom is freed before return.
        unsafe {
            let atom = js::atom(self.0, name);
            if atom.is_null() {
                return None;
            }
            let out = f(atom);
            glue::rjs_atom_free(self.0, atom);
            Some(out)
        }
    }

    fn get(self, v: u64, name: &str) -> u64 {
        self.try_get(v, name).unwrap_or(UNDEF)
    }

    /// A property, or what its getter threw.
    fn try_get(self, v: u64, name: &str) -> Result<u64, String> {
        if !self.object(v) {
            return Ok(UNDEF);
        }
        let mut out = UNDEF;
        // SAFETY: `v` is an object of this context.
        let status = self.atom(name, |a| unsafe { glue::rjs_get(self.0, v, a, &mut out) });
        match status {
            Some(glue::OK) => Ok(out),
            Some(glue::EXCEPTION) => Err(self.message(out)),
            _ => Ok(UNDEF),
        }
    }

    fn has(self, v: u64, name: &str) -> bool {
        // SAFETY: `v` is an object of this context.
        self.object(v) && self.atom(name, |a| unsafe { glue::rjs_has(self.0, v, a) }) == Some(1)
    }

    fn set(self, obj: u64, key: &str, v: u64) -> Result<(), String> {
        if !self.object(obj) {
            return Err("the path no longer leads to a value".into());
        }
        // SAFETY: `obj` is an object of this context.
        match self.atom(key, |a| unsafe { glue::rjs_set(self.0, obj, a, v) }) {
            Some(glue::OK) => Ok(()),
            _ => Err(format!("`{key}` cannot be set")),
        }
    }

    fn call(self, obj: u64, name: &str, args: &[u64]) -> Result<u64, String> {
        let f = self.try_get(obj, name)?;
        if !self.function(f) {
            return Err(format!("`{name}` is not a function"));
        }
        // SAFETY: `f` is a function of this context.
        unsafe { js::call(self.0, f, obj, args) }.map_err(|e| self.message(e))
    }

    fn string(self, v: u64) -> Option<String> {
        // SAFETY: a string of this context.
        (self.kind(v) == 5)
            .then(|| unsafe { js::read_string(self.0, v) })
            .flatten()
    }

    fn number(self, v: u64) -> Option<f64> {
        // SAFETY: a number of this context.
        matches!(self.kind(v), 3 | 4).then(|| unsafe { js::read_number(self.0, v) })
    }

    /// `String(v)`; empty where that throws.
    fn display(self, v: u64) -> String {
        // SAFETY: a value of this context; a throwing conversion leaves no exception pending.
        unsafe { js::read_string(self.0, v) }.unwrap_or_default()
    }

    fn truthy(self, v: u64) -> bool {
        // SAFETY: a value of this context.
        unsafe { js::to_bool(self.0, v) }
    }

    fn message(self, error: u64) -> String {
        match self.string(self.get(error, "message")) {
            Some(message) => message,
            None => self.display(error),
        }
    }

    fn length(self, v: u64) -> u32 {
        self.number(self.get(v, "length")).unwrap_or(0.) as u32
    }

    fn index(self, v: u64, i: u32) -> u64 {
        // SAFETY: `v` is an object of this context.
        unsafe { js::get_i(self.0, v, i) }
    }

    /// Own enumerable string keys.
    fn keys(self, v: u64) -> Vec<String> {
        if !self.object(v) {
            return Vec::new();
        }
        let mut list = UNDEF;
        // SAFETY: `v` is an object of this context.
        if unsafe { glue::rjs_own_keys(self.0, v, &mut list) } != glue::OK {
            return Vec::new();
        }
        (0..self.length(list))
            .filter_map(|i| self.string(self.index(list, i)))
            .collect()
    }

    /// `[key, value]` pairs of a Map, or `[value, value]` of a Set, up to `limit`.
    fn pairs(self, collection: u64, limit: usize) -> Vec<(u64, u64)> {
        let Ok(iterator) = self.call(collection, "entries", &[]) else {
            return Vec::new();
        };
        // SAFETY: held while the loop below calls into the engine.
        unsafe { redjs::ffi::redjs_protect(self.0, iterator) };
        let mut out = Vec::new();
        while out.len() < limit {
            let Ok(step) = self.call(iterator, "next", &[]) else {
                break;
            };
            if self.truthy(self.get(step, "done")) {
                break;
            }
            let pair = self.get(step, "value");
            out.push((self.index(pair, 0), self.index(pair, 1)));
        }
        // SAFETY: protected above.
        unsafe { redjs::ffi::redjs_unprotect(self.0, iterator) };
        out
    }

    fn text(self, s: &str) -> u64 {
        // SAFETY: this live context.
        unsafe { js::js_string(self.0, s) }
    }

    fn value_of(self, value: &serde_json::Value) -> u64 {
        use serde_json::Value as J;
        // SAFETY: new values of this context, each stored into its parent at once.
        unsafe {
            match value {
                J::Null => NULL,
                J::Bool(b) => js::enc_bool(*b),
                J::Number(n) => js::enc_f64(n.as_f64().unwrap_or(f64::NAN)),
                J::String(s) => js::js_string(self.0, s),
                J::Array(items) => {
                    let array = js::new_array(self.0);
                    for (i, item) in items.iter().enumerate() {
                        js::set_i(self.0, array, i as u32, self.value_of(item));
                    }
                    array
                }
                J::Object(map) => {
                    let object = js::new_object(self.0, UNDEF);
                    for (key, item) in map {
                        js::define(self.0, object, key, self.value_of(item), 0);
                    }
                    object
                }
            }
        }
    }

    // ---- Vue's shapes ----

    fn raw(self, v: u64) -> u64 {
        let mut r = v;
        for _ in 0..8 {
            let inner = self.get(r, "__v_raw");
            if !self.object(inner) {
                break;
            }
            r = inner;
        }
        r
    }

    fn is_ref(self, v: u64) -> bool {
        self.object(v) && self.get(v, "__v_isRef") == js::TRUE
    }

    fn unref(self, v: u64) -> u64 {
        if self.is_ref(v) {
            self.get(v, "value")
        } else {
            v
        }
    }

    fn is_computed(self, v: u64) -> bool {
        self.is_ref(v) && (self.function(self.get(v, "fn")) || self.has(v, "effect"))
    }

    fn store_id(self, v: u64) -> Option<String> {
        if !self.object(v) || !self.truthy(self.get(v, "_p")) {
            return None;
        }
        self.string(self.get(v, "$id"))
    }

    fn is_component(self, v: u64) -> bool {
        self.object(v)
            && (self.function(self.get(v, "setup"))
                || self.function(self.get(v, "render"))
                || self.kind(self.get(v, "__file")) == 5)
    }

    fn node_id(self, v: u64) -> Option<u32> {
        if !self.object(v) {
            return None;
        }
        self.number(self.get(v, "__skId")).map(|n| n as u32)
    }

    // ---- values ----

    fn kind_of(self, v: u64) -> &'static str {
        match self.kind(v) {
            0 => "undefined",
            1 => "null",
            2 => "boolean",
            3 | 4 => "number",
            5 => "string",
            6 => "symbol",
            7 => "bigint",
            9 => "function",
            _ if self.node_id(v).is_some() => "element",
            _ if self.store_id(v).is_some() => "store",
            _ => match self.brand(self.raw(v)).0 {
                brand::ARRAY => "array",
                brand::MAP => "map",
                brand::SET => "set",
                brand::DATE => "date",
                brand::REGEXP => "regexp",
                _ => "object",
            },
        }
    }

    fn preview(self, v: u64, kind: &str) -> String {
        match kind {
            "undefined" | "null" | "boolean" | "number" | "regexp" => self.display(v),
            "bigint" => format!("{}n", self.display(v)),
            "string" => {
                let text = self.string(v).unwrap_or_default();
                let mut cut: String = text.chars().take(MAX_STRING).collect();
                if cut.len() < text.len() {
                    cut.push('…');
                }
                serde_json::to_string(&cut).unwrap_or_default()
            }
            "symbol" => {
                let description = self.string(self.get(v, "description")).unwrap_or_default();
                format!("Symbol({description})")
            }
            "function" => {
                let name = self.string(self.get(v, "name")).unwrap_or_default();
                let name = if name.is_empty() { "anonymous" } else { &name };
                format!("ƒ {name}()")
            }
            "element" => {
                let tag = self
                    .string(self.get(v, "tag"))
                    .or_else(|| self.string(self.get(v, "nodeName")))
                    .unwrap_or_else(|| "node".into());
                format!("<{}>", tag.to_lowercase())
            }
            "store" => format!("Store {}", self.store_id(v).unwrap_or_default()),
            "array" => format!("Array({})", self.length(self.raw(v))),
            "map" => format!("Map({})", self.size(v)),
            "set" => format!("Set({})", self.size(v)),
            "date" => {
                let r = self.raw(v);
                if self.brand(r).1.is_nan() {
                    "Invalid Date".into()
                } else {
                    self.call(r, "toISOString", &[])
                        .map(|s| self.display(s))
                        .unwrap_or_default()
                }
            }
            _ => {
                let name = self.string(self.get(self.get(v, "constructor"), "name"));
                match name {
                    Some(name) if !name.is_empty() && name != "Object" => name,
                    _ => "{…}".into(),
                }
            }
        }
    }

    fn size(self, collection: u64) -> u32 {
        self.number(self.get(self.raw(collection), "size"))
            .unwrap_or(0.) as u32
    }

    fn describe(self, input: u64, depth: u32, editable: bool) -> Shown {
        let v = self.unref(input);
        let kind = self.kind_of(v);
        let mut out = shown(kind, self.preview(v, kind));
        out.editable =
            editable && matches!(kind, "string" | "number" | "boolean" | "null" | "undefined");
        if !matches!(kind, "array" | "object" | "map" | "set") {
            return out;
        }
        let target = self.raw(v);
        let (size, pairs): (usize, Vec<Pair>) = match kind {
            "map" | "set" => {
                let size = self.size(target) as usize;
                let pairs = self.pairs(target, MAX_ENTRIES + 1);
                let pairs = pairs
                    .into_iter()
                    .enumerate()
                    .map(|(i, (key, value))| {
                        let key = if kind == "set" {
                            i.to_string()
                        } else {
                            self.string(key)
                                .unwrap_or_else(|| self.preview(key, self.kind_of(key)))
                        };
                        (key, Ok(value))
                    })
                    .collect();
                (size, pairs)
            }
            "array" => {
                let size = self.length(target) as usize;
                let pairs = (0..size.min(MAX_ENTRIES + 1))
                    .map(|i| (i.to_string(), self.try_get(v, &i.to_string())))
                    .collect();
                (size, pairs)
            }
            _ => {
                let keys = self.keys(target);
                let pairs = keys
                    .iter()
                    .filter(|key| !key.starts_with("__"))
                    .take(MAX_ENTRIES + 1)
                    .map(|key| (key.clone(), self.try_get(v, key)))
                    .collect();
                (keys.len(), pairs)
            }
        };
        out.size = Some(size as u32);
        if depth == 0 {
            out.truncated = size > 0;
            return out;
        }
        let nested = editable && matches!(kind, "array" | "object");
        out.truncated = pairs.len() > MAX_ENTRIES;
        out.entries = Some(
            pairs
                .into_iter()
                .take(MAX_ENTRIES)
                .map(|(key, value)| Entry {
                    value: self.shown_or_error(value, depth - 1, nested),
                    key,
                })
                .collect(),
        );
        out
    }

    fn shown_or_error(self, value: Result<u64, String>, depth: u32, editable: bool) -> Shown {
        match value {
            Ok(value) => self.describe(value, depth, editable),
            Err(message) => shown("other", format!("‹{message}›")),
        }
    }

    /// A section's entries: `obj`'s own keys, read through `obj` so reactive values unwrap.
    fn entries(self, obj: u64, editable: bool, skip: impl Fn(&str, u64) -> bool) -> Vec<Entry> {
        let target = self.raw(obj);
        let mut list = Vec::new();
        for key in self.keys(target) {
            if list.len() >= MAX_LISTED {
                break;
            }
            if skip(&key, self.get(target, &key)) {
                continue;
            }
            let value = self.shown_or_error(self.try_get(obj, &key), MAX_DEPTH, editable);
            list.push(Entry { key, value });
        }
        list
    }

    /// Sets `path` under `target`, through Vue's proxies so reactivity sees it.
    fn assign(self, target: u64, path: &[String], value: u64) -> Result<(), String> {
        let (last, steps) = path.split_last().ok_or("an edit needs a `path`")?;
        let mut obj = target;
        for key in steps {
            obj = self.unref(obj);
            obj = if self.brand(self.raw(obj)).0 == brand::MAP {
                self.call(obj, "get", &[self.text(key)])?
            } else {
                self.try_get(obj, key)?
            };
            if !self.object(obj) {
                return Err("the path no longer leads to a value".into());
            }
        }
        let obj = self.unref(obj);
        if self.brand(self.raw(obj)).0 == brand::MAP {
            let key = self.text(last);
            self.call(obj, "set", &[key, value]).map(drop)
        } else {
            self.set(obj, last, value)
        }
    }
}

fn shown(kind: &str, preview: String) -> Shown {
    Shown {
        kind: kind.into(),
        preview,
        editable: false,
        size: None,
        entries: None,
        truncated: false,
    }
}

fn file_stem(file: &str) -> String {
    let base = file.rsplit(['/', '\\']).next().unwrap_or(file);
    base.rsplit_once('.')
        .map_or(base, |(stem, _)| stem)
        .to_owned()
}

// ---- Vue ----

fn vue_children(j: Js, vnode: u64, out: &mut Vec<u64>, depth: u32) {
    if !j.object(vnode) || depth > 512 {
        return;
    }
    let component = j.get(vnode, "component");
    if j.object(component) {
        out.push(component);
        return;
    }
    let branch = j.get(j.get(vnode, "suspense"), "activeBranch");
    if j.object(branch) {
        return vue_children(j, branch, out, depth + 1);
    }
    let children = j.get(vnode, "children");
    if j.kind(children) == 10 {
        for i in 0..j.length(children) {
            vue_children(j, j.index(children, i), out, depth + 1);
        }
    }
}

fn vue_roots(j: Js, vnode: u64, out: &mut Vec<u32>, depth: u32) {
    if !j.object(vnode) || depth > 512 {
        return;
    }
    let component = j.get(vnode, "component");
    if j.object(component) {
        return vue_roots(j, j.get(component, "subTree"), out, depth + 1);
    }
    let branch = j.get(j.get(vnode, "suspense"), "activeBranch");
    if j.object(branch) {
        return vue_roots(j, branch, out, depth + 1);
    }
    let el = j.get(vnode, "el");
    if j.number(j.get(el, "kind")) == Some(1.) && j.kind(j.get(vnode, "type")) == 5 {
        out.extend(j.node_id(el));
        return;
    }
    let children = j.get(vnode, "children");
    if j.kind(children) == 10 {
        for i in 0..j.length(children) {
            vue_roots(j, j.index(children, i), out, depth + 1);
        }
    }
}

fn vue_uid(j: Js, instance: u64) -> u64 {
    j.number(j.get(instance, "uid")).unwrap_or(0.) as u64
}

fn vue_name(j: Js, instance: u64) -> String {
    let ty = j.get(instance, "type");
    let named = j
        .string(j.get(ty, "name"))
        .or_else(|| j.string(j.get(ty, "__name")))
        .filter(|n| !n.is_empty());
    if let Some(name) = named {
        return name;
    }
    if let Some(file) = j.string(j.get(ty, "__file")) {
        return file_stem(&file);
    }
    if j.get(instance, "parent") == NULL {
        "App".into()
    } else {
        "Anonymous".into()
    }
}

fn vue_file(j: Js, instance: u64) -> Option<String> {
    j.string(j.get(j.get(instance, "type"), "__file"))
}

/// Every mounted instance, parents before children, with its parent's uid.
fn vue_walk(j: Js, mut visit: impl FnMut(u64, Option<u64>) -> bool) {
    let mut seen = 0;
    for app in sk_runtime::vue_hook::apps(j.0) {
        let root = j.get(app, "_instance");
        let mut stack = if j.object(root) {
            vec![(root, None)]
        } else {
            Vec::new()
        };
        while let Some((instance, parent)) = stack.pop() {
            seen += 1;
            if seen > MAX_COMPONENTS || !visit(instance, parent) {
                return;
            }
            let mut kids = Vec::new();
            vue_children(j, j.get(instance, "subTree"), &mut kids, 0);
            let uid = vue_uid(j, instance);
            stack.extend(kids.into_iter().rev().map(|kid| (kid, Some(uid))));
        }
    }
}

fn vue_find(j: Js, id: u64) -> Option<u64> {
    let mut found = None;
    vue_walk(j, |instance, _| {
        if vue_uid(j, instance) == id {
            found = Some(instance);
        }
        found.is_none()
    });
    found
}

fn vue_pinia(j: Js) -> Option<u64> {
    sk_runtime::vue_hook::apps(j.0).into_iter().find_map(|app| {
        let pinia = j.get(j.get(j.get(app, "config"), "globalProperties"), "$pinia");
        j.object(pinia).then_some(pinia)
    })
}

fn vue_tree(j: Js) -> Components {
    let mut components = Vec::new();
    vue_walk(j, |instance, parent| {
        let mut roots = Vec::new();
        vue_roots(j, j.get(instance, "subTree"), &mut roots, 0);
        let file = vue_file(j, instance);
        components.push(Component {
            id: vue_uid(j, instance),
            parent,
            name: vue_name(j, instance),
            file,
            line: None,
            roots,
        });
        true
    });
    Components {
        framework: Some("vue".into()),
        components,
        pinia: vue_pinia(j).is_some(),
    }
}

fn section(id: &str, title: &str, editable: bool, entries: Vec<Entry>) -> Section {
    Section {
        id: id.into(),
        title: title.into(),
        editable,
        entries,
    }
}

fn vue_detail(j: Js, instance: u64) -> Detail {
    let id = vue_uid(j, instance);
    let setup_state = j.get(instance, "setupState");
    let raw_setup = match j.get(instance, "devtoolsRawSetupState") {
        v if j.object(v) => v,
        _ => j.raw(setup_state),
    };
    let props = j.get(instance, "props");
    let raw_props = j.raw(props);
    let (mut setup, mut computed, mut stores) = (Vec::new(), Vec::new(), Vec::new());
    for key in j.keys(j.raw(setup_state)) {
        let source = j.get(raw_setup, &key);
        let value = j.try_get(setup_state, &key);
        if let Ok(value) = value {
            if let Some(store) = j.store_id(value) {
                stores.push(store);
                continue;
            }
            if j.function(value) || j.is_component(value) {
                continue;
            }
            if j.object(value) && j.raw(value) == raw_props {
                continue;
            }
        }
        if j.is_computed(source) {
            computed.push(Entry {
                value: j.shown_or_error(value, MAX_DEPTH, false),
                key,
            });
        } else {
            setup.push(Entry {
                value: j.shown_or_error(value, MAX_DEPTH, true),
                key,
            });
        }
    }
    let mut sections = Vec::new();
    if !j.keys(raw_props).is_empty() {
        sections.push(section(
            "props",
            "Props",
            true,
            j.entries(props, true, |_, _| false),
        ));
    }
    if !setup.is_empty() {
        sections.push(section("setup", "Setup", true, setup));
    }
    let data = j.get(instance, "data");
    if !j.keys(j.raw(data)).is_empty() {
        sections.push(section(
            "data",
            "Data",
            true,
            j.entries(data, true, |_, _| false),
        ));
    }
    let options = j.get(j.get(instance, "type"), "computed");
    let proxy = j.get(instance, "proxy");
    if j.object(proxy) {
        for key in j.keys(options) {
            computed.push(Entry {
                value: j.shown_or_error(j.try_get(proxy, &key), MAX_DEPTH, false),
                key,
            });
        }
    }
    if !computed.is_empty() {
        sections.push(section("computed", "Computed", false, computed));
    }
    let refs = j.raw(j.get(instance, "refs"));
    if !j.keys(refs).is_empty() {
        sections.push(section(
            "refs",
            "Template refs",
            false,
            j.entries(refs, false, |_, _| false),
        ));
    }
    let attrs = j.raw(j.get(instance, "attrs"));
    if !j.keys(attrs).is_empty() {
        let entries = j.entries(attrs, false, |_, v| j.function(v));
        sections.push(section("attrs", "Fallthrough attrs", false, entries));
    }
    let events = EVENTS.with(|events| {
        events
            .borrow()
            .iter()
            .filter(|(uid, _)| *uid == id)
            .map(|(_, e)| e.clone())
            .collect()
    });
    let file = vue_file(j, instance);
    Detail {
        id,
        name: vue_name(j, instance),
        framework: "vue".into(),
        file,
        line: None,
        sections,
        stores,
        events,
        notes: Vec::new(),
    }
}

fn vue_edit(
    j: Js,
    instance: u64,
    section: &str,
    path: &[String],
    value: u64,
) -> Result<(), String> {
    match section {
        "props" => {
            j.assign(j.raw(j.get(instance, "props")), path, value)?;
            let proxy = j.get(instance, "proxy");
            if j.object(proxy) {
                j.call(proxy, "$forceUpdate", &[])?;
            }
            Ok(())
        }
        "setup" => j.assign(j.get(instance, "setupState"), path, value),
        "data" => j.assign(j.get(instance, "data"), path, value),
        other => Err(format!("the {other} section is read-only")),
    }
}

fn store_sections(j: Js, pinia: u64, store: u64, id: &str) -> Vec<Section> {
    let state = j.get(j.get(j.get(pinia, "state"), "value"), id);
    let state_keys = j.keys(j.raw(state));
    let raw_store = j.raw(store);
    let getters: Vec<Entry> = j
        .keys(raw_store)
        .into_iter()
        .filter(|key| !state_keys.contains(key) && !key.starts_with(['$', '_']))
        .filter(|key| j.is_computed(j.get(raw_store, key)))
        .map(|key| Entry {
            value: j.shown_or_error(j.try_get(store, &key), MAX_DEPTH, false),
            key,
        })
        .collect();
    let mut sections = vec![section(
        "state",
        "State",
        true,
        j.entries(state, true, |_, _| false),
    )];
    if !getters.is_empty() {
        sections.push(section("getters", "Getters", false, getters));
    }
    sections
}

fn stores(j: Js) -> Stores {
    let Some(pinia) = vue_pinia(j) else {
        return Stores::default();
    };
    let registry = j.raw(j.get(pinia, "_s"));
    let stores = j
        .pairs(registry, MAX_LISTED)
        .into_iter()
        .filter_map(|(id, store)| {
            let id = j.string(id)?;
            Some(Store {
                sections: store_sections(j, pinia, store, &id),
                id,
            })
        })
        .collect();
    Stores {
        pinia: true,
        stores,
    }
}

fn store_edit(
    j: Js,
    store: &str,
    section: &str,
    path: &[String],
    value: u64,
) -> Result<(), String> {
    let pinia = vue_pinia(j).ok_or(format!("store {store} is not installed"))?;
    let registry = j.raw(j.get(pinia, "_s"));
    let key = j.text(store);
    if !j.truthy(j.call(registry, "has", &[key])?) {
        return Err(format!("store {store} is not installed"));
    }
    if section != "state" {
        return Err("only a store's state can be edited".into());
    }
    let state = j.get(j.get(j.get(pinia, "state"), "value"), store);
    j.assign(state, path, value)
}

// ---- Svelte ----

const SVELTE_ID: &str = "skInspectId";

/// One private name per context: each `atom_priv` call makes a new, distinct one.
fn svelte_key(j: Js) -> *mut c_void {
    // SAFETY: this live context; the context owns the key and frees it with itself.
    unsafe {
        let context = redjs::ffi::redjs_context_id(j.0);
        let (owner, key) = SVELTE_KEY.get();
        if owner == context && key != 0 {
            return key as *mut c_void;
        }
        let key = js::context_private_key(j.0, SVELTE_ID);
        SVELTE_KEY.set((context, key as usize));
        key
    }
}

fn svelte_id(j: Js, ctx: u64) -> u64 {
    let key = svelte_key(j);
    // SAFETY: a private name on an object of this context.
    unsafe {
        j.number(js::get_a(j.0, ctx, key))
            .map(|n| n as u64)
            .unwrap_or_else(|| {
                let id = NEXT_SVELTE.with(|n| n.replace(n.get() + 1));
                glue::rjs_define(j.0, ctx, key, js::enc_f64(id as f64), 2);
                id
            })
    }
}

fn svelte_component(j: Js, ctx: u64) -> bool {
    j.object(ctx) && j.function(j.get(ctx, "function"))
}

/// The file a dev build stamps on the component function under a `filename` symbol.
fn svelte_file(j: Js, ctx: u64) -> Option<String> {
    let function = j.get(ctx, "function");
    let object = j.get(j.global(), "Object");
    let reflect = j.get(j.global(), "Reflect");
    let symbols = j.call(object, "getOwnPropertySymbols", &[function]).ok()?;
    (0..j.length(symbols)).find_map(|i| {
        let symbol = j.index(symbols, i);
        if j.string(j.get(symbol, "description")).as_deref() != Some("filename") {
            return None;
        }
        j.string(j.call(reflect, "get", &[function, symbol]).ok()?)
    })
}

impl Js {
    fn global(self) -> u64 {
        // SAFETY: this live context.
        unsafe { glue::rjs_global(self.0) }
    }
}

struct Found {
    ctx: u64,
    id: u64,
    roots: Vec<u32>,
    file: Option<String>,
    line: Option<u32>,
}

/// Svelte components with elements under `root`, plus their owners, in discovery order.
fn svelte_walk(j: Js, root: u32) -> Vec<Found> {
    // SAFETY: this thread's runtime context.
    let root = unsafe { sk_tree::devtools::mirror(j.0, root) };
    let mut found: Vec<Found> = Vec::new();
    fn entry(j: Js, found: &mut Vec<Found>, ctx: u64) -> usize {
        if let Some(at) = found.iter().position(|f| f.ctx == ctx) {
            return at;
        }
        found.push(Found {
            ctx,
            id: svelte_id(j, ctx),
            roots: Vec::new(),
            file: svelte_file(j, ctx),
            line: None,
        });
        let at = found.len() - 1;
        let parent = j.get(ctx, "p");
        if svelte_component(j, parent) {
            entry(j, found, parent);
        }
        at
    }
    let mut stack = if j.object(root) {
        vec![(root, UNDEF)]
    } else {
        Vec::new()
    };
    let mut steps = 0;
    while let Some((node, mut owner)) = stack.pop() {
        steps += 1;
        if steps > MAX_NODES {
            break;
        }
        if j.number(j.get(node, "kind")) == Some(1.) {
            let meta = j.get(node, "__svelte_meta");
            let ctx = j.get(meta, "component");
            if svelte_component(j, ctx) {
                let at = entry(j, &mut found, ctx);
                let loc = j.get(meta, "loc");
                if found[at].file.is_none() {
                    found[at].file = j.string(j.get(loc, "file"));
                }
                if ctx != owner {
                    found[at].roots.extend(j.node_id(node));
                    if found[at].line.is_none() {
                        found[at].line = j.number(j.get(loc, "line")).map(|n| n as u32);
                    }
                }
                owner = ctx;
            }
        }
        let kids = j.get(node, "childNodes");
        for i in (0..j.length(kids)).rev() {
            stack.push((j.index(kids, i), owner));
        }
    }
    found
}

fn svelte_name(j: Js, ctx: u64, file: Option<&str>) -> String {
    // A dev build's component function is its HMR wrapper; the file names the component.
    if let Some(file) = file {
        return file_stem(file);
    }
    j.string(j.get(j.get(ctx, "function"), "name"))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Anonymous".into())
}

fn svelte_tree(j: Js, root: u32) -> Option<Components> {
    let found = svelte_walk(j, root);
    if found.is_empty() {
        return None;
    }
    SVELTE_FILES.with(|files| {
        let mut files = files.borrow_mut();
        for f in &found {
            if let Some(file) = &f.file {
                files.insert(f.id, file.clone());
            }
        }
    });
    let components = found
        .iter()
        .map(|f| {
            let parent = j.get(f.ctx, "p");
            Component {
                id: f.id,
                parent: found.iter().find(|p| p.ctx == parent).map(|p| p.id),
                name: svelte_name(j, f.ctx, f.file.as_deref()),
                file: f.file.clone(),
                line: f.line,
                roots: f.roots.clone(),
            }
        })
        .collect();
    Some(Components {
        framework: Some("svelte".into()),
        components,
        pinia: false,
    })
}

fn svelte_detail(j: Js, ctx: u64, id: u64) -> Detail {
    let file = svelte_file(j, ctx).or_else(|| SVELTE_FILES.with(|f| f.borrow().get(&id).cloned()));
    let props = j.get(ctx, "s");
    let mut sections = Vec::new();
    if j.object(props) {
        let entries = j.entries(props, false, |k, v| k.starts_with('$') && j.function(v));
        sections.push(section("props", "Props", false, entries));
    }
    Detail {
        id,
        name: svelte_name(j, ctx, file.as_deref()),
        framework: "svelte".into(),
        file,
        line: None,
        sections,
        stores: Vec::new(),
        events: Vec::new(),
        notes: vec![
            "Svelte compiles $state and $derived into the component's closures, so only its props are visible.".into(),
            "Svelte components call callback props instead of emitting events, so there is no event log.".into(),
        ],
    }
}

// ---- shared ----

/// Vue's hook events while the inspector watches: emitted events go to the log.
fn tap(g: *mut c_void, args: &[u64]) {
    let j = Js(g);
    let arg = |i: usize| args.get(i).copied().unwrap_or(UNDEF);
    let event = j.string(arg(0)).unwrap_or_default();
    if event == "component:emit" {
        let params = arg(4);
        let count = if j.kind(params) == 10 {
            j.length(params).min(8)
        } else {
            0
        };
        let emitted = Emitted {
            event: j.display(arg(3)),
            args: (0..count)
                .map(|i| j.describe(j.index(params, i), 1, false))
                .collect(),
            at: j
                .call(j.get(j.global(), "performance"), "now", &[])
                .ok()
                .and_then(|now| j.number(now))
                .unwrap_or(0.),
        };
        EVENTS.with(|events| {
            let mut events = events.borrow_mut();
            events.push_back((vue_uid(j, arg(2)), emitted));
            while events.len() > MAX_EVENTS {
                events.pop_front();
            }
        });
    }
    if matches!(
        event.as_str(),
        "component:emit" | "component:added" | "component:removed" | "component:updated"
    ) {
        CHANGED.store(true, Ordering::Relaxed);
    }
}

fn owner(j: Js, node: u32) -> Owner {
    // SAFETY: this thread's runtime context.
    let mut current = unsafe { sk_tree::devtools::mirror(j.0, node) };
    for _ in 0..256 {
        if !j.object(current) {
            break;
        }
        if j.number(j.get(current, "kind")) == Some(1.) {
            let instance = j.get(current, "__vueParentComponent");
            if j.object(instance) {
                return Owner {
                    node,
                    component: Some(vue_uid(j, instance)),
                };
            }
            let ctx = j.get(j.get(current, "__svelte_meta"), "component");
            if svelte_component(j, ctx) {
                return Owner {
                    node,
                    component: Some(svelte_id(j, ctx)),
                };
            }
        }
        current = j.get(current, "parentNode");
    }
    Owner {
        node,
        component: None,
    }
}

fn svelte_find(j: Js, id: u64) -> Option<u64> {
    svelte_walk(j, sk_tree::devtools::root_id())
        .into_iter()
        .find(|f| f.id == id)
        .map(|f| f.ctx)
}

pub(super) fn command(args: super::request::Components) -> Result<Reply, String> {
    let op = args.op.as_deref().unwrap_or("tree");
    let need_id = || {
        args.component
            .map(|id| id as u64)
            .ok_or(format!("{op} needs a `component`"))
    };
    let need_value = || -> Result<serde_json::Value, String> {
        let text = args.value.clone().ok_or(format!("{op} needs a `value`"))?;
        serde_json::from_str(&text)
            .map_err(|_| format!("`{text}` is not a JSON literal: quote a string"))
    };
    // A JSON array keeps keys that hold dots; the dotted form is for typing.
    let path = || -> Result<Vec<String>, String> {
        let text = args.path.clone().unwrap_or_default();
        let path: Vec<String> = if text.starts_with('[') {
            serde_json::from_str(&text).map_err(|_| format!("`{text}` is not a list of keys"))?
        } else {
            text.split('.').map(str::to_owned).collect()
        };
        if path.iter().all(String::is_empty) {
            return Err(format!("{op} needs a `path`"));
        }
        Ok(path)
    };
    sk_runtime::JsRuntime::with(|rt| {
        let j = Js(rt.ctx().raw());
        match op {
            "tree" => {
                let vue = !sk_runtime::vue_hook::apps(j.0).is_empty();
                let tree = if vue {
                    vue_tree(j)
                } else {
                    svelte_tree(j, sk_tree::devtools::root_id()).unwrap_or_default()
                };
                Ok(Reply::Tree(tree))
            }
            "detail" => {
                let id = need_id()?;
                if let Some(instance) = vue_find(j, id) {
                    return Ok(Reply::Detail(vue_detail(j, instance)));
                }
                let ctx =
                    svelte_find(j, id).ok_or(format!("component {id} is no longer mounted"))?;
                Ok(Reply::Detail(svelte_detail(j, ctx, id)))
            }
            "edit" => {
                let id = need_id()?;
                let section = args.section.clone().ok_or("edit needs a `section`")?;
                let (path, value) = (path()?, need_value()?);
                let instance = vue_find(j, id).ok_or(
                    "only a mounted Vue component's props, setup state and data can be edited",
                )?;
                vue_edit(j, instance, &section, &path, j.value_of(&value))?;
                CHANGED.store(true, Ordering::Relaxed);
                Ok(Reply::Edited { edited: true })
            }
            "stores" => Ok(Reply::Stores(stores(j))),
            "store-edit" => {
                let store = args.store.clone().ok_or("store-edit needs a `store`")?;
                let section = args.section.clone().unwrap_or_else(|| "state".into());
                let (path, value) = (path()?, need_value()?);
                store_edit(j, &store, &section, &path, j.value_of(&value))?;
                CHANGED.store(true, Ordering::Relaxed);
                Ok(Reply::Edited { edited: true })
            }
            "owner" => {
                let node = args.node.ok_or("owner needs a `node`")? as u32;
                Ok(Reply::Owner(owner(j, node)))
            }
            other => Err(format!("unknown components op `{other}`; {OPS}")),
        }
    })
}
