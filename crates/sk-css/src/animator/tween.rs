//! One number on its way to a target that may change, on the clock and the springs of a transition.

use std::time::Instant;

use super::parts::{Part, Parts, Unit};
use super::TransitionClock;
use crate::transition::LayoutTransition;

#[derive(Clone, Copy, Debug, PartialEq)]
struct One(f32, Unit);

impl Parts for One {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            value: self.0,
            unit: self.1,
        }]
    }

    fn with_parts(&self, parts: &[f32], _: &Self, _: &Self) -> Self {
        Self(parts[0], self.1)
    }

    fn mix(from: &Self, to: &Self, t: f32) -> Self {
        Self(from.0 + (to.0 - from.0) * t, to.1)
    }
}

#[derive(Clone, Debug)]
pub struct Tween {
    from: One,
    to: One,
    clock: Option<TransitionClock>,
}

impl Tween {
    /// A length in CSS pixels, at rest.
    pub fn length(at: f32) -> Self {
        Self::resting(One(at, Unit::Length))
    }

    /// A number whose steps below `step` nobody sees, at rest.
    pub fn number(at: f32, step: f32) -> Self {
        Self::resting(One(at, Unit::Step(step)))
    }

    fn resting(at: One) -> Self {
        Self {
            from: at,
            to: at,
            clock: None,
        }
    }

    pub fn target(&self) -> f32 {
        self.to.0
    }

    pub fn finished(&self, now: Instant) -> bool {
        self.clock.as_ref().is_none_or(|clock| now >= clock.end())
    }

    pub fn value(&self, now: Instant) -> f32 {
        match &self.clock {
            Some(clock) => clock.value(&self.from, &self.to, now).0,
            None => self.to.0,
        }
    }

    /// Both ends move, so what is on screen keeps its distance to the target.
    pub fn shift(&mut self, by: f32) {
        self.from.0 += by;
        self.to.0 += by;
    }

    /// Turns to `to` from here, on a spring with the speed it has.
    pub fn retarget(&mut self, to: f32, along: &LayoutTransition, now: Instant, device_scale: f32) {
        let spec = along.as_transition();
        let velocity = (self.clock.as_ref())
            .map(|clock| clock.velocity(&self.from, &self.to, now))
            .unwrap_or_default();
        self.from.0 = self.value(now);
        self.to.0 = to;
        let still = spec.is_instant() || (self.from == self.to && velocity.is_empty());
        self.clock = (!still).then(|| {
            TransitionClock::new(&spec, now, &self.from, &self.to, velocity, device_scale)
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_new_target_starts_from_the_place_and_speed_on_screen() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        for (value, carries) in [("300ms ease-out", false), ("300ms spring(0.2)", true)] {
            let along = crate::transition::parse_layout_transition(value, &mut Vec::new())
                .flatten()
                .unwrap();
            let mut tween = Tween::length(0.0);
            tween.retarget(10.0, &along, start, 1.0);
            let shown = tween.value(at(100));
            assert!(shown > 1.0, "{value}");
            tween.retarget(0.0, &along, at(100), 1.0);
            assert!((tween.value(at(100)) - shown).abs() < 1e-3, "{value}");
            assert_eq!(tween.value(at(105)) > shown, carries, "{value}");
            assert!(!tween.finished(at(110)), "{value}");
            assert!(tween.finished(at(5000)) && tween.value(at(5000)) == 0.0);
        }
    }
}
