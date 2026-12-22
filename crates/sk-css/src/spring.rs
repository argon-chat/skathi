//! `spring()`: the closed-form motion of a damped spring. A sample depends only on the time since
//! the start, so the result is the same at any frame rate.

use std::f64::consts::TAU;
use std::time::Duration;

use lightningcss::traits::Parse as _;
use lightningcss::values::number::CSSNumber;

use crate::transition::MAX_TIME_SECS;

/// Where the curve of an unknown distance counts as settled, as a share of that distance.
const SETTLED_SHARE: f64 = 1e-3;

/// The longest a spring is followed, unless its own duration is longer.
const MAX_SETTLE_SECS: f64 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpringShape {
    /// `spring(<bounce>?)`: the duration comes from the declaration.
    Bounce(f32),
    /// `spring(<mass> <stiffness> <damping>)`: the duration follows from them.
    Physical {
        mass: f32,
        stiffness: f32,
        damping: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    shape: SpringShape,
    /// Time to settle within [`SETTLED_SHARE`]: seconds, or for a bounce multiples of the duration.
    rest: f32,
}

impl Spring {
    pub fn new(shape: SpringShape) -> Option<Self> {
        let positive = |v: f32| v > 0.0 && v.is_finite();
        let valid = match shape {
            SpringShape::Bounce(bounce) => (0.0..1.0).contains(&bounce),
            SpringShape::Physical {
                mass,
                stiffness,
                damping,
            } => positive(mass) && positive(stiffness) && positive(damping),
        };
        if !valid {
            return None;
        }
        let mut spring = Spring { shape, rest: 0.0 };
        spring.rest = spring
            .unit()
            .settle(&[(1.0, 0.0, SETTLED_SHARE)], MAX_SETTLE_SECS) as f32;
        Some(spring)
    }

    pub fn shape(self) -> SpringShape {
        self.shape
    }

    /// The motion for a perceived `duration`; `None` when it is zero and the value jumps.
    pub(crate) fn motion(self, duration: Duration) -> Option<Motion> {
        match self.shape {
            SpringShape::Bounce(bounce) => {
                let duration = duration.as_secs_f64();
                (duration > 0.0).then(|| Motion {
                    omega: TAU / duration,
                    zeta: 1.0 - f64::from(bounce),
                })
            }
            SpringShape::Physical {
                mass,
                stiffness,
                damping,
            } => {
                let (mass, stiffness) = (f64::from(mass), f64::from(stiffness));
                Some(Motion {
                    omega: (stiffness / mass).sqrt(),
                    zeta: f64::from(damping) / (2.0 * (stiffness * mass).sqrt()),
                })
            }
        }
    }

    fn unit(self) -> Motion {
        self.motion(Duration::from_secs(1))
            .expect("a second is not zero")
    }

    /// How long the whole curve takes when declared with a duration of `secs`.
    pub(crate) fn run_secs(self, secs: f64) -> f64 {
        match self.shape {
            SpringShape::Bounce(_) => (secs * f64::from(self.rest)).min(MAX_TIME_SECS),
            SpringShape::Physical { .. } => f64::from(self.rest),
        }
    }

    /// The whole curve, settling included, over a progress of 0 to 1.
    pub(crate) fn eval(self, t: f64) -> f64 {
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        let rest = f64::from(self.rest);
        let motion = self.unit();
        // What is left at the end is spread over the curve, so it ends at 1 without a step.
        1.0 - motion.at(t * rest).position + motion.at(rest).position * t
    }
}

/// `spring()`, `spring(<bounce>)` or `spring(<mass> <stiffness> <damping>)`.
pub(crate) fn parse<'i>(
    input: &mut lightningcss_parser::Parser<'i, '_>,
) -> Result<Spring, crate::transition::ParseError<'i>> {
    let location = input.current_source_location();
    let function = input.expect_function()?.clone();
    if !function.eq_ignore_ascii_case("spring") {
        return Err(
            location.new_unexpected_token_error(lightningcss_parser::Token::Function(function))
        );
    }
    input.parse_nested_block(|input| {
        let shape = if input.is_exhausted() {
            SpringShape::Bounce(0.0)
        } else {
            let first = CSSNumber::parse(input)?;
            if input.is_exhausted() {
                SpringShape::Bounce(first)
            } else {
                SpringShape::Physical {
                    mass: first,
                    stiffness: CSSNumber::parse(input)?,
                    damping: CSSNumber::parse(input)?,
                }
            }
        };
        Spring::new(shape).ok_or_else(|| {
            location.new_custom_error(lightningcss::error::ParserError::InvalidValue)
        })
    })
}

pub(crate) fn mentioned(value: &str) -> bool {
    value.to_ascii_lowercase().contains("spring(")
}

/// Says what `spring()` takes when the refused declaration has one.
pub(crate) fn explain(p: &lightningcss::properties::Property, diagnostics: &mut Vec<String>) {
    if crate::mapper::value_text(p).is_some_and(|value| mentioned(&value)) {
        crate::mapper::once(
            diagnostics,
            "`spring()` takes nothing, a bounce from 0 to below 1, or a mass, a stiffness and a \
             damping above 0, separated by spaces"
                .into(),
        );
    }
}

/// An `animation` list with each `spring()` written as `linear`, and the springs by entry.
pub(crate) fn take_from_list(value: &str) -> Option<(String, Vec<Option<Spring>>)> {
    let mut input = lightningcss_parser::ParserInput::new(value);
    let entries = lightningcss_parser::Parser::new(&mut input)
        .parse_comma_separated(|input| {
            let (mut text, mut found) = (String::new(), None);
            while !input.is_exhausted() {
                if let Ok(spring) = input.try_parse(parse) {
                    if found.replace(spring).is_some() {
                        return Err(
                            input.new_custom_error::<_, lightningcss::error::ParserError>(
                                lightningcss::error::ParserError::InvalidValue,
                            ),
                        );
                    }
                    text.push_str(" linear ");
                    continue;
                }
                let start = input.position();
                let nested = matches!(
                    input.next_including_whitespace()?,
                    lightningcss_parser::Token::Function(_)
                        | lightningcss_parser::Token::ParenthesisBlock
                );
                if nested {
                    input.parse_nested_block(|inner| {
                        while inner.next().is_ok() {}
                        Ok::<_, crate::transition::ParseError<'_>>(())
                    })?;
                }
                text.push_str(input.slice_from(start));
            }
            Ok((text, found))
        })
        .ok()?;
    let (texts, springs): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
    Some((texts.join(","), springs))
}

/// `m x'' + c x' + k x = 0` about the target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Motion {
    omega: f64,
    zeta: f64,
}

/// The displacement at a time is `position * x0 + carry * v0`, its velocity
/// `position_rate * x0 + carry_rate * v0`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Response {
    pub position: f64,
    pub carry: f64,
    pub position_rate: f64,
    pub carry_rate: f64,
}

impl Motion {
    pub fn at(self, t: f64) -> Response {
        let Motion { omega, zeta } = self;
        let decay = zeta * omega;
        // `c` and `s` are the damped cosine and the damped sine over its frequency, which meet in
        // `1` and `t` at critical damping.
        let (c, s) = if zeta < 1.0 {
            let damped = omega * (1.0 - zeta * zeta).sqrt();
            let (sin, cos) = (damped * t).sin_cos();
            let fade = (-decay * t).exp();
            (fade * cos, fade * sin / damped)
        } else if zeta > 1.0 {
            let spread = omega * (zeta * zeta - 1.0).sqrt();
            let (slow, fast) = (
                (-omega * omega / (decay + spread) * t).exp(),
                (-(decay + spread) * t).exp(),
            );
            ((slow + fast) / 2.0, (slow - fast) / (2.0 * spread))
        } else {
            let fade = (-omega * t).exp();
            (fade, fade * t)
        };
        Response {
            position: c + decay * s,
            carry: s,
            position_rate: -omega * omega * s,
            carry_rate: c - decay * s,
        }
    }

    /// An upper bound of `|x|` that only falls once it has begun to.
    fn envelope(self, x0: f64, v0: f64, t: f64) -> f64 {
        let decay = self.zeta * self.omega;
        let (x, push) = (x0.abs(), (v0 + decay * x0).abs());
        if self.zeta < 1.0 {
            let damped = self.omega * (1.0 - self.zeta * self.zeta).sqrt();
            (x + push * t).min(x.hypot(push / damped)) * (-decay * t).exp()
        } else {
            let Response {
                position, carry, ..
            } = self.at(t);
            let cosine = position - decay * carry;
            x * cosine + push * carry
        }
    }

    /// Seconds until every `(displacement, velocity, tolerance)` stays within its tolerance.
    pub fn settle(self, parts: &[(f64, f64, f64)], cap: f64) -> f64 {
        let mut rest = 0.0f64;
        for &(x0, v0, tolerance) in parts {
            if !x0.is_finite() || !v0.is_finite() || (x0.abs() <= tolerance && v0 == 0.0) {
                continue;
            }
            // The envelope can only rise before this time.
            rest = rest.max(1.0 / (self.omega * self.zeta.min(1.0)));
            let within = |t: f64| self.envelope(x0, v0, t) <= tolerance;
            if within(rest) {
                continue;
            }
            let (mut low, mut high) = (rest, rest);
            while !within(high) {
                low = high;
                high *= 2.0;
                if high >= cap {
                    if !within(cap) {
                        return cap;
                    }
                    high = cap;
                    break;
                }
            }
            for _ in 0..40 {
                let middle = 0.5 * (low + high);
                if within(middle) {
                    high = middle;
                } else {
                    low = middle;
                }
            }
            rest = high;
        }
        rest.min(cap)
    }

    pub fn settle_cap(self) -> f64 {
        // A weak spring under a heavy mass has a period no `Duration` holds.
        MAX_SETTLE_SECS
            .max(4.0 * TAU / self.omega)
            .min(MAX_TIME_SECS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: [SpringShape; 6] = [
        SpringShape::Bounce(0.0),
        SpringShape::Bounce(0.0005),
        SpringShape::Bounce(0.3),
        SpringShape::Bounce(0.9),
        SpringShape::Physical {
            mass: 1.0,
            stiffness: 170.0,
            damping: 26.0,
        },
        SpringShape::Physical {
            mass: 2.0,
            stiffness: 80.0,
            damping: 90.0,
        },
    ];

    fn motions() -> impl Iterator<Item = Motion> {
        SHAPES.into_iter().map(|shape| {
            Spring::new(shape)
                .unwrap()
                .motion(Duration::from_millis(400))
                .unwrap()
        })
    }

    #[test]
    fn the_closed_form_agrees_with_an_integrated_spring() {
        for motion in motions() {
            let (mut x, mut v) = (1.0f64, -30.0f64);
            let step = 1e-6;
            let force = |x: f64, v: f64| {
                -motion.omega * motion.omega * x - 2.0 * motion.zeta * motion.omega * v
            };
            for i in 0..500_000 {
                if i % 50_000 == 0 {
                    let r = motion.at(f64::from(i) * step);
                    let at = r.position - 30.0 * r.carry;
                    let rate = r.position_rate - 30.0 * r.carry_rate;
                    assert!((at - x).abs() < 1e-3, "{motion:?} {i}: {at} {x}");
                    assert!((rate - v).abs() < 2e-2, "{motion:?} {i}: {rate} {v}");
                }
                let half = v + force(x, v) * step / 2.0;
                x += half * step;
                v = half + force(x, half) * step / 2.0;
            }
        }
    }

    #[test]
    fn a_motion_restarted_midway_stays_on_its_curve() {
        for motion in motions() {
            let (first, second) = (0.07, 0.11);
            let mid = motion.at(first);
            let rest = motion.at(second);
            let whole = motion.at(first + second);
            let joined = mid.position * rest.position + mid.position_rate * rest.carry;
            assert!((joined - whole.position).abs() < 1e-9, "{motion:?}");
        }
    }

    #[test]
    fn nothing_leaves_the_tolerance_after_it_settled() {
        for motion in motions() {
            for (x0, v0) in [(100.0, 0.0), (0.0, 900.0), (-3.0, 4000.0), (0.01, 50.0)] {
                let end = motion.settle(&[(x0, v0, 0.1)], 60.0);
                assert!(end > 0.0 && end < 60.0, "{motion:?} {x0} {v0}: {end}");
                for i in 0..2000 {
                    let r = motion.at(end + f64::from(i) * 0.002);
                    let x = r.position * x0 + r.carry * v0;
                    assert!(x.abs() <= 0.1 + 1e-9, "{motion:?} {x0} {v0}: {x}");
                }
            }
        }
    }

    #[test]
    fn the_perceived_duration_is_about_where_the_value_arrives() {
        let at = |bounce: f32| {
            let motion = Spring::new(SpringShape::Bounce(bounce))
                .unwrap()
                .motion(Duration::from_millis(400))
                .unwrap();
            1.0 - motion.at(0.4).position
        };
        assert!((at(0.0) - 1.0).abs() < 0.02, "{}", at(0.0));
        assert!((at(0.3) - 1.0).abs() < 0.02, "{}", at(0.3));
    }

    #[test]
    fn only_a_bounce_overshoots() {
        let peak = |shape| {
            let spring = Spring::new(shape).unwrap();
            (0..=1000)
                .map(|i| spring.eval(f64::from(i) / 1000.0))
                .fold(0.0, f64::max)
        };
        assert!(peak(SpringShape::Bounce(0.0)) <= 1.0);
        assert!(peak(SpringShape::Bounce(0.3)) > 1.02);
    }

    #[test]
    fn an_endless_ring_is_cut_off() {
        let spring = Spring::new(SpringShape::Physical {
            mass: 1.0,
            stiffness: 100.0,
            damping: 1e-6,
        })
        .unwrap();
        assert_eq!(spring.run_secs(0.0), MAX_SETTLE_SECS);
    }

    #[test]
    fn every_accepted_number_gives_a_time_a_duration_holds() {
        let numbers = [f32::from_bits(1), f32::MIN_POSITIVE, 1.0, f32::MAX];
        let mut shapes = vec![SpringShape::Bounce(1.0 - f32::EPSILON / 2.0)];
        for mass in numbers {
            for stiffness in numbers {
                shapes.extend(numbers.map(|damping| SpringShape::Physical {
                    mass,
                    stiffness,
                    damping,
                }));
            }
        }
        for shape in shapes {
            let spring = Spring::new(shape).expect("above 0");
            for secs in [1e-9, 1.0, MAX_TIME_SECS] {
                let motion = spring.motion(Duration::from_secs_f64(secs)).unwrap();
                let far = (f64::from(f32::MAX), f64::from(f32::MIN), 1e-3);
                for time in [
                    motion.settle(&[(1.0, 0.0, 1e-3), far], motion.settle_cap()),
                    spring.run_secs(secs),
                ] {
                    assert!((0.0..=MAX_TIME_SECS).contains(&time), "{shape:?}: {time}");
                }
            }
        }
        for bad in [f32::NAN, f32::INFINITY, 0.0, -1.0] {
            let physical = |mass, stiffness, damping| SpringShape::Physical {
                mass,
                stiffness,
                damping,
            };
            assert!(Spring::new(physical(bad, 1.0, 1.0)).is_none());
            assert!(Spring::new(physical(1.0, bad, 1.0)).is_none());
            assert!(Spring::new(physical(1.0, 1.0, bad)).is_none());
        }
        assert!(Spring::new(SpringShape::Bounce(f32::NAN)).is_none());
    }
}
