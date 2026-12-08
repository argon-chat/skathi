import sk.gpu;

struct Scene
{
    RaytracingAccelerationStructure world;
    RWStructuredBuffer<uint> hits;
};

ParameterBlock<Scene> scene;

[SkShader("compute")]
[SkWorkgroup(1)]
void trace(uint3 id : SV_DispatchThreadID)
{
    RayDesc ray;
    ray.Origin = float3(0.25 + 10.0 * float(id.x), 0.25, -1.0);
    ray.Direction = float3(0.0, 0.0, 1.0);
    ray.TMin = 0.0;
    ray.TMax = 100.0;
    RayQuery<RAY_FLAG_NONE> query;
    query.TraceRayInline(scene.world, RAY_FLAG_NONE, 0xff, ray);
    query.Proceed();
    bool hit = query.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
    scene.hits[id.x * 2] = hit ? 1 : 0;
    scene.hits[id.x * 2 + 1] = hit ? query.CommittedInstanceID() : 0;
}
