//! `layout-transition`. Layout puts an element in its new box at once; prepaint compares that box
//! with the last one and draws the element on its way there, by a translation of its subtree and a
//! drawn size of its own. Nothing here restyles or lays out.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{point, px, size, Bounds, Pixels, Point, TransformationMatrix, Window};
use sk_css::{BoxMotion, LayoutTransition};

use crate::idmap::IdMap;
use crate::tree::{self, Tree};
use crate::windows::{self, WinKey};

/// How long after a new window size boxes still follow layout: handlers of `resize` and
/// `ResizeObserver` change the page a frame or two later.
const RESIZE_SETTLES: Duration = Duration::from_millis(150);

/// A box last seen by a draw. Boxes are `x, y, width, height` in CSS pixels, relative to
/// [`Place::anchor`] and without scrolling.
struct Record {
    win: WinKey,
    place: Place,
    to: [f32; 4],
    /// Where the window showed it.
    drawn: [f32; 4],
    motion: Option<BoxMotion>,
    /// The draw of the window that last had it.
    draw: u64,
    /// The frame it appeared in ([`SHOWING`]). Until that one is shown it takes its place at once:
    /// a script that measures what it has just inserted positions it before anyone has seen it.
    new_in: u64,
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
    /// Their parents.
    parents: HashSet<u32>,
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
}

/// Drawing starts again, for a frame or for a script that measures.
pub(crate) fn after_presented() {
    if PRESENTED.take() {
        SHOWING.set(SHOWING.get() + 1);
    }
}

/// A window's build is about to prepaint every element it still renders.
pub(crate) fn begin_frame(window: &Window, now: Instant) {
    if !USED.get() {
        return;
    }
    let mut reflowing = HashSet::new();
    tree::moving_nodes(now, &mut reflowing);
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
            return;
        }
        if crate::in_sync_layout() {
            after_presented();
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
        let nodes = draw.reflowing.iter().flatten();
        draw.parents =
            tree::read_tree(|t| nodes.filter_map(|&id| Some(t.node(id)?.parent)).collect());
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
            parents: HashSet::new(),
        }
    }

    fn resizing(&self) -> bool {
        self.resized
            .is_some_and(|at| self.now.saturating_duration_since(at) < RESIZE_SETTLES)
    }

    fn reflows(&self, id: u32) -> bool {
        self.reflowing.iter().any(|nodes| nodes.contains(&id))
    }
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
    /// A CSS motion moves this box by layout, frame by frame.
    reflowed: bool,
}

/// Takes scrolling, stickiness and the anchor's own position off `bounds`.
fn locate(
    t: &Tree,
    state: &State,
    draw: &Draw,
    id: u32,
    bounds: Bounds<Pixels>,
    win: WinKey,
) -> Found {
    let shift = crate::sticky::shift_of(id);
    let mut x = f32::from(bounds.origin.x) - shift.0;
    let mut y = f32::from(bounds.origin.y) - shift.1;
    let mut place = Place::default();
    let mut reflowed = false;
    let mut cur = id;
    for _ in 0..4096 {
        reflowed |= draw.reflows(cur)
            || t.node(cur)
                .is_some_and(|n| draw.parents.contains(&n.parent));
        let above = crate::scroll::scroll_parent(t, cur);
        if above == 0 {
            break;
        }
        if let Some((dx, dy)) = crate::render::scroll_offset(above) {
            x -= dx;
            y -= dy;
            if place.scroller == 0 {
                place.scroller = above;
            }
        }
        let anchor = state
            .records
            .get(&above)
            .is_some_and(|r| r.win == win && r.draw == draw.number)
            && t.node(above).is_some_and(tracked);
        if anchor {
            if let Some((ax, ay, ..)) = windows::peek(win, |w| w.rect(above)).flatten() {
                x -= ax;
                y -= ay;
            }
            place.anchor = above;
            reflowed |= draw.reflows(above);
            break;
        }
        let shift = crate::sticky::shift_of(above);
        x -= shift.0;
        y -= shift.1;
        cur = above;
    }
    Found {
        place,
        origin: (x, y),
        reflowed,
    }
}

impl Record {
    fn shown(&self, now: Instant) -> [f32; 4] {
        self.motion.as_ref().map_or(self.to, |m| m.value(now))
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
    if !USED.replace(true) && !crate::in_sync_layout() {
        presented();
    }
    STATE.with_borrow_mut(|state| {
        state
            .draws
            .entry(win)
            .or_insert_with(|| Draw::first(window, crate::containers::layout_time()));
        let draw = &state.draws[&win];
        let (now, number, presented) = (draw.now, draw.number, draw.presented);
        let found = tree::read_tree(|t| locate(t, state, draw, id, bounds, win));
        let follow = found.reflowed || draw.resizing() || tree::env().reduce_motion;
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

        let before = state
            .records
            .remove(&id)
            .filter(|r| r.win == win && r.draw >= presented);
        let new_in = before.as_ref().map_or(SHOWING.get(), |r| r.new_in);
        let new = before.is_some() && new_in == SHOWING.get();
        let still = |by: [f32; 4]| follow || new || by.iter().all(|d| d.abs() <= 1.01 / scale);
        let start = |shown, velocity| BoxMotion::new(spec, shown, to, velocity, now, scale);
        let motion = match before {
            Some(mut r) if r.place == found.place => {
                let by = minus(to, r.to);
                if still(by) {
                    if let Some(motion) = &mut r.motion {
                        motion.shift(by);
                    }
                    r.motion
                } else {
                    let velocity = r.motion.as_ref().map(|m| m.velocity(now));
                    start(r.shown(now), velocity.unwrap_or_default())
                }
            }
            Some(r) => from_window(r.drawn)
                .filter(|shown| !still(minus(to, *shown)))
                .and_then(|shown| {
                    let velocity = r.motion.as_ref().map(|m| m.velocity(now));
                    start(shown, velocity.unwrap_or_default())
                }),
            // The declaration came with this very change.
            None if matrix.is_unit() => windows::peek(win, |w| match w.prev_transformed_rect(id) {
                Some(_) => None,
                None => w.prev_rect(id),
            })
            .flatten()
            // Empty where it was `display: none`.
            .filter(|&(_, _, w, h)| w > 0.0 || h > 0.0)
            .and_then(|(x, y, w, h)| from_window([x, y, w, h]))
            .filter(|shown| !still(minus(to, *shown)))
            .and_then(|shown| start(shown, Vec::new())),
            None => None,
        };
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
                place: found.place,
                to,
                drawn: [f32::from(at.x), f32::from(at.y), shown[2], shown[3]],
                motion,
                draw: number,
                new_in,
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
                r.motion.is_some()
                    && state.draws.get(&r.win).is_some_and(|d| d.number == r.draw)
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
