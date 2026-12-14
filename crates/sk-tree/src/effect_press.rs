use std::collections::HashMap;

use gpui::{App, MouseButton, PenInput, Pixels, Point, Subscription, VnEffectPress, Window};

use crate::{pointer, tree, windows};

#[derive(Default)]
pub(crate) struct Presses {
    samples: HashMap<u32, VnEffectPress>,
    down: Vec<Contact>,
    pending: Vec<u32>,
    captured: Option<u32>,
    activation: Option<Subscription>,
}

struct Contact {
    pointer: u32,
    targets: Vec<u32>,
    last: Point<Pixels>,
}

impl Presses {
    pub(crate) fn gc(&mut self, live: &impl Fn(u32) -> bool) {
        self.samples.retain(|&id, _| live(id));
        self.down.retain_mut(|c| {
            c.targets.retain(|&id| live(id));
            !c.targets.is_empty()
        });
        self.captured = self
            .captured
            .filter(|&pointer| self.down.iter().any(|c| c.pointer == pointer));
        self.pending.retain(|&id| live(id));
    }

    fn start(&mut self, pointer: u32, targets: Vec<u32>, position: Point<Pixels>, time: f32) {
        if targets.is_empty() || self.down.iter().any(|c| c.pointer == pointer) {
            return;
        }
        for &target in &targets {
            let sample = self.samples.entry(target).or_default();
            sample.press = Some((position, time));
            sample.held = true;
        }
        self.down.push(Contact {
            pointer,
            targets,
            last: position,
        });
    }

    pub(crate) fn moved(&mut self, pointer: u32, position: Point<Pixels>) {
        if let Some(contact) = self.down.iter_mut().find(|c| c.pointer == pointer) {
            contact.last = position;
        }
    }

    fn finish(&mut self, pointer: u32, position: Option<Point<Pixels>>) -> Vec<u32> {
        let Some(index) = self.down.iter().position(|c| c.pointer == pointer) else {
            return Vec::new();
        };
        let Contact { targets, last, .. } = self.down.remove(index);
        if self.captured == Some(pointer) {
            self.captured = None;
        }
        let release = (position.unwrap_or(last), gpui::effect_clock_seconds());
        for target in &targets {
            if let Some(sample) = self.samples.get_mut(target) {
                sample.release = Some(release);
                sample.held = self.down.iter().any(|c| c.targets.contains(target));
            }
        }
        targets
    }

    fn blur(&mut self) {
        while let Some(contact) = self.down.first() {
            let targets = self.finish(contact.pointer, None);
            self.pending.extend(targets);
        }
    }

    pub(crate) fn lost_capture(&mut self, pointer: u32) {
        // Script can release capture outside input dispatch, without a Window.
        let targets = self.finish(pointer, None);
        if !targets.is_empty() {
            self.pending.extend(targets);
            sk_runtime::frames::wake();
        }
    }

    pub(crate) fn capture_primary(&mut self, pointer: u32) {
        self.captured = self
            .down
            .iter()
            .any(|c| c.pointer == pointer)
            .then_some(pointer);
    }

    pub(crate) fn lost_primary(&mut self) {
        if let Some(pointer) = self.captured.take() {
            self.lost_capture(pointer);
        }
    }
}

pub(crate) fn read(window: &Window, tag: u32) -> VnEffectPress {
    windows::here(window, |w| {
        w.effect_presses
            .samples
            .get(&tag)
            .copied()
            .unwrap_or_default()
    })
}

pub(crate) fn primary_button(button: MouseButton, pen: Option<&PenInput>) -> bool {
    pen.map_or(button == MouseButton::Left, |pen| pen.in_contact)
}

fn press_targets(t: &tree::Tree, hit: u32, root: u32, paints: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut targets = Vec::new();
    let path = pointer::visit_path(t, hit, root, |id| {
        if paints(id)
            && !t
                .node(id)
                .and_then(|n| n.computed.as_ref())
                .is_some_and(|cs| cs.extras.pointer_events_none == Some(true))
            && !crate::render::actually_disabled(t, id)
        {
            targets.push(id);
        }
    });
    if path.is_none() {
        targets.clear();
    }
    targets
}

pub(crate) fn begin(
    window: &Window,
    cx: &mut App,
    pointer: u32,
    target: u32,
    position: Point<Pixels>,
) {
    let targets = tree::read_tree(|t| {
        press_targets(t, target, pointer::window_root(t, window), |id| {
            window.vn_effect_press_view(id).is_some()
        })
    });
    if targets.is_empty() {
        return;
    }
    windows::here(window, |w| {
        let presses = &mut w.effect_presses;
        presses.activation.get_or_insert_with(|| {
            window.observe_window_activation(|window, cx| {
                if !window.is_window_active() {
                    windows::here(window, |w| w.effect_presses.blur());
                    flush(window, cx);
                }
            })
        });
        for &target in &targets {
            notify(window, cx, target);
        }
        presses.start(pointer, targets, position, gpui::effect_clock_seconds());
    });
}

pub(crate) fn end_primary(window: &Window, cx: &mut App, position: Option<Point<Pixels>>) {
    let pointer = windows::here(window, |w| pointer::primary_id(window, w));
    end(window, cx, pointer, position);
}

pub(crate) fn end(window: &Window, cx: &mut App, pointer: u32, position: Option<Point<Pixels>>) {
    for target in windows::here(window, |w| w.effect_presses.finish(pointer, position)) {
        notify(window, cx, target);
    }
}

fn notify(window: &Window, cx: &mut App, target: u32) {
    if let Some(view) = window.vn_effect_press_view(target) {
        cx.notify(view);
    }
}

pub(crate) fn flush(window: &Window, cx: &mut App) {
    for target in windows::here(window, |w| std::mem::take(&mut w.effect_presses.pending)) {
        notify(window, cx, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn child(t: &mut tree::Tree, parent: u32, name: &str) -> u32 {
        let tag = t.intern(name);
        let id = t.create_element(tag);
        t.insert(id, parent, 0);
        id
    }

    #[test]
    fn a_descendant_press_reaches_only_painted_inputs_in_its_window() {
        tree::with_tree(|t| {
            let root = t.create_root();
            let button = child(t, root, "button");
            let icon = child(t, button, "span");
            let other = child(t, root, "div");
            assert_eq!(press_targets(t, icon, root, |id| id == button), [button]);
            assert_eq!(press_targets(t, icon, button, |_| true), [icon, button]);
            assert!(press_targets(t, icon, other, |_| true).is_empty());
            assert!(press_targets(t, icon, root, |id| id == other).is_empty());
        });
    }

    #[test]
    fn disabled_and_inert_nodes_skip_only_their_own_press() {
        tree::with_tree(|t| {
            let root = t.create_root();
            let button = child(t, root, "button");
            let icon = child(t, button, "span");
            let disabled = t.intern("disabled");
            t.set_prop(button, disabled, Some(String::new()));
            assert_eq!(press_targets(t, icon, root, |_| true), [icon, root]);
            assert_eq!(press_targets(t, button, root, |_| true), [root]);
            t.set_prop(button, disabled, None);
            for (id, inert) in [(button, true), (icon, false)] {
                let mut cs = sk_css::ComputedStates::default();
                cs.extras.pointer_events_none = Some(inert);
                t.node_mut(id).unwrap().computed = Some(cs);
            }
            assert_eq!(press_targets(t, icon, root, |_| true), [icon, root]);
            assert_eq!(press_targets(t, button, root, |_| true), [root]);
        });
    }

    #[test]
    fn only_a_primary_mouse_button_or_pen_contact_starts_a_mouse_stream_press() {
        assert!(primary_button(MouseButton::Left, None));
        assert!(!primary_button(MouseButton::Right, None));
        assert!(!primary_button(MouseButton::Middle, None));
        let mut pen = PenInput::default();
        assert!(!primary_button(MouseButton::Left, Some(&pen)));
        pen.in_contact = true;
        assert!(primary_button(MouseButton::Left, Some(&pen)));
        assert!(primary_button(MouseButton::Right, Some(&pen)));
    }

    #[test]
    fn moves_do_not_move_the_press_and_up_returns_to_all_original_targets() {
        let mut presses = Presses::default();
        assert!(presses.finish(1, Some(at(10., 5.))).is_empty());
        assert!(presses.samples.is_empty());
        let (button, icon, targets) = tree::with_tree(|t| {
            let root = t.create_root();
            let button = child(t, root, "button");
            let icon = child(t, button, "span");
            (button, icon, press_targets(t, icon, root, |id| id != root))
        });
        for (capture, up) in [
            (false, at(15., 12.)),
            (true, at(-40., 110.)),
            (false, at(300., 200.)),
        ] {
            presses.start(1, targets.clone(), at(20., 15.), 1.);
            if capture {
                presses.capture_primary(1);
            }
            presses.moved(1, at(250., -50.));
            for id in [icon, button] {
                assert_eq!(presses.samples[&id].press, Some((at(20., 15.), 1.)));
                assert!(presses.samples[&id].held);
            }
            assert_eq!(presses.finish(1, Some(up)), [icon, button]);
            presses.lost_primary();
            assert_eq!(presses.samples[&icon].release.unwrap().0, up);
            assert_eq!(
                presses.samples[&icon].release,
                presses.samples[&button].release
            );
            assert!(presses.samples.values().all(|sample| !sample.held));
            assert!(presses.pending.is_empty());
        }
    }

    #[test]
    fn cancellation_and_lost_capture_release_once_at_the_last_position() {
        let mut presses = Presses::default();
        for pointer in [1, 2, 3, 4] {
            presses.start(pointer, vec![42, 41], at(20., 15.), 1.);
            presses.moved(pointer, at(200., -10.));
            match pointer {
                1 => {
                    presses.capture_primary(pointer);
                    presses.lost_primary();
                }
                4 => presses.lost_capture(pointer),
                _ => assert_eq!(presses.finish(pointer, None), [42, 41]),
            }
            assert!(presses.finish(pointer, Some(at(0., 0.))).is_empty());
            assert!(presses.samples.values().all(|sample| !sample.held));
            assert_eq!(presses.samples[&42].release, presses.samples[&41].release);
            let (last, time) = presses.samples[&42].release.unwrap();
            assert_eq!(last, at(200., -10.));
            assert!(time >= 0.);
        }
        assert_eq!(presses.pending, [42, 41, 42, 41]);
    }

    #[test]
    fn touches_on_siblings_keep_the_parent_held_until_the_last_lifts() {
        let mut presses = Presses::default();
        let (parent, a, b) = tree::with_tree(|t| {
            let parent = t.create_root();
            let a = child(t, parent, "span");
            let b = child(t, parent, "span");
            (
                parent,
                press_targets(t, a, parent, |_| true),
                press_targets(t, b, parent, |_| true),
            )
        });
        for (first, last) in [(3, 4), (4, 3)] {
            presses.start(3, a.clone(), at(20., 15.), 1.);
            presses.start(4, b.clone(), at(70., 30.), 2.);
            presses.finish(first, Some(at(10., 10.)));
            assert_eq!(presses.samples[&a[0]].held, first != 3);
            assert_eq!(presses.samples[&b[0]].held, first != 4);
            let sample = presses.samples[&parent];
            assert_eq!(sample.press, Some((at(70., 30.), 2.)));
            assert_eq!(sample.release.unwrap().0, at(10., 10.));
            assert!(sample.held);
            presses.finish(last, Some(at(5., 8.)));
            assert!(presses.samples.values().all(|sample| !sample.held));
            assert_eq!(presses.samples[&parent].release.unwrap().0, at(5., 8.));
        }
    }

    #[test]
    fn removal_mid_press_keeps_the_survivors_until_release() {
        for (removed, remaining) in [(42, 41), (41, 42)] {
            let mut presses = Presses::default();
            presses.start(1, vec![42, 41], at(20., 15.), 1.);
            presses.capture_primary(1);
            presses.gc(&|id| id != removed);
            assert!(!presses.samples.contains_key(&removed));
            assert!(presses.samples[&remaining].held);
            presses.lost_primary();
            assert_eq!(presses.pending, [remaining]);
            assert!(!presses.samples[&remaining].held);
            assert!(presses.down.is_empty());
        }
    }

    #[test]
    fn focus_loss_ends_all_contacts_and_removed_targets_leave_no_state() {
        let mut presses = Presses::default();
        presses.start(1, vec![42, 41], at(20., 15.), 1.);
        presses.start(3, vec![43, 41], at(70., 30.), 2.);
        presses.moved(3, at(80., 40.));
        presses.blur();
        assert!(presses.down.is_empty());
        assert_eq!(presses.pending, [42, 41, 43, 41]);
        assert!(presses.samples.values().all(|sample| !sample.held));
        assert_eq!(presses.samples[&43].release.unwrap().0, at(80., 40.));
        presses.gc(&|id| id != 43);
        assert!(!presses.samples.contains_key(&43));
        assert_eq!(presses.pending, [42, 41, 41]);
    }
}
