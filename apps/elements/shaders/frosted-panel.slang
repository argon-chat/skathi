import sk;
import sk.light;
import sk.sample;

[SkEffect("frosted-panel")]
struct FrostedPanel : IEffect
{
    [SkLength] [SkBackdropRadius] [SkDefault("18")] float blur;
    // How far the rim reads past the panel; the bend follows from it so the two always agree.
    [SkLength] [SkBackdropReach] [SkDefault("13")] float reach;
    [SkLength] [SkDefault("14")] float rimWidth;
    [SkColor] [SkDefault("#ffffff26")] float4 tint;

    float4 shade(EffectInput input)
    {
        const float spread = 0.2;
        float bend = (reach - 1.0) / (1.0 + spread);   // dispersionReach(bend, spread) == reach
        float rim = 1.0 - saturate(-input.sd / rimWidth);
        float2 inward = -normalize(screenGradient(input.sd) + 1e-6);
        float4 frost = dispersion(Backdrop(input), input.px, inward * bend * rim * rim, spread);
        float4 glass = frost * (1.0 - tint.a) + sk_premultiply(tint);
        return glass * input.coverage;
    }
};
