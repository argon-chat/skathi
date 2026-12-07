import sk.gpu;

struct Series
{
    uint stride;
    uint first;
    RWStructuredBuffer<uint> values;
};

ParameterBlock<Series> series;

[SkShader("compute")]
[SkWorkgroup(4)]
void fillSeries(uint3 id : SV_DispatchThreadID)
{
    series.values[id.x] = id.x * series.stride + series.first;
}
