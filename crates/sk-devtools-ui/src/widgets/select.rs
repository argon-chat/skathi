use super::scroll::area_of;
use super::*;
use gpui::{
    DispatchPhase, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    LayoutId, MouseUpEvent, Point, TextAlign, TextLayout,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    rc::Rc,
};

/// How far the pointer moves with the button down before a press becomes a selection, so that a
/// click on a row stays a click.
const SLOP: f32 = 4.;

/// The hash of an element's id path, with a counter for texts that share one.
type Key = (u64, u32);
/// A fragment's place in paint order and a byte offset in its text.
type Place = (usize, usize);

#[derive(Clone, Copy, PartialEq)]
struct Caret {
    key: Key,
    at: usize,
}

struct Fragment {
    key: Key,
    area: SharedString,
    text: SharedString,
    layout: TextLayout,
    hitbox: Hitbox,
    /// Where aligned text starts inside its box.
    shift: Pixels,
}

impl Fragment {
    fn place(&self, at: usize) -> Point<Pixels> {
        let mut p = self
            .layout
            .position_for_index(at.min(self.layout.len()))
            .unwrap_or(self.hitbox.bounds.origin);
        p.x += self.shift;
        p
    }
    fn caret(&self, mut p: Point<Pixels>) -> usize {
        p.x -= self.shift;
        let shown = self.layout.text();
        let at = match self.layout.index_for_position(p) {
            Ok(at) => {
                let next = at + shown[at..].chars().next().map_or(0, char::len_utf8);
                match (
                    self.layout.position_for_index(at),
                    self.layout.position_for_index(next),
                ) {
                    (Some(a), Some(b)) if a.y == b.y && p.x > (a.x + b.x) / 2. => next,
                    _ => at,
                }
            }
            Err(at) => at,
        };
        self.whole(at, &shown)
    }
    /// The end of what an ellipsis leaves visible stands for the end of the text.
    fn whole(&self, at: usize, shown: &str) -> usize {
        if shown.len() == self.text.len() {
            return at;
        }
        let kept = shown
            .bytes()
            .zip(self.text.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        if at >= kept {
            self.text.len()
        } else {
            at
        }
    }
    fn slice(&self, range: Range<usize>) -> &str {
        let start = self.text.floor_char_boundary(range.start);
        let end = self.text.floor_char_boundary(range.end);
        &self.text[start..end.max(start)]
    }
}

/// The inspector's one text selection. It runs in paint order over the texts of one scroll area.
#[derive(Default)]
pub struct TextSelection {
    fragments: Vec<Fragment>,
    seen: HashMap<u64, u32>,
    resolved: Option<Option<(Place, Place)>>,
    anchor: Option<Caret>,
    head: Option<Caret>,
    area: SharedString,
    press: Option<Point<Pixels>>,
    dragging: bool,
}

impl TextSelection {
    fn begin_frame(&mut self) {
        self.fragments.clear();
        self.seen.clear();
        self.resolved = None;
    }
    fn index(&self, caret: Caret) -> Option<Place> {
        let i = self.fragments.iter().position(|f| f.key == caret.key)?;
        Some((i, caret.at))
    }
    fn range(&mut self) -> Option<(Place, Place)> {
        if self.resolved.is_none() {
            self.resolved = Some(self.anchor.zip(self.head).and_then(|(a, b)| {
                if a == b {
                    return None;
                }
                let (a, b) = (self.index(a)?, self.index(b)?);
                Some((a.min(b), a.max(b)))
            }));
        }
        self.resolved.flatten()
    }
    /// The selected bytes of the `i`th fragment.
    fn within(&mut self, i: usize) -> Option<Range<usize>> {
        let (start, end) = self.range()?;
        let f = &self.fragments[i];
        if !(start.0..=end.0).contains(&i) || f.area != self.area {
            return None;
        }
        let from = if i == start.0 { start.1 } else { 0 };
        let to = if i == end.0 { end.1 } else { f.text.len() };
        (from < to).then_some(from..to)
    }
    pub fn text(&mut self) -> String {
        let Some((start, end)) = self.range() else {
            return String::new();
        };
        let mut out = String::new();
        let mut last: Option<usize> = None;
        for i in start.0..=end.0 {
            let Some(range) = self.within(i) else {
                continue;
            };
            let f = &self.fragments[i];
            if let Some(prev) = last {
                let prev = &self.fragments[prev];
                let (a, b) = (prev.place(prev.layout.len()), f.place(0));
                out.push_str(if (a.y - b.y).abs() > f.layout.line_height() / 2. {
                    "\n"
                } else if b.x - a.x < px(3.) {
                    ""
                } else if b.x - a.x < px(20.) {
                    " "
                } else {
                    "\t"
                });
            }
            out.push_str(f.slice(range));
            last = Some(i)
        }
        out
    }
    pub fn clear(&mut self) {
        self.anchor = None;
        self.head = None;
        self.press = None;
        self.dragging = false;
        self.resolved = None;
    }
    /// "Select all" goes for the area clicked last, also where the click met no text.
    pub fn click_in(&mut self, area: &SharedString) {
        if self.anchor.is_none() {
            self.area = area.clone();
        }
    }
    pub fn bounds_of(&self, text: &str) -> Option<Bounds<Pixels>> {
        let f = self.fragments.iter().find(|f| f.text.as_ref() == text)?;
        Some(f.hitbox.bounds)
    }
    #[cfg(test)]
    pub fn shown(&self) -> impl Iterator<Item = &str> {
        self.fragments.iter().map(|f| f.text.as_ref())
    }
    pub fn dragging(&self) -> Option<&SharedString> {
        self.dragging.then_some(&self.area)
    }
    fn hovered(&self, w: &Window) -> Option<&Fragment> {
        self.fragments.iter().rev().find(|f| f.hitbox.is_hovered(w))
    }
    fn nearest(&self, p: Point<Pixels>) -> Option<&Fragment> {
        let distance = |f: &Fragment| {
            let b = f.hitbox.bounds;
            let y = (b.top() - p.y).max(p.y - b.bottom()).max(px(0.));
            let x = (b.left() - p.x).max(p.x - b.right()).max(px(0.));
            (y, x)
        };
        self.fragments
            .iter()
            .filter(|f| f.area == self.area)
            .min_by(|a, b| {
                let (a, b) = (distance(a), distance(b));
                f32::from(a.0)
                    .total_cmp(&f32::from(b.0))
                    .then(f32::from(a.1).total_cmp(&f32::from(b.1)))
            })
    }
    /// Starts a selection at the text nearest to a press beside it, in the area of `path`.
    pub fn press_near(&mut self, area: &str, p: Point<Pixels>) {
        if self.press.is_some() {
            return;
        }
        self.area = area.to_owned().into();
        let Some(caret) = self.nearest(p).map(|f| Caret {
            key: f.key,
            at: f.caret(p),
        }) else {
            return;
        };
        self.anchor = Some(caret);
        self.head = Some(caret);
        self.press = Some(p);
        self.resolved = None;
    }
    fn press(&mut self, e: &MouseDownEvent, w: &Window) -> bool {
        self.dragging = false;
        self.press = None;
        let hit = self.hovered(w).map(|f| {
            let at = f.caret(e.position);
            let range = match e.click_count {
                0 | 1 => at..at,
                2 => sk_elements::word_range_at(&f.text, at),
                _ => 0..f.text.len(),
            };
            (f.key, f.area.clone(), range)
        });
        let had = self.range().is_some();
        let Some((key, area, range)) = hit else {
            self.clear();
            return had;
        };
        let caret = |at| Some(Caret { key, at });
        if !(e.modifiers.shift && self.anchor.is_some() && area == self.area) {
            self.anchor = caret(range.start);
        }
        self.head = caret(range.end);
        self.area = area;
        self.press = Some(e.position);
        self.resolved = None;
        had || self.range().is_some()
    }
    fn drag(&mut self, p: Point<Pixels>) -> bool {
        let Some(start) = self.press else {
            return false;
        };
        if !self.dragging {
            let (dx, dy) = (f32::from(p.x - start.x), f32::from(p.y - start.y));
            if dx.hypot(dy) < SLOP {
                return false;
            }
        }
        let head = self.nearest(p).map(|f| Caret {
            key: f.key,
            at: f.caret(p),
        });
        if head.is_none() || head == self.head {
            return false;
        }
        self.dragging = true;
        self.head = head;
        self.resolved = None;
        true
    }
    fn all(&mut self) -> bool {
        let ends = {
            let mut texts = self.fragments.iter().filter(|f| f.area == self.area);
            let first = texts.next();
            first.map(|f| (f, texts.next_back().unwrap_or(f)))
        };
        let Some((first, last)) = ends else {
            return false;
        };
        let (anchor, head) = (
            Caret {
                key: first.key,
                at: 0,
            },
            Caret {
                key: last.key,
                at: last.text.len(),
            },
        );
        self.anchor = Some(anchor);
        self.head = Some(head);
        self.resolved = None;
        true
    }
}

/// Text the mouse can select. Everything the inspector shows as data goes through this.
pub struct Selectable {
    id: ElementId,
    text: SharedString,
    styled: StyledText,
    state: Rc<RefCell<TextSelection>>,
    highlight: Hsla,
    cursor: bool,
}

impl Selectable {
    /// For text inside something clickable, which keeps its own cursor.
    pub fn on_button(mut self) -> Self {
        self.cursor = false;
        self
    }
}

impl Element for Selectable {
    type RequestLayoutState = ();
    type PrepaintState = usize;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.styled.request_layout(None, inspector, w, cx)
    }
    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> usize {
        self.styled.prepaint(None, inspector, bounds, layout, w, cx);
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        let path = hasher.finish();
        let hitbox = w.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut state = self.state.borrow_mut();
        let nth = state.seen.entry(path).or_default();
        let key = (path, *nth);
        *nth += 1;
        state.fragments.push(Fragment {
            key,
            area: id.map(|id| area_of(id)).unwrap_or_default(),
            text: self.text.clone(),
            layout: self.styled.layout().clone(),
            hitbox,
            shift: px(0.),
        });
        state.fragments.len() - 1
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut (),
        index: &mut usize,
        w: &mut Window,
        cx: &mut App,
    ) {
        let mut state = self.state.borrow_mut();
        if let [line] = &self.styled.layout().line_layouts()[..] {
            let spare = (bounds.size.width - line.width()).max(px(0.));
            state.fragments[*index].shift = match w.text_style().text_align {
                TextAlign::Right => spare,
                TextAlign::Center => spare / 2.,
                _ => px(0.),
            }
        }
        if self.cursor {
            w.set_cursor_style(CursorStyle::IBeam, &state.fragments[*index].hitbox);
        }
        if let Some(range) = state.within(*index) {
            let f = &state.fragments[*index];
            let (a, b) = (f.place(range.start), f.place(range.end));
            let line = f.layout.line_height();
            let mut fill = |from: Point<Pixels>, to: Point<Pixels>| {
                w.paint_quad(gpui::fill(Bounds::from_corners(from, to), self.highlight))
            };
            if a.y == b.y {
                fill(a, point(b.x, b.y + line));
            } else {
                fill(a, point(bounds.right(), a.y + line));
                fill(point(bounds.left(), a.y + line), point(bounds.right(), b.y));
                fill(point(bounds.left(), b.y), point(b.x, b.y + line));
            }
        }
        drop(state);
        self.styled
            .paint(None, inspector, bounds, layout, &mut (), w, cx)
    }
}

impl Inspector {
    #[track_caller]
    pub fn selectable(&self, text: impl Into<SharedString>) -> Selectable {
        let text = text.into();
        self.selectable_styled(text.clone(), StyledText::new(text))
    }
    /// `styled` shows exactly `text`, with its own runs.
    #[track_caller]
    pub fn selectable_styled(&self, text: SharedString, styled: StyledText) -> Selectable {
        Selectable {
            id: ElementId::CodeLocation(*std::panic::Location::caller()),
            text,
            styled,
            state: self.texts.clone(),
            highlight: self.theme.selected,
            cursor: true,
        }
    }

    /// Starts a frame: a drag past the edge of its area scrolls it, and the texts register anew.
    pub fn begin_texts(&self, w: &mut Window) {
        let mut texts = self.texts.borrow_mut();
        let mouse = w.mouse_position();
        let area = texts.dragging().cloned();
        if let Some(area) = area {
            texts.drag(mouse);
            if let Some(handle) = self.scrolls.find(&area) {
                let bounds = handle.bounds();
                let past =
                    (bounds.top() - mouse.y).max(px(0.)) - (mouse.y - bounds.bottom()).max(px(0.));
                let step = px((f32::from(past) * 0.3).clamp(-24., 24.));
                let mut at = handle.offset();
                let next = (at.y + step).clamp(-handle.max_offset().y, px(0.));
                if next != at.y {
                    at.y = next;
                    handle.set_offset(at);
                    w.request_animation_frame()
                }
            }
        }
        texts.begin_frame()
    }

    /// Goes first in the window, so that a press is seen before anything reacts to it.
    pub fn text_presses(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, w, _| {
                let presses = view.clone();
                w.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = presses.update(cx, |v, cx| {
                            if v.menu.is_none() && v.texts.borrow_mut().press(e, w) {
                                cx.notify()
                            }
                        });
                    }
                });
                w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _ = view.update(cx, |v, cx| {
                        let mut texts = v.texts.borrow_mut();
                        if e.pressed_button != Some(MouseButton::Left)
                            || sk_elements::scrollbar::grabbed()
                        {
                            texts.press = None;
                            texts.dragging = false;
                            return;
                        }
                        let started = texts.dragging().is_none();
                        if texts.drag(e.position) {
                            drop(texts);
                            if started {
                                v.focus.focus(w, cx)
                            }
                            cx.notify()
                        } else if texts.dragging().is_some() {
                            cx.notify()
                        }
                    });
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Goes last in the window: every element has seen the release by then, and stopping it here
    /// keeps a selection that ends on a row from clicking the row.
    pub fn text_releases(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, w, _| {
                w.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let _ = view.update(cx, |v, cx| {
                        let mut texts = v.texts.borrow_mut();
                        let selected = texts.press.take().is_some() && texts.range().is_some();
                        texts.dragging = false;
                        if selected {
                            cx.stop_propagation()
                        }
                    });
                });
            },
        )
        .absolute()
        .size_0()
    }

    pub fn text_menu(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return;
        }
        let items = {
            let mut texts = self.texts.borrow_mut();
            let Some((area, whole)) = texts.hovered(w).map(|f| (f.area.clone(), f.text.clone()))
            else {
                return;
            };
            let selected = texts.text();
            let copy = if selected.is_empty() {
                texts.clear();
                texts.area = area;
                whole.to_string()
            } else {
                selected
            };
            vec![
                ("Copy".to_owned(), Action::CopyText(copy)),
                ("Select all".to_owned(), Action::SelectAll),
            ]
        };
        self.mouse = (f32::from(e.position.x), f32::from(e.position.y));
        self.open_menu(items);
        cx.notify()
    }
    pub fn open_menu(&mut self, items: Vec<(String, Action)>) {
        self.menu_items = items;
        self.anchor = (self.mouse.0, self.mouse.1 + 4.);
        self.cursor = 0;
        self.menu = Some(Menu::Actions);
    }
    pub fn select_all(&self) -> bool {
        self.texts.borrow_mut().all()
    }
    pub fn selected_text(&self) -> String {
        self.texts.borrow_mut().text()
    }
}
