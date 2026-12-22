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
    pub clock: TransitionClock,
}

impl VariableTrack {
    pub fn end(&self) -> Instant {
        self.clock.end()
    }

    pub fn value(&self, now: Instant) -> Value {
        self.clock.value(&self.from, &self.to, now)
    }
}

impl Animator {
    pub(super) fn remove_variables(&mut self, node: u32, now: Instant) {
        if let Some(mut group) = self.variables.remove(&node) {
            self.registered_samples.get_mut().remove(&node);
            for t in &mut group.tracks {
                t.clock.cancel(node, &t.name, now, &mut self.events);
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
        if new.transitions.is_empty() {
            self.remove_variables(node, now);
            return;
        }
        if new.custom_animation.is_none()
            && old.custom_animation.is_none()
            && !self.variables.contains_key(&node)
            && new.vars.changed_initials(&old.vars).next().is_none()
        {
            return;
        }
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
                    names.extend(new.vars.changed_initials(&old.vars));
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
            let to = new
                .vars
                .get(name)
                .and_then(|v| Value::parse(&new.vars, name, v));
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
            let sprung = matches!(spec.easing, Easing::Spring(_));
            let velocity = match last {
                Some(t) if sprung => t.clock.velocity(&t.from, &t.to, now),
                _ => Vec::new(),
            };
            if (from == to && velocity.is_empty())
                || spec.is_instant()
                || (!spec.allow_discrete && from.interpolate(&to, 0.).is_none())
            {
                continue;
            }
            let (factor, reversing_start) = match last {
                // A spring turns around at the speed it has, with no shorter way back.
                Some(t) if !sprung && t.reversing_start == to => (
                    (t.clock.fraction(now) * t.factor + 1. - t.factor)
                        .abs()
                        .min(1.),
                    t.to.clone(),
                ),
                _ => (1., from.clone()),
            };
            let delay = if spec.delay < Delay::ZERO {
                Delay::from_secs_f64(spec.delay.as_secs_f64() * f64::from(factor))
            } else {
                spec.delay
            };
            let timing = TransitionSpec {
                delay,
                duration: spec.duration.mul_f32(factor),
                ..spec.clone()
            };
            let scale = self.device_scale.unwrap_or(1.0);
            let clock = TransitionClock::new(&timing, now, &from, &to, velocity, scale);
            next.push(VariableTrack {
                name: name.to_string(),
                from,
                to,
                reversing_start,
                factor,
                clock,
            });
        }
        let mut active = Vec::with_capacity(tracks.len() + next.len());
        for (mut t, keep) in tracks.into_iter().zip(keep) {
            if !keep {
                t.clock.cancel(node, &t.name, now, &mut self.events);
            } else if t.clock.advance(node, &t.name, now, &mut self.events) {
                active.push(t);
            }
        }
        for mut t in next {
            self.events.push(t.clock.event(
                node,
                &t.name,
                AnimEventKind::TransitionRun,
                t.clock.delay.skip(),
            ));
            if t.clock.advance(node, &t.name, now, &mut self.events) {
                active.push(t);
            }
        }
        if !active.is_empty() {
            // A registry-only change can start a track even without any local declarations to replay.
            let scope = new.custom_animation.clone().unwrap_or_else(|| {
                Rc::new(crate::CustomAnimationContext::new(
                    Default::default(),
                    new.vars.clone(),
                    Vec::new(),
                    &[],
                    new,
                    &[],
                    None,
                    Default::default(),
                    new.font_size,
                    new.line_basis,
                    &new.computed_font,
                ))
            });
            if active.iter().any(|track| scope.inheritable(&track.name)) {
                self.inherited_sources.insert(node);
            }
            self.variables.insert(
                node,
                Transitions {
                    scope,
                    tracks: active,
                },
            );
        }
    }

    pub(super) fn settle_variables(&mut self, now: Instant) -> bool {
        let mut settled = false;
        self.variables.retain(|&node, g| {
            g.tracks.retain_mut(|t| {
                let active = t.clock.advance(node, &t.name, now, &mut self.events);
                settled |= !active;
                active
            });
            if g.tracks.is_empty() {
                self.registered_samples.get_mut().remove(&node);
            }
            !g.tracks.is_empty()
        });
        settled
    }
}
