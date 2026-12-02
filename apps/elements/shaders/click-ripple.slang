import sk;
import sk.ease;
import sk.sdf;

[SkEffect("click-ripple")]
struct ClickRipple : IEffect
{
    [SkColor] [SkDefault("#ffffff60")] float4 tint;
    // The time and place of the last click, written from JS: performance.now() / 1000 and 0..1.
    [SkAnimatedFor(0.6)] [SkDefault("-100")] float clickedAt;
    [SkDefault("0.5 0.5")] float2 origin;

    float4 shade(EffectInput input)
    {
        float t = progress(input.time, clickedAt, 0.6);
        float reach = length(input.size);
        float radius = CubicBezier.easeOut().at(t) * reach;
        float d = Sdf.circle(input.px - origin * input.size, radius);
        float fade = 1.0 - easeInQuad(t);
        float a = Sdf.coverage(d) * fade * (t < 1.0 ? 1.0 : 0.0);
        return sk_premultiply(tint) * a;
    }
};
