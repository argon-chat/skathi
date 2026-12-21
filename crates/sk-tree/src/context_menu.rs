use std::cell::RefCell;

use gpui::{AnyElement, App, Context, Window, WindowBackgroundAppearance};

use crate::popup::{self, Placement, Slot};
use crate::windows::{self, Rect, WinKey};

pub(crate) mod aim;

pub use aim::Verdict;

/// How a crossed row decides whether an open submenu stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AimPolicy {
    /// A fixed wedge from the approach to the submenu holds it, with no time limit.
    #[default]
    Wedge,
    /// Held only while the pointer moves toward the submenu; a fast vertical pass opens nothing.
    Motion,
    /// The row under the pointer always wins.
    None,
}

impl AimPolicy {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "wedge" => Self::Wedge,
            "motion" => Self::Motion,
            "none" => Self::None,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum WindowCorner {
    #[default]
    System,
    None,
    Small,
    Round,
    /// A radius of the window's own, CSS px. Not for menus.
    Radius(f64),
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

    /// The name [`Self::parse`] takes; a radius has none.
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::None => "none",
            Self::Small => "small",
            Self::Round => "round",
            Self::Radius(_) => "",
        }
    }

    pub fn radius(px: f64) -> Option<Self> {
        ((px as f32).is_finite() && px >= 0.).then_some(Self::Radius(px))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct MenuStyle {
    pub backdrop: WindowBackgroundAppearance,
    pub corner: WindowCorner,
    pub shadow: bool,
}

#[cfg(windows)]
pub fn set_window_corner(window: &mut Window, corner: WindowCorner) {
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
    policy: AimPolicy,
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
            policy: AimPolicy::Wedge,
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
            policy: AimPolicy::Wedge,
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
    /// The pointer has not moved since a [`Verdict::Wait`].
    Settle,
}

/// Sets how the submenu opened at `root` answers its parent's pointer.
pub fn set_aim(root: u32, policy: AimPolicy) {
    let open: Vec<u32> = MENUS.with_borrow_mut(|menus| {
        if let Some(m) = menus.iter_mut().find(|m| m.root == root) {
            m.policy = policy;
        }
        menus
            .iter()
            .map(|m| m.root)
            .filter(|&r| r != root)
            .collect()
    });
    aim::retain_motions(&open);
}

/// [`pointer`] under the submenu's [`AimPolicy`]; `row` is the crossed row's node, 0 between rows.
pub fn aim_pointer(root: u32, p: (f32, f32), at: PointerAt, row: u32) -> Verdict {
    aim_pointer_at(root, p, at, row, aim::now())
}

fn aim_pointer_at(root: u32, p: (f32, f32), at: PointerAt, row: u32, t: f64) -> Verdict {
    let found = MENUS.with_borrow(|menus| {
        menus
            .iter()
            .find(|m| m.root == root && m.placement == Placement::Beside)
            .map(|m| (m.policy, m.bounds_in_owner, m.debug_aim, m.parent, m.owner))
    });
    let Some((policy, bounds, debug_aim, parent, owner)) = found else {
        return Verdict::Row;
    };
    if policy == AimPolicy::Wedge {
        if at == PointerAt::Settle {
            return Verdict::Row;
        }
        return if pointer(root, p, at) {
            Verdict::Hold
        } else {
            Verdict::Row
        };
    }
    let verdict = aim::with_motion(root, |motion| match at {
        PointerAt::Reset => {
            motion.clear();
            Verdict::Row
        }
        PointerAt::Trigger => {
            // Back on the trigger: the time on a row starts again with the next visit, the motion goes on.
            motion.add(p, t);
            motion.release();
            Verdict::Row
        }
        _ if policy == AimPolicy::None => Verdict::Row,
        PointerAt::Settle => motion.settle(t),
        PointerAt::Row | PointerAt::Gap => {
            let row = if at == PointerAt::Row { row } else { 0 };
            motion.on_move(p, t, row, bounds.map(|b| aim::Target::new(b, p)))
        }
    });
    if debug_aim && at != PointerAt::Reset {
        let state = match (&at, verdict) {
            (PointerAt::Trigger, _) => aim::State::Tracking,
            (_, Verdict::Row) => aim::State::Released,
            _ => aim::State::Held,
        };
        aim::record(parent, root, aim::Zone::default(), state, p);
        sk_runtime::with_app(|cx| refresh_owner(owner, cx));
    }
    verdict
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

#[derive(Clone, Copy)]
pub(crate) enum CloseReason {
    Outside,
    Blur,
    Close,
}

impl CloseReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Outside => "outside",
            Self::Blur => "blur",
            Self::Close => "close",
        }
    }
}

pub(crate) fn dismiss(root: u32, reason: CloseReason, cx: &mut App) {
    if !close(root, cx) {
        return;
    }
    sk_runtime::with_published_app(cx, || notify_dismissed(root, reason));
}

fn notify_dismissed(root: u32, reason: CloseReason) {
    sk_runtime::JsRuntime::try_with(|rt| {
        let ctx = rt.ctx();
        if let Ok(callback) = ctx.global_get("__sk_context_menu_dismiss") {
            use sk_runtime::redjs::api::Value;
            let _ = ctx.call(
                callback,
                Value::undefined(),
                &[Value::number(f64::from(root)), ctx.string(reason.as_str())],
            );
            ctx.drain_microtasks();
        }
    });
}

pub(crate) fn deactivate(window: &Window, cx: &mut App) {
    if let Some(root) = root_menu(window) {
        cx.defer(move |cx| dismiss(root, CloseReason::Blur, cx));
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
        dismiss(root, CloseReason::Blur, cx);
        // Dismissal queues removal of the AppKit child panels. Miniaturize their owner
        // after those updates have detached them and the JS menu stack has closed.
        cx.defer(move |cx| {
            let _ = owner.update(cx, |_, window, _| window.minimize_window());
        });
    });
}

/// The menus `window` draws. A submenu belongs to its parent's popup, and waits for one that has not
/// drawn yet; without native popups it is drawn where its parent is.
fn drawn_in(
    menus: &mut [Menu],
    window: WinKey,
    native: bool,
    window_of: impl Fn(u32) -> WinKey,
    root_of: impl Fn(WinKey) -> u32,
) -> Vec<Menu> {
    let mut drawn = Vec::new();
    for i in 0..menus.len() {
        let mut menu = menus[i];
        if menu.parent != 0 {
            if menu.owner != window && window_of(menu.anchor) == window {
                menu.owner = window;
            }
            let parent = menus.iter().find(|m| m.root == menu.parent);
            if let Some(parent) = parent.filter(|_| root_of(menu.owner) != menu.parent) {
                if native {
                    continue;
                }
                menu.owner = parent.owner;
            }
            menus[i].owner = menu.owner;
        }
        if menu.owner == window {
            drawn.push(menu);
        }
    }
    drawn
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
    let menus = MENUS.with_borrow_mut(|menus| {
        drawn_in(
            menus,
            owner,
            popup::native(),
            |node| windows::window_of_node_in(tree, node),
            windows::root_of,
        )
    });
    menus
        .into_iter()
        .filter_map(|menu| {
            if tree.node(menu.root).is_none() || tree.node(menu.anchor).is_none() {
                cx.defer(move |cx| dismiss(menu.root, CloseReason::Close, cx));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_dismissal_delivers_root_and_cause_to_js() {
        sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                rt.ctx().eval("globalThis.menuCloses = []; globalThis.__sk_context_menu_dismiss = (root, reason) => { menuCloses.push([root, reason]); Promise.resolve().then(() => menuCloses.push('settled')); };").unwrap();
            });
            notify_dismissed(41, CloseReason::Outside);
            notify_dismissed(42, CloseReason::Blur);
            notify_dismissed(43, CloseReason::Close);
            sk_runtime::JsRuntime::with(|rt| {
                let value = rt.ctx().eval("JSON.stringify(menuCloses)").unwrap();
                assert_eq!(
                    rt.ctx().to_rust_string(value).unwrap(),
                    r#"[[41,"outside"],"settled",[42,"blur"],"settled",[43,"close"],"settled"]"#
                );
                rt.ctx().eval("delete globalThis.menuCloses; delete globalThis.__sk_context_menu_dismiss;").unwrap();
            });
        });
    }

    /// Menus 10, 20 and 30, each opened from a row of the one before (11, 21) before any popup drew.
    fn stack(top: WinKey, rest: WinKey) -> [Menu; 3] {
        let mut menus = [(10, 1, 0), (20, 11, 10), (30, 21, 20)]
            .map(|(root, anchor, parent)| Menu::beside_for_test(root, anchor, parent));
        menus[0].placement = Placement::Below;
        menus[0].owner = top;
        menus[1].owner = rest;
        menus[2].owner = rest;
        menus
    }

    /// The menus `window` draws once menu `n` of the stack is painted in window `popups[n]`, with the
    /// markup of the others in `document`.
    fn draws(
        menus: &mut [Menu; 3],
        window: WinKey,
        native: bool,
        document: WinKey,
        popups: &[WinKey],
    ) -> Vec<u32> {
        let popup = |row: u32| popups.get(((row - 1) / 10).wrapping_sub(1) as usize);
        drawn_in(
            menus,
            window,
            native,
            |row| popup(row).copied().unwrap_or(document),
            |window| {
                let at = popups.iter().position(|&p| p == window);
                at.map_or(1, |i| (i as u32 + 1) * 10)
            },
        )
        .iter()
        .map(|m| m.root)
        .collect()
    }

    const MAIN: WinKey = 1;
    const POPOUT: WinKey = 2;
    const POPUPS: [WinKey; 2] = [3, 4];

    #[test]
    fn levels_opened_before_the_first_frame_each_wait_for_their_parents_popup() {
        let mut menus = stack(MAIN, MAIN);
        assert_eq!(draws(&mut menus, MAIN, true, MAIN, &[]), [10]);
        assert_eq!(draws(&mut menus, POPUPS[0], true, MAIN, &POPUPS[..1]), [20]);
        assert_eq!(draws(&mut menus, MAIN, true, MAIN, &POPUPS[..1]), [10]);
        assert_eq!(draws(&mut menus, POPUPS[1], true, MAIN, &POPUPS), [30]);
        assert_eq!(draws(&mut menus, POPUPS[0], true, MAIN, &POPUPS), [20]);
        assert_eq!(menus.map(|m| m.owner), [MAIN, POPUPS[0], POPUPS[1]]);
    }

    #[test]
    fn a_submenu_waits_when_its_menu_opened_from_another_window_than_its_markup() {
        let mut menus = stack(POPOUT, MAIN);
        assert_eq!(draws(&mut menus, MAIN, true, MAIN, &[]), [0; 0]);
        assert_eq!(draws(&mut menus, POPOUT, true, MAIN, &[]), [10]);
        assert_eq!(draws(&mut menus, POPUPS[0], true, MAIN, &POPUPS[..1]), [20]);
        assert_eq!(draws(&mut menus, MAIN, true, MAIN, &POPUPS[..1]), [0; 0]);
    }

    #[test]
    fn a_failed_popup_leaves_no_submenu_waiting() {
        let mut menus = stack(POPOUT, MAIN);
        assert_eq!(draws(&mut menus, POPOUT, true, MAIN, &[]), [10]);
        assert_eq!(draws(&mut menus, POPOUT, false, MAIN, &[]), [10, 20, 30]);
        assert_eq!(draws(&mut menus, MAIN, false, MAIN, &[]), [0; 0]);

        let mut menus = stack(MAIN, MAIN);
        draws(&mut menus, POPUPS[0], true, MAIN, &POPUPS[..1]);
        assert_eq!(
            draws(&mut menus, POPUPS[0], false, MAIN, &POPUPS[..1]),
            [20, 30]
        );
        assert_eq!(draws(&mut menus, MAIN, false, MAIN, &POPUPS[..1]), [10]);
    }

    const ROOT: u32 = 900;

    fn submenu(policy: AimPolicy) {
        MENUS.with_borrow_mut(|menus| {
            menus.retain(|m| m.root != ROOT);
            menus.push(Menu {
                root: ROOT,
                anchor: 901,
                owner: windows::UNBOUND,
                point: None,
                bounds_in_owner: Some((251., 33., 200., 245.)),
                parent: 1,
                aim: None,
                policy,
                layout_revision: 0,
                debug_aim: false,
                placement: Placement::Beside,
                style: MenuStyle {
                    backdrop: WindowBackgroundAppearance::Opaque,
                    corner: WindowCorner::Round,
                    shadow: true,
                },
                prepare_window: |_, _| None,
            });
        });
        aim::retain_motions(&[]);
    }

    /// Along the trigger row (38..71) to x 200, then a step of 33 px in 96 ms onto the next row's middle,
    /// then a sample at the same point 250 ms later. Returns the verdicts off the trigger row.
    fn step_and_rest() -> Vec<Verdict> {
        let mut out = Vec::new();
        let mut at = |p: (f32, f32), t: f64| {
            if p.1 < 71. {
                aim_pointer_at(ROOT, p, PointerAt::Trigger, 0, t);
            } else {
                out.push(aim_pointer_at(ROOT, p, PointerAt::Row, 902, t));
            }
        };
        for i in 0..=6 {
            at((150. + 50. * i as f32 / 6., 55.), 8. * f64::from(i));
        }
        for i in 1..=12 {
            at(
                (200. + i as f32 / 12., 55. + 33. * i as f32 / 12.),
                48. + 8. * f64::from(i),
            );
        }
        at((201., 88.), 48. + 96. + 250.);
        out
    }

    /// Diagonally off the trigger row toward the submenu, then a pause of 250 ms on the row below.
    fn diagonal_and_pause() -> [Verdict; 2] {
        aim_pointer_at(ROOT, (180., 55.), PointerAt::Trigger, 0, 0.);
        aim_pointer_at(ROOT, (200., 55.), PointerAt::Trigger, 0, 8.);
        [
            aim_pointer_at(ROOT, (215., 75.), PointerAt::Row, 902, 16.),
            aim_pointer_at(ROOT, (215., 75.), PointerAt::Row, 902, 266.),
        ]
    }

    #[test]
    fn the_default_policy_is_the_wedge_and_keeps_its_hold_through_a_pause() {
        assert_eq!(AimPolicy::default(), AimPolicy::Wedge);
        assert_eq!(AimPolicy::parse("wedge"), Some(AimPolicy::Wedge));
        assert_eq!(AimPolicy::parse("Motion"), None);
        submenu(AimPolicy::Wedge);
        assert_eq!(diagonal_and_pause(), [Verdict::Hold, Verdict::Hold]);
        submenu(AimPolicy::Wedge);
        let step = step_and_rest();
        assert!(step.iter().all(|v| *v == Verdict::Hold), "{step:?}");
    }

    #[test]
    fn the_wedge_answers_as_pointer_does() {
        submenu(AimPolicy::Wedge);
        pointer(ROOT, (180., 55.), PointerAt::Trigger);
        pointer(ROOT, (200., 55.), PointerAt::Trigger);
        let samples = [(215., 75.), (230., 120.), (200., 20.), (240., 90.)];
        let wedge: Vec<_> = samples
            .iter()
            .map(|&p| aim_pointer_at(ROOT, p, PointerAt::Row, 902, 0.) == Verdict::Hold)
            .collect();
        submenu(AimPolicy::Wedge);
        pointer(ROOT, (180., 55.), PointerAt::Trigger);
        pointer(ROOT, (200., 55.), PointerAt::Trigger);
        let direct: Vec<_> = samples
            .iter()
            .map(|&p| pointer(ROOT, p, PointerAt::Row))
            .collect();
        assert_eq!(wedge, direct);
        assert!(wedge[0]);
    }

    #[test]
    fn motion_lets_the_step_take_the_row_at_once() {
        submenu(AimPolicy::Motion);
        assert_eq!(step_and_rest().first(), Some(&Verdict::Row));
        submenu(AimPolicy::Motion);
        let [moving, paused] = diagonal_and_pause();
        assert_eq!(moving, Verdict::Wait(aim::REST));
        assert_eq!(paused, Verdict::Wait(aim::REST));
        assert_eq!(
            aim_pointer_at(ROOT, (215., 75.), PointerAt::Settle, 902, 266. + aim::REST),
            Verdict::Row
        );
    }

    #[test]
    fn motion_holds_a_diagonal_then_lets_go_after_the_rest() {
        submenu(AimPolicy::Motion);
        for i in 0..=3 {
            let p = (200. + 6. * i as f32, 55. + 4. * i as f32);
            aim_pointer_at(ROOT, p, PointerAt::Trigger, 0, 8. * f64::from(i));
        }
        assert_eq!(
            aim_pointer_at(ROOT, (230., 75.), PointerAt::Row, 902, 40.),
            Verdict::Wait(aim::REST)
        );
        assert_eq!(
            aim_pointer_at(ROOT, (230., 75.), PointerAt::Settle, 902, 40. + aim::REST),
            Verdict::Row
        );
        aim_pointer_at(ROOT, (0., 0.), PointerAt::Reset, 0, 200.);
    }

    #[test]
    fn motion_counts_a_row_visit_from_its_start_after_the_trigger() {
        submenu(AimPolicy::Motion);
        aim_pointer_at(ROOT, (214., 40.), PointerAt::Trigger, 0, 0.);
        assert_eq!(
            aim_pointer_at(ROOT, (214., 100.), PointerAt::Row, 902, 8.),
            Verdict::Wait(aim::IDLE)
        );
        aim_pointer_at(ROOT, (214., 40.), PointerAt::Trigger, 0, 16.);
        // A second fast pass: its time on the row starts now, not at the first pass.
        assert_eq!(
            aim_pointer_at(ROOT, (214., 100.), PointerAt::Row, 902, 72.),
            Verdict::Wait(aim::IDLE)
        );
        // A visit that goes on still yields after CROSS.
        assert_eq!(
            aim_pointer_at(ROOT, (214., 160.), PointerAt::Row, 902, 72. + aim::CROSS),
            Verdict::Row
        );
    }

    #[test]
    fn none_never_holds() {
        submenu(AimPolicy::None);
        for i in 0..=3 {
            let p = (200. + 6. * i as f32, 55. + 4. * i as f32);
            aim_pointer_at(ROOT, p, PointerAt::Trigger, 0, 8. * f64::from(i));
        }
        assert_eq!(
            aim_pointer_at(ROOT, (230., 75.), PointerAt::Row, 902, 40.),
            Verdict::Row
        );
        assert_eq!(
            aim_pointer_at(ROOT, (230., 75.), PointerAt::Gap, 0, 48.),
            Verdict::Row
        );
    }
}
