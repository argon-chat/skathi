import sk;
import sk.tone;

[SkEffect("video-glass")]
[SkBackdropLinear]
struct VideoGlass : IEffect
{
    [SkLength] [SkBackdropRadius] [SkDefault("20")] float radius;
    [SkColor] [SkDefault("#ffffff18")] float4 tint;
    [SkDefault("-0.5")] [SkRange(-3.0, 1.0)] float stops;

    float4 shade(EffectInput input)
    {
        float4 light = input.backdrop;
        float3 seen = exposure(light.rgb / max(light.a, 1e-4), stops);
        seen = softClip(seen, 1.5, 4.0);
        float3 film = sk_frame_to_linear(float4(tint.rgb, 1.0)).rgb;
        return float4(lerp(seen, film, tint.a) * light.a, light.a);
    }
};
