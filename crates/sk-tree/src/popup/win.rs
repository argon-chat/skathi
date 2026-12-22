//! Windows: an owned, never-activated window placed in device px on the monitor's work area.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{px, App, Bounds, Pixels, Window};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_NONE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    DWMWCP_ROUNDSMALL, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GetWindow, GetWindowLongPtrW, GetWindowRect, IsWindow,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, GWLP_HWNDPARENT, GWLP_WNDPROC, GWL_EXSTYLE,
    GWL_STYLE, GW_HWNDPREV, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, MA_NOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SWP_SHOWWINDOW,
    WM_MOUSEACTIVATE, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WNDPROC,
    WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_POPUP,
};

use crate::windows::Rect;

#[derive(Clone, PartialEq)]
pub(super) struct Place {
    /// The window's frame, device px.
    spot: [i32; 4],
    inset: i32,
    owner: isize,
    pub(super) pointer: gpui::PointerControl,
    /// The monitor's origin, device px.
    monitor: (f32, f32),
    scale: f32,
}

#[derive(Clone)]
pub(super) struct Native(HWND);

pub(super) fn locate(
    window: &Window,
    rect: Rect,
    gap: f32,
    size: (f32, f32),
    margin: f32,
    placement: super::Placement,
) -> Result<(Place, Option<Rect>), &'static str> {
    let owner = hwnd(window).ok_or("the window has no HWND")?;
    let (anchor, monitor) = anchor(owner, window.vn_display_scale_factor(), rect)
        .ok_or("no monitor under the anchor")?;
    let s = monitor.scale;
    let spot = super::frame_in(placement, anchor, monitor.work, gap, size, margin, s);
    let bounds = super::in_owner(spot, rect, anchor, window.vn_display_scale_factor());
    Ok((
        Place {
            spot,
            inset: (margin * s).round() as i32,
            owner: owner.0 as isize,
            pointer: window.vn_pointer_control().clone(),
            monitor: (monitor.bounds.0, monitor.bounds.1),
            scale: s,
        },
        Some(bounds),
    ))
}

pub(super) fn room(window: &Window, rect: Rect, gap: f32) -> Option<f32> {
    let owner = hwnd(window)?;
    let (r, m) = anchor(owner, window.vn_display_scale_factor(), rect)?;
    Some(super::room_in(r, m.work, gap, m.scale))
}

pub(super) fn options(
    place: &Place,
    _owner: gpui::AnyWindowHandle,
    cx: &App,
) -> (Bounds<Pixels>, gpui::WindowKind, Option<gpui::DisplayId>) {
    let s = place.scale;
    let [x, y, w, h] = place.spot.map(|v| v as f32 / s);
    let display = cx
        .displays()
        .into_iter()
        .find(|d| {
            let o = d.bounds().origin;
            (f32::from(o.x) - place.monitor.0 / s).abs() < 1.0
                && (f32::from(o.y) - place.monitor.1 / s).abs() < 1.0
        })
        .map(|d| d.id());
    (
        Bounds {
            origin: gpui::point(px(x), px(y)),
            size: gpui::size(px(w), px(h)),
        },
        gpui::WindowKind::PopUp,
        display,
    )
}

pub(super) fn attach(
    popup: &mut Window,
    place: &Place,
    menu: bool,
) -> Result<Native, &'static str> {
    let hwnd = hwnd(popup).ok_or("the popup window has no HWND")?;
    let owner = HWND(place.owner as *mut core::ffi::c_void);
    popup.vn_share_pointer(&place.pointer);
    configure(hwnd, owner);
    if !menu {
        set_frame_corner(popup, crate::context_menu::WindowCorner::None);
    }
    if menu {
        cloak(hwnd, true);
    }
    position(hwnd, place.spot, place.inset, Some(owner));
    if menu {
        begin_menu_hover(crate::windows::key(popup), place);
    }
    Ok(Native(hwnd))
}

pub(super) fn begin_menu_hover(key: crate::windows::WinKey, place: &Place) {
    if place.pointer.driven() {
        crate::pointer::begin_menu_hover(key, gpui::point(px(-1.), px(-1.)));
        return;
    }
    let mut cursor = POINT::default();
    // The popup has no non-client frame. Sample the desktop pointer after placement:
    // reusing an HWND changes the meaning of its cached client coordinates.
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor) }.is_ok() {
        let x = (cursor.x - place.spot[0]) as f32 / place.scale;
        let y = (cursor.y - place.spot[1]) as f32 / place.scale;
        crate::pointer::begin_menu_hover(key, gpui::point(px(x), px(y)));
    }
}

pub(super) fn same_display(from: &Place, to: &Place) -> bool {
    from.owner == to.owner && from.monitor == to.monitor && from.scale == to.scale
}

pub(super) fn hide(native: &Native) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    unsafe {
        if GetCapture() == native.0 {
            let _ = ReleaseCapture();
        }
        let _ = ShowWindow(native.0, SW_HIDE);
    }
}

pub(super) fn prepare(native: &Native, place: &Place) {
    use windows::Win32::UI::WindowsAndMessaging::WM_PAINT;
    cloak(native.0, true);
    position(native.0, place.spot, place.inset, None);
    unsafe {
        SendMessageW(native.0, WM_PAINT, None, None);
    }
}

pub(super) fn reveal(native: &Native, place: &Place) {
    position(
        native.0,
        place.spot,
        place.inset,
        Some(HWND(place.owner as *mut _)),
    );
}

/// Uncloaks the menu `generation` of `window`, marks it revealed and hides the submenus it
/// replaces (in one turn, so they change on one refresh) once the window has presented a frame of
/// it at its place's size since `since` frames, and DWM has composed that frame.
pub(super) fn reveal_after_present(
    window: &mut Window,
    _cx: &mut App,
    generation: u64,
    since: u64,
) {
    let handle = Window::window_handle(window);
    let current = super::HOSTS.with_borrow(|hosts| {
        let host = hosts
            .iter()
            .find(|h| h.handle == handle && h.generation == generation)?;
        let super::Slot::Menu(root) = host.slot else {
            return None;
        };
        Some((host.place.spot, root, host.owner))
    });
    let Some(([.., w, h], root, owner)) = current else {
        return;
    };
    let size = window
        .viewport_size()
        .to_device_pixels(window.vn_display_scale_factor());
    let drawn = Drawn {
        submitted: window.vn_frames_submitted(),
        client: (size.width.0, size.height.0),
        root: crate::windows::root_of(crate::windows::key(window)),
    };
    if !drawn.shows(since, (w, h), root) {
        window.refresh();
        window.on_next_frame(move |window, cx| {
            reveal_after_present(window, cx, generation, since);
        });
        return;
    }
    // A presented frame is not composed yet: uncloaked in this turn, DWM can show the window's
    // bare system backdrop for a refresh or more before the menu. A reused window was shown in
    // this turn (`warm::show`), and uncloaked a frame later its first composition can have the
    // backdrop unblurred, so it waits one more.
    let frames = if generation == 0 { 1 } else { 2 };
    uncloak_after(window, frames, generation, owner);
}

fn uncloak_after(window: &mut Window, frames: u32, generation: u64, owner: crate::windows::WinKey) {
    let handle = Window::window_handle(window);
    window.on_next_frame(move |window, cx| {
        if frames > 1 {
            return uncloak_after(window, frames - 1, generation, owner);
        }
        let shown = super::HOSTS.with_borrow_mut(|hosts| {
            let host = hosts
                .iter_mut()
                .find(|h| h.handle == handle && h.generation == generation)?;
            host.revealed = true;
            Some(host.native.0)
        });
        // Closed or reused since: its next menu's reveal uncloaks it.
        let Some(hwnd) = shown else { return };
        cloak(hwnd, false);
        super::warm::left(&[owner], cx);
    });
}

/// Keeps a menu window out of the composition (`on`) while it is shown, so DWM shows none of it,
/// its system backdrop included, before it has drawn.
fn cloak(hwnd: HWND, on: bool) {
    let value = windows::core::BOOL::from(on);
    // SAFETY: hwnd is a live window of this thread and value has the attribute's type.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            (&raw const value).cast(),
            std::mem::size_of_val(&value) as u32,
        );
    }
}

/// What a popup window has drawn so far.
struct Drawn {
    /// Frames presented, counting from its creation.
    submitted: u64,
    /// Its client size, device px.
    client: (i32, i32),
    /// The element its frames paint.
    root: u32,
}

impl Drawn {
    /// A frame of menu `root` at `size` (device px) presented after the first `since` frames. gpui
    /// keeps the client size in logical px, so the round trip may be a pixel off.
    fn shows(&self, since: u64, (w, h): (i32, i32), root: u32) -> bool {
        self.submitted > since
            && (self.client.0 - w).abs() <= 1
            && (self.client.1 - h).abs() <= 1
            && self.root == root
    }
}

/// A replaced submenu still on screen: presses and hovers go to the window under it.
pub(super) fn ignore_input(native: &Native) {
    PROCS.with(|p| {
        if let Some(e) = p.borrow_mut().get_mut(&(native.0 .0 as isize)) {
            e.2 = true;
        }
    });
}

pub(super) fn alive(native: &Native) -> bool {
    // SAFETY: only reads whether the handle names a window.
    unsafe { IsWindow(Some(native.0)) }.as_bool()
}

pub(crate) fn set_window_corner(window: &mut Window, corner: crate::context_menu::WindowCorner) {
    window.set_client_corner_radii(gpui::Corners::all(px(match corner {
        crate::context_menu::WindowCorner::Radius(radius) => radius as f32,
        _ => 0.,
    })));
    set_frame_corner(window, corner);
}

/// The frame's own corner, or `None` for a radius, which sets it with the cut.
fn frame_corner(corner: crate::context_menu::WindowCorner) -> Option<DWM_WINDOW_CORNER_PREFERENCE> {
    use crate::context_menu::WindowCorner;
    Some(match corner {
        WindowCorner::System => DWMWCP_DEFAULT,
        WindowCorner::None => DWMWCP_DONOTROUND,
        WindowCorner::Small => DWMWCP_ROUNDSMALL,
        WindowCorner::Round => DWMWCP_ROUND,
        // As `set_window_corner` passes it on: a tiny one is 0 there, and cuts nothing.
        WindowCorner::Radius(radius) if radius as f32 > 0. => return None,
        WindowCorner::Radius(_) => DWMWCP_DONOTROUND,
    })
}

fn set_frame_corner(window: &Window, corner: crate::context_menu::WindowCorner) {
    let (Some(hwnd), Some(value)) = (hwnd(window), frame_corner(corner)) else {
        return;
    };
    // SAFETY: hwnd belongs to this live window and value has the DWM attribute's type.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const value).cast(),
            std::mem::size_of_val(&value) as u32,
        );
    }
}

pub(super) fn style(window: &Window, style: crate::context_menu::MenuStyle) {
    set_frame_corner(window, style.corner);
}

pub(super) fn update(
    native: &Native,
    from: &Place,
    to: &Place,
    _popup: gpui::AnyWindowHandle,
    _cx: &mut App,
) -> bool {
    if from.spot != to.spot {
        position(native.0, to.spot, to.inset, None);
    }
    true
}

fn hwnd(window: &Window) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

struct Monitor {
    /// The work area, device px.
    work: Rect,
    bounds: Rect,
    scale: f32,
}

/// `r` (client px of `owner`) on the screen in device px, and the monitor it is on.
fn anchor(owner: HWND, scale: f32, r: Rect) -> Option<(Rect, Monitor)> {
    let mut p = POINT {
        x: (r.0 * scale).round() as i32,
        y: (r.1 * scale).round() as i32,
    };
    unsafe { ClientToScreen(owner, &mut p) }.ok().ok()?;
    let (w, h) = (r.2 * scale, r.3 * scale);
    let rect = RECT {
        left: p.x,
        top: p.y,
        right: p.x + w.round() as i32,
        bottom: p.y + h.round() as i32,
    };
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.ok().ok()?;
    let (mut dx, mut dy) = (96u32, 96u32);
    let dpi = match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } {
        Ok(()) => dx,
        Err(_) => 96,
    };
    let of = |r: RECT| {
        (
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
        )
    };
    Some((
        (p.x as f32, p.y as f32, w, h),
        Monitor {
            work: of(info.rcWork),
            bounds: of(info.rcMonitor),
            scale: dpi as f32 / 96.0,
        },
    ))
}

thread_local! {
    /// A popup window's own procedure, how far in its content starts, device px, and whether it
    /// lets input through (`ignore_input`).
    static PROCS: RefCell<HashMap<isize, (isize, i32, bool)>> = RefCell::new(HashMap::new());
}

/// Owned by `owner` (above it, gone with it) and never activated, so `owner` keeps the
/// keyboard and looks active.
fn configure(popup: HWND, owner: HWND) {
    // SAFETY: both are live windows of this thread; the replaced procedure is kept and called.
    unsafe {
        SetWindowLongPtrW(popup, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS).0 as isize);
        let ex = GetWindowLongPtrW(popup, GWL_EXSTYLE);
        SetWindowLongPtrW(popup, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
        SetWindowLongPtrW(popup, GWLP_HWNDPARENT, owner.0 as isize);
        let previous = SetWindowLongPtrW(popup, GWLP_WNDPROC, procedure as *const () as isize);
        PROCS.with(|p| {
            p.borrow_mut()
                .insert(popup.0 as isize, (previous, 0, false))
        });
        let border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            popup,
            DWMWA_BORDER_COLOR,
            (&raw const border).cast(),
            std::mem::size_of_val(&border) as u32,
        );
        SendMessageW(popup, WM_NCACTIVATE, Some(WPARAM(1)), Some(LPARAM(0)));
    }
}

/// Moves `popup`; with `owner`, also shows it right above `owner` in the z-order.
fn position(popup: HWND, [x, y, w, h]: [i32; 4], inset: i32, owner: Option<HWND>) {
    PROCS.with(|p| {
        if let Some(e) = p.borrow_mut().get_mut(&(popup.0 as isize)) {
            e.1 = inset;
            // Shown for a menu of its own again.
            if owner.is_some() {
                e.2 = false;
            }
        }
    });
    let (after, flags) = match owner {
        Some(owner) => {
            let topmost =
                |w| unsafe { GetWindowLongPtrW(w, GWL_EXSTYLE) } & WS_EX_TOPMOST.0 as isize != 0;
            let owner_topmost = topmost(owner);
            let over = unsafe { GetWindow(owner, GW_HWNDPREV) }.ok();
            if over == Some(popup) && topmost(popup) == owner_topmost {
                (None, SWP_NOZORDER | SWP_SHOWWINDOW | SWP_FRAMECHANGED)
            } else {
                let band = if owner_topmost {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                };
                let after = over.filter(|&w| w != popup && topmost(w) == owner_topmost);
                (
                    Some(after.unwrap_or(band)),
                    SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                )
            }
        }
        None => (None, SWP_NOZORDER),
    };
    // SAFETY: a live window of this thread.
    let _ = unsafe {
        SetWindowPos(
            popup,
            after,
            x,
            y,
            w,
            h,
            flags | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some((previous, inset, ignore)) =
        PROCS.with(|p| p.borrow().get(&(hwnd.0 as isize)).copied())
    else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    match msg {
        WM_NCHITTEST if ignore => return LRESULT(HTTRANSPARENT as isize),
        // gpui activates a window on any press.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // DWM draws a system backdrop's solid fallback while a window is inactive, and this one never activates.
        WM_NCACTIVATE => return unsafe { DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)) },
        // No frame: the whole window is client area.
        WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
        // The shadow's room is not the popup: presses there reach the window under it.
        WM_NCHITTEST if inset > 0 => {
            let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
            let mut r = RECT::default();
            let outside = unsafe { GetWindowRect(hwnd, &mut r) }.is_ok()
                && (x < r.left + inset
                    || x >= r.right - inset
                    || y < r.top + inset
                    || y >= r.bottom - inset);
            if outside {
                return LRESULT(HTTRANSPARENT as isize);
            }
        }
        WM_NCDESTROY => {
            PROCS.with(|p| p.borrow_mut().remove(&(hwnd.0 as isize)));
        }
        _ => {}
    }
    // SAFETY: `previous` is the procedure `SetWindowLongPtrW` replaced.
    let previous: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(previous) };
    unsafe { CallWindowProcW(previous, hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::Drawn;

    #[test]
    fn a_radius_that_cuts_nothing_makes_the_frame_square() {
        use super::{frame_corner, DWMWCP_DONOTROUND};
        use crate::context_menu::WindowCorner::Radius;
        assert_eq!(frame_corner(Radius(0.1)), None);
        assert_eq!(frame_corner(Radius(0.)), Some(DWMWCP_DONOTROUND));
        assert_eq!(frame_corner(Radius(1e-50)), Some(DWMWCP_DONOTROUND));
    }

    #[test]
    fn a_replacement_shows_after_a_new_frame_of_its_menu_at_its_size() {
        let drawn = |submitted, client, root| Drawn {
            submitted,
            client,
            root,
        };
        // `prepare` painted the reused window at the new place: the swap can happen now.
        assert!(drawn(8, (450, 268), 7).shows(7, (450, 268), 7));
        // Its last frame is the one from before the paint, of the old menu.
        assert!(!drawn(7, (450, 268), 7).shows(7, (450, 268), 7));
        // A frame at the previous submenu's height.
        assert!(!drawn(8, (450, 114), 7).shows(7, (450, 268), 7));
        // A frame of the previous submenu's subtree.
        assert!(!drawn(8, (450, 268), 3).shows(7, (450, 268), 7));
        // Logical px rounded back to device px.
        assert!(drawn(1, (451, 267), 7).shows(0, (450, 268), 7));
    }
}
