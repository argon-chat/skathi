use super::{WgpuPipelines, WgpuRendererCore, backdrop::BackdropState};
use anyhow::Result;
use gpui::RenderShaders;

struct Replacement {
    primitives: WgpuPipelines,
    hdr: Option<wgpu::RenderPipeline>,
    backdrop: BackdropState,
    layers: [wgpu::RenderPipeline; 2],
}

impl WgpuRendererCore {
    fn replacement(&self, shaders: &RenderShaders) -> Result<Replacement> {
        let device = &self.resources.device;
        let layouts = &self.resources.bind_group_layouts;
        let hdr = self.replacement_hdr_pipeline(shaders)?;
        let primitives = Self::create_pipelines(
            device,
            shaders,
            layouts,
            self.target_format,
            self.alpha_mode,
            self.dual_source_blending,
        );
        // Validate even the pipelines that were deferred at startup before retiring the old set.
        let backdrop = BackdropState::replacement(
            device,
            layouts,
            shaders,
            self.target_format,
            self.sdr_format,
        )?;
        let layers = [false, true].map(|plus| self.create_vn_layer_pipeline(shaders, plus));
        Ok(Replacement {
            primitives,
            hdr,
            backdrop,
            layers,
        })
    }

    async fn validate_replacement(&self, shaders: &RenderShaders) -> Result<Replacement> {
        let scope = self
            .resources
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let replacement = self.replacement(shaders);
        if let Some(error) = scope.pop().await {
            anyhow::bail!("{error}");
        }
        replacement
    }

    pub(super) fn reload_shaders(&mut self) {
        let shaders = RenderShaders::for_wgpu();
        let next = match gpui::block_on(self.validate_replacement(&shaders)) {
            Ok(next) => next,
            Err(error) => {
                self.shaders.skip_rejected(&shaders);
                log::error!(
                    "Rejected renderer shader reload, keeping previous pipelines: {error:#}"
                );
                return;
            }
        };
        self.shaders = shaders;
        self.resources.pipelines = next.primitives;
        if let (Some(state), Some(pipeline)) = (&mut self.hdr, next.hdr) {
            state.pipeline = pipeline;
        }
        self.resources.vn_layers.set_pipelines(next.layers);
        self.resources.backdrop = next.backdrop;
        self.warm_backdrop();
    }
}
