//! vue-native fork: whether a window can be seen. DirectComposition takes the presents of a window
//! others cover as it does any, so nothing a present returns tells.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetWindowRgnBox, HDC, HMONITOR};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GetLayeredWindowAttributes, GetWindow, GetWindowLongW, GetWindowRect,
    IsWindowVisible, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};

use crate::window::is_window_presentable;

/// Past this many uncovered pieces the answer is "not covered": a pathological
/// tiling must not make the walk expensive, and drawing is the safe default.
const MAX_PIECES: usize = 256;

type Rect = (i32, i32, i32, i32);

fn empty(r: Rect) -> bool {
    r.0 >= r.2 || r.1 >= r.3
}

fn intersect(a: Rect, b: Rect) -> Rect {
    (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3))
}

fn subtract(r: Rect, cut: Rect, out: &mut Vec<Rect>) {
    let i = intersect(r, cut);
    if empty(i) {
        out.push(r);
        return;
    }
    for piece in [
        (r.0, r.1, r.2, i.1),
        (r.0, i.3, r.2, r.3),
        (r.0, i.1, i.0, i.3),
        (i.2, i.1, r.2, i.3),
    ] {
        if !empty(piece) {
            out.push(piece);
        }
    }
}

fn covered_by(target: Rect, displays: &[Rect], above: impl IntoIterator<Item = Rect>) -> bool {
    let mut visible: Vec<Rect> = displays
        .iter()
        .map(|&d| intersect(target, d))
        .filter(|&r| !empty(r))
        .collect();
    if visible.is_empty() {
        return true;
    }
    let mut next = Vec::new();
    for cut in above {
        next.clear();
        for &r in &visible {
            subtract(r, cut, &mut next);
        }
        std::mem::swap(&mut visible, &mut next);
        if visible.is_empty() {
            return true;
        }
        if visible.len() > MAX_PIECES {
            return false;
        }
    }
    false
}

/// The rect DWM draws: `GetWindowRect` includes the invisible resize
/// borders, which would cover a strip of whatever is beside the window.
fn bounds(h: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    let dwm = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if dwm.is_err() {
        unsafe { GetWindowRect(h, &mut r) }.ok()?;
    }
    Some((r.left, r.top, r.right, r.bottom))
}

fn opaque(h: HWND) -> bool {
    if !is_window_presentable(h) {
        return false;
    }
    let ex = unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32;
    if ex & WS_EX_TRANSPARENT.0 != 0 {
        return false;
    }
    if ex & WS_EX_LAYERED.0 != 0 {
        let mut key = COLORREF(0);
        let mut alpha = 0u8;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        // Fails for a window that draws with per-pixel alpha
        // (`UpdateLayeredWindow`): it may be transparent anywhere.
        let ok = unsafe {
            GetLayeredWindowAttributes(h, Some(&mut key), Some(&mut alpha), Some(&mut flags))
        };
        if ok.is_err()
            || flags.0 & LWA_COLORKEY.0 != 0
            || (flags.0 & LWA_ALPHA.0 != 0 && alpha != 255)
        {
            return false;
        }
    }
    let mut rgn = RECT::default();
    if unsafe { GetWindowRgnBox(h, &mut rgn) }.0 != 0 {
        return false;
    }
    true
}

fn displays() -> Vec<Rect> {
    unsafe extern "system" fn each(
        _: HMONITOR,
        _: HDC,
        r: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<Rect>) };
        let r = unsafe { *r };
        out.push((r.left, r.top, r.right, r.bottom));
        true.into()
    }
    let mut out: Vec<Rect> = Vec::new();
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(each),
            LPARAM(&mut out as *mut Vec<Rect> as isize),
        )
    };
    out
}

/// The windows over `h`, nearest first. The order can change under the walk, which must still end.
fn above(h: HWND) -> impl Iterator<Item = HWND> {
    // SAFETY: any window handle, live or not.
    let over = |h: &HWND| unsafe { GetWindow(*h, GW_HWNDPREV) }.ok();
    std::iter::successors(over(&h), over).take(4096)
}

/// Whether the windows above it hide all of the window.
pub fn window_covered(raw: isize) -> bool {
    let h = HWND(raw as *mut _);
    let Some(target) = bounds(h) else {
        return false;
    };
    let above = above(h).filter(|&h| opaque(h)).filter_map(bounds);
    covered_by(target, &displays(), above)
}

/// [`window_covered`], or minimized, hidden or cloaked.
pub fn window_unseen(raw: isize) -> bool {
    !is_window_presentable(HWND(raw as *mut _)) || window_covered(raw)
}

/// How long an answer stands while nothing [`placement`] tells of changed: a window can become
/// opaque or uncloaked in place.
const RECHECK: Duration = Duration::from_millis(100);

/// The place of a window and of the visible ones above it.
fn placement(h: HWND) -> u64 {
    let mut hasher = DefaultHasher::new();
    for h in std::iter::once(h).chain(above(h)) {
        let mut r = RECT::default();
        // SAFETY: any window handle, live or not, and a rect to fill.
        if unsafe { IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok() } {
            (h.0 as isize, r.left, r.top, r.right, r.bottom).hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Whether a window can be seen, asked once a refresh.
#[derive(Default)]
pub(crate) struct Sight {
    last: Option<(Instant, u64, bool)>,
}

impl Sight {
    /// Whether `hwnd` is seen now and was when last asked.
    pub(crate) fn seen(&mut self, hwnd: isize) -> bool {
        let own = HWND(hwnd as *mut _);
        if !is_window_presentable(own) {
            self.last = Some((Instant::now(), 0, false));
            return false;
        }
        let placement = placement(own);
        if let Some((at, then, seen)) = self.last
            && then == placement
            && at.elapsed() < RECHECK
        {
            return seen;
        }
        let seen = !window_unseen(hwnd);
        let before = self.last.replace((Instant::now(), placement, seen));
        seen && before.is_none_or(|(_, _, seen)| seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = (0, 0, 1920, 1080);

    #[test]
    fn a_window_under_a_bigger_one_is_covered() {
        assert!(covered_by(
            (100, 100, 900, 700),
            &[SCREEN],
            [(0, 0, 1920, 1040)]
        ));
    }

    #[test]
    fn a_sliver_left_uncovered_is_enough_to_draw() {
        assert!(!covered_by(
            (100, 100, 900, 700),
            &[SCREEN],
            [(101, 100, 900, 700)]
        ));
        assert!(!covered_by(
            (100, 100, 900, 700),
            &[SCREEN],
            [(100, 100, 900, 699)]
        ));
    }

    #[test]
    fn several_windows_can_cover_it_together() {
        let target = (0, 0, 1000, 1000);
        let halves = [
            (0, 0, 500, 1000),
            (500, 0, 1000, 600),
            (400, 500, 1200, 1100),
        ];
        assert!(covered_by(target, &[SCREEN], halves));
        assert!(!covered_by(target, &[SCREEN], halves[..2].iter().copied()));
    }

    #[test]
    fn no_windows_above_leaves_it_visible() {
        assert!(!covered_by((100, 100, 900, 700), &[SCREEN], []));
    }

    #[test]
    fn only_the_part_on_a_display_counts() {
        let target = (1500, 100, 2300, 700);
        assert!(covered_by(target, &[SCREEN], [(1400, 0, 1920, 1080)]));
        assert!(!covered_by(
            target,
            &[SCREEN, (1920, 0, 3840, 1080)],
            [(1400, 0, 1920, 1080)]
        ));
        assert!(covered_by((-3000, 0, -2000, 500), &[SCREEN], []));
    }

    #[test]
    fn subtraction_leaves_the_ring_around_a_hole() {
        let mut out = Vec::new();
        subtract((0, 0, 10, 10), (3, 3, 6, 6), &mut out);
        let area: i32 = out.iter().map(|r| (r.2 - r.0) * (r.3 - r.1)).sum();
        assert_eq!(area, 100 - 9);
        for (i, a) in out.iter().enumerate() {
            for b in &out[i + 1..] {
                assert!(empty(intersect(*a, *b)), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn a_pathological_tiling_gives_up_and_draws() {
        let cuts = (0..40)
            .flat_map(|y| (0..40).map(move |x| (x * 20 + 5, y * 20 + 5, x * 20 + 6, y * 20 + 6)));
        assert!(!covered_by((0, 0, 800, 800), &[SCREEN], cuts));
    }
}
