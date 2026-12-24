#include "common.slang"
#include "underline_shape.slang"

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

[shader("fragment")]
float4 underline_fragment(UnderlineVarying input) : SV_Target {
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) {
        return float4(0.0);
    }
#endif
    Underline underline = load_underline(input.underline_id);
    float mask = content_mask_coverage(input.position.xy, underline.content_mask);
    return blend_color(input.color, underline_coverage(underline, input.local_position) * mask);
}
