#include "common.slang"
#include "backdrop.slang"
#include "filter.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<BackdropBlurRect> blur_rects : register(t1);

BackdropBlurRect load_backdrop_blur_rect(uint index) { return blur_rects[index]; }
#endif

// A pass gets its stages' start and count and the first stage from the vertex stage: most rects
// have no other, and a pixel then reads no buffer for it.
float3x3 first_stage(uint2 stages) {
    if (stages.y == 0u)
        return float3x3(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    return color_stage_matrix(stages.x, 0u);
}

struct BlurRectVarying {
    float4 position : SV_Position;
    nointerpolation uint blur_rect_id : TEXCOORD0;
    nointerpolation float3 stage_red : TEXCOORD2;
    nointerpolation float3 stage_green : TEXCOORD3;
    nointerpolation float3 stage_blue : TEXCOORD4;
    nointerpolation uint2 stages : TEXCOORD5;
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
    output.stages = uint2(color_stage_start(rect.filter_start, rect.filter_before), rect.filter_after);
    float3x3 stage = first_stage(output.stages);
    output.stage_red = stage[0];
    output.stage_green = stage[1];
    output.stage_blue = stage[2];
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

// No function a backdrop takes has a bias or changes alpha.
float4 filter_backdrop(float4 color, float3x3 stage, bool extended) {
    return clamp_premultiplied(float4(mul(stage, color.rgb), color.a), extended);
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
    if (input.stages.y != 0u) {
        float3x3 stage = float3x3(input.stage_red, input.stage_green, input.stage_blue);
        blurred = filter_backdrop(blurred, stage, extended);
        for (uint i = 1u; i < input.stages.y; ++i)
            blurred = filter_backdrop(blurred, color_stage_matrix(input.stages.x, i), extended);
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

struct BackdropFilterVarying {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
    nointerpolation float3 stage_red : TEXCOORD2;
    nointerpolation float3 stage_green : TEXCOORD3;
    nointerpolation float3 stage_blue : TEXCOORD4;
    nointerpolation uint2 stages : TEXCOORD5;
};

[shader("vertex")]
BackdropFilterVarying backdrop_filter_vertex(VertexIndices indices) {
    float2 unit = float2(float(indices.vertex_id & 1u), 0.5 * float(indices.vertex_id & 2u));
    BackdropFilterVarying output;
    output.position = float4(unit * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    output.uv = unit;
    BackdropBlurRect rect = load_backdrop_blur_rect(instance_index(indices));
    output.stages = uint2(rect.filter_start, rect.filter_before);
    float3x3 stage = first_stage(output.stages);
    output.stage_red = stage[0];
    output.stage_green = stage[1];
    output.stage_blue = stage[2];
    return output;
}

// `blur_downsample_fragment`, with each tap going through the functions written before `blur()`.
// A tap is the mean of two by two texels, the only mixing ahead of a function that clips.
float4 filter_downsample(BackdropFilterVarying input, bool extended) {
    uint width, height;
    processed.GetDimensions(width, height);
    float2 texel = 1.0 / float2(width, height);
    float4 center = sample_backdrop(processed, input.uv);
    float4 a = sample_backdrop(processed, input.uv - texel);
    float4 b = sample_backdrop(processed, input.uv + float2(texel.x, -texel.y));
    float4 c = sample_backdrop(processed, input.uv + float2(-texel.x, texel.y));
    float4 d = sample_backdrop(processed, input.uv + texel);
    float3x3 stage = float3x3(input.stage_red, input.stage_green, input.stage_blue);
    for (uint i = 0u; i < input.stages.y; ++i) {
        if (i != 0u)
            stage = color_stage_matrix(input.stages.x, i);
        center = filter_backdrop(center, stage, extended);
        a = filter_backdrop(a, stage, extended);
        b = filter_backdrop(b, stage, extended);
        c = filter_backdrop(c, stage, extended);
        d = filter_backdrop(d, stage, extended);
    }
    return center * 0.5 + (a + b + c + d) * 0.125;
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
