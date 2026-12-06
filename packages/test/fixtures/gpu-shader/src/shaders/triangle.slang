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
    float2 uv;
};

// Reads the first of the vertex stage's outputs, its position and which side faces the viewer.
struct Shaded
{
    float4 position : SV_Position;
    float4 color;
    bool front : SV_IsFrontFace;
};

ParameterBlock<Frame> frame;
ParameterBlock<Surface> surface;

[SkShader("vertex")]
VOut vertexMain(Vertex v, Instance inst)
{
    VOut o;
    o.position = mul(frame.transform, float4(v.position + inst.offset, 0, 1));
    o.color = v.color * inst.shade;
    o.uv = v.position * 0.25 + 0.5;
    return o;
}

[SkShader("fragment")]
float4 fragmentMain(VOut i) : SV_Target
{
    float4 texel = surface.pattern.Sample(surface.nearest, i.uv);
    return i.color * frame.tint * texel;
}

[SkShader("fragment")]
float4 fragmentShaded(Shaded i) : SV_Target
{
    return float4(i.color.rgb, i.front ? step(2.0, i.position.x) : 0.5);
}

[SkShader("fragment")]
float4 fragmentColor(float4 color) : SV_Target
{
    return color.bgra;
}
