//! Settings → Rendering: what a frame repainted, shifted, composited and can be clicked, and how long
//! it took, drawn over the inspected window, each for the connection that asked for it last. The quads
//! join the frame as it is presented, so they are in no layout, recording or hit test of the app.

use gpui::{point, px, rgba, size, Bounds, Hsla, Quad, ScaledPixels, VnPresent, Window};
use sk_devtools_proto::reply::Rendering;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Weak;
use std::time::{Duration, Instant};

const REPAINTED: u32 = 0x2fbf71ff;
const SHIFTED: u32 = 0x8b5cf6ff;
/// A layer drawn into a target it shares, before the pass that composites it.
const PRERENDERED: u32 = 0xff9f1cff;
/// A layer with a pass of its own.
const ISOLATED: u32 = 0xef4899ff;
const BACKDROP: u32 = 0x22b8cfff;
const EFFECT: u32 = 0xc0ca33ff;
const POINTER: u32 = 0x4c8dffff;

const FLASH: Duration = Duration::from_millis(400);
const SECOND: Duration = Duration::from_secs(1);
/// The characters across the meter.
const COLUMNS: f32 = 16.;
const BARS: usize = crate::perf::METERED;

type Rect = Bounds<ScaledPixels>;

#[derive(Clone, Copy, Default, PartialEq)]
struct Toggles {
    paint: bool,
    shifts: bool,
    layers: bool,
    hits: bool,
    meter: bool,
}

impl Toggles {
    fn any(self) -> bool {
        self != Self::default()
    }

    fn slots(&mut self) -> [&mut bool; 5] {
        [
            &mut self.paint,
            &mut self.shifts,
            &mut self.layers,
            &mut self.hits,
            &mut self.meter,
        ]
    }
}

struct Flash {
    at: Instant,
    bounds: Rect,
    color: u32,
}

#[derive(Default)]
struct Painter {
    on: Toggles,
    flashes: Vec<Flash>,
    boxes: Option<(
        gpui::Size<gpui::Pixels>,
        HashMap<u32, sk_tree::devtools::LayoutBox>,
    )>,
    frames: VecDeque<Instant>,
    /// When the overlay changes though the app draws nothing.
    wake: Option<Instant>,
    waiting: bool,
}

#[derive(Default)]
struct State {
    /// The connection behind each of [`Toggles::slots`] that is on.
    owners: [Option<Weak<()>>; 5],
    window: Option<u64>,
    painter: Rc<RefCell<Painter>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub(super) fn command(
    host: &mut super::Host<'_>,
    args: super::request::Rendering,
    connection: &Weak<()>,
) -> Result<Rendering, String> {
    if args.reset == Some(true) {
        reset(host);
        return Ok(snapshot());
    }
    let mut on = STATE.with_borrow(|s| s.painter.borrow().on);
    let asked = [args.paint, args.shifts, args.layers, args.hits, args.meter];
    if asked.iter().all(Option::is_none) {
        return Ok(snapshot());
    }
    let id = host
        .target(|window, _| window.window_handle().window_id().as_u64())
        .ok_or("the target window is unavailable")?;
    STATE.with_borrow_mut(|s| {
        for ((slot, owner), value) in on.slots().into_iter().zip(&mut s.owners).zip(asked) {
            if let Some(value) = value {
                *slot = value;
                *owner = value.then(|| connection.clone());
            }
        }
    });
    show(host, id, on);
    Ok(snapshot())
}

/// Puts `on` over window `id` and nothing over any other.
fn show(host: &mut super::Host<'_>, id: u64, on: Toggles) {
    let (before, painter) = STATE.with_borrow_mut(|s| {
        let before = s.window.take();
        // A new one, as a task may still hold the old for its next wake-up.
        if before != Some(id) {
            s.painter = Rc::default();
        }
        (before, s.painter.clone())
    });
    if let Some(other) = before.filter(|other| *other != id) {
        host.window(other, |window, _| window.vn_set_present_overlay(None));
    }
    crate::perf::meter(on.meter.then_some(id));
    painter.borrow_mut().set(on);
    if on.any() {
        STATE.with_borrow_mut(|s| s.window = Some(id));
        host.window(id, |window, cx| attach(window, cx, painter));
    } else {
        host.window(id, |window, _| window.vn_set_present_overlay(None));
    }
}

fn snapshot() -> Rendering {
    STATE.with_borrow(|s| {
        let mut painter = s.painter.borrow_mut();
        let on = painter.on;
        let fps = on.meter.then(|| painter.fps(Instant::now()) as f64);
        Rendering {
            window: s.window.map(|id| id as f64),
            paint: on.paint,
            shifts: on.shifts,
            layers: on.layers,
            hits: on.hits,
            meter: on.meter,
            fps,
            frame_ms: fps
                .and_then(|_| crate::perf::metered_work().pop())
                .map(f64::from),
        }
    })
}

/// Undoes what a connection held once it is gone.
pub(super) fn sweep(host: &mut super::Host<'_>) {
    let left = STATE.with_borrow_mut(|s| {
        let gone = |owner: &Option<Weak<()>>| owner.as_ref().is_some_and(|o| o.strong_count() == 0);
        if !s.owners.iter().any(gone) {
            return None;
        }
        let mut on = s.painter.borrow().on;
        for (slot, owner) in on.slots().into_iter().zip(&mut s.owners) {
            if gone(owner) {
                (*slot, *owner) = (false, None);
            }
        }
        Some((s.window?, on))
    });
    if let Some((id, on)) = left {
        show(host, id, on);
    }
}

fn reset(host: &mut super::Host<'_>) {
    let state = STATE.take();
    crate::perf::meter(None);
    if let Some(id) = state.window {
        host.window(id, |window, _| window.vn_set_present_overlay(None));
    }
}

fn attach(window: &mut Window, cx: &mut gpui::App, painter: Rc<RefCell<Painter>>) {
    let (handle, cx) = (window.window_handle(), cx.to_async());
    let track_changes = painter.borrow().on.paint;
    window.vn_set_present_overlay(Some(gpui::VnPresentOverlay {
        track_changes,
        paint: Box::new(move |frame| {
            let mut state = painter.borrow_mut();
            let quads = state.paint(handle.window_id().as_u64(), frame);
            if state.wake.is_some() && !state.waiting {
                state.waiting = true;
                let painter = painter.clone();
                cx.spawn(async move |cx| {
                    while let Some(at) = next_wake(&painter) {
                        let left = at.saturating_duration_since(Instant::now());
                        if !left.is_zero() {
                            cx.background_executor().timer(left).await;
                            continue;
                        }
                        painter.borrow_mut().wake = None;
                        let _ = cx.update(|cx| {
                            handle.update(cx, |_, window, _| window.vn_refresh_present_overlay())
                        });
                    }
                })
                .detach();
            }
            quads
        }),
    }));
}

fn next_wake(painter: &RefCell<Painter>) -> Option<Instant> {
    let mut painter = painter.borrow_mut();
    painter.waiting = painter.wake.is_some();
    painter.wake
}

impl Painter {
    fn set(&mut self, on: Toggles) {
        if !on.paint {
            self.flashes.retain(|f| f.color != REPAINTED);
        }
        if !on.shifts {
            self.boxes = None;
            self.flashes.retain(|f| f.color != SHIFTED);
        }
        if !on.meter {
            self.frames.clear();
        }
        self.on = on;
    }

    /// The frames of the last second.
    fn fps(&mut self, now: Instant) -> usize {
        while self.frames.front().is_some_and(|at| now - *at >= SECOND) {
            self.frames.pop_front();
        }
        self.frames.len()
    }

    fn paint(&mut self, window: u64, frame: &VnPresent<'_>) -> Vec<Quad> {
        let now = Instant::now();
        let scale = frame.scale_factor;
        let line = scale.round().max(1.);
        let whole = Bounds::new(point(px(0.), px(0.)), frame.viewport).scale(scale);
        let mut out = Vec::new();

        if self.on.paint {
            self.flash(now, REPAINTED, frame.changed.iter().copied());
        }
        if self.on.shifts && !frame.overlay_only {
            let boxes = sk_tree::devtools::layout_boxes(window);
            if let Some((viewport, before)) = &self.boxes
                && *viewport == frame.viewport
            {
                let shifted: Vec<Rect> = sk_tree::devtools::layout_shifts(before, &boxes)
                    .into_iter()
                    .map(|(x, y, w, h)| {
                        Bounds::new(point(px(x), px(y)), size(px(w), px(h))).scale(scale)
                    })
                    .collect();
                self.flash(now, SHIFTED, shifted.into_iter());
            }
            self.boxes = Some((frame.viewport, boxes));
        }
        self.flashes.retain(|f| now - f.at < FLASH);
        for f in &self.flashes {
            let left = 1. - (now - f.at).as_secs_f32() / FLASH.as_secs_f32();
            let strength = left.max(0.3);
            let quad = framed(f.bounds, f.color, 0.28 * strength, 0.9 * strength, line);
            out.push(masked(quad, whole));
        }

        if self.on.layers {
            let scene = frame.scene;
            for i in 0..scene.vn_layers.len() {
                let color = match scene.vn_effect_layer(i) {
                    Some(_) => EFFECT,
                    None if scene.vn_layer_prerendered(i).is_some() => PRERENDERED,
                    None => ISOLATED,
                };
                let quad = framed(scene.vn_layer_extent(i), color, 0., 0.95, line);
                out.push(masked(quad, whole));
            }
            for blur in &scene.backdrop_blur_rects {
                let quad = framed(blur.bounds, BACKDROP, 0., 0.95, line);
                out.push(masked(quad, blur.content_mask.bounds));
            }
            for effect in &scene.effect_quads {
                let color = if effect.needs_backdrop() {
                    BACKDROP
                } else {
                    EFFECT
                };
                let quad = framed(effect.bounds, color, 0., 0.95, line);
                out.push(masked(quad, effect.content_mask.bounds));
            }
        }

        if self.on.hits {
            let mut seen = HashSet::new();
            for (node, hitbox) in frame.hitboxes {
                // A node's own box comes before the others inserted for it.
                if !seen.insert(*node) || !sk_tree::devtools::hears_pointer(*node) {
                    continue;
                }
                let mut quad = framed(hitbox.bounds.scale(scale), POINTER, 0.12, 0.9, line);
                quad.transformation = hitbox.transformation;
                out.push(masked(quad, hitbox.content_mask.bounds.scale(scale)));
            }
        }

        if self.on.meter {
            if !frame.overlay_only {
                self.frames.push_back(now);
            }
            let fps = self.fps(now);
            meter(fps, &crate::perf::metered_work(), whole, scale, &mut out);
        }

        self.wake = [
            self.flashes.iter().map(|f| f.at + FLASH).min(),
            self.frames.back().map(|at| *at + SECOND),
        ]
        .into_iter()
        .flatten()
        .min();
        out
    }

    fn flash(&mut self, at: Instant, color: u32, regions: impl Iterator<Item = Rect>) {
        for bounds in regions {
            self.flashes
                .retain(|f| f.color != color || f.bounds != bounds);
            self.flashes.push(Flash { at, bounds, color });
        }
    }
}

fn framed(bounds: Rect, color: u32, fill: f32, border: f32, width: f32) -> Quad {
    let color: Hsla = rgba(color).into();
    Quad {
        bounds,
        background: color.opacity(fill).into(),
        border_color: color.opacity(border),
        border_widths: gpui::Edges::all(ScaledPixels::from(width)),
        ..Default::default()
    }
}

fn masked(mut quad: Quad, mask: Rect) -> Quad {
    quad.content_mask.bounds = mask;
    quad
}

/// Frames in the last second, the last frame's time, and a bar per frame against the display's
/// refresh interval, in the window's bottom right corner.
fn meter(fps: usize, work: &[f32], whole: Rect, scale: f32, out: &mut Vec<Quad>) {
    let device = |css: f32| (css * scale).round();
    let rect = |x: f32, y: f32, w: f32, h: f32| {
        Bounds::new(
            point(ScaledPixels::from(x), ScaledPixels::from(y)),
            size(ScaledPixels::from(w), ScaledPixels::from(h)),
        )
    };
    let solid = |bounds: Rect, color: u32| masked(framed(bounds, color, 1., 0., 0.), whole);
    let cell = device(1.5).max(1.);
    let budget = crate::window::frame_budget_ms().unwrap_or(1000. / 60.);
    let (pad, gap, tall) = (device(8.), device(6.), device(26.));
    // Characters advance six cells.
    let bar = (cell * 6. * COLUMNS / BARS as f32).floor().max(1.);
    let (width, height) = (
        bar * BARS as f32 + pad * 2.,
        cell * 7. + gap + tall + pad * 2.,
    );
    let left = whole.right().as_f32() - width - device(12.);
    let top = whole.bottom().as_f32() - height - device(12.);
    let mut panel = solid(rect(left, top, width, height), 0x101418e0);
    panel.corner_radii = gpui::Corners::all(ScaledPixels::from(device(6.)));
    out.push(panel);

    let mut text = |line: &str, x: f32, color: u32| {
        out.extend(gpui::vn_bitmap_text(
            line,
            point(ScaledPixels::from(x), ScaledPixels::from(top + pad)),
            cell,
            &gpui::ContentMask {
                bounds: whole,
                ..Default::default()
            },
            rgba(color).into(),
        ))
    };
    text(&format!("{fps} FPS"), left + pad, 0xe6edf3ff);
    let time = work
        .last()
        .map_or("-- MS".into(), |ms| format!("{ms:.1} MS"));
    let time_width = (time.len() as f32 * 6. - 1.) * cell;
    let tone = |ms: f32| {
        if ms > budget {
            0xff6b6bff
        } else {
            0x51cf66ff
        }
    };
    text(
        &time,
        left + width - pad - time_width,
        work.last().map_or(0x9aa4adff, |ms| tone(*ms)),
    );

    // The interval is at half height; a bar twice as long as it is cut there.
    let floor = top + height - pad;
    let start = left + width - pad - bar * work.len() as f32;
    for (i, ms) in work.iter().enumerate() {
        let h = (tall * (ms / (budget * 2.)).min(1.)).round().max(1.);
        out.push(solid(
            rect(start + bar * i as f32, floor - h, (bar - 1.).max(1.), h),
            tone(*ms),
        ));
    }
    out.push(solid(
        rect(
            left + pad,
            (floor - tall / 2.).round(),
            width - pad * 2.,
            scale.round().max(1.),
        ),
        0x9aa4ad90,
    ));
}
