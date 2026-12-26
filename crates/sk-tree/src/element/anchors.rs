//! Rectangles of a picture that the element's children stand by, through CSS anchor positioning.

use gpui::support::collections::FxHashMap;
use gpui::{point, Bounds, Pixels, Point, SharedString, TransformationMatrix};

use super::kept::{Kept, View};
use super::{with, Canvas, ElementContext, Rect};
use crate::tree::Tree;

#[derive(Clone, Copy, PartialEq)]
enum Owner {
    Part(u32),
    /// `paint`, outside any part.
    Paint,
    /// [`ElementContext::set_anchor`], until it is removed.
    Element,
}

#[derive(Clone, Copy, PartialEq)]
struct Anchor {
    owner: Owner,
    world: u32,
    /// In the units of the world, or in CSS pixels from `pin`.
    rect: Bounds<Pixels>,
    pin: Option<Point<f32>>,
}

#[derive(Default)]
pub(super) struct Anchors {
    by_name: FxHashMap<SharedString, Anchor>,
    /// The names of [`Owner::Paint`].
    painted: Vec<SharedString>,
    /// How far each part that was moved is from where it was painted.
    offsets: FxHashMap<u32, Point<f32>>,
    version: u64,
}

impl Anchors {
    /// It changes when an anchor may have moved.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn moved(&mut self) {
        if !self.by_name.is_empty() {
            self.version += 1;
        }
    }

    pub fn move_part(&mut self, part: u32, offset: Point<f32>) {
        self.offsets.insert(part, offset);
        self.moved();
    }

    pub fn offset(&self, part: u32) -> Point<f32> {
        self.offsets.get(&part).copied().unwrap_or_default()
    }

    fn put(&mut self, name: SharedString, anchor: Anchor) {
        self.by_name.insert(name, anchor);
        self.version += 1;
    }

    fn drop_of(&mut self, name: &str, owner: Owner) {
        if self.by_name.get(name).is_some_and(|a| a.owner == owner) {
            self.by_name.remove(name);
            self.version += 1;
        }
    }

    pub fn drop_part(&mut self, part: u32, names: &mut Vec<SharedString>) {
        self.offsets.remove(&part);
        self.forget(names, Some(part));
    }

    /// Drops the anchors a part recorded: `names`, which are left empty.
    pub fn forget(&mut self, names: &mut Vec<SharedString>, part: Option<u32>) {
        for name in names.drain(..) {
            self.drop_of(&name, part.map_or(Owner::Paint, Owner::Part));
        }
    }

    /// Ends a paint, which recorded `names` outside its parts.
    pub fn keep(&mut self, names: Vec<SharedString>) {
        for name in std::mem::replace(&mut self.painted, names) {
            if !self.painted.contains(&name) {
                self.drop_of(&name, Owner::Paint);
            }
        }
    }

    pub fn clear(&mut self) {
        let version = self.version + 1;
        *self = Self {
            version,
            ..Self::default()
        };
    }
}

impl Kept {
    fn set_anchor(&mut self, name: SharedString, anchor: Anchor) -> bool {
        if !name.starts_with("--") || name.len() < 3 {
            let message = format!(
                "the anchor name {name:?} was left out: it needs two hyphens in front, as the \
                 names of CSS do (\"--title\")"
            );
            self.advise("anchor-name", &message);
            return false;
        }
        let bounds = Rect::from(anchor.rect);
        let numbers = [bounds.x, bounds.y, bounds.width, bounds.height];
        let pin = anchor.pin.unwrap_or_default();
        if !numbers
            .iter()
            .chain([&pin.x, &pin.y])
            .all(|v| v.is_finite())
        {
            let message = format!("the anchor {name} was left out: its rectangle is not finite");
            self.advise("anchor-rect", &message);
            return false;
        }
        self.anchors.put(name, anchor);
        true
    }
}

impl Canvas<'_> {
    /// Names a rectangle for the element's children, which stand by it with CSS anchor
    /// positioning: `position-anchor: --title; top: anchor(bottom)`. The name starts with two
    /// hyphens and is known inside this element only.
    ///
    /// An anchor recorded in a part moves with it, and goes with it. Of the same name given twice,
    /// here or by [`ElementContext::set_anchor`], the last one counts.
    pub fn anchor(&mut self, name: impl Into<SharedString>, rect: Rect) {
        let name = name.into();
        let anchor = Anchor {
            owner: self.part.map_or(Owner::Paint, Owner::Part),
            world: self.world,
            rect: self.state.rect(rect),
            pin: self.state.scope.pin,
        };
        if self.el.set_anchor(name.clone(), anchor) && !self.anchors.contains(&name) {
            self.anchors.push(name);
        }
    }
}

impl ElementContext<'_> {
    /// Names a rectangle for the element's children, as [`Canvas::anchor`] does, without painting
    /// anything again. It is in the units of `world`, or in CSS pixels of the content box for
    /// `None`, and stays until it is set anew or removed, or something recorded has its name.
    pub fn set_anchor<'w>(
        &mut self,
        world: impl Into<Option<&'w str>>,
        name: impl Into<SharedString>,
        rect: Rect,
    ) {
        let world = match world.into() {
            Some(world) => self.kept.world(world),
            None => Some(0),
        };
        if let Some(world) = world {
            let anchor = Anchor {
                owner: Owner::Element,
                world,
                rect: rect.bounds(),
                pin: None,
            };
            self.kept.set_anchor(name.into(), anchor);
        }
    }

    pub fn remove_anchor(&mut self, name: &str) {
        if self.kept.anchors.by_name.remove(name).is_some() {
            self.kept.anchors.version += 1;
        }
    }
}

/// An anchor of a picture, where the element is laid out.
#[derive(Clone, Copy)]
pub(crate) struct Drawn {
    /// In window px, before `transform`.
    pub area: Bounds<Pixels>,
    /// The content box of the element.
    pub port: Bounds<Pixels>,
    /// What the element is under.
    pub transform: TransformationMatrix,
    /// Where the origin of its world is, and the scale of it.
    pub origin: Point<f32>,
    pub scale: Point<f32>,
}

/// The anchor `name` of element `id`, if its picture has it.
pub(crate) fn drawn(id: u32, name: &str) -> Option<Drawn> {
    with(id, |i| {
        let anchor = *i.kept.anchors.by_name.get(name)?;
        let view = match anchor.world {
            0 => View::default(),
            world => i.kept.view(world),
        };
        let moved = match anchor.owner {
            Owner::Part(part) => i.kept.anchors.offset(part),
            _ => Point::default(),
        };
        let (port, transform) = i.live.content;
        let base = port.origin.map(f32::from);
        let rect = Rect::from(anchor.rect);
        let at = view.to_element(match anchor.pin {
            Some(pin) => pin + moved,
            None => point(rect.x, rect.y) + moved,
        });
        let area = match anchor.pin {
            Some(_) => Rect::new(at.x + rect.x, at.y + rect.y, rect.width, rect.height),
            None => Rect::new(
                at.x,
                at.y,
                rect.width * view.scale.x,
                rect.height * view.scale.y,
            ),
        };
        let mut area = area.bounds();
        area.origin += port.origin;
        // What is pinned keeps its size, and so does what stands by it.
        let world = anchor.pin.map_or(view, |_| View::default());
        Some(Drawn {
            area,
            port,
            transform,
            origin: base + world.offset,
            scale: world.scale,
        })
    })
    .flatten()
}

/// Whether `from` is a registered element or in one.
pub(crate) fn in_picture(t: &Tree, from: u32) -> bool {
    if !super::ANY.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let mut cur = from;
    while let Some(node) = t.node(cur) {
        if super::is_native(t, node) {
            return true;
        }
        cur = node.parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    fn anchor(owner: Owner) -> Anchor {
        Anchor {
            owner,
            world: 0,
            rect: Bounds::new(point(px(1.), px(2.)), gpui::size(px(3.), px(4.))),
            pin: None,
        }
    }

    #[test]
    fn a_name_goes_with_the_part_that_recorded_it_last() {
        let mut anchors = Anchors::default();
        let name = SharedString::from("--a");
        anchors.put(name.clone(), anchor(Owner::Part(1)));
        anchors.put(name.clone(), anchor(Owner::Part(2)));
        anchors.forget(&mut vec![name.clone()], Some(1));
        assert!(anchors.by_name.contains_key("--a"));
        anchors.forget(&mut vec![name], Some(2));
        assert!(anchors.by_name.is_empty());
    }

    #[test]
    fn a_paint_drops_what_it_did_not_name_again() {
        let mut anchors = Anchors::default();
        let (a, b) = (SharedString::from("--a"), SharedString::from("--b"));
        for name in [&a, &b] {
            anchors.put(name.clone(), anchor(Owner::Paint));
        }
        anchors.put("--c".into(), anchor(Owner::Element));
        anchors.keep(vec![a.clone(), b]);
        anchors.keep(vec![a]);
        let mut left: Vec<&str> = anchors.by_name.keys().map(|n| &**n).collect();
        left.sort_unstable();
        assert_eq!(left, ["--a", "--c"]);
    }
}
