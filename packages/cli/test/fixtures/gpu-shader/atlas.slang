import sk.gpu;

struct Atlas
{
    Texture2D<float4> pages[3];
    SamplerState samplers[2];
    RWStructuredBuffer<float> red;
};

ParameterBlock<Atlas> atlas;

[SkShader("compute")]
[SkWorkgroup(3)]
void gather(uint3 id : SV_DispatchThreadID)
{
    atlas.red[id.x] = atlas.pages[2 - id.x].SampleLevel(atlas.samplers[id.x % 2], float2(0.5, 0.5), 0.0).r;
}
