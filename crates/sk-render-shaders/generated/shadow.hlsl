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

struct Shadow_0
{
    uint order_0;
    float blur_radius_0;
    Bounds_0 bounds_1;
    Corners_0 corner_radii_1;
    ContentMask_0 content_mask_0;
    Hsla_0 color_0;
    Bounds_0 shape_bounds_0;
    Corners_0 shape_corner_radii_0;
    uint inset_0;
    uint pad_0;
    TransformationMatrix_0 transformation_0;
    Bounds_0 element_bounds_0;
    CornerShapes_0 corner_shapes_1;
};

StructuredBuffer<Shadow_0 > shadows_0 : register(t1);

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

Shadow_0 load_shadow_0(uint index_0)
{
    return shadows_0.Load(index_0);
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

float erf7_0(float x_1)
{
    float _S2 = clamp(x_1, -10.0f, 10.0f) * (2.0f / sqrt(3.1415927410125732f));
    float xx_0 = _S2 * _S2;
    float _S3 = _S2 + (0.24295000731945038f + (0.033950001001358032f + 0.010400000028312206f * xx_0) * xx_0) * (_S2 * xx_0);
    return _S3 / sqrt(1.0f + _S3 * _S3);
}

struct PreparedBlurredRoundedRect_0
{
    float4 shape_0;
    float4 r1_0;
    float4 exponent_0;
    float4 scale_0;
};

PreparedBlurredRoundedRect_0 prepare_blurred_rounded_rect_0(float2 size_1, Corners_0 corner_radii_2, float sigma_0)
{
    float _S4 = max(sigma_0 * sqrt(2.0f), 9.99999997475242708e-07f);
    float s_inv_0 = 1.0f / _S4;
    float _S5 = size_1.x;
    float _S6 = size_1.y;
    float _S7 = min(_S5, _S6);
    float4 radii_0 = float4(corner_radii_2.top_left_0, corner_radii_2.top_right_0, corner_radii_2.bottom_right_0, corner_radii_2.bottom_left_0);
    float4 _S8 = radii_0 * radii_0;
    float4 _S9 = (float4)(0.5f * _S7);
    float4 _S10 = min(sqrt(_S8 + 1.3224999904632568f * _S4 * _S4), _S9);
    float4 _S11 = min(sqrt(_S8 + 4.0f * _S4 * _S4), _S9);
    float2 half_extent_0 = 0.5f * s_inv_0 * size_1;
    float _S12 = half_extent_0.x;
    float _S13 = half_extent_0.y;
    float delta_0 = 1.25f * _S4 * (exp(- _S12 * _S12) - exp(- _S13 * _S13));
    float _S14 = _S5 + min(delta_0, 0.0f);
    float _S15 = _S6 - max(delta_0, 0.0f);
    float4 peak_0 = s_inv_0 * 0.5f * (max(_S14, _S15) - 0.5f * radii_0);
    PreparedBlurredRoundedRect_0 output_0;
    output_0.shape_0 = float4(0.5f * float2(_S14, _S15), s_inv_0, _S7);
    output_0.r1_0 = _S11;
    output_0.exponent_0 = 2.0f * _S11 / _S10;
    output_0.scale_0 = 0.5f * float4(erf7_0(peak_0.x), erf7_0(peak_0.y), erf7_0(peak_0.z), erf7_0(peak_0.w));
    return output_0;
}

float4 clip_distances_0(float2 position_1, float2 origin_1, float2 size_2)
{
    float2 tl_0 = position_1 - origin_1;
    float2 br_0 = origin_1 + size_2 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, Bounds_0 mask_0)
{
    return clip_distances_0(position_2, mask_0.origin_0, mask_0.size_0);
}

struct ShadowVarying_0
{
    float4 position_3 : SV_Position;
    nointerpolation uint shadow_id_0 : TEXCOORD0;
    float2 local_position_0 : TEXCOORD1;
    nointerpolation float4 color_1 : TEXCOORD2;
    nointerpolation float4 blur_shape_0 : TEXCOORD3;
    nointerpolation float4 blur_r1_0 : TEXCOORD4;
    nointerpolation float4 blur_exponent_0 : TEXCOORD5;
    nointerpolation float4 blur_scale_0 : TEXCOORD6;
};

ShadowVarying_0 shadow_vertex(VertexIndices_0 indices_0, out float4 clip_distance_0 : SV_ClipDistance)
{
    uint index_1 = instance_index_1(indices_0);
    Shadow_0 shadow_0 = load_shadow_0(index_1);
    ShadowVarying_0 output_1;
    output_1.shadow_id_0 = index_1;
    float2 _S16 = unit_vertex_0(indices_0.vertex_id_0) * shadow_0.bounds_1.size_0 + shadow_0.bounds_1.origin_0;
    output_1.local_position_0 = _S16;
    float2 position_4 = transform_position_0(_S16, shadow_0.transformation_0);
    output_1.position_3 = device_position_0(position_4);
    output_1.color_1 = hsla_to_rgba_0(shadow_0.color_0);
    PreparedBlurredRoundedRect_0 blur_0 = prepare_blurred_rounded_rect_0(shadow_0.shape_bounds_0.size_0, shadow_0.shape_corner_radii_0, shadow_0.blur_radius_0);
    output_1.blur_shape_0 = blur_0.shape_0;
    output_1.blur_r1_0 = blur_0.r1_0;
    output_1.blur_exponent_0 = blur_0.exponent_0;
    output_1.blur_scale_0 = blur_0.scale_0;
    clip_distance_0 = clip_distances_1(position_4, shadow_0.content_mask_0.bounds_0);
    return output_1;
}

CornerShapes_0 CornerShapes_x24init_0(uint top_left_2, uint top_right_2, uint bottom_right_2, uint bottom_left_2)
{
    CornerShapes_0 _S17;
    _S17.top_left_1 = top_left_2;
    _S17.top_right_1 = top_right_2;
    _S17.bottom_right_1 = bottom_right_2;
    _S17.bottom_left_1 = bottom_left_2;
    return _S17;
}

CornerShapes_0 corner_shapes_without_insets_0(CornerShapes_0 shapes_0)
{
    return CornerShapes_x24init_0((shapes_0.top_left_1) & 4095U, (shapes_0.top_right_1) & 4095U, (shapes_0.bottom_right_1) & 4095U, (shapes_0.bottom_left_1) & 4095U);
}

float pick_corner_radius_0(float2 center_to_point_0, Corners_0 corner_radii_3)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_3.top_left_0;
        }
        else
        {
            return corner_radii_3.bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_3.top_right_0;
        }
        else
        {
            return corner_radii_3.bottom_right_0;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, CornerShapes_0 shapes_1)
{
    uint _S18;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S18 = shapes_1.top_left_1;
        }
        else
        {
            _S18 = shapes_1.bottom_left_1;
        }
        return _S18;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S18 = shapes_1.top_right_1;
    }
    else
    {
        _S18 = shapes_1.bottom_right_1;
    }
    return _S18;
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

float shape_pow_0(float x_2, float e_0)
{
    float _S19;
    if(x_2 <= 0.0f)
    {
        _S19 = 0.0f;
    }
    else
    {
        _S19 = (exp2((e_0 * log2(x_2))));
    }
    return _S19;
}

float shaped_corner_piece_0(float2 q_0, float r_1, uint word_1, float2 inset_1)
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
    float _S20 = inset_1.x;
    float _S21 = inset_1.y;
    float start_0;
    float2 a_2;
    float2 b_2;
    if((_S20 > 0.0f) | (_S21 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S20 - _S21, - r_1, r_1);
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
        float2 b_3 = b_1 + normalize(float2(end_0, 1.0f - end_0)) * _S20;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * _S21;
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    float _S22 = a_2.x;
    float _S23 = b_2.x;
    float _S24 = _S22 - _S23;
    float _S25 = b_2.y;
    float _S26 = a_2.y;
    float _S27 = _S25 - _S26;
    float2 axes_0 = float2(_S24, _S27);
    if((_S24 <= 0.0f) | (_S27 <= 0.0f))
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
        a_2 = (float2(_S22, _S25) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S23, _S26)) / axes_0;
    }
    float2 _S28 = max(a_2, (float2)0.0f);
    float _S29 = _S28.x;
    float _S30 = _S28.y;
    float _S31 = max(_S29, _S30);
    if(_S31 <= 0.0f)
    {
        float _S32 = min(_S24, _S27);
        if(convex_0)
        {
            start_0 = - _S32;
        }
        else
        {
            start_0 = _S32;
        }
        return start_0;
    }
    float l_1 = _S31 * shape_pow_0(shape_pow_0(_S29 / _S31, n_0) + shape_pow_0(_S30 / _S31, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S33 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S29 / l_1, _S33), shape_pow_0(_S30 / l_1, _S33));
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

float shaped_quad_sdf_0(float2 pt_0, Bounds_0 bounds_2, Corners_0 corner_radii_4, CornerShapes_0 shapes_2)
{
    float2 half_size_0 = bounds_2.size_0 / 2.0f;
    float2 center_to_point_2 = pt_0 - (bounds_2.origin_0 + half_size_0);
    float corner_radius_1 = pick_corner_radius_0(center_to_point_2, corner_radii_4);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint word_2 = pick_corner_shape_0(center_to_point_2, shapes_2);
    if((word_2 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + corner_radius_1, corner_radius_1);
    }
    float2 inset_2 = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_2 - corner_to_point_0, corner_radius_1, word_2, inset_2));
}

PreparedBlurredRoundedRect_0 PreparedBlurredRoundedRect_x24init_0(float4 shape_1, float4 r1_1, float4 exponent_1, float4 scale_1)
{
    PreparedBlurredRoundedRect_0 _S34;
    _S34.shape_0 = shape_1;
    _S34.r1_0 = r1_1;
    _S34.exponent_0 = exponent_1;
    _S34.scale_0 = scale_1;
    return _S34;
}

Corners_0 Corners_x24init_0(float top_left_3, float top_right_3, float bottom_right_3, float bottom_left_3)
{
    Corners_0 _S35;
    _S35.top_left_0 = top_left_3;
    _S35.top_right_0 = top_right_3;
    _S35.bottom_right_0 = bottom_right_3;
    _S35.bottom_left_0 = bottom_left_3;
    return _S35;
}

float pick_corner_0(float2 center_to_point_3, float4 values_0)
{
    return pick_corner_radius_0(center_to_point_3, Corners_x24init_0(values_0.x, values_0.y, values_0.z, values_0.w));
}

float blurred_rounded_rect_0(float2 center_to_point_4, PreparedBlurredRoundedRect_0 prepared_0)
{
    float r1_2 = pick_corner_0(center_to_point_4, prepared_0.r1_0);
    float exponent_2 = pick_corner_0(center_to_point_4, prepared_0.exponent_0);
    float scale_2 = pick_corner_0(center_to_point_4, prepared_0.scale_0);
    float s_inv_1 = prepared_0.shape_0.z;
    float min_edge_0 = prepared_0.shape_0.w;
    float2 p0_0 = abs(center_to_point_4) - (prepared_0.shape_0.xy - r1_2);
    float2 _S36 = max(p0_0, (float2)0.0f);
    float d_pos_0;
    if(all(_S36 > 0.0f))
    {
        d_pos_0 = pow(pow(_S36.x, exponent_2) + pow(_S36.y, exponent_2), 1.0f / exponent_2);
    }
    else
    {
        d_pos_0 = _S36.x + _S36.y;
    }
    float d_1 = d_pos_0 + min(max(p0_0.x, p0_0.y), 0.0f) - r1_2;
    return scale_2 * (erf7_0(s_inv_1 * (min_edge_0 + d_1)) - erf7_0(s_inv_1 * d_1));
}

float content_mask_coverage_0(float2 position_5, Bounds_0 mask_1, Corners_0 radii_1, CornerShapes_0 shapes_3)
{
    if(((((radii_1.top_left_0) == 0.0f) & ((radii_1.top_right_0) == 0.0f)) & ((radii_1.bottom_right_0) == 0.0f)) & ((radii_1.bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_1, radii_1, shapes_3));
}

float content_mask_coverage_1(float2 position_6, ContentMask_0 mask_2)
{
    return content_mask_coverage_0(position_6, mask_2.bounds_0, mask_2.corner_radii_0, mask_2.corner_shapes_0);
}

float4 blend_color_0(float4 color_2, float coverage_0)
{
    float4 _S37 = color_2;
    _S37[3L] = _S37[3L] * coverage_0;
    return _S37;
}

float4 shadow_fragment(ShadowVarying_0 input_1) : SV_TARGET
{
    Shadow_0 shadow_1 = load_shadow_0(input_1.shadow_id_0);
    CornerShapes_0 element_shapes_0 = corner_shapes_without_insets_0(shadow_1.corner_shapes_1);
    float edge_0;
    if((shadow_1.inset_0) <= 1U)
    {
        float d_2 = shaped_quad_sdf_0(input_1.local_position_0, shadow_1.element_bounds_0, shadow_1.corner_radii_1, element_shapes_0);
        if((shadow_1.inset_0) == 1U)
        {
            edge_0 = - d_2;
        }
        else
        {
            edge_0 = d_2;
        }
        float edge_1 = saturate(0.5f + edge_0);
        if(edge_1 == 0.0f)
        {
            return float4(input_1.color_1.xyz, 0.0f);
        }
        edge_0 = edge_1;
    }
    else
    {
        edge_0 = 1.0f;
    }
    float alpha_0;
    if((shadow_1.blur_radius_0) == 0.0f)
    {
        alpha_0 = saturate(0.5f - shaped_quad_sdf_0(input_1.local_position_0, shadow_1.shape_bounds_0, shadow_1.shape_corner_radii_0, shadow_1.corner_shapes_1));
    }
    else
    {
        float2 center_to_point_5 = input_1.local_position_0 - (shadow_1.shape_bounds_0.origin_0 + shadow_1.shape_bounds_0.size_0 / 2.0f);
        if(((pick_corner_shape_0(center_to_point_5, shadow_1.corner_shapes_1)) & 4095U) == 0U)
        {
            alpha_0 = blurred_rounded_rect_0(center_to_point_5, PreparedBlurredRoundedRect_x24init_0(input_1.blur_shape_0, input_1.blur_r1_0, input_1.blur_exponent_0, input_1.blur_scale_0));
        }
        else
        {
            float d_3 = shaped_quad_sdf_0(input_1.local_position_0, shadow_1.shape_bounds_0, shadow_1.shape_corner_radii_0, shadow_1.corner_shapes_1);
            float s_inv_2 = input_1.blur_shape_0.z;
            alpha_0 = pick_corner_0(center_to_point_5, input_1.blur_scale_0) * (erf7_0(s_inv_2 * (input_1.blur_shape_0.w + d_3)) - erf7_0(s_inv_2 * d_3));
        }
    }
    if((shadow_1.inset_0) == 1U)
    {
        alpha_0 = 1.0f - alpha_0;
    }
    else
    {
    }
    return blend_color_0(input_1.color_1, edge_0 * alpha_0 * content_mask_coverage_1(input_1.position_3.xy, shadow_1.content_mask_0));
}
