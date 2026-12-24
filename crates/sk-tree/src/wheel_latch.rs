//! Keeps a wheel gesture on the elements its first event was for, as browsers do: content that
//! scrolls under a still pointer does not take the gesture over.

use std::time::{Duration, Instant};

use gpui::{App, Pixels, Point, ScrollEvent, TouchPhase, Window};

use crate::tree::{self, Tree};
use crate::{pointer, scroll, windows};

/// Chromium's figures for a wheel that reports no phases: the pause that ends its gesture, and how
/// far the hand on the mouse may move the pointer without ending it.
const PAUSE: Duration = Duration::from_millis(500);
const SLOP: f32 = 10.0;

pub(crate) struct Latch {
    gesture: Gesture,
    /// The first event's target and its ancestors, target first.
    path: Vec<u32>,
    /// Those with a hitbox under the pointer then: a box scrolls no gesture that began outside it.
    boxes: Vec<u32>,
}

impl Latch {
    /// Freed ids are used again: a new element must not pass for the one that was here.
    pub(crate) fn gc(&mut self, live: &impl Fn(u32) -> bool) {
        for id in self.path.iter_mut().filter(|id| !live(**id)) {
            *id = 0;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    /// Fingers are on the touchpad.
    Held,
    /// They lifted. Momentum follows without a phase of its own, or nothing does.
    Coasting,
    /// A device that reports no phases.
    Stepping,
    /// The system took it back: whatever comes next is another gesture.
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Gesture {
    stage: Stage,
    precise: bool,
    at: Point<Pixels>,
    last: Instant,
}

impl Gesture {
    fn begin(ev: &ScrollEvent, now: Instant) -> Self {
        Self {
            stage: match ev.touch_phase {
                TouchPhase::Started => Stage::Held,
                TouchPhase::Moved => Stage::Stepping,
                TouchPhase::Ended => Stage::Coasting,
                TouchPhase::Cancelled => Stage::Cancelled,
            },
            precise: ev.delta.precise(),
            at: ev.position,
            last: now,
        }
    }

    fn left(&self, p: Point<Pixels>) -> bool {
        let d = p - self.at;
        f32::from(d.x).hypot(f32::from(d.y)) >= SLOP
    }

    /// The gesture with `ev` in it, or `None` when `ev` begins another.
    fn next(self, ev: &ScrollEvent, now: Instant) -> Option<Self> {
        let paused = now.saturating_duration_since(self.last) >= PAUSE;
        let moved = self.left(ev.position);
        let over = match self.stage {
            // Both at once: the end of the gesture was lost.
            Stage::Held => paused && moved,
            Stage::Coasting => paused,
            Stage::Stepping => paused || moved,
            Stage::Cancelled => true,
        };
        if over || ev.touch_phase == TouchPhase::Started || ev.delta.precise() != self.precise {
            return None;
        }
        let stage = match ev.touch_phase {
            TouchPhase::Ended => Stage::Coasting,
            TouchPhase::Cancelled => Stage::Cancelled,
            _ => self.stage,
        };
        Some(Self {
            stage,
            last: now,
            ..self
        })
    }
}

pub(crate) fn release(window: &Window) {
    windows::here(window, |w| w.wheel_latch = None);
}

/// The pointer went to `p`: far enough ends a wheel without phases, even if it comes back.
pub(crate) fn pointer_moved(p: Point<Pixels>, window: &Window) {
    windows::here(window, |w| {
        w.wheel_latch
            .take_if(|l| l.gesture.stage == Stage::Stepping && l.gesture.left(p));
    });
}

/// Sends `ev` where its gesture began. `Err` is a gesture that needs a target: a new one, or one
/// whose boxes are gone.
pub(crate) fn follow(ev: &ScrollEvent, window: &mut Window, cx: &App) -> Result<(), Gesture> {
    let now = Instant::now();
    let Some(mut latch) = windows::here(window, |w| w.wheel_latch.take()) else {
        return Err(Gesture::begin(ev, now));
    };
    let Some(gesture) = latch.gesture.next(ev, now) else {
        return Err(Gesture::begin(ev, now));
    };
    let gone = tree::read_tree(|t| gone(t, &latch.path, pointer::window_root(t, window)));
    latch.path.drain(..gone);
    latch.boxes.retain(|id| latch.path.contains(id));
    if gone > 0 && !latch.boxes.iter().any(|&id| scroll::scrollable(id, cx)) {
        return Err(Gesture {
            at: ev.position,
            ..gesture
        });
    }
    let target = latch.path[0];
    window.vn_restrict_mouse_hit(&|tag| latch.boxes.contains(&tag), true);
    latch.gesture = gesture;
    windows::here(window, |w| {
        w.hit = Some(target);
        w.wheel_latch = Some(latch);
    });
    Ok(())
}

/// Where [`follow`] will send `ev`, when it goes on with the gesture under way.
pub(crate) fn target(ev: &ScrollEvent, window: &Window, cx: &App) -> Option<u32> {
    let root = tree::read_tree(|t| pointer::window_root(t, window));
    windows::here(window, |w| {
        let latch = w.wheel_latch.as_ref()?;
        latch.gesture.next(ev, Instant::now())?;
        let gone = tree::read_tree(|t| gone(t, &latch.path, root));
        let path = &latch.path[gone..];
        let scrolls = |id: &u32| path.contains(id) && scroll::scrollable(*id, cx);
        (gone == 0 || latch.boxes.iter().any(scrolls))
            .then(|| path.first().copied())
            .flatten()
    })
}

/// Latches `gesture` to `path`, the target under the pointer and its ancestors.
pub(crate) fn begin(path: Vec<u32>, gesture: Gesture, window: &mut Window) {
    let boxes = std::cell::RefCell::new(Vec::new());
    window.vn_restrict_mouse_hit(
        &|tag| {
            let on_path = path.contains(&tag);
            if on_path {
                boxes.borrow_mut().push(tag);
            }
            on_path
        },
        false,
    );
    windows::here(window, |w| {
        w.wheel_latch = Some(Latch {
            gesture,
            path,
            boxes: boxes.into_inner(),
        });
    });
}

/// How many of `path`'s first elements left it: removed, moved or hidden, or in something that is.
fn gone(t: &Tree, path: &[u32], root: u32) -> usize {
    let stands = |i: usize| {
        t.node(path[i]).is_some_and(|n| {
            n.computed.as_ref().is_none_or(|cs| {
                cs.base.display != Some(gpui::Display::None)
                    && cs.base.visibility != Some(gpui::Visibility::Hidden)
            }) && match path.get(i + 1) {
                Some(&parent) => n.parent == parent,
                None => path[i] == root,
            }
        })
    };
    (0..path.len())
        .rev()
        .find(|&i| !stands(i))
        .map_or(0, |i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, ScrollDelta};

    fn event(phase: TouchPhase, x: f32) -> ScrollEvent {
        ScrollEvent {
            position: gpui::point(px(x), px(0.)),
            delta: ScrollDelta::Pixels(gpui::point(px(0.), px(-8.))),
            touch_phase: phase,
            ..Default::default()
        }
    }

    fn after(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_wheel_without_phases_ends_at_a_pause_or_a_moved_pointer() {
        let t = Instant::now();
        let steps = Gesture::begin(&event(TouchPhase::Moved, 0.), t);
        let next = |x, ms| steps.next(&event(TouchPhase::Moved, x), t + after(ms));
        assert!(next(0., 499).is_some());
        assert!(next(0., 500).is_none());
        assert!(next(9.5, 1).is_some(), "a hand turning a wheel shakes");
        assert!(next(10., 1).is_none());
        let late = next(0., 400).unwrap();
        assert!(late
            .next(&event(TouchPhase::Moved, 0.), t + after(800))
            .is_some());
    }

    #[test]
    fn phases_hold_a_gesture_through_rests_and_momentum() {
        let t = Instant::now();
        let held = Gesture::begin(&event(TouchPhase::Started, 0.), t);
        let rested = held.next(&event(TouchPhase::Moved, 0.), t + after(5000));
        assert!(rested.is_some(), "fingers may rest");
        assert!(held
            .next(&event(TouchPhase::Moved, 50.), t + after(10))
            .is_some());
        assert!(
            held.next(&event(TouchPhase::Moved, 50.), t + after(5000))
                .is_none(),
            "its end never came"
        );

        let lifted = held
            .next(&event(TouchPhase::Ended, 0.), t + after(10))
            .unwrap();
        let momentum = lifted.next(&event(TouchPhase::Moved, 50.), t + after(20));
        assert!(momentum.is_some(), "wherever the pointer goes");
        assert!(
            momentum
                .unwrap()
                .next(&event(TouchPhase::Moved, 50.), t + after(520))
                .is_none(),
            "momentum that stopped is over"
        );
        assert!(
            momentum
                .unwrap()
                .next(&event(TouchPhase::Started, 50.), t + after(30))
                .is_none(),
            "fingers down during momentum begin another"
        );
    }

    #[test]
    fn a_cancelled_gesture_leaves_nothing_to_go_on_with() {
        let t = Instant::now();
        let held = Gesture::begin(&event(TouchPhase::Started, 0.), t);
        let cancelled = held
            .next(&event(TouchPhase::Cancelled, 0.), t)
            .expect("the cancel itself belongs to the gesture");
        assert!(cancelled.next(&event(TouchPhase::Moved, 0.), t).is_none());
        let alone = Gesture::begin(&event(TouchPhase::Cancelled, 0.), t);
        assert!(alone.next(&event(TouchPhase::Moved, 0.), t).is_none());
    }

    #[test]
    fn a_notched_wheel_is_not_part_of_a_touchpad_gesture() {
        let t = Instant::now();
        let held = Gesture::begin(&event(TouchPhase::Started, 0.), t);
        let notch = ScrollEvent {
            delta: ScrollDelta::Lines(gpui::point(0., -1.)),
            ..event(TouchPhase::Moved, 0.)
        };
        assert!(held.next(&notch, t + after(10)).is_none());
    }

    #[test]
    fn a_path_loses_what_was_removed_moved_or_hidden() {
        tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let [list, row, cell, other] = [(); 4].map(|()| t.create_element(div));
            t.insert(list, root, 0);
            t.insert(row, list, 0);
            t.insert(cell, row, 0);
            t.insert(other, root, 0);
            let path = [cell, row, list, root];
            assert_eq!(gone(t, &path, root), 0);
            assert_eq!(gone(t, &path, other), 4, "another window's root");

            for (display, visibility) in [
                (Some(gpui::Display::None), None),
                (None, Some(gpui::Visibility::Hidden)),
            ] {
                let mut hidden = sk_css::ComputedStates::default();
                hidden.base = std::rc::Rc::new(gpui::StyleRefinement {
                    display,
                    visibility,
                    ..Default::default()
                });
                t.node_mut(row).unwrap().computed = Some(hidden);
                assert_eq!(gone(t, &path, root), 2);
            }
            t.node_mut(row).unwrap().computed = None;

            t.insert(row, other, 0);
            assert_eq!(gone(t, &path, root), 2, "moved elsewhere");
            t.insert(row, list, 0);
            t.remove(cell);
            assert_eq!(gone(t, &path, root), 1);
        });
    }

    #[test]
    fn a_new_element_with_a_removed_ones_id_is_not_on_the_path() {
        tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let row = t.create_element(div);
            t.insert(row, root, 0);
            let mut latch = Latch {
                gesture: Gesture::begin(&event(TouchPhase::Started, 0.), Instant::now()),
                path: vec![row, root],
                boxes: vec![row],
            };
            t.remove(row);
            latch.gc(&|id| t.node(id).is_some());
            t.release_freed();
            let next = t.create_element(div);
            assert_eq!(next, row, "the id is used again");
            t.insert(next, root, 0);
            assert_eq!(gone(t, &latch.path, root), 1);
        });
    }
}
