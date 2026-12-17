use super::evaluate;
use crate::{tree::Tree, windows};
use gpui::{div, prelude::*, px, AnyElement, Window};
use std::cell::Cell;

thread_local! { static REPORT: Cell<Option<u32>> = const {Cell::new(None)}; }

pub(super) fn show(id: u32) {
    REPORT.set(Some(id));
    sk_runtime::with_commit(|w, _| w.refresh());
}

pub(crate) fn dismiss(id: u32) {
    if REPORT.get() == Some(id) {
        REPORT.set(None);
    }
}

pub(crate) fn layer(t: &Tree, window: &Window) -> Option<AnyElement> {
    let id = REPORT.get()?;
    if windows::focused_node(windows::key(window)) != id {
        return None;
    }
    let v = evaluate(t, id);
    let message = v.message(t, id);
    if message.is_empty() {
        dismiss(id);
        return None;
    }
    let (x, y, _, h) = windows::peek(windows::key(window), |w| {
        w.prev_transformed
            .get(&id)
            .or_else(|| w.prev_bounds.get(&id))
            .copied()
    })??;
    let viewport = window.viewport_size();
    let w = f32::from(viewport.width).min(300.);
    let left = x.clamp(0., (f32::from(viewport.width) - w).max(0.));
    let top = if y + h + 70. > f32::from(viewport.height) {
        (y - 64.).max(0.)
    } else {
        y + h + 5.
    };
    Some(
        gpui::deferred(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(gpui::rgb(0x28282e))
                .text_color(gpui::white())
                .text_size(px(14.))
                .line_height(px(20.))
                .child(message),
        )
        .with_priority(usize::MAX)
        .into_any_element(),
    )
}
