//! Off-screen culling — `content-visibility: auto` for clipped flows.
//!
//! gpui rebuilds and lays out every row of a scroll container each drawn frame, and a scroll moves
//! every row so the retained cache cannot help. A subtree wholly outside every clip around it is
//! lowered as an empty box of its last laid-out size (with the margin and alignment its parent
//! reads), and its descendants' rectangles are carried forward so measurement still works.
//!
//! The box stands in only while nothing can have resized it (the cache's pin rules), and is refused
//! for content visible or audible outside it: out-of-flow boxes, focus, animation, live widgets,
//! group anchors, pop-outs, or a screen reader. Rectangles are last frame's, so each clip is
//! predicted from scroll offsets and a margin of overscan keeps rows just outside real; a wrong
//! guess costs one frame. `SK_NO_CULL=1` turns it off.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Styled as _, Window,
};

use crate::idmap::IdMap;
use crate::render::Inherited;
use crate::tree::{Kind, Node, Tree};
use crate::windows::{self, Rect, WinKey};

/// Extra space around a clip, as a fraction of its larger side, inside which boxes are still
/// lowered for real.
const OVERSCAN_FRACTION: f32 = 0.5;
/// The least overscan, in CSS pixels.
const MIN_OVERSCAN: f32 = 256.0;

struct Entry {
    layout_rev: u64,
    ctx: Inherited,
    parent_size: (f32, f32),
    root_rev: u64,
    ancestor_style_rev: u64,
    height_independent: bool,
    size: (f32, f32),
    ids: Vec<u32>,
    ids_rev: u64,
}

#[derive(Clone, Copy)]
struct View {
    ancestor_state_geometry: bool,
    clip: Option<[f32; 4]>,
    shift: (f32, f32),
    stable_width: bool,
    ancestor_style_rev: u64,
}

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static HEIGHT_CHANGED: Cell<bool> = const { Cell::new(false) };
    static WINDOW: Cell<[f32; 4]> = const { Cell::new([0.0; 4]) };
    static ENTRIES: RefCell<IdMap<Entry>> = RefCell::new(IdMap::default());
    static VIEWS: RefCell<IdMap<View>> = RefCell::new(IdMap::default());
    static OFFSETS: RefCell<IdMap<(f32, f32)>> = RefCell::new(IdMap::default());
    /// Moving nodes and their ancestors: refused as candidates.
    static HOT: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    /// Moving nodes only: no clip is known below them.
    static MOVING: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    /// The focused and pointer-capturing nodes and their ancestors.
    static PINNED: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    static BLOCKED: RefCell<IdMap<(u64, bool)>> = RefCell::new(IdMap::default());
    /// What a scroll-driven transform does to a node, at the size and the style it had.
    static DISPLACED: RefCell<IdMap<Displaced>> = RefCell::new(IdMap::default());
    /// The nodes of this frame a scroll-driven transform moves, and how.
    static DRIVEN: RefCell<IdMap<Displacement>> = RefCell::new(IdMap::default());
    /// How far outside its box a node and everything in it may paint.
    static REACH: RefCell<IdMap<f32>> = RefCell::new(IdMap::default());
}

fn enabled() -> bool {
    thread_local! {
        static ON: Cell<i8> = const { Cell::new(-1) };
    }
    ON.with(|c| {
        if c.get() < 0 {
            let off = std::env::var("SK_NO_CULL")
                .map(|v| {
                    let v = v.trim().to_ascii_lowercase();
                    !(v.is_empty() || v == "0" || v == "false" || v == "off")
                })
                .unwrap_or(false);
            c.set(i8::from(!off));
        }
        c.get() == 1
    })
}

pub(crate) fn begin_frame(window: &Window, now: std::time::Instant) {
    let on = enabled() && !window.is_a11y_active() && !crate::view_transition::capturing();
    let size = window.viewport_size();
    let k = windows::key(window);
    let previous = windows::of(k, |w| w.cull_viewport.replace(size));
    // Bounds available during lowering belong to the preceding viewport.
    let on = on && previous.is_some_and(|p| p.width == size.width);
    HEIGHT_CHANGED.with(|c| c.set(previous.is_none_or(|p| p.height != size.height)));
    ACTIVE.with(|c| c.set(on));
    VIEWS.with(|v| v.borrow_mut().clear());
    if !on {
        return;
    }
    WINDOW.with(|c| c.set([0.0, 0.0, f32::from(size.width), f32::from(size.height)]));
    HOT.with(|hot| {
        MOVING.with(|moving| {
            let (mut hot, mut moving) = (hot.borrow_mut(), moving.borrow_mut());
            hot.clear();
            moving.clear();
            crate::tree::moving_paths(now, &mut hot);
            crate::tree::moving_nodes(now, &mut moving);
            measure_reach(&crate::tree::scroll_displaced(), window, now, k);
        })
    });
    let held =
        windows::peek(k, |w| [w.focused_node, w.pointer_capture.unwrap_or(0)]).unwrap_or([0, 0]);
    PINNED.with(|pinned| {
        let mut pinned = pinned.borrow_mut();
        pinned.clear();
        crate::tree::read_tree(|t| {
            for id in held {
                let mut cur = id;
                while cur != 0 && pinned.insert(cur) {
                    cur = t.node(cur).map_or(0, |n| n.parent);
                }
            }
        });
    });
}

/// A scroll moved `id`'s animation.
pub(crate) fn forget_displacement(id: u32) {
    DISPLACED.with(|m| m.borrow_mut().remove(&id));
}

struct Displaced {
    size: (f32, f32),
    base: Rc<gpui::StyleRefinement>,
    by: Displacement,
}

/// What a transform does to a box and to what is in it.
#[derive(Clone, Copy, Debug)]
struct Displacement {
    /// How far an edge of the box ends up from its layout.
    distance: f32,
    /// How much longer a distance inside the box can get along an axis.
    stretch: f32,
}

impl Displacement {
    const UNKNOWN: Self = Self {
        distance: f32::INFINITY,
        stretch: 1.0,
    };

    /// How far outside the box something may be that is `inner` outside a box in it.
    fn reach(self, inner: f32) -> f32 {
        if inner == 0.0 || self.stretch == 0.0 {
            self.distance
        } else {
            self.distance + self.stretch * inner
        }
    }
}

fn is_moving(id: u32) -> bool {
    MOVING.with(|m| m.borrow().contains(&id)) || DRIVEN.with(|m| m.borrow().contains_key(&id))
}

fn measure_reach(nodes: &[u32], window: &Window, now: std::time::Instant, k: WinKey) {
    REACH.with(|m| m.borrow_mut().clear());
    DRIVEN.with(|m| m.borrow_mut().clear());
    if nodes.is_empty() {
        DISPLACED.with(|m| m.borrow_mut().clear());
        return;
    }
    crate::tree::read_tree(|t| {
        let mut moved = known_displacements(t, nodes, k);
        for &id in nodes {
            moved.entry(id).or_insert_with(|| {
                displacement(t, id, window, now, k).unwrap_or(Displacement::UNKNOWN)
            });
        }
        let resting = RefCell::new(IdMap::default());
        let by = |id: u32| {
            moved.get(&id).copied().unwrap_or_else(|| {
                *(resting.borrow_mut().entry(id)).or_insert_with(|| Displacement {
                    distance: 0.0,
                    stretch: resting_stretch(t, id, window, k),
                })
            })
        };
        REACH.with(|m| {
            spread(nodes, &mut m.borrow_mut(), by, |id| {
                t.node(id).map_or(0, |n| n.parent)
            });
        });
        DRIVEN.with(|m| m.replace(moved));
    });
}

/// The displacements worked out before, of the nodes that still have the size and the style.
fn known_displacements(t: &Tree, nodes: &[u32], k: WinKey) -> IdMap<Displacement> {
    let known = |w: &windows::WindowState| {
        DISPLACED.with(|m| {
            let m = m.borrow();
            let same = |&id: &u32| {
                let known = m.get(&id)?;
                let (_, _, w, h) = w.prev_rect(id)?;
                let cs = t.node(id)?.computed.as_ref()?;
                (known.size == (w, h) && Rc::ptr_eq(&known.base, &cs.base))
                    .then_some((id, known.by))
            };
            nodes.iter().filter_map(same).collect()
        })
    };
    windows::peek(k, known).unwrap_or_default()
}

/// Takes the displacements on the way down to each node up to its ancestors, through the
/// transforms around it.
fn spread(
    nodes: &[u32],
    reach: &mut IdMap<f32>,
    by: impl Fn(u32) -> Displacement,
    parent: impl Fn(u32) -> u32,
) {
    for &id in nodes {
        let (mut cur, mut sum) = (id, 0.0);
        while cur != 0 {
            sum = by(cur).reach(sum);
            let known = reach.entry(cur).or_insert(-1.0);
            if *known >= sum {
                break;
            }
            *known = sum;
            cur = parent(cur);
        }
    }
}

fn transform_of(
    style: &gpui::StyleRefinement,
    (x, y, w, h): Rect,
    window: &Window,
) -> (gpui::TransformationMatrix, Bounds<Pixels>) {
    use gpui::Refineable as _;
    let mut whole = gpui::Style::default();
    whole.refine(style);
    let bounds = Bounds {
        origin: gpui::point(gpui::px(x), gpui::px(y)),
        size: gpui::size(gpui::px(w), gpui::px(h)),
    };
    (
        whole.transform_matrix(bounds, window.scale_factor()),
        bounds,
    )
}

fn stretch(matrix: &gpui::TransformationMatrix) -> f32 {
    let [across, down] = matrix.rotation_scale.map(|[x, y]| x.abs() + y.abs());
    across.max(down)
}

/// The stretch of a box no scroll transforms.
fn resting_stretch(t: &Tree, id: u32, window: &Window, k: WinKey) -> f32 {
    let Some(cs) = t.node(id).and_then(|n| n.computed.as_ref()) else {
        return 1.0;
    };
    let base = &cs.base;
    if base.vn_transform.is_none() && base.vn_rotate.is_none() && base.vn_scale.flatten().is_none()
    {
        return 1.0;
    }
    let rect = windows::peek(k, |w| w.prev_rect(id)).flatten();
    stretch(&transform_of(base, rect.unwrap_or_default(), window).0)
}

fn displacement(
    t: &Tree,
    id: u32,
    window: &Window,
    now: std::time::Instant,
    k: WinKey,
) -> Option<Displacement> {
    use gpui::Refineable as _;
    let rect = windows::peek(k, |w| w.prev_rect(id)).flatten()?;
    let (x, y, w, h) = rect;
    let cs = t.node(id)?.computed.as_ref()?;
    let overlay = crate::tree::animation_overlay(id, &cs.base, now)?;
    let mut style = (*cs.base).clone();
    style.refine(&overlay);
    crate::zoom::apply(&mut style, cs);
    let (matrix, bounds) = transform_of(&style, rect, window);
    let (x1, y1, w1, h1) = crate::render::rect_of(window.transformed_bounds(matrix, bounds));
    let distance = [x1 - x, y1 - y, x1 + w1 - x - w, y1 + h1 - y - h]
        .into_iter()
        .map(f32::abs)
        .fold(0.0, f32::max);
    let by = Displacement {
        distance,
        stretch: stretch(&matrix),
    };
    DISPLACED.with(|m| {
        let base = cs.base.clone();
        m.borrow_mut().insert(
            id,
            Displaced {
                size: (w, h),
                base,
                by,
            },
        )
    });
    Some(by)
}

fn reach(id: u32) -> f32 {
    REACH.with(|m| m.borrow().get(&id).copied().unwrap_or(0.0))
}

pub(crate) fn gc(live: &dyn Fn(u32) -> bool) {
    DISPLACED.with(|m| m.borrow_mut().retain(|&id, _| live(id)));
    ENTRIES.with(|m| m.borrow_mut().retain(|&id, _| live(id)));
    OFFSETS.with(|m| m.borrow_mut().retain(|&id, _| live(id)));
    BLOCKED.with(|m| m.borrow_mut().retain(|&id, _| live(id)));
}

fn clips(overflow: Option<gpui::Overflow>) -> bool {
    !matches!(overflow, None | Some(gpui::Overflow::Visible))
}

fn node_blocks(t: &Tree, id: u32, node: &Node) -> bool {
    if node.kind != Kind::Element {
        return false;
    }
    if crate::render::popped_out(id) || t.is_group_anchor(id) {
        return true;
    }
    if matches!(
        t.name(node.tag),
        "input" | "textarea" | "video" | "canvas" | "iframe" | "sk-surface" | "sk-layer"
    ) || crate::element::is_native(t, node)
    {
        return true;
    }
    let Some(cs) = &node.computed else {
        return false;
    };
    if cs.state_may_change_geometry
        || crate::text_box::depends_on_metrics(&cs.extras, t.name(node.tag))
    {
        return true;
    }
    if crate::anchor::places_pseudo(cs) {
        return true;
    }
    // A sticky box never leaves its parent, so an ancestor wholly outside the clip hides it too;
    // the box itself is refused in `placeholder`, where its shift can bring it into view.
    if cs.extras.sticky == Some(true) {
        return false;
    }
    let base = &cs.base;
    if base.position == Some(gpui::Position::Absolute) || cs.extras.may_defer() {
        return true;
    }
    let inset = &base.inset;
    base.position == Some(gpui::Position::Relative)
        && (inset.top.is_some()
            || inset.right.is_some()
            || inset.bottom.is_some()
            || inset.left.is_some())
}

fn blocked(t: &Tree, id: u32) -> bool {
    let Some(node) = t.node(id) else {
        return false;
    };
    let rev = node.layout_rev;
    if let Some((at, hit)) = BLOCKED.with(|m| m.borrow().get(&id).copied()) {
        if at == rev {
            return hit;
        }
    }
    // A placeholder samples the box of its own node only, for `layout-transition`.
    let tracked = |c: u32| t.node(c).is_some_and(crate::layout_move::tracked);
    let out =
        node_blocks(t, id, node) || node.children.iter().any(|&c| tracked(c) || blocked(t, c));
    BLOCKED.with(|m| m.borrow_mut().insert(id, (rev, out)));
    out
}

fn view_of(t: &Tree, parent: u32, root: u32, win: WinKey) -> View {
    if let Some(view) = VIEWS.with(|v| v.borrow().get(&parent).copied()) {
        return view;
    }
    let window_view = View {
        ancestor_state_geometry: false,
        clip: Some(WINDOW.with(Cell::get)),
        shift: (0.0, 0.0),
        stable_width: true,
        ancestor_style_rev: 0,
    };
    let view = match t.node(parent) {
        None => window_view,
        Some(node) => {
            let mut outer = if parent == root {
                window_view
            } else {
                view_of(t, node.parent, root, win)
            };
            let fixed = node
                .computed
                .as_ref()
                .is_some_and(|cs| cs.extras.fixed == Some(true));
            if fixed && parent != root {
                let block = match crate::anchor::fixed_block(t, parent) {
                    Some(block) => view_of(t, block, root, win),
                    None => window_view,
                };
                (outer.clip, outer.shift) = (block.clip, block.shift);
            }
            let mut clip = outer.clip;
            let cs = node.computed.as_ref();
            // A sticky box does not move with the scroll the shift below predicts, and one that
            // stands by a picture comes into sight without a draw.
            if is_moving(parent)
                || crate::anchor::follows_picture(parent)
                || cs.is_some_and(|cs| {
                    cs.base.vn_transform.is_some()
                        || cs.base.vn_translate.is_some()
                        || cs.base.vn_rotate.is_some()
                        || cs.base.vn_scale.flatten().is_some()
                        || cs.extras.sticky == Some(true)
                })
            {
                clip = None;
            }
            let (clip_x, clip_y) = cs.map_or((false, false), |cs| {
                (clips(cs.base.overflow.x), clips(cs.base.overflow.y))
            });
            if clip_x || clip_y {
                let own = windows::peek(win, |w| w.prev_rect(parent)).flatten();
                if let Some((x, y, w, h)) = own {
                    let (x, y) = (x + outer.shift.0, y + outer.shift.1);
                    let mut c = clip.unwrap_or([
                        f32::NEG_INFINITY,
                        f32::NEG_INFINITY,
                        f32::INFINITY,
                        f32::INFINITY,
                    ]);
                    if clip_x {
                        c[0] = c[0].max(x);
                        c[2] = c[2].min(x + w);
                    }
                    if clip_y {
                        c[1] = c[1].max(y);
                        c[3] = c[3].min(y + h);
                    }
                    clip = Some(c);
                }
            }
            let mut shift = outer.shift;
            if let Some(handle) = crate::render::scroll_handle_of(parent) {
                let offset = handle.offset();
                let now = (f32::from(offset.x), f32::from(offset.y));
                let before = OFFSETS
                    .with(|m| m.borrow_mut().insert(parent, now))
                    .unwrap_or(now);
                shift.0 += now.0 - before.0;
                shift.1 += now.1 - before.1;
            }
            let stable_width = outer.stable_width
                && cs.is_some_and(|cs| {
                    let item = &cs.base;
                    if item.aspect_ratio.is_some()
                        || item.position == Some(gpui::Position::Absolute)
                        || matches!(item.size.width, Some(gpui::Length::VnCalcSize(_)))
                        || matches!(item.margin.left, Some(gpui::Length::Auto))
                        || matches!(item.margin.right, Some(gpui::Length::Auto))
                        || is_moving(parent)
                    {
                        return false;
                    }
                    parent == root
                        || t.node(node.parent)
                            .and_then(|n| n.computed.as_ref())
                            .is_some_and(|p| {
                                matches!(p.base.display, None | Some(gpui::Display::Block))
                                    || (nowrap_column(&p.base)
                                        && matches!(
                                            item.align_self.or(p.base.align_items),
                                            None | Some(gpui::AlignItems::Stretch)
                                        ))
                            })
                });
            View {
                ancestor_state_geometry: outer.ancestor_state_geometry
                    || cs.is_some_and(|cs| cs.state_may_change_geometry),
                clip,
                shift,
                stable_width,
                ancestor_style_rev: outer.ancestor_style_rev.max(node.layout_style_rev),
            }
        }
    };
    VIEWS.with(|v| v.borrow_mut().insert(parent, view));
    view
}

fn nowrap_column(parent: &gpui::StyleRefinement) -> bool {
    parent.display == Some(gpui::Display::Flex)
        && matches!(
            parent.flex_direction,
            Some(gpui::FlexDirection::Column | gpui::FlexDirection::ColumnReverse)
        )
        && matches!(parent.flex_wrap, None | Some(gpui::FlexWrap::NoWrap))
}

fn absolute_or_auto(value: Option<gpui::Length>) -> bool {
    matches!(
        value,
        None | Some(gpui::Length::Auto | gpui::Length::Definite(gpui::DefiniteLength::Absolute(_)))
    )
}

fn height_independent(t: &Tree, node: &Node, cs: &sk_css::ComputedStates) -> bool {
    use gpui::{DefiniteLength::Absolute, Display, FlexDirection, FlexWrap, Length, Overflow};
    let item = &cs.base;
    if !absolute_or_auto(item.min_size.height) || !absolute_or_auto(item.max_size.height) {
        return false;
    }
    if item.min_size.height == item.max_size.height
        && matches!(item.min_size.height, Some(Length::Definite(Absolute(_))))
    {
        return true;
    }
    if item.flex_grow.unwrap_or(0.0) != 0.0 || !absolute_or_auto(item.flex_basis) {
        return false;
    }
    if matches!(item.size.height, Some(Length::Definite(Absolute(_))))
        && item.flex_shrink == Some(0.0)
    {
        return true;
    }
    // At a fixed inline size a single flex line of text boxes has the same intrinsic
    // block size for its auto basis and its automatic minimum. Shrinking cannot reduce it.
    [
        item.size.height,
        item.min_size.height,
        item.max_size.height,
        item.flex_basis,
    ]
    .into_iter()
    .all(|v| matches!(v, None | Some(Length::Auto)))
        && item.aspect_ratio.is_none()
        && matches!(item.overflow.y, None | Some(Overflow::Visible))
        && item.display == Some(Display::Flex)
        && matches!(
            item.flex_direction,
            None | Some(FlexDirection::Row | FlexDirection::RowReverse)
        )
        && matches!(item.flex_wrap, None | Some(FlexWrap::NoWrap))
        && cs.before.is_none()
        && cs.after.is_none()
        && cs.extras.contain_size.unwrap_or(0) == 0
        && node.children.iter().all(|id| {
            t.node(*id).is_some_and(|cell| {
                cell.kind == Kind::Anchor
                    || (matches!(t.name(cell.tag), "div" | "span")
                        && cell.computed.as_ref().is_some_and(|c| {
                            c.before.is_none()
                                && c.after.is_none()
                                && c.base.aspect_ratio.is_none()
                                && matches!(c.base.display, None | Some(Display::Block))
                                && [
                                    c.base.size.height,
                                    c.base.min_size.height,
                                    c.base.max_size.height,
                                ]
                                .into_iter()
                                .all(absolute_or_auto)
                        })
                        && cell
                            .children
                            .iter()
                            .all(|id| t.node(*id).is_some_and(|n| n.kind != Kind::Element)))
            })
        })
}

struct Row {
    id: u32,
    rect: Rect,
    end: f32,
}

struct Geometry {
    row: usize,
    rect: Rect,
    transformed: Option<Rect>,
    exact: Option<(f32, f32)>,
}

// One immutable set of measured boxes per stable column. A run only stores
// its row range and the offset of its first box in this frame.
struct Column {
    rows: Vec<Row>,
    geometry: IdMap<Geometry>,
    width: f32,
}

pub(crate) struct ColumnCache {
    key: (u64, u64, Rect, Inherited),
    column: Option<Rc<Column>>,
}

#[derive(Clone)]
pub(crate) struct Run {
    column: Rc<Column>,
    range: Range<usize>,
    shift: (f32, f32),
}

impl Run {
    fn geometry(&self, id: u32) -> Option<&Geometry> {
        self.column
            .geometry
            .get(&id)
            .filter(|g| self.range.contains(&g.row))
    }

    fn shifted(&self, r: Rect) -> Rect {
        (r.0 + self.shift.0, r.1 + self.shift.1, r.2, r.3)
    }
}

impl windows::WindowState {
    pub(crate) fn materialize_runs(&mut self) {
        self.columns.clear();
        for (runs, bounds, transformed, exact) in [
            (
                &mut self.runs,
                &mut self.bounds,
                &mut self.transformed,
                &mut self.exact_sizes,
            ),
            (
                &mut self.prev_runs,
                &mut self.prev_bounds,
                &mut self.prev_transformed,
                &mut self.prev_exact_sizes,
            ),
        ] {
            for run in runs.drain(..) {
                for (&id, g) in &run.column.geometry {
                    if !run.range.contains(&g.row) {
                        continue;
                    }
                    bounds.insert(id, run.shifted(g.rect));
                    if let Some(t) = g.transformed {
                        transformed.insert(id, run.shifted(t));
                    }
                    if let Some(size) = g.exact {
                        exact.insert(id, size);
                    }
                }
            }
        }
    }

    /// How many boxes this frame has placed so far.
    pub(crate) fn placed_count(&self) -> usize {
        self.bounds.len() + self.runs.len()
    }

    pub(crate) fn rect(&self, id: u32) -> Option<Rect> {
        self.bounds.get(&id).copied().or_else(|| {
            self.runs
                .iter()
                .find_map(|r| Some(r.shifted(r.geometry(id)?.rect)))
        })
    }

    pub(crate) fn prev_rect(&self, id: u32) -> Option<Rect> {
        self.prev_bounds.get(&id).copied().or_else(|| {
            self.prev_runs
                .iter()
                .find_map(|r| Some(r.shifted(r.geometry(id)?.rect)))
        })
    }

    pub(crate) fn transformed_rect(&self, id: u32) -> Option<Rect> {
        self.transformed.get(&id).copied().or_else(|| {
            self.runs
                .iter()
                .find_map(|r| Some(r.shifted(r.geometry(id)?.transformed?)))
        })
    }

    pub(crate) fn prev_transformed_rect(&self, id: u32) -> Option<Rect> {
        self.prev_transformed.get(&id).copied().or_else(|| {
            self.prev_runs
                .iter()
                .find_map(|r| Some(r.shifted(r.geometry(id)?.transformed?)))
        })
    }

    pub(crate) fn prev_exact(&self, id: u32) -> Option<(f32, f32)> {
        self.prev_exact_sizes
            .get(&id)
            .copied()
            .or_else(|| self.prev_runs.iter().find_map(|r| r.geometry(id)?.exact))
    }
}

impl Column {
    fn measure(t: &Tree, parent: &Node, w: &windows::WindowState) -> Option<Self> {
        let mut rows = Vec::new();
        let mut geometry = IdMap::default();
        let mut ids = Vec::new();
        let mut height = 0.;
        let mut width = None;
        let mut previous = None;
        for &id in &parent.children {
            let n = t.node(id)?;
            if n.kind == Kind::Anchor || (n.kind == Kind::Text && n.text.is_empty()) {
                continue;
            }
            let cs = n.computed.as_ref()?;
            if n.kind != Kind::Element
                || n.menu_popup
                || blocked(t, id)
                || crate::layout_move::tracked(n)
                || cs.base.vn_transform.is_some()
                || cs.base.vn_translate.is_some()
                || cs.base.vn_scale.is_some()
                || cs.base.vn_rotate.is_some()
                || cs.extras.sticky == Some(true)
                || cs.base.margin != Default::default()
                || cs.base.vn_order.unwrap_or_default() != 0
                || cs.base.flex_grow.unwrap_or(0.) != 0.
                || !matches!(cs.base.align_self, None | Some(gpui::AlignItems::Stretch))
                || !height_independent(t, n, cs)
            {
                return None;
            }
            let rect = w.prev_rect(id)?;
            let exact = w.prev_exact(id)?;
            if exact.1 <= 0.
                || rect.3 <= 0.
                || width.is_some_and(|x| x != exact.0)
                || previous
                    .is_some_and(|(x, y): (f32, f32)| x != rect.0 || (y - rect.1).abs() > 0.01)
            {
                return None;
            }
            previous = Some((rect.0, rect.1 + rect.3));
            width = Some(exact.0);
            ids.clear();
            crate::cache::subtree_ids(t, id, &mut ids);
            for &child in &ids {
                if let Some(rect) = w.prev_rect(child) {
                    geometry.insert(
                        child,
                        Geometry {
                            row: rows.len(),
                            rect,
                            transformed: w.prev_transformed_rect(child),
                            exact: w.prev_exact(child),
                        },
                    );
                }
            }
            height += exact.1;
            rows.push(Row {
                id,
                rect,
                end: height,
            });
        }
        Some(Self {
            rows,
            geometry,
            width: width?,
        })
    }
}

pub(crate) struct Slice {
    column: Rc<Column>,
    visible: Range<usize>,
}

impl Slice {
    pub fn children(&self) -> impl Iterator<Item = u32> + '_ {
        self.column.rows[self.visible.clone()].iter().map(|r| r.id)
    }

    pub fn spacer(&self, before: bool) -> Option<AnyElement> {
        let rows = &self.column.rows;
        let range = if before {
            0..self.visible.start
        } else {
            self.visible.end..rows.len()
        };
        if range.is_empty() {
            return None;
        }
        let start = if range.start == 0 {
            0.
        } else {
            rows[range.start - 1].end
        };
        let height = rows[range.end - 1].end - start;
        let mut inner = gpui::div();
        let style = inner.style();
        style.flex_grow = Some(0.);
        style.flex_shrink = Some(0.);
        style.size.width = Some(gpui::Length::Definite(gpui::px(self.column.width).into()));
        style.size.height = Some(gpui::Length::Definite(gpui::px(height).into()));
        style.vn_exact_size = Some(gpui::size(gpui::px(self.column.width), gpui::px(height)));
        Some(
            Placeholder {
                id: rows[range.start].id,
                run: Some(Run {
                    column: self.column.clone(),
                    range,
                    shift: (0., 0.),
                }),
                inner: inner.into_any_element(),
            }
            .into_any_element(),
        )
    }
}

pub(crate) fn column(
    t: &Tree,
    id: u32,
    node: &Node,
    root: u32,
    ctx: Inherited,
    win: WinKey,
) -> Option<Slice> {
    if node.children.len() < 32
        || !ACTIVE.get()
        || HEIGHT_CHANGED.get()
        || HOT.with(|h| h.borrow().contains(&id))
        || PINNED.with(|p| p.borrow().contains(&id))
    {
        return None;
    }
    let cs = node.computed.as_ref()?;
    let base = &cs.base;
    if !nowrap_column(base)
        || base.flex_direction != Some(gpui::FlexDirection::Column)
        || base.gap.height.is_some()
        || base.justify_content.is_some()
        || !matches!(base.align_items, None | Some(gpui::AlignItems::Stretch))
        || cs.before.is_some()
        || cs.after.is_some()
        || t.name(node.tag) == "details"
        || base.overflow.y != Some(gpui::Overflow::Scroll)
    {
        return None;
    }
    let view = view_of(t, id, root, win);
    let clip = view.clip?;
    if view.ancestor_state_geometry
        || !view.stable_width
        || crate::baseline::sources(t, id).is_some()
    {
        return None;
    }
    let (column, top) = windows::of(win, |w| {
        let key = (
            node.layout_rev,
            view.ancestor_style_rev,
            w.prev_rect(id)?,
            ctx,
        );
        if w.columns.get(&id).is_none_or(|entry| entry.key != key) {
            w.columns.insert(id, ColumnCache { key, column: None });
            return None;
        }
        let column = match w.columns.get(&id)?.column.as_ref() {
            Some(column) => column.clone(),
            None => {
                let column = Rc::new(Column::measure(t, node, w)?);
                w.columns.get_mut(&id)?.column = Some(column.clone());
                column
            }
        };
        let first = column.rows.first()?;
        let top = w.prev_rect(first.id)?.1 - first.rect.1 + view.shift.1;
        Some((column, top))
    })?;
    let overscan = ((clip[2] - clip[0]).max(clip[3] - clip[1]) * OVERSCAN_FRACTION)
        .max(MIN_OVERSCAN)
        + reach(id);
    let start = column
        .rows
        .partition_point(|r| r.rect.1 + r.rect.3 + top < clip[1] - overscan);
    let end = column
        .rows
        .partition_point(|r| r.rect.1 + top <= clip[3] + overscan);
    if start >= end {
        return None;
    }
    Some(Slice {
        column,
        visible: start..end,
    })
}

pub(crate) fn placeholder(
    t: &Tree,
    id: u32,
    node: &Node,
    root: u32,
    ctx: impl FnOnce() -> Inherited,
    win: WinKey,
) -> Option<AnyElement> {
    if !ACTIVE.with(Cell::get) || id == root || node.parent == 0 || node.kind != Kind::Element {
        return None;
    }
    let cs = node.computed.as_ref()?;
    // Cheapest first: a box on screen costs one memo hit and one lookup.
    let view = view_of(t, node.parent, root, win);
    if view.ancestor_state_geometry {
        return None;
    }
    let clip = view.clip?;
    let (rect, parent) = windows::peek(win, |w| (w.prev_rect(id), w.prev_rect(node.parent)))?;
    let (x, y, width, height) = rect?;
    let (_, _, parent_width, parent_height) = parent?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let overscan = (clip[2] - clip[0]).max(clip[3] - clip[1]).min(1.0e6) * OVERSCAN_FRACTION;
    let overscan = overscan.max(MIN_OVERSCAN) + reach(id);
    let (x, y) = (x + view.shift.0, y + view.shift.1);
    let outside = x + width < clip[0] - overscan
        || x > clip[2] + overscan
        || y + height < clip[1] - overscan
        || y > clip[3] + overscan;
    if !outside {
        return None;
    }
    let independent = matches!(
        cs.base.display,
        Some(gpui::Display::Flex | gpui::Display::Grid | gpui::Display::GridLanes)
    ) || clips(cs.base.overflow.x)
        || clips(cs.base.overflow.y)
        || t.node(node.parent)
            .and_then(|p| p.computed.as_ref())
            .is_some_and(|p| {
                matches!(
                    p.base.display,
                    Some(gpui::Display::Flex | gpui::Display::Grid | gpui::Display::GridLanes)
                )
            });
    if !independent
        || crate::baseline::is_used(t, id, node)
        || HOT.with(|h| h.borrow().contains(&id))
        || PINNED.with(|p| p.borrow().contains(&id))
        || cs.extras.sticky == Some(true)
        || blocked(t, id)
    {
        return None;
    }
    let size = crate::render::prev_exact_size_of(id).unwrap_or((width, height));
    let parent_size = (parent_width, parent_height);
    let layout_rev = node.layout_rev;
    let parent = t.node(node.parent)?;
    let root_rev = t.node(root)?.layout_rev;
    let ctx = ctx();
    let fresh = ENTRIES.with(|m| {
        let mut m = m.borrow_mut();
        match m.get_mut(&id) {
            Some(e)
                if e.layout_rev == layout_rev
                    && e.ctx == ctx
                    // A descendant's old stretched size cannot supply its intrinsic size
                    // when an ancestor switches to content sizing in this frame.
                    && e.ancestor_style_rev == view.ancestor_style_rev
                    && ((!HEIGHT_CHANGED.with(Cell::get) && e.parent_size == parent_size)
                        || (e.parent_size.0 == parent_width
                            && view.stable_width
                            && e.root_rev == root_rev
                            && e.height_independent
                            && parent
                                .computed
                                .as_ref()
                                .is_some_and(|p| nowrap_column(&p.base))))
                    && e.size == size =>
            {
                e.parent_size = parent_size;
                if e.ids_rev != layout_rev || e.ids.is_empty() {
                    e.ids.clear();
                    crate::cache::subtree_ids(t, id, &mut e.ids);
                    e.ids_rev = layout_rev;
                }
                true
            }
            Some(e) => {
                if e.layout_rev != layout_rev {
                    e.height_independent = height_independent(t, node, cs);
                }
                e.layout_rev = layout_rev;
                e.ctx = ctx;
                e.parent_size = parent_size;
                e.root_rev = root_rev;
                e.ancestor_style_rev = view.ancestor_style_rev;
                e.size = size;
                false
            }
            None => {
                m.insert(
                    id,
                    Entry {
                        layout_rev,
                        ctx,
                        parent_size,
                        root_rev,
                        ancestor_style_rev: view.ancestor_style_rev,
                        height_independent: height_independent(t, node, cs),
                        size,
                        ids: Vec::new(),
                        ids_rev: 0,
                    },
                );
                false
            }
        }
    });
    if !fresh {
        return None;
    }
    let mut boxed = gpui::div();
    *boxed.style() = crate::cache::wrapper_style(node, size);
    Some(
        Placeholder {
            id,
            run: None,
            inner: crate::render::probe_at(
                id,
                false,
                crate::layout_move::spec_of(&cs.extras),
                boxed.into_any_element(),
            ),
        }
        .into_any_element(),
    )
}

struct Placeholder {
    id: u32,
    run: Option<Run>,
    inner: AnyElement,
}

impl Element for Placeholder {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.inner.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.prepaint(window, cx);
        let id = self.id;
        if let Some(mut run) = self.run.clone() {
            let first = run.column.rows[run.range.start].rect;
            run.shift = (
                f32::from(bounds.origin.x) - first.0,
                f32::from(bounds.origin.y) - first.1,
            );
            windows::here(window, |w| w.runs.push(run));
            return;
        }
        windows::here(window, |w| {
            let (Some(now), Some(before)) = (w.rect(id), w.prev_rect(id)) else {
                return;
            };
            let (dx, dy) = (now.0 - before.0, now.1 - before.1);
            let shifted = |r: Rect| (r.0 + dx, r.1 + dy, r.2, r.3);
            ENTRIES.with(|m| {
                let m = m.borrow();
                let Some(entry) = m.get(&id) else { return };
                for &node in entry.ids.iter().filter(|&&node| node != id) {
                    if let Some(r) = w.prev_rect(node) {
                        w.bounds.insert(node, shifted(r));
                    }
                    if let Some(r) = w.prev_transformed_rect(node) {
                        w.transformed.insert(node, shifted(r));
                    }
                    if let Some(s) = w.prev_exact(node) {
                        w.exact_sizes.insert(node, s);
                    }
                }
            });
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reaches(moved: &[(u32, f32, f32)]) -> [f32; 5] {
        // 1 > 2 > 3 > 4, 1 > 5
        let parent = |id| [0, 0, 1, 2, 3, 1][id as usize];
        let by = |id| {
            let of = moved.iter().find(|m| m.0 == id);
            let &(_, distance, stretch) = of.unwrap_or(&(id, 0.0, 1.0));
            Displacement { distance, stretch }
        };
        let mut reach = IdMap::default();
        let nodes: Vec<u32> = moved.iter().map(|m| m.0).collect();
        spread(&nodes, &mut reach, by, parent);
        [1, 2, 3, 4, 5].map(|id| reach.get(&id).copied().unwrap_or_default())
    }

    #[test]
    fn displacements_add_up_along_a_path_and_not_across_siblings() {
        let got = reaches(&[(2, 10.0, 1.0), (4, 5.0, 1.0), (5, 12.0, 1.0)]);
        assert_eq!(got, [15.0, 15.0, 5.0, 5.0, 12.0]);
    }

    #[test]
    fn a_displacement_grows_with_the_transforms_around_it_only() {
        let got = reaches(&[(2, 10.0, 3.0), (4, 5.0, 2.0)]);
        assert_eq!(got, [25.0, 25.0, 5.0, 5.0, 0.0]);
        let got = reaches(&[(2, 10.0, 0.0), (4, f32::INFINITY, 1.0)]);
        assert_eq!(
            got[..2],
            [10.0, 10.0],
            "nothing in a box scaled to 0 is seen"
        );
    }

    #[test]
    fn a_rotation_stretches_across_the_diagonal() {
        let matrix = |rotation_scale| gpui::TransformationMatrix {
            rotation_scale,
            translation: [0.0; 2],
        };
        assert_eq!(stretch(&matrix([[0.0, -1.0], [1.0, 0.0]])), 1.0);
        assert_eq!(stretch(&matrix([[0.6, -0.8], [0.8, 0.6]])), 1.4000001);
        assert_eq!(stretch(&matrix([[-2.0, 0.0], [0.0, 1.0]])), 2.0);
    }
}
