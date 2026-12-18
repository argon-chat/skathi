//! Isolated layers (`gpui::VnLayer`), ported from the DirectX renderer: each
//! group draws into a frame-sized target of its own, cleared to transparent,
//! which is then composited over its parent through the layer's clip shape,
//! color matrix and text background stack.

use super::backdrop::{
    FrameTarget, ShaderModules, TargetTexture, capture_validation, create_target_texture,
    effects_advisory, pipeline_layout, render_pipeline,
};
use super::shader_bindings as slot;
use super::{GroupDraw, InstanceBinding, VN_LAYER_SHADERS, WgpuRendererCore, continue_pass};
use anyhow::Result;
use gpui::{Scene, VN_PRERENDER_SETS, VnLayer, VnTextBackground, vn_layer_flags};
use std::{collections::HashMap, mem::size_of};

/// Deeper groups draw inline, unclipped by their shape, as on DirectX.
pub(super) const MAX_DEPTH: usize = 8;

/// Frames the layer targets may sit unused before release.
const TARGET_RELEASE_FRAMES: u32 = 90;

/// Renders a snapshot no frame captured or painted may sit before release.
const SNAPSHOT_IDLE_RENDERS: u32 = 4;

const LAYER_WORDS: usize = 60;
const SEGMENT_WORDS: usize = 4;
const TEXT_BACKGROUND_WORDS: usize = 69;

const _: () = {
    assert!(size_of::<VnLayer>() == LAYER_WORDS * 4);
    assert!(size_of::<[f32; 4]>() == SEGMENT_WORDS * 4);
    assert!(size_of::<VnTextBackground>() == TEXT_BACKGROUND_WORDS * 4);
};

#[derive(Default)]
pub(super) struct VnLayerState {
    pipeline: PipelineState,
    plus_lighter_pipeline: PipelineState,
    /// One per nesting depth.
    targets: Vec<TargetTexture>,
    depth_used: usize,
    /// One per nesting depth that draws groups together before their
    /// parent's pass (`Scene::vn_prerendered_layers`).
    shared_targets: Vec<Option<TargetTexture>>,
    shared_depth_used: usize,
    /// How many groups are being drawn inline into their parent's target,
    /// at their parent's depth, whose shared targets are still to be read.
    inline: usize,
    idle_frames: u32,
    /// The captures' pixels by id (`Scene::vn_captures`); they outlive a
    /// resize and go with the device.
    snapshots: HashMap<u64, Snapshot>,
}

struct Snapshot {
    texture: TargetTexture,
    idle: u32,
}

#[derive(Default)]
enum PipelineState {
    #[default]
    Unbuilt,
    Ready(wgpu::RenderPipeline),
    Unavailable,
}

impl VnLayerState {
    pub(super) fn invalidate_pipelines(&mut self) {
        self.pipeline = PipelineState::Unbuilt;
        self.plus_lighter_pipeline = PipelineState::Unbuilt;
    }

    pub(super) fn invalidate_targets(&mut self) {
        self.targets.clear();
        self.shared_targets.clear();
    }

    fn trim_targets(&mut self) {
        if self.depth_used >= self.targets.len()
            && self.shared_depth_used >= self.shared_targets.len()
        {
            self.idle_frames = 0;
            return;
        }
        self.idle_frames += 1;
        if self.idle_frames >= TARGET_RELEASE_FRAMES {
            self.idle_frames = 0;
            self.targets.truncate(self.depth_used);
            self.shared_targets.truncate(self.shared_depth_used);
        }
    }
}

impl WgpuRendererCore {
    /// The frame's layers, then their clip segments and text backgrounds, as
    /// `shaders_vn_layer.wgsl` reads them. `None` when the frame has no layer
    /// or the transport cannot carry them; every group then draws inline.
    pub(super) fn write_vn_layers(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<Option<InstanceBinding>> {
        self.resources.vn_layers.depth_used = 0;
        self.resources.vn_layers.shared_depth_used = 0;
        if scene.vn_layers.is_empty() {
            return Ok(None);
        }
        if self.uses_texture_instance_data {
            effects_advisory(
                "`clip-path` shapes, `filter` color matrices and `background-clip: text` need \
                 storage buffers, which WebGL2 lacks; their content paints unclipped and unfiltered",
            );
            return Ok(None);
        }
        let segments_word = scene.vn_layers.len() * LAYER_WORDS;
        let text_word = segments_word + scene.vn_clip_segments.len() * SEGMENT_WORDS;
        let mut layers = scene.vn_layers.clone();
        for layer in &mut layers {
            layer.segment_start =
                (segments_word + layer.segment_start as usize * SEGMENT_WORDS) as u32;
            layer.pad[1] = (text_word + layer.pad[1] as usize * TEXT_BACKGROUND_WORDS) as u32;
        }
        let mut bytes = Vec::with_capacity(
            (text_word + scene.vn_text_backgrounds.len() * TEXT_BACKGROUND_WORDS) * 4,
        );
        // SAFETY: all three are `#[repr(C)]` records of 4-byte fields with no
        // padding (the sizes are asserted above), read as plain bytes.
        unsafe {
            bytes.extend_from_slice(Self::instance_bytes(&layers));
            bytes.extend_from_slice(Self::instance_bytes(&scene.vn_clip_segments));
            bytes.extend_from_slice(Self::instance_bytes(&scene.vn_text_backgrounds));
        }
        self.write_instance_binding("vn_layers_bind_group", instance_offset, &bytes)
            .map(Some)
    }

    /// One isolated layer: its group into the target one level deeper, then
    /// the composite over `frame`.
    pub(super) fn draw_vn_layer(
        &mut self,
        draw: &GroupDraw<'_>,
        index: usize,
        depth: usize,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameTarget,
        instance_offset: &mut u64,
    ) -> Result<()> {
        if let Some(effect) = draw.scene.vn_effect_layer(index) {
            return self.draw_vn_effect_layer(
                draw,
                index,
                effect,
                depth,
                encoder,
                frame,
                instance_offset,
            );
        }
        let layer = draw.scene.vn_layers[index];
        let group = layer.group as usize;
        if let Some(id) = layer.snapshot_id() {
            let Some(layers) = draw.layers else {
                return Ok(());
            };
            let Some(view) = self
                .resources
                .vn_layers
                .snapshots
                .get(&id)
                .map(|snapshot| snapshot.texture.view.clone())
            else {
                return Ok(());
            };
            let Some(pipeline) = self.vn_layer_pipeline(layer.flags) else {
                return Ok(());
            };
            self.vn_composite(
                &layers.bind_group,
                &pipeline,
                &view,
                None,
                index,
                encoder,
                frame,
            );
            return Ok(());
        }
        let Some(layers) = draw.layers else {
            return self.draw_group_inline(draw, group, depth, encoder, frame, instance_offset);
        };
        let masked = layer.fill_rule >> 1 != 0;
        if depth + usize::from(masked) >= MAX_DEPTH {
            effects_advisory(&format!(
                "`clip-path` shapes and masks nested more than {MAX_DEPTH} deep are not applied \
                 below that depth — the content inside paints unclipped"
            ));
            return self.draw_group_inline(draw, group, depth, encoder, frame, instance_offset);
        }
        let Some(pipeline) = self.vn_layer_pipeline(layer.flags) else {
            return self.draw_group_inline(draw, group, depth, encoder, frame, instance_offset);
        };

        let target =
            self.draw_group_offscreen(draw, group, depth, encoder, frame, instance_offset)?;
        let mask = if masked {
            Some(self.draw_group_offscreen(
                draw,
                group + 1,
                depth + 1,
                encoder,
                frame,
                instance_offset,
            )?)
        } else {
            None
        };
        let mask = mask.as_ref().map(|mask| &mask.view);
        self.vn_composite(
            &layers.bind_group,
            &pipeline,
            &target.view,
            mask,
            index,
            encoder,
            frame,
        );
        Ok(())
    }

    /// Layer `index`'s composite from `source` over `frame`, through `mask`
    /// when it has one.
    #[allow(clippy::too_many_arguments)]
    fn vn_composite(
        &self,
        layers: &wgpu::BindGroup,
        pipeline: &wgpu::RenderPipeline,
        source: &wgpu::TextureView,
        mask: Option<&wgpu::TextureView>,
        index: usize,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameTarget,
    ) {
        let texture = self.create_texture_bind_group("vn_layer_texture", source);
        let mask = match mask {
            Some(mask) => self.create_texture_bind_group("vn_layer_mask", mask),
            None => texture.clone(),
        };
        let mut pass = continue_pass(encoder, &frame.view, "vn_layer_composite");
        pass.set_pipeline(pipeline);
        pass.set_bind_group(slot::GROUP_GLOBALS, &self.resources.globals_bind_group, &[]);
        pass.set_bind_group(slot::GROUP_INSTANCES, layers, &[]);
        pass.set_bind_group(slot::GROUP_TEXTURES, &texture, &[]);
        pass.set_bind_group(slot::GROUP_MASK, &mask, &[]);
        pass.draw(0..4, index as u32..index as u32 + 1);
    }

    pub(super) fn finish_vn_layers(&mut self) {
        self.resources.vn_layers.trim_targets();
    }

    /// Each capture's group into a cleared target, its ink copied into the
    /// capture's snapshot; then snapshots unused for a few renders go.
    pub(super) fn draw_vn_captures(
        &mut self,
        draw: &GroupDraw<'_>,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameTarget,
        instance_offset: &mut u64,
    ) -> Result<()> {
        if self.uses_texture_instance_data {
            return Ok(());
        }
        let (width, height) = (frame.texture.width(), frame.texture.height());
        for capture in &draw.scene.vn_captures {
            let id = capture.info.id;
            let ink = capture.ink;
            let left = ink.origin.x.0.max(0.) as u32;
            let top = ink.origin.y.0.max(0.) as u32;
            let right = ((ink.origin.x.0 + ink.size.width.0).max(0.) as u32).min(width);
            let bottom = ((ink.origin.y.0 + ink.size.height.0).max(0.) as u32).min(height);
            if right <= left || bottom <= top {
                self.resources.vn_layers.snapshots.remove(&id);
                continue;
            }
            let target = self.draw_group_offscreen(
                draw,
                capture.group as usize,
                0,
                encoder,
                frame,
                instance_offset,
            )?;
            let (copy_width, copy_height) = (right - left, bottom - top);
            let reuse = self
                .resources
                .vn_layers
                .snapshots
                .get(&id)
                .is_some_and(|s| {
                    s.texture.texture.width() == copy_width
                        && s.texture.texture.height() == copy_height
                });
            if !reuse {
                let texture = create_target_texture(
                    &self.resources.device,
                    "vn_snapshot",
                    self.target_format,
                    copy_width,
                    copy_height,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                );
                self.resources
                    .vn_layers
                    .snapshots
                    .insert(id, Snapshot { texture, idle: 0 });
            }
            let Some(snapshot) = self.resources.vn_layers.snapshots.get_mut(&id) else {
                continue;
            };
            snapshot.idle = 0;
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &target.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: left,
                        y: top,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &snapshot.texture.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: copy_width,
                    height: copy_height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let state = &mut self.resources.vn_layers;
        if !state.snapshots.is_empty() {
            for layer in &draw.scene.vn_layers {
                if let Some(snapshot) = layer
                    .snapshot_id()
                    .and_then(|id| state.snapshots.get_mut(&id))
                {
                    snapshot.idle = 0;
                }
            }
            for snapshot in state.snapshots.values_mut() {
                snapshot.idle += 1;
            }
            state
                .snapshots
                .retain(|_, snapshot| snapshot.idle <= SNAPSHOT_IDLE_RENDERS);
        }
        Ok(())
    }

    /// The composite pipeline: source-over, or `plus-lighter`
    /// ([`vn_layer_flags::PLUS_LIGHTER`]).
    fn vn_layer_pipeline(&mut self, flags: u32) -> Option<wgpu::RenderPipeline> {
        let plus_lighter = flags & vn_layer_flags::PLUS_LIGHTER != 0;
        let format = self.target_format;
        let device = self.resources.device.clone();
        let layouts = &self.resources.bind_group_layouts;
        let state = &mut self.resources.vn_layers;
        let slot = if plus_lighter {
            &mut state.plus_lighter_pipeline
        } else {
            &mut state.pipeline
        };
        if let PipelineState::Unbuilt = slot {
            let layout = pipeline_layout(
                &device,
                "vn_layer_layout",
                &[
                    &layouts.globals,
                    &layouts.instances,
                    &layouts.texture,
                    &layouts.texture,
                ],
            );
            let blend = if plus_lighter {
                let add = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                };
                wgpu::BlendState {
                    color: add,
                    alpha: add,
                }
            } else {
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
            };
            *slot = match capture_validation(&device, || {
                let mut modules = ShaderModules::new(&device, &self.shaders, false);
                render_pipeline(
                    &device,
                    "vn_layer",
                    &layout,
                    &modules.stage("vn_layer_vertex", "vs_vn_layer", VN_LAYER_SHADERS),
                    &modules.stage("vn_layer_fragment", "fs_vn_layer", VN_LAYER_SHADERS),
                    format,
                    Some(blend),
                )
            }) {
                Ok(pipeline) => PipelineState::Ready(pipeline),
                Err(error) => {
                    effects_advisory(&format!(
                        "`clip-path` shapes, `filter` color matrices and `background-clip: text` \
                         are unavailable — their pipeline failed to build: {error:#}"
                    ));
                    PipelineState::Unavailable
                }
            };
        }
        match slot {
            PipelineState::Ready(pipeline) => Some(pipeline.clone()),
            PipelineState::Unbuilt | PipelineState::Unavailable => None,
        }
    }

    /// The target for `depth`, the frame's size; a backdrop drawn inside the
    /// group copies from it, so the group is its Backdrop Root.
    pub(super) fn vn_layer_target(&mut self, depth: usize, frame: &FrameTarget) -> FrameTarget {
        let (width, height) = (frame.texture.width(), frame.texture.height());
        let state = &mut self.resources.vn_layers;
        if state.targets.first().is_some_and(|target| {
            target.texture.width() != width || target.texture.height() != height
        }) {
            state.targets.clear();
        }
        while state.targets.len() <= depth {
            state.targets.push(create_target_texture(
                &self.resources.device,
                "vn_layer_target",
                self.target_format,
                width,
                height,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            ));
        }
        state.depth_used = state.depth_used.max(depth + 1);
        let target = &state.targets[depth];
        FrameTarget::layer(target.texture.clone(), target.view.clone(), frame.backdrop)
    }

    /// The shared target for `depth`, made only for the depths that use one.
    fn vn_shared_target(
        &mut self,
        depth: usize,
        set: usize,
        frame: &FrameTarget,
    ) -> wgpu::TextureView {
        let slot = depth * VN_PRERENDER_SETS + set;
        let (width, height) = (frame.texture.width(), frame.texture.height());
        let state = &mut self.resources.vn_layers;
        if state
            .shared_targets
            .iter()
            .flatten()
            .any(|target| target.texture.width() != width || target.texture.height() != height)
        {
            state.shared_targets.clear();
        }
        if state.shared_targets.len() <= slot {
            state.shared_targets.resize_with(slot + 1, || None);
        }
        state.shared_depth_used = state.shared_depth_used.max(slot + 1);
        state.shared_targets[slot]
            .get_or_insert_with(|| {
                create_target_texture(
                    &self.resources.device,
                    "vn_shared_layer_target",
                    self.target_format,
                    width,
                    height,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                )
            })
            .view
            .clone()
    }

    /// `group` drawn into its parent's target, at its parent's depth: it must
    /// not prerender into the shared targets its parent's later layers are
    /// still in.
    fn draw_group_inline(
        &mut self,
        draw: &GroupDraw<'_>,
        group: usize,
        depth: usize,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameTarget,
        instance_offset: &mut u64,
    ) -> Result<()> {
        self.resources.vn_layers.inline += 1;
        let drawn = self.draw_group(draw, group, depth, encoder, frame, None, instance_offset);
        self.resources.vn_layers.inline -= 1;
        drawn
    }

    /// Each shared set of `group`'s prerendered layers
    /// (`Scene::vn_prerendered_layers`) into a target of its own, cleared
    /// once, in one pass: by set, the target's bind group, or `None` where the
    /// set is empty or its layers cannot be composited from it.
    pub(super) fn prerender_vn_layers(
        &mut self,
        draw: &GroupDraw<'_>,
        group: usize,
        depth: usize,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameTarget,
    ) -> Result<[Option<wgpu::BindGroup>; VN_PRERENDER_SETS]> {
        let mut targets: [Option<wgpu::BindGroup>; VN_PRERENDER_SETS] = Default::default();
        if draw.layers.is_none() || depth >= MAX_DEPTH || self.resources.vn_layers.inline > 0 {
            return Ok(targets);
        }
        for (set, target) in targets.iter_mut().enumerate() {
            let layers = draw.scene.vn_prerendered_layers(group, set);
            if layers.is_empty()
                || layers.iter().any(|&index| {
                    self.vn_layer_pipeline(draw.scene.vn_layers[index].flags)
                        .is_none()
                })
            {
                continue;
            }
            let view = self.vn_shared_target(depth, set, frame);
            {
                let mut pass = draw.begin_pass(
                    encoder,
                    &view,
                    Some(wgpu::Color::TRANSPARENT),
                    "vn_shared_layers",
                );
                for &index in layers {
                    let layer = &draw.scene.vn_layers[index];
                    // Each group draws only where its composite samples: an
                    // antialiased edge past its ink stays out of its
                    // neighbours'.
                    let Some([x, y, width, height]) = shared_scissor(layer, frame) else {
                        continue;
                    };
                    pass.set_scissor_rect(x, y, width, height);
                    let source = layer.group as usize;
                    for batch in draw.scene.vn_batches(source) {
                        let gpui::VnBatch::Primitives(batch) = batch else {
                            continue;
                        };
                        let left = self.draw_plain_batch(draw, batch, &mut pass)?;
                        debug_assert!(left.is_none(), "a prerendered group is plain: {left:?}");
                    }
                }
                draw.end_pass(&mut pass);
            }
            *target = Some(self.create_texture_bind_group("vn_shared_layer_texture", &view));
        }
        Ok(targets)
    }

    /// Layer `index`'s composite from `source`, the bind group of the target
    /// its group was prerendered into, inside the pass already drawing.
    pub(super) fn composite_prerendered(
        &mut self,
        draw: &GroupDraw<'_>,
        index: usize,
        source: &wgpu::BindGroup,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        let (Some(layers), Some(pipeline)) = (
            draw.layers,
            self.vn_layer_pipeline(draw.scene.vn_layers[index].flags),
        ) else {
            return;
        };
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(slot::GROUP_GLOBALS, &self.resources.globals_bind_group, &[]);
        pass.set_bind_group(slot::GROUP_INSTANCES, &layers.bind_group, &[]);
        pass.set_bind_group(slot::GROUP_TEXTURES, source, &[]);
        pass.set_bind_group(slot::GROUP_MASK, source, &[]);
        pass.draw(0..4, index as u32..index as u32 + 1);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
mod tests {
    use super::*;
    use crate::WgpuHeadlessRenderer;
    use anyhow::Context as _;
    use gpui::{
        AtlasKey, BackdropBlurRect, Bounds, ContentMask, DevicePixels, MonochromeSprite,
        PlatformHeadlessRenderer, Quad, RenderSvgParams, Rgba, ScaledPixels, TransformationMatrix,
        VnCaptureInfo, VnClipGeometry, VnColorMatrix, VnFillRule, VnIsolation, VnSnapshotPaint,
        VnTextFill, VnTextPaint, linear_color_stop, linear_gradient, point, rgb, size,
    };
    use std::{borrow::Cow, sync::Arc};

    const SIDE: f32 = 64.;

    fn frame_size() -> gpui::Size<DevicePixels> {
        size(DevicePixels(SIDE as i32), DevicePixels(SIDE as i32))
    }

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(y)),
            size(ScaledPixels(width), ScaledPixels(height)),
        )
    }

    fn mask() -> ContentMask<ScaledPixels> {
        ContentMask::rect(bounds(0., 0., SIDE, SIDE))
    }

    fn quad(rect: Bounds<ScaledPixels>, color: Rgba) -> Quad {
        Quad {
            bounds: rect,
            background: color.into(),
            content_mask: mask(),
            ..Default::default()
        }
    }

    fn polygon(points: &[[f32; 2]]) -> Arc<VnClipGeometry> {
        let segments = (0..points.len())
            .map(|i| {
                let [x0, y0] = points[i];
                let [x1, y1] = points[(i + 1) % points.len()];
                [x0, y0, x1, y1]
            })
            .collect();
        let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN; 2]);
        for [x, y] in points {
            min = [min[0].min(*x), min[1].min(*y)];
            max = [max[0].max(*x), max[1].max(*y)];
        }
        Arc::new(VnClipGeometry {
            fill_rule: VnFillRule::NonZero,
            segments,
            bounds: bounds(min[0], min[1], max[0] - min[0], max[1] - min[1]),
        })
    }

    fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Arc<VnClipGeometry> {
        polygon(&[
            [x, y],
            [x + width, y],
            [x + width, y + height],
            [x, y + height],
        ])
    }

    fn isolation(
        geometry: Arc<VnClipGeometry>,
        matrix: Option<[f32; 20]>,
        linear_rgb: bool,
    ) -> VnIsolation {
        VnIsolation {
            geometry,
            color_matrix: matrix.map(|values| VnColorMatrix {
                group_id: 0,
                values,
                linear_rgb,
            }),
            text_paint: None,
            content_mask: mask(),
            capture: None,
            opacity: None,
        }
    }

    fn render(renderer: &mut WgpuHeadlessRenderer, mut scene: Scene) -> Result<image::RgbaImage> {
        scene.finish();
        renderer.render_scene_to_image(&scene, frame_size())
    }

    /// Over a transparent clear, as a transparent window draws.
    fn render_transparent(
        renderer: &mut WgpuHeadlessRenderer,
        scene: &Scene,
    ) -> Result<image::RgbaImage> {
        renderer.ensure_render_target(frame_size())?;
        let target = renderer
            .render_target
            .as_ref()
            .context("render target missing")?;
        let (texture, view) = (target.texture.clone(), target.view.clone());
        renderer.core.render_frame(
            scene,
            &texture,
            &view,
            frame_size(),
            false,
            wgpu::Color::TRANSPARENT,
            None,
        )?;
        renderer.read_image()
    }

    fn pixel(image: &image::RgbaImage, x: u32, y: u32) -> [u8; 4] {
        image.get_pixel(x, y).0
    }

    fn assert_close(actual: [u8; 4], expected: [u8; 4], what: &str) {
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 2),
            "{what}: {actual:?}, expected {expected:?}"
        );
    }

    const LUMINANCE: [f32; 20] = [
        0.2126, 0.7152, 0.0722, 0., 0., 0.2126, 0.7152, 0.0722, 0., 0., 0.2126, 0.7152, 0.0722, 0.,
        0., 0., 0., 0., 1., 0.,
    ];

    #[test]
    fn a_clip_path_cuts_its_group_to_the_shape() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0x0000ff)));
        scene.vn_push_isolation(isolation(
            polygon(&[[0., 0.], [SIDE, 0.], [0., SIDE]]),
            None,
            false,
        ));
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0xff0000)));
        scene.vn_pop_isolation();
        let image = render(&mut renderer, scene)?;

        assert_close(
            pixel(&image, 10, 10),
            [255, 0, 0, 255],
            "inside the triangle",
        );
        assert_close(
            pixel(&image, 40, 12),
            [255, 0, 0, 255],
            "inside, near the edge",
        );
        assert_close(
            pixel(&image, 54, 54),
            [0, 0, 255, 255],
            "outside the triangle",
        );
        let edge = pixel(&image, 31, 32);
        assert!(
            (100..156).contains(&edge[0]) && (100..156).contains(&edge[2]),
            "the edge is antialiased: {edge:?}"
        );
        Ok(())
    }

    #[test]
    fn fades_drawn_in_one_shared_pass_composite_in_paint_order() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let fade = || VnIsolation {
            opacity: Some(gpui::VnOpacity {
                group_id: 0,
                value: 0.5,
            }),
            ..isolation(rectangle(0., 0., SIDE, SIDE), None, false)
        };
        let mut scene = Scene::default();
        // Two cards apart, each a red box under a blue one; a green box
        // painted between them under the second; and a third card over the
        // first, which goes to a second shared target.
        for x in [0., 32.] {
            if x > 0. {
                scene.insert_primitive(quad(bounds(x, 0., 24., 24.), rgb(0x00ff00)));
            }
            scene.vn_push_isolation(fade());
            scene.insert_primitive(quad(bounds(x, 0., 24., 24.), rgb(0xff0000)));
            scene.insert_primitive(quad(bounds(x + 8., 0., 8., 24.), rgb(0x0000ff)));
            scene.vn_pop_isolation();
        }
        scene.vn_push_isolation(fade());
        scene.insert_primitive(quad(bounds(0., 16., 24., 24.), rgb(0xffffff)));
        scene.vn_pop_isolation();
        scene.finish();
        assert_eq!(scene.vn_prerendered_layers(0, 0), &[0, 1]);
        assert_eq!(scene.vn_prerendered_layers(0, 1), &[2]);
        let image = render_transparent(&mut renderer, &scene)?;

        assert_close(pixel(&image, 4, 4), [128, 0, 0, 128], "first card's red");
        assert_close(
            pixel(&image, 12, 4),
            [0, 0, 128, 128],
            "blue over red, faded once",
        );
        assert_close(pixel(&image, 36, 4), [128, 128, 0, 255], "red over green");
        assert_close(pixel(&image, 44, 4), [0, 128, 128, 255], "blue over green");
        assert_close(
            pixel(&image, 4, 20),
            [191, 128, 128, 191],
            "third over first",
        );
        assert_close(pixel(&image, 4, 36), [128, 128, 128, 128], "third alone");
        assert_eq!(pixel(&image, 60, 60), [0; 4], "nothing was painted there");
        Ok(())
    }

    #[test]
    fn a_color_matrix_filters_its_group_in_linear_or_srgb() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        for (x, linear_rgb) in [(0., true), (SIDE / 2., false)] {
            scene.vn_push_isolation(isolation(
                rectangle(x, 0., SIDE / 2., SIDE),
                Some(LUMINANCE),
                linear_rgb,
            ));
            scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0xff0000)));
            scene.vn_pop_isolation();
        }
        let image = render(&mut renderer, scene)?;

        // linear 0.2126 is sRGB 0.4985
        assert_close(pixel(&image, 16, 32), [127, 127, 127, 255], "linearRGB");
        assert_close(pixel(&image, 48, 32), [54, 54, 54, 255], "sRGB");
        Ok(())
    }

    #[test]
    fn nested_groups_clip_through_both_shapes_and_filter_once_each() -> Result<()> {
        let swap_red_blue = [
            0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 1., 0.,
        ];
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0x00ff00)));
        scene.vn_push_isolation(isolation(
            rectangle(0., 0., SIDE / 2., SIDE),
            Some(swap_red_blue),
            false,
        ));
        scene.vn_push_isolation(isolation(rectangle(0., 0., SIDE, SIDE / 2.), None, false));
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0xff0000)));
        scene.vn_pop_isolation();
        scene.vn_pop_isolation();
        let image = render(&mut renderer, scene)?;

        assert_close(pixel(&image, 16, 16), [0, 0, 255, 255], "inside both");
        assert_close(
            pixel(&image, 48, 16),
            [0, 255, 0, 255],
            "outside the outer shape",
        );
        assert_close(
            pixel(&image, 16, 48),
            [0, 255, 0, 255],
            "outside the inner shape",
        );
        Ok(())
    }

    #[test]
    fn a_backdrop_blur_in_a_group_reads_only_the_group() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0x000000)));
        scene.insert_primitive(quad(bounds(0., 0., SIDE / 2., SIDE), rgb(0xffffff)));
        scene.vn_push_isolation(isolation(rectangle(0., 0., SIDE, SIDE), None, false));
        scene.insert_primitive(BackdropBlurRect {
            bounds: bounds(8., 8., 48., 48.),
            content_mask: mask(),
            blur_radius: ScaledPixels(10.),
            ..Default::default()
        });
        scene.vn_pop_isolation();
        let image = render(&mut renderer, scene)?;

        assert_eq!(
            pixel(&image, 30, 32),
            [255; 4],
            "the page's edge stays sharp"
        );
        assert_eq!(
            pixel(&image, 33, 32),
            [0, 0, 0, 255],
            "the page's edge stays sharp"
        );
        Ok(())
    }

    fn snapshot_into(
        id: u64,
        rect: Bounds<ScaledPixels>,
        opacity: f32,
        plus_lighter: bool,
    ) -> VnSnapshotPaint {
        let (x, y) = (rect.origin.x.0, rect.origin.y.0);
        let (w, h) = (rect.size.width.0, rect.size.height.0);
        VnSnapshotPaint {
            id,
            to_unit: [1. / w, 0., -x / w, 0., 1. / h, -y / h],
            bounds: rect,
            content_mask: mask(),
            opacity,
            plus_lighter,
            in_place: false,
        }
    }

    #[test]
    fn a_capture_is_kept_and_composites_later_through_its_box() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let info = VnCaptureInfo {
            id: 7,
            border_box: bounds(20., 20., 20., 20.),
            transform: TransformationMatrix::unit(),
        };
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0xffffff)));
        scene.vn_push_isolation(VnIsolation {
            capture: Some(info),
            ..isolation(rectangle(0., 0., SIDE, SIDE), None, false)
        });
        scene.insert_primitive(quad(bounds(20., 20., 20., 20.), rgb(0xff0000)));
        scene.vn_pop_isolation();
        scene.finish();
        let ink = scene.vn_captures[0].ink;
        let image = renderer.render_scene_to_image(&scene, frame_size())?;
        assert_close(
            pixel(&image, 30, 30),
            [255; 4],
            "a capture does not paint the page",
        );

        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0xffffff)));
        scene.vn_insert_snapshot(snapshot_into(7, bounds(34., 34., 28., 28.), 1., false));
        scene.finish();
        scene.vn_resolve_snapshots(|id| (id == 7).then_some((info, ink)));
        let image = renderer.render_scene_to_image(&scene, frame_size())?;
        assert_close(
            pixel(&image, 48, 48),
            [255, 0, 0, 255],
            "the snapshot in its new box",
        );
        assert_close(
            pixel(&image, 30, 30),
            [255; 4],
            "nothing where it was captured",
        );

        let mut scene = Scene::default();
        scene.vn_push_isolation(isolation(rectangle(0., 0., SIDE, SIDE), None, false));
        for _ in 0..2 {
            scene.vn_insert_snapshot(snapshot_into(7, bounds(0., 0., SIDE, SIDE), 0.5, true));
        }
        scene.vn_pop_isolation();
        scene.finish();
        scene.vn_resolve_snapshots(|id| (id == 7).then_some((info, ink)));
        let image = render_transparent(&mut renderer, &scene)?;
        assert_close(
            pixel(&image, 32, 32),
            [255, 0, 0, 255],
            "plus-lighter halves sum to opaque",
        );
        Ok(())
    }

    /// The scene of gpui_platform_windows' `native_masks_multiply_by_alpha_or_luminance` and
    /// gpui_platform_apple's `masks_multiply_by_alpha_or_luminance`.
    #[test]
    fn masks_multiply_by_alpha_or_luminance() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let image = render(&mut renderer, mask_scene())?;

        assert_close(pixel(&image, 8, 16), [128, 0, 127, 255], "half alpha");
        assert_close(pixel(&image, 24, 16), [0, 0, 255, 255], "outside the mask");
        assert_close(pixel(&image, 40, 16), [182, 0, 73, 255], "green luminance");
        assert_close(pixel(&image, 8, 48), [0, 0, 255, 255], "an empty mask");
        assert_close(pixel(&image, 40, 40), [255, 0, 0, 255], "inside a clip");
        assert_close(
            pixel(&image, 56, 40),
            [0, 0, 255, 255],
            "masked inside a clip",
        );
        assert_eq!(
            renderer.core.resources.vn_layers.targets.len(),
            3,
            "a nested mask draws two levels down"
        );
        Ok(())
    }

    fn render_mask(layers: Vec<gpui::VnMaskLayer>) -> Result<image::RgbaImage> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0x0000ff)));
        scene.vn_push_isolation(isolation(rectangle(0., 0., SIDE, SIDE), None, false));
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0xff0000)));
        scene.vn_begin_mask(false);
        scene.vn_mask_layers(layers.into(), TransformationMatrix::unit(), 1.);
        scene.vn_pop_isolation();
        render(&mut renderer, scene)
    }

    fn image_layer(
        pixels: image::RgbaImage,
        side: f32,
        repeat_y: bool,
        fit: bool,
    ) -> gpui::VnMaskLayer {
        use gpui::px;
        let mask = gpui::RenderImage::new(vec![image::Frame::new(pixels)]);
        gpui::VnMaskLayer {
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(side), px(side))),
            clip: None,
            image: Some((Arc::new(mask), 0, (false, repeat_y), fit)),
            more: false,
            luminance: false,
            composite: 0,
            background: Default::default(),
        }
    }

    #[test]
    fn dithered_mask_subtraction_cannot_reduce_the_next_source() -> Result<()> {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 128]));
        let top = image_layer(pixels, SIDE, false, false);
        let opaque = gpui::VnMaskLayer {
            image: None,
            background: linear_gradient(
                90.,
                linear_color_stop(gpui::white(), 0.),
                linear_color_stop(gpui::white(), 1.),
            ),
            ..top.clone()
        };
        let image = render_mask(vec![
            opaque.clone(),
            gpui::VnMaskLayer {
                composite: 1,
                ..opaque
            },
            top,
        ])?;
        assert!(image.pixels().all(|pixel| pixel.0[0] >= 128));
        Ok(())
    }

    #[test]
    fn packed_mask_preserves_sparse_and_opaque_words() -> Result<()> {
        let covered = |x: u32| x % 8 == 0 || x % 8 >= 4;
        let pixels = image::RgbaImage::from_fn(SIDE as u32, SIDE as u32, |x, _| {
            image::Rgba([255, 255, 255, if covered(x) { 255 } else { 0 }])
        });
        let image = render_mask(vec![image_layer(pixels, SIDE, false, false)])?;
        for x in 0..SIDE as u32 {
            assert_close(
                pixel(&image, x, 16),
                if covered(x) {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                },
                "packed mask",
            );
        }
        Ok(())
    }

    #[test]
    fn fitted_mask_repeats_the_tile_including_its_transparent_margins() -> Result<()> {
        let pixels = image::RgbaImage::from_pixel(100, 50, image::Rgba([255; 4]));
        let image = render_mask(vec![image_layer(pixels, 32., true, true)])?;
        for y in 0..64 {
            assert_close(
                pixel(&image, 16, y),
                if (8..24).contains(&(y % 32)) {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                },
                "fitted mask",
            );
            assert_close(pixel(&image, 48, y), [0, 0, 255, 255], "no x repeat");
        }
        Ok(())
    }

    #[test]
    fn gradient_masks_composite_in_css_order() -> Result<()> {
        use gpui::{VnMaskLayer, px};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0x0000ff)));
        for op in 0..5 {
            for n in 2..=3 {
                let x = op as f32 * 12.;
                let y = (n - 2) as f32 * 32.;
                scene.vn_push_isolation(isolation(rectangle(x, y, 12., 32.), None, false));
                scene.insert_primitive(quad(bounds(x, y, 12., 32.), rgb(0xff0000)));
                scene.vn_begin_mask(false);
                let mut layers = Vec::new();
                for a in [0.4, 0.6, 0.8].into_iter().skip(3 - n) {
                    let color = gpui::white().opacity(a);
                    layers.push(VnMaskLayer {
                        bounds: Bounds::new(point(px(x), px(y)), size(px(12.), px(32.))),
                        clip: None,
                        image: None,
                        more: false,
                        luminance: false,
                        composite: if layers.is_empty() { 0 } else { op },
                        background: linear_gradient(
                            90.,
                            linear_color_stop(color, 0.),
                            linear_color_stop(color, 1.),
                        ),
                    });
                }
                scene.vn_mask_layers(layers.into(), TransformationMatrix::unit(), 1.);
                scene.vn_pop_isolation();
            }
        }
        let image = render(&mut renderer, scene)?;
        for (i, pair) in [
            [0.92, 0.952],
            [0.32, 0.512],
            [0.48, 0.192],
            [0.44, 0.488],
            [0.12, 0.032],
        ]
        .iter()
        .enumerate()
        {
            for (j, a) in pair.iter().enumerate() {
                let r = (a * 255.0_f32).round() as u8;
                assert_close(
                    pixel(&image, 6 + 12 * i as u32, 16 + 32 * j as u32),
                    [r, 0, 255 - r, 255],
                    "mask stack",
                );
            }
        }
        Ok(())
    }

    fn mask_scene() -> Scene {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0x0000ff)));

        scene.vn_push_isolation(isolation(rectangle(0., 0., 32., 32.), None, false));
        scene.insert_primitive(quad(bounds(0., 0., 32., 32.), rgb(0xff0000)));
        scene.vn_begin_mask(false);
        scene.insert_primitive(quad(bounds(0., 0., 16., 32.), gpui::rgba(0xffffff80)));
        scene.vn_pop_isolation();

        scene.vn_push_isolation(isolation(rectangle(32., 0., 32., 32.), None, false));
        scene.insert_primitive(quad(bounds(32., 0., 32., 32.), rgb(0xff0000)));
        scene.vn_begin_mask(true);
        scene.insert_primitive(quad(bounds(32., 0., 32., 32.), rgb(0x00ff00)));
        scene.vn_pop_isolation();

        scene.vn_push_isolation(isolation(rectangle(0., 32., 32., 32.), None, false));
        scene.insert_primitive(quad(bounds(0., 32., 32., 32.), rgb(0xff0000)));
        scene.vn_begin_mask(false);
        scene.vn_pop_isolation();

        scene.vn_push_isolation(isolation(rectangle(32., 32., 32., 32.), None, false));
        scene.vn_push_isolation(isolation(rectangle(32., 32., 32., 32.), None, false));
        scene.insert_primitive(quad(bounds(32., 32., 32., 32.), rgb(0xff0000)));
        scene.vn_begin_mask(false);
        scene.insert_primitive(quad(bounds(32., 32., 16., 32.), rgb(0xffffff)));
        scene.vn_pop_isolation();
        scene.vn_pop_isolation();
        scene
    }

    /// The scene of gpui_platform_windows' `native_nested_layers_apply_text_gradients_clips_and_color_matrix`.
    #[test]
    fn nested_layers_apply_text_gradients_clips_and_color_matrix() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let tile_size = size(DevicePixels(8), DevicePixels(8));
        let mut coverage = vec![255u8; 64];
        for y in 2..6 {
            for x in 2..6 {
                coverage[y * 8 + x] = 0;
            }
        }
        let tile = renderer
            .sprite_atlas()
            .get_or_insert_with(
                AtlasKey::Svg(RenderSvgParams {
                    path: "vn-layer-gradient-mask".into(),
                    size: tile_size,
                }),
                &mut || Ok(Some((tile_size, Cow::Borrowed(coverage.as_slice())))),
            )?
            .context("glyph mask tile was not allocated")?;
        let triangle = polygon(&[[4., 4.], [60., 4.], [4., 60.]]);
        let text_paint = Arc::new(VnTextPaint {
            fill: VnTextFill {
                group_id: 1,
                backgrounds: vec![linear_gradient(
                    90.,
                    linear_color_stop(rgb(0xff0000), 0.),
                    linear_color_stop(rgb(0x0000ff), 1.),
                )],
            },
            bounds: [0., 0., SIDE, SIDE],
            inverse: [1., 0., 0., 1., 0., 0.],
            scale_factor: 1.,
            geometry: triangle.clone(),
            content_mask: mask(),
        });
        let mut half_alpha = VnColorMatrix::IDENTITY;
        half_alpha[18] = 0.5;
        let mut scene = Scene::default();
        scene.vn_push_isolation(VnIsolation {
            text_paint: Some(text_paint),
            ..isolation(triangle, None, false)
        });
        scene.vn_push_isolation(VnIsolation {
            color_matrix: Some(VnColorMatrix {
                group_id: 2,
                values: half_alpha,
                linear_rgb: false,
            }),
            ..isolation(rectangle(0., 0., SIDE, SIDE), None, false)
        });
        scene.insert_primitive(MonochromeSprite {
            order: 0,
            raw_coverage: false.into(),
            tile,
            bounds: bounds(0., 0., SIDE, SIDE),
            content_mask: mask(),
            color: rgb(0xffffff).into(),
            transformation: TransformationMatrix::unit(),
            animation: gpui::SpriteAnimationId::NONE,
            pad: 0,
        });
        scene.vn_pop_isolation();
        scene.vn_pop_isolation();
        scene.finish();
        let image = render_transparent(&mut renderer, &scene)?;

        let left = pixel(&image, 8, 8);
        let right = pixel(&image, 46, 8);
        assert!(left[3].abs_diff(128) <= 2, "{left:?}");
        assert!(right[3].abs_diff(128) <= 2, "{right:?}");
        assert!(
            left[0] > left[2] + 30,
            "left side of the masked gradient must be red: {left:?}"
        );
        assert!(
            right[2] > right[0] + 20,
            "right side of the masked gradient must be blue: {right:?}"
        );
        assert_eq!(
            pixel(&image, 24, 24),
            [0; 4],
            "the atlas mask's hole must remain transparent"
        );
        assert_eq!(
            pixel(&image, 55, 55),
            [0; 4],
            "pixels outside the triangle clip must remain transparent"
        );

        // The colour matrix's plain group is drawn into the shared target
        // before the text scope's pass.
        let state = &renderer.core.resources.vn_layers;
        assert_eq!(state.targets.len(), 1);
        assert_eq!(state.shared_targets.iter().flatten().count(), 1);
        for _ in 0..TARGET_RELEASE_FRAMES {
            render_transparent(&mut renderer, &Scene::default())?;
        }
        let state = &renderer.core.resources.vn_layers;
        assert!(
            state.targets.is_empty() && state.shared_targets.is_empty(),
            "closed isolated groups must release their targets"
        );
        Ok(())
    }
}

/// Where layer `layer`'s composite samples a shared target the size of
/// `frame`, which its group draws inside of, as `[x, y, width, height]`;
/// `None` when that is nothing.
fn shared_scissor(layer: &gpui::VnLayer, frame: &FrameTarget) -> Option<[u32; 4]> {
    let bounds = layer.bounds;
    let (width, height) = (frame.texture.width() as f32, frame.texture.height() as f32);
    let left = bounds.origin.x.0.floor().clamp(0., width);
    let top = bounds.origin.y.0.floor().clamp(0., height);
    let right = (bounds.origin.x.0 + bounds.size.width.0)
        .ceil()
        .clamp(0., width);
    let bottom = (bounds.origin.y.0 + bounds.size.height.0)
        .ceil()
        .clamp(0., height);
    (right > left && bottom > top).then(|| {
        [
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        ]
    })
}
