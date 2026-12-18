#include "common.slang"

#if defined(SK_METAL)
[[vk::binding(1, 0)]] StructuredBuffer<SurfaceBounds> surfaces : register(t1);
[[vk::binding(4, 0)]] Texture2D<float4> y_texture : register(t4);
[[vk::binding(5, 0)]] Texture2D<float4> cb_cr_texture : register(t5);
#else
[[vk::binding(1, 1)]] Texture2D<float4> y_texture;
[[vk::binding(2, 1)]] Texture2D<float4> cb_cr_texture;
[[vk::binding(3, 1)]] SamplerState surface_sampler;

float4 sample_linear(Texture2D<float4> image, float2 uv) {
    return image.SampleLevel(surface_sampler, uv, 0.0);
}
#endif

struct SurfaceVarying {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
#if defined(SK_METAL)
    nointerpolation float4 mask_bounds : TEXCOORD1;
    nointerpolation float4 mask_radii : TEXCOORD2;
    nointerpolation uint4 mask_shapes : TEXCOORD3;
#endif
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD4;
#endif
};

[shader("vertex")]
SurfaceVarying surface_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    SurfaceVarying output;
#if defined(SK_METAL)
    SurfaceBounds surface = surfaces[instance_index(indices)];
    pack_mask(surface.content_mask, output.mask_bounds, output.mask_radii, output.mask_shapes);
#else
    SurfaceBounds surface = surface_locals;
#endif
    output.uv = unit_vertex(indices.vertex_id);
    float2 position = surface.bounds.origin + output.uv * surface.bounds.size;
    output.position = device_position(position);
#if defined(SK_SOFT_CLIP)
    // Naga's SPIR-V writer cannot pass a pointer to a nested uniform member.
    output.clip_distance = clip_distances(position, surface.content_mask.bounds.origin, surface.content_mask.bounds.size);
#else
    clip_distance = clip_distances(position, surface.content_mask.bounds);
#endif
    return output;
}

[shader("fragment")]
float4 surface_fragment(SurfaceVarying input) : SV_Target {
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) return 0.0;
#endif
    float y = sample_linear(y_texture, input.uv).r;
    float2 chroma = sample_linear(cb_cr_texture, input.uv).rg;
    float3 rgb = y + chroma.x * float3(0.0, -0.3441, 1.7720)
                   + chroma.y * float3(1.4020, -0.7141, 0.0) + float3(-0.7010, 0.5291, -0.8860);
#if defined(SK_METAL)
    float alpha = flat_mask_coverage(input.position.xy, input.mask_bounds, input.mask_radii, input.mask_shapes);
#else
    float alpha = 1.0;
#endif
    return float4(rgb, alpha);
}
