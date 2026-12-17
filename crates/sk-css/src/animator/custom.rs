use super::*;
use crate::registered::Value;

pub(super) struct Transitions {
    pub scope: Rc<crate::CustomAnimationContext>,
    pub tracks: Vec<VariableTrack>,
}

pub(super) struct VariableTrack {
    pub name: String,
    from: Value,
    to: Value,
    reversing_start: Value,
    factor: f32,
    start: Instant,
    delay: Delay,
    duration: Duration,
    easing: Easing,
    started: bool,
}

impl VariableTrack {
    pub fn end(&self) -> Instant {
        self.start + self.delay.end_after(self.duration).unwrap_or(self.duration)
    }

    fn elapsed(&self, now: Instant) -> Option<Duration> {
        self.delay.active(now.saturating_duration_since(self.start))
    }

    fn fraction(&self, now: Instant) -> f32 {
        let Some(active) = self.elapsed(now) else {
            return 0.;
        };
        if active >= self.duration {
            return 1.;
        }
        self.easing
            .eval(active.as_secs_f32() / self.duration.as_secs_f32())
    }

    pub fn value(&self, now: Instant) -> Value {
        self.from.mix(&self.to, self.fraction(now))
    }

    fn event(&self, node: u32, kind: AnimEventKind, elapsed: Duration) -> AnimEvent {
        AnimEvent {
            node,
            kind,
            name: self.name.clone(),
            elapsed: elapsed.min(self.duration).as_secs_f32(),
        }
    }

    fn advance(&mut self, node: u32, now: Instant, events: &mut Vec<AnimEvent>) -> bool {
        if !self.started && self.elapsed(now).is_some() {
            self.started = true;
            events.push(self.event(node, AnimEventKind::TransitionStart, self.delay.skip()));
        }
        if now >= self.end() {
            events.push(self.event(node, AnimEventKind::TransitionEnd, self.duration));
            return false;
        }
        true
    }

    pub(super) fn cancel(&mut self, node: u32, now: Instant, events: &mut Vec<AnimEvent>) {
        if self.advance(node, now, events) {
            events.push(self.event(
                node,
                AnimEventKind::TransitionCancel,
                self.elapsed(now).unwrap_or_default(),
            ));
        }
    }
}

impl Animator {
    pub(super) fn remove_variables(&mut self, node: u32, now: Instant) {
        if let Some(mut group) = self.variables.remove(&node) {
            self.registered_samples.get_mut().remove(&node);
            for t in &mut group.tracks {
                t.cancel(node, now, &mut self.events);
            }
        }
    }

    pub(super) fn transition_variables(
        &mut self,
        node: u32,
        old: &ComputedStates,
        new: &ComputedStates,
        now: Instant,
    ) {
        let Some(scope) = new
            .custom_animation
            .as_ref()
            .filter(|_| !new.transitions.is_empty())
        else {
            self.remove_variables(node, now);
            return;
        };
        let tracks = self
            .variables
            .remove(&node)
            .map(|g| g.tracks)
            .unwrap_or_default();
        if tracks.is_empty() && old.vars == new.vars {
            return;
        }
        self.registered_samples.get_mut().remove(&node);
        let mut names: Vec<&str> = Vec::new();
        for spec in new.transitions.iter() {
            match &spec.property {
                TransitionProperty::Other(key) if key.starts_with("--") => names.push(key),
                TransitionProperty::All => {
                    for (key, _) in new.vars.iter().chain(old.vars.iter()) {
                        if (spec.allow_discrete || new.vars.registration(key).is_some())
                            && old.vars.get(key) != new.vars.get(key)
                        {
                            names.push(key);
                        }
                    }
                }
                _ => {}
            }
        }
        for track in &tracks {
            names.push(&track.name);
        }
        names.sort_unstable();
        names.dedup();
        let mut next = Vec::new();
        let mut keep = vec![false; tracks.len()];
        for name in names {
            let previous = tracks.iter().position(|t| t.name == name);
            let spec = new
                .transitions
                .iter()
                .rev()
                .find(|s| s.property == TransitionProperty::All || s.property.name() == name);
            let to = scope
                .vars
                .get(name)
                .and_then(|v| Value::parse(&scope.vars, name, v));
            if let Some(index) = previous {
                let t = &tracks[index];
                if spec.is_some() && to.as_ref() == Some(&t.to) {
                    keep[index] = true;
                    continue;
                }
            }
            let Some(spec) = spec else { continue };
            let Some(to) = to else { continue };
            let last = previous.map(|i| &tracks[i]).filter(|t| now < t.end());
            let Some(from) = last
                .map(|t| t.value(now))
                .or_else(|| Value::parse(&old.vars, name, old.vars.get(name)?))
            else {
                continue;
            };
            if from == to
                || spec.is_instant()
                || (!spec.allow_discrete && from.interpolate(&to, 0.).is_none())
            {
                continue;
            }
            let (factor, reversing_start) = match last {
                Some(t) if t.reversing_start == to => (
                    (t.fraction(now) * t.factor + 1. - t.factor).abs().min(1.),
                    t.to.clone(),
                ),
                _ => (1., from.clone()),
            };
            let delay = if spec.delay < Delay::ZERO {
                Delay::from_secs_f64(spec.delay.as_secs_f64() * f64::from(factor))
            } else {
                spec.delay
            };
            next.push(VariableTrack {
                name: name.to_string(),
                from,
                to,
                reversing_start,
                factor,
                start: now,
                delay,
                duration: spec.duration.mul_f32(factor),
                easing: spec.easing,
                started: false,
            });
        }
        let mut active = Vec::with_capacity(tracks.len() + next.len());
        for (mut t, keep) in tracks.into_iter().zip(keep) {
            if !keep {
                t.cancel(node, now, &mut self.events);
            } else if t.advance(node, now, &mut self.events) {
                active.push(t);
            }
        }
        for mut t in next {
            self.events
                .push(t.event(node, AnimEventKind::TransitionRun, t.delay.skip()));
            if t.advance(node, now, &mut self.events) {
                active.push(t);
            }
        }
        if !active.is_empty() {
            self.variables.insert(
                node,
                Transitions {
                    scope: scope.clone(),
                    tracks: active,
                },
            );
        }
    }

    pub(super) fn settle_variables(&mut self, now: Instant) -> bool {
        let mut settled = false;
        self.variables.retain(|&node, g| {
            g.tracks.retain_mut(|t| {
                let active = t.advance(node, now, &mut self.events);
                settled |= !active;
                active
            });
            !g.tracks.is_empty()
        });
        settled
    }
}
