use super::*;
use gpui::TouchPhase;
use sk_tree::windows::{self, PinchResize};

thread_local! {
    static KEEP_ASPECT: Cell<Option<bool>> = const { Cell::new(None) };
}

fn configure(keep: Option<bool>) -> u64 {
    windows::of(windows::primary(), |w| {
        w.start_pinch_resize = if keep.is_some() { Some(start) } else { None };
    });
    if KEEP_ASPECT.replace(keep) != keep {
        app::changed();
    }
    UNDEF
}

host_fn!(pub(super) fn get_options(_g, _args) {
    let Some(keep) = KEEP_ASPECT.get() else {
        return Value::null().0;
    };
    JsRuntime::with(|rt| {
        let ctx = rt.ctx();
        let obj = ctx.object();
        let _ = ctx.set(obj, &ctx.atom("keepAspect"), Value::boolean(keep));
        obj.0
    })
});

host_fn!(pub(super) fn set_options(g, args) {
    let options = args.arg(0);
    if options.is_null() {
        return configure(None);
    }
    JsRuntime::with(|rt| {
        let ctx = rt.ctx();
        if ctx.kind(options) != 8 {
            return invalid(g, "Set pinchResize to an object or null.");
        }
        let keep = match ctx.get(options, &ctx.atom("keepAspect")) {
            Ok(v) if v.is_undefined() => true,
            Ok(v) => match v.as_bool() {
                Some(keep) => keep,
                None => return invalid(g, "Use a boolean for pinchResize.keepAspect."),
            },
            Err(crate::js::Error::Exception(err)) => {
                ctx.throw(err);
                return UNDEF;
            }
            Err(_) => return invalid(g, "Cannot read pinchResize.keepAspect. Use a boolean."),
        };
        configure(Some(keep))
    })
});

fn start(window: &Window, cx: &App) -> Option<PinchResize> {
    let keep = KEEP_ASPECT.get()?;
    if !window.is_resizable() || LOOP_OPEN.load(std::sync::atomic::Ordering::Acquire) != 0 {
        return None;
    }
    let s = snapshot(window, cx);
    if s.maximized || s.fullscreen || s.minimized || s.client.0 <= 0. || s.client.1 <= 0. {
        return None;
    }
    cancel_glide();
    loop_started(LOOP_RESIZE);
    let (x, y, w, h) = s.outer;
    let (_, _, aw, ah, left, top) = s.screen;
    // Wayland reports a surface-local origin and owns placement.
    let work = if cfg!(target_os = "linux") {
        [x + (w - aw) / 2., y + (h - ah) / 2., aw, ah]
    } else {
        [left, top, aw, ah]
    };
    let initial = [x, y, w, h];
    let mut last = initial;
    Some(Box::new(move |scale, phase, window, cx| {
        let next = frame(initial, s.client, work, scale as f32, keep, LIMITS.get());
        if next != last && !window.is_fullscreen() && !win::is_zoomed() {
            apply_frame(next, window, cx);
            last = next;
        }
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            loop_ended(LOOP_RESIZE);
        }
    }))
}

fn frame(
    [x, y, w, h]: Rect,
    (cw, ch): (f32, f32),
    [left, top, aw, ah]: Rect,
    scale: f32,
    keep: bool,
    mut limits: WindowSizeConstraints,
) -> Rect {
    let (dw, dh) = ((w - cw).max(0.), (h - ch).max(0.));
    let (mx, my) = (x + w / 2., y + h / 2.);
    if aw > 0. && ah > 0. {
        // Stop at the first edge, without moving the centre as the fingers keep spreading.
        let room = |center: f32, start: f32, len: f32, initial: f32| {
            (2. * (center - start).min(start + len - center))
                .max(initial)
                .min(len)
        };
        let width = room(mx, left, aw, w) - dw;
        let height = room(my, top, ah, h) - dh;
        let mut max = size(px(width), px(height));
        if let Some(cap) = limits.max {
            max.width = max.width.min(cap.width);
            max.height = max.height.min(cap.height);
        }
        limits.max = Some(max);
    }
    if keep && limits.aspect.is_none() {
        limits.aspect = Some(cw / ch);
    }
    let fitted = limits.fit(size(px(cw * scale), px(ch * scale)), true);
    let axis = |from: f32, len: f32, requested: f32, offset: f32, extent: f32| {
        let size = if (requested - len).abs() < 0.001 {
            len
        } else {
            requested.round()
        };
        let pos = if size == len {
            from
        } else {
            (from + (len - size) / 2.).round()
        };
        if extent > 0. {
            (
                pos.clamp(offset, (offset + extent - size).max(offset)),
                size,
            )
        } else {
            (pos, size)
        }
    };
    let (x, w) = axis(x, w, fitted.width.as_f32() + dw, left, aw);
    let (y, h) = axis(y, h, fitted.height.as_f32() + dh, top, ah);
    [x, y, w, h]
}

#[cfg(target_os = "windows")]
fn apply_frame([x, y, w, h]: Rect, window: &mut Window, cx: &mut App) {
    let scale = window.vn_display_scale_factor();
    if win::set_frame(Some((x * scale, y * scale)), Some((w * scale, h * scale))) {
        resync_bounds(window, cx);
    }
}

#[cfg(target_os = "macos")]
fn apply_frame([x, y, w, h]: Rect, window: &mut Window, cx: &mut App) {
    let (gx, gy) = screen_origin(window);
    window.vn_set_gesture_frame(gpui::Bounds::new(
        point(px(x - gx), px(y - gy)),
        size(px(w), px(h)),
    ));
    resync_bounds(window, cx);
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn apply_frame([_, _, w, h]: Rect, window: &mut Window, _cx: &mut App) {
    window.resize(size(px(w), px(h)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const INITIAL: Rect = [-1000., 200., 420., 240.];
    const CLIENT: (f32, f32) = (400., 200.);
    const WORK: Rect = [-1100., 40., 1100., 900.];

    #[test]
    fn scales_the_client_about_the_frame_centre_and_stops_at_the_nearest_edge() {
        let step = |scale| frame(INITIAL, CLIENT, WORK, scale, true, Default::default());
        assert_eq!(step(1.25), [-1050., 175., 520., 290.]);
        assert_eq!(step(1.5), [-1100., 150., 620., 340.]);
        assert_eq!(step(2.), step(1.5));
        assert_eq!(step(3.), step(1.5));
        assert_eq!(step(1.), INITIAL);
    }

    #[test]
    fn aspect_applies_to_the_limited_client_and_an_explicit_lock_always_wins() {
        let limits = WindowSizeConstraints {
            min: Some(size(px(250.), px(110.))),
            max: Some(size(px(460.), px(300.))),
            aspect: None,
        };
        let step = |scale, keep| frame(INITIAL, CLIENT, WORK, scale, keep, limits);
        assert_eq!(step(0.1, true), [-925., 238., 270., 165.]);
        assert_eq!(step(0.1, false), [-925., 245., 270., 150.]);
        assert_eq!(step(2., true), [-1030., 185., 480., 270.]);
        assert_eq!(step(2., false), [-1030., 150., 480., 340.]);
        let locked = WindowSizeConstraints {
            aspect: Some(2.),
            ..limits
        };
        assert_eq!(
            frame(INITIAL, CLIENT, WORK, 2., false, locked),
            step(2., true)
        );
    }

    #[test]
    fn reversing_a_pinch_restores_the_original_frame_even_at_fractional_dpi() {
        let first = [-900.25, 250.5, 463.25, 251.75];
        let client = (443.25, 211.75);
        let scale = (1. + f64::from(0.4f32)) * (1. + f64::from(-0.4f32 / 1.4));
        assert_eq!(
            frame(first, client, WORK, scale as f32, true, Default::default()),
            first
        );
    }
}
