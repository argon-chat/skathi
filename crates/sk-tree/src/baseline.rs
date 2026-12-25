//! Whose baseline the layout around it uses. A box that stands in for another one, culled
//! ([`crate::cull`]) or replayed ([`crate::cache`]), has the size of that one and no baseline.

use std::cell::RefCell;

use crate::idmap::IdMap;
use crate::inline::Level;
use crate::tree::{Node, Tree};

#[derive(Default)]
struct Sources {
    build: u64,
    /// By box, see [`sources`].
    of: IdMap<Option<[u32; 2]>>,
}

thread_local! {
    static SOURCES: RefCell<Sources> = RefCell::new(Sources::default());
}

/// Does anything outside the box follow its baseline: its own place, or the baseline of a box around
/// it?
pub(crate) fn is_used(t: &Tree, id: u32, node: &Node) -> bool {
    places(t, id, node) || sources(t, node.parent).is_some_and(|children| children.contains(&id))
}

/// The first and the last child with text in it of a box whose baseline is used: it has its own from
/// one of them.
pub(crate) fn sources(t: &Tree, id: u32) -> Option<[u32; 2]> {
    let node = t.node(id)?;
    let build = crate::render::layout_count();
    let known = SOURCES.with_borrow_mut(|sources| {
        if sources.build != build {
            sources.build = build;
            sources.of.clear();
        }
        sources.of.get(&id).copied()
    });
    known.unwrap_or_else(|| {
        let found = is_used(t, id, node)
            .then(|| {
                let with_text = |children: &mut dyn Iterator<Item = &u32>| {
                    children.copied().find(|&child| has_text(t, child))
                };
                let first = with_text(&mut node.children.iter())?;
                Some([first, with_text(&mut node.children.iter().rev())?])
            })
            .flatten();
        SOURCES.with_borrow_mut(|sources| sources.of.insert(id, found));
        found
    })
}

/// Does the box's position in its parent follow its baseline (a baseline-aligned flex or grid
/// item, or an item of a line)?
fn places(t: &Tree, id: u32, node: &Node) -> bool {
    if crate::inline::in_a_line(t, id, node) {
        return true;
    }
    let parent = t.node(node.parent).and_then(|n| n.computed.as_ref());
    // Across a column `baseline` is `start`.
    if parent.is_some_and(|cs| {
        cs.base.display == Some(gpui::Display::Flex)
            && matches!(
                cs.base.flex_direction,
                Some(gpui::FlexDirection::Column | gpui::FlexDirection::ColumnReverse)
            )
    }) {
        return false;
    }
    let own = node.computed.as_ref().and_then(|cs| cs.base.align_self);
    own.or(parent.and_then(|cs| cs.base.align_items)) == Some(gpui::AlignItems::Baseline)
}

/// Is there text in the box's own flow?
fn has_text(t: &Tree, id: u32) -> bool {
    let in_flow = matches!(
        crate::inline::level(t, id),
        Some(Level::Text | Level::Inline | Level::Atom | Level::Block)
    );
    let Some(node) = t.node(id).filter(|_| in_flow) else {
        return false;
    };
    let generated = |cs: &sk_css::ComputedStates| cs.before.is_some() || cs.after.is_some();
    !node.text.is_empty()
        || node.computed.as_ref().is_some_and(generated)
        || node.children.iter().any(|&child| has_text(t, child))
}
