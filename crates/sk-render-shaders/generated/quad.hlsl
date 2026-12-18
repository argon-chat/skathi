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

struct Edges_0
{
    float top_0;
    float right_0;
    float bottom_0;
    float left_0;
};

struct TransformationMatrix_0
{
    float2  rotation_scale_0[2L];
    float2 translation_0;
};

struct Quad_0
{
    uint order_0;
    uint border_style_0;
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Background_0 background_0;
    Hsla_0 border_color_0;
    Corners_0 corner_radii_1;
    Edges_0 border_widths_0;
    TransformationMatrix_0 transformation_0;
    CornerShapes_0 corner_shapes_1;
};

StructuredBuffer<Quad_0 > quads_0 : register(t1);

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
float2 unit_vertex_0(uint vertex_id_0)
{
    return float2(float(vertex_id_0 & 1U), 0.5f * float(vertex_id_0 & 2U));
}

uint instance_index_0(uint instance_id_0, uint first_instance_0)
{
    return BatchParams_0.batch_start_index_0 + instance_id_0;
}

struct VertexIndices_0
{
    uint vertex_id_1 : SV_VertexID;
    uint instance_id_1 : SV_InstanceID;
};

uint instance_index_1(VertexIndices_0 input_0)
{
    return instance_index_0(input_0.instance_id_1, 0U);
}

Quad_0 load_quad_0(uint index_0)
{
    return quads_0.Load(index_0);
}

bool is_plain_rect_0(Quad_0 quad_0)
{
    return ((((((((quad_0.border_widths_0.top_0) == 0.0f) & ((quad_0.border_widths_0.left_0) == 0.0f)) & ((quad_0.border_widths_0.right_0) == 0.0f)) & ((quad_0.border_widths_0.bottom_0) == 0.0f)) & ((quad_0.corner_radii_1.top_left_0) == 0.0f)) & ((quad_0.corner_radii_1.top_right_0) == 0.0f)) & ((quad_0.corner_radii_1.bottom_left_0) == 0.0f)) & ((quad_0.corner_radii_1.bottom_right_0) == 0.0f);
}

bool is_off_grid_0(TransformationMatrix_0 transformation_1)
{
    return ((any((transformation_1.rotation_scale_0[int(0)]) != float2(1.0f, 0.0f))) | (any((transformation_1.rotation_scale_0[1L]) != float2(0.0f, 1.0f)))) | (any((transformation_1.translation_0) != (round(transformation_1.translation_0))));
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

struct QuadVarying_0
{
    float4 position_3 : SV_Position;
    nointerpolation uint quad_id_0 : TEXCOORD0;
    float2 local_position_0 : TEXCOORD1;
    nointerpolation float4 border_color_1 : TEXCOORD2;
    nointerpolation float4 background_solid_0 : TEXCOORD3;
};

QuadVarying_0 quad_vertex(VertexIndices_0 indices_0, out float4 clip_distance_0 : SV_ClipDistance)
{
    float2 unit_0 = unit_vertex_0(indices_0.vertex_id_1);
    uint quad_id_1 = instance_index_1(indices_0);
    Quad_0 quad_1 = load_quad_0(quad_id_1);
    Bounds_0 bounds_2 = quad_1.bounds_1;
    if((is_plain_rect_0(quad_1)) & (is_off_grid_0(quad_1.transformation_0)))
    {
        bounds_2.origin_0 = bounds_2.origin_0 - 1.0f;
        bounds_2.size_0 = bounds_2.size_0 + 2.0f;
    }
    QuadVarying_0 output_0;
    output_0.quad_id_0 = quad_id_1;
    float2 _S2 = unit_0 * bounds_2.size_0 + bounds_2.origin_0;
    output_0.local_position_0 = _S2;
    float2 position_4 = transform_position_0(_S2, quad_1.transformation_0);
    output_0.position_3 = device_position_0(position_4);
    output_0.border_color_1 = hsla_to_rgba_0(quad_1.border_color_0);
    output_0.background_solid_0 = hsla_to_rgba_0(quad_1.background_0.solid_0);
    clip_distance_0 = clip_distances_1(position_4, quad_1.content_mask_0.bounds_0);
    return output_0;
}

float gradient_corner_angle_0(uint corner_0, float2 size_2)
{
    float a_1 = degrees(atan2(size_2.x, size_2.y));
    if(corner_0 == 0U)
    {
        return a_1;
    }
    if(corner_0 == 1U)
    {
        return 180.0f - a_1;
    }
    if(corner_0 == 2U)
    {
        return 180.0f + a_1;
    }
    return 360.0f - a_1;
}

float2 gradient_center_0(Background_0 background_1, Bounds_0 box_0)
{
    float2 c_1 = float2(background_1.params_0[int(0)], background_1.params_0[1L]);
    float2 _S3;
    if(((background_1.flags_0) & 32U) != 0U)
    {
        _S3 = c_1;
    }
    else
    {
        _S3 = c_1 * box_0.size_0;
    }
    return box_0.origin_0 + _S3;
}

float2 radial_radii_0(Background_0 background_2, float2 center_0, Bounds_0 bounds_3)
{
    float2 corner_1;
    if((background_2.params_0[2L]) >= 0.0f)
    {
        float2 r_1 = float2(background_2.params_0[2L], background_2.params_0[3L]);
        if(((background_2.flags_0) & 64U) != 0U)
        {
            corner_1 = r_1;
        }
        else
        {
            corner_1 = r_1 * bounds_3.size_0;
        }
        return corner_1;
    }
    uint keyword_0 = uint(- background_2.params_0[2L] + 0.5f);
    bool ellipse_0 = (background_2.params_0[3L]) > 0.5f;
    float2 to_start_0 = abs(center_0 - bounds_3.origin_0);
    float2 to_end_0 = abs(bounds_3.origin_0 + bounds_3.size_0 - center_0);
    float2 _S4 = min(to_start_0, to_end_0);
    float2 _S5 = max(to_start_0, to_end_0);
    if(keyword_0 == 1U)
    {
        if(ellipse_0)
        {
            corner_1 = _S4;
        }
        else
        {
            corner_1 = (float2)min(_S4.x, _S4.y);
        }
        return corner_1;
    }
    if(keyword_0 == 2U)
    {
        if(ellipse_0)
        {
            corner_1 = _S5;
        }
        else
        {
            corner_1 = (float2)max(_S5.x, _S5.y);
        }
        return corner_1;
    }
    bool _S6 = keyword_0 == 3U;
    if(_S6)
    {
        corner_1 = _S4;
    }
    else
    {
        corner_1 = _S5;
    }
    if(!ellipse_0)
    {
        return (float2)length(corner_1);
    }
    float2 _S7;
    if(_S6)
    {
        _S7 = _S4;
    }
    else
    {
        _S7 = _S5;
    }
    float2 _S8 = max(_S7, (float2)9.99999997475242708e-07f);
    return _S8 * sqrt(dot(corner_1 / _S8, corner_1 / _S8));
}

LinearColorStop_0 load_gradient_stop_0(uint paint_id_0, Background_0 background_3, uint index_1)
{
    return quads_0[paint_id_0].background_0.colors_0[index_1];
}

float gradient_stop_position_0(uint paint_id_1, Background_0 background_4, uint i_0, float line_length_0)
{
    LinearColorStop_0 _S9 = load_gradient_stop_0(paint_id_1, background_4, i_0);
    float p_0;
    if(((background_4.flags_0) & (1U << (16U + i_0))) != 0U)
    {
        if(line_length_0 > 9.99999997475242708e-07f)
        {
            p_0 = _S9.percentage_0 / line_length_0;
        }
        else
        {
            p_0 = 0.0f;
        }
    }
    else
    {
        if(((background_4.flags_0) & (1U << (24U + i_0))) != 0U)
        {
            uint bits_0 = asuint(_S9.percentage_0);
            float px_0 = (f16tof32((bits_0)));
            float _S10 = (f16tof32((bits_0 >> 16L)));
            if(line_length_0 > 9.99999997475242708e-07f)
            {
                p_0 = px_0 / line_length_0;
            }
            else
            {
                p_0 = 0.0f;
            }
            p_0 = _S10 + p_0;
        }
        else
        {
            p_0 = _S9.percentage_0;
        }
    }
    return p_0;
}

float3 srgb_to_linear_0(float3 color_1)
{
    return lerp(color_1 / 12.920000076293945f, pow((color_1 + 0.054999999701976776f) / 1.0549999475479126f, (float3)2.4000000953674316f), step((float3)0.040449999272823334f, color_1));
}

float4 srgb_to_oklab_0(float4 color_2)
{
    float4 _S11 = float4(srgb_to_linear_0(color_2.xyz), color_2.w);
    float _S12 = _S11.x;
    float _S13 = _S11.y;
    float _S14 = _S11.z;
    float l_1 = pow(0.41222146153450012f * _S12 + 0.53633254766464233f * _S13 + 0.051445994526147842f * _S14, 0.3333333432674408f);
    float m_1 = pow(0.21190349757671356f * _S12 + 0.68069952726364136f * _S13 + 0.10739696025848389f * _S14, 0.3333333432674408f);
    float s_1 = pow(0.088302463293075562f * _S12 + 0.28171885013580322f * _S13 + 0.6299787163734436f * _S14, 0.3333333432674408f);
    return float4(0.21045425534248352f * l_1 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_1, 1.9779984951019287f * l_1 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_1, 0.025904037058353424f * l_1 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_1, _S11.w);
}

float4 gradient_stop_color_0(uint paint_id_2, Background_0 background_5, uint i_1)
{
    LinearColorStop_0 _S15 = load_gradient_stop_0(paint_id_2, background_5, i_1);
    if((background_5.color_space_0) >= 2U)
    {
        return float4(_S15.color_0.h_0, _S15.color_0.s_0, _S15.color_0.l_0, _S15.color_0.a_0);
    }
    float4 c_2 = hsla_to_rgba_0(_S15.color_0);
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

float css_borrow_0(float a_2, float b_1)
{
    if(a_2 > -9.99999998050644787e+18f)
    {
        return a_2;
    }
    if(b_1 > -9.99999998050644787e+18f)
    {
        return b_1;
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
    float _S16 = lab_1.x;
    if(_S16 >= 1.0f)
    {
        return (float3)1.0f;
    }
    if(_S16 <= 0.0f)
    {
        return (float3)0.0f;
    }
    if((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f)
    {
        return clipped_0;
    }
    float2 _S17 = lab_1.yz;
    float hi_0 = length(_S17);
    float2 _S18 = _S17 / max(hi_0, 9.99999993922529029e-09f);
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
        float3 candidate_0 = float3(_S16, _S18 * mid_0);
        float3 test_rgb_0 = css_from_ok_0(candidate_0);
        float3 _S19 = saturate(test_rgb_0);
        if(inside_0 & (all(test_rgb_0 == _S19)))
        {
            lo_0 = mid_0;
            j_0 = j_0 + 1U;
            continue;
        }
        float delta_0 = distance(css_to_ok_0(_S19), candidate_0);
        float hi_2;
        float lo_1;
        bool inside_1;
        if(delta_0 < 0.019999999552965164f)
        {
            if((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f)
            {
                clipped_1 = _S19;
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
        clipped_1 = _S19;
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
        float3 _S20 = (float3)1.0f;
        float3 hue_0 = saturate(abs(frac((float3)(value_0.z / 360.0f) + float3(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * 6.0f - (float3)3.0f) - _S20);
        float x_1 = 0.0099999997764825821f * value_0.x;
        float y_0 = 0.0099999997764825821f * value_0.y;
        if(space_0 == 8U)
        {
            return (float3)y_0 + (hue_0 * 2.0f - _S20) * (x_1 * min(y_0, 1.0f - y_0));
        }
        float _S21 = x_1 + y_0;
        if(_S21 >= 1.0f)
        {
            return (float3)(x_1 / _S21);
        }
        return hue_0 * (1.0f - x_1 - y_0) + (float3)x_1;
    }
    float3 v_3;
    if(space_0 >= 6U)
    {
        float h_2 = value_0.z * 0.01745329238474369f;
        float _S22 = value_0.y;
        v_3 = float3(value_0.x, _S22 * cos(h_2), _S22 * sin(h_2));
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

float4 css_pair_0(float4 left_1, float4 right_1, float t_0, uint space_1, uint method_0)
{
    float _S23 = left_1.x;
    float _S24 = right_1.x;
    float _S25 = css_borrow_0(_S23, _S24);
    float _S26 = left_1.y;
    float _S27 = right_1.y;
    float _S28 = css_borrow_0(_S26, _S27);
    float _S29 = left_1.z;
    float _S30 = right_1.z;
    float _S31 = css_borrow_0(_S29, _S30);
    float _S32 = left_1.w;
    float _S33 = right_1.w;
    float _S34 = css_borrow_0(_S32, _S33);
    float _S35 = css_borrow_0(_S24, _S23);
    float _S36 = css_borrow_0(_S27, _S26);
    float _S37 = css_borrow_0(_S30, _S29);
    float _S38 = css_borrow_0(_S33, _S32);
    float alpha_0 = lerp(_S34, _S38, t_0);
    if(alpha_0 <= 0.0f)
    {
        return (float4)0.0f;
    }
    float3 v_4 = lerp(float3(_S25, _S28, _S31) * _S34, float3(_S35, _S36, _S37) * _S38, (float3)t_0) / alpha_0;
    if((space_1 >= 6U) & ((_S29 > -9.99999998050644787e+18f) | (_S30 > -9.99999998050644787e+18f)))
    {
        float d_0 = _S37 - _S31;
        bool _S39 = method_0 == 0U;
        bool _S40 = method_0 == 1U;
        bool _S41 = d_0 > 0.0f;
        float d_1;
        if(((_S39 & (d_0 > 180.0f)) | ((_S40 & _S41) & (d_0 < 180.0f))) | ((method_0 == 3U) & _S41))
        {
            d_1 = d_0 - 360.0f;
        }
        else
        {
            if(((_S39 & (d_0 < -180.0f)) | ((_S40 & (d_0 > -180.0f)) & (d_0 <= 0.0f))) | ((method_0 == 2U) & (d_0 < 0.0f)))
            {
                d_1 = d_0 + 360.0f;
            }
            else
            {
                d_1 = d_0;
            }
        }
        v_4[2L] = _S31 + t_0 * d_1;
    }
    if(space_1 >= 2U)
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return float4(v_4, alpha_0);
}

float4 oklab_to_srgb_0(float4 color_4)
{
    float _S42 = color_4.x;
    float _S43 = color_4.y;
    float _S44 = color_4.z;
    float l_2 = _S42 + 0.39633777737617493f * _S43 + 0.21580375730991364f * _S44;
    float m_2 = _S42 - 0.10556134581565857f * _S43 - 0.063854172825813293f * _S44;
    float s_2 = _S42 - 0.089484177529811859f * _S43 - 1.2914855480194092f * _S44;
    float l_3 = l_2 * l_2 * l_2;
    float m_3 = m_2 * m_2 * m_2;
    float s_3 = s_2 * s_2 * s_2;
    return float4(linear_to_srgb_0(float3(4.0767416954040527f * l_3 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_3, -1.2684379816055298f * l_3 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_3, -0.0041960864327847958f * l_3 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_3)), color_4.w);
}

float4 gradient_ramp_0(uint paint_id_3, Background_0 background_6, float t_1, float line_length_1)
{
    uint _S45 = min(background_6.stop_count_0, 8U);
    if(_S45 == 0U)
    {
        return float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    float first_0 = gradient_stop_position_0(paint_id_3, background_6, 0U, line_length_1);
    float _S46;
    if(((background_6.flags_0) & 1U) != 0U)
    {
        float span_0 = gradient_stop_position_0(paint_id_3, background_6, _S45 - 1U, line_length_1) - first_0;
        if(span_0 > 9.99999997475242708e-07f)
        {
            _S46 = first_0 + frac((t_1 - first_0) / span_0) * span_0;
        }
        else
        {
            _S46 = t_1;
        }
    }
    else
    {
        _S46 = t_1;
    }
    uint _S47 = min(1U, _S45 - 1U);
    float prev_0;
    float local_1;
    float local_2;
    uint start_0;
    uint low_0;
    uint high_0;
    if(((background_6.flags_0) & 16384U) != 0U)
    {
        start_0 = 0U;
        prev_0 = first_0;
        low_0 = 0U;
        high_0 = _S47;
        local_1 = 0.0f;
        uint j_1 = 1U;
        for(;;)
        {
            if(j_1 < 8U)
            {
            }
            else
            {
                local_2 = local_1;
                break;
            }
            if(j_1 >= _S45)
            {
                local_2 = local_1;
                break;
            }
            if((load_gradient_stop_0(paint_id_3, background_6, j_1).color_0.h_0) < -1.50000003006131601e+20f)
            {
                local_2 = local_1;
                uint _S48 = j_1 + 1U;
                local_1 = local_2;
                j_1 = _S48;
                continue;
            }
            float end_pos_0 = gradient_stop_position_0(paint_id_3, background_6, j_1, line_length_1);
            float _S49 = _S46 + 9.99999997475242708e-07f;
            if(_S49 >= end_pos_0)
            {
                local_2 = 1.0f;
            }
            else
            {
                if(_S46 > prev_0)
                {
                    float _S50 = end_pos_0 - prev_0;
                    float local_3 = (_S46 - prev_0) / _S50;
                    if(j_1 > (start_0 + 1U))
                    {
                        float hint_0 = (gradient_stop_position_0(paint_id_3, background_6, j_1 - 1U, line_length_1) - prev_0) / _S50;
                        if(hint_0 <= 0.0f)
                        {
                            local_2 = 1.0f;
                        }
                        else
                        {
                            if(hint_0 >= 1.0f)
                            {
                                local_2 = 0.0f;
                            }
                            else
                            {
                                local_2 = pow(local_3, -1.0f / log2(hint_0));
                            }
                        }
                    }
                    else
                    {
                        local_2 = local_3;
                    }
                }
                else
                {
                    local_2 = 0.0f;
                }
            }
            if(_S49 < end_pos_0)
            {
                low_0 = start_0;
                high_0 = j_1;
                break;
            }
            uint _S51 = start_0;
            start_0 = j_1;
            prev_0 = end_pos_0;
            low_0 = _S51;
            high_0 = j_1;
            uint _S48 = j_1 + 1U;
            local_1 = local_2;
            j_1 = _S48;
        }
    }
    else
    {
        prev_0 = first_0;
        start_0 = 0U;
        low_0 = _S47;
        local_1 = 0.0f;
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
            if((high_0 >= _S45) | ((_S46 + 9.99999997475242708e-07f) < prev_0))
            {
                break;
            }
            float pos_0 = gradient_stop_position_0(paint_id_3, background_6, high_0, line_length_1);
            uint _S52 = high_0 - 1U;
            if(pos_0 > (prev_0 + 9.99999997475242708e-07f))
            {
                local_1 = saturate((_S46 - prev_0) / (pos_0 - prev_0));
            }
            else
            {
                local_1 = 1.0f;
            }
            uint _S53 = high_0 + 1U;
            prev_0 = pos_0;
            start_0 = _S52;
            low_0 = high_0;
            high_0 = _S53;
        }
        uint _S54 = low_0;
        low_0 = start_0;
        high_0 = _S54;
        local_2 = local_1;
    }
    float4 color_5 = css_pair_0(gradient_stop_color_0(paint_id_3, background_6, low_0), gradient_stop_color_0(paint_id_3, background_6, high_0), local_2, background_6.color_space_0, ((background_6.flags_0) >> 12U) & 3U);
    if((background_6.color_space_0) == 1U)
    {
        return oklab_to_srgb_0(color_5);
    }
    return color_5;
}

float4 gradient_dither_0(float4 color_6, float2 position_5)
{
    float4 _S55 = color_6;
    if((color_6.w) <= 0.0f)
    {
        return _S55;
    }
    float2 seed_0 = position_5 * 0.6180340051651001f;
    float tri_0 = frac(sin(dot(seed_0, float2(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + frac(sin(dot(seed_0, float2(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    _S55.xyz = _S55.xyz + tri_0 * 2.0f / 255.0f;
    _S55[3L] = _S55[3L] + tri_0 * 3.0f / 255.0f;
    return _S55;
}

float4 gradient_color_0(uint paint_id_4, Background_0 background_7, float2 position_6, Bounds_0 bounds_4, float4 solid_color_0)
{
    float4 _S56 = solid_color_0;
    Bounds_0 box_1 = bounds_4;
    float2 _S57;
    if(((background_7.flags_0) & 2U) != 0U)
    {
        float2 tile_size_0 = float2(background_7.tile_0[int(0)], background_7.tile_0[1L]);
        if(((background_7.flags_0) & 128U) != 0U)
        {
            tile_size_0[int(0)] = tile_size_0[int(0)] * bounds_4.size_0.x;
        }
        if(((background_7.flags_0) & 256U) != 0U)
        {
            tile_size_0[1L] = tile_size_0[1L] * bounds_4.size_0.y;
        }
        tile_size_0 = max(tile_size_0, (float2)0.0010000000474974513f);
        float2 tile_offset_0 = float2(background_7.tile_0[2L], background_7.tile_0[3L]);
        if(((background_7.flags_0) & 512U) != 0U)
        {
            tile_offset_0[int(0)] = tile_offset_0[int(0)] * (bounds_4.size_0.x - tile_size_0.x);
        }
        if(((background_7.flags_0) & 1024U) != 0U)
        {
            tile_offset_0[1L] = tile_offset_0[1L] * (bounds_4.size_0.y - tile_size_0.y);
        }
        float2 relative_0 = position_6 - bounds_4.origin_0 - tile_offset_0;
        float _S58 = relative_0.x;
        float _S59 = relative_0.y;
        if(((((background_7.flags_0) & 8U) != 0U) & ((_S58 < 0.0f) | (_S58 >= (tile_size_0.x)))) | ((((background_7.flags_0) & 16U) != 0U) & ((_S59 < 0.0f) | (_S59 >= (tile_size_0.y)))))
        {
            return float4(0.0f, 0.0f, 0.0f, 0.0f);
        }
        float2 _S60 = bounds_4.origin_0 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        box_1.size_0 = tile_size_0;
        _S57 = _S60;
    }
    else
    {
        _S57 = position_6;
    }
    float t_2;
    float line_length_2;
    switch(background_7.tag_0)
    {
    default:
        {
            return _S56;
        }
    case 1U:
        {
            if(((background_7.flags_0) & 4U) != 0U)
            {
                t_2 = gradient_corner_angle_0(uint(background_7.gradient_angle_or_pattern_height_0), box_1.size_0);
            }
            else
            {
                t_2 = background_7.gradient_angle_or_pattern_height_0;
            }
            float radians_0 = fmod(t_2, 360.0f) * 0.01745329238474369f;
            float _S61 = sin(radians_0);
            float _S62 = cos(radians_0);
            float line_length_3 = abs(box_1.size_0.x * _S61) + abs(box_1.size_0.y * _S62);
            t_2 = dot(_S57 - (box_1.origin_0 + box_1.size_0 * 0.5f), float2(_S61, - _S62)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
            break;
        }
    case 4U:
        {
            float2 center_1 = gradient_center_0(background_7, box_1);
            float2 _S63 = max(radial_radii_0(background_7, center_1, box_1), (float2)9.99999997475242708e-07f);
            float _S64 = max(_S63.x, _S63.y);
            t_2 = length((_S57 - center_1) / _S63);
            line_length_2 = _S64;
            break;
        }
    case 5U:
        {
            float2 spoke_0 = _S57 - gradient_center_0(background_7, box_1);
            t_2 = frac((atan2(spoke_0.x, - spoke_0.y) - background_7.gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
            break;
        }
    case 2U:
        {
            float pattern_width_0 = background_7.gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            float pattern_height_0 = pattern_width_0 + fmod(background_7.gradient_angle_or_pattern_height_0, 65535.0f) / 255.0f;
            float _S65 = sin(0.78539818525314331f);
            float pattern_period_0 = pattern_height_0 * _S65;
            float pattern_0 = fmod(dot(_S57 - bounds_4.origin_0, float2(cos(0.78539818525314331f), _S65)), pattern_period_0);
            _S56[3L] = _S56[3L] * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S56;
        }
    case 3U:
        {
            float2 relative_position_0 = _S57 - bounds_4.origin_0;
            _S56[3L] = _S56[3L] * saturate(fmod(floor(relative_position_0.x / background_7.gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_7.gradient_angle_or_pattern_height_0), 2.0f));
            return _S56;
        }
    }
    return gradient_dither_0(gradient_ramp_0(paint_id_4, background_7, t_2, line_length_2), _S57);
}

float plain_rect_coverage_0(float2 local_position_1, float2 local_step_0, Bounds_0 bounds_5)
{
    float2 coverage_0 = saturate(min(local_position_1 - bounds_5.origin_0, bounds_5.origin_0 + bounds_5.size_0 - local_position_1) / max(local_step_0, (float2)9.9999997473787516e-05f) + 0.5f);
    return coverage_0.x * coverage_0.y;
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
    uint _S66;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S66 = shapes_0.top_left_1;
        }
        else
        {
            _S66 = shapes_0.bottom_left_1;
        }
        return _S66;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S66 = shapes_0.top_right_1;
    }
    else
    {
        _S66 = shapes_0.bottom_right_1;
    }
    return _S66;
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

float shape_pow_0(float x_2, float e_0)
{
    float _S67;
    if(x_2 <= 0.0f)
    {
        _S67 = 0.0f;
    }
    else
    {
        _S67 = (exp2((e_0 * log2(x_2))));
    }
    return _S67;
}

float shaped_corner_piece_0(float2 q_0, float r_2, uint word_0, float2 inset_0)
{
    uint code_0 = word_0 & 4095U;
    if(((code_0 == 0U) | (code_0 == 4095U)) | (r_2 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    float h_3 = float(code_0 - 1U) / 4094.0f;
    bool convex_0 = h_3 >= 0.5f;
    float2 a_3 = float2(r_2, 0.0f);
    float2 b_2 = float2(0.0f, r_2);
    float _S68 = inset_0.x;
    float _S69 = inset_0.y;
    float start_1;
    float2 a_4;
    float2 b_3;
    if((_S68 > 0.0f) | (_S69 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_3 - 0.70710676908493042f);
        float d_2 = clamp(_S68 - _S69, - r_2, r_2);
        if((h_3 <= 0.5f) & ((abs(d_2)) >= r_2))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_2 != 0.0f)
        {
            float s_4 = sqrt(2.0f * r_2 * r_2 - d_2 * d_2);
            float bevel_0 = (s_4 - d_2) / (2.0f * s_4);
            if(convex_0)
            {
                start_1 = 1.0f - (1.0f - bevel_0) * 2.0f * (1.0f - cp_0);
            }
            else
            {
                start_1 = bevel_0 * 2.0f * cp_0;
            }
        }
        else
        {
            start_1 = cp_0;
        }
        float end_0 = 2.0f * cp_0 - start_1;
        float2 b_4 = b_2 + normalize(float2(end_0, 1.0f - end_0)) * _S68;
        a_4 = a_3 + normalize(float2(1.0f - start_1, start_1)) * _S69;
        b_3 = b_4;
    }
    else
    {
        a_4 = a_3;
        b_3 = b_2;
    }
    float _S70 = a_4.x;
    float _S71 = b_3.x;
    float _S72 = _S70 - _S71;
    float _S73 = b_3.y;
    float _S74 = a_4.y;
    float _S75 = _S73 - _S74;
    float2 axes_0 = float2(_S72, _S75);
    if((_S72 <= 0.0f) | (_S75 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    if(convex_0)
    {
        start_1 = h_3;
    }
    else
    {
        start_1 = 1.0f - h_3;
    }
    float n_0 = -0.69314718246459961f / min(log(start_1), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_4 = (float2(_S70, _S73) - q_0) / axes_0;
    }
    else
    {
        a_4 = (q_0 - float2(_S71, _S74)) / axes_0;
    }
    float2 _S76 = max(a_4, (float2)0.0f);
    float _S77 = _S76.x;
    float _S78 = _S76.y;
    float _S79 = max(_S77, _S78);
    if(_S79 <= 0.0f)
    {
        float _S80 = min(_S72, _S75);
        if(convex_0)
        {
            start_1 = - _S80;
        }
        else
        {
            start_1 = _S80;
        }
        return start_1;
    }
    float l_4 = _S79 * shape_pow_0(shape_pow_0(_S77 / _S79, n_0) + shape_pow_0(_S78 / _S79, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S81 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S77 / l_4, _S81), shape_pow_0(_S78 / l_4, _S81));
    }
    else
    {
        slope_0 = float2(1.0f, 1.0f);
    }
    float distance_0 = (l_4 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
    if(convex_0)
    {
        start_1 = distance_0;
    }
    else
    {
        start_1 = - distance_0;
    }
    return start_1;
}

float quarter_ellipse_sdf_0(float2 pt_0, float2 radii_0)
{
    return (length(pt_0 / radii_0) - 1.0f) * (radii_0.x + radii_0.y) * -0.5f;
}

float dot_coverage_0(float along_0, float depth_0, float span_1, float w_0, float r0_0, float r1_0)
{
    float radius_0 = 0.5f * w_0;
    float _S82 = max(radius_0, r0_0);
    float _S83 = max(_S82, span_1 - max(radius_0, r1_0));
    float a_5 = _S82 - radius_0;
    float _S84 = max(0.0f, r1_0 - radius_0);
    float arc0_0 = 0.78539818525314331f * a_5;
    float arc1_0 = 0.78539818525314331f * _S84;
    float total_0 = arc0_0 + _S83 - _S82 + arc1_0;
    float _S85 = arc0_0 + along_0 - _S82;
    float s_5;
    if((along_0 < _S82) & (a_5 > 0.0f))
    {
        s_5 = arc0_0 - a_5 * atan2(_S82 - along_0, max(0.0f, r0_0 - depth_0));
    }
    else
    {
        if((along_0 > _S83) & (_S84 > 0.0f))
        {
            s_5 = total_0 - arc1_0 + _S84 * atan2(along_0 - _S83, max(0.0f, r1_0 - depth_0));
        }
        else
        {
            s_5 = _S85;
        }
    }
    bool _S86 = total_0 <= w_0;
    if((_S86 & (a_5 == 0.0f)) & (_S84 == 0.0f))
    {
        return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), float2(span_1 * 0.5f, radius_0)));
    }
    float _S87 = max(1.0f, floor(total_0 / (2.0f * w_0) + 0.5f));
    float _S88 = max(9.9999997473787516e-06f, total_0 / _S87);
    float at_0;
    if(_S86)
    {
        at_0 = total_0 * 0.5f;
    }
    else
    {
        at_0 = clamp(floor(s_5 / _S88 + 0.5f), 0.0f, _S87) * _S88;
    }
    float2 _S89 = float2(_S82 + at_0 - arc0_0, radius_0);
    float2 center_2;
    if(at_0 < arc0_0)
    {
        float angle_0 = (arc0_0 - at_0) / max(a_5, 9.9999997473787516e-06f);
        center_2 = float2(_S82 - a_5 * sin(angle_0), r0_0 - a_5 * cos(angle_0));
    }
    else
    {
        if(at_0 > (total_0 - arc1_0))
        {
            float angle_1 = (at_0 - total_0 + arc1_0) / max(_S84, 9.9999997473787516e-06f);
            center_2 = float2(_S83 + _S84 * sin(angle_1), r1_0 - _S84 * cos(angle_1));
        }
        else
        {
            center_2 = _S89;
        }
    }
    return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), center_2));
}

float inset_edge_0(float2 q_1, float r_3, uint shape_0, float2 inset_1)
{
    float _S90 = inset_1.x;
    float _S91 = inset_1.y;
    float _S92 = max(q_1.x + _S90, q_1.y + _S91);
    if(shape_0 != 0U)
    {
        return max(_S92, shaped_corner_piece_0(- q_1, r_3, shape_0, inset_1));
    }
    float2 d_3 = q_1 + r_3;
    if((((d_3.x) > 0.0f) & ((d_3.y) > 0.0f)) & (r_3 > (max(_S90, _S91))))
    {
        return - quarter_ellipse_sdf_0(d_3, r_3 - inset_1);
    }
    return _S92;
}

float corner_dash_velocity_0(float dv1_0, float dv2_0)
{
    if(dv1_0 == 0.0f)
    {
        return dv2_0;
    }
    else
    {
        if(dv2_0 == 0.0f)
        {
            return dv1_0;
        }
        else
        {
            return min(dv1_0, dv2_0);
        }
    }
}

bool corner_shapes_round_0(CornerShapes_0 shapes_1)
{
    return (((((shapes_1.top_left_1) | (shapes_1.top_right_1)) | (shapes_1.bottom_right_1)) | (shapes_1.bottom_left_1)) & 4095U) == 0U;
}

float shaped_corner_length_0(float r_4, uint word_1)
{
    float h_4 = float((word_1 & 4095U) - 1U) / 4094.0f;
    float _S93 = 1.0f - h_4;
    return 2.0f * r_4 * sqrt(h_4 * h_4 + _S93 * _S93);
}

float dash_alpha_0(float t_3, float period_0, float length_0, float dash_velocity_0, float antialias_threshold_0)
{
    float half_period_0 = period_0 / 2.0f;
    float half_length_0 = length_0 / 2.0f;
    return saturate(antialias_threshold_0 - (abs(fmod(t_3 + half_period_0 - half_length_0, period_0) - half_period_0) - half_length_0) / dash_velocity_0);
}

float4 over_0(float4 below_0, float4 above_0)
{
    float _S94 = above_0.w;
    float _S95 = below_0.w;
    float _S96 = 1.0f - _S94;
    float alpha_1 = _S94 + _S95 * _S96;
    float3 premultiplied_0 = above_0.xyz * _S94 + below_0.xyz * _S95 * _S96;
    float _S97;
    if(alpha_1 == 0.0f)
    {
        _S97 = 1.0f;
    }
    else
    {
        _S97 = alpha_1;
    }
    return float4(premultiplied_0 / _S97, alpha_1);
}

float4 quad_color_0(Quad_0 quad_2, QuadVarying_0 input_1, float2 local_step_1)
{
    float4 background_color_0 = gradient_color_0(input_1.quad_id_0, quad_2.background_0, input_1.local_position_0, quad_2.bounds_1, input_1.background_solid_0);
    float4 interior_color_0;
    bool _S98 = ((quad_2.background_0.flags_0) & 2048U) != 0U;
    float4 color_7;
    if(_S98)
    {
        color_7 = float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    else
    {
        color_7 = background_color_0;
    }
    interior_color_0 = color_7;
    bool unrounded_0 = ((((quad_2.corner_radii_1.top_left_0) == 0.0f) & ((quad_2.corner_radii_1.top_right_0) == 0.0f)) & ((quad_2.corner_radii_1.bottom_left_0) == 0.0f)) & ((quad_2.corner_radii_1.bottom_right_0) == 0.0f);
    if(is_plain_rect_0(quad_2))
    {
        if(is_off_grid_0(quad_2.transformation_0))
        {
            interior_color_0[3L] = interior_color_0[3L] * plain_rect_coverage_0(input_1.local_position_0, local_step_1, quad_2.bounds_1);
        }
        return interior_color_0;
    }
    float2 half_size_0 = quad_2.bounds_1.size_0 / 2.0f;
    float2 the_point_0 = input_1.local_position_0 - quad_2.bounds_1.origin_0;
    float2 center_to_point_2 = the_point_0 - half_size_0;
    float corner_radius_1 = pick_corner_radius_0(center_to_point_2, quad_2.corner_radii_1);
    float _S99 = center_to_point_2.x;
    bool _S100 = _S99 < 0.0f;
    float max_t_0;
    if(_S100)
    {
        max_t_0 = quad_2.border_widths_0.left_0;
    }
    else
    {
        max_t_0 = quad_2.border_widths_0.right_0;
    }
    float _S101 = center_to_point_2.y;
    bool _S102 = _S101 < 0.0f;
    float dv_r_0;
    if(_S102)
    {
        dv_r_0 = quad_2.border_widths_0.top_0;
    }
    else
    {
        dv_r_0 = quad_2.border_widths_0.bottom_0;
    }
    float2 border_0 = float2(max_t_0, dv_r_0);
    bool _S103 = max_t_0 == 0.0f;
    float inner_sdf_0;
    if(_S103)
    {
        inner_sdf_0 = -0.5f;
    }
    else
    {
        inner_sdf_0 = max_t_0;
    }
    bool _S104 = dv_r_0 == 0.0f;
    float dv_b_0;
    if(_S104)
    {
        dv_b_0 = -0.5f;
    }
    else
    {
        dv_b_0 = dv_r_0;
    }
    float2 reduced_border_0 = float2(inner_sdf_0, dv_b_0);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    if((unrounded_0 & ((quad_2.border_style_0) == 0U)) & ((input_1.border_color_1.w) == 1.0f))
    {
        float2 edge_0 = corner_to_point_0 + reduced_border_0;
        float _S105 = max(edge_0.x, edge_0.y);
        if(_S105 < -0.5f)
        {
            return interior_color_0;
        }
        if((_S105 >= 0.5f) & ((max(corner_to_point_0.x, corner_to_point_0.y)) <= -0.5f))
        {
            return input_1.border_color_1;
        }
    }
    float2 _S106 = - corner_to_point_0;
    uint corner_shape_0;
    if((corner_radius_1 > 0.0f) & (all(_S106 < (corner_radius_1 + max(max_t_0, dv_r_0)))))
    {
        corner_shape_0 = (pick_corner_shape_0(center_to_point_2, quad_2.corner_shapes_1)) & 4095U;
    }
    else
    {
        corner_shape_0 = 0U;
    }
    float2 corner_center_to_point_1 = corner_to_point_0 + corner_radius_1;
    float _S107 = corner_center_to_point_1.x;
    float _S108 = corner_center_to_point_1.y;
    bool is_near_rounded_corner_0 = (_S107 >= 0.0f) & (_S108 >= 0.0f);
    float2 straight_border_inner_corner_to_point_0 = corner_to_point_0 + reduced_border_0;
    float _S109 = straight_border_inner_corner_to_point_0.x;
    float _S110 = straight_border_inner_corner_to_point_0.y;
    bool is_beyond_inner_straight_border_0 = (_S109 > 0.0f) | (_S110 > 0.0f);
    bool _S111 = corner_shape_0 != 0U;
    if(((_S109 < -0.5f) & (_S110 < -0.5f)) & (!(is_near_rounded_corner_0 | _S111)))
    {
        return interior_color_0;
    }
    float outer_sdf_0;
    if(corner_shape_0 == 0U)
    {
        outer_sdf_0 = quad_sdf_impl_0(corner_center_to_point_1, corner_radius_1);
    }
    else
    {
        outer_sdf_0 = max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(_S106, corner_radius_1, corner_shape_0, float2(0.0f, 0.0f)));
    }
    if(_S111)
    {
        if(_S103 & _S104)
        {
            inner_sdf_0 = - (outer_sdf_0 + inner_sdf_0);
        }
        else
        {
            inner_sdf_0 = - max(max(_S109, _S110), shaped_corner_piece_0(_S106, corner_radius_1, corner_shape_0, border_0));
        }
    }
    else
    {
        if((_S107 <= 0.0f) | (_S108 <= 0.0f))
        {
            inner_sdf_0 = - max(_S109, _S110);
        }
        else
        {
            if(is_beyond_inner_straight_border_0)
            {
                inner_sdf_0 = -1.0f;
            }
            else
            {
                if(inner_sdf_0 == dv_b_0)
                {
                    inner_sdf_0 = - (outer_sdf_0 + inner_sdf_0);
                }
                else
                {
                    inner_sdf_0 = quarter_ellipse_sdf_0(corner_center_to_point_1, max(float2(0.0f, 0.0f), float2(corner_radius_1, corner_radius_1) - reduced_border_0));
                }
            }
        }
    }
    float4 _S112 = interior_color_0;
    if((max(inner_sdf_0, outer_sdf_0)) < 0.5f)
    {
        float4 border_color_2 = input_1.border_color_1;
        float dv_l_0;
        float c_tr_0;
        float c_br_0;
        float c_bl_0;
        float c_tl_0;
        uint style_0;
        if((quad_2.border_style_0) >= 2U)
        {
            float _S113 = corner_to_point_0.x;
            float _S114 = corner_to_point_0.y;
            float _S115 = the_point_0.x;
            float _S116 = - _S114;
            float _S117 = quad_2.bounds_1.size_0.x;
            uint side_0;
            if((_S113 * dv_r_0) <= (_S114 * max_t_0))
            {
                if(_S101 >= 0.0f)
                {
                    side_0 = 2U;
                    dv_b_0 = quad_2.corner_radii_1.bottom_left_0;
                    dv_l_0 = quad_2.corner_radii_1.bottom_right_0;
                }
                else
                {
                    side_0 = 0U;
                    dv_b_0 = quad_2.corner_radii_1.top_left_0;
                    dv_l_0 = quad_2.corner_radii_1.top_right_0;
                }
                float _S118 = dv_b_0;
                float _S119 = dv_l_0;
                dv_b_0 = dv_r_0;
                dv_l_0 = _S115;
                c_tr_0 = _S116;
                c_br_0 = _S117;
                c_bl_0 = _S118;
                c_tl_0 = _S119;
            }
            else
            {
                float _S120 = the_point_0.y;
                float _S121 = - _S113;
                float _S122 = quad_2.bounds_1.size_0.y;
                if(_S99 >= 0.0f)
                {
                    side_0 = 1U;
                    dv_b_0 = quad_2.corner_radii_1.top_right_0;
                    dv_l_0 = quad_2.corner_radii_1.bottom_right_0;
                }
                else
                {
                    side_0 = 3U;
                    dv_b_0 = quad_2.corner_radii_1.top_left_0;
                    dv_l_0 = quad_2.corner_radii_1.bottom_left_0;
                }
                float _S123 = dv_b_0;
                float _S124 = dv_l_0;
                dv_b_0 = max_t_0;
                dv_l_0 = _S120;
                c_tr_0 = _S121;
                c_br_0 = _S122;
                c_bl_0 = _S123;
                c_tl_0 = _S124;
            }
            if((quad_2.border_style_0) >= 256U)
            {
                style_0 = ((quad_2.border_style_0) >> (side_0 * 2U)) & 3U;
            }
            else
            {
                style_0 = quad_2.border_style_0;
            }
            if((style_0 == 2U) & (dv_b_0 > 0.0f))
            {
                border_color_2[3L] = border_color_2[3L] * dot_coverage_0(dv_l_0, c_tr_0, c_br_0, dv_b_0, c_bl_0, c_tl_0);
            }
            else
            {
                if(style_0 == 3U)
                {
                    if(corner_radius_1 == 0.0f)
                    {
                        border_color_2[3L] = border_color_2[3L] * saturate(0.5f + abs(c_tr_0 - dv_b_0 * 0.5f) - dv_b_0 / 6.0f);
                    }
                    else
                    {
                        border_color_2[3L] = border_color_2[3L] * saturate(0.5f + max(inset_edge_0(corner_to_point_0, corner_radius_1, corner_shape_0, border_0 / 3.0f), - inset_edge_0(corner_to_point_0, corner_radius_1, corner_shape_0, border_0 * 0.66666668653488159f)));
                    }
                }
            }
        }
        else
        {
            style_0 = quad_2.border_style_0;
        }
        if(style_0 == 1U)
        {
            float dash_velocity_1;
            float t_4;
            if(unrounded_0)
            {
                bool is_horizontal_0 = (corner_to_point_0.x * dv_r_0) <= (corner_to_point_0.y * max_t_0);
                if(is_horizontal_0)
                {
                    max_t_0 = dv_r_0;
                }
                float dash_velocity_2 = 0.3333333432674408f / max(max_t_0, 9.9999997473787516e-06f);
                if(is_horizontal_0)
                {
                    t_4 = the_point_0.x;
                }
                else
                {
                    t_4 = the_point_0.y;
                }
                float t_5 = t_4 * dash_velocity_2;
                if(is_horizontal_0)
                {
                    max_t_0 = quad_2.bounds_1.size_0.x;
                }
                else
                {
                    max_t_0 = quad_2.bounds_1.size_0.y;
                }
                float max_t_1 = max_t_0 * dash_velocity_2;
                dash_velocity_1 = dash_velocity_2;
                max_t_0 = max_t_1;
                t_4 = t_5;
            }
            else
            {
                if((quad_2.border_widths_0.top_0) <= 0.0f)
                {
                    max_t_0 = 0.0f;
                }
                else
                {
                    max_t_0 = 0.3333333432674408f / quad_2.border_widths_0.top_0;
                }
                if((quad_2.border_widths_0.right_0) <= 0.0f)
                {
                    dv_r_0 = 0.0f;
                }
                else
                {
                    dv_r_0 = 0.3333333432674408f / quad_2.border_widths_0.right_0;
                }
                if((quad_2.border_widths_0.bottom_0) <= 0.0f)
                {
                    dv_b_0 = 0.0f;
                }
                else
                {
                    dv_b_0 = 0.3333333432674408f / quad_2.border_widths_0.bottom_0;
                }
                if((quad_2.border_widths_0.left_0) <= 0.0f)
                {
                    dv_l_0 = 0.0f;
                }
                else
                {
                    dv_l_0 = 0.3333333432674408f / quad_2.border_widths_0.left_0;
                }
                float _S125 = quad_2.bounds_1.size_0.x;
                float s_t_0 = (_S125 - quad_2.corner_radii_1.top_left_0 - quad_2.corner_radii_1.top_right_0) * max_t_0;
                float _S126 = quad_2.bounds_1.size_0.y;
                float s_r_0 = (_S126 - quad_2.corner_radii_1.top_right_0 - quad_2.corner_radii_1.bottom_right_0) * dv_r_0;
                float s_b_0 = (_S125 - quad_2.corner_radii_1.bottom_right_0 - quad_2.corner_radii_1.bottom_left_0) * dv_b_0;
                float s_l_0 = (_S126 - quad_2.corner_radii_1.bottom_left_0 - quad_2.corner_radii_1.top_left_0) * dv_l_0;
                float corner_dash_velocity_tr_0 = corner_dash_velocity_0(max_t_0, dv_r_0);
                float corner_dash_velocity_br_0 = corner_dash_velocity_0(dv_b_0, dv_r_0);
                float corner_dash_velocity_bl_0 = corner_dash_velocity_0(dv_b_0, dv_l_0);
                float corner_dash_velocity_tl_0 = corner_dash_velocity_0(max_t_0, dv_l_0);
                float _S127 = quad_2.corner_radii_1.top_right_0 * 1.5707963705062866f * corner_dash_velocity_tr_0;
                float _S128 = quad_2.corner_radii_1.bottom_right_0 * 1.5707963705062866f * corner_dash_velocity_br_0;
                float _S129 = quad_2.corner_radii_1.bottom_left_0 * 1.5707963705062866f * corner_dash_velocity_bl_0;
                float _S130 = quad_2.corner_radii_1.top_left_0 * 1.5707963705062866f * corner_dash_velocity_tl_0;
                if(!corner_shapes_round_0(quad_2.corner_shapes_1))
                {
                    if(((quad_2.corner_shapes_1.top_right_1) & 4095U) != 0U)
                    {
                        c_tr_0 = shaped_corner_length_0(quad_2.corner_radii_1.top_right_0, quad_2.corner_shapes_1.top_right_1) * corner_dash_velocity_tr_0;
                    }
                    else
                    {
                        c_tr_0 = _S127;
                    }
                    if(((quad_2.corner_shapes_1.bottom_right_1) & 4095U) != 0U)
                    {
                        c_br_0 = shaped_corner_length_0(quad_2.corner_radii_1.bottom_right_0, quad_2.corner_shapes_1.bottom_right_1) * corner_dash_velocity_br_0;
                    }
                    else
                    {
                        c_br_0 = _S128;
                    }
                    if(((quad_2.corner_shapes_1.bottom_left_1) & 4095U) != 0U)
                    {
                        c_bl_0 = shaped_corner_length_0(quad_2.corner_radii_1.bottom_left_0, quad_2.corner_shapes_1.bottom_left_1) * corner_dash_velocity_bl_0;
                    }
                    else
                    {
                        c_bl_0 = _S129;
                    }
                    if(((quad_2.corner_shapes_1.top_left_1) & 4095U) != 0U)
                    {
                        c_tl_0 = shaped_corner_length_0(quad_2.corner_radii_1.top_left_0, quad_2.corner_shapes_1.top_left_1) * corner_dash_velocity_tl_0;
                    }
                    else
                    {
                        c_tl_0 = _S130;
                    }
                }
                else
                {
                    c_tr_0 = _S127;
                    c_br_0 = _S128;
                    c_bl_0 = _S129;
                    c_tl_0 = _S130;
                }
                float upto_r_0 = s_t_0 + c_tr_0;
                float upto_br_0 = upto_r_0 + s_r_0;
                float upto_bl_0 = upto_br_0 + c_br_0 + s_b_0;
                float upto_l_0 = upto_bl_0 + c_bl_0;
                float upto_tl_0 = upto_l_0 + s_l_0;
                float _S131 = upto_tl_0 + c_tl_0;
                if(is_near_rounded_corner_0)
                {
                    float radians_1 = atan2(_S108, _S107);
                    float _S132 = radians_1 * corner_radius_1;
                    if(_S111)
                    {
                        dash_velocity_1 = radians_1 / 1.5707963705062866f * shaped_corner_length_0(corner_radius_1, corner_shape_0);
                    }
                    else
                    {
                        dash_velocity_1 = _S132;
                    }
                    float t_6;
                    if(_S99 >= 0.0f)
                    {
                        if(_S102)
                        {
                            float _S133 = upto_r_0 - dash_velocity_1 * corner_dash_velocity_tr_0;
                            t_4 = corner_dash_velocity_tr_0;
                            t_6 = _S133;
                        }
                        else
                        {
                            float _S134 = upto_br_0 + dash_velocity_1 * corner_dash_velocity_br_0;
                            t_4 = corner_dash_velocity_br_0;
                            t_6 = _S134;
                        }
                    }
                    else
                    {
                        if(_S101 >= 0.0f)
                        {
                            float _S135 = upto_l_0 - dash_velocity_1 * corner_dash_velocity_bl_0;
                            t_4 = corner_dash_velocity_bl_0;
                            t_6 = _S135;
                        }
                        else
                        {
                            float _S136 = upto_tl_0 + dash_velocity_1 * corner_dash_velocity_tl_0;
                            t_4 = corner_dash_velocity_tl_0;
                            t_6 = _S136;
                        }
                    }
                    dash_velocity_1 = t_4;
                    t_4 = t_6;
                }
                else
                {
                    if(_S107 < _S108)
                    {
                        if(_S102)
                        {
                            float _S137 = (the_point_0.x - quad_2.corner_radii_1.top_left_0) * max_t_0;
                            dash_velocity_1 = max_t_0;
                            t_4 = _S137;
                        }
                        else
                        {
                            float _S138 = upto_bl_0 - (the_point_0.x - quad_2.corner_radii_1.bottom_left_0) * dv_b_0;
                            dash_velocity_1 = dv_b_0;
                            t_4 = _S138;
                        }
                    }
                    else
                    {
                        if(_S100)
                        {
                            float _S139 = upto_tl_0 - (the_point_0.y - quad_2.corner_radii_1.top_left_0) * dv_l_0;
                            dash_velocity_1 = dv_l_0;
                            t_4 = _S139;
                        }
                        else
                        {
                            float _S140 = upto_r_0 + (the_point_0.y - quad_2.corner_radii_1.top_right_0) * dv_r_0;
                            dash_velocity_1 = dv_r_0;
                            t_4 = _S140;
                        }
                    }
                }
                max_t_0 = _S131;
            }
            if(unrounded_0)
            {
                dv_r_0 = 0.66666668653488159f;
            }
            else
            {
                dv_r_0 = 0.0f;
            }
            float max_t_2 = max_t_0 - dv_r_0;
            if(max_t_2 >= 1.0f)
            {
                border_color_2[3L] = border_color_2[3L] * dash_alpha_0(t_4, max_t_2 / floor(max_t_2), 0.66666668653488159f, dash_velocity_1, 0.5f);
            }
            else
            {
                if(unrounded_0)
                {
                    float dash_gap_0 = max_t_2 - 0.66666668653488159f;
                    if(dash_gap_0 > 0.0f)
                    {
                        border_color_2[3L] = border_color_2[3L] * dash_alpha_0(t_4, 0.66666668653488159f + dash_gap_0, 0.66666668653488159f, dash_velocity_1, 0.5f);
                    }
                }
            }
        }
        float inner_coverage_0 = saturate(0.5f - inner_sdf_0);
        float4 below_1 = background_color_0;
        if(_S98)
        {
            below_1[3L] = below_1[3L] * inner_coverage_0;
        }
        border_color_2[3L] = border_color_2[3L] * inner_coverage_0;
        color_7 = over_0(below_1, border_color_2);
    }
    else
    {
        color_7 = _S112;
    }
    return color_7 * float4(1.0f, 1.0f, 1.0f, saturate(0.5f - outer_sdf_0));
}

float2 corner_shape_insets_0(uint word_2)
{
    return float2(float((word_2 >> 12L) & 1023U), float(word_2 >> 22L)) * 0.25f;
}

float shaped_quad_sdf_0(float2 pt_1, Bounds_0 bounds_6, Corners_0 corner_radii_3, CornerShapes_0 shapes_2)
{
    float2 half_size_1 = bounds_6.size_0 / 2.0f;
    float2 center_to_point_3 = pt_1 - (bounds_6.origin_0 + half_size_1);
    float corner_radius_2 = pick_corner_radius_0(center_to_point_3, corner_radii_3);
    float2 corner_to_point_1 = abs(center_to_point_3) - half_size_1;
    uint word_3 = pick_corner_shape_0(center_to_point_3, shapes_2);
    if((word_3 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_1 + corner_radius_2, corner_radius_2);
    }
    float2 inset_2 = corner_shape_insets_0(word_3);
    return max(max(corner_to_point_1.x, corner_to_point_1.y), shaped_corner_piece_0(inset_2 - corner_to_point_1, corner_radius_2, word_3, inset_2));
}

float content_mask_coverage_0(float2 position_7, Bounds_0 mask_1, Corners_0 radii_1, CornerShapes_0 shapes_3)
{
    if(((((radii_1.top_left_0) == 0.0f) & ((radii_1.top_right_0) == 0.0f)) & ((radii_1.bottom_right_0) == 0.0f)) & ((radii_1.bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_7, mask_1, radii_1, shapes_3));
}

float content_mask_coverage_1(float2 position_8, ContentMask_0 mask_2)
{
    return content_mask_coverage_0(position_8, mask_2.bounds_0, mask_2.corner_radii_0, mask_2.corner_shapes_0);
}

float4 blend_color_0(float4 color_8, float coverage_1)
{
    float4 _S141 = color_8;
    _S141[3L] = _S141[3L] * coverage_1;
    return _S141;
}

float4 quad_fragment(QuadVarying_0 input_2) : SV_TARGET
{
    Quad_0 quad_3 = load_quad_0(input_2.quad_id_0);
    return blend_color_0(quad_color_0(quad_3, input_2, (fwidth((input_2.local_position_0)))), content_mask_coverage_1(input_2.position_3.xy, quad_3.content_mask_0));
}
