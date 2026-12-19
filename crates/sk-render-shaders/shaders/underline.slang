#include "common.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<Underline> underlines : register(t1);

Underline load_underline(uint index) {
    return underlines[index];
}
#endif

struct UnderlineVarying {
    float4 position : SV_Position;
    nointerpolation uint underline_id : TEXCOORD0;
    float2 local_position : TEXCOORD1;
    nointerpolation float4 color : TEXCOORD2;
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD3;
#endif
};

[shader("vertex")]
UnderlineVarying underline_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    uint index = instance_index(indices);
    Underline underline = load_underline(index);
    UnderlineVarying output;
    output.underline_id = index;
    output.local_position = unit_vertex(indices.vertex_id) * underline.bounds.size + underline.bounds.origin;
    float2 position = transform_position(output.local_position, underline.transformation);
    output.position = device_position(position);
    output.color = hsla_to_rgba(underline.color);
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, underline.content_mask.bounds);
#else
    clip_distance = clip_distances(position, underline.content_mask.bounds);
#endif
    return output;
}

float decoration_coverage(uint style, float2 pos, float width, float t) {
    if (style == 2u) {
        float dash = min(width, 3.0 * t);
        float intervals = max(1.0, floor((width - dash) / (5.0 * t) + 0.5));
        float pitch = max(0.001, (width - dash) / intervals);
        float x = pos.x - 0.5 * dash;
        return saturate(0.5 + 0.5 * dash - abs(x - pitch * floor(x / pitch + 0.5)));
    }
    if (style == 3u) {
        return pattern_coverage(pos.x, pos.y, width, t, 0.0, 0.0, false);
    }
    return saturate(0.5 + abs(pos.y - 1.5 * t) - 0.5 * t);
}

[shader("fragment")]
float4 underline_fragment(UnderlineVarying input) : SV_Target {
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) {
        return float4(0.0);
    }
#endif

    const float WAVE_FREQUENCY = 2.0;
    const float WAVE_HEIGHT_RATIO = 0.8;

    Underline underline = load_underline(input.underline_id);
    float mask = content_mask_coverage(input.position.xy, underline.content_mask);
    if (underline.style >= 2u) {
        mask *= decoration_coverage(underline.style, input.local_position - underline.bounds.origin,
                                    underline.bounds.size.x, underline.thickness);
    }
    if (underline.style == 1u) {
        float half_thickness = underline.thickness * 0.5;
        float2 origin = underline.bounds.origin;

        float2 st = ((input.local_position - origin) / underline.bounds.size.y) - float2(0., 0.5);
        float frequency = (M_PI_F * WAVE_FREQUENCY * underline.thickness) / underline.bounds.size.y;
        float amplitude = (underline.thickness * WAVE_HEIGHT_RATIO) / underline.bounds.size.y;

        float sine = sin(st.x * frequency) * amplitude;
        float dSine = cos(st.x * frequency) * amplitude * frequency;
        float distance = (st.y - sine) / sqrt(1. + dSine * dSine);
        float distance_in_pixels = distance * underline.bounds.size.y;
        float distance_from_top_border = distance_in_pixels - half_thickness;
        float distance_from_bottom_border = distance_in_pixels + half_thickness;
        float alpha = saturate(
            0.5 - max(-distance_from_bottom_border, distance_from_top_border));
        return blend_color(input.color, alpha * mask);
    } else {
        return blend_color(input.color, mask);
    }
}
