//! `@keyframes` and `animation-*`. Keyframes compile document-wide onto the `Engine`, the
//! `animation-*` declarations fold per element into `AnimationSpec`s, and the animator joins them.
//! The timeline is per property: a keyframe is a stop only for the properties it declares, a
//! missing 0% / 100% takes the element's own value, and `animation-timing-function` governs the
//! segment starting at its keyframe.

use std::rc::Rc;
use std::time::Duration;

use gpui::StyleRefinement;

use crate::timeline::{
    AnimationRange, AnimationTimeline, RangeEdge, RangeOffset, TimelineGeometry,
};
use crate::transition::{Delay, Easing};

#[derive(Clone)]
pub struct Keyframe {
    pub offset: f32,
    /// Its place in the block: of two at one offset the later one wins.
    pub order: usize,
    /// A selector like `entry 25%`: the offset follows from the timeline ([`Keyframes::placed`]),
    /// and without one the keyframe does not apply.
    pub range: Option<RangeOffset>,
    pub easing: Option<Easing>,
    pub style: Rc<StyleRefinement>,
    pub outline: crate::mapper::OutlinePatch,
    /// `filter` is a `url()`, which interpolates with no list of functions.
    pub filter_url: bool,
    /// `var()`-composed declarations: the block is document-scoped but custom properties are per
    /// element, so they are substituted by `Engine::keyframes_for` when a run starts.
    pub dynamic: Option<Rc<crate::mapper::Decls>>,
    pub custom: Option<Rc<crate::mapper::Decls>>,
}

pub struct Keyframes {
    pub steps: Vec<Keyframe>,
    pub dynamic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FillMode {
    #[default]
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PlayState {
    #[default]
    Running,
    Paused,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimationSpec {
    pub name: Rc<str>,
    pub duration: Duration,
    pub delay: Delay,
    pub iterations: f32,
    pub direction: Direction,
    pub fill: FillMode,
    pub easing: Easing,
    pub play_state: PlayState,
    pub timeline: AnimationTimeline,
    pub range: AnimationRange,
}

impl AnimationSpec {
    pub fn is_inert(&self) -> bool {
        self.name.is_empty()
            || match self.timeline {
                AnimationTimeline::Auto => self.iteration_time().is_zero() && self.delay.is_zero(),
                AnimationTimeline::None => true,
                _ => false,
            }
    }

    /// Whether a scroll drives the animation instead of the clock.
    pub fn scroll_driven(&self) -> bool {
        !matches!(
            self.timeline,
            AnimationTimeline::Auto | AnimationTimeline::None
        )
    }

    /// The phase of a scroll-driven animation `through` its range, and what it paints there. The
    /// range is the whole active interval: a duration and a delay in time mean nothing on it.
    /// `at_boundary` is whether the timeline is at one of its ends.
    pub fn scrolled(&self, through: f64, at_boundary: bool) -> (ScrollPhase, Option<f32>) {
        let active = if self.iterations.is_finite() && self.iterations > 0.0 {
            1.0
        } else {
            0.0
        };
        let phase = if through < 0.0 {
            ScrollPhase::Before
        } else if through > active || (through == active && !at_boundary) {
            ScrollPhase::After
        } else {
            ScrollPhase::Active
        };
        let progress = match phase {
            ScrollPhase::Before => matches!(self.fill, FillMode::Backwards | FillMode::Both)
                .then(|| self.direct(0.0, 0.0)),
            ScrollPhase::Active if through < active => {
                let overall = through * f64::from(self.iterations);
                Some(self.direct(overall.floor() as f32, overall.fract() as f32))
            }
            ScrollPhase::Active => Some(self.final_progress()),
            ScrollPhase::After => matches!(self.fill, FillMode::Forwards | FillMode::Both)
                .then(|| self.final_progress()),
        };
        (phase, progress)
    }

    /// One iteration: the declared duration, or the time a spring takes to settle.
    pub fn iteration_time(&self) -> Duration {
        self.easing.run_time(self.duration)
    }

    pub fn total(&self) -> Option<Duration> {
        if !self.iterations.is_finite() {
            return None;
        }
        // A count that carries the end past what a `Duration` holds never ends as far as anyone
        // watching can tell; `mul_f32` would panic.
        let run = self.iteration_time().as_secs_f64() * self.iterations.max(0.0) as f64;
        let run = Duration::try_from_secs_f64(run).ok()?;
        self.delay.end_after(run)
    }

    /// Time spent in the active interval, counting a negative delay as already run.
    pub fn active_time(&self, elapsed: Duration) -> Duration {
        (elapsed + self.delay.skip()).saturating_sub(self.delay.wait())
    }

    pub fn phase(&self, elapsed: Duration) -> Phase {
        let Some(running) = self.delay.active(elapsed) else {
            return Phase::Delayed;
        };
        let iteration_time = self.iteration_time();
        if iteration_time.is_zero() {
            return Phase::Finished {
                progress: self.final_progress(),
            };
        }
        let raw = running.as_secs_f64() / iteration_time.as_secs_f64();
        if raw >= self.iterations as f64 {
            return Phase::Finished {
                progress: self.final_progress(),
            };
        }
        let iteration = raw.floor() as f32;
        Phase::Running {
            iteration,
            progress: self.direct(iteration, (raw - raw.floor()) as f32),
        }
    }

    fn final_progress(&self) -> f32 {
        let last = if self.iterations.is_finite() {
            self.iterations.max(0.0)
        } else {
            1.0
        };
        if last == 0.0 {
            return self.direct(0.0, 0.0);
        }
        if last.fract() == 0.0 {
            self.direct(last - 1.0, 1.0)
        } else {
            self.direct(last.floor(), last.fract())
        }
    }

    fn direct(&self, iteration: f32, progress: f32) -> f32 {
        let odd = (iteration as i64) % 2 != 0;
        let reverse = match self.direction {
            Direction::Normal => false,
            Direction::Reverse => true,
            Direction::Alternate => odd,
            Direction::AlternateReverse => !odd,
        };
        if reverse {
            1.0 - progress
        } else {
            progress
        }
    }
}

/// Where a scroll is relative to an animation's range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPhase {
    Before,
    Active,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Delayed,
    Running { iteration: f32, progress: f32 },
    Finished { progress: f32 },
}

impl Keyframes {
    /// The keyframes with those attached to a named range at the offsets `geometry` gives them;
    /// the ones whose range the timeline lacks drop out.
    pub fn placed(self: &Rc<Self>, geometry: &TimelineGeometry, range: [f64; 2]) -> Rc<Self> {
        if self.steps.iter().all(|step| step.range.is_none()) {
            return self.clone();
        }
        let mut steps: Vec<Keyframe> = self
            .steps
            .iter()
            .filter_map(|step| {
                let offset = match step.range {
                    None => step.offset,
                    Some(attached) => geometry.keyframe(attached, range)?,
                };
                Some(Keyframe {
                    offset,
                    range: None,
                    ..step.clone()
                })
            })
            .collect();
        steps.sort_by(|a, b| a.offset.total_cmp(&b.offset).then(a.order.cmp(&b.order)));
        Rc::new(Keyframes {
            steps,
            dynamic: self.dynamic,
        })
    }

    pub fn segment<'a>(
        &'a self,
        declares: &dyn Fn(&StyleRefinement) -> bool,
        progress: f32,
    ) -> Option<Segment<'a>> {
        self.segment_steps(&|step| declares(&step.style), progress)
    }

    pub(crate) fn segment_steps<'a>(
        &'a self,
        declares: &dyn Fn(&Keyframe) -> bool,
        progress: f32,
    ) -> Option<Segment<'a>> {
        let mut before: Option<&Keyframe> = None;
        let mut after: Option<&Keyframe> = None;
        for step in self
            .steps
            .iter()
            .filter(|s| s.range.is_none() && declares(s))
        {
            if step.offset <= progress {
                before = Some(step);
            } else if after.is_none_or(|a| a.offset == step.offset) {
                after = Some(step);
            } else {
                break;
            }
        }
        let span = |a: f32, b: f32| {
            let width = b - a;
            if width > 0.0 {
                ((progress - a) / width).clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        match (before, after) {
            (None, None) => None,
            (None, Some(to)) => Some(Segment {
                from: None,
                to: Some(to),
                t: span(0.0, to.offset),
                easing: None,
            }),
            // Nothing after the last declared keyframe: interpolate to itself, so `fill-mode:
            // forwards` holds the end value instead of snapping back to the element's own.
            (Some(from), None) if from.offset >= 1.0 => Some(Segment {
                from: Some(from),
                to: Some(from),
                t: 1.0,
                easing: from.easing,
            }),
            (Some(from), None) => Some(Segment {
                from: Some(from),
                to: None,
                t: span(from.offset, 1.0),
                easing: from.easing,
            }),
            (Some(from), Some(to)) => Some(Segment {
                from: Some(from),
                to: Some(to),
                t: span(from.offset, to.offset),
                easing: from.easing,
            }),
        }
    }
}

/// `animation-*` longhands without a list: a lone `animation-play-state: paused` or
/// `animation-fill-mode: forwards` (reka-ui's `Presence` writes it) must not delete the animation
/// the sheet started, so it applies as a patch over the winning list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationPatch {
    pub duration: Option<Duration>,
    pub delay: Option<Delay>,
    pub easing: Option<Easing>,
    pub iterations: Option<f32>,
    pub direction: Option<Direction>,
    pub fill: Option<FillMode>,
    pub play_state: Option<PlayState>,
    // A later animation-name must not reset an earlier duration, and duration lists must keep
    // cycling even when a later rule changes names.
    #[doc(hidden)]
    pub declarations: Option<Rc<AnimationDeclarations>>,
}

impl AnimationPatch {
    pub fn is_empty(&self) -> bool {
        *self == AnimationPatch::default()
    }

    pub fn apply_over(&self, into: &mut AnimationPatch) {
        if self.duration.is_some() {
            into.duration = self.duration;
        }
        if self.delay.is_some() {
            into.delay = self.delay;
        }
        if self.easing.is_some() {
            into.easing = self.easing;
        }
        if self.iterations.is_some() {
            into.iterations = self.iterations;
        }
        if self.direction.is_some() {
            into.direction = self.direction;
        }
        if self.fill.is_some() {
            into.fill = self.fill;
        }
        if self.play_state.is_some() {
            into.play_state = self.play_state;
        }
        if let Some(declarations) = &self.declarations {
            let mut merged = into.declarations.as_deref().cloned().unwrap_or_default();
            merged.merge(declarations);
            into.declarations = Some(Rc::new(merged));
        } else if self.duration.is_some()
            || self.delay.is_some()
            || self.easing.is_some()
            || self.iterations.is_some()
            || self.direction.is_some()
            || self.fill.is_some()
            || self.play_state.is_some()
        {
            let legacy = AnimationCollector {
                durations: self.duration.map(|value| vec![value]),
                delays: self.delay.map(|value| vec![value]),
                easings: self.easing.map(|value| vec![value]),
                iterations: self.iterations.map(|value| vec![value]),
                directions: self.direction.map(|value| vec![value]),
                fills: self.fill.map(|value| vec![value]),
                play_states: self.play_state.map(|value| vec![value]),
                seen: true,
                ..Default::default()
            };
            let mut merged = into.declarations.as_deref().cloned().unwrap_or_default();
            merged.merge(&legacy);
            into.declarations = Some(Rc::new(merged));
        }
    }

    pub(crate) fn apply_over_resolved(
        &self,
        into: &mut AnimationPatch,
        vars: &crate::Vars,
        env: &crate::Env,
        font_size: f32,
        diagnostics: &mut Vec<String>,
    ) {
        let Some(declarations) = self
            .declarations
            .as_deref()
            .filter(|d| !d.deferred.is_empty())
        else {
            self.apply_over(into);
            return;
        };
        use lightningcss::properties::{Property, PropertyId};
        let mut merged = into.declarations.as_deref().cloned().unwrap_or_default();
        merged.merge(declarations);
        for (name, raw) in &declarations.deferred {
            if attachment(name) {
                let value = crate::vars::substitute_with(raw, vars, env).unwrap_or_default();
                if !crate::mapper::with_font_basis(font_size, || {
                    merged.take_attachment(name, &value)
                }) {
                    crate::mapper::once(
                        diagnostics,
                        format!("invalid '{name}: {value}' after substitution"),
                    );
                    merged.take_attachment(name, "unset");
                }
                continue;
            }
            let parse = |value: &str| {
                let property = Property::parse_string(
                    PropertyId::from(name.as_str()),
                    value,
                    Default::default(),
                )
                .ok()?;
                (!matches!(property, Property::Unparsed(_))
                    || crate::spring::mentioned(value)
                    || name == "animation-duration")
                    .then_some(property)
                    .map(|property| {
                        use lightningcss::traits::IntoOwned as _;
                        property.into_owned()
                    })
            };
            if let Ok(value) = crate::vars::substitute_with(raw, vars, env) {
                if let Ok(siblings) = crate::siblings::resolve(&value) {
                    let property = match siblings {
                        Some(value) => parse(&value).or_else(|| {
                            crate::siblings::integer_math(&value).and_then(|value| parse(&value))
                        }),
                        None => parse(&value),
                    };
                    if property.is_some_and(|property| merged.take(&property, diagnostics)) {
                        continue;
                    }
                }
                crate::mapper::once(
                    diagnostics,
                    format!("invalid '{name}: {value}' after substitution"),
                );
            }
            match name.as_str() {
                "animation" => {
                    merged = AnimationCollector {
                        named: true,
                        names: None,
                        seen: true,
                        ..Default::default()
                    };
                }
                "animation-name" => merged.names = None,
                "animation-duration" => merged.durations = None,
                "animation-delay" => merged.delays = None,
                "animation-timing-function" => merged.easings = None,
                "animation-iteration-count" => merged.iterations = None,
                "animation-direction" => merged.directions = None,
                "animation-fill-mode" => merged.fills = None,
                "animation-play-state" => merged.play_states = None,
                _ => unreachable!(),
            }
        }
        *into = merged.finish().1.unwrap_or_default();
    }

    pub(crate) fn computed_list(&self) -> Option<Vec<AnimationSpec>> {
        self.declarations
            .as_ref()
            .map(|declarations| declarations.specs())
    }

    pub fn apply(&self, spec: &mut AnimationSpec) {
        if let Some(v) = self.duration {
            spec.duration = v;
        }
        if let Some(v) = self.delay {
            spec.delay = v;
        }
        if let Some(v) = self.easing {
            spec.easing = v;
        }
        if let Some(v) = self.iterations {
            spec.iterations = v;
        }
        if let Some(v) = self.direction {
            spec.direction = v;
        }
        if let Some(v) = self.fill {
            spec.fill = v;
        }
        if let Some(v) = self.play_state {
            spec.play_state = v;
        }
    }
}

pub struct Segment<'a> {
    pub from: Option<&'a Keyframe>,
    pub to: Option<&'a Keyframe>,
    pub t: f32,
    pub easing: Option<Easing>,
}

#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationDeclarations {
    names: Option<Vec<Rc<str>>>,
    durations: Option<Vec<Duration>>,
    delays: Option<Vec<Delay>>,
    easings: Option<Vec<Easing>>,
    iterations: Option<Vec<f32>>,
    directions: Option<Vec<Direction>>,
    fills: Option<Vec<FillMode>>,
    play_states: Option<Vec<PlayState>>,
    timelines: Option<Vec<AnimationTimeline>>,
    range_starts: Option<Vec<Option<RangeEdge>>>,
    range_ends: Option<Vec<Option<RangeEdge>>>,
    pub(crate) deferred: Vec<(String, String)>,
    seen: bool,
    named: bool,
}

pub(crate) type AnimationCollector = AnimationDeclarations;

impl AnimationDeclarations {
    pub(crate) fn take(
        &mut self,
        p: &lightningcss::properties::Property,
        diagnostics: &mut Vec<String>,
    ) -> bool {
        use lightningcss::properties::animation as a;
        use lightningcss::properties::Property as P;

        fn name_of(n: &a::AnimationName) -> Rc<str> {
            match n {
                a::AnimationName::None => "".into(),
                a::AnimationName::Ident(i) => i.0.as_ref().into(),
                a::AnimationName::String(s) => s.as_ref().into(),
            }
        }
        fn count_of(c: &a::AnimationIterationCount) -> f32 {
            match c {
                a::AnimationIterationCount::Infinite => f32::INFINITY,
                a::AnimationIterationCount::Number(n) => n.max(0.0),
            }
        }
        fn dir_of(d: &a::AnimationDirection) -> Direction {
            match d {
                a::AnimationDirection::Normal => Direction::Normal,
                a::AnimationDirection::Reverse => Direction::Reverse,
                a::AnimationDirection::Alternate => Direction::Alternate,
                a::AnimationDirection::AlternateReverse => Direction::AlternateReverse,
            }
        }
        fn fill_of(f: &a::AnimationFillMode) -> FillMode {
            match f {
                a::AnimationFillMode::None => FillMode::None,
                a::AnimationFillMode::Forwards => FillMode::Forwards,
                a::AnimationFillMode::Backwards => FillMode::Backwards,
                a::AnimationFillMode::Both => FillMode::Both,
            }
        }
        fn play_of(s: &a::AnimationPlayState) -> PlayState {
            match s {
                a::AnimationPlayState::Running => PlayState::Running,
                a::AnimationPlayState::Paused => PlayState::Paused,
            }
        }

        let id = p.property_id();
        let name = id.name();
        if matches!(
            name,
            "animation"
                | "animation-name"
                | "animation-duration"
                | "animation-delay"
                | "animation-timing-function"
                | "animation-iteration-count"
                | "animation-direction"
                | "animation-fill-mode"
                | "animation-play-state"
                | "animation-timeline"
                | "animation-range"
                | "animation-range-start"
                | "animation-range-end"
        ) && (!self.deferred.is_empty() && !attachment(name)
            || matches!(p, P::Unparsed(u) if crate::mapper::has_substitution(&u.value)))
        {
            if let Some(value) = crate::mapper::value_text(p) {
                self.deferred.push((name.to_owned(), value));
                self.seen = true;
            }
            return true;
        }

        if attachment(name) {
            self.seen = true;
            let value = crate::mapper::value_text(p).unwrap_or_default();
            let mut parsed = self.clone();
            let (valid, by_element) =
                crate::mapper::noting_font_units(|| parsed.take_attachment(name, &value));
            if !valid {
                crate::mapper::once(
                    diagnostics,
                    format!("invalid '{name}: {value}' — the declaration was dropped"),
                );
            } else if by_element || !self.deferred.is_empty() {
                self.deferred.push((name.to_owned(), value));
            } else {
                *self = parsed;
            }
            return true;
        }

        match p {
            P::Animation(list, _) => {
                self.seen = true;
                self.named = true;
                self.names = Some(list.iter().map(|e| name_of(&e.name)).collect());
                self.durations = Some(
                    list.iter()
                        .map(|e| {
                            crate::transition::duration_of(
                                &e.duration,
                                "animation-duration",
                                diagnostics,
                            )
                        })
                        .collect(),
                );
                self.delays = Some(
                    list.iter()
                        .map(|e| {
                            crate::transition::delay_of(&e.delay, "animation-delay", diagnostics)
                        })
                        .collect(),
                );
                self.easings = Some(
                    list.iter()
                        .map(|e| crate::transition::easing_of(&e.timing_function, diagnostics))
                        .collect(),
                );
                self.iterations = Some(list.iter().map(|e| count_of(&e.iteration_count)).collect());
                self.directions = Some(list.iter().map(|e| dir_of(&e.direction)).collect());
                self.fills = Some(list.iter().map(|e| fill_of(&e.fill_mode)).collect());
                self.play_states = Some(list.iter().map(|e| play_of(&e.play_state)).collect());
                self.timelines = Some(vec![AnimationTimeline::Auto]);
                self.range_starts = Some(vec![None]);
                self.range_ends = Some(vec![None]);
                true
            }
            P::AnimationName(list, _) => {
                self.seen = true;
                self.named = true;
                self.names = Some(list.iter().map(name_of).collect());
                true
            }
            P::AnimationDuration(list, _) => {
                self.seen = true;
                self.durations = Some(
                    list.iter()
                        .map(|t| {
                            crate::transition::duration_of(t, "animation-duration", diagnostics)
                        })
                        .collect(),
                );
                true
            }
            P::AnimationDelay(list, _) => {
                self.seen = true;
                self.delays = Some(
                    list.iter()
                        .map(|t| crate::transition::delay_of(t, "animation-delay", diagnostics))
                        .collect(),
                );
                true
            }
            P::AnimationTimingFunction(list, _) => {
                self.seen = true;
                self.easings = Some(
                    list.iter()
                        .map(|e| crate::transition::easing_of(e, diagnostics))
                        .collect(),
                );
                true
            }
            P::AnimationIterationCount(list, _) => {
                self.seen = true;
                self.iterations = Some(list.iter().map(count_of).collect());
                true
            }
            P::AnimationDirection(list, _) => {
                self.seen = true;
                self.directions = Some(list.iter().map(dir_of).collect());
                true
            }
            P::AnimationFillMode(list, _) => {
                self.seen = true;
                self.fills = Some(list.iter().map(fill_of).collect());
                true
            }
            P::AnimationPlayState(list, _) => {
                self.seen = true;
                self.play_states = Some(list.iter().map(play_of).collect());
                true
            }
            P::Unparsed(u) if u.property_id.name().starts_with("animation") => {
                self.seen = true;
                if self.take_springs(p, diagnostics) || self.take_auto_durations(p, diagnostics) {
                    return true;
                }
                crate::spring::explain(p, diagnostics);
                crate::mapper::once(
                    diagnostics,
                    format!("invalid animation declaration '{}'", u.property_id.name()),
                );
                true
            }
            _ => false,
        }
    }

    /// `animation-timeline` and `animation-range*`; `false` when the value is not one of theirs.
    fn take_attachment(&mut self, name: &str, value: &str) -> bool {
        use crate::timeline::{parse_edges, parse_ranges, parse_timelines};
        match name {
            "animation-timeline" => parse_timelines(value).map(|list| self.timelines = Some(list)),
            "animation-range-start" => {
                parse_edges(value, 0.0).map(|list| self.range_starts = Some(list))
            }
            "animation-range-end" => {
                parse_edges(value, 1.0).map(|list| self.range_ends = Some(list))
            }
            _ => parse_ranges(value).map(|list| {
                self.range_starts = Some(list.iter().map(|range| range[0]).collect());
                self.range_ends = Some(list.iter().map(|range| range[1]).collect());
            }),
        }
        .is_some()
    }

    /// `animation-duration` with an `auto`, which on the document timeline is no time at all.
    fn take_auto_durations(
        &mut self,
        p: &lightningcss::properties::Property,
        diagnostics: &mut Vec<String>,
    ) -> bool {
        use lightningcss::traits::Parse as _;
        if p.property_id().name() != "animation-duration" {
            return false;
        }
        let Some(value) = crate::mapper::value_text(p) else {
            return false;
        };
        let durations: Option<Vec<Duration>> = value
            .split(',')
            .map(|item| {
                let item = item.trim();
                if item.eq_ignore_ascii_case("auto") {
                    return Some(Duration::ZERO);
                }
                let time = lightningcss::values::time::Time::parse_string(item).ok()?;
                Some(crate::transition::duration_of(
                    &time,
                    "animation-duration",
                    diagnostics,
                ))
            })
            .collect();
        durations.map(|list| self.durations = Some(list)).is_some()
    }

    /// `animation` and `animation-timing-function` with a `spring()`, which lightningcss refuses.
    fn take_springs(
        &mut self,
        p: &lightningcss::properties::Property,
        diagnostics: &mut Vec<String>,
    ) -> bool {
        use lightningcss::properties::Property;
        let id = p.property_id();
        let Some(value) = crate::mapper::value_text(p) else {
            return false;
        };
        if !crate::spring::mentioned(&value) {
            return false;
        }
        match id.name() {
            "animation-timing-function" => {
                let Some(easings) = crate::transition::parse_easings(p, diagnostics) else {
                    return false;
                };
                self.easings = Some(easings);
                true
            }
            "animation" => {
                let Some((value, springs)) = crate::spring::take_from_list(&value) else {
                    return false;
                };
                let Ok(property @ Property::Animation(..)) =
                    Property::parse_string(id, &value, Default::default())
                else {
                    return false;
                };
                if !self.take(&property, diagnostics) {
                    return false;
                }
                for (easing, spring) in self.easings.iter_mut().flatten().zip(springs) {
                    if let Some(spring) = spring {
                        *easing = Easing::Spring(spring);
                    }
                }
                true
            }
            _ => false,
        }
    }

    pub(crate) fn merge(&mut self, later: &Self) {
        macro_rules! field {
            ($field:ident) => {
                if later.$field.is_some() {
                    self.$field = later.$field.clone();
                }
            };
        }
        field!(names);
        field!(durations);
        field!(delays);
        field!(easings);
        field!(iterations);
        field!(directions);
        field!(fills);
        field!(play_states);
        field!(timelines);
        field!(range_starts);
        field!(range_ends);
        self.seen |= later.seen;
        self.named |= later.named;
    }

    pub(crate) fn from_specs(specs: &[AnimationSpec]) -> Self {
        Self {
            names: Some(specs.iter().map(|spec| spec.name.clone()).collect()),
            durations: Some(specs.iter().map(|spec| spec.duration).collect()),
            delays: Some(specs.iter().map(|spec| spec.delay).collect()),
            easings: Some(specs.iter().map(|spec| spec.easing).collect()),
            iterations: Some(specs.iter().map(|spec| spec.iterations).collect()),
            directions: Some(specs.iter().map(|spec| spec.direction).collect()),
            fills: Some(specs.iter().map(|spec| spec.fill).collect()),
            play_states: Some(specs.iter().map(|spec| spec.play_state).collect()),
            timelines: Some(specs.iter().map(|spec| spec.timeline.clone()).collect()),
            range_starts: Some(specs.iter().map(|spec| spec.range[0]).collect()),
            range_ends: Some(specs.iter().map(|spec| spec.range[1]).collect()),
            deferred: Vec::new(),
            seen: true,
            named: true,
        }
    }

    pub(crate) fn finish(self) -> (Option<Vec<AnimationSpec>>, Option<AnimationPatch>) {
        if !self.seen {
            return (None, None);
        }
        let list = self.named.then(|| self.specs());
        let patch = AnimationPatch {
            duration: self
                .durations
                .as_ref()
                .and_then(|list| list.first().copied()),
            delay: self.delays.as_ref().and_then(|list| list.first().copied()),
            easing: self.easings.as_ref().and_then(|list| list.first().copied()),
            iterations: self
                .iterations
                .as_ref()
                .and_then(|list| list.first().copied()),
            direction: self
                .directions
                .as_ref()
                .and_then(|list| list.first().copied()),
            fill: self.fills.as_ref().and_then(|list| list.first().copied()),
            play_state: self
                .play_states
                .as_ref()
                .and_then(|list| list.first().copied()),
            declarations: Some(Rc::new(self)),
        };
        (list, Some(patch))
    }

    fn specs(&self) -> Vec<AnimationSpec> {
        let names = self.names.as_deref().unwrap_or_default();
        let mut out = Vec::with_capacity(names.len());
        for (i, name) in names.iter().enumerate() {
            out.push(AnimationSpec {
                name: name.clone(),
                duration: cycle(&self.durations, i, Duration::ZERO),
                delay: cycle(&self.delays, i, Delay::ZERO),
                iterations: cycle(&self.iterations, i, 1.0),
                direction: cycle(&self.directions, i, Direction::Normal),
                fill: cycle(&self.fills, i, FillMode::None),
                easing: cycle(&self.easings, i, Easing::Ease),
                play_state: cycle(&self.play_states, i, PlayState::Running),
                timeline: cycle(&self.timelines, i, AnimationTimeline::Auto),
                range: [
                    cycle(&self.range_starts, i, None),
                    cycle(&self.range_ends, i, None),
                ],
            });
        }
        out
    }
}

/// The longhands that tie an animation to a timeline, read by [`crate::timeline`].
fn attachment(name: &str) -> bool {
    matches!(
        name,
        "animation-timeline" | "animation-range" | "animation-range-start" | "animation-range-end"
    )
}

fn cycle<T: Clone>(list: &Option<Vec<T>>, i: usize, default: T) -> T {
    match list {
        Some(l) if !l.is_empty() => l[i % l.len()].clone(),
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(iterations: f32, direction: Direction) -> AnimationSpec {
        AnimationSpec {
            name: "spin".into(),
            duration: Duration::from_millis(1000),
            delay: Delay::ZERO,
            iterations,
            direction,
            fill: FillMode::None,
            easing: Easing::Linear,
            play_state: PlayState::Running,
            timeline: AnimationTimeline::Auto,
            range: [None; 2],
        }
    }

    #[test]
    fn direction_reverses_the_right_iterations() {
        let alt = spec(4.0, Direction::Alternate);
        assert_eq!(
            alt.phase(Duration::from_millis(250)),
            Phase::Running {
                iteration: 0.0,
                progress: 0.25
            }
        );
        assert_eq!(
            alt.phase(Duration::from_millis(1250)),
            Phase::Running {
                iteration: 1.0,
                progress: 0.75
            }
        );
        assert_eq!(
            alt.phase(Duration::from_millis(2250)),
            Phase::Running {
                iteration: 2.0,
                progress: 0.25
            }
        );

        let rev = spec(2.0, Direction::Reverse);
        assert_eq!(
            rev.phase(Duration::from_millis(250)),
            Phase::Running {
                iteration: 0.0,
                progress: 0.75
            }
        );

        let altrev = spec(2.0, Direction::AlternateReverse);
        assert_eq!(
            altrev.phase(Duration::from_millis(250)),
            Phase::Running {
                iteration: 0.0,
                progress: 0.75
            }
        );
        assert_eq!(
            altrev.phase(Duration::from_millis(1250)),
            Phase::Running {
                iteration: 1.0,
                progress: 0.25
            }
        );
    }

    #[test]
    fn the_end_value_is_the_end_of_the_last_iteration() {
        let alt = spec(2.0, Direction::Alternate);
        assert_eq!(
            alt.phase(Duration::from_millis(5000)),
            Phase::Finished { progress: 0.0 }
        );
        let alt3 = spec(3.0, Direction::Alternate);
        assert_eq!(
            alt3.phase(Duration::from_millis(5000)),
            Phase::Finished { progress: 1.0 }
        );
        let half = spec(1.5, Direction::Normal);
        assert_eq!(
            half.phase(Duration::from_millis(5000)),
            Phase::Finished { progress: 0.5 }
        );
    }

    #[test]
    fn an_instant_animation_rests_where_a_timed_one_does() {
        let mut one = spec(1.0, Direction::Alternate);
        one.duration = Duration::ZERO;
        assert_eq!(one.phase(Duration::ZERO), Phase::Finished { progress: 1.0 });
        let mut two = spec(2.0, Direction::Alternate);
        two.duration = Duration::ZERO;
        assert_eq!(two.phase(Duration::ZERO), Phase::Finished { progress: 0.0 });
    }

    #[test]
    fn a_count_of_zero_rests_at_the_start() {
        let none = spec(0.0, Direction::Normal);
        assert_eq!(
            none.phase(Duration::from_millis(10)),
            Phase::Finished { progress: 0.0 }
        );
        let reversed = spec(0.0, Direction::Reverse);
        assert_eq!(
            reversed.phase(Duration::from_millis(10)),
            Phase::Finished { progress: 1.0 }
        );
    }

    #[test]
    fn a_total_past_what_a_duration_holds_is_endless() {
        let mut long = spec(1.0e30, Direction::Normal);
        long.duration = Duration::from_secs(1_000_000_000);
        assert_eq!(long.total(), None);
    }

    #[test]
    fn infinite_never_finishes() {
        let forever = spec(f32::INFINITY, Direction::Normal);
        assert_eq!(forever.total(), None);
        assert!(matches!(
            forever.phase(Duration::from_secs(10_000)),
            Phase::Running { .. }
        ));
    }

    #[test]
    fn the_delay_holds_the_animation_off() {
        let mut s = spec(1.0, Direction::Normal);
        s.delay = Duration::from_millis(500).into();
        assert_eq!(s.phase(Duration::from_millis(200)), Phase::Delayed);
        assert_eq!(
            s.phase(Duration::from_millis(750)),
            Phase::Running {
                iteration: 0.0,
                progress: 0.25
            }
        );
        assert_eq!(s.total(), Some(Duration::from_millis(1500)));
    }

    #[test]
    fn a_negative_delay_starts_part_way_through() {
        let mut s = spec(1.0, Direction::Normal);
        s.delay = Delay::from_secs_f64(-0.5);
        assert_eq!(
            s.phase(Duration::ZERO),
            Phase::Running {
                iteration: 0.0,
                progress: 0.5
            }
        );
        assert_eq!(s.total(), Some(Duration::from_millis(500)));
    }

    #[test]
    fn a_property_only_stops_at_the_keyframes_that_declare_it() {
        let mut mid = StyleRefinement::default();
        mid.size.width = Some(gpui::px(10.0).into());
        let mut zero = StyleRefinement::default();
        zero.opacity = Some(0.0);
        let mut one = StyleRefinement::default();
        one.opacity = Some(1.0);

        let frames = Keyframes {
            steps: vec![
                Keyframe {
                    outline: Default::default(),
                    filter_url: false,
                    offset: 0.0,
                    order: 0,
                    range: None,
                    easing: None,
                    style: Rc::new(zero),
                    dynamic: None,
                    custom: None,
                },
                Keyframe {
                    outline: Default::default(),
                    filter_url: false,
                    offset: 0.5,
                    order: 1,
                    range: None,
                    easing: None,
                    style: Rc::new(mid),
                    dynamic: None,
                    custom: None,
                },
                Keyframe {
                    outline: Default::default(),
                    filter_url: false,
                    offset: 1.0,
                    order: 2,
                    range: None,
                    easing: None,
                    style: Rc::new(one),
                    dynamic: None,
                    custom: None,
                },
            ],
            dynamic: false,
        };
        let declares_opacity: &dyn Fn(&StyleRefinement) -> bool = &|r| r.opacity.is_some();
        let seg = frames.segment(declares_opacity, 0.5).unwrap();
        assert_eq!(seg.from.unwrap().offset, 0.0);
        assert_eq!(seg.to.unwrap().offset, 1.0);
        assert_eq!(seg.t, 0.5);

        let declares_width: &dyn Fn(&StyleRefinement) -> bool = &|r| r.size.width.is_some();
        let seg = frames.segment(declares_width, 0.75).unwrap();
        assert_eq!(seg.from.unwrap().offset, 0.5);
        assert!(seg.to.is_none());

        let declares_height: &dyn Fn(&StyleRefinement) -> bool = &|r| r.size.height.is_some();
        assert!(frames.segment(declares_height, 0.5).is_none());
    }
}
