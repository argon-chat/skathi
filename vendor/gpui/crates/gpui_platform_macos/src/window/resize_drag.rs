use super::*;
use gpui::{ResizeEdge, WindowSizeConstraints};
use objc2_app_kit::NSEvent;

pub(super) struct Drag {
    edge: ResizeEdge,
    press: NSPoint,
    frame: NSRect,
    content: NSSize,
}

impl Drag {
    fn frame_at(&self, pointer: NSPoint, limits: WindowSizeConstraints) -> NSRect {
        use ResizeEdge::*;
        let dx = pointer.x - self.press.x;
        let dy = pointer.y - self.press.y;
        let w = self.content.width
            + match self.edge {
                Left | TopLeft | BottomLeft => -dx,
                Right | TopRight | BottomRight => dx,
                _ => 0.,
            };
        // AppKit screen coordinates increase upwards.
        let h = self.content.height
            + match self.edge {
                Top | TopLeft | TopRight => dy,
                Bottom | BottomLeft | BottomRight => -dy,
                _ => 0.,
            };
        let use_width = match self.edge {
            Left | Right => true,
            Top | Bottom => false,
            _ => limits.aspect.is_some_and(|ratio| w >= h * f64::from(ratio)),
        };
        let fitted = limits.fit(size(px(w as f32), px(h as f32)), use_width);
        let dw = fitted.width.to_f64().round() - self.content.width;
        let dh = fitted.height.to_f64().round() - self.content.height;
        let mut frame = self.frame;
        if matches!(self.edge, Left | TopLeft | BottomLeft) {
            frame.origin.x -= dw;
        }
        if !matches!(self.edge, Top | TopLeft | TopRight) {
            frame.origin.y -= dh;
        }
        frame.size.width += dw;
        frame.size.height += dh;
        frame
    }
}

pub(super) fn start(state: &Rc<Mutex<MacWindowState>>, edge: ResizeEdge) {
    let Some(mut lock) = live_state(state) else {
        return;
    };
    let window = lock.native_window();
    let Some(press) = &lock.last_left_mouse_down_event else {
        return;
    };
    if lock.resize_drag.is_some()
        || lock.document_drag.is_some()
        || lock.simple_fullscreen_state.is_some()
        || lock.is_fullscreen()
        || window.isZoomed()
        || !window.styleMask().contains(NSWindowStyleMask::Resizable)
        || NSEvent::pressedMouseButtons() & 1 == 0
    {
        return;
    }
    // SAFETY: the view retained this NSEvent during mouseDown:.
    let at: NSPoint = unsafe { msg_send![&**press, locationInWindow] };
    let frame = window.frame();
    lock.resize_drag = Some(Drag {
        edge,
        press: window.convertPointToScreen(at),
        frame,
        content: window.contentRectForFrameRect(frame).size,
    });
    lock.synthetic_drag_counter += 1;
    drop(lock);
    started(state);
}

pub(super) fn handle_event(state: &Rc<Mutex<MacWindowState>>, kind: NSEventType) -> bool {
    let mut lock = state.lock();
    let Some(drag) = &lock.resize_drag else {
        return false;
    };
    let window = lock.native_window();
    let up = kind == NSEventType::LeftMouseUp;
    let dragged = kind == NSEventType::LeftMouseDragged;
    if kind == NSEventType::LeftMouseDown
        || (!up && !dragged && NSEvent::pressedMouseButtons() & 1 == 0)
        || lock.is_fullscreen()
        || lock.simple_fullscreen_state.is_some()
    {
        lock.resize_drag = None;
        drop(lock);
        ended(state);
        return false;
    }
    if !up && !dragged {
        return false;
    }
    let points = |s: NSSize| size(px(s.width as f32), px(s.height as f32));
    let aspect = window.contentAspectRatio();
    let limits = WindowSizeConstraints {
        min: Some(points(window.contentMinSize())),
        max: Some(points(window.contentMaxSize())),
        aspect: (aspect.width > 0. && aspect.height > 0.)
            .then(|| (aspect.width / aspect.height) as f32),
    };
    let next = drag.frame_at(NSEvent::mouseLocation(), limits);
    let resize = (next != window.frame()).then(|| window.retain());
    if up {
        lock.resize_drag = None;
    }
    // setFrame: synchronously calls the view's size and the window's move handlers.
    drop(lock);
    if let Some(window) = resize {
        window.setFrame_display(next, true);
    }
    if up {
        ended(state);
    }
    !up
}

pub(super) fn cancel(state: &Rc<Mutex<MacWindowState>>) {
    let mut lock = state.lock();
    if lock.resize_drag.take().is_some() {
        lock.last_left_mouse_down_event = None;
        drop(lock);
        ended(state);
    }
}

pub(super) extern "C" fn will_start(this: &AnyObject, _: Sel, _: *mut AnyObject) {
    if let Some(state) = hosted(this) {
        started(&state);
    }
}

pub(super) extern "C" fn did_end(this: &AnyObject, _: Sel, _: *mut AnyObject) {
    if let Some(state) = hosted(this) {
        ended(&state);
    }
}

pub(super) fn started(state: &Rc<Mutex<MacWindowState>>) {
    let callback = state.lock().live_resize_changed.clone();
    if let Some(callback) = callback {
        callback(true);
    }
}

pub(super) fn ended(state: &Rc<Mutex<MacWindowState>>) {
    let callback = state.lock().live_resize_changed.clone();
    if let Some(callback) = callback {
        callback(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::ResizeEdge::*;

    fn grip(edge: ResizeEdge) -> Drag {
        Drag {
            edge,
            press: NSPoint::new(-500., 200.),
            frame: NSRect::new(NSPoint::new(-700., 100.), NSSize::new(400., 228.)),
            content: NSSize::new(400., 200.),
        }
    }

    #[test]
    fn client_grips_keep_the_opposite_edge_fixed_in_screen_points() {
        for (edge, x, y, w, h) in [
            (Right, -700., 100., 430., 228.),
            (TopRight, -700., 100., 430., 248.),
            (Top, -700., 100., 400., 248.),
            (TopLeft, -670., 100., 370., 248.),
            (Left, -670., 100., 370., 228.),
            (BottomLeft, -670., 120., 370., 208.),
            (Bottom, -700., 120., 400., 208.),
            (BottomRight, -700., 120., 430., 208.),
        ] {
            let drag = grip(edge);
            assert_eq!(
                drag.frame_at(NSPoint::new(-470., 220.), Default::default()),
                NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)),
                "{edge:?}"
            );
        }
    }

    #[test]
    fn content_limits_and_ratio_exclude_the_title_bar() {
        let limits = WindowSizeConstraints {
            min: Some(size(px(200.), px(100.))),
            max: Some(size(px(500.), px(250.))),
            aspect: Some(2.),
        };
        let drag = grip(BottomLeft);
        assert_eq!(
            drag.frame_at(NSPoint::new(-900., 100.), limits),
            NSRect::new(NSPoint::new(-800., 50.), NSSize::new(500., 278.))
        );
        assert_eq!(
            drag.frame_at(NSPoint::new(-150., 380.), limits),
            NSRect::new(NSPoint::new(-500., 200.), NSSize::new(200., 128.))
        );
        assert_eq!(drag.frame_at(drag.press, limits), drag.frame);
        assert_eq!(
            grip(Top).frame_at(NSPoint::new(-500., 230.), limits),
            NSRect::new(NSPoint::new(-700., 100.), NSSize::new(460., 258.))
        );
    }
}
