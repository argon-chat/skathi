use crate::native_dom::node_by_id;
use crate::tree::{self, Tree};
use sk_runtime::host::global;
use sk_runtime::host_fn;
use sk_runtime::redjs::{glue, webapi::util::*};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;

#[derive(Default)]
pub(crate) struct Details {
    named: HashSet<u32>,
    pending: HashMap<u32, (u32, bool)>,
    serial: u32,
}

impl Details {
    pub fn forget(&mut self, id: u32) {
        self.named.remove(&id);
        self.pending.remove(&id);
    }
}

fn ancestors(t: &Tree, id: u32) -> impl Iterator<Item = u32> + '_ {
    std::iter::successors(Some(id), |&i| Some(t.node(i)?.parent).filter(|&p| p != 0)).take(4096)
}

fn conflict(t: &Tree, id: u32) -> Option<u32> {
    let name = t.prop(id, "name")?;
    let root = ancestors(t, id).last();
    t.details.named.iter().copied().find(|&other| {
        other != id && t.prop(other, "name") == Some(name) && ancestors(t, other).last() == root
    })
}

// Inserting or renaming an open member leaves the existing member open.
pub(crate) fn inserted(t: &Tree, child: u32) -> Vec<u32> {
    if t.details.named.len() < 2 {
        return Vec::new();
    }
    t.details
        .named
        .iter()
        .copied()
        .filter(|&id| ancestors(t, id).any(|p| p == child) && conflict(t, id).is_some())
        .collect()
}

#[derive(Default)]
pub(crate) struct Change {
    close: Option<u32>,
    task: Option<(u32, u32)>,
}

pub(crate) fn changed(t: &mut Tree, id: u32, key: u32, was_open: bool) -> Change {
    let mut change = Change::default();
    let open = t.prop(id, "open").is_some();
    let opening = t.name(key) == "open" && !was_open && open;
    if open && t.prop(id, "name").is_some_and(|s| !s.is_empty()) {
        t.details.named.insert(id);
        if let Some(other) = conflict(t, id) {
            change.close = Some(if opening { other } else { id });
        }
    } else {
        t.details.named.remove(&id);
    }
    if was_open != open {
        let d = &mut t.details;
        d.serial = d.serial.wrapping_add(1);
        let entry = d.pending.entry(id).or_insert((d.serial, was_open));
        entry.0 = d.serial;
        change.task = Some((id, d.serial));
    }
    change
}

pub(crate) unsafe fn set_open(g: *mut c_void, id: u32, open: bool) {
    // Use the reflected attribute so the mirror and MutationObserver see the same write.
    unsafe {
        let el = node_by_id(g, id);
        if is_cell(el) {
            let name = js_string(g, "open");
            if open {
                let _ = call(g, get(g, el, "setAttribute"), el, &[name, js_string(g, "")]);
            } else {
                let _ = call(g, get(g, el, "removeAttribute"), el, &[name]);
            }
        }
    }
}

pub(crate) unsafe fn apply(g: *mut c_void, change: Change) {
    unsafe {
        if let Some((id, serial)) = change.task {
            let timer = get(g, global(g), "setTimeout");
            let task = make_fn(g, "toggle", 2, deliver);
            let _ = call(
                g,
                timer,
                UNDEF,
                &[
                    task,
                    enc_f64(0.),
                    enc_f64(id.into()),
                    enc_f64(serial.into()),
                ],
            );
        }
        if let Some(id) = change.close {
            set_open(g, id, false);
        }
    }
}

host_fn!(fn deliver(g, args) {
    let id = args.arg(0).as_number().unwrap_or_default() as u32;
    let serial = args.arg(1).as_number().unwrap_or_default() as u32;
    let states = tree::with_tree(|t| {
        let &(current, old) = t.details.pending.get(&id)?;
        if serial != current { return None; }
        t.details.pending.remove(&id);
        Some((old, t.prop(id, "open").is_some()))
    });
    let Some((old, new)) = states else { return UNDEF };
    unsafe {
        let el = node_by_id(g, id);
        if !is_cell(el) { return UNDEF; }
        let init = new_object(g, NULL);
        let state = |open| js_string(g, if open { "open" } else { "closed" });
        define(g, init, "oldState", state(old), 0);
        define(g, init, "newState", state(new), 0);
        let ctor = get(g, global(g), "ToggleEvent");
        let params = [js_string(g, "toggle"), init];
        let mut event = UNDEF;
        if glue::rjs_construct(g, ctor, params.as_ptr(), 2, &mut event) == 0 && is_cell(event) {
            let _ = call(g, get(g, el, "dispatchEvent"), el, &[event]);
        }
    }
    UNDEF
});

unsafe fn toggle(g: *mut c_void, id: u32) {
    let open = tree::read_tree(|t| t.prop(id, "open").is_some());
    unsafe {
        set_open(g, id, !open);
    }
}

host_fn!(fn activate(g, args) {
    let id = args.arg(0).as_number().unwrap_or_default() as u32;
    if let Some((parent, _)) = tree::read_tree(|t| summary(t, id)) {
        unsafe { toggle(g, parent); }
    }
    UNDEF
});

pub(crate) fn summary(t: &Tree, id: u32) -> Option<(u32, bool)> {
    if !crate::render::summarizes_details(t, id) {
        return None;
    }
    let parent = t.node(id)?.parent;
    Some((parent, t.prop(parent, "open").is_some()))
}

pub(crate) fn default_summary(id: u32, open: bool) -> gpui::AnyElement {
    use gpui::prelude::*;
    gpui::div()
        .id(("details-summary", id))
        .tab_index(0)
        .role(gpui::Role::DisclosureTriangle)
        .aria_label("Details")
        .aria_expanded(open)
        .child("Details")
        .on_click(move |_, window, cx| {
            crate::render::js_wave_app(window, cx, || {
                sk_runtime::JsRuntime::with(|rt| unsafe { toggle(rt.raw(), id) });
                true
            });
        })
        .into_any_element()
}

pub(crate) fn install(rt: &sk_runtime::JsRuntime) {
    rt.register("__sk_activate_summary", 1, activate as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;
    use sk_runtime::JsRuntime;

    fn js(source: &str) -> String {
        JsRuntime::with(|rt| {
            let v = rt
                .ctx()
                .eval(source)
                .unwrap_or_else(|e| panic!("{source}: {e:?}"));
            rt.ctx().to_rust_string(v).unwrap()
        })
    }

    #[test]
    fn activation_script_and_exclusion_share_a_coalesced_toggle_task() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                crate::native_dom::install(rt);
                install(rt);
                rt.register("prop", 3, crate::sk_set_prop as *const c_void);
                rt.register("insert", 3, crate::sk_insert as *const c_void);
                rt.register("intern", 1, crate::sk_intern as *const c_void);
                rt.register("element", 1, crate::sk_create_element as *const c_void);
            });
            js(r#"
                globalThis.tasks = [];
                const originalTimer = globalThis.setTimeout;
                globalThis.setTimeout = (f, ms, ...args) => tasks.push(() => f(...args));
                globalThis.events = [];
                globalThis.nodes = {};
                __sk_set_node_lookup(id => nodes[id]);
                function add(tag, parent) {
                    const id = element(intern(tag));
                    nodes[id] = {
                        setAttribute(k,v) { prop(id, intern(k), v); },
                        removeAttribute(k) { prop(id, intern(k), null); },
                        dispatchEvent(e) {
                            if (e instanceof ToggleEvent && !e.bubbles && !e.cancelable) {
                                events.push([id, e.type, e.oldState, e.newState].join(':'));
                            }
                        },
                    };
                    if (parent) insert(id, parent, 0);
                    return id;
                }
                function drain() { tasks.splice(0).forEach(f => f()); return events.splice(0).join(','); }
                globalThis.root = add('div');
                globalThis.a = add('details', root);
                globalThis.b = add('details', root);
                globalThis.first = add('summary', a);
                globalThis.second = add('summary', a);
                nodes[a].setAttribute('name','g');
                nodes[b].setAttribute('name','g');
                __sk_activate_summary(second);
                ''"#);
            let id = |s: &str| js(s).parse::<u32>().unwrap();
            let (a, b, first, second) = (id("a"), id("b"), id("first"), id("second"));
            let open = |id| tree::read_tree(|t| t.prop(id, "open").is_some());
            assert!(!open(a));
            assert_eq!(js("drain()"), "");
            assert_eq!(js("__sk_activate_summary(first); events.length"), "0");
            assert!(open(a));
            assert_eq!(tree::read_tree(|t| summary(t, first)), Some((a, true)));
            assert_eq!(tree::read_tree(|t| summary(t, second)), None);
            assert_eq!(js("drain()"), format!("{a}:toggle:closed:open"));
            assert_eq!(js("nodes[a].removeAttribute('open'); nodes[a].setAttribute('open','false'); drain()"), format!("{a}:toggle:open:open"));
            assert_eq!(
                js("nodes[b].setAttribute('open',''); drain()"),
                format!("{b}:toggle:closed:open,{a}:toggle:open:closed")
            );
            assert!(!open(a) && open(b));
            assert_eq!(
                js("nodes[b].removeAttribute('open'); drain()"),
                format!("{b}:toggle:open:closed")
            );
            js("nodes[a].setAttribute('open',''); globalThis.c = add('details'); nodes[c].setAttribute('name','g'); nodes[c].setAttribute('open',''); ''");
            let c = id("c");
            assert!(open(a) && open(c));
            js("insert(c,root,0); ''");
            assert!(open(a) && !open(c));
            js("nodes[b].setAttribute('name','other'); nodes[b].setAttribute('open',''); ''");
            assert!(open(a) && open(b));
            js("nodes[b].setAttribute('name','g'); ''");
            assert!(open(a) && !open(b));
            js("__sk_activate_summary(first); globalThis.setTimeout = originalTimer; ''");
            assert!(!open(a));
        });
    }
}
