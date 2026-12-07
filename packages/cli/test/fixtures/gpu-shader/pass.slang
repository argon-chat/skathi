import sk.gpu;
import sk.gpu.sample;

struct Frame
{
    float4 tint;
};

ParameterBlock<Frame> frame;

struct Bloom : IFullscreenPass
{
    Texture2D<float4> source;
    SamplerState linear;
    [SkRange(0, 4)] [SkDefault("1.5")] float radius;
    [SkColor] [SkDefault("#7fd4ff")] float4 glow;
    [SkDefault("2 3")] int2 steps;

    float4 shade(PassInput input)
    {
        float4 soft = gaussian<Gaussian9>(TextureSource(source, linear), input.px, radius);
        return soft * glow * frame.tint + float(steps.x) * input.uv.x;
    }
};
