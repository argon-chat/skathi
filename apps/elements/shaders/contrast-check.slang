import sk;
import sk.color;

[SkEffect("contrast-check")]
[SkBackdrop]
struct ContrastCheck : IEffect
{
    [SkColor] [SkDefault("#ffffff")] float4 ink;
    [SkDefault("4.5")] [SkRange(1.0, 21.0)] float minimum;

    float4 shade(EffectInput input)
    {
        Color back = Color.fromPremultiplied(input.backdrop);
        float ratio = back.contrast(Color.fromSrgb(ink));
        float stripe = step(0.5, frac((input.px.x + input.px.y) / 12.0));
        Color warn = Color.fromHex(0xff2d55);
        Color shown = ratio < minimum ? back.mix<LinearSrgb>(warn, 0.6 * stripe) : back;
        return shown.withAlpha(1.0).toPremultiplied();
    }
};
