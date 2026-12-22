//! macOS: gpui's non-activating panel, a child window right above the opener, placed in screen
//! points on the visible frame of the screen under the anchor. AppKit's screen space is flipped
//! here (`y` grows down) so `place` works in it as in device px elsewhere.

use gpui::{px, App, Bounds, Pixels, Window};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::windows::Rect;

const NS_WINDOW_ABOVE: isize = 1;

#[derive(Clone, PartialEq)]
pub(super) struct Place {
    /// The panel's frame, flipped screen points.
    frame: [i32; 4],
    scale: f32,
    screen: usize,
    /// The opener's `NSWindow`.
    owner: usize,
}

impl Place {
    fn drawable_size(&self, scale: f32) -> gpui::Size<gpui::DevicePixels> {
        let [_, _, w, h] = self.frame;
        gpui::size(px(w as f32 / self.scale), px(h as f32 / self.scale)).to_device_pixels(scale)
    }
}

#[derive(Clone)]
pub(super) struct Native(usize);

pub(super) fn locate(
    window: &Window,
    rect: Rect,
    gap: f32,
    size: (f32, f32),
    margin: f32,
    placement: super::Placement,
) -> Result<(Place, Option<Rect>), &'static str> {
    let (anchor, work, owner, screen) = anchor(window, rect).ok_or("no screen under the anchor")?;
    let s = window.vn_display_scale_factor();
    let device = |r: Rect| (r.0 * s, r.1 * s, r.2 * s, r.3 * s);
    let anchor = device(anchor);
    let frame = super::frame_in(placement, anchor, device(work), gap, size, margin, s);
    let bounds = super::in_owner(frame, rect, anchor, s);
    Ok((
        Place {
            frame,
            scale: s,
            screen,
            owner: owner as usize,
        },
        Some(bounds),
    ))
}

pub(super) fn room(window: &Window, rect: Rect, gap: f32) -> Option<f32> {
    let (r, work, _, _) = anchor(window, rect)?;
    Some(super::room_in(r, work, gap, 1.0))
}

pub(super) fn options(
    place: &Place,
    _owner: gpui::AnyWindowHandle,
    _cx: &App,
) -> (Bounds<Pixels>, gpui::WindowKind, Option<gpui::DisplayId>) {
    let [_, _, w, h] = place.frame.map(|v| v as f32 / place.scale);
    (
        Bounds {
            origin: gpui::point(px(0.0), px(0.0)),
            size: gpui::size(px(w), px(h)),
        },
        gpui::WindowKind::PopUp,
        None,
    )
}

pub(super) fn attach(
    popup: &mut Window,
    place: &Place,
    menu: bool,
) -> Result<Native, &'static str> {
    let panel = ns_window(popup).ok_or("the popup window has no NSWindow")?;
    let owner = place.owner as *mut AnyObject;
    // SAFETY: both are live windows (the opener painted this frame), used on the main thread.
    unsafe {
        // A press in the panel leaves the opener key: it keeps the keyboard and stays active.
        let _: () = msg_send![panel, setBecomesKeyOnlyIfNeeded: true];
        if !menu {
            let _: () = msg_send![panel, setHasShadow: false];
        } else {
            // Shown once it has drawn at its place (`reveal_after_present`).
            let _: () = msg_send![panel, setAlphaValue: 0.0f64];
            let _: () = msg_send![panel, setIgnoresMouseEvents: true];
        }
        position(panel, owner, place);
        // Popups attached by Skathi follow the owner's level when its workspace panel changes.
        popup.vn_set_always_on_top(false);
    }
    // Under other windows (a quiet test host) AppKit would stop its frames.
    popup.set_draws_while_occluded(true);
    Ok(Native(panel as usize))
}

unsafe fn position(panel: *mut AnyObject, owner: *mut AnyObject, place: &Place) {
    unsafe {
        let level: isize = msg_send![owner, level];
        let _: () = msg_send![panel, setLevel: level];
        let _: () = msg_send![panel, setFrame: frame(place), display: false];
        let _: () = msg_send![owner, addChildWindow: panel, ordered: NS_WINDOW_ABOVE];
        let number: isize = msg_send![owner, windowNumber];
        let _: () = msg_send![panel, orderWindow: NS_WINDOW_ABOVE, relativeTo: number];
    }
}

pub(super) fn same_display(from: &Place, to: &Place) -> bool {
    from.owner == to.owner && from.screen == to.screen && from.scale == to.scale
}

pub(super) fn ignore_input(native: &Native) {
    // SAFETY: the live Host owns the panel and all AppKit calls run on the main thread.
    unsafe {
        let _: () = msg_send![native.0 as *mut AnyObject, setIgnoresMouseEvents: true];
    }
}

pub(super) fn hide(native: &Native) {
    let panel = native.0 as *mut AnyObject;
    // SAFETY: the live Host owns the panel and all AppKit calls run on the main thread.
    unsafe {
        let owner: *mut AnyObject = msg_send![panel, parentWindow];
        if !owner.is_null() {
            let _: () = msg_send![owner, removeChildWindow: panel];
        }
        let _: () = msg_send![panel, orderOut: std::ptr::null_mut::<AnyObject>()];
        let _: () = msg_send![panel, setAlphaValue: 0.0f64];
        let _: () = msg_send![panel, setIgnoresMouseEvents: true];
    }
}

pub(super) fn prepare(native: &Native, place: &Place) {
    // Ordered-out panels receive no display-link frames. Order it back while transparent.
    unsafe {
        position(
            native.0 as *mut AnyObject,
            place.owner as *mut AnyObject,
            place,
        )
    };
}

pub(super) fn reveal_after_present(
    window: &mut Window,
    cx: &mut App,
    generation: u64,
    target: Place,
) {
    window.bounds_changed(cx);
    let size = target.drawable_size(window.scale_factor());
    wait_for_drawable(
        window,
        generation,
        target,
        size,
        window.vn_next_drawable_ready(size),
    );
}

fn wait_for_drawable(
    window: &Window,
    generation: u64,
    target: Place,
    size: gpui::Size<gpui::DevicePixels>,
    ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    window.on_next_frame(move |window, cx| {
        let handle = Window::window_handle(window);
        let current = super::HOSTS.with_borrow(|hosts| {
            let host = hosts
                .iter()
                .find(|h| h.handle == handle && h.generation == generation)?;
            let super::Slot::Menu(root) = host.slot else {
                return None;
            };
            Some((host.place.clone(), host.native.clone(), root, host.owner))
        });
        let Some((place, native, root, owner)) = current else {
            return;
        };
        if place != target || place.drawable_size(window.scale_factor()) != size {
            reveal_after_present(window, cx, generation, place);
        } else if ready.load(std::sync::atomic::Ordering::Acquire)
            && window
                .viewport_size()
                .to_device_pixels(window.scale_factor())
                == size
            && crate::windows::root_of(crate::windows::key(window)) == root
        {
            // SAFETY: the same open generation submitted its new menu at the target size.
            let panel = native.0 as *mut AnyObject;
            unsafe {
                let _: () = msg_send![panel, setAlphaValue: 1.0f64];
                let _: () = msg_send![panel, setIgnoresMouseEvents: false];
            }
            super::HOSTS.with_borrow_mut(|hosts| {
                if let Some(host) = hosts
                    .iter_mut()
                    .find(|h| h.handle == handle && h.generation == generation)
                {
                    host.revealed = true;
                }
            });
            // In the same turn, so AppKit shows the swap in one frame.
            super::warm::left(&[owner], cx);
            // The frame waited for went out with a Core Animation transaction, and on an app
            // drawing nothing else that frame can miss the screen: the panel showed its material
            // and no menu, and nothing repaints a static menu. One ordinary frame after the reveal
            // puts the menu there either way.
            window.on_next_frame(move |window, _| {
                let handle = Window::window_handle(window);
                let current = super::HOSTS.with_borrow(|hosts| {
                    hosts
                        .iter()
                        .find(|h| h.handle == handle)
                        .map(|h| h.generation)
                });
                if super::redraw_after_reveal(current, generation) {
                    window.refresh();
                }
            });
        } else {
            window.refresh();
            wait_for_drawable(window, generation, target, size, ready);
        }
    });
}

pub(super) fn alive(_: &Native) -> bool {
    true
}

pub(crate) fn set_window_shadow(window: &Window, shadow: bool) {
    if let Some(panel) = ns_window(window) {
        // SAFETY: the live NSWindow is used on its main thread.
        unsafe {
            let _: () = msg_send![panel, setHasShadow: shadow];
        }
    }
}

pub(super) fn style(window: &Window, style: crate::context_menu::MenuStyle) {
    use crate::context_menu::WindowCorner;
    let Some(panel) = ns_window(window) else {
        return;
    };
    set_window_shadow(window, style.shadow);
    // SAFETY: the window owns its content view and layer throughout this call.
    unsafe {
        let content: *mut AnyObject = msg_send![panel, contentView];
        let _: () = msg_send![content, setWantsLayer: true];
        let layer: *mut AnyObject = msg_send![content, layer];
        let radius: f64 = match style.corner {
            WindowCorner::System | WindowCorner::None | WindowCorner::Radius(_) => 0.0,
            WindowCorner::Small => 4.0,
            WindowCorner::Round => 8.0,
        };
        let _: () = msg_send![layer, setCornerRadius: radius];
        let _: () = msg_send![layer, setMasksToBounds: radius > 0.0];
    }
}

pub(super) fn update(
    native: &Native,
    from: &Place,
    to: &Place,
    _popup: gpui::AnyWindowHandle,
    _cx: &mut App,
) -> bool {
    if from.frame != to.frame {
        let panel = native.0 as *mut AnyObject;
        // SAFETY: the host's panel is open (closing it drops the host first).
        unsafe {
            let _: () = msg_send![panel, setFrame: frame(to), display: true];
        }
    }
    true
}

fn frame(place: &Place) -> CGRect {
    let [x, y, w, h] = place.frame.map(|v| f64::from(v) / f64::from(place.scale));
    CGRect::new(CGPoint::new(x, -(y + h)), CGSize::new(w, h))
}

fn ns_window(window: &Window) -> Option<*mut AnyObject> {
    let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the view lives as long as its window.
    let w: *mut AnyObject = unsafe { msg_send![&*view, window] };
    (!w.is_null()).then_some(w)
}

fn flip(r: CGRect) -> Rect {
    (
        r.origin.x as f32,
        -(r.origin.y + r.size.height) as f32,
        r.size.width as f32,
        r.size.height as f32,
    )
}

fn overlap(a: CGRect, b: CGRect) -> f64 {
    let w = (a.origin.x + a.size.width).min(b.origin.x + b.size.width) - a.origin.x.max(b.origin.x);
    let h =
        (a.origin.y + a.size.height).min(b.origin.y + b.size.height) - a.origin.y.max(b.origin.y);
    w.max(0.0) * h.max(0.0)
}

/// `r` (`window`'s content points) on the screen, the visible frame of the screen showing most of
/// it (or the window's), both flipped, and the window's `NSWindow`.
fn anchor(window: &Window, r: Rect) -> Option<(Rect, Rect, *mut AnyObject, usize)> {
    let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: AppKit geometry getters on the window's own view and screens, on the main thread.
    unsafe {
        let view = &*view;
        let ns_window: *mut AnyObject = msg_send![view, window];
        let ns_window = ns_window.as_ref()?;
        let flipped: bool = msg_send![view, isFlipped];
        let bounds: CGRect = msg_send![view, bounds];
        let (x, y, w, h) = (
            f64::from(r.0),
            f64::from(r.1),
            f64::from(r.2),
            f64::from(r.3),
        );
        let y = if flipped {
            y
        } else {
            bounds.size.height - y - h
        };
        let local = CGRect::new(CGPoint::new(x, y), CGSize::new(w, h));
        let in_window: CGRect =
            msg_send![view, convertRect: local, toView: std::ptr::null_mut::<AnyObject>()];
        let on_screen: CGRect = msg_send![ns_window, convertRectToScreen: in_window];
        let probe = CGRect::new(
            on_screen.origin,
            CGSize::new(
                on_screen.size.width.max(1.0),
                on_screen.size.height.max(1.0),
            ),
        );
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let screens = screens.as_ref()?;
        let count: usize = msg_send![screens, count];
        let mut best: Option<(f64, *mut AnyObject)> = None;
        for i in 0..count {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: i];
            let Some(screen) = screen.as_ref() else {
                continue;
            };
            let f: CGRect = msg_send![screen, frame];
            let area = overlap(f, probe);
            if area > 0.0 && best.is_none_or(|(a, _)| area > a) {
                best = Some((area, screen as *const _ as *mut AnyObject));
            }
        }
        let screen = match best {
            Some((_, s)) => s,
            None => msg_send![ns_window, screen],
        };
        let screen = screen.as_ref()?;
        let work: CGRect = msg_send![screen, visibleFrame];
        Some((
            flip(on_screen),
            flip(work),
            ns_window as *const _ as *mut AnyObject,
            screen as *const _ as usize,
        ))
    }
}
