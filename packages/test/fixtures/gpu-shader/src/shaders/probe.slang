import sk.color;
import sk.gpu;
import sk.gpu.grid;
import sk.gpu.pack;
import sk.gpu.sample;
import sk.light;
import sk.tone;

// One invocation per cell of a grid that is no multiple of the workgroup, so the last workgroups reach past it.
// Each cell writes where it is, and how far the library's conversions and kernels miss.
[SkWorkgroup(4, 2)]
struct Probe : IComputeKernel
{
    RWStructuredBuffer<uint> cells;
    RWStructuredBuffer<float4> misses;
    RWStructuredBuffer<float> filtered;
    RWStructuredBuffer<float> curves;
    RWStructuredBuffer<float> impulses;
    // 16x16 texels holding (x, y, 0.25, 1) at texel (x, y): every symmetric kernel gives back the ramp at its centre.
    Texture2D<float4> ramp;
    // 16x16 texels, all 0 but red 8 at texel (8, 8).
    Texture2D<float4> impulse;
    // 4x4 opaque white texels around a transparent black one at (1, 1).
    Texture2D<float4> hole;
    SamplerState linear;
    uint2 size;
    [SkDefault("0.1")] float near;
    [SkDefault("100")] float far;

    void run(uint3 id)
    {
        if (!inGrid(id.xy, size))
            return;
        uint index = gridIndex(id.xy, size);
        cells[index] = id.x + 100 * id.y + 1;

        // In depth space: far distances are ill-conditioned in it, so the distance's own error is not compared.
        float z = 1.0 + 5.0 * float(index);
        float d = far * (z - near) / (z * (far - near));
        float r = near * (far - z) / (z * (far - near));
        float di = near / z;
        float zd = linearDepth(d, near, far);
        float zr = linearDepthReversed(r, near, far);
        float depth = max(abs(far * (zd - near) / (zd * (far - near)) - d), abs(near * (far - zr) / (zr * (far - near)) - r));
        depth = max(depth, abs(near / linearDepthInfinite(di, near) - di));

        float2 uv = cellUv(id.xy, size) * 2.0 - 1.0;
        float3 n = normalize(float3(uv, (id.x % 2u) == 0u ? 0.5 : -0.5));
        float normal = length(decodeOctahedral(encodeOctahedral(n)) - n);

        float v = -123.456 * float(index + 1u);
        float4 c = float4(cellUv(id.xy, size), 0.25, 1.0);
        float3 hdr = float3(1.5 * float(index) + 0.125, 3.0, 1000.0 / float(index + 1u));
        bool packed = asuint(rgba8ToFloat(floatToRgba8(v))) == asuint(v)
            && all(unpackRgba8(packRgba8(c)) == floor(c * 255.0 + 0.5) / 255.0)
            && packRgb9e5(float3(1.0, 0.5, 0.25)) == (256u | (128u << 9u) | (64u << 18u) | (16u << 27u))
            && all(abs(unpackRgb9e5(packRgb9e5(hdr)) - hdr) <= max(hdr.x, max(hdr.y, hdr.z)) / 512.0)
            && packRgb9e5(float3(-1.0, 0.0, 0.0)) == 0u;

        uint3 grid = uint3(3, 2, 3);
        bool cell = gridIndex(gridCell(index, grid), grid) == index && gridIndex(gridCell(index, size), size) == index
            && all(wrapCell(int2(id.xy) - int2(size), size) == id.xy)
            && all(clampCell(int2(-1, 99), size) == uint2(0, size.y - 1u))
            && wrapCell(int(id.x) - int(size.x), size.x) == id.x
            && clampCell(-3, size.x) == 0u && clampCell(99, size.x) == size.x - 1u;

        misses[index] = float4(depth, normal, packed ? 0.0 : 1.0, cell ? 0.0 : 1.0);

        TextureSource src = TextureSource(ramp, linear);
        float2 corner = float2(id.xy) + 5.0;
        float2 centre = corner + 0.5;
        float miss = 0.0;
        miss = max(miss, off(downsample13(src, corner), corner));
        miss = max(miss, off(upsampleSmooth(src, corner), corner));
        miss = max(miss, off(dualDown(src, corner), corner));
        miss = max(miss, off(dualUp(src, corner), corner));
        miss = max(miss, off(upsampleTent(src, centre), centre));
        miss = max(miss, off(upsampleTent(src, centre, 2.0), centre));
        miss = max(miss, off(kuwahara(src, centre, 2, 1.0), centre));
        float4 karis = downsample13Karis(src, corner);
        miss = max(miss, max(abs(karis.b - 0.25), abs(karis.a - 1.0)));
        float2 edge = sobel(src, centre) - 8.0 * float2(0.2126, 0.7152);
        miss = max(miss, max(abs(edge.x), abs(edge.y)));
        // Each window holds the hole and three whites: premultiplied, alpha filtered with the colour.
        float4 painted = kuwahara(TextureSource(hole, linear), float2(1.5, 1.5), 1, 1.0);
        miss = max(miss, gap(painted.rgb, float3(0.75, 0.75, 0.75)) + abs(painted.a - 0.75));
        filtered[index] = miss;
        curves[index] = curveMiss(1.0 + 0.001 * float(index));

        // Over a lone texel, each cell a different texel corner (and centre) around it, so every weight shows.
        TextureSource lone = TextureSource(impulse, linear);
        float2 at = float2(6.0 + float(id.x), 7.0 + float(id.y));
        float2 mid = at + 0.5;
        uint o = index * 8u;
        impulses[o] = downsample13(lone, at).r;
        impulses[o + 1u] = downsample13Karis(lone, at).r;
        impulses[o + 2u] = upsampleTent(lone, mid).r;
        impulses[o + 3u] = upsampleTent(lone, mid, 1.5).r;
        impulses[o + 4u] = upsampleSmooth(lone, at).r;
        impulses[o + 5u] = dualDown(lone, at).r;
        impulses[o + 6u] = dualUp(lone, mid).r;
        impulses[o + 7u] = kuwahara(lone, float2(2.5, 2.5), 2, 10.0).r;
    }

    static float off(float4 got, float2 px)
    {
        float4 d = abs(got - float4(px - 0.5, 0.25, 1.0));
        return max(max(d.x, d.y), max(d.z, d.w));
    }

    // 1 for an infinite or NaN result, which max() could otherwise drop.
    static float relative(float got, float want)
    {
        float r = abs(got / want - 1.0);
        return r <= 1.0 ? r : 1.0;
    }

    static float gap(float3 got, float3 want)
    {
        float3 d = abs(got - want);
        return max(d.x, max(d.y, d.z));
    }

    // Tone curves, colours and the phase function against float64 values at known points; `one` is
    // 1 known only at run time, so nothing folds. The phase integral is in thousandths, the rest absolute.
    static float curveMiss(float scale)
    {
        float one = round(scale);
        float m = 0.0;
        m = max(m, gap(acesRrtOdt(float3(0.18, 0.18, 0.18) * one), float3(0.105591247, 0.105591247, 0.105590191)));
        m = max(m, gap(acesRrtOdt(float3(2.0, 0.5, 0.1) * one), float3(0.901499261, 0.418689446, 0.105000791)));
        m = max(m, gap(agx(float3(0.18, 0.18, 0.18) * one), float3(0.214467431, 0.214532669, 0.214536728)));
        m = max(m, gap(agx(float3(2.0, 0.5, 0.1) * one), float3(0.807289343, 0.449624118, 0.210690485)));
        m = max(m, gap(pbrNeutral(float3(0.5, 0.5, 0.5) * one), float3(0.46, 0.46, 0.46)));
        m = max(m, gap(pbrNeutral(float3(10.0, 10.0, 10.0) * one), float3(0.993898305, 0.993898305, 0.993898305)));
        m = max(m, gap(pbrNeutral(float3(2.0, 0.5, 0.1) * one), float3(0.96, 0.321135759, 0.150771961)));
        m = max(m, gap(softThreshold(float3(1.2, 0.6, 0.3) * one, 1.0, 0.5), float3(0.0360346876, 0.0180173438, 0.00900867191)));
        m = max(m, gap(compressLuminance(float3(4.0, 2.0, 1.0) * one, 1.0), float3(2.67703588, 1.33851794, 0.669258969)));
        m = max(m, gap(wavelengthToSrgb(400.0 * one), float3(0.512221352, 0.0, 0.708485042)));
        m = max(m, gap(wavelengthToSrgb(440.0 * one), float3(0.0, 0.0, 1.0)));
        m = max(m, gap(wavelengthToSrgb(510.0 * one), float3(0.0, 1.0, 0.0)));
        m = max(m, gap(wavelengthToSrgb(580.0 * one), float3(1.0, 1.0, 0.0)));
        m = max(m, gap(wavelengthToSrgb(645.0 * one), float3(1.0, 0.0, 0.0)));
        m = max(m, gap(wavelengthToSrgb(760.0 * one), float3(0.551257978, 0.0, 0.0)));
        m = max(m, gap(spectrum(0.125 * one), float3(0.25, 0.0, 1.0)));
        m = max(m, gap(spectrum(0.625 * one), float3(0.5, 1.0, 0.0)));
        m = max(m, gap(kelvinToSrgb(1000.0 * one), float3(1.0, 0.266354585, 0.0)));
        m = max(m, gap(kelvinToSrgb(10000.0 * one), float3(0.790997435, 0.855179294, 1.0)));
        m = max(m, gap(whiteBalance(float3(0.5, 0.5, 0.5) * one, 0.5, 0.2), float3(0.5445, 0.51, 0.4455)));
        m = max(m, gap(whiteBalance(float3(0.0, 0.0, 0.0) * one, 0.5, 1.0), float3(0.0, 0.0, 0.0)));
        m = max(m, gap(pbrNeutral(float3(-1.0, 0.5, 0.5) * one), float3(0.0, 0.5, 0.5)));
        m = max(m, max(agx(float3(16.0, 0.0, 0.0) * one).r - 1.0, 0.0));
        m = max(m, gap(heatRamp(-1.0 * one), float3(0.15, 0.35, 1.0)));
        m = max(m, gap(scaleSaturation(float3(1.0, 0.0, 0.0) * one, 2.0), float3(1.7874, -0.2126, -0.2126)));
        m = max(m, gap(heatRamp(0.5 * one), float3(0.563636364, 0.874242424, 0.221212121)));
        m = max(m, abs(henyeyGreenstein(one, 0.5) - 0.477464829));
        // g within 2^-13 of ±1, along and against it, where 1 + g² - 2gc cancels.
        const float g = 0.9998779296875;
        m = max(m, relative(henyeyGreenstein(one, g * one), 10680055.53));
        m = max(m, relative(henyeyGreenstein(-one, -g * one), 10680055.53));
        m = max(m, relative(henyeyGreenstein(-one, g * one), 0.000002428808181));
        m = max(m, relative(henyeyGreenstein(one, -g * one), 0.000002428808181));
        float2 total = float2(0.0, 0.0);
        for (int i = 0; i < 1024; i++)
        {
            float mu = -1.0 + (float(i) + 0.5) / 512.0 * one;
            total += float2(henyeyGreenstein(mu, 0.6), henyeyGreenstein(mu, -0.3)) * (6.283185307179586 / 512.0);
        }
        m = max(m, max(abs(total.x - 1.0), abs(total.y - 1.0)) * 0.1);
        return m;
    }
};
