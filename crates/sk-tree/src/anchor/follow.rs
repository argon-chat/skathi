//! Boxes that stand by a rectangle in the picture of a registered element. While the picture pans
//! or zooms they are placed again by what layout already knows of them, and moved in the frame on
//! screen. Only one whose size, or place among its fallbacks, would change needs a draw.

use std::cell::{Cell, RefCell};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{
    point, px, size, AlignItems, Bounds, DefiniteLength, Length, Pixels, Point,
    TransformationMatrix, VnCalcSize, VnFollowerMove, VnSizeBasis, Window,
};
use sk_css::anchor::{Field, Name, Position, Visibility, FIELDS};

use super::{
    sides, span, Body, Outcome, Placing, Plan, Pseudo, Spec, Surroundings, Target, PLACED,
};
use crate::sticky::Area;
use crate::tree::{read_tree, Tree};
use crate::windows::{self, Rect, WinKey};

/// How long a picture stands still before a draw brings up to date what a move leaves as it was:
/// the hover state, the sharpness of text, the accessibility tree.
const REST: Duration = Duration::from_millis(100);

/// [`REST`], or `SK_ANCHOR_REST_MS`: a test that looks at a frame before that draw may need longer.
fn rest() -> Duration {
    static MS: LazyLock<Option<u64>> =
        LazyLock::new(|| std::env::var("SK_ANCHOR_REST_MS").ok()?.trim().parse().ok());
    MS.map_or(REST, Duration::from_millis)
}

/// Layout rounds to device pixels.
const SLACK: f32 = 0.05;

thread_local! {
    static FOLLOWERS: RefCell<Vec<Follower>> = const { RefCell::new(Vec::new()) };
    /// The names boxes looked for in a picture that did not have them.
    static WANTED: RefCell<Vec<(WinKey, u32, Name)>> = const { RefCell::new(Vec::new()) };
    /// The boxes that stand by elements, and those. When one of those moves with a picture, only a
    /// draw takes the box along.
    static BY_NODES: RefCell<Vec<(WinKey, u32, u32)>> = const { RefCell::new(Vec::new()) };
    /// The elements whose picture places a `::before` or `::after`, which only a draw moves.
    static PSEUDOS: RefCell<Vec<(WinKey, u32)>> = const { RefCell::new(Vec::new()) };
    static RESTS_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(super) fn begin_frame(win: WinKey) {
    FOLLOWERS.with_borrow_mut(|all| all.retain(|f| f.win != win));
    WANTED.with_borrow_mut(|all| all.retain(|(w, ..)| *w != win));
    BY_NODES.with_borrow_mut(|all| all.retain(|(w, ..)| *w != win));
    PSEUDOS.with_borrow_mut(|all| all.retain(|(w, _)| *w != win));
    if windows::is_primary(win) {
        RESTS_AT.set(None);
    }
}

/// Where a box is drawn: its top left on a whole device pixel, and what it is scaled by from there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub at: Point<Pixels>,
    scale: Point<f32>,
}

impl Pose {
    pub fn new(at: (f32, f32), frame: Option<&Frame>, dpi: f32) -> Self {
        let at = point(px(at.0), px(at.1));
        let at = frame.map_or(at, |frame| frame.point_out(at));
        Self {
            at: at.map(|v| px((f32::from(v) * dpi).round() / dpi)),
            scale: frame.map_or(point(1., 1.), |frame| frame.scale),
        }
    }

    /// The scale about the top left, in device pixels.
    pub fn matrix(&self, dpi: f32) -> TransformationMatrix {
        if self.scale == point(1., 1.) {
            return TransformationMatrix::unit();
        }
        self.onto(self, self.scale, dpi)
    }

    /// From this pose to `to`.
    fn to(&self, to: &Self, dpi: f32) -> TransformationMatrix {
        let by = point(to.scale.x / self.scale.x, to.scale.y / self.scale.y);
        self.onto(to, by, dpi)
    }

    fn onto(&self, to: &Self, by: Point<f32>, dpi: f32) -> TransformationMatrix {
        let device = |v: Pixels| (f32::from(v) * dpi).round();
        TransformationMatrix {
            rotation_scale: [[by.x, 0.], [0., by.y]],
            translation: [
                device(to.at.x) - device(self.at.x) * by.x,
                device(to.at.y) - device(self.at.y) * by.y,
            ],
        }
    }
}

/// The world a box with `position-scale: anchor` is laid out in.
pub(super) struct Frame {
    origin: Point<f32>,
    scale: Point<f32>,
}

impl Frame {
    pub fn point_into_world(&self, at: Point<Pixels>) -> Point<Pixels> {
        point(
            px((f32::from(at.x) - self.origin.x) / self.scale.x),
            px((f32::from(at.y) - self.origin.y) / self.scale.y),
        )
    }

    fn point_out(&self, at: Point<Pixels>) -> Point<Pixels> {
        point(
            px(f32::from(at.x) * self.scale.x + self.origin.x),
            px(f32::from(at.y) * self.scale.y + self.origin.y),
        )
    }

    pub fn into_world(&self, mut around: Surroundings) -> Surroundings {
        let area = |a: Area| {
            let from = self.point_into_world(point(px(a.left), px(a.top)));
            let to = self.point_into_world(point(px(a.right), px(a.bottom)));
            Area {
                left: from.x.into(),
                top: from.y.into(),
                right: to.x.into(),
                bottom: to.y.into(),
            }
        };
        around.block = area(around.block);
        for anchor in &mut around.anchors {
            anchor.area = area(anchor.area);
            anchor.since = (anchor.since.0 / self.scale.x, anchor.since.1 / self.scale.y);
        }
        around
    }
}

/// `bounds`, laid out under `under`, as something under `ours` sees it.
pub(super) fn area_seen_from(
    ours: TransformationMatrix,
    under: TransformationMatrix,
    bounds: Bounds<Pixels>,
    window: &Window,
) -> Option<Area> {
    let mut bounds = bounds;
    if ours != under {
        bounds = window.transformed_bounds(ours.inverse()?.compose(under), bounds);
    }
    Some(Area::of((
        bounds.origin.x.into(),
        bounds.origin.y.into(),
        bounds.size.width.into(),
        bounds.size.height.into(),
    )))
}

/// Whether any of the anchor is inside the content box of its element.
pub(super) fn is_in_port(id: u32, name: &str) -> bool {
    let Some(drawn) = crate::element::drawn(id, name) else {
        return false;
    };
    let (a, port) = (drawn.area, drawn.port);
    a.right() >= port.left()
        && a.left() <= port.right()
        && a.bottom() >= port.top()
        && a.top() <= port.bottom()
}

/// The nearest element above `from` whose picture has the anchor `name`, unless something nearer
/// keeps the name to itself.
fn drawn_by(t: &Tree, from: u32, name: &Name) -> Option<u32> {
    let mut cur = from;
    while let Some(node) = t.node(cur) {
        if crate::element::drawn(cur, name).is_some() {
            return Some(cur);
        }
        if super::scopes(t, cur, name) {
            return None;
        }
        cur = node.parent;
    }
    None
}

impl Spec {
    pub(super) fn is_drawn(&self) -> bool {
        self.of.pseudo == Pseudo::None && self.targets().any(|t| t.node().is_none())
    }

    fn drawn(&self) -> impl Iterator<Item = (u32, &Name)> {
        self.targets().filter_map(|target| match target {
            Target::Drawn(id, name) => Some((*id, name)),
            Target::Node(_) => None,
        })
    }

    /// The default anchor, where a picture draws it: the only one whose zoom the box takes.
    fn drawn_default(&self) -> Option<(u32, &Name)> {
        match self.defaults.first()?.as_ref()? {
            Target::Drawn(id, name) => Some((*id, name)),
            Target::Node(_) => None,
        }
    }

    pub(super) fn frame(&self, scaled: bool, window: &Window) -> Option<Frame> {
        let (id, name) = self.drawn_default().filter(|_| scaled)?;
        self.frame_of(id, name, window.element_transform(), window)
    }

    /// Notes the used insets, which can change while the box stays where it is.
    fn note_insets(&self, insets: Option<[f32; 4]>) {
        let Some(insets) = insets else {
            return;
        };
        PLACED.with_borrow_mut(|all| {
            if let Some(placed) = all.get_mut(&self.of) {
                placed.insets = insets;
            }
        });
    }

    fn frame_of(
        &self,
        id: u32,
        name: &Name,
        ours: TransformationMatrix,
        window: &Window,
    ) -> Option<Frame> {
        let drawn = crate::element::drawn(id, name)?;
        let one = Bounds::new(
            drawn.origin.map(px),
            size(px(drawn.scale.x), px(drawn.scale.y)),
        );
        let one = area_seen_from(ours, drawn.transform, one, window)?;
        Some(Frame {
            origin: point(one.left, one.top),
            scale: point(one.width(), one.height()),
        })
    }
}

/// How a box was placed by a picture.
pub(super) struct Laid {
    pub pose: Pose,
    /// The static position.
    pub origin: Point<Pixels>,
    pub tries: bool,
    /// Whether it may be placed again without layout.
    pub stays: bool,
    /// In the units of its world for `position-scale: anchor`.
    pub around: Surroundings,
    pub look: Position,
    pub option: usize,
    pub visibility: Visibility,
    pub scaled: bool,
    pub zoom: f32,
    pub outcome: Outcome,
}

struct Follower {
    win: WinKey,
    spec: Spec,
    laid: Laid,
    /// Its surroundings in window px.
    around: Surroundings,
    ours: TransformationMatrix,
    now: Pose,
    hidden: bool,
    /// The rectangles of the box and what is in it, as they were drawn.
    rects: Vec<(u32, Rect, Option<Rect>)>,
}

/// What a picture that moved does to a box.
enum Step {
    Stays,
    Moves(Move),
    Draw,
}

struct Move {
    index: usize,
    pose: Pose,
    hidden: bool,
    insets: Option<[f32; 4]>,
    by: TransformationMatrix,
}

impl Body {
    /// Looks the names up in the pictures the box is in: the nearest one is before any element.
    pub(super) fn find_drawn(&mut self, window: &Window) {
        if self.spec.drawn_defaults.is_empty() {
            return;
        }
        let win = windows::key(window);
        let spec = &mut self.spec;
        read_tree(|t| {
            let parent = spec.of.parent(t);
            let find = |name: &Name, target: &mut Option<Target>| match drawn_by(t, parent, name) {
                Some(id) => {
                    *target = Some(Target::Drawn(id, name.clone()));
                    if spec.of.pseudo != Pseudo::None {
                        PSEUDOS.with_borrow_mut(|all| all.push((win, id)));
                    }
                }
                None => WANTED.with_borrow_mut(|all| {
                    let wanted = (win, parent, name.clone());
                    if !all.contains(&wanted) {
                        all.push(wanted);
                    }
                }),
            };
            for (name, target) in spec.drawn_defaults.iter().zip(&mut spec.defaults) {
                if let Some(name) = name {
                    find(name, target);
                }
            }
            for (name, target) in &mut spec.named {
                find(name, target);
            }
        });
    }

    /// Has the box, just prepainted, follow its picture.
    pub(super) fn follow(&mut self, window: &Window) {
        if !crate::element::none_live() {
            let win = windows::key(window);
            let nodes = self.spec.targets().filter_map(Target::node);
            let by = nodes.map(|node| (win, self.spec.of.node, node));
            BY_NODES.with_borrow_mut(|all| all.extend(by));
        }
        let Some(laid) = &self.drawn else {
            return;
        };
        let around = read_tree(|t| self.surroundings(t, window));
        let mut rects = Vec::new();
        read_tree(|t| {
            windows::here(window, |w| {
                let mut left = vec![self.spec.of.node];
                while let Some(id) = left.pop() {
                    if let Some(rect) = w.rect(id) {
                        rects.push((id, rect, w.transformed_rect(id)));
                    }
                    left.extend(t.node(id).into_iter().flat_map(|n| &n.children));
                }
            })
        });
        let laid = Laid {
            stays: laid.stays && laid.outcome.is_where_it_belongs(),
            around: laid.around.clone(),
            look: laid.look.clone(),
            outcome: laid.outcome.clone(),
            ..**laid
        };
        let follower = Follower {
            win: windows::key(window),
            spec: self.spec.clone(),
            around,
            ours: window.element_transform(),
            now: laid.pose,
            hidden: self.hidden,
            laid,
            rects,
        };
        FOLLOWERS.with_borrow_mut(|all| all.push(follower));
    }
}

impl Outcome {
    /// Where the box goes by the insets, the margins and the alignment alone.
    fn place(plan: &Plan, extent: (f32, f32), vertical: bool) -> f32 {
        let (start, end) = sides(vertical);
        let length = if vertical { extent.1 } else { extent.0 };
        let (from, to) = span(plan.area, vertical);
        let margins = &plan.margins;
        if let Some(axis) = &plan.aligned[usize::from(vertical)] {
            return axis.start(length + margins[start] + margins[end]) + margins[start] - from;
        }
        match (plan.insets[start], plan.insets[end]) {
            (None, Some(inset)) => to - from - inset - margins[end] - length,
            (inset, _) => inset.unwrap_or(0.) + margins[start],
        }
    }

    /// Layout may know of more, such as `margin: auto`.
    fn is_where_it_belongs(&self) -> bool {
        let at = |vertical| Self::place(&self.plan, self.extent, vertical);
        (at(false) - self.at.0).abs() < 1. && (at(true) - self.at.1).abs() < 1.
    }

    /// Whether layout by `plan` gives the box the size it has.
    fn keeps_size(&self, plan: &Plan, look: &Position) -> bool {
        let lengths = |field: Field| {
            (
                self.plan.lengths.px[field as usize],
                plan.lengths.px[field as usize],
            )
        };
        let same = FIELDS
            .into_iter()
            .filter(|f| !f.is_inset())
            .all(|field| match lengths(field) {
                (Some(a), Some(b)) => (a - b).abs() < SLACK,
                (a, b) => a == b,
            });
        let of_width = |edge: &Option<DefiniteLength>| matches!(edge, Some(DefiniteLength::Fraction(f)) if *f != 0.);
        let padding = &look.style.padding;
        let of_width = [&padding.top, &padding.right, &padding.bottom, &padding.left]
            .into_iter()
            .any(of_width);
        same && (!of_width || (self.plan.area.width() - plan.area.width()).abs() < SLACK)
            && [false, true]
                .into_iter()
                .all(|v| self.keeps_length(plan, look, v))
    }

    /// Whether an `auto` size, which may depend on the room there is, stays as it is.
    fn keeps_length(&self, plan: &Plan, look: &Position, vertical: bool) -> bool {
        let at = usize::from(vertical);
        let (start, end) = sides(vertical);
        let length = |plan: &Plan| plan.rooms[at].1 - plan.rooms[at].0;
        let (before, now) = (length(&self.plan), length(plan));
        let same = (before - now).abs() < SLACK;
        // One that layout works out from the content, and perhaps from the room too.
        let worked_out = |field: Field| match field.of(&look.style) {
            Some(Length::VnCalcSize(by)) if plan.lengths.px[field as usize].is_none() => Some(by),
            _ => None,
        };
        let of_room = |by: VnCalcSize| {
            let fits = !vertical && by.basis == VnSizeBasis::FitContent;
            fits || matches!(by.offset, DefiniteLength::Fraction(f) if f != 0.)
        };
        let (field, bounds) = match vertical {
            true => (Field::Height, [Field::MinHeight, Field::MaxHeight]),
            false => (Field::Width, [Field::MinWidth, Field::MaxWidth]),
        };
        if bounds.into_iter().filter_map(worked_out).any(of_room) && !same {
            return false;
        }
        let basis = match (field.of(&look.style), worked_out(field)) {
            (None | Some(Length::Auto), _) => VnSizeBasis::Auto,
            (_, Some(by)) if by.is_basis() => by.basis,
            (_, Some(by)) => return same || by.basis != VnSizeBasis::Auto && !of_room(by),
            _ => return true,
        };
        if !matches!(basis, VnSizeBasis::Auto | VnSizeBasis::FitContent) {
            return true;
        }
        let align = if vertical {
            plan.geometry.align.height
        } else {
            plan.geometry.align.width
        };
        let between = plan.insets[start].is_some() && plan.insets[end].is_some();
        let is_auto = basis == VnSizeBasis::Auto;
        let stretches = between && is_auto && matches!(align, None | Some(AlignItems::Stretch));
        if stretches {
            return same;
        }
        if vertical {
            return true;
        }
        let outer = self.extent.0 + self.plan.margins[start] + self.plan.margins[end];
        same || (outer < before - 1. && outer <= now)
    }
}

impl Plan {
    /// Whether a transition or an animation has the lengths on their way.
    pub(super) fn is_animated(&self, resting: &super::Lengths) -> bool {
        self.lengths.px != resting.px
    }
}

impl Follower {
    fn step(&mut self, index: usize, t: &Tree, window: &Window) -> Step {
        for anchor in &mut self.around.anchors {
            if let Target::Drawn(id, name) = &anchor.target {
                let area = crate::element::drawn(*id, name)
                    .and_then(|d| area_seen_from(self.ours, d.transform, d.area, window));
                match area {
                    Some(area) => anchor.area = area,
                    None => return Step::Draw,
                }
            }
        }
        let laid = &self.laid;
        let dpi = window.scale_factor();
        let to = |pose: Pose, hidden, insets| {
            if pose == self.now && hidden == self.hidden {
                self.spec.note_insets(insets);
                return Step::Stays;
            }
            let mut by = laid.pose.to(&pose, dpi);
            if !self.ours.is_unit() {
                let Some(back) = self.ours.inverse() else {
                    return Step::Draw;
                };
                by = self.ours.compose(by).compose(back);
            }
            Step::Moves(Move {
                index,
                pose,
                hidden,
                insets,
                by,
            })
        };
        let (spec, look) = (&self.spec, &laid.look);
        let hidden = spec.hides(t, &self.around, look, laid.option, laid.visibility, window);
        // What cannot be seen waits for its layout until it can.
        let needs_layout = || match hidden {
            true => to(self.now, true, None),
            false => Step::Draw,
        };
        if !laid.stays {
            return needs_layout();
        }
        let frame = match spec.drawn_default().filter(|_| laid.scaled) {
            Some((id, name)) => spec.frame_of(id, name, self.ours, window),
            None => None,
        };
        let (mut around, mut origin) = (self.around.clone(), laid.origin);
        if let Some(frame) = &frame {
            around = frame.into_world(around);
            origin = frame.point_into_world(origin);
        }
        let of = Placing {
            spec,
            default: spec.defaults.get(laid.option).and_then(Option::as_ref),
            turned: laid.option != 0,
            origin,
            zoom: laid.zoom,
        };
        let computed = t.node(spec.of.node).and_then(|n| n.computed.as_ref());
        let Some(cs) = computed else {
            return Step::Draw;
        };
        let plan = cs.with_text_basis(|| Plan::new(&of, t, &around, look, window));
        let extent = laid.outcome.extent;
        if !laid.outcome.keeps_size(&plan, look) {
            return needs_layout();
        }
        let at = (
            Outcome::place(&plan, extent, false),
            Outcome::place(&plan, extent, true),
        );
        let outcome = Outcome {
            plan,
            at,
            extent,
            shift: laid.outcome.shift,
        };
        if laid.tries && !outcome.fits(outcome.plan.rooms) {
            return needs_layout();
        }
        let area = outcome.plan.area;
        let at = (
            area.left + outcome.at.0 + outcome.shift.0,
            area.top + outcome.at.1 + outcome.shift.1,
        );
        let insets = outcome.plan.used_insets(outcome.at, extent);
        to(Pose::new(at, frame.as_ref(), dpi), hidden, Some(insets))
    }

    /// Notes where the box is now for whoever asks before the next draw.
    fn settle(&mut self, to: Move, window: &Window) {
        self.now = to.pose;
        self.hidden = to.hidden;
        PLACED.with_borrow_mut(|all| {
            if let Some(placed) = all.get_mut(&self.spec.of) {
                placed.hidden = to.hidden;
            }
        });
        self.spec.note_insets(to.insets);
        let drawn = self.laid.pose;
        let moved = to.pose.at - drawn.at;
        let scaled = to.pose.scale != drawn.scale;
        let moved = (f32::from(moved.x), f32::from(moved.y));
        let through = |(x, y, w, h): Rect| {
            let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
            let to = window.transformed_bounds(to.by, bounds);
            (
                to.origin.x.into(),
                to.origin.y.into(),
                to.size.width.into(),
                to.size.height.into(),
            )
        };
        windows::here(window, |w| {
            for (id, rect, painted) in &self.rects {
                let (x, y, width, height) = *rect;
                w.bounds
                    .insert(*id, (x + moved.0, y + moved.1, width, height));
                if painted.is_some() || scaled {
                    w.transformed.insert(*id, through(painted.unwrap_or(*rect)));
                } else {
                    w.transformed.remove(id);
                }
            }
        });
    }
}

/// Before the frame of the primary window: has the boxes that stand by the picture of `id` move with
/// it, when `changed`, in the same frame as the picture.
pub(crate) fn follow_drawing(id: u32, changed: bool, now: Instant, window: &mut Window) {
    use crate::live::{note, Shown};
    if changed {
        let win = windows::key(window);
        if appears(id, window) || PSEUDOS.with_borrow(|all| all.contains(&(win, id))) {
            return note(Shown::Draw);
        }
        let steps = FOLLOWERS.with_borrow_mut(|all| {
            read_tree(|t| {
                let mut moves = Vec::new();
                for (index, follower) in all.iter_mut().enumerate() {
                    let here = follower.win == win;
                    if !here || !follower.spec.drawn().any(|(of, _)| of == id) {
                        continue;
                    }
                    match follower.step(index, t, window) {
                        Step::Stays => {}
                        Step::Moves(to) => moves.push((follower.spec.of.node, to)),
                        Step::Draw => return None,
                    }
                }
                Some(moves)
            })
        });
        let Some(steps) = steps else {
            return note(Shown::Draw);
        };
        if !steps.is_empty() {
            if leaves_behind(&steps, win) {
                return note(Shown::Draw);
            }
            let moves: Vec<VnFollowerMove> = steps
                .iter()
                .map(|(key, to)| VnFollowerMove {
                    key: *key,
                    by: to.by,
                    shown: !to.hidden,
                })
                .collect();
            if !window.vn_move_followers(&moves) {
                return note(Shown::Draw);
            }
            FOLLOWERS.with_borrow_mut(|all| {
                for (_, to) in steps {
                    let index = to.index;
                    all[index].settle(to, window);
                }
            });
            note(Shown::Present);
            RESTS_AT.set(Some(now + rest()));
        }
    }
    match RESTS_AT.get() {
        Some(at) if at <= now => {
            RESTS_AT.set(None);
            note(Shown::Draw);
        }
        Some(at) => sk_runtime::frames::wake_at(at),
        None => {}
    }
}

/// Whether a box stands by something in one of the boxes that move, and is not in it.
fn leaves_behind(steps: &[(u32, Move)], win: WinKey) -> bool {
    BY_NODES.with_borrow(|all| {
        let mut here = all.iter().filter(|(w, ..)| *w == win);
        read_tree(|t| {
            here.any(|(_, own, by)| {
                let mover = |from: u32| {
                    let mut cur = from;
                    while let Some(node) = t.node(cur) {
                        if steps.iter().any(|(key, _)| *key == cur) {
                            return Some(cur);
                        }
                        cur = node.parent;
                    }
                    None
                };
                mover(*by).is_some_and(|with| mover(*own) != Some(with))
            })
        })
    })
}

/// Whether the picture of `id` has a name now that a box looked for in vain.
fn appears(id: u32, window: &Window) -> bool {
    let win = windows::key(window);
    WANTED.with_borrow(|all| {
        let mut here = all.iter().filter(|(w, ..)| *w == win);
        here.any(|(_, from, name)| {
            crate::element::drawn(id, name).is_some()
                && read_tree(|t| drawn_by(t, *from, name)).is_some()
        })
    })
}
