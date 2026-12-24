//! The styles of the boxes in a picture. A box is matched as a child of the element that paints it;
//! boxes no selector can tell apart share one [`Look`], and what a selector asked of the page is
//! kept with its answer, so a change there is noticed without matching anything again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui::support::collections::FxHashMap;
use gpui::{Refineable as _, SharedString};
use sk_css::{Interaction, MatchDom};

use crate::tree::{NodeRef, Tree};

const VIRTUAL: u64 = 1 << 32;
pub(super) const NONE: u32 = u32::MAX;
/// Looks nothing shows any more that are kept, for a state that comes and goes.
const SPARE: usize = 256;

/// A box styled by the page's stylesheet: a tag (`div` unless said otherwise), its classes, and the
/// states and attributes selectors see. A class name converts into one.
///
/// Rules match it as a child of the element, `<style scoped>` ones of the element's own component
/// included.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StyledBox {
    tag: SharedString,
    classes: SharedString,
    states: u8,
    attributes: Vec<(SharedString, SharedString)>,
}

impl StyledBox {
    /// `classes` are separated by spaces.
    pub fn new(classes: impl Into<SharedString>) -> Self {
        Self {
            tag: SharedString::new_static("div"),
            classes: classes.into(),
            states: 0,
            attributes: Vec::new(),
        }
    }

    pub fn tag(mut self, tag: impl Into<SharedString>) -> Self {
        self.tag = tag.into();
        self
    }

    pub fn attribute(
        mut self,
        name: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        self.attributes.push((name.into(), value.into()));
        self
    }

    fn state(mut self, state: Interaction, on: bool) -> Self {
        let bit = 1 << state as u8;
        self.states = if on {
            self.states | bit
        } else {
            self.states & !bit
        };
        self
    }

    /// `:hover`
    pub fn hover(self, on: bool) -> Self {
        self.state(Interaction::Hover, on)
    }

    /// `:active`
    pub fn active(self, on: bool) -> Self {
        self.state(Interaction::Active, on)
    }

    /// `:focus` and `:focus-within`
    pub fn focus(self, on: bool) -> Self {
        self.state(Interaction::Focus, on)
            .state(Interaction::FocusWithin, on)
    }

    /// `:focus-visible`
    pub fn focus_visible(self, on: bool) -> Self {
        self.state(Interaction::FocusVisible, on)
    }

    /// `:checked`
    pub fn checked(self, on: bool) -> Self {
        self.state(Interaction::Checked, on)
    }

    /// `:disabled`
    pub fn disabled(self, on: bool) -> Self {
        self.state(Interaction::Disabled, on)
    }

    fn is(&self, state: Interaction) -> bool {
        self.states & (1 << state as u8) != 0
    }

    pub(super) fn tag_name(&self) -> &SharedString {
        &self.tag
    }

    pub(super) fn described(&self) -> String {
        match self.classes.is_empty() {
            true => format!("<{}>", self.tag),
            false => format!("<{} class=\"{}\">", self.tag, self.classes),
        }
    }
}

impl From<&'static str> for StyledBox {
    fn from(classes: &'static str) -> Self {
        Self::new(classes)
    }
}

impl From<String> for StyledBox {
    fn from(classes: String) -> Self {
        Self::new(classes)
    }
}

impl From<SharedString> for StyledBox {
    fn from(classes: SharedString) -> Self {
        Self::new(classes)
    }
}

/// Everything a selector without `:has` sees of a box: itself, its ancestors and the siblings
/// before it, each by the number of its look, and the tags after it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Identity {
    pub parent: u32,
    pub previous: u32,
    /// Its place in [`Looks::tails`].
    pub after: u32,
    pub empty: bool,
    pub spec: StyledBox,
}

/// What a box hands to its children.
#[derive(Clone, PartialEq)]
pub(super) struct Inherited {
    pub vars: Rc<sk_css::Vars>,
    pub color: Option<gpui::Hsla>,
    pub font_size: f32,
    pub font: gpui::Font,
    line: sk_css::LineBasis,
    paint: Option<Rc<gpui::StyleRefinement>>,
    radii: sk_css::InheritedRadii,
    pub text: gpui::TextStyleRefinement,
    pub case: Option<sk_css::TextTransform>,
    pub ws: Option<sk_css::WhiteSpaceMode>,
    pub web_font: Option<Rc<[sk_css::FontCandidate]>>,
    containers: sk_css::container::Chain,
}

impl Inherited {
    /// What `host` hands to its children.
    pub fn of(tree: &Tree, host: u32, now: Instant) -> Option<Self> {
        let cs = tree.node(host)?.computed.as_ref()?;
        let (above, mut text) = crate::render::ancestor_text(tree, host, now);
        text.refine(&cs.base.text);
        Some(Inherited {
            vars: cs.vars.clone(),
            color: cs.color,
            font_size: cs.font_size,
            font: cs.computed_font.clone(),
            line: cs.line_basis,
            paint: Some(cs.base.clone()),
            radii: sk_css::InheritedRadii::of(&cs.base),
            text,
            case: cs.extras.text_transform.or(above.case),
            ws: cs.extras.white_space.or(above.ws),
            web_font: crate::fonts::waiting_families(tree, host),
            containers: tree.containers_around_children(host),
        })
    }
}

pub(super) struct Look {
    pub style: gpui::Style,
    pub text: gpui::TextStyleRefinement,
    pub stack: Option<Vec<sk_css::PaintLayer>>,
    pub hidden: bool,
    pub before: Option<Rc<sk_css::PseudoBox>>,
    pub after: Option<Rc<sk_css::PseudoBox>>,
    base: gpui::StyleRefinement,
    pub hands_down: Inherited,
    resolved: RefCell<Option<Resolved>>,
}

/// The whole style of a look's text, with what it was made for: the fonts and the root font size.
struct Resolved {
    fonts: u64,
    rem: gpui::Pixels,
    style: Rc<gpui::TextStyle>,
}

impl Look {
    /// The style of its text, where the text styles of the boxes around it are in force.
    pub fn text_style(&self, window: &gpui::Window) -> Rc<gpui::TextStyle> {
        let (fonts, rem) = (crate::fonts::generation(), window.rem_size());
        let mut resolved = self.resolved.borrow_mut();
        match &*resolved {
            Some(known) if known.fonts == fonts && known.rem == rem => known.style.clone(),
            _ => {
                let style = Rc::new(window.text_style());
                *resolved = Some(Resolved {
                    fonts,
                    rem,
                    style: style.clone(),
                });
                style
            }
        }
    }

    /// The look of a `::before` or `::after`.
    pub fn generated(
        style: gpui::Style,
        base: gpui::StyleRefinement,
        stack: Option<Vec<sk_css::PaintLayer>>,
        hands_down: Inherited,
    ) -> Self {
        Self {
            style,
            text: base.text.clone(),
            stack,
            hidden: false,
            before: None,
            after: None,
            base,
            hands_down,
            resolved: RefCell::default(),
        }
    }
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        self.base == other.base
            && self.stack == other.stack
            && self.before == other.before
            && self.after == other.after
            && self.hands_down == other.hands_down
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Question {
    Class(u32, SharedString),
    Scope(u32, SharedString),
    Attribute(u32, SharedString),
    Watched(u32, SharedString),
    Disabled(u32),
    State(u32, Interaction),
    Empty(u32),
    Parent(u32),
    Beside(u32, bool),
    Values(u32),
    /// The size of a query container on these axes.
    Container(u32, u8),
}

#[derive(Clone, PartialEq)]
enum Answer {
    Is(bool),
    Text(Option<String>),
    Node(Option<u32>),
    Values(u32, u32),
    Size(Option<(f32, f32)>),
}

impl Question {
    fn answer(&self, tree: &Tree) -> Answer {
        let node = |id| NodeRef { tree, id };
        let known = |id| tree.node(id).is_some();
        match self {
            Self::Class(id, name) => Answer::Is(known(*id) && node(*id).has_class(name)),
            Self::Scope(id, name) => Answer::Is(known(*id) && node(*id).has_scope(name)),
            Self::Attribute(id, name) => {
                let read = || node(*id).attr(name).map(str::to_owned);
                Answer::Text(known(*id).then(read).flatten())
            }
            Self::Watched(id, name) => {
                let read = || node(*id).watched_attr(name).map(str::to_owned);
                Answer::Text(known(*id).then(read).flatten())
            }
            Self::Disabled(id) => Answer::Is(known(*id) && node(*id).disabled(true)),
            Self::State(id, state) => {
                Answer::Is(known(*id) && crate::live_state::holds(tree, *id, *state))
            }
            Self::Empty(id) => Answer::Is(!known(*id) || node(*id).is_empty()),
            Self::Parent(id) => Answer::Node(tree.node(*id).map(|n| n.parent)),
            Self::Beside(id, after) => Answer::Node(
                known(*id)
                    .then(|| match after {
                        true => node(*id).next_sibling(),
                        false => node(*id).prev_sibling(),
                    })
                    .flatten()
                    .map(|n| n.id),
            ),
            Self::Values(id) => {
                let (index, count) = match known(*id) {
                    true => node(*id).sibling_values(),
                    false => (1, 1),
                };
                Answer::Values(index, count)
            }
            Self::Container(id, axes) => Answer::Size(crate::containers::size_on(*id, *axes)),
        }
    }
}

struct Entry {
    identity: Identity,
    look: Option<Rc<Look>>,
    /// The parts and looks that need it.
    held: u32,
}

#[derive(Clone, Copy, PartialEq)]
struct Sheet {
    engine: u64,
    env: sk_css::Env,
}

/// The looks of one element's boxes.
#[derive(Default)]
pub(super) struct Looks {
    known: FxHashMap<Identity, u32>,
    entries: Vec<Option<Entry>>,
    free: Vec<u32>,
    idle: usize,
    /// The tags after a box, as linked lists that share their ends.
    tails: Vec<(SharedString, u32)>,
    tail_numbers: FxHashMap<(SharedString, u32), u32>,
    asked: RefCell<FxHashMap<Question, Answer>>,
    host: Option<Inherited>,
    sheet: Option<Sheet>,
    /// What the program should hear about its boxes: a key and the message.
    pub advice: Vec<(&'static str, String)>,
}

struct Doc<'t> {
    tree: &'t Tree,
    host: u32,
    looks: &'t Looks,
    asked_has: Cell<bool>,
}

impl Doc<'_> {
    fn ask(&self, question: Question) {
        let mut asked = self.looks.asked.borrow_mut();
        if !asked.contains_key(&question) {
            let answer = question.answer(self.tree);
            asked.insert(question, answer);
        }
    }

    fn identity(&self, number: u32) -> &Identity {
        &self.looks.entry(number).identity
    }
}

#[derive(Clone, Copy)]
enum Item<'a> {
    Real(&'a Doc<'a>, NodeRef<'a>),
    Box(&'a Doc<'a>, u32),
    /// A box after the one being matched, of which only the tag is known: the list it starts and
    /// its parent.
    Later(&'a Doc<'a>, u32, u32),
}

impl<'a> Item<'a> {
    fn real(doc: &'a Doc<'a>, id: u32) -> Self {
        Item::Real(doc, NodeRef { tree: doc.tree, id })
    }

    fn inside(doc: &'a Doc<'a>, parent: u32) -> Self {
        match parent {
            NONE => Self::real(doc, doc.host),
            parent => Item::Box(doc, parent),
        }
    }

    fn later(doc: &'a Doc<'a>, tail: u32, parent: u32) -> Option<Self> {
        (tail != NONE).then_some(Item::Later(doc, tail, parent))
    }

    fn spec(&self) -> Option<&'a StyledBox> {
        match *self {
            Item::Box(doc, number) => Some(&doc.identity(number).spec),
            _ => None,
        }
    }
}

impl MatchDom for Item<'_> {
    const CASCADE_STATE: bool = true;

    fn generated_interaction(&self, state: Interaction) -> bool {
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::State(r.id, state));
                crate::live_state::holds(doc.tree, r.id, state)
            }
            _ => self.spec().is_some_and(|spec| spec.is(state)),
        }
    }
    fn disabled(&self, watched: bool) -> bool {
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::Disabled(r.id));
                r.disabled(watched)
            }
            _ => self.spec().is_some_and(|s| s.is(Interaction::Disabled)),
        }
    }
    fn watched_attr(&self, name: &str) -> Option<&str> {
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::Watched(r.id, name.to_owned().into()));
                r.watched_attr(name)
            }
            _ => self.attr(name),
        }
    }
    fn key(&self) -> u64 {
        match self {
            Item::Real(_, r) => r.key(),
            Item::Box(_, number) => VIRTUAL | u64::from(*number),
            Item::Later(_, tail, _) => VIRTUAL << 1 | u64::from(*tail),
        }
    }
    fn parent(&self) -> Option<Self> {
        match *self {
            Item::Real(doc, r) => {
                doc.ask(Question::Parent(r.id));
                r.parent().map(|r| Item::Real(doc, r))
            }
            Item::Box(doc, number) => Some(Self::inside(doc, doc.identity(number).parent)),
            Item::Later(doc, _, parent) => Some(Self::inside(doc, parent)),
        }
    }
    fn prev_sibling(&self) -> Option<Self> {
        match *self {
            Item::Real(doc, r) => {
                doc.ask(Question::Beside(r.id, false));
                r.prev_sibling().map(|r| Item::Real(doc, r))
            }
            Item::Box(doc, number) => match doc.identity(number).previous {
                NONE => None,
                previous => Some(Item::Box(doc, previous)),
            },
            Item::Later(..) => None,
        }
    }
    fn next_sibling(&self) -> Option<Self> {
        match *self {
            Item::Real(doc, r) => {
                doc.ask(Question::Beside(r.id, true));
                r.next_sibling().map(|r| Item::Real(doc, r))
            }
            Item::Box(doc, number) => {
                let own = doc.identity(number);
                Self::later(doc, own.after, own.parent)
            }
            Item::Later(doc, tail, parent) => {
                Self::later(doc, doc.looks.tails[tail as usize].1, parent)
            }
        }
    }
    fn sibling_values(&self) -> (u32, u32) {
        let count = |step: fn(&Self) -> Option<Self>| {
            std::iter::successors(step(self), step).count() as u32
        };
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::Values(r.id));
                r.sibling_values()
            }
            _ => {
                let index = count(Self::prev_sibling) + 1;
                (index, index + count(Self::next_sibling))
            }
        }
    }
    fn each_child(&self, _: &mut dyn FnMut(Self)) {
        let (Item::Real(doc, _) | Item::Box(doc, _) | Item::Later(doc, ..)) = self;
        doc.asked_has.set(true);
    }
    fn has_tag(&self, name: &str) -> bool {
        self.tag_name() == name
    }
    fn tag_eq(&self, other: &Self) -> bool {
        self.tag_name() == other.tag_name()
    }
    fn has_class(&self, name: &str) -> bool {
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::Class(r.id, name.to_owned().into()));
                r.has_class(name)
            }
            _ => self
                .spec()
                .is_some_and(|s| s.classes.split_ascii_whitespace().any(|c| c == name)),
        }
    }
    fn tag_name(&self) -> &str {
        match self {
            Item::Real(_, r) => r.tag_name(),
            Item::Box(doc, number) => &doc.identity(*number).spec.tag,
            Item::Later(doc, tail, _) => &doc.looks.tails[*tail as usize].0,
        }
    }
    fn each_class(&self, f: &mut dyn FnMut(&str)) {
        match self {
            Item::Real(_, r) => r.each_class(f),
            _ => {
                if let Some(spec) = self.spec() {
                    spec.classes.split_ascii_whitespace().for_each(f);
                }
            }
        }
    }
    fn has_scope(&self, name: &str) -> bool {
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::Scope(r.id, name.to_owned().into()));
                r.has_scope(name)
            }
            Item::Box(doc, _) | Item::Later(doc, ..) => Item::real(doc, doc.host).has_scope(name),
        }
    }
    fn attr(&self, name: &str) -> Option<&str> {
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::Attribute(r.id, name.to_owned().into()));
                r.attr(name)
            }
            _ => {
                let spec = self.spec()?;
                if name == "class" {
                    return (!spec.classes.is_empty()).then_some(&*spec.classes);
                }
                if matches!(name, "checked" | ":checked") && spec.is(Interaction::Checked) {
                    return Some("");
                }
                let mut attributes = spec.attributes.iter();
                attributes
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| &**value)
            }
        }
    }
    fn is_empty(&self) -> bool {
        match self {
            Item::Real(doc, r) => {
                doc.ask(Question::Empty(r.id));
                r.is_empty()
            }
            Item::Box(doc, number) => doc.identity(*number).empty,
            Item::Later(..) => false,
        }
    }
    fn is_root(&self) -> bool {
        match self {
            Item::Real(_, r) => r.is_root(),
            _ => false,
        }
    }
}

impl Looks {
    fn entry(&self, number: u32) -> &Entry {
        self.entries[number as usize]
            .as_ref()
            .expect("a look in use is kept")
    }

    /// `None` when the element was gone as the look was made.
    pub fn get(&self, number: u32) -> Option<Rc<Look>> {
        self.entry(number).look.clone()
    }

    /// What the element hands down, after a [`Self::refresh`].
    pub fn host(&self) -> Option<&Inherited> {
        self.host.as_ref()
    }

    /// The list of `tag` and the tags after it.
    pub fn tail(&mut self, tag: &SharedString, rest: u32) -> u32 {
        let key = (tag.clone(), rest);
        *self.tail_numbers.entry(key.clone()).or_insert_with(|| {
            self.tails.push(key);
            self.tails.len() as u32 - 1
        })
    }

    /// The number of the look of the box with this identity.
    pub fn number(&mut self, tree: &Tree, host: u32, identity: Identity) -> u32 {
        if let Some(number) = self.known.get(&identity) {
            return *number;
        }
        let number = self.free.pop().unwrap_or_else(|| {
            self.entries.push(None);
            self.entries.len() as u32 - 1
        });
        for above in [identity.parent, identity.previous] {
            self.hold(above);
        }
        self.known.insert(identity.clone(), number);
        self.entries[number as usize] = Some(Entry {
            identity,
            look: None,
            held: 0,
        });
        self.idle += 1;
        let look = self.compute(tree, host, number);
        self.set(number, look);
        number
    }

    fn set(&mut self, number: u32, look: Option<Look>) -> bool {
        let entry = self.entries[number as usize]
            .as_mut()
            .expect("a look in use is kept");
        let look = look.map(Rc::new);
        let same = entry.look == look;
        if !same {
            entry.look = look;
        }
        !same
    }

    pub fn hold(&mut self, number: u32) {
        if number != NONE {
            let entry = self.entries[number as usize].as_mut();
            let entry = entry.expect("a look in use is kept");
            self.idle -= usize::from(entry.held == 0);
            entry.held += 1;
        }
    }

    pub fn release(&mut self, number: u32) {
        if number != NONE {
            let entry = self.entries[number as usize].as_mut();
            let entry = entry.expect("a look in use is kept");
            entry.held -= 1;
            self.idle += usize::from(entry.held == 0);
        }
    }

    /// Drops the looks no part shows, once there are many.
    pub fn sweep(&mut self) {
        if self.idle <= SPARE {
            return;
        }
        while self.idle > 0 {
            for number in 0..self.entries.len() {
                if !matches!(&self.entries[number], Some(entry) if entry.held == 0) {
                    continue;
                }
                if let Some(entry) = self.entries[number].take() {
                    self.idle -= 1;
                    self.known.remove(&entry.identity);
                    self.free.push(number as u32);
                    self.release(entry.identity.parent);
                    self.release(entry.identity.previous);
                }
            }
        }
        if self.known.is_empty() {
            self.asked.get_mut().clear();
            self.tails.clear();
            self.tail_numbers.clear();
        }
    }

    /// Follows the page: `true` when what the element hands down is another. `changed` hears the
    /// number of every look that came out different.
    pub fn refresh(
        &mut self,
        tree: &Tree,
        host: u32,
        env: sk_css::Env,
        now: Instant,
        mut changed: impl FnMut(u32),
    ) -> bool {
        let sheet = Some(Sheet {
            engine: crate::tree::engine_version(),
            env,
        });
        let inherited = Inherited::of(tree, host, now);
        let moved = self.host != inherited;
        if !moved && self.sheet == sheet && self.stands(tree, |_| true) {
            return false;
        }
        self.host = inherited;
        self.sheet = sheet;
        self.asked.get_mut().clear();
        let mut done = vec![false; self.entries.len()];
        let mut waiting: Vec<u32> = (0..self.entries.len() as u32).collect();
        while let Some(number) = waiting.pop() {
            let Some(entry) = &self.entries[number as usize] else {
                continue;
            };
            if done[number as usize] {
                continue;
            }
            let above = [entry.identity.parent, entry.identity.previous];
            let above = above.iter().filter(|&&n| n != NONE && !done[n as usize]);
            let first: Vec<u32> = above.copied().collect();
            if !first.is_empty() {
                waiting.push(number);
                waiting.extend(first);
                continue;
            }
            done[number as usize] = true;
            let look = self.compute(tree, host, number);
            if self.set(number, look) {
                changed(number);
            }
        }
        moved
    }

    /// Whether the page's interaction states are what the looks were made with.
    pub fn states_stand(&self, tree: &Tree) -> bool {
        self.stands(tree, |question| matches!(question, Question::State(..)))
    }

    fn stands(&self, tree: &Tree, which: impl Fn(&Question) -> bool) -> bool {
        let asked = self.asked.borrow();
        let mut asked = asked.iter().filter(|(question, _)| which(question));
        asked.all(|(question, answer)| question.answer(tree) == *answer)
    }

    fn compute(&mut self, tree: &Tree, host: u32, number: u32) -> Option<Look> {
        let env = self.sheet?.env;
        tree.node(host)?.computed.as_ref()?;
        let entry = self.entry(number);
        let parent = match entry.identity.parent {
            NONE => None,
            parent => Some(self.get(parent)?),
        };
        let from = match &parent {
            Some(parent) => &parent.hands_down,
            None => self.host.as_ref()?,
        };
        let doc = Doc {
            tree,
            host,
            looks: self,
            asked_has: Cell::new(false),
        };
        let mut said = Vec::new();
        let cascade = |engine: &sk_css::Engine| {
            let states = engine.compute_node_with_text(
                Item::Box(&doc, number),
                None,
                &from.vars,
                from.color,
                from.font_size,
                &from.font,
                from.line,
                &env,
                &mut said,
            );
            let mut advice = no_effect(&states);
            if doc.asked_has.get() {
                advice.push((":has()", "is not matched against"));
            }
            (finish(states, from, number, &doc), advice)
        };
        let ((look, mut advice), asked) = crate::containers::asking(|| {
            sk_css::container::with_chain(&from.containers, || crate::tree::with_sheet(cascade))
        });
        for (id, axes) in asked {
            doc.ask(Question::Container(id, axes));
        }
        advice.dedup();
        let spec = entry.identity.spec.described();
        let advice: Vec<_> = advice
            .into_iter()
            .map(|(what, how)| (what, format!("`{what}` {how} {spec}")))
            .collect();
        self.advice.extend(advice);
        Some(look)
    }
}

fn finish(
    mut states: sk_css::ComputedStates,
    from: &Inherited,
    number: u32,
    doc: &Doc<'_>,
) -> Look {
    let own = VIRTUAL | u64::from(number);
    sk_css::resolve_inherited_paint(&mut states, from.paint.as_deref(), from.color);
    let radii = sk_css::resolve_inherited_radii(&mut states, from.radii);
    let mut base = (*states.base).clone();
    for (key, state, rung) in states.rungs(own) {
        let holds = match u32::try_from(key) {
            Ok(id) => Item::real(doc, id).generated_interaction(state),
            Err(_) => Item::Box(doc, key as u32).generated_interaction(state),
        };
        if holds {
            base.refine(rung);
        }
    }
    let mut text = from.text.clone();
    text.refine(&base.text);
    // Boxes of any size share a look, so its size answers no query; its name and variables do.
    states.extras.container_type = None;
    let containers =
        sk_css::container::Container::link(number, &states, &states.vars, &from.containers);
    let hands_down = Inherited {
        containers,
        vars: states.vars.clone(),
        color: base.text.color.or(states.color),
        font_size: states.font_size,
        font: states.computed_font.clone(),
        line: states.line_basis,
        paint: Some(Rc::new(base.clone())),
        radii,
        text,
        case: states.extras.text_transform.or(from.case),
        ws: states.extras.white_space.or(from.ws),
        web_font: match &states.extras.web_font {
            Some(families) => (!families.is_empty()).then(|| families.clone()),
            None => from.web_font.clone(),
        },
    };
    let meshes = base.vn_background_meshes.clone().unwrap_or_default();
    let stack = states.extras.resolve_background_stack(&meshes);
    crate::render::apply_background_layers(&mut base, &states.extras, stack.is_some());
    crate::render::apply_background_clip_text(&mut base, &states.extras, own);
    let mut style = gpui::Style::default();
    style.refine(&base);
    Look {
        hidden: style.display == gpui::Display::None
            || style.visibility == gpui::Visibility::Hidden,
        style,
        text: base.text.clone(),
        stack,
        before: states.before.clone(),
        after: states.after.clone(),
        base,
        hands_down,
        resolved: RefCell::default(),
    }
}

/// The declarations a box in a picture has no use for.
fn no_effect(states: &sk_css::ComputedStates) -> Vec<(&'static str, &'static str)> {
    const PLACED: &str = "has no effect on a box the program places,";
    const STILL: &str = "does not run on a box in a picture,";
    const NO_CONTAINER: &str = "makes no query container of a box in a picture, so what is inside \
                                asks the containers around the element:";
    let zero = |length: &gpui::DefiniteLength| match length {
        gpui::DefiniteLength::Absolute(gpui::AbsoluteLength::Pixels(px)) => f32::from(*px) == 0.,
        gpui::DefiniteLength::Absolute(gpui::AbsoluteLength::Rems(rems)) => rems.0 == 0.,
        gpui::DefiniteLength::Fraction(part) => *part == 0.,
        _ => false,
    };
    let base = &states.base;
    let padding = &base.padding;
    let padding = [&padding.top, &padding.right, &padding.bottom, &padding.left];
    let gap = [&base.gap.width, &base.gap.height];
    let sized = |length: &Option<gpui::Length>| !matches!(length, None | Some(gpui::Length::Auto));
    let flows = matches!(
        base.display,
        Some(gpui::Display::Flex | gpui::Display::Grid | gpui::Display::GridLanes)
    );
    [
        (
            padding.into_iter().flatten().any(|l| !zero(l)),
            ("padding", PLACED),
        ),
        (gap.into_iter().flatten().any(|l| !zero(l)), ("gap", PLACED)),
        (flows, ("display", PLACED)),
        (sized(&base.size.width), ("width", PLACED)),
        (sized(&base.size.height), ("height", PLACED)),
        (!states.transitions.is_empty(), ("transition", STILL)),
        (!states.animations.is_empty(), ("animation", STILL)),
        (
            states.extras.container_type.unwrap_or(0) != 0,
            ("container-type", NO_CONTAINER),
        ),
    ]
    .into_iter()
    .filter_map(|(declared, advice)| declared.then_some(advice))
    .collect()
}
