#pragma pack_matrix(row_major)
#ifdef SLANG_HLSL_ENABLE_NVAPI
#include "nvHLSLExtns.h"
#endif

#ifndef __DXC_VERSION_MAJOR
// warning X3557: loop doesn't seem to do anything, forcing loop to unroll
#pragma warning(disable : 3557)
#endif

struct SLANG_ParameterGroup_BatchParams_0
{
    uint batch_start_index_0;
};

cbuffer BatchParams_0 : register(b1)
{
    SLANG_ParameterGroup_BatchParams_0 BatchParams_0;
}
struct AtlasTextureId_0
{
    uint index_0;
    uint kind_0;
};

struct AtlasBounds_0
{
    int2 origin_0;
    int2 size_0;
};

struct AtlasTile_0
{
    AtlasTextureId_0 texture_id_0;
    uint tile_id_0;
    uint padding_0;
    AtlasBounds_0 bounds_0;
};

struct Bounds_0
{
    float2 origin_1;
    float2 size_1;
};

struct Corners_0
{
    float top_left_0;
    float top_right_0;
    float bottom_right_0;
    float bottom_left_0;
};

struct VnUnderlay_0
{
    uint order_0;
    uint sampling_0;
    AtlasTile_0 tile_0;
    Bounds_0 bounds_1;
    Bounds_0 clip_0;
    Corners_0 corner_radii_0;
    Bounds_0 content_0;
    float opacity_0;
    uint flags_0;
    uint  key_0[2L];
    uint  pad_0[2L];
};

StructuredBuffer<VnUnderlay_0 > underlays_0 : register(t1);

struct FrameGlobals_0
{
    float4 gamma_ratios_0;
    float2 viewport_size_0;
    float grayscale_enhanced_contrast_0;
    float subpixel_enhanced_contrast_0;
    uint is_bgr_0;
    uint extended_range_0;
    uint2 padding_1;
};

cbuffer globals_0 : register(b0)
{
    FrameGlobals_0 globals_0;
}
Texture2D<float4 > atlas_texture_0 : register(t0);

SamplerState atlas_sampler_0 : register(s1);

uint instance_index_0(uint instance_id_0, uint first_instance_0)
{
    return BatchParams_0.batch_start_index_0 + instance_id_0;
}

struct VertexIndices_0
{
    uint vertex_id_0 : SV_VertexID;
    uint instance_id_1 : SV_InstanceID;
};

uint instance_index_1(VertexIndices_0 input_0)
{
    return instance_index_0(input_0.instance_id_1, 0U);
}

VnUnderlay_0 load_vn_underlay_0(uint index_1)
{
    return underlays_0.Load(index_1);
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float4 device_position_0(float2 position_0)
{
    return float4(position_0 / globals_0.viewport_size_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct UnderlayVarying_0
{
    float4 position_1 : SV_Position;
    nointerpolation uint underlay_id_0 : TEXCOORD0;
};

UnderlayVarying_0 vn_underlay_vertex(VertexIndices_0 indices_0)
{
    UnderlayVarying_0 output_0;
    uint _S1 = instance_index_1(indices_0);
    output_0.underlay_id_0 = _S1;
    VnUnderlay_0 underlay_0 = load_vn_underlay_0(_S1);
    float2 _S2 = max(underlay_0.bounds_1.origin_1, underlay_0.clip_0.origin_1);
    output_0.position_1 = device_position_0(_S2 + unit_vertex_0(indices_0.vertex_id_0) * max(min(underlay_0.bounds_1.origin_1 + underlay_0.bounds_1.size_1, underlay_0.clip_0.origin_1 + underlay_0.clip_0.size_1) - _S2, (float2)0.0f));
    return output_0;
}

float2 texture_size_0()
{
    uint width_0;
    uint height_0;
    atlas_texture_0.GetDimensions(width_0, height_0);
    return float2(float(width_0), float(height_0));
}

float4 tile_clamp_0(AtlasTile_0 tile_1, float2 size_2)
{
    float2 _S3 = float2(tile_1.bounds_0.origin_0);
    return float4(_S3 + 0.5f, _S3 + float2(tile_1.bounds_0.size_0) - 0.5f) / size_2.xyxy;
}

float4 sample_atlas_0(Texture2D<float4 > atlas_0, float2 uv_0)
{
    return atlas_0.SampleLevel(atlas_sampler_0, uv_0, 0.0f);
}

float3 linear_to_srgb_0(float3 color_0)
{
    return lerp(color_0 * 12.920000076293945f, 1.0549999475479126f * pow(abs(color_0), (float3)0.4166666567325592f) - 0.054999999701976776f, step((float3)0.0031308000907301903f, color_0));
}

float4 encode_sampled_texel_0(float4 color_1, uint word_0)
{
    uint code_0 = word_0 & 134217727U;
    uint headroom_0;
    if((word_0 & 2147483648U) != 0U)
    {
        if(code_0 == 0U)
        {
            headroom_0 = 0U;
        }
        else
        {
            headroom_0 = code_0 + 1065353215U;
        }
    }
    else
    {
        headroom_0 = word_0;
    }
    if(headroom_0 == 0U)
    {
        return color_1;
    }
    float3 _S4 = min(color_1.xyz, (float3)asfloat(headroom_0));
    float3 encoded_0;
    if((word_0 & 3221225472U) == 3221225472U)
    {
        encoded_0 = float3(sign(_S4)) * linear_to_srgb_0(abs(_S4));
    }
    else
    {
        encoded_0 = linear_to_srgb_0(max(_S4, (float3)0.0f));
    }
    return float4(encoded_0, saturate(color_1.w));
}

float pick_corner_radius_0(float2 center_to_point_0, Corners_0 corner_radii_1)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1.top_left_0;
        }
        else
        {
            return corner_radii_1.bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1.top_right_0;
        }
        else
        {
            return corner_radii_1.bottom_right_0;
        }
    }
}

float quad_sdf_impl_0(float2 corner_center_to_point_0, float corner_radius_0)
{
    if(corner_radius_0 == 0.0f)
    {
        return max(corner_center_to_point_0.x, corner_center_to_point_0.y);
    }
    else
    {
        return length(max(float2(0.0f, 0.0f), corner_center_to_point_0)) + min(0.0f, max(corner_center_to_point_0.x, corner_center_to_point_0.y)) - corner_radius_0;
    }
}

float4 vn_underlay_fragment(UnderlayVarying_0 input_1) : SV_TARGET
{
    VnUnderlay_0 underlay_1 = load_vn_underlay_0(input_1.underlay_id_0);
    float2 position_2 = input_1.position_1.xy;
    float2 _S5 = position_2 - underlay_1.content_0.origin_1;
    float2 size_3 = texture_size_0();
    float4 limits_0 = tile_clamp_0(underlay_1.tile_0, size_3);
    float4 color_2 = encode_sampled_texel_0(sample_atlas_0(atlas_texture_0, clamp((float2(underlay_1.tile_0.bounds_0.origin_0) + _S5 / max(underlay_1.content_0.size_1, (float2)0.0010000000474974513f) * float2(underlay_1.tile_0.bounds_0.size_0)) / size_3, limits_0.xy, limits_0.zw)), underlay_1.sampling_0);
    float2 _S6 = min(_S5, underlay_1.content_0.origin_1 + underlay_1.content_0.size_1 - position_2);
    float2 half_size_0 = underlay_1.bounds_1.size_1 * 0.5f;
    float2 p_0 = position_2 - (underlay_1.bounds_1.origin_1 + half_size_0);
    float radius_0 = pick_corner_radius_0(p_0, underlay_1.corner_radii_0);
    float alpha_0 = saturate(color_2.w) * (saturate(min(_S6.x, _S6.y) + 0.5f) * underlay_1.opacity_0 * saturate(0.5f - quad_sdf_impl_0(abs(p_0) - half_size_0 + radius_0, radius_0)));
    return float4(color_2.xyz * alpha_0, alpha_0);
}
