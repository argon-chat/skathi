use std::rc::Rc;
use std::time::{Duration, Instant};

use super::{AnimEventKind, Animator};
use crate::{ComputedStates, Easing, Spring, SpringShape};
use gpui::{Rgba, StyleRefinement, TransformLength};

fn states(css: &str) -> ComputedStates {
    let mut diagnostics = Vec::new();
    let (base, transitions) = crate::parse_inline_with_transitions(css, &mut diagnostics);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    ComputedStates {
        base: Rc::new(base),
        transitions: Rc::new(transitions),
        ..Default::default()
    }
}

/// One element whose style changes over time.
struct Element {
    animator: Animator,
    style: ComputedStates,
    start: Instant,
}

impl Element {
    fn new(css: &str) -> Self {
        Self {
            animator: Animator::new(),
            style: states(css),
            start: Instant::now(),
        }
    }

    fn at(&self, ms: f64) -> Instant {
        self.start + Duration::from_secs_f64(ms / 1000.0)
    }

    fn set(&mut self, ms: f64, css: &str) {
        let (next, now) = (states(css), self.at(ms));
        self.animator.on_computed(1, Some(&self.style), &next, now);
        self.style = next;
    }

    fn drawn(&self, ms: f64) -> StyleRefinement {
        let mut style = (*self.style.base).clone();
        if let Some(over) = self.animator.overlay(1, &self.style.base, self.at(ms)) {
            use gpui::Refineable as _;
            style.refine(&over);
        }
        style
    }

    fn translate(&self, ms: f64) -> (f32, f32) {
        let px = |v: TransformLength| match v {
            TransformLength::Pixels(v) => v,
            other => panic!("{other:?}"),
        };
        let t = self.drawn(ms).vn_transform.unwrap_or_default().translate;
        (px(t.0), px(t.1))
    }

    /// CSS pixels per millisecond, just before and just after `ms`.
    fn speed(&self, from: f64) -> (f32, f32) {
        let (a, b) = (self.translate(from), self.translate(from + 0.5));
        ((b.0 - a.0) * 2.0, (b.1 - a.1) * 2.0)
    }

    fn settles_after(&self, ms: f64) -> f64 {
        let end = self.animator.settles_at().expect("something runs");
        end.duration_since(self.at(ms)).as_secs_f64() * 1000.0
    }
}

fn close(a: (f32, f32), b: (f32, f32), by: f32) -> bool {
    (a.0 - b.0).abs() <= by && (a.1 - b.1).abs() <= by
}

fn moved(x: i32, y: i32, timing: &str) -> String {
    format!("transform: translate({x}px, {y}px); transition: transform {timing}")
}

#[test]
fn a_spring_keeps_place_and_speed_through_two_new_targets_and_a_change_of_spring() {
    let mut e = Element::new(&moved(0, 0, "400ms spring()"));
    e.set(0.0, &moved(300, -100, "400ms spring()"));
    for (ms, next) in [
        (90.0, moved(0, 200, "400ms spring()")),
        (170.0, moved(120, 0, "700ms spring(0.4)")),
        (260.0, moved(0, 0, "spring(1 170 26)")),
    ] {
        let (place, speed) = (e.translate(ms), e.speed(ms - 0.5));
        assert!(speed.0.abs() > 0.1 && speed.1.abs() > 0.05, "{speed:?}");
        e.set(ms, &next);
        assert!(close(e.translate(ms), place, 1e-2), "{ms}");
        assert!(
            close(e.speed(ms), speed, 0.05),
            "{ms}: {:?} {speed:?}",
            e.speed(ms)
        );
    }
    let rest = 260.0 + e.settles_after(260.0);
    assert!(close(e.translate(rest - 0.01), (0.0, 0.0), 0.11));
    assert_eq!(e.translate(rest), (0.0, 0.0));
}

#[test]
fn a_reversal_overshoots_the_turn_instead_of_stopping() {
    let mut e = Element::new(&moved(0, 0, "400ms spring()"));
    e.set(0.0, &moved(300, 0, "400ms spring()"));
    let turn = e.translate(80.0).0;
    e.set(80.0, &moved(0, 0, "400ms spring()"));
    assert!(e.translate(95.0).0 > turn + 5.0);
}

#[test]
fn a_spring_takes_over_the_speed_of_a_curve_and_a_curve_starts_from_the_place_only() {
    let mut e = Element::new(&moved(0, 0, "400ms linear"));
    e.set(0.0, &moved(400, 0, "400ms linear"));
    e.set(100.0, &moved(0, 0, "400ms spring()"));
    assert!(
        (e.speed(100.0).0 - 1.0).abs() < 0.03,
        "{:?}",
        e.speed(100.0)
    );
    assert!((e.translate(100.0).0 - 100.0).abs() < 1e-2);

    let mut e = Element::new(&moved(0, 0, "400ms spring()"));
    e.set(0.0, &moved(400, 0, "400ms spring()"));
    let place = e.translate(100.0);
    e.set(100.0, &moved(0, 0, "400ms linear"));
    assert!(close(e.translate(100.0), place, 1e-2));
    assert!((e.speed(100.0).0 + place.0 / 400.0).abs() < 1e-2);
}

#[test]
fn a_spring_passing_its_new_target_still_turns_around() {
    let mut e = Element::new("height: 0px; transition: height 400ms linear");
    e.set(0.0, "height: 400px; transition: height 400ms linear");
    e.set(200.0, "height: 200px; transition: height 400ms spring()");
    let height = |ms: f64| match e.drawn(ms).size.height {
        Some(gpui::Length::Definite(gpui::DefiniteLength::Absolute(v))) => {
            f32::from(v.to_pixels(gpui::px(16.0)))
        }
        other => panic!("{other:?}"),
    };
    assert!((height(200.0) - 200.0).abs() < 1e-2);
    assert!(height(240.0) > 210.0, "{}", height(240.0));
    assert_eq!(height(200.0 + e.settles_after(200.0)), 200.0);
}

#[test]
fn colour_channels_keep_their_own_speeds() {
    let css =
        |c: &str| format!("background-color: {c}; transition: background-color 400ms spring()");
    let color = |e: &Element, ms: f64| {
        let fill = e.drawn(ms).background.expect("a fill");
        Rgba::from(fill.color().unwrap().as_solid().unwrap())
    };
    let mut e = Element::new(&css("rgb(0 0 0)"));
    e.set(0.0, &css("rgb(255 0 0)"));
    let speed = |e: &Element, ms: f64| (color(e, ms + 0.5).r - color(e, ms).r) * 2.0;
    let before = speed(&e, 79.5);
    e.set(80.0, &css("rgb(0 0 255)"));
    assert!((speed(&e, 80.0) - before).abs() < before * 0.1);
    let blue = (color(&e, 80.5).b - color(&e, 80.0).b) * 2.0;
    assert!(blue < before * 0.1, "{blue} {before}");
}

#[test]
fn what_cannot_overshoot_is_clamped() {
    let css = |opacity: f32, padding: i32, c: &str| {
        format!(
            "opacity: {opacity}; padding-left: {padding}px; background-color: {c}; \
             transition: all 200ms spring(0.8)"
        )
    };
    let mut e = Element::new(&css(0.0, 40, "rgb(0 0 0)"));
    e.set(0.0, &css(1.0, 0, "rgb(255 255 255)"));
    for ms in 0..1500 {
        let style = e.drawn(f64::from(ms));
        assert!((0.0..=1.0).contains(&style.opacity.unwrap()));
        let c = Rgba::from(
            style
                .background
                .unwrap()
                .color()
                .unwrap()
                .as_solid()
                .unwrap(),
        );
        assert!(c.r <= 1.001 && c.a <= 1.0, "{c:?}");
        match style.padding.left {
            Some(gpui::DefiniteLength::Absolute(v)) => {
                assert!(v.to_pixels(gpui::px(16.0)) >= gpui::px(0.0))
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn lists_of_shadows_and_registered_properties_keep_their_speed() {
    let css = |x: i32| format!("box-shadow: {x}px 0 0 red; transition: box-shadow 400ms spring()");
    let x = |e: &Element, ms: f64| f32::from(e.drawn(ms).box_shadow.unwrap()[0].offset.x);
    let mut e = Element::new(&css(0));
    e.set(0.0, &css(100));
    let before = x(&e, 80.0) - x(&e, 79.5);
    e.set(
        80.0,
        "box-shadow: 0 0 0 red, 9px 9px 0 blue; transition: box-shadow 400ms spring()",
    );
    let after = x(&e, 80.5) - x(&e, 80.0);
    assert!((after - before).abs() < before * 0.1, "{before} {after}");

    let sheet = |to: &str| {
        crate::Engine::compile(&format!(
            "@property --x {{ syntax: \"<length>\"; inherits: false; initial-value: 0px; }}\
             .box {{ --x: {to}; transition: --x 400ms spring() }}"
        ))
        .compute(crate::tests::box_node(), None, &crate::Env::default())
    };
    let (a, b) = (sheet("0px"), sheet("200px"));
    let start = Instant::now();
    let at = |ms: f64| start + Duration::from_secs_f64(ms / 1000.0);
    let mut animator = Animator::new();
    let read = |animator: &Animator, ms: f64| -> f32 {
        let value = animator.animated_variable(1, "--x", at(ms)).unwrap();
        value.trim_end_matches("px").parse().unwrap()
    };
    animator.on_computed(1, Some(&a), &b, start);
    let before = read(&animator, 80.0) - read(&animator, 79.5);
    animator.on_computed(1, Some(&b), &a, at(80.0));
    let after = read(&animator, 80.5) - read(&animator, 80.0);
    assert!((after - before).abs() < before * 0.1, "{before} {after}");
}

#[test]
fn each_function_of_a_filter_keeps_its_speed() {
    use gpui::VnFilterFunction::{Brightness, DropShadow, Grayscale};
    let css = |list: &str| format!("filter: {list}; transition: filter 400ms spring(0.6)");
    let read = |e: &Element, ms: f64| match e.drawn(ms).vn_filter.unwrap()[..] {
        [Brightness(k), DropShadow(s), Grayscale(g)] => [k, f32::from(s.offset.x), g],
        ref other => panic!("{other:?}"),
    };
    let speed = |e: &Element, ms: f64| {
        let (a, b) = (read(e, ms), read(e, ms + 0.5));
        [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
    };
    let mut e = Element::new(&css("none"));
    e.set(
        0.0,
        &css("brightness(3) drop-shadow(80px 0 4px red) grayscale(0.9)"),
    );
    let before = speed(&e, 79.5);
    e.set(80.0, &css("none"));
    for (before, after) in before.into_iter().zip(speed(&e, 80.0)) {
        assert!((after - before).abs() < before * 0.1, "{before} {after}");
    }
    for ms in 80..1500 {
        let list = e.drawn(f64::from(ms)).vn_filter.unwrap();
        assert!(list.iter().all(|function| match *function {
            Brightness(k) => k >= 0.0,
            Grayscale(g) => (0.0..=1.0).contains(&g),
            _ => true,
        }));
    }
}

#[test]
fn the_transition_ends_when_nothing_visible_is_left() {
    let run = |distance: i32, scale: f32| {
        let mut e = Element::new(&moved(0, 0, "400ms spring()"));
        e.animator.set_device_scale(scale);
        e.set(0.0, &moved(distance, 0, "400ms spring()"));
        let end = e.settles_after(0.0);
        assert!((e.translate(end - 0.01).0 - distance as f32).abs() * scale <= 0.11);
        e.animator.finish_settled(e.at(end));
        let events = e.animator.take_events();
        let last = events.last().unwrap();
        assert_eq!(last.kind, AnimEventKind::TransitionEnd);
        assert!((f64::from(last.elapsed) * 1000.0 - end).abs() < 0.1);
        end
    };
    let (near, far, dense) = (run(10, 1.0), run(1000, 1.0), run(1000, 3.0));
    assert!(400.0 * 0.5 < near && near < far && far < dense && dense < 1000.0);
}

#[test]
fn a_physical_spring_brings_its_own_duration() {
    let mut e = Element::new(&moved(0, 0, "spring(1 170 26)"));
    e.set(0.0, &moved(300, 0, "spring(1 170 26)"));
    let end = e.settles_after(0.0);
    assert!((300.0..1500.0).contains(&end), "{end}");

    let mut e = Element::new(&moved(0, 0, "spring()"));
    e.set(0.0, &moved(300, 0, "spring()"));
    assert!(e.animator.is_idle(), "no duration to perceive: a jump");
}

#[test]
fn a_delay_starts_the_spring_from_rest() {
    let mut e = Element::new(&moved(0, 0, "400ms spring()"));
    e.set(0.0, &moved(300, 0, "400ms spring()"));
    let place = e.translate(80.0);
    e.set(80.0, &moved(0, 0, "400ms spring() 100ms"));
    assert!(close(e.translate(179.0), place, 1e-2));
    assert!(e.speed(180.0).0.abs() < 0.05);
}

#[test]
fn spring_parses_wherever_a_timing_function_does() {
    let bounce = |b: f32| Easing::Spring(Spring::new(SpringShape::Bounce(b)).unwrap());
    let physical = Easing::Spring(
        Spring::new(SpringShape::Physical {
            mass: 1.0,
            stiffness: 170.0,
            damping: 26.0,
        })
        .unwrap(),
    );
    let t = states(
        "transition: opacity 200ms spring(0.25) 1s, transform SPRING(1 170 26), width 1s ease",
    )
    .transitions;
    assert_eq!(
        t.iter().map(|t| t.easing).collect::<Vec<_>>(),
        [bounce(0.25), physical, Easing::Ease]
    );
    let t =
        states("transition-timing-function: spring(), linear, spring(calc(0.1 * 2))").transitions;
    assert_eq!(t[0].easing, bounce(0.0));

    let engine = crate::Engine::compile(
        "@keyframes a { from { opacity: 0; animation-timing-function: spring(0.5) } }\
         .box { --b: 0.5; animation: 300ms spring(var(--b)) a 20ms, 1s steps(2, start) c; \
                transition: opacity 1s spring(var(--b)) }",
    );
    let cs = engine.compute(crate::tests::box_node(), None, &crate::Env::default());
    assert_eq!(cs.transitions[0].easing, bounce(0.5));
    assert_eq!(cs.animations[0].easing, bounce(0.5));
    assert_eq!(&*cs.animations[0].name, "a");
    assert_eq!(cs.animations[0].delay.as_secs_f64(), 0.02);
    assert!(matches!(cs.animations[1].easing, Easing::Steps(2, _)));
    let frames = engine
        .keyframes_for("a", &cs.vars, &crate::Env::default(), &mut Vec::new())
        .unwrap();
    assert_eq!(frames.steps[0].easing, Some(bounce(0.5)));

    for value in [
        "spring(1)",
        "spring(-0.1)",
        "spring(1 170)",
        "spring(1, 170, 26)",
        "spring(0 170 26)",
        "spring(1 170 26 0)",
        "spring(20%)",
    ] {
        assert_eq!(crate::parse_easing(value), None, "{value}");
        for property in ["transition", "animation"] {
            assert!(
                !crate::catalog::supports(property, &format!("a 1s {value}")),
                "{property}: {value}"
            );
        }
    }
    assert!(!crate::catalog::supports(
        "animation",
        "a 1s spring() spring()"
    ));
}

#[test]
fn an_animation_runs_until_its_spring_settles() {
    let engine = crate::Engine::compile(
        "@keyframes slide { from { transform: translateX(0px) } to { transform: translateX(100px) } }\
         .box { animation: slide 400ms spring(0.3) }",
    );
    let env = crate::Env::default();
    let cs = engine.compute(crate::tests::box_node(), None, &env);
    let mut animator = Animator::new();
    let start = Instant::now();
    animator.on_computed_animations(1, &cs, start, &|name| {
        engine.keyframes_for(name, &cs.vars, &env, &mut Vec::new())
    });
    animator.tick(start);
    let x = |ms: u64| {
        animator
            .overlay(1, &cs.base, start + Duration::from_millis(ms))
            .and_then(|s| s.vn_transform)
            .map(|t| t.translate.0.resolve(0.0))
    };
    let mut same = Element::new(&moved(0, 0, "400ms spring(0.3)"));
    same.set(0.0, &moved(100, 0, "400ms spring(0.3)"));
    for ms in [50, 200, 400, 480] {
        let (animated, transitioned) = (x(ms).unwrap(), same.translate(ms as f64).0);
        assert!((animated - transitioned).abs() < 0.2, "{ms}");
    }
    assert_eq!(x(2000), None);
}

#[test]
fn no_spring_is_too_extreme_to_time_or_to_draw() {
    const EXTREMES: [&str; 5] = ["1e-44", "1e-20", "1", "1e20", "1e39"];
    let mut springs: Vec<String> = ["0", "1e-44", "0.999999", "0.99999994"]
        .map(|bounce| format!("spring({bounce})"))
        .to_vec();
    for mass in EXTREMES {
        for stiffness in EXTREMES {
            springs.extend(EXTREMES.map(|damping| format!("spring({mass} {stiffness} {damping})")));
        }
    }
    // Written out as 0 or 1 and refused.
    springs.retain(|spring| crate::catalog::supports("transition-timing-function", spring));
    assert!(springs.len() > 60, "{}", springs.len());
    for spring in &springs {
        for duration in ["0.000001ms", "400ms", "1e30s"] {
            let timing = format!("{duration} {spring}");
            let mut e = Element::new(&moved(0, 0, &timing));
            for (ms, x) in [(0.0, 100), (40.0, -50), (80.0, 0)] {
                e.set(ms, &moved(x, x, &timing));
                for later in [0.0, 1e-6, 0.5, 1e6, 1e15] {
                    let (x, y) = e.translate(ms + later);
                    assert!(x.is_finite() && y.is_finite(), "{timing} at {ms} + {later}");
                }
            }
            let run = crate::parse_easing(spring).map(|easing| easing.run_time(Duration::MAX));
            assert!(run.is_some_and(|run| run.as_secs_f64() <= 1e9), "{timing}");
        }
    }
    for refused in [
        "spring(calc(NaN))",
        "spring(1 calc(infinity) 1)",
        "spring(calc(1 / 0) 1 1)",
    ] {
        assert!(
            !crate::catalog::supports("transition-timing-function", refused),
            "{refused}"
        );
    }
}

#[test]
fn the_points_of_a_mesh_keep_their_speed() {
    let mesh = |x: i32, color: &str| {
        format!(
            "background: mesh-gradient(2 2, red {x}% 0%, {color}, red, red); \
             transition: background-image 400ms spring(0.3)"
        )
    };
    let mut e = Element::new(&mesh(0, "rgb(255 0 0 / 50%)"));
    e.set(0.0, &mesh(50, "blue"));
    let point = |e: &Element, ms: f64| {
        let meshes = e.drawn(ms).vn_background_meshes.unwrap_or_default();
        let points = &meshes[0].mesh.points;
        (points[0].position[0].fraction, points[1].color)
    };
    let speed = |e: &Element, ms: f64| point(e, ms + 0.5).0 - point(e, ms).0;
    let (before, shown) = (speed(&e, 99.0), point(&e, 100.0));
    assert!(before > 0.0);
    e.set(100.0, &mesh(0, "rgb(255 0 0 / 50%)"));
    assert!((point(&e, 100.0).0 - shown.0).abs() < 1e-3);
    assert!(
        speed(&e, 100.0) > before * 0.5,
        "the point stopped at the turn"
    );
    for (a, b) in point(&e, 100.0).1.iter().zip(shown.1) {
        assert!((a - b).abs() < 0.01, "{shown:?}");
    }
    assert_eq!(point(&e, 5000.0).0, 0.0);
}
