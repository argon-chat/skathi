//! What a picture shows, told to assistive technology: nodes the element describes, which the
//! platform keeps. A node that changes is sent alone, and a pan sends the place of its world.

use std::hash::{Hash as _, Hasher as _};
use std::rc::Rc;

use gpui::accesskit::{Action, Affine, Node, NodeId, Rect as Bounds, Vec2};
use gpui::support::collections::{FxHashMap, FxHashSet};
use gpui::{App, Point, Role, SharedString, TransformationMatrix, VnA11yBranch, Window};

use super::kept::{Kept, PartKey, View};
use super::{input, with, ElementContext, ElementInput, Rect};

/// What assistive technology asks of a node ([`ElementInput::Access`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccessAction {
    /// What a press or a double click does.
    Activate,
    /// The node has a selected state, which is to be the other one.
    Select,
    /// The node has an expanded state, which is to be this one.
    Expand(bool),
    /// The element got the keyboard, and its place is to be on this node
    /// ([`AccessTree::set_focused`]).
    Focus,
}

/// Something in a picture, as assistive technology is told about it.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessNode {
    role: Role,
    name: SharedString,
    value: Option<SharedString>,
    rect: Option<Rect>,
    place: Place,
    parent: Option<PartKey>,
    selected: Option<bool>,
    expanded: Option<bool>,
    disabled: bool,
    activates: bool,
    focusable: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Place {
    /// Where its parent is, or in the content box.
    Parent,
    World(SharedString),
    Part(PartKey),
}

impl AccessNode {
    pub fn new(role: Role, name: impl Into<SharedString>) -> Self {
        Self {
            role,
            name: name.into(),
            value: None,
            rect: None,
            place: Place::Parent,
            parent: None,
            selected: None,
            expanded: None,
            disabled: false,
            activates: false,
            focusable: false,
        }
    }

    /// What it holds, such as the number of a slider.
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// Where it is, in the units its parent is described in. Without a parent these are CSS pixels
    /// of the content box.
    pub fn rect(mut self, rect: Rect) -> Self {
        self.rect = Some(rect);
        self
    }

    /// Where it is in a world, which it pans and zooms with.
    pub fn world(mut self, world: impl Into<SharedString>, rect: Rect) -> Self {
        self.place = Place::World(world.into());
        self.rect(rect)
    }

    /// Where a part shows it, in the units of the part's world. It moves with the part.
    pub fn part(mut self, part: impl Into<PartKey>, rect: Rect) -> Self {
        self.place = Place::Part(part.into());
        self.rect(rect)
    }

    /// The node it is in.
    pub fn parent(mut self, parent: impl Into<PartKey>) -> Self {
        self.parent = Some(parent.into());
        self
    }

    /// It can be selected, and is or is not. [`AccessAction::Select`] asks for the other.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// It can be expanded, and is or is not. [`AccessAction::Expand`] asks for the other.
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// It hears [`AccessAction::Activate`]. The systems have one action for a node, so one that can
    /// be selected too is activated by a button of the same name in it.
    pub fn activates(mut self) -> Self {
        self.activates = true;
        self
    }

    /// It hears [`AccessAction::Focus`].
    pub fn focusable(mut self) -> Self {
        self.focusable = true;
        self
    }

    fn has_button(&self) -> bool {
        self.activates && self.selected.is_some()
    }
}

/// A place in the tree that nodes are listed in: those of one world, in one parent.
type Home = (Option<PartKey>, u32);

struct Entry {
    node: AccessNode,
    id: NodeId,
    /// Where it is listed. `None` until the next [`Access::changes`].
    home: Option<Home>,
}

/// What is to be sent.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Dirty {
    /// A node, or the topmost one for `None`.
    Node(Option<PartKey>),
    /// The place of a world in a node of another world.
    Shift(Home),
    /// The nodes in it.
    List(Home),
}

/// The nodes an element described, while a client is attached.
pub(super) struct Access {
    seed: u64,
    root: NodeId,
    nodes: FxHashMap<PartKey, Entry>,
    /// By id, and whether it is the button of the node.
    ids: FxHashMap<NodeId, (PartKey, bool)>,
    /// The nodes of each parent by world, in the order they came.
    homes: FxHashMap<Option<PartKey>, Vec<(u32, Vec<NodeId>)>>,
    by_part: FxHashMap<PartKey, Vec<PartKey>>,
    /// Set since the last [`Self::changes`], in order.
    set: Vec<PartKey>,
    dirty: FxHashSet<Dirty>,
    focus: Option<PartKey>,
    focus_moved: bool,
    /// Device pixels of the window from CSS pixels of the content box.
    place: Affine,
}

fn hashed(seed: u64, what: impl std::hash::Hash) -> NodeId {
    let mut hasher = std::hash::DefaultHasher::new();
    seed.hash(&mut hasher);
    what.hash(&mut hasher);
    NodeId(hasher.finish())
}

fn affine(view: View) -> Affine {
    let [sx, sy, x, y] = [view.scale.x, view.scale.y, view.offset.x, view.offset.y].map(f64::from);
    Affine::new([sx, 0., 0., sy, x, y])
}

/// The place of the content box, `matrix` being what it is under in device pixels.
fn placed(matrix: TransformationMatrix, origin: Point<f32>, scale: f32) -> Affine {
    let [[a, c], [b, d]] = matrix.rotation_scale.map(|row| row.map(f64::from));
    let [x, y] = matrix.translation.map(f64::from);
    Affine::new([a, b, c, d, x, y])
        * Affine::scale(scale.into())
        * Affine::translate(Vec2::new(origin.x.into(), origin.y.into()))
}

/// What of the picture the nodes are placed by.
struct Picture<'a> {
    kept: &'a Kept,
}

impl Picture<'_> {
    fn view(&self, world: u32) -> Affine {
        match world {
            0 => Affine::IDENTITY,
            world => affine(self.kept.view(world)),
        }
    }

    fn offset(&self, part: Option<&PartKey>) -> Point<f32> {
        let part = part.and_then(|key| self.kept.parts.get(key));
        part.map_or_else(Point::default, |part| self.kept.anchors.offset(part.index))
    }
}

/// Where a node is: a world, and a part in it.
type Space<'a> = (u32, Option<&'a PartKey>);

impl Access {
    fn new(id: u32, serial: u64) -> Self {
        let seed = hashed(serial, id).0;
        Self {
            seed,
            root: hashed(seed, ()),
            nodes: FxHashMap::default(),
            ids: FxHashMap::default(),
            homes: FxHashMap::default(),
            by_part: FxHashMap::default(),
            set: Vec::new(),
            dirty: FxHashSet::default(),
            focus: None,
            focus_moved: false,
            place: Affine::IDENTITY,
        }
    }

    pub fn is_changed(&self) -> bool {
        self.focus_moved || !self.set.is_empty() || !self.dirty.is_empty()
    }

    fn space<'a>(&'a self, key: &'a PartKey, picture: &Picture) -> Space<'a> {
        let mut at = Some(key);
        while let Some(entry) = at.and_then(|key| self.nodes.get(key)) {
            match &entry.node.place {
                Place::Parent => at = entry.node.parent.as_ref(),
                Place::World(name) => {
                    let world = picture.kept.worlds.get(name);
                    return (world.map_or(0, |(index, _)| *index), None);
                }
                Place::Part(part) => {
                    // One that is not painted now stays where it was.
                    let world = match picture.kept.parts.get(part) {
                        Some(part) => part.world,
                        None => entry.home.as_ref().map_or(0, |(_, world)| *world),
                    };
                    return (world, Some(part));
                }
            }
        }
        (0, None)
    }

    fn space_of<'a>(&'a self, key: Option<&'a PartKey>, picture: &Picture) -> Space<'a> {
        key.map_or((0, None), |key| self.space(key, picture))
    }

    fn put(&mut self, key: PartKey, node: AccessNode) {
        let part = |node: &AccessNode| match &node.place {
            Place::Part(part) => Some(part.clone()),
            _ => None,
        };
        let new = part(&node);
        let button = hashed(self.seed, (&key, 1));
        match node.has_button() {
            true => self.ids.insert(button, (key.clone(), true)),
            false => self.ids.remove(&button),
        };
        let old = match self.nodes.get_mut(&key) {
            Some(entry) if entry.node == node => return,
            Some(entry) => {
                let old = part(&entry.node);
                entry.node = node;
                old
            }
            None => {
                let id = hashed(self.seed, &key);
                self.ids.insert(id, (key.clone(), false));
                let entry = Entry {
                    node,
                    id,
                    home: None,
                };
                self.nodes.insert(key.clone(), entry);
                None
            }
        };
        if old != new {
            self.leave_part(old, &key);
            if let Some(part) = new {
                self.by_part.entry(part).or_default().push(key.clone());
            }
        }
        self.set.push(key);
    }

    fn leave_part(&mut self, part: Option<PartKey>, key: &PartKey) {
        let Some(part) = part else { return };
        if let Some(keys) = self.by_part.get_mut(&part) {
            keys.retain(|k| k != key);
            if keys.is_empty() {
                self.by_part.remove(&part);
            }
        }
    }

    fn children(&self, key: &PartKey) -> Vec<PartKey> {
        let homes = self.homes.get(&Some(key.clone())).into_iter().flatten();
        let ids = homes.flat_map(|(_, ids)| ids);
        ids.filter_map(|id| Some(self.ids.get(id)?.0.clone()))
            .collect()
    }

    fn remove(&mut self, key: &PartKey) {
        let mut gone = vec![key.clone()];
        while let Some(key) = gone.pop() {
            gone.extend(self.children(&key));
            let Some(mut entry) = self.nodes.remove(&key) else {
                continue;
            };
            self.unlist(entry.id, entry.home.take());
            self.homes.remove(&Some(key.clone()));
            self.ids.remove(&entry.id);
            self.ids.remove(&hashed(self.seed, (&key, 1)));
            if let Place::Part(part) = entry.node.place {
                self.leave_part(Some(part), &key);
            }
            if self.focus.as_ref() == Some(&key) {
                self.focus = None;
                self.focus_moved = true;
            }
        }
    }

    fn unlist(&mut self, id: NodeId, home: Option<Home>) {
        let Some(home) = home else { return };
        let Some(lists) = self.homes.get_mut(&home.0) else {
            return;
        };
        if let Some((_, ids)) = lists.iter_mut().find(|(world, _)| *world == home.1) {
            ids.retain(|known| *known != id);
            self.relisted(home);
        }
    }

    /// Whether the nodes of a home are in the node itself is known when it is sent, so all that may
    /// name them is.
    fn relisted(&mut self, home: Home) {
        self.dirty.insert(Dirty::Node(home.0.clone()));
        self.dirty.insert(Dirty::Shift(home.clone()));
        self.dirty.insert(Dirty::List(home));
    }

    fn list(&mut self, key: &PartKey, id: NodeId, home: Home) {
        let lists = self.homes.entry(home.0.clone()).or_default();
        match lists.iter_mut().find(|(world, _)| *world == home.1) {
            Some((_, ids)) => ids.push(id),
            None => lists.push((home.1, vec![id])),
        }
        self.relisted(home.clone());
        if let Some(entry) = self.nodes.get_mut(key) {
            entry.home = Some(home);
        }
    }

    /// Whether `key` is in itself by way of its parents.
    fn is_loop(&self, key: &PartKey) -> bool {
        let mut at = self.nodes.get(key).and_then(|e| e.node.parent.as_ref());
        for _ in 0..=self.nodes.len() {
            match at {
                Some(parent) if parent == key => return true,
                Some(parent) => at = self.nodes.get(parent).and_then(|e| e.node.parent.as_ref()),
                None => return false,
            }
        }
        true
    }

    /// Lists what was set where it belongs. Returns what is wrong with it.
    fn settle(&mut self, picture: &Picture) -> Option<String> {
        let mut problem = None;
        let mut at = 0;
        while let Some(key) = self.set.get(at).cloned() {
            at += 1;
            let Some(entry) = self.nodes.get(&key) else {
                continue;
            };
            let parent = entry.node.parent.clone();
            let known = parent.as_ref().is_none_or(|p| self.nodes.contains_key(p));
            if !known || self.is_loop(&key) {
                let why = match known {
                    true => "is in itself",
                    false => "is not described",
                };
                let parent = parent.unwrap_or_else(|| key.clone());
                problem = Some(format!(
                    "the node {key} names the parent {parent}, which {why}: it was put at the top"
                ));
                if let Some(entry) = self.nodes.get_mut(&key) {
                    entry.node.parent = None;
                }
            }
            let Some(entry) = self.nodes.get(&key) else {
                continue;
            };
            let (id, old) = (entry.id, entry.home.clone());
            let parent = entry.node.parent.clone();
            let (world, _) = self.space(&key, picture);
            let home = (parent, world);
            self.dirty.insert(Dirty::Node(Some(key.clone())));
            if old.as_ref() == Some(&home) {
                continue;
            }
            // What is in it may be where it is, and the worlds of others are placed by its own.
            if old.is_some() {
                self.set.extend(self.children(&key));
                self.shifts_in(&key, true);
            }
            self.unlist(id, old);
            self.list(&key, id, home);
        }
        self.set.clear();
        problem
    }

    fn shifts_in(&mut self, key: &PartKey, lists: bool) {
        let parent = Some(key.clone());
        for (world, _) in self.homes.get(&parent).into_iter().flatten() {
            let home = (parent.clone(), *world);
            if lists {
                self.dirty.insert(Dirty::List(home.clone()));
            }
            self.dirty.insert(Dirty::Shift(home));
        }
    }

    /// The world `world` was panned or zoomed.
    pub fn view_moved(&mut self, world: u32) {
        let places = self.homes.iter().flat_map(|(parent, lists)| {
            let own = parent.as_ref().and_then(|key| self.nodes.get(key));
            let own = own.and_then(|e| e.home.as_ref()).map_or(0, |h| h.1);
            let moved = lists
                .iter()
                .filter(move |(at, _)| *at != own && (*at == world || own == world));
            moved.map(|(at, _)| Dirty::Shift((parent.clone(), *at)))
        });
        self.dirty.extend(places);
    }

    /// The part `key` was moved.
    pub fn part_moved(&mut self, key: &PartKey) {
        for node in self.by_part.get(key).cloned().unwrap_or_default() {
            let children = self.children(&node);
            let others = children.into_iter().filter(|child| {
                let place = self.nodes.get(child).map(|e| &e.node.place);
                !matches!(place, Some(Place::Parent))
            });
            let others: Vec<Dirty> = others.map(|child| Dirty::Node(Some(child))).collect();
            self.dirty.extend(others);
            self.shifts_in(&node, false);
            self.dirty.insert(Dirty::Node(Some(node)));
        }
    }

    /// The part `key` was made, or went away.
    pub fn part_changed(&mut self, key: &PartKey) {
        if let Some(nodes) = self.by_part.get(key) {
            self.set.extend(nodes.iter().cloned());
        }
    }

    /// The nodes to send: all of them, or what changed since the last call.
    fn changes(&mut self, kept: &Kept, all: bool) -> Vec<(NodeId, Node)> {
        let picture = Picture { kept };
        if let Some(problem) = self.settle(&picture) {
            kept.advise("access-parent", &problem);
        }
        let mut dirty = std::mem::take(&mut self.dirty);
        self.focus_moved = false;
        if all {
            let lists = self.homes.iter().flat_map(|(parent, lists)| {
                let homes = lists.iter().map(|(world, _)| (parent.clone(), *world));
                homes.flat_map(|home| [Dirty::Shift(home.clone()), Dirty::List(home)])
            });
            dirty = lists.collect();
            let nodes = self.nodes.keys().cloned();
            dirty.extend(nodes.map(|key| Dirty::Node(Some(key))));
            dirty.insert(Dirty::Node(None));
        }
        let mut out = Vec::with_capacity(dirty.len());
        for what in dirty {
            self.lower(what, &picture, &mut out);
        }
        out
    }

    fn shift_id(&self, home: &Home) -> NodeId {
        hashed(self.seed, (home, 2))
    }

    fn list_id(&self, home: &Home) -> NodeId {
        hashed(self.seed, (home, 3))
    }

    fn lower(&self, what: Dirty, picture: &Picture, out: &mut Vec<(NodeId, Node)>) {
        match what {
            Dirty::Node(None) => {
                let mut top = Node::new(Role::GenericContainer);
                top.set_transform(self.place);
                self.adopt(&mut top, None, 0);
                out.push((self.root, top));
            }
            Dirty::Node(Some(key)) => self.lower_node(&key, picture, out),
            Dirty::Shift(home) => {
                let Some(world) = self.apart(&home, picture) else {
                    return;
                };
                let (own, part) = self.space_of(home.0.as_ref(), picture);
                let by = picture.offset(part).map(f64::from);
                let own = picture.view(own) * Affine::translate(Vec2::new(by.x, by.y));
                let mut node = Node::new(Role::GenericContainer);
                node.set_transform(own.inverse() * picture.view(world));
                node.push_child(self.list_id(&home));
                out.push((self.shift_id(&home), node));
            }
            // Apart from its place, so that a pan does not send the names of all in it.
            Dirty::List(home) => {
                if self.apart(&home, picture).is_none() {
                    return;
                }
                let mut node = Node::new(Role::GenericContainer);
                let lists = self.homes.get(&home.0).into_iter().flatten();
                let ids = lists.filter(|(world, _)| *world == home.1);
                node.set_children(ids.flat_map(|(_, ids)| ids).copied().collect::<Vec<_>>());
                out.push((self.list_id(&home), node));
            }
        }
    }

    /// The world of a home that is not the one of its parent, and has nodes.
    fn apart(&self, (parent, world): &Home, picture: &Picture) -> Option<u32> {
        if parent.as_ref().is_some_and(|p| !self.nodes.contains_key(p)) {
            return None;
        }
        let (own, _) = self.space_of(parent.as_ref(), picture);
        let mut lists = self.homes.get(parent)?.iter();
        let filled = lists.any(|(at, ids)| at == world && !ids.is_empty());
        (own != *world && filled).then_some(*world)
    }

    /// Gives a node of `own` world what is in it.
    fn adopt(&self, node: &mut Node, key: Option<&PartKey>, own: u32) {
        let parent = key.cloned();
        let lists = self.homes.get(&parent).into_iter().flatten();
        let (here, there): (Vec<_>, Vec<_>) = lists.partition(|(world, _)| *world == own);
        let mut ids: Vec<NodeId> = here.iter().flat_map(|(_, ids)| ids).copied().collect();
        for (world, _) in there.iter().filter(|(_, ids)| !ids.is_empty()) {
            ids.push(self.shift_id(&(parent.clone(), *world)));
        }
        if !ids.is_empty() {
            node.set_children(ids);
        }
    }

    fn lower_node(&self, key: &PartKey, picture: &Picture, out: &mut Vec<(NodeId, Node)>) {
        let Some(entry) = self.nodes.get(key) else {
            return;
        };
        let told = &entry.node;
        let (world, part) = self.space(key, picture);
        let mut node = Node::new(told.role);
        self.adopt(&mut node, Some(key), world);
        node.set_label(told.name.as_str());
        if let Some(value) = &told.value {
            node.set_value(value.as_str());
        }
        if let Some(rect) = told.rect {
            let [x0, y0, width, height] = [rect.x, rect.y, rect.width, rect.height].map(f64::from);
            node.set_bounds(Bounds {
                x0,
                y0,
                x1: x0 + width,
                y1: y0 + height,
            });
        }
        let (above, above_part) = self.space_of(told.parent.as_ref(), picture);
        let mut by = picture.offset(part);
        if above == world {
            by = by - picture.offset(above_part);
        }
        if by != Point::default() {
            node.set_transform(Affine::translate(Vec2::new(by.x.into(), by.y.into())));
        }
        if let Some(selected) = told.selected {
            node.set_selected(selected);
        }
        if let Some(expanded) = told.expanded {
            node.set_expanded(expanded);
            node.add_action(Action::Expand);
            node.add_action(Action::Collapse);
        }
        if told.disabled {
            node.set_disabled();
        }
        if told.activates || told.selected.is_some() {
            node.add_action(Action::Click);
        }
        if told.focusable {
            node.add_action(Action::Focus);
        }
        if told.has_button() {
            // Without a rectangle, so that what is under the pointer is the node.
            let id = hashed(self.seed, (key, 1));
            let mut button = Node::new(Role::Button);
            button.set_label(told.name.as_str());
            button.add_action(Action::Click);
            if told.disabled {
                button.set_disabled();
            }
            node.push_child(id);
            out.push((id, button));
        }
        out.push((entry.id, node));
    }

    fn asked(&self, id: NodeId, action: Action) -> Option<(PartKey, Option<AccessAction>)> {
        let (key, is_button) = self.ids.get(&id)?;
        let node = &self.nodes.get(key)?.node;
        let action = match action {
            Action::Click if *is_button => Some(AccessAction::Activate),
            Action::Click if node.selected.is_some() => Some(AccessAction::Select),
            Action::Click if node.activates => Some(AccessAction::Activate),
            Action::Expand if node.expanded.is_some() => Some(AccessAction::Expand(true)),
            Action::Collapse if node.expanded.is_some() => Some(AccessAction::Expand(false)),
            Action::Focus if node.focusable => Some(AccessAction::Focus),
            _ => None,
        };
        Some((key.clone(), action.filter(|_| !node.disabled)))
    }

    fn focused(&self) -> Option<NodeId> {
        self.focus
            .as_ref()
            .and_then(|key| self.nodes.get(key))
            .map(|entry| entry.id)
    }
}

/// The nodes an element describes to assistive technology.
pub struct AccessTree<'a> {
    access: &'a mut Access,
}

impl AccessTree<'_> {
    /// Describes the node `id`, in place of what was said about it. Its place among its siblings
    /// stays.
    pub fn set(&mut self, id: impl Into<PartKey>, node: AccessNode) {
        self.access.put(id.into(), node);
    }

    /// Takes away a node and all that is in it.
    pub fn remove(&mut self, id: impl Into<PartKey>) {
        self.access.remove(&id.into());
    }

    pub fn clear(&mut self) {
        let top = self.access.nodes.iter();
        let top = top.filter(|(_, entry)| entry.node.parent.is_none());
        for key in top.map(|(key, _)| key.clone()).collect::<Vec<_>>() {
            self.access.remove(&key);
        }
    }

    /// The node the keyboard acts on. While the element has the keyboard, this node is told to be
    /// the focused one in its place.
    pub fn set_focused<K: Into<PartKey>>(&mut self, id: Option<K>) {
        let id = id.map(Into::into);
        if self.access.focus != id {
            self.access.focus = id;
            self.access.focus_moved = true;
        }
    }
}

impl ElementContext<'_> {
    /// Tells assistive technology what changed in the picture. `describe` runs only while there is
    /// some to tell; what the element shows as it comes is told by
    /// [`NativeElement::describe`](super::NativeElement::describe).
    pub fn describe(&mut self, describe: impl FnOnce(&mut AccessTree)) {
        if let Some(access) = &mut self.kept.access {
            describe(&mut AccessTree { access });
            if access.is_changed() {
                sk_runtime::frames::wake();
            }
        }
    }
}

/// Puts what `id` describes into the frame being prepainted, below the element's own node.
pub(super) fn show(id: u32, window: &mut Window, app: &mut App) {
    if !window.is_a11y_active() {
        with(id, |i| i.kept.access = None);
        return;
    }
    let new = with(id, |i| {
        let new = i.kept.access.is_none() && i.object.is_some();
        if new {
            i.kept.access = Some(Box::new(Access::new(id, i.live.serial)));
        }
        new
    });
    if new == Some(true) {
        super::run(id, window, app, |object, cx| {
            if let Some(access) = &mut cx.kept.access {
                object.describe(&mut AccessTree { access });
            }
        });
    }
    let scale = window.scale_factor();
    let branch = with(id, |i| {
        let access = i.kept.access.as_mut()?;
        let (content, matrix) = i.live.content;
        access.place = placed(matrix, content.origin.map(f32::from), scale);
        access.dirty.insert(Dirty::Node(None));
        (!access.nodes.is_empty()).then(|| VnA11yBranch {
            root: access.root,
            focus: access.focused(),
            act: Rc::new(move |node, action, window, app| act(id, node, action, window, app)),
        })
    });
    if let Some(branch) = branch.flatten() {
        window.vn_a11y_branch(branch, |held| changes(id, !held).unwrap_or_default());
    }
}

fn changes(id: u32, all: bool) -> Option<Vec<(NodeId, Node)>> {
    with(id, |i| {
        let mut access = i.kept.access.take()?;
        let nodes = access.changes(&i.kept, all);
        i.kept.access = Some(access);
        Some(nodes)
    })
    .flatten()
}

/// Sends what changed since the last frame, without a draw.
pub(super) fn follow(id: u32, window: &mut Window) {
    let changed = with(id, |i| {
        let access = i.kept.access.as_ref()?;
        let at = (access.root, access.focused(), access.nodes.is_empty());
        access.is_changed().then_some(at)
    });
    let Some((root, focus, is_empty)) = changed.flatten() else {
        return;
    };
    let nodes = changes(id, false).unwrap_or_default();
    if !window.vn_a11y_update(root, focus, nodes) && !is_empty {
        // The platform has none of it yet.
        window.refresh();
    }
}

fn act(id: u32, node: NodeId, action: Action, window: &mut Window, app: &mut App) -> bool {
    let asked = with(id, |i| i.kept.access.as_ref()?.asked(node, action)).flatten();
    let Some((key, action)) = asked else {
        return false;
    };
    if let Some(action) = action {
        if action == AccessAction::Focus {
            crate::render::queue_focus(id);
            crate::render::apply_pending_focus(window, app);
        }
        input::hear(id, ElementInput::Access { id: key, action }, window, app);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::accesskit::Point as At;
    use gpui::point;

    const WHOLE: Rect = Rect::new(0., 0., 200., 100.);

    fn node(number: u64) -> AccessNode {
        AccessNode::new(Role::ListItem, format!("Node {number}"))
            .part(("node", number), WHOLE)
            .parent("nodes")
            .selected(false)
    }

    /// `count` parts in the world "graph", each with a node in a list.
    fn picture(count: u64) -> (Kept, Access) {
        let mut kept = Kept::new(1, "node-graph".into());
        let world = kept.world("graph").unwrap();
        for number in 0..count {
            let part = kept.new_part(world);
            kept.parts.insert(("node", number).into(), part);
        }
        let mut access = Access::new(1, 1);
        access.put("nodes".into(), AccessNode::new(Role::ListBox, "Nodes"));
        for number in 0..count {
            access.put(("node", number).into(), node(number));
        }
        (kept, access)
    }

    fn moved(kept: &mut Kept, access: Access, by: impl FnOnce(&mut Kept)) -> Access {
        kept.access = Some(Box::new(access));
        by(kept);
        *kept.access.take().unwrap()
    }

    /// The platform's side: what it has after each of `updates`, and the corner of node `key`.
    fn corner(updates: &[Vec<(NodeId, Node)>], access: &Access, key: PartKey) -> (f64, f64) {
        let mut has: FxHashMap<NodeId, &Node> = FxHashMap::default();
        for (id, node) in updates.iter().flatten() {
            has.insert(*id, node);
        }
        let mut found = None;
        let mut left = vec![(access.root, Affine::IDENTITY)];
        while let Some((id, above)) = left.pop() {
            let node = has[&id];
            let place = above * node.transform().copied().unwrap_or(Affine::IDENTITY);
            left.extend(node.children().iter().map(|child| (*child, place)));
            if id == access.nodes[&key].id {
                let bounds = node.bounds().unwrap();
                assert!(found.is_none());
                found = Some(place * At::new(bounds.x0, bounds.y0));
            }
        }
        let corner = found.unwrap();
        (corner.x, corner.y)
    }

    #[test]
    fn a_change_sends_what_changed_of_thousands() {
        let (mut kept, mut access) = picture(5000);
        // The top, the list, the place of its world and the names in it.
        assert_eq!(access.changes(&kept, true).len(), 5004);
        assert!(!access.is_changed());

        access.put(("node", 7).into(), node(7));
        assert!(!access.is_changed());
        access.put(("node", 7).into(), node(7).selected(true));
        assert_eq!(access.changes(&kept, false).len(), 1);

        let view = View::new(2., point(30., 40.));
        let mut access = moved(&mut kept, access, |kept| kept.set_view("graph", view));
        assert_eq!(access.changes(&kept, false).len(), 1);
        let by = point(5., 6.);
        let mut access = moved(&mut kept, access, |kept| {
            kept.move_part(&("node", 7).into(), by);
        });
        assert_eq!(access.changes(&kept, false).len(), 1);
    }

    #[test]
    fn nodes_are_where_their_part_and_their_world_are() {
        let (mut kept, mut access) = picture(3);
        let port = AccessNode::new(Role::Button, "Port").parent(("node", 1));
        access.put("port".into(), port.rect(Rect::new(10., 20., 8., 8.)));
        let badge = AccessNode::new(Role::Label, "Badge").parent(("node", 1));
        access.put(
            "badge".into(),
            badge.world("other", Rect::new(1., 2., 8., 8.)),
        );
        kept.world("other").unwrap();
        access.place = placed(TransformationMatrix::unit(), point(100., 0.), 2.);
        let mut updates = vec![access.changes(&kept, false)];
        let mut access = moved(&mut kept, access, |kept| {
            kept.set_view("graph", View::new(2., point(30., 40.)));
            kept.move_part(&("node", 1).into(), point(5., 6.));
        });
        updates.push(access.changes(&kept, false));
        let at = |updates: &[_], access: &Access, key: PartKey| corner(updates, access, key);
        assert_eq!(at(&updates, &access, ("node", 0).into()), (260., 80.));
        assert_eq!(at(&updates, &access, ("node", 1).into()), (280., 104.));
        assert_eq!(at(&updates, &access, "port".into()), (320., 184.));
        let (x, y) = at(&updates, &access, "badge".into());
        assert!((x - 202.).abs() < 1e-6 && (y - 4.).abs() < 1e-6);

        // The part goes to another world, and what is in its node with it.
        let other = kept.world("other").unwrap();
        let part = kept.new_part(other);
        kept.parts.insert(("node", 1).into(), part);
        access.part_changed(&("node", 1).into());
        updates.push(access.changes(&kept, false));
        assert_eq!(at(&updates, &access, "port".into()), (220., 40.));
        assert_eq!(at(&updates, &access, "badge".into()), (202., 4.));
    }

    #[test]
    fn a_removed_node_takes_what_is_in_it_and_the_focus() {
        let (kept, mut access) = picture(3);
        access.focus = Some(("node", 2).into());
        access.changes(&kept, true);
        assert!(access.focused().is_some());
        access.remove(&"nodes".into());
        let sent = access.changes(&kept, false);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].1.children().is_empty());
        assert!(access.nodes.is_empty() && access.ids.is_empty() && access.by_part.is_empty());
        assert_eq!(access.focused(), None);
    }

    #[test]
    fn a_node_in_itself_is_put_at_the_top() {
        let (kept, mut access) = picture(1);
        let list = AccessNode::new(Role::ListBox, "Nodes").parent(("node", 0));
        access.put("nodes".into(), list);
        let sent = access.changes(&kept, true);
        assert_eq!(corner(&[sent], &access, ("node", 0).into()), (0., 0.));
    }

    #[test]
    fn a_node_that_can_be_selected_is_activated_by_its_button() {
        let (kept, mut access) = picture(1);
        let key = PartKey::from(("node", 0));
        access.put(key.clone(), node(0).activates());
        let sent = access.changes(&kept, true);
        let id = access.nodes[&key].id;
        let (_, item) = sent.iter().find(|(known, _)| *known == id).unwrap();
        let button = item.children()[0];
        let asked = |id, action| access.asked(id, action).and_then(|(_, action)| action);
        assert_eq!(asked(id, Action::Click), Some(AccessAction::Select));
        assert_eq!(asked(button, Action::Click), Some(AccessAction::Activate));
        assert_eq!(asked(id, Action::Focus), None);
    }
}
