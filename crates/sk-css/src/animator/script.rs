//! Script animations (`Element.animate()`, Web Animations 1). The JS side owns the `Animation`
//! object and its state machine; this side is told only what painting a frame needs: the effect
//! (keyframes and timing) and the clock (start or held time, playback rate).

use std::rc::Rc;
use std::time::Instant;

use gpui::{Hsla, StyleRefinement};

use super::script_scroll::ScriptScroll;
use super::{
    initial, install, keyframe_pair, lerp, size_pair, slot_of, Animatable, Animator, Slot,
};
use crate::keyframes::{Direction, FillMode, Keyframe, Keyframes};
use crate::timeline::RangeOffset;
use crate::transition::{Easing, TransitionProperty};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScriptTiming {
    pub delay: f64,
    pub end_delay: f64,
    pub duration: f64,
    /// `duration` stands for `auto`.
    pub auto_duration: bool,
    pub iterations: f64,
    pub iteration_start: f64,
    pub direction: Direction,
    pub fill: FillMode,
    pub easing: Easing,
}

impl Default for ScriptTiming {
    fn default() -> Self {
        ScriptTiming {
            delay: 0.0,
            end_delay: 0.0,
            duration: 0.0,
            auto_duration: false,
            iterations: 1.0,
            iteration_start: 0.0,
            direction: Direction::Normal,
            fill: FillMode::None,
            easing: Easing::Linear,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Before,
    Active,
    After,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScriptSample {
    pub progress: Option<f64>,
    pub current_iteration: Option<f64>,
}

impl ScriptTiming {
    /// One iteration in milliseconds: `duration`, or the time a spring takes to settle.
    pub fn iteration_duration(&self) -> f64 {
        match self.easing {
            Easing::Spring(spring) => spring.run_secs(self.duration / 1000.0) * 1000.0,
            _ => self.duration,
        }
    }

    pub fn active_duration(&self) -> f64 {
        let iteration = self.iteration_duration();
        if iteration == 0.0 || self.iterations == 0.0 {
            0.0
        } else {
            iteration * self.iterations
        }
    }

    pub fn end_time(&self) -> f64 {
        (self.delay + self.active_duration() + self.end_delay).max(0.0)
    }

    pub fn progress(&self, local: f64, backwards: bool) -> Option<f64> {
        self.sample(Some(local), backwards).progress
    }

    pub fn sample(&self, local: Option<f64>, backwards: bool) -> ScriptSample {
        self.sample_at(local, backwards, false)
    }

    pub(super) fn sample_at(
        &self,
        local: Option<f64>,
        backwards: bool,
        at_boundary: bool,
    ) -> ScriptSample {
        let Some(local) = local else {
            return ScriptSample::default();
        };
        let active = self.active_duration();
        let end = self.end_time();
        let before_active = self.delay.min(end).max(0.0);
        let active_after = (self.delay + active).min(end).max(0.0);
        let phase = if local < before_active
            || (backwards && local == before_active && !at_boundary)
        {
            Phase::Before
        } else if local > active_after || (!backwards && local == active_after && !at_boundary) {
            Phase::After
        } else {
            Phase::Active
        };
        let active_time = match phase {
            Phase::Before => matches!(self.fill, FillMode::Backwards | FillMode::Both)
                .then(|| (local - self.delay).max(0.0)),
            Phase::Active => Some(local - self.delay),
            Phase::After => matches!(self.fill, FillMode::Forwards | FillMode::Both)
                .then(|| (local - self.delay).min(active).max(0.0)),
        };
        let Some(active_time) = active_time else {
            return ScriptSample::default();
        };
        let iteration_duration = self.iteration_duration();
        let overall = if iteration_duration == 0.0 {
            if phase == Phase::Before {
                self.iteration_start
            } else {
                self.iteration_start + self.iterations
            }
        } else {
            active_time / iteration_duration + self.iteration_start
        };
        let mut simple = if overall.is_finite() {
            overall % 1.0
        } else {
            self.iteration_start % 1.0
        };
        // The end of an iteration is 1, not the 0 of the next one — but only where the active
        // interval actually ends.
        if simple == 0.0
            && phase != Phase::Before
            && active_time == active
            && self.iterations != 0.0
        {
            simple = 1.0;
        }
        let iteration = if phase == Phase::After && self.iterations.is_infinite() {
            f64::INFINITY
        } else if simple == 1.0 {
            overall.floor() - 1.0
        } else {
            overall.floor()
        };
        let forwards = match self.direction {
            Direction::Normal => true,
            Direction::Reverse => false,
            Direction::Alternate | Direction::AlternateReverse => {
                let d = if self.direction == Direction::AlternateReverse {
                    iteration + 1.0
                } else {
                    iteration
                };
                !d.is_finite() || d % 2.0 == 0.0
            }
        };
        let directed = if forwards { simple } else { 1.0 - simple };
        ScriptSample {
            progress: Some(self.easing.eval_f64(directed)),
            current_iteration: Some(iteration),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScriptClock {
    pub start: Option<f64>,
    pub hold: Option<f64>,
    pub rate: f64,
}

impl Default for ScriptClock {
    fn default() -> Self {
        ScriptClock {
            start: None,
            hold: None,
            rate: 1.0,
        }
    }
}

impl ScriptClock {
    pub fn current(&self, timeline: Option<f64>) -> Option<f64> {
        self.hold
            .or_else(|| Some((timeline? - self.start?) * self.rate))
    }
}

pub(super) struct ScriptAnim {
    pub(super) id: u32,
    pub(super) declared: Rc<Keyframes>,
    /// `declared` with the keyframes attached to a range in their place, as far as it is known.
    pub(super) frames: Rc<Keyframes>,
    pub(super) timing: ScriptTiming,
    pub(super) clock: ScriptClock,
    pub(super) scroll: Option<Box<ScriptScroll>>,
}

impl ScriptAnim {
    pub(super) fn running(&self, timeline: Option<f64>) -> bool {
        if self.scroll.is_some() || self.clock.hold.is_some() || self.clock.rate == 0.0 {
            return false;
        }
        let Some(current) = self.clock.current(timeline) else {
            return false;
        };
        if self.clock.rate > 0.0 {
            current < self.timing.end_time()
        } else {
            current > 0.0
        }
    }

    fn progress(&self, timeline: Option<f64>) -> Option<f64> {
        if let Some(scroll) = &self.scroll {
            return scroll.progress();
        }
        let current = self.clock.current(timeline)?;
        self.timing.progress(current, self.clock.rate < 0.0)
    }
}

impl Animator {
    pub fn set_timeline_origin(&mut self, origin: Instant) {
        self.timeline_origin = Some(origin);
    }

    pub(super) fn timeline_ms(&self, now: Instant) -> Option<f64> {
        self.timeline_origin
            .map(|origin| now.saturating_duration_since(origin).as_secs_f64() * 1000.0)
    }

    pub fn script_set(&mut self, id: u32, node: u32, frames: Rc<Keyframes>, timing: ScriptTiming) {
        let mut clock = ScriptClock::default();
        let mut scroll = None;
        if let Some(old) = self.script_nodes.get(&id).copied() {
            if let Some(list) = self.scripts.get_mut(&old) {
                if let Some(a) = list.iter_mut().find(|a| a.id == id) {
                    if old == node {
                        a.frames = frames.clone();
                        a.declared = frames;
                        a.timing = timing;
                        if let Some(scroll) = &mut a.scroll {
                            scroll.placed = None;
                        }
                        a.follow();
                        self.note_scroll_runs(node);
                        return;
                    }
                    clock = a.clock;
                    scroll = a.scroll.take();
                    if let Some(scroll) = &mut scroll {
                        scroll.placed = None;
                    }
                }
                list.retain(|a| a.id != id);
                if list.is_empty() {
                    self.scripts.remove(&old);
                }
            }
        }
        if let Some(old) = self.script_nodes.insert(id, node) {
            self.note_scroll_runs(old);
        }
        let list = self.scripts.entry(node).or_default();
        // Ids grow with creation order, so a target change keeps the animation at its composite
        // position.
        let at = list.iter().position(|a| a.id > id).unwrap_or(list.len());
        let mut animation = ScriptAnim {
            id,
            declared: frames.clone(),
            frames,
            timing,
            clock,
            scroll,
        };
        animation.follow();
        list.insert(at, animation);
        self.note_scroll_runs(node);
    }

    pub fn has_script_animations(&self, node: u32) -> bool {
        self.scripts.contains_key(&node)
    }

    pub fn script_node(&self, id: u32) -> Option<u32> {
        self.script_nodes.get(&id).copied()
    }

    pub fn script_clock(&mut self, id: u32, clock: ScriptClock) -> Option<u32> {
        let node = *self.script_nodes.get(&id)?;
        let a = self
            .scripts
            .get_mut(&node)?
            .iter_mut()
            .find(|a| a.id == id)?;
        a.clock = clock;
        a.follow();
        Some(node)
    }

    pub fn script_drop(&mut self, id: u32) -> Option<u32> {
        let node = self.script_nodes.remove(&id)?;
        if let Some(list) = self.scripts.get_mut(&node) {
            list.retain(|a| a.id != id);
            if list.is_empty() {
                self.scripts.remove(&node);
            }
        }
        self.note_scroll_runs(node);
        Some(node)
    }

    pub fn script_values(
        &self,
        id: u32,
        base: &StyleRefinement,
        now: Instant,
    ) -> Option<Vec<(String, String)>> {
        self.script_values_with_color(id, base, now, || {
            base.text.color.unwrap_or_else(gpui::black)
        })
    }

    pub fn script_values_with_color(
        &self,
        id: u32,
        base: &StyleRefinement,
        now: Instant,
        current: impl Fn() -> Hsla,
    ) -> Option<Vec<(String, String)>> {
        let node = *self.script_nodes.get(&id)?;
        let a = self.scripts.get(&node)?.iter().find(|a| a.id == id)?;
        let mut out = Vec::new();
        let Some(progress) = a.progress(self.timeline_ms(now)) else {
            return Some(out);
        };
        let mut r = StyleRefinement::default();
        apply_script_keyframes(
            &mut r,
            base,
            &a.frames,
            progress,
            self.keywords.contains(&node),
        );
        let current = || r.text.color.unwrap_or_else(&current);
        for property in TransitionProperty::keyframed() {
            if let Slot::Value(v) = slot_of(&r, &property) {
                let css = match (&property, v) {
                    (TransitionProperty::Translate, Animatable::Transform(spec)) => {
                        Some(crate::translate_css(spec))
                    }
                    (TransitionProperty::Scale, Animatable::Transform(spec)) => {
                        Some(crate::scale_css(spec.scale))
                    }
                    (TransitionProperty::Rotate, Animatable::Transform(spec)) => {
                        Some(crate::rotate_css(spec))
                    }
                    (_, v) => css_value(v, current),
                };
                if let Some(css) = css {
                    out.push((property.name().to_string(), css));
                }
            }
        }
        Some(out)
    }

    pub(super) fn script_overlay(
        &self,
        node: u32,
        base: &StyleRefinement,
        now: Instant,
        out: &mut Option<StyleRefinement>,
    ) {
        let Some(list) = self.scripts.get(&node) else {
            return;
        };
        let timeline = self.timeline_ms(now);
        for a in list {
            let Some(progress) = a.progress(timeline) else {
                continue;
            };
            let r = out.get_or_insert_with(StyleRefinement::default);
            apply_script_keyframes(r, base, &a.frames, progress, self.keywords.contains(&node));
        }
    }
}

fn apply_script_keyframes(
    out: &mut StyleRefinement,
    base: &StyleRefinement,
    frames: &Keyframes,
    progress: f64,
    keywords: bool,
) {
    let p = progress as f32;
    for property in TransitionProperty::keyframed() {
        let mut list: Vec<(f32, Option<&Keyframe>)> = Vec::new();
        for k in frames
            .steps
            .iter()
            .filter(|k| k.range.is_none() && super::declares_keyframe(k, &property))
        {
            list.push((k.offset, Some(k)));
        }
        let (Some(&(first, _)), Some(&(last, _))) = (list.first(), list.last()) else {
            continue;
        };
        if first > 0.0 {
            list.insert(0, (0.0, None));
        }
        if last < 1.0 {
            list.push((1.0, None));
        }
        let end = last.max(1.0);
        let implicit = || match slot_of(base, &property) {
            Slot::Missing => initial(&property).map_or(Slot::Missing, Slot::Value),
            slot => slot,
        };
        let value = |k: Option<&Keyframe>| {
            k.map_or_else(implicit, |k| super::keyframe_slot(k, &property, base))
        };
        let zeros = list.iter().filter(|(o, _)| *o == 0.0).count();
        let ones = list.iter().filter(|(o, _)| *o == 1.0).count();
        let lone = if p < 0.0 && zeros > 1 {
            Some(list[0].1)
        } else if p >= 1.0 && ones > 1 {
            Some(list[list.len() - 1].1)
        } else {
            None
        };
        if let Some(k) = lone {
            if let Slot::Value(v) = value(k) {
                install(out, base, &property, v);
            }
            continue;
        }
        let start = list
            .iter()
            .rposition(|(o, _)| *o <= p && *o < end)
            .unwrap_or(0);
        let ((o0, k0), (o1, k1)) = (list[start], list[start + 1]);
        let distance = if o1 > o0 { (p - o0) / (o1 - o0) } else { 0.0 };
        let eased = k0
            .and_then(|k| k.easing)
            .unwrap_or(Easing::Linear)
            .eval(distance);
        let (from, to) = (value(k0), value(k1));
        let (from, to) = size_pair(&from, &to, &property, keywords).unwrap_or((from, to));
        if let Some((a, b)) = keyframe_pair(from, to, eased, out, base, &property) {
            install(out, base, &property, lerp(a, b, eased));
        }
    }
}

fn css_value(v: Animatable, current: impl FnOnce() -> Hsla) -> Option<String> {
    Some(match v {
        Animatable::Number(n) => format!("{n}"),
        Animatable::Color(c) => css_color(c),
        Animatable::BorderColors(colors) => colors.map(css_color).join(" "),
        Animatable::Pixels(p) => format!("{}px", p.as_f32()),
        Animatable::Rems(r) => format!("{}rem", r.0),
        Animatable::Transform(t) => crate::transform_css(t),
        Animatable::Filters(filters) => crate::filter_css(&filters.functions, current()),
        Animatable::Overflow(o) => match o {
            gpui::Overflow::Visible => "visible",
            gpui::Overflow::Clip => "clip",
            gpui::Overflow::Hidden => "hidden",
            gpui::Overflow::Scroll => "scroll",
        }
        .to_string(),
        Animatable::ObjectPosition(p) => {
            let axis = |fraction: f32, offset: gpui::Pixels| {
                format!("calc({}% + {}px)", fraction * 100.0, offset.as_f32())
            };
            format!(
                "{} {}",
                axis(p.x_fraction, p.x_offset),
                axis(p.y_fraction, p.y_offset)
            )
        }
        Animatable::CornerShape(s) => crate::corner_shape::to_css(s),
        Animatable::TextShadows(shadows) => crate::text_shadow_css(shadows.list(), shadows.current),
        Animatable::BoxShadows(shadows) => crate::box_shadow_css(&shadows.list(), current()),
        Animatable::Size(form) => form.length().to_string(),
        Animatable::Display(..)
        | Animatable::ContentHidden(_)
        | Animatable::Cursor(_)
        | Animatable::FlexDirection(_)
        | Animatable::FlexWrap(_)
        | Animatable::Effect(_)
        // The other images of the list are not in the value.
        | Animatable::Meshes(_)
        | Animatable::EffectFade(..) => return None,
    })
}

fn css_color(c: Hsla) -> String {
    let c = gpui::Rgba::from(c);
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (ch(c.r), ch(c.g), ch(c.b));
    if c.a >= 1.0 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!(
            "rgba({r}, {g}, {b}, {})",
            (c.a.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
        )
    }
}

pub struct ScriptFrame {
    pub offset: f32,
    /// Attached to a named range, which then sets the offset.
    pub range: Option<RangeOffset>,
    pub easing: Option<Easing>,
    pub decls: Vec<(String, String)>,
}

#[derive(Default, Debug)]
pub struct ScriptKeyframeNotes {
    pub ignored: Vec<String>,
    pub diagnostics: Vec<String>,
}

pub fn script_keyframes(
    frames: &[ScriptFrame],
    vars: &crate::Vars,
    env: &crate::Env,
) -> (Rc<Keyframes>, ScriptKeyframeNotes) {
    let mut notes = ScriptKeyframeNotes::default();
    let mut steps = Vec::with_capacity(frames.len());
    for frame in frames {
        let mut body = String::new();
        for (name, value) in &frame.decls {
            if !crate::transition::animates(name) {
                if !notes.ignored.contains(name) {
                    notes.ignored.push(name.clone());
                }
                continue;
            }
            body.push_str(name);
            body.push_str(": ");
            body.push_str(value);
            body.push_str("; ");
        }
        let parsed = crate::mapper::parse_inline_style(&body, &mut notes.diagnostics);
        let mut style = parsed.refinement.map(|r| (*r).clone()).unwrap_or_default();
        let mut extras = parsed.extras;
        for (name, raw) in &parsed.dynamic {
            crate::mapper::apply_dynamic(
                name,
                raw,
                vars,
                env,
                &mut style,
                &mut extras,
                &mut notes.diagnostics,
            );
        }
        steps.push(Keyframe {
            outline: extras.outline,
            filter_url: extras.filter_url().is_some(),
            offset: frame.offset,
            order: steps.len(),
            range: frame.range,
            easing: frame.easing,
            style: Rc::new(style),
            dynamic: None,
            custom: None,
        });
    }
    steps.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    (
        Rc::new(Keyframes {
            steps,
            dynamic: false,
        }),
        notes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transition::StepPosition;
    use std::time::Duration;

    fn timing(duration: f64) -> ScriptTiming {
        ScriptTiming {
            duration,
            ..ScriptTiming::default()
        }
    }

    fn frames(list: &[(f32, &str)]) -> Rc<Keyframes> {
        let frames: Vec<ScriptFrame> = list
            .iter()
            .map(|(offset, body)| ScriptFrame {
                offset: *offset,
                range: None,
                easing: None,
                decls: body
                    .split(';')
                    .filter_map(|d| d.split_once(':'))
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                    .collect(),
            })
            .collect();
        script_keyframes(&frames, &crate::Vars::default(), &crate::Env::default()).0
    }

    fn animator() -> (Animator, Instant) {
        let mut a = Animator::new();
        let t0 = Instant::now();
        a.set_timeline_origin(t0);
        (a, t0)
    }

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    fn playing(start: f64) -> ScriptClock {
        ScriptClock {
            start: Some(start),
            hold: None,
            rate: 1.0,
        }
    }

    fn opacity(a: &Animator, node: u32, now: Instant) -> Option<f32> {
        a.overlay(node, &StyleRefinement::default(), now)
            .and_then(|r| r.opacity)
    }

    fn translate_y(a: &Animator, node: u32, now: Instant) -> f32 {
        let r = a
            .overlay(node, &StyleRefinement::default(), now)
            .expect("in effect");
        match r.vn_transform.expect("a transform").translate.1 {
            gpui::TransformLength::Pixels(p) => p,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn script_metadata_and_paint_share_boundaries_and_double_precision() {
        let t = timing(1_000_000_000.0);
        assert_eq!(t.sample(None, false), ScriptSample::default());
        assert_eq!(t.sample(Some(-1.0), false), ScriptSample::default());
        let local = 123_456_789.123;
        let sample = t.sample(Some(local), false);
        assert_eq!(sample.progress, Some(local / t.duration));
        assert_eq!(sample.current_iteration, Some(0.0));
        assert_eq!(sample.progress, t.progress(local, false));
        let t = ScriptTiming {
            duration: 1000.0,
            iterations: 3.0,
            direction: Direction::Alternate,
            fill: FillMode::Both,
            ..t
        };
        assert_eq!(
            t.sample(Some(3000.0), false),
            ScriptSample {
                progress: Some(1.0),
                current_iteration: Some(2.0)
            }
        );
        let infinite = ScriptTiming {
            duration: f64::INFINITY,
            ..t
        };
        assert_eq!(
            infinite.sample(Some(f64::INFINITY), false).progress,
            Some(1.0)
        );
    }

    #[test]
    fn the_timing_model_follows_the_spec() {
        let t = timing(1000.0);
        assert_eq!(t.progress(-1.0, false), None, "before, no fill");
        assert_eq!(t.progress(0.0, false), Some(0.0));
        assert_eq!(t.progress(250.0, false), Some(0.25));
        assert_eq!(t.progress(1000.0, false), None);
        assert_eq!(t.progress(1000.0, true), Some(1.0));

        let filled = ScriptTiming {
            fill: FillMode::Both,
            delay: 100.0,
            ..t
        };
        assert_eq!(
            filled.progress(0.0, false),
            Some(0.0),
            "backwards fill holds the start"
        );
        assert_eq!(
            filled.progress(5000.0, false),
            Some(1.0),
            "forwards fill holds the end"
        );

        let alt = ScriptTiming {
            iterations: 3.0,
            direction: Direction::Alternate,
            fill: FillMode::Forwards,
            ..t
        };
        assert_eq!(alt.progress(250.0, false), Some(0.25));
        assert_eq!(alt.progress(1250.0, false), Some(0.75));
        assert_eq!(alt.progress(2250.0, false), Some(0.25));
        assert_eq!(alt.progress(9000.0, false), Some(1.0));
        let two = ScriptTiming {
            iterations: 2.0,
            ..alt
        };
        assert_eq!(two.progress(9000.0, false), Some(0.0));

        let shifted = ScriptTiming {
            iteration_start: 0.5,
            ..t
        };
        assert_eq!(shifted.progress(250.0, false), Some(0.75));

        let instant = ScriptTiming {
            duration: 0.0,
            fill: FillMode::Forwards,
            ..t
        };
        assert_eq!(instant.progress(10.0, false), Some(1.0));

        let stepped = ScriptTiming {
            easing: Easing::Steps(4, StepPosition::JumpEnd),
            ..t
        };
        assert_eq!(stepped.progress(600.0, false), Some(0.5));
        assert_eq!(t.end_time(), 1000.0);
        assert_eq!(
            ScriptTiming {
                end_delay: 500.0,
                delay: 200.0,
                ..t
            }
            .end_time(),
            1700.0
        );
        assert_eq!(
            ScriptTiming {
                end_delay: -5000.0,
                ..t
            }
            .end_time(),
            0.0
        );
    }

    #[test]
    fn outline_color_keyframes_keep_the_base_width_and_resolve_current_color() {
        let (mut animator, start) = animator();
        animator.script_set(
            1,
            7,
            frames(&[
                (0., "outline-color:currentColor"),
                (1., "outline-color:blue"),
            ]),
            timing(1000.),
        );
        animator.script_clock(1, playing(0.));
        let mut base = StyleRefinement::default();
        base.text.color = Some(gpui::red());
        base.vn_outline = Some(gpui::Outline {
            width: gpui::px(4.),
            offset: gpui::px(-1.),
            color: gpui::black(),
            style: gpui::BorderStyle::Dashed,
        });
        let ring = animator
            .overlay(7, &base, at(start, 500))
            .unwrap()
            .vn_outline
            .unwrap();
        assert_eq!(ring.width, gpui::px(4.));
        assert_eq!(ring.offset, gpui::px(-1.));
        assert_eq!(
            ring.color,
            super::super::lerp_color(gpui::red(), gpui::blue(), 0.5)
        );
    }

    #[test]
    fn a_referenced_filter_does_not_interpolate_in_keyframes() {
        let (mut animator, start) = animator();
        animator.script_set(
            1,
            7,
            frames(&[(0., "filter:url(#m)"), (1., "filter:grayscale(1)")]),
            timing(1000.),
        );
        animator.script_clock(1, playing(0.));
        let style = animator.overlay(7, &StyleRefinement::default(), at(start, 250));
        assert_eq!(
            style.unwrap().vn_filter,
            Some(vec![gpui::VnFilterFunction::Grayscale(1.)])
        );
    }

    #[test]
    fn implicit_shadow_colours_use_the_target_in_keyframes() {
        let (mut animator, start) = animator();
        animator.script_set(
            1,
            7,
            frames(&[
                (0., "box-shadow:0 0 2px"),
                (1., "box-shadow:0 0 6px currentColor"),
            ]),
            timing(1000.),
        );
        animator.script_clock(1, playing(0.));
        let mut base = StyleRefinement::default();
        base.text.color = Some(gpui::red());
        let shadow = animator
            .overlay(7, &base, at(start, 500))
            .unwrap()
            .box_shadow
            .unwrap();
        assert_eq!(shadow[0].resolved_color(gpui::red), gpui::red());
        assert_eq!(shadow[0].resolved_color(gpui::blue), gpui::blue());
        let values = animator.script_values(1, &base, at(start, 500)).unwrap();
        assert!(
            values
                .iter()
                .any(|(name, value)| name == "box-shadow" && value.starts_with("rgb(255, 0, 0)")),
            "{values:?}"
        );
    }

    #[test]
    fn a_filter_shadow_without_a_colour_is_written_in_the_current_one() {
        let (mut animator, start) = animator();
        animator.script_set(
            1,
            7,
            frames(&[
                (0., "filter:drop-shadow(0 0 2px)"),
                (1., "filter:drop-shadow(0 0 6px)"),
            ]),
            timing(1000.),
        );
        animator.script_clock(1, playing(0.));
        let mut base = StyleRefinement::default();
        base.text.color = Some(gpui::red());
        let values = animator.script_values(1, &base, at(start, 500)).unwrap();
        assert!(
            values.iter().any(|(name, value)| name == "filter"
                && value == "drop-shadow(rgb(255, 0, 0) 0px 0px 4px)"),
            "{values:?}"
        );
    }

    #[test]
    fn script_keyframes_mix_stops_and_switch_the_list_whose_count_changes() {
        crate::mapper::effect::tests::with_user_effects();
        let (mut animator, start) = animator();
        animator.script_set(
            1,
            7,
            frames(&[
                (0., "--shading: grain(0, red lime, 2px, white)"),
                (1., "--shading: grain(1, blue lime, 6px, black red)"),
            ]),
            timing(1000.),
        );
        animator.script_clock(1, playing(0.));
        let sample = animator
            .overlay(7, &StyleRefinement::default(), at(start, 500))
            .unwrap()
            .vn_effect
            .unwrap();
        assert_eq!(&sample.params[..4], &[0.5, 2., 4., 2.]);
        let palette = sample.palette.unwrap();
        assert_eq!(palette.stops[0], [0.5, 0., 0.5, 1.]);
        assert_eq!(palette.stops[4], [0., 0., 0., 1.]);
    }

    #[test]
    fn an_effect_animates_out_to_the_unset_value() {
        let (mut a, t0) = animator();
        a.script_set(
            1,
            7,
            frames(&[(0.0, "--shading: glow(10px, 0.5)")]),
            timing(1000.0),
        );
        a.script_clock(1, playing(0.0));
        let r = a
            .overlay(7, &StyleRefinement::default(), at(t0, 750))
            .expect("in effect");
        assert!(!r.vn_effect.expect("an effect slot").is_some());
        let fade = r.vn_effect_fade.expect("the glow fades out");
        assert_eq!(fade.from.id, gpui::effect_id::GLOW);
        assert!((fade.progress - 0.75).abs() < 1e-3);
    }

    #[test]
    fn a_playing_animation_paints_from_its_clock_and_stops_at_the_end() {
        let (mut a, t0) = animator();
        a.script_set(
            1,
            7,
            frames(&[(0.0, "opacity: 0"), (1.0, "opacity: 1")]),
            timing(1000.0),
        );
        assert_eq!(
            opacity(&a, 7, at(t0, 100)),
            None,
            "idle until it has a clock"
        );
        assert!(!a.any_animation(at(t0, 100)));

        a.script_clock(1, playing(100.0));
        let v = opacity(&a, 7, at(t0, 600)).unwrap();
        assert!((v - 0.5).abs() < 1e-3, "{v}");
        assert!(a.any_animation(at(t0, 600)));
        assert_eq!(a.moving_nodes(at(t0, 600)).collect::<Vec<_>>(), vec![7]);
        assert_eq!(opacity(&a, 7, at(t0, 1200)), None);
        assert!(!a.any_animation(at(t0, 1200)));
        assert_eq!(a.moving_nodes(at(t0, 1200)).count(), 0);
    }

    #[test]
    fn a_held_clock_paints_its_time_and_is_not_moving() {
        let (mut a, t0) = animator();
        a.script_set(
            1,
            7,
            frames(&[(0.0, "opacity: 0"), (1.0, "opacity: 1")]),
            timing(1000.0),
        );
        a.script_clock(
            1,
            ScriptClock {
                start: None,
                hold: Some(250.0),
                rate: 1.0,
            },
        );
        let v = opacity(&a, 7, at(t0, 5000)).unwrap();
        assert!((v - 0.25).abs() < 1e-3, "{v}");
        assert!(
            !a.any_animation(at(t0, 5000)),
            "paused: no reason to repaint"
        );
        a.script_clock(
            1,
            ScriptClock {
                start: Some(2000.0),
                hold: None,
                rate: -1.0,
            },
        );
        let v = opacity(&a, 7, at(t0, 1250)).unwrap();
        assert!((v - 0.75).abs() < 1e-3, "{v}");
        assert!(a.any_animation(at(t0, 1250)));
    }

    #[test]
    fn an_overshooting_easing_extrapolates_the_last_interval() {
        let (mut a, t0) = animator();
        let back_out = Easing::CubicBezier(0.34, 1.56, 0.64, 1.0);
        a.script_set(
            1,
            3,
            frames(&[
                (0.0, "transform: translateY(-100px)"),
                (1.0, "transform: translateY(-120px)"),
            ]),
            ScriptTiming {
                easing: back_out,
                ..timing(900.0)
            },
        );
        a.script_clock(1, playing(0.0));
        let deepest = (1..90)
            .map(|i| translate_y(&a, 3, at(t0, i * 10)))
            .fold(f32::MAX, f32::min);
        assert!(deepest < -121.0, "no overshoot: {deepest}");
    }

    #[test]
    fn implicit_ends_take_the_underlying_value_and_later_animations_win() {
        let (mut a, t0) = animator();
        let mut base = StyleRefinement::default();
        base.opacity = Some(0.2);
        a.script_set(1, 9, frames(&[(1.0, "opacity: 1")]), timing(1000.0));
        a.script_clock(1, playing(0.0));
        let v = a.overlay(9, &base, at(t0, 500)).unwrap().opacity.unwrap();
        assert!((v - 0.6).abs() < 1e-3, "{v}");
        a.script_set(
            2,
            9,
            frames(&[(0.0, "opacity: 0"), (1.0, "opacity: 0")]),
            timing(1000.0),
        );
        a.script_clock(2, playing(0.0));
        assert_eq!(a.overlay(9, &base, at(t0, 500)).unwrap().opacity, Some(0.0));
        assert_eq!(a.script_drop(2), Some(9));
        let v = a.overlay(9, &base, at(t0, 500)).unwrap().opacity.unwrap();
        assert!((v - 0.6).abs() < 1e-3, "{v}");
    }

    #[test]
    fn script_animations_sit_above_css_ones_and_survive_a_sheet_swap() {
        let (mut a, t0) = animator();
        a.script_set(
            1,
            4,
            frames(&[(0.0, "opacity: 0.5"), (1.0, "opacity: 0.5")]),
            timing(1000.0),
        );
        a.script_clock(1, playing(0.0));
        a.clear();
        assert_eq!(opacity(&a, 4, at(t0, 100)), Some(0.5));
        a.gc(&|id| id != 4);
        assert_eq!(opacity(&a, 4, at(t0, 100)), None, "its node is gone");
        assert!(a.is_idle());
    }

    #[test]
    fn a_new_target_keeps_the_clock() {
        let (mut a, t0) = animator();
        let f = frames(&[(0.0, "opacity: 0"), (1.0, "opacity: 1")]);
        a.script_set(1, 4, f.clone(), timing(1000.0));
        a.script_clock(1, playing(0.0));
        a.script_set(1, 5, f, timing(1000.0));
        assert_eq!(opacity(&a, 4, at(t0, 500)), None);
        let v = opacity(&a, 5, at(t0, 500)).unwrap();
        assert!((v - 0.5).abs() < 1e-3, "{v}");
    }

    #[test]
    fn keyframe_easing_shapes_its_own_interval() {
        let (mut a, t0) = animator();
        let f = vec![
            ScriptFrame {
                offset: 0.0,
                range: None,
                easing: Some(Easing::Steps(2, StepPosition::JumpEnd)),
                decls: vec![("opacity".into(), "0".into())],
            },
            ScriptFrame {
                offset: 0.5,
                range: None,
                easing: None,
                decls: vec![("opacity".into(), "1".into())],
            },
            ScriptFrame {
                offset: 1.0,
                range: None,
                easing: None,
                decls: vec![("opacity".into(), "0".into())],
            },
        ];
        let (k, _) = script_keyframes(&f, &crate::Vars::default(), &crate::Env::default());
        a.script_set(1, 2, k, timing(1000.0));
        a.script_clock(1, playing(0.0));
        assert_eq!(opacity(&a, 2, at(t0, 100)), Some(0.0));
        assert_eq!(opacity(&a, 2, at(t0, 300)), Some(0.5));
        let v = opacity(&a, 2, at(t0, 750)).unwrap();
        assert!((v - 0.5).abs() < 1e-2, "{v}");
    }

    #[test]
    fn unanimatable_properties_are_reported_not_painted() {
        let f = vec![ScriptFrame {
            offset: 1.0,
            range: None,
            easing: None,
            decls: vec![
                ("float".into(), "left".into()),
                ("opacity".into(), "0.5".into()),
                ("display".into(), "none".into()),
            ],
        }];
        let (k, notes) = script_keyframes(&f, &crate::Vars::default(), &crate::Env::default());
        assert_eq!(
            notes.ignored,
            vec!["float".to_string(), "display".to_string()]
        );
        assert_eq!(k.steps[0].style.opacity, Some(0.5));
        assert_eq!(k.steps[0].style.display, None);
    }

    #[test]
    fn a_keyframe_value_resolves_against_the_target_s_custom_properties() {
        let env = crate::Env::default();
        let own = ("--to".to_string(), "0.25".to_string());
        let vars = crate::vars::resolve(
            &Rc::new(crate::Vars::default()),
            &[&own],
            &env,
            &mut Vec::new(),
        );
        let f = vec![ScriptFrame {
            offset: 1.0,
            range: None,
            easing: None,
            decls: vec![("opacity".into(), "var(--to)".into())],
        }];
        let (k, _) = script_keyframes(&f, &vars, &env);
        assert_eq!(k.steps[0].style.opacity, Some(0.25));
    }

    #[test]
    fn overflow_flips_halfway_and_border_widths_interpolate() {
        let (mut a, t0) = animator();
        let k = frames(&[
            (0.0, "overflow: visible; border-top-width: 0px"),
            (1.0, "overflow: hidden; border-top-width: 10px"),
        ]);
        a.script_set(1, 2, k, timing(1000.0));
        a.script_clock(1, playing(0.0));
        let overlay = |ms| {
            a.overlay(2, &StyleRefinement::default(), at(t0, ms))
                .expect("in effect")
        };
        let early = overlay(250);
        assert_eq!(early.overflow.x, Some(gpui::Overflow::Visible));
        assert_eq!(
            early.border_widths.top,
            Some(gpui::AbsoluteLength::Pixels(gpui::px(2.5)))
        );
        let late = overlay(750);
        assert_eq!(late.overflow.x, Some(gpui::Overflow::Hidden));
        assert_eq!(late.overflow.y, Some(gpui::Overflow::Hidden));
        assert_eq!(
            a.script_values(1, &StyleRefinement::default(), at(t0, 750))
                .unwrap()
                .into_iter()
                .filter(|(name, _)| name.starts_with("overflow"))
                .collect::<Vec<_>>(),
            vec![
                ("overflow-x".to_string(), "hidden".to_string()),
                ("overflow-y".to_string(), "hidden".to_string())
            ]
        );
    }

    #[test]
    fn commit_styles_serialises_the_current_values() {
        let (mut a, t0) = animator();
        a.script_set(
            1,
            2,
            frames(&[
                (0.0, "opacity: 0; transform: translateY(0px)"),
                (1.0, "opacity: 1; transform: translateY(-20px)"),
            ]),
            ScriptTiming {
                fill: FillMode::Forwards,
                ..timing(1000.0)
            },
        );
        a.script_clock(1, playing(0.0));
        let values = a
            .script_values(1, &StyleRefinement::default(), at(t0, 2000))
            .unwrap();
        assert!(
            values.contains(&("opacity".to_string(), "1".to_string())),
            "{values:?}"
        );
        assert!(
            values.contains(&("transform".to_string(), "translate(0px, -20px)".to_string())),
            "{values:?}"
        );
        assert_eq!(a.script_values(9, &StyleRefinement::default(), t0), None);
    }

    #[test]
    fn easing_text_parses_like_the_cascade_and_refuses_linear_functions() {
        use crate::transition::parse_easing;
        assert_eq!(parse_easing("ease-out"), Some(Easing::EaseOut));
        assert_eq!(
            parse_easing("cubic-bezier(0.34, 1.56, 0.64, 1)"),
            Some(Easing::CubicBezier(0.34, 1.56, 0.64, 1.0))
        );
        assert_eq!(
            parse_easing("steps(4, end)"),
            Some(Easing::Steps(4, StepPosition::JumpEnd))
        );
        assert_eq!(parse_easing("linear(0, 1)"), None);
        assert_eq!(parse_easing("bogus"), None);
    }
}

#[cfg(test)]
mod border_css_regression {
    use super::*;
    #[test]
    fn committed_border_animation_keeps_four_side_colours() {
        let colors = [
            gpui::red(),
            gpui::green(),
            gpui::blue(),
            Hsla::transparent_black(),
        ];
        assert_eq!(
            css_value(Animatable::BorderColors(colors), gpui::black),
            Some(colors.map(css_color).join(" "))
        );
    }
}
