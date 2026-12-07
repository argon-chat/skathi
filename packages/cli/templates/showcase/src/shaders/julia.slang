import sk.gpu;

struct Julia
{
    uint width;
    uint height;
    uint limit;
    float seedX;
    float seedY;
    RWStructuredBuffer<uint> pixels;
};

ParameterBlock<Julia> julia;

uint pack(float3 c)
{
    uint3 b = uint3(saturate(c) * 255.0);
    return b.x | (b.y << 8) | (b.z << 16) | 0xff000000u;
}

[SkShader("compute")]
[SkWorkgroup(8, 8)]
void render(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= julia.width || id.y >= julia.height)
        return;
    float2 size = float2(julia.width, julia.height);
    float2 z = (float2(id.xy) - size * 0.5) / size.y * 2.6;
    float2 seed = float2(julia.seedX, julia.seedY);
    uint steps = 0;
    while (steps < julia.limit && dot(z, z) < 16.0)
    {
        z = float2(z.x * z.x - z.y * z.y, 2.0 * z.x * z.y) + seed;
        steps++;
    }
    float3 color = float3(0.03, 0.03, 0.06);
    if (steps < julia.limit)
    {
        float smooth = float(steps) + 1.0 - log2(max(log2(dot(z, z)) * 0.5, 0.0001));
        float t = smooth / float(julia.limit);
        color = 0.5 + 0.5 * cos(6.2831853 * (float3(0.62, 0.72, 0.9) + t * 3.0));
    }
    julia.pixels[id.y * julia.width + id.x] = pack(color);
}
