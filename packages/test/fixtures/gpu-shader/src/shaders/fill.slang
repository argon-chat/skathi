import sk.gpu;
import cells;

struct Fill
{
    [SkDynamic] uint base;
    [SkDynamic] uint width;
    RWStructuredBuffer<uint> values;
    [SkFormat("rgba8unorm")] WTexture2D<float4> image;
};

ParameterBlock<Fill> fill;

[SkShader("compute")]
[SkWorkgroup(4, 2)]
void fillCells(uint3 id : SV_DispatchThreadID)
{
    fill.values[id.y * fill.width + id.x] = cellValue(id.xy, fill.base);
    fill.image.Store(id.xy, float4(id.x / 255.0, id.y / 255.0, 1, 1));
}
