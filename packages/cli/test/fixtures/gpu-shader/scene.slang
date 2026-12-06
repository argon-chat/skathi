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
    [SkNormalized("snorm16x2")] float2 scale;
};

struct VOut
{
    float4 position : SV_Position;
    float4 color;
};

struct Camera
{
    float4x4 viewProjection;
    float4 tint;
    float3 fog;
    float exposure;
};

struct Material
{
    Texture2D<float4> albedo;
    SamplerState linear;
    [SkDynamic] ConstantBuffer<Camera> camera;
};

ParameterBlock<Camera> scene;
ParameterBlock<Material> material;

[SkShader("vertex")]
VOut vertexMain(Vertex v, Instance i)
{
    VOut o;
    o.position = mul(scene.viewProjection, float4(v.position * i.scale + i.offset, 0, 1));
    o.color = v.color * scene.tint;
    return o;
}

[SkShader("fragment")]
float4 fragmentMain(VOut i) : SV_Target
{
    float4 texel = material.albedo.Sample(material.linear, i.position.xy);
    return i.color * texel * material.camera.tint * scene.exposure;
}
