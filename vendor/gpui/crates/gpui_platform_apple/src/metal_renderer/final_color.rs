use super::{
    MetalRenderer,
    backdrop::{self, Pipeline, Texture},
    build_pipeline_state,
};
use anyhow::{Context as _, Result};
use gpui::{FinalColor, FinalColorShaders, Scene};
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLCommandBuffer, MTLCommandEncoder, MTLDevice, MTLLoadAction, MTLPixelFormat,
    MTLPrimitiveType, MTLRenderCommandEncoder, MTLTexture, MTLTextureUsage,
};
use std::{mem, ptr, sync::Arc};

#[derive(Default)]
pub(super) struct State {
    active: Option<Active>,
    rejected: Option<Arc<FinalColorShaders>>,
    input: Option<Texture>,
}

struct Active {
    shaders: Arc<FinalColorShaders>,
    format: MTLPixelFormat,
    pipeline: Pipeline,
}

impl Active {
    fn new(
        device: &ProtocolObject<dyn MTLDevice>,
        shaders: &Arc<FinalColorShaders>,
        format: MTLPixelFormat,
    ) -> Result<Self> {
        let bytes = shaders
            .metallib
            .as_deref()
            .context("missing render.metallib")?;
        let library = backdrop::effect_library(device, "render.metallib", bytes)?;
        let pipeline = build_pipeline_state(
            device,
            &library,
            "finalColor",
            "final_color_vertex",
            "final_color_fragment",
            format,
            false,
        )?;
        Ok(Self {
            shaders: shaders.clone(),
            format,
            pipeline,
        })
    }
}

pub(super) struct Pass {
    pub(super) input: Texture,
    pipeline: Pipeline,
    uniforms: [f32; 24],
}

impl MetalRenderer {
    pub(super) fn prepare_final_color(
        &mut self,
        scene: &Scene,
        target: &ProtocolObject<dyn MTLTexture>,
    ) -> Option<Pass> {
        let Some(hook) = &scene.final_color else {
            self.final_color = None;
            return None;
        };
        let state = self.final_color.get_or_insert_default();
        match state.prepare(&self.device, hook, target) {
            Ok(pass) => pass,
            Err(error) => {
                backdrop::effects_advisory(&format!(
                    "Skipping finalColor on this frame: {error:#}"
                ));
                None
            }
        }
    }
}

impl State {
    fn prepare(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        hook: &FinalColor,
        target: &ProtocolObject<dyn MTLTexture>,
    ) -> Result<Option<Pass>> {
        let format = target.pixelFormat();
        let shaders = &hook.shaders;
        if self
            .active
            .as_ref()
            .is_none_or(|a| !Arc::ptr_eq(&a.shaders, shaders))
            && self
                .rejected
                .as_ref()
                .is_none_or(|s| !Arc::ptr_eq(s, shaders))
        {
            match Active::new(device, shaders, format) {
                Ok(active) => {
                    self.active = Some(active);
                    self.rejected = None;
                }
                Err(error) => {
                    self.rejected = Some(shaders.clone());
                    backdrop::effects_advisory(&format!(
                        "Could not install finalColor. Rebuild the app for this Apple target: {error:#}"
                    ));
                }
            }
        }
        let Some(active) = &mut self.active else {
            return Ok(None);
        };
        if active.format != format {
            *active = Active::new(device, &active.shaders, format)?;
        }
        let (width, height) = (target.width(), target.height());
        if self
            .input
            .as_ref()
            .is_none_or(|t| t.width() != width || t.height() != height || t.pixelFormat() != format)
        {
            self.input = Some(backdrop::create_texture_in(
                device,
                "finalColor input",
                width,
                height,
                MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
                format,
            )?);
        }
        Ok(Some(Pass {
            input: self.input.clone().context("missing finalColor input")?,
            pipeline: active.pipeline.clone(),
            uniforms: hook.uniforms(
                width as u32,
                height as u32,
                format == MTLPixelFormat::RGBA16Float,
            ),
        }))
    }
}

impl Pass {
    pub(super) fn draw(
        &self,
        command: &ProtocolObject<dyn MTLCommandBuffer>,
        target: &ProtocolObject<dyn MTLTexture>,
    ) -> Result<()> {
        let encoder = backdrop::render_pass(command, target, MTLLoadAction::DontCare)?;
        encoder.setRenderPipelineState(&self.pipeline);
        // SAFETY: Metal copies OutputParams into buffer 0 and retains the matching frame
        // at texture 0. The vertex stage generates the full-screen triangle from its IDs.
        unsafe {
            encoder.setFragmentBytes_length_atIndex(
                ptr::NonNull::from(&self.uniforms).cast(),
                mem::size_of_val(&self.uniforms),
                0,
            );
            encoder.setFragmentTexture_atIndex(Some(&self.input), 0);
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
        }
        encoder.endEncoding();
        Ok(())
    }
}

#[test]
#[ignore = "needs SK_FINAL_COLOR_TEST_DIR with the compiled channel-swap hook"]
fn final_color_draws_the_finished_frame_and_survives_reload() -> Result<()> {
    use gpui::{Bounds, ContentMask, DevicePixels, HdrOutput, Quad, ScaledPixels, point, size};
    let dir =
        std::env::var_os("SK_FINAL_COLOR_TEST_DIR").context("missing SK_FINAL_COLOR_TEST_DIR")?;
    let app = gpui::AppEffects::from_dir(std::path::Path::new(&dir)).map_err(anyhow::Error::msg)?;
    let shaders = app.final_color.context("missing channel-swap hook")?;
    let mut renderer = MetalRenderer::new_headless(Default::default())?;
    renderer.update_transparency(true);
    let small = size(DevicePixels(17), DevicePixels(11));
    let mut scene = Scene::default();
    let bounds = Bounds::new(
        point(ScaledPixels(1.), ScaledPixels(2.)),
        size(ScaledPixels(8.), ScaledPixels(5.)),
    );
    scene.insert_primitive(Quad {
        bounds,
        content_mask: ContentMask::rect(bounds),
        background: gpui::rgba(0xff400080).into(),
        ..Default::default()
    });
    scene.finish();
    let original = renderer.render_scene_to_image(&scene, small)?;
    assert!(renderer.final_color.is_none());
    let mut expected = original.clone();
    for pixel in expected.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    assert_ne!(original, expected);
    let mut hook = FinalColor {
        shaders,
        params: [0.; 16],
        time: 0.,
        scale_factor: 1.,
    };
    hook.params[..3].fill(1.);
    scene.final_color = Some(hook.clone());
    assert_eq!(renderer.render_scene_to_image(&scene, small)?, expected);
    let other = renderer
        .shaders
        .0
        .set()
        .unwrap()
        .module(gpui::RenderShaderVariant::native(), "quad_vertex")
        .unwrap();
    scene.final_color.as_mut().unwrap().shaders = Arc::new(FinalColorShaders {
        metallib: Some(Arc::from(other)),
        wgsl: hook.shaders.wgsl.clone(),
        dxil: None,
        dxbc: None,
    });
    assert_eq!(renderer.render_scene_to_image(&scene, small)?, expected);

    renderer.update_transparency(false);
    let large = size(DevicePixels(37), DevicePixels(29));
    hook.params[15] = 0.25;
    scene.final_color = Some(hook);
    let resized = renderer.render_scene_to_image(&scene, large)?;
    assert_eq!(resized.get_pixel(36, 28).0, [64, 64, 64, 255]);
    assert!(renderer.set_hdr_output(Some(HdrOutput {
        sdr_white: 1.,
        content_headroom: 4.
    })));
    scene.final_color.as_mut().unwrap().params[15] = 1.25;
    for (headroom, expected) in [(4., 1.25), (1., 1.)] {
        renderer.vn_set_live_headroom(Some(headroom));
        let frame =
            objc2::rc::autoreleasepool(|_| renderer.render_offscreen_texture(&scene, large))?;
        let halves = super::read_texture_halves(&frame);
        assert!((gpui::half_to_f32(halves[0]) - expected).abs() < 0.002);
        assert_eq!(gpui::half_to_f32(halves[3]), 1.);
    }
    assert!(renderer.set_hdr_output(None));
    renderer.update_transparency(true);
    scene.final_color = None;
    assert_eq!(renderer.render_scene_to_image(&scene, small)?, original);
    assert!(renderer.final_color.is_none());
    Ok(())
}
