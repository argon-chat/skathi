// sk.gpu.sample — filter kernels over a plain texture and sampler: blur pyramids, edges and the
// Kuwahara filter, and with them the kernels of `sk.sample` (blurs, chromatic aberration,
// displacement, bicubic and sharpening) from `sk.filter`, each with a tap count fixed at compile time.
//
//     import sk.gpu;
//     import sk.gpu.sample;
//
//     struct Soften : IFullscreenPass {
//         Texture2D<float4> source;
//         SamplerState linear;
//         float4 shade(PassInput input) {
//             return gaussian<Gaussian9>(TextureSource(source, linear), input.px);   // 25 taps
//         }
//     }
//
// Every kernel takes a source (`TextureSource`, or your own `ISampler`) and a point in that
// source's pixels: `input.px` of a pass whose target is the size of the source, `input.uv * src.size`
// of one that is not. Kernels only take weighted sums, so what the texture holds, premultiplied or
// not, linear or not, comes out the same way. Each kernel states how far from `px` it reads: its
// reach. What a read past the edge returns is the sampler's address mode.
//
// A blur wider than a few pixels runs over a pyramid: `downsample13` (`downsample13Karis` for the
// first level of a bloom) halves the source level by level, `upsampleTent` or `upsampleSmooth`
// brings each level back up onto the one above, added or blended there. `dualDown` and `dualUp`
// are the cheaper pair of the same scheme.

module "sk.gpu.sample";

import sk.tone;
__exported import sk.filter;

// ===========================================================================
//  Sources
// ===========================================================================

/// A texture through a sampler, in the texture's pixels: (0, 0) at its top-left corner, texel
/// centres at k + 0.5. Reads level 0 with `SampleLevel`, so any stage can use it; bilinear
/// filtering needs a sampler with `magFilter` and `minFilter` set to `"linear"`.
public struct TextureSource : ISampler
{
    Texture2D<float4> texture;
    SamplerState sampler;
    /// The texture's size in pixels.
    public float2 size;

    public __init(Texture2D<float4> texture, SamplerState sampler)
    {
        this.texture = texture;
        this.sampler = sampler;
        uint width;
        uint height;
        texture.GetDimensions(width, height);
        this.size = float2(float(width), float(height));
    }

    public float4 at(float2 px)
    {
        return this.texture.SampleLevel(this.sampler, px / this.size, 0.0);
    }

    public float2 texelOffset()
    {
        return float2(0.5, 0.5);
    }
};

// ===========================================================================
//  Pyramids
// ===========================================================================

/// One level down a blur pyramid: the 13-read filter (a centre box and four overlapping corner
/// boxes, weighted 1/2 and 1/8 each) that halves a source without the flicker of a plain 2x2
/// average. `px` is the centre of a target pixel in source pixels, a texel corner: `input.px * 2`
/// in a pass whose target is half the source. Reach 3 px.
public float4 downsample13<S : ISampler>(S src, float2 px)
{
    float4 a = src.at(px + float2(-2.0, -2.0));
    float4 b = src.at(px + float2(0.0, -2.0));
    float4 c = src.at(px + float2(2.0, -2.0));
    float4 d = src.at(px + float2(-1.0, -1.0));
    float4 e = src.at(px + float2(1.0, -1.0));
    float4 f = src.at(px + float2(-2.0, 0.0));
    float4 g = src.at(px);
    float4 h = src.at(px + float2(2.0, 0.0));
    float4 i = src.at(px + float2(-1.0, 1.0));
    float4 j = src.at(px + float2(1.0, 1.0));
    float4 k = src.at(px + float2(-2.0, 2.0));
    float4 l = src.at(px + float2(0.0, 2.0));
    float4 m = src.at(px + float2(2.0, 2.0));
    return (a + c + k + m) * 0.03125 + (b + f + h + l) * 0.0625 + (d + e + i + j + g) * 0.125;
}

/// The weight of a box in `downsample13Karis`: 1 / (1 + luma).
float sk_karis(float4 box)
{
    return 1.0 / (1.0 + luminance709(box.rgb));
}

/// `downsample13` with each of its five boxes weighted by 1 / (1 + luma) (Karis averaging), so a
/// lone very bright pixel cannot flare into a blob: the first level of a bloom pyramid, over HDR
/// input. 13 reads, reach 3 px.
public float4 downsample13Karis<S : ISampler>(S src, float2 px)
{
    float4 a = src.at(px + float2(-2.0, -2.0));
    float4 b = src.at(px + float2(0.0, -2.0));
    float4 c = src.at(px + float2(2.0, -2.0));
    float4 d = src.at(px + float2(-1.0, -1.0));
    float4 e = src.at(px + float2(1.0, -1.0));
    float4 f = src.at(px + float2(-2.0, 0.0));
    float4 g = src.at(px);
    float4 h = src.at(px + float2(2.0, 0.0));
    float4 i = src.at(px + float2(-1.0, 1.0));
    float4 j = src.at(px + float2(1.0, 1.0));
    float4 k = src.at(px + float2(-2.0, 2.0));
    float4 l = src.at(px + float2(0.0, 2.0));
    float4 m = src.at(px + float2(2.0, 2.0));
    float4 inner = (d + e + i + j) * 0.25;
    float4 boxes[4] = { (a + b + f + g) * 0.25, (b + c + g + h) * 0.25, (f + g + k + l) * 0.25,
        (g + h + l + m) * 0.25 };
    float w = sk_karis(inner) * 0.5;
    float4 sum = inner * w;
    float total = w;
    [ForceUnroll]
    for (int n = 0; n < 4; n++)
    {
        float wn = sk_karis(boxes[n]) * 0.125;
        sum += boxes[n] * wn;
        total += wn;
    }
    return sum / total;
}

/// One level up a blur pyramid: a 3x3 tent (1 2 1, 2 4 2, 1 2 1) over a smaller source, its reads
/// `radius` source pixels apart. `px` is in source pixels: `input.uv * src.size`. At radius 1 over
/// a same-size source it is also the 9-read 3x3 blur. 9 reads, reach `radius` + 1 px.
public float4 upsampleTent<S : ISampler>(S src, float2 px, float radius = 1.0)
{
    float2 d = float2(radius, radius);
    float4 corners = src.at(px - d) + src.at(px + float2(d.x, -d.y)) + src.at(px + float2(-d.x, d.y)) + src.at(px + d);
    float4 edges = src.at(px + float2(-d.x, 0.0)) + src.at(px + float2(d.x, 0.0)) + src.at(px + float2(0.0, -d.y))
        + src.at(px + float2(0.0, d.y));
    return (corners + edges * 2.0 + src.at(px) * 4.0) * (1.0 / 16.0);
}

/// A softer, rounder `upsampleTent`: a 4x4 grid of reads `radius` source pixels apart, weighted by a
/// Gaussian of their distance from `px`. 16 reads, reach 1.5 `radius` + 1 px.
public float4 upsampleSmooth<S : ISampler>(S src, float2 px, float radius = 1.0)
{
    float4 sum = float4(0.0, 0.0, 0.0, 0.0);
    float total = 0.0;
    [ForceUnroll]
    for (int y = 0; y < 4; y++)
    {
        [ForceUnroll]
        for (int x = 0; x < 4; x++)
        {
            float2 o = float2(float(x), float(y)) - 1.5;
            float r = length(o) / 2.12;
            float w = exp(-2.0 * r * r);
            sum += src.at(px + o * radius) * w;
            total += w;
        }
    }
    return sum / total;
}

/// One level down the dual-filter blur: the centre and four diagonal reads one source pixel out,
/// `spread` times as far. `px` as for `downsample13`. 5 reads, reach `spread` + 1 px.
public float4 dualDown<S : ISampler>(S src, float2 px, float spread = 1.0)
{
    float2 d = float2(spread, spread);
    return (src.at(px) * 4.0 + src.at(px - d) + src.at(px + d) + src.at(px + float2(d.x, -d.y))
        + src.at(px + float2(-d.x, d.y))) * 0.125;
}

/// One level up the dual-filter blur: four reads one source pixel out along the axes and four
/// half-way along the diagonals, weighted 1 and 2, `spread` times as far. `px` as for
/// `upsampleTent`. 8 reads, reach `spread` + 1 px.
public float4 dualUp<S : ISampler>(S src, float2 px, float spread = 1.0)
{
    float2 t = float2(spread, spread) * 0.5;
    float4 axes = src.at(px + float2(-2.0 * t.x, 0.0)) + src.at(px + float2(2.0 * t.x, 0.0))
        + src.at(px + float2(0.0, -2.0 * t.y)) + src.at(px + float2(0.0, 2.0 * t.y));
    float4 diagonals = src.at(px + float2(-t.x, t.y)) + src.at(px + float2(t.x, t.y)) + src.at(px + float2(t.x, -t.y))
        + src.at(px + float2(-t.x, -t.y));
    return (axes + diagonals * 2.0) / 12.0;
}

// ===========================================================================
//  Edges and regions
// ===========================================================================

/// The Sobel gradient of the source's Rec. 709 luminance at `px`, its reads `spread` pixels apart:
/// x grows rightwards, y downwards. `length` of it is the edge strength. 8 reads, reach `spread` + 1 px.
public float2 sobel<S : ISampler>(S src, float2 px, float spread = 1.0)
{
    float s = spread;
    float tl = luminance709(src.at(px + float2(-s, -s)).rgb);
    float tc = luminance709(src.at(px + float2(0.0, -s)).rgb);
    float tr = luminance709(src.at(px + float2(s, -s)).rgb);
    float ml = luminance709(src.at(px + float2(-s, 0.0)).rgb);
    float mr = luminance709(src.at(px + float2(s, 0.0)).rgb);
    float bl = luminance709(src.at(px + float2(-s, s)).rgb);
    float bc = luminance709(src.at(px + float2(0.0, s)).rgb);
    float br = luminance709(src.at(px + float2(s, s)).rgb);
    return float2((tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl), (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr));
}

/// The generalized Kuwahara filter: the mean of the four (radius + 1)-pixel square windows that meet
/// at `px`, each weighted by how much flatter the flattest window is, `((least variance + ε) / (its
/// variance + ε))^sharpness` on luminance, so edges stay sharp while flat regions turn to paint. Like
/// every kernel here it averages all four channels alike, alpha too. `radius` is 1 to 8;
/// (radius + 1)² x 4 reads, reach `radius` + 1 px.
public float4 kuwahara<S : ISampler>(S src, float2 px, int radius, float sharpness)
{
    int r = clamp(radius, 1, 8);
    float4 means[4];
    float vars[4];
    float least = 3.402823466e38;
    [ForceUnroll]
    for (int q = 0; q < 4; q++)
    {
        float2 dir = float2((q & 1) == 0 ? 1.0 : -1.0, (q & 2) == 0 ? 1.0 : -1.0);
        float4 sum = float4(0.0, 0.0, 0.0, 0.0);
        float luma = 0.0;
        float luma2 = 0.0;
        for (int y = 0; y <= 8; y++)
        {
            if (y > r)
                break;
            for (int x = 0; x <= 8; x++)
            {
                if (x > r)
                    break;
                float4 c = src.at(px + float2(float(x), float(y)) * dir);
                float l = luminance709(c.rgb);
                sum += c;
                luma += l;
                luma2 += l * l;
            }
        }
        float n = float((r + 1) * (r + 1));
        float mean = luma / n;
        means[q] = sum / n;
        vars[q] = max(luma2 / n - mean * mean, 0.0);
        least = min(least, vars[q]);
    }
    float4 painted = float4(0.0, 0.0, 0.0, 0.0);
    float total = 0.0;
    [ForceUnroll]
    for (int q = 0; q < 4; q++)
    {
        float w = pow((least + 0.0001) / (vars[q] + 0.0001), max(sharpness, 0.0));
        painted += means[q] * w;
        total += w;
    }
    return painted / total;
}
