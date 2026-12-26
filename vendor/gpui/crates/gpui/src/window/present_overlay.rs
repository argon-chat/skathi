use super::*;
use crate::scene::SpriteAnimationId;
use std::hash::Hasher;

/// Most rectangles [`VnPresent::changed`] holds; nearer ones are joined past it.
const MAX_CHANGED: usize = 64;

/// vue-native fork: quads drawn over each presented frame and part of no other: they never reach
/// the recording a cached view replays, layout or hit testing.
pub struct VnPresentOverlay {
    /// Whether to work out [`VnPresent::changed`].
    pub track_changes: bool,
    /// The quads over the frame about to be presented, in device pixels, the last on top.
    pub paint: Box<dyn FnMut(&VnPresent<'_>) -> Vec<Quad>>,
}

/// vue-native fork: the frame a [`VnPresentOverlay`] is asked to cover.
#[expect(missing_docs)]
pub struct VnPresent<'a> {
    pub scene: &'a Scene,
    /// The hitboxes of [`Window::set_hitbox_tag`], with their tags, in insertion order.
    pub hitboxes: &'a [(u32, Hitbox)],
    pub scale_factor: f32,
    pub viewport: Size<Pixels>,
    /// What differs from the frame presented before; empty unless `track_changes`.
    pub changed: &'a [Bounds<ScaledPixels>],
    /// Presented for the overlay alone ([`Window::vn_refresh_present_overlay`]).
    pub overlay_only: bool,
}

type Ink = (u64, Bounds<ScaledPixels>);

pub(super) struct PresentOverlay {
    overlay: VnPresentOverlay,
    /// The last frame's primitives, ordered by hash; `None` before the first.
    last: Option<Vec<Ink>>,
    /// The tiles overwritten in place, each with the frame that first showed its pixels.
    written: Vec<(AtlasTile, u64)>,
    frame: u64,
}

/// Presents the last frame again under a newly painted overlay.
pub(super) fn present_alone(window: AnyWindowHandle, cx: &mut crate::AsyncApp) {
    window
        .update(cx, |_, window, _| {
            window.vn_paint_present_overlay(true);
            window.vn_submit();
            window.vn_finish_drawings();
        })
        .with_context(|| format!("presenting the overlay of window {:?}", window.window_id()))
        .log_err();
}

impl Window {
    /// vue-native fork: covers every frame presented from now on, until `None`.
    pub fn vn_set_present_overlay(&mut self, overlay: Option<VnPresentOverlay>) {
        if overlay.is_none() && self.vn_present_overlay.is_none() {
            return;
        }
        self.vn_overlay_stale.set(false);
        self.rendered_frame.scene.vn_set_overlay(Vec::new());
        self.vn_present_overlay = overlay.map(|overlay| {
            Box::new(PresentOverlay {
                overlay,
                last: None,
                written: Vec::new(),
                frame: 0,
            })
        });
        self.request_present();
    }

    /// vue-native fork: has the platform's next frame paint the overlay again. If nothing else asked
    /// for that frame, it presents the last one again: nothing is drawn and no passive next-frame
    /// callback runs.
    pub fn vn_refresh_present_overlay(&mut self) {
        if self.vn_present_overlay.is_some() {
            self.vn_overlay_stale.set(true);
            self.invalidator.wake_platform();
        }
    }

    pub(super) fn vn_paint_present_overlay(&mut self, overlay_only: bool) {
        self.vn_overlay_stale.set(false);
        let Some(mut state) = self.vn_present_overlay.take() else {
            return;
        };
        let scene = &mut self.rendered_frame.scene;
        scene.vn_set_overlay(Vec::new());
        let mut changed = Vec::new();
        // The frame of an `overlay_only` present is the last one: comparing it would find only the
        // surfaces, which every frame redraws.
        if state.overlay.track_changes && !overlay_only {
            state.frame += 1;
            let mut ink = Vec::with_capacity(state.last.as_ref().map_or(0, Vec::len));
            vn_ink(
                scene,
                !self.vn_effect_ticks.is_empty(),
                &state.written,
                state.frame,
                &mut ink,
            );
            ink.sort_unstable_by_key(|(hash, _)| *hash);
            if let Some(last) = &state.last {
                changed = vn_changed(last, &ink);
            }
            state.last = Some(ink);
            state.written.retain(|(tile, _)| {
                scene.polychrome_sprites.iter().any(|s| s.tile == *tile)
                    || scene.vn_underlays.iter().any(|u| u.tile == *tile)
            });
        }
        let quads = (state.overlay.paint)(&VnPresent {
            scene,
            hitboxes: &self.rendered_frame.vn_tagged_hitboxes,
            scale_factor: self.scale_factor,
            viewport: self.viewport_size,
            changed: &changed,
            overlay_only,
        });
        self.rendered_frame.scene.vn_set_overlay(quads);
        self.vn_present_overlay = Some(state);
    }

    /// Whether a write replaced the pixels of the tile an image already had.
    pub(super) fn vn_tile_write(
        &mut self,
        before: Option<AtlasTile>,
        after: AtlasTile,
    ) -> TileWrite {
        if before != Some(after) {
            return TileWrite::Placed;
        }
        if let Some(state) = &mut self.vn_present_overlay
            && state.overlay.track_changes
        {
            let frame = state.frame + 1;
            match state.written.iter_mut().find(|(tile, _)| *tile == after) {
                Some((_, shown)) => *shown = frame,
                None => state.written.push((after, frame)),
            }
        }
        TileWrite::InPlace
    }
}

/// A hash of what each primitive draws, with the device pixels it can touch.
fn vn_ink(
    scene: &Scene,
    effects_run: bool,
    written: &[(AtlasTile, u64)],
    frame: u64,
    out: &mut Vec<Ink>,
) {
    let pixels = |tile: AtlasTile| {
        let written = written.iter().find(|(other, _)| *other == tile);
        written.map_or(0, |(_, frame)| *frame)
    };
    fn hash<T: Copy>(kind: u8, items: &[T], salt: u64) -> u64 {
        // SAFETY: `T` is a `repr(C)` instance of 4-byte fields with no padding, which the renderers
        // upload through the same view.
        let bytes = unsafe {
            std::slice::from_raw_parts(items.as_ptr().cast::<u8>(), std::mem::size_of_val(items))
        };
        let mut hasher = rustc_hash::FxHasher::default();
        hasher.write_u8(kind);
        hasher.write(bytes);
        hasher.write_u64(salt);
        hasher.finish()
    }
    let mut push = |hash: u64, bounds: Bounds<ScaledPixels>, mask: &ContentMask<ScaledPixels>| {
        let bounds = bounds.intersect(&mask.bounds);
        if !bounds.is_empty() {
            out.push((hash, bounds));
        }
    };
    macro_rules! each {
        ($kind:literal, $items:expr, |$item:ident| $bounds:expr) => {
            for item in $items {
                let mut $item = *item;
                $item.order = 0;
                push(hash($kind, &[$item], 0), $bounds, &$item.content_mask);
            }
        };
    }
    each!(0, &scene.shadows, |s| s
        .transformation
        .transform_bounds(s.bounds));
    each!(1, &scene.quads, |q| q
        .transformation
        .transform_bounds(q.bounds));
    each!(2, &scene.backdrop_blur_rects, |b| b.bounds);
    each!(3, &scene.underlines, |u| u
        .transformation
        .transform_bounds(u.bounds));
    for mesh in &scene.vn_meshes {
        let mut record = mesh.mesh;
        record.quad.order = 0;
        push(
            hash(8, &[record], hash(9, &mesh.points, 0)),
            record
                .quad
                .transformation
                .transform_bounds(record.quad.bounds),
            &record.quad.content_mask,
        );
    }
    for drawing in &scene.vn_drawings {
        let state = drawing.drawing.lock();
        push(
            hash(12, &state.views(drawing), state.version()),
            drawing.transformation.transform_bounds(drawing.bounds),
            &drawing.content_mask,
        );
    }
    each!(4, &scene.subpixel_sprites, |s| s
        .transformation
        .transform_bounds(s.bounds));
    for (index, layer) in scene.vn_layers.iter().enumerate() {
        let mut layer = *layer;
        (layer.order, layer.group) = (0, 0);
        push(
            hash(5, &[layer], 0),
            scene.vn_layer_extent(index),
            &layer.content_mask,
        );
    }
    for sprite in &scene.monochrome_sprites {
        let mut sprite = *sprite;
        sprite.order = 0;
        sprite.animation = SpriteAnimationId::default();
        push(
            hash(6, &[sprite], 0),
            sprite.transformation.transform_bounds(sprite.bounds),
            &sprite.content_mask,
        );
    }
    for sprite in &scene.polychrome_sprites {
        let mut sprite = *sprite;
        sprite.order = 0;
        push(
            hash(7, &[sprite], pixels(sprite.tile)),
            sprite.transformation.transform_bounds(sprite.bounds),
            &sprite.content_mask,
        );
    }
    let effects = scene
        .effect_quads
        .iter()
        .chain(scene.vn_effect_draws.iter().map(|draw| &draw.quad));
    for quad in effects {
        let mut quad = *quad;
        quad.order = 0;
        if !effects_run {
            quad.time = 0.;
        }
        let colors = hash(8, scene.vn_effect_quad_colors(&quad), 0);
        quad.pad = 0;
        push(hash(8, &[quad], colors), quad.bounds, &quad.content_mask);
    }
    for underlay in &scene.vn_underlays {
        let mut underlay = *underlay;
        underlay.order = 0;
        let mask = ContentMask {
            bounds: underlay.clip,
            ..Default::default()
        };
        push(
            hash(11, &[underlay], pixels(underlay.tile)),
            underlay.bounds,
            &mask,
        );
    }
    for path in &scene.paths {
        let (bounds, paint, curves) = path.vn_ink();
        push(
            hash(9, &[*paint], hash(9, curves, 0)),
            bounds,
            &paint.content_mask,
        );
    }
    for surface in &scene.surfaces {
        push(
            hash(10, &[surface.bounds], frame),
            surface.bounds,
            &surface.content_mask,
        );
    }
}

/// The bounds of what only one of two lists ordered by hash holds, joined where they meet.
fn vn_changed(last: &[Ink], next: &[Ink]) -> Vec<Bounds<ScaledPixels>> {
    let mut out: Vec<Bounds<ScaledPixels>> = Vec::new();
    let (mut a, mut b) = (0, 0);
    while a < last.len() || b < next.len() {
        let bounds = match (last.get(a), next.get(b)) {
            (Some(x), Some(y)) if x.0 == y.0 => {
                (a, b) = (a + 1, b + 1);
                continue;
            }
            (Some(x), y) if y.is_none_or(|y| x.0 < y.0) => {
                a += 1;
                x.1
            }
            (_, Some(y)) => {
                b += 1;
                y.1
            }
            _ => break,
        };
        vn_join(&mut out, bounds);
    }
    out
}

fn vn_join(out: &mut Vec<Bounds<ScaledPixels>>, mut bounds: Bounds<ScaledPixels>) {
    let area = |b: &Bounds<ScaledPixels>| b.size.width.0 * b.size.height.0;
    loop {
        let near = bounds.dilate(ScaledPixels(2.));
        let mut meets = out.iter().position(|other| other.intersects(&near));
        if meets.is_none() && out.len() >= MAX_CHANGED {
            meets = (0..out.len()).min_by(|&i, &j| {
                let growth = |i: usize| area(&out[i].union(&bounds)) - area(&out[i]);
                growth(i).total_cmp(&growth(j))
            });
        }
        let Some(at) = meets else { break };
        bounds = bounds.union(&out.swap_remove(at));
    }
    out.push(bounds);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: size(ScaledPixels(w), ScaledPixels(h)),
        }
    }

    #[test]
    fn only_what_one_frame_holds_is_changed() {
        let kept = (3, rect(0., 0., 500., 500.));
        let gone = (1, rect(10., 10., 5., 5.));
        let moved = (7, rect(100., 10., 5., 5.));
        assert_eq!(
            vn_changed(&[gone, kept], &[kept, moved]),
            vec![gone.1, moved.1]
        );
        assert!(vn_changed(&[gone, kept, kept], &[gone, kept, kept]).is_empty());
        assert_eq!(vn_changed(&[kept, kept], &[kept]), vec![kept.1]);
    }

    #[test]
    fn pixels_written_in_place_change_one_frame() {
        let tile = AtlasTile {
            texture_id: crate::AtlasTextureId {
                index: 0,
                kind: crate::AtlasTextureKind::Polychrome,
            },
            tile_id: crate::TileId(1),
            padding: 0,
            bounds: Bounds::default(),
        };
        let mut scene = Scene::default();
        scene.vn_underlays.push(crate::VnUnderlay {
            order: 0,
            sampling: 0,
            tile,
            bounds: rect(0., 0., 50., 50.),
            clip: rect(0., 0., 20., 50.),
            corner_radii: Default::default(),
            content: rect(0., 0., 50., 50.),
            opacity: 1.,
            flags: 0,
            key: [0; 2],
            pad: [0; 2],
        });
        let ink = |written: &[(AtlasTile, u64)], frame| {
            let mut out = Vec::new();
            vn_ink(&scene, false, written, frame, &mut out);
            out
        };
        let shown = [(tile, 2)];
        let shape = rect(0., 0., 20., 50.);
        assert_eq!(vn_changed(&ink(&[], 1), &ink(&shown, 2)), vec![shape]);
        assert!(vn_changed(&ink(&shown, 2), &ink(&shown, 3)).is_empty());
    }

    #[test]
    fn changed_regions_join_and_stay_few() {
        let row: Vec<Ink> = (0..10)
            .map(|i| (i, rect(i as f32 * 10., 0., 10., 4.)))
            .collect();
        assert_eq!(vn_changed(&[], &row), vec![rect(0., 0., 100., 4.)]);
        let sparse: Vec<Ink> = (0..400)
            .map(|i| {
                (
                    i,
                    rect((i % 20) as f32 * 50., (i / 20) as f32 * 50., 5., 5.),
                )
            })
            .collect();
        let joined = vn_changed(&[], &sparse);
        assert!(joined.len() <= MAX_CHANGED);
        assert!(
            sparse
                .iter()
                .all(|(_, ink)| joined.iter().any(|b| b.union(ink) == *b))
        );
    }
}
