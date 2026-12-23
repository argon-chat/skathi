//! `<lottie>` in a build without the `lottie` feature: nothing animates.

use gpui::{App, Window};

use crate::windows::WinKey;

pub(crate) fn count() -> usize {
    0
}

pub(crate) fn gc(_live: impl Fn(u32) -> bool) {}

pub(crate) fn forget_window(_key: WinKey) {}

pub fn any_playing() -> bool {
    false
}

pub fn tick(_window: &mut Window, _cx: &mut App) -> bool {
    false
}

pub(crate) fn window_tick(_window: &mut Window) {}
