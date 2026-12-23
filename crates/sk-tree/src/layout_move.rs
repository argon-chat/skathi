//! `layout-transition`. Layout puts an element in its new box at once; prepaint compares that box
//! with the last one and draws the element on its way there, by a translation of its subtree and a
//! drawn size of its own. Nothing here restyles or lays out.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{point, px, size, Bounds, LayoutId, Pixels, Point, TransformationMatrix, Window};
use sk_css::{BoxMotion, LayoutTransition};

use crate::idmap::IdMap;
use crate::tree::{self, Tree};
use crate::windows::{self, Rect, WinKey};

/// How long after a new window size boxes still follow layout: handlers of `resize` and
/// `ResizeObserver` change the page a frame or two later.
const RESIZE_SETTLES: Duration = Duration::from_millis(150);

struct Record {
    win: WinKey,
    /// As the last draw left it.
    pose: Pose,
    /// As the user saw it before that draw's frame. A script can force several layouts between two
    /// frames, and only what they add up to is a move. `None` for an element nobody has seen yet:
    /// it takes its place at once.
    seen: Option<Pose>,
}

/// Boxes are `x, y, width, height` in CSS pixels, relative to [`Place::anchor`] and without
/// scrolling.
struct Pose {
    /// `None` when only `drawn` is known.
    place: Option<Place>,
    to: [f32; 4],
    /// The scrolling taken off `to`.
    scrolled: (f32, f32),
    /// Where the window showed it.
    drawn: [f32; 4],
    motion: Option<BoxMotion>,
    /// The number of its draw.
    draw: u64,
}

/// What the position is relative to: another anchor or scroll container is another place, even at
/// the same coordinates.
#[derive(Clone, Copy, Default, PartialEq)]
struct Place {
    /// The nearest ancestor with a `layout-transition`, which carries the element along.
    anchor: u32,
    scroller: u32,
}

struct Draw {
    number: u64,
    /// The draw the user saw last.
    presented: u64,
    showing: u64,
    now: Instant,
    viewport: gpui::Size<Pixels>,
    scale: f32,
    resized: Option<Instant>,
    /// Nodes whose own CSS motion changes layout, for this shown frame and the one before: the last
    /// step of a motion lands when it no longer runs.
    reflowing: [HashSet<u32>; 2],
    /// What the layout engine calls the ancestors of those nodes.
    layouts: IdMap<Option<LayoutId>>,
    /// How far those motions reach in this draw, worked out when its first box is placed.
    reach: Option<Reach>,
}

#[derive(Default)]
struct State {
    records: IdMap<Record>,
    draws: HashMap<WinKey, Draw>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static USED: Cell<bool> = const { Cell::new(false) };
    /// Counts what the user has seen: every draw that leads up to one shown frame has its number.
    static SHOWING: Cell<u64> = const { Cell::new(1) };
    static PRESENTED: Cell<bool> = const { Cell::new(false) };
    /// A script forced the last draw and it has not been shown.
    static FORCED: Cell<bool> = const { Cell::new(false) };
    static OUTDATED: Cell<bool> = const { Cell::new(false) };
    /// The build that has begun has to report layouts to [`note_layout`].
    static WATCHING: Cell<bool> = const { Cell::new(false) };
}

/// The declaration of a node, `None` for `none`.
pub(crate) fn spec_of(extras: &sk_css::Extras) -> Option<LayoutTransition> {
    extras.layout_transition.flatten()
}

pub(crate) fn tracked(node: &tree::Node) -> bool {
    node.computed
        .as_ref()
        .is_some_and(|cs| spec_of(&cs.extras).is_some())
}

/// The window shows what was drawn last.
pub(crate) fn presented() {
    PRESENTED.set(true);
    FORCED.set(false);
}

/// Drawing starts again, for a frame or for a script that measures.
pub(crate) fn after_presented() {
    if PRESENTED.take() {
        SHOWING.set(SHOWING.get() + 1);
        crate::timeline::forget_reflowed();
    } else if !USED.get() {
        crate::timeline::forget_reflowed();
    }
}

/// A box has been scrolled. A repaint moves what is in it, but a move that a forced draw began has
/// to be worked out again: the scrolling may belong to the change that caused it.
pub(crate) fn scrolled() {
    if FORCED.get()
        && STATE.with_borrow(|state| state.records.values().any(|r| r.pose.motion.is_some()))
    {
        OUTDATED.set(true);
    }
}

pub(crate) fn owes_layout() -> bool {
    OUTDATED.get()
}

/// A window's build is about to prepaint every element it still renders.
pub(crate) fn begin_frame(window: &Window, now: Instant) {
    if !USED.get() {
        return;
    }
    OUTDATED.set(false);
    let mut reflowing = HashSet::new();
    tree::moving_nodes(now, &mut reflowing);
    crate::timeline::reflowed(&mut reflowing);
    tree::read_tree(|t| {
        reflowing.retain(|&id| {
            t.node(id)
                .and_then(|n| n.computed.as_ref())
                .and_then(|cs| tree::animation_overlay(id, &cs.base, now))
                .is_some_and(|sample| changes_layout(&sample))
        });
    });
    STATE.with_borrow_mut(|state| {
        if state.records.is_empty() {
            state.draws.clear();
            USED.set(false);
            WATCHING.set(false);
            return;
        }
        if crate::in_sync_layout() {
            after_presented();
            FORCED.set(true);
        } else {
            presented();
        }
        let draw = state
            .draws
            .entry(windows::key(window))
            .or_insert_with(|| Draw::first(window, now));
        if draw.viewport != window.viewport_size() || draw.scale != window.scale_factor() {
            draw.resized = Some(now);
            draw.viewport = window.viewport_size();
            draw.scale = window.scale_factor();
        }
        draw.now = now;
        if draw.showing != SHOWING.get() {
            draw.showing = SHOWING.get();
            draw.presented = draw.number;
            draw.reflowing.swap(0, 1);
        }
        draw.number += 1;
        draw.reflowing[0] = reflowing;
        draw.reach = None;
        draw.layouts.clear();
        tree::read_tree(|t| {
            for &id in draw.reflowing.iter().flatten() {
                let mut above = parent_of(t, id);
                while above != 0 && draw.layouts.insert(above, None).is_none() {
                    above = parent_of(t, above);
                }
            }
        });
        WATCHING.set(!draw.layouts.is_empty());
    });
}

fn changes_layout(sample: &gpui::StyleRefinement) -> bool {
    let layout = gpui::StyleRefinement {
        display: sample.display,
        size: sample.size.clone(),
        min_size: sample.min_size.clone(),
        max_size: sample.max_size.clone(),
        margin: sample.margin.clone(),
        padding: sample.padding.clone(),
        border_widths: sample.border_widths.clone(),
        inset: sample.inset.clone(),
        gap: sample.gap.clone(),
        flex_basis: sample.flex_basis,
        flex_grow: sample.flex_grow,
        flex_shrink: sample.flex_shrink,
        aspect_ratio: sample.aspect_ratio,
        text: gpui::TextStyleRefinement {
            font_size: sample.text.font_size,
            line_height: sample.text.line_height,
            ..Default::default()
        },
        ..Default::default()
    };
    layout != gpui::StyleRefinement::default()
}

impl Draw {
    fn first(window: &Window, now: Instant) -> Self {
        Draw {
            number: 1,
            presented: 0,
            showing: SHOWING.get(),
            now,
            viewport: window.viewport_size(),
            scale: window.scale_factor(),
            resized: None,
            reflowing: Default::default(),
            layouts: IdMap::default(),
            reach: None,
        }
    }

    fn resizing(&self) -> bool {
        self.resized
            .is_some_and(|at| self.now.saturating_duration_since(at) < RESIZE_SETTLES)
    }
}

/// The part of the page the running CSS motions lay out again.
#[derive(Default)]
struct Reach {
    /// The nodes that move by a motion of their own.
    own: HashSet<u32>,
    /// Ancestors that took another size from one inside them.
    grown: HashSet<u32>,
    /// Boxes whose children give way to one of the above.
    parents: HashSet<u32>,
}

impl Reach {
    fn of(t: &Tree, draw: &Draw, w: &windows::WindowState, window: &Window) -> Self {
        let mut reach = Reach::default();
        let resized = |id: u32| {
            let now = draw.layouts.get(&id).copied().flatten();
            let now = now.and_then(|layout| window.vn_unrounded_layout_size(layout));
            match (now, w.prev_exact(id)) {
                (Some(now), Some(before)) => {
                    (f32::from(now.width), f32::from(now.height)) != before
                }
                // No box of its own, as under `display: contents`.
                _ => true,
            }
        };
        for &id in draw.reflowing.iter().flatten() {
            reach.own.insert(id);
            let mut cur = id;
            while !out_of_flow(t, cur) {
                let above = parent_of(t, cur);
                if above == 0 {
                    break;
                }
                reach.parents.insert(above);
                if !resized(above) || !reach.grown.insert(above) {
                    break;
                }
                cur = above;
            }
        }
        reach
    }

    /// Whether `id` has another size than in the last draw because of a motion.
    fn resizes(&self, t: &Tree, w: &windows::WindowState, id: u32) -> bool {
        let mut cur = id;
        for _ in 0..4096 {
            let sizes = [w.rect(cur), w.prev_rect(cur)].map(|r| r.map(|r| (r.2, r.3)));
            if cur == 0 || (sizes[0] == sizes[1] && sizes[0].is_some()) {
                return false;
            }
            let above = parent_of(t, cur);
            if self.own.contains(&cur) || self.grown.contains(&cur) || self.parents.contains(&above)
            {
                return true;
            }
            cur = above;
        }
        false
    }

    /// Whether a motion is what moved or resized `id` within `anchor`. Its ancestors have
    /// prepainted, so each step up to there tells whether that box moved in the one around it.
    fn moves(&self, t: &Tree, w: &windows::WindowState, id: u32, rect: Rect, anchor: u32) -> bool {
        if self.own.is_empty() {
            return false;
        }
        if self.own.contains(&id) || self.grown.contains(&id) {
            return true;
        }
        let mut cur = id;
        let mut now = Some(rect);
        for _ in 0..4096 {
            let above = parent_of(t, cur);
            if above == 0 {
                return false;
            }
            let within = |a: Option<Rect>, b: Option<Rect>| {
                let (a, b) = (a?, b?);
                let size = if cur == id { (a.2, a.3) } else { (0.0, 0.0) };
                Some((a.0 - b.0, a.1 - b.1, size))
            };
            let above_now = w.rect(above);
            let place = within(now, above_now);
            let moved = place.is_none() || place != within(w.prev_rect(cur), w.prev_rect(above));
            if self.own.contains(&above)
                || moved && (self.parents.contains(&above) || self.resizes(t, w, above))
            {
                return true;
            }
            if above == anchor {
                return false;
            }
            (cur, now) = (above, above_now);
        }
        false
    }
}

fn parent_of(t: &Tree, id: u32) -> u32 {
    t.node(id).map_or(0, |n| n.parent)
}

fn out_of_flow(t: &Tree, id: u32) -> bool {
    t.node(id)
        .and_then(|n| n.computed.as_ref())
        .is_some_and(|cs| {
            cs.base.position == Some(gpui::Position::Absolute) || cs.extras.fixed == Some(true)
        })
}

#[inline]
pub(crate) fn watching() -> bool {
    WATCHING.get()
}

/// While [`watching`]: `id` is laid out as `layout` in the draw that has begun.
pub(crate) fn note_layout(id: u32, layout: LayoutId, window: &Window) {
    STATE.with_borrow_mut(|state| {
        if let Some(draw) = state.draws.get_mut(&windows::key(window)) {
            if let Some(slot) = draw.layouts.get_mut(&id) {
                *slot = Some(layout);
            }
        }
    });
}

pub(crate) fn window_closed(win: WinKey) {
    STATE.with_borrow_mut(|state| {
        state.draws.remove(&win);
        state.records.retain(|_, r| r.win != win);
    });
}

/// How to draw a box that is not where layout has it.
#[derive(Clone, Copy)]
pub(crate) struct Moved {
    pub matrix: TransformationMatrix,
    /// The laid-out origin with the drawn size; `matrix` applies to it.
    pub bounds: Bounds<Pixels>,
}

struct Found {
    place: Place,
    origin: (f32, f32),
    scrolled: (f32, f32),
}

/// Takes scrolling, stickiness, the shift of a box that follows a scrolled `position-anchor` and the
/// anchor's own position off `bounds`.
fn locate(
    t: &Tree,
    state: &State,
    draw: &Draw,
    id: u32,
    bounds: Bounds<Pixels>,
    win: WinKey,
) -> Found {
    let shift = crate::sticky::shift_of(id);
    let mut x = f32::from(bounds.origin.x) - shift.0 - crate::text_roll::shift_of(id);
    let mut y = f32::from(bounds.origin.y) - shift.1;
    let mut place = Place::default();
    let mut scrolled = crate::anchor::shift_of(id);
    x -= scrolled.0;
    y -= scrolled.1;
    let mut cur = id;
    for _ in 0..4096 {
        let above = crate::scroll::scroll_parent(t, cur);
        if above == 0 {
            break;
        }
        if let Some((dx, dy)) = crate::render::scroll_offset(above) {
            x -= dx;
            y -= dy;
            scrolled = (scrolled.0 + dx, scrolled.1 + dy);
            if place.scroller == 0 {
                place.scroller = above;
            }
        }
        let anchor = state
            .records
            .get(&above)
            .is_some_and(|r| r.win == win && r.pose.draw == draw.number)
            && t.node(above).is_some_and(tracked);
        if anchor {
            if let Some((ax, ay, ..)) = windows::peek(win, |w| w.rect(above)).flatten() {
                x -= ax;
                y -= ay;
            }
            place.anchor = above;
            break;
        }
        let shift = crate::sticky::shift_of(above);
        let followed = crate::anchor::shift_of(above);
        x -= shift.0 + followed.0 + crate::text_roll::shift_of(above);
        y -= shift.1 + followed.1;
        scrolled = (scrolled.0 + followed.0, scrolled.1 + followed.1);
        cur = above;
    }
    Found {
        place,
        origin: (x, y),
        scrolled,
    }
}

impl Pose {
    fn shown(&self, now: Instant) -> [f32; 4] {
        self.motion.as_ref().map_or(self.to, |m| m.value(now))
    }

    fn velocity(&self, now: Instant) -> Vec<f32> {
        self.motion
            .as_ref()
            .map(|m| m.velocity(now))
            .unwrap_or_default()
    }

    fn shift(&mut self, by: [f32; 4]) {
        for edges in [&mut self.to, &mut self.drawn] {
            *edges = std::array::from_fn(|i| edges[i] + by[i]);
        }
        if let Some(motion) = &mut self.motion {
            motion.shift(by);
        }
    }
}

fn map(matrix: TransformationMatrix, at: Point<Pixels>, scale: f32) -> Point<Pixels> {
    if matrix.is_unit() {
        return at;
    }
    matrix.apply(at * scale) / scale
}

fn minus(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Where `id`, laid out at `bounds`, is drawn in this frame; `None` where layout has it. Called
/// from its prepaint, with the ancestors' transforms in force.
pub(crate) fn place(
    id: u32,
    spec: &LayoutTransition,
    bounds: Bounds<Pixels>,
    window: &Window,
) -> Option<Moved> {
    let win = windows::key(window);
    let matrix = window.element_transform();
    let scale = window.scale_factor();
    if !USED.replace(true) {
        if crate::in_sync_layout() {
            FORCED.set(true);
        } else {
            presented();
        }
    }
    STATE.with_borrow_mut(|state| {
        state
            .draws
            .entry(win)
            .or_insert_with(|| Draw::first(window, crate::containers::layout_time()));
        let draw = &state.draws[&win];
        if draw.reach.is_none() {
            let reach = windows::peek(win, |w| tree::read_tree(|t| Reach::of(t, draw, w, window)));
            if let Some(draw) = state.draws.get_mut(&win) {
                draw.reach = reach;
            }
        }
        let draw = &state.draws[&win];
        let (now, number, presented) = (draw.now, draw.number, draw.presented);
        let found = tree::read_tree(|t| locate(t, state, draw, id, bounds, win));
        let reflowed = draw.reach.as_ref().is_some_and(|reach| {
            let rect = crate::render::rect_of(bounds);
            let moves =
                |w: &_| tree::read_tree(|t| reach.moves(t, w, id, rect, found.place.anchor));
            windows::peek(win, moves) == Some(true)
        });
        let follow = reflowed || draw.resizing() || tree::env().reduce_motion;
        let to = [
            found.origin.0,
            found.origin.1,
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ];
        // A place in the window, in the coordinates of `to`.
        let from_window = |at: [f32; 4]| {
            let at_point = map(matrix.inverse()?, point(px(at[0]), px(at[1])), scale);
            Some([
                f32::from(at_point.x - bounds.origin.x) + to[0],
                f32::from(at_point.y - bounds.origin.y) + to[1],
                at[2],
                at[3],
            ])
        };

        let last = state
            .records
            .remove(&id)
            .filter(|r| r.win == win && r.pose.draw >= presented);
        let last_at = last.as_ref().map(|r| (r.pose.place, r.pose.to));
        let mut seen = match last {
            Some(r) if r.pose.draw == presented => Some(r.pose),
            Some(r) => r.seen,
            // The declaration came with this very change.
            None if matrix.is_unit() => windows::peek(win, |w| match w.prev_transformed_rect(id) {
                Some(_) => None,
                None => w.prev_rect(id),
            })
            .flatten()
            // Empty where it was `display: none`.
            .filter(|&(_, _, w, h)| w > 0.0 || h > 0.0)
            .map(|(x, y, w, h)| Pose {
                place: None,
                to: [x, y, w, h],
                scrolled: (0.0, 0.0),
                drawn: [x, y, w, h],
                motion: None,
                draw: presented,
            }),
            None => None,
        };
        if follow {
            seen = match last_at {
                Some((place, at)) if place == Some(found.place) => seen.map(|mut seen| {
                    seen.shift(minus(to, at));
                    seen
                }),
                _ => None,
            };
        }
        let still = |by: [f32; 4]| by.iter().all(|d| d.abs() <= 1.01 / scale);
        let start = |shown, velocity| BoxMotion::new(spec, shown, to, velocity, now, scale);
        let motion = seen.as_ref().and_then(|seen| {
            if seen.place != Some(found.place) {
                return from_window(seen.drawn)
                    .filter(|shown| !still(minus(to, *shown)))
                    .and_then(|shown| start(shown, seen.velocity(now)));
            }
            let by = minus(to, seen.to);
            // Rows put in above what is in view, with the scroll position moved along.
            let held = seen.scrolled != found.scrolled
                && (by[0] + found.scrolled.0 - seen.scrolled.0).abs() <= 1.01
                && (by[1] + found.scrolled.1 - seen.scrolled.1).abs() <= 1.01
                && by[2..].iter().all(|d| d.abs() <= 1.01);
            if !held && !still(by) {
                return start(seen.shown(now), seen.velocity(now));
            }
            let mut motion = seen.motion.clone()?;
            motion.shift(by);
            Some(motion)
        });
        let motion = motion.filter(|m| !tree::env().reduce_motion && !m.finished(now));

        let shown = motion.as_ref().map_or(to, |m| m.value(now));
        let offset = point(px(shown[0] - to[0]), px(shown[1] - to[1]));
        let at = map(matrix, bounds.origin + offset, scale);
        let moved = motion.is_some().then(|| Moved {
            matrix: TransformationMatrix::unit().translate(offset.scale(scale)),
            bounds: Bounds::new(bounds.origin, size(px(shown[2]), px(shown[3]))),
        });
        state.records.insert(
            id,
            Record {
                win,
                pose: Pose {
                    place: Some(found.place),
                    to,
                    scrolled: found.scrolled,
                    drawn: [f32::from(at.x), f32::from(at.y), shown[2], shown[3]],
                    motion,
                    draw: number,
                },
                seen,
            },
        );
        moved
    })
}

/// Elements on their way, as their windows last drew them.
pub(crate) fn moving(t: &Tree) -> Vec<u32> {
    if !USED.get() {
        return Vec::new();
    }
    STATE.with_borrow(|state| {
        state
            .records
            .iter()
            .filter(|(id, r)| {
                r.pose.motion.is_some()
                    && state
                        .draws
                        .get(&r.win)
                        .is_some_and(|d| d.number == r.pose.draw)
                    && t.animation_attached(**id)
            })
            .map(|(&id, _)| id)
            .collect()
    })
}

pub(crate) fn gc(live: &dyn Fn(u32) -> bool) {
    if USED.get() {
        STATE.with_borrow_mut(|state| state.records.retain(|&id, _| live(id)));
    }
}
