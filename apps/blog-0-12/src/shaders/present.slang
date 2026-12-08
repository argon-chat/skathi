// Shows the averaged frames: the plain image left of the split, the traced one right of it, tone mapped
// for an sRGB canvas.

import sk.gpu;

float aces(float x)
{
    return saturate((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14));
}

/// ACES's curve on luminance alone, so coloured lights keep their hue; what still exceeds 1 fades to white.
float3 toneMap(float3 c)
{
    float l = dot(c, float3(0.2126, 0.7152, 0.0722));
    float3 m = c * (aces(l) / max(l, 1e-5));
    float peak = max(max(m.r, m.g), m.b);
    if (peak <= 1.0)
        return m;
    return lerp(m / peak, float3(1.0), saturate((peak - 1.0) / (peak + 3.0)));
}

float3 encodeSrgb(float3 c)
{
    return select(c <= 0.0031308, c * 12.92, 1.055 * pow(c, 1.0 / 2.4) - 0.055);
}

struct Present : IFullscreenPass
{
    StructuredBuffer<float4> traced;
    StructuredBuffer<float4> plain;
    /// x, y: image size, z: the split in pixels (plain to its left), w: exposure.
    float4 view;

    float4 shade(PassInput input)
    {
        uint2 px = uint2(input.px);
        uint index = px.y * uint(view.x) + px.x;
        float3 c = input.px.x < view.z ? plain[index].rgb : traced[index].rgb;
        float3 mapped = encodeSrgb(toneMap(c * view.w));
        float noise = frac(sin(dot(input.px, float2(12.9898, 78.233))) * 43758.5453) - 0.5;
        return float4(mapped + noise / 255.0, 1.0);
    }
};
