#include "common.slang"

#if defined(SK_METAL)
[[vk::binding(3, 0)]] cbuffer AtlasSize : register(b3) { int2 atlas_size; };
[[vk::binding(4, 0)]] Texture2D<float4> atlas_texture : register(t4);
#elif defined(SK_D3D12)
Texture2D<float4> atlas_texture : register(t0);
SamplerState atlas_sampler : register(s0);
#define SK_GAMMA globals
#else
[[vk::binding(0, 2)]] Texture2D<float4> atlas_texture;
[[vk::binding(1, 2)]] SamplerState atlas_sampler;
[[vk::binding(1, 0)]] ConstantBuffer<GammaParams> glyph_gamma;
#define SK_GAMMA glyph_gamma
#endif

#include "atlas.slang"

float2 vertex_atlas_size() {
#if defined(SK_METAL)
    return float2(atlas_size);
#else
    return texture_size();
#endif
}

#if defined(SK_POLYCHROME_SPRITE)

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<PolychromeSprite> sprites : register(t1);

#if defined(SK_METAL)
[ForceInline]
#endif
PolychromeSprite load_polychrome_sprite(uint index) {
    return sprites[index];
}
#endif

struct ColorVarying {
    float4 position : SV_Position;
    nointerpolation uint sprite_id : TEXCOORD0;
    float2 tile_position : TEXCOORD1;
    float2 local_position : TEXCOORD2;
#if !defined(SK_METAL)
    nointerpolation float4 tile_clamp : TEXCOORD3;
#endif
#if defined(SK_D3D12)
    nointerpolation uint texel_aligned : TEXCOORD4;
#endif
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD4;
#endif
};

[shader("vertex")]
ColorVarying polychrome_sprite_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    ColorVarying output;
    output.sprite_id = instance_index(indices);
    PolychromeSprite sprite = load_polychrome_sprite(output.sprite_id);
    float2 unit = unit_vertex(indices.vertex_id);
    float2 size = vertex_atlas_size();
    output.local_position = sprite.bounds.origin + unit * sprite.bounds.size;
    float2 position = transform_position(output.local_position, sprite.transformation);
    output.position = device_position(position);
    output.tile_position = (float2(sprite.tile.bounds.origin) + unit * float2(sprite.tile.bounds.size)) / size;
#if !defined(SK_METAL)
    output.tile_clamp = tile_clamp(sprite.tile, size);
#endif
#if defined(SK_D3D12)
    TransformationMatrix transform = sprite.transformation;
    output.texel_aligned = all(sprite.bounds.size == float2(sprite.tile.bounds.size))
        & all(sprite.bounds.origin == round(sprite.bounds.origin))
        & all(transform.rotation_scale[0] == float2(1.0, 0.0))
        & all(transform.rotation_scale[1] == float2(0.0, 1.0))
        & all(transform.translation == 0.0) ? 1u : 0u;
#endif
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, sprite.content_mask.bounds);
#else
    clip_distance = clip_distances(position, sprite.content_mask.bounds);
#endif
    return output;
}

float4 surface_weights(float t, bool cubic) {
    if (!cubic) return float4(0.0, 1.0 - t, t, 0.0);
    float t2 = t * t;
    float t3 = t2 * t;
    return 0.5 * float4(-t + 2.0*t2 - t3, 2.0 - 5.0*t2 + 3.0*t3,
                        t + 4.0*t2 - 3.0*t3, -t2 + t3);
}

#if defined(SK_WGPU)
// WGSL drops the unroll hint. Constant sample indices remove branches in the 4x4 filter.
#define SK_SURFACE_UNROLL [ForceUnroll]
#else
#define SK_SURFACE_UNROLL [unroll]
#endif

// Filter associated colours, limiting overshoot to the four enclosing texels.
float4 sample_surface(float2 uv, AtlasTile tile, uint mode) {
    int2 lo = tile.bounds.origin;
    int2 hi = lo + tile.bounds.size - 1;
    float2 pos = uv * texture_size();
    if (mode == 4u) {
        return atlas_texture.Load(int3(clamp(int2(floor(pos)), lo, hi), 0));
    }
    pos -= 0.5;
    int2 base = int2(floor(pos));
    float2 t = pos - float2(base);
    float4 wx = surface_weights(t.x, (mode & 1u) != 0u);
    float4 wy = surface_weights(t.y, (mode & 2u) != 0u);
    float4 sum = 0.0;
    float4 bilinear = 0.0;
    float4 low = 65504.0, high = -65504.0;
    SK_SURFACE_UNROLL for (int y = 0; y < 4; ++y) {
        SK_SURFACE_UNROLL for (int x = 0; x < 4; ++x) {
            int2 coord = clamp(base + int2(x - 1, y - 1), lo, hi);
            float4 c = atlas_texture.Load(int3(coord, 0));
            float4 associated = float4(c.rgb * c.a, c.a);
            sum += associated * (wx[x] * wy[y]);
            if (x >= 1 & x <= 2 & y >= 1 & y <= 2) {
                bilinear += associated * ((x == 1 ? 1.0 - t.x : t.x) * (y == 1 ? 1.0 - t.y : t.y));
                low.a = min(low.a, c.a);
                high.a = max(high.a, c.a);
                if (c.a > 0.0) {
                    low.rgb = min(low.rgb, c.rgb);
                    high.rgb = max(high.rgb, c.rgb);
                }
            }
        }
    }
    float alpha = clamp(sum.a, low.a, high.a);
    if (alpha <= 0.0) return float4(0.0);
    if (sum.a <= 0.0) sum = bilinear;
    return float4(clamp(sum.rgb / sum.a, low.rgb, high.rgb), alpha);
}

[shader("fragment")]
float4 polychrome_sprite_fragment(ColorVarying input) : SV_Target {
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) return float4(0.0);
#endif
    PolychromeSprite sprite = load_polychrome_sprite(input.sprite_id);
    uint mode = (sprite.pad & 0x80000000u) != 0u ? (sprite.pad >> 27) & 7u : 0u;
    float4 color;
    if (mode != 0u) {
        color = sample_surface(input.tile_position, sprite.tile, mode);
#if defined(SK_D3D12)
    } else if (input.texel_aligned != 0u) {
        // WARP can round interpolated UVs a filter step away from a texel centre.
        int2 texel = sprite.tile.bounds.origin + int2(input.position.xy - sprite.bounds.origin);
        color = atlas_texture.Load(int3(texel, 0));
#endif
    } else {
#if defined(SK_METAL)
        float4 limits = tile_clamp(sprite.tile, texture_size());
#else
        float4 limits = input.tile_clamp;
#endif
        color = sample_atlas(atlas_texture, clamp(input.tile_position, limits.xy, limits.zw));
    }
    color = encode_sampled_texel(color, sprite.pad);
    if (sprite.tint.a > 0.0) {
        float4 tint = hsla_to_rgba(sprite.tint);
        color.rgb = lerp(color.rgb, tint.rgb, tint.a);
    }
    if (sprite.grayscale != 0u) {
        color.rgb = dot(color.rgb, float3(0.2126, 0.7152, 0.0722));
    }
    float distance = shaped_quad_sdf(input.local_position, sprite.bounds, sprite.corner_radii, sprite.corner_shapes);
    float mask = content_mask_coverage(input.position.xy, sprite.content_mask.bounds, sprite.content_mask.corner_radii, sprite.content_mask.corner_shapes);
    return blend_color(color, sprite.opacity * saturate(0.5 - distance) * mask);
}

#else

#if defined(SK_SUBPIXEL_SPRITE)
#define GLYPH_VERTEX subpixel_sprite_vertex
#define LOAD_GLYPH load_subpixel_sprite
typedef SubpixelSprite Glyph;
#else
#define GLYPH_VERTEX monochrome_sprite_vertex
#define LOAD_GLYPH load_monochrome_sprite
typedef MonochromeSprite Glyph;
#endif

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<Glyph> sprites : register(t1);

#if defined(SK_METAL)
[ForceInline]
#endif
Glyph LOAD_GLYPH(uint index) {
    return sprites[index];
}
#endif

struct GlyphVarying {
    float4 position : SV_Position;
    float2 tile_position : TEXCOORD0;
    nointerpolation float4 color : TEXCOORD1;
#if defined(SK_METAL)
    // Metal already binds sprites in the fragment stage, so the mask and tile need no varyings.
    float4 clip_distance : TEXCOORD2;
    nointerpolation uint sprite_id : TEXCOORD3;
#else
    nointerpolation float4 tile_clamp : TEXCOORD2;
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD3;
#endif
    nointerpolation float4 mask_bounds : TEXCOORD4;
    nointerpolation float4 mask_radii : TEXCOORD5;
    nointerpolation uint4 mask_shapes : TEXCOORD6;
    nointerpolation uint coverage_mode : TEXCOORD7;
#endif
};

[shader("vertex")]
GlyphVarying GLYPH_VERTEX(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    uint sprite_id = instance_index(indices);
    Glyph sprite = LOAD_GLYPH(sprite_id);
    TransformationMatrix transform = sprite.transformation;
    bool untransformed = all(transform.rotation_scale[0] == float2(1.0, 0.0))
        & all(transform.rotation_scale[1] == float2(0.0, 1.0))
        & all(transform.translation == 0.0);
    float gutter = untransformed ? 0.0 : 1.0;
    float2 unit = unit_vertex(indices.vertex_id);
#if defined(SK_D3D12) && defined(SK_MONOCHROME_SPRITE)
    // Keep interpolation and the gutter fade in texels, normalizing only at the sample.
    float2 size = float2(1.0);
#else
    float2 size = vertex_atlas_size();
#endif
    float2 tile_size = float2(sprite.tile.bounds.size);
    float2 inset = sprite.bounds.size / tile_size * gutter;
    float2 local = (sprite.bounds.origin - inset) + unit * (sprite.bounds.size + 2.0 * inset);
    float2 position = transform_position(local, transform);
    GlyphVarying output;
    output.position = device_position(position);
    output.tile_position = (float2(sprite.tile.bounds.origin) - gutter + unit * (tile_size + 2.0 * gutter)) / size;
#if !defined(SK_METAL)
    output.tile_clamp = tile_clamp(sprite.tile, size);
#endif
    output.color = hsla_to_rgba(sprite.color);
#if defined(SK_METAL)
    output.sprite_id = sprite_id;
#else
    pack_mask(sprite.content_mask, output.mask_bounds, output.mask_radii, output.mask_shapes);
    output.coverage_mode = sprite.pad == 1u ? 2u : 0u;
#if defined(SK_MONOCHROME_SPRITE)
    if (sprite.raw_coverage != 0u) output.coverage_mode = 1u;
#endif
#endif
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, sprite.content_mask.bounds);
#else
    clip_distance = clip_distances(position, sprite.content_mask.bounds);
#endif
    return output;
}

#if !defined(SK_METAL)
float glyph_mask(GlyphVarying input) {
    return flat_mask_coverage(input.position.xy, input.mask_bounds, input.mask_radii, input.mask_shapes);
}

float4 glyph_sample(GlyphVarying input) {
    float2 uv = clamp(input.tile_position, input.tile_clamp.xy, input.tile_clamp.zw);
#if defined(SK_D3D12) && defined(SK_MONOCHROME_SPRITE)
    float2 fade = saturate(1.0 - abs(input.tile_position - uv));
    uv /= texture_size();
#else
    float2 fade = saturate(1.0 - abs(input.tile_position - uv) * texture_size());
#endif
    return sample_atlas(atlas_texture, uv) * (fade.x * fade.y);
}

// Adapted from Microsoft Terminal's dwrite.hlsl, copyright Microsoft Corporation, MIT.
float3 correct_glyph(float3 coverage, float3 color, uint mode) {
    color = saturate(color);
    float brightness = dot(color, float3(0.30, 0.59, 0.11));
    float multiplier = saturate(4.0 * (0.75 - brightness));
    if (mode == 2u) {
        float luminance = dot(srgb_to_linear(color), float3(0.2126, 0.7152, 0.0722));
        multiplier = 1.0 + 0.86 * (floor(4.0 * luminance + 0.5) / 4.0);
    }
#if defined(SK_SUBPIXEL_SPRITE)
    float contrast = SK_GAMMA.subpixel_enhanced_contrast * multiplier;
    float3 b = color;
#else
    float contrast = SK_GAMMA.grayscale_enhanced_contrast * multiplier;
    float3 b = brightness;
#endif
    float3 a = coverage * (contrast + 1.0) / (coverage * contrast + 1.0);
    float4 gamma_ratios = SK_GAMMA.gamma_ratios;
    float3 correction = (gamma_ratios.x * b + gamma_ratios.y) * a + (gamma_ratios.z * b + gamma_ratios.w);
    return a + a * (1.0 - a) * correction;
}
#endif

#if defined(SK_SUBPIXEL_SPRITE)
struct SubpixelOutput {
    [[vk::location(0), vk::index(0)]] float4 foreground : SV_Target0;
    [[vk::location(0), vk::index(1)]] float4 alpha : SV_Target1;
};

[shader("fragment")]
SubpixelOutput subpixel_sprite_fragment(GlyphVarying input) {
    SubpixelOutput output;
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) {
        output.foreground = float4(0.0);
        output.alpha = float4(0.0);
        return output;
    }
#endif
    float3 rgb = glyph_sample(input).rgb;
    if (SK_GAMMA.is_bgr != 0u) rgb = rgb.bgr;
    float3 corrected = correct_glyph(rgb, input.color.rgb, input.coverage_mode);
    float3 coverage = input.color.a * corrected * glyph_mask(input);
    output.foreground = float4(input.color.rgb, max(coverage.r, max(coverage.g, coverage.b)));
    output.alpha = float4(coverage, 1.0);
    return output;
}
#else
[shader("fragment")]
float4 monochrome_sprite_fragment(GlyphVarying input) : SV_Target {
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) return float4(0.0);
#endif
#if defined(SK_METAL)
    // CoreGraphics already dilates the glyph when rasterizing into the alpha atlas.
    Glyph sprite = LOAD_GLYPH(input.sprite_id);
    float2 size = texture_size();
    float4 limits = tile_clamp(sprite.tile, size);
    float2 uv = clamp(input.tile_position, limits.xy, limits.zw);
    float2 fade = saturate(1.0 - abs(input.tile_position - uv) * size);
    float coverage = sample_atlas(atlas_texture, uv).a * (fade.x * fade.y);
    return blend_color(input.color, coverage * content_mask_coverage(input.position.xy, sprite.content_mask));
#else
    float coverage = glyph_sample(input).r;
    if (input.coverage_mode != 1u) {
        coverage = correct_glyph(float3(coverage), input.color.rgb, input.coverage_mode).r;
    }
    return blend_color(input.color, coverage * glyph_mask(input));
#endif
}
#endif
#endif
