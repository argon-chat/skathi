//! Scroll and view timelines: which boxes an animation's `animation-timeline` stands for, where
//! they lie, and the scroll position to paint.
//!
//! A frame draws the values of the scroll position it draws. The boxes are measured after each
//! layout ([`after_layout`]) and the position is read right before every build ([`sample`]), so a
//! scroll alone costs no layout and no cascade. A layout that moves a timeline's range is followed
//! by one more in the same frame, as the specification allows; what that one moves waits for the
//! next frame, so a range that depends on its own animation cannot hold the frame up.
//!
//! Nothing here runs while no animation has such a timeline.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use sk_css::timeline::{
    AnimationTimeline, Declared, ScriptTimeline, Scroller, TimelineAxis, TimelineGeometry,
    TimelineSample, ViewGeometry, ViewInset,
};
use sk_css::{Attachment, Moved, ScrollKey};

use crate::tree::{self, Tree};
use crate::{render, scroll, sticky, windows};

/// Frames in a row that may each move a timeline's range for the next one. A layout that depends on
/// what the animation does to it then keeps the range it was drawn with, until the page changes or
/// the box scrolls.
const MAX_CHASE: u32 = 8;

/// The boxes a timeline is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Source {
    scroller: u32,
    horizontal: bool,
    /// A view timeline's subject and its insets.
    subject: Option<(u32, ViewInset)>,
}

struct Binding {
    key: ScrollKey,
    source: Option<Source>,
    geometry: Option<TimelineGeometry>,
    /// Where the scroller was at the last sample.
    position: Option<f64>,
    /// Frames in a row that left the range elsewhere than they drew it, [`MAX_CHASE`] to hold it.
    chased: u32,
}

impl Binding {
    fn release(&mut self) {
        self.chased = self.chased.min(MAX_CHASE - 1);
    }
}

#[derive(Default)]
struct Bindings {
    list: Vec<Binding>,
    /// The animator's and the tree's revisions `list` was resolved at.
    at: Option<(u64, u64)>,
}

thread_local! {
    static BINDINGS: RefCell<Bindings> = RefCell::default();
    /// [`render::layout_count`] when the boxes were last measured.
    static MEASURED_AT: Cell<u64> = const { Cell::new(u64::MAX) };
    /// Nodes painted differently since the last build or replay.
    static MOVED: RefCell<HashSet<u32>> = RefCell::default();
    /// Nodes laid out differently since the last frame on screen.
    static REFLOWED: RefCell<HashSet<u32>> = RefCell::default();
}

pub(crate) fn active() -> bool {
    tree::any_scroll_driven()
}

/// Whether a layout has gone by unmeasured.
pub(crate) fn unmeasured() -> bool {
    active() && MEASURED_AT.get() != render::layout_count()
}

pub(crate) fn take_moved() -> HashSet<u32> {
    MOVED.take()
}

/// Adds the nodes whose layout the scroll has changed since the last frame on screen.
pub(crate) fn reflowed(out: &mut HashSet<u32>) {
    REFLOWED.with_borrow(|set| out.extend(set));
}

pub(crate) fn forget_reflowed() {
    REFLOWED.with_borrow_mut(HashSet::clear);
}

/// The nearest scroll container of `id`, and whether a `position: fixed` box between them keeps
/// `id` from scrolling with it.
fn container_of(t: &Tree, id: u32) -> (u32, bool) {
    let root = root_of(t, id);
    let mut cur = id;
    for _ in 0..4096 {
        let Some(node) = t.node(cur) else { break };
        let style = node.computed.as_ref();
        if style.is_some_and(|cs| cs.extras.fixed == Some(true)) {
            return (root, true);
        }
        cur = node.parent;
        if cur == root || cur == 0 {
            break;
        }
        if t.node(cur)
            .and_then(|n| n.computed.as_ref())
            .is_some_and(sticky::scroll_container)
        {
            return (cur, false);
        }
    }
    (root, false)
}

fn root_of(t: &Tree, id: u32) -> u32 {
    match windows::root_of(windows::window_of_node_in(t, id)) {
        0 => t.root,
        root => root,
    }
}

fn view_of(t: &Tree, subject: u32, axis: TimelineAxis, inset: ViewInset) -> Option<Source> {
    let (scroller, fixed) = container_of(t, subject);
    (!fixed && scroller != subject).then_some(Source {
        scroller,
        horizontal: axis.horizontal(),
        subject: Some((subject, inset)),
    })
}

fn resolve(t: &Tree, node: u32, timeline: &AnimationTimeline) -> Option<Source> {
    let scroll = |scroller: u32, axis: TimelineAxis| {
        Some(Source {
            scroller,
            horizontal: axis.horizontal(),
            subject: None,
        })
    };
    match timeline {
        AnimationTimeline::Auto | AnimationTimeline::None => None,
        AnimationTimeline::Scroll { scroller, axis } => scroll(
            match scroller {
                Scroller::Own => node,
                Scroller::Nearest => container_of(t, node).0,
                Scroller::Root => root_of(t, node),
            },
            *axis,
        ),
        AnimationTimeline::View { axis, inset } => view_of(t, node, *axis, *inset),
        AnimationTimeline::Named(name) => match named(t, node, name)? {
            (owner, Declared::Scroll { axis }) => scroll(owner, axis),
            (owner, Declared::View { axis, inset }) => view_of(t, owner, axis, inset),
        },
    }
}

fn source_of(t: &Tree, timeline: &ScriptTimeline) -> Option<Source> {
    match *timeline {
        ScriptTimeline::Scroll { source, axis } => t.held_node(source).map(|scroller| Source {
            scroller,
            horizontal: axis.horizontal(),
            subject: None,
        }),
        ScriptTimeline::View {
            subject,
            axis,
            inset,
        } => view_of(t, t.held_node(subject)?, axis, inset),
    }
}

/// The scroll container behind a script's timeline.
pub(crate) fn scroller_of(timeline: &ScriptTimeline) -> Option<u32> {
    tree::read_tree(|t| source_of(t, timeline)).map(|source| source.scroller)
}

/// A script's timeline where it is now, after the last layout.
pub(crate) fn read(timeline: &ScriptTimeline) -> Option<TimelineSample> {
    let source = tree::read_tree(|t| source_of(t, timeline))?;
    Some(sample_at(position(&source)?, measure(&source)?))
}

fn sample_at(position: f64, geometry: TimelineGeometry) -> TimelineSample {
    TimelineSample {
        scroll: position.clamp(0.0, geometry.max_scroll),
        geometry,
    }
}

fn declared(t: &Tree, id: u32, name: &str) -> Option<Declared> {
    t.node(id)?
        .computed
        .as_ref()?
        .extras
        .timelines
        .as_deref()?
        .find(name)
}

fn scopes(t: &Tree, id: u32, name: &str) -> bool {
    t.node(id)
        .and_then(|n| n.computed.as_ref())
        .and_then(|cs| cs.extras.timelines.as_deref())
        .is_some_and(|timelines| timelines.scopes(name))
}

/// The timeline `name` means on `node`: its own, or the closest ancestor's, where an ancestor that
/// scopes the name (as the document's root does every name) answers with the last one declared
/// below it.
fn named(t: &Tree, node: u32, name: &str) -> Option<(u32, Declared)> {
    let mut cur = node;
    for _ in 0..4096 {
        if let Some(timeline) = declared(t, cur, name) {
            return Some((cur, timeline));
        }
        let parent = t.node(cur)?.parent;
        if parent == 0 || cur == t.root || scopes(t, cur, name) {
            return below(t, cur, name);
        }
        cur = parent;
    }
    None
}

/// The last box in tree order below `scope` that declares `name` and is not under a narrower scope.
fn below(t: &Tree, scope: u32, name: &str) -> Option<(u32, Declared)> {
    let path = |id: u32| {
        let mut path = Vec::new();
        let mut cur = id;
        while cur != scope {
            let parent = t.node(cur)?.parent;
            if cur != id && scopes(t, cur, name) {
                return None;
            }
            path.push(t.node(parent)?.children.iter().position(|&c| c == cur)?);
            cur = parent;
        }
        path.reverse();
        Some(path)
    };
    t.timeline_nodes
        .iter()
        .filter(|&&id| id != scope)
        .filter_map(|&id| {
            let timeline = declared(t, id, name)?;
            // A scoping box's own timeline is not visible outside the scope either.
            if scopes(t, id, name) {
                return None;
            }
            Some((path(id)?, id, timeline))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, id, timeline)| (id, timeline))
}

/// Whether `id` can be scrolled on the axis at all; `overflow: hidden` clips and never scrolls.
fn scrolls(t: &Tree, id: u32, horizontal: bool) -> bool {
    let Some(cs) = t.node(id).and_then(|n| n.computed.as_ref()) else {
        return id == t.root;
    };
    let overflow = &cs.base.overflow;
    let own = if horizontal { overflow.x } else { overflow.y };
    match own {
        None => id == root_of(t, id),
        Some(overflow) => overflow == gpui::Overflow::Scroll,
    }
}

fn along(point: gpui::Point<gpui::Pixels>, horizontal: bool) -> f64 {
    f64::from(f32::from(if horizontal { point.x } else { point.y }))
}

/// How far scrolled anchors have moved the boxes at or above `id` inside `scroller`. Nothing for a
/// box `scroller` does not scroll: following its anchor is how that one moves with the content.
fn followed(id: u32, scroller: u32, horizontal: bool) -> f64 {
    tree::read_tree(|t| {
        let (mut cur, mut sum) = (id, 0.0);
        for _ in 0..4096 {
            if cur == scroller {
                return sum;
            }
            if cur == 0 {
                break;
            }
            let shift = crate::anchor::shift_of(cur);
            sum += f64::from(if horizontal { shift.0 } else { shift.1 });
            cur = scroll::scroll_parent(t, cur);
        }
        0.0
    })
}

fn measure(source: &Source) -> Option<TimelineGeometry> {
    let Source {
        scroller,
        horizontal,
        subject,
    } = *source;
    if !tree::read_tree(|t| scrolls(t, scroller, horizontal)) {
        return None;
    }
    let handle = render::scroll_handle_of(scroller)?;
    let port = scroll::scrollport(scroller)?;
    // CSS pixels: what insets and ranges are written in.
    let zoom = f64::from(crate::zoom::factor(scroller));
    let max = along(handle.max_offset(), horizontal);
    if max <= 0.0 {
        return None;
    }
    let geometry = |view| TimelineGeometry {
        max_scroll: max / zoom,
        view,
    };
    let Some((subject, inset)) = subject else {
        return Some(geometry(None));
    };
    let rect = render::bounds_of(subject)?;
    let (start, size, port_start, port_size) = if horizontal {
        (rect.0, rect.2, port.0, port.2)
    } else {
        (rect.1, rect.3, port.1, port.3)
    };
    let scrolled = f64::from(scroll::drawn_at(scroller, horizontal)).clamp(0.0, max);
    let (held, mut travels) = sticky::travels(subject, scroller, horizontal, scrolled);
    let held = held + followed(subject, scroller, horizontal);
    for travel in &mut travels {
        travel.from /= zoom;
        travel.length /= zoom;
    }
    let padding = tree::read_tree(|t| {
        let cs = t.node(scroller)?.computed.as_ref()?;
        let [top, right, bottom, left] = cs.extras.snap.padding_px(port.2, port.3);
        Some(if horizontal {
            [left, right]
        } else {
            [top, bottom]
        })
    })
    .unwrap_or_default();
    let inset = [0, 1].map(|i| match inset[i] {
        sk_css::snap::ScrollInset::Auto => f64::from(padding[i]),
        edge => f64::from(edge.resolve(port_size / zoom as f32)),
    });
    let ranges = ViewGeometry {
        start: (f64::from(start - port_start) + scrolled - held) / zoom,
        size: f64::from(size) / zoom,
        port: f64::from(port_size) / zoom,
        inset,
        travels,
    }
    .ranges();
    // With nothing between its ends a timeline has no progress.
    (ranges.cover[1] > ranges.cover[0]).then(|| geometry(Some(ranges)))
}

/// Rectangles are snapped to device pixels, so a scroll by a fraction of one moves them against
/// the content by up to a pixel. That is not a change of layout.
fn same_place(a: &TimelineGeometry, b: &TimelineGeometry, slack: f64) -> bool {
    let near = |a: [f64; 2], b: [f64; 2]| (0..2).all(|i| (a[i] - b[i]).abs() <= slack);
    a.max_scroll == b.max_scroll
        && match (&a.view, &b.view) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                near(a.cover, b.cover)
                    && near(a.contain, b.contain)
                    && near(a.entry_crossing, b.entry_crossing)
                    && near(a.exit_crossing, b.exit_crossing)
            }
            _ => false,
        }
}

/// Resolves the timelines again when the tree or an animation changed since the last time.
fn bind(bindings: &mut Bindings) {
    let at = (tree::scroll_rev(), crate::LOCAL_TREE_REVISION.get());
    if bindings.at == Some(at) {
        return;
    }
    bindings.at = Some(at);
    let old = std::mem::take(&mut bindings.list);
    let mut known: std::collections::HashMap<u32, Vec<Binding>> = Default::default();
    for binding in old {
        known.entry(binding.key.node).or_default().push(binding);
    }
    let runs = tree::scroll_runs();
    bindings.list = tree::read_tree(|t| {
        runs.into_iter()
            .map(|(key, timeline)| {
                let source = match &timeline {
                    Attachment::Css(timeline) => resolve(t, key.node, timeline),
                    Attachment::Script(timeline) => timeline
                        .as_ref()
                        .and_then(|timeline| source_of(t, timeline)),
                };
                let known = known
                    .get(&key.node)
                    .into_iter()
                    .flatten()
                    .find(|b| b.source == source);
                let mut binding = Binding {
                    key,
                    source,
                    geometry: known.and_then(|b| b.geometry),
                    position: known.and_then(|b| b.position),
                    chased: known.map_or(0, |b| b.chased),
                };
                binding.release();
                binding
            })
            .collect()
    });
    // A new timeline is measured at the next layout, or now if there is nothing to lay out.
    MEASURED_AT.set(u64::MAX);
}

/// Measures the timelines of the last layout; `true` when one is not where it was. `last` is
/// whether the frame draws that layout, so that a move is for the next one.
fn measure_all(bindings: &mut Bindings, last: bool) -> bool {
    let slack = 1.0 / f64::from(tree::env().scale_factor.max(0.1)) + 1e-3;
    let mut moved = false;
    for binding in &mut bindings.list {
        if binding.chased == MAX_CHASE {
            continue;
        }
        let next = binding.source.as_ref().and_then(measure);
        let same = match (&binding.geometry, &next) {
            (Some(a), Some(b)) => same_place(a, b, slack),
            (None, None) => true,
            _ => false,
        };
        if same {
            continue;
        }
        if last {
            binding.chased += 1;
            if binding.chased == MAX_CHASE {
                continue;
            }
        }
        binding.geometry = next;
        moved = true;
    }
    moved
}

fn position(source: &Source) -> Option<f64> {
    let handle = render::scroll_handle_of(source.scroller)?;
    let zoom = f64::from(crate::zoom::factor(source.scroller));
    Some(-along(handle.offset(), source.horizontal) / zoom)
}

/// Moves every scroll-driven animation to where its scroller is now. `true` when that changes what
/// the primary window paints.
pub(crate) fn sample() -> bool {
    if !active() {
        if BINDINGS.with_borrow(|b| b.at.is_some()) {
            BINDINGS.take();
        }
        return false;
    }
    let moved: Vec<(u32, Moved)> = BINDINGS.with_borrow_mut(|bindings| {
        bind(bindings);
        bindings
            .list
            .iter_mut()
            .filter_map(|binding| {
                let at = binding.source.as_ref().and_then(position);
                if binding.position != at {
                    binding.position = at;
                    binding.release();
                }
                let sample = binding
                    .geometry
                    .zip(at)
                    .map(|(geometry, at)| sample_at(at, geometry));
                let moved = tree::sample_scroll(binding.key, sample);
                (moved != Moved::No).then_some((binding.key.node, moved))
            })
            .collect()
    });
    if moved.is_empty() {
        return false;
    }
    tree::with_tree(|t| {
        for &(node, moved) in &moved {
            t.touch_subtree(node, moved == Moved::Layout);
        }
    });
    for &(node, _) in &moved {
        crate::cull::forget_displacement(node);
    }
    tree::sample_scrolled_inheritance();
    MOVED.with_borrow_mut(|set| set.extend(moved.iter().map(|&(node, _)| node)));
    REFLOWED.with_borrow_mut(|set| {
        let laid_out = moved.iter().filter(|(_, moved)| *moved == Moved::Layout);
        set.extend(laid_out.map(|&(node, _)| node));
    });
    if !windows::any_secondary() {
        return true;
    }
    let primary = windows::primary();
    let here = moved
        .iter()
        .filter(|&&(node, _)| windows::window_of_node(node) == primary)
        .count();
    if here < moved.len() {
        crate::SHELL_REDRAW_PENDING.set(true);
        sk_runtime::frames::wake();
    }
    here > 0
}

/// Before a build reads the animator. `settled` is whether [`after_layout`] follows it; when not,
/// the next frame has to look at what this one laid out.
pub(crate) fn before_build(settled: bool) {
    if !active() {
        return;
    }
    sample();
    MOVED.with_borrow_mut(HashSet::clear);
    if !settled {
        sk_runtime::frames::wake();
    }
}

/// After a layout; `true` when it moved a timeline and the frame must be laid out again.
pub(crate) fn after_layout(last: bool) -> bool {
    if !unmeasured() {
        return false;
    }
    let moved = BINDINGS.with_borrow_mut(|bindings| {
        bind(bindings);
        measure_all(bindings, last)
    });
    MEASURED_AT.set(render::layout_count());
    let again = !last && sample();
    if !again && !moved {
        BINDINGS.with_borrow_mut(|bindings| {
            let free = bindings.list.iter_mut().filter(|b| b.chased < MAX_CHASE);
            free.for_each(|b| b.chased = 0);
        });
    }
    if last && moved || tree::anim_events_pending() {
        sk_runtime::frames::wake();
    }
    again
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{set_stylesheet, with_tree};

    /// root > a > (b > c, d)
    fn page(classes: [&str; 4], sheet: &str) -> [u32; 4] {
        let ids = with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let ids = [(); 4].map(|()| t.create_element(div));
            let [a, b, c, d] = ids;
            for (id, class) in ids.iter().zip(classes) {
                t.set_class(*id, class);
            }
            t.insert(a, root, 0);
            t.insert(b, a, 0);
            t.insert(c, b, 0);
            t.insert(d, a, 1);
            ids
        });
        set_stylesheet(sheet.into());
        crate::flush_changes();
        ids
    }

    fn source(node: u32, value: &str) -> Option<Source> {
        let mut diagnostics = Vec::new();
        let inline = sk_css::parse_inline_style(
            &format!("animation: x; animation-timeline: {value}"),
            &mut diagnostics,
        );
        let timeline = inline.animations.unwrap()[0].timeline.clone();
        tree::read_tree(|t| resolve(t, node, &timeline))
    }

    fn scroller(node: u32, value: &str) -> Option<u32> {
        source(node, value).map(|s| s.scroller)
    }

    #[test]
    fn scroll_and_view_use_the_nearest_scroll_container() {
        let [a, b, c, d] = page(
            ["scroll", "clip", "", "pinned"],
            ".scroll { overflow: auto } .clip { overflow: hidden } .pinned { position: fixed }",
        );
        let root = tree::read_tree(|t| t.root);
        assert_eq!(scroller(c, "scroll()"), Some(b), "hidden is one too");
        assert_eq!(scroller(b, "scroll()"), Some(a));
        assert_eq!(scroller(c, "scroll(root)"), Some(root));
        assert_eq!(scroller(a, "scroll(self)"), Some(a));
        assert_eq!(scroller(d, "scroll()"), Some(root), "fixed to the viewport");
        assert_eq!(source(d, "view()"), None, "which never scrolls it");
        let view = source(b, "view(inline)").unwrap();
        assert_eq!((view.scroller, view.horizontal), (a, true));
        assert_eq!(view.subject.map(|s| s.0), Some(b));
        assert_eq!(source(c, "none"), None);
    }

    #[test]
    fn a_name_is_found_on_the_ancestors_or_under_a_scope() {
        let [a, b, c, d] = page(
            ["", "one", "", ""],
            ".one { scroll-timeline: --s x } .narrow { timeline-scope: --s }",
        );
        assert_eq!(scroller(c, "--s"), Some(b));
        assert_eq!(scroller(b, "--s"), Some(b));
        assert_eq!(scroller(d, "--s"), Some(b), "from the root's scope");
        assert_eq!(source(d, "--other"), None);

        with_tree(|t| t.set_class(d, "one"));
        crate::flush_changes();
        assert_eq!(scroller(a, "--s"), Some(d), "the last one below");
        assert_eq!(scroller(c, "--s"), Some(b));

        with_tree(|t| {
            t.set_class(d, "");
            t.set_class(a, "narrow");
        });
        crate::flush_changes();
        let root = tree::read_tree(|t| t.root);
        assert_eq!(scroller(d, "--s"), Some(b));
        assert_eq!(source(root, "--s"), None, "the scope keeps it in");
    }

    #[test]
    fn a_name_follows_the_boxes_that_declare_it() {
        let [a, b, c, _] = page(
            ["one", "one", "", ""],
            ".one { view-timeline: --v } .scroll { overflow: scroll }",
        );
        let subject = |node| source(node, "--v").and_then(|s| s.subject).map(|s| s.0);
        assert_eq!(subject(c), Some(b));
        with_tree(|t| t.set_class(b, ""));
        crate::flush_changes();
        assert_eq!(subject(c), Some(a));
        with_tree(|t| t.remove(a));
        crate::flush_changes();
        assert!(tree::read_tree(|t| t.timeline_nodes.is_empty()));
    }

    #[test]
    fn a_scripts_timeline_does_not_pass_to_a_later_node_with_the_same_id() {
        let [_, b, c, _] = page(["", "scroll", "", ""], ".scroll { overflow: auto }");
        let axis = TimelineAxis::Block;
        let [source, subject] = with_tree(|t| [b, c].map(|id| t.hold_node(id)));
        let scroll = ScriptTimeline::Scroll { source, axis };
        let view = ScriptTimeline::View {
            subject,
            axis,
            inset: sk_css::timeline::NO_INSET,
        };
        assert_eq!([scroller_of(&scroll), scroller_of(&view)], [Some(b); 2]);

        let root = with_tree(|t| {
            t.remove(b);
            t.root
        });
        crate::flush_changes();
        let mut again = with_tree(|t| {
            let div = t.intern("div");
            [(); 2].map(|()| t.create_element(div))
        });
        with_tree(|t| again.iter().for_each(|&id| t.insert(id, root, 0)));
        crate::flush_changes();
        again.sort();
        assert_eq!(again, [b.min(c), b.max(c)], "the ids are used again");
        with_tree(|t| again.map(|id| t.hold_node(id)));
        assert_eq!([scroller_of(&scroll), scroller_of(&view)], [None; 2]);
    }

    #[test]
    fn rounding_is_not_a_change_of_layout() {
        let at = |start: f64| TimelineGeometry {
            max_scroll: 1000.0,
            view: Some(
                ViewGeometry {
                    start,
                    size: 100.0,
                    port: 300.0,
                    ..Default::default()
                }
                .ranges(),
            ),
        };
        assert!(same_place(&at(500.0), &at(500.6), 1.0));
        assert!(!same_place(&at(500.0), &at(502.0), 1.0));
    }
}
