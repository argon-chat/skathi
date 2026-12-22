//! vue-native fork: pointer lock. The cursor is hidden, clipped to the client area and put back
//! at its centre after every move, so motion never stops at a screen edge. Moves report the
//! cursor's (accelerated) displacement from the centre; unadjusted moves report raw input
//! (`WM_INPUT`) counts instead.

use std::cell::Cell;

use gpui::{Pixels, Point, PointerLockError, point, px};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::ClientToScreen,
    UI::{Input::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy)]
struct Held {
    hwnd: HWND,
    unadjusted: bool,
    /// Raw input arrives, for unadjusted moves or [`Motion::device`].
    raw: bool,
    /// Screen pixels: where the cursor goes back to on release.
    restore: POINT,
    /// Screen pixels: where the cursor is held.
    center: POINT,
    /// Raw input came with absolute positions (a remote session, a pen): measure the cursor instead.
    raw_absolute: bool,
}

/// What one message moved the locked pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Motion {
    /// The device's own motion, while it was asked for: raw counts, or the cursor's displacement
    /// in physical pixels where there are none.
    pub(crate) device: Option<Point<f32>>,
    /// [`PointerLock::take_motion`] has motion for a mouse move.
    pub(crate) moved: bool,
}

#[derive(Default)]
pub(crate) struct PointerLock {
    held: Cell<Option<Held>>,
    want_raw: Cell<bool>,
    motion: Cell<Option<Point<Pixels>>>,
}

impl PointerLock {
    pub(crate) fn lock(&self, hwnd: HWND, unadjusted: bool) -> Result<(), PointerLockError> {
        self.unlock();
        if unsafe { GetForegroundWindow() } != hwnd {
            return Err(PointerLockError::Refused);
        }
        let mut restore = POINT::default();
        unsafe { GetCursorPos(&mut restore) }.map_err(|_| PointerLockError::Refused)?;
        let raw = (unadjusted || self.want_raw.get()) && register_raw_mouse(Some(hwnd)).is_ok();
        if unadjusted && !raw {
            return Err(PointerLockError::Refused);
        }
        let Some(center) = hold(hwnd) else {
            if raw {
                register_raw_mouse(None).ok();
            }
            return Err(PointerLockError::Refused);
        };
        self.held.set(Some(Held {
            hwnd,
            unadjusted,
            raw,
            restore,
            center,
            raw_absolute: false,
        }));
        self.motion.set(None);
        unsafe { SetCursor(None) };
        Ok(())
    }

    pub(crate) fn want_raw(&self, on: bool) {
        if self.want_raw.replace(on) == on {
            return;
        }
        if let Some(mut held) = self.held.get()
            && !held.unadjusted
            && held.raw != on
        {
            held.raw = register_raw_mouse(on.then_some(held.hwnd)).is_ok() && on;
            held.raw_absolute = false;
            self.held.set(Some(held));
        }
    }

    pub(crate) fn unlock(&self) {
        let Some(held) = self.held.take() else {
            return;
        };
        self.motion.set(None);
        unsafe {
            ClipCursor(None).ok();
            if held.raw {
                register_raw_mouse(None).ok();
            }
            SetCursorPos(held.restore.x, held.restore.y).ok();
        }
    }

    pub(crate) fn is_locked(&self) -> bool {
        self.held.get().is_some()
    }

    pub(crate) fn take_motion(&self) -> Option<Point<Pixels>> {
        self.motion.take()
    }

    /// The client area moved or changed size: clip to where it is now.
    pub(crate) fn follow_window(&self) {
        let Some(mut held) = self.held.get() else {
            return;
        };
        match hold(held.hwnd) {
            Some(center) => {
                held.center = center;
                self.held.set(Some(held));
            }
            None => self.unlock(),
        }
    }

    /// A `WM_MOUSEMOVE`: `None` when not locked. The cursor is read now rather than from the
    /// message, so no motion since is lost to the recentring.
    pub(crate) fn on_mouse_move(&self, scale: f32) -> Option<Motion> {
        let held = self.held.get()?;
        let mut at = POINT::default();
        if unsafe { GetCursorPos(&mut at) }.is_err() {
            return Some(Motion::default());
        }
        let (dx, dy) = (at.x - held.center.x, at.y - held.center.y);
        if dx == 0 && dy == 0 {
            return Some(Motion::default());
        }
        unsafe { SetCursorPos(held.center.x, held.center.y) }.ok();
        let counts = held.raw && !held.raw_absolute;
        let moved = !(held.unadjusted && counts);
        if moved {
            self.add_motion(point(px(dx as f32 / scale), px(dy as f32 / scale)));
        }
        Some(Motion {
            device: (self.want_raw.get() && !counts).then(|| point(dx as f32, dy as f32)),
            moved,
        })
    }

    /// A `WM_INPUT`.
    pub(crate) fn on_raw_input(&self, lparam: LPARAM) -> Motion {
        if !self.held.get().is_some_and(|held| held.raw) {
            return Motion::default();
        }
        let mut raw = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        // SAFETY: `raw` is a RAWINPUT of `size` bytes; a mouse record fits in one.
        let read = unsafe {
            GetRawInputData(
                HRAWINPUT(lparam.0 as _),
                RID_INPUT,
                Some(&mut raw as *mut RAWINPUT as *mut _),
                &mut size,
                std::mem::size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
            return Motion::default();
        }
        // SAFETY: the header says this record is a mouse's.
        self.on_mouse_report(unsafe { raw.data.mouse })
    }

    fn on_mouse_report(&self, mouse: RAWMOUSE) -> Motion {
        let Some(mut held) = self.held.get() else {
            return Motion::default();
        };
        let absolute = mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0;
        // A click or a wheel turn may come without motion, and says nothing about how motion does.
        if !absolute && mouse.lLastX == 0 && mouse.lLastY == 0 {
            return Motion::default();
        }
        held.raw_absolute = absolute;
        self.held.set(Some(held));
        if absolute {
            return Motion::default();
        }
        let counts = point(mouse.lLastX as f32, mouse.lLastY as f32);
        if held.unadjusted {
            self.add_motion(counts.map(px));
        }
        Motion {
            device: self.want_raw.get().then_some(counts),
            moved: held.unadjusted,
        }
    }

    fn add_motion(&self, by: Point<Pixels>) {
        let sum = self.motion.get().map_or(by, |m| m + by);
        self.motion.set(Some(sum));
    }
}

/// Clips the cursor to the client area and puts it at the centre; `None` when there is no area
/// (minimized) or the system refused.
fn hold(hwnd: HWND) -> Option<POINT> {
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect) }.ok()?;
    let mut top_left = POINT {
        x: rect.left,
        y: rect.top,
    };
    let mut bottom_right = POINT {
        x: rect.right,
        y: rect.bottom,
    };
    unsafe {
        if !ClientToScreen(hwnd, &mut top_left).as_bool()
            || !ClientToScreen(hwnd, &mut bottom_right).as_bool()
        {
            return None;
        }
    }
    if bottom_right.x <= top_left.x || bottom_right.y <= top_left.y {
        return None;
    }
    let clip = RECT {
        left: top_left.x,
        top: top_left.y,
        right: bottom_right.x,
        bottom: bottom_right.y,
    };
    unsafe { ClipCursor(Some(&clip)) }.ok()?;
    let center = POINT {
        x: (top_left.x + bottom_right.x) / 2,
        y: (top_left.y + bottom_right.y) / 2,
    };
    unsafe { SetCursorPos(center.x, center.y) }.ok()?;
    Some(center)
}

/// Raw mouse input for `hwnd` while it is the foreground window; `None` stops it.
fn register_raw_mouse(hwnd: Option<HWND>) -> windows::core::Result<()> {
    let device = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x02,
        dwFlags: if hwnd.is_some() {
            RAWINPUTDEVICE_FLAGS(0)
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: hwnd.unwrap_or_default(),
    };
    unsafe { RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(flags: MOUSE_STATE, x: i32) -> RAWMOUSE {
        RAWMOUSE {
            usFlags: flags,
            lLastX: x,
            ..Default::default()
        }
    }

    #[test]
    fn only_a_report_with_motion_says_that_motion_is_relative() {
        let lock = PointerLock::default();
        lock.held.set(Some(Held {
            hwnd: HWND::default(),
            unadjusted: true,
            raw: true,
            restore: POINT::default(),
            center: POINT::default(),
            raw_absolute: false,
        }));
        let absolute = || lock.held.get().unwrap().raw_absolute;
        lock.on_mouse_report(report(MOUSE_MOVE_ABSOLUTE, 9));
        assert!(absolute());
        lock.on_mouse_report(report(MOUSE_MOVE_RELATIVE, 0));
        assert!(absolute(), "a click");
        assert!(lock.on_mouse_report(report(MOUSE_MOVE_RELATIVE, 3)).moved);
        assert!(!absolute());
    }
}
