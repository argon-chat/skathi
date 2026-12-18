#include "common.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<VnUnderlay> underlays : register(t1);

VnUnderlay load_vn_underlay(uint index) {
    return underlays[index];
}
#endif

#if defined(SK_D3D12)
Texture2D<float4> atlas_texture : register(t0);
SamplerState atlas_sampler : register(s1);
#elif defined(SK_METAL)
[[vk::binding(0, 0)]] Texture2D<float4> atlas_texture : register(t0);
#else
[[vk::binding(0, 2)]] Texture2D<float4> atlas_texture;
[[vk::binding(1, 2)]] SamplerState atlas_sampler;
#endif

#include "atlas.slang"

struct UnderlayVarying {
    float4 position : SV_Position;
    nointerpolation uint underlay_id : TEXCOORD0;
};

[shader("vertex")]
UnderlayVarying vn_underlay_vertex(VertexIndices indices) {
    UnderlayVarying output;
    output.underlay_id = instance_index(indices);
    VnUnderlay underlay = load_vn_underlay(output.underlay_id);
    float2 origin = max(underlay.bounds.origin, underlay.clip.origin);
    float2 end = min(underlay.bounds.origin + underlay.bounds.size, underlay.clip.origin + underlay.clip.size);
    output.position = device_position(origin + unit_vertex(indices.vertex_id) * max(end - origin, 0.0));
    return output;
}

[shader("fragment")]
float4 vn_underlay_fragment(UnderlayVarying input) : SV_Target {
    VnUnderlay underlay = load_vn_underlay(input.underlay_id);
    float2 position = input.position.xy;
    float2 local = (position - underlay.content.origin) / max(underlay.content.size, 1e-3);
    float2 size = texture_size();
    float4 limits = tile_clamp(underlay.tile, size);
    float2 uv = (float2(underlay.tile.bounds.origin) + local * float2(underlay.tile.bounds.size)) / size;
    float4 color = encode_sampled_texel(sample_atlas(atlas_texture, clamp(uv, limits.xy, limits.zw)), underlay.sampling);
    float2 inset = min(position - underlay.content.origin, underlay.content.origin + underlay.content.size - position);
    float2 half_size = underlay.bounds.size * 0.5;
    float2 p = position - (underlay.bounds.origin + half_size);
    float radius = pick_corner_radius(p, underlay.corner_radii);
    float distance = quad_sdf_impl(abs(p) - half_size + radius, radius);
    float coverage = saturate(min(inset.x, inset.y) + 0.5) * underlay.opacity * saturate(0.5 - distance);
    float alpha = saturate(color.a) * coverage;
    return float4(color.rgb * alpha, alpha);
}
