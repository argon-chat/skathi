#if defined(SK_D3D12)
#include "common.slang"
#elif defined(SK_METAL)
#include "hdr_output.slang"
#endif
#include "backdrop.slang"

struct BlurPassVarying {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

BlurPassVarying blur_vertex(uint vertex_id) {
    float2 unit = float2(float(vertex_id & 1u), 0.5 * float(vertex_id & 2u));
    BlurPassVarying output;
    output.position = float4(unit * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    output.uv = unit;
    return output;
}

#if defined(SK_D3D12)
[shader("vertex")]
BlurPassVarying blur_downsample_vertex(uint id : SV_VertexID) { return blur_vertex(id); }
[shader("vertex")]
BlurPassVarying blur_upsample_vertex(uint id : SV_VertexID) { return blur_vertex(id); }
[shader("vertex")]
BlurPassVarying backdrop_linear_vertex(uint id : SV_VertexID) { return blur_vertex(id); }
#else
[shader("vertex")]
BlurPassVarying backdrop_pass_vertex(uint id : SV_VertexID) { return blur_vertex(id); }
#endif

float4 blur(float2 uv, bool upsample, bool extended) {
    uint width, height;
    processed.GetDimensions(width, height);
    float2 texel = 1.0 / float2(width, height);
    float4 color;
    if (upsample) {
        color  = sample_backdrop(processed, uv - float2(texel.x, 0.0)) * 0.125;
        color += sample_backdrop(processed, uv + float2(texel.x, 0.0)) * 0.125;
        color += sample_backdrop(processed, uv - float2(0.0, texel.y)) * 0.125;
        color += sample_backdrop(processed, uv + float2(0.0, texel.y)) * 0.125;
    } else {
        color = sample_backdrop(processed, uv) * 0.5;
    }
    color += sample_backdrop(processed, uv - texel) * 0.125;
    color += sample_backdrop(processed, uv + float2(texel.x, -texel.y)) * 0.125;
    color += sample_backdrop(processed, uv + float2(-texel.x, texel.y)) * 0.125;
    color += sample_backdrop(processed, uv + texel) * 0.125;
    return clamp_premultiplied(color, extended);
}

[shader("fragment")]
float4 blur_downsample_fragment(BlurPassVarying input) : SV_Target {
    return blur(input.uv, false, extended_backdrop());
}

[shader("fragment")]
float4 blur_upsample_fragment(BlurPassVarying input) : SV_Target {
    return blur(input.uv, true, extended_backdrop());
}

#if !defined(SK_D3D12)
[shader("fragment")]
float4 blur_downsample_extended_fragment(BlurPassVarying input) : SV_Target {
    return blur(input.uv, false, true);
}

[shader("fragment")]
float4 blur_upsample_extended_fragment(BlurPassVarying input) : SV_Target {
    return blur(input.uv, true, true);
}

[shader("fragment")]
float4 frame_copy_fragment(BlurPassVarying input) : SV_Target {
    return processed.Load(int3(int2(input.position.xy), 0));
}
#endif

float3 srgb_decode_signed(float3 encoded) {
    float3 m = abs(encoded);
    float3 curve = exp2(2.4 * log2(max((m + 0.055) / 1.055, 1e-30)));
    return sign(encoded) * select(m > 0.04045, curve, m / 12.92);
}

[shader("fragment")]
float4 backdrop_linear_fragment(BlurPassVarying input) : SV_Target {
    float4 frame = processed.Load(int3(int2(input.position.xy), 0));
    float a = saturate(frame.a);
    float safe = a > 0.0 ? a : 1.0;
    float3 low = srgb_decode_signed(frame.rgb);
    float knee = srgb_decode_signed(float3(a)).x;
    float3 high = knee + (srgb_decode_signed(frame.rgb / safe) - 1.0) * a;
    float3 light = a > 0.0 ? select(frame.rgb > a, high, low) : low;
    return float4(light, frame.a);
}
