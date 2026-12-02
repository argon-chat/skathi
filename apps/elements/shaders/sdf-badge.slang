import sk;
import sk.sdf;

/// A rounded body with a dot welded to its top-right corner.
float badge(float2 p, float2 extent)
{
    float body = Sdf.roundedBox(p, extent, 10.0);
    float dot = Sdf.circle(p - float2(extent.x - 4.0, -extent.y + 4.0), 7.0);
    return Sdf.smoothUnion(body, dot, 4.0);
}

[SkEffect("sdf-badge")]
struct SdfBadge : IEffect
{
    [SkColor] [SkDefault("#2b6cff")] float4 fill;
    [SkLength] [SkBleed] [SkDefault("12")] float shadow;

    float4 shade(EffectInput input)
    {
        float2 p = input.px - input.size * 0.5;
        float2 extent = input.size * 0.5 - 8.0;
        float d = badge(p, extent);
        float drop = badge(Sdf.translate(p, float2(0.0, 3.0)), extent);
        float4 under = float4(0.0, 0.0, 0.0, 0.35) * Sdf.glow(drop, shadow);
        float4 body = sk_premultiply(fill) * Sdf.coverage(d);
        float4 ring = float4(1.0, 1.0, 1.0, 1.0) * (0.6 * Sdf.stroke(d, 1.5, StrokeAlign.Inside));
        return sk_over(sk_over(under, body), ring);
    }
};
