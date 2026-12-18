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
struct Bounds_0
{
    float2 origin_0;
    float2 size_0;
};

struct Corners_0
{
    float top_left_0;
    float top_right_0;
    float bottom_right_0;
    float bottom_left_0;
};

struct CornerShapes_0
{
    uint top_left_1;
    uint top_right_1;
    uint bottom_right_1;
    uint bottom_left_1;
};

struct ContentMask_0
{
    Bounds_0 bounds_0;
    Corners_0 corner_radii_0;
    CornerShapes_0 corner_shapes_0;
};

struct EffectQuad_0
{
    uint order_0;
    uint effect_id_0;
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Corners_0 corner_radii_1;
    float  params_0[32L];
    float opacity_0;
    float time_0;
    float bleed_0;
    float backdrop_blur_radius_0;
    float scale_0;
    uint flags_0;
    CornerShapes_0 corner_shapes_1;
    float backdrop_reach_0;
    uint pad_0;
};

StructuredBuffer<EffectQuad_0 > effect_quads_0 : register(t1);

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
Texture2D<float4 > content_0 : register(t7);

SamplerState clamp_sampler_0 : register(s1);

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

EffectQuad_0 load_effect_quad_0(uint index_0)
{
    return effect_quads_0.Load(index_0);
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float4 clip_distances_0(float2 position_0, float2 origin_1, float2 size_1)
{
    float2 tl_0 = position_0 - origin_1;
    float2 br_0 = origin_1 + size_1 - position_0;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_1, Bounds_0 mask_0)
{
    return clip_distances_0(position_1, mask_0.origin_0, mask_0.size_0);
}

float4 device_position_0(float2 position_2)
{
    return float4(position_2 / globals_0.viewport_size_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct EffectVarying_0
{
    nointerpolation uint effect_quad_id_0 : TEXCOORD0;
    float4 position_3 : SV_Position;
};

EffectVarying_0 effect_vertex(VertexIndices_0 indices_0, out float4 clip_distance_0 : SV_ClipDistance)
{
    EffectVarying_0 output_0;
    uint _S1 = instance_index_1(indices_0);
    output_0.effect_quad_id_0 = _S1;
    EffectQuad_0 quad_0 = load_effect_quad_0(_S1);
    float2 unit_0 = unit_vertex_0(indices_0.vertex_id_0);
    bool history_0 = ((quad_0.flags_0) & 8U) != 0U;
    float2 position_4 = quad_0.bounds_1.origin_0 + unit_0 * quad_0.bounds_1.size_0;
    float4 _S2;
    if(history_0)
    {
        _S2 = (float4)1.0f;
    }
    else
    {
        _S2 = clip_distances_1(position_4, quad_0.content_mask_0.bounds_0);
    }
    clip_distance_0 = _S2;
    if(history_0)
    {
        _S2 = float4(unit_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
    }
    else
    {
        _S2 = device_position_0(position_4);
    }
    output_0.position_3 = _S2;
    return output_0;
}

float pick_corner_radius_0(float2 center_to_point_0, Corners_0 corner_radii_2)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2.top_left_0;
        }
        else
        {
            return corner_radii_2.bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2.top_right_0;
        }
        else
        {
            return corner_radii_2.bottom_right_0;
        }
    }
}

float effect_coverage_0(float2 position_5, Bounds_0 bounds_2, Corners_0 radii_0)
{
    float2 half_size_0 = bounds_2.size_0 * 0.5f;
    float2 p_0 = position_5 - (bounds_2.origin_0 + half_size_0);
    float _S3 = min(pick_corner_radius_0(p_0, radii_0), min(half_size_0.x, half_size_0.y));
    float2 q_0 = abs(p_0) - half_size_0 + _S3;
    return saturate(0.5f - (length(max(q_0, (float2)0.0f)) + min(max(q_0.x, q_0.y), 0.0f) - _S3));
}

float4 punch_fragment(EffectVarying_0 input_1) : SV_TARGET
{
    EffectQuad_0 quad_1 = load_effect_quad_0(input_1.effect_quad_id_0);
    return float4(0.0f, 0.0f, 0.0f, effect_coverage_0(input_1.position_3.xy, quad_1.bounds_1, quad_1.corner_radii_1) * effect_coverage_0(input_1.position_3.xy, quad_1.content_mask_0.bounds_0, quad_1.content_mask_0.corner_radii_0) * quad_1.opacity_0);
}

float4 content_fragment(EffectVarying_0 input_2) : SV_TARGET
{
    EffectQuad_0 quad_2 = load_effect_quad_0(input_2.effect_quad_id_0);
    return content_0.SampleLevel(clamp_sampler_0, input_2.position_3.xy / globals_0.viewport_size_0, 0.0f) * (quad_2.opacity_0 * effect_coverage_0(input_2.position_3.xy, quad_2.content_mask_0.bounds_0, quad_2.content_mask_0.corner_radii_0));
}
