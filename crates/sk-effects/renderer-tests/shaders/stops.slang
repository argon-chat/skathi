import sk;

[SkEffect("stops")]
struct Stops : IEffect
{
    [SkDefault("#f00 #00f")] SkColors<12> palette;

    float4 shade(EffectInput input)
    {
        int i = min(int(input.local.x * palette.count), palette.count - 1);
        return sk_premultiply(palette.stops[i]);
    }
};
