import sk.gpu;
import sk.gpu.sample;

struct Grade : IFullscreenPass
{
    Texture2D<float4> source;
    SamplerState nearest;
    [SkColor] [SkDefault("#ff8000")] float4 tint;
    [SkRange(0, 2)] [SkDefault("1")] float gain;

    // Where it is, the source's green at the same pixel, and the source's blue (1 everywhere) blurred and
    // scaled by the defaults the writer starts from.
    float4 shade(PassInput input)
    {
        TextureSource texels = TextureSource(source, nearest);
        float blurred = gaussian<Gaussian5>(texels, input.px).b;
        return float4(input.uv.x, texels.at(input.px).g, blurred * tint.g * gain, input.uv.y);
    }
};
