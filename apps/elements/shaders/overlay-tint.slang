import sk;
import sk.blend;

[SkEffect("overlay-tint")]
[SkBackdrop]
struct OverlayTint : IEffect
{
    [SkColor] [SkDefault("#ff7a1a")] float4 tint;
    [SkRange(0.0, 1.0)] [SkDefault("0.8")] float strength;

    float4 shade(EffectInput input)
    {
        return blend<Blend.Overlay>(input.backdrop, sk_premultiply(tint), strength);
    }
};
