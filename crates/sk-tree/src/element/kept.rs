//! What an element's picture is made of between paints: its parts, its worlds, and what each part
//! read when it was recorded.

use std::sync::Arc;
use std::time::Instant;

use gpui::support::collections::FxHashMap;
use gpui::{point, Point, SharedString, VnDrawing, VnPartPaint};

use super::boxes::ShapedText;
use super::looks::Looks;
use super::Token;
use crate::tree::Tree;

/// Names a part of a picture, or a node described to assistive technology: a number, a name, or a
/// name and a number.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PartKey(Key);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Number(u64),
    Name(SharedString),
    Both(&'static str, u64),
}

impl PartKey {
    pub fn name(&self) -> Option<&str> {
        match &self.0 {
            Key::Name(name) => Some(name),
            Key::Both(name, _) => Some(name),
            Key::Number(_) => None,
        }
    }

    pub fn number(&self) -> Option<u64> {
        match self.0 {
            Key::Number(number) | Key::Both(_, number) => Some(number),
            Key::Name(_) => None,
        }
    }
}

impl std::fmt::Display for PartKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Key::Number(number) => write!(f, "{number}"),
            Key::Name(name) => write!(f, "{name}"),
            Key::Both(name, number) => write!(f, "{name} {number}"),
        }
    }
}

impl From<u64> for PartKey {
    fn from(number: u64) -> Self {
        Self(Key::Number(number))
    }
}

impl From<u32> for PartKey {
    fn from(number: u32) -> Self {
        Self(Key::Number(number.into()))
    }
}

impl From<usize> for PartKey {
    fn from(number: usize) -> Self {
        Self(Key::Number(number as u64))
    }
}

impl From<&'static str> for PartKey {
    fn from(name: &'static str) -> Self {
        Self(Key::Name(name.into()))
    }
}

impl From<String> for PartKey {
    fn from(name: String) -> Self {
        Self(Key::Name(name.into()))
    }
}

impl From<(&'static str, u64)> for PartKey {
    fn from((name, number): (&'static str, u64)) -> Self {
        Self(Key::Both(name, number))
    }
}

/// How a world is shown: a point of it lands at `point * scale + offset`, in CSS pixels of the
/// element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub scale: Point<f32>,
    pub offset: Point<f32>,
}

impl Default for View {
    fn default() -> Self {
        Self::new(1., Point::default())
    }
}

impl View {
    pub fn new(scale: f32, offset: Point<f32>) -> Self {
        Self {
            scale: point(scale, scale),
            offset,
        }
    }

    pub fn to_element(&self, at: Point<f32>) -> Point<f32> {
        point(
            at.x * self.scale.x + self.offset.x,
            at.y * self.scale.y + self.offset.y,
        )
    }

    pub fn to_world(&self, at: Point<f32>) -> Point<f32> {
        point(
            (at.x - self.offset.x) / self.scale.x,
            (at.y - self.offset.y) / self.scale.y,
        )
    }

    /// The view zoomed by `factor`, with what lies at `at` staying there.
    pub fn zoomed(&self, factor: f32, at: Point<f32>) -> Self {
        let under = self.to_world(at);
        let scale = self.scale.map(|v| v * factor);
        Self {
            scale,
            offset: point(at.x - under.x * scale.x, at.y - under.y * scale.y),
        }
    }

    fn is_usable(&self) -> bool {
        [self.scale.x, self.scale.y].iter().all(|v| *v > 0.)
            && [self.scale.x, self.scale.y, self.offset.x, self.offset.y]
                .iter()
                .all(|v| v.is_finite())
    }
}

/// What was read while something was recorded.
#[derive(Default)]
pub(super) struct Reads {
    pub looks: Vec<u32>,
    /// Places in [`Kept::sources`].
    pub sources: Vec<u16>,
    pub size: bool,
    pub zoom: bool,
    /// The font and colour the element inherits.
    pub inherited: bool,
    /// It shaped text.
    pub text: bool,
    /// Something it shows is still loading.
    pub loading: bool,
}

impl Reads {
    pub fn source(&mut self, index: u16) {
        if !self.sources.contains(&index) {
            self.sources.push(index);
        }
    }
}

pub(super) struct Part {
    pub index: u32,
    pub world: u32,
    pub revision: u64,
    pub stale: bool,
    pub reads: Reads,
    pub texts: Vec<ShapedText>,
    /// The anchors it recorded, in [`Kept::anchors`].
    pub anchors: Vec<SharedString>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Source {
    Token(SharedString),
    Attribute(SharedString),
}

#[derive(Clone, PartialEq)]
pub(super) enum Value {
    Token(Option<Token>),
    Attribute(Option<String>),
}

#[derive(Clone, Copy, Default)]
pub(super) struct Place {
    pub size: (f32, f32),
    pub scale_factor: f32,
    pub visible: bool,
}

pub(super) struct Kept {
    pub id: u32,
    pub tag: SharedString,
    pub drawing: Arc<VnDrawing>,
    pub looks: Looks,
    /// The fonts its text was shaped with (`crate::fonts::generation`).
    fonts: u64,
    /// The brightest light its colours were recorded with.
    pub light: Option<f32>,
    pub place: Place,
    pub parts: FxHashMap<PartKey, Part>,
    /// What was painted outside any part, in runs between them.
    pub loose: Vec<Part>,
    pub worlds: FxHashMap<SharedString, (u32, View)>,
    pub sources: Vec<(Source, Value)>,
    /// What `paint` itself read, outside any part.
    pub reads: Reads,
    pub dirty: bool,
    pub anchors: super::anchors::Anchors,
    /// `None` while no assistive technology is attached.
    pub access: Option<Box<super::access::Access>>,
}

impl Kept {
    pub fn new(id: u32, tag: SharedString) -> Self {
        Self {
            id,
            tag,
            drawing: Arc::default(),
            looks: Looks::default(),
            fonts: crate::fonts::generation(),
            light: None,
            place: Place::default(),
            parts: FxHashMap::default(),
            loose: Vec::new(),
            worlds: FxHashMap::default(),
            sources: Vec::new(),
            reads: Reads::default(),
            dirty: true,
            anchors: Default::default(),
            access: None,
        }
    }

    pub fn set_light(&mut self, light: Option<f32>) {
        if std::mem::replace(&mut self.light, light) != light {
            self.mark_read(|_| true);
        }
    }

    /// Says once what `what` does wrong.
    pub fn advise(&self, what: &str, message: &str) {
        let key = format!("element:{}:{what}", self.tag);
        let message = format!("<{}>: {message}", self.tag);
        crate::render::warn_compat(&key, &message);
    }

    pub fn world(&mut self, name: &str) -> Option<u32> {
        if let Some((index, _)) = self.worlds.get(name) {
            return Some(*index);
        }
        let Some(index) = self.drawing.lock().add_world() else {
            self.advise(
                "worlds",
                "too many worlds: a picture has room for 63, and keeps each one it ever named",
            );
            return None;
        };
        self.worlds
            .insert(name.to_owned().into(), (index, View::default()));
        Some(index)
    }

    pub fn view(&self, world: u32) -> View {
        let mut worlds = self.worlds.values();
        worlds
            .find(|(index, _)| *index == world)
            .map_or_else(View::default, |(_, view)| *view)
    }

    pub fn set_view(&mut self, name: &str, view: View) {
        if !view.is_usable() {
            self.advise(
                "view",
                "a view needs finite numbers and scales above zero; it was left as it is",
            );
            return;
        }
        let Some(world) = self.world(name) else {
            return;
        };
        let Some((_, shown)) = self.worlds.get_mut(name) else {
            return;
        };
        if *shown == view {
            return;
        }
        let zoomed = shown.scale != view.scale;
        *shown = view;
        self.drawing.lock().set_view(world, view.scale, view.offset);
        self.anchors.moved();
        if let Some(access) = &mut self.access {
            access.view_moved(world);
        }
        if zoomed {
            self.mark(|part| part.world == world && part.reads.zoom, |r| r.zoom);
        }
    }

    /// Has what matches recorded again: parts, and the picture itself when what it read matches.
    fn mark(&mut self, parts: impl Fn(&Part) -> bool, own: impl Fn(&Reads) -> bool) {
        for part in self.parts.values_mut() {
            if !part.stale && parts(part) {
                part.stale = true;
                self.dirty = true;
            }
        }
        self.dirty |= own(&self.reads);
    }

    pub fn mark_read(&mut self, read: impl Fn(&Reads) -> bool) {
        self.mark(|part| read(&part.reads), &read);
    }

    pub fn source(&mut self, tree: &Tree, source: Source) -> (u16, Value) {
        if let Some(at) = self.sources.iter().position(|(s, _)| *s == source) {
            return (at as u16, self.sources[at].1.clone());
        }
        let value = self.read(tree, &source);
        self.sources.push((source, value.clone()));
        (self.sources.len() as u16 - 1, value)
    }

    fn read(&self, tree: &Tree, source: &Source) -> Value {
        match source {
            Source::Attribute(name) => {
                Value::Attribute(tree.prop(self.id, name).map(str::to_owned))
            }
            Source::Token(name) => {
                let computed = tree.node(self.id).and_then(|n| n.computed.as_ref());
                Value::Token(computed.and_then(|cs| {
                    let env = crate::element::env_of(tree, self.id);
                    Token::read(&cs.vars, name, cs.font_size, &env)
                }))
            }
        }
    }

    /// Reads the page again. Returns the tokens that changed.
    pub fn follow(&mut self, tree: &Tree, now: Instant) -> Vec<SharedString> {
        if !super::is_styled(tree, self.id) {
            return Vec::new();
        }
        let fonts = crate::fonts::generation();
        if std::mem::replace(&mut self.fonts, fonts) != fonts {
            self.mark_read(|r| r.text);
        }
        let mut looks = Vec::new();
        let env = crate::element::env_of(tree, self.id);
        let inherited = self
            .looks
            .refresh(tree, self.id, env, now, |number| looks.push(number));
        if !looks.is_empty() {
            looks.sort_unstable();
            self.mark_read(|r| r.looks.iter().any(|n| looks.binary_search(n).is_ok()));
        }
        if inherited {
            self.mark_read(|r| r.inherited);
        }
        let mut tokens = Vec::new();
        let mut moved = Vec::new();
        for at in 0..self.sources.len() {
            let value = self.read(tree, &self.sources[at].0);
            if value == self.sources[at].1 {
                continue;
            }
            self.sources[at].1 = value;
            moved.push(at as u16);
            if let Source::Token(name) = &self.sources[at].0 {
                tokens.push(name.clone());
            }
        }
        if !moved.is_empty() {
            self.mark_read(|r| r.sources.iter().any(|at| moved.contains(at)));
        }
        tokens
    }

    /// Keeps what `paint` holds as the picture of `part`.
    pub fn store(&mut self, part: &mut Part, paint: &mut VnPartPaint, reads: Reads) {
        for look in &reads.looks {
            self.looks.hold(*look);
        }
        for look in &part.reads.looks {
            self.looks.release(*look);
        }
        part.reads = reads;
        part.stale = false;
        for what in paint.unsupported() {
            self.advise(what, &format!("a picture does not show {what}"));
        }
        if self.drawing.lock().store_part(part.index, paint).is_err() {
            *paint = VnPartPaint::default();
            let message = "the picture is too large: it has room for 2 million items and 128 MB. \
                           What did not fit is not shown";
            log::error!("<{}>: {message}", self.tag);
            self.advise("full", message);
        }
    }

    pub fn new_part(&self, world: u32) -> Part {
        Part {
            index: self.drawing.lock().add_part(world),
            world,
            revision: 0,
            stale: true,
            reads: Reads::default(),
            texts: Vec::new(),
            anchors: Vec::new(),
        }
    }

    pub fn drop_part(&mut self, mut part: Part) {
        self.anchors.drop_part(part.index, &mut part.anchors);
        for look in &part.reads.looks {
            self.looks.release(*look);
        }
        self.drawing.lock().remove_part(part.index);
    }

    /// Drops the whole picture.
    pub fn clear(&mut self) {
        self.drawing = Arc::default();
        self.looks = Looks::default();
        self.parts.clear();
        self.loose.clear();
        self.worlds.clear();
        self.anchors.clear();
        self.access = None;
        self.reads = Reads::default();
    }
}
