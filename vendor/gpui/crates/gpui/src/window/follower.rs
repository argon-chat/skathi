//! vue-native fork: content drawn once that then moves with something else on the page, such as an
//! `<input>` over a cell of a kept picture. A move changes the frame on screen in place: nothing is
//! laid out, prepainted or painted.

use super::*;
use crate::vn_drawing::HUGE;
use std::cell::Cell;

/// How far a follower has moved since it was painted, in device pixels.
type Shift = Rc<Cell<TransformationMatrix>>;

/// The transform something is drawn under, which stays right while a follower it is in moves.
#[derive(Clone, Debug, Default)]
pub struct VnDrawnTransform {
    drawn: TransformationMatrix,
    shift: Option<Shift>,
}

impl VnDrawnTransform {
    #[expect(missing_docs)]
    pub fn get(&self) -> TransformationMatrix {
        match &self.shift {
            Some(shift) => shift.get().compose(self.drawn),
            None => self.drawn,
        }
    }
}

/// Where a follower goes ([`Window::vn_move_followers`]).
#[derive(Clone, Copy, Debug)]
pub struct VnFollowerMove {
    /// The key it was painted with.
    pub key: u32,
    /// From where it was painted, in device pixels. It scales and translates only.
    pub by: TransformationMatrix,
    /// Whether it is to be seen.
    pub shown: bool,
}

/// A run of one of the frame's lists of hitboxes, as it was made.
#[derive(Clone)]
struct Made {
    start: usize,
    hitboxes: Vec<Hitbox>,
}

#[derive(Clone)]
pub(crate) struct Follower {
    key: u32,
    shift: Shift,
    clip: ContentMask<Pixels>,
    shown: bool,
    /// Everything in it can move.
    moves: bool,
    hitboxes: Made,
    tagged: Made,
}

impl Follower {
    fn put<'a>(&self, made: &Made, into: impl Iterator<Item = &'a mut Hitbox>, scale: f32) {
        let by = self.shift.get();
        for (to, made) in into.skip(made.start).zip(&made.hitboxes) {
            to.transformation = by.compose(made.transformation);
            to.content_mask = match self.shown {
                true => transform_mask(by, made.content_mask, scale).intersect(&self.clip),
                false => ContentMask::default(),
            };
        }
    }

    fn put_hitboxes(&self, frame: &mut [Hitbox], tagged: &mut [(u32, Hitbox)], scale: f32) {
        self.put(&self.hitboxes, frame.iter_mut(), scale);
        let tagged = tagged.iter_mut().map(|(_, hitbox)| hitbox);
        self.put(&self.tagged, tagged, scale);
    }
}

impl Window {
    /// [`Self::element_transform`] for what keeps it until the next draw.
    pub fn vn_drawn_transform(&self) -> VnDrawnTransform {
        VnDrawnTransform {
            drawn: self.element_transform(),
            shift: self.vn_follower_shift.clone(),
        }
    }

    /// `f` under no mask but its own, which moves with it.
    fn vn_in_follower<R>(&mut self, shift: Shift, f: impl FnOnce(&mut Self) -> R) -> R {
        let masks = mem::take(&mut self.content_mask_stack);
        self.content_mask_stack.push(ContentMask::rect(Bounds {
            origin: point(px(-HUGE), px(-HUGE)),
            size: size(px(HUGE * 2.), px(HUGE * 2.)),
        }));
        let outer = self.vn_follower_shift.replace(shift);
        let result = f(self);
        self.vn_follower_shift = outer;
        self.content_mask_stack = masks;
        result
    }

    /// Prepaints the follower `key`, which [`Self::vn_paint_follower`] paints with the same `shown`:
    /// false for one that is out of sight for now.
    pub fn vn_prepaint_follower<R>(
        &mut self,
        key: u32,
        shown: bool,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if self.vn_follower_shift.is_some() {
            return match shown {
                true => f(self),
                false => self.vn_with_hidden(f),
            };
        }
        let shift = Shift::default();
        let clip = self.content_mask();
        let hitboxes = self.next_frame.hitboxes.len();
        let tagged = self.next_frame.vn_tagged_hitboxes.len();
        let deferred = self.next_frame.deferred_draws.len();
        let result = self.vn_in_follower(shift.clone(), f);
        let frame = &mut self.next_frame;
        for draw in &mut frame.deferred_draws[deferred..] {
            draw.vn_hidden |= !shown;
            draw.content_mask = Some(match &draw.content_mask {
                Some(mask) => clip.intersect(mask),
                None => clip,
            });
        }
        let own = Follower {
            key,
            shift,
            clip,
            shown,
            moves: frame.deferred_draws.len() == deferred && self.vn_clip_stack.is_none(),
            hitboxes: Made {
                start: hitboxes,
                hitboxes: frame.hitboxes[hitboxes..].to_vec(),
            },
            tagged: Made {
                start: tagged,
                hitboxes: frame.vn_tagged_hitboxes[tagged..]
                    .iter()
                    .map(|(_, hitbox)| hitbox.clone())
                    .collect(),
            },
        };
        own.put_hitboxes(
            &mut frame.hitboxes,
            &mut frame.vn_tagged_hitboxes,
            self.scale_factor,
        );
        frame.vn_followers.push(own);
        result
    }

    #[expect(missing_docs)]
    pub fn vn_paint_follower(&mut self, key: u32, shown: bool, f: impl FnOnce(&mut Self)) {
        let clip = self.snapped_content_mask();
        let mut all = self.next_frame.vn_followers.iter();
        let Some(at) = all.rposition(|own| own.key == key) else {
            if shown {
                f(self);
            }
            return;
        };
        let own = &mut self.next_frame.vn_followers[at];
        let shift = own.shift.clone();
        own.moves &= self.next_frame.scene.vn_can_follow();
        if own.moves {
            let controls = self.next_frame.window_control_hitboxes.len();
            self.next_frame.scene.vn_begin_follower(key, clip, shown);
            self.vn_in_follower(shift, f);
            self.next_frame.scene.vn_end_follower();
            self.next_frame.vn_followers[at].moves =
                self.next_frame.window_control_hitboxes.len() == controls;
        } else if shown {
            f(self);
        }
    }

    pub(super) fn vn_reuse_followers(&mut self, range: &Range<PrepaintStateIndex>) {
        let (from, to) = (&range.start, &range.end);
        let next = &mut self.next_frame;
        for own in &self.rendered_frame.vn_followers[from.vn_followers_index..to.vn_followers_index]
        {
            let mut own = own.clone();
            own.hitboxes.start += next.hitboxes.len();
            own.hitboxes.start -= from.hitboxes_index;
            own.tagged.start += next.vn_tagged_hitboxes.len();
            own.tagged.start -= from.vn_tagged_hitboxes_index;
            next.vn_followers.push(own);
        }
    }

    fn vn_follower(&self, key: u32) -> Option<usize> {
        let frame = &self.rendered_frame;
        let at = frame.vn_followers.iter().rposition(|own| own.key == key)?;
        (frame.vn_followers[at].moves && frame.scene.vn_follower_moves(key)).then_some(at)
    }

    /// Moves followers in the frame on screen, to be presented again. `false`, with nothing moved,
    /// when one of them cannot. What the pointer hovers is worked out again by the next draw.
    pub fn vn_move_followers(&mut self, moves: &[VnFollowerMove]) -> bool {
        let places: Option<SmallVec<[usize; 8]>> =
            moves.iter().map(|to| self.vn_follower(to.key)).collect();
        let Some(places) = places else {
            return false;
        };
        let frame = &mut self.rendered_frame;
        for (at, to) in places.into_iter().zip(moves) {
            let own = &mut frame.vn_followers[at];
            own.shift.set(to.by);
            own.shown = to.shown;
            own.put_hitboxes(
                &mut frame.hitboxes,
                &mut frame.vn_tagged_hitboxes,
                self.scale_factor,
            );
            frame.scene.vn_move_follower(to.key, to.by, to.shown);
        }
        if self.focused_text_input.is_some() && !moves.is_empty() {
            self.invalidate_character_coordinates();
        }
        true
    }
}
