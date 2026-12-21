//! vue-native: one precise scroll event per frame, resampled to the frame's time.
//!
//! AppKit delivers a trackpad's events at about the display's rate but out of step with its
//! frames, and its momentum skips a tick and then sends twice the distance. Applied as they come,
//! a steady swipe moves 0, 2, 1, 0, 2 events' worth from frame to frame. Browsers resample instead:
//! the distance scrolled is read off the events' timestamps at a time tied to the frame.

use std::collections::VecDeque;

/// How far behind the frame the distance is read, so that most frames fall between two events.
const LAG: f64 = 0.005;
/// The furthest a finger's movement is carried past its last event, and momentum, which nothing
/// can turn around.
const FINGER_AHEAD: f64 = 0.004;
const MOMENTUM_AHEAD: f64 = 0.017;
/// Without an event for this long the gesture stands, at exactly the distance it reported.
const FINGER_REST: f64 = 0.020;
const MOMENTUM_REST: f64 = 0.040;
/// The gap assumed before a gesture's first event, and the shortest one a speed is taken from.
const NOMINAL_GAP: f64 = 1. / 120.;
const MIN_GAP: f64 = 0.002;
const KEPT: usize = 6;

type Offset = [f64; 2];

#[derive(Clone, Copy)]
struct Sample {
    at: f64,
    offset: Offset,
}

#[derive(Default)]
pub(super) struct ScrollResampler {
    /// The gesture's distance at its latest events, oldest first; empty at rest.
    samples: VecDeque<Sample>,
    /// How much of it was scrolled; at rest, what a prediction ran past the end.
    emitted: Offset,
    /// The way each axis last moved.
    heading: Offset,
    /// The way a prediction carried each axis past the distance reported, 0 where none did.
    ahead: Offset,
    momentum: bool,
    ended: bool,
}

impl ScrollResampler {
    pub(super) fn is_active(&self) -> bool {
        !self.samples.is_empty()
    }

    /// Forgets the gesture: another one began, and whatever was left of this one with it.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// An event of `delta`, sent at `at` (seconds of the host clock).
    pub(super) fn push(&mut self, at: f64, delta: Offset, momentum: bool) {
        self.momentum = momentum;
        self.ended = false;
        if delta == [0., 0.] {
            return;
        }
        for axis in 0..2 {
            if delta[axis] != 0. {
                self.heading[axis] = delta[axis].signum();
            }
        }
        let last = match self.samples.back() {
            Some(last) => *last,
            None => {
                let rest = Sample {
                    at: at - NOMINAL_GAP,
                    offset: [0., 0.],
                };
                self.samples.push_back(rest);
                rest
            }
        };
        let offset = [last.offset[0] + delta[0], last.offset[1] + delta[1]];
        if at - last.at < MIN_GAP / 4. {
            if let Some(last) = self.samples.back_mut() {
                last.offset = offset;
            }
            return;
        }
        self.samples.push_back(Sample { at, offset });
        if self.samples.len() > KEPT {
            self.samples.pop_front();
        }
    }

    /// The system said the momentum is over: the next frame takes what is left.
    pub(super) fn end(&mut self) {
        self.ended = true;
    }

    /// What the frame of time `frame` scrolls, in whole device pixels of `scale` while the gesture
    /// runs. A prediction that went too far is waited out, never scrolled back.
    pub(super) fn step(&mut self, frame: f64, scale: f64) -> Offset {
        let Some(last) = self.samples.back().copied() else {
            return [0., 0.];
        };
        let rest = if self.momentum {
            MOMENTUM_REST
        } else {
            FINGER_REST
        };
        if self.ended || frame - last.at > rest {
            return self.finish();
        }
        let at = frame - LAG;
        let step = self
            .towards(self.offset_at(at))
            .map(|by| (by * scale).trunc() / scale);
        for axis in 0..2 {
            if step[axis] == 0. {
                continue;
            }
            self.emitted[axis] += step[axis];
            let past = (self.emitted[axis] - last.offset[axis]) * self.heading[axis] > 0.;
            self.ahead[axis] = if at > last.at && past {
                self.heading[axis]
            } else {
                0.
            };
        }
        step
    }

    /// All that is left of the distance reported, at once. More of the gesture may follow.
    pub(super) fn finish(&mut self) -> Offset {
        let Some(last) = self.samples.back().copied() else {
            return [0., 0.];
        };
        let step = self.towards(last.offset);
        if self.ended {
            self.reset();
            return step;
        }
        self.samples.clear();
        for axis in 0..2 {
            self.emitted[axis] += step[axis] - last.offset[axis];
        }
        step
    }

    fn towards(&self, target: Offset) -> Offset {
        [0, 1].map(|axis| {
            let by = target[axis] - self.emitted[axis];
            let waits = by * self.ahead[axis] < 0. && self.heading[axis] == self.ahead[axis];
            if waits { 0. } else { by }
        })
    }

    fn offset_at(&self, at: f64) -> Offset {
        let along = |a: Sample, b: Sample, t: f64| {
            let part = (t - a.at) / (b.at - a.at).max(MIN_GAP);
            [0, 1].map(|axis| a.offset[axis] + (b.offset[axis] - a.offset[axis]) * part)
        };
        let count = self.samples.len();
        let (Some(first), Some(last)) = (self.samples.front(), self.samples.back()) else {
            return self.emitted;
        };
        if count < 2 || at <= first.at {
            return first.offset;
        }
        if at >= last.at {
            let before = self.samples[count - 2];
            let limit = if self.momentum {
                MOMENTUM_AHEAD
            } else {
                FINGER_AHEAD.min((last.at - before.at) / 2.)
            };
            return along(before, *last, at.min(last.at + limit));
        }
        for i in 1..count {
            if at < self.samples[i].at {
                return along(self.samples[i - 1], self.samples[i], at);
            }
        }
        last.offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f64 = 1. / 120.;

    /// Runs `events` (time, vertical delta) against 120 Hz frames; what each frame scrolled, until
    /// the gesture stood.
    fn run(events: &[(f64, f64)], momentum: bool) -> Vec<f64> {
        let mut resampler = ScrollResampler::default();
        let mut events = events.iter().peekable();
        let mut steps = Vec::new();
        for n in 0..2000 {
            let now = 1. + n as f64 * FRAME;
            while let Some((at, delta)) = events.next_if(|(at, _)| 1. + at <= now) {
                resampler.push(1. + at, [0., *delta], momentum);
            }
            if events.peek().is_none() && !resampler.is_active() {
                break;
            }
            steps.push(resampler.step(now, 2.)[1]);
        }
        steps
    }

    /// The middle of a gesture, its first and last frames left out.
    fn middle(steps: &[f64]) -> &[f64] {
        &steps[4..steps.len() - 6]
    }

    #[test]
    fn events_out_of_step_with_the_frames_scroll_evenly() {
        // 100 events a second, 10 px each: 1000 px/s, 8.3 px a frame.
        let events: Vec<_> = (0..100).map(|n| (n as f64 * 0.01, 10.)).collect();
        let steps = run(&events, false);
        assert!(
            middle(&steps).iter().all(|s| (7. ..=9.5).contains(s)),
            "{steps:?}"
        );
        // Stopped dead at full speed: the prediction may be up to `FINGER_AHEAD` too far.
        let sent = 1000.;
        assert!((sent..sent + 4.5).contains(&steps.iter().sum::<f64>()));
    }

    #[test]
    fn momentum_that_skips_a_tick_and_sends_it_with_the_next_scrolls_evenly() {
        let mut events = Vec::new();
        let mut owed = 0.;
        for n in 0..180 {
            let delta = 70. * 0.97f64.powi(n);
            if n % 4 == 2 {
                owed = delta;
                continue;
            }
            events.push((n as f64 * FRAME + 0.003, delta + owed));
            owed = 0.;
        }
        let steps = run(&events, true);
        for pair in steps[4..90].windows(2) {
            assert!(pair[0] > 0. && pair[1] > 0., "{steps:?}");
            assert!(
                (pair[0] - pair[1]).abs() <= pair[0] * 0.15 + 1.,
                "{steps:?}"
            );
        }
        let sent: f64 = events.iter().map(|e| e.1).sum();
        assert!((steps.iter().sum::<f64>() - sent).abs() < 2., "{steps:?}");
    }

    #[test]
    fn a_stop_never_scrolls_back() {
        let events: Vec<_> = (0..20).map(|n| (n as f64 * FRAME, 30.)).collect();
        for momentum in [false, true] {
            let steps = run(&events, momentum);
            assert!(steps.iter().all(|s| *s >= 0.), "{steps:?}");
        }
    }

    #[test]
    fn what_ran_ahead_before_a_pause_is_taken_off_what_follows() {
        let mut resampler = ScrollResampler::default();
        let mut scrolled = 0.;
        for burst in 0..10 {
            let begins = 1. + f64::from(burst) * 0.1;
            for n in 0..12 {
                let now = begins + f64::from(n) * FRAME;
                if n < 3 {
                    resampler.push(now, [0., 20.], true);
                }
                scrolled += resampler.step(now, 2.)[1];
            }
            assert!(!resampler.is_active());
        }
        assert!((600. ..=641.).contains(&scrolled), "{scrolled}");
    }

    #[test]
    fn a_finger_turning_around_is_followed() {
        let events: Vec<_> = (0..40)
            .map(|n| (n as f64 * FRAME, if n < 20 { 8. } else { -8. }))
            .collect();
        let steps = run(&events, false);
        assert!(steps.iter().sum::<f64>().abs() < 5., "{steps:?}");
        assert!(steps.iter().any(|s| *s < 0.));
    }

    #[test]
    fn movement_no_frame_has_shown_survives_a_turn() {
        let mut resampler = ScrollResampler::default();
        resampler.push(1., [0., 30.], false);
        resampler.push(1.008, [0., -1.], false);
        let scrolled: f64 = (0..6)
            .map(|n| resampler.step(1.016 + f64::from(n) * FRAME, 2.)[1])
            .sum();
        assert!((28. ..=29.).contains(&scrolled), "{scrolled}");
        assert!(!resampler.is_active());
    }

    #[test]
    fn finishing_early_gives_the_rest_and_the_gesture_goes_on() {
        let mut resampler = ScrollResampler::default();
        resampler.push(1., [0., 10.], false);
        resampler.push(1.008, [0., 10.], false);
        let mut scrolled = resampler.step(1.009, 2.)[1];
        scrolled += resampler.finish()[1];
        assert_eq!(scrolled, 20.);
        resampler.push(1.016, [0., 10.], false);
        scrolled += resampler.step(1.1, 2.)[1];
        assert_eq!(scrolled, 30.);
    }

    #[test]
    fn a_new_gesture_drops_what_was_left_of_the_last() {
        let mut resampler = ScrollResampler::default();
        resampler.push(1., [0., 80.], true);
        resampler.reset();
        assert!(!resampler.is_active());
        assert_eq!(resampler.step(1.01, 2.), [0., 0.]);
    }
}
