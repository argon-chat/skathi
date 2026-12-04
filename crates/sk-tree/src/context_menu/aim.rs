use gpui::{point, px, rgba, Bounds, PathBuilder, Pixels, Point, Window};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use crate::windows::Rect;

type Pt = (f32, f32);

#[derive(Clone, Copy)]
pub(super) struct Aim {
    left: f32,
    right: f32,
    y: f32,
    direction: i8,
    peak: f32,
}

impl Aim {
    pub(super) fn on_trigger(previous: Option<Self>, (x, y): Pt) -> Self {
        // A short stretch of the approach survives two vertically aligned samples across a row.
        Self {
            left: previous.map_or(x, |a| a.left.min(x).max(x - 32.)),
            right: previous.map_or(x, |a| a.right.max(x).min(x + 32.)),
            y,
            direction: 0,
            peak: x,
        }
    }

    pub(super) fn advance(&mut self, direction: i8, x: f32) {
        if direction != 0 {
            self.direction = direction;
            self.peak = if direction > 0 {
                self.peak.max(x)
            } else {
                self.peak.min(x)
            };
        }
    }
}

#[derive(Clone, Copy)]
struct Wedge {
    from: Pt,
    edge: f32,
    start: f32,
    top: f32,
    bottom: f32,
}

impl Wedge {
    fn new(a: Aim, (left, top, w, h): Rect, direction: i8) -> Option<Self> {
        if a.direction != 0 && a.direction != direction {
            return None;
        }
        let (x, edge) = if direction > 0 {
            (a.left, left)
        } else {
            (a.right, left + w)
        };
        let sign = f32::from(direction);
        if (edge - x) * sign <= 0. {
            return None;
        }
        // Retreat is measured from the furthest point reached, including several small steps back.
        let start = if direction > 0 {
            x.max(a.peak - 6.)
        } else {
            x.min(a.peak + 6.)
        };
        ((edge - start) * sign >= 0.).then_some(Self {
            from: (x, a.y),
            edge,
            start,
            top: top - 4.,
            bottom: top + h + 4.,
        })
    }

    fn limits(self, x: f32) -> (f32, f32) {
        let (ax, ay) = self.from;
        let t = (x - ax) / (self.edge - ax);
        // The pointer may stray 3 CSS px vertically. For an edge entirely above or below
        // the apex both limits shift in the same direction.
        let upper = ay + t * (self.top - ay) + if self.top > ay { 3. } else { -3. };
        let lower = ay + t * (self.bottom - ay) + if self.bottom < ay { -3. } else { 3. };
        (upper, lower)
    }

    fn contains(self, (x, y): Pt) -> bool {
        if x == self.from.0 || !(self.start.min(self.edge)..=self.start.max(self.edge)).contains(&x)
        {
            return false;
        }
        let (upper, lower) = self.limits(x);
        (upper..=lower).contains(&y)
    }

    fn corners(self) -> [Pt; 4] {
        let (a, b) = self.limits(self.start);
        let (c, d) = self.limits(self.edge);
        [
            (self.start, a),
            (self.edge, c),
            (self.edge, d),
            (self.start, b),
        ]
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Zone {
    grace: Option<Pt>,
    wedges: [Option<Wedge>; 2],
}

const GRACE: f32 = 4.;

impl Zone {
    pub(super) fn new(aim: Option<Aim>, bounds: Option<Rect>) -> Self {
        let Some(a) = aim else { return Self::default() };
        Self {
            grace: (a.direction == 0).then_some((a.peak, a.y)),
            wedges: [1, -1].map(|d| bounds.and_then(|b| Wedge::new(a, b, d))),
        }
    }

    pub(super) fn hit(self, p: Pt) -> Option<i8> {
        if self
            .grace
            .is_some_and(|(x, y)| (p.0 - x).hypot(p.1 - y) <= GRACE)
        {
            return Some(0);
        }
        self.wedges
            .into_iter()
            .flatten()
            .find(|w| w.contains(p))
            .map(|w| if w.edge > w.from.0 { 1 } else { -1 })
    }
}

/// The submenu as a level's pointer sees it: its near edge, its top and bottom, its side.
#[derive(Clone, Copy)]
pub(super) struct Target {
    edge: f32,
    top: f32,
    bottom: f32,
    side: f32,
}

impl Target {
    pub(super) fn new((left, top, w, h): Rect, (x, _): Pt) -> Self {
        let right = left + w / 2. >= x;
        Self {
            edge: if right { left } else { left + w },
            top,
            bottom: top + h,
            side: if right { 1. } else { -1. },
        }
    }
}

/// Motion is taken over this span of moves, ms.
const SPAN: f64 = 40.;
/// A gap longer than this between moves starts a new gesture, ms.
const STALE: f64 = 100.;
/// Slower than this is a pointer that has stopped, px/ms.
const STILL: f32 = 0.12;
/// How far above and below the submenu the motion may point, px.
const SLACK: f32 = 6.;
/// Faster than this, mostly vertical, is a pass over the rows, px/ms.
const SWEEP: f32 = 0.9;
/// A held pointer that rests this long on another row gives it the submenu, ms.
pub(super) const REST: f64 = 75.;
/// A pass over the rows has stopped after this long without a move, ms.
pub(super) const IDLE: f64 = 24.;
/// A pass that lingers this long on one row gives it the submenu, ms.
pub(super) const CROSS: f64 = 60.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Judgement {
    Hold,
    Cross,
    Switch,
}

/// What a crossed row does about an open submenu.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    /// The row takes over now.
    Row,
    /// The submenu stays until the next move.
    Hold,
    /// The submenu stays; ask again (`PointerAt::Settle`) after this many ms without a move.
    Wait(f64),
}

/// The `aim: "motion"` policy: holds the submenu only while the pointer moves toward it.
#[derive(Default)]
pub(super) struct Motion {
    samples: VecDeque<(f32, f32, f64)>,
    row: u32,
    since: f64,
    due: Option<f64>,
}

impl Motion {
    /// Returns false for a sample at the last one's point, which is not a move.
    pub(super) fn add(&mut self, (x, y): Pt, t: f64) -> bool {
        if let Some(&(lx, ly, lt)) = self.samples.back() {
            if t - lt > STALE {
                self.samples.clear();
            } else if (lx, ly) == (x, y) {
                return false;
            }
        }
        self.samples.push_back((x, y, t));
        while self.samples.len() > 2 && t - self.samples[1].2 > SPAN {
            self.samples.pop_front();
        }
        true
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn motion(&self) -> Option<(f32, f32, f32)> {
        let (&(ax, ay, at), &(bx, by, bt)) = (self.samples.front()?, self.samples.back()?);
        (self.samples.len() > 1).then(|| (bx - ax, by - ay, ((bt - at) as f32).max(1.)))
    }

    fn toward(&self, target: Target) -> bool {
        let (Some((dx, dy, dt)), Some(&(x, y, _))) = (self.motion(), self.samples.back()) else {
            return false;
        };
        let ahead = (target.edge - x) * target.side;
        let forward = dx * target.side;
        if ahead <= 0. || forward <= 0. || dx.hypot(dy) / dt < STILL {
            return false;
        }
        // The motion's slope against the slopes from the pointer to the near edge's two ends.
        let slope = dy / forward;
        let up = (target.top - SLACK - y) / ahead;
        let down = (target.bottom + SLACK - y) / ahead;
        (up..=down).contains(&slope)
    }

    fn sweeping(&self) -> bool {
        self.motion()
            .is_some_and(|(dx, dy, dt)| dy.abs() >= dx.abs() && dy.abs() / dt >= SWEEP)
    }

    fn judge(&self, target: Option<Target>) -> Judgement {
        if target.is_some_and(|t| self.toward(t)) {
            Judgement::Hold
        } else if self.sweeping() {
            Judgement::Cross
        } else {
            Judgement::Switch
        }
    }

    /// A move onto `row` (0 between rows) while the submenu is out.
    pub(super) fn on_move(&mut self, p: Pt, t: f64, row: u32, target: Option<Target>) -> Verdict {
        // The same point again (a mouseover and its mousemove): the pending wait goes on.
        if !self.add(p, t) && self.row == row && self.due.is_some() {
            return self.settle(t);
        }
        // The first move after a rest has no motion yet; the next one, or the rest, decides.
        let judgement = if self.motion().is_none() && target.is_some() {
            Judgement::Hold
        } else {
            self.judge(target)
        };
        if judgement == Judgement::Switch {
            self.release();
            return Verdict::Row;
        }
        if row == 0 {
            self.release();
            return Verdict::Hold;
        }
        if self.row != row {
            self.row = row;
            self.since = t;
        }
        if judgement == Judgement::Cross && t - self.since >= CROSS {
            self.release();
            return Verdict::Row;
        }
        let wait = if judgement == Judgement::Hold {
            REST
        } else {
            IDLE
        };
        self.due = Some(t + wait);
        Verdict::Wait(wait)
    }

    /// The pointer has not moved since the last `Wait`.
    pub(super) fn settle(&mut self, t: f64) -> Verdict {
        match self.due {
            // A timer may fire a fraction of a millisecond early.
            Some(due) if t + 1. < due => Verdict::Wait(due - t),
            _ => {
                self.release();
                Verdict::Row
            }
        }
    }

    pub(super) fn release(&mut self) {
        self.row = 0;
        self.due = None;
    }
}

thread_local! {
    static MOTIONS: RefCell<HashMap<u32, Motion>> = RefCell::new(HashMap::new());
}

pub(super) fn with_motion<R>(root: u32, f: impl FnOnce(&mut Motion) -> R) -> R {
    MOTIONS.with_borrow_mut(|m| f(m.entry(root).or_default()))
}

pub(super) fn retain_motions(roots: &[u32]) {
    MOTIONS.with_borrow_mut(|m| m.retain(|root, _| roots.contains(root)));
}

/// Milliseconds on a monotonic clock.
pub(super) fn now() -> f64 {
    thread_local! {
        static START: std::time::Instant = std::time::Instant::now();
    }
    START.with(|s| s.elapsed().as_secs_f64() * 1000.)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Tracking,
    Held,
    Released,
}

struct Trace {
    child: u32,
    zone: Zone,
    state: State,
    points: VecDeque<Pt>,
    last_miss: Option<Pt>,
}

thread_local! {
    static TRACES: RefCell<HashMap<u32, Trace>> = RefCell::new(HashMap::new());
}

pub(super) fn record(owner: u32, child: u32, zone: Zone, state: State, p: Pt) {
    TRACES.with_borrow_mut(|traces| {
        let t = traces.entry(owner).or_insert_with(|| Trace {
            child,
            zone,
            state,
            points: VecDeque::new(),
            last_miss: None,
        });
        if t.child != child || (state == State::Tracking && t.state != State::Tracking) {
            t.points.clear();
        }
        t.child = child;
        t.zone = zone;
        t.state = state;
        if state == State::Released {
            t.last_miss = Some(p);
        }
        if t.points.back() != Some(&p) {
            if t.points.len() == 40 {
                t.points.pop_front();
            }
            t.points.push_back(p);
        }
    });
}

pub(super) fn reposition(owner: u32, child: u32, zone: Zone) {
    TRACES.with_borrow_mut(|traces| {
        if let Some(t) = traces
            .get_mut(&owner)
            .filter(|t| t.child == child && t.state != State::Released)
        {
            t.zone = zone;
        }
    });
}

pub(super) fn clear(root: u32) {
    TRACES.with_borrow_mut(|traces| {
        traces.retain(|owner, t| {
            if *owner == root {
                return false;
            }
            if t.child == root && t.state != State::Released {
                t.zone = Zone::default();
                t.points.clear();
                return t.last_miss.is_some();
            }
            true
        });
    });
}

fn pos((x, y): Pt) -> Point<Pixels> {
    point(px(x), px(y))
}

fn path(
    window: &mut Window,
    points: impl IntoIterator<Item = Pt>,
    closed: bool,
    width: f32,
    color: u32,
) {
    let mut builder = if width == 0. {
        PathBuilder::fill()
    } else {
        PathBuilder::stroke(px(width))
    };
    let mut points = points.into_iter();
    let Some(first) = points.next() else { return };
    builder.move_to(pos(first));
    for p in points {
        builder.line_to(pos(p));
    }
    if closed {
        builder.close();
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, rgba(color));
    }
}

fn dot(window: &mut Window, (x, y): Pt, r: f32, fill: u32, stroke: u32) {
    window.paint_quad(gpui::quad(
        Bounds::new(pos((x - r, y - r)), gpui::size(px(2. * r), px(2. * r))),
        px(r),
        rgba(fill),
        px(1.),
        rgba(stroke),
        gpui::BorderStyle::Solid,
    ));
}

pub(crate) fn paint(owner: u32, window: &mut Window) {
    TRACES.with_borrow(|traces| {
        let Some(t) = traces.get(&owner) else { return };
        let ink = match t.state {
            State::Tracking => 0x007aaeff,
            State::Held => 0x00836aff,
            State::Released => 0xd44133ff,
        };
        for w in t.zone.wedges.into_iter().flatten() {
            let points = w.corners();
            path(window, points, true, 0., ink & 0xffffff00 | 0x34);
            path(window, points, true, 1.5, ink);
        }
        if let Some(p) = t.zone.grace {
            dot(window, p, GRACE, ink & 0xffffff00 | 0x34, ink);
        }
        if t.points.len() > 1 {
            path(window, t.points.iter().copied(), false, 3., 0xffffffdd);
            path(window, t.points.iter().copied(), false, 1.5, 0x263349ff);
        }
        if t.state != State::Released {
            if let Some(&p) = t.points.back() {
                dot(window, p, 3., ink, 0xffffffff);
            }
        }
        if let Some((x, y)) = t.last_miss {
            for (width, color) in [(4., 0xffffffff), (2., 0xd44133ff)] {
                for d in [-4., 4.] {
                    path(
                        window,
                        [(x - 4., y - d), (x + 4., y + d)],
                        false,
                        width,
                        color,
                    );
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // Rows 33 px high from y 5 (row 1 is 38..71), 5..251 px wide; the submenu of row 1 out to the right.
    const SUB: Rect = (251., 33., 200., 245.);

    fn row_at(y: f32) -> u32 {
        ((y - 5.) / 33.).floor() as u32 + 10
    }

    fn rows(y: f32) -> (u32, Option<u32>) {
        (row_at(y), Some(row_at(50.)))
    }

    /// Moves from `a` to `b` in 8 ms steps (a 120 Hz mouse) as the menu reports them: a trigger sample
    /// on the trigger row, a row move elsewhere. Returns the row verdicts and the time of the last move.
    fn drive(
        m: &mut Motion,
        a: Pt,
        b: Pt,
        ms: f64,
        t0: f64,
        row: fn(f32) -> (u32, Option<u32>),
    ) -> (Vec<Verdict>, f64) {
        let steps = (ms / 8.).round().max(1.) as usize;
        let mut out = Vec::new();
        for i in 0..=steps {
            let k = i as f32 / steps as f32;
            let p = (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
            let t = t0 + ms * i as f64 / steps as f64;
            let (r, trigger) = row(p.1);
            if trigger == Some(r) {
                m.add(p, t);
            } else {
                out.push(m.on_move(p, t, r, Some(Target::new(SUB, p))));
            }
        }
        (out, t0 + ms)
    }

    fn onto_row(from: Pt, to: Pt) -> Vec<Verdict> {
        let mut m = Motion::default();
        drive(&mut m, (150., from.1), from, 48., 0., rows);
        drive(&mut m, from, to, 96., 48., rows).0
    }

    #[test]
    fn a_step_onto_a_neighbour_takes_it_at_once_at_its_edge_and_its_middle() {
        for (from, to) in [
            ((200., 40.), (201., 73.)),
            ((200., 55.), (201., 88.)),
            ((200., 69.), (201., 36.)),
            ((200., 55.), (201., 22.)),
        ] {
            let v = onto_row(from, to);
            assert_eq!(v.first(), Some(&Verdict::Row), "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn a_diagonal_toward_the_submenu_holds_it() {
        let v = onto_row((200., 55.), (236., 90.));
        assert!(!v.is_empty());
        assert!(v.iter().all(|v| *v == Verdict::Wait(REST)), "{v:?}");
    }

    #[test]
    fn a_held_pointer_that_stops_gives_the_row_its_submenu_after_the_rest() {
        let mut m = Motion::default();
        let (v, t) = drive(&mut m, (200., 55.), (236., 90.), 48., 0., rows);
        assert_eq!(v.last(), Some(&Verdict::Wait(REST)));
        assert_eq!(m.settle(t + 30.), Verdict::Wait(REST - 30.));
        // A move re-arms the rest.
        assert_eq!(
            m.on_move(
                (240., 94.),
                t + 40.,
                row_at(94.),
                Some(Target::new(SUB, (240., 94.)))
            ),
            Verdict::Wait(REST)
        );
        assert_eq!(m.settle(t + 40. + REST - 0.5), Verdict::Row);
        assert_eq!(m.settle(t + 200.), Verdict::Row);
    }

    #[test]
    fn a_flick_off_a_resting_trigger_is_not_judged_on_one_move() {
        let mut m = Motion::default();
        let (_, t) = drive(&mut m, (150., 66.), (200., 66.), 48., 0., rows);
        let sub = |p| Some(Target::new(SUB, p));
        let t = t + STALE + 50.;
        assert_eq!(
            m.on_move((205., 72.), t, row_at(72.), sub((205., 72.))),
            Verdict::Wait(REST)
        );
        assert_eq!(
            m.on_move((210., 77.), t + 8., row_at(77.), sub((210., 77.))),
            Verdict::Wait(REST)
        );
        let mut m = Motion::default();
        drive(&mut m, (150., 66.), (200., 66.), 48., 0., rows);
        assert_eq!(
            m.on_move((201., 72.), t, row_at(72.), sub((201., 72.))),
            Verdict::Wait(REST)
        );
        assert_eq!(
            m.on_move((201., 76.), t + 8., row_at(76.), sub((201., 76.))),
            Verdict::Row
        );
        let mut m = Motion::default();
        drive(&mut m, (150., 66.), (200., 66.), 48., 0., rows);
        assert_eq!(
            m.on_move((205., 72.), t, row_at(72.), sub((205., 72.))),
            Verdict::Wait(REST)
        );
        assert_eq!(m.settle(t + REST), Verdict::Row);
    }

    fn waits(v: Verdict, ms: f64) -> bool {
        matches!(v, Verdict::Wait(w) if (w - ms).abs() < 1e-6)
    }

    #[test]
    fn a_mouseover_and_its_mousemove_at_one_point_are_one_move() {
        let sub = |p| Some(Target::new(SUB, p));
        let mut m = Motion::default();
        let (_, t) = drive(&mut m, (150., 66.), (200., 66.), 48., 0., rows);
        let t = t + STALE + 50.;
        // A flick off the resting trigger: the row's mouseover, then its mousemove at the same point.
        assert_eq!(
            m.on_move((205., 72.), t, row_at(72.), sub((205., 72.))),
            Verdict::Wait(REST)
        );
        let v = m.on_move((205., 72.), t + 0.7, row_at(72.), sub((205., 72.)));
        assert!(waits(v, REST - 0.7), "{v:?}");
        assert_eq!(
            m.on_move((210., 77.), t + 8., row_at(77.), sub((210., 77.))),
            Verdict::Wait(REST)
        );
        // The pair again while held does not re-arm the rest.
        let v = m.on_move((210., 77.), t + 9., row_at(77.), sub((210., 77.)));
        assert!(waits(v, REST - 1.), "{v:?}");
        assert_eq!(m.settle(t + 8. + REST), Verdict::Row);

        // The same pair on a neighbour where the pointer then rests: the row takes over after the rest.
        let mut m = Motion::default();
        let (_, t) = drive(&mut m, (150., 66.), (200., 66.), 48., 0., rows);
        let t = t + STALE + 50.;
        m.on_move((205., 80.), t, row_at(80.), sub((205., 80.)));
        let v = m.on_move((205., 80.), t + 0.7, row_at(80.), sub((205., 80.)));
        assert!(waits(v, REST - 0.7), "{v:?}");
        assert_eq!(m.settle(t + REST), Verdict::Row);
    }

    #[test]
    fn a_pointer_heading_past_the_submenu_lets_the_row_win() {
        let mut m = Motion::default();
        let (v, _) = drive(&mut m, (200., 55.), (230., 20.), 48., 0., rows);
        assert_eq!(v.first(), Some(&Verdict::Row));
    }

    #[test]
    fn a_submenu_on_the_left_holds_for_a_motion_to_the_left_only() {
        let left: Rect = (-195., 33., 200., 245.);
        let judge = |b: Pt| {
            let mut m = Motion::default();
            for i in 0..=6 {
                let k = i as f32 / 6.;
                m.add(
                    (60. + (b.0 - 60.) * k, 55. + (b.1 - 55.) * k),
                    f64::from(i) * 8.,
                );
            }
            m.judge(Some(Target::new(left, b)))
        };
        assert_eq!(judge((24., 90.)), Judgement::Hold);
        assert_eq!(judge((96., 90.)), Judgement::Switch);
    }

    #[test]
    fn a_fast_vertical_pass_opens_nothing_until_it_stops() {
        let mut m = Motion::default();
        let (v, t) = drive(&mut m, (214., 40.), (214., 180.), 80., 0., rows);
        assert!(v.len() > 3);
        assert!(v.iter().all(|v| *v == Verdict::Wait(IDLE)), "{v:?}");
        assert_eq!(m.settle(t + IDLE), Verdict::Row);
    }

    #[test]
    fn a_fast_pass_that_lingers_on_one_row_gives_it_the_submenu() {
        let mut m = Motion::default();
        // One tall row below the trigger row.
        let tall = |y: f32| if y < 71. { (11, Some(11)) } else { (7, None) };
        let (v, _) = drive(&mut m, (214., 40.), (214., 300.), 150., 0., tall);
        let row = v
            .iter()
            .position(|v| *v == Verdict::Row)
            .expect("the row wins");
        assert!(v[..row].iter().all(|v| *v == Verdict::Wait(IDLE)), "{v:?}");
        assert!(row * 8 >= CROSS as usize, "{v:?}");
    }

    #[test]
    fn a_pause_starts_a_new_gesture() {
        let mut m = Motion::default();
        let (_, t) = drive(&mut m, (200., 55.), (236., 90.), 48., 0., rows);
        m.add((236., 120.), t + STALE + 1.);
        assert!(m.motion().is_none());
        assert_eq!(
            m.judge(Some(Target::new(SUB, (236., 120.)))),
            Judgement::Switch
        );
    }

    #[test]
    fn nothing_to_aim_at_is_never_held() {
        let mut m = Motion::default();
        drive(&mut m, (200., 55.), (236., 90.), 48., 0., rows);
        assert_eq!(m.judge(None), Judgement::Switch);
    }

    #[test]
    fn a_move_between_rows_holds_without_a_timer() {
        let mut m = Motion::default();
        drive(&mut m, (200., 55.), (230., 80.), 40., 0., rows);
        assert_eq!(
            m.on_move((236., 90.), 48., 0, Some(Target::new(SUB, (236., 90.)))),
            Verdict::Hold
        );
    }
}
