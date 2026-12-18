#if defined(SK_METAL)
// The EDR pipeline blends the minimum into RGB and keeps destination alpha.
[shader("fragment")]
float4 vn_light_limit_fragment(uniform float limit) : SV_Target {
    return float4(limit);
}
#else
[[vk::binding(0, 0)]] cbuffer HdrOutput : register(b1) {
    float sdr_white;
#if defined(SK_WGPU)
    uint premultiplied;
    float light_limit;
    uint pad;
#else
    float light_limit;
    float2 pad;
#endif
};
[[vk::binding(1, 0)]] Texture2D<float4> hdr_scene : register(t0);

[shader("vertex")]
float4 hdr_output_vertex(uint id : SV_VertexID) : SV_Position {
    float2 at = float2(float((id << 1u) & 2u), float(id & 2u));
    return float4(at * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float3 hdr_decode(float3 encoded) {
    float3 magnitude = abs(encoded);
    float3 curve = pow((magnitude + 0.055) / 1.055, 2.4);
#if defined(SK_D3D12)
    return sign(encoded) * lerp(magnitude / 12.92, curve, step(0.04045, magnitude));
#else
    return sign(encoded) * select(magnitude < 0.04045, magnitude / 12.92, curve);
#endif
}

[shader("fragment")]
float4 hdr_output_fragment(float4 position : SV_Position) : SV_Target {
    float4 color = hdr_scene.Load(int3(int2(position.xy), 0));
    float alpha = saturate(color.a);
    float limit = max(light_limit, 1.0);
#if defined(SK_WGPU)
    if (premultiplied == 0u) {
        float3 above = min(max(color.rgb, 1.0), limit);
        float3 light = hdr_decode(min(color.rgb, 1.0)) + hdr_decode(above) - 1.0;
        return float4(light * sdr_white, alpha);
    }
#endif
    // Decode the stored value through SDR white. Only excess light uses straight RGB.
    float3 straight = select(alpha > 0.0, color.rgb / alpha, float3(0.0));
    float3 above = min(max(straight, 1.0), limit);
    float3 light = hdr_decode(min(color.rgb, alpha)) + (hdr_decode(above) - 1.0) * alpha;
    return float4(light * sdr_white, alpha);
}
#endif
