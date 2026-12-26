//! vue-native fork: the lines of a [`crate::Paragraph`] while a text in them changes from one content to
//! another: what stands beside the text is painted away from its place, and nothing is laid out again.

use super::paragraph::{InlineBuilder, InlineNode, VnInlineFragments, stretched};
use crate::{
    Bounds, LayoutId, Pixels, TextLayout, Window, px,
    text_system::inline_layout::{InlineLayout, LineShift},
};
use smallvec::{SmallVec, smallvec};

/// How far what shares a line with a text is painted from its place.
#[derive(Clone, Copy, Debug)]
pub struct VnLineMove {
    /// The text and what is before it, up to the next text that moves the line.
    pub start: Pixels,
    /// What is after it.
    pub end: Pixels,
    /// The most the end of the line may be past its place.
    pub limit: Pixels,
}

/// Answers where a text on a single line of a [`crate::Paragraph`] moves that line in this frame. It is
/// given `VnLineMove::end` of the text before it in the line that moves it too.
pub type VnLineMover = Box<dyn Fn(Option<Pixels>, &Window) -> Option<VnLineMove>>;

/// The movers of lines laid out together, by text, and the layout nodes they may move.
pub(crate) struct LineMovers {
    movers: Vec<(usize, VnLineMover)>,
    nodes: Vec<(InlineNode, LayoutId)>,
}

impl LineMovers {
    pub(crate) fn new(
        movers: Vec<(usize, VnLineMover)>,
        nodes: &[InlineNode],
        ids: &[LayoutId],
        split: &[usize],
    ) -> Option<Box<Self>> {
        (!movers.is_empty()).then(|| {
            // A box that goes on under a block gets its bounds from all of its fragments, later.
            let whole =
                |node: &InlineNode| !matches!(node, InlineNode::Box(ix) if split.contains(ix));
            let nodes = nodes.iter().copied().zip(ids.iter().copied());
            let nodes = nodes.filter(|(node, _)| whole(node)).collect();
            Box::new(Self { movers, nodes })
        })
    }

    fn shifts(&self, layout: &InlineLayout, window: &Window) -> SmallVec<[LineShift; 1]> {
        let mut shifts: SmallVec<[LineShift; 1]> = SmallVec::new();
        let mut limit = px(0.);
        for (text, mover) in &self.movers {
            let Some((line, cells)) = layout.only_line(*text) else {
                continue;
            };
            let before = shifts.last_mut().filter(|shift| shift.line == line);
            let end = before.as_ref().and_then(|shift| shift.texts.last());
            let Some(by) = mover(end.map(|(_, [_, end])| *end), window) else {
                continue;
            };
            let moved = (cells, [by.start, by.end]);
            match before {
                Some(shift) => shift.texts.push(moved),
                None => {
                    cap(shifts.last_mut(), limit);
                    shifts.push(LineShift {
                        line,
                        texts: smallvec![moved],
                    });
                }
            }
            limit = by.limit;
        }
        cap(shifts.last_mut(), limit);
        shifts
    }

    /// Displaces what the lines have placed last, and answers the shift of each ellipsis.
    pub(crate) fn apply(
        &self,
        layout: &InlineLayout,
        texts: &[TextLayout],
        boxes: &[VnInlineFragments],
        window: &mut Window,
    ) -> SmallVec<[Pixels; 1]> {
        let shifts = self.shifts(layout, window);
        let mut moved: Vec<(InlineNode, SmallVec<[(usize, [Pixels; 2]); 1]>)> = Vec::new();
        layout.for_shifted(&shifts, |node, fragment, by| {
            match node {
                InlineNode::Text(ix) => texts[ix].shift_piece(fragment, by[0]),
                InlineNode::Box(ix) => boxes[ix].stretch(layout.boxes[ix].len() - 1 - fragment, by),
                _ => {}
            }
            match moved.iter_mut().find(|(other, _)| *other == node) {
                Some((_, fragments)) => fragments.push((fragment, by)),
                None => moved.push((node, smallvec![(fragment, by)])),
            }
        });
        for (node, fragments) in moved {
            let Some((_, id)) = self.nodes.iter().find(|(own, _)| *own == node) else {
                continue;
            };
            let places: SmallVec<[Bounds<Pixels>; 2]> = match node {
                InlineNode::Text(ix) => layout.texts[ix].iter().map(|text| text.bounds).collect(),
                InlineNode::Box(ix) => layout.boxes[ix].iter().copied().collect(),
                _ => SmallVec::new(),
            };
            let around = |all: &[Bounds<Pixels>]| {
                let all = all.iter().copied().reduce(|all, next| all.union(&next));
                all.unwrap_or_default()
            };
            // The box around several fragments moves by what it grew or shrank.
            let by = if places.len() > 1 {
                let mut painted = places.clone();
                for (ix, by) in fragments {
                    painted[ix] = stretched(painted[ix], by);
                }
                let (place, painted) = (around(&places), around(&painted));
                [
                    painted.left() - place.left(),
                    painted.right() - place.right(),
                ]
            } else {
                fragments[0].1
            };
            if by != [px(0.); 2] {
                window.displace_layout(*id, by);
            }
        }
        layout
            .ellipses
            .iter()
            .map(|(mark, line)| {
                let middle = mark.y + line.unwrapped_layout.ascent;
                let on = |shift: &&LineShift| {
                    let line = &layout.lines[shift.line];
                    line.top <= middle && middle <= line.top + line.height
                };
                let texts = shifts.iter().find(on).and_then(|shift| shift.texts.last());
                texts.map_or(px(0.), |(_, [_, end])| *end)
            })
            .collect()
    }
}

fn cap(shift: Option<&mut LineShift>, limit: Pixels) {
    if let Some((_, [_, end])) = shift.and_then(|shift| shift.texts.last_mut()) {
        *end = (*end).min(limit);
    }
}

impl InlineBuilder {
    fn push_mover(&mut self, mover: VnLineMover) {
        self.lines.movers.push((self.lines.texts.len(), mover));
    }
}

impl Window {
    /// Has `mover` asked, once the lines are placed, how the text whose layout is requested next moves
    /// its line. Answers `false`, and drops `mover`, when that text is not in a [`crate::Paragraph`].
    pub fn vn_move_line(&mut self, mover: VnLineMover) -> bool {
        match &mut self.inline_builder {
            Some(builder) => {
                builder.push_mover(mover);
                true
            }
            None => false,
        }
    }
}
