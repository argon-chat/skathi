#include "common.slang"
#include "backdrop.slang"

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
    if (rect.saturation != 1.0) {
        float luma = blurred.g + 0.213 * (blurred.r - blurred.g) + 0.072 * (blurred.b - blurred.g);
        blurred.rgb = luma + rect.saturation * (blurred.rgb - luma);
        blurred = clamp_premultiplied(blurred, extended);
    }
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
