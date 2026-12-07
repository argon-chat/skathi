import sk.gpu;

struct Job
{
    RWStructuredBuffer<uint> values;
};

ParameterBlock<Job> job;

[SkShader("compute")]
[SkWorkgroup(4)]
void triple(uint3 id : SV_DispatchThreadID)
{
    job.values[id.x] = id.x * 3 + 1;
}
