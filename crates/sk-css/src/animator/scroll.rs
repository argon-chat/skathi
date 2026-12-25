//! Animations driven by a scroll. The renderer reads the scroll position and hands it over as a
//! [`TimelineSample`]; between two samples nothing here moves, so such an animation never asks for
//! a frame.

use std::rc::Rc;
use std::time::Instant;

use super::{AnimEvent, AnimEventKind, AnimRun, Animator};
use crate::keyframes::{AnimationSpec, Keyframes, PlayState, ScrollPhase};
use crate::timeline::{AnimationTimeline, ScriptTimeline, TimelineGeometry, TimelineSample};
use crate::transition::TransitionProperty;

/// Names one scroll-driven animation until [`Animator::scroll_rev`] moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollKey {
    pub node: u32,
    run: Run,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Run {
    /// A CSS animation, by its place in `animation-name`.
    Css(usize),
    Script(u32),
}

/// What ties an animation to its timeline.
#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    Css(AnimationTimeline),
    /// `None` for a timeline without a source.
    Script(Option<ScriptTimeline>),
}

/// What a new sample did to an animation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Moved {
    #[default]
    No,
    /// Only how boxes paint, not where they lie.
    Paint,
    Layout,
}

pub(super) struct Scrolled {
    /// As declared; [`AnimRun::frames`] has the ones attached to a range placed.
    frames: Rc<Keyframes>,
    placed: Option<(TimelineGeometry, [f64; 2])>,
    sample: Option<TimelineSample>,
    /// Where a paused animation stopped, and whether that was at an end of the timeline.
    held: Option<(f64, bool)>,
    phase: Option<ScrollPhase>,
    progress: Option<f32>,
}

impl Scrolled {
    pub(super) fn new(frames: Rc<Keyframes>) -> Self {
        Self {
            frames,
            placed: None,
            sample: None,
            held: None,
            phase: None,
            progress: None,
        }
    }

    pub(super) fn progress(&self) -> Option<f32> {
        self.progress
    }

    pub(super) fn idle(&self) -> bool {
        self.phase.is_none()
    }

    /// How far through its range the animation is, for a change to the document timeline.
    pub(super) fn through(&self, spec: &AnimationSpec) -> f64 {
        let at = self.held.map(|(through, _)| through).or_else(|| {
            self.sample
                .map(|s| s.through(s.geometry.attach(&spec.range)))
        });
        at.unwrap_or(0.0).clamp(0.0, 1.0)
    }

    pub(super) fn is_for(&self, frames: &Rc<Keyframes>) -> bool {
        Rc::ptr_eq(&self.frames, frames)
    }

    pub(super) fn set_frames(&mut self, frames: Rc<Keyframes>) {
        self.frames = frames;
        self.placed = None;
    }
}

pub(super) fn paints_only(property: &TransitionProperty) -> bool {
    use TransitionProperty::*;
    matches!(
        property,
        Opacity
            | Transform
            | Translate
            | Rotate
            | Scale
            | Color
            | BackgroundColor
            | BorderColor
            | OutlineColor
            | OutlineWidth
            | OutlineOffset
            | TextDecorationColor
            | TextShadow
            | BoxShadow
            | BackdropFilter
            | Fill
            | Stroke
    )
}

/// What came of [`Animator::sample_scroll`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sampled {
    pub moved: Moved,
    /// The scroll positions around this one at which the animation stays as it is, while neither the
    /// timeline nor the animation changes.
    pub still: Option<[f64; 2]>,
}

impl AnimRun {
    fn still(&self) -> Option<[f64; 2]> {
        let scroll = self.scroll.as_deref()?;
        let (at, (geometry, range)) = (scroll.sample?.scroll, scroll.placed?);
        geometry.outside(range, at)
    }

    /// Follows the last sample, after it or the animation's own timing changed.
    pub(super) fn follow(&mut self, node: u32, events: &mut Vec<AnimEvent>) -> Moved {
        let Some(scroll) = self.scroll.as_deref_mut() else {
            return Moved::No;
        };
        let mut replaced = false;
        let now = scroll.sample.map(|sample| {
            let range = sample.geometry.attach(&self.spec.range);
            if scroll.placed != Some((sample.geometry, range)) {
                scroll.placed = Some((sample.geometry, range));
                let frames = scroll.frames.placed(&sample.geometry, range);
                replaced = !Rc::ptr_eq(&frames, &self.frames);
                self.frames = frames;
            }
            (sample.through(range), sample.at_boundary())
        });
        let at = if self.spec.play_state == PlayState::Paused {
            if scroll.held.is_none() {
                scroll.held = now;
            }
            scroll.held
        } else {
            scroll.held = None;
            now
        };
        let (phase, progress) = match at {
            Some((through, at_boundary)) => {
                let (phase, progress) = self.spec.scrolled(through, at_boundary);
                (Some(phase), progress)
            }
            None => (None, None),
        };
        let before = std::mem::replace(&mut scroll.phase, phase);
        for kind in boundary_events(before, phase) {
            events.push(AnimEvent {
                node,
                kind: *kind,
                name: self.spec.name.to_string(),
                elapsed: 0.0,
            });
        }
        self.ended = phase == Some(ScrollPhase::After);
        let moved = std::mem::replace(&mut scroll.progress, progress) != progress
            || replaced && progress.is_some();
        if !moved {
            Moved::No
        } else if self.custom_context.is_none() && self.properties.iter().all(paints_only) {
            Moved::Paint
        } else {
            Moved::Layout
        }
    }
}

fn boundary_events(
    before: Option<ScrollPhase>,
    after: Option<ScrollPhase>,
) -> &'static [AnimEventKind] {
    use AnimEventKind::{AnimationCancel, AnimationEnd, AnimationStart};
    use ScrollPhase::{Active, After, Before};
    match (before, after) {
        (None | Some(Before), Some(Active)) | (Some(After), Some(Active)) => &[AnimationStart],
        (None | Some(Before), Some(After)) | (Some(After), Some(Before)) => {
            &[AnimationStart, AnimationEnd]
        }
        (Some(Active), Some(Before | After)) => &[AnimationEnd],
        (Some(Before | Active), None) => &[AnimationCancel],
        _ => &[],
    }
}

impl Animator {
    /// Moves whenever the set of scroll-driven animations, or what one is attached to, may have.
    pub fn scroll_rev(&self) -> u64 {
        self.scroll_rev
    }

    pub fn any_scroll_driven(&self) -> bool {
        !self.scroll_nodes.is_empty()
    }

    pub(super) fn note_scroll_runs(&mut self, node: u32) {
        let runs = self.anims.get(&node).map_or(&[][..], Vec::as_slice);
        if runs.iter().any(|run| run.scroll.is_none()) {
            self.timed.insert(node);
        } else {
            self.timed.remove(&node);
        }
        let any = runs.iter().any(|run| run.scroll.is_some())
            || self
                .scripts
                .get(&node)
                .is_some_and(|list| list.iter().any(|a| a.scroll.is_some()));
        if any && self.could_displace(node) {
            self.displacing.insert(node);
        } else {
            self.displacing.remove(&node);
        }
        let changed = if any {
            self.scroll_nodes.insert(node);
            true
        } else {
            self.scroll_nodes.remove(&node)
        };
        if changed {
            self.scroll_rev += 1;
        }
    }

    /// Every scroll-driven animation with what it is attached to.
    pub fn scroll_runs(&self) -> impl Iterator<Item = (ScrollKey, Attachment)> + '_ {
        self.scroll_nodes.iter().flat_map(|&node| {
            let css = self.anims.get(&node).into_iter().flatten().enumerate();
            let css = css
                .filter(|(_, run)| run.scroll.is_some())
                .map(|(i, run)| (Run::Css(i), Attachment::Css(run.spec.timeline.clone())));
            let scripts = self.scripts.get(&node).into_iter().flatten();
            let scripts = scripts.filter_map(|a| {
                let scroll = a.scroll.as_deref()?;
                Some((Run::Script(a.id), Attachment::Script(scroll.timeline)))
            });
            css.chain(scripts)
                .map(move |(run, to)| (ScrollKey { node, run }, to))
        })
    }

    /// Hands an animation its timeline's position, `None` while the timeline is inactive.
    pub fn sample_scroll(&mut self, key: ScrollKey, sample: Option<TimelineSample>) -> Sampled {
        let sampled = match key.run {
            Run::Css(index) => self.sample_css(key.node, index, sample),
            Run::Script(id) => Sampled {
                moved: self.sample_script(key.node, id, sample),
                still: None,
            },
        };
        if sampled.moved != Moved::No {
            self.registered_samples.get_mut().remove(&key.node);
        }
        sampled
    }

    fn sample_css(&mut self, node: u32, index: usize, sample: Option<TimelineSample>) -> Sampled {
        let runs = self.anims.get_mut(&node);
        let Some(run) = runs.and_then(|runs| runs.get_mut(index)) else {
            return Sampled::default();
        };
        let moved = match run.scroll.as_deref_mut() {
            Some(scroll) if scroll.sample != sample => {
                scroll.sample = sample;
                run.follow(node, &mut self.events)
            }
            _ => Moved::No,
        };
        Sampled {
            moved,
            still: run.still(),
        }
    }

    fn sample_script(&mut self, node: u32, id: u32, sample: Option<TimelineSample>) -> Moved {
        let list = self.scripts.get_mut(&node).into_iter().flatten();
        let Some(animation) = list.into_iter().find(|a| a.id == id) else {
            return Moved::No;
        };
        match animation.scroll.as_deref_mut() {
            Some(scroll) if scroll.sample != sample => scroll.sample = sample,
            _ => return Moved::No,
        }
        let (moved, heard) = animation.follow();
        if heard {
            self.script_moves.push((id, false));
        }
        moved
    }

    fn could_displace(&self, node: u32) -> bool {
        use TransitionProperty::{Rotate, Scale, Transform, Translate};
        const DISPLACING: [TransitionProperty; 4] = [Translate, Rotate, Scale, Transform];
        let css = self.anims.get(&node).into_iter().flatten();
        let mut css = css.filter(|run| run.scroll.is_some());
        let scripts = self.scripts.get(&node).into_iter().flatten();
        let mut scripts = scripts.filter(|a| a.scroll.is_some());
        css.any(|run| run.properties.iter().any(|p| DISPLACING.contains(p)))
            || scripts.any(|a| {
                let mut steps = a.frames.steps.iter();
                steps.any(|step| DISPLACING.iter().any(|p| super::declares_keyframe(step, p)))
            })
    }

    /// The nodes a scroll-driven animation is transforming.
    pub fn scroll_displaced(&self) -> impl Iterator<Item = u32> + '_ {
        self.displacing.iter().copied().filter(|node| {
            let css = self.anims.get(node).into_iter().flatten();
            let mut css = css.filter_map(|run| run.scroll.as_ref());
            let scripts = self.scripts.get(node).into_iter().flatten();
            let mut scripts = scripts.filter_map(|a| a.scroll.as_ref());
            css.any(|s| s.progress.is_some()) || scripts.any(|s| s.progress().is_some())
        })
    }

    pub fn has_events(&self) -> bool {
        !self.events.is_empty() || !self.script_moves.is_empty()
    }

    pub fn scroll_driven(&self, node: u32) -> bool {
        self.scroll_nodes.contains(&node)
    }

    /// Carries a run over a change of `animation-timeline`: progress stays, as far as the new
    /// timeline lets it. `through` is what the old one had, in its own range.
    pub(super) fn attach_run(
        run: &mut AnimRun,
        frames: &Rc<Keyframes>,
        through: Option<f64>,
        now: Instant,
    ) {
        match (run.spec.scroll_driven(), run.scroll.take()) {
            (true, Some(mut scroll)) => {
                if !scroll.is_for(frames) {
                    scroll.set_frames(frames.clone());
                }
                run.scroll = Some(scroll);
            }
            (true, None) => {
                run.scroll = Some(Box::new(Scrolled::new(frames.clone())));
                run.paused_at = None;
            }
            (false, Some(scroll)) => {
                let elapsed = if scroll.idle() {
                    std::time::Duration::ZERO
                } else {
                    let count = Some(run.spec.iterations).filter(|count| count.is_finite());
                    let active = run.spec.iteration_time().as_secs_f64()
                        * f64::from(count.unwrap_or(1.0).max(0.0))
                        * through.unwrap_or(0.0);
                    let active = std::time::Duration::try_from_secs_f64(active);
                    (run.spec.delay.end_after(active.unwrap_or_default())).unwrap_or_default()
                };
                run.frames = frames.clone();
                run.start = now.checked_sub(elapsed).unwrap_or(now);
                run.pending = false;
                run.paused_for = std::time::Duration::ZERO;
                run.paused_at = (run.spec.play_state == PlayState::Paused).then_some(now);
                run.started = !scroll.idle();
            }
            (false, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{TimelineGeometry, ViewGeometry};
    use crate::{ComputedStates, Engine, Env};
    use gpui::StyleRefinement;
    use AnimEventKind::{AnimationCancel, AnimationEnd, AnimationStart};

    const FADE: &str = "@keyframes fade { from { opacity: 0 } to { opacity: 1 } }";

    struct Page {
        animator: Animator,
        now: Instant,
    }

    fn computed(sheet: &str, style: &str) -> (Engine, ComputedStates) {
        let mut diagnostics = Vec::new();
        let inline = crate::parse_inline_style(style, &mut diagnostics);
        assert_eq!(diagnostics, [""; 0]);
        let states = ComputedStates {
            animations: inline.animations.unwrap_or_default(),
            ..Default::default()
        };
        (Engine::compile(sheet), states)
    }

    impl Page {
        fn new() -> Self {
            Self {
                animator: Animator::new(),
                now: Instant::now(),
            }
        }

        fn style(&mut self, sheet: &str, style: &str) {
            let (engine, states) = computed(sheet, style);
            self.animator
                .on_computed_animations(1, &states, self.now, &|name| {
                    engine.keyframes(name, &Env::default())
                });
        }

        fn scroll(&mut self, sample: Option<TimelineSample>) -> Moved {
            let keys: Vec<_> = self.animator.scroll_runs().map(|(key, _)| key).collect();
            keys.into_iter()
                .map(|key| self.animator.sample_scroll(key, sample).moved)
                .max()
                .unwrap_or_default()
        }

        fn to(&mut self, scroll: f64) -> Moved {
            self.scroll(Some(at(scroll)))
        }

        fn opacity(&self) -> Option<f32> {
            self.animator
                .overlay(1, &StyleRefinement::default(), self.now)?
                .opacity
        }

        fn events(&mut self) -> Vec<AnimEventKind> {
            self.animator
                .take_events()
                .into_iter()
                .map(|e| e.kind)
                .collect()
        }
    }

    fn at(scroll: f64) -> TimelineSample {
        TimelineSample {
            scroll,
            geometry: TimelineGeometry {
                max_scroll: 1000.0,
                view: None,
            },
        }
    }

    #[test]
    fn progress_follows_the_scroll_and_never_asks_for_a_frame() {
        let mut p = Page::new();
        p.style(FADE, "animation: fade linear; animation-timeline: scroll()");
        assert_eq!(p.opacity(), None, "no position is known yet");
        assert_eq!(p.to(250.0), Moved::Paint);
        assert_eq!(p.opacity(), Some(0.25));
        assert_eq!(p.to(250.0), Moved::No);
        p.now += std::time::Duration::from_secs(5);
        p.animator.tick(p.now);
        assert_eq!(p.opacity(), Some(0.25));
        assert_eq!(p.animator.moving_nodes(p.now).count(), 0);
        assert!(!p.animator.any_animation(p.now));
        p.to(1000.0);
        assert_eq!(p.opacity(), Some(1.0), "the end needs no fill");
        p.to(0.0);
        assert_eq!(p.opacity(), Some(0.0));
    }

    #[test]
    fn duration_and_delay_in_time_do_not_change_the_range() {
        let mut p = Page::new();
        p.style(
            FADE,
            "animation: fade 3s 2s linear; animation-timeline: scroll()",
        );
        p.to(500.0);
        assert_eq!(p.opacity(), Some(0.5));
    }

    #[test]
    fn outside_its_range_only_a_filled_animation_paints() {
        for (fill, before, after) in [
            ("none", None, None),
            ("forwards", None, Some(1.0)),
            ("backwards", Some(0.0), None),
            ("both", Some(0.0), Some(1.0)),
        ] {
            let mut p = Page::new();
            p.style(
                FADE,
                &format!(
                    "animation: fade linear {fill}; animation-timeline: scroll(); \
                     animation-range: 20% 700px"
                ),
            );
            p.to(100.0);
            assert_eq!(p.opacity(), before, "{fill} before");
            p.to(450.0);
            assert_eq!(p.opacity(), Some(0.5), "{fill} inside");
            p.to(800.0);
            assert_eq!(p.opacity(), after, "{fill} after");
        }
    }

    #[test]
    fn iterations_and_direction_divide_the_range() {
        let mut p = Page::new();
        p.style(
            FADE,
            "animation: fade linear 2 alternate; animation-timeline: scroll()",
        );
        for (scroll, opacity) in [(250.0, 0.5), (500.0, 1.0), (750.0, 0.5), (1000.0, 0.0)] {
            p.to(scroll);
            assert_eq!(p.opacity(), Some(opacity), "{scroll}");
        }
        p.style(
            FADE,
            "animation: fade linear reverse; animation-timeline: scroll()",
        );
        p.to(250.0);
        assert_eq!(p.opacity(), Some(0.75));
    }

    #[test]
    fn an_inactive_timeline_paints_nothing_whatever_the_fill() {
        let mut p = Page::new();
        p.style(
            FADE,
            "animation: fade linear both; animation-timeline: scroll()",
        );
        p.to(500.0);
        assert_eq!(p.scroll(None), Moved::Paint);
        assert_eq!(p.opacity(), None);
        assert_eq!(p.events(), [AnimationStart, AnimationCancel]);
    }

    #[test]
    fn events_fire_as_the_scroll_crosses_the_range_in_either_direction() {
        let mut p = Page::new();
        p.style(
            FADE,
            "animation: fade linear; animation-timeline: scroll(); animation-range: 20% 80%",
        );
        p.to(0.0);
        assert_eq!(p.events(), []);
        p.to(500.0);
        assert_eq!(p.events(), [AnimationStart]);
        p.to(900.0);
        assert_eq!(p.events(), [AnimationEnd]);
        p.to(0.0);
        assert_eq!(p.events(), [AnimationStart, AnimationEnd]);
        p.animator.cancel_animations(1, p.now);
        assert_eq!(p.events(), [AnimationCancel]);
        assert!(!p.animator.any_scroll_driven());
    }

    #[test]
    fn a_paused_animation_holds_its_progress_and_resumes_at_the_scroll() {
        let mut p = Page::new();
        let style =
            |state: &str| format!("animation: fade linear {state}; animation-timeline: scroll()");
        p.style(FADE, &style("running"));
        p.to(300.0);
        p.style(FADE, &style("paused"));
        assert_eq!(p.to(700.0), Moved::No);
        assert_eq!(p.opacity(), Some(0.3));
        p.style(FADE, &style("running"));
        assert_eq!(p.opacity(), Some(0.7));
    }

    #[test]
    fn keyframes_attached_to_a_range_follow_the_layout() {
        let mut p = Page::new();
        p.style(
            "@keyframes a { entry 0% { opacity: 0 } entry 100% { opacity: 1 } \
             exit 0% { opacity: 1 } exit 100% { opacity: 0 } }",
            "animation: a linear; animation-timeline: view()",
        );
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
        for (scroll, opacity) in [(250.0, 0.5), (400.0, 1.0), (575.0, 0.25)] {
            p.scroll(Some(view(500.0, scroll)));
            assert_eq!(p.opacity(), Some(opacity), "{scroll}");
        }
        p.scroll(Some(view(1000.0, 775.0)));
        assert_eq!(p.opacity(), Some(0.75), "after the subject moved");
        p.scroll(Some(at(500.0)));
        assert_eq!(p.opacity(), None, "a scroll timeline has no `entry`");

        let mut p = Page::new();
        p.style(
            "@keyframes a { from { opacity: 0 } to { opacity: 0.2 } exit 100% { opacity: 0.8 } }",
            "animation: a linear; animation-timeline: view()",
        );
        for (scroll, opacity) in [(400.0, 0.4), (600.0, 0.8)] {
            p.scroll(Some(view(500.0, scroll)));
            assert_eq!(
                p.opacity(),
                Some(opacity),
                "the later keyframe wins at one offset"
            );
        }
    }

    #[test]
    fn a_change_to_the_document_timeline_keeps_the_progress() {
        let mut p = Page::new();
        p.style(
            FADE,
            "animation: fade 10s linear; animation-timeline: scroll(); animation-range: 100px 600px",
        );
        p.to(300.0);
        p.style(FADE, "animation: fade 10s linear");
        assert_eq!(p.opacity(), Some(0.4));
        assert!(!p.animator.any_scroll_driven());
        p.now += std::time::Duration::from_secs(1);
        assert_eq!(p.opacity(), Some(0.5));

        for delay in ["2s", "-2s"] {
            let time = format!("animation: fade 10s {delay} linear");
            let mut p = Page::new();
            p.style(FADE, &format!("{time}; animation-timeline: scroll()"));
            p.to(500.0);
            p.style(FADE, &time);
            assert_eq!(p.opacity(), Some(0.5), "with a delay of {delay}");
        }
    }

    #[test]
    fn reduced_motion_drops_scroll_driven_animations_too() {
        let mut p = Page::new();
        let style = "animation: fade linear both; animation-timeline: scroll()";
        p.style(FADE, style);
        p.to(400.0);
        p.animator.set_reduce_motion(true);
        assert_eq!(p.opacity(), None);
        p.style(FADE, style);
        assert!(!p.animator.any_scroll_driven());
    }

    #[test]
    fn a_spring_spreads_its_whole_curve_over_the_range() {
        let mut p = Page::new();
        p.style(
            "@keyframes move { to { margin-left: 100px } }",
            "animation: move spring(0.5); animation-timeline: scroll()",
        );
        let left = |p: &Page| {
            let mut base = StyleRefinement::default();
            base.margin.left = Some(gpui::px(0.0).into());
            match p.animator.overlay(1, &base, p.now)?.margin.left? {
                gpui::Length::Definite(gpui::DefiniteLength::Absolute(l)) => {
                    Some(f32::from(l.to_pixels(gpui::px(16.0))))
                }
                _ => None,
            }
        };
        assert_eq!(p.to(0.0), Moved::Layout);
        assert_eq!(left(&p), Some(0.0));
        let past = (1..1000).any(|s| {
            p.to(f64::from(s));
            left(&p).is_some_and(|x| x > 101.0)
        });
        assert!(past, "it overshoots on the way");
        p.to(1000.0);
        assert_eq!(left(&p), Some(100.0));
    }
}
