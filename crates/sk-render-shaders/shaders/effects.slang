#include "common.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<EffectQuad> effect_quads : register(t1);

EffectQuad load_effect_quad(uint index) {
    return effect_quads[index];
}
#endif

[[vk::binding(7, 2)]] Texture2D<float4> content : register(t7);
[[vk::binding(1, 2)]] SamplerState clamp_sampler : register(s1);

struct EffectVarying {
    // D3D links the generated effect fragments by register as well as semantic.
    nointerpolation uint effect_quad_id : TEXCOORD0;
    float4 position : SV_Position;
};

[shader("vertex")]
EffectVarying effect_vertex(VertexIndices indices
#if defined(SK_D3D12) && !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    EffectVarying output;
    output.effect_quad_id = instance_index(indices);
    EffectQuad quad = load_effect_quad(output.effect_quad_id);
    float2 unit = unit_vertex(indices.vertex_id);
    // A history step shades the entire history texture, including the bleed.
    bool history = (quad.flags & 8u) != 0u;
    Bounds mask = quad.content_mask.bounds;
#if defined(SK_D3D12) && !defined(SK_SOFT_CLIP)
    float2 position = quad.bounds.origin + unit * quad.bounds.size;
    clip_distance = history ? float4(1.0) : clip_distances(position, mask);
#else
    // The effect fragment interface has no clip varying.
    float2 origin = max(quad.bounds.origin, mask.origin);
    float2 corner = min(quad.bounds.origin + quad.bounds.size, mask.origin + mask.size);
    float2 position = origin + unit * max(corner - origin, 0.0);
#endif
    output.position = history
        ? float4(unit * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0)
        : device_position(position);
    return output;
}

float effect_coverage(float2 position, Bounds bounds, Corners radii) {
    float2 half_size = bounds.size * 0.5;
    float2 p = position - (bounds.origin + half_size);
    float radius = min(pick_corner_radius(p, radii), min(half_size.x, half_size.y));
    float2 q = abs(p) - half_size + radius;
    float distance = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    return saturate(0.5 - distance);
}

[shader("fragment")]
float4 punch_fragment(EffectVarying input) : SV_Target {
    EffectQuad quad = load_effect_quad(input.effect_quad_id);
    float inside = effect_coverage(input.position.xy, quad.bounds, quad.corner_radii);
    float mask = effect_coverage(input.position.xy, quad.content_mask.bounds, quad.content_mask.corner_radii);
    return float4(0.0, 0.0, 0.0, inside * mask * quad.opacity);
}

[shader("fragment")]
float4 content_fragment(EffectVarying input) : SV_Target {
    EffectQuad quad = load_effect_quad(input.effect_quad_id);
    float mask = effect_coverage(input.position.xy, quad.content_mask.bounds, quad.content_mask.corner_radii);
#if !defined(SK_METAL)
    float2 viewport = globals.viewport_size;
#else
    float2 viewport = float2(viewport_size);
#endif
    float4 color = content.SampleLevel(clamp_sampler, input.position.xy / viewport, 0.0);
    return color * (quad.opacity * mask);
}
