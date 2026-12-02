import sk;
import sk.color;

[SkEffect("aurora")]
struct Aurora : IEffect
{
    [SkColor] [SkDefault("#ff5f6d")] float4 start;
    [SkColor] [SkDefault("#3fd2c7")] float4 end;
    [SkAnimated] [SkDefault("1")] float speed;

    float4 shade(EffectInput input)
    {
        Color a = Color.fromSrgb(start);
        Color b = Color.fromSrgb(end);
        Color c = a.mix<Oklch>(b, input.local.x, HueInterpolation.Longer);
        float3 lch = c.to<Oklch>();
        lch.z += input.time * speed * 20.0;
        return Color.from<Oklch>(lch, c.alpha).toPremultiplied();
    }
};
