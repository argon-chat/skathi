//! Tells the debugger before script changes a node it watches, while the tree is still as it was.

use crate::tree::{self, Kind, Tree};
use std::cell::{Cell, RefCell};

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
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static WATCHES: RefCell<Vec<Watch>> = const { RefCell::new(Vec::new()) };
    static CALLBACKS: Cell<Option<Callbacks>> = const { Cell::new(None) };
}

/// Replaces what is watched.
pub fn set(watches: Vec<Watch>, callbacks: Callbacks) {
    ON.set(!watches.is_empty());
    CALLBACKS.set(Some(callbacks));
    WATCHES.set(watches);
}

pub(crate) enum Change<'a> {
    Insert { child: u32, parent: u32 },
    Remove(u32),
    Text(u32, &'a str),
    ElementText(u32, &'a str),
    Attribute(u32, &'a str, Option<&'a str>),
    Property(u32, u32, Option<&'a str>),
    Style(u32),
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
            Change::Attribute(id, ..) | Change::Property(id, ..) | Change::Style(id),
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
        };
        let watch = Watch {
            number: 7,
            node,
            part,
        };
        set(vec![watch], callbacks);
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
