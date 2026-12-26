use super::*;
use crate::vn_drawing::KnownLook;
use crate::{
    HUGE, VnDrawing, VnDrawingPlace, VnGlyphAtlas, VnGlyphLook, VnImagePages, VnPaintedDrawing,
    VnRecorded,
};
use parking_lot::Mutex;

impl Window {
    /// vue-native fork: paints `drawing` in the element's place in the page's order, under the
    /// current clip, transform and opacity.
    pub fn vn_paint_drawing(&mut self, place: VnDrawingPlace, drawing: &Arc<VnDrawing>) {
        self.invalidator.debug_assert_paint();
        let shown: Vec<_> = drawing
            .lock()
            .images()
            .map(|(image, frame, texture)| (image.clone(), frame, texture))
            .collect();
        for (image, frame, texture) in shown {
            let size = image.size(frame);
            let bytes = size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4;
            self.next_frame.painted_images.push(RenderImageParams {
                image_id: image.id,
                frame_index: frame,
            });
            self.image_atlas_cache
                .record_painted(&image, frame, texture, bytes);
        }
        let glyphs = self
            .vn_glyph_atlas
            .get_or_insert_with(|| {
                let most = self.sprite_atlas.vn_max_texture_size();
                Arc::new(Mutex::new(VnGlyphAtlas::new(most)))
            })
            .clone();
        let images = self
            .vn_image_pages
            .get_or_insert_with(|| {
                let most = self.sprite_atlas.vn_max_texture_size();
                Arc::new(Mutex::new(VnImagePages::new(most)))
            })
            .clone();
        let painted = VnPaintedDrawing {
            order: 0,
            bounds: self.snap_bounds(place.bounds),
            content_mask: self.snapped_content_mask(),
            transformation: self.element_transform,
            origin: place.origin.scale(self.scale_factor()),
            scale: self.scale_factor(),
            opacity: self.element_opacity(),
            drawing: drawing.clone(),
            glyphs,
            images,
        };
        self.next_frame.scene.insert_primitive(painted);
    }

    /// vue-native fork: the bytes of the textures with the images of this window's drawings.
    pub fn vn_image_bytes(&self) -> u64 {
        (self.vn_image_pages.as_ref()).map_or(0, |pages| pages.lock().bytes())
    }

    /// vue-native fork: the light limit in force where the page is painted now
    /// ([`Self::vn_with_light_limit`]).
    pub fn vn_light_limit(&self) -> Option<f32> {
        self.vn_light_limit
    }

    /// vue-native fork: the scale the element drawn now has on the device, with its transform.
    pub fn vn_device_scale(&self) -> f32 {
        let [[a, b], [c, d]] = self.element_transform.rotation_scale;
        self.scale_factor() * (a * d - b * c).abs().sqrt()
    }

    /// Brings the drawings of the frame about to be presented up to date.
    pub(super) fn vn_prepare_drawings(&self) {
        let now = Instant::now();
        let drawings = &self.rendered_frame.scene.vn_drawings;
        if let Some(images) = &self.vn_image_pages {
            images.lock().purge();
        }
        let prepare = |painted: &VnPaintedDrawing| {
            let mut state = painted.drawing.lock();
            state.prepare(painted, &self.text_system, &*self.sprite_atlas, now);
            state.is_starved()
        };
        for painted in drawings {
            if !prepare(painted) {
                continue;
            }
            let own = painted.drawing.id();
            let others = drawings.iter().filter(|other| other.drawing.id() != own);
            if others.fold(false, |freed, other| {
                other.drawing.lock().yield_tiles(other) || freed
            }) {
                prepare(painted);
            }
        }
    }

    /// Asks for one more frame while a drawing has pictures left to make or to copy.
    pub(super) fn vn_finish_drawings(&self) {
        let mut drawings = self.rendered_frame.scene.vn_drawings.iter();
        if drawings.any(|painted| painted.drawing.lock().is_unfinished()) {
            self.want_frame();
            self.request_present();
        }
    }

    /// vue-native fork: runs `paint` into a list instead of the scene, without snapping to device
    /// pixels, clips and transforms of the page left out. It works outside a draw as well.
    pub fn vn_record(
        &mut self,
        mut into: Vec<VnRecorded>,
        paint: impl FnOnce(&mut Self),
    ) -> Vec<VnRecorded> {
        into.clear();
        let transform = mem::replace(&mut self.element_transform, TransformationMatrix::unit());
        let opacity = mem::replace(&mut self.element_opacity, 1.);
        let masks = mem::take(&mut self.content_mask_stack);
        self.content_mask_stack.push(ContentMask::rect(Bounds {
            origin: point(px(-HUGE), px(-HUGE)),
            size: size(px(HUGE * 2.), px(HUGE * 2.)),
        }));
        self.next_frame.scene.vn_recording = Some(into);
        self.next_frame.scene.vn_recorded_look = None;
        // Clips and groups are only opened in the paint phase.
        let phase = self.invalidator.draw_phase();
        self.invalidator.set_phase(DrawPhase::Paint);
        paint(self);
        self.invalidator.set_phase(phase);
        self.content_mask_stack = masks;
        self.element_opacity = opacity;
        self.element_transform = transform;
        self.next_frame
            .scene
            .vn_recording
            .take()
            .unwrap_or_default()
    }

    #[inline]
    pub(crate) fn vn_is_recording(&self) -> bool {
        self.next_frame.scene.vn_recording.is_some()
    }

    pub(super) fn vn_record_item(&mut self, item: VnRecorded) {
        if let Some(recording) = &mut self.next_frame.scene.vn_recording {
            recording.push(item);
        }
    }

    /// vue-native fork: leaves a [`VnRecorded::Mark`] in the recording under way.
    pub fn vn_record_mark(&mut self, id: u32) {
        let mask = self.content_mask();
        let clip = (mask.bounds.size.width.0 < HUGE || mask.is_rounded()).then_some(mask);
        let opacity = self.element_opacity();
        self.vn_record_item(match self.element_transform.is_unit() {
            true => VnRecorded::Mark { id, clip, opacity },
            false => VnRecorded::Unsupported("transform on a box with canvas calls inside"),
        });
    }

    pub(super) fn vn_record_glyph(
        &mut self,
        origin: Point<Pixels>,
        font_id: FontId,
        glyph_id: GlyphId,
        font_size: Pixels,
        color: Hsla,
        emoji: bool,
        blur_radius: Option<Pixels>,
    ) {
        if !self.element_transform.is_unit() {
            self.vn_record_item(VnRecorded::Unsupported("transform on text"));
            return;
        }
        let plain = VnGlyphLook {
            font_id,
            font_size,
            color,
            emoji,
            shadow: blur_radius.map(|radius| radius.0 / 2.),
            mode: 0,
            dilation: 0,
        };
        let light = self.next_frame.scene.vn_light_limit;
        let opacity = self.element_opacity();
        let look = match &self.next_frame.scene.vn_recorded_look {
            Some(known)
                if known.plain == plain && known.opacity == opacity && known.light == light =>
            {
                known.look
            }
            _ => {
                let look = self.vn_glyph_look(plain);
                self.next_frame.scene.vn_recorded_look = Some(KnownLook {
                    plain,
                    opacity,
                    light,
                    look,
                });
                look
            }
        };
        let mask = self.content_mask_stack.last();
        let Some(recording) = &mut self.next_frame.scene.vn_recording else {
            return;
        };
        match (recording.last_mut(), mask) {
            (Some(VnRecorded::Glyphs(l, m, glyphs)), Some(mask)) if *l == look && m == mask => {
                glyphs.push((glyph_id, origin))
            }
            _ => {
                let mask = self.content_mask();
                let mut glyphs = Vec::with_capacity(16);
                glyphs.push((glyph_id, origin));
                self.vn_record_item(VnRecorded::Glyphs(look, mask, glyphs));
            }
        }
    }

    /// `plain` as the text styles in force, the opacity and the limit of light have it.
    fn vn_glyph_look(&self, plain: VnGlyphLook) -> VnGlyphLook {
        let color = plain.color;
        let luminance = self
            .text_style_stack
            .iter()
            .rev()
            .find_map(|style| style.text_contrast)
            .is_some_and(|contrast| matches!(contrast, crate::TextContrast::Luminance));
        let light = self.next_frame.scene.vn_light_limit;
        VnGlyphLook {
            color: light
                .map_or(color, |limit| color.vn_clip_light(limit))
                .opacity(self.element_opacity()),
            mode: match plain.shadow.is_some() || self.text_system().linear_glyph_coverage() {
                true => 1,
                false => u32::from(luminance) * 2,
            },
            dilation: match plain.emoji {
                true => 0,
                false => self.glyph_dilation(color),
            },
            ..plain
        }
    }

    /// vue-native fork: changes the cursor over `hitbox` without a draw. The next draw asks its
    /// element again.
    pub fn vn_set_hitbox_cursor(&mut self, hitbox: HitboxId, style: CursorStyle, cx: &mut App) {
        let styles = &mut self.rendered_frame.cursor_styles;
        match styles.iter_mut().rfind(|s| s.hitbox_id == Some(hitbox)) {
            Some(request) => request.style = style,
            None => styles.push(CursorStyleRequest {
                hitbox_id: Some(hitbox),
                style,
            }),
        }
        self.reset_cursor_style(cx);
    }

    /// How a kept picture draws text in `color` with the current text style: the mode and the
    /// dilation of [`VnGlyphLook`].
    pub fn vn_glyph_style(&self, color: Hsla) -> (u32, u8) {
        let mode = u32::from(self.text_system().linear_glyph_coverage());
        (mode, self.glyph_dilation(color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TestAppContext, VnImage, VnPartPaint, canvas};

    struct Shown(Arc<VnDrawing>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let drawing = self.0.clone();
            let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                let origin = bounds.origin;
                window.vn_paint_drawing(VnDrawingPlace { bounds, origin }, &drawing);
            };
            canvas(|_, _, _| (), paint).size_full()
        }
    }

    /// The renderer of a test window draws nothing, so the test copies.
    #[gpui::test]
    fn an_idle_window_gets_the_frames_a_large_image_takes(cx: &mut TestAppContext) {
        const SIDE: u32 = 2048;
        let image = VnImage::new([SIDE; 2], vec![9; (SIDE * SIDE * 4) as usize]);
        let drawing = Arc::new(VnDrawing::default());
        {
            let mut state = drawing.lock();
            let world = state.add_world().unwrap();
            let part = state.add_part(world);
            let mut paint = VnPartPaint::default();
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(9.), px(9.)));
            let source = [0., 0., SIDE as f32, SIDE as f32];
            paint.picture(&image, source, bounds, false, 1.);
            assert!(state.store_part(part, &mut paint).is_ok());
            state.set_order(&[part]);
        }
        let window = cx.add_window(|_, _| Shown(drawing));
        let platform = cx.test_window(window.into());
        let (mut synced, mut rows, mut frames) = (0, 0, 0);
        loop {
            let wakes = platform.frame_wake_count();
            platform.simulate_frame_request(crate::RequestFrameOptions {
                require_presentation: true,
                ..Default::default()
            });
            let wanted = window.update(cx, |_, window, _| {
                let painted = window.rendered_frame.scene.vn_drawings[0].clone();
                painted
                    .drawing
                    .lock()
                    .follow_pictures(&painted, &mut synced);
                let mut pages = painted.images.lock();
                let copied = pages.take_changes(|copy| {
                    rows += copy.rect[3] * u32::from(copy.level == 0);
                    Ok::<_, &str>(())
                });
                assert!(copied);
                window.needs_present.get()
            });
            if !wanted.unwrap() {
                break;
            }
            assert!(platform.frame_wake_count() > wakes);
            frames += 1;
            assert!(frames < 20);
        }
        assert!(frames > 1);
        assert_eq!(rows, SIDE);
    }
}
