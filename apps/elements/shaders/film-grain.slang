import sk;
import sk.noise;

[SkEffect("film-grain")]
[SkBackdrop]
struct FilmGrain : IEffect
{
    [SkRange(0.0, 0.3)] [SkDefault("0.06")] float strength;
    [SkAnimated] [SkDefault("24")] float fps;

    float4 shade(EffectInput input)
    {
        float frame = floor(input.time * fps);
        // A new grain every frame, the same on every GPU, mean 0.
        float grain = triangular(hash(float3(floor(input.px), frame)));
        float3 rgb = input.backdrop.rgb + grain * strength * input.backdrop.a;
        return float4(dither(rgb, input.px, frame, 255.0), input.backdrop.a) * input.coverage;
    }
};
