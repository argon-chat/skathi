//! A transition on a `spring()`: every part of the value is a spring of its own, so a new target
//! keeps the speed of each.

use std::time::Duration;

use super::parts::{Part, Parts};
use crate::spring::Motion;
use crate::transition::{Easing, TransitionSpec};

#[derive(Clone, Debug)]
pub(super) struct SpringRun {
    motion: Motion,
    /// What the parts had at the start, per second; empty from rest.
    velocity: Vec<f32>,
}

/// The parts of both ends, lists padded to the same length as interpolation pads them.
pub(super) fn differences<T: Parts>(from: &T, to: &T) -> Vec<(Part, Part)> {
    let (a, b) = (T::mix(from, to, 0.0).parts(), T::mix(from, to, 1.0).parts());
    if a.len() != b.len() {
        return Vec::new();
    }
    a.into_iter().zip(b).collect()
}

impl SpringRun {
    /// The run and the time it settles in. `None` for another easing, for a duration of zero and
    /// for a value that has no parts to move.
    pub fn start<T: Parts>(
        spec: &TransitionSpec,
        from: &T,
        to: &T,
        mut velocity: Vec<f32>,
        device_scale: f32,
    ) -> Option<(Self, Duration)> {
        let Easing::Spring(spring) = spec.easing else {
            return None;
        };
        let motion = spring.motion(spec.duration)?;
        let ends = differences(from, to);
        if ends.is_empty() {
            return None;
        }
        if !velocity.is_empty() {
            velocity.resize(ends.len(), 0.0);
            // The stiffest springs are faster than an `f32` holds.
            for v in velocity.iter_mut().filter(|v| !v.is_finite()) {
                *v = 0.0;
            }
        }
        let parts: Vec<_> = ends
            .iter()
            .enumerate()
            .map(|(i, (a, b))| {
                (
                    f64::from(a.value - b.value),
                    velocity.get(i).copied().map_or(0.0, f64::from),
                    f64::from(a.unit.tolerance(device_scale)),
                )
            })
            .collect();
        let settled = motion.settle(&parts, motion.settle_cap());
        Some((Self { motion, velocity }, Duration::from_secs_f64(settled)))
    }

    pub fn fraction(&self, active: Duration) -> f32 {
        (1.0 - self.motion.at(active.as_secs_f64()).position) as f32
    }

    /// `mixed`, the value a start from rest gives, with the way the first velocity adds.
    pub fn carried<T: Parts>(&self, mixed: T, from: &T, to: &T, active: Duration) -> T {
        if self.velocity.is_empty() {
            return mixed;
        }
        let carry = self.motion.at(active.as_secs_f64()).carry as f32;
        let parts: Vec<f32> = mixed
            .parts()
            .iter()
            .zip(&self.velocity)
            .map(|(part, v)| part.value + carry * v)
            .collect();
        mixed.with_parts(&parts, from, to)
    }

    pub fn velocity<T: Parts>(&self, from: &T, to: &T, active: Duration) -> Vec<f32> {
        let at = self.motion.at(active.as_secs_f64());
        differences(from, to)
            .into_iter()
            .enumerate()
            .map(|(i, (a, b))| {
                let first = self.velocity.get(i).copied().map_or(0.0, f64::from);
                (at.position_rate * f64::from(a.value - b.value) + at.carry_rate * first) as f32
            })
            .collect()
    }
}
