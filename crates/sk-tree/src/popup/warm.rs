//! One idle menu window, reusable on the same owner and display.
use super::{plat, windows, App, Body, Host, RefCell, WinKey, HOSTS};
use std::time::Duration;

thread_local! {
    static IDLE: RefCell<Option<(Host, gpui::Task<()>)>> = const { RefCell::new(None) };
}

pub(super) fn hide(host: Host, cx: &mut App) {
    host.content.borrow_mut().body = Body::Hidden;
    plat::hide(&host.native);
    let key = host.handle.window_id().as_u64();
    windows::set_painted_root(key, 0);
    // A row can close its own popup from an input handler updating this window.
    cx.defer(move |cx| {
        if !plat::alive(&host.native) {
            return;
        }
        let reset = host.handle.update(cx, |_, window, cx| {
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
                    idle.take_if(|(host, _)| {
                        host.handle.window_id().as_u64() == key && host.generation == generation
                    })
                });
                if let Some((host, _)) = expired {
                    remove(host, cx);
                }
            });
        });
        if let Some((old, _)) = IDLE.with_borrow_mut(|idle| idle.replace((host, timer))) {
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
    let orphan = IDLE.with_borrow_mut(|idle| {
        idle.take_if(|(host, _)| host.owner == key || host.handle.window_id().as_u64() == key)
    });
    if let Some((host, _)) = orphan {
        if host.owner == key {
            remove(host, cx);
        }
    }
}

pub(super) fn take(owner: WinKey, place: &plat::Place) -> Option<Host> {
    IDLE.with_borrow_mut(|idle| {
        idle.take_if(|(host, _)| host.owner == owner && plat::same_display(&host.place, place))
    })
    .map(|(host, _)| host)
    .filter(|host| plat::alive(&host.native))
}

pub(super) fn show(mut host: Host, cx: &mut App) {
    let handle = host.handle;
    host.generation += 1;
    let generation = host.generation;
    let native = host.native.clone();
    let _ = handle.update(cx, |_, window, _| window.refresh());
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
            plat::prepare(&native, &place);
            #[cfg(windows)]
            if let Some(latest) = current() {
                plat::reveal(&native, &latest);
                plat::begin_menu_hover(handle.window_id().as_u64(), &latest);
            }
            #[cfg(target_os = "macos")]
            _cx.update(|cx| {
                if let Some(place) = current() {
                    let _ = handle.update(cx, |_, window, cx| {
                        plat::reveal_after_present(window, cx, generation, place);
                    });
                }
            });
        }
    })
    .detach();
}
