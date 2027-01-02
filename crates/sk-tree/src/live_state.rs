//! The interaction state a script's selector query reads.
//!
//! `el.matches(":hover")` filters by the state the element is in NOW, which the cascade cannot answer
//! (it sorts `:hover` rules into gpui's state ladder; gpui picks the rung at paint time). A query goes
//! through [`LiveRef`], the matcher's view of a node with live state read from what the painter
//! reads. Every window answers for its own nodes; a `:focus-visible` text field always shows focus,
//! as in Chromium.

use std::cell::Cell;
use std::collections::HashSet;

use gpui::Window;
use sk_css::{Interaction, MatchDom};

use crate::tree::{self, NodeRef, Tree};
use crate::windows;

#[derive(Default)]
pub(crate) struct LiveStates {
    focused: Vec<(u32, bool)>,
    focus_within: HashSet<u32>,
    active: HashSet<u32>,
}

impl LiveStates {
    pub(crate) fn take(t: &Tree) -> Self {
        let mut windows_now: Vec<(u32, u32, bool, Option<u32>)> = Vec::new();
        windows::each(|_, w| {
            windows_now.push((w.painted_root, w.focused_node, w.keyboard_input, w.active))
        });
        let mut live = LiveStates::default();
        for (root, focused, keyboard, active) in windows_now {
            if focused != 0 && t.node(focused).is_some() {
                live.focused
                    .push((focused, keyboard || is_text_field(t, focused)));
                chain(t, focused, root, &mut live.focus_within);
            }
            if let Some(target) = active.filter(|&id| t.node(id).is_some()) {
                chain(t, target, root, &mut live.active);
            }
        }
        live
    }

    fn answer(&self, id: u32, state: Interaction) -> bool {
        match state {
            Interaction::Hover => tree::is_hovered(id),
            _ if tree::forced(id, state) => true,
            Interaction::Active => self.active.contains(&id),
            Interaction::Focus => self.focused.iter().any(|&(f, _)| f == id),
            Interaction::FocusVisible => {
                self.focused.iter().any(|&(f, visible)| f == id && visible)
            }
            Interaction::FocusWithin => self.focus_within.contains(&id),
            Interaction::Checked | Interaction::Disabled => false,
        }
    }
}

/// Every `(element, state)` that holds, sorted.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct HeldStates(Vec<(u32, u8)>);

impl HeldStates {
    pub(crate) fn take(t: &Tree) -> Self {
        let mut held = Vec::new();
        tree::each_hovered(|id| held.push((id, Interaction::Hover as u8)));
        for id in tree::forced_nodes() {
            let bits = tree::forced_bits(id);
            held.extend((0..8).filter(|b| bits & (1 << b) != 0).map(|b| (id, b)));
        }
        let mut chain = |from: u32, root: u32, state: Interaction| {
            each_above(t, from, root, |at| {
                held.push((at, state as u8));
                false
            });
        };
        let mut focused = Vec::new();
        windows::each(|_, w| {
            let focused_in = match w.focused_node {
                0 => w.focus_stays_in,
                id => id,
            };
            chain(focused_in, w.painted_root, Interaction::FocusWithin);
            chain(w.active.unwrap_or(0), w.painted_root, Interaction::Active);
            focused.push((w.focused_node, w.keyboard_input));
        });
        for (id, keyboard) in focused {
            if t.node(id).is_some() {
                held.push((id, Interaction::Focus as u8));
                if keyboard || is_text_field(t, id) {
                    held.push((id, Interaction::FocusVisible as u8));
                }
            }
        }
        held.sort_unstable();
        held.dedup();
        HeldStates(held)
    }

    pub(crate) fn holds(&self, id: u32, state: Interaction) -> bool {
        self.0.binary_search(&(id, state as u8)).is_ok()
    }

    /// What holds in only one of the two.
    pub(crate) fn moved<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = (u32, u8)> + 'a {
        let only = |a: &'a Self, b: &'a Self| {
            let gone = move |state: &&(u32, u8)| b.0.binary_search(*state).is_err();
            a.0.iter().filter(gone).copied()
        };
        only(self, other).chain(only(other, self))
    }
}

/// `id` and the boxes above it in the window that paints `root`, until `found` says so.
fn each_above(t: &Tree, id: u32, root: u32, mut found: impl FnMut(u32) -> bool) -> bool {
    let mut at = id;
    // A tree is a tree, but a corrupt parent chain must not hang a query.
    for _ in 0..4096 {
        let Some(n) = t.node(at) else { return false };
        if found(at) {
            return true;
        }
        if at == root {
            return false;
        }
        at = n.parent;
    }
    false
}

pub(crate) fn active_holds(t: &Tree, anchor: u32) -> bool {
    let mut holds = tree::forced(anchor, Interaction::Active);
    windows::each(|_, w| {
        holds |= each_above(t, w.active.unwrap_or(0), w.painted_root, |at| at == anchor);
    });
    holds
}

/// Whether `state` holds for `id` between frames.
pub(crate) fn holds(t: &Tree, id: u32, state: Interaction) -> bool {
    match state {
        Interaction::Hover => tree::is_hovered(id),
        Interaction::Active => active_holds(t, id),
        _ => focus_holds(t, id, state),
    }
}

pub(crate) fn set_active(window: &Window, target: Option<u32>) {
    let (old, root) = windows::here(window, |w| {
        w.press_cancelled = false;
        (std::mem::replace(&mut w.active, target), w.painted_root)
    });
    press_moved(old, target, root);
}

/// Ends the press while the button is still down.
pub(crate) fn cancel_active(window: &Window) {
    set_active(window, None);
    windows::here(window, |w| w.press_cancelled = true);
}

pub(crate) fn press_moved(old: Option<u32>, target: Option<u32>, root: u32) {
    if old != target {
        tree::with_tree(|t| {
            for id in [old, target].into_iter().flatten() {
                t.mark_custom_path(id, root, Interaction::Active);
                t.touch_active_watchers(id, root);
            }
        });
    }
}

/// `id` leaves the document from under `parent`: a press in it stays with the boxes around it, as in
/// Chromium, and ends for them when the button is released. None of them is in a window whose root
/// leaves too.
pub(crate) fn press_leaves(t: &Tree, id: u32, parent: u32) {
    windows::each(|_, w| {
        if w.active
            .is_some_and(|active| each_above(t, active, 0, |at| at == id))
        {
            let root_leaves = each_above(t, w.painted_root, 0, |at| at == id);
            w.active = Some(parent).filter(|&p| p != 0 && !root_leaves);
        }
    });
}

thread_local! {
    /// The focused node and modality gpui paints this frame, and the root of the window it paints,
    /// read when a window's build starts: the window's slot catches up only in gpui's focus
    /// observers, which run after the draw.
    static DRAWN_FOCUS: Cell<(u32, bool, u32)> = const { Cell::new((0, false, 0)) };
}

pub(crate) fn begin_draw(focused: Option<u32>, window: &Window) {
    let root = windows::root_of(windows::key(window));
    let keyboard = window.last_input_was_keyboard();
    DRAWN_FOCUS.with(|c| c.set((focused.unwrap_or(0), keyboard, root)));
}

/// Whether `anchor` is in a focus state in the frame being drawn, for ancestor-focus rules.
pub(crate) fn drawn_focus_holds(t: &Tree, anchor: u32, state: Interaction) -> bool {
    if tree::forced(anchor, state) {
        return true;
    }
    let (focused, keyboard, root) = DRAWN_FOCUS.with(Cell::get);
    focus_state(t, focused, keyboard, root, anchor, state)
}

/// [`drawn_focus_holds`] between frames, from the windows' slots.
pub(crate) fn focus_holds(t: &Tree, anchor: u32, state: Interaction) -> bool {
    if tree::forced(anchor, state) {
        return true;
    }
    let mut focused: Vec<(u32, bool, u32)> = Vec::new();
    windows::each(|_, w| {
        if w.focused_node != 0 {
            focused.push((w.focused_node, w.keyboard_input, w.painted_root));
        }
    });
    focused
        .into_iter()
        .any(|(f, keyboard, root)| focus_state(t, f, keyboard, root, anchor, state))
}

fn focus_state(
    t: &Tree,
    focused: u32,
    keyboard: bool,
    root: u32,
    anchor: u32,
    state: Interaction,
) -> bool {
    if focused == 0 {
        return false;
    }
    match state {
        Interaction::Focus => focused == anchor,
        Interaction::FocusVisible => focused == anchor && (keyboard || is_text_field(t, focused)),
        Interaction::FocusWithin => each_above(t, focused, root, |at| at == anchor),
        Interaction::Hover | Interaction::Active | Interaction::Checked | Interaction::Disabled => {
            false
        }
    }
}

fn chain(t: &Tree, id: u32, root: u32, out: &mut HashSet<u32>) {
    each_above(t, id, root, |at| {
        out.insert(at);
        false
    });
}

/// A text field: Chromium matches `:focus-visible` on it whatever moved the focus there, a click
/// included, because typing goes into it (`HTMLInputElement::MayTriggerVirtualKeyboard`).
pub(crate) fn is_text_field(t: &Tree, id: u32) -> bool {
    let Some(node) = t.node(id) else { return false };
    match t.name(node.tag) {
        "textarea" => true,
        "input" => {
            let kind = t
                .prop(id, "type")
                .unwrap_or("text")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                kind.as_str(),
                "hidden"
                    | "checkbox"
                    | "radio"
                    | "range"
                    | "color"
                    | "file"
                    | "submit"
                    | "image"
                    | "reset"
                    | "button"
            )
        }
        _ => false,
    }
}

pub(crate) fn note_modality(window: &Window) {
    let keyboard = window.last_input_was_keyboard();
    let changed = windows::here(window, |w| {
        (std::mem::replace(&mut w.keyboard_input, keyboard) != keyboard).then_some(w.focused_node)
    });
    if let Some(id) = changed.filter(|id| *id != 0) {
        tree::with_tree(|t| t.touch_focus_watchers(id, id));
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LiveRef<'t> {
    pub(crate) node: NodeRef<'t>,
    pub(crate) live: &'t LiveStates,
}

impl<'t> LiveRef<'t> {
    pub(crate) fn new(tree: &'t Tree, id: u32, live: &'t LiveStates) -> Self {
        LiveRef {
            node: NodeRef { tree, id },
            live,
        }
    }

    fn wrap(&self, node: NodeRef<'t>) -> Self {
        LiveRef {
            node,
            live: self.live,
        }
    }
}

impl<'t> MatchDom for LiveRef<'t> {
    const LIVE_STATE: bool = true;

    fn interaction(&self, state: Interaction) -> Option<bool> {
        Some(self.live.answer(self.node.id, state))
    }
    fn key(&self) -> u64 {
        self.node.key()
    }
    fn parent(&self) -> Option<Self> {
        self.node.parent().map(|n| self.wrap(n))
    }
    fn prev_sibling(&self) -> Option<Self> {
        self.node.prev_sibling().map(|n| self.wrap(n))
    }
    fn next_sibling(&self) -> Option<Self> {
        self.node.next_sibling().map(|n| self.wrap(n))
    }
    fn has_tag(&self, name: &str) -> bool {
        self.node.has_tag(name)
    }
    fn tag_eq(&self, other: &Self) -> bool {
        self.node.tag_eq(&other.node)
    }
    fn has_class(&self, name: &str) -> bool {
        self.node.has_class(name)
    }
    fn tag_name(&self) -> &str {
        self.node.tag_name()
    }
    fn each_class(&self, f: &mut dyn FnMut(&str)) {
        self.node.each_class(f)
    }
    fn has_scope(&self, name: &str) -> bool {
        self.node.has_scope(name)
    }
    fn disabled(&self, watched: bool) -> bool {
        self.node.disabled(watched)
    }
    fn attr(&self, name: &str) -> Option<&str> {
        self.node.attr(name)
    }
    fn is_empty(&self) -> bool {
        self.node.is_empty()
    }
    fn is_root(&self) -> bool {
        self.node.is_root()
    }
    fn each_child(&self, f: &mut dyn FnMut(Self)) {
        let live = self.live;
        self.node.each_child(&mut |n| f(LiveRef { node: n, live }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{self, QueryMode};

    fn page() -> [u32; 6] {
        let ids = tree::with_tree(|t| {
            let root = t.create_root();
            let (div, button, input) = (t.intern("div"), t.intern("button"), t.intern("input"));
            let nav = t.create_element(div);
            let b = t.create_element(button);
            let i = t.create_element(input);
            let side = t.create_element(div);
            let field = t.create_element(input);
            t.insert(nav, root, 0);
            t.insert(b, nav, 0);
            t.insert(i, nav, 0);
            t.insert(side, root, 0);
            t.insert(field, side, 0);
            let kind = t.intern("type");
            t.set_prop(field, kind, Some("checkbox".into()));
            [root, nav, b, i, side, field]
        });
        windows::set_primary(1);
        windows::set_painted_root(2, ids[4]);
        ids
    }

    fn q(sel: &str, root: u32) -> Vec<u32> {
        dom::query(sel, root, QueryMode::Descendants).unwrap()
    }

    fn is(sel: &str, id: u32) -> bool {
        !dom::query(sel, id, QueryMode::SelfOnly).unwrap().is_empty()
    }

    #[test]
    fn lang_changes_restyle_descendants_even_when_the_font_language_stays_the_same() {
        tree::set_stylesheet(
            "button:lang(en-x-first) { opacity: .4 } :root:lang(en-x-first) button { flex-grow: 2 }"
                .into(),
        );
        let [root, nav, button, ..] = page();
        let set = |id, value: Option<&str>| {
            tree::with_tree(|t| {
                let key = t.intern("lang");
                t.set_prop(id, key, value.map(str::to_owned));
            });
        };
        let check = |inherited: bool, on_root: bool| {
            assert_eq!(is(":lang(en-x-first)", button), inherited);
            let closest = dom::query(":lang(en-x-first)", button, QueryMode::Closest).unwrap();
            let expected = inherited.then_some(button).or(on_root.then_some(root));
            assert_eq!(closest.first().copied(), expected);
            tree::flush_pending_style();
            tree::read_tree(|t| {
                let style = &t.node(button).unwrap().computed.as_ref().unwrap().base;
                assert_eq!(style.opacity, inherited.then_some(0.4));
                assert_eq!(style.flex_grow, on_root.then_some(2.0));
            });
        };
        check(false, false);
        set(root, Some("EN-x-first"));
        check(true, true);
        set(root, Some("en-x-second"));
        check(false, false);
        set(nav, Some("en-x-first"));
        check(true, false);
        set(nav, Some(""));
        set(root, Some("en-x-first"));
        check(false, true);
        set(nav, None);
        check(true, true);
        set(root, None);
        check(false, false);
    }

    #[test]
    fn an_unknown_type_is_a_text_field_and_a_control_type_is_not() {
        tree::with_tree(|t| {
            let (input, kind) = (t.intern("input"), t.intern("type"));
            for (value, text) in [
                (None, true),
                (Some("Week"), true),
                (Some("bogus"), true),
                (Some(" checkbox "), false),
                (Some("hidden"), false),
            ] {
                let id = t.create_element(input);
                t.set_prop(id, kind, value.map(Into::into));
                assert_eq!(is_text_field(t, id), text, "{value:?}");
            }
        });
    }

    #[test]
    fn focus_and_focus_visible_follow_the_window_and_its_last_input() {
        let [root, nav, button, input, side, field] = page();
        assert!(q(":focus, :focus-visible, :focus-within", root).is_empty());
        windows::of(1, |w| (w.focused_node, w.keyboard_input) = (button, false));
        assert_eq!(q(":focus", root), vec![button]);
        assert!(
            q(":focus-visible", root).is_empty(),
            "a click shows no focus on a button"
        );
        assert_eq!(q(":focus-within", root), vec![nav, button]);
        assert!(
            is(":focus-within", root),
            "up to the root the primary window paints"
        );
        assert_eq!(q("button:not(:focus-visible)", root), vec![button]);
        windows::of(1, |w| w.keyboard_input = true);
        assert_eq!(q(":focus-visible", root), vec![button]);
        windows::of(1, |w| (w.focused_node, w.keyboard_input) = (input, false));
        assert_eq!(q(":focus-visible", root), vec![input]);
        windows::of(1, |w| w.focused_node = 0);
        windows::of(2, |w| (w.focused_node, w.keyboard_input) = (field, false));
        assert_eq!(q(":focus", root), vec![field]);
        assert!(q(":focus-visible", root).is_empty());
        assert_eq!(q(":focus-within", root), vec![side, field]);
        assert!(!is(":focus-within", root));
        windows::of(2, |w| w.keyboard_input = true);
        assert_eq!(q(":focus-visible", root), vec![field]);
    }

    #[test]
    fn hover_and_active_are_the_pointer_path_and_the_press() {
        let [root, nav, button, input, side, field] = page();
        tree::note_hover(nav, true);
        tree::note_hover(button, true);
        assert_eq!(q(":hover", root), vec![nav, button]);
        assert_eq!(q("button:hover, :hover > button", root), vec![button]);
        assert_eq!(q(":hover + input", root), vec![input]);
        assert!(q(":active", root).is_empty());
        windows::of(1, |w| w.active = Some(button));
        assert_eq!(q(":active", root), vec![nav, button]);
        assert!(is(":active", root));
        windows::of(1, |w| w.active = None);
        windows::of(2, |w| w.active = Some(field));
        assert_eq!(q(":active", root), vec![side, field]);
        assert!(!is(":active", root));
    }
}
