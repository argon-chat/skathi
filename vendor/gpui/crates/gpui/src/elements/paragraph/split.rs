//! vue-native fork: a paragraph with blocks in it (CSS 2 §9.2.1.1). The lines above a block, the block
//! and the lines under it are siblings in the block container around the paragraph, so margins,
//! percentages and `auto` widths are the container's business. The elements stay as they are nested.

use super::*;
use std::ops::Range;

/// Blocks in a paragraph with no line between them.
pub(super) struct BlockRow {
    blocks: SmallVec<[LayoutId; 1]>,
    /// The inline boxes around them, outermost first: their numbers in the lines above, and the
    /// `inset` that shifts them.
    around: SmallVec<[(usize, Edges<Length>); 2]>,
}

impl InlineBuilder {
    /// Ends the lines at a block. The boxes open there go on in the lines under it.
    pub(super) fn push_block(&mut self, id: LayoutId) {
        if self.lines.content.items.is_empty()
            && let Some((_, row)) = self.above.last_mut()
        {
            row.blocks.push(id);
            return;
        }
        let above = &self.lines;
        let mut below = Lines {
            content: InlineContent {
                carried: self.open.len() - 1,
                boxes: vec![above.content.boxes[0].clone()],
                rules: above.content.rules,
                align: above.content.align,
                max_lines: above.content.max_lines,
                cuts_overflow: above.content.cuts_overflow,
                ellipsis: above.content.ellipsis.clone(),
                rem_size: above.content.rem_size,
                ..Default::default()
            },
            boxes: vec![VnInlineFragments::default()],
            fonts: above.fonts.clone(),
            ..Default::default()
        };
        let mut around = SmallVec::new();
        for (parent, &open) in self.open[1..].iter().enumerate() {
            let style = above.content.boxes[open].clone();
            around.push((open, style.inset));
            below.content.boxes.push(InlineBoxStyle { parent, ..style });
            below.boxes.push(above.boxes[open].clone());
        }
        self.open = (0..below.boxes.len()).collect();
        (self.atoms, self.breaks, self.out_of_flow) = (0, 0, 0);
        let row = BlockRow {
            blocks: SmallVec::from_iter([id]),
            around,
        };
        self.above
            .push((std::mem::replace(&mut self.lines, below), row));
    }
}

/// An inline box that blocks split.
struct SplitBox {
    fragments: VnInlineFragments,
    /// Its node, in the lines it starts in.
    node: LayoutId,
    /// The first and the last lines it is in.
    lines: (usize, usize),
    /// It is the containing block of an absolutely positioned box of the paragraph.
    contains: bool,
}

/// Rows of blocks and the lines under them.
pub(super) struct SplitFrame {
    /// The node of the lines above the first block.
    first: LayoutId,
    /// The lines have no node when there are none.
    below: Vec<(RowFrame, Option<LayoutId>, LinesFrame)>,
    boxes: Vec<(LayoutId, VnInlineFragments)>,
}

struct RowFrame {
    blocks: SmallVec<[LayoutId; 1]>,
    /// The inline boxes around the blocks, each with a node that is shifted as far as it.
    around: SmallVec<[(VnInlineFragments, Option<LayoutId>); 2]>,
}

/// An anonymous block.
fn block(
    inset: Edges<Length>,
    children: &[LayoutId],
    window: &mut Window,
    cx: &mut App,
) -> LayoutId {
    let style = Style {
        inset,
        ..Default::default()
    };
    window.request_layout(style, children.iter().copied(), cx)
}

impl RowFrame {
    /// The frame, and the nodes that go into the block container.
    fn request(
        row: BlockRow,
        boxes: &[VnInlineFragments],
        window: &mut Window,
        cx: &mut App,
    ) -> (Self, SmallVec<[LayoutId; 1]>) {
        let still = Edges::<Length>::auto();
        let mut nodes = row.blocks.clone();
        let mut around: SmallVec<[_; 2]> = (row.around.iter())
            .map(|(ix, _)| (boxes[*ix].clone(), None))
            .collect();
        if row.around.iter().any(|(_, inset)| *inset != still) {
            for (at, (_, inset)) in row.around.iter().enumerate().rev() {
                if *inset != still {
                    let shifted = block(*inset, &nodes, window, cx);
                    nodes = SmallVec::from_iter([shifted]);
                    around[at].1 = Some(shifted);
                }
            }
            let mut nearest = block(still, &nodes, window, cx);
            nodes = SmallVec::from_iter([nearest]);
            for (_, node) in &mut around {
                nearest = *node.get_or_insert(nearest);
            }
        }
        let frame = Self {
            blocks: row.blocks,
            around,
        };
        (frame, nodes)
    }

    /// Adds the row to the inline boxes around it and returns its bottom.
    fn prepaint(&self, container: Bounds<Pixels>, window: &mut Window) -> Pixels {
        let (mut top, mut bottom) = (Pixels::MAX, Pixels::MIN);
        for id in &self.blocks {
            let block = window.layout_bounds(*id);
            top = top.min(block.top());
            bottom = bottom.max(block.bottom());
        }
        let row = Bounds::from_corners(
            point(container.left(), top),
            point(container.right(), bottom),
        );
        for (fragments, node) in &self.around {
            let row = node.map_or(row, |node| window.layout_bounds(node));
            let mut fragments = fragments.0.borrow_mut();
            let above = fragments.lines.len();
            fragments.rows.push((above, row));
        }
        bottom
    }
}

/// The split boxes of a paragraph. Those that contain an absolutely positioned box are no longer
/// `positioned` in their lines: no lines have all of them, so a block around all their parts is the
/// containing block.
fn split_boxes(
    above: &mut [(Lines, BlockRow)],
    last: &mut Lines,
    window: &mut Window,
) -> Vec<SplitBox> {
    let mut split: Vec<SplitBox> = Vec::new();
    let parts = (above.iter_mut())
        .map(|(lines, row)| (lines, &row.around[..]))
        .chain([(last, &[][..])]);
    for (part, (lines, open)) in parts.enumerate() {
        let carried = lines.content.carried;
        let mut of_box: SmallVec<[(usize, usize); 4]> = SmallVec::new();
        for ix in 1..=carried {
            let same = |b: &SplitBox| Rc::ptr_eq(&b.fragments.0, &lines.boxes[ix].0);
            if let Some(at) = split.iter().position(same) {
                split[at].lines.1 = part;
                of_box.push((ix, at));
            }
        }
        for (ix, _) in open.iter().filter(|(ix, _)| *ix > carried) {
            let own = |(node, _): &(&InlineNode, &LayoutId)| matches!(node, InlineNode::Box(node) if node == ix);
            if let Some((_, id)) = lines.nodes.iter().zip(&lines.ids).find(own) {
                of_box.push((*ix, split.len()));
                split.push(SplitBox {
                    fragments: lines.boxes[*ix].clone(),
                    node: *id,
                    lines: (part, part),
                    contains: false,
                });
            }
        }
        let content = &mut lines.content;
        let placed = (lines.nodes.iter().zip(&lines.ids))
            .filter(|(node, _)| matches!(node, InlineNode::OutOfFlow(_)));
        let parents = content.items.iter().filter_map(|item| match item {
            InlineItemStyle::OutOfFlow { parent, .. } => Some(*parent),
            _ => None,
        });
        for (parent, (_, id)) in parents.zip(placed) {
            let container = content.positioned_box(parent);
            if let Some((_, at)) = of_box.iter().find(|(ix, _)| Some(*ix) == container) {
                split[*at].contains = true;
                window.note_paragraph_escape(*id);
            }
        }
        for (ix, _) in &of_box {
            content.boxes[*ix].positioned = false;
        }
    }
    split
}

impl LinesFrame {
    /// The lines, without a node when nothing is in them. The first ones always have one: their box
    /// is the block container's.
    fn part(
        lines: Lines,
        open: SmallVec<[usize; 2]>,
        first: bool,
        window: &mut Window,
    ) -> (Option<LayoutId>, Self) {
        let ends = |item: &InlineItemStyle| match item {
            InlineItemStyle::Close(ix) => !lines.content.boxes[*ix].has_inline_edges(),
            _ => false,
        };
        if first || !lines.ids.is_empty() || !lines.content.items.iter().all(ends) {
            let (id, frame) = Self::request(lines, open, window);
            return (Some(id), frame);
        }
        let frame = Self {
            state: lines.state,
            texts: lines.texts,
            carried: lines.content.carried,
            boxes: lines.boxes,
            open,
            movers: None,
            ellipsis: None,
            ellipsis_shifts: SmallVec::new(),
            origin: Point::default(),
        };
        (None, frame)
    }
}

impl SplitFrame {
    /// Requests the parts of a split paragraph. The block container is given the first node; it asks
    /// the window for the others.
    pub(super) fn request(
        mut above: Vec<(Lines, BlockRow)>,
        mut last: Lines,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ParagraphFrame) {
        if let Some((first, _)) = above.first_mut() {
            last.content.trim.below = first.content.trim.below.take();
        }
        let boxes = split_boxes(&mut above, &mut last, window);
        // Lines are at even places among the nodes, rows at odd ones.
        let mut nodes: Vec<(Range<usize>, LayoutId)> = Vec::new();
        let mut frames: Vec<(Option<LayoutId>, LinesFrame)> = Vec::new();
        let mut rows: Vec<RowFrame> = Vec::new();
        for (part, (lines, row)) in above.into_iter().enumerate() {
            let at = part * 2;
            let handles = lines.boxes.clone();
            let open = row.around.iter().map(|(ix, _)| *ix).collect();
            let (id, frame) = LinesFrame::part(lines, open, part == 0, window);
            nodes.extend(id.map(|id| (at..at + 1, id)));
            frames.push((id, frame));
            let (row, blocks) = RowFrame::request(row, &handles, window, cx);
            nodes.extend(blocks.into_iter().map(|id| (at + 1..at + 2, id)));
            rows.push(row);
        }
        let at = frames.len() * 2;
        let (id, frame) = LinesFrame::part(last, SmallVec::new(), false, window);
        nodes.extend(id.map(|id| (at..at + 1, id)));
        frames.push((id, frame));

        for split in boxes.iter().rev().filter(|split| split.contains) {
            let (from, to) = (split.lines.0 * 2, split.lines.1 * 2 + 1);
            let inside = |(at, _): &(Range<usize>, LayoutId)| from <= at.start && at.end <= to;
            let Some(first) = nodes.iter().position(inside) else {
                continue;
            };
            let count = nodes[first..]
                .iter()
                .take_while(|node| inside(node))
                .count();
            let children: SmallVec<[LayoutId; 4]> = nodes[first..first + count]
                .iter()
                .map(|(_, id)| *id)
                .collect();
            let span = nodes[first].0.start..nodes[first + count - 1].0.end;
            let around = block(Edges::<Length>::auto(), &children, window, cx);
            nodes.splice(first..first + count, [(span, around)]);
        }
        let siblings: SmallVec<[LayoutId; 4]> = nodes.iter().map(|(_, id)| *id).collect();
        let node = siblings[0];
        if siblings.len() > 1 {
            window.split_paragraphs.push((node, siblings));
        }
        let mut frames = frames.into_iter();
        let (first, lines) = frames.next().expect("a split paragraph has a first part");
        let split = Self {
            first: first.unwrap_or(node),
            below: (rows.into_iter().zip(frames))
                .map(|(row, (id, lines))| (row, id, lines))
                .collect(),
            boxes: (boxes.into_iter())
                .map(|split| (split.node, split.fragments))
                .collect(),
        };
        let frame = ParagraphFrame {
            lines,
            split: Some(Box::new(split)),
        };
        (node, frame)
    }

    pub(super) fn prepaint(&mut self, lines: &mut LinesFrame, window: &mut Window) {
        let container = window.layout_bounds(self.first);
        lines.prepaint(container.origin, window);
        for (row, node, lines) in &mut self.below {
            let bottom = row.prepaint(container, window);
            let origin = match node {
                Some(node) => window.layout_bounds(*node).origin,
                None => point(container.left(), bottom),
            };
            lines.prepaint(origin, window);
        }
        for (node, fragments) in &self.boxes {
            let (bounds, displaced) = fragments.around();
            window.vn_set_layout_bounds(*node, bounds, displaced);
        }
    }

    pub(super) fn paint_ellipses(&self, window: &mut Window, cx: &mut App) {
        for (_, _, lines) in &self.below {
            lines.paint_ellipses(window, cx);
        }
    }
}

impl Window {
    /// Puts the nodes a split paragraph is made of in the place of the one its element returned.
    pub(crate) fn take_split_paragraphs(&mut self, children: &mut SmallVec<[LayoutId; 2]>) {
        self.split_paragraphs.retain_mut(|(node, siblings)| {
            let Some(at) = children.iter().position(|child| child == node) else {
                return true;
            };
            children.remove(at);
            children.insert_many(at, siblings.drain(..));
            false
        });
    }
}
