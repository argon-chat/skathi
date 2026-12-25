//! Tells the debugger before script changes a node it watches, while the tree is still as it was.

use crate::tree::{self, Kind, Tree};
use sk_runtime::host_fn;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;
use sk_runtime::JsRuntime;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;

/// What of a node is watched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Its child nodes and their text.
    Children,
    Attributes,
    /// That it leaves its parent, or the document along with an ancestor.
    Removal,
}

#[derive(Clone, Debug)]
pub struct Watch {
    /// What the callbacks name it by.
    pub number: u32,
    pub node: u32,
    pub part: Part,
}

#[derive(Clone, Copy)]
pub struct Callbacks {
    /// Script is about to change the node; `attribute` is which, for one. The tree is not borrowed.
    pub reached: fn(number: u32, attribute: Option<&str>),
    /// The node is being freed and its id may name another one next. The tree is borrowed.
    pub freed: fn(number: u32),
    /// Script is about to change something, for the first time since [`changed`] was asked.
    pub changes: fn(),
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static LOOKOUT: Cell<bool> = const { Cell::new(false) };
    static CHANGED: Cell<bool> = const { Cell::new(false) };
    static WATCHES: RefCell<Vec<Watch>> = const { RefCell::new(Vec::new()) };
    static CALLBACKS: Cell<Option<Callbacks>> = const { Cell::new(None) };
    /// `(context, object)` of `__sk_dom_watch`.
    static STATE: Cell<(usize, u64)> = const { Cell::new((0, UNDEF)) };
}

/// Whether the tree has changed since the last call, as far as `set` was told to look out for that.
pub fn changed() -> bool {
    CHANGED.take()
}

/// Replaces what is watched. `lookout`: any change is told.
pub fn set(watches: Vec<Watch>, lookout: bool, callbacks: Callbacks) {
    ON.set(!watches.is_empty() || lookout);
    LOOKOUT.set(lookout);
    CALLBACKS.set(Some(callbacks));
    WATCHES.set(watches);
    JsRuntime::try_with(|rt| tell_runtime(rt.raw()));
}

/// Script reads whether anything is watched as `on` of this object, which costs it no call.
fn tell_runtime(g: *mut c_void) {
    if let (ctx, state) = STATE.get()
        && ctx == g as usize
        && is_cell(state)
    {
        // SAFETY: the object is protected, and of the context that runs on this thread.
        unsafe {
            let on = atom(g, "on");
            glue::rjs_set(g, state, on, enc_bool(ON.get()));
            glue::rjs_atom_free(g, on);
        }
    }
}

host_fn!(fn dom_watch(g, args) {
    let state = args.arg(0).0;
    let (ctx, old) = STATE.replace((g as usize, state));
    unsafe {
        if is_cell(state) {
            redjs_protect(g, state);
        }
        if is_cell(old) && ctx == g as usize {
            redjs_unprotect(g, old);
        }
    }
    tell_runtime(g);
    UNDEF
});

host_fn!(fn dom_removing(_g, args) {
    before(Change::Remove(crate::arg_id(args.arg(0))));
    UNDEF
});

pub(crate) fn install(rt: &JsRuntime) {
    rt.register("__sk_dom_watch", 1, dom_watch as *const c_void);
    rt.register("__sk_dom_removing", 1, dom_removing as *const c_void);
}

pub(crate) enum Change<'a> {
    Insert {
        child: u32,
        parent: u32,
    },
    Remove(u32),
    Text(u32, &'a str),
    ElementText(u32, &'a str),
    Attribute(u32, &'a str, Option<&'a str>),
    Property(u32, u32, Option<&'a str>),
    /// Inline style that gets another value.
    Style(u32),
    Declaration(u32, u32, &'a str),
}

#[inline]
pub(crate) fn watching() -> bool {
    ON.get()
}

#[inline]
pub(crate) fn before(change: Change) {
    if ON.get() {
        announce(change);
    }
}

#[inline]
pub(crate) fn freed(id: u32) {
    if ON.get() {
        forget(id);
    }
}

#[cold]
fn announce(change: Change) {
    if LOOKOUT.get() && !CHANGED.replace(true) {
        if let Some(callbacks) = CALLBACKS.get() {
            (callbacks.changes)();
        }
    }
    let found = tree::read_tree(|t| {
        let attribute = attribute(t, &change);
        let hit = WATCHES.with_borrow(|all| {
            let hit = all
                .iter()
                .find(|watch| hits(t, watch, &change, attribute.is_some()));
            hit.map(|watch| watch.number)
        });
        Some((hit?, attribute))
    });
    if let (Some((number, attribute)), Some(callbacks)) = (found, CALLBACKS.get()) {
        (callbacks.reached)(number, attribute.as_deref());
    }
}

#[cold]
fn forget(id: u32) {
    let gone: Vec<u32> = WATCHES.with_borrow_mut(|all| {
        let gone = all.extract_if(.., |watch| watch.node == id);
        gone.map(|watch| watch.number).collect()
    });
    if let Some(callbacks) = CALLBACKS.get() {
        for number in gone {
            (callbacks.freed)(number);
        }
    }
}

/// The attribute that gets another value.
fn attribute(t: &Tree, change: &Change) -> Option<String> {
    let (id, name, value) = match change {
        Change::Attribute(id, name, value) => (*id, *name, *value),
        Change::Property(id, key, value) => (*id, t.name(*key), *value),
        Change::Style(_) => return Some("style".into()),
        Change::Declaration(id, key, value) => {
            let mut all = t.node(*id)?.style.iter();
            let now = all.find(|(name, _)| name == key).map(|(_, now)| &**now);
            return (now.unwrap_or_default() != *value).then(|| "style".into());
        }
        _ => return None,
    };
    // The runtime keeps state of its own under names no attribute can have.
    let same = match name {
        "class" => t.node(id)?.class_attr == value.unwrap_or_default(),
        _ => name.starts_with(':') || t.prop(id, name) == value,
    };
    (!same).then(|| name.to_owned())
}

fn parent_of(t: &Tree, id: u32) -> u32 {
    t.node(id).map_or(0, |node| node.parent)
}

/// The element whose child a node under `parent` is: an anchor only groups.
fn owner(t: &Tree, mut parent: u32) -> u32 {
    while let Some(node) = t.node(parent).filter(|node| node.kind == Kind::Anchor) {
        parent = node.parent;
    }
    parent
}

/// Whether `id` is `of` or above it.
fn holds(t: &Tree, id: u32, of: u32) -> bool {
    let mut at = of;
    while at != 0 && at != id {
        at = parent_of(t, at);
    }
    at != 0
}

/// A node nobody sees: what a renderer marks a place with.
fn is_mark(t: &Tree, id: u32) -> bool {
    t.node(id).is_none_or(|node| match node.kind {
        Kind::Element => false,
        Kind::Text => node.text.is_empty(),
        Kind::Anchor => node.children.is_empty(),
    })
}

fn hits(t: &Tree, watch: &Watch, change: &Change, attribute: bool) -> bool {
    let node = watch.node;
    let attached = |id| crate::devtools::attached(t, id);
    match (watch.part, change) {
        (
            Part::Attributes,
            Change::Attribute(id, ..)
            | Change::Property(id, ..)
            | Change::Style(id)
            | Change::Declaration(id, ..),
        ) => attribute && *id == node,
        (Part::Children, Change::Insert { child, parent }) => {
            let from = parent_of(t, *child);
            !is_mark(t, *child)
                && (owner(t, *parent) == node || (from != 0 && owner(t, from) == node))
        }
        (Part::Children, Change::Remove(id)) => {
            !is_mark(t, *id) && owner(t, parent_of(t, *id)) == node
        }
        (Part::Children, Change::Text(id, text)) => {
            owner(t, parent_of(t, *id)) == node && t.node(*id).is_some_and(|n| n.text != *text)
        }
        (Part::Children, Change::ElementText(id, text)) => {
            let differs = |n: &tree::Node| n.text != *text || !n.children.is_empty();
            *id == node && t.node(*id).is_some_and(differs)
        }
        (Part::Removal, Change::Insert { child, parent }) if *child == node => {
            let from = parent_of(t, node);
            from != 0 && from != *parent
        }
        (Part::Removal, Change::Insert { child, parent }) => {
            holds(t, *child, node) && attached(*child) && !attached(*parent)
        }
        (Part::Removal, Change::Remove(id)) => {
            holds(t, *id, node) && (attached(*id) || (*id == node && parent_of(t, node) != 0))
        }
        (Part::Removal, Change::ElementText(id, _)) => *id != node && holds(t, *id, node),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree::with_tree;

    thread_local! {
        static SEEN: RefCell<Vec<(u32, Option<String>)>> = const { RefCell::new(Vec::new()) };
        static GONE: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    }

    fn watch(node: u32, part: Part) {
        let callbacks = Callbacks {
            reached: |number, attribute| {
                // The debugger reads the tree here.
                with_tree(|t| t.node(1).is_some());
                SEEN.with_borrow_mut(|seen| seen.push((number, attribute.map(str::to_owned))));
            },
            freed: |number| GONE.with_borrow_mut(|gone| gone.push(number)),
            changes: || {},
        };
        let watch = Watch {
            number: 7,
            node,
            part,
        };
        set(vec![watch], false, callbacks);
    }
    fn seen(change: Change) -> bool {
        before(change);
        !SEEN.take().is_empty()
    }

    /// `root > section > [anchor > span] + p`, and a loose `box`.
    fn tree() -> [u32; 6] {
        with_tree(|t| {
            let root = t.create_root();
            let tag = t.intern("div");
            let [section, span, p, out] = [(); 4].map(|()| t.create_element(tag));
            let anchor = t.create_anchor();
            t.insert(section, root, 0);
            t.insert(anchor, section, 0);
            t.insert(span, anchor, 0);
            t.insert(p, section, 0);
            [root, section, anchor, span, p, out]
        })
    }

    #[test]
    fn the_children_of_an_element_are_those_a_person_sees() {
        let [_, section, anchor, span, p, out] = tree();
        let [mark, text] = with_tree(|t| [t.create_anchor(), t.create_text()]);
        watch(section, Part::Children);
        let into = |child, parent| Change::Insert { child, parent };
        assert!(seen(into(out, section)));
        assert!(seen(into(out, anchor)));
        assert!(seen(into(p, out)));
        assert!(seen(Change::Remove(span)));
        assert!(!seen(into(mark, section)));
        assert!(!seen(into(text, section)));
        assert!(!seen(into(out, p)));
        assert!(!seen(Change::ElementText(p, "x")));
        with_tree(|t| t.insert(text, section, 0));
        assert!(!seen(Change::Text(text, "")));
        assert!(seen(Change::Text(text, "a")));
    }

    #[test]
    fn a_node_is_removed_with_what_it_is_in_and_not_by_a_move_among_its_siblings() {
        let [root, section, _, span, p, out] = tree();
        watch(p, Part::Removal);
        let into = |child, parent| Change::Insert { child, parent };
        assert!(!seen(into(p, section)));
        assert!(seen(into(p, root)));
        assert!(seen(into(section, out)));
        assert!(!seen(into(section, root)));
        assert!(seen(Change::Remove(section)));
        assert!(!seen(Change::Remove(span)));
        with_tree(|t| t.insert(section, out, 0));
        assert!(!seen(Change::Remove(out)));
    }

    #[test]
    fn an_attribute_that_keeps_its_value_does_not_count() {
        let [_, section, _, _, p, _] = tree();
        let title = with_tree(|t| {
            let title = t.intern("title");
            t.set_class(p, "a");
            t.set_prop(p, title, Some("x".into()));
            title
        });
        watch(p, Part::Attributes);
        assert!(!seen(Change::Attribute(p, "class", Some("a"))));
        assert!(!seen(Change::Property(p, title, Some("x"))));
        assert!(!seen(Change::Property(section, title, Some("y"))));
        before(Change::Property(p, title, None));
        assert_eq!(SEEN.take(), [(7, Some("title".to_owned()))]);
    }

    #[test]
    fn a_freed_node_is_watched_no_more() {
        let [_, section, _, _, p, _] = tree();
        watch(p, Part::Children);
        with_tree(|t| t.remove(section));
        assert_eq!(GONE.take(), [7]);
        assert!(!seen(Change::ElementText(p, "x")));
    }
}
