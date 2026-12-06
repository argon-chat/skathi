import sk.gpu;

static const int TILE = 4;

struct Light
{
    float3 position;
    float radius;
    float2x2 rotation;
};

struct Uniforms
{
    float2x2 m22;
    float3x3 m33;
    float4x3 m43;
    float4x4 m44;
    float weights[4];
    Light light;
    uint count;
};

struct Particle
{
    float2x2 m22;
    float3x3 m33;
    float4x3 m43;
    float3 velocity;
    float mass;
};

struct Sim
{
    StructuredBuffer<float> weights;
    RWStructuredBuffer<Particle> particles;
    [SkFormat("rgba8unorm")] WTexture2D<float4> image;
    [SkFormat("r32float")] RWTexture2D<float> heights;
};

ParameterBlock<Uniforms> frame;
ParameterBlock<Sim> sim;

groupshared float tile[TILE * TILE];

[SkShader("compute")]
[SkWorkgroup(TILE, TILE)]
void simulate(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex)
{
    tile[index] = frame.weights[index % 4] + sim.weights[1];
    GroupMemoryBarrierWithGroupSync();
    Particle p = sim.particles[id.x];
    p.m22 = mul(p.m22, frame.m22);
    p.m33 = mul(p.m33, frame.m33);
    p.m43 = frame.m43 + float4x3(frame.m44[0].xyz, frame.m44[1].xyz, frame.light.position, float3(frame.light.rotation[0], frame.light.radius));
    p.velocity += float3(tile[0], float(frame.count), 0);
    sim.particles[id.x] = p;
    sim.image.Store(id.xy, float4(p.mass, 0, 0, 1));
    sim.heights[id.xy] = sim.heights[id.xy] + p.mass;
}
