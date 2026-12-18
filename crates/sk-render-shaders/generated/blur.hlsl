#pragma pack_matrix(row_major)
#ifdef SLANG_HLSL_ENABLE_NVAPI
#include "nvHLSLExtns.h"
#endif

#ifndef __DXC_VERSION_MAJOR
// warning X3557: loop doesn't seem to do anything, forcing loop to unroll
#pragma warning(disable : 3557)
#endif

struct FrameGlobals_0
{
    float4 gamma_ratios_0;
    float2 viewport_size_0;
    float grayscale_enhanced_contrast_0;
    float subpixel_enhanced_contrast_0;
    uint is_bgr_0;
    uint extended_range_0;
    uint2 padding_0;
};

cbuffer globals_0 : register(b0)
{
    FrameGlobals_0 globals_0;
}
Texture2D<float4 > processed_0 : register(t0);

SamplerState clamp_sampler_0 : register(s1);

struct BlurPassVarying_0
{
    float4 position_0 : SV_Position;
    float2 uv_0 : TEXCOORD0;
};

BlurPassVarying_0 blur_vertex_0(uint vertex_id_0)
{
    float2 unit_0 = float2(float(vertex_id_0 & 1U), 0.5f * float(vertex_id_0 & 2U));
    BlurPassVarying_0 output_0;
    output_0.position_0 = float4(unit_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
    output_0.uv_0 = unit_0;
    return output_0;
}

BlurPassVarying_0 blur_downsample_vertex(uint id_0 : SV_VertexID)
{
    return blur_vertex_0(id_0);
}

BlurPassVarying_0 blur_upsample_vertex(uint id_1 : SV_VertexID)
{
    return blur_vertex_0(id_1);
}

BlurPassVarying_0 backdrop_linear_vertex(uint id_2 : SV_VertexID)
{
    return blur_vertex_0(id_2);
}

bool extended_backdrop_0()
{
    return (globals_0.extended_range_0) != 0U;
}

float4 sample_backdrop_0(Texture2D<float4 > source_0, float2 uv_1)
{
    return source_0.SampleLevel(clamp_sampler_0, uv_1, 0.0f);
}

float4 clamp_premultiplied_0(float4 color_0, bool extended_0)
{
    float alpha_0 = saturate(color_0.w);
    float bound_0;
    if(extended_0)
    {
        bound_0 = 65504.0f;
    }
    else
    {
        bound_0 = alpha_0;
    }
    return float4(clamp(color_0.xyz, (float3)0.0f, (float3)bound_0), alpha_0);
}

float4 blur_0(float2 uv_2, bool upsample_0, bool extended_1)
{
    uint width_0;
    uint height_0;
    processed_0.GetDimensions(width_0, height_0);
    float2 texel_0 = 1.0f / float2(float(width_0), float(height_0));
    float4 color_1;
    if(upsample_0)
    {
        float2 _S1 = float2(texel_0.x, 0.0f);
        float2 _S2 = float2(0.0f, texel_0.y);
        color_1 = sample_backdrop_0(processed_0, uv_2 - _S1) * 0.125f + sample_backdrop_0(processed_0, uv_2 + _S1) * 0.125f + sample_backdrop_0(processed_0, uv_2 - _S2) * 0.125f + sample_backdrop_0(processed_0, uv_2 + _S2) * 0.125f;
    }
    else
    {
        color_1 = sample_backdrop_0(processed_0, uv_2) * 0.5f;
    }
    float _S3 = texel_0.x;
    float _S4 = texel_0.y;
    return clamp_premultiplied_0(color_1 + sample_backdrop_0(processed_0, uv_2 - texel_0) * 0.125f + sample_backdrop_0(processed_0, uv_2 + float2(_S3, - _S4)) * 0.125f + sample_backdrop_0(processed_0, uv_2 + float2(- _S3, _S4)) * 0.125f + sample_backdrop_0(processed_0, uv_2 + texel_0) * 0.125f, extended_1);
}

float4 blur_downsample_fragment(BlurPassVarying_0 input_0) : SV_TARGET
{
    return blur_0(input_0.uv_0, false, extended_backdrop_0());
}

float4 blur_upsample_fragment(BlurPassVarying_0 input_1) : SV_TARGET
{
    return blur_0(input_1.uv_0, true, extended_backdrop_0());
}

float3 srgb_decode_signed_0(float3 encoded_0)
{
    float3 m_0 = abs(encoded_0);
    return float3(sign(encoded_0)) * (m_0 > 0.040449999272823334f ? exp2(2.4000000953674316f * log2(max((m_0 + 0.054999999701976776f) / 1.0549999475479126f, (float3)1.00000000317107685e-30f))) : m_0 / 12.920000076293945f);
}

float4 backdrop_linear_fragment(BlurPassVarying_0 input_2) : SV_TARGET
{
    float4 frame_0 = processed_0.Load(int3(int2(input_2.position_0.xy), int(0)));
    float _S5 = frame_0.w;
    float a_0 = saturate(_S5);
    bool _S6 = a_0 > 0.0f;
    float safe_0;
    if(_S6)
    {
        safe_0 = a_0;
    }
    else
    {
        safe_0 = 1.0f;
    }
    float3 _S7 = frame_0.xyz;
    float3 low_0 = srgb_decode_signed_0(_S7);
    float3 high_0 = srgb_decode_signed_0((float3)a_0).x + (srgb_decode_signed_0(_S7 / safe_0) - 1.0f) * a_0;
    float3 light_0;
    if(_S6)
    {
        light_0 = _S7 > a_0 ? high_0 : low_0;
    }
    else
    {
        light_0 = low_0;
    }
    return float4(light_0, _S5);
}
