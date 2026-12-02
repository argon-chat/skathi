import sk;
import sk.color;

[SkEffect("tinted-glass")]
struct TintedGlass : IEffect
{
    [SkColor] [SkDefault("#3d7fff")] float4 tint;
    [SkDefault("0.35")] [SkRange(0.0, 1.0)] float amount;
    [SkLength] [SkBackdropRadius] [SkDefault("12")] float blur;

    float4 shade(EffectInput input)
    {
        Color back = Color.fromPremultiplied(input.backdrop);
        Color glass = back.mix<Oklch>(Color.fromSrgb(tint), amount);
        Color white = Color.fromHex(0xffffff);
        for (int i = 0; i < 6 && glass.contrast(white) < 4.5; i++)
            glass = glass.darken(0.06);
        return glass.withAlpha(1.0).toPremultiplied();
    }
};
