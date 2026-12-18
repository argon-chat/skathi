use super::WgpuRendererCore;
use super::backdrop::{ShaderStage, TargetTexture, pipeline_layout, render_pipeline};
use super::hdr::HDR_FORMAT;
use super::output::Output;
use gpui::{FinalColor, FinalColorShaders};
use std::sync::Arc;

struct Pipelines {
    sdr: wgpu::RenderPipeline,
    hdr: Option<wgpu::RenderPipeline>,
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        bindings: &wgpu::BindGroupLayout,
        wgsl: &str,
        sdr_format: wgpu::TextureFormat,
        check_hdr: bool,
    ) -> Self {
        let layout = pipeline_layout(device, "final_color", &[bindings]);
        let [vertex, fragment] = ShaderStage::pair(
            device,
            "final_color",
            wgsl,
            ["final_color_vertex", "final_color_fragment"],
        );
        let build = |format| {
            render_pipeline(
                device,
                "final_color",
                &layout,
                &vertex,
                &fragment,
                format,
                None,
            )
        };
        Self {
            sdr: build(sdr_format),
            hdr: check_hdr.then(|| build(HDR_FORMAT)),
        }
    }
}

#[cfg(target_family = "wasm")]
struct Pending {
    candidate: Pipelines,
    validation: std::pin::Pin<Box<dyn Future<Output = Option<wgpu::Error>>>>,
}

pub(super) struct State {
    pass: Output<[f32; 24]>,
    requested: Option<(Arc<FinalColorShaders>, bool)>,
    active: Option<Pipelines>,
    #[cfg(target_family = "wasm")]
    pending: Option<Pending>,
}

impl State {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            pass: Output::new(device, "final_color"),
            requested: None,
            active: None,
            #[cfg(target_family = "wasm")]
            pending: None,
        }
    }

    fn update(
        &mut self,
        device: &wgpu::Device,
        shaders: &Arc<FinalColorShaders>,
        sdr_format: wgpu::TextureFormat,
        check_hdr: bool,
    ) {
        if self.requested.as_ref().is_none_or(|(seen, checked_hdr)| {
            !Arc::ptr_eq(seen, shaders) || (check_hdr && !checked_hdr)
        }) {
            self.requested = Some((shaders.clone(), check_hdr));
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
            let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let candidate = Pipelines::new(
                device,
                &self.pass.layout,
                &shaders.wgsl,
                sdr_format,
                check_hdr,
            );
            let memory = memory.pop();
            let internal = internal.pop();
            let validation = validation.pop();
            let validation = async move { validation.await.or(internal.await).or(memory.await) };
            #[cfg(not(target_family = "wasm"))]
            self.install(candidate, gpui::block_on(validation));
            #[cfg(target_family = "wasm")]
            {
                self.pending = Some(Pending {
                    candidate,
                    validation: Box::pin(validation),
                });
            }
        }
        #[cfg(target_family = "wasm")]
        if let Some(mut pending) = self.pending.take() {
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            match pending.validation.as_mut().poll(&mut cx) {
                std::task::Poll::Ready(error) => self.install(pending.candidate, error),
                std::task::Poll::Pending => self.pending = Some(pending),
            }
        }
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    fn install(&mut self, candidate: Pipelines, error: Option<wgpu::Error>) {
        if let Some(error) = error {
            log::error!("Rejected finalColor shader, keeping previous output: {error}");
        } else {
            self.active = Some(candidate);
        }
    }

    fn pipeline(&self, hdr: bool) -> Option<&wgpu::RenderPipeline> {
        let active = self.active.as_ref()?;
        if hdr {
            active.hdr.as_ref()
        } else {
            Some(&active.sdr)
        }
    }

    pub(super) fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        hook: &FinalColor,
        output: &wgpu::TextureView,
        hdr: bool,
    ) {
        if let Some(pipeline) = self.pipeline(hdr) {
            let target = output.texture();
            self.pass.draw(
                queue,
                encoder,
                pipeline,
                output,
                &hook.uniforms(target.width(), target.height(), hdr),
            );
        }
    }
}

impl WgpuRendererCore {
    pub(super) fn final_color_scene(
        &mut self,
        hook: Option<&FinalColor>,
        target: &wgpu::Texture,
    ) -> Option<TargetTexture> {
        let Some(hook) = hook else {
            self.final_color = None;
            return None;
        };
        let device = &self.resources.device;
        let state = self
            .final_color
            .get_or_insert_with(|| Box::new(State::new(device)));
        let hdr = self.hdr.is_some();
        // Validate both outputs before swapping, except on WebGL2 where half float is optional.
        state.update(
            device,
            &hook.shaders,
            self.sdr_format,
            hdr || !self.uses_texture_instance_data,
        );
        state.pipeline(hdr)?;
        Some(
            state
                .pass
                .scene(device, self.target_format, target.width(), target.height()),
        )
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::wgpu_renderer::WgpuHeadlessRenderer;
    use anyhow::{Context as _, Result};
    use gpui::{
        Bounds, ContentMask, DevicePixels, HdrOutput, PlatformHeadlessRenderer, Quad, Scene, point,
        px, size,
    };

    fn module(wgsl: impl Into<Arc<str>>) -> Arc<FinalColorShaders> {
        Arc::new(FinalColorShaders {
            wgsl: wgsl.into(),
            dxil: None,
            dxbc: None,
            metallib: None,
        })
    }

    fn sdr_pipeline(renderer: &WgpuHeadlessRenderer) -> &wgpu::RenderPipeline {
        renderer
            .core
            .final_color
            .as_ref()
            .unwrap()
            .pipeline(false)
            .unwrap()
    }

    #[test]
    fn invalid_initial_final_color_passes_the_frame_through() -> Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.clear_color = wgpu::Color::RED;
        let mut scene = Scene::default();
        scene.final_color = Some(FinalColor {
            shaders: module("invalid WGSL"),
            params: [0.; 16],
            scale_factor: 1.,
            time: 0.,
        });
        for _ in 0..2 {
            let image =
                renderer.render_scene_to_image(&scene, size(DevicePixels(3), DevicePixels(2)))?;
            assert!(image.pixels().all(|pixel| pixel.0 == [255, 0, 0, 255]));
        }
        Ok(())
    }

    #[test]
    #[ignore = "needs SK_FINAL_COLOR_TEST_DIR pointing to the compiled finalColor fixture"]
    fn final_color_filters_the_completed_frame_and_keeps_a_working_pipeline() -> Result<()> {
        let dir =
            std::env::var_os("SK_FINAL_COLOR_TEST_DIR").context("missing finalColor fixture")?;
        let shaders = gpui::AppEffects::from_dir(std::path::Path::new(&dir))
            .map_err(anyhow::Error::msg)?
            .final_color
            .context("missing finalColor")?;
        for texture in [false, true] {
            let mut renderer = WgpuHeadlessRenderer::new()?;
            if !texture && renderer.context.uses_texture_instance_data() {
                continue;
            }
            if renderer.core.uses_texture_instance_data != texture {
                renderer.core = WgpuRendererCore::new(
                    &renderer.context,
                    renderer.core.atlas.clone(),
                    renderer.core.target_format,
                    wgpu::CompositeAlphaMode::Opaque,
                    texture,
                );
            }
            renderer.clear_color = wgpu::Color::TRANSPARENT;
            let mut scene = Scene::default();
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(7.), px(3.))).scale(1.);
            scene.insert_primitive(Quad {
                bounds,
                content_mask: ContentMask::rect(bounds),
                background: gpui::rgba(0xff000080).into(),
                ..Default::default()
            });
            scene.finish();
            let small = size(DevicePixels(9), DevicePixels(5));
            let before = renderer.render_scene_to_image(&scene, small)?;
            assert!(renderer.core.final_color.is_none());
            assert!(before.get_pixel(1, 1).0[0] > 100);
            assert!((126..=130).contains(&before.get_pixel(1, 1).0[3]));
            let mut hook = FinalColor {
                shaders: shaders.clone(),
                params: [0.; 16],
                scale_factor: 1.,
                time: 0.,
            };
            hook.params[..3].fill(1.);
            scene.final_color = Some(hook.clone());
            let swapped = renderer.render_scene_to_image(&scene, small)?;
            let pipeline = sdr_pipeline(&renderer).clone();
            for (original, filtered) in before.pixels().zip(swapped.pixels()) {
                let [r, g, b, a] = original.0;
                assert_eq!(filtered.0, [b, g, r, a]);
            }

            let large = size(DevicePixels(19), DevicePixels(11));
            hook.params = [0.; 16];
            hook.params[15] = 0.5;
            scene.final_color = Some(hook.clone());
            let tinted = renderer.render_scene_to_image(&scene, large)?;
            assert_eq!(sdr_pipeline(&renderer), &pipeline);
            assert!(
                tinted
                    .get_pixel(1, 1)
                    .0
                    .into_iter()
                    .zip([64, 64, 64, 128])
                    .all(|(value, expected)| value.abs_diff(expected) <= 1)
            );
            assert_eq!(tinted.get_pixel(18, 10).0, [0; 4]);

            hook.params[15] = gpui::vn_srgb_encode(3.);
            scene.final_color = Some(hook.clone());
            let hdr = HdrOutput {
                sdr_white: 1.,
                content_headroom: 4.,
            };
            let (_, pixels) = renderer.render_hdr(&scene, large, hdr)?;
            for &channel in &pixels.last().unwrap()[..3] {
                assert!((channel - 3.).abs() < 0.02, "HDR output: {channel}");
            }
            let working = sdr_pipeline(&renderer).clone();
            hook.shaders = module(shaders.wgsl.replace("@binding(1)", "@binding(7)"));
            scene.final_color = Some(hook.clone());
            let (_, after_reload) = renderer.render_hdr(&scene, large, hdr)?;
            assert_eq!(after_reload, pixels);
            hook.params[15] = 0.5;
            scene.final_color = Some(hook.clone());
            assert_eq!(renderer.render_scene_to_image(&scene, large)?, tinted);
            assert_eq!(sdr_pipeline(&renderer), &working);

            hook.shaders = shaders.clone();
            scene.final_color = Some(hook);
            assert_eq!(renderer.render_scene_to_image(&scene, large)?, tinted);
            assert_ne!(sdr_pipeline(&renderer), &working);

            scene.final_color = None;
            assert_eq!(renderer.render_scene_to_image(&scene, small)?, before);
            assert!(renderer.core.final_color.is_none());
        }
        Ok(())
    }
}
