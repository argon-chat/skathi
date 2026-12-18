struct NV12Coefficients {
    float4 range;
    float4 matrix;
};

[[vk::binding(0, 0)]] Texture2D<float4> luma;
[[vk::binding(1, 0)]] Texture2D<float4> chroma;
[[vk::binding(2, 0)]] WTexture2D<float4> output;
[[vk::binding(0, 0)]] ConstantBuffer<NV12Coefficients> k;

float2 sample_chroma(Texture2D<float4> image, float2 uv) {
    __requirePrelude("constexpr sampler sk_chroma_sampler(filter::linear, address::clamp_to_edge, coord::normalized);");
    __intrinsic_asm "$0.sample(sk_chroma_sampler, $1).rg";
}

[shader("compute")]
[numthreads(8, 8, 1)]
void nv12_to_bgra(uint2 at : SV_DispatchThreadID) {
    uint width, height;
    output.GetDimensions(width, height);
    if (at.x >= width || at.y >= height) return;
    float2 uv = (float2(at) + 0.5) / float2(width, height);
    float y = (luma.Load(int3(at, 0)).r - k.range.x) * k.range.y;
    float2 c = (sample_chroma(chroma, uv) - k.range.z) * k.range.w;
    float3 rgb = float3(y + k.matrix.x * c.y, y - k.matrix.y * c.x - k.matrix.z * c.y, y + k.matrix.w * c.x);
    output.Store(at, float4(saturate(rgb), 1.0));
}
