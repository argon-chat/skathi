// sk.sample — filter kernels over the engine's samplers: blurs, chromatic aberration,
// displacement, bicubic and sharpening, each with a tap count fixed at compile time.
//
//     import sk;
//     import sk.sample;
//
//     float4 soft = gaussian<Gaussian9>(Backdrop(input), input.px);          // 25 taps, sigma 1.41 px
//     float4 bokeh = disc<24>(RawBackdrop(input), input.px, 6.0);              // 24 taps
//     float4 fringe = dispersion(RawBackdrop(input), input.px, offset, 0.15);  // 3 taps
//
// Every kernel takes a source (`Backdrop`, `RawBackdrop`, `Content`, `History`, `Image`, or your own
// `ISampler`) and a point in that source's pixels: `input.px` for the first four. Sources are
// premultiplied and kernels only take weighted sums, so premultiplied in is premultiplied out and
// a transparent source gives exact zeros. Each kernel states how far from `px` it reads: its reach.
// Size an `[SkBackdropReach]` from it; a read beyond the declared reach returns the edge of what
// the engine copied, so a kernel there smears that edge instead of failing.

module "sk.sample";

import sk;
__exported import sk.filter;

// ===========================================================================
//  Sources
// ===========================================================================

/// Where window texel centres fall in an element's pixel space.
float2 sk_window_offset(EffectInput input)
{
    float2 origin = input.uv * sk_viewport_size - input.px;
    return frac(0.5 - origin);
}

/// The backdrop, blurred to `[SkBackdropRadius]` (`input.backdropAtPx`): a lower-resolution
/// pyramid level when blurred, so bicubic kernels are pointless on it.
public struct Backdrop : ISampler
{
    EffectInput input;

    public __init(EffectInput input)
    {
        this.input = input;
    }

    public float4 at(float2 px)
    {
        return this.input.backdropAtPx(px);
    }

    public float2 texelOffset()
    {
        return sk_window_offset(this.input);
    }
};

/// The untouched backdrop, one texel per device pixel (`input.rawBackdropAtPx`).
public struct RawBackdrop : ISampler
{
    EffectInput input;

    public __init(EffectInput input)
    {
        this.input = input;
    }

    public float4 at(float2 px)
    {
        return this.input.rawBackdropAtPx(px);
    }

    public float2 texelOffset()
    {
        return sk_window_offset(this.input);
    }
};

/// The page alone, without native layers under it (`input.pageBackdropAtPx`), one texel per pixel.
public struct PageBackdrop : ISampler
{
    EffectInput input;

    public __init(EffectInput input)
    {
        this.input = input;
    }

    public float4 at(float2 px)
    {
        return this.input.pageBackdropAtPx(px);
    }

    public float2 texelOffset()
    {
        return sk_window_offset(this.input);
    }
};

/// The element's own painting (`[SkContent]`, `input.contentAtPx`).
public struct Content : ISampler
{
    EffectInput input;

    public __init(EffectInput input)
    {
        this.input = input;
    }

    public float4 at(float2 px)
    {
        return this.input.contentAtPx(px);
    }

    public float2 texelOffset()
    {
        return sk_window_offset(this.input);
    }
};

/// The effect's state as the last step stored it (`[SkHistory]`, `input.historyAtPx`): raw values,
/// not premultiplied, which the kernels filter the same way.
public struct History : ISampler
{
    EffectInput input;

    public __init(EffectInput input)
    {
        this.input = input;
    }

    public float4 at(float2 px)
    {
        return this.input.historyAtPx(px);
    }

    public float2 texelOffset()
    {
        return frac(0.5 - this.input.bleed);
    }
};

/// An `SkTexture` in its own texels: `px` 0..size across the image, clamped to its edge, or
/// repeating with `repeat`. Its `[SkDefault]` colour while it is missing.
public struct Image : ISampler
{
    SkTexture texture;
    bool repeat;

    public __init(SkTexture texture, bool repeat = false)
    {
        this.texture = texture;
        this.repeat = repeat;
    }

    public float4 at(float2 px)
    {
        float2 uv = px / max(this.texture.size, float2(1.0, 1.0));
        return this.repeat ? this.texture.sampleRepeat(uv) : this.texture.sample(uv);
    }

    public float2 texelOffset()
    {
        return float2(0.5, 0.5);
    }
};

/// A window UV (`input.uv` space) as a point in the element's pixels, the space kernels take.
public float2 uvToPx(EffectInput input, float2 uv)
{
    return input.px + (uv - input.uv) * sk_viewport_size;
}
