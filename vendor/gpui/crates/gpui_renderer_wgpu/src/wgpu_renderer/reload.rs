use super::{WgpuPipelines, WgpuRendererCore, backdrop::BackdropState};
use anyhow::Result;
use gpui::RenderShaders;

struct Replacement {
    primitives: WgpuPipelines,
    hdr: Option<wgpu::RenderPipeline>,
    backdrop: BackdropState,
    layers: Option<[wgpu::RenderPipeline; 2]>,
}

#[cfg(target_family = "wasm")]
pub(super) struct Pending {
    shaders: RenderShaders,
    validation: std::pin::Pin<Box<dyn Future<Output = Result<Replacement>>>>,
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
            self.uses_texture_instance_data,
        );
        // Validate even the pipelines that were deferred at startup before retiring the old set.
        let (backdrop, layers) = if self.uses_texture_instance_data {
            (BackdropState::Unbuilt, None)
        } else {
            (
                BackdropState::replacement(
                    device,
                    layouts,
                    shaders,
                    self.target_format,
                    self.sdr_format,
                )?,
                Some([false, true].map(|plus| self.create_vn_layer_pipeline(shaders, plus))),
            )
        };
        Ok(Replacement {
            primitives,
            hdr,
            backdrop,
            layers,
        })
    }

    fn validate_replacement(
        &self,
        shaders: &RenderShaders,
    ) -> impl Future<Output = Result<Replacement>> + use<> {
        let scope = self
            .resources
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let replacement = self.replacement(shaders);
        let validation = scope.pop();
        async move {
            if let Some(error) = validation.await {
                anyhow::bail!("{error}");
            }
            replacement
        }
    }

    pub(super) fn reload_shaders(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        let (shaders, result) = {
            let shaders = RenderShaders::for_wgpu();
            let result = gpui::block_on(self.validate_replacement(&shaders));
            (shaders, result)
        };
        #[cfg(target_family = "wasm")]
        let (shaders, result) = {
            // Browser error scopes resolve asynchronously. Draw with the old set until then.
            let mut pending = self
                .pending_reload
                .take()
                .filter(|pending| !pending.shaders.changed())
                .unwrap_or_else(|| {
                    let shaders = RenderShaders::for_wgpu();
                    let validation = Box::pin(self.validate_replacement(&shaders));
                    Pending {
                        shaders,
                        validation,
                    }
                });
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            let std::task::Poll::Ready(result) = pending.validation.as_mut().poll(&mut cx) else {
                self.pending_reload = Some(pending);
                return;
            };
            (pending.shaders, result)
        };
        let next = match result {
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
        if let Some(layers) = next.layers {
            self.resources.vn_layers.set_pipelines(layers);
        }
        self.resources.backdrop = next.backdrop;
        self.warm_backdrop();
    }
}
