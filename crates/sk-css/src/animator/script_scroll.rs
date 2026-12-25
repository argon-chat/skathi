//! Script animations on a `ScrollTimeline` or a `ViewTimeline`. Their times are percentages of the
//! timeline, and the timing of the effect is stretched over the animation's range.

use std::rc::Rc;

use super::script::{ScriptAnim, ScriptClock, ScriptSample, ScriptTiming};
use super::scroll::{paints_only, Moved};
use super::Animator;
use crate::keyframes::Keyframes;
use crate::timeline::{AnimationRange, ScriptTimeline, TimelineGeometry, TimelineSample};
use crate::transition::{Easing, TransitionProperty};

pub(super) struct ScriptScroll {
    /// `None` for a timeline without a source.
    pub(super) timeline: Option<ScriptTimeline>,
    range: AnimationRange,
    /// The start follows the edge of the range.
    align: bool,
    pub(super) sample: Option<TimelineSample>,
    /// What the keyframes were last placed for.
    pub(super) placed: Option<(TimelineGeometry, [f64; 2])>,
    /// The range's length in percent, as last known.
    length: f64,
    /// `None` while the timeline is inactive, then whether the animation is past its end.
    finished: Option<bool>,
    progress: Option<f64>,
}

impl ScriptTiming {
    /// The timing to stretch over a range: a duration of `auto` leaves no room for delays in time,
    /// and an infinite count none for its iterations.
    fn proportional(&self) -> ScriptTiming {
        let mut timing = *self;
        if self.auto_duration || self.iterations.is_infinite() {
            timing.delay = 0.0;
            timing.end_delay = 0.0;
        }
        if self.iterations.is_infinite() {
            timing.duration = 0.0;
            if matches!(timing.easing, Easing::Spring(_)) {
                timing.easing = Easing::Linear;
            }
        } else if self.auto_duration && timing.iteration_duration() == 0.0 {
            timing.duration = 1.0;
        }
        timing
    }

    /// [`ScriptTiming::sample`] `local` percent into a range `length` percent long. `at_boundary` is
    /// whether the timeline is at one of its ends, where the effect is still active.
    pub fn sample_scrolled(
        &self,
        local: Option<f64>,
        length: f64,
        backwards: bool,
        at_boundary: bool,
    ) -> ScriptSample {
        let timing = self.proportional();
        let end = timing.end_time();
        let local = local.map(|local| {
            if length > 0.0 {
                local / length * end
            } else {
                local
            }
        });
        timing.sample_at(local, backwards, at_boundary)
    }

    /// The timing in percent: start delay, end delay, one iteration, active duration and end.
    pub fn percentages(&self, length: f64) -> [f64; 5] {
        let timing = self.proportional();
        let end = timing.end_time();
        let share = if end > 0.0 { length / end } else { 0.0 };
        [
            timing.delay,
            timing.end_delay,
            timing.iteration_duration(),
            timing.active_duration(),
            end,
        ]
        .map(|time| time * share)
    }
}

impl ScriptScroll {
    fn new(timeline: Option<ScriptTimeline>, range: AnimationRange) -> Self {
        Self {
            timeline,
            range,
            align: false,
            sample: None,
            placed: None,
            length: 100.0,
            finished: None,
            progress: None,
        }
    }

    pub(super) fn progress(&self) -> Option<f64> {
        self.progress
    }

    /// `true` when the script has to hear of it.
    fn follow(&mut self, timing: &ScriptTiming, clock: &ScriptClock) -> bool {
        let read = self.sample.map(|sample| sample.percent(&self.range));
        let start = match read {
            Some([_, start, end]) => {
                self.length = (end - start).max(0.0);
                if !self.align {
                    clock.start
                } else if clock.rate < 0.0 {
                    Some(end)
                } else {
                    Some(start)
                }
            }
            None => None,
        };
        let current = clock
            .hold
            .or_else(|| Some((read?[0] - start?) * clock.rate));
        let boundary = self.sample.is_some_and(|sample| sample.at_boundary());
        self.progress = timing
            .sample_scrolled(current, self.length, clock.rate < 0.0, boundary)
            .progress;
        let finished = read.map(|_| {
            clock.hold.is_none()
                && current.is_some_and(|current| {
                    clock.rate > 0.0 && current >= self.length || clock.rate < 0.0 && current <= 0.0
                })
        });
        std::mem::replace(&mut self.finished, finished) != finished
    }
}

fn paints(frames: &Keyframes) -> bool {
    TransitionProperty::keyframed().all(|property| {
        paints_only(&property)
            || !frames
                .steps
                .iter()
                .any(|step| super::declares_keyframe(step, &property))
    })
}

impl ScriptAnim {
    pub(super) fn follow(&mut self) -> (Moved, bool) {
        let Some(scroll) = self.scroll.as_deref_mut() else {
            return (Moved::No, false);
        };
        let before = scroll.progress;
        let heard = scroll.follow(&self.timing, &self.clock);
        let mut replaced = false;
        if let Some(sample) = &scroll.sample {
            let range = sample.geometry.attach(&scroll.range);
            if scroll.placed != Some((sample.geometry, range)) {
                scroll.placed = Some((sample.geometry, range));
                let frames = self.declared.placed(&sample.geometry, range);
                replaced = scroll.progress.is_some() && !Rc::ptr_eq(&frames, &self.frames);
                self.frames = frames;
            }
        }
        let moved = if scroll.progress == before && !replaced {
            Moved::No
        } else if paints(&self.declared) {
            Moved::Paint
        } else {
            Moved::Layout
        };
        (moved, heard)
    }
}

impl Animator {
    /// Puts script animation `id` on a scroll or view timeline, or with `None` on the document's.
    pub fn script_attach(
        &mut self,
        id: u32,
        to: Option<(Option<ScriptTimeline>, AnimationRange)>,
    ) -> Option<u32> {
        let node = *self.script_nodes.get(&id)?;
        let animation = self
            .scripts
            .get_mut(&node)?
            .iter_mut()
            .find(|a| a.id == id)?;
        animation.frames = animation.declared.clone();
        animation.scroll = to.map(|(timeline, range)| {
            let old = animation.scroll.take();
            let mut scroll = Box::new(ScriptScroll::new(timeline, range));
            if let Some(old) = old {
                scroll.align = old.align;
                if old.timeline == timeline {
                    (scroll.sample, scroll.finished) = (old.sample, old.finished);
                }
            }
            scroll
        });
        animation.follow();
        self.note_scroll_runs(node);
        Some(node)
    }

    pub fn script_align(&mut self, id: u32, align: bool) {
        let animation = self
            .script_nodes
            .get(&id)
            .and_then(|node| self.scripts.get_mut(node))
            .and_then(|list| list.iter_mut().find(|a| a.id == id));
        if let Some(scroll) = animation.and_then(|a| a.scroll.as_deref_mut()) {
            scroll.align = align;
        }
    }

    /// The script animations whose timeline started, stopped or crossed an end of their range, and
    /// with `true` those whose node is gone.
    pub fn take_script_moves(&mut self) -> Vec<(u32, bool)> {
        std::mem::take(&mut self.script_moves)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyframes::FillMode;
    use crate::timeline::{parse_range_edge, HeldNode, RangeOffset, TimelineAxis, ViewGeometry};
    use crate::{script_keyframes, ScriptFrame};
    use gpui::StyleRefinement;
    use std::time::Instant;

    const SCROLL: ScriptTimeline = ScriptTimeline::Scroll {
        source: HeldNode { id: 9, mark: 1 },
        axis: TimelineAxis::Block,
    };

    struct Page(Animator);

    impl Page {
        fn new(timing: ScriptTiming, range: [&str; 2]) -> Self {
            let frames = [(0.0, "0"), (1.0, "1")].map(|(offset, value)| ScriptFrame {
                offset,
                range: None,
                easing: None,
                decls: vec![("opacity".into(), value.into())],
            });
            let frames = script_keyframes(&frames, &Default::default(), &Default::default()).0;
            let mut animator = Animator::new();
            animator.script_set(1, 7, frames, timing);
            let range = [
                parse_range_edge(range[0], 0.0).unwrap(),
                parse_range_edge(range[1], 1.0).unwrap(),
            ];
            animator.script_attach(1, Some((Some(SCROLL), range)));
            let mut page = Self(animator);
            page.clock(None, None, 1.0, true);
            page
        }

        fn clock(&mut self, start: Option<f64>, hold: Option<f64>, rate: f64, align: bool) {
            self.0.script_align(1, align);
            self.0.script_clock(1, ScriptClock { start, hold, rate });
        }

        fn to(&mut self, scroll: f64) -> Option<f32> {
            self.sample(Some(TimelineSample {
                scroll,
                geometry: TimelineGeometry {
                    max_scroll: 1000.0,
                    view: None,
                },
            }))
        }

        fn sample(&mut self, sample: Option<TimelineSample>) -> Option<f32> {
            let key = self.0.scroll_runs().next().unwrap().0;
            self.0.sample_scroll(key, sample);
            self.0
                .overlay(7, &StyleRefinement::default(), Instant::now())?
                .opacity
        }
    }

    fn lasting(duration: f64) -> ScriptTiming {
        ScriptTiming {
            duration,
            ..Default::default()
        }
    }

    #[test]
    fn the_effect_spans_the_range_and_the_script_hears_of_its_ends() {
        let mut p = Page::new(lasting(3000.0), ["20%", "700px"]);
        assert_eq!(p.to(450.0), Some(0.5));
        assert_eq!(
            p.0.take_script_moves(),
            [(1, false)],
            "the timeline is active"
        );
        assert_eq!(p.to(600.0), Some(0.8));
        assert_eq!(p.0.take_script_moves(), []);
        assert_eq!(p.to(800.0), None);
        assert_eq!(p.0.take_script_moves(), [(1, false)]);
        assert_eq!(p.to(450.0), Some(0.5));
        assert_eq!(p.0.take_script_moves(), [(1, false)]);
        assert_eq!(p.sample(None), None);
        assert_eq!(p.0.take_script_moves(), [(1, false)]);
        assert!(!p.0.any_animation(Instant::now()));
    }

    #[test]
    fn delays_take_their_share_of_the_range_unless_the_duration_is_auto() {
        let delayed = ScriptTiming {
            delay: 1000.0,
            end_delay: 1000.0,
            fill: FillMode::Both,
            ..lasting(2000.0)
        };
        let mut p = Page::new(delayed, ["normal", "normal"]);
        for (scroll, opacity) in [(100.0, 0.0), (250.0, 0.0), (500.0, 0.5), (900.0, 1.0)] {
            assert_eq!(p.to(scroll), Some(opacity), "{scroll}");
        }
        assert_eq!(delayed.percentages(80.0), [20.0, 20.0, 40.0, 40.0, 80.0]);
        let auto = ScriptTiming {
            auto_duration: true,
            duration: 0.0,
            iterations: 2.0,
            ..delayed
        };
        assert_eq!(auto.percentages(100.0), [0.0, 0.0, 50.0, 100.0, 100.0]);
        assert_eq!(Page::new(auto, ["normal", "normal"]).to(250.0), Some(0.5));
    }

    #[test]
    fn a_reversed_aligned_animation_starts_at_the_end_of_the_range() {
        let mut p = Page::new(lasting(1000.0), ["0%", "50%"]);
        p.clock(None, None, -1.0, true);
        assert_eq!(p.to(125.0), Some(0.75));
        p.clock(Some(50.0), None, -1.0, false);
        assert_eq!(p.to(400.0), Some(0.2));
    }

    #[test]
    fn a_held_time_stays_through_a_scroll_and_an_inactive_timeline() {
        let mut p = Page::new(lasting(1000.0), ["normal", "normal"]);
        p.to(100.0);
        p.clock(None, Some(30.0), 1.0, false);
        assert_eq!(p.to(900.0), Some(0.3));
        assert_eq!(p.sample(None), Some(0.3));
    }

    #[test]
    fn keyframes_attached_to_a_range_follow_the_timeline() {
        let mut p = Page::new(lasting(1000.0), ["normal", "normal"]);
        let frames = [("entry 0%", "0.2"), ("entry 100%", "1"), ("exit 100%", "0")];
        let frames = frames.map(|(at, value)| ScriptFrame {
            offset: 0.0,
            range: RangeOffset::from_css(at),
            easing: None,
            decls: vec![("opacity".into(), value.into())],
        });
        let frames = script_keyframes(&frames, &Default::default(), &Default::default()).0;
        p.0.script_set(1, 7, frames, lasting(1000.0));
        let view = |start: f64, scroll: f64| TimelineSample {
            scroll,
            geometry: TimelineGeometry {
                max_scroll: 2000.0,
                view: Some(
                    ViewGeometry {
                        start,
                        size: 100.0,
                        port: 300.0,
                        ..Default::default()
                    }
                    .ranges(),
                ),
            },
        };
        for (start, scroll, opacity) in [
            (500.0, 250.0, 0.6),
            (500.0, 300.0, 1.0),
            (500.0, 450.0, 0.5),
            (1000.0, 950.0, 0.5),
        ] {
            let got = p.sample(Some(view(start, scroll))).unwrap();
            assert!((got - opacity).abs() < 1e-5, "{start} {scroll}: {got}");
        }
        assert_eq!(p.to(500.0), None, "a scroll timeline has no `entry`");
    }

    #[test]
    fn dropping_or_losing_the_node_leaves_nothing_behind() {
        let mut p = Page::new(lasting(1000.0), ["normal", "normal"]);
        p.0.script_drop(1);
        assert!(!p.0.any_scroll_driven());
        let mut p = Page::new(lasting(1000.0), ["normal", "normal"]);
        p.0.gc(&|_| false);
        assert!(!p.0.any_scroll_driven());
        assert_eq!(p.0.take_script_moves(), [(1, true)]);
        let mut p = Page::new(lasting(1000.0), ["normal", "normal"]);
        p.0.script_attach(1, None);
        assert!(!p.0.any_scroll_driven());
    }
}
