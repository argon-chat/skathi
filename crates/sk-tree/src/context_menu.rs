use std::cell::RefCell;

use gpui::{AnyElement, App, Context, Window, WindowBackgroundAppearance};

use crate::popup::{self, Placement, Slot};
use crate::windows::{self, Rect, WinKey};

pub(crate) mod aim;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowCorner {
    #[default]
    System,
    None,
    Small,
    Round,
}

impl WindowCorner {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "system" => Self::System,
            "none" => Self::None,
            "small" => Self::Small,
            "round" => Self::Round,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct MenuStyle {
    pub backdrop: WindowBackgroundAppearance,
    pub corner: WindowCorner,
    pub shadow: bool,
}

#[cfg(windows)]
pub fn set_window_corner(window: &Window, corner: WindowCorner) {
    popup::set_window_corner(window, corner);
}

#[cfg(target_os = "macos")]
pub fn set_window_shadow(window: &Window, shadow: bool) {
    popup::set_window_shadow(window, shadow);
}

#[derive(Clone, Copy)]
pub(crate) struct Menu {
    pub root: u32,
    pub anchor: u32,
    owner: WinKey,
    point: Option<(f32, f32)>,
    bounds_in_owner: Option<Rect>,
    pub parent: u32,
    aim: Option<aim::Aim>,
    layout_revision: u64,
    pub debug_aim: bool,
    pub placement: Placement,
    pub style: MenuStyle,
    pub prepare_window: fn(&Window, &App) -> Option<gpui::Rgba>,
}

#[cfg(test)]
impl Menu {
    pub(crate) fn beside_for_test(root: u32, anchor: u32, parent: u32) -> Self {
        Self {
            root,
            anchor,
            owner: windows::primary(),
            point: None,
            bounds_in_owner: None,
            parent,
            aim: None,
            layout_revision: 0,
            debug_aim: false,
            placement: Placement::Beside,
            style: MenuStyle {
                backdrop: WindowBackgroundAppearance::Opaque,
                corner: WindowCorner::Round,
                shadow: true,
            },
            prepare_window: |_, _| None,
        }
    }
}

thread_local! {
    static MENUS: RefCell<Vec<Menu>> = const { RefCell::new(Vec::new()) };
}

/// Opens a retained DOM subtree as an owned popup at a point or against an element.
pub fn open(
    root: u32,
    anchor: u32,
    point: Option<(f32, f32)>,
    submenu: bool,
    parent: u32,
    debug_aim: bool,
    backdrop: WindowBackgroundAppearance,
    prepare_window: fn(&Window, &App) -> Option<gpui::Rgba>,
) {
    open_with_style(
        root,
        anchor,
        point,
        submenu,
        parent,
        debug_aim,
        false,
        MenuStyle {
            backdrop,
            corner: WindowCorner::Round,
            shadow: true,
        },
        prepare_window,
    );
}

pub fn open_with_style(
    root: u32,
    anchor: u32,
    point: Option<(f32, f32)>,
    submenu: bool,
    parent: u32,
    debug_aim: bool,
    above: bool,
    style: MenuStyle,
    prepare_window: fn(&Window, &App) -> Option<gpui::Rgba>,
) {
    let owner = windows::window_of_node(anchor);
    let placement = if submenu {
        Placement::Beside
    } else if point.is_some() {
        Placement::Point
    } else if above {
        Placement::Above
    } else {
        Placement::Below
    };
    MENUS.with(|menus| {
        let mut menus = menus.borrow_mut();
        menus.retain(|m| m.root != root);
        menus.push(Menu {
            root,
            anchor,
            owner,
            point,
            bounds_in_owner: None,
            parent,
            aim: None,
            layout_revision: 0,
            debug_aim,
            placement,
            style,
            prepare_window,
        });
    });
    crate::set_popped_out(root, true);
    crate::tree::with_tree(|t| {
        t.touch_repaint(root);
        t.touch(anchor);
    });
}

pub fn set_style(root: u32, style: MenuStyle, cx: &mut App) {
    let owner = MENUS.with_borrow_mut(|menus| {
        let menu = menus
            .iter_mut()
            .find(|menu| menu.root == root && menu.style != style)?;
        menu.style = style;
        Some((menu.owner, menu.anchor))
    });
    if let Some((owner, anchor)) = owner {
        crate::tree::with_tree(|t| {
            t.touch_repaint(root);
            t.touch_repaint(anchor);
        });
        if let Some(handle) = popup::handle_of(owner, cx) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    crate::render::request_repaint(window, cx)
                });
            });
        }
    }
}

/// Routes the active row's arrow key to its range while the owner keeps keyboard focus.
pub fn step_range(id: u32, forward: bool, cx: &mut App) -> bool {
    crate::range::menu_step(id, forward, cx)
}

pub(crate) fn placed(root: u32, bounds: Rect, cx: &mut App) {
    MENUS.with_borrow_mut(|menus| {
        let Some(m) = menus.iter_mut().find(|m| m.root == root) else {
            return;
        };
        if m.bounds_in_owner == Some(bounds) {
            return;
        }
        m.bounds_in_owner = Some(bounds);
        if m.debug_aim && m.aim.is_some() {
            aim::reposition(m.parent, root, aim::Zone::new(m.aim, Some(bounds)));
            refresh_owner(m.owner, cx);
        }
    });
}

fn refresh_owner(owner: WinKey, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(handle) = popup::handle_of(owner, cx) {
            let _ = handle.update(cx, |_, window, _| {
                window.on_next_frame(|window, _| window.refresh());
            });
        }
    });
}

/// The owner measures the menu at its intrinsic size, even when the changed nodes
/// live in a different window. Wake it once per change to the menu subtree.
pub(crate) fn refresh_layout(cx: &mut App) {
    MENUS.with_borrow_mut(|menus| {
        for menu in menus {
            if let Some(revision) =
                crate::tree::read_tree(|tree| tree.node(menu.root).map(|node| node.sub_rev))
                && menu.layout_revision != revision
            {
                menu.layout_revision = revision;
                refresh_owner(menu.owner, cx);
            }
        }
    });
}

#[derive(PartialEq, Eq)]
pub enum PointerAt {
    Trigger,
    Row,
    Gap,
    Reset,
}

/// Updates the submenu approach and returns whether the crossed row should yield.
pub fn pointer(root: u32, p: (f32, f32), at: PointerAt) -> bool {
    MENUS.with_borrow_mut(|menus| {
        let Some(m) = menus
            .iter_mut()
            .find(|m| m.root == root && m.placement == Placement::Beside)
        else {
            return false;
        };
        if at == PointerAt::Reset {
            m.aim = None;
            return false;
        }
        if at == PointerAt::Trigger {
            m.aim = Some(aim::Aim::on_trigger(m.aim, p));
            if !m.debug_aim {
                return false;
            }
        }
        let zone = aim::Zone::new(m.aim, m.bounds_in_owner);
        let hit = zone.hit(p);
        if at != PointerAt::Trigger {
            if let (Some(a), Some(d)) = (&mut m.aim, hit) {
                a.advance(d, p.0);
            }
        }
        if m.debug_aim {
            let state = if at == PointerAt::Trigger {
                aim::State::Tracking
            } else if hit.is_some() {
                aim::State::Held
            } else if at == PointerAt::Row {
                aim::State::Released
            } else {
                aim::State::Tracking
            };
            aim::record(m.parent, root, zone, state, p);
            sk_runtime::with_app(|cx| refresh_owner(m.owner, cx));
        }
        hit.is_some()
    })
}

/// Closes a menu and cancels a pending native open for the same subtree.
pub fn close(root: u32, cx: &mut App) -> bool {
    close_replaced(root, false, cx)
}

/// [`close`]; `replaced` when a sibling submenu opens in its place.
pub fn close_replaced(root: u32, replaced: bool, cx: &mut App) -> bool {
    let (menu, parent_open) = MENUS.with(|menus| {
        let mut menus = menus.borrow_mut();
        let Some(i) = menus.iter().position(|m| m.root == root) else {
            return (None, false);
        };
        let menu = menus.remove(i);
        let parent_open = menu.parent != 0 && menus.iter().any(|m| m.root == menu.parent);
        (Some(menu), parent_open)
    });
    if let Some(menu) = menu {
        if menu.debug_aim {
            aim::clear(root);
        }
        popup::close_level(Slot::Menu(root), menu.anchor, replaced && parent_open, cx);
        crate::set_popped_out(root, false);
        crate::tree::with_tree(|t| {
            t.touch_repaint(root);
            t.touch(menu.anchor);
        });
        return true;
    }
    false
}

pub(crate) fn dismiss(root: u32, cx: &mut App) {
    if !close(root, cx) {
        return;
    }
    sk_runtime::with_published_app(cx, || {
        sk_runtime::JsRuntime::try_with(|rt| {
            let ctx = rt.ctx();
            if let Ok(callback) = ctx.global_get("__sk_context_menu_dismiss") {
                use sk_runtime::redjs::api::Value;
                let _ = ctx.call(
                    callback,
                    Value::undefined(),
                    &[Value::number(f64::from(root))],
                );
                ctx.drain_microtasks();
            }
        });
    });
}

pub(crate) fn deactivate(window: &Window, cx: &mut App) {
    if let Some(root) = root_menu(window) {
        cx.defer(move |cx| dismiss(root, cx));
    }
}

fn root_menu(window: &Window) -> Option<u32> {
    let owner = windows::key(window);
    MENUS.with(|menus| {
        menus
            .borrow()
            .iter()
            .find(|m| m.owner == owner)
            .map(|m| m.root)
    })
}

#[cfg(target_os = "macos")]
pub fn minimize_owner(window: &Window, cx: &mut App) {
    let Some(root) = root_menu(window) else {
        window.minimize_window();
        return;
    };
    let owner = window.window_handle();
    cx.defer(move |cx| {
        dismiss(root, cx);
        // Dismissal queues removal of the AppKit child panels. Miniaturize their owner
        // after those updates have detached them and the JS menu stack has closed.
        cx.defer(move |cx| {
            let _ = owner.update(cx, |_, window, _| window.minimize_window());
        });
    });
}

pub(crate) fn layer<V: 'static>(
    tree: &crate::tree::Tree,
    window: &mut Window,
    cx: &mut Context<V>,
    mut build: impl FnMut(
        u32,
        &mut Window,
        &mut Context<V>,
    ) -> (
        AnyElement,
        (crate::render::Inherited, gpui::TextStyleRefinement),
    ),
) -> Vec<AnyElement> {
    let owner = windows::key(window);
    let menus: Vec<_> = MENUS.with(|menus| {
        menus
            .borrow()
            .iter()
            .filter(|m| m.owner == owner)
            .copied()
            .collect()
    });
    menus
        .into_iter()
        .filter_map(|menu| {
            if tree.node(menu.root).is_none() || tree.node(menu.anchor).is_none() {
                cx.defer(move |cx| dismiss(menu.root, cx));
                return None;
            }
            let (child, text) = crate::cache::measure_intrinsic(|| build(menu.root, window, cx));
            let paint = popup::MenuPaint {
                revision: tree.sub_rev(menu.root),
                environment: crate::env(),
                text,
                live: crate::cache::popup_live(tree, menu.root),
            };
            let anchor: Option<Rect> = menu.point.map(|(x, y)| (x, y, 0.0, 0.0));
            Some(popup::menu_element(menu, anchor, child, paint))
        })
        .collect()
}
