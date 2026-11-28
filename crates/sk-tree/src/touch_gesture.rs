//! The decisions behind the touch gestures the host handles itself: panning a scroll container,
//! pinch and long press, with `touch-action` and the page's `preventDefault()` deciding which
//! may happen. [`crate::touch`] applies them.

use std::time::Instant;

use gpui::{Axis, Pixels, Point};
use sk_css::TouchAction;

/// How far a finger may wander and still tap or long-press, in CSS px (Chromium's touch slop).
pub(crate) const SLOP: f32 = 15.0;

/// The effective `touch-action` of a touch's target, from the chain (`touch-action`, is a scroll
/// container), target first: intersected up the ancestors, panning allowed again below each scroll
/// container, as Chromium computes it.
pub(crate) fn effective(chain: &[(TouchAction, bool)]) -> TouchAction {
    let mut out = TouchAction::AUTO;
    let mut parent_scrolls = false;
    for &(own, scrolls) in chain.iter().rev() {
        let inherited = if parent_scrolls {
            out.or(TouchAction::PAN)
        } else {
            out
        };
        out = own.and(inherited);
        parent_scrolls = scrolls;
    }
    out
}

/// The axis a pan locks to, from the finger's movement since it went down; a tie is vertical, as
/// for the wheel.
pub(crate) fn lock(delta: Point<Pixels>) -> Axis {
    if f32::from(delta.x).abs() > f32::from(delta.y).abs() {
        Axis::Horizontal
    } else {
        Axis::Vertical
    }
}

fn along(axis: Axis, p: Point<Pixels>) -> f32 {
    match axis {
        Axis::Horizontal => f32::from(p.x),
        Axis::Vertical => f32::from(p.y),
    }
}

/// Whether `action` lets a pan begin with the finger moving `delta` along `axis`: a finger moving
/// right scrolls toward the left edge, `pan-left`.
pub(crate) fn pan_allowed(action: TouchAction, axis: Axis, delta: Point<Pixels>) -> bool {
    let d = along(axis, delta);
    let needed = match (axis, d > 0.0) {
        (Axis::Horizontal, true) => TouchAction::PAN_LEFT,
        (Axis::Horizontal, false) => TouchAction::PAN_RIGHT,
        (Axis::Vertical, true) => TouchAction::PAN_UP,
        (Axis::Vertical, false) => TouchAction::PAN_DOWN,
    };
    d != 0.0 && action.contains(needed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pan {
    /// Still within the slop: maybe a tap.
    Wait,
    Start(Axis),
    /// The page or `touch-action` keeps the host out: the pointer stream goes on.
    Refuse,
}

/// Whether a finger that went down at `start` and is now at `at` starts a pan.
pub(crate) fn decide_pan(
    start: Point<Pixels>,
    at: Point<Pixels>,
    prevented: bool,
    action: TouchAction,
) -> Pan {
    let delta = at - start;
    let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
    if dx * dx + dy * dy <= SLOP * SLOP {
        return Pan::Wait;
    }
    if prevented {
        return Pan::Refuse;
    }
    let axis = lock(delta);
    if pan_allowed(action, axis, delta) {
        Pan::Start(axis)
    } else {
        Pan::Refuse
    }
}

/// One scroll container a touch is in, innermost first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Scroller {
    pub(crate) id: u32,
    /// The axes it scrolls (`overflow: auto | scroll`).
    pub(crate) scrolls: (bool, bool),
    /// `overscroll-behavior: auto` per axis: a pan it cannot take goes on to its ancestors.
    pub(crate) chains: (bool, bool),
}

impl Scroller {
    fn on(&self, axis: Axis) -> (bool, bool) {
        match axis {
            Axis::Horizontal => (self.scrolls.0, self.chains.0),
            Axis::Vertical => (self.scrolls.1, self.chains.1),
        }
    }
}

/// The container a pan along `axis` scrolls for the whole gesture: the innermost that can move
/// that way, unless one in between keeps it (`overscroll-behavior: contain | none`), as the wheel
/// resolves it. `can_move(i)` says whether `chain[i]` has room in the pan's direction.
pub(crate) fn latch(
    chain: &[Scroller],
    axis: Axis,
    can_move: impl Fn(usize) -> bool,
) -> Option<u32> {
    for (i, s) in chain.iter().enumerate() {
        let (scrolls, chains) = s.on(axis);
        if scrolls && can_move(i) {
            return Some(s.id);
        }
        if !chains {
            return None;
        }
    }
    None
}

/// How a box goes on after a pan's release.
#[derive(Debug, PartialEq)]
pub(crate) enum Coast {
    Fling(gpui::Fling),
    /// To a snap position behind the release, or after a release too slow to fling.
    Glide((f32, f32)),
    Stay,
}

/// How a pan along `axis` released at `velocity` (px/s, the finger's) coasts from CSS position
/// `here` in a box that scrolls up to `max`. `landing` moves where it would stop onto a snap
/// position; the fling then has the speed and duration that land it there.
pub(crate) fn coast(
    tuning: &gpui::GestureTuning,
    axis: Axis,
    velocity: Point<f32>,
    here: (f32, f32),
    max: (f32, f32),
    landing: impl Fn((f32, f32)) -> Option<(f32, f32)>,
) -> Coast {
    let Some(f) = tuning.fling(velocity) else {
        return landing(here).map_or(Coast::Stay, Coast::Glide);
    };
    let natural = (
        (here.0 - f.direction.x * f.distance).clamp(0.0, max.0),
        (here.1 - f.direction.y * f.distance).clamp(0.0, max.1),
    );
    let Some(to) = landing(natural) else {
        return Coast::Fling(f);
    };
    // In gpui's sign, as the fling's direction.
    let (travel, dir) = match axis {
        Axis::Horizontal => (here.0 - to.0, f.direction.x),
        Axis::Vertical => (here.1 - to.1, f.direction.y),
    };
    let unit = match axis {
        Axis::Horizontal => gpui::point(travel.signum(), 0.0),
        Axis::Vertical => gpui::point(0.0, travel.signum()),
    };
    match tuning.fling_over(unit, travel.abs()) {
        Some(f) if travel * dir > 0.0 => Coast::Fling(f),
        _ => Coast::Glide(to),
    }
}

/// Whether two fingers whose span went from `from` to `now` px have begun a pinch `action` allows.
pub(crate) fn pinch_starts(action: TouchAction, prevented: bool, from: f32, now: f32) -> bool {
    !prevented && action.contains(TouchAction::PINCH_ZOOM) && (now - from).abs() > SLOP
}

/// The finger that may still become a long press: due at `due`, unless it is no longer a tap
/// (wandered past the slop, joined by another finger) or the page cancelled its touch.
pub(crate) fn long_press_due(
    due: Option<Instant>,
    now: Instant,
    tap: bool,
    prevented: bool,
) -> bool {
    due.is_some_and(|due| now >= due) && tap && !prevented
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f32, y: f32) -> Point<Pixels> {
        gpui::point(gpui::px(x), gpui::px(y))
    }

    #[test]
    fn touch_action_intersects_up_to_the_scroll_container_for_panning_and_beyond_for_zoom() {
        let (pan_y, none, auto) = (TouchAction::PAN_Y, TouchAction::NONE, TouchAction::AUTO);
        assert_eq!(
            effective(&[(auto, false), (pan_y, false), (auto, true)]),
            pan_y
        );
        assert_eq!(
            effective(&[(TouchAction::PAN_X, false), (pan_y, false)]),
            none,
            "pan-x inside pan-y leaves nothing"
        );
        assert_eq!(
            effective(&[(auto, false), (auto, true), (none, false)]),
            TouchAction::PAN,
            "a scroller under `none` still pans its content, but nothing zooms"
        );
        assert_eq!(
            effective(&[(auto, false), (TouchAction::MANIPULATION, true)]),
            TouchAction::MANIPULATION
        );
        assert_eq!(effective(&[(none, false), (auto, true)]), none);
    }

    #[test]
    fn a_pan_starts_past_the_slop_on_the_dominant_axis_unless_prevented_or_disallowed() {
        let o = p(100.0, 100.0);
        let auto = TouchAction::AUTO;
        assert_eq!(decide_pan(o, p(110.0, 108.0), false, auto), Pan::Wait);
        assert_eq!(
            decide_pan(o, p(104.0, 130.0), false, auto),
            Pan::Start(Axis::Vertical)
        );
        assert_eq!(
            decide_pan(o, p(70.0, 110.0), false, auto),
            Pan::Start(Axis::Horizontal)
        );
        assert_eq!(decide_pan(o, p(100.0, 130.0), true, auto), Pan::Refuse);
        assert_eq!(
            decide_pan(o, p(100.0, 130.0), false, TouchAction::NONE),
            Pan::Refuse
        );
        assert_eq!(
            decide_pan(o, p(100.0, 130.0), false, TouchAction::PAN_X),
            Pan::Refuse
        );
        assert_eq!(
            decide_pan(o, p(130.0, 105.0), false, TouchAction::PAN_X),
            Pan::Start(Axis::Horizontal)
        );
        assert_eq!(
            decide_pan(o, p(100.0, 130.0), false, TouchAction::PAN_DOWN),
            Pan::Refuse,
            "a finger moving down scrolls up: pan-up"
        );
        assert_eq!(
            decide_pan(o, p(100.0, 70.0), false, TouchAction::PAN_DOWN),
            Pan::Start(Axis::Vertical)
        );
    }

    #[test]
    fn a_pan_latches_to_the_innermost_box_that_can_move_unless_overscroll_behavior_keeps_it() {
        let s = |id, scrolls, chains| Scroller {
            id,
            scrolls,
            chains,
        };
        let chain = [
            s(1, (false, true), (true, true)),
            s(2, (true, false), (true, true)),
            s(3, (true, true), (true, true)),
        ];
        assert_eq!(latch(&chain, Axis::Vertical, |_| true), Some(1));
        assert_eq!(latch(&chain, Axis::Horizontal, |_| true), Some(2));
        assert_eq!(
            latch(&chain, Axis::Vertical, |i| i != 0),
            Some(3),
            "at its edge: chains"
        );
        let contained = [s(1, (false, true), (true, false)), chain[2]];
        assert_eq!(latch(&contained, Axis::Vertical, |i| i != 0), None);
        assert_eq!(
            latch(&contained, Axis::Horizontal, |_| true),
            Some(3),
            "contain on y lets x through"
        );
    }

    #[test]
    fn a_fling_cut_short_by_the_end_of_a_snapping_box_is_slower_and_shorter() {
        let tuning = gpui::GestureTuning::default();
        let up = gpui::point(0.0, -3000.0);
        let natural = tuning.fling(up).unwrap();
        let at_end = |p: (f32, f32)| Some(p);
        let Coast::Fling(f) = coast(
            &tuning,
            Axis::Vertical,
            up,
            (0.0, 900.0),
            (0.0, 1000.0),
            at_end,
        ) else {
            panic!("a fling");
        };
        assert!((f.distance - 100.0).abs() < 1e-3, "{f:?}");
        assert_eq!(f.direction, gpui::point(0.0, -1.0));
        assert!(f.speed < natural.speed / 4.0, "{f:?}");
        assert!(f.duration < natural.duration, "{f:?}");

        let behind = |_| Some((0.0, 850.0));
        assert_eq!(
            coast(
                &tuning,
                Axis::Vertical,
                up,
                (0.0, 900.0),
                (0.0, 1000.0),
                behind
            ),
            Coast::Glide((0.0, 850.0))
        );
        assert_eq!(
            coast(
                &tuning,
                Axis::Vertical,
                up,
                (0.0, 900.0),
                (0.0, 5000.0),
                |_| None
            ),
            Coast::Fling(natural)
        );
        let slow = gpui::point(0.0, -10.0);
        assert_eq!(
            coast(
                &tuning,
                Axis::Vertical,
                slow,
                (0.0, 900.0),
                (0.0, 1000.0),
                |_| None
            ),
            Coast::Stay
        );
    }
}
