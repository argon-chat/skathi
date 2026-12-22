//! Idle menu windows, reusable on the same owner and display.
use super::{plat, windows, App, Body, Content, Host, RefCell, WinKey, HOSTS};
use std::time::Duration;

/// Sibling submenus swap between two windows: one stays on screen until the other has drawn.
const POOL: usize = 2;

thread_local! {
    static IDLE: RefCell<Vec<(Host, gpui::Task<()>)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn hide(host: Host, cx: &mut App) {
    plat::hide(&host.native);
    park(host, cx);
}

/// Empties a hidden menu window and keeps it for the next menu of its owner.
fn park(host: Host, cx: &mut App) {
    host.content.borrow_mut().body = Body::Hidden;
    let key = host.handle.window_id().as_u64();
    windows::set_painted_root(key, 0);
    // A row can close its own popup from an input handler updating this window.
    cx.defer(move |cx| {
        if !plat::alive(&host.native) {
            return;
        }
        let reset = host.handle.update(cx, |_, window, cx| {
            // A hidden panel gets no exit: without one its next menu would start hovered.
            if window.vn_pointer_inside() {
                let exit = gpui::PlatformInput::MouseExited(gpui::MouseExitEvent {
                    position: window.mouse_position(),
                    pressed_button: None,
                    modifiers: window.modifiers(),
                });
                window.dispatch_event(exit, cx);
            }
            window.release_pointer();
            window.vn_unlock_pointer();
            window.blur(cx);
            window.refresh();
            window.draw(cx).clear(cx);
            if let Some(old) = windows::forget(key) {
                for image in old.pending_drops {
                    cx.drop_image(image, Some(window));
                }
            }
            crate::iframe::forget_window(key);
            crate::pointer_lock::window_closed(key);
        });
        if reset.is_err() {
            remove(host, cx);
            return;
        }
        let generation = host.generation;
        let timer = cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            cx.update(|cx| {
                let expired = IDLE.with_borrow_mut(|idle| {
                    let at = idle.iter().position(|(host, _)| {
                        host.handle.window_id().as_u64() == key && host.generation == generation
                    })?;
                    Some(idle.remove(at))
                });
                if let Some((host, _)) = expired {
                    remove(host, cx);
                }
            });
        });
        let evicted = IDLE.with_borrow_mut(|idle| {
            idle.push((host, timer));
            (idle.len() > POOL).then(|| idle.remove(0))
        });
        if let Some((old, _)) = evicted {
            remove(old, cx);
        }
    });
}

fn remove(host: Host, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = host
            .handle
            .update(cx, |_, window, _| window.remove_window());
    });
}

pub(super) fn closed(key: WinKey, cx: &mut App) {
    let orphans = IDLE.with_borrow_mut(|idle| {
        let (gone, kept) = std::mem::take(idle)
            .into_iter()
            .partition(|(host, _)| host.owner == key || host.handle.window_id().as_u64() == key);
        *idle = kept;
        gone
    });
    let leaving = LEAVING.with_borrow_mut(|leaving| {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(leaving)
            .into_iter()
            .partition(|host| host.owner == key || host.handle.window_id().as_u64() == key);
        *leaving = kept;
        gone
    });
    for host in orphans.into_iter().map(|(host, _)| host).chain(leaving) {
        if host.owner == key {
            remove(host, cx);
        }
    }
}

pub(super) fn take(owner: WinKey, place: &plat::Place) -> Option<Host> {
    IDLE.with_borrow_mut(|idle| {
        let at = idle
            .iter()
            .rposition(|(host, _)| host.owner == owner && plat::same_display(&host.place, place))?;
        Some(idle.remove(at))
    })
    .map(|(host, _)| host)
    .filter(|host| plat::alive(&host.native))
}

pub(super) fn show(mut host: Host, content: Content, render_scale: Option<f32>, cx: &mut App) {
    let handle = host.handle;
    host.generation += 1;
    #[cfg(windows)]
    {
        host.revealed = false;
    }
    // On macOS the content goes in once the panel has its new frame: a frame drawn before would
    // hold the new menu at the old size, and AppKit can show that drawable, stretched, after the
    // reveal.
    #[cfg(target_os = "macos")]
    let slot = {
        host.revealed = false;
        host.content.clone()
    };
    #[cfg(not(target_os = "macos"))]
    {
        *host.content.borrow_mut() = content;
    }
    let generation = host.generation;
    let native = host.native.clone();
    let _ = handle.update(cx, |_, window, _| {
        window.vn_set_scale_override(render_scale);
        window.refresh();
    });
    HOSTS.with_borrow_mut(|hosts| hosts.push(host));
    // Native resize and paint callbacks take the app.
    cx.spawn(async move |_cx| {
        let current = || {
            HOSTS.with_borrow(|hosts| {
                hosts
                    .iter()
                    .find(|h| h.handle == handle && h.generation == generation)
                    .map(|h| h.place.clone())
            })
        };
        if let Some(place) = current() {
            // Frames it had submitted before its paint at the new place.
            #[cfg(windows)]
            let since = _cx
                .update(|cx| {
                    handle.update(cx, |_, window, _| {
                        window.vn_share_pointer(&place.pointer);
                        window.vn_frames_submitted()
                    })
                })
                .ok()
                .unwrap_or(0);
            plat::prepare(&native, &place);
            #[cfg(target_os = "macos")]
            {
                let mut slot = slot.borrow_mut();
                // Unless an update since `show` put newer content in.
                if matches!(slot.body, Body::Hidden) {
                    *slot = content;
                }
            }
            #[cfg(windows)]
            if let Some(latest) = current() {
                plat::reveal(&native, &latest);
                plat::begin_menu_hover(handle.window_id().as_u64(), &latest);
                // `prepare` cloaked it; it stays cloaked until a frame of the new menu is composed.
                _cx.update(|cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        plat::reveal_after_present(window, cx, generation, since);
                    });
                });
            }
            #[cfg(target_os = "macos")]
            _cx.update(|cx| {
                if let Some(place) = current() {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.refresh();
                        plat::reveal_after_present(window, cx, generation, place);
                    });
                }
            });
        }
    })
    .detach();
}

thread_local! {
    /// Replaced submenus still on screen, each until a menu of its owner is revealed.
    static LEAVING: RefCell<Vec<Host>> = const { RefCell::new(Vec::new()) };
}

/// Keeps a replaced submenu on screen, without input, until its sibling is revealed (both change
/// in one frame) or the stack closes; hidden anyway if no sibling has drawn in a quarter second.
pub(super) fn leave(host: Host, cx: &mut App) {
    plat::ignore_input(&host.native);
    let key = host.handle.window_id().as_u64();
    let generation = host.generation;
    // Its subtree is going away; repainting it would empty the window still on screen.
    windows::set_painted_root(key, 0);
    LEAVING.with_borrow_mut(|leaving| leaving.push(host));
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(250))
            .await;
        cx.update(|cx| {
            let gone = LEAVING.with_borrow_mut(|leaving| {
                let at = leaving.iter().position(|h| {
                    h.handle.window_id().as_u64() == key && h.generation == generation
                })?;
                Some(leaving.remove(at))
            });
            if let Some(host) = gone {
                hide(host, cx);
            }
        });
    })
    .detach();
}

/// Hides the replaced submenus still on screen whose owner is one of `owners`.
pub(super) fn left(owners: &[WinKey], cx: &mut App) {
    let gone = LEAVING.with_borrow_mut(|leaving| {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(leaving)
            .into_iter()
            .partition(|h| owners.contains(&h.owner));
        *leaving = kept;
        gone
    });
    for host in gone {
        hide(host, cx);
    }
}
