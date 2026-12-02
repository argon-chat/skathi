import sk;
import sk.color;
import sk.light;
import sk.sample;

[SkEffect("glass-button")]
struct GlassButton : IEffect
{
    [SkLength] [SkDefault("16")] float bevel;
    [SkLength] [SkBackdropReach] [SkDefault("30")] float reach;
    [SkColor] [SkDefault("#ffffff20")] float4 tint;

    float4 shade(EffectInput input)
    {
        // The deepest bend is thickness x sqrt(ior^2 - 1); the blur reads 3 px beyond it.
        float thickness = (reach - gaussianReach<Gaussian5>()) / sqrt(1.5 * 1.5 - 1.0);
        float3 n = bevelNormal(input.sd, screenGradient(input.sd), bevel);
        float2 bend = refractionOffset(n, thickness, 1.5);
        Color seen = Color.fromPremultiplied(gaussian<Gaussian5>(Backdrop(input), input.px + bend));
        Color glass = seen.mix(Color.fromSrgb(tint), tint.a);
        float3 l = normalize(float3(-0.5, -0.7, 0.6));
        float highlight = blinnPhong(n, l, 80.0) + 0.3 * rim(n, 3.0) * fresnelSchlick(n.z, f0FromIor(1.5));
        return (addLight(glass, float3(highlight, highlight, highlight)).toPremultiplied()) * input.coverage;
    }
};
