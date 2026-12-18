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

struct TransformationMatrix_0
{
    float2  rotation_scale_0[2L];
    float2 translation_0;
};

struct Underline_0
{
    uint order_0;
    uint pad_0;
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Hsla_0 color_0;
    float thickness_0;
    uint style_0;
    TransformationMatrix_0 transformation_0;
};

StructuredBuffer<Underline_0 > underlines_0 : register(t1);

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

Underline_0 load_underline_0(uint index_0)
{
    return underlines_0.Load(index_0);
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float2 transform_position_0(float2 local_0, TransformationMatrix_0 transform_0)
{
    return float2(dot(local_0, transform_0.rotation_scale_0[int(0)]), dot(local_0, transform_0.rotation_scale_0[1L])) + transform_0.translation_0;
}

float4 device_position_0(float2 position_0)
{
    return float4(position_0 / globals_0.viewport_size_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float4 hsla_to_rgba_0(Hsla_0 hsla_0)
{
    float h_1 = hsla_0.h_0 * 6.0f;
    float c_0 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    float x_0 = c_0 * (1.0f - abs(fmod(h_1, 2.0f) - 1.0f));
    float m_0 = hsla_0.l_0 - c_0 / 2.0f;
    float r_0;
    float g_0;
    float b_0;
    if((h_1 >= 0.0f) & (h_1 < 1.0f))
    {
        r_0 = c_0;
        g_0 = x_0;
        b_0 = 0.0f;
    }
    else
    {
        if((h_1 >= 1.0f) & (h_1 < 2.0f))
        {
            r_0 = x_0;
            g_0 = c_0;
            b_0 = 0.0f;
        }
        else
        {
            if((h_1 >= 2.0f) & (h_1 < 3.0f))
            {
                r_0 = 0.0f;
                g_0 = c_0;
                b_0 = x_0;
            }
            else
            {
                if((h_1 >= 3.0f) & (h_1 < 4.0f))
                {
                    r_0 = 0.0f;
                    g_0 = x_0;
                    b_0 = c_0;
                }
                else
                {
                    if((h_1 >= 4.0f) & (h_1 < 5.0f))
                    {
                        r_0 = x_0;
                        g_0 = c_0;
                    }
                    else
                    {
                        r_0 = c_0;
                        g_0 = x_0;
                    }
                    float _S1 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S1;
                }
            }
        }
    }
    float4 rgba_0;
    rgba_0[int(0)] = r_0 + m_0;
    rgba_0[1L] = g_0 + m_0;
    rgba_0[2L] = b_0 + m_0;
    rgba_0[3L] = hsla_0.a_0;
    return rgba_0;
}

float4 clip_distances_0(float2 position_1, float2 origin_1, float2 size_1)
{
    float2 tl_0 = position_1 - origin_1;
    float2 br_0 = origin_1 + size_1 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, Bounds_0 mask_0)
{
    return clip_distances_0(position_2, mask_0.origin_0, mask_0.size_0);
}

struct UnderlineVarying_0
{
    float4 position_3 : SV_Position;
    nointerpolation uint underline_id_0 : TEXCOORD0;
    float2 local_position_0 : TEXCOORD1;
    nointerpolation float4 color_1 : TEXCOORD2;
};

UnderlineVarying_0 underline_vertex(VertexIndices_0 indices_0, out float4 clip_distance_0 : SV_ClipDistance)
{
    uint index_1 = instance_index_1(indices_0);
    Underline_0 underline_0 = load_underline_0(index_1);
    UnderlineVarying_0 output_0;
    output_0.underline_id_0 = index_1;
    float2 _S2 = unit_vertex_0(indices_0.vertex_id_0) * underline_0.bounds_1.size_0 + underline_0.bounds_1.origin_0;
    output_0.local_position_0 = _S2;
    float2 position_4 = transform_position_0(_S2, underline_0.transformation_0);
    output_0.position_3 = device_position_0(position_4);
    output_0.color_1 = hsla_to_rgba_0(underline_0.color_0);
    clip_distance_0 = clip_distances_1(position_4, underline_0.content_mask_0.bounds_0);
    return output_0;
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

uint pick_corner_shape_0(float2 center_to_point_1, CornerShapes_0 shapes_0)
{
    uint _S3;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S3 = shapes_0.top_left_1;
        }
        else
        {
            _S3 = shapes_0.bottom_left_1;
        }
        return _S3;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S3 = shapes_0.top_right_1;
    }
    else
    {
        _S3 = shapes_0.bottom_right_1;
    }
    return _S3;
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

float shape_pow_0(float x_1, float e_0)
{
    float _S4;
    if(x_1 <= 0.0f)
    {
        _S4 = 0.0f;
    }
    else
    {
        _S4 = (exp2((e_0 * log2(x_1))));
    }
    return _S4;
}

float shaped_corner_piece_0(float2 q_0, float r_1, uint word_1, float2 inset_0)
{
    uint code_0 = word_1 & 4095U;
    if(((code_0 == 0U) | (code_0 == 4095U)) | (r_1 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    float h_2 = float(code_0 - 1U) / 4094.0f;
    bool convex_0 = h_2 >= 0.5f;
    float2 a_1 = float2(r_1, 0.0f);
    float2 b_1 = float2(0.0f, r_1);
    float _S5 = inset_0.x;
    float _S6 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_2;
    if((_S5 > 0.0f) | (_S6 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S5 - _S6, - r_1, r_1);
        if((h_2 <= 0.5f) & ((abs(d_0)) >= r_1))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_0 != 0.0f)
        {
            float s_1 = sqrt(2.0f * r_1 * r_1 - d_0 * d_0);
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
        float2 b_3 = b_1 + normalize(float2(end_0, 1.0f - end_0)) * _S5;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * _S6;
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    float _S7 = a_2.x;
    float _S8 = b_2.x;
    float _S9 = _S7 - _S8;
    float _S10 = b_2.y;
    float _S11 = a_2.y;
    float _S12 = _S10 - _S11;
    float2 axes_0 = float2(_S9, _S12);
    if((_S9 <= 0.0f) | (_S12 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    if(convex_0)
    {
        start_0 = h_2;
    }
    else
    {
        start_0 = 1.0f - h_2;
    }
    float n_0 = -0.69314718246459961f / min(log(start_0), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_2 = (float2(_S7, _S10) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S8, _S11)) / axes_0;
    }
    float2 _S13 = max(a_2, (float2)0.0f);
    float _S14 = _S13.x;
    float _S15 = _S13.y;
    float _S16 = max(_S14, _S15);
    if(_S16 <= 0.0f)
    {
        float _S17 = min(_S9, _S12);
        if(convex_0)
        {
            start_0 = - _S17;
        }
        else
        {
            start_0 = _S17;
        }
        return start_0;
    }
    float l_1 = _S16 * shape_pow_0(shape_pow_0(_S14 / _S16, n_0) + shape_pow_0(_S15 / _S16, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S18 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S14 / l_1, _S18), shape_pow_0(_S15 / l_1, _S18));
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

float shaped_quad_sdf_0(float2 pt_0, Bounds_0 bounds_2, Corners_0 corner_radii_2, CornerShapes_0 shapes_1)
{
    float2 half_size_0 = bounds_2.size_0 / 2.0f;
    float2 center_to_point_2 = pt_0 - (bounds_2.origin_0 + half_size_0);
    float corner_radius_1 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint word_2 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((word_2 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + corner_radius_1, corner_radius_1);
    }
    float2 inset_1 = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, corner_radius_1, word_2, inset_1));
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

float dot_coverage_0(float along_0, float depth_0, float span_0, float w_0, float r0_0, float r1_0)
{
    float radius_0 = 0.5f * w_0;
    float _S19 = max(radius_0, r0_0);
    float _S20 = max(_S19, span_0 - max(radius_0, r1_0));
    float a_3 = _S19 - radius_0;
    float _S21 = max(0.0f, r1_0 - radius_0);
    float arc0_0 = 0.78539818525314331f * a_3;
    float arc1_0 = 0.78539818525314331f * _S21;
    float total_0 = arc0_0 + _S20 - _S19 + arc1_0;
    float _S22 = arc0_0 + along_0 - _S19;
    float s_2;
    if((along_0 < _S19) & (a_3 > 0.0f))
    {
        s_2 = arc0_0 - a_3 * atan2(_S19 - along_0, max(0.0f, r0_0 - depth_0));
    }
    else
    {
        if((along_0 > _S20) & (_S21 > 0.0f))
        {
            s_2 = total_0 - arc1_0 + _S21 * atan2(along_0 - _S20, max(0.0f, r1_0 - depth_0));
        }
        else
        {
            s_2 = _S22;
        }
    }
    bool _S23 = total_0 <= w_0;
    if((_S23 & (a_3 == 0.0f)) & (_S21 == 0.0f))
    {
        return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), float2(span_0 * 0.5f, radius_0)));
    }
    float _S24 = max(1.0f, floor(total_0 / (2.0f * w_0) + 0.5f));
    float _S25 = max(9.9999997473787516e-06f, total_0 / _S24);
    float at_0;
    if(_S23)
    {
        at_0 = total_0 * 0.5f;
    }
    else
    {
        at_0 = clamp(floor(s_2 / _S25 + 0.5f), 0.0f, _S24) * _S25;
    }
    float2 _S26 = float2(_S19 + at_0 - arc0_0, radius_0);
    float2 center_0;
    if(at_0 < arc0_0)
    {
        float angle_0 = (arc0_0 - at_0) / max(a_3, 9.9999997473787516e-06f);
        center_0 = float2(_S19 - a_3 * sin(angle_0), r0_0 - a_3 * cos(angle_0));
    }
    else
    {
        if(at_0 > (total_0 - arc1_0))
        {
            float angle_1 = (at_0 - total_0 + arc1_0) / max(_S21, 9.9999997473787516e-06f);
            center_0 = float2(_S20 + _S21 * sin(angle_1), r1_0 - _S21 * cos(angle_1));
        }
        else
        {
            center_0 = _S26;
        }
    }
    return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), center_0));
}

float decoration_coverage_0(uint style_1, float2 pos_0, float width_0, float t_0)
{
    if(style_1 == 2U)
    {
        float _S27 = min(width_0, 3.0f * t_0);
        float _S28 = width_0 - _S27;
        float _S29 = max(0.0010000000474974513f, _S28 / max(1.0f, floor(_S28 / (5.0f * t_0) + 0.5f)));
        float _S30 = 0.5f * _S27;
        float x_2 = pos_0.x - _S30;
        return saturate(0.5f + _S30 - abs(x_2 - _S29 * floor(x_2 / _S29 + 0.5f)));
    }
    if(style_1 == 3U)
    {
        return dot_coverage_0(pos_0.x, pos_0.y, width_0, t_0, 0.0f, 0.0f);
    }
    return saturate(0.5f + abs(pos_0.y - 1.5f * t_0) - 0.5f * t_0);
}

float4 blend_color_0(float4 color_2, float coverage_0)
{
    float4 _S31 = color_2;
    _S31[3L] = _S31[3L] * coverage_0;
    return _S31;
}

float4 underline_fragment(UnderlineVarying_0 input_1) : SV_TARGET
{
    Underline_0 underline_1 = load_underline_0(input_1.underline_id_0);
    float mask_3 = content_mask_coverage_1(input_1.position_3.xy, underline_1.content_mask_0);
    float mask_4;
    if((underline_1.style_0) >= 2U)
    {
        mask_4 = mask_3 * decoration_coverage_0(underline_1.style_0, input_1.local_position_0 - underline_1.bounds_1.origin_0, underline_1.bounds_1.size_0.x, underline_1.thickness_0);
    }
    else
    {
        mask_4 = mask_3;
    }
    if((underline_1.style_0) == 1U)
    {
        float half_thickness_0 = underline_1.thickness_0 * 0.5f;
        float _S32 = underline_1.bounds_1.size_0.y;
        float2 st_0 = (input_1.local_position_0 - underline_1.bounds_1.origin_0) / _S32 - float2(0.0f, 0.5f);
        float frequency_0 = 6.2831854820251465f * underline_1.thickness_0 / _S32;
        float amplitude_0 = underline_1.thickness_0 * 0.80000001192092896f / _S32;
        float _S33 = st_0.x * frequency_0;
        float dSine_0 = cos(_S33) * amplitude_0 * frequency_0;
        float distance_in_pixels_0 = (st_0.y - sin(_S33) * amplitude_0) / sqrt(1.0f + dSine_0 * dSine_0) * _S32;
        return blend_color_0(input_1.color_1, saturate(0.5f - max(- (distance_in_pixels_0 + half_thickness_0), distance_in_pixels_0 - half_thickness_0)) * mask_4);
    }
    else
    {
        return blend_color_0(input_1.color_1, mask_4);
    }
}
