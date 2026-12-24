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
