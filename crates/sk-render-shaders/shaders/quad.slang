#include "common.slang"
#include "quad_shape.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<Quad> quads : register(t1);

Quad load_quad(uint index) {
    return quads[index];
}
#endif

struct QuadVarying {
    float4 position : SV_Position;
    nointerpolation uint quad_id : TEXCOORD0;
    float2 local_position : TEXCOORD1;
    nointerpolation float4 border_color : TEXCOORD2;
    nointerpolation float4 background_solid : TEXCOORD3;
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD4;
#endif
};

[shader("vertex")]
QuadVarying quad_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    // Computing this first preserves the reference interpolation of rotated gradients on WARP.
    float2 unit = unit_vertex(indices.vertex_id);
    uint quad_id = instance_index(indices);
    Quad quad = load_quad(quad_id);
    Bounds bounds = quad.bounds;
    if (is_plain_rect(quad) & is_off_grid(quad.transformation)) {
        bounds.origin -= 1.0;
        bounds.size += 2.0;
    }

    QuadVarying output;
    output.quad_id = quad_id;
    output.local_position = unit * bounds.size + bounds.origin;
#if defined(SK_WGPU)
    // Separate dot products change rasterization at rotated edges on OpenGL.
    float2x2 rotation = float2x2(quad.transformation.rotation_scale[0], quad.transformation.rotation_scale[1]);
    float2 position = mul(output.local_position, transpose(rotation)) + quad.transformation.translation;
#else
    float2 position = transform_position(output.local_position, quad.transformation);
#endif
    output.position = device_position(position);
    output.border_color = hsla_to_rgba(quad.border_color);
    output.background_solid = hsla_to_rgba(quad.background.solid);
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, quad.content_mask.bounds);
#else
    clip_distance = clip_distances(position, quad.content_mask.bounds);
#endif
    return output;
}

[shader("fragment")]
float4 quad_fragment(QuadVarying input) : SV_Target {
    // Derivatives must be taken before the first divergent return.
    float2 local_step = fwidth(input.local_position);
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) {
        return float4(0.0);
    }
#endif
    Quad quad = load_quad(input.quad_id);
    float4 background = gradient_color(input.quad_id, quad.background, input.local_position,
                                       quad.bounds, input.background_solid);
    float4 color = quad_shape_color(quad, background, input.border_color, input.local_position, local_step);
    float mask = content_mask_coverage(input.position.xy, quad.content_mask);
    return blend_color(color, mask);
}
