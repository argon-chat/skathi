#include "common.slang"
#include "backdrop.slang"
#include "filter.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<BackdropBlurRect> blur_rects : register(t1);

BackdropBlurRect load_backdrop_blur_rect(uint index) { return blur_rects[index]; }
#endif

struct BlurRectVarying {
    float4 position : SV_Position;
    nointerpolation uint blur_rect_id : TEXCOORD0;
};

[shader("vertex")]
BlurRectVarying blur_rect_vertex(VertexIndices indices
#if defined(SK_D3D12) && !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    BlurRectVarying output;
    output.blur_rect_id = instance_index(indices);
    BackdropBlurRect rect = load_backdrop_blur_rect(output.blur_rect_id);
    float2 unit = unit_vertex(indices.vertex_id);
#if defined(SK_D3D12) && !defined(SK_SOFT_CLIP)
    float2 position = rect.bounds.origin + unit * rect.bounds.size;
    clip_distance = clip_distances(position, rect.content_mask.bounds);
#else
    Bounds mask = rect.content_mask.bounds;
    float2 origin = max(rect.bounds.origin, mask.origin);
    float2 corner = min(rect.bounds.origin + rect.bounds.size, mask.origin + mask.size);
    float2 position = origin + unit * max(corner - origin, 0.0);
#endif
    output.position = device_position(position);
    return output;
}

float4 filter_backdrop(float4 color, BackdropBlurRect rect, uint first, uint count, bool extended) {
    float light = extended ? 65504.0 : 1.0;
    return clamp_premultiplied(filter_premultiplied(color, rect.filter_start, first, count, light), extended);
}

float4 composite_blur_rect(BlurRectVarying input, bool extended) {
    BackdropBlurRect rect = load_backdrop_blur_rect(input.blur_rect_id);
    float2 position = input.position.xy;
#if !defined(SK_METAL)
    float2 uv = position / globals.viewport_size;
#else
    float2 uv = position / float2(viewport_size);
#endif
    float sdf = shaped_quad_sdf(position, rect.bounds, rect.corner_radii, rect.corner_shapes);
    float shape_alpha = saturate(0.5 - sdf);
    float4 original = sample_backdrop(backdrop_page, uv);
    float4 blurred = sample_backdrop(processed, uv);
    if (rect.filter_after != 0u)
        blurred = filter_backdrop(blurred, rect, rect.filter_before, rect.filter_after, extended);
    float4 tint = hsla_to_rgba(rect.tint);
    if (tint.a > 0.0) {
        float4 above = float4(tint.rgb * tint.a, tint.a);
        blurred = clamp_premultiplied(above + blurred * (1.0 - tint.a), extended);
    }
    // Blending is disabled, so the mask edge restores the untouched page.
    float coverage = shape_alpha * saturate(rect.opacity) * content_mask_coverage(position, rect.content_mask);
    return clamp_premultiplied(lerp(original, blurred, coverage), extended);
}

[shader("fragment")]
float4 blur_rect_fragment(BlurRectVarying input) : SV_Target {
    return composite_blur_rect(input, extended_backdrop());
}

#if !defined(SK_D3D12)
[shader("fragment")]
float4 blur_rect_extended_fragment(BlurRectVarying input) : SV_Target {
    return composite_blur_rect(input, true);
}
#endif

struct BackdropFilterVarying {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
    nointerpolation uint blur_rect_id : TEXCOORD1;
};

[shader("vertex")]
BackdropFilterVarying backdrop_filter_vertex(VertexIndices indices) {
    float2 unit = float2(float(indices.vertex_id & 1u), 0.5 * float(indices.vertex_id & 2u));
    BackdropFilterVarying output;
    output.position = float4(unit * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    output.uv = unit;
    output.blur_rect_id = instance_index(indices);
    return output;
}

// `blur_downsample_fragment`, with each tap going through the functions written before `blur()`.
// A tap is the mean of two by two texels, the only mixing ahead of a function that clips.
float4 filter_downsample(BackdropFilterVarying input, bool extended) {
    BackdropBlurRect rect = load_backdrop_blur_rect(input.blur_rect_id);
    uint width, height;
    processed.GetDimensions(width, height);
    float2 texel = 1.0 / float2(width, height);
    float4 color = 0.0;
    for (uint tap = 0u; tap < 5u; ++tap) {
        float2 offset = tap == 4u ? 0.0 : float2(tap & 1u, tap >> 1u) * 2.0 - 1.0;
        float4 sampled = sample_backdrop(processed, input.uv + offset * texel);
        color += (tap == 4u ? 0.5 : 0.125) * filter_backdrop(sampled, rect, 0u, rect.filter_before, extended);
    }
    return clamp_premultiplied(color, extended);
}

[shader("fragment")]
float4 backdrop_filter_fragment(BackdropFilterVarying input) : SV_Target {
    return filter_downsample(input, extended_backdrop());
}

#if !defined(SK_D3D12)
[shader("fragment")]
float4 backdrop_filter_extended_fragment(BackdropFilterVarying input) : SV_Target {
    return filter_downsample(input, true);
}
#endif
