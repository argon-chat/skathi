#include "common.slang"
#include "shadow_shape.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<Shadow> shadows : register(t1);

Shadow load_shadow(uint index) {
    return shadows[index];
}
#endif

struct ShadowVarying {
    float4 position : SV_Position;
    nointerpolation uint shadow_id : TEXCOORD0;
    float2 local_position : TEXCOORD1;
    nointerpolation float4 color : TEXCOORD2;
    nointerpolation float4 blur_shape : TEXCOORD3;
    nointerpolation float4 blur_r1 : TEXCOORD4;
    nointerpolation float4 blur_exponent : TEXCOORD5;
    nointerpolation float4 blur_scale : TEXCOORD6;
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD7;
#endif
};

[shader("vertex")]
ShadowVarying shadow_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    uint index = instance_index(indices);
    Shadow shadow = load_shadow(index);
    ShadowVarying output;
    output.shadow_id = index;
    output.local_position = unit_vertex(indices.vertex_id) * shadow.bounds.size + shadow.bounds.origin;
    float2 position = transform_position(output.local_position, shadow.transformation);
    output.position = device_position(position);
    output.color = hsla_to_rgba(shadow.color);
    PreparedBlurredRoundedRect blur = prepare_blurred_rounded_rect(
        shadow.shape_bounds.size, shadow.shape_corner_radii, shadow.blur_radius);
    output.blur_shape = blur.shape;
    output.blur_r1 = blur.r1;
    output.blur_exponent = blur.exponent;
    output.blur_scale = blur.scale;
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, shadow.content_mask.bounds);
#else
    clip_distance = clip_distances(position, shadow.content_mask.bounds);
#endif
    return output;
}

[shader("fragment")]
float4 shadow_fragment(ShadowVarying input) : SV_Target {
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) {
        return float4(0.0);
    }
#endif
    Shadow shadow = load_shadow(input.shadow_id);
    PreparedBlurredRoundedRect blur = { input.blur_shape, input.blur_r1, input.blur_exponent, input.blur_scale };
    float alpha = shadow_coverage(shadow, blur, input.local_position);
    alpha *= content_mask_coverage(input.position.xy, shadow.content_mask);
    return blend_color(input.color, alpha);
}
