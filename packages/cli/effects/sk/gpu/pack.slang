// sk.gpu.pack — values in fewer bits: unit normals on the octahedron, depth back to distance,
// floats in RGBA8 and HDR colour in 32 bits.
//
//     import sk.gpu.pack;
//
//     float2 n = encodeOctahedral(normal);            // into an rg16snorm target
//     float z = linearDepth(depth, 0.1, 100.0);       // view distance of a depth texel
//     float4 bits = floatToRgba8(value);              // into an rgba8unorm target, bits kept
//     uint hdr = packRgb9e5(radiance);                // into a storage buffer of rgb9e5ufloat texels

module "sk.gpu.pack";

/// A unit normal as two numbers in [-1, 1]: the octahedron it lies on, unfolded onto a square.
public float2 encodeOctahedral(float3 n)
{
    float3 p = n / (abs(n.x) + abs(n.y) + abs(n.z));
    if (p.z < 0.0)
    {
        float2 s = float2(p.x >= 0.0 ? 1.0 : -1.0, p.y >= 0.0 ? 1.0 : -1.0);
        p.xy = (1.0 - abs(p.yx)) * s;
    }
    return p.xy;
}

/// The unit normal `encodeOctahedral` gave `e`.
public float3 decodeOctahedral(float2 e)
{
    float3 n = float3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = max(-n.z, 0.0);
    n.x += n.x >= 0.0 ? -t : t;
    n.y += n.y >= 0.0 ? -t : t;
    return normalize(n);
}

/// The view distance of depth `d` from a perspective projection that puts `near` at depth 0 and
/// `far` at 1.
public float linearDepth(float d, float near, float far)
{
    return near * far / (far - d * (far - near));
}

/// The view distance of depth `d` from a reversed perspective projection: `near` at depth 1, `far`
/// at 0.
public float linearDepthReversed(float d, float near, float far)
{
    return near * far / (near + d * (far - near));
}

/// The view distance of depth `d` from a reversed projection with no far plane: `near` at depth 1,
/// infinitely far at 0.
public float linearDepthInfinite(float d, float near)
{
    return near / d;
}

/// The 32 bits of `v` as the four channels of an `rgba8unorm` texel, its low byte in red. Written
/// to the texel unblended and read back unfiltered, `rgba8ToFloat` gives the same bits for 0, ±∞
/// and normal `v`; GPUs may flush a subnormal to 0 and turn a NaN into another NaN.
public float4 floatToRgba8(float v)
{
    uint u = asuint(v);
    return float4(uint4(u, u >> 8u, u >> 16u, u >> 24u) & 0xffu) / 255.0;
}

/// The float `floatToRgba8` stored in an `rgba8unorm` texel.
public float rgba8ToFloat(float4 rgba)
{
    uint4 b = uint4(floor(saturate(rgba) * 255.0 + 0.5));
    return asfloat(b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u));
}

/// RGBA in 0..1 as one `uint`, 8 bits a channel rounded to the nearest step, red in the low byte:
/// the layout of WGSL's `pack4x8unorm`, for a colour in a storage buffer.
public uint packRgba8(float4 c)
{
    uint4 b = uint4(floor(saturate(c) * 255.0 + 0.5));
    return b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u);
}

/// The colour `packRgba8` packed.
public float4 unpackRgba8(uint p)
{
    return float4(uint4(p, p >> 8u, p >> 16u, p >> 24u) & 0xffu) / 255.0;
}

/// Non-negative HDR RGB as one `uint` in the layout of an `rgb9e5ufloat` texel: three 9-bit
/// mantissas, red lowest, over a shared 5-bit exponent. Negative values become 0; values past
/// 65408, the largest the format holds, become 65408.
public uint packRgb9e5(float3 c)
{
    float3 v = clamp(c, float3(0.0, 0.0, 0.0), float3(65408.0, 65408.0, 65408.0));
    float top = max(v.r, max(v.g, v.b));
    if (top <= 0.0)
        return 0u;
    int e = clamp(int(floor(log2(top))) + 16, 0, 31);
    float scale = exp2(float(e - 24));
    if (floor(top / scale + 0.5) >= 512.0 && e < 31)
    {
        e += 1;
        scale *= 2.0;
    }
    uint3 m = uint3(min(floor(v / scale + 0.5), float3(511.0, 511.0, 511.0)));
    return m.r | (m.g << 9u) | (m.b << 18u) | (uint(e) << 27u);
}

/// The colour `packRgb9e5` packed, as the GPU reads an `rgb9e5ufloat` texel.
public float3 unpackRgb9e5(uint p)
{
    float scale = exp2(float(int(p >> 27u) - 24));
    return float3(uint3(p, p >> 9u, p >> 18u) & 511u) * scale;
}
