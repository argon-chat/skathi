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

struct Hsla_0
{
    float h_0;
    float s_0;
    float l_0;
    float a_0;
};

struct BackdropBlurRect_0
{
    uint order_0;
    float saturation_0;
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Corners_0 corner_radii_1;
    float blur_radius_0;
    float opacity_0;
    Hsla_0 tint_0;
    CornerShapes_0 corner_shapes_1;
};

StructuredBuffer<BackdropBlurRect_0 > blur_rects_0 : register(t1);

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
SamplerState clamp_sampler_0 : register(s1);

Texture2D<float4 > backdrop_page_0 : register(t13);

Texture2D<float4 > processed_0 : register(t0);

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

BackdropBlurRect_0 load_backdrop_blur_rect_0(uint index_0)
{
    return blur_rects_0.Load(index_0);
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

struct BlurRectVarying_0
{
    float4 position_3 : SV_Position;
    nointerpolation uint blur_rect_id_0 : TEXCOORD0;
};

BlurRectVarying_0 blur_rect_vertex(VertexIndices_0 indices_0, out float4 clip_distance_0 : SV_ClipDistance)
{
    BlurRectVarying_0 output_0;
    uint _S1 = instance_index_1(indices_0);
    output_0.blur_rect_id_0 = _S1;
    BackdropBlurRect_0 rect_0 = load_backdrop_blur_rect_0(_S1);
    float2 position_4 = rect_0.bounds_1.origin_0 + unit_vertex_0(indices_0.vertex_id_0) * rect_0.bounds_1.size_0;
    clip_distance_0 = clip_distances_1(position_4, rect_0.content_mask_0.bounds_0);
    output_0.position_3 = device_position_0(position_4);
    return output_0;
}

bool extended_backdrop_0()
{
    return (globals_0.extended_range_0) != 0U;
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

uint pick_corner_shape_0(float2 center_to_point_1, CornerShapes_0 shapes_0)
{
    uint _S2;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S2 = shapes_0.top_left_1;
        }
        else
        {
            _S2 = shapes_0.bottom_left_1;
        }
        return _S2;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S2 = shapes_0.top_right_1;
    }
    else
    {
        _S2 = shapes_0.bottom_right_1;
    }
    return _S2;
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

float2 corner_shape_insets_0(uint word_0)
{
    return float2(float((word_0 >> 12L) & 1023U), float(word_0 >> 22L)) * 0.25f;
}

float shape_pow_0(float x_0, float e_0)
{
    float _S3;
    if(x_0 <= 0.0f)
    {
        _S3 = 0.0f;
    }
    else
    {
        _S3 = (exp2((e_0 * log2(x_0))));
    }
    return _S3;
}

float shaped_corner_piece_0(float2 q_0, float r_0, uint word_1, float2 inset_0)
{
    uint code_0 = word_1 & 4095U;
    if(((code_0 == 0U) | (code_0 == 4095U)) | (r_0 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    float h_1 = float(code_0 - 1U) / 4094.0f;
    bool convex_0 = h_1 >= 0.5f;
    float2 a_1 = float2(r_0, 0.0f);
    float2 b_0 = float2(0.0f, r_0);
    float _S4 = inset_0.x;
    float _S5 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_1;
    if((_S4 > 0.0f) | (_S5 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_1 - 0.70710676908493042f);
        float d_0 = clamp(_S4 - _S5, - r_0, r_0);
        if((h_1 <= 0.5f) & ((abs(d_0)) >= r_0))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_0 != 0.0f)
        {
            float s_1 = sqrt(2.0f * r_0 * r_0 - d_0 * d_0);
            float bevel_0 = (s_1 - d_0) / (2.0f * s_1);
            if(convex_0)
            {
                start_0 = 1.0f - (1.0f - bevel_0) * 2.0f * (1.0f - cp_0);
            }
            else
            {
                start_0 = bevel_0 * 2.0f * cp_0;
            }
        }
        else
        {
            start_0 = cp_0;
        }
        float end_0 = 2.0f * cp_0 - start_0;
        float2 b_2 = b_0 + normalize(float2(end_0, 1.0f - end_0)) * _S4;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * _S5;
        b_1 = b_2;
    }
    else
    {
        a_2 = a_1;
        b_1 = b_0;
    }
    float _S6 = a_2.x;
    float _S7 = b_1.x;
    float _S8 = _S6 - _S7;
    float _S9 = b_1.y;
    float _S10 = a_2.y;
    float _S11 = _S9 - _S10;
    float2 axes_0 = float2(_S8, _S11);
    if((_S8 <= 0.0f) | (_S11 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    if(convex_0)
    {
        start_0 = h_1;
    }
    else
    {
        start_0 = 1.0f - h_1;
    }
    float n_0 = -0.69314718246459961f / min(log(start_0), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_2 = (float2(_S6, _S9) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S7, _S10)) / axes_0;
    }
    float2 _S12 = max(a_2, (float2)0.0f);
    float _S13 = _S12.x;
    float _S14 = _S12.y;
    float _S15 = max(_S13, _S14);
    if(_S15 <= 0.0f)
    {
        float _S16 = min(_S8, _S11);
        if(convex_0)
        {
            start_0 = - _S16;
        }
        else
        {
            start_0 = _S16;
        }
        return start_0;
    }
    float l_1 = _S15 * shape_pow_0(shape_pow_0(_S13 / _S15, n_0) + shape_pow_0(_S14 / _S15, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S17 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S13 / l_1, _S17), shape_pow_0(_S14 / l_1, _S17));
    }
    else
    {
        slope_0 = float2(1.0f, 1.0f);
    }
    float distance_0 = (l_1 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
    if(convex_0)
    {
        start_0 = distance_0;
    }
    else
    {
        start_0 = - distance_0;
    }
    return start_0;
}

float shaped_quad_sdf_0(float2 pt_0, Bounds_0 bounds_2, Corners_0 corner_radii_3, CornerShapes_0 shapes_1)
{
    float2 half_size_0 = bounds_2.size_0 / 2.0f;
    float2 center_to_point_2 = pt_0 - (bounds_2.origin_0 + half_size_0);
    float corner_radius_1 = pick_corner_radius_0(center_to_point_2, corner_radii_3);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint word_2 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((word_2 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + corner_radius_1, corner_radius_1);
    }
    float2 inset_1 = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, corner_radius_1, word_2, inset_1));
}

float4 sample_backdrop_0(Texture2D<float4 > source_0, float2 uv_0)
{
    return source_0.SampleLevel(clamp_sampler_0, uv_0, 0.0f);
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

float4 hsla_to_rgba_0(Hsla_0 hsla_0)
{
    float h_2 = hsla_0.h_0 * 6.0f;
    float c_0 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    float x_1 = c_0 * (1.0f - abs(fmod(h_2, 2.0f) - 1.0f));
    float m_0 = hsla_0.l_0 - c_0 / 2.0f;
    float r_1;
    float g_0;
    float b_3;
    if((h_2 >= 0.0f) & (h_2 < 1.0f))
    {
        r_1 = c_0;
        g_0 = x_1;
        b_3 = 0.0f;
    }
    else
    {
        if((h_2 >= 1.0f) & (h_2 < 2.0f))
        {
            r_1 = x_1;
            g_0 = c_0;
            b_3 = 0.0f;
        }
        else
        {
            if((h_2 >= 2.0f) & (h_2 < 3.0f))
            {
                r_1 = 0.0f;
                g_0 = c_0;
                b_3 = x_1;
            }
            else
            {
                if((h_2 >= 3.0f) & (h_2 < 4.0f))
                {
                    r_1 = 0.0f;
                    g_0 = x_1;
                    b_3 = c_0;
                }
                else
                {
                    if((h_2 >= 4.0f) & (h_2 < 5.0f))
                    {
                        r_1 = x_1;
                        g_0 = c_0;
                    }
                    else
                    {
                        r_1 = c_0;
                        g_0 = x_1;
                    }
                    float _S18 = g_0;
                    g_0 = 0.0f;
                    b_3 = _S18;
                }
            }
        }
    }
    float4 rgba_0;
    rgba_0[int(0)] = r_1 + m_0;
    rgba_0[1L] = g_0 + m_0;
    rgba_0[2L] = b_3 + m_0;
    rgba_0[3L] = hsla_0.a_0;
    return rgba_0;
}

float content_mask_coverage_0(float2 position_5, Bounds_0 mask_1, Corners_0 radii_0, CornerShapes_0 shapes_2)
{
    if(((((radii_0.top_left_0) == 0.0f) & ((radii_0.top_right_0) == 0.0f)) & ((radii_0.bottom_right_0) == 0.0f)) & ((radii_0.bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_1, radii_0, shapes_2));
}

float content_mask_coverage_1(float2 position_6, ContentMask_0 mask_2)
{
    return content_mask_coverage_0(position_6, mask_2.bounds_0, mask_2.corner_radii_0, mask_2.corner_shapes_0);
}

float4 composite_blur_rect_0(BlurRectVarying_0 input_1, bool extended_1)
{
    BackdropBlurRect_0 rect_1 = load_backdrop_blur_rect_0(input_1.blur_rect_id_0);
    float2 position_7 = input_1.position_3.xy;
    float2 uv_1 = position_7 / globals_0.viewport_size_0;
    float shape_alpha_0 = saturate(0.5f - shaped_quad_sdf_0(position_7, rect_1.bounds_1, rect_1.corner_radii_1, rect_1.corner_shapes_1));
    float4 original_0 = sample_backdrop_0(backdrop_page_0, uv_1);
    float4 blurred_0 = sample_backdrop_0(processed_0, uv_1);
    if((rect_1.saturation_0) != 1.0f)
    {
        float luma_0 = blurred_0.y + 0.21299999952316284f * (blurred_0.x - blurred_0.y) + 0.071999996900558472f * (blurred_0.z - blurred_0.y);
        blurred_0.xyz = luma_0 + rect_1.saturation_0 * (blurred_0.xyz - luma_0);
        blurred_0 = clamp_premultiplied_0(blurred_0, extended_1);
    }
    float4 tint_1 = hsla_to_rgba_0(rect_1.tint_0);
    float _S19 = tint_1.w;
    if(_S19 > 0.0f)
    {
        blurred_0 = clamp_premultiplied_0(float4(tint_1.xyz * _S19, _S19) + blurred_0 * (1.0f - _S19), extended_1);
    }
    return clamp_premultiplied_0(lerp(original_0, blurred_0, (float4)(shape_alpha_0 * saturate(rect_1.opacity_0) * content_mask_coverage_1(position_7, rect_1.content_mask_0))), extended_1);
}

float4 blur_rect_fragment(BlurRectVarying_0 input_2) : SV_TARGET
{
    return composite_blur_rect_0(input_2, extended_backdrop_0());
}
