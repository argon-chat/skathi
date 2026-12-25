//! `text-transition: numeric`. Layout takes a new text at once; for the time of the transition its
//! glyphs are painted away from their places ([`gpui::VnTextMotion`]), next to the digits they
//! replace, and the boxes beside the element glide to their new places the same way. Nothing is
//! laid out again for it.

mod number;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    point, px, AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Point, SharedString, TextLayout, VnExtraText, VnLineMove,
    VnMovedChar, VnTextLine, VnTextMotion, VnTextPlace, Window,
};
use sk_css::{LayoutTransition, Tween};

use crate::idmap::IdMap;
use crate::tree::{Kind, Tree};
use crate::windows::{self, WinKey};
use number::Match;

/// The part of a row nobody sees a digit miss.
const ROW_STEP: f32 = 0.005;

/// From one digit to the next, in heights of the font: just clear of each other, so that a roll stays
/// near its line.
const PITCH: f32 = 0.6;

/// How many children on either side of an element glide with it.
const NEIGHBOURS: usize = 16;

/// What an element showed when it was last painted.
struct Seen {
    win: WinKey,
    text: SharedString,
    layout: TextLayout,
    /// From the box of its element to the start of the line.
    start: f32,
}

/// One character's place in the line. Its digits are rows of a strip that moves through it.
struct Slot {
    /// The rows that can show, by number; `None` is an empty one. The last pushed is the target.
    strip: Vec<(i32, Option<char>)>,
    row: Tween,
    /// The middle of the character, from the box of the element.
    x: Tween,
}

/// When and how a change is taken.
struct Turn {
    now: Instant,
    along: LayoutTransition,
    scale: f32,
}

struct Roll {
    win: WinKey,
    /// The last frame that painted it.
    painted: u64,
    /// One slot per character of the text.
    slots: Vec<Slot>,
    leaving: Vec<Slot>,
    edges: [Tween; 2],
    /// In a line with other elements: how far the start of the text is from its place, and how far
    /// past its place the end of the line may be. The slots and the edges count from that start.
    lead: Tween,
    limit: f32,
}

/// A change found while its text was laid out, for the boxes around it that are placed first.
struct Change {
    found: Match,
    along: LayoutTransition,
    before: VnTextLine,
    /// Where it was in a line with other elements.
    from: Option<VnTextPlace>,
    layout: TextLayout,
    text: SharedString,
}

/// A box beside a changed element.
struct Glide {
    win: WinKey,
    painted: u64,
    lead: u32,
    /// Where it was on screen, from its parent's box, until the next prepaint takes it.
    was: Option<(f32, f32)>,
    x: Option<Tween>,
}

#[derive(Default)]
struct State {
    seen: IdMap<Seen>,
    /// The frames each window began.
    frames: HashMap<WinKey, u64>,
    /// The elements whose text changed since they were painted, and the frame before the change.
    pending: IdMap<u64>,
    changes: IdMap<Change>,
    rolls: IdMap<Roll>,
    glides: IdMap<Glide>,
    /// Where text nodes beside such elements were painted, from their parent's box.
    texts: IdMap<(f32, f32)>,
    /// How far paragraphs put boxes from their places in this frame.
    displaced: IdMap<f32>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub(crate) fn transition(t: &Tree, element: u32) -> Option<LayoutTransition> {
    let computed = t.node(element)?.computed.as_ref()?;
    computed.extras.text_transition.flatten()
}

/// The element whose own text `holder` shows. Several text nodes in one element count on their own.
fn element_of(t: &Tree, holder: u32) -> (u32, u32) {
    let Some(node) = t.node(holder).filter(|node| node.kind == Kind::Text) else {
        return (holder, holder);
    };
    let alone = t.node(node.parent).is_none_or(|parent| {
        let texts = parent.children.iter().filter(|&&id| {
            t.node(id)
                .is_some_and(|n| n.kind == Kind::Text && !n.text.is_empty())
        });
        texts.count() <= 1
    });
    (node.parent, if alone { node.parent } else { holder })
}

/// The text of `holder` is about to be, or was, replaced.
pub(crate) fn changed(t: &Tree, holder: u32) {
    if !sk_css::uses_text_transition() {
        return;
    }
    let (_, key) = element_of(t, holder);
    with(|s| {
        let Some(seen) = s.seen.get(&key) else {
            return;
        };
        let frame = s.frame(seen.win);
        // A change that no frame has shown: the element is hidden, and what it last showed is old.
        if s.pending.insert(key, frame).is_some_and(|at| at < frame) {
            s.seen.remove(&key);
            s.pending.remove(&key);
        }
    });
}

/// Called before the frame's rectangles replace the last ones.
pub(crate) fn begin_frame(t: &Tree, win: WinKey) {
    if !sk_css::uses_text_transition() {
        return;
    }
    with(|s| {
        s.changes.clear();
        s.displaced.clear();
        *s.frames.entry(win).or_default() += 1;
        let frame = s.frame(win);
        // One that is not painted any more, hidden or without the property, would keep the window
        // drawing until its time is up.
        let shown = |of: WinKey, painted: u64| of != win || painted + 1 >= frame;
        s.rolls.retain(|_, roll| shown(roll.win, roll.painted));
        s.glides.retain(|_, g| {
            shown(g.win, g.painted) && (g.win != win || g.was.is_none() && applies(t, g.lead))
        });
        let due: Vec<u32> = s
            .pending
            .iter()
            .filter(|(key, at)| {
                let seen = s.seen.get(key).filter(|seen| seen.win == win);
                // A paragraph moves its lines itself.
                **at + 1 == frame && seen.is_some_and(|seen| !seen.layout.vn_in_paragraph())
            })
            .map(|(key, _)| *key)
            .collect();
        for key in due {
            beside(t, s, win, key);
        }
    });
}

/// Notes where the boxes in the line of a changed element are.
fn beside(t: &Tree, s: &mut State, win: WinKey, lead: u32) {
    let Some(parent) = t.node(lead).map(|n| n.parent) else {
        return;
    };
    let Some(children) = t.node(parent).map(|n| &n.children) else {
        return;
    };
    let Some(at) = children.iter().position(|&id| id == lead) else {
        return;
    };
    let frame = s.frame(win);
    let rect = |id| windows::peek(win, |w| w.rect(id)).flatten();
    let (Some(outer), Some(own)) = (rect(parent), rect(lead)) else {
        return;
    };
    let near = &children[at.saturating_sub(NEIGHBOURS)..children.len().min(at + NEIGHBOURS + 1)];
    for &id in near {
        let place = match t.node(id).map(|n| n.kind) {
            Some(Kind::Element) if t.node(id).is_some_and(crate::layout_move::tracked) => None,
            Some(Kind::Element) => rect(id)
                .filter(|r| r.1 < own.1 + own.3 && r.1 + r.3 > own.1)
                .map(|r| (r.0 - outer.0, r.1 - outer.1)),
            Some(Kind::Text) => s.texts.get(&id).copied(),
            _ => None,
        };
        if let Some(place) = place {
            let glide = s.glides.entry(id).or_insert(Glide {
                win,
                painted: 0,
                lead,
                was: None,
                x: None,
            });
            (glide.win, glide.lead, glide.was) = (win, lead, Some(place));
            glide.painted = frame;
        }
    }
}

/// The elements in motion, for the caches that may not replay them.
pub(crate) fn moving(t: &Tree, now: Instant) -> Vec<u32> {
    if !sk_css::uses_text_transition() {
        return Vec::new();
    }
    with(|s| {
        let rolls = s.rolls.iter().filter(|(_, roll)| !roll.done(now));
        let glides = s.glides.iter().filter(|(_, glide)| !glide.done(now));
        let ids = rolls.map(|(&id, _)| id).chain(glides.map(|(&id, _)| id));
        ids.filter(|&id| t.animation_attached(id)).collect()
    })
}

/// Drops what has arrived and says whether anything did: a last frame paints it as plain text.
pub(crate) fn tick(now: Instant) -> bool {
    if !sk_css::uses_text_transition() {
        return false;
    }
    let arrived = with(|s| {
        let mut arrived = Vec::new();
        s.rolls.retain(|&id, roll| {
            let done = roll.done(now);
            arrived.extend(done.then_some(id));
            !done
        });
        s.glides.retain(|&id, glide| {
            let done = glide.done(now);
            arrived.extend(done.then_some(id));
            !done
        });
        arrived
    });
    crate::tree::with_tree(|t| arrived.iter().for_each(|&id| t.touch(id)));
    !arrived.is_empty()
}

/// Notes how far the paragraph around the box `id` puts it from its place.
pub(crate) fn note_displaced(id: u32, by: Pixels) {
    with(|s| s.displaced.insert(id, f32::from(by)));
}

/// How far right of its place in layout the box `id` is painted.
pub(crate) fn shift_of(id: u32) -> f32 {
    if !sk_css::uses_text_transition() {
        return 0.0;
    }
    let now = crate::containers::layout_time();
    with(|s| {
        let glide = s.glides.get(&id).and_then(|glide| glide.x.as_ref());
        let displaced = s.displaced.get(&id).copied().unwrap_or(0.0);
        glide.map_or(0.0, |x| x.value(now)) + displaced
    })
}

pub(crate) fn window_closed(win: WinKey) {
    with(|s| {
        s.frames.remove(&win);
        s.seen.retain(|_, seen| seen.win != win);
        s.rolls.retain(|_, roll| roll.win != win);
        s.glides.retain(|_, glide| glide.win != win);
    });
}

pub(crate) fn gc(live: &dyn Fn(u32) -> bool) {
    with(|s| {
        s.seen.retain(|&id, _| live(id));
        s.pending.retain(|&id, _| live(id));
        s.rolls.retain(|&id, _| live(id));
        s.glides.retain(|&id, _| live(id));
        s.texts.retain(|&id, _| live(id));
    });
}

/// `inner`, a text element laid out by `layout`, with its digits rolling when they change.
pub(crate) fn wrap(
    t: &Tree,
    holder: u32,
    text: SharedString,
    layout: TextLayout,
    inner: AnyElement,
) -> AnyElement {
    let (element, key) = element_of(t, holder);
    let Some(along) = transition(t, element) else {
        return inner;
    };
    Roller {
        element,
        key,
        text,
        along,
        comma: decimal_comma(t, element),
        layout,
        in_line: false,
        inner,
    }
    .into_any_element()
}

pub(crate) fn applies(t: &Tree, holder: u32) -> bool {
    sk_css::uses_text_transition()
        && t.node(holder).is_some_and(|node| {
            let of_text = node.kind == Kind::Text;
            transition(t, if of_text { node.parent } else { holder }).is_some()
        })
}

/// Whether the language of the element writes `1,5`; `None` when it names none.
fn decimal_comma(t: &Tree, element: u32) -> Option<bool> {
    let mut id = element;
    loop {
        let node = t.node(id)?;
        if let Some(lang) = t.prop(id, "lang").filter(|lang| !lang.is_empty()) {
            let language = lang.split(['-', '_']).next().unwrap_or_default();
            const POINT: &[&str] = &[
                "am", "bn", "cy", "en", "fil", "ga", "gu", "he", "hi", "ja", "km", "kn", "ko",
                "lo", "ml", "mn", "mr", "ms", "my", "ne", "pa", "si", "sw", "ta", "te", "th", "ur",
                "yo", "zh", "zu",
            ];
            return Some(!POINT.iter().any(|p| p.eq_ignore_ascii_case(language)));
        }
        if node.parent == 0 || node.parent == id {
            return None;
        }
        id = node.parent;
    }
}

/// `inner` with the glide of the box `id`, if it has one. `text` is a text node, whose place is
/// noted here because no probe does.
pub(crate) fn glide(t: &Tree, id: u32, text: bool, inner: AnyElement) -> AnyElement {
    if !sk_css::uses_text_transition() {
        return inner;
    }
    let Some(parent) = t.node(id).map(|n| n.parent) else {
        return inner;
    };
    let moves = with(|s| s.glides.contains_key(&id));
    let noted = text
        && t.node(parent).is_some_and(|parent| {
            let at = parent.children.iter().position(|&child| child == id);
            let at = at.unwrap_or_default();
            let end = parent.children.len().min(at + NEIGHBOURS + 1);
            parent.children[at.saturating_sub(NEIGHBOURS)..end]
                .iter()
                .any(|&child| child != id && transition(t, child).is_some())
        });
    if !moves && !noted {
        return inner;
    }
    Glider {
        id,
        parent,
        noted,
        inner,
    }
    .into_any_element()
}

impl Slot {
    fn plain(shown: Option<char>, x: f32) -> Self {
        Self {
            strip: vec![(0, shown)],
            row: Tween::number(0.0, ROW_STEP),
            x: Tween::length(x),
        }
    }

    fn done(&self, now: Instant) -> bool {
        self.row.finished(now) && self.x.finished(now)
    }

    /// Rolls to `next`, over the digits on screen and no others, so a value that changes faster
    /// than the transition runs is never far behind.
    fn push(&mut self, next: Option<char>, up: bool, turn: &Turn) {
        let at = self.row.value(turn.now);
        let nearest = at.round();
        let at = if (at - nearest).abs() < 1e-3 {
            nearest
        } else {
            at
        };
        let step = if up { 1 } else { -1 };
        let ahead = if up { at.ceil() } else { at.floor() } as i32;
        let shown = |row: i32| self.strip.iter().find(|(at, _)| *at == row).map(|r| r.1);
        let moving = at != nearest || self.row.target() as i32 != ahead;
        let target = if moving && shown(ahead) == Some(next) {
            ahead
        } else {
            ahead + step
        };
        let (low, high) = (at.floor() as i32, at.ceil() as i32);
        self.strip
            .retain(|(row, _)| (low..=high).contains(row) && *row != target);
        self.strip.push((target, next));
        // Counted from the target, or a counter that runs for days leaves the exact range.
        self.strip.iter_mut().for_each(|(row, _)| *row -= target);
        self.row.shift(-target as f32);
        self.row.retarget(0.0, &turn.along, turn.now, turn.scale);
    }

    fn shown(&self) -> Option<char> {
        self.strip.last().and_then(|row| row.1)
    }
}

impl Roll {
    fn done(&self, now: Instant) -> bool {
        self.edges
            .iter()
            .chain([&self.lead])
            .all(|edge| edge.finished(now))
            && self.slots.iter().chain(&self.leaving).all(|s| s.done(now))
    }

    fn resting(win: WinKey, text: &str, line: &VnTextLine, start: f32) -> Self {
        let slots = text
            .chars()
            .zip(&line.chars)
            .map(|(c, place)| Slot::plain(Some(c), start + middle(place)))
            .collect();
        Self {
            win,
            painted: 0,
            slots,
            leaving: Vec::new(),
            edges: [start, start + f32::from(line.width)].map(Tween::length),
            lead: Tween::length(0.0),
            limit: 0.0,
        }
    }

    /// Turns to a new text that starts at `start`.
    fn change(&mut self, text: &str, line: &VnTextLine, start: f32, found: &Match, turn: &Turn) {
        let now = turn.now;
        let places: Vec<f32> = line.chars.iter().map(|c| start + middle(c)).collect();
        let mut old: Vec<Option<Slot>> = self.slots.drain(..).map(Some).collect();
        let was: Vec<f32> = old.iter().flatten().map(|s| s.x.value(now)).collect();
        // The kept character nearest to one that comes or goes carries it.
        let kept: Vec<(usize, usize)> = found
            .shown
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((c.from?, i)))
            .collect();
        let carried = |by_old: bool, at: usize| {
            let side = |pair: &&(usize, usize)| if by_old { pair.0 } else { pair.1 };
            let after = kept.iter().filter(|p| side(p) > at).min_by_key(side);
            let before = kept.iter().filter(|p| side(p) < at).max_by_key(side);
            after.or(before).copied()
        };
        let mut slots = Vec::with_capacity(places.len());
        for (i, (c, place)) in text.chars().zip(&found.shown).enumerate() {
            let kept = place.from.and_then(|from| old.get_mut(from)?.take());
            let mut slot = kept.unwrap_or_else(|| {
                let from = carried(false, i)
                    .map_or(places[i], |(from, to)| was[from] + places[i] - places[to]);
                let near = |s: &Slot| (s.x.value(now) - from).abs();
                let reach = f32::from(line.chars[i].right - line.chars[i].left) * 0.5;
                let back = (0..self.leaving.len())
                    .filter(|&k| near(&self.leaving[k]) <= reach)
                    .min_by(|&a, &b| near(&self.leaving[a]).total_cmp(&near(&self.leaving[b])));
                match back {
                    Some(k) => self.leaving.swap_remove(k),
                    None => Slot::plain(None, from),
                }
            });
            if slot.shown() != Some(c) {
                slot.push(Some(c), place.up, turn);
            }
            slot.x.retarget(places[i], &turn.along, now, turn.scale);
            slots.push(slot);
        }
        for gone in &found.gone {
            let Some(mut slot) = old.get_mut(gone.index).and_then(Option::take) else {
                continue;
            };
            slot.push(None, gone.up, turn);
            if let Some((from, to)) = carried(true, gone.index) {
                let gap = was[gone.index] - was[from];
                slot.x
                    .retarget(places[to] + gap, &turn.along, now, turn.scale);
            }
            self.leaving.push(slot);
        }
        self.slots = slots;
        let ends = [start, start + f32::from(line.width)];
        for (edge, end) in self.edges.iter_mut().zip(ends) {
            edge.retarget(end, &turn.along, now, turn.scale);
        }
    }

    /// Takes the places of this frame's layout, which something else may have moved.
    fn settle(&mut self, line: &VnTextLine, start: f32) {
        let ends = [start, start + f32::from(line.width)];
        for (edge, end) in self.edges.iter_mut().zip(ends) {
            edge.shift(end - edge.target());
        }
        let by = line
            .chars
            .first()
            .zip(self.slots.first())
            .map_or(0.0, |(place, slot)| start + middle(place) - slot.x.target());
        for slot in &mut self.leaving {
            slot.x.shift(by);
        }
        for (slot, place) in self.slots.iter_mut().zip(&line.chars) {
            slot.x.shift(start + middle(place) - slot.x.target());
        }
    }

    fn motion(&self, line: &VnTextLine, start: f32, now: Instant, window: &Window) -> VnTextMotion {
        let height = f32::from(line.font_height) * PITCH;
        let mut motion = VnTextMotion {
            edges: [0, 1].map(|i| px(self.edges[i].value(now) - self.edges[i].target())),
            ..Default::default()
        };
        let mut shaped: Vec<(char, SharedString)> = Vec::new();
        for (i, slot) in self.slots.iter().chain(&self.leaving).enumerate() {
            let (row, x) = (slot.row.value(now), slot.x.value(now));
            let target = slot.strip.len() - 1;
            for (k, &(at, shown)) in slot.strip.iter().enumerate() {
                let off = at as f32 - row;
                let opacity = (1.0 - off.abs()).clamp(0.0, 1.0);
                if let Some(place) = line.chars.get(i).filter(|_| k == target) {
                    motion.chars.push(VnMovedChar {
                        end: place.range.end,
                        shift: point(px(x - slot.x.target()), px(off * height)),
                        opacity,
                    });
                    continue;
                }
                let Some(c) = shown.filter(|_| opacity > 0.0) else {
                    continue;
                };
                let text = match shaped.iter().find(|(other, _)| *other == c) {
                    Some((_, text)) => text.clone(),
                    None => {
                        let text = SharedString::from(c.to_string());
                        shaped.push((c, text.clone()));
                        text
                    }
                };
                if let Some(line) = TextLayout::vn_shape(text, window) {
                    let half = f32::from(line.unwrapped_layout.width) * 0.5;
                    motion.extra.push(VnExtraText {
                        line,
                        origin: point(px(x - half - start), px(off * height)),
                        opacity,
                    });
                }
            }
        }
        motion
    }
}

fn middle(place: &gpui::VnCharBox) -> f32 {
    f32::from(place.left + place.right) * 0.5
}

impl Glide {
    fn done(&self, now: Instant) -> bool {
        self.was.is_none() && self.x.as_ref().is_none_or(|x| x.finished(now))
    }
}

struct Roller {
    element: u32,
    key: u32,
    text: SharedString,
    along: LayoutTransition,
    comma: Option<bool>,
    layout: TextLayout,
    /// A paragraph places it, in lines with other elements.
    in_line: bool,
    inner: AnyElement,
}

impl Roller {
    /// Finds out whether the text changed in a way that rolls.
    fn note_change(&self, window: &Window) {
        let win = windows::key(window);
        with(|s| {
            // A frame may be laid out more than once.
            if let Some(change) = s.changes.get_mut(&self.key).filter(|c| c.text == self.text) {
                change.layout = self.layout.clone();
                return;
            }
            let frame = s.frame(win);
            let expected = s
                .pending
                .remove(&self.key)
                .is_some_and(|at| at + 1 == frame);
            let Some(seen) = s.seen.get(&self.key) else {
                return;
            };
            if seen.text == self.text {
                return;
            }
            let change = (expected && seen.win == win && !crate::tree::env().reduce_motion)
                .then(|| {
                    Some(Change {
                        found: number::matched(&seen.text, &self.text, self.comma)?,
                        along: self.along,
                        before: seen.layout.vn_line(&seen.text)?,
                        from: seen.layout.vn_place(),
                        layout: self.layout.clone(),
                        text: self.text.clone(),
                    })
                })
                .flatten();
            match change {
                Some(change) => {
                    s.changes.insert(self.key, change);
                }
                None => {
                    s.rolls.remove(&self.key);
                    s.seen.remove(&self.key);
                }
            }
        });
    }
}

impl Element for Roller {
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
        self.note_change(window);
        let (key, text, layout) = (self.key, self.text.clone(), self.layout.clone());
        self.in_line = window.vn_move_line(Box::new(move |before, window| {
            let (line, place) = (layout.vn_line(&text)?, layout.vn_place()?);
            with(|s| s.move_line(key, &text, (&line, place), before, window))
        }));
        (self.inner.request_layout(window, cx), ())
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
        self.inner.prepaint(window, cx);
        let now = crate::containers::layout_time();
        let win = windows::key(window);
        let line = self.layout.vn_line(&self.text);
        let start = if self.in_line {
            Some(0.0)
        } else {
            let left = windows::here(window, |w| w.rect(self.element)).map(|rect| rect.0);
            let start = self.layout.vn_line_start(window).zip(left);
            start.map(|(line, left)| f32::from(line) - left)
        };
        let motion = with(|s| {
            let frame = s.frame(win);
            let (Some(line), Some(start)) = (line, start) else {
                s.changes.remove(&self.key);
                s.rolls.remove(&self.key);
                s.seen.remove(&self.key);
                return None;
            };
            if !self.in_line {
                s.turn(self.key, &self.text, (&line, None), start, window);
            }
            let motion = s.rolls.get_mut(&self.key).filter(|roll| {
                roll.win == win && roll.slots.len() == line.chars.len() && !roll.done(now)
            });
            let motion = motion.map(|roll| {
                roll.painted = frame;
                roll.settle(&line, start);
                Rc::new(roll.motion(&line, start, now, window))
            });
            s.seen.insert(
                self.key,
                Seen {
                    win,
                    text: self.text.clone(),
                    layout: self.layout.clone(),
                    start,
                },
            );
            motion
        });
        self.layout.vn_set_motion(motion);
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
        self.inner.paint(window, cx);
    }
}

struct Glider {
    id: u32,
    parent: u32,
    noted: bool,
    inner: AnyElement,
}

impl Glider {
    /// How far to paint from the box layout gave.
    fn offset(&self, bounds: Bounds<Pixels>, window: &Window) -> Point<Pixels> {
        let now = crate::containers::layout_time();
        let Some(outer) = windows::here(window, |w| w.rect(self.parent)) else {
            return Point::default();
        };
        let place = (
            f32::from(bounds.origin.x) - outer.0,
            f32::from(bounds.origin.y) - outer.1,
        );
        let x = with(|s| {
            let x = s.glide(self.id, place, now, window.scale_factor());
            if self.noted {
                s.texts.insert(self.id, (place.0 + x, place.1));
            }
            x
        });
        point(px(x), px(0.0))
    }
}

impl State {
    fn frame(&self, win: WinKey) -> u64 {
        self.frames.get(&win).copied().unwrap_or(0)
    }

    /// Has the roll of `key` take the change found in this frame, if there is one, for a text now on
    /// `line`, which starts at `start`.
    fn turn(
        &mut self,
        key: u32,
        text: &str,
        (line, place): (&VnTextLine, Option<VnTextPlace>),
        start: f32,
        window: &Window,
    ) {
        let now = crate::containers::layout_time();
        let Some(change) = self.changes.get(&key) else {
            return;
        };
        let Some(seen) = self.seen.get(&key).filter(|seen| seen.text != text) else {
            return;
        };
        if change.from.map(|from| from.line) != place.map(|place| place.line) {
            self.rolls.remove(&key);
            return;
        }
        let win = windows::key(window);
        let roll = self
            .rolls
            .entry(key)
            .or_insert_with(|| Roll::resting(win, &seen.text, &change.before, seen.start));
        roll.win = win;
        roll.leaving.retain(|slot| !slot.done(now));
        let turn = Turn {
            now,
            along: change.along,
            scale: window.scale_factor(),
        };
        roll.change(text, line, start, &change.found, &turn);
    }

    /// How the text `key`, on a line with other elements, moves that line in this frame. `before` is
    /// how far the end of the text before it that rolls is from its place.
    ///
    /// What is after a text is as far from its place as the end of the text. So only the first one
    /// keeps where the line starts, which moves in a centred or right-aligned line.
    fn move_line(
        &mut self,
        key: u32,
        text: &str,
        (line, place): (&VnTextLine, VnTextPlace),
        before: Option<Pixels>,
        window: &Window,
    ) -> Option<VnLineMove> {
        let (now, scale) = (crate::containers::layout_time(), window.scale_factor());
        self.turn(key, text, (line, Some(place)), 0.0, window);
        let was = self.seen.get(&key).and_then(|seen| seen.layout.vn_place());
        let was = was.filter(|was| was.line == place.line);
        let frame = self.frame(windows::key(window));
        if was.is_none() {
            self.rolls.remove(&key);
        }
        let roll = self.rolls.get_mut(&key)?;
        if roll.slots.len() != line.chars.len() || roll.done(now) {
            return None;
        }
        roll.painted = frame;
        roll.settle(line, 0.0);
        let on_line = self.changes.values().filter(|change| {
            let to = change.layout.vn_place();
            to.is_some_and(|to| {
                to.shares_line(&place) && change.from.is_some_and(|from| from.line == to.line)
            })
        });
        let changes = on_line.filter_map(|change| {
            let width = change.layout.vn_line(&change.text)?.width;
            let grown = f32::from(width - change.before.width).abs();
            Some((change.along, grown))
        });
        let change = changes.reduce(|all, next| (all.0, all.1 + next.1));
        if let Some(((along, grown), was)) = change.zip(was) {
            let [left, right] = place.ends.map(f32::from);
            let room = f32::from(place.space).max(f32::from(was.ends[1]));
            roll.limit = (room - right).max(0.0);
            let moved = f32::from(was.left - place.left);
            let by = moved + f32::from(was.shift);
            // More than the texts grew by is not their doing: the line broke elsewhere.
            if before.is_some() || moved.abs() > grown + 1.0 {
                roll.lead = Tween::length(0.0);
            } else if moved.abs() > 0.01 || (by != 0.0 && roll.lead.finished(now)) {
                let by = by.max(f32::from(was.ends[0]).min(0.0) - left);
                roll.lead.shift(by - roll.lead.value(now));
                roll.lead.retarget(0.0, &along, now, scale);
            }
        }
        let start = before.unwrap_or(px(roll.lead.value(now)));
        let [_, end] = &roll.edges;
        Some(VnLineMove {
            start,
            end: start + px(end.value(now) - end.target()),
            limit: px(roll.limit),
        })
    }

    fn glide(&mut self, id: u32, place: (f32, f32), now: Instant, scale: f32) -> f32 {
        let Some(glide) = self.glides.get_mut(&id) else {
            return 0.0;
        };
        glide.painted = self.frames.get(&glide.win).copied().unwrap_or(0);
        if let Some(was) = glide.was.take() {
            let by = was.0 - place.0;
            // More than the text grew by is not its doing.
            let along = self.changes.get(&glide.lead).and_then(|change| {
                let line = change.layout.vn_line(&change.text)?;
                let grown = f32::from(line.width - change.before.width).abs();
                let near = (was.1 - place.1).abs() < 1.0 && by.abs() <= grown + 1.0;
                near.then_some(change.along)
            });
            let current = glide.x.as_ref().map_or(0.0, |x| x.value(now));
            match along {
                Some(along) if by.abs() > 0.01 || current != 0.0 => {
                    let mut x = glide.x.take().unwrap_or(Tween::length(by));
                    x.shift(by - x.value(now));
                    x.retarget(0.0, &along, now, scale);
                    glide.x = Some(x);
                }
                _ => glide.x = None,
            }
        }
        match &glide.x {
            Some(x) => x.value(now),
            _ => 0.0,
        }
    }
}

impl Element for Glider {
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
        (self.inner.request_layout(window, cx), ())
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
        let offset = self.offset(bounds, window);
        window.with_element_offset(offset, |window| {
            self.inner.prepaint(window, cx);
        });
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
        self.inner.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ALONG: LayoutTransition = LayoutTransition {
        duration: Duration::from_millis(100),
        easing: sk_css::Easing::Linear,
        delay: sk_css::Delay::ZERO,
    };

    /// `text` with every character 10 px wide.
    fn line(text: &str) -> VnTextLine {
        let chars = text.char_indices().enumerate().map(|(i, (at, c))| {
            let left = px(i as f32 * 10.0);
            gpui::VnCharBox {
                range: at..at + c.len_utf8(),
                left,
                right: left + px(10.0),
            }
        });
        VnTextLine {
            chars: chars.collect(),
            width: px(text.chars().count() as f32 * 10.0),
            font_height: px(20.0),
        }
    }

    fn turn(roll: &mut Roll, old: &str, new: &str, start: f32, now: Instant) {
        let found = number::matched(old, new, None).unwrap();
        let turn = Turn {
            now,
            along: ALONG,
            scale: 1.0,
        };
        roll.change(new, &line(new), start, &found, &turn);
    }

    /// What shows in each slot, with how far it is from its place in rows.
    fn rows(slot: &Slot, now: Instant) -> Vec<(Option<char>, f32)> {
        let row = slot.row.value(now);
        let mut rows: Vec<_> = slot
            .strip
            .iter()
            .map(|&(at, c)| (c, at as f32 - row))
            .collect();
        rows.retain(|(_, off)| off.abs() < 1.0);
        rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        rows
    }

    fn close(got: &[(Option<char>, f32)], want: &[(Option<char>, f32)]) {
        let same = got.len() == want.len()
            && got
                .iter()
                .zip(want)
                .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 0.02);
        assert!(same, "{got:?} instead of {want:?}");
    }

    #[test]
    fn a_growing_number_brings_the_next_digit_from_below() {
        let start = Instant::now();
        let half = start + Duration::from_millis(50);
        for (new, rolled) in [
            ("5", [(Some('4'), -0.5), (Some('5'), 0.5)]),
            ("3", [(Some('3'), -0.5), (Some('4'), 0.5)]),
        ] {
            let mut roll = Roll::resting(1, "4", &line("4"), 0.0);
            turn(&mut roll, "4", new, 0.0, start);
            close(&rows(&roll.slots[0], half), &rolled);
            assert!(!roll.done(half) && roll.done(start + ALONG.duration));
        }
    }

    #[test]
    fn a_change_during_a_roll_keeps_what_is_on_screen() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut roll = Roll::resting(1, "4", &line("4"), 0.0);
        turn(&mut roll, "4", "5", 0.0, start);
        let before = rows(&roll.slots[0], at(40));
        turn(&mut roll, "5", "6", 0.0, at(40));
        close(&rows(&roll.slots[0], at(40)), &before);
        assert_eq!(rows(&roll.slots[0], at(140)), [(Some('6'), 0.0)]);

        let before = rows(&roll.slots[0], at(140));
        turn(&mut roll, "6", "7", 0.0, at(140));
        turn(&mut roll, "7", "6", 0.0, at(140));
        close(&rows(&roll.slots[0], at(140)), &before);

        turn(&mut roll, "6", "7", 0.0, at(300));
        let before = rows(&roll.slots[0], at(350));
        turn(&mut roll, "7", "6", 0.0, at(350));
        close(&rows(&roll.slots[0], at(350)), &before);
        close(
            &rows(&roll.slots[0], at(400)),
            &[(Some('6'), -0.25), (Some('7'), 0.75)],
        );
    }

    #[test]
    fn a_counter_faster_than_its_transition_stays_near_and_small() {
        let start = Instant::now();
        let mut now = start;
        let mut roll = Roll::resting(1, "0", &line("0"), 0.0);
        for value in 1..600u32 {
            let (old, new) = ((value - 1).to_string(), value.to_string());
            now += Duration::from_millis(16);
            roll.leaving.retain(|slot| !slot.done(now));
            turn(&mut roll, &old, &new, 0.0, now);
            for slot in &roll.slots {
                assert!(slot.strip.len() <= 3);
                assert!(slot.row.value(now).abs() <= 2.0, "{value}");
            }
            assert!(roll.leaving.len() <= 1);
        }
        let last: Vec<_> = roll.slots.iter().map(Slot::shown).collect();
        assert_eq!(last, [Some('5'), Some('9'), Some('9')]);
    }

    #[test]
    fn digits_come_and_go_beside_the_ones_that_stay() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut roll = Roll::resting(1, "99", &line("99"), 0.0);
        turn(&mut roll, "99", "100", 0.0, start);
        let x =
            |slots: &[Slot], ms| -> Vec<f32> { slots.iter().map(|s| s.x.value(at(ms))).collect() };
        assert_eq!(x(&roll.slots, 0), [-5.0, 5.0, 15.0]);
        assert_eq!(x(&roll.slots, 100), [5.0, 15.0, 25.0]);
        assert_eq!(
            roll.edges.each_ref().map(|edge| edge.value(start)),
            [0.0, 20.0]
        );
        assert_eq!(
            roll.edges.each_ref().map(|edge| edge.value(at(100))),
            [0.0, 30.0]
        );

        turn(&mut roll, "100", "99", 0.0, at(200));
        assert_eq!(x(&roll.slots, 200), [15.0, 25.0]);
        assert_eq!(x(&roll.leaving, 300), [-5.0]);
        // It comes back before it has left.
        turn(&mut roll, "99", "100", 0.0, at(250));
        assert!(roll.leaving.is_empty());
        close(
            &rows(&roll.slots[0], at(250)),
            &[(None, -0.5), (Some('1'), 0.5)],
        );
    }

    #[test]
    fn a_line_moved_by_something_else_takes_its_glyphs_along() {
        let start = Instant::now();
        let mut roll = Roll::resting(1, "4", &line("4"), 0.0);
        turn(&mut roll, "4", "5", 0.0, start);
        roll.settle(&line("5"), 30.0);
        assert_eq!(roll.slots[0].x.value(start), 35.0);
        assert_eq!(roll.edges[0].value(start), 30.0);
    }

    #[test]
    fn a_change_no_frame_shows_is_forgotten() {
        use crate::tree::with_tree;
        let _ = sk_css::parse_inline_style("text-transition: numeric 1s", &mut Vec::new());
        let id = with_tree(|t| {
            let root = t.create_root();
            let span = t.intern("span");
            let id = t.create_element(span);
            t.insert(id, root, 0);
            t.set_element_text(id, "1".into());
            id
        });
        let show = || {
            let seen = Seen {
                win: 7,
                text: "1".into(),
                layout: TextLayout::default(),
                start: 0.0,
            };
            with(|s| s.seen.insert(id, seen));
        };
        show();
        let set = |text: &str| with_tree(|t| t.set_element_text(id, text.into()));
        let state = || with(|s| (s.pending.contains_key(&id), s.seen.contains_key(&id)));
        set("2");
        set("3");
        assert_eq!(state(), (true, true));
        with_tree(|t| begin_frame(t, 7));
        set("4");
        assert_eq!(state(), (false, false));
        with(|s| *s = State::default());
    }
}
