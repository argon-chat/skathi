//! vue-native fork: runs of the root group that move without a repaint.
//!
//! Orders come from what overlaps, so moving a primitive would put it over or under the wrong
//! ones. A follower's primitives get orders of their own, above all painted before them and below
//! all painted after, and can then lie anywhere.

use super::*;

/// Primitives of the root group that [`Scene::vn_move_follower`] moves.
#[derive(Default)]
pub(super) struct Follower {
    key: u32,
    by: TransformationMatrix,
    shown: bool,
    /// The clip around it, which does not move with it.
    clip: ContentMask<ScaledPixels>,
    orders: Range<DrawOrder>,
    top_kind: PrimitiveKind,
    /// It holds something that has no transform, or a group.
    fixed: bool,
    shadows: Run<Shadow>,
    quads: Run<Quad>,
    underlines: Run<Underline>,
    monochrome_sprites: Run<MonochromeSprite>,
    subpixel_sprites: Run<SubpixelSprite>,
    polychrome_sprites: Run<PolychromeSprite>,
}

/// A run of one of the scene's vectors, as it was painted.
struct Run<T> {
    start: usize,
    painted: Vec<T>,
}

impl<T> Default for Run<T> {
    fn default() -> Self {
        Self {
            start: 0,
            painted: Vec::new(),
        }
    }
}

trait Moves: Copy {
    fn order(&self) -> DrawOrder;
    fn place(&mut self) -> (&mut TransformationMatrix, &mut ContentMask<ScaledPixels>);
}

macro_rules! moves {
    ($($name:ident),*) => {$(
        impl Moves for $name {
            fn order(&self) -> DrawOrder {
                self.order
            }

            fn place(&mut self) -> (&mut TransformationMatrix, &mut ContentMask<ScaledPixels>) {
                (&mut self.transformation, &mut self.content_mask)
            }
        }
    )*};
}

moves!(
    Shadow,
    Quad,
    Underline,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite
);

/// `mask` moved by `by`, which scales and translates only.
fn moved_mask(
    mask: ContentMask<ScaledPixels>,
    by: &TransformationMatrix,
) -> ContentMask<ScaledPixels> {
    if by.is_unit() {
        return mask;
    }
    let bounds = by.transform_bounds(mask.bounds);
    let factor = by.rotation_scale[0][0].min(by.rotation_scale[1][1]);
    ContentMask {
        // A mask that cuts a pixel in two would leave it out.
        bounds: if factor == 1. {
            bounds
        } else {
            vn_round_out(bounds)
        },
        corner_radii: mask.corner_radii.map(|radius| *radius * factor),
        corner_shapes: mask.corner_shapes.scale(factor),
    }
}

impl<T: Moves> Run<T> {
    fn take(&mut self, from: &[T], orders: &Range<DrawOrder>) {
        self.start = from.partition_point(|p| p.order() < orders.start);
        let len = from[self.start..].partition_point(|p| p.order() < orders.end);
        self.painted
            .extend_from_slice(&from[self.start..self.start + len]);
    }

    fn put(
        &self,
        into: &mut [T],
        by: &TransformationMatrix,
        clip: Option<&ContentMask<ScaledPixels>>,
    ) {
        for (to, painted) in into[self.start..].iter_mut().zip(&self.painted) {
            *to = *painted;
            let (transform, mask) = to.place();
            *transform = by.compose(*transform);
            *mask = clip.map_or_else(ContentMask::default, |clip| {
                clip.intersect(&moved_mask(*mask, by))
            });
        }
    }
}

impl Follower {
    fn next_order(&mut self, kind: PrimitiveKind, max_shared_kind: PrimitiveKind) -> DrawOrder {
        if self.top_kind > max_shared_kind {
            self.orders.end += 1;
            self.top_kind = kind;
        }
        self.top_kind = self.top_kind.max(kind);
        self.orders.end - 1
    }

    fn clip_fixed(&self, mask: &ContentMask<ScaledPixels>) -> ContentMask<ScaledPixels> {
        match self.shown {
            true => self.clip.intersect(mask),
            false => ContentMask::default(),
        }
    }
}

impl Scene {
    fn vn_follower_painting(&mut self) -> Option<&mut Follower> {
        match self.vn_following {
            true => self.vn_followers.last_mut(),
            false => None,
        }
    }

    /// Whether a follower can begin here: not in a group or a layer.
    pub(crate) fn vn_can_follow(&self) -> bool {
        !self.vn_following
            && self.vn_open.is_empty()
            && self.layer_stack.is_empty()
            && self.vn_recording.is_none()
    }

    /// Begins a follower under `clip`. Until [`Self::vn_end_follower`] primitives come with their
    /// masks from inside it alone. Only where [`Self::vn_can_follow`].
    pub(crate) fn vn_begin_follower(
        &mut self,
        key: u32,
        clip: ContentMask<ScaledPixels>,
        shown: bool,
    ) {
        let first = self.primitive_bounds.vn_top_order() + 1;
        self.vn_followers.push(Follower {
            key,
            shown,
            clip,
            orders: first..first + 1,
            top_kind: PrimitiveKind::Shadow,
            ..Follower::default()
        });
        self.vn_following = true;
        self.paint_operations
            .push(PaintOperation::VnStartFollower(self.vn_followers.len() - 1));
    }

    /// Begins `prev`'s follower `at` again, which stays where it was moved to.
    pub(super) fn vn_replay_follower(&mut self, at: usize, prev: &Scene) {
        if let Some(own) = prev.vn_followers.get(at)
            && self.vn_can_follow()
        {
            self.vn_begin_follower(own.key, own.clip, own.shown);
            if let Some(again) = self.vn_followers.last_mut() {
                again.by = own.by;
            }
        }
    }

    pub(crate) fn vn_end_follower(&mut self) {
        let Some(end) = self.vn_follower_painting().map(|own| own.orders.end) else {
            return;
        };
        self.vn_following = false;
        self.primitive_bounds.vn_raise(end);
        self.paint_operations.push(PaintOperation::VnEndFollower);
    }

    /// The order of something painted straight into the root group while a follower paints.
    pub(super) fn vn_follower_order(
        &mut self,
        kind: PrimitiveKind,
        max_shared_kind: PrimitiveKind,
    ) -> Option<DrawOrder> {
        if !self.vn_open.is_empty() {
            return None;
        }
        let own = self.vn_follower_painting()?;
        Some(own.next_order(kind, max_shared_kind))
    }

    /// Gives what cannot move the clip around the follower at once.
    pub(super) fn vn_clip_fixed(&mut self, mask: &mut ContentMask<ScaledPixels>) {
        let grouped = !self.vn_open.is_empty();
        if let Some(own) = self.vn_follower_painting() {
            own.fixed = true;
            // A group's composite is clipped for all in it.
            if !grouped {
                *mask = own.clip_fixed(mask);
            }
        }
    }

    /// [`Self::vn_clip_fixed`] for what a group in the follower draws outside of itself.
    pub(super) fn vn_clip_through(&mut self, mask: &mut ContentMask<ScaledPixels>) {
        if let Some(own) = self.vn_follower_painting() {
            *mask = own.clip_fixed(mask);
        }
    }

    pub(super) fn vn_clip_in_follower(&mut self, primitive: &mut Primitive) {
        if !self.vn_following || !self.vn_open.is_empty() {
            return;
        }
        let mask = match primitive {
            Primitive::MonochromeSprite(sprite) if sprite.animation == SpriteAnimationId::NONE => {
                return;
            }
            Primitive::Shadow(_)
            | Primitive::Quad(_)
            | Primitive::Underline(_)
            | Primitive::SubpixelSprite(_)
            | Primitive::PolychromeSprite(_) => return,
            Primitive::MonochromeSprite(sprite) => &mut sprite.content_mask,
            Primitive::BackdropBlurRect(rect) => &mut rect.content_mask,
            Primitive::EffectQuad(quad, _) => &mut quad.content_mask,
            Primitive::Path(path) => &mut path.paint.content_mask,
            Primitive::VnMesh(mesh) => &mut mesh.mesh.quad.content_mask,
            Primitive::VnDrawing(drawing) => &mut drawing.content_mask,
            Primitive::Surface(surface) => &mut surface.content_mask,
            Primitive::NativeView(view) => &mut view.content_mask,
        };
        self.vn_clip_fixed(mask);
    }

    /// Once the root group is sorted and before another is appended to it.
    pub(super) fn vn_finish_followers(&mut self) {
        self.vn_following = false;
        for at in 0..self.vn_followers.len() {
            let own = &mut self.vn_followers[at];
            let orders = own.orders.clone();
            own.shadows.take(&self.shadows, &orders);
            own.quads.take(&self.quads, &orders);
            own.underlines.take(&self.underlines, &orders);
            own.monochrome_sprites
                .take(&self.monochrome_sprites, &orders);
            own.subpixel_sprites.take(&self.subpixel_sprites, &orders);
            own.polychrome_sprites
                .take(&self.polychrome_sprites, &orders);
            let (by, shown) = (own.by, own.shown);
            self.vn_put_follower(at, by, shown);
        }
    }

    fn vn_follower(&self, key: u32) -> Option<usize> {
        self.vn_followers.iter().rposition(|own| own.key == key)
    }

    pub(crate) fn vn_follower_moves(&self, key: u32) -> bool {
        self.vn_follower(key)
            .is_some_and(|at| !self.vn_followers[at].fixed)
    }

    /// Puts follower `key` where `by`, in device pixels, takes it from where it was painted.
    pub(crate) fn vn_move_follower(&mut self, key: u32, by: TransformationMatrix, shown: bool) {
        if let Some(at) = self.vn_follower(key) {
            self.vn_put_follower(at, by, shown);
        }
    }

    fn vn_put_follower(&mut self, at: usize, by: TransformationMatrix, shown: bool) {
        let own = &mut self.vn_followers[at];
        (own.by, own.shown) = (by, shown);
        let (own, by) = (&*own, &by);
        let clip = shown.then_some(&own.clip);
        own.shadows.put(&mut self.shadows, by, clip);
        own.quads.put(&mut self.quads, by, clip);
        own.underlines.put(&mut self.underlines, by, clip);
        own.monochrome_sprites
            .put(&mut self.monochrome_sprites, by, clip);
        own.subpixel_sprites
            .put(&mut self.subpixel_sprites, by, clip);
        own.polychrome_sprites
            .put(&mut self.polychrome_sprites, by, clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: crate::size(ScaledPixels(w), ScaledPixels(h)),
        }
    }

    fn quad(bounds: Bounds<ScaledPixels>, hue: f32) -> Quad {
        Quad {
            bounds,
            content_mask: ContentMask::rect(rect(-1e6, -1e6, 2e6, 2e6)),
            background: crate::hsla(hue, 1., 0.5, 1.).into(),
            ..Quad::default()
        }
    }

    /// The hues that cover `(x, y)`, the lowest first.
    fn at(scene: &Scene, x: f32, y: f32) -> Vec<f32> {
        let p = point(ScaledPixels(x), ScaledPixels(y));
        scene
            .quads
            .iter()
            .filter(|quad| {
                quad.transformation
                    .transform_bounds(quad.bounds)
                    .contains(&p)
                    && quad.content_mask.bounds.contains(&p)
            })
            .map(|quad| quad.background.solid.h)
            .collect()
    }

    #[test]
    fn a_follower_moves_over_what_was_under_it_and_stays_in_its_clip() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(rect(0., 0., 100., 100.), 0.1));
        scene.insert_primitive(quad(rect(50., 0., 20., 20.), 0.2));
        let clip = ContentMask::rect(rect(0., 0., 80., 80.));
        scene.vn_begin_follower(7, clip, true);
        scene.insert_primitive(quad(rect(10., 40., 10., 10.), 0.3));
        scene.insert_primitive(quad(rect(12., 42., 4., 4.), 0.4));
        scene.vn_end_follower();
        scene.insert_primitive(quad(rect(60., 0., 5., 20.), 0.5));
        scene.finish();
        assert_eq!(at(&scene, 13., 43.), [0.1, 0.3, 0.4]);

        let by =
            TransformationMatrix::unit().translate(point(ScaledPixels(50.), ScaledPixels(-40.)));
        scene.vn_move_follower(7, by, true);
        assert_eq!(at(&scene, 13., 43.), [0.1]);
        assert_eq!(at(&scene, 63., 3.), [0.1, 0.2, 0.3, 0.4, 0.5]);

        let by = TransformationMatrix::unit().translate(point(ScaledPixels(66.), ScaledPixels(0.)));
        scene.vn_move_follower(7, by, true);
        assert_eq!(at(&scene, 78., 48.), [0.1, 0.3]);
        assert_eq!(at(&scene, 83., 48.), [0.1], "outside the clip");

        let mut again = Scene::default();
        again.replay(0..scene.len(), &scene);
        again.finish();
        assert_eq!(at(&again, 78., 48.), [0.1, 0.3]);
        again.vn_move_follower(7, TransformationMatrix::unit(), true);
        assert_eq!(at(&again, 13., 43.), [0.1, 0.3, 0.4]);

        scene.vn_move_follower(7, by, false);
        assert_eq!(at(&scene, 78., 48.), [0.1]);
    }

    #[test]
    fn a_follower_with_a_group_in_it_does_not_move() {
        let mut scene = Scene::default();
        let clip = ContentMask::rect(rect(0., 0., 80., 80.));
        scene.vn_begin_follower(7, clip, true);
        let mut mask = ContentMask::rect(rect(-1e6, -1e6, 2e6, 2e6));
        scene.vn_clip_fixed(&mut mask);
        assert_eq!(mask.bounds, clip.bounds);
        scene.vn_end_follower();
        scene.finish();
        assert!(!scene.vn_follower_moves(7));
    }

    #[test]
    fn what_cannot_move_is_hidden_with_its_follower() {
        for shown in [true, false] {
            let mut scene = Scene::default();
            let clip = ContentMask::rect(rect(0., 0., 80., 80.));
            scene.vn_begin_follower(7, clip, shown);
            scene.insert_primitive(BackdropBlurRect {
                bounds: rect(10., 10., 20., 20.),
                content_mask: ContentMask::rect(rect(-1e6, -1e6, 2e6, 2e6)),
                ..BackdropBlurRect::default()
            });
            scene.vn_end_follower();
            scene.finish();
            assert_eq!(scene.backdrop_blur_rects.len(), usize::from(shown));
            assert!(!scene.vn_follower_moves(7));
        }
    }

    #[test]
    fn composites_that_read_what_is_under_them_share_no_order_in_a_follower() {
        let orders = |reads: bool| {
            let mut scene = Scene::default();
            let bounds = rect(0., 0., 80., 80.);
            scene.vn_begin_follower(7, ContentMask::rect(bounds), true);
            for index in 0..2 {
                scene.vn_layers.push(VnLayer::default());
                scene.vn_layer_effects.push(None);
                scene.vn_place_composite(index, bounds, reads);
            }
            [scene.vn_layers[0].order, scene.vn_layers[1].order]
        };
        let [first, second] = orders(true);
        assert!(first < second);
        let [first, second] = orders(false);
        assert_eq!(first, second);
    }
}
