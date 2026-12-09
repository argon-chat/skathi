use anyhow::Result;
use gpui::*;

/// `swap` shows its content with the channels rotated (green turns blue),
/// or with its first parameter set, its first image where the content is;
/// `count` shows the red of its history, and each step adds 0.25 to it.
const LAYER_EFFECTS_HLSL: &str = r#"
        cbuffer GlobalParams: register(b0) {
            float4 gamma_ratios;
            float2 viewport_size;
            float2 contrast;
            uint4 pad;
        };
        struct Quad {
            uint order;
            uint effect_id;
            float4 bounds;
            float4 content_mask;
            float4 content_mask_radii;
            uint4 content_mask_shapes;
            float4 corner_radii;
            float params[32];
            float opacity;
            float time;
            float bleed;
            float backdrop_blur_radius;
            float scale;
            uint flags;
            uint4 corner_shapes;
            float backdrop_reach;
            uint pad;
        };
        StructuredBuffer<Quad> quads: register(t1);
        Texture2D<float4> image: register(t3);
        Texture2D<float4> content: register(t7);
        Texture2D<float4> history: register(t8);
        SamplerState clamp_sampler: register(s1);

        float4 effect_fragment(nointerpolation uint id: TEXCOORD0, float4 position: SV_Position): SV_Target {
            Quad quad = quads[id];
            bool step = (quad.flags & 8u) != 0u;
            float2 origin = quad.bounds.xy;
            float2 p = step ? origin + position.xy : position.xy;
            float4 last = float4(0.0, 0.0, 0.0, 0.0);
            if ((quad.flags & 4u) != 0u) {
                last = history.Load(int3(int2(p - origin), 0));
            }
            if (step) {
                return last + float4(0.25, 0.0, 0.0, 0.0);
            }
            if ((quad.flags & 4u) != 0u) {
                return float4(last.r, 0.0, 0.0, 1.0) * quad.opacity;
            }
            float4 shown = content.SampleLevel(clamp_sampler, p / viewport_size, 0.0);
            if (quad.params[0] > 0.5) {
                return image.Load(int3(0, 0, 0)) * shown.a * quad.opacity;
            }
            return float4(shown.b, shown.r, shown.g, shown.a) * quad.opacity;
        }
    "#;

/// Installs `swap` as app effect 0 and `count` as app effect 1.
pub fn install_layer_effects() -> Result<()> {
    reload_app_effects(
        AppEffects::new(
            "test",
            r#"{"schema": 14, "effects": [
                    {"name": "swap", "backdrop": false, "hlsl": "fx.hlsl"},
                    {"name": "count", "backdrop": false, "history": true, "hlsl": "fx.hlsl"}
                ]}"#,
            [("fx.hlsl".to_string(), LAYER_EFFECTS_HLSL.to_string())],
        )
        .map_err(anyhow::Error::msg)?,
    );
    Ok(())
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
    Bounds::new(
        point(ScaledPixels(x), ScaledPixels(y)),
        size(ScaledPixels(width), ScaledPixels(height)),
    )
}

pub fn layer_effect(
    effect_id: u32,
    area: Bounds<ScaledPixels>,
    opacity: f32,
    flags: u32,
) -> EffectQuad {
    EffectQuad {
        effect_id,
        bounds: area,
        content_mask: ContentMask {
            bounds: rect(0., 0., 64., 64.),
            ..Default::default()
        },
        opacity,
        scale: 1.,
        flags,
        ..Default::default()
    }
}

/// A black page and an element, a green box and a white corner, that
/// `swap` replaces with a yellow image on the left half and a magenta
/// one on the right; with `images` false neither draw has one.
pub fn stamped_element(images: bool) -> Scene {
    let mask = ContentMask {
        bounds: rect(0., 0., 64., 64.),
        ..Default::default()
    };
    let quad = |area, color: Rgba| Quad {
        bounds: area,
        background: color.into(),
        content_mask: mask.clone(),
        ..Default::default()
    };
    let stamp = |area, bgra: [u8; 4]| {
        let textures = images.then(|| {
            let buffer = image::RgbaImage::from_raw(1, 1, bgra.to_vec()).unwrap();
            let mut set = EffectTextureSet::default();
            set[0] = Some(EffectTexture {
                image: std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
                linear: false,
            });
            std::sync::Arc::new(set)
        });
        VnEffectDraw {
            quad: EffectQuad {
                params: EffectQuad::params_from(&[1.]),
                ..layer_effect(effect_id::COUNT, area, 1., EFFECT_FLAG_NEEDS_CONTENT)
            },
            history: 0,
            textures,
        }
    };
    let mut scene = Scene::default();
    scene.insert_primitive(quad(rect(0., 0., 64., 64.), rgb(0x000000)));
    scene.vn_push_effect(VnEffectPaint {
        draws: vec![
            stamp(rect(0., 0., 32., 64.), [0, 255, 255, 255]),
            stamp(rect(32., 0., 32., 64.), [255, 0, 255, 255]),
        ],
        content: true,
        content_mask: mask.clone(),
    });
    scene.insert_primitive(quad(rect(16., 16., 32., 32.), rgb(0x00ff00)));
    scene.insert_primitive(quad(rect(0., 0., 8., 8.), rgb(0xffffff)));
    scene.vn_pop_isolation();
    scene.finish();
    scene
}
