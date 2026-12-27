//! vue-native fork: the lines of an inline formatting context (CSS 2 §9.4.2): the text and the boxes of
//! one paragraph, broken together and stacked into line boxes. [`crate::Paragraph`] collects them.

use super::line_layout::{
    FontRun, LineLayout, ShapedGlyph, ShapedRun, WrappedLineLayout, cjk_gap, css_break_indices,
    joins_cluster, line_baseline, line_extent, word_separator,
};
use super::{FontId, WindowTextSystem};
use crate::{
    Bounds, Edges, LineBoxRules, LineLeading, Pixels, Point, SharedString, Size, TextWrap,
    VnBaselineShift, VnBaselineSource, point, px, size,
};
use smallvec::SmallVec;
use std::{cell::OnceCell, ops::Range, rc::Rc, sync::Arc};

/// Where an inline box or an atomic box goes in its line, CSS `vertical-align`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VnInlineAlign {
    /// By a baseline, in the box around it.
    Baseline(VnBaselineShift),
    /// Its top on the line's top.
    Top,
    /// Its bottom on the line's bottom.
    Bottom,
}

impl Default for VnInlineAlign {
    fn default() -> Self {
        Self::Baseline(VnBaselineShift {
            source: VnBaselineSource::First,
            own: 1.,
            height: 0.,
            offset: px(0.),
        })
    }
}

/// How far a box `height` tall, whose own baseline is `own` below its top, reaches above the baseline
/// it is aligned to.
fn top_above_baseline(shift: VnBaselineShift, own: Pixels, height: Pixels) -> Pixels {
    own * shift.own + height * shift.height + shift.offset
}

/// The line box a font at one size and line height makes on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Strut {
    pub font_id: FontId,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub ascent: Pixels,
    pub descent: Pixels,
    pub rules: LineBoxRules,
}

impl Strut {
    fn extent(&self) -> (Pixels, Pixels) {
        line_extent(
            self.line_height,
            self.ascent,
            self.descent,
            self.rules.leading,
        )
    }
}

/// An inline box, or the root of the paragraph, which is box 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct InlineBoxStyle {
    pub parent: usize,
    pub strut: Strut,
    pub align: VnInlineAlign,
    pub nowrap: bool,
    /// `box-decoration-break: clone`: every fragment has the box's edges.
    pub clone: bool,
    /// It contains the absolutely positioned boxes in it.
    pub positioned: bool,
    pub margin: Edges<crate::Length>,
    pub border: Edges<Pixels>,
    pub padding: Edges<crate::DefiniteLength>,
    pub inset: Edges<crate::Length>,
}

impl InlineBoxStyle {
    pub(crate) fn has_inline_edges(&self) -> bool {
        let zero = |length: crate::Length| {
            length == crate::Length::Auto || length == crate::Length::Definite(px(0.).into())
        };
        !(zero(self.margin.left)
            && zero(self.margin.right)
            && self.border.left == px(0.)
            && self.border.right == px(0.)
            && self.padding.left == px(0.).into()
            && self.padding.right == px(0.).into())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InlineTextStyle {
    pub parent: usize,
    pub range: Range<usize>,
    pub runs: SmallVec<[FontRun; 1]>,
    pub rules: TextWrap,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum InlineItemStyle {
    Text(InlineTextStyle),
    Open(usize),
    Close(usize),
    /// An atomic box, standing in the text as one U+FFFC.
    Atom {
        parent: usize,
        align: VnInlineAlign,
    },
    /// A forced break, standing in the text as one newline.
    Break {
        parent: usize,
    },
    OutOfFlow {
        parent: usize,
        block_level: bool,
    },
}

/// What the lines of a paragraph depend on, its atoms' sizes and the width aside.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct InlineContent {
    pub text: String,
    pub items: Vec<InlineItemStyle>,
    pub boxes: Vec<InlineBoxStyle>,
    /// How many boxes after the root, each in the one before, go on from lines above a block.
    pub carried: usize,
    pub rules: TextWrap,
    pub indent: crate::DefiniteLength,
    pub align: crate::TextAlign,
    pub max_lines: Option<usize>,
    /// What marks text cut at the end of a line.
    pub ellipsis: Option<SharedString>,
    /// `text-overflow`: a line wider than the paragraph is cut too, not only the last one of a clamp.
    pub cuts_overflow: bool,
    pub trim: LineTrim,
    pub rem_size: Pixels,
}

/// `text-box-trim`: how far the paragraph reaches above the baseline of its first line and below that
/// of its last; `None` for the line's own edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct LineTrim {
    pub above: Option<Pixels>,
    pub below: Option<Pixels>,
}

/// An atomic box's margin box, its baselines measured from the top of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AtomSize {
    pub size: Size<Pixels>,
    pub margin: Edges<Pixels>,
    pub first: Option<Pixels>,
    pub last: Option<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum InlineSpace {
    Definite(Pixels),
    MinContent,
    MaxContent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CellKind {
    Glyphs { segment: u32, run: u32, glyph: u32 },
    Open(u32),
    Close(u32),
    Atom,
    Newline,
    OutOfFlow,
}

/// The least a line is made of: a shaped cluster, an edge of an inline box, an atomic box.
#[derive(Clone, Copy, Debug)]
struct Cell {
    kind: CellKind,
    /// The item it belongs to.
    item: u32,
    /// Its byte in the paragraph's text.
    index: u32,
    ch: char,
    width: Pixels,
    /// A soft wrap opportunity before it; `true` when the break shows a hyphen.
    opportunity: Option<bool>,
}

#[derive(Debug)]
struct Segment {
    start: usize,
    layout: Arc<LineLayout>,
    /// Its cells are in the order of its bytes, as right-to-left text is not.
    ordered: bool,
    /// [`LineLayout::has_mixed_runs`].
    mixed: bool,
    /// The height of the tallest font box in it, once something asked for it.
    tallest: OnceCell<Pixels>,
}

/// The lines a paragraph was last broken into, and what for.
#[derive(Debug)]
pub(crate) struct BrokenLines {
    space: InlineSpace,
    width: Option<Pixels>,
    atoms: Vec<AtomSize>,
    lines: SmallVec<[Line; 2]>,
}

/// A paragraph's text, shaped, with the places it may break.
#[derive(Debug, Default)]
pub(crate) struct ShapedInline {
    cells: Vec<Cell>,
    segments: Vec<Segment>,
    hyphens: Vec<(FontId, Pixels, Arc<LineLayout>)>,
    ellipsis: Option<Arc<LineLayout>>,
    /// Some glyphs come from a font their text does not name.
    has_fallback: bool,
    /// Some text has [`TextWrap::break_spaces`].
    break_spaces: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    start: usize,
    end: usize,
    /// Where the content ends, the spaces that hang past it left out.
    content: Pixels,
    hyphen: bool,
    /// It ends in a forced break, or the paragraph ends with it.
    hard: bool,
    /// The first cell the ellipsis replaces.
    cut: Option<usize>,
}

/// One visual line, from the paragraph's top.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct InlineLine {
    pub top: Pixels,
    pub height: Pixels,
    pub baseline: Pixels,
    /// Where its content starts and ends, with the ellipsis, without the spaces that hang past it.
    pub left: Pixels,
    pub right: Pixels,
    first_cell: u32,
    end_cell: u32,
    /// `text-align: justify` spread its content.
    pub justified: bool,
}

/// How far the content of a line is painted from its places, around the texts that change in it.
#[derive(Debug)]
pub(crate) struct LineShift {
    pub line: usize,
    /// For each such text, its cells and the shifts of what is before and after it.
    pub texts: SmallVec<[(Range<usize>, [Pixels; 2]); 1]>,
}

impl LineShift {
    fn at(&self, cell: usize) -> Pixels {
        let after = self.texts.iter().rev().find(|(text, _)| cell >= text.end);
        match (after, self.texts.first()) {
            (Some((_, [_, end])), _) => *end,
            (None, Some((_, [start, _]))) => *start,
            (None, None) => px(0.),
        }
    }
}

/// The part of a text one line holds.
#[derive(Clone, Debug)]
pub(crate) struct TextFragment {
    /// The bytes of the text item it shows.
    pub range: Range<usize>,
    /// Where [`crate::WrappedLine::paint`] starts, from the paragraph's corner.
    pub origin: Point<Pixels>,
    glyphs: FragmentGlyphs,
    /// [`InlineLayout::line`], once something asked for it.
    line: OnceCell<Arc<WrappedLineLayout>>,
    /// Its font's box.
    pub bounds: Bounds<Pixels>,
    /// As wide as `bounds` and as tall as the line.
    pub row: Bounds<Pixels>,
}

/// Which of the paragraph's glyphs a fragment shows.
#[derive(Clone, Debug, Default)]
struct FragmentGlyphs {
    segment: u32,
    cells: Range<usize>,
    /// The bytes of the paragraph's text they stand for.
    bytes: Range<usize>,
    width: Pixels,
    /// How far justification moved each cell, once it moved one.
    shifts: SmallVec<[Pixels; 0]>,
    leading: LineLeading,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct InlineLayout {
    shaped: Option<Rc<ShapedInline>>,
    /// See [`InlineContent::carried`].
    carried: usize,
    pub size: Size<Pixels>,
    /// The width of the widest line, which may be past `size`.
    pub content_width: Pixels,
    pub lines: SmallVec<[InlineLine; 2]>,
    /// By text item.
    pub texts: Vec<SmallVec<[TextFragment; 1]>>,
    /// The border boxes of each inline box's fragments, by box.
    pub boxes: Vec<SmallVec<[Bounds<Pixels>; 1]>>,
    /// The border boxes of the atomic boxes, in order.
    pub atoms: Vec<Bounds<Pixels>>,
    /// The atoms an ellipsis took the place of.
    pub cut_atoms: SmallVec<[usize; 2]>,
    /// The atoms past the line clamp.
    pub clamped_atoms: Range<usize>,
    pub breaks: Vec<Bounds<Pixels>>,
    pub out_of_flow: Vec<Point<Pixels>>,
    /// Each with its line.
    pub ellipses: SmallVec<[(Point<Pixels>, Arc<WrappedLineLayout>, usize); 1]>,
}

impl InlineLayout {
    /// What fragment `ix` of a text is painted from. Cut out of the paragraph's glyphs when it is
    /// first asked for: most of a long page is laid out and never painted.
    pub(crate) fn line(&self, text: usize, ix: usize) -> Arc<WrappedLineLayout> {
        let fragment = &self.texts[text][ix];
        let cut = || match &self.shaped {
            Some(shaped) => fragment.glyphs.cut(shaped),
            None => Arc::default(),
        };
        fragment.line.get_or_init(cut).clone()
    }

    /// A height that no font box in fragment `ix` of a text is above.
    pub(crate) fn tallest_font_box(
        &self,
        text: usize,
        ix: usize,
        text_system: &WindowTextSystem,
    ) -> Pixels {
        let tallest = |layout: &LineLayout| {
            layout.runs.iter().fold(px(0.), |tallest, run| {
                let font = text_system.bounding_box(run.font_id, run.font_size);
                tallest.max(font.size.height)
            })
        };
        let fragment = &self.texts[text][ix];
        match &self.shaped {
            Some(shaped) if !fragment.glyphs.cells.is_empty() => {
                let segment = &shaped.segments[fragment.glyphs.segment as usize];
                *segment.tallest.get_or_init(|| tallest(&segment.layout))
            }
            // A hyphen is no part of a segment.
            _ => (fragment.line.get()).map_or(px(0.), |line| tallest(&line.unwrapped_layout)),
        }
    }

    /// The line that holds the whole text, and its cells there.
    pub(crate) fn only_line(&self, text: usize) -> Option<(usize, Range<usize>)> {
        let [fragment] = self.texts.get(text)?.as_slice() else {
            return None;
        };
        let cells = fragment.glyphs.cells.clone();
        let line = self
            .lines
            .partition_point(|line| line.end_cell as usize <= cells.start);
        (line < self.lines.len()).then_some((line, cells))
    }

    /// Reports what `shifts`, sorted by line, move: the fragment of a text or of an inline box, or an
    /// atom, and by how much its left and its right edge.
    pub(crate) fn for_shifted(
        &self,
        shifts: &[LineShift],
        mut moved: impl FnMut(crate::elements::InlineNode, usize, [Pixels; 2]),
    ) {
        use crate::elements::InlineNode;
        let (Some(shaped), Some(last)) = (&self.shaped, shifts.last()) else {
            return;
        };
        let mut open: SmallVec<[usize; 8]> = (1..=self.carried).collect();
        let mut placed = vec![0; self.boxes.len()];
        let mut atom = 0;
        for (ix, line) in self.lines.iter().enumerate().take(last.line + 1) {
            let shift = shifts.iter().find(|shift| shift.line == ix);
            let at = |cell: usize| shift.map_or(px(0.), |shift| shift.at(cell));
            let (first, end) = (line.first_cell as usize, line.end_cell as usize);
            let mut lefts: SmallVec<[(usize, Pixels); 8]> =
                open.iter().map(|&b| (b, at(first))).collect();
            let mut close = |b: usize, left: Pixels, right: Pixels| {
                if shift.is_some() {
                    moved(InlineNode::Box(b), placed[b], [left, right]);
                }
                placed[b] += 1;
            };
            for cell in first..end {
                match shaped.cells[cell].kind {
                    CellKind::Open(b) => {
                        open.push(b as usize);
                        lefts.push((b as usize, at(cell)));
                    }
                    CellKind::Close(b) => {
                        open.pop();
                        if let Some(at_left) = lefts.iter().rposition(|(o, _)| *o == b as usize) {
                            let (b, left) = lefts.remove(at_left);
                            close(b, left, at(cell));
                        }
                    }
                    _ => {}
                }
            }
            for (b, left) in lefts {
                close(b, left, at(end));
            }
            for cell in first..end {
                if shaped.cells[cell].kind == CellKind::Atom {
                    if shift.is_some() {
                        moved(InlineNode::Atom(atom), 0, [at(cell); 2]);
                    }
                    atom += 1;
                }
            }
            if shift.is_none() {
                continue;
            }
            for (text, fragments) in self.texts.iter().enumerate() {
                let mut on_line = false;
                for (ix, fragment) in fragments.iter().enumerate() {
                    let cells = &fragment.glyphs.cells;
                    // A hyphen has no cells and stands after the fragment it ends.
                    let by = if cells.is_empty() {
                        at(end)
                    } else {
                        on_line = (first..end).contains(&cells.start);
                        at(cells.start)
                    };
                    if on_line {
                        moved(InlineNode::Text(text), ix, [by; 2]);
                    }
                }
            }
        }
    }
}

/// An inline box's edges at one width of the paragraph.
#[derive(Clone, Copy, Debug, Default)]
struct BoxEdges {
    margin: Edges<Pixels>,
    border: Edges<Pixels>,
    padding: Edges<Pixels>,
    offset: Point<Pixels>,
    /// How far its baseline sits above that of its aligned subtree.
    raise: Pixels,
    /// The box whose `top` or `bottom` alignment moves it, itself included.
    aligned: Option<usize>,
}

impl BoxEdges {
    fn before(&self) -> Pixels {
        self.margin.left + self.border.left + self.padding.left
    }
    fn after(&self) -> Pixels {
        self.margin.right + self.border.right + self.padding.right
    }
}

/// Rounding in a sum of advances is not a reason to break a line.
const SLACK: Pixels = px(0.01);

fn has_rtl(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(ch,
            '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'
            | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
    })
}

struct PendingSegment {
    range: Range<usize>,
    font_size: Pixels,
    rules: TextWrap,
    runs: SmallVec<[FontRun; 4]>,
    /// Items without a width of their own inside the segment, with their byte.
    inside: SmallVec<[(usize, CellKind, u32); 4]>,
}

struct Shaper<'a> {
    content: &'a InlineContent,
    text_system: &'a WindowTextSystem,
    text_items: Vec<(Range<usize>, u32)>,
    out: ShapedInline,
    pending: Option<PendingSegment>,
}

impl Shaper<'_> {
    fn push_cell(&mut self, kind: CellKind, item: u32, index: usize, ch: char, width: Pixels) {
        self.out.cells.push(Cell {
            kind,
            item,
            index: index as u32,
            ch,
            width,
            opportunity: None,
        });
    }

    fn flush(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let text = &self.content.text[pending.range.clone()];
        let layout =
            self.text_system
                .layout_segment(text, pending.font_size, &pending.runs, pending.rules);
        let segment = self.out.segments.len() as u32;
        let start = pending.range.start;
        let mut inside = pending.inside.iter().peekable();
        let mut glyphs = layout
            .runs
            .iter()
            .enumerate()
            .flat_map(|(run_ix, run)| {
                run.glyphs
                    .iter()
                    .enumerate()
                    .map(move |(glyph_ix, glyph)| (run_ix, glyph_ix, glyph))
            })
            .peekable();
        let first_x = glyphs
            .peek()
            .map_or(px(0.), |(_, _, glyph)| glyph.position.x);
        let mut x = first_x;
        let mut owner = self
            .text_items
            .partition_point(|(range, _)| range.end <= start);
        let mut ordered = true;
        let mut furthest = start;
        self.out.cells.reserve(text.len() + pending.inside.len());
        while let Some((run, glyph_ix, glyph)) = glyphs.next() {
            while glyphs
                .next_if(|(_, _, next)| next.index == glyph.index)
                .is_some()
            {}
            let next_x = glyphs
                .peek()
                .map_or(layout.width, |(_, _, next)| next.position.x);
            let index = start + glyph.index;
            ordered &= index >= furthest;
            furthest = furthest.max(index);
            while let Some((_, kind, item)) = inside.next_if(|(at, ..)| *at <= index) {
                self.push_cell(*kind, *item, index, '\0', px(0.));
            }
            let covers = |ix: usize| {
                self.text_items
                    .get(ix)
                    .is_some_and(|(range, _)| range.contains(&index))
            };
            if !covers(owner) {
                owner = self
                    .text_items
                    .partition_point(|(range, _)| range.end <= index);
            }
            let Some(&(_, item)) = self.text_items.get(owner) else {
                continue;
            };
            let ch = self.content.text[index..].chars().next().unwrap_or(' ');
            self.push_cell(
                CellKind::Glyphs {
                    segment,
                    run: run as u32,
                    glyph: glyph_ix as u32,
                },
                item,
                index,
                ch,
                next_x - x,
            );
            x = next_x;
        }
        for (at, kind, item) in inside {
            self.push_cell(*kind, *item, *at, '\0', px(0.));
        }
        self.out.has_fallback |= layout.runs.iter().any(|run| run.fallback.is_some());
        self.out.segments.push(Segment {
            start,
            ordered,
            mixed: layout.has_mixed_runs(),
            tallest: OnceCell::new(),
            layout,
        });
    }

    fn weightless(&mut self, kind: CellKind, item: u32, index: usize) {
        match &mut self.pending {
            Some(pending) if !has_rtl(&self.content.text[pending.range.clone()]) => {
                pending.inside.push((index, kind, item));
            }
            _ => {
                self.flush();
                self.push_cell(kind, item, index, '\0', px(0.));
            }
        }
    }

    fn text(&mut self, item: u32, text: &InlineTextStyle) {
        let font_size = self.content.boxes[text.parent].strut.font_size;
        let mut runs = text.runs.iter().copied();
        let mut run = runs.next();
        let mut at = text.range.start;
        while at < text.range.end {
            let rest = &self.content.text[at..text.range.end];
            let line = rest.find('\n').map_or(text.range.end, |ix| at + ix);
            if line > at {
                // Nothing is shaped across two fonts, and a text apart keeps its glyphs when only the
                // other one changes.
                let joins = self.pending.as_ref().is_some_and(|pending| {
                    pending.range.end == at
                        && pending.font_size == font_size
                        && pending.runs.last().map(|run| run.font_id) == run.map(|run| run.font_id)
                        && same_shaping(pending.rules, text.rules)
                        && !has_rtl(&self.content.text[at..line])
                });
                if !joins {
                    self.flush();
                }
                let pending = self.pending.get_or_insert_with(|| PendingSegment {
                    range: at..at,
                    font_size,
                    rules: text.rules,
                    runs: SmallVec::new(),
                    inside: SmallVec::new(),
                });
                pending.range.end = line;
                let mut needed = line - at;
                while needed > 0 {
                    let Some(current) = run.as_mut() else { break };
                    let len = current.len.min(needed);
                    match pending.runs.last_mut() {
                        Some(last)
                            if last.font_id == current.font_id
                                && last.tracking == current.tracking
                                && last.word_spacing == current.word_spacing =>
                        {
                            last.len += len;
                        }
                        _ => pending.runs.push(FontRun { len, ..*current }),
                    }
                    needed -= len;
                    current.len -= len;
                    if current.len == 0 {
                        run = runs.next();
                    }
                }
            }
            at = line;
            if at < text.range.end {
                self.flush();
                self.push_cell(CellKind::Newline, item, at, '\n', px(0.));
                at += 1;
                if let Some(current) = run.as_mut() {
                    current.len -= 1;
                    if current.len == 0 {
                        run = runs.next();
                    }
                }
            }
        }
    }
}

/// Whether two texts of one size may be shaped as one.
fn same_shaping(a: TextWrap, b: TextWrap) -> bool {
    a.tab_size == b.tab_size && a.font_size_adjust == b.font_size_adjust && a.line_box == b.line_box
}

impl InlineContent {
    pub(crate) fn text_items(&self) -> impl Iterator<Item = &InlineTextStyle> {
        self.items.iter().filter_map(|item| match item {
            InlineItemStyle::Text(text) => Some(text),
            _ => None,
        })
    }

    /// The innermost box from `parent` out that contains absolutely positioned boxes.
    pub(crate) fn positioned_box(&self, parent: usize) -> Option<usize> {
        let mut ix = parent;
        while ix != 0 {
            if self.boxes[ix].positioned {
                return Some(ix);
            }
            ix = self.boxes[ix].parent;
        }
        None
    }

    fn rules_of(&self, cell: &Cell) -> (bool, &TextWrap) {
        match &self.items[cell.item as usize] {
            InlineItemStyle::Text(text) => (self.boxes[text.parent].nowrap, &text.rules),
            InlineItemStyle::Atom { parent, .. }
            | InlineItemStyle::Break { parent }
            | InlineItemStyle::OutOfFlow { parent, .. } => {
                (self.boxes[*parent].nowrap, &self.rules)
            }
            InlineItemStyle::Open(ix) | InlineItemStyle::Close(ix) => {
                (self.boxes[*ix].nowrap, &self.rules)
            }
        }
    }

    pub(crate) fn shape(&self, text_system: &WindowTextSystem) -> ShapedInline {
        let mut shaper = Shaper {
            content: self,
            text_system,
            text_items: self
                .items
                .iter()
                .enumerate()
                .filter_map(|(ix, item)| match item {
                    InlineItemStyle::Text(text) if !text.range.is_empty() => {
                        Some((text.range.clone(), ix as u32))
                    }
                    _ => None,
                })
                .collect(),
            out: ShapedInline::default(),
            pending: None,
        };
        let mut at = 0;
        for (ix, item) in self.items.iter().enumerate() {
            let ix = ix as u32;
            match item {
                InlineItemStyle::Text(text) => {
                    shaper.text(ix, text);
                    at = text.range.end;
                }
                InlineItemStyle::Open(b) | InlineItemStyle::Close(b) => {
                    let kind = match item {
                        InlineItemStyle::Open(_) => CellKind::Open(*b as u32),
                        _ => CellKind::Close(*b as u32),
                    };
                    if self.boxes[*b].has_inline_edges() {
                        shaper.flush();
                        shaper.push_cell(kind, ix, at, '\0', px(0.));
                    } else {
                        shaper.weightless(kind, ix, at);
                    }
                }
                InlineItemStyle::OutOfFlow { .. } => {
                    shaper.weightless(CellKind::OutOfFlow, ix, at);
                }
                InlineItemStyle::Atom { .. } => {
                    shaper.flush();
                    shaper.push_cell(CellKind::Atom, ix, at, '\u{fffc}', px(0.));
                    at += '\u{fffc}'.len_utf8();
                }
                InlineItemStyle::Break { .. } => {
                    shaper.flush();
                    shaper.push_cell(CellKind::Newline, ix, at, '\n', px(0.));
                    at += 1;
                }
            }
        }
        shaper.flush();
        let mut out = shaper.out;
        out.break_spaces = self.text_items().any(|text| text.rules.break_spaces);
        self.mark_opportunities(&mut out);
        let run = |strut: &Strut, len| FontRun {
            len,
            font_id: strut.font_id,
            tracking: px(0.),
            word_spacing: px(0.),
        };
        if self.text.contains('\u{ad}') {
            for text in self.text_items() {
                let strut = &self.boxes[text.parent].strut;
                let known = |(font, size, _): &(FontId, Pixels, _)| {
                    *font == strut.font_id && *size == strut.font_size
                };
                if !out.hyphens.iter().any(known) {
                    let layout = text_system.layout_segment(
                        "-",
                        strut.font_size,
                        &[run(strut, 1)],
                        text.rules,
                    );
                    out.hyphens.push((strut.font_id, strut.font_size, layout));
                }
            }
        }
        if let Some(mark) = &self.ellipsis {
            let strut = &self.boxes[0].strut;
            out.ellipsis = Some(text_system.layout_segment(
                mark,
                strut.font_size,
                &[run(strut, mark.len())],
                self.rules,
            ));
        }
        out
    }

    /// A line may break where Unicode line breaking allows it over the whole paragraph, an atom being
    /// U+FFFC. What stands before the break decides whether its `white-space` lets it.
    fn mark_opportunities(&self, out: &mut ShapedInline) {
        type Rules = (crate::WordBreak, crate::Hyphens);
        // By byte of the text, whether a line may break before it.
        let mut sets: SmallVec<[(Rules, Vec<bool>); 1]> = SmallVec::new();
        let mut starts = vec![false; self.text.len() + 1];
        for cell in &out.cells {
            if matches!(cell.kind, CellKind::Glyphs { .. } | CellKind::Atom) {
                starts[cell.index as usize] = true;
            }
        }
        let mut previous: Option<Cell> = None;
        let mut seen_content = false;
        for ix in 0..out.cells.len() {
            let cell = out.cells[ix];
            match cell.kind {
                CellKind::Newline => {
                    previous = None;
                    seen_content = false;
                    continue;
                }
                CellKind::Glyphs { .. } | CellKind::Atom => {}
                _ => continue,
            }
            if cell.ch == ' ' {
                previous = Some(cell);
                continue;
            }
            if let Some(before) = previous.filter(|_| seen_content) {
                let (nowrap, rules) = self.rules_of(&before);
                if !nowrap {
                    let key = (rules.word_break, rules.hyphens);
                    let set = match sets.iter().position(|(rules, _)| *rules == key) {
                        Some(set) => set,
                        None => {
                            let mut breaks = vec![false; self.text.len() + 1];
                            for ix in css_break_indices(&self.text, *rules) {
                                breaks[ix] = starts[ix];
                            }
                            sets.push((key, breaks));
                            sets.len() - 1
                        }
                    };
                    let breaks = &sets[set].1;
                    // Right-to-left cells come in visual order: what counts is a break between the two.
                    let (own, other) = (cell.index as usize, before.index as usize);
                    if breaks[own.min(other) + 1..=own.max(other)].contains(&true) {
                        let at = breaks[..=own].iter().rposition(|at| *at).unwrap_or(0);
                        out.cells[ix].opportunity = Some(self.text[..at].ends_with('\u{ad}'));
                    }
                }
            }
            seen_content = true;
            previous = Some(cell);
        }
    }

    fn edges(&self, width: Option<Pixels>) -> Vec<BoxEdges> {
        let basis = width.unwrap_or_default();
        let rem = self.rem_size;
        let margin = |length: crate::Length| match length {
            crate::Length::Definite(length) => length.to_pixels(basis.into(), rem),
            _ => px(0.),
        };
        let inset = |start: crate::Length, end: crate::Length, basis: Pixels| match (start, end) {
            (crate::Length::Definite(start), _) => start.to_pixels(basis.into(), rem),
            (_, crate::Length::Definite(end)) => -end.to_pixels(basis.into(), rem),
            _ => px(0.),
        };
        let mut out: Vec<BoxEdges> = Vec::with_capacity(self.boxes.len());
        for (ix, b) in self.boxes.iter().enumerate() {
            let mut edges = BoxEdges {
                margin: b.margin.map(|length| margin(*length)),
                border: b.border,
                padding: b.padding.map(|length| length.to_pixels(basis.into(), rem)),
                ..Default::default()
            };
            if ix > 0 {
                let parent = out[b.parent];
                edges.offset = parent.offset
                    + point(
                        inset(b.inset.left, b.inset.right, basis),
                        // A percentage of a height that follows from the lines is nothing.
                        inset(b.inset.top, b.inset.bottom, px(0.)),
                    );
                match b.align {
                    VnInlineAlign::Baseline(shift) => {
                        let (above, below) = b.strut.extent();
                        edges.raise =
                            parent.raise + top_above_baseline(shift, above, above + below) - above;
                        edges.aligned = parent.aligned;
                    }
                    VnInlineAlign::Top | VnInlineAlign::Bottom => edges.aligned = Some(ix),
                }
            }
            out.push(edges);
        }
        out
    }

    fn hyphen_of<'a>(&self, shaped: &'a ShapedInline, cell: &Cell) -> Option<&'a Arc<LineLayout>> {
        let InlineItemStyle::Text(text) = &self.items[cell.item as usize] else {
            return None;
        };
        let strut = &self.boxes[text.parent].strut;
        shaped
            .hyphens
            .iter()
            .find(|(font, size, _)| *font == strut.font_id && *size == strut.font_size)
            .map(|(_, _, layout)| layout)
    }

    /// The line that starts at `start`, in `space`.
    #[allow(clippy::too_many_arguments)]
    fn fit_line(
        &self,
        shaped: &ShapedInline,
        edges: &[BoxEdges],
        atoms: &[AtomSize],
        atom: &mut usize,
        start: usize,
        indent: Pixels,
        open: &mut SmallVec<[usize; 8]>,
        space: InlineSpace,
    ) -> Line {
        let cells = &shaped.cells;
        let available = match space {
            InlineSpace::Definite(width) => width + SLACK,
            _ => Pixels::MAX,
        };
        let cloned = |open: &[usize], side: fn(&BoxEdges) -> Pixels| {
            open.iter()
                .filter(|ix| self.boxes[**ix].clone)
                .fold(px(0.), |sum, ix| sum + side(&edges[*ix]))
        };
        let mut x = indent + cloned(open, BoxEdges::before);
        let mut content = x;
        let mut reserved = cloned(open, BoxEdges::after);
        let mut candidate: Option<Line> = None;
        let mut hanging = false;
        let mut has_content = false;
        let mut overflowing = false;
        let mut previous = '\0';
        let entry = (*atom, open.clone());
        let line_to = |ix: usize, content: Pixels, hyphen: bool| {
            // An inline box that starts at the break starts on the next line.
            let mut end = ix;
            while end > start && matches!(cells[end - 1].kind, CellKind::Open(_)) {
                end -= 1;
            }
            Line {
                start,
                end,
                content,
                hyphen,
                hard: false,
                cut: None,
            }
        };
        let mut found = None;
        for ix in start..cells.len() {
            let cell = &cells[ix];
            let opportunity = cell.opportunity.or_else(|| {
                (space == InlineSpace::MinContent
                    && has_content
                    && cell.ch != ' '
                    && matches!(cell.kind, CellKind::Glyphs { .. })
                    && !joins_cluster(previous, cell.ch)
                    && matches!(self.rules_of(cell), (false, rules) if rules.min_content_breaks_words()))
                .then_some(false)
            });
            if let Some(hyphen) = opportunity
                && has_content
            {
                let end = if hyphen {
                    content
                        + self
                            .hyphen_of(shaped, &cells[ix - 1])
                            .map_or(px(0.), |hyphen| hyphen.width)
                } else {
                    content
                };
                let line = line_to(ix, end, hyphen);
                if overflowing || space == InlineSpace::MinContent {
                    found = Some(line);
                    break;
                }
                if !hyphen || end + reserved <= available {
                    candidate = Some(line);
                }
            }
            let mut check = |x: Pixels, breakable: &dyn Fn() -> bool, reserved: Pixels| {
                if x + reserved <= available {
                    return None;
                }
                if candidate.is_some() {
                    return candidate;
                }
                if has_content && breakable() {
                    return Some(line_to(ix, content, false));
                }
                overflowing = true;
                None
            };
            match cell.kind {
                CellKind::Newline => {
                    found = Some(Line {
                        start,
                        end: ix + 1,
                        content,
                        hyphen: false,
                        hard: true,
                        cut: None,
                    });
                    break;
                }
                CellKind::Open(b) => {
                    let b = b as usize;
                    x += edges[b].before();
                    open.push(b);
                    if self.boxes[b].clone {
                        reserved += edges[b].after();
                    }
                }
                CellKind::Close(b) => {
                    let b = b as usize;
                    open.pop();
                    if self.boxes[b].clone {
                        reserved -= edges[b].after();
                    }
                    x += edges[b].after();
                    if !hanging && edges[b].after() != px(0.) {
                        if let Some(line) = check(x, &|| false, reserved) {
                            found = Some(line);
                            break;
                        }
                        content = x;
                    }
                }
                CellKind::OutOfFlow => {}
                CellKind::Glyphs { .. } if cell.ch == ' ' => {
                    x += cell.width;
                    if shaped.break_spaces && self.rules_of(cell).1.break_spaces {
                        content = x;
                    }
                    hanging = true;
                    previous = ' ';
                }
                CellKind::Glyphs { .. } | CellKind::Atom => {
                    let width = if cell.kind == CellKind::Atom {
                        atoms.get(*atom).map_or(px(0.), |atom| atom.size.width)
                    } else {
                        cell.width
                    };
                    let breakable = || {
                        let (nowrap, rules) = self.rules_of(cell);
                        cell.kind != CellKind::Atom
                            && !nowrap
                            && rules.breaks_words()
                            && !joins_cluster(previous, cell.ch)
                    };
                    if let Some(line) = check(x + width, &breakable, reserved) {
                        found = Some(line);
                        break;
                    }
                    if cell.kind == CellKind::Atom {
                        *atom += 1;
                    }
                    x += width;
                    content = x;
                    hanging = false;
                    has_content = true;
                    previous = cell.ch;
                }
            }
        }
        let Some(line) = found else {
            return Line {
                start,
                end: cells.len(),
                content,
                hyphen: false,
                hard: true,
                cut: None,
            };
        };
        // The scan may have gone past the break it settled on.
        (*atom, *open) = entry;
        for cell in &cells[line.start..line.end] {
            match cell.kind {
                CellKind::Open(b) => open.push(b as usize),
                CellKind::Close(_) => {
                    open.pop();
                }
                CellKind::Atom => *atom += 1,
                _ => {}
            }
        }
        line
    }

    fn break_lines(
        &self,
        shaped: &ShapedInline,
        edges: &[BoxEdges],
        atoms: &[AtomSize],
        space: InlineSpace,
        indent: Pixels,
    ) -> SmallVec<[Line; 2]> {
        let mut lines: SmallVec<[Line; 2]> = SmallVec::new();
        let mut open = (1..=self.carried).collect();
        let mut atom = 0;
        let mut start = 0;
        while start < shaped.cells.len() {
            let indent = if lines.is_empty() { indent } else { px(0.) };
            let mut line = self.fit_line(
                shaped, edges, atoms, &mut atom, start, indent, &mut open, space,
            );
            line.end = line.end.max(start + 1);
            start = line.end;
            lines.push(line);
        }
        lines
    }

    fn ends_empty(&self, shaped: &ShapedInline, line: &Line) -> bool {
        shaped.cells[line.start..line.end]
            .iter()
            .all(|cell| match cell.kind {
                CellKind::Open(b) | CellKind::Close(b) => {
                    !self.boxes[b as usize].has_inline_edges()
                }
                CellKind::OutOfFlow => true,
                _ => false,
            })
    }

    /// Lays the paragraph out in `space`. Without `detail` only its size and lines are filled in.
    pub(crate) fn layout(
        &self,
        shaped: &Rc<ShapedInline>,
        atoms: &[AtomSize],
        space: InlineSpace,
        known_width: Option<Pixels>,
        detail: bool,
        broken: &mut Option<BrokenLines>,
    ) -> InlineLayout {
        let width = known_width.or(match space {
            InlineSpace::Definite(width) => Some(width),
            _ => None,
        });
        let edges = self.edges(width);
        let indent = self
            .indent
            .to_pixels(width.unwrap_or_default().into(), self.rem_size);
        let known = broken.take().filter(|broken| {
            broken.space == space && broken.width == width && broken.atoms == atoms
        });
        let reused = known.is_some();
        let mut lines = match known {
            Some(broken) => broken.lines,
            None => self.break_lines(shaped, &edges, atoms, space, indent),
        };
        if !reused
            && self.rules.balance
            && self.max_lines.is_none()
            && (2..=6).contains(&lines.len())
            && let InlineSpace::Definite(full) = space
        {
            let widest = |lines: &[Line]| {
                lines
                    .iter()
                    .fold(px(0.), |widest: Pixels, line| widest.max(line.content))
            };
            let (mut low, mut high) = (px(0.), full);
            while high - low > px(0.25) {
                let mid = (low + high) / 2.;
                let trial =
                    self.break_lines(shaped, &edges, atoms, InlineSpace::Definite(mid), indent);
                if trial.len() == lines.len() && widest(&trial) <= mid + SLACK {
                    lines = trial;
                    high = mid;
                } else {
                    low = mid;
                }
            }
        }
        if !detail {
            *broken = Some(BrokenLines {
                space,
                width,
                atoms: atoms.to_vec(),
                lines: lines.clone(),
            });
        }
        let wrapped = lines.iter().any(|line| !line.hard);
        let clamped: SmallVec<[Line; 2]> = match self.max_lines {
            Some(max) if detail && !atoms.is_empty() => lines.iter().skip(max).copied().collect(),
            _ => SmallVec::new(),
        };
        if let (Some(mark), Some(width)) = (&shaped.ellipsis, width) {
            self.cut_lines(shaped, &edges, atoms, &mut lines, width, indent, mark.width);
        } else if let Some(max) = self.max_lines {
            lines.truncate(max);
        }

        let content_width = lines
            .iter()
            .fold(px(0.), |widest: Pixels, line| widest.max(line.content));
        let own_width = match space {
            InlineSpace::Definite(width) if wrapped => content_width.ceil().max(width),
            _ => content_width.ceil(),
        };
        let mut out = InlineLayout {
            shaped: Some(shaped.clone()),
            carried: self.carried,
            content_width,
            size: size(known_width.unwrap_or(own_width), px(0.)),
            ..Default::default()
        };
        Placer {
            content: self,
            shaped,
            edges: &edges,
            atoms,
            width: known_width.unwrap_or(own_width),
            indent,
            detail,
            open: (1..=self.carried).collect(),
            atom: 0,
            text_ix: if detail { self.text_ix() } else { Vec::new() },
            trim_above: self.trim.above,
            out: &mut out,
        }
        .place(&lines, &clamped);
        out
    }

    /// The index among the texts of each item that is one.
    fn text_ix(&self) -> Vec<u32> {
        let mut texts = 0;
        self.items
            .iter()
            .map(|item| {
                let ix = texts;
                texts += u32::from(matches!(item, InlineItemStyle::Text(_)));
                ix
            })
            .collect()
    }

    /// `text-overflow` and `line-clamp`: ends the lines that lose content where the ellipsis fits.
    #[allow(clippy::too_many_arguments)]
    fn cut_lines(
        &self,
        shaped: &ShapedInline,
        edges: &[BoxEdges],
        atoms: &[AtomSize],
        lines: &mut SmallVec<[Line; 2]>,
        width: Pixels,
        indent: Pixels,
        mark: Pixels,
    ) {
        let clamped = self.max_lines.filter(|max| {
            lines.len() > *max
                && !lines[*max..]
                    .iter()
                    .all(|line| self.ends_empty(shaped, line))
        });
        if let Some(max) = self.max_lines {
            lines.truncate(max);
        }
        let mut atom = 0;
        for (ix, line) in lines.iter_mut().enumerate() {
            let cells = &shaped.cells[line.start..line.end];
            let cut = clamped.is_some_and(|max| ix + 1 == max)
                || (self.cuts_overflow && line.content > width + SLACK);
            if cut {
                let limit = (width - mark).max(px(0.)) + SLACK;
                let mut x = if ix == 0 { indent } else { px(0.) };
                let mut end = None;
                let mut atom = atom;
                for (offset, cell) in cells.iter().enumerate() {
                    let advance = match cell.kind {
                        CellKind::Glyphs { .. } => cell.width,
                        CellKind::Open(b) => edges[b as usize].before(),
                        CellKind::Close(b) => edges[b as usize].after(),
                        CellKind::Atom => {
                            atom += 1;
                            atoms.get(atom - 1).map_or(px(0.), |atom| atom.size.width)
                        }
                        _ => px(0.),
                    };
                    let shown = matches!(cell.kind, CellKind::Glyphs { .. } | CellKind::Atom);
                    if shown && x + advance > limit {
                        end = Some(line.start + offset);
                        break;
                    }
                    if cell.kind == CellKind::Newline {
                        end = Some(line.start + offset);
                        break;
                    }
                    x += advance;
                }
                line.cut = Some(end.unwrap_or(line.end));
                line.content = x + mark;
                line.hyphen = false;
            }
            atom += cells
                .iter()
                .filter(|cell| cell.kind == CellKind::Atom)
                .count();
        }
    }
}

/// Stacks broken lines into line boxes and places what they hold.
struct Placer<'a> {
    content: &'a InlineContent,
    shaped: &'a ShapedInline,
    edges: &'a [BoxEdges],
    atoms: &'a [AtomSize],
    width: Pixels,
    indent: Pixels,
    detail: bool,
    /// The inline boxes open where the line starts.
    open: SmallVec<[usize; 8]>,
    atom: usize,
    text_ix: Vec<u32>,
    /// [`LineTrim::above`], until a line has taken it.
    trim_above: Option<Pixels>,
    out: &'a mut InlineLayout,
}

/// The extent of what is aligned together in a line, above and below its baseline.
#[derive(Clone, Copy, Debug)]
struct Extent {
    above: Pixels,
    below: Pixels,
}

impl Extent {
    fn grow(&mut self, above: Pixels, below: Pixels) {
        self.above = self.above.max(above);
        self.below = self.below.max(below);
    }
    fn height(&self) -> Pixels {
        self.above + self.below
    }
}

/// A subtree aligned to the line's top or bottom.
struct Aligned {
    /// The inline box at its root, or the atom's number past the boxes.
    key: usize,
    top: bool,
    extent: Extent,
}

impl Placer<'_> {
    /// Places `lines`, and the atoms of the lines a clamp left out under them.
    fn place(&mut self, lines: &[Line], clamped: &[Line]) {
        if self.detail {
            self.prepare_details();
        }
        let mut bottom = px(0.);
        for (ix, line) in lines.iter().enumerate() {
            bottom = self.line(ix, line, bottom);
        }
        let trimmed = match (self.content.trim.below, self.out.lines.last()) {
            (Some(below), Some(last)) => (bottom - last.baseline - below).max(px(0.)),
            _ => px(0.),
        };
        self.out.size.height = (bottom - trimmed).max(px(0.));
        if self.detail {
            let count = |f: fn(&InlineItemStyle) -> bool| {
                self.content.items.iter().filter(|item| f(item)).count()
            };
            let atoms = count(|item| matches!(item, InlineItemStyle::Atom { .. }));
            let breaks = count(|item| matches!(item, InlineItemStyle::Break { .. }));
            let out_of_flow = count(|item| matches!(item, InlineItemStyle::OutOfFlow { .. }));
            let shown_atoms = self.out.atoms.len();
            self.out.clamped_atoms = shown_atoms..atoms;
            if shown_atoms < atoms {
                let shown = std::mem::take(self.out);
                self.prepare_details();
                for (ix, line) in clamped.iter().enumerate() {
                    bottom = self.line(lines.len() + ix, line, bottom);
                }
                let clamped = std::mem::replace(self.out, shown);
                self.out.atoms.extend(clamped.atoms);
            }
            // Everything else past a clamp has no place, and takes none.
            let nowhere = Bounds::new(point(px(0.), self.out.size.height), Size::default());
            self.out.atoms.resize(atoms, nowhere);
            self.out.breaks.resize(breaks, nowhere);
            self.out.out_of_flow.resize(out_of_flow, nowhere.origin);
        }
    }

    fn prepare_details(&mut self) {
        let is_text = |item: &&InlineItemStyle| matches!(item, InlineItemStyle::Text(_));
        let texts = self.content.items.iter().filter(is_text).count();
        self.out.texts = vec![SmallVec::new(); texts];
        self.out.boxes = vec![SmallVec::new(); self.content.boxes.len()];
    }

    fn present(&self, line: &Line) -> SmallVec<[usize; 8]> {
        let mut present = self.open.clone();
        for cell in &self.shaped.cells[line.start..line.end] {
            if let CellKind::Open(b) = cell.kind {
                present.push(b as usize);
            }
        }
        present
    }

    fn atom_extent(&self, align: VnInlineAlign, atom: &AtomSize) -> Extent {
        let height = atom.size.height;
        let above = match align {
            VnInlineAlign::Baseline(shift) => {
                let own = match shift.source {
                    VnBaselineSource::First => atom.first,
                    VnBaselineSource::Last => atom.last.or(atom.first),
                    VnBaselineSource::MarginEdge => None,
                };
                top_above_baseline(shift, own.unwrap_or(height), height)
            }
            _ => height,
        };
        Extent {
            above,
            below: height - above,
        }
    }

    /// Places one line at `top` and returns its bottom.
    fn line(&mut self, line_ix: usize, line: &Line, top: Pixels) -> Pixels {
        let content = self.content;
        let cells = &self.shaped.cells;
        if content.ends_empty(self.shaped, line) {
            for cell in &cells[line.start..line.end] {
                match cell.kind {
                    CellKind::Open(b) => self.open.push(b as usize),
                    CellKind::Close(_) => {
                        self.open.pop();
                    }
                    CellKind::OutOfFlow if self.detail => {
                        self.out.out_of_flow.push(point(px(0.), top));
                    }
                    _ => {}
                }
            }
            return top;
        }

        let (above, below) = content.boxes[0].strut.extent();
        let mut main = Extent { above, below };
        let mut aligned: SmallVec<[Aligned; 2]> = SmallVec::new();
        let root = |key: usize, align: VnInlineAlign| Aligned {
            key,
            top: align == VnInlineAlign::Top,
            extent: Extent {
                above: Pixels::MIN,
                below: Pixels::MIN,
            },
        };
        let mut grow = |main: &mut Extent, group: Option<usize>, above: Pixels, below: Pixels| {
            let extent = match group {
                None => main,
                Some(key) => {
                    let at = aligned.iter().position(|group| group.key == key);
                    let at = at.unwrap_or_else(|| {
                        aligned.push(root(key, content.boxes[key].align));
                        aligned.len() - 1
                    });
                    &mut aligned[at].extent
                }
            };
            extent.grow(above, below);
        };
        let present = self.present(line);
        for &b in &present {
            let (above, below) = content.boxes[b].strut.extent();
            let raise = self.edges[b].raise;
            grow(
                &mut main,
                self.edges[b].aligned,
                above + raise,
                below - raise,
            );
        }
        let shown = line.cut.unwrap_or(line.end);
        let mut atom_ix = self.atom;
        let mut line_atoms: SmallVec<[(usize, Aligned); 1]> = SmallVec::new();
        // Without either, the inline boxes alone decide the height.
        let sized = if self.shaped.has_fallback || !self.atoms.is_empty() {
            &cells[line.start..line.end]
        } else {
            &[]
        };
        for cell in sized {
            match cell.kind {
                CellKind::Glyphs { segment, run, .. } => {
                    let layout = &self.shaped.segments[segment as usize].layout;
                    let run = &layout.runs[run as usize];
                    if run.fallback.is_some()
                        && let InlineItemStyle::Text(text) = &content.items[cell.item as usize]
                    {
                        let strut = &content.boxes[text.parent].strut;
                        let (above, below) =
                            layout.run_extent(run, strut.line_height, strut.rules.leading);
                        let edges = &self.edges[text.parent];
                        grow(
                            &mut main,
                            edges.aligned,
                            above + edges.raise,
                            below - edges.raise,
                        );
                    }
                }
                CellKind::Atom => {
                    let InlineItemStyle::Atom { parent, align } = content.items[cell.item as usize]
                    else {
                        continue;
                    };
                    let extent = self
                        .atom_extent(align, &self.atoms.get(atom_ix).copied().unwrap_or_default());
                    if matches!(align, VnInlineAlign::Baseline(_)) {
                        let edges = &self.edges[parent];
                        grow(
                            &mut main,
                            edges.aligned,
                            extent.above + edges.raise,
                            extent.below - edges.raise,
                        );
                    } else {
                        let mut group = root(content.boxes.len() + atom_ix, align);
                        group.extent = extent;
                        line_atoms.push((atom_ix, group));
                    }
                    atom_ix += 1;
                }
                _ => {}
            }
        }
        aligned.extend(line_atoms.into_iter().map(|(_, group)| group));
        let tallest = |top: bool| {
            aligned
                .iter()
                .filter(|group| group.top == top)
                .fold(px(0.), |tallest: Pixels, group| {
                    tallest.max(group.extent.height())
                })
        };
        let (tops, bottoms) = (tallest(true), tallest(false));
        let hang = |main: &mut Extent| main.below = main.below.max(tops - main.above);
        let rise = |main: &mut Extent| main.above = main.above.max(bottoms - main.below);
        if tops >= bottoms {
            hang(&mut main);
            rise(&mut main);
        } else {
            rise(&mut main);
            hang(&mut main);
        }
        let height = main.height();
        let top = match self.trim_above.take() {
            Some(above) => top - (main.above - above).max(px(0.)),
            None => top,
        };
        let baseline = top + main.above;
        self.out.lines.push(InlineLine {
            top,
            height,
            baseline,
            first_cell: line.start as u32,
            end_cell: line.end as u32,
            ..Default::default()
        });
        if !self.detail {
            for cell in &cells[line.start..line.end] {
                match cell.kind {
                    CellKind::Open(b) => self.open.push(b as usize),
                    CellKind::Close(_) => {
                        self.open.pop();
                    }
                    CellKind::Atom => self.atom += 1,
                    _ => {}
                }
            }
            return top + height;
        }

        let group_baseline = |key: Option<usize>| match key
            .and_then(|key| aligned.iter().find(|group| group.key == key))
        {
            None => baseline,
            Some(group) if group.top => top + group.extent.above,
            Some(group) => top + height - group.extent.below,
        };
        let baseline_of = |b: usize| group_baseline(self.edges[b].aligned) - self.edges[b].raise;

        let indent = if line_ix == 0 { self.indent } else { px(0.) };
        let spare = (self.width - line.content).max(px(0.));
        let mut x = match content.align {
            crate::TextAlign::Center => spare / 2.,
            crate::TextAlign::Right => spare,
            _ => px(0.),
        } + indent;
        let takes_room = |cell: &Cell| {
            cell.ch != ' ' || (self.shaped.break_spaces && content.rules_of(cell).1.break_spaces)
        };
        let last_content = (line.start..shown)
            .rev()
            .find(|ix| match cells[*ix].kind {
                CellKind::Atom => true,
                CellKind::Glyphs { .. } => takes_room(&cells[*ix]),
                _ => false,
            })
            .filter(|_| line.cut.is_none());
        let gaps = if content.align == crate::TextAlign::Justify && !line.hard && line.cut.is_none()
        {
            justification(
                &cells[line.start..line.end],
                last_content.map(|ix| ix - line.start),
            )
        } else {
            SmallVec::new()
        };
        let gap = if gaps.is_empty() {
            px(0.)
        } else {
            spare / gaps.len() as f32
        };
        let (left, justified) = (x, !gaps.is_empty());
        let mut gaps = gaps.into_iter().peekable();

        let frame = |b: usize, left: Pixels, right: Pixels| {
            let edges = &self.edges[b];
            let strut = &content.boxes[b].strut;
            let baseline = baseline_of(b);
            let top = baseline - strut.ascent - edges.padding.top - edges.border.top;
            let bottom = baseline + strut.descent + edges.padding.bottom + edges.border.bottom;
            Bounds::from_corners(point(left, top), point(right.max(left), bottom)) + edges.offset
        };
        let mut starts: SmallVec<[(usize, Pixels); 8]> = SmallVec::new();
        for &b in &self.open {
            let edges = &self.edges[b];
            if content.boxes[b].clone {
                starts.push((b, x + edges.margin.left));
                x += edges.before();
            } else {
                starts.push((b, x));
            }
        }
        let mut fragment: Option<OpenFragment> = None;
        let mut fragments: SmallVec<[OpenFragment; 4]> = SmallVec::new();
        let mut mark_x = None;
        for ix in line.start..line.end {
            let cell = &cells[ix];
            let visible = ix < shown;
            if ix == shown {
                mark_x = Some(x);
            }
            if gaps.next_if(|at| line.start + at + 1 == ix).is_some() {
                x += gap;
                if let Some(fragment) = &mut fragment {
                    fragment.width += gap;
                    fragment.shift += gap;
                    fragment.moved = true;
                }
            }
            match cell.kind {
                CellKind::Glyphs { segment, .. } => {
                    if !visible {
                        x += cell.width;
                        continue;
                    }
                    let hangs = last_content.is_some_and(|last| ix > last) && cell.ch == ' ';
                    let same = fragment.as_ref().is_some_and(|fragment| {
                        fragment.item == cell.item
                            && fragment.segment == segment
                            && fragment.cells.end == ix
                    });
                    if !same {
                        fragments.extend(fragment.take());
                        fragment = Some(OpenFragment {
                            item: cell.item,
                            segment,
                            cells: ix..ix,
                            x,
                            width: px(0.),
                            shift: px(0.),
                            moved: false,
                            shifts: SmallVec::new(),
                        });
                    }
                    if let Some(fragment) = &mut fragment {
                        fragment.cells.end = ix + 1;
                        if fragment.moved || !fragment.shifts.is_empty() {
                            fragment.shifts.resize(ix - fragment.cells.start, px(0.));
                            fragment.shifts.push(fragment.shift);
                        }
                        if !hangs {
                            x += cell.width;
                            fragment.width = x - fragment.x;
                        }
                    }
                }
                CellKind::Open(b) => {
                    let b = b as usize;
                    self.open.push(b);
                    starts.push((b, x + self.edges[b].margin.left));
                    x += self.edges[b].before();
                }
                CellKind::Close(b) => {
                    let b = b as usize;
                    self.open.pop();
                    if let Some(at) = starts.iter().rposition(|(open, _)| *open == b) {
                        let (_, left) = starts.remove(at);
                        let edges = &self.edges[b];
                        let right = x + edges.padding.right + edges.border.right;
                        self.out.boxes[b].push(frame(b, left, right));
                        x += edges.after();
                    }
                }
                CellKind::Atom => {
                    let atom = self.atoms.get(self.atom).copied().unwrap_or_default();
                    self.atom += 1;
                    let InlineItemStyle::Atom { parent, align } = content.items[cell.item as usize]
                    else {
                        continue;
                    };
                    let corner = |x: Pixels, y: Pixels| {
                        point(x + atom.margin.left, y + atom.margin.top) + self.edges[parent].offset
                    };
                    let box_size = size(
                        atom.size.width - atom.margin.left - atom.margin.right,
                        atom.size.height - atom.margin.top - atom.margin.bottom,
                    );
                    if !visible {
                        self.out.cut_atoms.push(self.out.atoms.len());
                    }
                    let extent = self.atom_extent(align, &atom);
                    let y = match align {
                        VnInlineAlign::Baseline(_) => baseline_of(parent) - extent.above,
                        VnInlineAlign::Top => top,
                        VnInlineAlign::Bottom => top + height - atom.size.height,
                    };
                    self.out.atoms.push(Bounds::new(corner(x, y), box_size));
                    x += atom.size.width;
                }
                CellKind::Newline => {
                    if let InlineItemStyle::Break { parent } = content.items[cell.item as usize] {
                        self.out.breaks.push(Bounds {
                            size: size(
                                px(0.),
                                content.boxes[parent].strut.ascent
                                    + content.boxes[parent].strut.descent,
                            ),
                            origin: point(
                                x,
                                baseline_of(parent) - content.boxes[parent].strut.ascent,
                            ) + self.edges[parent].offset,
                        });
                    }
                }
                CellKind::OutOfFlow => {
                    let InlineItemStyle::OutOfFlow {
                        parent,
                        block_level,
                    } = content.items[cell.item as usize]
                    else {
                        continue;
                    };
                    let at = if block_level && last_content.is_some_and(|last| last < ix) {
                        point(px(0.), top + height)
                    } else if block_level {
                        point(px(0.), top)
                    } else {
                        point(x, top)
                    };
                    self.out.out_of_flow.push(at + self.edges[parent].offset);
                }
            }
        }
        fragments.extend(fragment);
        for (b, left) in starts.into_iter().rev() {
            let mut right = x;
            if content.boxes[b].clone {
                let edges = &self.edges[b];
                right += edges.padding.right + edges.border.right;
                x += edges.after();
            }
            self.out.boxes[b].push(frame(b, left, right));
        }
        let mark = self.shaped.ellipsis.as_ref().filter(|_| line.cut.is_some());
        let right = mark.map_or(x, |mark| mark_x.unwrap_or(x) + mark.width);
        if let Some(placed) = self.out.lines.last_mut() {
            (placed.left, placed.right, placed.justified) = (left, right, justified);
        }
        let hyphen_after = line.hyphen.then_some(last_content).flatten();
        for fragment in fragments {
            let InlineItemStyle::Text(text) = &content.items[fragment.item as usize] else {
                continue;
            };
            let strut = &content.boxes[text.parent].strut;
            let baseline = baseline_of(text.parent);
            let offset = self.edges[text.parent].offset;
            let place = |own_baseline: Pixels,
                         x: Pixels,
                         width: Pixels,
                         range: Range<usize>,
                         glyphs: FragmentGlyphs,
                         line: OnceCell<Arc<WrappedLineLayout>>| {
                TextFragment {
                    range,
                    origin: point(x, baseline - own_baseline) + offset,
                    glyphs,
                    line,
                    bounds: Bounds::new(
                        point(x, baseline - strut.ascent) + offset,
                        size(width, strut.ascent + strut.descent),
                    ),
                    row: Bounds::new(point(x, top) + offset, size(width, height)),
                }
            };
            let own_baseline = |layout: &LineLayout| {
                layout
                    .visual_lines(&[], strut.line_height, strut.rules.leading)
                    .get(0)
                    .baseline
            };
            let bytes = fragment.bytes(self.shaped, text);
            let range = bytes.start - text.range.start..bytes.end - text.range.start;
            let end = range.end;
            let ix = self.text_ix[fragment.item as usize] as usize;
            let hyphen = hyphen_after
                .filter(|at| fragment.cells.contains(at))
                .and_then(|_| content.hyphen_of(self.shaped, &cells[fragment.cells.start]));
            let (x, width) = (fragment.x, fragment.width);
            let glyphs = FragmentGlyphs {
                segment: fragment.segment,
                cells: fragment.cells,
                bytes,
                width,
                shifts: fragment.shifts,
                leading: strut.rules.leading,
            };
            let segment = &self.shaped.segments[fragment.segment as usize];
            // With runs of several sizes, those it has decide where its baseline is.
            let (own, line) = if segment.mixed {
                let line = glyphs.cut(self.shaped);
                (own_baseline(&line.unwrapped_layout), OnceCell::from(line))
            } else {
                let LineLayout {
                    ascent, descent, ..
                } = *segment.layout;
                let own = line_baseline(strut.line_height, ascent, descent, strut.rules.leading);
                (own, OnceCell::new())
            };
            self.out.texts[ix].push(place(own, x, width, range, glyphs, line));
            if let Some(hyphen) = hyphen {
                let line = Arc::new(WrappedLineLayout {
                    unwrapped_layout: hyphen.clone(),
                    leading: strut.rules.leading,
                    ..Default::default()
                });
                self.out.texts[ix].push(place(
                    own_baseline(hyphen),
                    x + width,
                    hyphen.width,
                    end..end,
                    FragmentGlyphs::default(),
                    OnceCell::from(line),
                ));
            }
        }
        if line.cut.is_some()
            && let Some(mark) = &self.shaped.ellipsis
        {
            let strut = &content.boxes[0].strut;
            let own_baseline = mark
                .visual_lines(&[], strut.line_height, strut.rules.leading)
                .get(0)
                .baseline;
            self.out.ellipses.push((
                point(mark_x.unwrap_or(x), baseline - own_baseline),
                Arc::new(WrappedLineLayout {
                    unwrapped_layout: mark.clone(),
                    leading: strut.rules.leading,
                    ..Default::default()
                }),
                self.out.lines.len() - 1,
            ));
        }
        top + height
    }
}

/// The cells of one text on one line, while the line is walked.
struct OpenFragment {
    item: u32,
    segment: u32,
    cells: Range<usize>,
    x: Pixels,
    width: Pixels,
    shift: Pixels,
    moved: bool,
    /// See [`FragmentGlyphs::shifts`].
    shifts: SmallVec<[Pixels; 0]>,
}

impl OpenFragment {
    /// The bytes of the paragraph's text the fragment shows.
    fn bytes(&self, shaped: &ShapedInline, text: &InlineTextStyle) -> Range<usize> {
        let segment = &shaped.segments[self.segment as usize];
        let cells = &shaped.cells[self.cells.clone()];
        let limit = text.range.end.min(segment.start + segment.layout.len);
        let index = |cell: &Cell| cell.index as usize;
        let (first, last) = if segment.ordered {
            (cells.first().map(index), cells.last().map(index))
        } else {
            (cells.iter().map(index).min(), cells.iter().map(index).max())
        };
        let first = first.unwrap_or(segment.start);
        let last = last.unwrap_or(first);
        // The bytes run to the next cluster of the segment, wherever it is drawn.
        let in_segment = |cell: &&Cell| matches!(cell.kind, CellKind::Glyphs { segment, .. } if segment == self.segment);
        let after = |cell: &Cell| Some(cell.index as usize).filter(|index| *index > last);
        let mut later = shaped.cells[self.cells.end..]
            .iter()
            .take_while(|cell| !matches!(cell.kind, CellKind::Newline | CellKind::Atom))
            .filter(in_segment)
            .filter_map(after);
        let next = if segment.ordered {
            later.next()
        } else {
            let before = shaped.cells[..self.cells.start].iter().rev();
            let before = before
                .take_while(|cell| !matches!(cell.kind, CellKind::Newline | CellKind::Atom))
                .filter(in_segment)
                .filter_map(after);
            later.chain(before).min()
        };
        first..next.unwrap_or(limit).min(limit)
    }
}

impl FragmentGlyphs {
    /// The glyphs by themselves, from x 0 and the first of their bytes.
    fn cut(&self, shaped: &ShapedInline) -> Arc<WrappedLineLayout> {
        Arc::new(WrappedLineLayout {
            unwrapped_layout: self.cut_line(shaped),
            leading: self.leading,
            ..Default::default()
        })
    }

    fn cut_line(&self, shaped: &ShapedInline) -> Arc<LineLayout> {
        let segment = &shaped.segments[self.segment as usize];
        let layout = &segment.layout;
        let cells = &shaped.cells[self.cells.clone()];
        let Range { start: first, end } = self.bytes;
        if first == segment.start && end == segment.start + layout.len && self.shifts.is_empty() {
            return layout.clone();
        }
        let mut runs: Vec<ShapedRun> = Vec::new();
        let mut origin = None;
        let mut current: Option<(u32, Vec<ShapedGlyph>)> = None;
        for (ix, cell) in cells.iter().enumerate() {
            let CellKind::Glyphs { run, glyph, .. } = cell.kind else {
                continue;
            };
            let shift = self.shifts.get(ix).copied().unwrap_or_default();
            let source = &layout.runs[run as usize];
            let glyphs = &source.glyphs[glyph as usize..];
            let index = glyphs[0].index;
            let left = *origin.get_or_insert(glyphs[0].position.x);
            if current.as_ref().is_some_and(|(at, _)| *at != run)
                && let Some((at, glyphs)) = current.take()
            {
                runs.push(layout.runs[at as usize].with_glyphs(glyphs));
            }
            let (_, out) =
                current.get_or_insert_with(|| (run, Vec::with_capacity(cells.len() - ix)));
            for glyph in glyphs.iter().take_while(|glyph| glyph.index == index) {
                let mut glyph = glyph.clone();
                glyph.position.x += shift - left;
                glyph.index = (segment.start + glyph.index).saturating_sub(first);
                out.push(glyph);
            }
        }
        if let Some((at, glyphs)) = current {
            runs.push(layout.runs[at as usize].with_glyphs(glyphs));
        }
        Arc::new(LineLayout {
            font_size: layout.font_size,
            width: self.width,
            ascent: layout.ascent,
            descent: layout.descent,
            runs,
            len: end - first,
        })
    }
}

/// The cells of a line that `text-align: justify` puts room after.
fn justification(cells: &[Cell], last_content: Option<usize>) -> SmallVec<[usize; 16]> {
    let mut gaps = SmallVec::new();
    let mut after_space = false;
    let mut previous: Option<char> = None;
    let mut last = 0;
    for (ix, cell) in cells.iter().enumerate() {
        if last_content.is_none_or(|last| ix > last) {
            break;
        }
        if !matches!(cell.kind, CellKind::Glyphs { .. } | CellKind::Atom) {
            continue;
        }
        if cell.ch == '\t' {
            // Room before a tab would move the tab stop.
            gaps.clear();
            after_space = false;
            previous = None;
        } else if word_separator(cell.ch) {
            after_space = true;
        } else {
            if let Some(before) = previous
                && !joins_cluster(before, cell.ch)
                && (after_space || cjk_gap(before, cell.ch))
            {
                gaps.push(last);
            }
            after_space = false;
            previous = Some(cell.ch);
        }
        last = ix;
    }
    gaps
}
