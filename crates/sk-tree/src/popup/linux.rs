//! Wayland popups are anchored by the compositor without taking keyboard focus.

use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
use gpui::{px, App, Bounds, Pixels, Size, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::windows::Rect;

#[derive(Clone, PartialEq)]
pub(super) enum Place {
    Wayland {
        /// In the opener's px.
        anchor: Bounds<Pixels>,
        placement: super::Placement,
        size: Size<Pixels>,
    },
}

#[derive(Clone)]
pub(super) enum Native {
    Wayland,
}

enum Kind {
    Wayland,
}

fn kind(window: &Window) -> Option<Kind> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Wayland(_) => Some(Kind::Wayland),
        _ => None,
    }
}

pub(super) fn locate(
    window: &Window,
    rect: Rect,
    gap: f32,
    size: (f32, f32),
    margin: f32,
    placement: super::Placement,
) -> Result<(Place, Option<Rect>), &'static str> {
    match kind(window).ok_or("the window has no Wayland surface")? {
        Kind::Wayland => {
            // Compositors do not agree on whether a flip mirrors the positioner's offset, so the
            // shadow's room and the gap are folded into the anchor box instead: its bottom is
            // where the surface starts below, its top where it ends above.
            let (x, y, w, h) = rect;
            let below = y + h + gap - margin;
            let above = y - gap + margin;
            let (top, height) = if below > above {
                (above, below - above)
            } else {
                (below - 1.0, 1.0)
            };
            Ok((
                Place::Wayland {
                    placement,
                    anchor: Bounds {
                        origin: gpui::point(px(x - margin), px(top)),
                        size: gpui::size(px(w.max(1.0)), px(height)),
                    },
                    size: gpui::size(px(size.0 + 2.0 * margin), px(size.1 + 2.0 * margin)),
                },
                None,
            ))
        }
    }
}

pub(super) fn room(_: &Window, _: Rect, _: f32) -> Option<f32> {
    None
}

pub(super) fn options(
    place: &Place,
    owner: gpui::AnyWindowHandle,
    _cx: &App,
) -> (Bounds<Pixels>, gpui::WindowKind, Option<gpui::DisplayId>) {
    match place {
        Place::Wayland {
            anchor,
            size,
            placement,
        } => (
            Bounds {
                origin: gpui::point(px(0.0), px(0.0)),
                size: *size,
            },
            gpui::WindowKind::AnchoredPopup(PopupOptions {
                parent: owner,
                anchor_rect: *anchor,
                anchor: match placement {
                    super::Placement::Beside => PopupAnchor::TopRight,
                    super::Placement::Above => PopupAnchor::TopLeft,
                    _ => PopupAnchor::BottomLeft,
                },
                gravity: if *placement == super::Placement::Above {
                    PopupGravity::TopRight
                } else {
                    PopupGravity::BottomRight
                },
                constraint_adjustment: match placement {
                    super::Placement::Below | super::Placement::Above => {
                        PopupConstraintAdjustment::FLIP_Y
                            | PopupConstraintAdjustment::SLIDE_X
                            | PopupConstraintAdjustment::SLIDE_Y
                    }
                    super::Placement::Beside => {
                        PopupConstraintAdjustment::FLIP_X
                            | PopupConstraintAdjustment::SLIDE_Y
                            | PopupConstraintAdjustment::SLIDE_X
                            | PopupConstraintAdjustment::RESIZE_Y
                            | PopupConstraintAdjustment::RESIZE_X
                    }
                    super::Placement::Point => {
                        PopupConstraintAdjustment::FLIP_X
                            | PopupConstraintAdjustment::FLIP_Y
                            | PopupConstraintAdjustment::SLIDE_X
                            | PopupConstraintAdjustment::SLIDE_Y
                            | PopupConstraintAdjustment::RESIZE_Y
                            | PopupConstraintAdjustment::RESIZE_X
                    }
                },
                offset: gpui::point(px(0.0), px(0.0)),
                // A grab would move the keyboard to the popup and deactivate the opener; as
                // elsewhere the opener keeps it and closes the popup on presses outside it.
                grab: false,
            }),
            None,
        ),
    }
}

pub(super) fn style(_: &Window, _: crate::context_menu::MenuStyle) {}

pub(super) fn attach(
    _popup: &mut Window,
    place: &Place,
    _menu: bool,
) -> Result<Native, &'static str> {
    match place {
        Place::Wayland { .. } => Ok(Native::Wayland),
    }
}

pub(super) fn alive(_: &Native) -> bool {
    true
}

/// False when the popup must be opened again: a Wayland popup is not moved after it maps.
pub(super) fn update(
    native: &Native,
    from: &Place,
    to: &Place,
    popup: gpui::AnyWindowHandle,
    cx: &mut App,
) -> bool {
    match (native, from, to) {
        (
            Native::Wayland,
            Place::Wayland {
                anchor: a,
                size: s,
                placement: p,
            },
            Place::Wayland {
                anchor,
                size,
                placement,
            },
        ) => {
            if a != anchor || p != placement {
                return false;
            }
            if s != size {
                return popup
                    .update(cx, |_, window, _| window.try_resize_popup(*size))
                    .unwrap_or(false);
            }
            true
        }
    }
}
