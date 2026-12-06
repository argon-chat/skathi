import sk.gpu;
import sk.color;

[SkVertex]
struct Vertex
{
    float2 position;
    [SkNormalized] float4 color;
};

[SkVertex]
[SkInstance]
struct Instance
{
    float2 offset;
    [SkNormalized] float4 shade;
};

struct Frame
{
    float4x4 transform;
    float4 tint;
};

struct Surface
{
    Texture2D<float4> pattern;
    SamplerState nearest;
};

struct VOut
{
    float4 position : SV_Position;
    float4 color;
};

ParameterBlock<Frame> frame;
ParameterBlock<Surface> surface;

[SkShader("vertex")]
VOut vertexMain(Vertex v, Instance inst)
{
    VOut o;
    o.position = mul(frame.transform, float4(v.position + inst.offset, 0, 1));
    o.color = v.color * inst.shade;
    return o;
}

[SkShader("fragment")]
float4 fragmentMain(VOut i) : SV_Target
{
    float4 texel = surface.pattern.Sample(surface.nearest, float2(0.5, 0.5));
    return i.color * frame.tint * texel;
}
