use std::sync::OnceLock;
use windows::{Win32::Graphics::DirectWrite::*, core::Interface};
#[derive(Clone, Copy)]
pub struct FontInfo {
    pub gamma_ratios: [f32; 4],
    pub grayscale_enhanced_contrast: f32,
    pub subpixel_enhanced_contrast: f32,
    pub is_bgr: bool,
}

pub fn hdr_light_limit(live_headroom: Option<f32>, asked: f32) -> f32 {
    let headroom = live_headroom.unwrap_or(asked);
    gpui::vn_srgb_encode(if headroom.is_finite() {
        headroom.max(1.0)
    } else {
        1.0
    })
}

pub fn get_font_info() -> &'static FontInfo {
    static CACHED_FONT_INFO: OnceLock<FontInfo> = OnceLock::new();
    CACHED_FONT_INFO.get_or_init(|| unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let render_params: IDWriteRenderingParams1 =
                factory.CreateRenderingParams().unwrap().cast().unwrap();
            if gpui::text_experiment().log {
                log::info!(
                    "SK_TEXT_EXPERIMENT: gamma {}, enhanced contrast {}, grayscale enhanced contrast {}, \
                     ClearType level {}, pixel geometry {}, rendering mode {}",
                    render_params.GetGamma(),
                    render_params.GetEnhancedContrast(),
                    render_params.GetGrayscaleEnhancedContrast(),
                    render_params.GetClearTypeLevel(),
                    render_params.GetPixelGeometry().0,
                    render_params.GetRenderingMode().0
                );
            }
            FontInfo {
                gamma_ratios: gpui::get_gamma_correction_ratios(render_params.GetGamma()),
                grayscale_enhanced_contrast: render_params.GetGrayscaleEnhancedContrast(),
                subpixel_enhanced_contrast: render_params.GetEnhancedContrast(),
                is_bgr: render_params.GetPixelGeometry() == DWRITE_PIXEL_GEOMETRY_BGR,
            }
        })
}
