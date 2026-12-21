//! The corners of a window cut to a radius of its own (`Window::set_client_corner_radii`).
//!
//! The window keeps the system's frame, so its shadow, snapping and animations stay the system's. DWM
//! rounds that frame at 8 px at most, and leaves the shadow out inside it: between that corner and the
//! window's own there would be a bright notch. The pixels here fill the notch with what the shadow has
//! at its edge, and draw the thin border along the new outline.

use gpui::{Corners, Pixels};
use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        Graphics::Dwm::*,
        System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, s, w},
};

/// A window's corners: what was asked for, and what is drawn now.
#[derive(Default)]
pub(crate) struct CornerState {
    pub radii: Cell<Corners<Pixels>>,
    pub active: Cell<bool>,
    pub frame: Cell<Option<CornerFrame>>,
}

impl CornerState {
    /// The hit-test code for a client point in the cut, which is the frame's: it resizes from that corner.
    pub fn hit(&self, point: POINT, resizable: bool) -> Option<u32> {
        let corner = self.frame.get()?.cut_at(point.x, point.y)?;
        Some(if resizable {
            [HTTOPLEFT, HTTOPRIGHT, HTBOTTOMRIGHT, HTBOTTOMLEFT][corner]
        } else {
            HTBORDER
        })
    }
}

impl CornerState {
    /// Where a press or a move at a client point is for the page: one in the cut is on the frame, so
    /// it counts as past the window's edges, as on the frame's own border.
    pub fn for_page(&self, point: POINT) -> POINT {
        let Some((frame, corner)) = self
            .frame
            .get()
            .and_then(|frame| Some((frame, frame.cut_at(point.x, point.y)?)))
        else {
            return point;
        };
        let (right, bottom) = (corner == 1 || corner == 2, corner >= 2);
        POINT {
            x: if right { frame.width } else { -1 },
            y: if bottom { frame.height } else { -1 },
        }
    }
}

/// Whether the window is snapped. Not linked: Windows 10 has it only from version 1903.
pub(crate) fn is_arranged(hwnd: HWND) -> bool {
    type IsWindowArranged = unsafe extern "system" fn(HWND) -> BOOL;
    static CALL: std::sync::OnceLock<Option<IsWindowArranged>> = std::sync::OnceLock::new();
    let call = CALL.get_or_init(|| {
        // SAFETY: user32 stays loaded, and the export has this signature.
        unsafe {
            let user32 = GetModuleHandleW(w!("user32.dll")).ok()?;
            GetProcAddress(user32, s!("IsWindowArranged"))
                .map(|call| std::mem::transmute::<_, IsWindowArranged>(call))
        }
    });
    // SAFETY: only reads the state of the window.
    call.is_some_and(|call| unsafe { call(hwnd) }.as_bool())
}

/// "Show shadows under windows" in the system's performance options.
pub(crate) fn system_shadows() -> bool {
    let mut on = BOOL(1);
    // SAFETY: SPI_GETDROPSHADOW writes a BOOL.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETDROPSHADOW,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || on.as_bool()
}

/// What a window's cut corners are drawn from, device px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CornerFrame {
    pub width: i32,
    pub height: i32,
    /// Top left, top right, bottom right, bottom left.
    pub radii: [f32; 4],
    pub look: CornerLook,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CornerLook {
    pub scale: f32,
    pub active: bool,
    /// The dark theme has the stronger shadow.
    pub dark: bool,
    /// Whether the system draws window shadows.
    pub shadow: bool,
    /// The frame's own corner.
    pub frame: FrameCorner,
}

/// A corner DWM can give the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FrameCorner {
    Square,
    Small,
    Round,
}

impl FrameCorner {
    pub fn preference(self) -> DWM_WINDOW_CORNER_PREFERENCE {
        match self {
            Self::Square => DWMWCP_DONOTROUND,
            Self::Small => DWMWCP_ROUNDSMALL,
            Self::Round => DWMWCP_ROUND,
        }
    }

    /// CSS px.
    fn radius(self) -> f32 {
        match self {
            Self::Square => 0.,
            Self::Small => 4.,
            Self::Round => 8.,
        }
    }
}

/// The largest one that stays inside a cut of `radius` CSS px, so that the shadow follows the window as
/// closely as it can.
pub(crate) fn frame_corner(radius: f32) -> FrameCorner {
    [FrameCorner::Round, FrameCorner::Small]
        .into_iter()
        .find(|corner| radius >= corner.radius())
        .unwrap_or(FrameCorner::Square)
}

impl CornerFrame {
    /// `None` where no corner has a radius.
    pub fn new(
        (width, height): (i32, i32),
        radii: Corners<Pixels>,
        look: CornerLook,
    ) -> Option<Self> {
        // Less a pixel, so that a corner's square, which has a pixel of the straight edge, meets the next
        // one and does not cover it.
        let limit = (width.min(height) as f32 / 2. - 1.).max(0.);
        let radii = [
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ]
        .map(|radius| match radius.as_f32() * look.scale {
            radius if radius > 0. => radius.round().max(1.).min(limit),
            _ => 0.,
        });
        (limit > 0. && radii.iter().any(|radius| *radius > 0.)).then_some(Self {
            width,
            height,
            radii,
            look,
        })
    }

    /// The side of a corner's square: its arc and a pixel of the straight edge.
    pub fn cell(&self) -> i32 {
        self.radii.iter().fold(0f32, |a, b| a.max(*b)) as i32 + 1
    }

    /// The thin border's width.
    pub fn border(&self) -> i32 {
        (self.look.scale.round() as i32).max(1)
    }

    /// The corner whose cut holds a client point: 0 top left, 1 top right, 2 bottom right, 3 bottom left.
    pub fn cut_at(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let (right, bottom) = (self.width as f32 - x, self.height as f32 - y);
        [(x, y), (right, y), (right, bottom), (x, bottom)]
            .into_iter()
            .zip(self.radii)
            .position(|((u, v), radius)| outside(u, v, radius) > 0.)
    }

    /// Premultiplied BGRA, `4 * cell` by `2 * cell`: the notches' shadow in the left half and the border
    /// in the right one, each with the corners where the window has them.
    pub fn pixels(&self) -> Vec<u8> {
        let cell = self.cell();
        let border = self.border() as f32;
        let hole = Hole::of(&self.look, border);
        let mut out = vec![0u8; (cell * cell * 8 * 4) as usize];
        for (index, radius) in self.radii.into_iter().enumerate() {
            let (right, bottom) = (index == 1 || index == 2, index >= 2);
            for y in 0..cell {
                for x in 0..cell {
                    let u = if right { cell - 1 - x } else { x } as f32 + 0.5;
                    let v = if bottom { cell - 1 - y } else { y } as f32 + 0.5;
                    let distance = outside(u, v, radius);
                    let at = |half: i32| {
                        let x = x + cell * (half + i32::from(right));
                        let y = y + if bottom { cell } else { 0 };
                        ((y * cell * 4 + x) * 4) as usize
                    };
                    // Under the soft edge too, so what shows through it is already shaded.
                    if self.look.shadow && radius > 0. && distance > -1.5 {
                        let shade = shadow(&self.look, bottom, u, v) * hole.covers(bottom, u, v);
                        out[at(0) + 3] = (shade * 255.).round() as u8;
                    }
                    let covered =
                        (0.5 - distance).clamp(0., 1.) * (0.5 + distance + border).clamp(0., 1.);
                    let alpha = BORDER_ALPHA * covered;
                    let value = (BORDER_LEVEL * alpha * 255.).round() as u8;
                    out[at(2)..at(2) + 4].copy_from_slice(&[
                        value,
                        value,
                        value,
                        (alpha * 255.).round() as u8,
                    ]);
                }
            }
        }
        out
    }
}

/// Signed distance from a corner's outline, positive in the cut; `u` and `v` are from its two edges.
fn outside(u: f32, v: f32, radius: f32) -> f32 {
    if u < radius && v < radius {
        (radius - u).hypot(radius - v) - radius
    } else {
        -u.min(v)
    }
}

/// The part of the client the system's shadow leaves out: its frame with the corner DWM gives it, less
/// the two px the shadow reaches under it. The frame stands out of the client by its border, except at
/// the top.
struct Hole {
    side: f32,
    top: f32,
    radius: f32,
}

impl Hole {
    fn of(look: &CornerLook, border: f32) -> Self {
        let under = 2. * look.scale;
        Self {
            side: (under - border).max(0.),
            top: under,
            // A little sharper than the frame's corner moved in by as much, as measured.
            radius: (look.frame.radius() * look.scale - 1.13 * under).max(0.),
        }
    }

    /// How much of the pixel at `u`, `v` from a corner's edges is in it.
    fn covers(&self, bottom: bool, u: f32, v: f32) -> f32 {
        let v = v - if bottom { self.side } else { self.top };
        (0.5 - outside(u - self.side, v, self.radius)).clamp(0., 1.)
    }
}

/// CSS px over which the shadow goes from the corner's value to the edge's.
const SHADOW_RAMP: f32 = 10.;

fn shadow(look: &CornerLook, bottom: bool, u: f32, v: f32) -> f32 {
    // The system shadow's alpha at a window's edges: at the corner, and along the side and the top or
    // bottom edge past it. Read off Windows 11; near a corner it does not depend on the window's size.
    let [corner, side, level] = match (look.dark, look.active, bottom) {
        (true, true, false) => [0.13, 0.235, 0.205],
        (true, true, true) => [0.39, 0.4, 0.49],
        (true, false, false) => [0.075, 0.185, 0.14],
        (true, false, true) => [0.27, 0.31, 0.38],
        (false, true, false) => [0.045, 0.1, 0.085],
        (false, true, true) => [0.165, 0.19, 0.25],
        (false, false, false) => [0.03, 0.078, 0.057],
        (false, false, true) => [0.11, 0.14, 0.185],
    };
    let ramp = |d: f32| {
        let t = (d / (SHADOW_RAMP * look.scale)).clamp(0., 1.);
        t * (2. - t)
    };
    let (along, down) = (ramp(u), ramp(v));
    corner
        + (level - corner) * along * (1. - down / 2.)
        + (side - corner) * down * (1. - along / 2.)
}

/// The system's own thin border, the same for an active and an inactive window and in both themes.
const BORDER_LEVEL: f32 = 0.46;
const BORDER_ALPHA: f32 = 0.4;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    const LOOK: CornerLook = CornerLook {
        scale: 1.5,
        active: true,
        dark: true,
        shadow: true,
        frame: FrameCorner::Round,
    };

    fn frame(radius: f32) -> CornerFrame {
        CornerFrame::new((600, 400), Corners::all(px(radius)), LOOK).unwrap()
    }

    /// Alpha of the notch (`half` 0) or the border (1) at a corner, by the distance from its edges.
    fn alpha(frame: &CornerFrame, half: i32, corner: usize, u: i32, v: i32) -> u8 {
        let cell = frame.cell();
        let (right, bottom) = (corner == 1 || corner == 2, corner >= 2);
        let x = half * 2 * cell + if right { 2 * cell - 1 - u } else { u };
        let y = if bottom { 2 * cell - 1 - v } else { v };
        frame.pixels()[((y * cell * 4 + x) * 4 + 3) as usize]
    }

    #[test]
    fn a_radius_is_in_device_px_and_fits_the_window() {
        assert_eq!(frame(20.).radii, [30.; 4]);
        assert_eq!(frame(0.1).radii, [1.; 4]);
        // The corners' squares meet in the middle and do not overlap.
        let round = frame(1000.);
        assert_eq!((round.radii, round.cell()), ([199.; 4], 200));
        assert_eq!(
            CornerFrame::new((600, 400), Corners::all(px(0.)), LOOK),
            None
        );
        assert_eq!(CornerFrame::new((0, 0), Corners::all(px(20.)), LOOK), None);
    }

    #[test]
    fn only_the_cut_belongs_to_the_frame() {
        let frame = frame(20.);
        assert_eq!(frame.cut_at(2, 2), Some(0));
        assert_eq!(frame.cut_at(597, 2), Some(1));
        assert_eq!(frame.cut_at(597, 397), Some(2));
        assert_eq!(frame.cut_at(2, 397), Some(3));
        for (x, y) in [(10, 10), (300, 0), (0, 200), (300, 200), (-1, -1), (600, 0)] {
            assert_eq!(frame.cut_at(x, y), None, "{x}, {y}");
        }
    }

    #[test]
    fn a_cut_corner_resizes_the_window_it_belongs_to() {
        let state = CornerState::default();
        assert_eq!(state.hit(POINT { x: 2, y: 2 }, true), None);
        state.frame.set(Some(frame(20.)));
        assert_eq!(state.hit(POINT { x: 2, y: 2 }, true), Some(HTTOPLEFT));
        assert_eq!(
            state.hit(POINT { x: 597, y: 397 }, true),
            Some(HTBOTTOMRIGHT)
        );
        assert_eq!(state.hit(POINT { x: 2, y: 2 }, false), Some(HTBORDER));
        assert_eq!(state.hit(POINT { x: 300, y: 200 }, true), None);
    }

    #[test]
    fn a_point_in_the_cut_is_outside_the_page() {
        let state = CornerState::default();
        let at = |x, y| {
            let point = state.for_page(POINT { x, y });
            (point.x, point.y)
        };
        assert_eq!(at(2, 2), (2, 2));
        state.frame.set(Some(frame(20.)));
        assert_eq!(at(2, 2), (-1, -1));
        assert_eq!(at(597, 2), (600, -1));
        assert_eq!(at(597, 397), (600, 400));
        assert_eq!(at(2, 397), (-1, 400));
        assert_eq!(at(300, 200), (300, 200));
    }

    #[test]
    fn the_shadow_fills_the_notch_and_nothing_else() {
        let frame = frame(26.);
        for corner in 0..4 {
            assert!(alpha(&frame, 0, corner, 6, 6) > 0);
            // The system draws its own at the very corner, and the page covers the rest.
            assert_eq!(alpha(&frame, 0, corner, 0, 0), 0);
            assert_eq!(alpha(&frame, 0, corner, 25, 25), 0);
        }
        assert!(alpha(&frame, 0, 2, 6, 6) > alpha(&frame, 0, 0, 6, 6));
        let off = CornerFrame {
            look: CornerLook {
                shadow: false,
                ..LOOK
            },
            ..frame
        };
        assert_eq!(alpha(&off, 0, 2, 6, 6), 0);
    }

    #[test]
    fn the_border_runs_along_the_outline() {
        let frame = frame(26.);
        let last = frame.cell() - 1;
        let full = (BORDER_ALPHA * 255.).round() as u8;
        for corner in 0..4 {
            assert_eq!(alpha(&frame, 1, corner, last, 0), full);
            assert_eq!(alpha(&frame, 1, corner, 0, last), full);
            assert_eq!(alpha(&frame, 1, corner, last, 2), 0);
            assert_eq!(alpha(&frame, 1, corner, 0, 0), 0);
            assert!(alpha(&frame, 1, corner, 12, 12) > 0);
        }
    }

    #[test]
    fn the_frame_keeps_the_largest_corner_inside_the_cut() {
        for (radius, corner) in [
            (1., FrameCorner::Square),
            (4., FrameCorner::Small),
            (7.9, FrameCorner::Small),
            (8., FrameCorner::Round),
            (26., FrameCorner::Round),
        ] {
            assert_eq!(frame_corner(radius), corner);
        }
    }
}
