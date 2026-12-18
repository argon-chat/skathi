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

struct VnLayer_0
{
    uint order_0;
    uint group_0;
    uint segment_start_0;
    uint segment_count_0;
    uint fill_rule_0;
    uint  pad_0[3L];
    float  color_matrix_0[20L];
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    uint  snapshot_0[2L];
    uint flags_0;
    float opacity_0;
    float  source_rect_0[4L];
    float  source_transform_0[8L];
};

StructuredBuffer<VnLayer_0 > layers_0 : register(t1);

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
SamplerState layer_sampler_0 : register(s1);

Texture2D<float4 > layer_source_0 : register(t0);

StructuredBuffer<uint4 > segments_0 : register(t9);

struct Hsla_0
{
    float h_0;
    float s_0;
    float l_0;
    float a_0;
};

struct LinearColorStop_0
{
    Hsla_0 color_0;
    float percentage_0;
};

struct Background_0
{
    uint tag_0;
    uint color_space_0;
    Hsla_0 solid_0;
    float gradient_angle_or_pattern_height_0;
    LinearColorStop_0  colors_0[8L];
    uint stop_count_0;
    uint flags_1;
    float  params_0[4L];
    float  tile_0[4L];
};

struct TransformationMatrix_0
{
    float2  rotation_scale_0[2L];
    float2 translation_0;
};

struct VnTextBackground_0
{
    Background_0 background_0;
    Bounds_0 bounds_2;
    TransformationMatrix_0 inverse_0;
    float scale_factor_0;
    float pad_1;
};

StructuredBuffer<VnTextBackground_0 > text_backgrounds_0 : register(t10);

Texture2D<float4 > mask_source_0 : register(t2);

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

VnLayer_0 load_vn_layer_0(uint index_0)
{
    return layers_0.Load(index_0);
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float4 device_position_0(float2 position_0)
{
    return float4(position_0 / globals_0.viewport_size_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct LayerVarying_0
{
    float4 position_1 : SV_Position;
    nointerpolation uint layer_id_0 : TEXCOORD0;
};

LayerVarying_0 vn_layer_vertex(VertexIndices_0 indices_0)
{
    LayerVarying_0 output_0;
    uint _S1 = instance_index_1(indices_0);
    output_0.layer_id_0 = _S1;
    VnLayer_0 _S2 = load_vn_layer_0(_S1);
    output_0.position_1 = device_position_0(_S2.bounds_1.origin_0 + unit_vertex_0(indices_0.vertex_id_0) * _S2.bounds_1.size_0);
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

float shape_pow_0(float x_0, float e_0)
{
    float _S4;
    if(x_0 <= 0.0f)
    {
        _S4 = 0.0f;
    }
    else
    {
        _S4 = (exp2((e_0 * log2(x_0))));
    }
    return _S4;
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
    float _S5 = inset_0.x;
    float _S6 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_1;
    if((_S5 > 0.0f) | (_S6 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_1 - 0.70710676908493042f);
        float d_0 = clamp(_S5 - _S6, - r_0, r_0);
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
        float2 b_2 = b_0 + normalize(float2(end_0, 1.0f - end_0)) * _S5;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * _S6;
        b_1 = b_2;
    }
    else
    {
        a_2 = a_1;
        b_1 = b_0;
    }
    float _S7 = a_2.x;
    float _S8 = b_1.x;
    float _S9 = _S7 - _S8;
    float _S10 = b_1.y;
    float _S11 = a_2.y;
    float _S12 = _S10 - _S11;
    float2 axes_0 = float2(_S9, _S12);
    if((_S9 <= 0.0f) | (_S12 <= 0.0f))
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

float shaped_quad_sdf_0(float2 pt_0, Bounds_0 bounds_3, Corners_0 corner_radii_2, CornerShapes_0 shapes_1)
{
    float2 half_size_0 = bounds_3.size_0 / 2.0f;
    float2 center_to_point_2 = pt_0 - (bounds_3.origin_0 + half_size_0);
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

float content_mask_coverage_0(float2 position_2, Bounds_0 mask_0, Corners_0 radii_0, CornerShapes_0 shapes_2)
{
    if(((((radii_0.top_left_0) == 0.0f) & ((radii_0.top_right_0) == 0.0f)) & ((radii_0.bottom_right_0) == 0.0f)) & ((radii_0.bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_2, mask_0, radii_0, shapes_2));
}

float4 sample_snapshot_0(Texture2D<float4 > source_0, float2 uv_0)
{
    return source_0.SampleLevel(layer_sampler_0, uv_0, 0.0f);
}

float4 snapshot_color_0(VnLayer_0 layer_0, float2 position_3, float mask_1)
{
    float2 local_0 = float2(dot(float2(layer_0.source_transform_0[int(0)], layer_0.source_transform_0[1L]), position_3) + layer_0.source_transform_0[2L], dot(float2(layer_0.source_transform_0[4L], layer_0.source_transform_0[5L]), position_3) + layer_0.source_transform_0[6L]) - float2(layer_0.source_rect_0[int(0)], layer_0.source_rect_0[1L]);
    float _S19 = local_0.x;
    float _S20 = local_0.y;
    return sample_snapshot_0(layer_source_0, local_0 / float2(layer_0.source_rect_0[2L], layer_0.source_rect_0[3L])) * (saturate(min(min(_S19, _S20), min(layer_0.source_rect_0[2L] - _S19, layer_0.source_rect_0[3L] - _S20)) + 0.5f) * mask_1 * layer_0.opacity_0);
}

float4 segment_record_0(uint start_1, uint index_1)
{
    return asfloat(segments_0.Load(start_1 + index_1));
}

float clip_coverage_0(float2 p_0, uint start_2, uint count_0, uint fill_rule_1)
{
    float nearest_0 = 3.00000000549775576e+38f;
    uint i_0 = 0U;
    int winding_0 = int(0);
    for(;;)
    {
        if(i_0 < count_0)
        {
        }
        else
        {
            break;
        }
        float4 segment_0 = segment_record_0(start_2, i_0);
        float2 a_3 = segment_0.xy;
        float2 b_3 = segment_0.zw;
        float _S21 = a_3.y;
        float _S22 = p_0.y;
        float _S23 = b_3.y;
        if((_S21 <= _S22) != (_S23 <= _S22))
        {
            float _S24 = a_3.x;
            int winding_1;
            if((p_0.x) < (_S24 + (_S22 - _S21) / (_S23 - _S21) * (b_3.x - _S24)))
            {
                if(_S23 > _S21)
                {
                    winding_1 = 1L;
                }
                else
                {
                    winding_1 = -1L;
                }
                winding_1 = winding_0 + winding_1;
            }
            else
            {
                winding_1 = winding_0;
            }
            winding_0 = winding_1;
        }
        float2 ab_0 = b_3 - a_3;
        float2 ap_0 = p_0 - a_3;
        float len2_0 = dot(ab_0, ab_0);
        float t_0;
        if(len2_0 > 0.0f)
        {
            t_0 = saturate(dot(ap_0, ab_0) / len2_0);
        }
        else
        {
            t_0 = 0.0f;
        }
        float2 q_1 = ap_0 - t_0 * ab_0;
        float _S25 = min(nearest_0, dot(q_1, q_1));
        uint i_1 = i_0 + 1U;
        nearest_0 = _S25;
        i_0 = i_1;
    }
    bool inside_0;
    if(fill_rule_1 == 1U)
    {
        inside_0 = (winding_0 & 1L) != int(0);
    }
    else
    {
        inside_0 = winding_0 != int(0);
    }
    float distance_1 = sqrt(nearest_0);
    if(inside_0)
    {
        nearest_0 = distance_1;
    }
    else
    {
        nearest_0 = - distance_1;
    }
    return saturate(0.5f + nearest_0);
}

VnTextBackground_0 load_vn_text_background_0(uint start_3, uint index_2)
{
    return text_backgrounds_0.Load(start_3 + index_2);
}

float2 transform_position_0(float2 local_1, TransformationMatrix_0 transform_0)
{
    return float2(dot(local_1, transform_0.rotation_scale_0[int(0)]), dot(local_1, transform_0.rotation_scale_0[1L])) + transform_0.translation_0;
}

float4 hsla_to_rgba_0(Hsla_0 hsla_0)
{
    float h_2 = hsla_0.h_0 * 6.0f;
    float c_0 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    float x_1 = c_0 * (1.0f - abs(fmod(h_2, 2.0f) - 1.0f));
    float m_0 = hsla_0.l_0 - c_0 / 2.0f;
    float r_1;
    float g_0;
    float b_4;
    if((h_2 >= 0.0f) & (h_2 < 1.0f))
    {
        r_1 = c_0;
        g_0 = x_1;
        b_4 = 0.0f;
    }
    else
    {
        if((h_2 >= 1.0f) & (h_2 < 2.0f))
        {
            r_1 = x_1;
            g_0 = c_0;
            b_4 = 0.0f;
        }
        else
        {
            if((h_2 >= 2.0f) & (h_2 < 3.0f))
            {
                r_1 = 0.0f;
                g_0 = c_0;
                b_4 = x_1;
            }
            else
            {
                if((h_2 >= 3.0f) & (h_2 < 4.0f))
                {
                    r_1 = 0.0f;
                    g_0 = x_1;
                    b_4 = c_0;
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
                    float _S26 = g_0;
                    g_0 = 0.0f;
                    b_4 = _S26;
                }
            }
        }
    }
    float4 rgba_0;
    rgba_0[int(0)] = r_1 + m_0;
    rgba_0[1L] = g_0 + m_0;
    rgba_0[2L] = b_4 + m_0;
    rgba_0[3L] = hsla_0.a_0;
    return rgba_0;
}

float gradient_corner_angle_0(uint corner_0, float2 size_1)
{
    float a_4 = degrees(atan2(size_1.x, size_1.y));
    if(corner_0 == 0U)
    {
        return a_4;
    }
    if(corner_0 == 1U)
    {
        return 180.0f - a_4;
    }
    if(corner_0 == 2U)
    {
        return 180.0f + a_4;
    }
    return 360.0f - a_4;
}

float2 gradient_center_0(Background_0 background_1, Bounds_0 box_0)
{
    float2 c_1 = float2(background_1.params_0[int(0)], background_1.params_0[1L]);
    float2 _S27;
    if(((background_1.flags_1) & 32U) != 0U)
    {
        _S27 = c_1;
    }
    else
    {
        _S27 = c_1 * box_0.size_0;
    }
    return box_0.origin_0 + _S27;
}

float2 radial_radii_0(Background_0 background_2, float2 center_0, Bounds_0 bounds_4)
{
    float2 corner_1;
    if((background_2.params_0[2L]) >= 0.0f)
    {
        float2 r_2 = float2(background_2.params_0[2L], background_2.params_0[3L]);
        if(((background_2.flags_1) & 64U) != 0U)
        {
            corner_1 = r_2;
        }
        else
        {
            corner_1 = r_2 * bounds_4.size_0;
        }
        return corner_1;
    }
    uint keyword_0 = uint(- background_2.params_0[2L] + 0.5f);
    bool ellipse_0 = (background_2.params_0[3L]) > 0.5f;
    float2 to_start_0 = abs(center_0 - bounds_4.origin_0);
    float2 to_end_0 = abs(bounds_4.origin_0 + bounds_4.size_0 - center_0);
    float2 _S28 = min(to_start_0, to_end_0);
    float2 _S29 = max(to_start_0, to_end_0);
    if(keyword_0 == 1U)
    {
        if(ellipse_0)
        {
            corner_1 = _S28;
        }
        else
        {
            corner_1 = (float2)min(_S28.x, _S28.y);
        }
        return corner_1;
    }
    if(keyword_0 == 2U)
    {
        if(ellipse_0)
        {
            corner_1 = _S29;
        }
        else
        {
            corner_1 = (float2)max(_S29.x, _S29.y);
        }
        return corner_1;
    }
    bool _S30 = keyword_0 == 3U;
    if(_S30)
    {
        corner_1 = _S28;
    }
    else
    {
        corner_1 = _S29;
    }
    if(!ellipse_0)
    {
        return (float2)length(corner_1);
    }
    float2 _S31;
    if(_S30)
    {
        _S31 = _S28;
    }
    else
    {
        _S31 = _S29;
    }
    float2 _S32 = max(_S31, (float2)9.99999997475242708e-07f);
    return _S32 * sqrt(dot(corner_1 / _S32, corner_1 / _S32));
}

LinearColorStop_0 load_gradient_stop_0(uint paint_id_0, Background_0 background_3, uint index_3)
{
    return text_backgrounds_0[paint_id_0].background_0.colors_0[index_3];
}

float gradient_stop_position_0(uint paint_id_1, Background_0 background_4, uint i_2, float line_length_0)
{
    LinearColorStop_0 _S33 = load_gradient_stop_0(paint_id_1, background_4, i_2);
    float p_1;
    if(((background_4.flags_1) & (1U << (16U + i_2))) != 0U)
    {
        if(line_length_0 > 9.99999997475242708e-07f)
        {
            p_1 = _S33.percentage_0 / line_length_0;
        }
        else
        {
            p_1 = 0.0f;
        }
    }
    else
    {
        if(((background_4.flags_1) & (1U << (24U + i_2))) != 0U)
        {
            uint bits_0 = asuint(_S33.percentage_0);
            float px_0 = (f16tof32((bits_0)));
            float _S34 = (f16tof32((bits_0 >> 16L)));
            if(line_length_0 > 9.99999997475242708e-07f)
            {
                p_1 = px_0 / line_length_0;
            }
            else
            {
                p_1 = 0.0f;
            }
            p_1 = _S34 + p_1;
        }
        else
        {
            p_1 = _S33.percentage_0;
        }
    }
    return p_1;
}

float3 srgb_to_linear_0(float3 color_1)
{
    return lerp(color_1 / 12.920000076293945f, pow((color_1 + 0.054999999701976776f) / 1.0549999475479126f, (float3)2.4000000953674316f), step((float3)0.040449999272823334f, color_1));
}

float4 srgb_to_oklab_0(float4 color_2)
{
    float4 _S35 = float4(srgb_to_linear_0(color_2.xyz), color_2.w);
    float _S36 = _S35.x;
    float _S37 = _S35.y;
    float _S38 = _S35.z;
    float l_2 = pow(0.41222146153450012f * _S36 + 0.53633254766464233f * _S37 + 0.051445994526147842f * _S38, 0.3333333432674408f);
    float m_1 = pow(0.21190349757671356f * _S36 + 0.68069952726364136f * _S37 + 0.10739696025848389f * _S38, 0.3333333432674408f);
    float s_2 = pow(0.088302463293075562f * _S36 + 0.28171885013580322f * _S37 + 0.6299787163734436f * _S38, 0.3333333432674408f);
    return float4(0.21045425534248352f * l_2 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_2, 1.9779984951019287f * l_2 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_2, 0.025904037058353424f * l_2 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_2, _S35.w);
}

float4 gradient_stop_color_0(uint paint_id_2, Background_0 background_5, uint i_3)
{
    LinearColorStop_0 _S39 = load_gradient_stop_0(paint_id_2, background_5, i_3);
    if((background_5.color_space_0) >= 2U)
    {
        return float4(_S39.color_0.h_0, _S39.color_0.s_0, _S39.color_0.l_0, _S39.color_0.a_0);
    }
    float4 c_2 = hsla_to_rgba_0(_S39.color_0);
    float4 c_3;
    if((background_5.color_space_0) == 1U)
    {
        c_3 = srgb_to_oklab_0(c_2);
    }
    else
    {
        c_3 = c_2;
    }
    return c_3;
}

float css_borrow_0(float a_5, float b_5)
{
    if(a_5 > -9.99999998050644787e+18f)
    {
        return a_5;
    }
    if(b_5 > -9.99999998050644787e+18f)
    {
        return b_5;
    }
    return 0.0f;
}

float3 css_from_ok_0(float3 lab_0)
{
    float3 v_0 = (float3)lab_0.x + lab_0.y * float3(0.39633777737617493f, -0.10556135326623917f, -0.089484177529811859f) + lab_0.z * float3(0.21580375730991364f, -0.063854172825813293f, -1.2914855480194092f);
    float3 lms_0 = v_0 * v_0 * v_0;
    return float3(dot(lms_0, float3(4.0767416954040527f, -3.3077116012573242f, 0.23096993565559387f)), dot(lms_0, float3(-1.2684379816055298f, 2.6097574234008789f, -0.34131941199302673f)), dot(lms_0, float3(-0.0041960901580750942f, -0.70341861248016357f, 1.7076146602630615f)));
}

float css_lab_inverse_0(float v_1)
{
    if(v_1 > 0.20689655840396881f)
    {
        return v_1 * v_1 * v_1;
    }
    return (116.0f * v_1 - 16.0f) * 0.0011070565087720752f;
}

float3 css_to_ok_0(float3 rgb_0)
{
    float3 lms_1 = float3(dot(rgb_0, float3(0.41222146153450012f, 0.53633254766464233f, 0.051445990800857544f)), dot(rgb_0, float3(0.21190349757671356f, 0.68069952726364136f, 0.10739696025848389f)), dot(rgb_0, float3(0.088302463293075562f, 0.28171885013580322f, 0.6299787163734436f)));
    float3 v_2 = float3(sign(lms_1)) * pow(abs(lms_1), (float3)0.3333333432674408f);
    return float3(dot(v_2, float3(0.21045425534248352f, 0.79361778497695923f, -0.0040720500983297825f)), dot(v_2, float3(1.9779984951019287f, -2.4285922050476074f, 0.45059370994567871f)), dot(v_2, float3(0.025904040783643723f, 0.7827717661857605f, -0.80867576599121094f)));
}

float3 css_gamut_0(float3 rgb_1)
{
    float3 clipped_0 = saturate(rgb_1);
    if(all(rgb_1 == clipped_0))
    {
        return clipped_0;
    }
    float3 lab_1 = css_to_ok_0(rgb_1);
    float _S40 = lab_1.x;
    if(_S40 >= 1.0f)
    {
        return (float3)1.0f;
    }
    if(_S40 <= 0.0f)
    {
        return (float3)0.0f;
    }
    if((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f)
    {
        return clipped_0;
    }
    float2 _S41 = lab_1.yz;
    float hi_0 = length(_S41);
    float2 _S42 = _S41 / max(hi_0, 9.99999993922529029e-09f);
    float hi_1 = hi_0;
    float lo_0 = 0.0f;
    bool inside_1 = true;
    float3 clipped_1 = clipped_0;
    uint j_0 = 0U;
    for(;;)
    {
        if(j_0 < 32U)
        {
        }
        else
        {
            break;
        }
        if((hi_1 - lo_0) <= 9.9999997473787516e-05f)
        {
            break;
        }
        float mid_0 = (lo_0 + hi_1) * 0.5f;
        float3 candidate_0 = float3(_S40, _S42 * mid_0);
        float3 test_rgb_0 = css_from_ok_0(candidate_0);
        float3 _S43 = saturate(test_rgb_0);
        if(inside_1 & (all(test_rgb_0 == _S43)))
        {
            lo_0 = mid_0;
            j_0 = j_0 + 1U;
            continue;
        }
        float delta_0 = distance(css_to_ok_0(_S43), candidate_0);
        float hi_2;
        float lo_1;
        bool inside_2;
        if(delta_0 < 0.019999999552965164f)
        {
            if((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f)
            {
                clipped_1 = _S43;
                break;
            }
            hi_2 = hi_1;
            lo_1 = mid_0;
            inside_2 = false;
        }
        else
        {
            hi_2 = mid_0;
            lo_1 = lo_0;
            inside_2 = inside_1;
        }
        hi_1 = hi_2;
        lo_0 = lo_1;
        inside_1 = inside_2;
        clipped_1 = _S43;
        j_0 = j_0 + 1U;
    }
    return clipped_1;
}

float3 linear_to_srgb_0(float3 color_3)
{
    return lerp(color_3 * 12.920000076293945f, 1.0549999475479126f * pow(abs(color_3), (float3)0.4166666567325592f) - 0.054999999701976776f, step((float3)0.0031308000907301903f, color_3));
}

float3 css_rgb_0(float3 value_0, uint space_0)
{
    if(space_0 >= 8U)
    {
        float3 _S44 = (float3)1.0f;
        float3 hue_0 = saturate(abs(frac((float3)(value_0.z / 360.0f) + float3(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * 6.0f - (float3)3.0f) - _S44);
        float x_2 = 0.0099999997764825821f * value_0.x;
        float y_0 = 0.0099999997764825821f * value_0.y;
        if(space_0 == 8U)
        {
            return (float3)y_0 + (hue_0 * 2.0f - _S44) * (x_2 * min(y_0, 1.0f - y_0));
        }
        float _S45 = x_2 + y_0;
        if(_S45 >= 1.0f)
        {
            return (float3)(x_2 / _S45);
        }
        return hue_0 * (1.0f - x_2 - y_0) + (float3)x_2;
    }
    float3 v_3;
    if(space_0 >= 6U)
    {
        float h_3 = value_0.z * 0.01745329238474369f;
        float _S46 = value_0.y;
        v_3 = float3(value_0.x, _S46 * cos(h_3), _S46 * sin(h_3));
    }
    else
    {
        v_3 = value_0;
    }
    float3 rgb_2;
    if(space_0 == 2U)
    {
        rgb_2 = float3(sign(v_3)) * srgb_to_linear_0(abs(v_3));
    }
    else
    {
        if((space_0 == 4U) | (space_0 == 6U))
        {
            rgb_2 = css_from_ok_0(v_3);
        }
        else
        {
            if((space_0 == 5U) | (space_0 == 7U))
            {
                float fy_0 = (v_3.x + 16.0f) / 116.0f;
                float3 xyz_0 = float3(css_lab_inverse_0(fy_0 + v_3.y / 500.0f) * 0.96429568529129028f, css_lab_inverse_0(fy_0), css_lab_inverse_0(fy_0 - v_3.z / 200.0f) * 0.82510459423065186f);
                rgb_2 = float3(dot(xyz_0, float3(3.1341359615325928f, -1.6173859834671021f, -0.49066221714019775f)), dot(xyz_0, float3(-0.97879546880722046f, 1.9162544012069702f, 0.033442869782447815f)), dot(xyz_0, float3(0.071955390274524689f, -0.22897675633430481f, 1.4053860902786255f)));
            }
            else
            {
                rgb_2 = v_3;
            }
        }
    }
    return linear_to_srgb_0(css_gamut_0(rgb_2));
}

float4 css_pair_0(float4 left_0, float4 right_0, float t_1, uint space_1, uint method_0)
{
    float _S47 = left_0.x;
    float _S48 = right_0.x;
    float _S49 = css_borrow_0(_S47, _S48);
    float _S50 = left_0.y;
    float _S51 = right_0.y;
    float _S52 = css_borrow_0(_S50, _S51);
    float _S53 = left_0.z;
    float _S54 = right_0.z;
    float _S55 = css_borrow_0(_S53, _S54);
    float _S56 = left_0.w;
    float _S57 = right_0.w;
    float _S58 = css_borrow_0(_S56, _S57);
    float _S59 = css_borrow_0(_S48, _S47);
    float _S60 = css_borrow_0(_S51, _S50);
    float _S61 = css_borrow_0(_S54, _S53);
    float _S62 = css_borrow_0(_S57, _S56);
    float alpha_0 = lerp(_S58, _S62, t_1);
    if(alpha_0 <= 0.0f)
    {
        return (float4)0.0f;
    }
    float3 v_4 = lerp(float3(_S49, _S52, _S55) * _S58, float3(_S59, _S60, _S61) * _S62, (float3)t_1) / alpha_0;
    if((space_1 >= 6U) & ((_S53 > -9.99999998050644787e+18f) | (_S54 > -9.99999998050644787e+18f)))
    {
        float d_1 = _S61 - _S55;
        bool _S63 = method_0 == 0U;
        bool _S64 = method_0 == 1U;
        bool _S65 = d_1 > 0.0f;
        float d_2;
        if(((_S63 & (d_1 > 180.0f)) | ((_S64 & _S65) & (d_1 < 180.0f))) | ((method_0 == 3U) & _S65))
        {
            d_2 = d_1 - 360.0f;
        }
        else
        {
            if(((_S63 & (d_1 < -180.0f)) | ((_S64 & (d_1 > -180.0f)) & (d_1 <= 0.0f))) | ((method_0 == 2U) & (d_1 < 0.0f)))
            {
                d_2 = d_1 + 360.0f;
            }
            else
            {
                d_2 = d_1;
            }
        }
        v_4[2L] = _S55 + t_1 * d_2;
    }
    if(space_1 >= 2U)
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return float4(v_4, alpha_0);
}

float4 oklab_to_srgb_0(float4 color_4)
{
    float _S66 = color_4.x;
    float _S67 = color_4.y;
    float _S68 = color_4.z;
    float l_3 = _S66 + 0.39633777737617493f * _S67 + 0.21580375730991364f * _S68;
    float m_2 = _S66 - 0.10556134581565857f * _S67 - 0.063854172825813293f * _S68;
    float s_3 = _S66 - 0.089484177529811859f * _S67 - 1.2914855480194092f * _S68;
    float l_4 = l_3 * l_3 * l_3;
    float m_3 = m_2 * m_2 * m_2;
    float s_4 = s_3 * s_3 * s_3;
    return float4(linear_to_srgb_0(float3(4.0767416954040527f * l_4 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_4, -1.2684379816055298f * l_4 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_4, -0.0041960864327847958f * l_4 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_4)), color_4.w);
}

float4 gradient_ramp_0(uint paint_id_3, Background_0 background_6, float t_2, float line_length_1)
{
    uint _S69 = min(background_6.stop_count_0, 8U);
    if(_S69 == 0U)
    {
        return float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    float first_0 = gradient_stop_position_0(paint_id_3, background_6, 0U, line_length_1);
    float _S70;
    if(((background_6.flags_1) & 1U) != 0U)
    {
        float span_0 = gradient_stop_position_0(paint_id_3, background_6, _S69 - 1U, line_length_1) - first_0;
        if(span_0 > 9.99999997475242708e-07f)
        {
            _S70 = first_0 + frac((t_2 - first_0) / span_0) * span_0;
        }
        else
        {
            _S70 = t_2;
        }
    }
    else
    {
        _S70 = t_2;
    }
    uint _S71 = min(1U, _S69 - 1U);
    float prev_0;
    float local_2;
    float local_3;
    uint start_4;
    uint low_0;
    uint high_0;
    if(((background_6.flags_1) & 16384U) != 0U)
    {
        start_4 = 0U;
        prev_0 = first_0;
        low_0 = 0U;
        high_0 = _S71;
        local_2 = 0.0f;
        uint j_1 = 1U;
        for(;;)
        {
            if(j_1 < 8U)
            {
            }
            else
            {
                local_3 = local_2;
                break;
            }
            if(j_1 >= _S69)
            {
                local_3 = local_2;
                break;
            }
            if((load_gradient_stop_0(paint_id_3, background_6, j_1).color_0.h_0) < -1.50000003006131601e+20f)
            {
                local_3 = local_2;
                uint _S72 = j_1 + 1U;
                local_2 = local_3;
                j_1 = _S72;
                continue;
            }
            float end_pos_0 = gradient_stop_position_0(paint_id_3, background_6, j_1, line_length_1);
            float _S73 = _S70 + 9.99999997475242708e-07f;
            if(_S73 >= end_pos_0)
            {
                local_3 = 1.0f;
            }
            else
            {
                if(_S70 > prev_0)
                {
                    float _S74 = end_pos_0 - prev_0;
                    float local_4 = (_S70 - prev_0) / _S74;
                    if(j_1 > (start_4 + 1U))
                    {
                        float hint_0 = (gradient_stop_position_0(paint_id_3, background_6, j_1 - 1U, line_length_1) - prev_0) / _S74;
                        if(hint_0 <= 0.0f)
                        {
                            local_3 = 1.0f;
                        }
                        else
                        {
                            if(hint_0 >= 1.0f)
                            {
                                local_3 = 0.0f;
                            }
                            else
                            {
                                local_3 = pow(local_4, -1.0f / log2(hint_0));
                            }
                        }
                    }
                    else
                    {
                        local_3 = local_4;
                    }
                }
                else
                {
                    local_3 = 0.0f;
                }
            }
            if(_S73 < end_pos_0)
            {
                low_0 = start_4;
                high_0 = j_1;
                break;
            }
            uint _S75 = start_4;
            start_4 = j_1;
            prev_0 = end_pos_0;
            low_0 = _S75;
            high_0 = j_1;
            uint _S72 = j_1 + 1U;
            local_2 = local_3;
            j_1 = _S72;
        }
    }
    else
    {
        prev_0 = first_0;
        start_4 = 0U;
        low_0 = _S71;
        local_2 = 0.0f;
        high_0 = 1U;
        for(;;)
        {
            if(high_0 < 8U)
            {
            }
            else
            {
                break;
            }
            if((high_0 >= _S69) | ((_S70 + 9.99999997475242708e-07f) < prev_0))
            {
                break;
            }
            float pos_0 = gradient_stop_position_0(paint_id_3, background_6, high_0, line_length_1);
            uint _S76 = high_0 - 1U;
            if(pos_0 > (prev_0 + 9.99999997475242708e-07f))
            {
                local_2 = saturate((_S70 - prev_0) / (pos_0 - prev_0));
            }
            else
            {
                local_2 = 1.0f;
            }
            uint _S77 = high_0 + 1U;
            prev_0 = pos_0;
            start_4 = _S76;
            low_0 = high_0;
            high_0 = _S77;
        }
        uint _S78 = low_0;
        low_0 = start_4;
        high_0 = _S78;
        local_3 = local_2;
    }
    float4 color_5 = css_pair_0(gradient_stop_color_0(paint_id_3, background_6, low_0), gradient_stop_color_0(paint_id_3, background_6, high_0), local_3, background_6.color_space_0, ((background_6.flags_1) >> 12U) & 3U);
    if((background_6.color_space_0) == 1U)
    {
        return oklab_to_srgb_0(color_5);
    }
    return color_5;
}

float4 gradient_dither_0(float4 color_6, float2 position_4)
{
    float4 _S79 = color_6;
    if((color_6.w) <= 0.0f)
    {
        return _S79;
    }
    float2 seed_0 = position_4 * 0.6180340051651001f;
    float tri_0 = frac(sin(dot(seed_0, float2(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + frac(sin(dot(seed_0, float2(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    _S79.xyz = _S79.xyz + tri_0 * 2.0f / 255.0f;
    _S79[3L] = _S79[3L] + tri_0 * 3.0f / 255.0f;
    return _S79;
}

float4 gradient_color_0(uint paint_id_4, Background_0 background_7, float2 position_5, Bounds_0 bounds_5, float4 solid_color_0)
{
    float4 _S80 = solid_color_0;
    Bounds_0 box_1 = bounds_5;
    float2 _S81;
    if(((background_7.flags_1) & 2U) != 0U)
    {
        float2 tile_size_0 = float2(background_7.tile_0[int(0)], background_7.tile_0[1L]);
        if(((background_7.flags_1) & 128U) != 0U)
        {
            tile_size_0[int(0)] = tile_size_0[int(0)] * bounds_5.size_0.x;
        }
        if(((background_7.flags_1) & 256U) != 0U)
        {
            tile_size_0[1L] = tile_size_0[1L] * bounds_5.size_0.y;
        }
        tile_size_0 = max(tile_size_0, (float2)0.0010000000474974513f);
        float2 tile_offset_0 = float2(background_7.tile_0[2L], background_7.tile_0[3L]);
        if(((background_7.flags_1) & 512U) != 0U)
        {
            tile_offset_0[int(0)] = tile_offset_0[int(0)] * (bounds_5.size_0.x - tile_size_0.x);
        }
        if(((background_7.flags_1) & 1024U) != 0U)
        {
            tile_offset_0[1L] = tile_offset_0[1L] * (bounds_5.size_0.y - tile_size_0.y);
        }
        float2 relative_0 = position_5 - bounds_5.origin_0 - tile_offset_0;
        float _S82 = relative_0.x;
        float _S83 = relative_0.y;
        if(((((background_7.flags_1) & 8U) != 0U) & ((_S82 < 0.0f) | (_S82 >= (tile_size_0.x)))) | ((((background_7.flags_1) & 16U) != 0U) & ((_S83 < 0.0f) | (_S83 >= (tile_size_0.y)))))
        {
            return float4(0.0f, 0.0f, 0.0f, 0.0f);
        }
        float2 _S84 = bounds_5.origin_0 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        box_1.size_0 = tile_size_0;
        _S81 = _S84;
    }
    else
    {
        _S81 = position_5;
    }
    float t_3;
    float line_length_2;
    switch(background_7.tag_0)
    {
    default:
        {
            return _S80;
        }
    case 1U:
        {
            if(((background_7.flags_1) & 4U) != 0U)
            {
                t_3 = gradient_corner_angle_0(uint(background_7.gradient_angle_or_pattern_height_0), box_1.size_0);
            }
            else
            {
                t_3 = background_7.gradient_angle_or_pattern_height_0;
            }
            float radians_0 = fmod(t_3, 360.0f) * 0.01745329238474369f;
            float _S85 = sin(radians_0);
            float _S86 = cos(radians_0);
            float line_length_3 = abs(box_1.size_0.x * _S85) + abs(box_1.size_0.y * _S86);
            t_3 = dot(_S81 - (box_1.origin_0 + box_1.size_0 * 0.5f), float2(_S85, - _S86)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
            break;
        }
    case 4U:
        {
            float2 center_1 = gradient_center_0(background_7, box_1);
            float2 _S87 = max(radial_radii_0(background_7, center_1, box_1), (float2)9.99999997475242708e-07f);
            float _S88 = max(_S87.x, _S87.y);
            t_3 = length((_S81 - center_1) / _S87);
            line_length_2 = _S88;
            break;
        }
    case 5U:
        {
            float2 spoke_0 = _S81 - gradient_center_0(background_7, box_1);
            t_3 = frac((atan2(spoke_0.x, - spoke_0.y) - background_7.gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
            break;
        }
    case 2U:
        {
            float pattern_width_0 = background_7.gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            float pattern_height_0 = pattern_width_0 + fmod(background_7.gradient_angle_or_pattern_height_0, 65535.0f) / 255.0f;
            float _S89 = sin(0.78539818525314331f);
            float pattern_period_0 = pattern_height_0 * _S89;
            float pattern_0 = fmod(dot(_S81 - bounds_5.origin_0, float2(cos(0.78539818525314331f), _S89)), pattern_period_0);
            _S80[3L] = _S80[3L] * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S80;
        }
    case 3U:
        {
            float2 relative_position_0 = _S81 - bounds_5.origin_0;
            _S80[3L] = _S80[3L] * saturate(fmod(floor(relative_position_0.x / background_7.gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_7.gradient_angle_or_pattern_height_0), 2.0f));
            return _S80;
        }
    }
    return gradient_dither_0(gradient_ramp_0(paint_id_4, background_7, t_3, line_length_2), _S81);
}

float mask_texel_0(uint base_0, uint index_4)
{
    uint4 packed_0 = segments_0.Load(base_0 + index_4 / 16U);
    uint lane_0 = index_4 / 4U % 4U;
    uint bits_1;
    if(lane_0 == 0U)
    {
        bits_1 = packed_0.x;
    }
    else
    {
        if(lane_0 == 1U)
        {
            bits_1 = packed_0.y;
        }
        else
        {
            if(lane_0 == 2U)
            {
                bits_1 = packed_0.z;
            }
            else
            {
                bits_1 = packed_0.w;
            }
        }
    }
    return float((bits_1 >> (index_4 % 4U * 8U)) & 255U) / 255.0f;
}

float mask_image_0(uint base_1, float4 info_0, uint flags_2, float2 uv_1, float2 fit_0)
{
    float _S90 = uv_1.x;
    float _S91 = uv_1.y;
    if((((flags_2 & 64U) == 0U) & ((_S90 < 0.0f) | (_S90 >= 1.0f))) | (((flags_2 & 128U) == 0U) & ((_S91 < 0.0f) | (_S91 >= 1.0f))))
    {
        return 0.0f;
    }
    float2 sample_uv_0 = (frac(uv_1) - 0.5f) * fit_0 + 0.5f;
    if((any(sample_uv_0 < 0.0f)) | (any(sample_uv_0 >= 1.0f)))
    {
        return 0.0f;
    }
    float2 _S92 = info_0.yz;
    float2 q_2 = clamp(sample_uv_0 * _S92 - 0.5f, (float2)0.0f, _S92 - 1.0f);
    uint stride_0 = uint(info_0.y);
    float _S93 = q_2.y;
    uint _S94 = uint(_S93);
    uint _S95 = _S94 * stride_0;
    float _S96 = q_2.x;
    uint _S97 = uint(_S96);
    uint a_6 = _S95 + _S97;
    uint b_6 = min(_S97 + 1U, stride_0 - 1U) + _S95;
    uint dy_0;
    if((_S94 + 1U) < uint(info_0.z))
    {
        dy_0 = stride_0;
    }
    else
    {
        dy_0 = 0U;
    }
    float _S98 = frac(_S96);
    return lerp(lerp(mask_texel_0(base_1, a_6), mask_texel_0(base_1, b_6), _S98), lerp(mask_texel_0(base_1, a_6 + dy_0), mask_texel_0(base_1, b_6 + dy_0), _S98), frac(_S93));
}

float mask_box_coverage_0(float2 position_6, Hsla_0 rect_0, float4 radii_1, float scale_0)
{
    float2 lo_2 = float2(rect_0.h_0, rect_0.s_0);
    float2 hi_3 = float2(rect_0.l_0, rect_0.a_0);
    float2 q_3 = position_6 - (lo_2 + hi_3) * 0.5f;
    float radius_0;
    if((q_3.y) < 0.0f)
    {
        if((q_3.x) < 0.0f)
        {
            radius_0 = radii_1.x;
        }
        else
        {
            radius_0 = radii_1.y;
        }
    }
    else
    {
        if((q_3.x) < 0.0f)
        {
            radius_0 = radii_1.w;
        }
        else
        {
            radius_0 = radii_1.z;
        }
    }
    float2 edge_0 = abs(q_3) - (hi_3 - lo_2) * 0.5f + radius_0;
    return saturate(0.5f + (radius_0 - length(max(edge_0, (float2)0.0f)) - min(max(edge_0.x, edge_0.y), 0.0f)) * scale_0);
}

float compose_mask_0(float dst_0, float src_0, uint flags_3)
{
    if((flags_3 & 256U) != 0U)
    {
        return dst_0 * (1.0f - src_0);
    }
    uint op_0 = flags_3 & 3U;
    if(op_0 == 1U)
    {
        return src_0 * (1.0f - dst_0);
    }
    if(op_0 == 2U)
    {
        return src_0 * dst_0;
    }
    if(op_0 == 3U)
    {
        return src_0 * (1.0f - dst_0) + dst_0 * (1.0f - src_0);
    }
    return src_0 + dst_0 * (1.0f - src_0);
}

void apply_backgrounds_0(VnLayer_0 layer_1, float2 p_2, inout float4 color_7, inout float coverage_0)
{
    bool mask_stack_0 = ((layer_1.flags_0) & 8U) != 0U;
    uint _S99 = layer_1.segment_start_0 + layer_1.segment_count_0;
    float4 fill_0 = (float4)0.0f;
    float band_0 = 0.0f;
    float dst_1 = 0.0f;
    uint i_4 = 0U;
    for(;;)
    {
        if(i_4 < (layer_1.pad_0[2L]))
        {
        }
        else
        {
            break;
        }
        VnTextBackground_0 text_0 = load_vn_text_background_0(layer_1.pad_0[1L], i_4);
        float2 local_5 = transform_position_0(p_2, text_0.inverse_0) / text_0.scale_factor_0;
        float4 paint_0 = gradient_color_0(layer_1.pad_0[1L] + i_4, text_0.background_0, local_5, text_0.bounds_2, hsla_to_rgba_0(text_0.background_0.solid_0));
        if(!mask_stack_0)
        {
            float _S100 = paint_0.w;
            fill_0 = float4(paint_0.xyz * _S100, _S100) + fill_0 * (1.0f - _S100);
            i_4 = i_4 + 1U;
            continue;
        }
        uint _S101 = i_4 * 2U;
        float4 info_1 = segment_record_0(_S99, _S101);
        uint flags_4 = uint(info_1.x);
        float src_1 = paint_0.w;
        float src_2;
        if((flags_4 & 32U) != 0U)
        {
            src_2 = mask_image_0(_S99 + uint(info_1.w), info_1, flags_4, (local_5 - text_0.bounds_2.origin_0) / max(text_0.bounds_2.size_0, (float2)9.99999997475242708e-07f), float2(text_0.background_0.tile_0[int(0)], text_0.background_0.tile_0[1L]));
        }
        else
        {
            if((text_0.background_0.stop_count_0) == 0U)
            {
                src_2 = 0.0f;
            }
            else
            {
                if((flags_4 & 4U) != 0U)
                {
                    src_2 = src_1 * dot(paint_0.xyz, float3(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f));
                }
                else
                {
                    src_2 = src_1;
                }
            }
        }
        float src_3 = saturate(src_2);
        float band_1 = src_3 + band_0 * (1.0f - src_3);
        if((flags_4 & 8U) != 0U)
        {
            band_0 = band_1;
            i_4 = i_4 + 1U;
            continue;
        }
        float src_4;
        if((flags_4 & 16U) != 0U)
        {
            src_4 = band_1 * mask_box_coverage_0(local_5, text_0.background_0.solid_0, segment_record_0(_S99, _S101 + 1U), text_0.scale_factor_0);
        }
        else
        {
            src_4 = band_1;
        }
        float _S102 = compose_mask_0(dst_1, src_4, flags_4);
        band_0 = 0.0f;
        dst_1 = _S102;
        i_4 = i_4 + 1U;
    }
    if(mask_stack_0)
    {
        coverage_0 = coverage_0 * dst_1;
    }
    else
    {
        color_7 = fill_0 * color_7.w;
    }
    return;
}

float4 matrix_row_0(VnLayer_0 layer_2, uint i_5)
{
    return float4(layer_2.color_matrix_0[i_5], layer_2.color_matrix_0[i_5 + 1U], layer_2.color_matrix_0[i_5 + 2U], layer_2.color_matrix_0[i_5 + 3U]);
}

float4 filter_color_0(VnLayer_0 layer_3, float4 color_8)
{
    float4 straight_0;
    float _S103 = color_8.w;
    float4 _S104;
    if(_S103 > 0.0f)
    {
        _S104 = float4(color_8.xyz / _S103, _S103);
    }
    else
    {
        _S104 = (float4)0.0f;
    }
    straight_0 = _S104;
    bool _S105 = (layer_3.pad_0[int(0)]) == 1U;
    if(_S105)
    {
        straight_0.xyz = float3(sign(straight_0.xyz)) * srgb_to_linear_0(abs(straight_0.xyz));
    }
    float4 filtered_0 = saturate(float4(dot(matrix_row_0(layer_3, 0U), straight_0), dot(matrix_row_0(layer_3, 4U), straight_0), dot(matrix_row_0(layer_3, 8U), straight_0), dot(matrix_row_0(layer_3, 12U), straight_0)) + matrix_row_0(layer_3, 16U));
    if(_S105)
    {
        filtered_0.xyz = linear_to_srgb_0(filtered_0.xyz);
    }
    return float4(filtered_0.xyz * filtered_0.w, filtered_0.w);
}

float4 vn_layer_fragment(LayerVarying_0 input_1) : SV_TARGET
{
    VnLayer_0 layer_4 = load_vn_layer_0(input_1.layer_id_0);
    float2 position_7 = input_1.position_1.xy;
    float mask_2 = content_mask_coverage_0(position_7, layer_4.content_mask_0.bounds_0, layer_4.content_mask_0.corner_radii_0, layer_4.content_mask_0.corner_shapes_0);
    if(((layer_4.flags_0) & 1U) != 0U)
    {
        return snapshot_color_0(layer_4, position_7, mask_2);
    }
    float coverage_1 = clip_coverage_0(position_7, layer_4.segment_start_0, layer_4.segment_count_0, (layer_4.fill_rule_0) & 1U) * mask_2;
    int3 _S106 = int3(int2(position_7), int(0));
    float4 color_9 = layer_source_0.Load(_S106);
    if((layer_4.pad_0[2L]) != 0U)
    {
        apply_backgrounds_0(layer_4, position_7, color_9, coverage_1);
    }
    if((layer_4.pad_0[int(0)]) != 0U)
    {
        color_9 = filter_color_0(layer_4, color_9);
    }
    uint mask_mode_0 = (layer_4.fill_rule_0) >> 1U;
    if(mask_mode_0 != 0U)
    {
        float4 value_1 = mask_source_0.Load(_S106);
        float _S107;
        if(mask_mode_0 == 2U)
        {
            _S107 = dot(value_1.xyz, float3(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f));
        }
        else
        {
            _S107 = value_1.w;
        }
        color_9 = color_9 * _S107;
    }
    return color_9 * (coverage_1 * layer_4.opacity_0);
}
