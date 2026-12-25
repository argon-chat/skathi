//! Which boxes share lines of text (CSS 2 §9.2), and the white space at the ends of those lines
//! (CSS Text 3 §4.1). The lines themselves are gpui's [`gpui::Paragraph`].

use gpui::{AnyElement, Display, IntoElement as _, Position, VnInlineAlign, VnOuterDisplay};
use sk_css::{Interaction, WhiteSpaceMode};

use crate::render::{popped_out, white_space_at};
use crate::text_box::Trim;
use crate::tree::{Kind, Node, Tree};
use crate::{live_state, tree};

/// Is the element inline-level unless `display` says otherwise?
pub(crate) fn inline_level_tag(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "abbr"
            | "b"
            | "bdi"
            | "bdo"
            | "br"
            | "button"
            | "canvas"
            | "cite"
            | "code"
            | "data"
            | "dfn"
            | "em"
            | "i"
            | "iframe"
            | "img"
            | "input"
            | "kbd"
            | "label"
            | "mark"
            | "output"
            | "q"
            | "rp"
            | "rt"
            | "ruby"
            | "s"
            | "samp"
            | "select"
            | "sk-sticker"
            | "small"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "svg"
            | "textarea"
            | "time"
            | "u"
            | "var"
            | "video"
            | "wbr"
    )
}

/// Elements whose content is not the page's: even `display: inline` keeps them whole in a line.
const REPLACED_TAGS: &[&str] = &[
    "button",
    "canvas",
    "iframe",
    "img",
    "input",
    "lottie",
    "select",
    "sk-editor",
    "sk-layer",
    "sk-sticker",
    "sk-surface",
    "svg",
    "textarea",
    "video",
];

/// What a box is to the lines of the block container it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Text,
    /// An inline box: its content is in the same lines as what is around it. A block in it splits it.
    Inline,
    /// An inline-level box that stands in a line as a whole.
    Atom,
    /// It starts a line of its own, and so does what follows.
    Block,
    OutOfFlow {
        block_level: bool,
    },
    /// `display: none`.
    Hidden,
}

impl Level {
    pub(crate) fn is_inline_level(self) -> bool {
        matches!(self, Level::Text | Level::Inline | Level::Atom)
    }
}

/// The declarations that place a box among its siblings.
#[derive(Clone, Copy, Default)]
struct Placement {
    display: Option<Display>,
    outer: Option<VnOuterDisplay>,
    position: Option<Position>,
}

impl Placement {
    fn of(style: &gpui::StyleRefinement) -> Self {
        Self {
            display: style.display,
            outer: style.vn_outer_display,
            position: style.position,
        }
    }

    /// The declarations in force for element `id`, with those of the states that hold.
    fn in_force(
        t: &Tree,
        id: u32,
        cs: &sk_css::ComputedStates,
        focus_holds: fn(&Tree, u32, Interaction) -> bool,
    ) -> Self {
        let mut placement = Self::of(&cs.base);
        if cs.state_may_change_geometry {
            let inert = cs.extras.pointer_events_none == Some(true);
            for (key, state, rung) in cs.rungs(id.into()) {
                if rung.display.is_none() && rung.position.is_none() {
                    continue;
                }
                let key = key as u32;
                let holds = match state {
                    Interaction::Hover => tree::is_hovered(key),
                    // The renderer gives an inert element no `:active` rung.
                    Interaction::Active => !inert && live_state::active_holds(t, key),
                    _ => focus_holds(t, key, state),
                };
                if holds {
                    if rung.display.is_some() {
                        placement.display = rung.display;
                        placement.outer = rung.vn_outer_display;
                    }
                    placement.position = rung.position.or(placement.position);
                }
            }
        }
        if placement.display == Some(Display::None)
            && !cs.transitions.is_empty()
            && let Some((display, outer)) = tree::lingering_display(id)
        {
            placement.display = outer.map(|_| display);
            placement.outer = outer;
        }
        placement
    }

    fn lays_out_items(&self) -> bool {
        matches!(
            self.display,
            Some(Display::Flex | Display::Grid | Display::GridLanes)
        )
    }
}

fn placement(t: &Tree, id: u32, node: &Node) -> Placement {
    node.computed
        .as_ref()
        .map_or_else(Placement::default, |cs| {
            Placement::in_force(t, id, cs, live_state::drawn_focus_holds)
        })
}

/// A flex or grid container: each of its children is an item, with lines of its own.
pub(crate) fn lays_out_items(t: &Tree, id: u32, node: &Node) -> bool {
    node.kind == Kind::Element && placement(t, id, node).lays_out_items()
}

fn placed_level(tag: Option<&str>, placement: Placement) -> Level {
    let Placement {
        display,
        outer,
        position,
    } = placement;
    if display == Some(Display::None) {
        return Level::Hidden;
    }
    let inline_level = match outer {
        Some(outer) => outer != VnOuterDisplay::Block,
        None => display.is_none() && tag.is_none_or(inline_level_tag),
    };
    if position == Some(Position::Absolute) {
        return Level::OutOfFlow {
            block_level: !inline_level,
        };
    }
    if !inline_level {
        return Level::Block;
    }
    let flows = display.is_none() || outer == Some(VnOuterDisplay::InlineFlow);
    if flows && !tag.is_some_and(|tag| REPLACED_TAGS.contains(&tag)) {
        Level::Inline
    } else {
        Level::Atom
    }
}

/// The level of an element in its parent, whether or not it generates a box.
pub(crate) fn element_level(t: &Tree, id: u32, node: &Node) -> Level {
    let level = placed_level(Some(t.name(node.tag)), placement(t, id, node));
    match level {
        Level::Inline | Level::Atom => {}
        level => return level,
    }
    let Some(parent) = t.node(node.parent) else {
        return Level::Block;
    };
    if lays_out_items(t, node.parent, parent) || t.name(parent.tag) == crate::editor::TAG {
        return Level::Block;
    }
    level
}

/// The level of a node among its siblings; `None` when it makes no box.
pub(crate) fn level(t: &Tree, id: u32) -> Option<Level> {
    if popped_out(id) {
        return None;
    }
    let node = t.node(id)?;
    match node.kind {
        Kind::Anchor => None,
        Kind::Text => (!node.text.is_empty()).then_some(Level::Text),
        Kind::Element if node.menu_popup => None,
        Kind::Element => Some(element_level(t, id, node)),
    }
}

/// The level of a `::before` or `::after` in its element.
pub(crate) fn pseudo_level(
    t: &Tree,
    owner_id: u32,
    owner: &Node,
    pseudo: &sk_css::PseudoBox,
) -> Level {
    match placed_level(None, Placement::of(&pseudo.style)) {
        Level::Inline | Level::Atom if lays_out_items(t, owner_id, owner) => Level::Block,
        level => level,
    }
}

/// Is the element an inline box, its content in the lines of a block container around it?
pub(crate) fn is_inline_box(t: &Tree, id: u32, node: &Node) -> bool {
    node.kind == Kind::Element && !popped_out(id) && element_level(t, id, node) == Level::Inline
}

/// The computed value of `display`: a flex or grid item, an absolutely positioned box and the root are
/// block-level whatever they declare.
pub(crate) fn computed_display(
    t: &Tree,
    id: u32,
    shown: Option<gpui::Display>,
    cs: &sk_css::ComputedStates,
    pseudo: bool,
) -> &'static str {
    use gpui::Display as D;
    let Some(node) = t.node(id) else {
        return "block";
    };
    let tag = (!pseudo).then(|| t.name(node.tag));
    let parent = if pseudo { id } else { node.parent };
    let placement = match pseudo {
        true => Placement::of(&cs.base),
        false => Placement::in_force(t, id, cs, live_state::focus_holds),
    };
    let inline = placed_level(tag, placement).is_inline_level()
        && t.node(parent)
            .is_some_and(|node| !lays_out_items(t, parent, node));
    match (shown.or(placement.display), inline) {
        (Some(D::None), _) => "none",
        (Some(D::Flex), false) => "flex",
        (Some(D::Flex), true) => "inline-flex",
        (Some(D::Grid), false) => "grid",
        (Some(D::Grid), true) => "inline-grid",
        (Some(D::GridLanes), false) => "grid-lanes",
        (Some(D::GridLanes), true) => "inline-grid-lanes",
        (_, false) => "block",
        (Some(_), true) if placement.outer == Some(VnOuterDisplay::InlineFlow) => "inline",
        (None, true) if !matches!(tag, Some("button" | "input" | "select" | "textarea")) => {
            "inline"
        }
        _ => "inline-block",
    }
}

/// Does the node's place depend on a line it shares with its siblings?
pub(crate) fn in_a_line(t: &Tree, id: u32, node: &Node) -> bool {
    match node.kind {
        Kind::Text => !t
            .node(node.parent)
            .is_some_and(|parent| lays_out_items(t, node.parent, parent)),
        Kind::Element => element_level(t, id, node).is_inline_level(),
        Kind::Anchor => false,
    }
}

const COLLAPSIBLE_WS: [char; 5] = [' ', '\t', '\n', '\r', '\u{c}'];

fn is_blank(text: &str) -> bool {
    text.chars().all(|c| COLLAPSIBLE_WS.contains(&c))
}

/// What a text meets in its line on one side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    /// The end of the line.
    Line,
    /// A collapsible space.
    Space,
    Content,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

/// What the text ends with on the side it is approached from.
fn text_edge(text: &str, mode: WhiteSpaceMode, side: Side) -> Option<Edge> {
    if text.is_empty() {
        return None;
    }
    let collapses = mode.collapses_spaces();
    let breaks = |spaces: &str| spaces.contains('\n') && mode.preserves_newlines();
    let (spaces, blank) = match side {
        Side::Before => {
            let rest = text.trim_end_matches(COLLAPSIBLE_WS);
            (&text[rest.len()..], rest.is_empty())
        }
        Side::After => {
            let rest = text.trim_start_matches(COLLAPSIBLE_WS);
            (&text[..text.len() - rest.len()], rest.is_empty())
        }
    };
    if breaks(spaces) {
        let touches = match side {
            Side::Before => collapses || text.ends_with('\n'),
            Side::After => collapses || text.starts_with('\n'),
        };
        return Some(if touches { Edge::Line } else { Edge::Content });
    }
    if !collapses || spaces.is_empty() {
        return Some(Edge::Content);
    }
    match side {
        Side::Before => Some(Edge::Space),
        // A space before the end of a line goes with it.
        Side::After if blank => None,
        Side::After => Some(Edge::Content),
    }
}

fn pseudo_edge(
    t: &Tree,
    owner_id: u32,
    owner: &Node,
    pseudo: Option<&sk_css::PseudoBox>,
    mode: WhiteSpaceMode,
    side: Side,
) -> Option<Edge> {
    let pseudo = pseudo?;
    match pseudo_level(t, owner_id, owner, pseudo) {
        Level::Block => Some(Edge::Line),
        Level::Atom => Some(Edge::Content),
        Level::Inline => {
            let mode = pseudo.extras.white_space.unwrap_or(mode);
            text_edge(&pseudo.content, mode, side)
        }
        Level::Text | Level::OutOfFlow { .. } | Level::Hidden => None,
    }
}

fn pseudos(node: &Node, side: Side) -> [Option<&sk_css::PseudoBox>; 2] {
    let cs = node.computed.as_ref();
    let (before, after) = (
        cs.and_then(|cs| cs.before.as_deref()),
        cs.and_then(|cs| cs.after.as_deref()),
    );
    match side {
        Side::Before => [after, before],
        Side::After => [before, after],
    }
}

fn children_edge(t: &Tree, children: &[u32], side: Side) -> Option<Edge> {
    match side {
        Side::Before => children.iter().rev().find_map(|&c| node_edge(t, c, side)),
        Side::After => children.iter().find_map(|&c| node_edge(t, c, side)),
    }
}

/// What a node shows on the side it is approached from; `None` for one that shows nothing.
fn node_edge(t: &Tree, id: u32, side: Side) -> Option<Edge> {
    let level = level(t, id)?;
    let node = t.node(id)?;
    match level {
        Level::Text => text_edge(&node.text, white_space_at(t, node.parent), side),
        Level::Block => Some(Edge::Line),
        Level::Atom => Some(Edge::Content),
        Level::OutOfFlow { .. } | Level::Hidden => None,
        Level::Inline if t.name(node.tag) == "br" => Some(Edge::Line),
        Level::Inline => {
            let mode = white_space_at(t, id);
            let [near, far] = pseudos(node, side);
            pseudo_edge(t, id, node, near, mode, side)
                .or_else(|| text_edge(&node.text, mode, side))
                .or_else(|| children_edge(t, &node.children, side))
                .or_else(|| pseudo_edge(t, id, node, far, mode, side))
        }
    }
}

/// What is next to the content of element `id` that starts or ends with `child` (all of it for
/// `None`) in its line.
fn edge_beside(t: &Tree, id: u32, child: Option<u32>, side: Side) -> Edge {
    let (mut id, mut child) = (id, child);
    loop {
        let Some(node) = t.node(id) else {
            return Edge::Line;
        };
        if let Some(at) = child.and_then(|child| node.children.iter().position(|&c| c == child)) {
            let siblings = match side {
                Side::Before => &node.children[..at],
                Side::After => &node.children[at + 1..],
            };
            if let Some(edge) = children_edge(t, siblings, side) {
                return edge;
            }
        }
        let [_, pseudo] = pseudos(node, side);
        if let Some(edge) = pseudo_edge(t, id, node, pseudo, white_space_at(t, id), side) {
            return edge;
        }
        if !is_inline_box(t, id, node) {
            return Edge::Line;
        }
        child = Some(id);
        id = node.parent;
    }
}

fn mode_or_normal(mode: Option<WhiteSpaceMode>) -> WhiteSpaceMode {
    mode.unwrap_or(WhiteSpaceMode::Normal)
}

fn trimmed(text: &str, mode: WhiteSpaceMode, start: bool, end: bool) -> &str {
    let collapsible =
        |c: char| COLLAPSIBLE_WS.contains(&c) && !(c == '\n' && mode.preserves_newlines());
    let text = if start {
        text.trim_start_matches(collapsible)
    } else {
        text
    };
    if end {
        text.trim_end_matches(collapsible)
    } else {
        text
    }
}

fn may_trim(text: &str, mode: WhiteSpaceMode) -> bool {
    (text.starts_with(COLLAPSIBLE_WS) || text.ends_with(COLLAPSIBLE_WS)) && mode.collapses_spaces()
}

/// Does the text node make a box? White space alone makes none in a flex or grid container, at the
/// ends of a line, and after another space.
pub(crate) fn text_makes_a_box(t: &Tree, id: u32, node: &Node) -> bool {
    if node.text.is_empty() {
        return false;
    }
    if !is_blank(&node.text) {
        return true;
    }
    let mode = white_space_at(t, node.parent);
    if !mode.collapses_spaces() || (mode.preserves_newlines() && node.text.contains('\n')) {
        return true;
    }
    if t.node(node.parent)
        .is_none_or(|parent| lays_out_items(t, node.parent, parent))
    {
        return false;
    }
    edge_beside(t, node.parent, Some(id), Side::Before) == Edge::Content
        && edge_beside(t, node.parent, Some(id), Side::After) != Edge::Line
}

/// Removes the white space of text node `id` that meets the end of a line or another space. `text`
/// is already collapsed. Allocates nothing.
pub(crate) fn trim_edges<'a>(
    t: &Tree,
    node: &Node,
    id: u32,
    text: &'a str,
    mode: Option<WhiteSpaceMode>,
) -> &'a str {
    let mode = mode_or_normal(mode);
    if !may_trim(text, mode) {
        return text;
    }
    let Some(parent) = t.node(node.parent) else {
        return text;
    };
    if lays_out_items(t, node.parent, parent) {
        // Contiguous text is one anonymous item; its ends are where the run meets an element.
        let mut prev = None;
        let mut next = None;
        let mut seen = false;
        for &c in &parent.children {
            let Some(level) = level(t, c) else { continue };
            if c == id {
                seen = true;
            } else if t
                .node(c)
                .is_some_and(|n| n.kind == Kind::Text && is_blank(&n.text))
            {
                continue;
            } else if seen {
                next = Some(level);
                break;
            } else {
                prev = Some(level);
            }
        }
        let ends = |beside: Option<Level>| beside != Some(Level::Text);
        return trimmed(text, mode, ends(prev), ends(next));
    }
    let start = text.starts_with(COLLAPSIBLE_WS)
        && edge_beside(t, node.parent, Some(id), Side::Before) != Edge::Content;
    let end = text.ends_with(COLLAPSIBLE_WS)
        && edge_beside(t, node.parent, Some(id), Side::After) == Edge::Line;
    trimmed(text, mode, start, end)
}

/// [`trim_edges`] for the text element `id` holds itself.
pub(crate) fn trim_own_edges<'a>(
    t: &Tree,
    id: u32,
    text: &'a str,
    mode: Option<WhiteSpaceMode>,
) -> &'a str {
    let mode = mode_or_normal(mode);
    if !may_trim(text, mode) {
        return text;
    }
    let start =
        text.starts_with(COLLAPSIBLE_WS) && edge_beside(t, id, None, Side::Before) != Edge::Content;
    let end = text.ends_with(COLLAPSIBLE_WS) && edge_beside(t, id, None, Side::After) == Edge::Line;
    trimmed(text, mode, start, end)
}

/// The children of a box that hold its first and its last line; `None` where that line is of generated
/// content, of the box itself or of a box that keeps its lines to itself.
pub(crate) fn outermost(t: &Tree, id: u32, node: &Node) -> (Option<u32>, Option<u32>) {
    let in_flow =
        |level: Level| level != Level::Hidden && !matches!(level, Level::OutOfFlow { .. });
    let at = |side: Side| {
        let [_, pseudo] = pseudos(node, side);
        if pseudo.is_some_and(|pseudo| in_flow(pseudo_level(t, id, node, pseudo))) {
            return None;
        }
        let shows = |c: &&u32| {
            level(t, **c).is_some_and(in_flow)
                && t.node(**c)
                    .is_some_and(|n| n.kind != Kind::Text || text_makes_a_box(t, **c, n))
        };
        let child = match side {
            Side::Before => node.children.iter().find(shows),
            Side::After => node.children.iter().rev().find(shows),
        };
        let shares_lines = |c: &u32| {
            matches!(level(t, *c), Some(Level::Inline | Level::Block))
                && t.node(*c)
                    .is_some_and(|n| !REPLACED_TAGS.contains(&t.name(n.tag)))
        };
        child.copied().filter(shares_lines)
    };
    (at(Side::Before), at(Side::After))
}

/// A child of a box, built, and where it goes.
pub(crate) struct Built {
    pub element: AnyElement,
    pub level: Level,
    pub align: VnInlineAlign,
}

impl Built {
    pub(crate) fn block(element: AnyElement) -> Self {
        Self {
            element,
            level: Level::Block,
            align: VnInlineAlign::default(),
        }
    }

    /// The child as a paragraph takes it.
    fn in_line(self) -> AnyElement {
        match self.level {
            Level::Text | Level::Inline => self.element,
            Level::Atom => gpui::inline_atom(self.element, self.align).into_any_element(),
            Level::Block => gpui::inline_block(self.element).into_any_element(),
            Level::OutOfFlow { block_level } => {
                gpui::inline_out_of_flow(self.element, block_level).into_any_element()
            }
            Level::Hidden => gpui::inline_out_of_flow(self.element, false).into_any_element(),
        }
    }
}

/// Adds the content of an inline box to the paragraph around it.
pub(crate) fn extend_lines(kids: &mut Vec<AnyElement>, built: Vec<Built>) {
    kids.extend(built.into_iter().map(Built::in_line));
}

/// Adds the content of a block container: a paragraph for each run of inline-level children between
/// block-level ones. Text alone needs none. `trim` is the container's `text-box-trim`.
pub(crate) fn extend_flow(kids: &mut Vec<AnyElement>, built: Vec<Built>, trim: Option<Trim>) {
    let alone = |b: Built, trim: Option<Trim>| match b.level {
        Level::Text => Trim::wrap(trim, b.element),
        _ => b.element,
    };
    if let [only] = built.as_slice()
        && matches!(only.level, Level::Text | Level::Block | Level::Hidden)
    {
        kids.extend(built.into_iter().map(|b| alone(b, trim)));
        return;
    }
    let mut run: Vec<Built> = Vec::new();
    let flush = |kids: &mut Vec<AnyElement>, run: &mut Vec<Built>, trim: Option<Trim>| {
        let inline = |b: &&Built| b.level.is_inline_level();
        let lines = match run.iter().filter(inline).count() {
            0 => false,
            1 => run
                .iter()
                .any(|b| !matches!(b.level, Level::Text | Level::Hidden)),
            _ => true,
        };
        if lines {
            let run = run.drain(..).map(Built::in_line);
            let lines = gpui::paragraph(run).trim(Trim::of_lines(trim));
            kids.push(lines.into_any_element());
        } else {
            kids.extend(run.drain(..).map(|b| alone(b, trim)));
        }
    };
    let mut first = true;
    for b in built {
        if b.level == Level::Block {
            flush(
                kids,
                &mut run,
                trim.and_then(|trim| trim.only(first, false)),
            );
            first = false;
            kids.push(b.element);
        } else {
            run.push(b);
        }
    }
    flush(kids, &mut run, trim.and_then(|trim| trim.only(first, true)));
}
