//! vue-native fork: an inline formatting context. [`Paragraph`] lays its children out as one text:
//! text elements and the boxes marked with [`VnInlineBox`] join its lines, and what [`inline_atom`]
//! wraps stands in them as a whole. What [`inline_block`] wraps splits the lines and the inline boxes
//! around it.

use super::line_moves::{LineMovers, VnLineMover};
use crate::support::ResultExt as _;
use crate::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Display, Edges, Element, ElementId, Font,
    FontRun, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Length, Pixels, Point,
    SharedString, Size, Style, TextAlign, TextLayout, TextOverflow, TextRun, TextStyle,
    VnInlineAlign, WhiteSpace, Window, WindowTextSystem, WrappedLine, point, px, size,
    text_system::inline_layout::{
        AtomSize, BrokenLines, InlineBoxStyle, InlineContent, InlineItemStyle, InlineLayout,
        InlineSpace, InlineTextStyle, LineTrim, ShapedInline, Strut,
    },
    text_system::{CLAMP_MARK, decoration_runs},
};
use smallvec::SmallVec;
use split::{BlockRow, SplitFrame};
use std::{cell::RefCell, rc::Rc};

mod split;

/// Makes a [`crate::Div`] an inline box of the [`Paragraph`] around it, if there is one: its text and
/// children join the paragraph's lines, and it is painted as one fragment per line.
#[derive(Clone, Debug, Default)]
pub struct VnInlineBox {
    /// CSS `vertical-align`.
    pub align: VnInlineAlign,
    /// CSS `box-decoration-break: clone`.
    pub clone: bool,
    /// The box is the containing block of the absolutely positioned boxes in it.
    pub positioned: bool,
    /// The box is a forced line break, as `<br>`.
    pub line_break: bool,
    /// Where the box is in the window.
    pub fragments: VnInlineFragments,
}

/// The border boxes of an inline box's fragments, one per line, in window coordinates. Filled in when
/// the paragraph is prepainted.
#[derive(Clone, Debug, Default)]
pub struct VnInlineFragments(Rc<RefCell<Fragments>>);

#[derive(Debug, Default)]
struct Fragments {
    lines: SmallVec<[Bounds<Pixels>; 1]>,
    /// The rows of the blocks that split the box, each with the number of fragments above it.
    rows: Vec<(usize, Bounds<Pixels>)>,
    /// The places in layout of the fragments that are painted elsewhere, by number.
    moved: Vec<(usize, Bounds<Pixels>)>,
}

impl Fragments {
    fn with_blocks(&self, mut out: SmallVec<[Bounds<Pixels>; 1]>) -> SmallVec<[Bounds<Pixels>; 1]> {
        for (ix, (above, row)) in self.rows.iter().enumerate() {
            out.insert(above + ix, *row);
        }
        out
    }
}

impl VnInlineFragments {
    /// The fragments, top to bottom: what the box paints.
    pub fn get(&self) -> SmallVec<[Bounds<Pixels>; 1]> {
        self.0.borrow().lines.clone()
    }

    /// The fragments, and between them the rows of the blocks that split the box: what
    /// `getClientRects()` answers and the pointer finds.
    pub fn with_blocks(&self) -> SmallVec<[Bounds<Pixels>; 1]> {
        let fragments = self.0.borrow();
        fragments.with_blocks(fragments.lines.clone())
    }

    /// The box around those that have an area, and how far right of its place in layout it is.
    fn around(&self) -> (Bounds<Pixels>, Pixels) {
        let around = |all: SmallVec<[Bounds<Pixels>; 1]>| {
            all.iter()
                .filter(|fragment| !fragment.is_empty())
                .copied()
                .reduce(|all, next| all.union(&next))
                .or(all.first().copied())
                .unwrap_or_default()
        };
        let painted = around(self.with_blocks());
        let fragments = self.0.borrow();
        if fragments.moved.is_empty() {
            return (painted, px(0.));
        }
        let mut lines = fragments.lines.clone();
        for (ix, place) in &fragments.moved {
            lines[*ix] = *place;
        }
        let place = around(fragments.with_blocks(lines));
        (painted, painted.left() - place.left())
    }

    /// Moves the left and the right edge of a fragment, counted from the last one.
    pub(super) fn stretch(&self, from_last: usize, by: [Pixels; 2]) {
        let mut fragments = self.0.borrow_mut();
        let Some(ix) = fragments.lines.len().checked_sub(from_last + 1) else {
            return;
        };
        let place = fragments.lines[ix];
        fragments.moved.push((ix, place));
        fragments.lines[ix] = stretched(place, by);
    }
}

/// `bounds` with its left and its right edge moved.
pub(super) fn stretched(mut bounds: Bounds<Pixels>, [left, right]: [Pixels; 2]) -> Bounds<Pixels> {
    bounds.origin.x += left;
    bounds.size.width = (bounds.size.width + right - left).max(px(0.));
    bounds
}

/// What the lines of a paragraph need to know of the space they are given.
pub(crate) struct ParagraphInput {
    pub known_width: Option<Pixels>,
    pub available_width: AvailableSpace,
    pub final_layout: bool,
}

/// A child of a paragraph's layout node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum InlineNode {
    Text(usize),
    Box(usize),
    Break(usize),
    Atom(usize),
    OutOfFlow(usize),
}

#[derive(Default)]
struct ParagraphState {
    shaped: RefCell<Option<Rc<ShapedInline>>>,
    layout: RefCell<Option<Rc<InlineLayout>>>,
    broken: RefCell<Option<BrokenLines>>,
}

impl ParagraphState {
    fn shown(&self, atom: usize) -> Shown {
        match self.layout.borrow().as_ref() {
            Some(layout) if layout.clamped_atoms.contains(&atom) => Shown::Nowhere,
            Some(layout) if layout.cut_atoms.contains(&atom) => Shown::UnderEllipsis,
            _ => Shown::Whole,
        }
    }
}

/// What of an atom is left by the ellipsis and the line clamp around it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Whole,
    /// Not painted, and still under the pointer.
    UnderEllipsis,
    Nowhere,
}

/// What a paragraph's layout depends on, held by its layout node.
pub(crate) struct ParagraphMeasure {
    content: InlineContent,
    nodes: Vec<InlineNode>,
    fonts: SmallVec<[Font; 2]>,
    font_generation: usize,
    scale_factor: f32,
    state: Rc<ParagraphState>,
}

impl ParagraphMeasure {
    /// Takes over what `previous` shaped and laid out when nothing they depend on changed. Colours
    /// and decorations are no part of it.
    pub(crate) fn reuse(&self, previous: &Self, fonts: &crate::TextSystem) -> bool {
        if self.content != previous.content
            || self.scale_factor != previous.scale_factor
            || (self.font_generation != previous.font_generation
                && fonts.changed_since(previous.font_generation, self.fonts.iter()))
        {
            return false;
        }
        self.state
            .shaped
            .replace(previous.state.shaped.borrow().clone());
        self.state
            .layout
            .replace(previous.state.layout.borrow().clone());
        true
    }

    pub(crate) fn nodes(&self) -> &[InlineNode] {
        &self.nodes
    }

    /// The padding box, from the first line to the last, of the inline box that contains an
    /// out-of-flow item; `None` when the block around the paragraph does.
    pub(crate) fn containing_area(
        &self,
        out_of_flow: usize,
        layout: &InlineLayout,
    ) -> Option<Bounds<Pixels>> {
        let parent = self
            .content
            .items
            .iter()
            .filter_map(|item| match item {
                InlineItemStyle::OutOfFlow { parent, .. } => Some(*parent),
                _ => None,
            })
            .nth(out_of_flow)?;
        let container = self.content.positioned_box(parent)?;
        let border = self.content.boxes[container].border;
        let fragments = &layout.boxes[container];
        let (first, last) = (fragments.first()?, fragments.last()?);
        let origin = first.origin + point(border.left, border.top);
        let end = last.bottom_right() - point(border.right, border.bottom);
        Some(Bounds::from_corners(origin, end.max(&origin)))
    }

    pub(crate) fn lay_out(
        &self,
        atoms: &[AtomSize],
        input: ParagraphInput,
        window: &Window,
    ) -> Rc<InlineLayout> {
        let shaped = self
            .state
            .shaped
            .borrow_mut()
            .get_or_insert_with(|| Rc::new(self.content.shape(window.text_system())))
            .clone();
        let space = match input
            .known_width
            .map_or(input.available_width, AvailableSpace::Definite)
        {
            AvailableSpace::Definite(width) => InlineSpace::Definite(width),
            AvailableSpace::MinContent => InlineSpace::MinContent,
            AvailableSpace::MaxContent => InlineSpace::MaxContent,
        };
        let layout = Rc::new(self.content.layout(
            &shaped,
            atoms,
            space,
            input.known_width,
            input.final_layout,
            &mut self.state.broken.borrow_mut(),
        ));
        if input.final_layout {
            self.state.layout.replace(Some(layout.clone()));
        }
        layout
    }
}

/// A text of a paragraph: the element's handle, and what it is painted with.
pub(super) struct TextSlot {
    layout: TextLayout,
    text: SharedString,
    runs: Vec<TextRun>,
    line_height: Pixels,
}

/// Lines laid out together: all of a paragraph's, or those between two blocks in it.
#[derive(Default)]
pub(super) struct Lines {
    state: Rc<ParagraphState>,
    content: InlineContent,
    nodes: Vec<InlineNode>,
    ids: Vec<LayoutId>,
    fonts: SmallVec<[Font; 2]>,
    pub(super) texts: Vec<TextSlot>,
    pub(super) movers: Vec<(usize, VnLineMover)>,
    boxes: Vec<VnInlineFragments>,
}

/// Collects a paragraph's content while its children request their layout.
pub(crate) struct InlineBuilder {
    pub(super) lines: Lines,
    /// The lines that blocks ended, each with those blocks.
    above: Vec<(Lines, BlockRow)>,
    open: SmallVec<[usize; 8]>,
    atoms: usize,
    breaks: usize,
    out_of_flow: usize,
}

fn strut_of(style: &TextStyle, window: &Window) -> Strut {
    let rem_size = window.rem_size();
    let font_size = style.font_size.to_pixels(rem_size);
    let line_height = window.pixel_snap(style.line_height.to_pixels(font_size.into(), rem_size));
    let text_system = window.text_system();
    let font = style.font();
    let font_size = text_system.adjusted_font_size(&font, font_size, style.font_size_adjust);
    let mut rules = style.line_box();
    if style.line_height_was_normal {
        rules.normal = Some(line_height);
    }
    let font_id = text_system.resolve_font(&font);
    let (ascent, descent) = text_system.line_extent(font_id, font_size, rules.metrics);
    Strut {
        font_id,
        font_size,
        line_height,
        ascent,
        descent,
        rules,
    }
}

/// An edge of a line's glyphs, CSS `text-box-edge`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VnTextEdge {
    /// The font's ascent or descent.
    Text,
    /// The top of capitals.
    Cap,
    /// The top of a lowercase x.
    Ex,
    /// The baseline.
    Alphabetic,
}

/// CSS `text-box-trim`: the edges a [`Paragraph`]'s first line starts at and its last one ends at,
/// in place of the line's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VnTextTrim {
    /// The upper edge of the first line.
    pub start: Option<VnTextEdge>,
    /// The lower edge of the last line.
    pub end: Option<VnTextEdge>,
}

impl VnTextTrim {
    fn resolve(self, strut: &Strut, window: &Window) -> LineTrim {
        let system = window.text_system();
        let or_ascent = |height: Pixels| match height.0.is_finite() && height > px(0.) {
            true => height,
            false => strut.ascent,
        };
        LineTrim {
            above: self.start.map(|edge| match edge {
                VnTextEdge::Text => strut.ascent,
                VnTextEdge::Cap => or_ascent(system.cap_height(strut.font_id, strut.font_size)),
                VnTextEdge::Ex => or_ascent(system.x_height(strut.font_id, strut.font_size)),
                VnTextEdge::Alphabetic => px(0.),
            }),
            below: self.end.map(|edge| match edge {
                VnTextEdge::Text => strut.descent,
                _ => px(0.),
            }),
        }
    }
}

impl InlineBuilder {
    fn new(trim: VnTextTrim, window: &Window) -> Self {
        let style = window.text_style();
        let strut = strut_of(&style, window);
        let max_lines = style.line_clamp.filter(|lines| *lines > 0);
        let overflow_mark = match &style.text_overflow {
            Some(
                TextOverflow::Truncate(mark)
                | TextOverflow::TruncateStart(mark)
                | TextOverflow::TruncateMiddle(mark),
            ) if !mark.is_empty() => Some(mark.clone()),
            _ => None,
        };
        let mut rules = style.wrap();
        rules.line_box = strut.rules;
        rules.font_size_adjust = style.font_size_adjust.aspect();
        Self {
            lines: Lines {
                content: InlineContent {
                    boxes: vec![InlineBoxStyle {
                        strut,
                        nowrap: style.white_space == WhiteSpace::Nowrap,
                        ..Default::default()
                    }],
                    rules,
                    indent: style.vn_text_indent,
                    align: style.text_align,
                    max_lines,
                    cuts_overflow: overflow_mark.is_some(),
                    ellipsis: overflow_mark.or_else(|| max_lines.map(|_| CLAMP_MARK.into())),
                    trim: trim.resolve(&strut, window),
                    rem_size: window.rem_size(),
                    ..Default::default()
                },
                fonts: SmallVec::from_iter([style.font()]),
                boxes: vec![VnInlineFragments::default()],
                ..Default::default()
            },
            above: Vec::new(),
            open: SmallVec::from_iter([0]),
            atoms: 0,
            breaks: 0,
            out_of_flow: 0,
        }
    }

    fn note_font(&mut self, font: &Font) {
        if self.lines.fonts.last() != Some(font) && !self.lines.fonts.contains(font) {
            self.lines.fonts.push(font.clone());
        }
    }

    fn parent(&self) -> usize {
        self.open.last().copied().unwrap_or(0)
    }

    fn push_node(&mut self, node: InlineNode, id: LayoutId) {
        self.lines.nodes.push(node);
        self.lines.ids.push(id);
    }

    pub(crate) fn push_text(
        &mut self,
        id: LayoutId,
        layout: TextLayout,
        text: SharedString,
        runs: Vec<TextRun>,
        style: &TextStyle,
        text_system: &WindowTextSystem,
    ) {
        let start = self.lines.content.text.len();
        self.lines.content.text.push_str(&text);
        let parent = self.parent();
        let strut = self.lines.content.boxes[parent].strut;
        let mut rules = style.wrap();
        rules.line_box = strut.rules;
        rules.font_size_adjust = style.font_size_adjust.aspect();
        // Runs that differ only in how they are painted are one here, so a highlight that splits
        // them shapes nothing again.
        let mut font_runs: SmallVec<[FontRun; 1]> = SmallVec::new();
        for run in &runs {
            self.note_font(&run.font);
            let run = text_system.font_run(run);
            match font_runs.last_mut() {
                Some(last)
                    if (FontRun {
                        len: run.len,
                        ..*last
                    }) == run =>
                {
                    last.len += run.len
                }
                _ => font_runs.push(run),
            }
        }
        self.lines
            .content
            .items
            .push(InlineItemStyle::Text(InlineTextStyle {
                parent,
                range: start..self.lines.content.text.len(),
                runs: font_runs,
                rules,
            }));
        let ix = self.lines.texts.len();
        self.lines.texts.push(TextSlot {
            layout,
            text,
            runs,
            line_height: strut.line_height,
        });
        self.push_node(InlineNode::Text(ix), id);
    }

    fn push_break(&mut self, id: LayoutId) {
        self.lines.content.text.push('\n');
        let parent = self.parent();
        self.lines
            .content
            .items
            .push(InlineItemStyle::Break { parent });
        self.push_node(InlineNode::Break(self.breaks), id);
        self.breaks += 1;
    }

    fn push_atom(&mut self, id: LayoutId, align: VnInlineAlign) -> usize {
        self.lines.content.text.push('\u{fffc}');
        let parent = self.parent();
        self.lines
            .content
            .items
            .push(InlineItemStyle::Atom { parent, align });
        self.push_node(InlineNode::Atom(self.atoms), id);
        self.atoms += 1;
        self.atoms - 1
    }

    /// Whether the box is placed in the block around the paragraph.
    fn push_out_of_flow(&mut self, id: LayoutId, block_level: bool) -> bool {
        let parent = self.parent();
        self.lines.content.items.push(InlineItemStyle::OutOfFlow {
            parent,
            block_level,
        });
        self.push_node(InlineNode::OutOfFlow(self.out_of_flow), id);
        self.out_of_flow += 1;
        self.lines.content.positioned_box(parent).is_none()
    }

    fn open_box(&mut self, id: LayoutId, style: &Style, inline: &VnInlineBox, window: &Window) {
        // The text style in force is the box's own.
        let text = window.text_style();
        let strut = strut_of(&text, window);
        self.note_font(&text.font());
        let rem_size = window.rem_size();
        let snapped = |width: crate::AbsoluteLength| {
            let scale = window.scale_factor();
            px(
                crate::util::round_stroke_to_device_pixel(width.to_pixels(rem_size).0, scale)
                    / scale,
            )
        };
        let ix = self.lines.content.boxes.len();
        self.lines.content.boxes.push(InlineBoxStyle {
            parent: self.parent(),
            strut,
            align: inline.align,
            nowrap: text.white_space == WhiteSpace::Nowrap,
            clone: inline.clone,
            positioned: inline.positioned,
            margin: style.margin,
            border: style.border_widths.map(|width| snapped(*width)),
            padding: style.padding,
            inset: if style.position == crate::Position::Relative {
                style.inset
            } else {
                Edges::<Length>::auto()
            },
        });
        self.lines.boxes.push(inline.fragments.clone());
        self.lines.content.items.push(InlineItemStyle::Open(ix));
        self.open.push(ix);
        self.push_node(InlineNode::Box(ix), id);
    }

    fn close_box(&mut self) {
        if let Some(ix) = self.open.pop() {
            self.lines.content.items.push(InlineItemStyle::Close(ix));
        }
    }
}

impl Window {
    /// Whether a layout requested now joins the lines of a [`Paragraph`].
    pub(crate) fn in_paragraph(&self) -> bool {
        self.inline_builder.is_some()
    }

    fn request_inline_node(&mut self, cx: &mut App) -> LayoutId {
        self.request_layout(
            Style {
                display: Display::Inline,
                ..Default::default()
            },
            [],
            cx,
        )
    }

    /// Lays `inline` out as an inline box of the paragraph being collected; `children` requests the
    /// layout of what is in it.
    pub(crate) fn request_inline_box(
        &mut self,
        style: &Style,
        inline: &VnInlineBox,
        cx: &mut App,
        children: impl FnOnce(&mut Window, &mut App),
    ) -> LayoutId {
        let id = self.request_inline_node(cx);
        let Some(mut builder) = self.inline_builder.take() else {
            return id;
        };
        if inline.line_break {
            builder.push_break(id);
            self.inline_builder = Some(builder);
            return id;
        }
        builder.open_box(id, style, inline, self);
        self.inline_builder = Some(builder);
        children(self, cx);
        if let Some(builder) = &mut self.inline_builder {
            builder.close_box();
        }
        id
    }

    pub(crate) fn request_inline_text(
        &mut self,
        layout: TextLayout,
        text: SharedString,
        runs: Option<Vec<TextRun>>,
        cx: &mut App,
    ) -> LayoutId {
        let id = self.request_inline_node(cx);
        let style = self.text_style();
        let runs = runs.unwrap_or_else(|| vec![style.to_run(text.len())]);
        let text_system = self.text_system().clone();
        if let Some(builder) = &mut self.inline_builder {
            builder.push_text(id, layout, text, runs, &style, &text_system);
        }
        id
    }
}

/// A child of a [`Paragraph`] that is laid out on its own.
pub struct InlineChild {
    child: AnyElement,
    kind: InlineChildKind,
    /// The paragraph an atom is in, and which of its atoms it is.
    place: Option<(Rc<ParagraphState>, usize)>,
}

impl InlineChild {
    fn masked_if(
        &mut self,
        hidden: impl FnOnce(Shown) -> bool,
        window: &mut Window,
        f: impl FnOnce(&mut AnyElement, &mut Window),
    ) {
        let shown = self
            .place
            .as_ref()
            .map_or(Shown::Whole, |(paragraph, atom)| paragraph.shown(*atom));
        let mask = hidden(shown).then(|| ContentMask::rect(Bounds::default()));
        window.with_content_mask(mask, |window| f(&mut self.child, window));
    }
}

enum InlineChildKind {
    Atom(VnInlineAlign),
    Block,
    OutOfFlow { block_level: bool },
}

/// A box that stands in the lines of the [`Paragraph`] around it as a whole: an image, an inline-block.
pub fn inline_atom(child: impl IntoElement, align: VnInlineAlign) -> InlineChild {
    InlineChild {
        child: child.into_any_element(),
        kind: InlineChildKind::Atom(align),
        place: None,
    }
}

/// A block-level child of an inline box, which splits the box and the lines it is in. The paragraph
/// has to be a child of a [`Div`](crate::Div), which lays out the parts.
pub fn inline_block(child: impl IntoElement) -> InlineChild {
    InlineChild {
        child: child.into_any_element(),
        kind: InlineChildKind::Block,
        place: None,
    }
}

/// An absolutely positioned child of a [`Paragraph`], whose static position is where it stands in the
/// lines; a `block_level` one's, under the line it follows.
pub fn inline_out_of_flow(child: impl IntoElement, block_level: bool) -> InlineChild {
    InlineChild {
        child: child.into_any_element(),
        kind: InlineChildKind::OutOfFlow { block_level },
        place: None,
    }
}

impl Element for InlineChild {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let builder = window.inline_builder.take();
        let id = self.child.request_layout(window, cx);
        window.inline_builder = builder;
        if let Some(builder) = &mut window.inline_builder {
            match self.kind {
                InlineChildKind::Atom(align) => {
                    let atom = builder.push_atom(id, align);
                    self.place = Some((builder.lines.state.clone(), atom));
                }
                InlineChildKind::Block => builder.push_block(id),
                InlineChildKind::OutOfFlow { block_level } => {
                    if builder.push_out_of_flow(id, block_level) {
                        window.note_paragraph_escape(id);
                    }
                }
            }
        }
        (id, ())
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
        let hidden = |shown| shown == Shown::Nowhere;
        self.masked_if(hidden, window, |child, window| {
            child.prepaint(window, cx);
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
        let hidden = |shown| shown != Shown::Whole;
        self.masked_if(hidden, window, |child, window| child.paint(window, cx));
    }
}

/// See the [module](self).
pub struct Paragraph {
    children: Vec<AnyElement>,
    trim: VnTextTrim,
}

impl Paragraph {
    /// Trims the first and the last line to an edge of their glyphs.
    pub fn trim(mut self, trim: VnTextTrim) -> Self {
        self.trim = trim;
        self
    }
}

/// A block of lines made of `children`.
pub fn paragraph(children: impl IntoIterator<Item = AnyElement>) -> Paragraph {
    Paragraph {
        children: children.into_iter().collect(),
        trim: VnTextTrim::default(),
    }
}

#[doc(hidden)]
pub struct ParagraphFrame {
    lines: LinesFrame,
    split: Option<Box<SplitFrame>>,
}

struct LinesFrame {
    state: Rc<ParagraphState>,
    texts: Vec<TextSlot>,
    boxes: Vec<VnInlineFragments>,
    /// How many of the boxes go on from the lines above.
    carried: usize,
    /// The boxes that go on in the lines below.
    open: SmallVec<[usize; 2]>,
    movers: Option<Box<LineMovers>>,
    ellipsis: Option<(TextRun, Pixels)>,
    /// How far each ellipsis is painted from its place; empty when none moves.
    ellipsis_shifts: SmallVec<[Pixels; 1]>,
    origin: Point<Pixels>,
}

impl LinesFrame {
    fn request(lines: Lines, open: SmallVec<[usize; 2]>, window: &mut Window) -> (LayoutId, Self) {
        let Lines {
            state,
            content,
            nodes,
            ids,
            fonts,
            texts,
            movers,
            boxes,
        } = lines;
        let movers = LineMovers::new(movers, &nodes, &ids, &open);
        let ellipsis = content.ellipsis.as_ref().map(|mark| {
            (
                window.text_style().to_run(mark.len()),
                content.boxes[0].strut.line_height,
            )
        });
        let carried = content.carried;
        let id = window.request_paragraph(
            &ids,
            ParagraphMeasure {
                content,
                nodes,
                fonts,
                font_generation: window.text_system().font_generation(),
                scale_factor: window.scale_factor(),
                state: state.clone(),
            },
        );
        let frame = Self {
            state,
            texts,
            boxes,
            carried,
            open,
            movers,
            ellipsis,
            ellipsis_shifts: SmallVec::new(),
            origin: Point::default(),
        };
        (id, frame)
    }

    fn prepaint(&mut self, origin: Point<Pixels>, window: &mut Window) {
        self.origin = origin;
        let layout = self.state.layout.borrow().clone().unwrap_or_default();
        let mut placed = Vec::new();
        for (ix, slot) in self.texts.drain(..).enumerate() {
            slot.layout.place_in_paragraph(
                (&layout, ix),
                origin,
                slot.text,
                slot.runs,
                slot.line_height,
            );
            if self.movers.is_some() {
                placed.push(slot.layout);
            }
        }
        for (ix, handle) in self.boxes.iter().enumerate().skip(1) {
            let carried = ix <= self.carried;
            let mut handle = handle.0.borrow_mut();
            if !carried {
                handle.lines.clear();
                handle.rows.clear();
                handle.moved.clear();
            }
            let fragments = layout.boxes.get(ix).map_or(&[][..], |list| list.as_slice());
            handle
                .lines
                .extend(fragments.iter().map(|fragment| *fragment + origin));
            if layout.lines.is_empty() && (carried || self.open.contains(&ix)) {
                handle.lines.push(Bounds::new(origin, Size::default()));
            }
        }
        if let Some(movers) = self.movers.take() {
            self.ellipsis_shifts = movers.apply(&layout, &placed, &self.boxes, window);
        }
    }

    fn paint_ellipses(&self, window: &mut Window, cx: &mut App) {
        let Some((run, line_height)) = &self.ellipsis else {
            return;
        };
        let layout = self.state.layout.borrow().clone().unwrap_or_default();
        for (ix, (origin, mark, _)) in layout.ellipses.iter().enumerate() {
            let shift = self.ellipsis_shifts.get(ix).copied().unwrap_or_default();
            let line = WrappedLine {
                layout: mark.clone(),
                text: SharedString::default(),
                decoration_runs: decoration_runs(std::slice::from_ref(run), 0..run.len),
            };
            line.paint(
                *origin + self.origin + point(shift, px(0.)),
                *line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .log_err();
        }
    }
}

impl Element for Paragraph {
    type RequestLayoutState = ParagraphFrame;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ParagraphFrame) {
        let outer = window
            .inline_builder
            .replace(Box::new(InlineBuilder::new(self.trim, window)));
        for child in &mut self.children {
            child.request_layout(window, cx);
        }
        let builder = std::mem::replace(&mut window.inline_builder, outer);
        let builder = builder.unwrap_or_else(|| Box::new(InlineBuilder::new(self.trim, window)));
        let InlineBuilder { lines, above, .. } = *builder;
        if !above.is_empty() {
            return SplitFrame::request(above, lines, window, cx);
        }
        let (id, lines) = LinesFrame::request(lines, SmallVec::new(), window);
        (id, ParagraphFrame { lines, split: None })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        frame: &mut ParagraphFrame,
        window: &mut Window,
        cx: &mut App,
    ) {
        match &mut frame.split {
            None => frame.lines.prepaint(bounds.origin, window),
            Some(split) => split.prepaint(&mut frame.lines, window),
        }
        for child in &mut self.children {
            child.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        frame: &mut ParagraphFrame,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for child in &mut self.children {
            child.paint(window, cx);
        }
        frame.lines.paint_ellipses(window, cx);
        if let Some(split) = &frame.split {
            split.paint_ellipses(window, cx);
        }
    }
}

/// The nodes' boxes in the order the layout engine holds them, from the paragraph's corner.
pub(crate) fn node_bounds(layout: &InlineLayout, node: InlineNode) -> Bounds<Pixels> {
    let union = |mut boxes: Box<dyn Iterator<Item = Bounds<Pixels>> + '_>| {
        let first = boxes.next().unwrap_or(Bounds::new(
            point(px(0.), layout.size.height),
            Size::default(),
        ));
        boxes.fold(first, |all, next| all.union(&next))
    };
    match node {
        InlineNode::Text(ix) => union(Box::new(
            layout.texts[ix].iter().map(|fragment| fragment.bounds),
        )),
        InlineNode::Box(ix) => union(Box::new(layout.boxes[ix].iter().copied())),
        InlineNode::Break(ix) => layout.breaks[ix],
        InlineNode::Atom(ix) => layout.atoms[ix],
        InlineNode::OutOfFlow(ix) => Bounds::new(layout.out_of_flow[ix], size(px(0.), px(0.))),
    }
}
