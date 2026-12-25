//! Isolated layers (`gpui::VnLayer`), ported from the DirectX and wgpu
//! renderers: each group draws into a frame-sized target of its own, cleared
//! to transparent, which is then composited over its parent through the
//! layer's clip shape, color matrix and text background stack.

use super::backdrop::{FrameTarget, create_target_texture, effects_advisory};
use super::vn_effect::TRANSPARENT;
use super::{
    GroupDraw, InstanceBinding, InstanceBufferWriter, Library, MetalRenderer, VnLayerInputIndex,
    build_path_sprite_pipeline_state, build_premultiplied_pipeline_state,
    new_command_encoder_for_texture,
};
use anyhow::{Context as _, Result};
use gpui::{Scene, VN_PRERENDER_SETS, VnBatch, vn_layer_flags};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVMetalTexture;
use objc2_metal::{
    MTLBlendFactor, MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandEncoder, MTLOrigin,
    MTLPrimitiveType, MTLRenderCommandEncoder, MTLRenderPipelineState, MTLScissorRect, MTLSize,
    MTLTexture, MTLTextureUsage,
};
use std::{collections::HashMap, mem, ptr};

/// Deeper groups draw inline, unclipped by their shape, as on DirectX.
pub(super) const MAX_DEPTH: usize = 8;

/// Frames the layer targets may sit unused before release.
const TARGET_RELEASE_FRAMES: u32 = 90;

/// Renders a snapshot may go uncaptured and unpainted before release.
const SNAPSHOT_IDLE_RENDERS: u32 = 4;

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

#[derive(Default)]
pub(super) struct VnLayerState {
    library: Option<Library>,
    pipeline: PipelineState,
    plus_lighter: PipelineState,
    /// One per nesting depth.
    targets: Vec<Texture>,
    depth_used: usize,
    /// One per nesting depth, for the groups drawn together before their
    /// parent's pass (`Scene::vn_prerendered_layers`).
    shared_targets: Vec<Option<Texture>>,
    shared_depth_used: usize,
    /// How many groups are being drawn inline into their parent's target,
    /// at their parent's depth, whose shared targets are still to be read.
    pub(super) inline: usize,
    idle_frames: u32,
    /// What captures keep (`Scene::vn_captures`), by id; they outlive a resize.
    snapshots: HashMap<u64, Snapshot>,
}

impl VnLayerState {
    pub(super) fn reset_pipelines(&mut self) {
        self.library = None;
        self.pipeline = PipelineState::Unbuilt;
        self.plus_lighter = PipelineState::Unbuilt;
    }
}

struct Snapshot {
    texture: Texture,
    idle: u32,
}

#[derive(Default)]
enum PipelineState {
    #[default]
    Unbuilt,
    Ready(Retained<ProtocolObject<dyn MTLRenderPipelineState>>),
    Unavailable,
}

/// The frame's layers, clip segments and text backgrounds.
pub(super) struct VnLayerBindings {
    layers: InstanceBinding,
    segments: InstanceBinding,
    text_backgrounds: InstanceBinding,
}

impl MetalRenderer {
    /// `None` when the frame has no layer.
    pub(super) fn write_vn_layers(
        &mut self,
        scene: &Scene,
        writer: &mut InstanceBufferWriter,
    ) -> Result<Option<VnLayerBindings>> {
        self.vn_layers.depth_used = 0;
        self.vn_layers.shared_depth_used = 0;
        if scene.vn_layers.is_empty() {
            return Ok(None);
        }
        Ok(Some(VnLayerBindings {
            layers: writer.write(&scene.vn_layers)?,
            segments: writer.write(&scene.vn_clip_segments)?,
            text_backgrounds: writer.write(&scene.vn_text_backgrounds)?,
        }))
    }

    /// One isolated layer: its group into the target one level deeper, then
    /// the composite over `frame`. Ends every encoder it opens.
    pub(super) fn draw_vn_layer(
        &mut self,
        draw: &GroupDraw<'_>,
        index: usize,
        depth: usize,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        frame: &FrameTarget,
        writer: &mut InstanceBufferWriter,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<()> {
        if let Some(effect) = draw.scene.vn_effect_layer(index) {
            return self.draw_vn_effect_layer(
                draw,
                index,
                effect,
                depth,
                command_buffer,
                frame,
                writer,
                surface_textures,
            );
        }
        let layer = draw.scene.vn_layers[index];
        if let Some(id) = layer.snapshot_id() {
            let Some(bindings) = draw.layers else {
                return Ok(());
            };
            let Some(texture) = self.vn_layers.snapshots.get(&id).map(|s| s.texture.clone()) else {
                return Ok(());
            };
            let Some(pipeline) = self.vn_composite_pipeline(layer.flags) else {
                return Ok(());
            };
            return encode_composite(
                bindings,
                &pipeline,
                &texture,
                None,
                index,
                command_buffer,
                frame,
                draw.viewport_size,
            );
        }
        let group = layer.group as usize;
        let inline = |this: &mut Self,
                      writer: &mut InstanceBufferWriter,
                      surfaces: &mut Vec<CFRetained<CVMetalTexture>>| {
            // Drawn at its parent's depth, the group must not prerender into
            // the shared targets its parent's later layers are still in.
            this.vn_layers.inline += 1;
            let drawn = this.draw_group(
                draw,
                group,
                depth,
                command_buffer,
                frame,
                None,
                writer,
                surfaces,
            );
            this.vn_layers.inline -= 1;
            drawn
        };
        let Some(bindings) = draw.layers else {
            return inline(self, writer, surface_textures);
        };
        let masked = layer.fill_rule >> 1 != 0;
        if depth + usize::from(masked) >= MAX_DEPTH {
            effects_advisory(&format!(
                "`clip-path` shapes, masks and `filter` nested more than {MAX_DEPTH} deep are not \
                 applied below that depth: the content inside paints without them"
            ));
            return inline(self, writer, surface_textures);
        }
        let Some(pipeline) = self.vn_composite_pipeline(layer.flags) else {
            return inline(self, writer, surface_textures);
        };

        let target = self.draw_group_offscreen(
            draw,
            group,
            depth,
            command_buffer,
            frame,
            writer,
            surface_textures,
        )?;
        let mask = if masked {
            Some(self.draw_group_offscreen(
                draw,
                group + 1,
                depth + 1,
                command_buffer,
                frame,
                writer,
                surface_textures,
            )?)
        } else {
            None
        };
        encode_composite(
            bindings,
            &pipeline,
            &target.texture,
            mask.as_ref().map(|mask| &*mask.texture),
            index,
            command_buffer,
            frame,
            draw.viewport_size,
        )
    }

    /// Each capture's group into a cleared target, its ink copied into the
    /// capture's snapshot, before anything samples it this frame.
    pub(super) fn draw_vn_captures(
        &mut self,
        draw: &GroupDraw<'_>,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        frame: &FrameTarget,
        writer: &mut InstanceBufferWriter,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<()> {
        let (frame_width, frame_height) = (frame.texture.width(), frame.texture.height());
        for capture in &draw.scene.vn_captures {
            let ink = capture.ink;
            let left = ink.origin.x.0.max(0.) as usize;
            let top = ink.origin.y.0.max(0.) as usize;
            let right = ((ink.origin.x.0 + ink.size.width.0).max(0.) as usize).min(frame_width);
            let bottom = ((ink.origin.y.0 + ink.size.height.0).max(0.) as usize).min(frame_height);
            let id = capture.info.id;
            if right <= left || bottom <= top {
                self.vn_layers.snapshots.remove(&id);
                continue;
            }
            let target = self.draw_group_offscreen(
                draw,
                capture.group as usize,
                0,
                command_buffer,
                frame,
                writer,
                surface_textures,
            )?;
            let (width, height) = (right - left, bottom - top);
            let reuse = self
                .vn_layers
                .snapshots
                .get(&id)
                .is_some_and(|s| s.texture.width() == width && s.texture.height() == height);
            if !reuse {
                let texture = create_target_texture(
                    &self.device,
                    "vn_snapshot",
                    width,
                    height,
                    MTLTextureUsage::ShaderRead,
                    self.target_format,
                )?;
                self.vn_layers
                    .snapshots
                    .insert(id, Snapshot { texture, idle: 0 });
            }
            let snapshot = self.vn_layers.snapshots.get_mut(&id).context("snapshot")?;
            snapshot.idle = 0;
            let blit = command_buffer
                .blitCommandEncoder()
                .context("creating snapshot blit encoder")?;
            // SAFETY: both are retained 2D textures in the frame's format; the region lies
            // within the frame-sized target and is the snapshot's size.
            unsafe {
                blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                    &target.texture,
                    0,
                    0,
                    MTLOrigin { x: left, y: top, z: 0 },
                    MTLSize { width, height, depth: 1 },
                    &snapshot.texture,
                    0,
                    0,
                    MTLOrigin { x: 0, y: 0, z: 0 },
                );
            }
            blit.endEncoding();
        }
        Ok(())
    }

    pub(super) fn finish_vn_layers(&mut self, scene: &Scene) {
        let state = &mut self.vn_layers;
        if !state.snapshots.is_empty() {
            for layer in &scene.vn_layers {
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
        if state.depth_used >= state.targets.len()
            && state.shared_depth_used >= state.shared_targets.len()
        {
            state.idle_frames = 0;
            return;
        }
        state.idle_frames += 1;
        if state.idle_frames >= TARGET_RELEASE_FRAMES {
            state.idle_frames = 0;
            state.targets.truncate(state.depth_used);
            state.shared_targets.truncate(state.shared_depth_used);
        }
    }

    /// Source-over, or additive for a `plus-lighter` layer.
    fn vn_composite_pipeline(
        &mut self,
        flags: u32,
    ) -> Option<Retained<ProtocolObject<dyn MTLRenderPipelineState>>> {
        let plus_lighter = flags & vn_layer_flags::PLUS_LIGHTER != 0;
        let (device, format) = (&self.device, self.target_format);
        let slot = if plus_lighter {
            &mut self.vn_layers.plus_lighter
        } else {
            &mut self.vn_layers.pipeline
        };
        if let PipelineState::Unbuilt = slot {
            let library = match &mut self.vn_layers.library {
                Some(library) => library,
                vacant @ None => match self.shaders.library(device, "vn_layer_vertex") {
                    Ok(library) => vacant.insert(library),
                    Err(error) => {
                        effects_advisory(&format!("layer shaders are unavailable: {error:#}"));
                        *slot = PipelineState::Unavailable;
                        return None;
                    }
                },
            };
            let built = if plus_lighter {
                build_premultiplied_pipeline_state(
                    device,
                    library,
                    "vn_layers_plus_lighter",
                    "vn_layer_vertex",
                    "vn_layer_fragment",
                    format,
                    MTLBlendFactor::One,
                )
            } else {
                build_path_sprite_pipeline_state(
                    device,
                    library,
                    "vn_layers",
                    "vn_layer_vertex",
                    "vn_layer_fragment",
                    format,
                )
            };
            *slot = match built {
                Ok(pipeline) => PipelineState::Ready(pipeline),
                Err(error) => {
                    effects_advisory(&format!(
                        "`clip-path` shapes, `filter` color matrices, `background-clip: text` \
                         and view transitions are unavailable — their pipeline failed to \
                         build: {error:#}"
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
    /// group copies from it, so the group is its Backdrop Root, but for the
    /// group's own backdrop, which copies from `frame`.
    pub(super) fn vn_layer_target(
        &mut self,
        depth: usize,
        frame: &FrameTarget,
    ) -> Result<FrameTarget> {
        let (width, height) = (frame.texture.width(), frame.texture.height());
        let state = &mut self.vn_layers;
        if state
            .targets
            .first()
            .is_some_and(|target| target.width() != width || target.height() != height)
        {
            state.targets.clear();
        }
        while state.targets.len() <= depth {
            state.targets.push(create_target_texture(
                &self.device,
                "vn_layer_target",
                width,
                height,
                MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
                self.target_format,
            )?);
        }
        state.depth_used = state.depth_used.max(depth + 1);
        let target = state
            .targets
            .get(depth)
            .context("isolated layer target missing")?;
        Ok(FrameTarget::layer(target.clone(), frame))
    }

    /// The shared target for `depth`, made only for the depths that use one.
    fn vn_shared_target(
        &mut self,
        depth: usize,
        set: usize,
        frame: &FrameTarget,
    ) -> Result<Texture> {
        let slot = depth * VN_PRERENDER_SETS + set;
        let (width, height) = (frame.texture.width(), frame.texture.height());
        let state = &mut self.vn_layers;
        if state
            .shared_targets
            .iter()
            .flatten()
            .any(|target| target.width() != width || target.height() != height)
        {
            state.shared_targets.clear();
        }
        if state.shared_targets.len() <= slot {
            state.shared_targets.resize(slot + 1, None);
        }
        state.shared_depth_used = state.shared_depth_used.max(slot + 1);
        let slot = &mut state.shared_targets[slot];
        if slot.is_none() {
            *slot = Some(create_target_texture(
                &self.device,
                "vn_shared_layer_target",
                width,
                height,
                MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
                self.target_format,
            )?);
        }
        slot.clone().context("shared layer target missing")
    }

    /// Each shared set of `group`'s prerendered layers
    /// (`Scene::vn_prerendered_layers`) into a target of its own, cleared
    /// once, in one pass: by set, `None` where the set is empty or its layers
    /// cannot be composited from it.
    pub(super) fn prerender_vn_layers(
        &mut self,
        draw: &GroupDraw<'_>,
        group: usize,
        depth: usize,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        frame: &FrameTarget,
    ) -> Result<[Option<Texture>; VN_PRERENDER_SETS]> {
        let mut targets: [Option<Texture>; VN_PRERENDER_SETS] = Default::default();
        if draw.layers.is_none() || depth >= MAX_DEPTH || self.vn_layers.inline > 0 {
            return Ok(targets);
        }
        for (set, target) in targets.iter_mut().enumerate() {
            let layers = draw.scene.vn_prerendered_layers(group, set);
            if layers.is_empty()
                || layers.iter().any(|&index| {
                    self.vn_composite_pipeline(draw.scene.vn_layers[index].flags)
                        .is_none()
                })
            {
                continue;
            }
            let texture = self.vn_shared_target(depth, set, frame)?;
            let encoder = new_command_encoder_for_texture(
                command_buffer,
                &texture,
                draw.viewport_size,
                Some(TRANSPARENT),
            )?;
            for &index in layers {
                let layer = &draw.scene.vn_layers[index];
                // Each group draws only where its composite samples: an
                // antialiased edge past its ink stays out of its neighbours'.
                let Some(scissor) = shared_scissor(layer, &texture) else {
                    continue;
                };
                encoder.setScissorRect(scissor);
                let source = layer.group as usize;
                for batch in draw.scene.vn_batches(source) {
                    let VnBatch::Primitives(batch) = batch else {
                        continue;
                    };
                    let left =
                        self.draw_plain_batch(batch, draw.instances, draw.viewport_size, &encoder);
                    debug_assert!(left.is_none(), "a prerendered group is plain: {left:?}");
                }
            }
            encoder.endEncoding();
            *target = Some(texture);
        }
        Ok(targets)
    }

    /// Layer `index`'s composite from `source`, where `group`'s prerendered
    /// layers were drawn, inside the pass `encoder` is already drawing.
    pub(super) fn composite_prerendered(
        &mut self,
        draw: &GroupDraw<'_>,
        index: usize,
        source: &Texture,
        encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    ) {
        let (Some(bindings), Some(pipeline)) = (
            draw.layers,
            self.vn_composite_pipeline(draw.scene.vn_layers[index].flags),
        ) else {
            return;
        };
        encode_composite_into(
            encoder,
            bindings,
            &pipeline,
            source,
            None,
            index,
            draw.viewport_size,
        );
    }
}

/// Layer `index`'s composite from `source` over `frame`, in a pass of its own,
/// through `mask` when it has one.
#[allow(clippy::too_many_arguments)]
fn encode_composite(
    bindings: &VnLayerBindings,
    pipeline: &ProtocolObject<dyn MTLRenderPipelineState>,
    source: &ProtocolObject<dyn MTLTexture>,
    mask: Option<&ProtocolObject<dyn MTLTexture>>,
    index: usize,
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    frame: &FrameTarget,
    viewport_size: gpui::Size<gpui::DevicePixels>,
) -> Result<()> {
    let encoder =
        new_command_encoder_for_texture(command_buffer, &frame.texture, viewport_size, None)?;
    encode_composite_into(
        &encoder,
        bindings,
        pipeline,
        source,
        mask,
        index,
        viewport_size,
    );
    encoder.endEncoding();
    Ok(())
}

/// Layer `index`'s composite from `source` into the pass `encoder` draws.
fn encode_composite_into(
    encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    bindings: &VnLayerBindings,
    pipeline: &ProtocolObject<dyn MTLRenderPipelineState>,
    source: &ProtocolObject<dyn MTLTexture>,
    mask: Option<&ProtocolObject<dyn MTLTexture>>,
    index: usize,
    viewport_size: gpui::Size<gpui::DevicePixels>,
) {
    encoder.setRenderPipelineState(pipeline);
    // SAFETY: the buffers use the shader set's validated layouts and binding
    // slots. `index` is one of the layers. Metal retains the buffers and the
    // source, and copies the viewport bytes.
    unsafe {
        encoder.setVertexBuffer_offset_atIndex(
            Some(&bindings.layers.buffer),
            bindings.layers.offset,
            VnLayerInputIndex::Layers as usize,
        );
        encoder.setVertexBytes_length_atIndex(
            ptr::NonNull::from(&viewport_size).cast(),
            mem::size_of_val(&viewport_size),
            VnLayerInputIndex::ViewportSize as usize,
        );
        encoder.setFragmentBuffer_offset_atIndex(
            Some(&bindings.layers.buffer),
            bindings.layers.offset,
            VnLayerInputIndex::Layers as usize,
        );
        encoder.setFragmentBuffer_offset_atIndex(
            Some(&bindings.segments.buffer),
            bindings.segments.offset,
            VnLayerInputIndex::Segments as usize,
        );
        encoder.setFragmentBuffer_offset_atIndex(
            Some(&bindings.text_backgrounds.buffer),
            bindings.text_backgrounds.offset,
            VnLayerInputIndex::TextBackgrounds as usize,
        );
        encoder.setFragmentTexture_atIndex(Some(source), VnLayerInputIndex::Texture as usize);
        encoder.setFragmentTexture_atIndex(
            Some(mask.unwrap_or(source)),
            VnLayerInputIndex::MaskTexture as usize,
        );
        encoder.drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
            MTLPrimitiveType::TriangleStrip,
            0,
            4,
            1,
            index,
        );
    }
}

/// Where layer `layer`'s composite samples a shared target `texture`, which
/// its group draws inside of; `None` when that is nothing.
fn shared_scissor(layer: &gpui::VnLayer, texture: &Texture) -> Option<MTLScissorRect> {
    let bounds = layer.bounds;
    let (width, height) = (texture.width() as f32, texture.height() as f32);
    let left = bounds.origin.x.0.floor().clamp(0., width);
    let top = bounds.origin.y.0.floor().clamp(0., height);
    let right = (bounds.origin.x.0 + bounds.size.width.0)
        .ceil()
        .clamp(0., width);
    let bottom = (bounds.origin.y.0 + bounds.size.height.0)
        .ceil()
        .clamp(0., height);
    (right > left && bottom > top).then(|| MTLScissorRect {
        x: left as usize,
        y: top as usize,
        width: (right - left) as usize,
        height: (bottom - top) as usize,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AtlasKey, BackdropBlurRect, Bounds, ContentMask, DevicePixels, MonochromeSprite,
        PlatformAtlas, Quad, RenderSvgParams, Rgba, ScaledPixels, TransformationMatrix,
        VnCaptureInfo, VnClipGeometry, VnColorMatrix, VnFillRule, VnIsolation, VnOpacity,
        VnSnapshotPaint, VnTextFill, VnTextPaint, linear_color_stop, linear_gradient, point, rgb,
        size,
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
            color_filter: matrix.map(|values| {
                Arc::new(
                    VnColorMatrix {
                        group_id: 0,
                        values,
                        linear_rgb,
                    }
                    .into(),
                )
            }),
            text_paint: None,
            content_mask: mask(),
            capture: None,
            opacity: None,
        }
    }

    fn render(renderer: &mut MetalRenderer, mut scene: Scene) -> Result<image::RgbaImage> {
        scene.finish();
        renderer.render_scene_to_image(&scene, frame_size())
    }

    /// Over a transparent clear, as a transparent window draws.
    fn render_transparent(renderer: &mut MetalRenderer, scene: &Scene) -> Result<image::RgbaImage> {
        renderer.opaque = false;
        renderer.render_scene_to_image(scene, frame_size())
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

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "replaces the process-wide shader set, run on its own"]
    fn reloading_shaders_invalidates_compositing_pipelines_on_the_next_frame() -> Result<()> {
        use gpui::{effect_id, shader_fixture::shader_set};

        // Corrupt the exported name inside the metallib, leaving the SKRS header intact.
        let broken = |entry: &str| -> Result<gpui::RenderShaderSet> {
            let mut bytes = std::fs::read(gpui::shader_fixture::generated("macos.skrs"))?;
            let len = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
            let blobs = &mut bytes[12 + len..];
            let at = blobs
                .windows(entry.len())
                .position(|bytes| bytes == entry.as_bytes())
                .with_context(|| format!("no metallib exports {entry}"))?;
            blobs[at] = b'_';
            gpui::RenderShaderSet::parse(bytes)
        };
        let draw = |renderer: &mut MetalRenderer| -> Result<()> {
            let mut scene = Scene::default();
            scene.insert_primitive(quad(bounds(0., 0., SIDE, SIDE), rgb(0xff0000)));
            let image = render(renderer, scene)?;
            assert_eq!(pixel(&image, 32, 32), [255, 0, 0, 255]);
            Ok(())
        };

        let check_effects = |renderer: &mut MetalRenderer| {
            assert!(renderer.ensure_backdrop());
            let backdrop = renderer.backdrop.ready().unwrap();
            for id in 0..effect_id::COUNT {
                assert!(
                    backdrop.effect(id).is_some(),
                    "{}",
                    effect_id::NAMES[id as usize]
                );
            }
        };

        gpui::set_render_shaders(shader_set("macos")?)?;
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
        let hdr = gpui::HdrOutput {
            sdr_white: 1.0,
            content_headroom: 4.0,
        };
        assert!(renderer.set_hdr_output(Some(hdr)));
        render(&mut renderer, Scene::default())?;
        assert!(renderer.set_hdr_output(None));
        assert!(renderer.spare_pipelines.is_some());
        assert!(renderer.light_limit_pipeline.is_some());
        check_effects(&mut renderer);
        assert!(renderer.vn_composite_pipeline(0).is_some());
        assert!(
            renderer
                .vn_composite_pipeline(vn_layer_flags::PLUS_LIGHTER)
                .is_some()
        );

        let original = renderer.shaders.clone();
        let retained = |renderer: &MetalRenderer| {
            std::ptr::eq(renderer.shaders.0.set().unwrap(), original.0.set().unwrap())
        };
        for entry in [
            "quad_vertex",
            "vn_light_limit_fragment",
            "blur_rect_extended_fragment",
            "frost_fragment",
            "vn_layer_vertex",
        ] {
            gpui::reload_render_shaders(broken(entry)?)?;
            assert!(renderer.shaders.changed());
            draw(&mut renderer)?;
            assert!(!renderer.shaders.changed(), "must not retry a rejected set");
            assert!(retained(&renderer), "accepted the broken {entry} library");
            assert!(renderer.spare_pipelines.is_some());
            assert!(renderer.light_limit_pipeline.is_some());
            assert!(renderer.backdrop.ready().is_some());
            assert!(renderer.vn_layers.library.is_some());
            draw(&mut renderer)?;
        }

        gpui::reload_render_shaders(shader_set("macos")?)?;
        assert!(renderer.shaders.changed());
        draw(&mut renderer)?;
        assert!(!renderer.shaders.changed());
        assert!(!retained(&renderer));
        assert!(renderer.spare_pipelines.is_none());
        assert!(renderer.light_limit_pipeline.is_none());
        assert!(renderer.backdrop.ready().is_none());
        assert!(renderer.vn_layers.library.is_none());
        assert!(matches!(
            renderer.vn_layers.pipeline,
            PipelineState::Unbuilt
        ));
        assert!(matches!(
            renderer.vn_layers.plus_lighter,
            PipelineState::Unbuilt
        ));
        check_effects(&mut renderer);
        assert!(renderer.vn_composite_pipeline(0).is_some());
        assert!(renderer.set_hdr_output(Some(hdr)));
        render(&mut renderer, Scene::default())?;
        assert!(renderer.light_limit_pipeline.is_some());
        check_effects(&mut renderer);
        Ok(())
    }

    #[test]
    fn a_clip_path_cuts_its_group_to_the_shape() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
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
    fn a_color_matrix_filters_its_group_in_linear_or_srgb() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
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
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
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

    /// 48 faded cards, as the frame-cost run on DX12 measured them: the GPU
    /// time per frame grouped and with the opacity in each primitive.
    /// `cargo test --release -p skathi-gpui-apple --lib faded_cards -- --ignored --nocapture`
    #[test]
    #[ignore = "a benchmark"]
    fn faded_cards_frame_cost() -> Result<()> {
        let frame = size(DevicePixels(1920), DevicePixels(1200));
        let whole = ContentMask::rect(bounds(0., 0., 1920., 1200.));
        let scene = |grouped: bool, shadowed: bool| {
            let mut scene = Scene::default();
            scene.insert_primitive(Quad {
                content_mask: whole.clone(),
                ..quad(bounds(0., 0., 1920., 1200.), rgb(0x202020))
            });
            for index in 0..48 {
                let (x, y) = (
                    (index % 8) as f32 * 236. + 12.,
                    (index / 8) as f32 * 196. + 12.,
                );
                let alpha = if grouped { 1. } else { 0.5 };
                let faded = |rect, color: u32| {
                    let mut color = rgb(color);
                    color.a = alpha;
                    Quad {
                        content_mask: whole.clone(),
                        ..quad(rect, color)
                    }
                };
                if grouped {
                    scene.vn_push_isolation(VnIsolation {
                        opacity: Some(VnOpacity {
                            group_id: 0,
                            value: 0.5,
                        }),
                        content_mask: whole.clone(),
                        ..isolation(rectangle(0., 0., 1920., 1200.), None, false)
                    });
                }
                if shadowed {
                    // Blurred 18 px: it reaches the cards 16 px away.
                    let mut color: gpui::Hsla = rgb(0x000000).into();
                    color.a = 0.5 * if grouped { 1. } else { 0.5 };
                    scene.insert_primitive(gpui::Shadow {
                        order: 0,
                        blur_radius: ScaledPixels(18.),
                        bounds: bounds(x, y + 6., 220., 180.),
                        corner_radii: Default::default(),
                        content_mask: whole.clone(),
                        color,
                        shape_bounds: bounds(x, y + 6., 220., 180.),
                        shape_corner_radii: Default::default(),
                        inset: 0,
                        pad: 0,
                        transformation: TransformationMatrix::unit(),
                        element_bounds: bounds(x, y, 220., 180.),
                        corner_shapes: Default::default(),
                    });
                }
                scene.insert_primitive(faded(bounds(x, y, 220., 180.), 0x3050a0));
                scene.insert_primitive(faded(bounds(x + 12., y + 12., 48., 48.), 0xffffff));
                scene.insert_primitive(faded(bounds(x + 12., y + 72., 196., 20.), 0xe0e0e0));
                if grouped {
                    scene.vn_pop_isolation();
                }
            }
            scene.finish();
            scene
        };
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
        for (grouped, shadowed) in [
            (false, false),
            (true, false),
            (false, true),
            (true, true),
            (false, false),
            (true, false),
            (false, true),
            (true, true),
        ] {
            let scene = scene(grouped, shadowed);
            let (mut gpu, mut cpu) = (0., 0.);
            let frames = 300;
            for frame_index in 0..frames + 20 {
                let start = std::time::Instant::now();
                let buffer = renderer.render_scene(&scene, frame)?;
                let encoded = start.elapsed().as_secs_f64();
                buffer.waitUntilCompleted();
                if frame_index >= 20 {
                    cpu += encoded;
                    gpu += buffer.GPUEndTime() - buffer.GPUStartTime();
                }
            }
            println!(
                "grouped {grouped}, shadowed {shadowed}: layers {} (shared {}), GPU {:.3} ms, \
                 CPU encode {:.3} ms per frame",
                scene.vn_layers.len(),
                (0..scene.vn_layers.len())
                    .filter(|&index| scene.vn_layer_prerendered(index).is_some())
                    .count(),
                gpu * 1000. / frames as f64,
                cpu * 1000. / frames as f64
            );
        }
        Ok(())
    }

    #[test]
    fn an_opacity_group_fades_what_overlaps_inside_it_once() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
        let mut scene = Scene::default();
        scene.vn_push_isolation(VnIsolation {
            opacity: Some(VnOpacity {
                group_id: 0,
                value: 0.5,
            }),
            ..isolation(rectangle(0., 0., SIDE, SIDE), None, false)
        });
        scene.insert_primitive(quad(bounds(0., 0., 40., SIDE), rgb(0xff0000)));
        scene.insert_primitive(quad(bounds(20., 0., 24., SIDE), rgb(0x0000ff)));
        scene.vn_pop_isolation();
        scene.finish();
        let image = render_transparent(&mut renderer, &scene)?;

        let red = pixel(&image, 10, 32);
        let blue = pixel(&image, 30, 32);
        assert!(red[3].abs_diff(128) <= 2, "red alone: {red:?}");
        assert!(
            blue[3].abs_diff(128) <= 2,
            "blue over red is faded once, not 0.75: {blue:?}"
        );
        assert!(blue[0] <= 2, "no red shows through the blue: {blue:?}");
        assert_eq!(pixel(&image, 54, 32), [0; 4], "nothing was painted there");
        Ok(())
    }

    #[test]
    fn fades_drawn_in_one_shared_pass_composite_in_paint_order() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
        let fade = || VnIsolation {
            opacity: Some(VnOpacity {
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
        // Over the opaque green, the second card blends half and half.
        assert_close(pixel(&image, 36, 4), [128, 128, 0, 255], "red over green");
        assert_close(pixel(&image, 44, 4), [0, 128, 128, 255], "blue over green");
        // The third card over the first: white at half over the half-red.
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
    fn a_backdrop_blur_in_a_group_reads_only_the_group() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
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

    /// The scene of gpui_platform_windows' `native_masks_multiply_by_alpha_or_luminance` and
    /// gpui_renderer_wgpu's `masks_multiply_by_alpha_or_luminance`.
    #[test]
    fn masks_multiply_by_alpha_or_luminance() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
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
        let image = render(&mut renderer, scene)?;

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
            renderer.vn_layers.targets.len(),
            3,
            "a nested mask draws two levels down"
        );
        Ok(())
    }

    /// The scene of gpui_platform_windows' `native_nested_layers_apply_text_gradients_clips_and_color_matrix`.
    #[test]
    fn nested_layers_apply_text_gradients_clips_and_color_matrix() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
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
                meshes: Default::default(),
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
            color_filter: Some(Arc::new(
                VnColorMatrix {
                    group_id: 2,
                    values: half_alpha,
                    linear_rgb: false,
                }
                .into(),
            )),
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
        assert_eq!(renderer.vn_layers.targets.len(), 1);
        assert_eq!(
            renderer.vn_layers.shared_targets.iter().flatten().count(),
            1
        );
        for _ in 0..TARGET_RELEASE_FRAMES {
            render_transparent(&mut renderer, &Scene::default())?;
        }
        assert!(
            renderer.vn_layers.targets.is_empty() && renderer.vn_layers.shared_targets.is_empty(),
            "closed isolated groups must release their targets"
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
    fn a_snapshot_redraws_its_capture_elsewhere_and_plus_lighter_sums() -> Result<()> {
        let mut renderer = MetalRenderer::new_headless(Default::default())?;
        let info = VnCaptureInfo {
            id: 7,
            border_box: bounds(4., 4., 12., 12.),
            transform: TransformationMatrix::unit(),
        };
        let mut scene = Scene::default();
        scene.vn_push_isolation(VnIsolation {
            capture: Some(info),
            ..isolation(rectangle(0., 0., SIDE, SIDE), None, false)
        });
        scene.insert_primitive(quad(bounds(4., 4., 12., 12.), rgb(0xff0000)));
        scene.vn_pop_isolation();
        scene.finish();
        let ink = scene.vn_captures[0].ink;
        let image = render_transparent(&mut renderer, &scene)?;
        assert_eq!(
            pixel(&image, 10, 10),
            [0; 4],
            "a capture composites nowhere"
        );

        let mut scene = Scene::default();
        scene.vn_insert_snapshot(snapshot_into(7, bounds(28., 28., 32., 32.), 1., false));
        scene.vn_push_isolation(isolation(rectangle(0., 0., SIDE, SIDE), None, false));
        for _ in 0..2 {
            scene.vn_insert_snapshot(snapshot_into(7, bounds(2., 36., 24., 24.), 0.5, true));
        }
        scene.vn_pop_isolation();
        scene.finish();
        scene.vn_resolve_snapshots(|id| (id == 7).then_some((info, ink)));
        let image = render_transparent(&mut renderer, &scene)?;

        assert_close(
            pixel(&image, 44, 44),
            [255, 0, 0, 255],
            "the snapshot in its new box",
        );
        assert_eq!(
            pixel(&image, 10, 10),
            [0; 4],
            "nothing where it was captured"
        );
        assert_close(
            pixel(&image, 14, 48),
            [255, 0, 0, 255],
            "two halves add up to opaque",
        );

        for _ in 0..=SNAPSHOT_IDLE_RENDERS {
            render_transparent(&mut renderer, &Scene::default())?;
        }
        assert!(
            renderer.vn_layers.snapshots.is_empty(),
            "an unused snapshot is freed"
        );
        Ok(())
    }
}
