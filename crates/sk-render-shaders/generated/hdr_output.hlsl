#pragma pack_matrix(row_major)
#ifdef SLANG_HLSL_ENABLE_NVAPI
#include "nvHLSLExtns.h"
#endif

#ifndef __DXC_VERSION_MAJOR
// warning X3557: loop doesn't seem to do anything, forcing loop to unroll
#pragma warning(disable : 3557)
#endif

Texture2D<float4 > hdr_scene_0 : register(t0);

struct SLANG_ParameterGroup_HdrOutput_0
{
    float sdr_white_0;
    float light_limit_0;
    float2 pad_0;
};

cbuffer HdrOutput_0 : register(b1)
{
    SLANG_ParameterGroup_HdrOutput_0 HdrOutput_0;
}
float4 hdr_output_vertex(uint id_0 : SV_VertexID) : SV_POSITION
{
    return float4(float2(float((id_0 << 1U) & 2U), float(id_0 & 2U)) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float3 hdr_decode_0(float3 encoded_0)
{
    float3 magnitude_0 = abs(encoded_0);
    return float3(sign(encoded_0)) * lerp(magnitude_0 / 12.920000076293945f, pow((magnitude_0 + 0.054999999701976776f) / 1.0549999475479126f, (float3)2.4000000953674316f), step((float3)0.040449999272823334f, magnitude_0));
}

float4 hdr_output_fragment(float4 position_0 : SV_Position) : SV_TARGET
{
    float4 color_0 = hdr_scene_0.Load(int3(int2(position_0.xy), int(0)));
    float alpha_0 = saturate(color_0.w);
    float3 _S1 = color_0.xyz;
    return float4((hdr_decode_0(min(_S1, (float3)alpha_0)) + (hdr_decode_0(min(max(alpha_0 > 0.0f ? _S1 / alpha_0 : (float3)0.0f, (float3)1.0f), (float3)max(HdrOutput_0.light_limit_0, 1.0f))) - 1.0f) * alpha_0) * HdrOutput_0.sdr_white_0, alpha_0);
}
