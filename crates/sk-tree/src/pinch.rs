use crate::{pointer, render, tree, windows, EventPayload};
use gpui::{App, PinchEvent, TouchPhase, Window};

pub(crate) struct Gesture {
    target: u32,
    scale: f64,
    resize: Option<windows::PinchResize>,
}

fn scale_step(delta: f32) -> Option<(f64, f64)> {
    let delta = f64::from(delta);
    if !delta.is_finite() || delta <= -1.0 || delta == 0.0 {
        return None;
    }
    Some((1.0 + delta, -100.0 * delta.ln_1p()))
}

/// The `c` of a pinch's Ctrl+wheel: `false` on macOS; elsewhere the flag is absent, as in Chromium.
fn pinch_wheel_inverted() -> f64 {
    render::wheel_inverted_code(cfg!(target_os = "macos").then_some(false))
}

/// A shrinking window can leave the pointer outside its hitbox before the last step.
pub(crate) fn continue_resize(event: &PinchEvent, window: &mut Window, cx: &mut App) {
    if windows::here(window, |w| {
        w.pinch.as_ref().is_some_and(|p| p.resize.is_some())
    }) {
        handle(event, window, cx);
    }
}

pub(crate) fn handle(event: &PinchEvent, window: &mut Window, cx: &mut App) {
    let hit = pointer::target_at(window, event.position);
    let ending = matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled);
    let (active, start_resize) = windows::here(window, |w| (w.pinch.take(), w.start_pinch_resize));
    let started = active.is_none();
    if ending && started {
        return;
    }
    let mut gesture = active.unwrap_or(Gesture {
        target: hit,
        scale: 1.0,
        resize: None,
    });
    let wheel = scale_step(event.delta)
        .filter(|_| event.phase != TouchPhase::Cancelled)
        .and_then(|(factor, dy)| {
            let next = gesture.scale * factor;
            if !next.is_finite() || next <= 0.0 {
                return None;
            }
            gesture.scale = next;
            Some(dy)
        });
    let mods = render::mods_bits(&event.modifiers);
    let point = (f64::from(event.position.x), f64::from(event.position.y));
    let proceed = render::js_wave_app(window, cx, || {
        let send = |target, kind, a, b, c, d| {
            crate::pointer_at_next_dispatch(point.0, point.1);
            crate::dispatch_event(
                target,
                kind,
                &EventPayload {
                    a,
                    b,
                    c,
                    d,
                    ..Default::default()
                },
            )
        };
        let handled = crate::element::handled();
        let mut start_allowed = true;
        if started {
            start_allowed = send(gesture.target, tree::EV_GESTURESTART, 1.0, 0.0, 0.0, mods);
            if let Some(start) = start_resize.filter(|_| start_allowed) {
                gesture.resize = sk_runtime::with_commit(|window, cx| start(window, cx)).flatten();
            }
        }
        // A magnify event can carry the first delta. Declining a resize keeps that wheel too.
        let mut proceed = start_allowed || start_resize.is_some();
        if ending || wheel.is_some() {
            let kind = if ending {
                tree::EV_GESTUREEND
            } else {
                tree::EV_GESTURECHANGE
            };
            proceed &= send(gesture.target, kind, gesture.scale, 0.0, 0.0, mods);
        }
        if let Some(dy) = wheel.filter(|_| proceed && gesture.resize.is_none()) {
            let wheel_mods = gpui::Modifiers {
                control: true,
                ..event.modifiers
            };
            proceed = send(
                hit,
                tree::EV_WHEEL,
                0.0,
                dy,
                pinch_wheel_inverted(),
                render::mods_bits(&wheel_mods),
            );
        }
        start_allowed && proceed && !handled
    });
    if let Some(resize) = gesture.resize.as_mut() {
        resize(gesture.scale, event.phase, window, cx);
    }
    if !proceed || gesture.resize.is_some() {
        window.prevent_default();
    }
    if !ending {
        windows::here(window, |w| w.pinch = Some(gesture));
    }
    cx.stop_propagation();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reciprocal_scales_produce_opposite_deltas() {
        let (_, zoom_in) = scale_step(1.0).unwrap();
        let (_, zoom_out) = scale_step(-0.5).unwrap();
        assert!(zoom_in < 0.0);
        assert!((zoom_in + zoom_out).abs() < 1e-10);
        assert!(((-zoom_in / 100.0).exp() - 2.0).abs() < 1e-10);
        for invalid in [0.0, -1.0, -1.2, f32::NAN, f32::INFINITY] {
            assert!(scale_step(invalid).is_none());
        }
    }
}
