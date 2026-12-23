//! A box on its way to where layout put it, on the clock and the springs of a transition.

use std::time::Instant;

use super::parts::{Part, Parts, Unit};
use super::TransitionClock;
use crate::transition::LayoutTransition;

/// `x`, `y`, `width` and `height` in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Edges([f32; 4]);

impl Parts for Edges {
    fn parts(&self) -> Vec<Part> {
        self.0
            .map(|value| Part {
                value,
                unit: Unit::Length,
            })
            .to_vec()
    }

    fn with_parts(&self, parts: &[f32], _: &Self, _: &Self) -> Self {
        Self(std::array::from_fn(|i| parts[i]))
    }

    fn mix(from: &Self, to: &Self, t: f32) -> Self {
        Self(std::array::from_fn(|i| {
            from.0[i] + (to.0[i] - from.0[i]) * t
        }))
    }
}

#[derive(Clone, Debug)]
pub struct BoxMotion {
    from: Edges,
    to: Edges,
    clock: TransitionClock,
}

impl BoxMotion {
    /// `velocity` is per second, for a move that starts out of another one. `None` when there is
    /// nothing to show.
    pub fn new(
        spec: &LayoutTransition,
        from: [f32; 4],
        to: [f32; 4],
        velocity: Vec<f32>,
        now: Instant,
        device_scale: f32,
    ) -> Option<Self> {
        let spec = spec.as_transition();
        if spec.is_instant() || (from == to && velocity.is_empty()) {
            return None;
        }
        let (from, to) = (Edges(from), Edges(to));
        let clock = TransitionClock::new(&spec, now, &from, &to, velocity, device_scale);
        Some(Self { from, to, clock })
    }

    pub fn value(&self, now: Instant) -> [f32; 4] {
        let mut value = self.clock.value(&self.from, &self.to, now).0;
        for size in &mut value[2..] {
            *size = size.max(0.0);
        }
        value
    }

    pub fn velocity(&self, now: Instant) -> Vec<f32> {
        self.clock.velocity(&self.from, &self.to, now)
    }

    /// Both ends move, so what is on screen keeps its distance to the target.
    pub fn shift(&mut self, by: [f32; 4]) {
        for ends in [&mut self.from.0, &mut self.to.0] {
            for (end, by) in ends.iter_mut().zip(by) {
                *end += by;
            }
        }
    }

    pub fn finished(&self, now: Instant) -> bool {
        now >= self.clock.end()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn spec(css: &str) -> LayoutTransition {
        crate::transition::parse_layout_transition(css, &mut Vec::new())
            .expect("valid")
            .expect("not none")
    }

    fn x_at(motion: &BoxMotion, start: Instant, ms: f64) -> f32 {
        motion.value(start + Duration::from_secs_f64(ms / 1000.0))[0]
    }

    #[test]
    fn a_spring_keeps_the_speed_of_each_edge_through_two_changes_of_place() {
        let start = Instant::now();
        let spec = spec("400ms spring()");
        let mut motion = BoxMotion::new(
            &spec,
            [0., 0., 50., 20.],
            [300., 0., 50., 20.],
            Vec::new(),
            start,
            1.,
        )
        .unwrap();
        let mut at = start;
        for to in [[0., 200., 50., 20.], [150., 50., 80., 20.]] {
            let turn = at + Duration::from_millis(90);
            let (shown, before) = (motion.value(turn), motion.velocity(turn));
            assert!(before.iter().any(|v| v.abs() > 100.), "{before:?}");
            motion = BoxMotion::new(&spec, shown, to, before.clone(), turn, 1.).unwrap();
            let after = motion.velocity(turn);
            for i in 0..4 {
                assert!((motion.value(turn)[i] - shown[i]).abs() < 0.01);
                assert!(
                    (after[i] - before[i]).abs() < 1.,
                    "{i}: {before:?} {after:?}"
                );
            }
            at = turn;
        }
        assert!(motion.finished(at + Duration::from_secs(5)));
        assert_eq!(
            motion.value(at + Duration::from_secs(5)),
            [150., 50., 80., 20.]
        );
    }

    #[test]
    fn a_shift_keeps_the_distance_left() {
        let start = Instant::now();
        let mut motion = BoxMotion::new(
            &spec("100ms linear"),
            [0., 0., 10., 10.],
            [100., 0., 10., 10.],
            Vec::new(),
            start,
            1.,
        )
        .unwrap();
        motion.shift([40., 0., 0., 0.]);
        assert!((x_at(&motion, start, 50.) - 90.).abs() < 0.1);
        assert!((x_at(&motion, start, 200.) - 140.).abs() < 0.1);
    }

    #[test]
    fn an_overshoot_does_not_turn_a_size_negative() {
        let start = Instant::now();
        let motion = BoxMotion::new(
            &spec("200ms spring(0.8)"),
            [0., 0., 100., 100.],
            [0., 0., 1., 100.],
            Vec::new(),
            start,
            1.,
        )
        .unwrap();
        for ms in 0..600 {
            assert!(motion.value(start + Duration::from_millis(ms))[2] >= 0.);
        }
    }

    #[test]
    fn the_declaration_takes_a_time_an_easing_and_a_delay() {
        let parse = |css: &str| crate::transition::parse_layout_transition(css, &mut Vec::new());
        assert_eq!(parse("none"), Some(None));
        let full = parse("300ms ease-out -100ms").unwrap().unwrap();
        assert_eq!(full.duration, Duration::from_millis(300));
        assert_eq!(full.easing, crate::Easing::EaseOut);
        assert_eq!(full.delay.skip(), Duration::from_millis(100));
        assert!(parse("spring(1 170 26)").unwrap().is_some());
        for bad in [
            "",
            "ease-out",
            "spring()",
            "300ms opacity",
            "300ms, 200ms",
            "300ms none",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
