#include <metal_stdlib>
#include <metal_math>
#include <metal_texture>
using namespace metal;
float float_getPi_0()
{
    return 3.1415927410125732f;
}

float degrees_0(float x_0)
{
    return x_0 * (180.0f / float_getPi_0());
}

struct Bounds_natural_0
{
    packed_float2 origin_0;
    packed_float2 size_0;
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

struct ContentMask_natural_0
{
    Bounds_natural_0 bounds_0;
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
    array<LinearColorStop_0, int(8)> colors_0;
    uint stop_count_0;
    uint flags_0;
    array<float, int(4)> params_0;
    array<float, int(4)> tile_0;
};

struct Edges_0
{
    float top_0;
    float right_0;
    float bottom_0;
    float left_0;
};

struct _Array_natural_vectorx3Cfloatx2C2x3E2_0
{
    array<packed_float2, int(2)> data_0;
};

struct TransformationMatrix_natural_0
{
    _Array_natural_vectorx3Cfloatx2C2x3E2_0 rotation_scale_0;
    packed_float2 translation_0;
};

struct Quad_natural_0
{
    uint order_0;
    uint border_style_0;
    Bounds_natural_0 bounds_1;
    ContentMask_natural_0 content_mask_0;
    Background_0 background_0;
    Hsla_0 border_color_0;
    Corners_0 corner_radii_1;
    Edges_0 border_widths_0;
    TransformationMatrix_natural_0 transformation_0;
    CornerShapes_0 corner_shapes_1;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const packed_float2 device* unit_vertices_0;
    const Quad_natural_0 device* quads_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
};

float2 unit_vertex_0(uint vertex_id_0, KernelContext_0 thread* kernelContext_0)
{
    return float2(*(kernelContext_0->unit_vertices_0+vertex_id_0)) ;
}

uint instance_index_0(uint instance_id_0, uint first_instance_0)
{
    return instance_id_0 + first_instance_0;
}

struct VertexIndices_0
{
    uint vertex_id_1;
    uint instance_id_1;
    uint first_instance_1;
};

uint instance_index_1(const VertexIndices_0 thread* input_0)
{
    return instance_index_0(input_0->instance_id_1, input_0->first_instance_1);
}

struct Bounds_0
{
    float2 origin_0;
    float2 size_0;
};

struct ContentMask_0
{
    Bounds_0 bounds_0;
    Corners_0 corner_radii_0;
    CornerShapes_0 corner_shapes_0;
};

struct TransformationMatrix_0
{
    array<float2, int(2)> rotation_scale_0;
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

Quad_0 load_quad_0(uint index_0, KernelContext_0 thread* kernelContext_1)
{
    Quad_natural_0 _S1 = kernelContext_1->quads_0[index_0];
    Bounds_0 _S2 = { float2(_S1.bounds_1.origin_0) , float2(_S1.bounds_1.size_0)  };
    Bounds_0 _S3 = { float2(_S1.content_mask_0.bounds_0.origin_0) , float2(_S1.content_mask_0.bounds_0.size_0)  };
    ContentMask_0 _S4 = { _S3, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    array<float2, int(2)> _S5 = { { float2(_S1.transformation_0.rotation_scale_0.data_0[int(0)]) , float2(_S1.transformation_0.rotation_scale_0.data_0[int(1)])  } };
    TransformationMatrix_0 _S6 = { _S5, float2(_S1.transformation_0.translation_0)  };
    Quad_0 _S7 = { _S1.order_0, _S1.border_style_0, _S2, _S4, _S1.background_0, _S1.border_color_0, _S1.corner_radii_1, _S1.border_widths_0, _S6, _S1.corner_shapes_1 };
    return _S7;
}

bool is_plain_rect_0(const Quad_0 thread* quad_0)
{
    return (((((((((&quad_0->border_widths_0)->top_0) == 0.0f) & (((&quad_0->border_widths_0)->left_0) == 0.0f)) & (((&quad_0->border_widths_0)->right_0) == 0.0f)) & (((&quad_0->border_widths_0)->bottom_0) == 0.0f)) & (((&quad_0->corner_radii_1)->top_left_0) == 0.0f)) & (((&quad_0->corner_radii_1)->top_right_0) == 0.0f)) & (((&quad_0->corner_radii_1)->bottom_left_0) == 0.0f)) & (((&quad_0->corner_radii_1)->bottom_right_0) == 0.0f);
}

bool is_off_grid_0(const TransformationMatrix_0 thread* transformation_1)
{
    return ((any((transformation_1->rotation_scale_0[int(0)]) != float2(1.0f, 0.0f))) | (any((transformation_1->rotation_scale_0[int(1)]) != float2(0.0f, 1.0f)))) | (any((transformation_1->translation_0) != (round(transformation_1->translation_0))));
}

float2 transform_position_0(float2 local_0, const TransformationMatrix_0 thread* transform_0)
{
    return float2(dot(local_0, transform_0->rotation_scale_0[int(0)]), dot(local_0, transform_0->rotation_scale_0[int(1)])) + transform_0->translation_0;
}

float4 device_position_0(float2 position_0, KernelContext_0 thread* kernelContext_2)
{
    return float4(position_0 / float2(kernelContext_2->Viewport_0->viewport_size_0) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float4 hsla_to_rgba_0(const Hsla_0 thread* hsla_0)
{
    float h_1 = hsla_0->h_0 * 6.0f;
    float _S8 = hsla_0->a_0;
    float c_0 = (1.0f - abs(2.0f * hsla_0->l_0 - 1.0f)) * hsla_0->s_0;
    float x_1 = c_0 * (1.0f - abs(fmod(h_1, 2.0f) - 1.0f));
    float m_0 = hsla_0->l_0 - c_0 / 2.0f;
    float r_0;
    float g_0;
    float b_0;
    if((h_1 >= 0.0f) & (h_1 < 1.0f))
    {
        r_0 = c_0;
        g_0 = x_1;
        b_0 = 0.0f;
    }
    else
    {
        if((h_1 >= 1.0f) & (h_1 < 2.0f))
        {
            r_0 = x_1;
            g_0 = c_0;
            b_0 = 0.0f;
        }
        else
        {
            if((h_1 >= 2.0f) & (h_1 < 3.0f))
            {
                r_0 = 0.0f;
                g_0 = c_0;
                b_0 = x_1;
            }
            else
            {
                if((h_1 >= 3.0f) & (h_1 < 4.0f))
                {
                    r_0 = 0.0f;
                    g_0 = x_1;
                    b_0 = c_0;
                }
                else
                {
                    if((h_1 >= 4.0f) & (h_1 < 5.0f))
                    {
                        r_0 = x_1;
                        g_0 = c_0;
                    }
                    else
                    {
                        r_0 = c_0;
                        g_0 = x_1;
                    }
                    float _S9 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S9;
                }
            }
        }
    }
    thread float4 rgba_0;
    rgba_0.x = r_0 + m_0;
    rgba_0.y = g_0 + m_0;
    rgba_0.z = b_0 + m_0;
    rgba_0.w = _S8;
    return rgba_0;
}

float4 clip_distances_0(float2 position_1, float2 origin_1, float2 size_1)
{
    float2 tl_0 = position_1 - origin_1;
    float2 br_0 = origin_1 + size_1 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, const Bounds_0 thread* mask_0)
{
    return clip_distances_0(position_2, mask_0->origin_0, mask_0->size_0);
}

float gradient_corner_angle_0(uint corner_0, float2 size_2)
{
    float a_1 = degrees_0(atan2(size_2.x, size_2.y));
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

float2 gradient_center_0(const Background_0 thread* background_1, const Bounds_0 thread* box_0)
{
    float2 c_1 = float2(background_1->params_0[int(0)], background_1->params_0[int(1)]);
    float2 _S10 = box_0->origin_0;
    float2 _S11;
    if(((background_1->flags_0) & 32U) != 0U)
    {
        _S11 = c_1;
    }
    else
    {
        _S11 = c_1 * box_0->size_0;
    }
    return _S10 + _S11;
}

float2 radial_radii_0(const Background_0 thread* background_2, float2 center_0, const Bounds_0 thread* bounds_2)
{
    float _S12 = background_2->params_0[int(2)];
    float2 corner_1;
    if((background_2->params_0[int(2)]) >= 0.0f)
    {
        float2 r_1 = float2(_S12, background_2->params_0[int(3)]);
        if(((background_2->flags_0) & 64U) != 0U)
        {
            corner_1 = r_1;
        }
        else
        {
            corner_1 = r_1 * bounds_2->size_0;
        }
        return corner_1;
    }
    uint keyword_0 = uint(- _S12 + 0.5f);
    bool ellipse_0 = (background_2->params_0[int(3)]) > 0.5f;
    float2 to_start_0 = abs(center_0 - bounds_2->origin_0);
    float2 to_end_0 = abs(bounds_2->origin_0 + bounds_2->size_0 - center_0);
    float2 _S13 = min(to_start_0, to_end_0);
    float2 _S14 = max(to_start_0, to_end_0);
    if(keyword_0 == 1U)
    {
        if(ellipse_0)
        {
            corner_1 = _S13;
        }
        else
        {
            corner_1 = float2(min(_S13.x, _S13.y)) ;
        }
        return corner_1;
    }
    if(keyword_0 == 2U)
    {
        if(ellipse_0)
        {
            corner_1 = _S14;
        }
        else
        {
            corner_1 = float2(max(_S14.x, _S14.y)) ;
        }
        return corner_1;
    }
    bool _S15 = keyword_0 == 3U;
    if(_S15)
    {
        corner_1 = _S13;
    }
    else
    {
        corner_1 = _S14;
    }
    if(!ellipse_0)
    {
        return float2(length(corner_1)) ;
    }
    float2 _S16;
    if(_S15)
    {
        _S16 = _S13;
    }
    else
    {
        _S16 = _S14;
    }
    float2 _S17 = max(_S16, float2(9.99999997475242708e-07f) );
    return _S17 * float2(sqrt(dot(corner_1 / _S17, corner_1 / _S17))) ;
}

LinearColorStop_0 load_gradient_stop_0(uint paint_id_0, const Background_0 thread* background_3, uint index_1, KernelContext_0 thread* kernelContext_3)
{
    return (&(kernelContext_3->quads_0+paint_id_0)->background_0)->colors_0[index_1];
}

float gradient_stop_position_0(uint paint_id_1, const Background_0 thread* background_4, uint i_0, float line_length_0, KernelContext_0 thread* kernelContext_4)
{
    LinearColorStop_0 _S18 = load_gradient_stop_0(paint_id_1, background_4, i_0, kernelContext_4);
    uint _S19 = background_4->flags_0;
    float p_0;
    if(((background_4->flags_0) & (1U << (16U + i_0))) != 0U)
    {
        if(line_length_0 > 9.99999997475242708e-07f)
        {
            p_0 = _S18.percentage_0 / line_length_0;
        }
        else
        {
            p_0 = 0.0f;
        }
    }
    else
    {
        if((_S19 & (1U << (24U + i_0))) != 0U)
        {
            uint bits_0 = (as_type<uint>((_S18.percentage_0)));
            float px_0 = (float(as_type<half>((ushort)((bits_0)))));
            float _S20 = (float(as_type<half>((ushort)((bits_0 >> 16U)))));
            if(line_length_0 > 9.99999997475242708e-07f)
            {
                p_0 = px_0 / line_length_0;
            }
            else
            {
                p_0 = 0.0f;
            }
            p_0 = _S20 + p_0;
        }
        else
        {
            p_0 = _S18.percentage_0;
        }
    }
    return p_0;
}

float3 srgb_to_linear_0(float3 color_1)
{
    return mix(color_1 / float3(12.920000076293945f) , pow((color_1 + float3(0.054999999701976776f) ) / float3(1.0549999475479126f) , float3(2.4000000953674316f) ), step(float3(0.040449999272823334f) , color_1));
}

float4 srgb_to_oklab_0(float4 color_2)
{
    float4 _S21 = float4(srgb_to_linear_0(color_2.xyz), color_2.w);
    float _S22 = _S21.x;
    float _S23 = _S21.y;
    float _S24 = _S21.z;
    float l_1 = pow(0.41222146153450012f * _S22 + 0.53633254766464233f * _S23 + 0.051445994526147842f * _S24, 0.3333333432674408f);
    float m_1 = pow(0.21190349757671356f * _S22 + 0.68069952726364136f * _S23 + 0.10739696025848389f * _S24, 0.3333333432674408f);
    float s_1 = pow(0.088302463293075562f * _S22 + 0.28171885013580322f * _S23 + 0.6299787163734436f * _S24, 0.3333333432674408f);
    return float4(0.21045425534248352f * l_1 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_1, 1.9779984951019287f * l_1 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_1, 0.025904037058353424f * l_1 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_1, _S21.w);
}

float4 gradient_stop_color_0(uint paint_id_2, const Background_0 thread* background_5, uint i_1, KernelContext_0 thread* kernelContext_5)
{
    LinearColorStop_0 _S25 = load_gradient_stop_0(paint_id_2, background_5, i_1, kernelContext_5);
    uint _S26 = background_5->color_space_0;
    if((background_5->color_space_0) >= 2U)
    {
        return float4(_S25.color_0.h_0, _S25.color_0.s_0, _S25.color_0.l_0, _S25.color_0.a_0);
    }
    thread Hsla_0 _S27 = _S25.color_0;
    float4 _S28 = hsla_to_rgba_0(&_S27);
    float4 c_2;
    if(_S26 == 1U)
    {
        c_2 = srgb_to_oklab_0(_S28);
    }
    else
    {
        c_2 = _S28;
    }
    return c_2;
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
    float3 v_0 = float3(lab_0.x)  + float3(lab_0.y)  * float3(0.39633777737617493f, -0.10556135326623917f, -0.089484177529811859f) + float3(lab_0.z)  * float3(0.21580375730991364f, -0.063854172825813293f, -1.2914855480194092f);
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
    float3 v_2 = float3((vec<int,3>(sign((lms_1))))) * pow(abs(lms_1), float3(0.3333333432674408f) );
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
    float _S29 = lab_1.x;
    if(_S29 >= 1.0f)
    {
        return float3(1.0f) ;
    }
    if(_S29 <= 0.0f)
    {
        return float3(0.0f) ;
    }
    if((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f)
    {
        return clipped_0;
    }
    float2 _S30 = lab_1.yz;
    float hi_0 = length(_S30);
    float2 _S31 = _S30 / float2(max(hi_0, 9.99999993922529029e-09f)) ;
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
        float3 candidate_0 = float3(_S29, _S31 * float2(mid_0) );
        float3 test_rgb_0 = css_from_ok_0(candidate_0);
        float3 _S32 = saturate(test_rgb_0);
        if(inside_0 & (all(test_rgb_0 == _S32)))
        {
            lo_0 = mid_0;
            j_0 = j_0 + 1U;
            continue;
        }
        float delta_0 = distance(css_to_ok_0(_S32), candidate_0);
        float hi_2;
        float lo_1;
        bool inside_1;
        if(delta_0 < 0.019999999552965164f)
        {
            if((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f)
            {
                clipped_1 = _S32;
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
        clipped_1 = _S32;
        j_0 = j_0 + 1U;
    }
    return clipped_1;
}

float3 linear_to_srgb_0(float3 color_3)
{
    return mix(color_3 * float3(12.920000076293945f) , float3(1.0549999475479126f)  * pow(abs(color_3), float3(0.4166666567325592f) ) - float3(0.054999999701976776f) , step(float3(0.0031308000907301903f) , color_3));
}

float3 css_rgb_0(float3 value_0, uint space_0)
{
    if(space_0 >= 8U)
    {
        float3 _S33 = float3(1.0f) ;
        float3 hue_0 = saturate(abs(fract(float3((value_0.z / 360.0f))  + float3(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * float3(6.0f)  - float3(3.0f) ) - _S33);
        float x_2 = 0.0099999997764825821f * value_0.x;
        float y_0 = 0.0099999997764825821f * value_0.y;
        if(space_0 == 8U)
        {
            return float3(y_0)  + (hue_0 * float3(2.0f)  - _S33) * float3((x_2 * min(y_0, 1.0f - y_0))) ;
        }
        float _S34 = x_2 + y_0;
        if(_S34 >= 1.0f)
        {
            return float3((x_2 / _S34)) ;
        }
        return hue_0 * float3((1.0f - x_2 - y_0))  + float3(x_2) ;
    }
    float3 v_3;
    if(space_0 >= 6U)
    {
        float h_2 = value_0.z * 0.01745329238474369f;
        float _S35 = value_0.y;
        v_3 = float3(value_0.x, _S35 * cos(h_2), _S35 * sin(h_2));
    }
    else
    {
        v_3 = value_0;
    }
    float3 rgb_2;
    if(space_0 == 2U)
    {
        rgb_2 = float3((vec<int,3>(sign((v_3))))) * srgb_to_linear_0(abs(v_3));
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
    float _S36 = left_1.x;
    float _S37 = right_1.x;
    float _S38 = css_borrow_0(_S36, _S37);
    float _S39 = left_1.y;
    float _S40 = right_1.y;
    float _S41 = css_borrow_0(_S39, _S40);
    float _S42 = left_1.z;
    float _S43 = right_1.z;
    float _S44 = css_borrow_0(_S42, _S43);
    float _S45 = left_1.w;
    float _S46 = right_1.w;
    float _S47 = css_borrow_0(_S45, _S46);
    float _S48 = css_borrow_0(_S37, _S36);
    float _S49 = css_borrow_0(_S40, _S39);
    float _S50 = css_borrow_0(_S43, _S42);
    float _S51 = css_borrow_0(_S46, _S45);
    float alpha_0 = mix(_S47, _S51, t_0);
    if(alpha_0 <= 0.0f)
    {
        return float4(0.0f) ;
    }
    thread float3 v_4 = mix(float3(_S38, _S41, _S44) * float3(_S47) , float3(_S48, _S49, _S50) * float3(_S51) , float3(t_0) ) / float3(alpha_0) ;
    if((space_1 >= 6U) & ((_S42 > -9.99999998050644787e+18f) | (_S43 > -9.99999998050644787e+18f)))
    {
        float d_0 = _S50 - _S44;
        bool _S52 = method_0 == 0U;
        bool _S53 = method_0 == 1U;
        bool _S54 = d_0 > 0.0f;
        float d_1;
        if(((_S52 & (d_0 > 180.0f)) | ((_S53 & _S54) & (d_0 < 180.0f))) | ((method_0 == 3U) & _S54))
        {
            d_1 = d_0 - 360.0f;
        }
        else
        {
            if(((_S52 & (d_0 < -180.0f)) | ((_S53 & (d_0 > -180.0f)) & (d_0 <= 0.0f))) | ((method_0 == 2U) & (d_0 < 0.0f)))
            {
                d_1 = d_0 + 360.0f;
            }
            else
            {
                d_1 = d_0;
            }
        }
        v_4.z = _S44 + t_0 * d_1;
    }
    if(space_1 >= 2U)
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return float4(v_4, alpha_0);
}

float4 oklab_to_srgb_0(float4 color_4)
{
    float _S55 = color_4.x;
    float _S56 = color_4.y;
    float _S57 = color_4.z;
    float l_2 = _S55 + 0.39633777737617493f * _S56 + 0.21580375730991364f * _S57;
    float m_2 = _S55 - 0.10556134581565857f * _S56 - 0.063854172825813293f * _S57;
    float s_2 = _S55 - 0.089484177529811859f * _S56 - 1.2914855480194092f * _S57;
    float l_3 = l_2 * l_2 * l_2;
    float m_3 = m_2 * m_2 * m_2;
    float s_3 = s_2 * s_2 * s_2;
    return float4(linear_to_srgb_0(float3(4.0767416954040527f * l_3 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_3, -1.2684379816055298f * l_3 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_3, -0.0041960864327847958f * l_3 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_3)), color_4.w);
}

float4 gradient_ramp_0(uint paint_id_3, const Background_0 thread* background_6, float t_1, float line_length_1, KernelContext_0 thread* kernelContext_6)
{
    uint _S58 = min(background_6->stop_count_0, 8U);
    if(_S58 == 0U)
    {
        return float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    float _S59 = gradient_stop_position_0(paint_id_3, background_6, 0U, line_length_1, kernelContext_6);
    uint _S60 = background_6->flags_0;
    float _S61;
    if(((background_6->flags_0) & 1U) != 0U)
    {
        float _S62 = gradient_stop_position_0(paint_id_3, background_6, _S58 - 1U, line_length_1, kernelContext_6);
        float span_0 = _S62 - _S59;
        if(span_0 > 9.99999997475242708e-07f)
        {
            _S61 = _S59 + fract((t_1 - _S59) / span_0) * span_0;
        }
        else
        {
            _S61 = t_1;
        }
    }
    else
    {
        _S61 = t_1;
    }
    uint _S63 = min(1U, _S58 - 1U);
    float prev_0;
    float local_1;
    float local_2;
    uint start_0;
    uint low_0;
    uint high_0;
    if((_S60 & 16384U) != 0U)
    {
        start_0 = 0U;
        prev_0 = _S59;
        low_0 = 0U;
        high_0 = _S63;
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
            if(j_1 >= _S58)
            {
                local_2 = local_1;
                break;
            }
            LinearColorStop_0 _S64 = load_gradient_stop_0(paint_id_3, background_6, j_1, kernelContext_6);
            if((_S64.color_0.h_0) < -1.50000003006131601e+20f)
            {
                local_2 = local_1;
                uint _S65 = j_1 + 1U;
                local_1 = local_2;
                j_1 = _S65;
                continue;
            }
            float _S66 = gradient_stop_position_0(paint_id_3, background_6, j_1, line_length_1, kernelContext_6);
            float _S67 = _S61 + 9.99999997475242708e-07f;
            if(_S67 >= _S66)
            {
                local_2 = 1.0f;
            }
            else
            {
                if(_S61 > prev_0)
                {
                    float _S68 = _S66 - prev_0;
                    float local_3 = (_S61 - prev_0) / _S68;
                    if(j_1 > (start_0 + 1U))
                    {
                        float _S69 = gradient_stop_position_0(paint_id_3, background_6, j_1 - 1U, line_length_1, kernelContext_6);
                        float hint_0 = (_S69 - prev_0) / _S68;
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
            if(_S67 < _S66)
            {
                low_0 = start_0;
                high_0 = j_1;
                break;
            }
            uint _S70 = start_0;
            start_0 = j_1;
            prev_0 = _S66;
            low_0 = _S70;
            high_0 = j_1;
            uint _S65 = j_1 + 1U;
            local_1 = local_2;
            j_1 = _S65;
        }
    }
    else
    {
        prev_0 = _S59;
        start_0 = 0U;
        low_0 = _S63;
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
            if((high_0 >= _S58) | ((_S61 + 9.99999997475242708e-07f) < prev_0))
            {
                break;
            }
            float _S71 = gradient_stop_position_0(paint_id_3, background_6, high_0, line_length_1, kernelContext_6);
            uint _S72 = high_0 - 1U;
            if(_S71 > (prev_0 + 9.99999997475242708e-07f))
            {
                local_1 = saturate((_S61 - prev_0) / (_S71 - prev_0));
            }
            else
            {
                local_1 = 1.0f;
            }
            uint _S73 = high_0 + 1U;
            prev_0 = _S71;
            start_0 = _S72;
            low_0 = high_0;
            high_0 = _S73;
        }
        uint _S74 = low_0;
        low_0 = start_0;
        high_0 = _S74;
        local_2 = local_1;
    }
    float4 _S75 = gradient_stop_color_0(paint_id_3, background_6, low_0, kernelContext_6);
    float4 _S76 = gradient_stop_color_0(paint_id_3, background_6, high_0, kernelContext_6);
    float4 color_5 = css_pair_0(_S75, _S76, local_2, background_6->color_space_0, (_S60 >> 12U) & 3U);
    if((background_6->color_space_0) == 1U)
    {
        return oklab_to_srgb_0(color_5);
    }
    return color_5;
}

float4 gradient_dither_0(float4 color_6, float2 position_3)
{
    thread float4 _S77 = color_6;
    if((color_6.w) <= 0.0f)
    {
        return _S77;
    }
    float2 seed_0 = position_3 * float2(0.6180340051651001f) ;
    float tri_0 = fract(sin(dot(seed_0, float2(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + fract(sin(dot(seed_0, float2(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    _S77.xyz = _S77.xyz + float3((tri_0 * 2.0f / 255.0f)) ;
    _S77.w = _S77.w + tri_0 * 3.0f / 255.0f;
    return _S77;
}

float4 gradient_color_0(uint paint_id_4, const Background_0 thread* background_7, float2 position_4, const Bounds_0 thread* bounds_3, float4 solid_color_0, KernelContext_0 thread* kernelContext_7)
{
    thread float4 _S78 = solid_color_0;
    thread Bounds_0 box_1 = *bounds_3;
    uint _S79 = background_7->flags_0;
    float2 _S80;
    if(((background_7->flags_0) & 2U) != 0U)
    {
        thread float2 tile_size_0 = float2(background_7->tile_0[int(0)], background_7->tile_0[int(1)]);
        if((_S79 & 128U) != 0U)
        {
            tile_size_0.x = tile_size_0.x * bounds_3->size_0.x;
        }
        if((_S79 & 256U) != 0U)
        {
            tile_size_0.y = tile_size_0.y * bounds_3->size_0.y;
        }
        tile_size_0 = max(tile_size_0, float2(0.0010000000474974513f) );
        thread float2 tile_offset_0 = float2(background_7->tile_0[int(2)], background_7->tile_0[int(3)]);
        if((_S79 & 512U) != 0U)
        {
            tile_offset_0.x = tile_offset_0.x * (bounds_3->size_0.x - tile_size_0.x);
        }
        if((_S79 & 1024U) != 0U)
        {
            tile_offset_0.y = tile_offset_0.y * (bounds_3->size_0.y - tile_size_0.y);
        }
        float2 _S81 = bounds_3->origin_0;
        float2 relative_0 = position_4 - bounds_3->origin_0 - tile_offset_0;
        float _S82 = relative_0.x;
        float _S83 = relative_0.y;
        if((((_S79 & 8U) != 0U) & ((_S82 < 0.0f) | (_S82 >= (tile_size_0.x)))) | (((_S79 & 16U) != 0U) & ((_S83 < 0.0f) | (_S83 >= (tile_size_0.y)))))
        {
            return float4(0.0f, 0.0f, 0.0f, 0.0f);
        }
        float2 _S84 = _S81 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        (&box_1)->size_0 = tile_size_0;
        _S80 = _S84;
    }
    else
    {
        _S80 = position_4;
    }
    float t_2;
    float line_length_2;
    switch(background_7->tag_0)
    {
    default:
        {
            return _S78;
        }
    case 1U:
        {
            float _S85 = background_7->gradient_angle_or_pattern_height_0;
            if((_S79 & 4U) != 0U)
            {
                t_2 = gradient_corner_angle_0(uint(_S85), (&box_1)->size_0);
            }
            else
            {
                t_2 = _S85;
            }
            float radians_0 = fmod(t_2, 360.0f) * 0.01745329238474369f;
            float _S86 = sin(radians_0);
            float _S87 = cos(radians_0);
            float line_length_3 = abs((&box_1)->size_0.x * _S86) + abs((&box_1)->size_0.y * _S87);
            t_2 = dot(_S80 - ((&box_1)->origin_0 + (&box_1)->size_0 * float2(0.5f) ), float2(_S86, - _S87)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
            break;
        }
    case 4U:
        {
            thread Bounds_0 _S88 = box_1;
            float2 _S89 = gradient_center_0(background_7, &_S88);
            thread Bounds_0 _S90 = box_1;
            float2 _S91 = radial_radii_0(background_7, _S89, &_S90);
            float2 _S92 = max(_S91, float2(9.99999997475242708e-07f) );
            float _S93 = max(_S92.x, _S92.y);
            t_2 = length((_S80 - _S89) / _S92);
            line_length_2 = _S93;
            break;
        }
    case 5U:
        {
            thread Bounds_0 _S94 = box_1;
            float2 _S95 = gradient_center_0(background_7, &_S94);
            float2 spoke_0 = _S80 - _S95;
            t_2 = fract((atan2(spoke_0.x, - spoke_0.y) - background_7->gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
            break;
        }
    case 2U:
        {
            float pattern_width_0 = background_7->gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            float pattern_height_0 = pattern_width_0 + fmod(background_7->gradient_angle_or_pattern_height_0, 65535.0f) / 255.0f;
            float _S96 = sin(0.78539818525314331f);
            float pattern_period_0 = pattern_height_0 * _S96;
            float pattern_0 = fmod(dot(_S80 - bounds_3->origin_0, float2(cos(0.78539818525314331f), _S96)), pattern_period_0);
            _S78.w = _S78.w * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S78;
        }
    case 3U:
        {
            float2 relative_position_0 = _S80 - bounds_3->origin_0;
            _S78.w = _S78.w * saturate(fmod(floor(relative_position_0.x / background_7->gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_7->gradient_angle_or_pattern_height_0), 2.0f));
            return _S78;
        }
    }
    float4 _S97 = gradient_ramp_0(paint_id_4, background_7, t_2, line_length_2, kernelContext_7);
    return gradient_dither_0(_S97, _S80);
}

float plain_rect_coverage_0(float2 local_position_0, float2 local_step_0, const Bounds_0 thread* bounds_4)
{
    float2 coverage_0 = saturate(min(local_position_0 - bounds_4->origin_0, bounds_4->origin_0 + bounds_4->size_0 - local_position_0) / max(local_step_0, float2(9.9999997473787516e-05f) ) + float2(0.5f) );
    return coverage_0.x * coverage_0.y;
}

float pick_corner_radius_0(float2 center_to_point_0, const Corners_0 thread* corner_radii_2)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2->top_left_0;
        }
        else
        {
            return corner_radii_2->bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2->top_right_0;
        }
        else
        {
            return corner_radii_2->bottom_right_0;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, const CornerShapes_0 thread* shapes_0)
{
    uint _S98;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S98 = shapes_0->top_left_1;
        }
        else
        {
            _S98 = shapes_0->bottom_left_1;
        }
        return _S98;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S98 = shapes_0->top_right_1;
    }
    else
    {
        _S98 = shapes_0->bottom_right_1;
    }
    return _S98;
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

float shape_pow_0(float x_3, float e_0)
{
    float _S99;
    if(x_3 <= 0.0f)
    {
        _S99 = 0.0f;
    }
    else
    {
        _S99 = exp2(e_0 * log2(x_3));
    }
    return _S99;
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
    float _S100 = inset_0.x;
    float _S101 = inset_0.y;
    float start_1;
    float2 a_4;
    float2 b_3;
    if((_S100 > 0.0f) | (_S101 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_3 - 0.70710676908493042f);
        float d_2 = clamp(_S100 - _S101, - r_2, r_2);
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
        float2 b_4 = b_2 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S100) ;
        a_4 = a_3 + normalize(float2(1.0f - start_1, start_1)) * float2(_S101) ;
        b_3 = b_4;
    }
    else
    {
        a_4 = a_3;
        b_3 = b_2;
    }
    float _S102 = a_4.x;
    float _S103 = b_3.x;
    float _S104 = _S102 - _S103;
    float _S105 = b_3.y;
    float _S106 = a_4.y;
    float _S107 = _S105 - _S106;
    float2 axes_0 = float2(_S104, _S107);
    if((_S104 <= 0.0f) | (_S107 <= 0.0f))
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
        a_4 = (float2(_S102, _S105) - q_0) / axes_0;
    }
    else
    {
        a_4 = (q_0 - float2(_S103, _S106)) / axes_0;
    }
    float2 _S108 = max(a_4, float2(0.0f) );
    float _S109 = _S108.x;
    float _S110 = _S108.y;
    float _S111 = max(_S109, _S110);
    if(_S111 <= 0.0f)
    {
        float _S112 = min(_S104, _S107);
        if(convex_0)
        {
            start_1 = - _S112;
        }
        else
        {
            start_1 = _S112;
        }
        return start_1;
    }
    float l_4 = _S111 * shape_pow_0(shape_pow_0(_S109 / _S111, n_0) + shape_pow_0(_S110 / _S111, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S113 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S109 / l_4, _S113), shape_pow_0(_S110 / l_4, _S113));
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
    float _S114 = max(radius_0, r0_0);
    float _S115 = max(_S114, span_1 - max(radius_0, r1_0));
    float a_5 = _S114 - radius_0;
    float _S116 = max(0.0f, r1_0 - radius_0);
    float arc0_0 = 0.78539818525314331f * a_5;
    float arc1_0 = 0.78539818525314331f * _S116;
    float total_0 = arc0_0 + _S115 - _S114 + arc1_0;
    float _S117 = arc0_0 + along_0 - _S114;
    float s_5;
    if((along_0 < _S114) & (a_5 > 0.0f))
    {
        s_5 = arc0_0 - a_5 * atan2(_S114 - along_0, max(0.0f, r0_0 - depth_0));
    }
    else
    {
        if((along_0 > _S115) & (_S116 > 0.0f))
        {
            s_5 = total_0 - arc1_0 + _S116 * atan2(along_0 - _S115, max(0.0f, r1_0 - depth_0));
        }
        else
        {
            s_5 = _S117;
        }
    }
    bool _S118 = total_0 <= w_0;
    if((_S118 & (a_5 == 0.0f)) & (_S116 == 0.0f))
    {
        return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), float2(span_1 * 0.5f, radius_0)));
    }
    float _S119 = max(1.0f, floor(total_0 / (2.0f * w_0) + 0.5f));
    float _S120 = max(9.9999997473787516e-06f, total_0 / _S119);
    float at_0;
    if(_S118)
    {
        at_0 = total_0 * 0.5f;
    }
    else
    {
        at_0 = clamp(floor(s_5 / _S120 + 0.5f), 0.0f, _S119) * _S120;
    }
    float2 _S121 = float2(_S114 + at_0 - arc0_0, radius_0);
    float2 center_1;
    if(at_0 < arc0_0)
    {
        float angle_0 = (arc0_0 - at_0) / max(a_5, 9.9999997473787516e-06f);
        center_1 = float2(_S114 - a_5 * sin(angle_0), r0_0 - a_5 * cos(angle_0));
    }
    else
    {
        if(at_0 > (total_0 - arc1_0))
        {
            float angle_1 = (at_0 - total_0 + arc1_0) / max(_S116, 9.9999997473787516e-06f);
            center_1 = float2(_S115 + _S116 * sin(angle_1), r1_0 - _S116 * cos(angle_1));
        }
        else
        {
            center_1 = _S121;
        }
    }
    return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), center_1));
}

float inset_edge_0(float2 q_1, float r_3, uint shape_0, float2 inset_1)
{
    float _S122 = inset_1.x;
    float _S123 = inset_1.y;
    float _S124 = max(q_1.x + _S122, q_1.y + _S123);
    if(shape_0 != 0U)
    {
        return max(_S124, shaped_corner_piece_0(- q_1, r_3, shape_0, inset_1));
    }
    float2 _S125 = float2(r_3) ;
    float2 d_3 = q_1 + _S125;
    if((((d_3.x) > 0.0f) & ((d_3.y) > 0.0f)) & (r_3 > (max(_S122, _S123))))
    {
        return - quarter_ellipse_sdf_0(d_3, _S125 - inset_1);
    }
    return _S124;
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

bool corner_shapes_round_0(const CornerShapes_0 thread* shapes_1)
{
    return (((((shapes_1->top_left_1) | (shapes_1->top_right_1)) | (shapes_1->bottom_right_1)) | (shapes_1->bottom_left_1)) & 4095U) == 0U;
}

float shaped_corner_length_0(float r_4, uint word_1)
{
    float h_4 = float((word_1 & 4095U) - 1U) / 4094.0f;
    float _S126 = 1.0f - h_4;
    return 2.0f * r_4 * sqrt(h_4 * h_4 + _S126 * _S126);
}

float dash_alpha_0(float t_3, float period_0, float length_0, float dash_velocity_0, float antialias_threshold_0)
{
    float half_period_0 = period_0 / 2.0f;
    float half_length_0 = length_0 / 2.0f;
    return saturate(antialias_threshold_0 - (abs(fmod(t_3 + half_period_0 - half_length_0, period_0) - half_period_0) - half_length_0) / dash_velocity_0);
}

float4 over_0(float4 below_0, float4 above_0)
{
    float _S127 = above_0.w;
    float _S128 = below_0.w;
    float _S129 = 1.0f - _S127;
    float alpha_1 = _S127 + _S128 * _S129;
    float3 premultiplied_0 = above_0.xyz * float3(_S127)  + below_0.xyz * float3(_S128)  * float3(_S129) ;
    float _S130;
    if(alpha_1 == 0.0f)
    {
        _S130 = 1.0f;
    }
    else
    {
        _S130 = alpha_1;
    }
    return float4(premultiplied_0 / float3(_S130) , alpha_1);
}

struct QuadVarying_0
{
    float4 position_5;
    uint quad_id_0;
    float2 local_position_1;
    float4 border_color_1;
    float4 background_solid_0;
};

float4 quad_color_0(const Quad_0 thread* quad_1, const QuadVarying_0 thread* input_1, float2 local_step_1, KernelContext_0 thread* kernelContext_8)
{
    float2 _S131 = input_1->local_position_1;
    float4 _S132 = gradient_color_0(input_1->quad_id_0, &quad_1->background_0, input_1->local_position_1, &quad_1->bounds_1, input_1->background_solid_0, kernelContext_8);
    thread float4 interior_color_0;
    bool _S133 = (((&quad_1->background_0)->flags_0) & 2048U) != 0U;
    float4 color_7;
    if(_S133)
    {
        color_7 = float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    else
    {
        color_7 = _S132;
    }
    interior_color_0 = color_7;
    float _S134 = (&quad_1->corner_radii_1)->top_left_0;
    float _S135 = (&quad_1->corner_radii_1)->top_right_0;
    float _S136 = (&quad_1->corner_radii_1)->bottom_left_0;
    float _S137 = (&quad_1->corner_radii_1)->bottom_right_0;
    bool unrounded_0 = (((((&quad_1->corner_radii_1)->top_left_0) == 0.0f) & (((&quad_1->corner_radii_1)->top_right_0) == 0.0f)) & (((&quad_1->corner_radii_1)->bottom_left_0) == 0.0f)) & (((&quad_1->corner_radii_1)->bottom_right_0) == 0.0f);
    bool _S138 = is_plain_rect_0(quad_1);
    if(_S138)
    {
        bool _S139 = is_off_grid_0(&quad_1->transformation_0);
        if(_S139)
        {
            float _S140 = plain_rect_coverage_0(_S131, local_step_1, &quad_1->bounds_1);
            interior_color_0.w = interior_color_0.w * _S140;
        }
        return interior_color_0;
    }
    float2 _S141 = (&quad_1->bounds_1)->size_0;
    float2 half_size_0 = (&quad_1->bounds_1)->size_0 / float2(2.0f) ;
    float2 the_point_0 = _S131 - (&quad_1->bounds_1)->origin_0;
    float2 center_to_point_2 = the_point_0 - half_size_0;
    float _S142 = pick_corner_radius_0(center_to_point_2, &quad_1->corner_radii_1);
    float _S143 = center_to_point_2.x;
    bool _S144 = _S143 < 0.0f;
    float max_t_0;
    if(_S144)
    {
        max_t_0 = (&quad_1->border_widths_0)->left_0;
    }
    else
    {
        max_t_0 = (&quad_1->border_widths_0)->right_0;
    }
    float _S145 = center_to_point_2.y;
    bool _S146 = _S145 < 0.0f;
    float dv_r_0;
    if(_S146)
    {
        dv_r_0 = (&quad_1->border_widths_0)->top_0;
    }
    else
    {
        dv_r_0 = (&quad_1->border_widths_0)->bottom_0;
    }
    float2 border_0 = float2(max_t_0, dv_r_0);
    bool _S147 = max_t_0 == 0.0f;
    float inner_sdf_0;
    if(_S147)
    {
        inner_sdf_0 = -0.5f;
    }
    else
    {
        inner_sdf_0 = max_t_0;
    }
    bool _S148 = dv_r_0 == 0.0f;
    float dv_b_0;
    if(_S148)
    {
        dv_b_0 = -0.5f;
    }
    else
    {
        dv_b_0 = dv_r_0;
    }
    float2 reduced_border_0 = float2(inner_sdf_0, dv_b_0);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S149 = quad_1->border_style_0;
    float4 _S150 = input_1->border_color_1;
    if((unrounded_0 & ((quad_1->border_style_0) == 0U)) & ((input_1->border_color_1.w) == 1.0f))
    {
        float2 edge_0 = corner_to_point_0 + reduced_border_0;
        float _S151 = max(edge_0.x, edge_0.y);
        if(_S151 < -0.5f)
        {
            return interior_color_0;
        }
        if((_S151 >= 0.5f) & ((max(corner_to_point_0.x, corner_to_point_0.y)) <= -0.5f))
        {
            return _S150;
        }
    }
    float2 _S152 = - corner_to_point_0;
    uint corner_shape_0;
    if((_S142 > 0.0f) & (all(_S152 < (float2((_S142 + max(max_t_0, dv_r_0))) ))))
    {
        uint _S153 = pick_corner_shape_0(center_to_point_2, &quad_1->corner_shapes_1);
        corner_shape_0 = _S153 & 4095U;
    }
    else
    {
        corner_shape_0 = 0U;
    }
    float2 corner_center_to_point_1 = corner_to_point_0 + float2(_S142) ;
    float _S154 = corner_center_to_point_1.x;
    float _S155 = corner_center_to_point_1.y;
    bool is_near_rounded_corner_0 = (_S154 >= 0.0f) & (_S155 >= 0.0f);
    float2 straight_border_inner_corner_to_point_0 = corner_to_point_0 + reduced_border_0;
    float _S156 = straight_border_inner_corner_to_point_0.x;
    float _S157 = straight_border_inner_corner_to_point_0.y;
    bool is_beyond_inner_straight_border_0 = (_S156 > 0.0f) | (_S157 > 0.0f);
    bool _S158 = corner_shape_0 != 0U;
    if(((_S156 < -0.5f) & (_S157 < -0.5f)) & (!(is_near_rounded_corner_0 | _S158)))
    {
        return interior_color_0;
    }
    float outer_sdf_0;
    if(corner_shape_0 == 0U)
    {
        outer_sdf_0 = quad_sdf_impl_0(corner_center_to_point_1, _S142);
    }
    else
    {
        outer_sdf_0 = max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(_S152, _S142, corner_shape_0, float2(0.0f, 0.0f)));
    }
    if(_S158)
    {
        if(_S147 & _S148)
        {
            inner_sdf_0 = - (outer_sdf_0 + inner_sdf_0);
        }
        else
        {
            inner_sdf_0 = - max(max(_S156, _S157), shaped_corner_piece_0(_S152, _S142, corner_shape_0, border_0));
        }
    }
    else
    {
        if((_S154 <= 0.0f) | (_S155 <= 0.0f))
        {
            inner_sdf_0 = - max(_S156, _S157);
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
                    inner_sdf_0 = quarter_ellipse_sdf_0(corner_center_to_point_1, max(float2(0.0f, 0.0f), float2(_S142, _S142) - reduced_border_0));
                }
            }
        }
    }
    float4 _S159 = interior_color_0;
    if((max(inner_sdf_0, outer_sdf_0)) < 0.5f)
    {
        thread float4 border_color_2 = _S150;
        float dv_l_0;
        float c_tr_0;
        float c_br_0;
        float c_bl_0;
        float c_tl_0;
        uint style_0;
        if(_S149 >= 2U)
        {
            float _S160 = corner_to_point_0.x;
            float _S161 = corner_to_point_0.y;
            float _S162 = the_point_0.x;
            float _S163 = - _S161;
            float _S164 = _S141.x;
            uint side_0;
            if((_S160 * dv_r_0) <= (_S161 * max_t_0))
            {
                if(_S145 >= 0.0f)
                {
                    side_0 = 2U;
                    dv_b_0 = _S136;
                    dv_l_0 = _S137;
                }
                else
                {
                    side_0 = 0U;
                    dv_b_0 = _S134;
                    dv_l_0 = _S135;
                }
                float _S165 = dv_b_0;
                float _S166 = dv_l_0;
                dv_b_0 = dv_r_0;
                dv_l_0 = _S162;
                c_tr_0 = _S163;
                c_br_0 = _S164;
                c_bl_0 = _S165;
                c_tl_0 = _S166;
            }
            else
            {
                float _S167 = the_point_0.y;
                float _S168 = - _S160;
                float _S169 = _S141.y;
                if(_S143 >= 0.0f)
                {
                    side_0 = 1U;
                    dv_b_0 = _S135;
                    dv_l_0 = _S137;
                }
                else
                {
                    side_0 = 3U;
                    dv_b_0 = _S134;
                    dv_l_0 = _S136;
                }
                float _S170 = dv_b_0;
                float _S171 = dv_l_0;
                dv_b_0 = max_t_0;
                dv_l_0 = _S167;
                c_tr_0 = _S168;
                c_br_0 = _S169;
                c_bl_0 = _S170;
                c_tl_0 = _S171;
            }
            if(_S149 >= 256U)
            {
                style_0 = (_S149 >> (side_0 * 2U)) & 3U;
            }
            else
            {
                style_0 = _S149;
            }
            if((style_0 == 2U) & (dv_b_0 > 0.0f))
            {
                border_color_2.w = border_color_2.w * dot_coverage_0(dv_l_0, c_tr_0, c_br_0, dv_b_0, c_bl_0, c_tl_0);
            }
            else
            {
                if(style_0 == 3U)
                {
                    if(_S142 == 0.0f)
                    {
                        border_color_2.w = border_color_2.w * saturate(0.5f + abs(c_tr_0 - dv_b_0 * 0.5f) - dv_b_0 / 6.0f);
                    }
                    else
                    {
                        border_color_2.w = border_color_2.w * saturate(0.5f + max(inset_edge_0(corner_to_point_0, _S142, corner_shape_0, border_0 / float2(3.0f) ), - inset_edge_0(corner_to_point_0, _S142, corner_shape_0, border_0 * float2(0.66666668653488159f) )));
                    }
                }
            }
        }
        else
        {
            style_0 = _S149;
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
                    max_t_0 = _S141.x;
                }
                else
                {
                    max_t_0 = _S141.y;
                }
                float max_t_1 = max_t_0 * dash_velocity_2;
                dash_velocity_1 = dash_velocity_2;
                max_t_0 = max_t_1;
                t_4 = t_5;
            }
            else
            {
                float _S172 = (&quad_1->border_widths_0)->top_0;
                float _S173 = (&quad_1->border_widths_0)->right_0;
                float _S174 = (&quad_1->border_widths_0)->bottom_0;
                float _S175 = (&quad_1->border_widths_0)->left_0;
                if(((&quad_1->border_widths_0)->top_0) <= 0.0f)
                {
                    max_t_0 = 0.0f;
                }
                else
                {
                    max_t_0 = 0.3333333432674408f / _S172;
                }
                if(_S173 <= 0.0f)
                {
                    dv_r_0 = 0.0f;
                }
                else
                {
                    dv_r_0 = 0.3333333432674408f / _S173;
                }
                if(_S174 <= 0.0f)
                {
                    dv_b_0 = 0.0f;
                }
                else
                {
                    dv_b_0 = 0.3333333432674408f / _S174;
                }
                if(_S175 <= 0.0f)
                {
                    dv_l_0 = 0.0f;
                }
                else
                {
                    dv_l_0 = 0.3333333432674408f / _S175;
                }
                float _S176 = _S141.x;
                float s_t_0 = (_S176 - _S134 - _S135) * max_t_0;
                float _S177 = _S141.y;
                float s_r_0 = (_S177 - _S135 - _S137) * dv_r_0;
                float s_b_0 = (_S176 - _S137 - _S136) * dv_b_0;
                float s_l_0 = (_S177 - _S136 - _S134) * dv_l_0;
                float corner_dash_velocity_tr_0 = corner_dash_velocity_0(max_t_0, dv_r_0);
                float corner_dash_velocity_br_0 = corner_dash_velocity_0(dv_b_0, dv_r_0);
                float corner_dash_velocity_bl_0 = corner_dash_velocity_0(dv_b_0, dv_l_0);
                float corner_dash_velocity_tl_0 = corner_dash_velocity_0(max_t_0, dv_l_0);
                float _S178 = _S135 * 1.5707963705062866f * corner_dash_velocity_tr_0;
                float _S179 = _S137 * 1.5707963705062866f * corner_dash_velocity_br_0;
                float _S180 = _S136 * 1.5707963705062866f * corner_dash_velocity_bl_0;
                float _S181 = _S134 * 1.5707963705062866f * corner_dash_velocity_tl_0;
                bool _S182 = corner_shapes_round_0(&quad_1->corner_shapes_1);
                if(!_S182)
                {
                    uint _S183 = (&quad_1->corner_shapes_1)->top_right_1;
                    if((((&quad_1->corner_shapes_1)->top_right_1) & 4095U) != 0U)
                    {
                        c_tr_0 = shaped_corner_length_0(_S135, _S183) * corner_dash_velocity_tr_0;
                    }
                    else
                    {
                        c_tr_0 = _S178;
                    }
                    uint _S184 = (&quad_1->corner_shapes_1)->bottom_right_1;
                    if((((&quad_1->corner_shapes_1)->bottom_right_1) & 4095U) != 0U)
                    {
                        c_br_0 = shaped_corner_length_0(_S137, _S184) * corner_dash_velocity_br_0;
                    }
                    else
                    {
                        c_br_0 = _S179;
                    }
                    uint _S185 = (&quad_1->corner_shapes_1)->bottom_left_1;
                    if((((&quad_1->corner_shapes_1)->bottom_left_1) & 4095U) != 0U)
                    {
                        c_bl_0 = shaped_corner_length_0(_S136, _S185) * corner_dash_velocity_bl_0;
                    }
                    else
                    {
                        c_bl_0 = _S180;
                    }
                    uint _S186 = (&quad_1->corner_shapes_1)->top_left_1;
                    if((((&quad_1->corner_shapes_1)->top_left_1) & 4095U) != 0U)
                    {
                        c_tl_0 = shaped_corner_length_0(_S134, _S186) * corner_dash_velocity_tl_0;
                    }
                    else
                    {
                        c_tl_0 = _S181;
                    }
                }
                else
                {
                    c_tr_0 = _S178;
                    c_br_0 = _S179;
                    c_bl_0 = _S180;
                    c_tl_0 = _S181;
                }
                float upto_r_0 = s_t_0 + c_tr_0;
                float upto_br_0 = upto_r_0 + s_r_0;
                float upto_bl_0 = upto_br_0 + c_br_0 + s_b_0;
                float upto_l_0 = upto_bl_0 + c_bl_0;
                float upto_tl_0 = upto_l_0 + s_l_0;
                float _S187 = upto_tl_0 + c_tl_0;
                if(is_near_rounded_corner_0)
                {
                    float radians_1 = atan2(_S155, _S154);
                    float _S188 = radians_1 * _S142;
                    if(_S158)
                    {
                        dash_velocity_1 = radians_1 / 1.5707963705062866f * shaped_corner_length_0(_S142, corner_shape_0);
                    }
                    else
                    {
                        dash_velocity_1 = _S188;
                    }
                    float t_6;
                    if(_S143 >= 0.0f)
                    {
                        if(_S146)
                        {
                            float _S189 = upto_r_0 - dash_velocity_1 * corner_dash_velocity_tr_0;
                            t_4 = corner_dash_velocity_tr_0;
                            t_6 = _S189;
                        }
                        else
                        {
                            float _S190 = upto_br_0 + dash_velocity_1 * corner_dash_velocity_br_0;
                            t_4 = corner_dash_velocity_br_0;
                            t_6 = _S190;
                        }
                    }
                    else
                    {
                        if(_S145 >= 0.0f)
                        {
                            float _S191 = upto_l_0 - dash_velocity_1 * corner_dash_velocity_bl_0;
                            t_4 = corner_dash_velocity_bl_0;
                            t_6 = _S191;
                        }
                        else
                        {
                            float _S192 = upto_tl_0 + dash_velocity_1 * corner_dash_velocity_tl_0;
                            t_4 = corner_dash_velocity_tl_0;
                            t_6 = _S192;
                        }
                    }
                    dash_velocity_1 = t_4;
                    t_4 = t_6;
                }
                else
                {
                    if(_S154 < _S155)
                    {
                        if(_S146)
                        {
                            float _S193 = (the_point_0.x - _S134) * max_t_0;
                            dash_velocity_1 = max_t_0;
                            t_4 = _S193;
                        }
                        else
                        {
                            float _S194 = upto_bl_0 - (the_point_0.x - _S136) * dv_b_0;
                            dash_velocity_1 = dv_b_0;
                            t_4 = _S194;
                        }
                    }
                    else
                    {
                        if(_S144)
                        {
                            float _S195 = upto_tl_0 - (the_point_0.y - _S134) * dv_l_0;
                            dash_velocity_1 = dv_l_0;
                            t_4 = _S195;
                        }
                        else
                        {
                            float _S196 = upto_r_0 + (the_point_0.y - _S135) * dv_r_0;
                            dash_velocity_1 = dv_r_0;
                            t_4 = _S196;
                        }
                    }
                }
                max_t_0 = _S187;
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
                border_color_2.w = border_color_2.w * dash_alpha_0(t_4, max_t_2 / floor(max_t_2), 0.66666668653488159f, dash_velocity_1, 0.5f);
            }
            else
            {
                if(unrounded_0)
                {
                    float dash_gap_0 = max_t_2 - 0.66666668653488159f;
                    if(dash_gap_0 > 0.0f)
                    {
                        border_color_2.w = border_color_2.w * dash_alpha_0(t_4, 0.66666668653488159f + dash_gap_0, 0.66666668653488159f, dash_velocity_1, 0.5f);
                    }
                }
            }
        }
        float inner_coverage_0 = saturate(0.5f - inner_sdf_0);
        thread float4 below_1 = _S132;
        if(_S133)
        {
            below_1.w = below_1.w * inner_coverage_0;
        }
        border_color_2.w = border_color_2.w * inner_coverage_0;
        color_7 = over_0(below_1, border_color_2);
    }
    else
    {
        color_7 = _S159;
    }
    return color_7 * float4(1.0f, 1.0f, 1.0f, saturate(0.5f - outer_sdf_0));
}

float2 corner_shape_insets_0(uint word_2)
{
    return float2(float((word_2 >> 12U) & 1023U), float(word_2 >> 22U)) * float2(0.25f) ;
}

float shaped_quad_sdf_0(float2 pt_1, const Bounds_0 thread* bounds_5, const Corners_0 thread* corner_radii_3, const CornerShapes_0 thread* shapes_2)
{
    float2 half_size_1 = bounds_5->size_0 / float2(2.0f) ;
    float2 center_to_point_3 = pt_1 - (bounds_5->origin_0 + half_size_1);
    float _S197 = pick_corner_radius_0(center_to_point_3, corner_radii_3);
    float2 corner_to_point_1 = abs(center_to_point_3) - half_size_1;
    uint _S198 = pick_corner_shape_0(center_to_point_3, shapes_2);
    if((_S198 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_1 + float2(_S197) , _S197);
    }
    float2 inset_2 = corner_shape_insets_0(_S198);
    return max(max(corner_to_point_1.x, corner_to_point_1.y), shaped_corner_piece_0(inset_2 - corner_to_point_1, _S197, _S198, inset_2));
}

float content_mask_coverage_0(float2 position_6, const Bounds_0 thread* mask_1, const Corners_0 thread* radii_1, const CornerShapes_0 thread* shapes_3)
{
    if(((((radii_1->top_left_0) == 0.0f) & ((radii_1->top_right_0) == 0.0f)) & ((radii_1->bottom_right_0) == 0.0f)) & ((radii_1->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S199 = shaped_quad_sdf_0(position_6, mask_1, radii_1, shapes_3);
    return saturate(0.5f - _S199);
}

float content_mask_coverage_1(float2 position_7, const ContentMask_0 thread* mask_2)
{
    float _S200 = content_mask_coverage_0(position_7, &mask_2->bounds_0, &mask_2->corner_radii_0, &mask_2->corner_shapes_0);
    return _S200;
}

float4 blend_color_0(float4 color_8, float coverage_1)
{
    thread float4 _S201 = color_8;
    _S201.w = _S201.w * coverage_1;
    return _S201;
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint quad_id_1 [[user(TEXCOORD)]];
    float2 local_position_2 [[user(TEXCOORD_1)]];
    [[flat]] float4 border_color_3 [[user(TEXCOORD_2)]];
    [[flat]] float4 background_solid_1 [[user(TEXCOORD_3)]];
};

[[fragment]] pixelOutput_0 quad_fragment(pixelInput_0 _S202 [[stage_in]], float4 position_8 [[position]], const packed_float2 device* unit_vertices_1 [[buffer(0)]], const Quad_natural_0 device* quads_1 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_9;
    (&kernelContext_9)->unit_vertices_0 = unit_vertices_1;
    (&kernelContext_9)->quads_0 = quads_1;
    (&kernelContext_9)->Viewport_0 = Viewport_1;
    float2 local_step_2 = (fwidth((_S202.local_position_2)));
    Quad_0 _S203 = load_quad_0(_S202.quad_id_1, &kernelContext_9);
    thread Quad_0 _S204 = _S203;
    thread QuadVarying_0 _S205;
    (&_S205)->position_5 = position_8;
    (&_S205)->quad_id_0 = _S202.quad_id_1;
    (&_S205)->local_position_1 = _S202.local_position_2;
    (&_S205)->border_color_1 = _S202.border_color_3;
    (&_S205)->background_solid_0 = _S202.background_solid_1;
    float4 _S206 = quad_color_0(&_S204, &_S205, local_step_2, &kernelContext_9);
    float2 _S207 = position_8.xy;
    thread ContentMask_0 _S208 = _S203.content_mask_0;
    float _S209 = content_mask_coverage_1(_S207, &_S208);
    pixelOutput_0 _S210 = { blend_color_0(_S206, _S209) };
    return _S210;
}

struct quad_vertex_Result_0
{
    float4 position_9 [[position]];
    uint quad_id_2 [[user(TEXCOORD)]];
    float2 local_position_3 [[user(TEXCOORD_1)]];
    float4 border_color_4 [[user(TEXCOORD_2)]];
    float4 background_solid_2 [[user(TEXCOORD_3)]];
    float clip_distance_0 [[clip_distance]][4];
};

struct quad_vertex_Result_1
{
    float4 position_10;
    uint quad_id_3;
    float2 local_position_4;
    float4 border_color_5;
    float4 background_solid_3;
    float4 clip_distance_1;
};

[[vertex]] quad_vertex_Result_0 quad_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const packed_float2 device* unit_vertices_2 [[buffer(0)]], const Quad_natural_0 device* quads_2 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_10;
    (&kernelContext_10)->unit_vertices_0 = unit_vertices_2;
    (&kernelContext_10)->quads_0 = quads_2;
    (&kernelContext_10)->Viewport_0 = Viewport_2;
    uint _S211 = instance_id_2 - first_instance_2;
    float2 _S212 = unit_vertex_0(vertex_id_2, &kernelContext_10);
    thread VertexIndices_0 _S213;
    (&_S213)->vertex_id_1 = vertex_id_2;
    (&_S213)->instance_id_1 = _S211;
    (&_S213)->first_instance_1 = first_instance_2;
    uint _S214 = instance_index_1(&_S213);
    Quad_0 _S215 = load_quad_0(_S214, &kernelContext_10);
    thread Bounds_0 bounds_6 = _S215.bounds_1;
    thread Quad_0 _S216 = _S215;
    bool _S217 = is_plain_rect_0(&_S216);
    thread TransformationMatrix_0 _S218 = _S215.transformation_0;
    bool _S219 = is_off_grid_0(&_S218);
    if(_S217 & _S219)
    {
        (&bounds_6)->origin_0 = (&bounds_6)->origin_0 - float2(1.0f) ;
        (&bounds_6)->size_0 = (&bounds_6)->size_0 + float2(2.0f) ;
    }
    thread QuadVarying_0 output_1;
    (&output_1)->quad_id_0 = _S214;
    float2 _S220 = _S212 * (&bounds_6)->size_0 + (&bounds_6)->origin_0;
    (&output_1)->local_position_1 = _S220;
    thread TransformationMatrix_0 _S221 = _S215.transformation_0;
    float2 _S222 = transform_position_0(_S220, &_S221);
    float4 _S223 = device_position_0(_S222, &kernelContext_10);
    (&output_1)->position_5 = _S223;
    thread Hsla_0 _S224 = _S215.border_color_0;
    float4 _S225 = hsla_to_rgba_0(&_S224);
    (&output_1)->border_color_1 = _S225;
    thread Hsla_0 _S226 = _S215.background_0.solid_0;
    float4 _S227 = hsla_to_rgba_0(&_S226);
    (&output_1)->background_solid_0 = _S227;
    thread Bounds_0 _S228 = _S215.content_mask_0.bounds_0;
    float4 _S229 = clip_distances_1(_S222, &_S228);
    QuadVarying_0 _S230 = output_1;
    thread quad_vertex_Result_1 _S231;
    (&_S231)->position_10 = _S230.position_5;
    (&_S231)->quad_id_3 = _S230.quad_id_0;
    (&_S231)->local_position_4 = _S230.local_position_1;
    (&_S231)->border_color_5 = _S230.border_color_1;
    (&_S231)->background_solid_3 = _S230.background_solid_0;
    (&_S231)->clip_distance_1 = _S229;
    thread quad_vertex_Result_0 _S232;
    (&_S232)->position_9 = _S231.position_10;
    (&_S232)->quad_id_2 = _S231.quad_id_3;
    (&_S232)->local_position_3 = _S231.local_position_4;
    (&_S232)->border_color_4 = _S231.border_color_5;
    (&_S232)->background_solid_2 = _S231.background_solid_3;
    (&_S232)->clip_distance_0[int(0)] = _S231.clip_distance_1[int(0)];
    (&_S232)->clip_distance_0[int(1)] = _S231.clip_distance_1[int(1)];
    (&_S232)->clip_distance_0[int(2)] = _S231.clip_distance_1[int(2)];
    (&_S232)->clip_distance_0[int(3)] = _S231.clip_distance_1[int(3)];
    return _S232;
}
