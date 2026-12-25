//! `Range.getClientRects()` and `getBoundingClientRect()`: the boxes of the elements and of the glyphs
//! between two boundary points.
//!
//! A frame keeps no text's layout. The first read of a text asks for it ([`WANTED`]) and lays the page
//! out again; the text then keeps it up to date until nobody has read it for [`KEEP_BUILDS`].

use std::cell::{Cell, RefCell};

use gpui::{TextAlign, TextLayout, TransformationMatrix, Window};
use sk_css::{TextTransform, WhiteSpaceMode};

use crate::idmap::IdMap;
use crate::selection::{self, Pos};
use crate::tree::{self, Kind, Tree};
use crate::windows::Rect;

/// Frames a text nobody reads goes on keeping its layout for.
const KEEP_BUILDS: u64 = 120;

struct Laid {
    layout: TextLayout,
    align: TextAlign,
    matrix: TransformationMatrix,
    scale: f32,
    /// The painted corner of the element around the text, which a later frame may only have moved.
    corner: Option<(f32, f32)>,
    ws: Option<WhiteSpaceMode>,
    case: Option<TextTransform>,
}

struct Wanted {
    read_at: u64,
    /// `None` after a layout that was asked for: the text made no box.
    laid: Option<Laid>,
}

thread_local! {
    static WANTED: RefCell<IdMap<Wanted>> = RefCell::new(IdMap::default());
    static ANY: Cell<bool> = const { Cell::new(false) };
}

/// Whether the text element being built for `holder` has to report to [`note`].
pub(crate) fn wanted(holder: u32) -> bool {
    ANY.get()
        && WANTED.with_borrow_mut(|wanted| {
            let Some(entry) = wanted.get_mut(&holder) else {
                return false;
            };
            let read = crate::render::build_count().wrapping_sub(entry.read_at) <= KEEP_BUILDS;
            // Built inside a `display: none`, it is never prepainted.
            entry.laid = None;
            if !read {
                wanted.remove(&holder);
                ANY.set(!wanted.is_empty());
            }
            read
        })
}

/// The element whose rectangle a text's boxes move with.
fn owner(t: &Tree, holder: u32) -> u32 {
    match t.node(holder) {
        Some(node) if node.kind == Kind::Text => node.parent,
        _ => holder,
    }
}

/// Called when the text is prepainted.
pub(crate) fn note(
    holder: u32,
    layout: TextLayout,
    ws: Option<WhiteSpaceMode>,
    case: Option<TextTransform>,
    window: &Window,
) {
    let matrix = window.element_transform();
    let scale = window.scale_factor();
    let owner = tree::read_tree(|t| owner(t, holder));
    let corner = crate::render::bounds_here(window, owner).map(|(x, y, w, h)| {
        let bounds = gpui::Bounds::new(
            gpui::point(gpui::px(x), gpui::px(y)),
            gpui::size(gpui::px(w), gpui::px(h)),
        );
        let painted = gpui::transform_bounds(matrix, bounds, scale);
        (painted.origin.x.into(), painted.origin.y.into())
    });
    let laid = Laid {
        layout,
        align: window.text_style().text_align,
        matrix,
        scale,
        corner,
        ws,
        case,
    };
    WANTED.with_borrow_mut(|wanted| {
        if let Some(entry) = wanted.get_mut(&holder) {
            entry.laid = Some(laid);
        }
    });
}

pub(crate) fn gc(live: &impl Fn(u32) -> bool) {
    if ANY.get() {
        WANTED.with_borrow_mut(|wanted| {
            wanted.retain(|&id, _| live(id));
            ANY.set(!wanted.is_empty());
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// An element wholly in the range, inside one that is not.
    Element(u32),
    /// UTF-16 offsets into the text.
    Text { holder: u32, from: u32, to: u32 },
}

/// What of node `id` is between `start` and `end`, the paths of the boundary points from it; `None` for
/// a boundary outside it.
fn collect(
    t: &Tree,
    id: u32,
    start: Option<&[u32]>,
    end: Option<&[u32]>,
    covered: bool,
    out: &mut Vec<Part>,
) {
    let Some(node) = t.node(id) else { return };
    let whole = start.is_none() && end.is_none();
    if node.kind == Kind::Element && whole && !covered {
        out.push(Part::Element(id));
    }
    let own = node.kind == Kind::Element && !node.text.is_empty();
    if node.kind == Kind::Text || own {
        let len = selection::utf16_len(&node.text);
        // An element's own text stands for its one child.
        let at = |offset: u32| if own { offset * len } else { offset };
        let from = start.and_then(|path| path.first()).map_or(0, |o| at(*o));
        let to = end.and_then(|path| path.first()).map_or(len, |o| at(*o));
        let (holder, to) = (id, to.min(len));
        if from <= to && !(own && from == to) {
            out.push(Part::Text { holder, from, to });
        }
        return;
    }
    // Which child a boundary is in or before, and its path from there.
    let split = |path: &[u32]| (path[0] as usize, path.len() > 1);
    let start = start.filter(|path| !path.is_empty());
    let end = end.filter(|path| !path.is_empty());
    let first = start.map_or(0, |path| path[0] as usize);
    let past = end.map_or(node.children.len(), |path| {
        let (at, inside) = split(path);
        (at + usize::from(inside)).min(node.children.len())
    });
    for (ix, &child) in node.children.iter().enumerate().take(past).skip(first) {
        let inside = |path: &&[u32]| split(path) == (ix, true);
        let start = start.filter(inside).map(|path| &path[1..]);
        let end = end.filter(inside).map(|path| &path[1..]);
        collect(t, child, start, end, covered || whole, out);
    }
}

fn parts(t: &Tree, start: Pos, end: Pos) -> Vec<Part> {
    let (Some(start), Some(end)) = (selection::key(t, start), selection::key(t, end)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect(t, t.root, Some(&start), Some(&end), false, &mut out);
    out
}

/// Has the texts among `parts` laid out, if a layout can be forced now.
fn lay_out(parts: &[Part]) {
    let now = crate::render::build_count();
    let mut asked = Vec::new();
    WANTED.with_borrow_mut(|wanted| {
        for part in parts {
            let Part::Text { holder, .. } = *part else {
                continue;
            };
            let entry = wanted.entry(holder).or_insert_with(|| {
                asked.push(holder);
                Wanted {
                    read_at: now,
                    laid: None,
                }
            });
            entry.read_at = now;
        }
        ANY.set(!wanted.is_empty());
    });
    if !asked.is_empty() {
        tree::with_tree(|t| asked.iter().for_each(|&holder| t.touch_repaint(holder)));
    }
    if crate::layout_owed() {
        crate::sync_layout_by(crate::perf::SyncCaller::Bounds);
    }
}

fn text_rects(holder: u32, from: u32, to: u32) -> Vec<Rect> {
    let owner = tree::read_tree(|t| owner(t, holder));
    let Some(now) = crate::dom::transformed(owner).or_else(|| crate::dom::bounds(owner).0) else {
        return Vec::new();
    };
    WANTED.with_borrow(|wanted| {
        let Some(laid) = wanted.get(&holder).and_then(|entry| entry.laid.as_ref()) else {
            // The layout asked for could not be made yet; a text that makes no box has none.
            return if crate::layout_owed() {
                vec![now]
            } else {
                Vec::new()
            };
        };
        let map = tree::read_tree(|t| selection::map_of(t, holder, laid.ws, laid.case));
        let Some(map) = map.filter(|map| !map.is_empty()) else {
            return Vec::new();
        };
        let (dx, dy) = (laid.corner).map_or((0.0, 0.0), |(x, y)| (now.0 - x, now.1 - y));
        (laid.layout)
            .vn_range_boxes(map.to_display(from)..map.to_display(to), laid.align)
            .into_iter()
            .map(|glyphs| {
                let drawn = gpui::transform_bounds(laid.matrix, glyphs, laid.scale);
                let (x, y) = (f32::from(drawn.origin.x), f32::from(drawn.origin.y));
                let (w, h) = (f32::from(drawn.size.width), f32::from(drawn.size.height));
                (x + dx, y + dy, w, h)
            })
            .collect()
    })
}

/// The boxes from `start` to `end`, in document order and from the app root's corner. While the host
/// cannot lay out, as while the platform dispatches input, a text not read before answers with the box
/// of its element.
pub(crate) fn between(start: Pos, end: Pos) -> Vec<Rect> {
    let parts = tree::read_tree(|t| parts(t, start, end));
    if parts.is_empty() {
        return Vec::new();
    }
    lay_out(&parts);
    parts
        .into_iter()
        .flat_map(|part| match part {
            Part::Element(id) => crate::geometry_js::element_rects(id),
            Part::Text { holder, from, to } => text_rects(holder, from, to),
        })
        .collect()
}

/// The box around `rects`. An empty one counts only when all are.
pub(crate) fn around(rects: &[Rect]) -> Rect {
    let filled = rects.iter().filter(|r| r.2 > 0.0 && r.3 > 0.0);
    let corners = filled.map(|r| (r.0, r.1, r.0 + r.2, r.1 + r.3));
    corners
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
        .map(|(left, top, right, bottom)| (left, top, right - left, bottom - top))
        .or(rects.first().copied())
        .unwrap_or_default()
}
