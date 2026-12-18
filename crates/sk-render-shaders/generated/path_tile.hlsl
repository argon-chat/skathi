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
struct PathTile_0
{
    uint paint_0;
    uint curve_start_0;
    uint curve_count_0;
    int backdrop_0;
    float2 top_left_0;
    float2 bottom_right_0;
    float2 reference_0;
    float2 curves_top_left_0;
    float2 curves_bottom_right_0;
};

StructuredBuffer<PathTile_0 > path_tiles_0 : register(t1);

struct Bounds_0
{
    float2 origin_0;
    float2 size_0;
};

struct Corners_0
{
    float top_left_1;
    float top_right_0;
    float bottom_right_1;
    float bottom_left_0;
};

struct CornerShapes_0
{
    uint top_left_2;
    uint top_right_1;
    uint bottom_right_2;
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
    uint flags_0;
    float  params_0[4L];
    float  tile_0[4L];
};

struct PathPaint_0
{
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Background_0 color_1;
    uint even_odd_0;
    uint pad_0;
};

StructuredBuffer<PathPaint_0 > path_paints_0 : register(t12);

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
struct PathCurve_0
{
    float2 p0_0;
    float2 p1_0;
    float2 a_1;
    float2 b_0;
    float sign_0;
    uint pad_1;
};

StructuredBuffer<PathCurve_0 > path_curves_0 : register(t11);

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

PathTile_0 load_path_tile_0(uint index_0)
{
    return path_tiles_0.Load(index_0);
}

PathPaint_0 load_path_paint_0(uint index_1)
{
    return path_paints_0.Load(index_1);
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
    float b_1;
    if((h_1 >= 0.0f) & (h_1 < 1.0f))
    {
        r_0 = c_0;
        g_0 = x_0;
        b_1 = 0.0f;
    }
    else
    {
        if((h_1 >= 1.0f) & (h_1 < 2.0f))
        {
            r_0 = x_0;
            g_0 = c_0;
            b_1 = 0.0f;
        }
        else
        {
            if((h_1 >= 2.0f) & (h_1 < 3.0f))
            {
                r_0 = 0.0f;
                g_0 = c_0;
                b_1 = x_0;
            }
            else
            {
                if((h_1 >= 3.0f) & (h_1 < 4.0f))
                {
                    r_0 = 0.0f;
                    g_0 = x_0;
                    b_1 = c_0;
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
                    b_1 = _S1;
                }
            }
        }
    }
    float4 rgba_0;
    rgba_0[int(0)] = r_0 + m_0;
    rgba_0[1L] = g_0 + m_0;
    rgba_0[2L] = b_1 + m_0;
    rgba_0[3L] = hsla_0.a_0;
    return rgba_0;
}

struct PathTileVarying_0
{
    float4 position_1 : SV_Position;
    nointerpolation uint tile_id_0 : TEXCOORD0;
    nointerpolation float4 curve_box_0 : TEXCOORD1;
    nointerpolation float4 background_solid_0 : TEXCOORD2;
};

PathTileVarying_0 path_tile_vertex(VertexIndices_0 indices_0)
{
    uint tile_index_0 = instance_index_1(indices_0);
    PathTile_0 tile_1 = load_path_tile_0(tile_index_0);
    PathPaint_0 paint_1 = load_path_paint_0(tile_1.paint_0);
    float2 mask_bottom_right_0 = paint_1.content_mask_0.bounds_0.origin_0 + paint_1.content_mask_0.bounds_0.size_0;
    float2 top_left_3 = clamp(tile_1.top_left_0, paint_1.content_mask_0.bounds_0.origin_0, mask_bottom_right_0);
    float2 bottom_right_3 = clamp(tile_1.bottom_right_0, top_left_3, mask_bottom_right_0);
    float _S2;
    if(((indices_0.vertex_id_0) & 1U) != 0U)
    {
        _S2 = bottom_right_3.x;
    }
    else
    {
        _S2 = top_left_3.x;
    }
    float _S3;
    if(((indices_0.vertex_id_0) & 2U) != 0U)
    {
        _S3 = bottom_right_3.y;
    }
    else
    {
        _S3 = top_left_3.y;
    }
    PathTileVarying_0 output_0;
    output_0.position_1 = device_position_0(float2(_S2, _S3));
    output_0.tile_id_0 = tile_index_0;
    output_0.curve_box_0 = float4(tile_1.curves_top_left_0, tile_1.curves_bottom_right_0);
    output_0.background_solid_0 = hsla_to_rgba_0(paint_1.color_1.solid_0);
    return output_0;
}

PathCurve_0 load_path_curve_0(uint index_2)
{
    return path_curves_0.Load(index_2);
}

float monotone_quadratic_root_0(float a_2, float b_2, float c_1, float direction_0)
{
    float denominator_0 = b_2 + direction_0 * sqrt(max(b_2 * b_2 - 4.0f * a_2 * c_1, 0.0f));
    if(denominator_0 == 0.0f)
    {
        return 0.0f;
    }
    return saturate(-2.0f * c_1 / denominator_0);
}

void add_curve_winding_0(PathCurve_0 curve_0, float2 center_0, inout float2 winding_0, inout float2 weight_0)
{
    float _S4 = curve_0.p0_0.x;
    float _S5 = curve_0.p1_0.x;
    float _S6 = min(_S4, _S5);
    float _S7 = max(_S4, _S5);
    float _S8 = curve_0.p0_0.y;
    float _S9 = center_0.y;
    float _S10 = curve_0.p1_0.y;
    if((_S8 <= _S9) & (_S9 < _S10))
    {
        float _S11 = center_0.x;
        if(_S7 <= (_S11 - 0.5f))
        {
            winding_0[int(0)] = winding_0[int(0)] + curve_0.sign_0;
        }
        else
        {
            float t_0 = monotone_quadratic_root_0(curve_0.a_1.y, curve_0.b_0.y, _S8 - _S9, 1.0f);
            float distance_0 = _S11 - ((curve_0.a_1.x * t_0 + curve_0.b_0.x) * t_0 + _S4);
            winding_0[int(0)] = winding_0[int(0)] + curve_0.sign_0 * saturate(distance_0 + 0.5f);
            weight_0[int(0)] = max(weight_0.x, saturate(1.0f - 2.0f * abs(distance_0)));
        }
    }
    float _S12 = center_0.x;
    if((_S6 <= _S12) & (_S12 < _S7))
    {
        float direction_1;
        if(_S5 > _S4)
        {
            direction_1 = 1.0f;
        }
        else
        {
            direction_1 = -1.0f;
        }
        if(_S10 <= (_S9 - 0.5f))
        {
            winding_0[1L] = winding_0[1L] - curve_0.sign_0 * direction_1;
        }
        else
        {
            if(_S8 < (_S9 + 0.5f))
            {
                float t_1 = monotone_quadratic_root_0(curve_0.a_1.x, curve_0.b_0.x, _S4 - _S12, direction_1);
                float distance_1 = _S9 - ((curve_0.a_1.y * t_1 + curve_0.b_0.y) * t_1 + _S8);
                winding_0[1L] = winding_0[1L] - curve_0.sign_0 * direction_1 * saturate(distance_1 + 0.5f);
                weight_0[1L] = max(weight_0.y, saturate(1.0f - 2.0f * abs(distance_1)));
            }
        }
    }
    return;
}

void correct_for_endpoint_0(float2 endpoint_0, float step_0, float2 reference_1, float2 center_1, inout float2 winding_1)
{
    float _S13 = endpoint_0.x;
    if(_S13 <= (reference_1.x))
    {
        float _S14 = endpoint_0.y;
        winding_1[int(0)] = winding_1[int(0)] - step_0 * (float(_S14 <= (center_1.y)) - float(_S14 <= (reference_1.y)));
    }
    if(((endpoint_0.y) <= (reference_1.y)) & (_S13 <= (center_1.x)))
    {
        winding_1[1L] = winding_1[1L] + step_0;
    }
    return;
}

float pick_corner_radius_0(float2 center_to_point_0, Corners_0 corner_radii_1)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1.top_left_1;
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
            return corner_radii_1.bottom_right_1;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, CornerShapes_0 shapes_0)
{
    uint _S15;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S15 = shapes_0.top_left_2;
        }
        else
        {
            _S15 = shapes_0.bottom_left_1;
        }
        return _S15;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S15 = shapes_0.top_right_1;
    }
    else
    {
        _S15 = shapes_0.bottom_right_2;
    }
    return _S15;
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
    float _S16;
    if(x_1 <= 0.0f)
    {
        _S16 = 0.0f;
    }
    else
    {
        _S16 = (exp2((e_0 * log2(x_1))));
    }
    return _S16;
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
    float2 a_3 = float2(r_1, 0.0f);
    float2 b_3 = float2(0.0f, r_1);
    float _S17 = inset_0.x;
    float _S18 = inset_0.y;
    float start_0;
    float2 a_4;
    float2 b_4;
    if((_S17 > 0.0f) | (_S18 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S17 - _S18, - r_1, r_1);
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
        float2 b_5 = b_3 + normalize(float2(end_0, 1.0f - end_0)) * _S17;
        a_4 = a_3 + normalize(float2(1.0f - start_0, start_0)) * _S18;
        b_4 = b_5;
    }
    else
    {
        a_4 = a_3;
        b_4 = b_3;
    }
    float _S19 = a_4.x;
    float _S20 = b_4.x;
    float _S21 = _S19 - _S20;
    float _S22 = b_4.y;
    float _S23 = a_4.y;
    float _S24 = _S22 - _S23;
    float2 axes_0 = float2(_S21, _S24);
    if((_S21 <= 0.0f) | (_S24 <= 0.0f))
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
        a_4 = (float2(_S19, _S22) - q_0) / axes_0;
    }
    else
    {
        a_4 = (q_0 - float2(_S20, _S23)) / axes_0;
    }
    float2 _S25 = max(a_4, (float2)0.0f);
    float _S26 = _S25.x;
    float _S27 = _S25.y;
    float _S28 = max(_S26, _S27);
    if(_S28 <= 0.0f)
    {
        float _S29 = min(_S21, _S24);
        if(convex_0)
        {
            start_0 = - _S29;
        }
        else
        {
            start_0 = _S29;
        }
        return start_0;
    }
    float l_1 = _S28 * shape_pow_0(shape_pow_0(_S26 / _S28, n_0) + shape_pow_0(_S27 / _S28, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S30 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S26 / l_1, _S30), shape_pow_0(_S27 / l_1, _S30));
    }
    else
    {
        slope_0 = float2(1.0f, 1.0f);
    }
    float distance_2 = (l_1 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
    if(convex_0)
    {
        start_0 = distance_2;
    }
    else
    {
        start_0 = - distance_2;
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

float content_mask_coverage_0(float2 position_2, Bounds_0 mask_0, Corners_0 radii_0, CornerShapes_0 shapes_2)
{
    if(((((radii_0.top_left_1) == 0.0f) & ((radii_0.top_right_0) == 0.0f)) & ((radii_0.bottom_right_1) == 0.0f)) & ((radii_0.bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_2, mask_0, radii_0, shapes_2));
}

float content_mask_coverage_1(float2 position_3, ContentMask_0 mask_1)
{
    return content_mask_coverage_0(position_3, mask_1.bounds_0, mask_1.corner_radii_0, mask_1.corner_shapes_0);
}

float gradient_corner_angle_0(uint corner_0, float2 size_1)
{
    float a_5 = degrees(atan2(size_1.x, size_1.y));
    if(corner_0 == 0U)
    {
        return a_5;
    }
    if(corner_0 == 1U)
    {
        return 180.0f - a_5;
    }
    if(corner_0 == 2U)
    {
        return 180.0f + a_5;
    }
    return 360.0f - a_5;
}

float2 gradient_center_0(Background_0 background_0, Bounds_0 box_0)
{
    float2 c_2 = float2(background_0.params_0[int(0)], background_0.params_0[1L]);
    float2 _S31;
    if(((background_0.flags_0) & 32U) != 0U)
    {
        _S31 = c_2;
    }
    else
    {
        _S31 = c_2 * box_0.size_0;
    }
    return box_0.origin_0 + _S31;
}

float2 radial_radii_0(Background_0 background_1, float2 center_2, Bounds_0 bounds_3)
{
    float2 corner_1;
    if((background_1.params_0[2L]) >= 0.0f)
    {
        float2 r_2 = float2(background_1.params_0[2L], background_1.params_0[3L]);
        if(((background_1.flags_0) & 64U) != 0U)
        {
            corner_1 = r_2;
        }
        else
        {
            corner_1 = r_2 * bounds_3.size_0;
        }
        return corner_1;
    }
    uint keyword_0 = uint(- background_1.params_0[2L] + 0.5f);
    bool ellipse_0 = (background_1.params_0[3L]) > 0.5f;
    float2 to_start_0 = abs(center_2 - bounds_3.origin_0);
    float2 to_end_0 = abs(bounds_3.origin_0 + bounds_3.size_0 - center_2);
    float2 _S32 = min(to_start_0, to_end_0);
    float2 _S33 = max(to_start_0, to_end_0);
    if(keyword_0 == 1U)
    {
        if(ellipse_0)
        {
            corner_1 = _S32;
        }
        else
        {
            corner_1 = (float2)min(_S32.x, _S32.y);
        }
        return corner_1;
    }
    if(keyword_0 == 2U)
    {
        if(ellipse_0)
        {
            corner_1 = _S33;
        }
        else
        {
            corner_1 = (float2)max(_S33.x, _S33.y);
        }
        return corner_1;
    }
    bool _S34 = keyword_0 == 3U;
    if(_S34)
    {
        corner_1 = _S32;
    }
    else
    {
        corner_1 = _S33;
    }
    if(!ellipse_0)
    {
        return (float2)length(corner_1);
    }
    float2 _S35;
    if(_S34)
    {
        _S35 = _S32;
    }
    else
    {
        _S35 = _S33;
    }
    float2 _S36 = max(_S35, (float2)9.99999997475242708e-07f);
    return _S36 * sqrt(dot(corner_1 / _S36, corner_1 / _S36));
}

LinearColorStop_0 load_gradient_stop_0(uint paint_id_0, Background_0 background_2, uint index_3)
{
    return path_paints_0[paint_id_0].color_1.colors_0[index_3];
}

float gradient_stop_position_0(uint paint_id_1, Background_0 background_3, uint i_0, float line_length_0)
{
    LinearColorStop_0 _S37 = load_gradient_stop_0(paint_id_1, background_3, i_0);
    float p_0;
    if(((background_3.flags_0) & (1U << (16U + i_0))) != 0U)
    {
        if(line_length_0 > 9.99999997475242708e-07f)
        {
            p_0 = _S37.percentage_0 / line_length_0;
        }
        else
        {
            p_0 = 0.0f;
        }
    }
    else
    {
        if(((background_3.flags_0) & (1U << (24U + i_0))) != 0U)
        {
            uint bits_0 = asuint(_S37.percentage_0);
            float px_0 = (f16tof32((bits_0)));
            float _S38 = (f16tof32((bits_0 >> 16L)));
            if(line_length_0 > 9.99999997475242708e-07f)
            {
                p_0 = px_0 / line_length_0;
            }
            else
            {
                p_0 = 0.0f;
            }
            p_0 = _S38 + p_0;
        }
        else
        {
            p_0 = _S37.percentage_0;
        }
    }
    return p_0;
}

float3 srgb_to_linear_0(float3 color_2)
{
    return lerp(color_2 / 12.920000076293945f, pow((color_2 + 0.054999999701976776f) / 1.0549999475479126f, (float3)2.4000000953674316f), step((float3)0.040449999272823334f, color_2));
}

float4 srgb_to_oklab_0(float4 color_3)
{
    float4 _S39 = float4(srgb_to_linear_0(color_3.xyz), color_3.w);
    float _S40 = _S39.x;
    float _S41 = _S39.y;
    float _S42 = _S39.z;
    float l_2 = pow(0.41222146153450012f * _S40 + 0.53633254766464233f * _S41 + 0.051445994526147842f * _S42, 0.3333333432674408f);
    float m_1 = pow(0.21190349757671356f * _S40 + 0.68069952726364136f * _S41 + 0.10739696025848389f * _S42, 0.3333333432674408f);
    float s_2 = pow(0.088302463293075562f * _S40 + 0.28171885013580322f * _S41 + 0.6299787163734436f * _S42, 0.3333333432674408f);
    return float4(0.21045425534248352f * l_2 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_2, 1.9779984951019287f * l_2 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_2, 0.025904037058353424f * l_2 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_2, _S39.w);
}

float4 gradient_stop_color_0(uint paint_id_2, Background_0 background_4, uint i_1)
{
    LinearColorStop_0 _S43 = load_gradient_stop_0(paint_id_2, background_4, i_1);
    if((background_4.color_space_0) >= 2U)
    {
        return float4(_S43.color_0.h_0, _S43.color_0.s_0, _S43.color_0.l_0, _S43.color_0.a_0);
    }
    float4 c_3 = hsla_to_rgba_0(_S43.color_0);
    float4 c_4;
    if((background_4.color_space_0) == 1U)
    {
        c_4 = srgb_to_oklab_0(c_3);
    }
    else
    {
        c_4 = c_3;
    }
    return c_4;
}

float css_borrow_0(float a_6, float b_6)
{
    if(a_6 > -9.99999998050644787e+18f)
    {
        return a_6;
    }
    if(b_6 > -9.99999998050644787e+18f)
    {
        return b_6;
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
    float _S44 = lab_1.x;
    if(_S44 >= 1.0f)
    {
        return (float3)1.0f;
    }
    if(_S44 <= 0.0f)
    {
        return (float3)0.0f;
    }
    if((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f)
    {
        return clipped_0;
    }
    float2 _S45 = lab_1.yz;
    float hi_0 = length(_S45);
    float2 _S46 = _S45 / max(hi_0, 9.99999993922529029e-09f);
    float hi_1 = hi_0;
    float lo_0 = 0.0f;
    bool inside_0 = true;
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
        float3 candidate_0 = float3(_S44, _S46 * mid_0);
        float3 test_rgb_0 = css_from_ok_0(candidate_0);
        float3 _S47 = saturate(test_rgb_0);
        if(inside_0 & (all(test_rgb_0 == _S47)))
        {
            lo_0 = mid_0;
            j_0 = j_0 + 1U;
            continue;
        }
        float delta_0 = distance(css_to_ok_0(_S47), candidate_0);
        float hi_2;
        float lo_1;
        bool inside_1;
        if(delta_0 < 0.019999999552965164f)
        {
            if((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f)
            {
                clipped_1 = _S47;
                break;
            }
            hi_2 = hi_1;
            lo_1 = mid_0;
            inside_1 = false;
        }
        else
        {
            hi_2 = mid_0;
            lo_1 = lo_0;
            inside_1 = inside_0;
        }
        hi_1 = hi_2;
        lo_0 = lo_1;
        inside_0 = inside_1;
        clipped_1 = _S47;
        j_0 = j_0 + 1U;
    }
    return clipped_1;
}

float3 linear_to_srgb_0(float3 color_4)
{
    return lerp(color_4 * 12.920000076293945f, 1.0549999475479126f * pow(abs(color_4), (float3)0.4166666567325592f) - 0.054999999701976776f, step((float3)0.0031308000907301903f, color_4));
}

float3 css_rgb_0(float3 value_0, uint space_0)
{
    if(space_0 >= 8U)
    {
        float3 _S48 = (float3)1.0f;
        float3 hue_0 = saturate(abs(frac((float3)(value_0.z / 360.0f) + float3(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * 6.0f - (float3)3.0f) - _S48);
        float x_2 = 0.0099999997764825821f * value_0.x;
        float y_0 = 0.0099999997764825821f * value_0.y;
        if(space_0 == 8U)
        {
            return (float3)y_0 + (hue_0 * 2.0f - _S48) * (x_2 * min(y_0, 1.0f - y_0));
        }
        float _S49 = x_2 + y_0;
        if(_S49 >= 1.0f)
        {
            return (float3)(x_2 / _S49);
        }
        return hue_0 * (1.0f - x_2 - y_0) + (float3)x_2;
    }
    float3 v_3;
    if(space_0 >= 6U)
    {
        float h_3 = value_0.z * 0.01745329238474369f;
        float _S50 = value_0.y;
        v_3 = float3(value_0.x, _S50 * cos(h_3), _S50 * sin(h_3));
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

float4 css_pair_0(float4 left_0, float4 right_0, float t_2, uint space_1, uint method_0)
{
    float _S51 = left_0.x;
    float _S52 = right_0.x;
    float _S53 = css_borrow_0(_S51, _S52);
    float _S54 = left_0.y;
    float _S55 = right_0.y;
    float _S56 = css_borrow_0(_S54, _S55);
    float _S57 = left_0.z;
    float _S58 = right_0.z;
    float _S59 = css_borrow_0(_S57, _S58);
    float _S60 = left_0.w;
    float _S61 = right_0.w;
    float _S62 = css_borrow_0(_S60, _S61);
    float _S63 = css_borrow_0(_S52, _S51);
    float _S64 = css_borrow_0(_S55, _S54);
    float _S65 = css_borrow_0(_S58, _S57);
    float _S66 = css_borrow_0(_S61, _S60);
    float alpha_0 = lerp(_S62, _S66, t_2);
    if(alpha_0 <= 0.0f)
    {
        return (float4)0.0f;
    }
    float3 v_4 = lerp(float3(_S53, _S56, _S59) * _S62, float3(_S63, _S64, _S65) * _S66, (float3)t_2) / alpha_0;
    if((space_1 >= 6U) & ((_S57 > -9.99999998050644787e+18f) | (_S58 > -9.99999998050644787e+18f)))
    {
        float d_1 = _S65 - _S59;
        bool _S67 = method_0 == 0U;
        bool _S68 = method_0 == 1U;
        bool _S69 = d_1 > 0.0f;
        float d_2;
        if(((_S67 & (d_1 > 180.0f)) | ((_S68 & _S69) & (d_1 < 180.0f))) | ((method_0 == 3U) & _S69))
        {
            d_2 = d_1 - 360.0f;
        }
        else
        {
            if(((_S67 & (d_1 < -180.0f)) | ((_S68 & (d_1 > -180.0f)) & (d_1 <= 0.0f))) | ((method_0 == 2U) & (d_1 < 0.0f)))
            {
                d_2 = d_1 + 360.0f;
            }
            else
            {
                d_2 = d_1;
            }
        }
        v_4[2L] = _S59 + t_2 * d_2;
    }
    if(space_1 >= 2U)
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return float4(v_4, alpha_0);
}

float4 oklab_to_srgb_0(float4 color_5)
{
    float _S70 = color_5.x;
    float _S71 = color_5.y;
    float _S72 = color_5.z;
    float l_3 = _S70 + 0.39633777737617493f * _S71 + 0.21580375730991364f * _S72;
    float m_2 = _S70 - 0.10556134581565857f * _S71 - 0.063854172825813293f * _S72;
    float s_3 = _S70 - 0.089484177529811859f * _S71 - 1.2914855480194092f * _S72;
    float l_4 = l_3 * l_3 * l_3;
    float m_3 = m_2 * m_2 * m_2;
    float s_4 = s_3 * s_3 * s_3;
    return float4(linear_to_srgb_0(float3(4.0767416954040527f * l_4 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_4, -1.2684379816055298f * l_4 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_4, -0.0041960864327847958f * l_4 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_4)), color_5.w);
}

float4 gradient_ramp_0(uint paint_id_3, Background_0 background_5, float t_3, float line_length_1)
{
    uint _S73 = min(background_5.stop_count_0, 8U);
    if(_S73 == 0U)
    {
        return float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    float first_0 = gradient_stop_position_0(paint_id_3, background_5, 0U, line_length_1);
    float _S74;
    if(((background_5.flags_0) & 1U) != 0U)
    {
        float span_0 = gradient_stop_position_0(paint_id_3, background_5, _S73 - 1U, line_length_1) - first_0;
        if(span_0 > 9.99999997475242708e-07f)
        {
            _S74 = first_0 + frac((t_3 - first_0) / span_0) * span_0;
        }
        else
        {
            _S74 = t_3;
        }
    }
    else
    {
        _S74 = t_3;
    }
    uint _S75 = min(1U, _S73 - 1U);
    float prev_0;
    float local_0;
    float local_1;
    uint start_1;
    uint low_0;
    uint high_0;
    if(((background_5.flags_0) & 16384U) != 0U)
    {
        start_1 = 0U;
        prev_0 = first_0;
        low_0 = 0U;
        high_0 = _S75;
        local_0 = 0.0f;
        uint j_1 = 1U;
        for(;;)
        {
            if(j_1 < 8U)
            {
            }
            else
            {
                local_1 = local_0;
                break;
            }
            if(j_1 >= _S73)
            {
                local_1 = local_0;
                break;
            }
            if((load_gradient_stop_0(paint_id_3, background_5, j_1).color_0.h_0) < -1.50000003006131601e+20f)
            {
                local_1 = local_0;
                uint _S76 = j_1 + 1U;
                local_0 = local_1;
                j_1 = _S76;
                continue;
            }
            float end_pos_0 = gradient_stop_position_0(paint_id_3, background_5, j_1, line_length_1);
            float _S77 = _S74 + 9.99999997475242708e-07f;
            if(_S77 >= end_pos_0)
            {
                local_1 = 1.0f;
            }
            else
            {
                if(_S74 > prev_0)
                {
                    float _S78 = end_pos_0 - prev_0;
                    float local_2 = (_S74 - prev_0) / _S78;
                    if(j_1 > (start_1 + 1U))
                    {
                        float hint_0 = (gradient_stop_position_0(paint_id_3, background_5, j_1 - 1U, line_length_1) - prev_0) / _S78;
                        if(hint_0 <= 0.0f)
                        {
                            local_1 = 1.0f;
                        }
                        else
                        {
                            if(hint_0 >= 1.0f)
                            {
                                local_1 = 0.0f;
                            }
                            else
                            {
                                local_1 = pow(local_2, -1.0f / log2(hint_0));
                            }
                        }
                    }
                    else
                    {
                        local_1 = local_2;
                    }
                }
                else
                {
                    local_1 = 0.0f;
                }
            }
            if(_S77 < end_pos_0)
            {
                low_0 = start_1;
                high_0 = j_1;
                break;
            }
            uint _S79 = start_1;
            start_1 = j_1;
            prev_0 = end_pos_0;
            low_0 = _S79;
            high_0 = j_1;
            uint _S76 = j_1 + 1U;
            local_0 = local_1;
            j_1 = _S76;
        }
    }
    else
    {
        prev_0 = first_0;
        start_1 = 0U;
        low_0 = _S75;
        local_0 = 0.0f;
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
            if((high_0 >= _S73) | ((_S74 + 9.99999997475242708e-07f) < prev_0))
            {
                break;
            }
            float pos_0 = gradient_stop_position_0(paint_id_3, background_5, high_0, line_length_1);
            uint _S80 = high_0 - 1U;
            if(pos_0 > (prev_0 + 9.99999997475242708e-07f))
            {
                local_0 = saturate((_S74 - prev_0) / (pos_0 - prev_0));
            }
            else
            {
                local_0 = 1.0f;
            }
            uint _S81 = high_0 + 1U;
            prev_0 = pos_0;
            start_1 = _S80;
            low_0 = high_0;
            high_0 = _S81;
        }
        uint _S82 = low_0;
        low_0 = start_1;
        high_0 = _S82;
        local_1 = local_0;
    }
    float4 color_6 = css_pair_0(gradient_stop_color_0(paint_id_3, background_5, low_0), gradient_stop_color_0(paint_id_3, background_5, high_0), local_1, background_5.color_space_0, ((background_5.flags_0) >> 12U) & 3U);
    if((background_5.color_space_0) == 1U)
    {
        return oklab_to_srgb_0(color_6);
    }
    return color_6;
}

float4 gradient_dither_0(float4 color_7, float2 position_4)
{
    float4 _S83 = color_7;
    if((color_7.w) <= 0.0f)
    {
        return _S83;
    }
    float2 seed_0 = position_4 * 0.6180340051651001f;
    float tri_0 = frac(sin(dot(seed_0, float2(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + frac(sin(dot(seed_0, float2(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    _S83.xyz = _S83.xyz + tri_0 * 2.0f / 255.0f;
    _S83[3L] = _S83[3L] + tri_0 * 3.0f / 255.0f;
    return _S83;
}

float4 gradient_color_0(uint paint_id_4, Background_0 background_6, float2 position_5, Bounds_0 bounds_4, float4 solid_color_0)
{
    float4 _S84 = solid_color_0;
    Bounds_0 box_1 = bounds_4;
    float2 _S85;
    if(((background_6.flags_0) & 2U) != 0U)
    {
        float2 tile_size_0 = float2(background_6.tile_0[int(0)], background_6.tile_0[1L]);
        if(((background_6.flags_0) & 128U) != 0U)
        {
            tile_size_0[int(0)] = tile_size_0[int(0)] * bounds_4.size_0.x;
        }
        if(((background_6.flags_0) & 256U) != 0U)
        {
            tile_size_0[1L] = tile_size_0[1L] * bounds_4.size_0.y;
        }
        tile_size_0 = max(tile_size_0, (float2)0.0010000000474974513f);
        float2 tile_offset_0 = float2(background_6.tile_0[2L], background_6.tile_0[3L]);
        if(((background_6.flags_0) & 512U) != 0U)
        {
            tile_offset_0[int(0)] = tile_offset_0[int(0)] * (bounds_4.size_0.x - tile_size_0.x);
        }
        if(((background_6.flags_0) & 1024U) != 0U)
        {
            tile_offset_0[1L] = tile_offset_0[1L] * (bounds_4.size_0.y - tile_size_0.y);
        }
        float2 relative_0 = position_5 - bounds_4.origin_0 - tile_offset_0;
        float _S86 = relative_0.x;
        float _S87 = relative_0.y;
        if(((((background_6.flags_0) & 8U) != 0U) & ((_S86 < 0.0f) | (_S86 >= (tile_size_0.x)))) | ((((background_6.flags_0) & 16U) != 0U) & ((_S87 < 0.0f) | (_S87 >= (tile_size_0.y)))))
        {
            return float4(0.0f, 0.0f, 0.0f, 0.0f);
        }
        float2 _S88 = bounds_4.origin_0 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        box_1.size_0 = tile_size_0;
        _S85 = _S88;
    }
    else
    {
        _S85 = position_5;
    }
    float t_4;
    float line_length_2;
    switch(background_6.tag_0)
    {
    default:
        {
            return _S84;
        }
    case 1U:
        {
            if(((background_6.flags_0) & 4U) != 0U)
            {
                t_4 = gradient_corner_angle_0(uint(background_6.gradient_angle_or_pattern_height_0), box_1.size_0);
            }
            else
            {
                t_4 = background_6.gradient_angle_or_pattern_height_0;
            }
            float radians_0 = fmod(t_4, 360.0f) * 0.01745329238474369f;
            float _S89 = sin(radians_0);
            float _S90 = cos(radians_0);
            float line_length_3 = abs(box_1.size_0.x * _S89) + abs(box_1.size_0.y * _S90);
            t_4 = dot(_S85 - (box_1.origin_0 + box_1.size_0 * 0.5f), float2(_S89, - _S90)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
            break;
        }
    case 4U:
        {
            float2 center_3 = gradient_center_0(background_6, box_1);
            float2 _S91 = max(radial_radii_0(background_6, center_3, box_1), (float2)9.99999997475242708e-07f);
            float _S92 = max(_S91.x, _S91.y);
            t_4 = length((_S85 - center_3) / _S91);
            line_length_2 = _S92;
            break;
        }
    case 5U:
        {
            float2 spoke_0 = _S85 - gradient_center_0(background_6, box_1);
            t_4 = frac((atan2(spoke_0.x, - spoke_0.y) - background_6.gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
            break;
        }
    case 2U:
        {
            float pattern_width_0 = background_6.gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            float pattern_height_0 = pattern_width_0 + fmod(background_6.gradient_angle_or_pattern_height_0, 65535.0f) / 255.0f;
            float _S93 = sin(0.78539818525314331f);
            float pattern_period_0 = pattern_height_0 * _S93;
            float pattern_0 = fmod(dot(_S85 - bounds_4.origin_0, float2(cos(0.78539818525314331f), _S93)), pattern_period_0);
            _S84[3L] = _S84[3L] * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S84;
        }
    case 3U:
        {
            float2 relative_position_0 = _S85 - bounds_4.origin_0;
            _S84[3L] = _S84[3L] * saturate(fmod(floor(relative_position_0.x / background_6.gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_6.gradient_angle_or_pattern_height_0), 2.0f));
            return _S84;
        }
    }
    return gradient_dither_0(gradient_ramp_0(paint_id_4, background_6, t_4, line_length_2), _S85);
}

float4 blend_color_0(float4 color_8, float coverage_0)
{
    float4 _S94 = color_8;
    _S94[3L] = _S94[3L] * coverage_0;
    return _S94;
}

float4 path_tile_fragment(PathTileVarying_0 input_1) : SV_TARGET
{
    PathTile_0 tile_2 = load_path_tile_0(input_1.tile_id_0);
    PathPaint_0 paint_2 = load_path_paint_0(tile_2.paint_0);
    float2 center_4 = floor(input_1.position_1.xy) + 0.5f;
    float coverage_1;
    if((all(center_4 >= (input_1.curve_box_0.xy))) & (all(center_4 <= (input_1.curve_box_0.zw))))
    {
        float2 winding_2 = (float2)float(tile_2.backdrop_0);
        float2 weight_1 = float2(0.0f, 0.0f);
        uint i_2 = 0U;
        for(;;)
        {
            if(i_2 < (tile_2.curve_count_0))
            {
            }
            else
            {
                break;
            }
            PathCurve_0 curve_1 = load_path_curve_0(tile_2.curve_start_0 + i_2);
            if((min(curve_1.p0_0.x, curve_1.p1_0.x)) >= (center_4.x + 0.5f))
            {
                break;
            }
            if((curve_1.p0_0.y) < (center_4.y + 0.5f))
            {
                add_curve_winding_0(curve_1, center_4, winding_2, weight_1);
                correct_for_endpoint_0(curve_1.p0_0, curve_1.sign_0, tile_2.reference_0, center_4, winding_2);
                correct_for_endpoint_0(curve_1.p1_0, - curve_1.sign_0, tile_2.reference_0, center_4, winding_2);
            }
            i_2 = i_2 + 1U;
        }
        float _S95 = max(abs(dot(winding_2, weight_1)) / max(weight_1.x + weight_1.y, 1.52587890625e-05f), min(abs(winding_2.x), abs(winding_2.y)));
        if((paint_2.even_odd_0) != 0U)
        {
            coverage_1 = 1.0f - abs(1.0f - frac(_S95 * 0.5f) * 2.0f);
        }
        else
        {
            coverage_1 = saturate(_S95);
        }
    }
    else
    {
        coverage_1 = 1.0f;
    }
    float coverage_2 = coverage_1 * content_mask_coverage_1(input_1.position_1.xy, paint_2.content_mask_0);
    if(coverage_2 == 0.0f)
    {
        return float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    return blend_color_0(gradient_color_0(tile_2.paint_0, paint_2.color_1, input_1.position_1.xy, paint_2.bounds_1, input_1.background_solid_0), coverage_2);
}
