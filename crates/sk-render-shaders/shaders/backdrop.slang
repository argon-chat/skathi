#if defined(SK_BLUR_RECT)
#define SK_BLUR_GROUP 2
[[vk::binding(10, 2)]] Texture2D<float4> backdrop_page : register(t13);
#else
#define SK_BLUR_GROUP 0
#endif
[[vk::binding(0, SK_BLUR_GROUP)]] Texture2D<float4> processed : register(t0);
#if !defined(SK_METAL)
[[vk::binding(1, SK_BLUR_GROUP)]] SamplerState clamp_sampler : register(s1);
#endif

float4 sample_backdrop(Texture2D<float4> source, float2 uv) {
#if defined(SK_METAL)
    __requirePrelude("constexpr sampler sk_backdrop_sampler(address::clamp_to_edge, mag_filter::linear, min_filter::linear);");
    __intrinsic_asm "$0.sample(sk_backdrop_sampler, $1, level(0.0f))";
#else
    return source.SampleLevel(clamp_sampler, uv, 0.0);
#endif
}

bool extended_backdrop() {
#if defined(SK_D3D12)
    return globals.extended_range != 0u;
#else
    return false;
#endif
}

float4 clamp_premultiplied(float4 color, bool extended) {
    float alpha = saturate(color.a);
    // HDR permits light above alpha up to the largest finite half.
    float bound = extended ? 65504.0 : alpha;
    return float4(clamp(color.rgb, 0.0, bound), alpha);
}
