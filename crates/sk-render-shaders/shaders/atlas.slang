float2 texture_size() {
    uint width, height;
    atlas_texture.GetDimensions(width, height);
    return float2(width, height);
}

float4 sample_atlas(Texture2D<float4> atlas, float2 uv) {
#if defined(SK_METAL)
    return sample_linear(atlas, uv);
#else
    return atlas.SampleLevel(atlas_sampler, uv, 0.0);
#endif
}

float4 tile_clamp(AtlasTile tile, float2 size) {
    float2 origin = float2(tile.bounds.origin);
    return float4(origin + 0.5, origin + float2(tile.bounds.size) - 0.5) / size.xyxy;
}

float4 encode_sampled_texel(float4 color, uint word) {
    uint code = word & 0x07ffffffu;
    uint headroom = (word & 0x80000000u) != 0u ? (code == 0u ? 0u : code + 0x3f7fffffu) : word;
    if (headroom == 0u) return color;
    float3 light = min(color.rgb, asfloat(headroom));
    bool signed_hdr = (word & 0xc0000000u) == 0xc0000000u;
    float3 encoded = signed_hdr ? sign(light) * linear_to_srgb(abs(light)) : linear_to_srgb(max(light, 0.0));
    return float4(encoded, saturate(color.a));
}
