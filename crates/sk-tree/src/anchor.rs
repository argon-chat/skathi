//! CSS Anchor Positioning. An anchored box leaves an empty placeholder where it stands in the
//! document and is laid out by itself in a deferred draw, once the boxes it reads were placed in
//! this same frame: it follows them through scrolling and resizing without a second layout, and
//! changes nothing in the layout it came from.

mod follow;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    point, px, size, AbsoluteLength, AnyElement, App, AvailableSpace, Bounds, DefiniteLength,
    Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Length, Pixels,
    Point, Style, StyleRefinement, VnClipState, VnGeometry, Window,
};
use sk_css::anchor::{
    is_pending, AlignTo, AnchorStyle, Field, Name, Position, PositionAnchor, Query, SelfAlign,
    TryOption, TryOrder, Visibility, ALL, CENTER, END, FIELDS, START,
};

use crate::idmap::IdMap;
use crate::sticky::Area;
use crate::tree::{read_tree, Kind, Tree};
use crate::windows::{self, WinKey};

pub(crate) use follow::follow_drawing;

/// The round of deferred draws after which no box waits for its anchor any more.
const LAST_WAIT: u32 = 64;
/// The anchors [`unpainted`] looks at before it stops.
const MAX_FOLLOWED: u32 = 256;

/// The box being placed: an element, or its `::before` or `::after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Positioned {
    pub(crate) node: u32,
    pub(crate) pseudo: Pseudo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pseudo {
    None,
    Before,
    After,
}

impl Positioned {
    fn parent(self, t: &Tree) -> u32 {
        match self.pseudo {
            Pseudo::None => windows::painted_parent(t, self.node),
            _ => self.node,
        }
    }

    fn implicit_anchor(self) -> Option<u32> {
        (self.pseudo != Pseudo::None).then_some(self.node)
    }
}

/// What a box stands by.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Node(u32),
    /// A rectangle that the picture of a registered element names ([`crate::element::drawn`]).
    Drawn(u32, Name),
}

impl Target {
    fn node(&self) -> Option<u32> {
        match self {
            Self::Node(id) => Some(*id),
            Self::Drawn(..) => None,
        }
    }
}

/// What the build knows of an anchored box. Rectangles are read when it is placed.
#[derive(Clone, Debug)]
pub(crate) struct Spec {
    of: Positioned,
    fixed: bool,
    /// Placed here only because the layout around it is an anchored box's own.
    nested: bool,
    /// The element whose padding box is the containing block; `None` is the viewport.
    block: Option<u32>,
    /// The child of `block` the box is in, which notes the clip in force there.
    clip_from: Option<u32>,
    /// The default anchor in each position, the box's own first.
    defaults: Vec<Option<Target>>,
    named: Vec<(Name, Option<Target>)>,
    /// The name of the default anchor in each position, for a box inside a registered element. Its
    /// picture is painted after the build, and names anchors then.
    drawn_defaults: Vec<Option<Name>>,
}

/// An anchored box as it was last placed.
struct Placed {
    win: WinKey,
    /// Placed since the window's last build began.
    live: bool,
    block: Option<u32>,
    default: Option<u32>,
    /// The axes in which it moves with its default anchor.
    follows: (bool, bool),
    /// How far scrolling had moved each anchor when the box first showed. Only the default anchor's
    /// later scrolling moves the box.
    remembered: Vec<(u32, (f32, f32))>,
    shift: (f32, f32),
    insets: [f32; 4],
    margins: [f32; 4],
    lengths: Lengths,
    /// The position it took: 0 for its own, then the ones of `position-try-fallbacks`.
    option: usize,
    /// Its look when that is not its own.
    turned: Option<Rc<Position>>,
    hidden: bool,
    /// It stands by a picture.
    drawn: bool,
}

/// The declared lengths of a box in its own px, by [`Field`]; `None` is `auto`.
#[derive(Clone, Copy, Debug, Default)]
struct Lengths {
    px: [Option<f32>; FIELDS.len()],
    /// The ones that read an anchor.
    pending: [bool; FIELDS.len()],
}

thread_local! {
    static NAMED: RefCell<IdMap<()>> = RefCell::new(IdMap::default());
    /// Per build: the elements with a name, by the element that scopes it, in tree order.
    static INDEX: RefCell<Option<HashMap<(Name, u32), Vec<u32>>>> = const { RefCell::new(None) };
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    /// Whether any box has been `position: fixed`: until one is, nobody asks what contains it.
    static FIXED: Cell<bool> = const { Cell::new(false) };
    static CLIPS: RefCell<IdMap<Option<VnClipState>>> = RefCell::new(IdMap::default());
    static PLACED: RefCell<HashMap<Positioned, Placed>> = RefCell::new(HashMap::new());
    /// The boxes waiting for an anchor in the frame being drawn.
    static WAITING: RefCell<HashSet<Positioned>> = RefCell::new(HashSet::new());
    /// How many boxes of the frame were placed by the ones that gave up their anchors.
    static GIVEN_UP: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn begin_frame(win: WinKey) {
    GIVEN_UP.set(0);
    follow::begin_frame(win);
    WAITING.with(|w| w.borrow_mut().clear());
    INDEX.with(|i| *i.borrow_mut() = None);
    if WATCHING.replace(false) {
        CLIPS.with(|c| c.borrow_mut().clear());
    }
    PLACED.with(|m| {
        let mut placed = m.borrow_mut();
        if !placed.is_empty() {
            placed.retain(|_, p| p.win != win || std::mem::replace(&mut p.live, false));
        }
    });
}

pub(crate) fn gc(live: &dyn Fn(u32) -> bool) {
    NAMED.with(|m| m.borrow_mut().retain(|&id, _| live(id)));
    PLACED.with(|m| m.borrow_mut().retain(|of, _| live(of.node)));
}

pub(crate) fn any_placed() -> bool {
    PLACED.with(|m| !m.borrow().is_empty())
}

/// Whether the window holds a box that moves with another one.
pub(crate) fn places_boxes(win: WinKey) -> bool {
    PLACED.with(|m| m.borrow().values().any(|p| p.win == win && p.live))
}

/// Whether an anchor places the element's `::before` or `::after`, whatever the element does.
pub(crate) fn places_pseudo(cs: &sk_css::ComputedStates) -> bool {
    [&cs.before, &cs.after]
        .into_iter()
        .flatten()
        .any(|p| p.extras.anchor.is_some())
}

pub(crate) fn note_computed(id: u32, cs: &sk_css::ComputedStates) {
    let pseudos = [&cs.before, &cs.after].into_iter().flatten();
    if cs.extras.fixed == Some(true) || pseudos.into_iter().any(|p| p.extras.fixed == Some(true)) {
        FIXED.set(true);
    }
    let named = cs
        .extras
        .anchor
        .as_deref()
        .is_some_and(|a| a.names.as_deref().is_some_and(|n| !n.is_empty()));
    if named {
        NAMED.with(|m| m.borrow_mut().insert(id, ()));
    }
}

/// Called as each box prepaints, inside the clip its parent puts on it.
#[inline]
pub(crate) fn note_clip(id: u32, window: &Window) {
    if WATCHING.get() {
        CLIPS.with(|c| {
            if let Some(clip) = c.borrow_mut().get_mut(&id) {
                *clip = Some(window.vn_clip_state());
            }
        });
    }
}

fn extras_of(t: &Tree, id: u32) -> Option<&sk_css::Extras> {
    Some(&t.node(id)?.computed.as_ref()?.extras)
}

fn style_of(t: &Tree, of: Positioned) -> Option<&StyleRefinement> {
    let cs = t.node(of.node)?.computed.as_ref()?;
    Some(match of.pseudo {
        Pseudo::None => &cs.base,
        Pseudo::Before => &cs.before.as_ref()?.style,
        Pseudo::After => &cs.after.as_ref()?.style,
    })
}

fn anchor_style(t: &Tree, id: u32) -> Option<&AnchorStyle> {
    extras_of(t, id)?.anchor.as_deref()
}

/// Whether the element is the containing block of `absolute` descendants, or of `fixed` ones.
fn contains_positioned(t: &Tree, id: u32, fixed: bool) -> bool {
    let Some(cs) = t.node(id).and_then(|n| n.computed.as_ref()) else {
        return false;
    };
    let (x, s) = (&cs.extras, &cs.base);
    if !fixed && x.positioned == Some(true) {
        return true;
    }
    [s.vn_transform, s.vn_translate, s.vn_rotate]
        .into_iter()
        .flatten()
        .any(|t| !t.is_identity())
        || s.vn_scale.flatten().is_some()
        || s.text.will_change_transform == Some(true)
        || [&s.vn_filter, &s.vn_backdrop_filter]
            .into_iter()
            .flatten()
            .any(|list| !list.is_empty())
        || x.filter_url().is_some()
        || x.contain_paint == Some(true)
        || x.contain_layout == Some(true)
        || crate::render::reads_content(s)
}

/// Whether the element, which is not the root of its window, contains the `position: fixed` boxes in
/// it. No inline box does: it has no transform.
pub(crate) fn contains_fixed(t: &Tree, id: u32) -> bool {
    FIXED.get()
        && contains_positioned(t, id, true)
        && t.node(id)
            .is_some_and(|n| !crate::inline::is_inline_box(t, id, n))
}

/// The element that contains the `position: fixed` box `id`; `None` is the viewport.
pub(crate) fn fixed_block(t: &Tree, id: u32) -> Option<u32> {
    let mut cur = windows::painted_parent(t, id);
    while cur != 0 {
        let up = windows::painted_parent(t, cur);
        if up != 0 && contains_fixed(t, cur) {
            return Some(cur);
        }
        cur = up;
    }
    None
}

/// The parent of `id`, or what contains it when it is `position: fixed`: 0 for the viewport.
pub(crate) fn containing_parent(t: &Tree, id: u32, node: &crate::tree::Node) -> u32 {
    let fixed = |cs: &sk_css::ComputedStates| cs.extras.fixed == Some(true);
    if node.computed.as_ref().is_some_and(fixed) {
        return fixed_block(t, id).unwrap_or(0);
    }
    node.parent
}

/// Whether an anchored box stands between a `position: fixed` one and what contains it. Such a box is
/// laid out after the rest of the page, so what is in it cannot be laid out with the page.
fn in_anchored(t: &Tree, of: Positioned) -> bool {
    if PLACED.with(|m| m.borrow().is_empty()) && NAMED.with(|m| m.borrow().is_empty()) {
        return false;
    }
    let mut cur = of.parent(t);
    while cur != 0 {
        let Some(cs) = t.node(cur).and_then(|n| n.computed.as_ref()) else {
            return false;
        };
        let up = windows::painted_parent(t, cur);
        if up == 0 || contains_fixed(t, cur) {
            return false;
        }
        if sk_css::anchor::places(cs) || placed(cur, |p| p.live) == Some(true) {
            return true;
        }
        cur = up;
    }
    false
}

/// The containing block of an out-of-flow box whose parent is `parent`, and the ancestor of the box
/// directly inside it.
fn containing_block(t: &Tree, parent: u32, fixed: bool) -> (Option<u32>, Option<u32>) {
    let (mut cur, mut inside) = (parent, None);
    while cur != 0 {
        if contains_positioned(t, cur, fixed) {
            return (Some(cur), inside);
        }
        let up = windows::painted_parent(t, cur);
        if up == 0 && !fixed {
            return (Some(cur), inside);
        }
        inside = Some(cur);
        cur = up;
    }
    (None, inside)
}

fn out_of_flow(t: &Tree, id: u32) -> bool {
    t.node(id)
        .and_then(|n| n.computed.as_ref())
        .is_some_and(|cs| cs.base.position == Some(gpui::Position::Absolute))
}

/// The element generating the containing block of `id`; `None` is the viewport, which the root
/// stands for.
fn block_of(t: &Tree, id: u32) -> Option<u32> {
    let parent = windows::painted_parent(t, id);
    let block = if out_of_flow(t, id) {
        let fixed = extras_of(t, id).is_some_and(|x| x.fixed == Some(true));
        containing_block(t, parent, fixed).0
    } else {
        (parent != 0).then_some(parent)
    };
    not_root(t, block)
}

fn not_root(t: &Tree, block: Option<u32>) -> Option<u32> {
    block.filter(|&b| windows::painted_parent(t, b) != 0)
}

/// Child positions from the root down.
fn path(t: &Tree, id: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut cur = id;
    while let Some(node) = t.node(cur) {
        let Some(parent) = t.node(node.parent) else {
            break;
        };
        let at = parent.children.iter().position(|&c| c == cur);
        out.push(at.map_or(0, |i| i as u32 + 1));
        cur = node.parent;
    }
    out.reverse();
    out
}

fn precedes(t: &Tree, id: u32, of: Positioned) -> bool {
    let mut end = path(t, of.node);
    match of.pseudo {
        Pseudo::None => {}
        Pseudo::Before => end.push(0),
        Pseudo::After => end.push(u32::MAX),
    }
    path(t, id) < end
}

fn has_box(t: &Tree, id: u32, win: WinKey) -> bool {
    let mut cur = id;
    while cur != 0 {
        let Some(node) = t.node(cur) else {
            return false;
        };
        if let Some(cs) = &node.computed {
            if !crate::tree::displayed(cur, &cs.base)
                || (cur != id && cs.base.vn_content_hidden == Some(true))
            {
                return false;
            }
        }
        let up = windows::painted_parent(t, cur);
        if up == 0 {
            return if windows::is_primary(win) {
                cur == t.root
            } else {
                windows::root_of(win) == cur
            };
        }
        cur = up;
    }
    false
}

/// Whether `anchor` is laid out before the box, by the rules that rule out a cycle.
fn laid_out_before(t: &Tree, anchor: u32, of: Positioned, block: Option<u32>) -> bool {
    let block = not_root(t, block);
    let mut cur = anchor;
    loop {
        let own = block_of(t, cur);
        if own == block {
            return !out_of_flow(t, cur) || precedes(t, cur, of);
        }
        match own {
            Some(up) => cur = up,
            None => return false,
        }
    }
}

fn scopes(t: &Tree, id: u32, name: &str) -> bool {
    anchor_style(t, id)
        .and_then(|a| a.scope.as_ref())
        .is_some_and(|s| s.covers(name))
}

/// The nearest element at or above `from` whose `anchor-scope` covers `name`, or 0.
fn scope_of(t: &Tree, from: u32, name: &str) -> u32 {
    let mut cur = from;
    while cur != 0 && !scopes(t, cur, name) {
        cur = t.node(cur).map_or(0, |n| n.parent);
    }
    cur
}

fn index_names(t: &Tree) -> HashMap<(Name, u32), Vec<u32>> {
    let mut index: HashMap<(Name, u32), Vec<u32>> = HashMap::new();
    NAMED.with(|m| {
        m.borrow_mut().retain(|&id, _| {
            let names = anchor_style(t, id).and_then(|a| a.names.clone());
            for name in names.iter().flat_map(|n| n.iter()) {
                index
                    .entry((name.clone(), scope_of(t, id, name)))
                    .or_default()
                    .push(id);
            }
            names.is_some_and(|n| !n.is_empty())
        })
    });
    for ids in index.values_mut().filter(|ids| ids.len() > 1) {
        ids.sort_by_cached_key(|&id| path(t, id));
    }
    index
}

struct Lookup<'a> {
    t: &'a Tree,
    of: Positioned,
    block: Option<u32>,
    win: WinKey,
}

impl Lookup<'_> {
    fn accepts(&self, anchor: u32) -> bool {
        self.t.node(anchor).is_some_and(|n| n.kind == Kind::Element)
            && laid_out_before(self.t, anchor, self.of, self.block)
            && has_box(self.t, anchor, self.win)
    }

    /// The target anchor element for a name: the nearest ancestor with it, or the last element.
    fn named(&self, name: &Name) -> Option<u32> {
        let t = self.t;
        let parent = self.of.parent(t);
        let scope = scope_of(t, parent, name);
        INDEX.with(|index| {
            let mut index = index.borrow_mut();
            let index = index.get_or_insert_with(|| index_names(t));
            let ids = index.get(&(name.clone(), scope))?;
            let mut up = parent;
            while up != 0 {
                if anchor_style(t, up)
                    .and_then(|a| a.names.as_deref())
                    .is_some_and(|names| names.contains(name))
                    && ids.contains(&up)
                    && self.accepts(up)
                {
                    return Some(up);
                }
                up = t.node(up).map_or(0, |n| n.parent);
            }
            ids.iter().rev().copied().find(|&id| self.accepts(id))
        })
    }

    /// The name [`Self::default`] looks for.
    fn default_name(&self, style: &AnchorStyle) -> Option<Name> {
        match style.position_anchor.as_ref()? {
            PositionAnchor::Name(name) => Some(name.clone()),
            PositionAnchor::MatchParent => {
                let node = self.of.parent(self.t);
                let of = Positioned {
                    node,
                    pseudo: Pseudo::None,
                };
                Lookup { of, ..*self }.default_name(anchor_style(self.t, node)?)
            }
            _ => None,
        }
    }

    fn default(&self, style: &AnchorStyle) -> Option<u32> {
        let implicit = || self.of.implicit_anchor().filter(|&id| self.accepts(id));
        match style.position_anchor.as_ref() {
            None | Some(PositionAnchor::Normal) => style.area.flatten().and_then(|_| implicit()),
            Some(PositionAnchor::None) => None,
            Some(PositionAnchor::Auto) => implicit(),
            Some(PositionAnchor::Name(name)) => self.named(name),
            Some(PositionAnchor::MatchParent) => {
                let node = self.of.parent(self.t);
                let style = anchor_style(self.t, node)?;
                let of = Positioned {
                    node,
                    pseudo: Pseudo::None,
                };
                let fixed = extras_of(self.t, node)?.fixed == Some(true);
                let parent = Lookup {
                    t: self.t,
                    of,
                    block: containing_block(self.t, of.parent(self.t), fixed).0,
                    win: self.win,
                };
                parent.default(style).filter(|&id| self.accepts(id))
            }
        }
    }
}

/// Whether the box asks for its default anchor.
fn reads_default(look: &Position) -> bool {
    let centers = |a: Option<SelfAlign>| a.is_some_and(|a| a.to == AlignTo::AnchorCenter);
    let mut found = centers(look.align_self) || centers(look.justify_self);
    if let Some(anchor) = &look.anchor {
        found |= anchor.area.flatten().is_some();
        for field in FIELDS.into_iter().filter(|f| is_pending(f.of(&look.style))) {
            if let Some(value) = anchor.value(field) {
                value.each_call(&mut |name, _| found |= name.is_none());
            }
        }
    }
    found
}

/// Whether an inset that read an anchor is on its way to a plain length, or about to be.
fn leaves(id: u32, cs: &sk_css::ComputedStates) -> bool {
    let insets = || FIELDS.into_iter().filter(|f| f.is_inset());
    cs.base.position == Some(gpui::Position::Absolute)
        && placed(id, |p| p.lengths).is_some_and(|before| {
            insets().any(|f| {
                sk_css::anchor::transitions(cs, f)
                    && (before.pending[f as usize] || crate::tree::length_runs(id, f))
            })
        })
}

pub(crate) fn spec(
    t: &Tree,
    of: Positioned,
    style: &StyleRefinement,
    x: &sk_css::Extras,
    win: WinKey,
) -> Option<Spec> {
    let places = match of.pseudo {
        Pseudo::None => t
            .node(of.node)
            .and_then(|n| n.computed.as_ref())
            .is_some_and(|cs| sk_css::anchor::places(cs) || leaves(of.node, cs)),
        _ => sk_css::anchor::places_style(style, x),
    };
    let nested = !places && x.fixed == Some(true) && in_anchored(t, of);
    if !(places || nested) || !crate::tree::displayed(of.node, style) {
        PLACED.with(|m| m.borrow_mut().remove(&of));
        return None;
    }
    let unanchored = AnchorStyle::default();
    let anchor = x.anchor.as_deref().unwrap_or(&unanchored);
    let fixed = x.fixed == Some(true);
    let (block, clip_from) = containing_block(t, of.parent(t), fixed);
    let lookup = Lookup { t, of, block, win };
    let in_picture = crate::element::in_picture(t, of.parent(t));
    let mut drawn_defaults = Vec::new();
    let mut named: Vec<(Name, Option<Target>)> = Vec::new();
    let mut defaults = Vec::with_capacity(1 + anchor.options.len());
    let mut note = |anchor: &AnchorStyle| {
        for value in anchor.values.iter().flatten() {
            value.each_name(&mut |name| {
                if !named.iter().any(|(n, _)| n == name) {
                    named.push((name.clone(), lookup.named(name).map(Target::Node)));
                }
            });
        }
        defaults.push(lookup.default(anchor).map(Target::Node));
        if in_picture {
            drawn_defaults.push(lookup.default_name(anchor));
        }
    };
    note(anchor);
    if !anchor.options.is_empty() {
        let own = Position::new(StyleRefinement::default(), x);
        for option in anchor.options.iter() {
            note(&own.clone().with(option).anchor.unwrap_or_default());
        }
    }
    if let Some(id) = clip_from.filter(|_| !fixed) {
        WATCHING.set(true);
        CLIPS.with(|c| c.borrow_mut().insert(id, None));
    }
    Some(Spec {
        of,
        fixed,
        nested,
        block,
        clip_from,
        defaults,
        named,
        drawn_defaults,
    })
}

/// How far scrolling, and what follows it, has moved `id` inside the containing block `block`.
fn displacement(t: &Tree, id: u32, block: Option<u32>) -> (f32, f32) {
    let (mut x, mut y) = (0., 0.);
    let mut cur = id;
    while cur != 0 {
        let sticky = crate::sticky::shift_of(cur);
        x += sticky.0;
        y += sticky.1;
        let up = match placed(cur, |p| (p.block, p.shift)) {
            Some((up, shift)) => {
                x += shift.0;
                y += shift.1;
                up.unwrap_or(0)
            }
            None => crate::scroll::scroll_parent(t, cur),
        };
        if Some(up) == block {
            break;
        }
        if let Some(handle) = crate::render::scroll_handle_of(up) {
            let offset = handle.offset();
            x += f32::from(offset.x);
            y += f32::from(offset.y);
        }
        cur = up;
    }
    (x, y)
}

fn placed<R>(id: u32, read: impl FnOnce(&Placed) -> R) -> Option<R> {
    let of = Positioned {
        node: id,
        pseudo: Pseudo::None,
    };
    PLACED.with(|m| m.borrow().get(&of).map(read))
}

/// Whether the box moves with a picture, and so without a transition of its own.
pub(crate) fn follows_picture(id: u32) -> bool {
    placed(id, |p| p.drawn) == Some(true)
}

pub(crate) fn was_placed(id: u32) -> bool {
    placed(id, |_| ()).is_some()
}

/// How far the scrolling of its default anchor has moved the box.
pub(crate) fn shift_of(id: u32) -> (f32, f32) {
    placed(id, |p| p.shift).unwrap_or_default()
}

/// The element an anchored box scrolls with, 0 for the viewport.
pub(crate) fn block_for_scroll(id: u32) -> Option<u32> {
    placed(id, |p| p.block.unwrap_or(0))
}

/// How far the anchored boxes at or above `id` moved with their anchors since they were painted,
/// given `moved(n)`: how far scrolling moved node `n`'s box since then.
pub(crate) fn unpainted(id: u32, moved: impl Fn(u32) -> (f32, f32)) -> (f32, f32) {
    if PLACED.with(|m| m.borrow().is_empty()) {
        return (0., 0.);
    }
    followed(id, &moved, &Cell::new(MAX_FOLLOWED))
}

fn followed(id: u32, moved: &dyn Fn(u32) -> (f32, f32), left: &Cell<u32>) -> (f32, f32) {
    let mut cur = id;
    while cur != 0 {
        let up = read_tree(|t| crate::scroll::scroll_parent(t, cur));
        let follows = placed(cur, |p| p.default.map(|a| (a, p.follows))).flatten();
        if let Some((anchor, (fx, fy))) = follows.filter(|_| left.get() > 0) {
            left.set(left.get() - 1);
            let (to, own) = (moved(anchor), moved(cur));
            let with = followed(anchor, moved, left);
            let above = if fx && fy {
                (0., 0.)
            } else {
                followed(up, moved, left)
            };
            return (
                if fx { to.0 + with.0 - own.0 } else { above.0 },
                if fy { to.1 + with.1 - own.1 } else { above.1 },
            );
        }
        cur = up;
    }
    (0., 0.)
}

/// The used value of a length of a box an anchor places, in the box's own px. A size bound has one
/// only when it reads an anchor.
pub(crate) fn used(id: u32, field: Field) -> Option<f32> {
    placed(id, |p| match field {
        _ if !p.live => None,
        Field::Top | Field::Right | Field::Bottom | Field::Left => Some(p.insets[field as usize]),
        _ if field.is_margin() => Some(p.margins[field as usize - Field::MarginTop as usize]),
        _ => p.lengths.px[field as usize].filter(|_| p.lengths.pending[field as usize]),
    })
    .flatten()
}

/// The box's look in the position it took, when that is not its own.
pub(crate) fn turned(id: u32) -> Option<Rc<Position>> {
    placed(id, |p| p.turned.clone().filter(|_| p.live)).flatten()
}

type StackKey = Option<Rc<[u128]>>;

/// The placeholder of an anchored box, in the place it has in the document.
pub(crate) fn wrap(spec: Spec, key: StackKey, inner: AnyElement) -> AnyElement {
    let own = read_tree(|t| style_of(t, spec.of).map(|s| (s.align_self, s.vn_justify_self)));
    let (align, justify) = own.unwrap_or_default();
    Anchored {
        align,
        justify,
        body: Some(Body {
            spec,
            key,
            inner: Some(inner),
            origin: Point::default(),
            waited: None,
            stalled: false,
            hidden: false,
            drawn: None,
        }),
        here: None,
    }
    .into_any_element()
}

struct Anchored {
    align: Option<gpui::AlignItems>,
    justify: Option<gpui::AlignItems>,
    body: Option<Body>,
    /// The box itself when it is not deferred.
    here: Option<AnyElement>,
}

impl Element for Anchored {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: gpui::Position::Absolute,
            align_self: self.align,
            vn_justify_self: self.justify,
            ..Style::default()
        };
        style.size.width = px(0.).into();
        style.size.height = px(0.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(mut body) = self.body.take() else {
            return;
        };
        body.origin = bounds.origin;
        let clip = body
            .spec
            .clip_from
            .and_then(|id| CLIPS.with(|c| c.borrow().get(&id).cloned().flatten()));
        if body.key.is_none() {
            let mut here = body.into_any_element();
            here.layout_as_root(AvailableSpace::min_size(), window, cx);
            here.prepaint(window, cx);
            self.here = Some(here);
        } else {
            body.defer(clip, window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(here) = &mut self.here {
            here.paint(window, cx);
        }
    }
}

struct Body {
    spec: Spec,
    key: StackKey,
    inner: Option<AnyElement>,
    /// Where the placeholder is, the static position.
    origin: Point<Pixels>,
    /// What the window had placed when this one last looked for its anchor.
    waited: Option<Seen>,
    /// Whether nothing was placed between its last two looks.
    stalled: bool,
    hidden: bool,
    /// How it was placed by a picture.
    drawn: Option<Box<follow::Laid>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    placed: usize,
    /// The ones of `placed` that boxes without their anchors placed.
    given_up: usize,
}

impl Seen {
    fn now(window: &Window) -> Self {
        Self {
            placed: windows::here(window, |w| w.placed_count()),
            given_up: GIVEN_UP.get(),
        }
    }

    fn anchored(self) -> usize {
        self.placed.saturating_sub(self.given_up)
    }
}

impl Element for Body {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    // The box is laid out in `prepaint`, when its anchors are placed.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.find_drawn(window);
        let missing = self.missing(window);
        if missing && self.waits(window) {
            let body = Body {
                spec: self.spec.clone(),
                key: self.key.clone(),
                inner: self.inner.take(),
                drawn: None,
                ..*self
            };
            body.defer(Some(window.vn_clip_state()), window, cx);
            return;
        }
        let Some(mut inner) = self.inner.take() else {
            return;
        };
        if self.waited.is_some() {
            WAITING.with(|w| w.borrow_mut().remove(&self.spec.of));
        }
        let gave_up = missing.then(|| {
            self.drop_missing(window);
            Seen::now(window)
        });
        let node = inner.request_layout(window, cx);
        let container = window.request_layout(
            Style {
                position: gpui::Position::Relative,
                display: gpui::Display::Block,
                ..Style::default()
            },
            [node],
            cx,
        );
        let at = self.place(node, container, window, cx);
        let mut prepaint = |window: &mut Window| {
            window.with_absolute_element_offset(at, |window| {
                inner.prepaint(window, cx);
            })
        };
        match (&self.drawn, self.hidden) {
            (Some(laid), hidden) => {
                let scale = laid.pose.matrix(window.scale_factor());
                window.vn_prepaint_follower(self.spec.of.node, !hidden, |window| {
                    window.with_element_transform(scale, prepaint)
                });
            }
            (None, true) => window.vn_with_hidden(prepaint),
            (None, false) => prepaint(window),
        }
        self.follow(window);
        if let Some(before) = gave_up {
            let placed = Seen::now(window).placed.saturating_sub(before.placed);
            GIVEN_UP.set(before.given_up + placed);
        }
        self.inner = Some(inner);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(inner) = &mut self.inner else {
            return;
        };
        if let Some(laid) = &self.drawn {
            let scale = laid.pose.matrix(window.scale_factor());
            window.vn_paint_follower(self.spec.of.node, !self.hidden, |window| {
                window.with_element_transform(scale, |window| inner.paint(window, cx))
            });
        } else if !self.hidden {
            inner.paint(window, cx);
        }
    }
}

/// One axis of a box aligned in its inset-modified containing block, in window px.
#[derive(Clone, Copy, Debug)]
struct Axis {
    /// The inset-modified containing block.
    room: (f32, f32),
    /// The containing block before `position-area`.
    block: (f32, f32),
    anchor: Option<(f32, f32)>,
    align: SelfAlign,
}

impl Axis {
    /// Where the margin box starts, `length` long.
    fn start(&self, length: f32) -> f32 {
        let (from, to) = self.room;
        let middle = |(a, b): (f32, f32)| (a + b - length) / 2.;
        let start = match self.align.to {
            AlignTo::Center => middle(self.room),
            AlignTo::End => to - length,
            AlignTo::AnchorCenter => middle(self.anchor.unwrap_or(self.room)),
            AlignTo::Normal | AlignTo::Stretch | AlignTo::Start => from,
        };
        let within = |(a, b): (f32, f32)| start.min(b - length).max(a);
        match self.align.safe {
            Some(false) => start,
            Some(true) => within(self.room),
            None if length <= to - from => within(self.room),
            None => within((from.min(self.block.0), to.max(self.block.1))),
        }
    }
}

/// The rows or columns `tracks` selects of the grid the anchor cuts the containing block into.
fn track_range(tracks: u8, (from, to): (f32, f32), (a0, a1): (f32, f32)) -> (f32, f32) {
    let lines = [from.min(a0), a0, a1, to.max(a1)];
    let first = match tracks {
        t if t & START != 0 => 0,
        t if t & CENTER != 0 => 1,
        _ => 2,
    };
    let last = match tracks {
        t if t & END != 0 => 3,
        t if t & CENTER != 0 => 2,
        _ => 1,
    };
    (lines[first], lines[last])
}

/// `normal` self-alignment in a `position-area`: towards the anchor, or towards the only inset set.
fn area_alignment(tracks: u8, start_auto: bool, end_auto: bool) -> SelfAlign {
    let align = |to, safe| SelfAlign { to, safe };
    match (start_auto, end_auto) {
        (true, false) => return align(AlignTo::End, Some(false)),
        (false, true) => return align(AlignTo::Start, Some(false)),
        _ => {}
    }
    align(
        match tracks {
            CENTER => AlignTo::Center,
            ALL => AlignTo::AnchorCenter,
            t if t & START != 0 => AlignTo::End,
            _ => AlignTo::Start,
        },
        None,
    )
}

fn span(area: Area, vertical: bool) -> (f32, f32) {
    if vertical {
        (area.top, area.bottom)
    } else {
        (area.left, area.right)
    }
}

/// The start and end sides of an axis among top, right, bottom, left.
fn sides(vertical: bool) -> (usize, usize) {
    if vertical {
        (0, 2)
    } else {
        (3, 1)
    }
}

/// An anchor among the [`Surroundings`] of a box.
#[derive(Clone)]
struct Anchor {
    target: Target,
    /// Where it is now.
    area: Area,
    /// How far it has scrolled since scrolling was last taken into account.
    since: (f32, f32),
}

/// The boxes an anchored box is placed among, in window px.
#[derive(Clone)]
struct Surroundings {
    block: Area,
    anchors: Vec<Anchor>,
    remembered: Vec<(u32, (f32, f32))>,
}

impl Surroundings {
    fn anchor(&self, target: Option<&Target>) -> Option<&Anchor> {
        let target = target?;
        self.anchors.iter().find(|a| a.target == *target)
    }

    /// Takes the scrolling so far into account.
    fn recalculate(&mut self) {
        for anchor in &mut self.anchors {
            let since = std::mem::take(&mut anchor.since);
            for (_, then) in self
                .remembered
                .iter_mut()
                .filter(|(id, _)| Some(*id) == anchor.target.node())
            {
                *then = (then.0 + since.0, then.1 + since.1);
            }
        }
    }
}

/// Where a box went in one position.
#[derive(Clone)]
struct Outcome {
    plan: Plan,
    /// Where its border box starts in the area, before scrolling.
    at: (f32, f32),
    extent: (f32, f32),
    shift: (f32, f32),
}

impl Outcome {
    fn margin_box(&self, vertical: bool) -> (f32, f32) {
        let (start, end) = sides(vertical);
        let pick = |v: (f32, f32)| if vertical { v.1 } else { v.0 };
        let from = span(self.plan.area, vertical).0 + pick(self.at) + pick(self.shift);
        (
            from - self.plan.margins[start],
            from + pick(self.extent) + self.plan.margins[end],
        )
    }

    /// Whether the margin box is inside `rooms`, the box's inset-modified containing block.
    fn fits(&self, rooms: [(f32, f32); 2]) -> bool {
        // Layout rounds to device pixels.
        const SLACK: f32 = 0.1;
        [false, true].into_iter().all(|vertical| {
            let (from, to) = rooms[usize::from(vertical)];
            let (a, b) = self.margin_box(vertical);
            from <= to + SLACK && a >= from - SLACK && b <= to + SLACK
        })
    }
}

impl Body {
    fn defer(self, clip: Option<VnClipState>, window: &mut Window, cx: &mut App) {
        let (key, fixed, first) = (self.key.clone(), self.spec.fixed, self.waited.is_none());
        let mut body = self.into_any_element();
        body.layout_as_root(AvailableSpace::min_size(), window, cx);
        let offset = window.element_offset();
        if fixed && first {
            window.defer_draw_with_stack_key(body, offset, 0, None, key);
        } else {
            let clip = clip.unwrap_or_else(|| window.vn_clip_state());
            window.vn_defer_draw_in(body, offset, clip, key);
        }
    }

    fn anchors(&self) -> impl Iterator<Item = u32> + '_ {
        self.spec.targets().filter_map(Target::node)
    }

    fn missing(&self, window: &Window) -> bool {
        windows::here(window, |w| self.anchors().any(|id| w.rect(id).is_none()))
    }

    fn drop_missing(&mut self, window: &Window) {
        let named = self.spec.named.iter_mut().map(|(_, id)| id);
        for anchor in self.spec.defaults.iter_mut().chain(named) {
            let gone = |id| windows::here(window, |w| w.rect(id).is_none());
            if anchor.as_ref().and_then(Target::node).is_some_and(gone) {
                *anchor = None;
            }
        }
    }

    /// Whether the box waits another round for a missing anchor. That helps while rounds place
    /// boxes, and once more when the anchor is in a box that is about to give up its own.
    fn waits(&mut self, window: &Window) -> bool {
        if self.key.is_none() || window.vn_deferred_round() >= LAST_WAIT {
            return false;
        }
        let now = Seen::now(window);
        let waits = self.waited.is_none_or(|before| {
            now.anchored() != before.anchored()
                || (now != before || !self.stalled) && self.waits_for_waiting(window)
        });
        self.stalled = self.waited == Some(now);
        if waits && self.waited.replace(now).is_none() {
            WAITING.with(|w| w.borrow_mut().insert(self.spec.of));
        }
        waits
    }

    /// Whether a missing anchor is, or is in, a box that waits itself.
    fn waits_for_waiting(&self, window: &Window) -> bool {
        read_tree(|t| {
            WAITING.with(|waiting| {
                let waiting = waiting.borrow();
                self.anchors().any(|id| {
                    let mut cur = id;
                    while cur != 0 {
                        let of = Positioned {
                            node: cur,
                            pseudo: Pseudo::None,
                        };
                        if waiting.contains(&of) {
                            return windows::here(window, |w| w.rect(id).is_none());
                        }
                        cur = windows::painted_parent(t, cur);
                    }
                    false
                })
            })
        })
    }

    fn block_area(&self, t: &Tree, window: &Window) -> Area {
        let viewport = || {
            let root = match windows::root_of(windows::key(window)) {
                0 => t.root,
                popped => popped,
            };
            let rect = windows::here(window, |w| w.rect(root));
            if let Some(rect) = rect.filter(|_| self.spec.nested) {
                return Area::of(rect);
            }
            let size = window.viewport_size();
            Area::of((0., 0., f32::from(size.width), f32::from(size.height)))
        };
        let Some(id) = self.spec.block else {
            return viewport();
        };
        let Some(rect) = windows::here(window, |w| w.rect(id)) else {
            return viewport();
        };
        let rem = window.rem_size();
        let border = t
            .node(id)
            .and_then(|n| n.computed.as_ref())
            .map_or([0.; 4], |cs| {
                let b = &cs.base.border_widths;
                let zoom = cs.effective_zoom.unwrap_or(1.);
                [b.top, b.right, b.bottom, b.left]
                    .map(|w| w.map_or(0., |w| f32::from(w.to_pixels(rem)) * zoom))
            });
        let port = Area::of(rect).deflate(border);
        let Some(handle) = crate::render::scroll_handle_of(id) else {
            return port;
        };
        let (offset, max) = (handle.offset(), handle.max_offset());
        let mut area = port.moved((f32::from(offset.x), f32::from(offset.y)));
        if self.spec.defaults.iter().any(Option::is_some) {
            area.right += f32::from(max.x).max(0.);
            area.bottom += f32::from(max.y).max(0.);
        }
        area
    }

    /// The anchor's border box as the containing block sees it: with every transform between them.
    fn anchor_area(target: &Target, window: &Window) -> Option<Area> {
        let ours = window.element_transform();
        let id = match target {
            Target::Node(id) => *id,
            Target::Drawn(id, name) => {
                let drawn = crate::element::drawn(*id, name)?;
                return follow::area_seen_from(ours, drawn.transform, drawn.area, window);
            }
        };
        let (rect, moved) = windows::here(window, |w| (w.rect(id), w.transformed_rect(id)));
        let rect = rect?;
        let Some(moved) = moved.or_else(|| (!ours.is_unit()).then_some(rect)) else {
            return Some(Area::of(rect));
        };
        if ours.is_unit() {
            return Some(Area::of(moved));
        }
        let bounds =
            |r: windows::Rect| Bounds::new(point(px(r.0), px(r.1)), size(px(r.2), px(r.3)));
        let area = |b: Bounds<Pixels>| {
            Area::of((
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ))
        };
        let through = area(window.transformed_bounds(ours, bounds(rect)));
        let moved_area = Area::of(moved);
        let same = [
            through.left - moved_area.left,
            through.top - moved_area.top,
            through.right - moved_area.right,
            through.bottom - moved_area.bottom,
        ]
        .iter()
        .all(|d| d.abs() < 0.01);
        if same {
            return Some(Area::of(rect));
        }
        let back = ours.inverse()?;
        Some(area(window.transformed_bounds(back, bounds(moved))))
    }

    fn surroundings(&self, t: &Tree, window: &Window) -> Surroundings {
        let mut remembered = PLACED.with(|m| {
            m.borrow()
                .get(&self.spec.of)
                .map(|p| p.remembered.clone())
                .unwrap_or_default()
        });
        remembered.retain(|(id, _)| self.anchors().any(|a| a == *id));
        let mut anchors: Vec<Anchor> = Vec::new();
        for target in self.spec.targets() {
            if anchors.iter().any(|a| a.target == *target) {
                continue;
            }
            let Some(area) = Self::anchor_area(target, window) else {
                continue;
            };
            let target = target.clone();
            let Some(id) = target.node() else {
                anchors.push(Anchor {
                    target,
                    area,
                    since: (0., 0.),
                });
                continue;
            };
            let now = displacement(t, id, self.spec.block);
            let then = match remembered.iter().find(|(a, _)| *a == id) {
                Some((_, then)) => *then,
                None => {
                    remembered.push((id, now));
                    now
                }
            };
            let since = (now.0 - then.0, now.1 - then.1);
            anchors.push(Anchor {
                target,
                area,
                since,
            });
        }
        Surroundings {
            block: self.block_area(t, window),
            anchors,
            remembered,
        }
    }

    /// Starts the transitions of the lengths whose value changed with their anchor, or came to read
    /// one, since the box was last placed. True when one starts.
    fn transition(&self, cs: &sk_css::ComputedStates, lengths: &Lengths) -> bool {
        let Some(before) = placed(self.spec.of.node, |p| p.lengths) else {
            return false;
        };
        let now = crate::containers::layout_time();
        let mut started = false;
        for field in FIELDS {
            let at = field as usize;
            let (Some(from), Some(to)) = (before.px[at], lengths.px[at]) else {
                continue;
            };
            let id = self.spec.of.node;
            if (from - to).abs() > 0.01
                && (before.pending[at]
                    || lengths.pending[at]
                    || crate::tree::length_runs(id, field))
            {
                started |= crate::tree::transition_length(id, cs, field, (from, to), now);
            }
        }
        started
    }

    /// The look of the box in each of its positions, its own first.
    fn looks(&self, t: &Tree) -> Option<Looks> {
        let cs = t.node(self.spec.of.node)?.computed.as_ref()?;
        let (own, x, zoom) = match self.spec.of.pseudo {
            Pseudo::None => (
                crate::render::resting_style(cs, self.spec.of.node),
                &cs.extras,
                cs.effective_zoom.unwrap_or(1.),
            ),
            Pseudo::Before => {
                let pseudo = cs.before.as_ref()?;
                ((*pseudo.style).clone(), &pseudo.extras, 1.)
            }
            Pseudo::After => {
                let pseudo = cs.after.as_ref()?;
                ((*pseudo.style).clone(), &pseudo.extras, 1.)
            }
        };
        let anchor = x.anchor.as_deref();
        Some(Looks {
            own: Position::new(own, x),
            options: anchor.map(|a| a.options.clone()).unwrap_or_default(),
            order: anchor.and_then(|a| a.order).and_then(TryOrder::vertical),
            visibility: anchor.and_then(|a| a.visibility).unwrap_or_default(),
            scaled: anchor.and_then(|a| a.scaled) == Some(true),
            zoom,
        })
    }

    fn plan(
        &self,
        t: &Tree,
        around: &Surroundings,
        look: &Position,
        option: usize,
        zoom: f32,
        window: &Window,
    ) -> Option<Plan> {
        let cs = t.node(self.spec.of.node)?.computed.as_ref()?;
        let default = self.spec.defaults.get(option).and_then(Option::as_ref);
        let of = Placing {
            spec: &self.spec,
            default,
            turned: option != 0,
            origin: self.origin,
            zoom,
        };
        Some(cs.with_text_basis(|| Plan::new(&of, t, around, look, window)))
    }

    /// Lays the box out by `plan`.
    fn lay_out(
        &self,
        plan: Plan,
        around: &Surroundings,
        (node, container): (LayoutId, LayoutId),
        window: &mut Window,
        cx: &mut App,
    ) -> Outcome {
        let (width, height) = (plan.area.width(), plan.area.height());
        window.vn_set_layout_geometry(
            container,
            &VnGeometry {
                size: size(Some(px(width).into()), Some(px(height).into())),
                ..VnGeometry::default()
            },
        );
        window.vn_set_layout_geometry(node, &plan.geometry);
        window.compute_layout(
            container,
            size(
                AvailableSpace::Definite(px(width)),
                AvailableSpace::Definite(px(height)),
            ),
            cx,
        );
        let laid = window.layout_bounds(node);
        let offset = window.element_offset();
        let at = (
            f32::from(laid.origin.x - offset.x),
            f32::from(laid.origin.y - offset.y),
        );
        let extent = window.vn_unrounded_layout_size(node).unwrap_or(laid.size);
        let extent = (f32::from(extent.width), f32::from(extent.height));
        let moved = (
            plan.align(false, at.0, extent.0),
            plan.align(true, at.1, extent.1),
        );
        let since = around
            .anchor(plan.default.as_ref())
            .map_or((0., 0.), |a| a.since);
        Outcome {
            at: (at.0 + moved.0, at.1 + moved.1),
            extent,
            shift: (
                if plan.follows.0 { since.0 } else { 0. },
                if plan.follows.1 { since.1 } else { 0. },
            ),
            plan,
        }
    }

    fn plan_for(
        &self,
        around: &Surroundings,
        looks: &Looks,
        option: usize,
        window: &Window,
    ) -> Option<Plan> {
        read_tree(|t| self.plan(t, around, &looks.at(option), option, looks.zoom, window))
    }

    /// Lays the box out in the position it had, or the first one it fits in. Without an outcome it
    /// fits in none, and stays in the one returned.
    fn choose(
        &self,
        around: &mut Surroundings,
        looks: &Looks,
        last: Option<usize>,
        ids: (LayoutId, LayoutId),
        window: &mut Window,
        cx: &mut App,
    ) -> (usize, Option<Outcome>) {
        let current = last.unwrap_or(0);
        if last.is_some() || looks.order.is_none() {
            if let Some(plan) = self.plan_for(around, looks, current, window) {
                let (mut rooms, follows) = (plan.rooms, plan.follows);
                let laid = self.lay_out(plan, around, ids, window, cx);
                if around.anchors.iter().any(|a| a.since != (0., 0.)) {
                    // The edges an anchor sets move with it; the other ones stay.
                    let mut now = around.clone();
                    now.recalculate();
                    if let Some(now) = self.plan_for(&now, looks, current, window) {
                        if follows.0 {
                            rooms[0] = now.rooms[0];
                        }
                        if follows.1 {
                            rooms[1] = now.rooms[1];
                        }
                    }
                }
                if laid.fits(rooms) {
                    return (current, Some(laid));
                }
            }
        }

        around.recalculate();
        let mut order: Vec<usize> = (0..=looks.options.len()).collect();
        if let Some(vertical) = looks.order {
            let room = |option: usize| {
                self.plan_for(around, looks, option, window)
                    .map_or(0., |p| {
                        let (from, to) = p.rooms[usize::from(vertical)];
                        to - from
                    })
            };
            order.sort_by_cached_key(|&o| std::cmp::Reverse((room(o) * 64.) as i64));
        }
        if last.is_some() {
            order.retain(|&o| o != current);
            order.insert(0, current);
        }
        for option in order {
            let Some(plan) = self.plan_for(around, looks, option, window) else {
                continue;
            };
            let rooms = plan.rooms;
            let laid = self.lay_out(plan, around, ids, window, cx);
            if laid.fits(rooms) {
                return (option, Some(laid));
            }
        }
        (current, None)
    }

    /// Lays the box out in its containing block and returns where the window draws that block's
    /// origin for it.
    fn place(
        &mut self,
        node: LayoutId,
        container: LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) -> Point<Pixels> {
        let ids = (node, container);
        let Some((mut around, looks)) =
            read_tree(|t| Some((self.surroundings(t, window), self.looks(t)?)))
        else {
            return self.origin;
        };
        let frame = self.spec.frame(looks.scaled, window);
        let static_position = self.origin;
        if let Some(frame) = &frame {
            around = frame.into_world(around);
            self.origin = frame.point_into_world(self.origin);
        }
        let drawn = self.spec.is_drawn();
        let last = PLACED.with(|m| m.borrow().get(&self.spec.of).map(|p| p.option));
        let kept = last.filter(|&o| o <= looks.options.len());
        if kept != last {
            around.recalculate();
        }
        let tries = !looks.options.is_empty() || looks.visibility.no_overflow;
        let (option, mut outcome) = if tries {
            self.choose(&mut around, &looks, kept, ids, window, cx)
        } else {
            (0, None)
        };
        let overflows = tries && outcome.is_none();

        let look = looks.at(option);
        let resting = match &outcome {
            Some(laid) => laid.plan.lengths,
            None => match self.plan_for(&around, &looks, option, window) {
                Some(plan) => {
                    let lengths = plan.lengths;
                    outcome = Some(self.lay_out(plan, &around, ids, window, cx));
                    lengths
                }
                None => return self.origin,
            },
        };
        if self.spec.of.pseudo == Pseudo::None {
            let animated = read_tree(|t| {
                let id = self.spec.of.node;
                let cs = t.node(id)?.computed.as_ref()?;
                let transitions = !cs.transitions.is_empty() && !self.spec.nested && !drawn;
                if transitions && self.transition(cs, &resting) {
                    window.request_animation_frame();
                }
                let style = if option == 0 {
                    crate::render::animated_style(cs, id)?
                } else {
                    use gpui::Refineable as _;
                    let now = crate::containers::layout_time();
                    let over = crate::tree::animation_overlay(id, &cs.base, now)?;
                    let mut style = look.style.clone();
                    style.refine(&over);
                    style
                };
                let look = Position {
                    style,
                    ..look.clone()
                };
                self.plan(t, &around, &look, option, looks.zoom, window)
            });
            if let Some(mut plan) = animated {
                let rested = outcome.as_ref().map(|o| o.plan.follows);
                plan.follows = rested.unwrap_or(plan.follows);
                outcome = Some(self.lay_out(plan, &around, ids, window, cx));
            }
        }
        let Some(laid) = outcome else {
            return self.origin;
        };
        let plan = &laid.plan;
        self.hidden = read_tree(|t| {
            self.spec
                .hides(t, &around, &look, option, looks.visibility, window)
        }) || (overflows && looks.visibility.no_overflow);
        let default = plan.default.as_ref().and_then(Target::node);
        let insets = plan.used_insets(laid.at, laid.extent);
        PLACED.with(|m| {
            m.borrow_mut().insert(
                self.spec.of,
                Placed {
                    win: windows::key(window),
                    live: true,
                    block: self.spec.block,
                    default,
                    follows: plan.follows,
                    remembered: around.remembered.clone(),
                    shift: laid.shift,
                    insets,
                    margins: plan.margins.map(|m| m / plan.zoom),
                    lengths: resting,
                    option,
                    hidden: self.hidden,
                    drawn,
                    turned: (option != 0).then(|| Rc::new(look.clone())),
                },
            )
        });
        let at = window.layout_bounds(node).origin - window.element_offset();
        let to = (
            plan.area.left + laid.at.0 + laid.shift.0,
            plan.area.top + laid.at.1 + laid.shift.1,
        );
        if !drawn {
            return point(px(to.0) - at.x, px(to.1) - at.y);
        }
        let pose = follow::Pose::new(to, frame.as_ref(), window.scale_factor());
        self.drawn = Some(Box::new(follow::Laid {
            pose,
            origin: static_position,
            tries,
            stays: !overflows && !laid.plan.is_animated(&resting),
            around,
            look,
            option,
            visibility: looks.visibility,
            scaled: looks.scaled,
            zoom: looks.zoom,
            outcome: laid,
        }));
        pose.at - at
    }
}

impl Spec {
    fn targets(&self) -> impl Iterator<Item = &Target> {
        let named = self.named.iter().filter_map(|(_, target)| target.as_ref());
        self.defaults.iter().flatten().chain(named)
    }

    /// Whether `position-visibility` hides the box for the state of its default anchor.
    fn hides(
        &self,
        t: &Tree,
        around: &Surroundings,
        look: &Position,
        option: usize,
        visibility: Visibility,
        window: &Window,
    ) -> bool {
        let default = self.defaults.get(option).and_then(Option::as_ref);
        if around.anchor(default).is_none() {
            return visibility.valid && reads_default(look);
        }
        visibility.visible
            && !match default {
                Some(Target::Node(id)) => seen(t, *id, self.block, window),
                Some(Target::Drawn(id, name)) => {
                    follow::is_in_port(*id, name)
                        && (self.block == Some(*id) || seen(t, *id, self.block, window))
                }
                None => true,
            }
    }
}

/// Whether an anchor can be seen from the containing block `block`: shown, and not clipped away on
/// the way there.
fn seen(t: &Tree, id: u32, block: Option<u32>, window: &Window) -> bool {
    let hidden = inherited_visibility(t, id) == Some(gpui::Visibility::Hidden);
    if hidden || placed(id, |p| p.hidden) == Some(true) {
        return false;
    }
    let Some(rect) = windows::here(window, |w| w.rect(id)) else {
        return false;
    };
    let mut left = Area::of(rect);
    let block = not_root(t, block);
    let mut cur = id;
    while let Some(up) = block_of(t, cur).filter(|&up| Some(up) != block) {
        let clips = t
            .node(up)
            .and_then(|n| n.computed.as_ref())
            .map_or((false, false), |cs| {
                let paint = cs.extras.contain_paint == Some(true);
                let clip = |o| paint || !matches!(o, None | Some(gpui::Overflow::Visible));
                (clip(cs.base.overflow.x), clip(cs.base.overflow.y))
            });
        if let Some(port) = windows::here(window, |w| w.rect(up)).map(Area::of) {
            if clips.0 {
                (left.left, left.right) = (left.left.max(port.left), left.right.min(port.right));
            }
            if clips.1 {
                (left.top, left.bottom) = (left.top.max(port.top), left.bottom.min(port.bottom));
            }
        }
        cur = up;
    }
    let empty = |from: f32, to: f32, length: f32| {
        if length > 0. {
            to - from <= 0.
        } else {
            to < from
        }
    };
    !empty(left.left, left.right, rect.2) && !empty(left.top, left.bottom, rect.3)
}

fn inherited_visibility(t: &Tree, id: u32) -> Option<gpui::Visibility> {
    let mut cur = id;
    while let Some(node) = t.node(cur) {
        let own = node.computed.as_ref().and_then(|cs| cs.base.visibility);
        if own.is_some() {
            return own;
        }
        cur = node.parent;
    }
    None
}

/// The box's own position and the ones to try after it.
struct Looks {
    own: Position,
    options: Rc<[TryOption]>,
    /// The axis whose room sorts them, vertical when true.
    order: Option<bool>,
    visibility: Visibility,
    /// `position-scale: anchor`.
    scaled: bool,
    zoom: f32,
}

impl Looks {
    fn at(&self, option: usize) -> Position {
        match option.checked_sub(1).and_then(|i| self.options.get(i)) {
            Some(option) => self.own.clone().with(option),
            None => self.own.clone(),
        }
    }
}

/// The geometry an anchored box is laid out with, all in window px.
#[derive(Clone)]
struct Plan {
    /// The containing block after `position-area`.
    area: Area,
    geometry: VnGeometry,
    /// Per axis: how the box is aligned once its size is known, unless its insets already place it.
    aligned: [Option<Axis>; 2],
    /// Per axis: the inset-modified containing block.
    rooms: [(f32, f32); 2],
    default: Option<Target>,
    /// Top, right, bottom, left; an `auto` inset is `None`, an `auto` margin 0.
    insets: [Option<f32>; 4],
    margins: [f32; 4],
    follows: (bool, bool),
    zoom: f32,
    lengths: Lengths,
}

/// The box a [`Plan`] is for.
struct Placing<'a> {
    spec: &'a Spec,
    default: Option<&'a Target>,
    /// Whether layout has yet to learn the lengths of `position-try-fallbacks`.
    turned: bool,
    /// The static position.
    origin: Point<Pixels>,
    zoom: f32,
}

impl Plan {
    fn new(
        of: &Placing<'_>,
        t: &Tree,
        around: &Surroundings,
        look: &Position,
        window: &Window,
    ) -> Self {
        let Placing {
            spec,
            default: default_id,
            turned,
            origin,
            zoom,
        } = *of;
        let style = &look.style;
        let anchor = look.anchor.as_deref();
        let rem = window.rem_size();
        let area_of = |id: Option<&Target>| {
            let anchor = around.anchor(id)?;
            Some(anchor.area.moved((-anchor.since.0, -anchor.since.1)))
        };
        let default = area_of(default_id);
        let tracks = anchor
            .and_then(|a| a.area.flatten())
            .filter(|_| default.is_some())
            .map(|a| a.tracks());
        let area = match (tracks, default) {
            (Some((across, down)), Some(anchor)) => {
                let (left, right) =
                    track_range(across, span(around.block, false), span(anchor, false));
                let (top, bottom) = track_range(down, span(around.block, true), span(anchor, true));
                Area {
                    left,
                    top,
                    right,
                    bottom,
                }
            }
            _ => around.block,
        };
        let named = |name: Option<&Name>| match name {
            None => default_id,
            Some(name) => {
                let named = spec.named.iter().find(|(n, _)| n == name)?;
                named.1.as_ref()
            }
        };
        let length = |field: Field, from: Option<Length>| -> Option<f32> {
            let basis = if field.vertical() && !field.is_margin() {
                area.height()
            } else {
                area.width()
            };
            if !is_pending(from) {
                return match from? {
                    Length::Definite(d) => Some(resolve(d, basis, zoom, rem)),
                    _ => None,
                };
            }
            let value = anchor?.value(field)?;
            let answer = &mut |query: Query<'_>| {
                Some(
                    match query {
                        Query::Side { name, side } => {
                            let (a0, a1) = span(area_of(named(name))?, field.vertical());
                            let (from, to) = span(area, field.vertical());
                            let edge = a0 + (a1 - a0) * side.along(field)?;
                            if matches!(field, Field::Bottom | Field::Right) {
                                to - edge
                            } else {
                                edge - from
                            }
                        }
                        Query::Size { name, vertical } => {
                            let (a0, a1) = span(area_of(named(name))?, vertical);
                            a1 - a0
                        }
                    } / zoom,
                )
            };
            value.resolve(basis / zoom, answer).map(|v| v * zoom)
        };

        let mut lengths = Lengths::default();
        for field in FIELDS {
            let from = field.of(style);
            lengths.px[field as usize] = length(field, from).map(|v| v / zoom);
            lengths.pending[field as usize] = is_pending(from);
        }
        let length = |field: Field| lengths.px[field as usize].map(|v| v * zoom);
        let inset_fields = [Field::Top, Field::Right, Field::Bottom, Field::Left];
        let mut insets = inset_fields.map(length);
        let mut aligned = [None, None];
        let mut rooms = [(0., 0.); 2];
        let mut align = size(None, None);
        let mut margin = [None; 4];
        let mut margins = [0.; 4];
        for vertical in [false, true] {
            let (start, end) = sides(vertical);
            let declared = if vertical {
                look.align_self
            } else {
                look.justify_self
            };
            let mut own = declared.unwrap_or(SelfAlign {
                to: AlignTo::Normal,
                safe: None,
            });
            if own.to == AlignTo::AnchorCenter && default.is_none() {
                own.to = AlignTo::Center;
            }
            let (start_auto, end_auto) = (insets[start].is_none(), insets[end].is_none());
            if let Some((across, down)) = tracks {
                if own.to == AlignTo::Normal {
                    let tracks = if vertical { down } else { across };
                    own = area_alignment(tracks, start_auto, end_auto);
                }
            }
            let fills = tracks.is_some() || own.to == AlignTo::AnchorCenter;
            if fills {
                insets[start].get_or_insert(0.);
                insets[end].get_or_insert(0.);
            } else if start_auto && end_auto {
                let at = f32::from(if vertical { origin.y } else { origin.x });
                insets[start] = Some(at - span(area, vertical).0);
                aligned[usize::from(vertical)] = Some(Axis {
                    room: (at, at),
                    block: span(around.block, vertical),
                    anchor: None,
                    align: SelfAlign {
                        to: static_align(t, spec.of, style, vertical),
                        safe: Some(false),
                    },
                });
            }
            let (from, to) = span(area, vertical);
            rooms[usize::from(vertical)] = (
                from + insets[start].unwrap_or(0.),
                to - insets[end].unwrap_or(0.),
            );
            let margin_fields = if vertical {
                [Field::MarginTop, Field::MarginBottom]
            } else {
                [Field::MarginLeft, Field::MarginRight]
            };
            for (field, side) in margin_fields.into_iter().zip([start, end]) {
                let from = field.of(style);
                margins[side] = length(field).unwrap_or(0.);
                if turned && !fills && from == Some(Length::Auto) {
                    margin[side] = from;
                } else if turned || is_pending(from) || (fills && from == Some(Length::Auto)) {
                    margin[side] = Some(px(margins[side]).into());
                }
            }
            let to = if let (Some(from), Some(until)) = (insets[start], insets[end]) {
                let (a, b) = span(area, vertical);
                let axis = Axis {
                    room: (a + from, b - until),
                    block: span(around.block, vertical),
                    anchor: default.map(|a| span(a, vertical)),
                    align: own,
                };
                match own.to {
                    AlignTo::Normal => None,
                    AlignTo::Stretch => Some(gpui::AlignItems::Stretch),
                    _ => {
                        aligned[usize::from(vertical)] = Some(axis);
                        Some(gpui::AlignItems::Start)
                    }
                }
            } else {
                None
            };
            if vertical {
                align.height = to;
            } else {
                align.width = to;
            }
        }

        let sized = |field: Field| -> Option<Length> {
            let from = field.of(style);
            match from {
                Some(Length::VnCalcSize(_)) if !is_pending(from) => turned.then_some(from?),
                _ => (turned || is_pending(from))
                    .then(|| length(field).map_or(Length::Auto, |v| px(v.max(0.)).into())),
            }
        };
        let geometry = VnGeometry {
            inset: insets.map(|v| v.map_or(Length::Auto, |v| px(v).into())),
            margin,
            size: size(sized(Field::Width), sized(Field::Height)),
            min_size: size(sized(Field::MinWidth), sized(Field::MinHeight)),
            max_size: size(sized(Field::MaxWidth), sized(Field::MaxHeight)),
            align,
        };

        let follows = |vertical: bool| {
            let Some(default) = default_id.filter(|_| default.is_some()) else {
                return false;
            };
            if tracks.is_some() {
                return true;
            }
            let axis = &aligned[usize::from(vertical)];
            if axis.is_some_and(|a| a.align.to == AlignTo::AnchorCenter) {
                return true;
            }
            let mut found = false;
            for field in FIELDS
                .into_iter()
                .filter(|f| f.is_inset() && f.vertical() == vertical && is_pending(f.of(style)))
            {
                let Some(value) = anchor.and_then(|a| a.value(field)) else {
                    continue;
                };
                value.each_side(&mut |name| {
                    found |=
                        named(name).is_some_and(|id| id == default || scrolls_with(t, id, default));
                });
            }
            found
        };
        Plan {
            follows: (follows(false), follows(true)),
            area,
            geometry,
            aligned,
            rooms,
            default: default_id.cloned(),
            insets,
            margins,
            zoom,
            lengths,
        }
    }

    /// How far alignment moves the box from where layout put it, `at` in the area.
    fn align(&self, vertical: bool, at: f32, length: f32) -> f32 {
        let Some(axis) = &self.aligned[usize::from(vertical)] else {
            return 0.;
        };
        let (start, end) = sides(vertical);
        let outer = length + self.margins[start] + self.margins[end];
        let from = span(self.area, vertical).0 + at - self.margins[start];
        axis.start(outer) - from
    }

    fn used_insets(&self, at: (f32, f32), extent: (f32, f32)) -> [f32; 4] {
        let [top, right, bottom, left] = self.margins;
        let auto = [
            at.1 - top,
            self.area.width() - at.0 - extent.0 - right,
            self.area.height() - at.1 - extent.1 - bottom,
            at.0 - left,
        ];
        std::array::from_fn(|side| self.insets[side].unwrap_or(auto[side]) / self.zoom)
    }
}

/// Which edge of an out-of-flow box its flex or grid parent puts at the static position.
fn static_align(t: &Tree, of: Positioned, own: &StyleRefinement, vertical: bool) -> AlignTo {
    use gpui::{AlignContent, AlignItems, Display, FlexDirection};
    let Some(parent) = t
        .node(of.parent(t))
        .and_then(|n| n.computed.as_ref())
        .map(|cs| &cs.base)
    else {
        return AlignTo::Start;
    };
    let flex = match parent.display {
        Some(Display::Flex) => true,
        Some(Display::Grid) => false,
        _ => return AlignTo::Start,
    };
    let direction = parent.flex_direction.unwrap_or(FlexDirection::Row);
    let column = matches!(
        direction,
        FlexDirection::Column | FlexDirection::ColumnReverse
    );
    let reverse = flex
        && matches!(
            direction,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        );
    if flex && column == vertical {
        let (start, end) = if reverse {
            (AlignTo::End, AlignTo::Start)
        } else {
            (AlignTo::Start, AlignTo::End)
        };
        return match parent.justify_content {
            Some(AlignContent::Start) => AlignTo::Start,
            Some(AlignContent::End) => AlignTo::End,
            Some(AlignContent::FlexEnd) => end,
            Some(
                AlignContent::Center
                | AlignContent::SafeCenter
                | AlignContent::SpaceAround
                | AlignContent::SpaceEvenly,
            ) => AlignTo::Center,
            _ => start,
        };
    }
    let align = if vertical || flex {
        own.align_self.or(parent.align_items)
    } else {
        own.vn_justify_self.or(parent.vn_justify_items)
    };
    match align {
        Some(AlignItems::End | AlignItems::FlexEnd) => AlignTo::End,
        Some(AlignItems::Center) => AlignTo::Center,
        _ => AlignTo::Start,
    }
}

fn resolve(length: DefiniteLength, basis: f32, zoom: f32, rem: Pixels) -> f32 {
    let base = AbsoluteLength::Pixels(px(basis.max(0.) / zoom));
    f32::from(length.to_pixels(base, rem)) * zoom
}

fn scrolls_with(t: &Tree, a: &Target, b: &Target) -> bool {
    match (a.node(), b.node()) {
        (Some(a), Some(b)) => scroller(t, a) == scroller(t, b),
        _ => false,
    }
}

/// The nearest scroll container above a box.
fn scroller(t: &Tree, id: u32) -> u32 {
    let mut cur = id;
    loop {
        cur = placed(cur, |p| p.block.unwrap_or(0))
            .unwrap_or_else(|| crate::scroll::scroll_parent(t, cur));
        if cur == 0 || crate::render::scroll_handle_of(cur).is_some() {
            return cur;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boxes of a document given as `(parent, inline style)`, parent 0 being the root.
    fn tree(boxes: &[(usize, &str)]) -> Vec<u32> {
        let sheet: String = boxes
            .iter()
            .enumerate()
            .map(|(i, (_, style))| format!(".b{} {{ {style} }}", i + 1))
            .collect();
        crate::tree::set_engine(sk_css::Engine::compile(&sheet));
        let ids = crate::tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let mut ids = vec![root];
            for (parent, _) in boxes {
                let id = t.create_element(div);
                t.set_class(id, &format!("b{}", ids.len()));
                let at = t.node(ids[*parent]).unwrap().children.len();
                t.insert(id, ids[*parent], at as u32);
                ids.push(id);
            }
            ids
        });
        crate::tree::restyle_all();
        begin_frame(windows::primary());
        ids
    }

    /// The box the last one of the document takes for `--a`, as its place in the list.
    fn found(boxes: &[(usize, &str)]) -> Option<usize> {
        let ids = tree(boxes);
        read_tree(|t| {
            let of = Positioned {
                node: *ids.last().unwrap(),
                pseudo: Pseudo::None,
            };
            let fixed = extras_of(t, of.node).unwrap().fixed == Some(true);
            let lookup = Lookup {
                t,
                of,
                block: containing_block(t, of.parent(t), fixed).0,
                win: windows::primary(),
            };
            let id = lookup.named(&Name::from("--a"))?;
            ids.iter().position(|&i| i == id)
        })
    }

    #[test]
    fn a_name_goes_to_the_last_element_laid_out_before_the_box() {
        let at = "position: absolute";
        let a = "anchor-name: --a";
        assert_eq!(found(&[(0, a), (0, a), (0, at)]), Some(2));
        assert_eq!(found(&[(0, a), (0, "anchor-name: --b"), (0, at)]), Some(1));
        assert_eq!(found(&[(0, at)]), None);
        assert_eq!(
            found(&[(0, a), (0, "display: none; anchor-name: --a"), (0, at)]),
            Some(1)
        );
        assert_eq!(
            found(&[(0, "display: none"), (1, a), (0, at)]),
            None,
            "inside a hidden box"
        );
        assert_eq!(found(&[(0, a), (1, a), (2, at), (0, a), (2, at)]), Some(2));
    }

    #[test]
    fn a_box_never_takes_an_anchor_laid_out_with_it_or_after_it() {
        let block = "position: relative; anchor-name: --a";
        assert_eq!(found(&[(0, block), (1, "position: absolute")]), None);
        assert_eq!(
            found(&[(0, block), (1, "position: fixed")]),
            Some(1),
            "the viewport contains a fixed box"
        );
        let own = "position: absolute; anchor-name: --a";
        assert_eq!(found(&[(0, own)]), None);
        assert_eq!(
            found(&[(0, own), (0, "position: absolute")]),
            Some(1),
            "an out-of-flow anchor before the box"
        );
    }

    #[test]
    fn a_scope_hides_its_names_on_both_sides() {
        let (a, at) = ("anchor-name: --a", "position: absolute");
        let scope = "anchor-scope: --a";
        assert_eq!(found(&[(0, scope), (1, a), (0, at)]), None);
        assert_eq!(found(&[(0, a), (0, scope), (2, at)]), None);
        assert_eq!(found(&[(0, scope), (1, a), (0, a), (1, at)]), Some(2));
        assert_eq!(found(&[(0, "anchor-scope: --b"), (1, a), (0, at)]), Some(2));
        assert_eq!(found(&[(0, "anchor-scope: all"), (1, a), (0, at)]), None);
    }

    #[test]
    fn a_box_stays_in_its_room_then_in_the_containing_block() {
        let axis = |to, safe| Axis {
            room: (100., 200.),
            block: (0., 300.),
            anchor: Some((90., 110.)),
            align: SelfAlign { to, safe },
        };
        let end = |safe, length| axis(AlignTo::End, safe).start(length);
        assert_eq!(end(None, 60.), 140.);
        assert_eq!(end(None, 150.), 50.);
        assert_eq!(end(None, 250.), 0.);
        assert_eq!(end(None, 350.), 0.);
        assert_eq!(end(Some(true), 150.), 100.);
        assert_eq!(end(Some(false), 250.), -50.);
        let center = |safe, length| axis(AlignTo::AnchorCenter, safe).start(length);
        assert_eq!(center(None, 60.), 100.);
        assert_eq!(center(None, 120.), 40.);
        assert_eq!(center(Some(false), 60.), 70.);
    }

    #[test]
    fn an_anchor_outside_the_block_widens_the_grid() {
        let block = (0., 300.);
        assert_eq!(track_range(START, block, (100., 140.)), (0., 100.));
        assert_eq!(track_range(CENTER | END, block, (100., 140.)), (100., 300.));
        assert_eq!(track_range(END, block, (280., 340.)), (340., 340.));
        assert_eq!(track_range(START, block, (-50., -10.)), (-50., -50.));
        assert_eq!(track_range(ALL, block, (-50., -10.)), (-50., 300.));
    }
}
