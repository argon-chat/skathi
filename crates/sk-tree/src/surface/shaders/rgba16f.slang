#ifdef SK_METAL
[[vk::binding(0, 0)]] Texture2D<float4> frame;
[[vk::binding(1, 0)]] WTexture2D<float4> output;
#else
Texture2D<float4> frame : register(t0);
#endif

float3 srgb_pow(float3 c) {
#ifdef SK_METAL
    __intrinsic_asm "precise::pow($0, float3(1.0f / 2.4f))";
#else
    return pow(c, 1.0 / 2.4);
#endif
}

float4 map_texel(int2 at) {
    float4 texel = frame.Load(int3(at, 0));
    float3 c = saturate(texel.rgb);
    float3 srgb = select(c < 0.0031308, c * 12.92, 1.055 * srgb_pow(c) - 0.055);
    return float4(srgb, saturate(texel.a));
}

#ifdef SK_METAL
[shader("compute")]
[numthreads(8, 8, 1)]
void rgba16f_to_bgra(uint2 at : SV_DispatchThreadID) {
    uint width, height;
    output.GetDimensions(width, height);
    if (at.x >= width || at.y >= height) return;
    output.Store(at, map_texel(int2(at)));
}
#else
[shader("vertex")]
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 at = float2((id << 1) & 2, id & 2);
    return float4(at * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

[shader("fragment")]
float4 ps(float4 at : SV_Position) : SV_Target {
    return map_texel(int2(at.xy));
}
#endif
