#include <metal_stdlib>
#include <metal_math>
#include <metal_texture>
using namespace metal;
constexpr sampler sk_layer_sampler(mag_filter::linear, min_filter::linear, address::clamp_to_edge);
float float_getPi_0()
{
    return 3.1415927410125732f;
}

float degrees_0(float x_0)
{
    return x_0 * (180.0f / float_getPi_0());
}

uint instance_index_0(uint instance_id_0, uint first_instance_0)
{
    return instance_id_0 + first_instance_0;
}

struct VertexIndices_0
{
    uint vertex_id_0;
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
    array<uint, int(3)> pad_0;
    array<float, int(20)> color_matrix_0;
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    array<uint, int(2)> snapshot_0;
    uint flags_0;
    float opacity_0;
    array<float, int(4)> source_rect_0;
    array<float, int(8)> source_transform_0;
};

struct Bounds_natural_0
{
    packed_float2 origin_0;
    packed_float2 size_0;
};

struct ContentMask_natural_0
{
    Bounds_natural_0 bounds_0;
    Corners_0 corner_radii_0;
    CornerShapes_0 corner_shapes_0;
};

struct VnLayer_natural_0
{
    uint order_0;
    uint group_0;
    uint segment_start_0;
    uint segment_count_0;
    uint fill_rule_0;
    array<uint, int(3)> pad_0;
    array<float, int(20)> color_matrix_0;
    Bounds_natural_0 bounds_1;
    ContentMask_natural_0 content_mask_0;
    array<uint, int(2)> snapshot_0;
    uint flags_0;
    float opacity_0;
    array<float, int(4)> source_rect_0;
    array<float, int(8)> source_transform_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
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
    uint flags_1;
    array<float, int(4)> params_0;
    array<float, int(4)> tile_0;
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

struct VnTextBackground_natural_0
{
    Background_0 background_0;
    Bounds_natural_0 bounds_2;
    TransformationMatrix_natural_0 inverse_0;
    float scale_factor_0;
    float pad_1;
};

struct KernelContext_0
{
    const VnLayer_natural_0 device* layers_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    texture2d<float, access::sample> layer_source_0;
    const packed_uint4 device* segments_0;
    const VnTextBackground_natural_0 device* text_backgrounds_0;
    texture2d<float, access::sample> mask_source_0;
};

VnLayer_0 load_vn_layer_0(uint index_0, KernelContext_0 thread* kernelContext_0)
{
    VnLayer_natural_0 _S1 = kernelContext_0->layers_0[index_0];
    Bounds_0 _S2 = { float2(_S1.bounds_1.origin_0) , float2(_S1.bounds_1.size_0)  };
    Bounds_0 _S3 = { float2(_S1.content_mask_0.bounds_0.origin_0) , float2(_S1.content_mask_0.bounds_0.size_0)  };
    ContentMask_0 _S4 = { _S3, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    VnLayer_0 _S5 = { _S1.order_0, _S1.group_0, _S1.segment_start_0, _S1.segment_count_0, _S1.fill_rule_0, _S1.pad_0, _S1.color_matrix_0, _S2, _S4, _S1.snapshot_0, _S1.flags_0, _S1.opacity_0, _S1.source_rect_0, _S1.source_transform_0 };
    return _S5;
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float4 device_position_0(float2 position_0, KernelContext_0 thread* kernelContext_1)
{
    return float4(position_0 / float2(kernelContext_1->Viewport_0->viewport_size_0) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float pick_corner_radius_0(float2 center_to_point_0, const Corners_0 thread* corner_radii_1)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1->top_left_0;
        }
        else
        {
            return corner_radii_1->bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1->top_right_0;
        }
        else
        {
            return corner_radii_1->bottom_right_0;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, const CornerShapes_0 thread* shapes_0)
{
    uint _S6;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S6 = shapes_0->top_left_1;
        }
        else
        {
            _S6 = shapes_0->bottom_left_1;
        }
        return _S6;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S6 = shapes_0->top_right_1;
    }
    else
    {
        _S6 = shapes_0->bottom_right_1;
    }
    return _S6;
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
    return float2(float((word_0 >> 12U) & 1023U), float(word_0 >> 22U)) * float2(0.25f) ;
}

float shape_pow_0(float x_1, float e_0)
{
    float _S7;
    if(x_1 <= 0.0f)
    {
        _S7 = 0.0f;
    }
    else
    {
        _S7 = exp2(e_0 * log2(x_1));
    }
    return _S7;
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
    float _S8 = inset_0.x;
    float _S9 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_1;
    if((_S8 > 0.0f) | (_S9 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_1 - 0.70710676908493042f);
        float d_0 = clamp(_S8 - _S9, - r_0, r_0);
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
        float2 b_2 = b_0 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S8) ;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * float2(_S9) ;
        b_1 = b_2;
    }
    else
    {
        a_2 = a_1;
        b_1 = b_0;
    }
    float _S10 = a_2.x;
    float _S11 = b_1.x;
    float _S12 = _S10 - _S11;
    float _S13 = b_1.y;
    float _S14 = a_2.y;
    float _S15 = _S13 - _S14;
    float2 axes_0 = float2(_S12, _S15);
    if((_S12 <= 0.0f) | (_S15 <= 0.0f))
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
        a_2 = (float2(_S10, _S13) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S11, _S14)) / axes_0;
    }
    float2 _S16 = max(a_2, float2(0.0f) );
    float _S17 = _S16.x;
    float _S18 = _S16.y;
    float _S19 = max(_S17, _S18);
    if(_S19 <= 0.0f)
    {
        float _S20 = min(_S12, _S15);
        if(convex_0)
        {
            start_0 = - _S20;
        }
        else
        {
            start_0 = _S20;
        }
        return start_0;
    }
    float l_1 = _S19 * shape_pow_0(shape_pow_0(_S17 / _S19, n_0) + shape_pow_0(_S18 / _S19, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S21 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S17 / l_1, _S21), shape_pow_0(_S18 / l_1, _S21));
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_3, const Corners_0 thread* corner_radii_2, const CornerShapes_0 thread* shapes_1)
{
    float2 half_size_0 = bounds_3->size_0 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_3->origin_0 + half_size_0);
    float _S22 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S23 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((_S23 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S22) , _S22);
    }
    float2 inset_1 = corner_shape_insets_0(_S23);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, _S22, _S23, inset_1));
}

float content_mask_coverage_0(float2 position_1, const Bounds_0 thread* mask_0, const Corners_0 thread* radii_0, const CornerShapes_0 thread* shapes_2)
{
    if(((((radii_0->top_left_0) == 0.0f) & ((radii_0->top_right_0) == 0.0f)) & ((radii_0->bottom_right_0) == 0.0f)) & ((radii_0->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S24 = shaped_quad_sdf_0(position_1, mask_0, radii_0, shapes_2);
    return saturate(0.5f - _S24);
}

float4 snapshot_color_0(const VnLayer_0 thread* layer_0, float2 position_2, float mask_1, KernelContext_0 thread* kernelContext_2)
{
    float2 local_0 = float2(dot(float2(layer_0->source_transform_0[int(0)], layer_0->source_transform_0[int(1)]), position_2) + layer_0->source_transform_0[int(2)], dot(float2(layer_0->source_transform_0[int(4)], layer_0->source_transform_0[int(5)]), position_2) + layer_0->source_transform_0[int(6)]) - float2(layer_0->source_rect_0[int(0)], layer_0->source_rect_0[int(1)]);
    float _S25 = local_0.x;
    float _S26 = local_0.y;
    float coverage_0 = saturate(min(min(_S25, _S26), min(layer_0->source_rect_0[int(2)] - _S25, layer_0->source_rect_0[int(3)] - _S26)) + 0.5f) * mask_1;
    float4 _S27 = ((kernelContext_2->layer_source_0).sample(sk_layer_sampler, (local_0 / float2(layer_0->source_rect_0[int(2)], layer_0->source_rect_0[int(3)])), level(0.0f)));
    return _S27 * float4((coverage_0 * layer_0->opacity_0)) ;
}

float4 segment_record_0(uint start_1, uint index_1, KernelContext_0 thread* kernelContext_3)
{
    return (as_type<float4>((uint4(*(kernelContext_3->segments_0+(start_1 + index_1))) )));
}

float clip_coverage_0(float2 p_0, uint start_2, uint count_0, uint fill_rule_1, KernelContext_0 thread* kernelContext_4)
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
        float4 _S28 = segment_record_0(start_2, i_0, kernelContext_4);
        float2 a_3 = _S28.xy;
        float2 b_3 = _S28.zw;
        float _S29 = a_3.y;
        float _S30 = p_0.y;
        float _S31 = b_3.y;
        if((_S29 <= _S30) != (_S31 <= _S30))
        {
            float _S32 = a_3.x;
            int winding_1;
            if((p_0.x) < (_S32 + (_S30 - _S29) / (_S31 - _S29) * (b_3.x - _S32)))
            {
                if(_S31 > _S29)
                {
                    winding_1 = int(1);
                }
                else
                {
                    winding_1 = int(-1);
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
        float2 q_1 = ap_0 - float2(t_0)  * ab_0;
        float _S33 = min(nearest_0, dot(q_1, q_1));
        uint i_1 = i_0 + 1U;
        nearest_0 = _S33;
        i_0 = i_1;
    }
    bool inside_0;
    if(fill_rule_1 == 1U)
    {
        inside_0 = (winding_0 & int(1)) != int(0);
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

struct TransformationMatrix_0
{
    array<float2, int(2)> rotation_scale_0;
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

VnTextBackground_0 load_vn_text_background_0(uint start_3, uint index_2, KernelContext_0 thread* kernelContext_5)
{
    VnTextBackground_natural_0 _S34 = kernelContext_5->text_backgrounds_0[start_3 + index_2];
    Bounds_0 _S35 = { float2(_S34.bounds_2.origin_0) , float2(_S34.bounds_2.size_0)  };
    array<float2, int(2)> _S36 = { { float2(_S34.inverse_0.rotation_scale_0.data_0[int(0)]) , float2(_S34.inverse_0.rotation_scale_0.data_0[int(1)])  } };
    TransformationMatrix_0 _S37 = { _S36, float2(_S34.inverse_0.translation_0)  };
    VnTextBackground_0 _S38 = { _S34.background_0, _S35, _S37, _S34.scale_factor_0, _S34.pad_1 };
    return _S38;
}

float2 transform_position_0(float2 local_1, const TransformationMatrix_0 thread* transform_0)
{
    return float2(dot(local_1, transform_0->rotation_scale_0[int(0)]), dot(local_1, transform_0->rotation_scale_0[int(1)])) + transform_0->translation_0;
}

float4 hsla_to_rgba_0(const Hsla_0 thread* hsla_0)
{
    float h_2 = hsla_0->h_0 * 6.0f;
    float _S39 = hsla_0->a_0;
    float c_0 = (1.0f - abs(2.0f * hsla_0->l_0 - 1.0f)) * hsla_0->s_0;
    float x_2 = c_0 * (1.0f - abs(fmod(h_2, 2.0f) - 1.0f));
    float m_0 = hsla_0->l_0 - c_0 / 2.0f;
    float r_1;
    float g_0;
    float b_4;
    if((h_2 >= 0.0f) & (h_2 < 1.0f))
    {
        r_1 = c_0;
        g_0 = x_2;
        b_4 = 0.0f;
    }
    else
    {
        if((h_2 >= 1.0f) & (h_2 < 2.0f))
        {
            r_1 = x_2;
            g_0 = c_0;
            b_4 = 0.0f;
        }
        else
        {
            if((h_2 >= 2.0f) & (h_2 < 3.0f))
            {
                r_1 = 0.0f;
                g_0 = c_0;
                b_4 = x_2;
            }
            else
            {
                if((h_2 >= 3.0f) & (h_2 < 4.0f))
                {
                    r_1 = 0.0f;
                    g_0 = x_2;
                    b_4 = c_0;
                }
                else
                {
                    if((h_2 >= 4.0f) & (h_2 < 5.0f))
                    {
                        r_1 = x_2;
                        g_0 = c_0;
                    }
                    else
                    {
                        r_1 = c_0;
                        g_0 = x_2;
                    }
                    float _S40 = g_0;
                    g_0 = 0.0f;
                    b_4 = _S40;
                }
            }
        }
    }
    thread float4 rgba_0;
    rgba_0.x = r_1 + m_0;
    rgba_0.y = g_0 + m_0;
    rgba_0.z = b_4 + m_0;
    rgba_0.w = _S39;
    return rgba_0;
}

float gradient_corner_angle_0(uint corner_0, float2 size_1)
{
    float a_4 = degrees_0(atan2(size_1.x, size_1.y));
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

float2 gradient_center_0(const Background_0 thread* background_1, const Bounds_0 thread* box_0)
{
    float2 c_1 = float2(background_1->params_0[int(0)], background_1->params_0[int(1)]);
    float2 _S41 = box_0->origin_0;
    float2 _S42;
    if(((background_1->flags_1) & 32U) != 0U)
    {
        _S42 = c_1;
    }
    else
    {
        _S42 = c_1 * box_0->size_0;
    }
    return _S41 + _S42;
}

float2 radial_radii_0(const Background_0 thread* background_2, float2 center_0, const Bounds_0 thread* bounds_4)
{
    float _S43 = background_2->params_0[int(2)];
    float2 corner_1;
    if((background_2->params_0[int(2)]) >= 0.0f)
    {
        float2 r_2 = float2(_S43, background_2->params_0[int(3)]);
        if(((background_2->flags_1) & 64U) != 0U)
        {
            corner_1 = r_2;
        }
        else
        {
            corner_1 = r_2 * bounds_4->size_0;
        }
        return corner_1;
    }
    uint keyword_0 = uint(- _S43 + 0.5f);
    bool ellipse_0 = (background_2->params_0[int(3)]) > 0.5f;
    float2 to_start_0 = abs(center_0 - bounds_4->origin_0);
    float2 to_end_0 = abs(bounds_4->origin_0 + bounds_4->size_0 - center_0);
    float2 _S44 = min(to_start_0, to_end_0);
    float2 _S45 = max(to_start_0, to_end_0);
    if(keyword_0 == 1U)
    {
        if(ellipse_0)
        {
            corner_1 = _S44;
        }
        else
        {
            corner_1 = float2(min(_S44.x, _S44.y)) ;
        }
        return corner_1;
    }
    if(keyword_0 == 2U)
    {
        if(ellipse_0)
        {
            corner_1 = _S45;
        }
        else
        {
            corner_1 = float2(max(_S45.x, _S45.y)) ;
        }
        return corner_1;
    }
    bool _S46 = keyword_0 == 3U;
    if(_S46)
    {
        corner_1 = _S44;
    }
    else
    {
        corner_1 = _S45;
    }
    if(!ellipse_0)
    {
        return float2(length(corner_1)) ;
    }
    float2 _S47;
    if(_S46)
    {
        _S47 = _S44;
    }
    else
    {
        _S47 = _S45;
    }
    float2 _S48 = max(_S47, float2(9.99999997475242708e-07f) );
    return _S48 * float2(sqrt(dot(corner_1 / _S48, corner_1 / _S48))) ;
}

LinearColorStop_0 load_gradient_stop_0(uint paint_id_0, const Background_0 thread* background_3, uint index_3, KernelContext_0 thread* kernelContext_6)
{
    return (&(kernelContext_6->text_backgrounds_0+paint_id_0)->background_0)->colors_0[index_3];
}

float gradient_stop_position_0(uint paint_id_1, const Background_0 thread* background_4, uint i_2, float line_length_0, KernelContext_0 thread* kernelContext_7)
{
    LinearColorStop_0 _S49 = load_gradient_stop_0(paint_id_1, background_4, i_2, kernelContext_7);
    uint _S50 = background_4->flags_1;
    float p_1;
    if(((background_4->flags_1) & (1U << (16U + i_2))) != 0U)
    {
        if(line_length_0 > 9.99999997475242708e-07f)
        {
            p_1 = _S49.percentage_0 / line_length_0;
        }
        else
        {
            p_1 = 0.0f;
        }
    }
    else
    {
        if((_S50 & (1U << (24U + i_2))) != 0U)
        {
            uint bits_0 = (as_type<uint>((_S49.percentage_0)));
            float px_0 = (float(as_type<half>((ushort)((bits_0)))));
            float _S51 = (float(as_type<half>((ushort)((bits_0 >> 16U)))));
            if(line_length_0 > 9.99999997475242708e-07f)
            {
                p_1 = px_0 / line_length_0;
            }
            else
            {
                p_1 = 0.0f;
            }
            p_1 = _S51 + p_1;
        }
        else
        {
            p_1 = _S49.percentage_0;
        }
    }
    return p_1;
}

float3 srgb_to_linear_0(float3 color_1)
{
    return mix(color_1 / float3(12.920000076293945f) , pow((color_1 + float3(0.054999999701976776f) ) / float3(1.0549999475479126f) , float3(2.4000000953674316f) ), step(float3(0.040449999272823334f) , color_1));
}

float4 srgb_to_oklab_0(float4 color_2)
{
    float4 _S52 = float4(srgb_to_linear_0(color_2.xyz), color_2.w);
    float _S53 = _S52.x;
    float _S54 = _S52.y;
    float _S55 = _S52.z;
    float l_2 = pow(0.41222146153450012f * _S53 + 0.53633254766464233f * _S54 + 0.051445994526147842f * _S55, 0.3333333432674408f);
    float m_1 = pow(0.21190349757671356f * _S53 + 0.68069952726364136f * _S54 + 0.10739696025848389f * _S55, 0.3333333432674408f);
    float s_2 = pow(0.088302463293075562f * _S53 + 0.28171885013580322f * _S54 + 0.6299787163734436f * _S55, 0.3333333432674408f);
    return float4(0.21045425534248352f * l_2 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_2, 1.9779984951019287f * l_2 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_2, 0.025904037058353424f * l_2 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_2, _S52.w);
}

float4 gradient_stop_color_0(uint paint_id_2, const Background_0 thread* background_5, uint i_3, KernelContext_0 thread* kernelContext_8)
{
    LinearColorStop_0 _S56 = load_gradient_stop_0(paint_id_2, background_5, i_3, kernelContext_8);
    uint _S57 = background_5->color_space_0;
    if((background_5->color_space_0) >= 2U)
    {
        return float4(_S56.color_0.h_0, _S56.color_0.s_0, _S56.color_0.l_0, _S56.color_0.a_0);
    }
    thread Hsla_0 _S58 = _S56.color_0;
    float4 _S59 = hsla_to_rgba_0(&_S58);
    float4 c_2;
    if(_S57 == 1U)
    {
        c_2 = srgb_to_oklab_0(_S59);
    }
    else
    {
        c_2 = _S59;
    }
    return c_2;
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
    float _S60 = lab_1.x;
    if(_S60 >= 1.0f)
    {
        return float3(1.0f) ;
    }
    if(_S60 <= 0.0f)
    {
        return float3(0.0f) ;
    }
    if((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f)
    {
        return clipped_0;
    }
    float2 _S61 = lab_1.yz;
    float hi_0 = length(_S61);
    float2 _S62 = _S61 / float2(max(hi_0, 9.99999993922529029e-09f)) ;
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
        float3 candidate_0 = float3(_S60, _S62 * float2(mid_0) );
        float3 test_rgb_0 = css_from_ok_0(candidate_0);
        float3 _S63 = saturate(test_rgb_0);
        if(inside_1 & (all(test_rgb_0 == _S63)))
        {
            lo_0 = mid_0;
            j_0 = j_0 + 1U;
            continue;
        }
        float delta_0 = distance(css_to_ok_0(_S63), candidate_0);
        float hi_2;
        float lo_1;
        bool inside_2;
        if(delta_0 < 0.019999999552965164f)
        {
            if((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f)
            {
                clipped_1 = _S63;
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
        clipped_1 = _S63;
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
        float3 _S64 = float3(1.0f) ;
        float3 hue_0 = saturate(abs(fract(float3((value_0.z / 360.0f))  + float3(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * float3(6.0f)  - float3(3.0f) ) - _S64);
        float x_3 = 0.0099999997764825821f * value_0.x;
        float y_0 = 0.0099999997764825821f * value_0.y;
        if(space_0 == 8U)
        {
            return float3(y_0)  + (hue_0 * float3(2.0f)  - _S64) * float3((x_3 * min(y_0, 1.0f - y_0))) ;
        }
        float _S65 = x_3 + y_0;
        if(_S65 >= 1.0f)
        {
            return float3((x_3 / _S65)) ;
        }
        return hue_0 * float3((1.0f - x_3 - y_0))  + float3(x_3) ;
    }
    float3 v_3;
    if(space_0 >= 6U)
    {
        float h_3 = value_0.z * 0.01745329238474369f;
        float _S66 = value_0.y;
        v_3 = float3(value_0.x, _S66 * cos(h_3), _S66 * sin(h_3));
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

float4 css_pair_0(float4 left_0, float4 right_0, float t_1, uint space_1, uint method_0)
{
    float _S67 = left_0.x;
    float _S68 = right_0.x;
    float _S69 = css_borrow_0(_S67, _S68);
    float _S70 = left_0.y;
    float _S71 = right_0.y;
    float _S72 = css_borrow_0(_S70, _S71);
    float _S73 = left_0.z;
    float _S74 = right_0.z;
    float _S75 = css_borrow_0(_S73, _S74);
    float _S76 = left_0.w;
    float _S77 = right_0.w;
    float _S78 = css_borrow_0(_S76, _S77);
    float _S79 = css_borrow_0(_S68, _S67);
    float _S80 = css_borrow_0(_S71, _S70);
    float _S81 = css_borrow_0(_S74, _S73);
    float _S82 = css_borrow_0(_S77, _S76);
    float alpha_0 = mix(_S78, _S82, t_1);
    if(alpha_0 <= 0.0f)
    {
        return float4(0.0f) ;
    }
    thread float3 v_4 = mix(float3(_S69, _S72, _S75) * float3(_S78) , float3(_S79, _S80, _S81) * float3(_S82) , float3(t_1) ) / float3(alpha_0) ;
    if((space_1 >= 6U) & ((_S73 > -9.99999998050644787e+18f) | (_S74 > -9.99999998050644787e+18f)))
    {
        float d_1 = _S81 - _S75;
        bool _S83 = method_0 == 0U;
        bool _S84 = method_0 == 1U;
        bool _S85 = d_1 > 0.0f;
        float d_2;
        if(((_S83 & (d_1 > 180.0f)) | ((_S84 & _S85) & (d_1 < 180.0f))) | ((method_0 == 3U) & _S85))
        {
            d_2 = d_1 - 360.0f;
        }
        else
        {
            if(((_S83 & (d_1 < -180.0f)) | ((_S84 & (d_1 > -180.0f)) & (d_1 <= 0.0f))) | ((method_0 == 2U) & (d_1 < 0.0f)))
            {
                d_2 = d_1 + 360.0f;
            }
            else
            {
                d_2 = d_1;
            }
        }
        v_4.z = _S75 + t_1 * d_2;
    }
    if(space_1 >= 2U)
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return float4(v_4, alpha_0);
}

float4 oklab_to_srgb_0(float4 color_4)
{
    float _S86 = color_4.x;
    float _S87 = color_4.y;
    float _S88 = color_4.z;
    float l_3 = _S86 + 0.39633777737617493f * _S87 + 0.21580375730991364f * _S88;
    float m_2 = _S86 - 0.10556134581565857f * _S87 - 0.063854172825813293f * _S88;
    float s_3 = _S86 - 0.089484177529811859f * _S87 - 1.2914855480194092f * _S88;
    float l_4 = l_3 * l_3 * l_3;
    float m_3 = m_2 * m_2 * m_2;
    float s_4 = s_3 * s_3 * s_3;
    return float4(linear_to_srgb_0(float3(4.0767416954040527f * l_4 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_4, -1.2684379816055298f * l_4 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_4, -0.0041960864327847958f * l_4 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_4)), color_4.w);
}

float4 gradient_ramp_0(uint paint_id_3, const Background_0 thread* background_6, float t_2, float line_length_1, KernelContext_0 thread* kernelContext_9)
{
    uint _S89 = min(background_6->stop_count_0, 8U);
    if(_S89 == 0U)
    {
        return float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    float _S90 = gradient_stop_position_0(paint_id_3, background_6, 0U, line_length_1, kernelContext_9);
    uint _S91 = background_6->flags_1;
    float _S92;
    if(((background_6->flags_1) & 1U) != 0U)
    {
        float _S93 = gradient_stop_position_0(paint_id_3, background_6, _S89 - 1U, line_length_1, kernelContext_9);
        float span_0 = _S93 - _S90;
        if(span_0 > 9.99999997475242708e-07f)
        {
            _S92 = _S90 + fract((t_2 - _S90) / span_0) * span_0;
        }
        else
        {
            _S92 = t_2;
        }
    }
    else
    {
        _S92 = t_2;
    }
    uint _S94 = min(1U, _S89 - 1U);
    float prev_0;
    float local_2;
    float local_3;
    uint start_4;
    uint low_0;
    uint high_0;
    if((_S91 & 16384U) != 0U)
    {
        start_4 = 0U;
        prev_0 = _S90;
        low_0 = 0U;
        high_0 = _S94;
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
            if(j_1 >= _S89)
            {
                local_3 = local_2;
                break;
            }
            LinearColorStop_0 _S95 = load_gradient_stop_0(paint_id_3, background_6, j_1, kernelContext_9);
            if((_S95.color_0.h_0) < -1.50000003006131601e+20f)
            {
                local_3 = local_2;
                uint _S96 = j_1 + 1U;
                local_2 = local_3;
                j_1 = _S96;
                continue;
            }
            float _S97 = gradient_stop_position_0(paint_id_3, background_6, j_1, line_length_1, kernelContext_9);
            float _S98 = _S92 + 9.99999997475242708e-07f;
            if(_S98 >= _S97)
            {
                local_3 = 1.0f;
            }
            else
            {
                if(_S92 > prev_0)
                {
                    float _S99 = _S97 - prev_0;
                    float local_4 = (_S92 - prev_0) / _S99;
                    if(j_1 > (start_4 + 1U))
                    {
                        float _S100 = gradient_stop_position_0(paint_id_3, background_6, j_1 - 1U, line_length_1, kernelContext_9);
                        float hint_0 = (_S100 - prev_0) / _S99;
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
            if(_S98 < _S97)
            {
                low_0 = start_4;
                high_0 = j_1;
                break;
            }
            uint _S101 = start_4;
            start_4 = j_1;
            prev_0 = _S97;
            low_0 = _S101;
            high_0 = j_1;
            uint _S96 = j_1 + 1U;
            local_2 = local_3;
            j_1 = _S96;
        }
    }
    else
    {
        prev_0 = _S90;
        start_4 = 0U;
        low_0 = _S94;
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
            if((high_0 >= _S89) | ((_S92 + 9.99999997475242708e-07f) < prev_0))
            {
                break;
            }
            float _S102 = gradient_stop_position_0(paint_id_3, background_6, high_0, line_length_1, kernelContext_9);
            uint _S103 = high_0 - 1U;
            if(_S102 > (prev_0 + 9.99999997475242708e-07f))
            {
                local_2 = saturate((_S92 - prev_0) / (_S102 - prev_0));
            }
            else
            {
                local_2 = 1.0f;
            }
            uint _S104 = high_0 + 1U;
            prev_0 = _S102;
            start_4 = _S103;
            low_0 = high_0;
            high_0 = _S104;
        }
        uint _S105 = low_0;
        low_0 = start_4;
        high_0 = _S105;
        local_3 = local_2;
    }
    float4 _S106 = gradient_stop_color_0(paint_id_3, background_6, low_0, kernelContext_9);
    float4 _S107 = gradient_stop_color_0(paint_id_3, background_6, high_0, kernelContext_9);
    float4 color_5 = css_pair_0(_S106, _S107, local_3, background_6->color_space_0, (_S91 >> 12U) & 3U);
    if((background_6->color_space_0) == 1U)
    {
        return oklab_to_srgb_0(color_5);
    }
    return color_5;
}

float4 gradient_dither_0(float4 color_6, float2 position_3)
{
    thread float4 _S108 = color_6;
    if((color_6.w) <= 0.0f)
    {
        return _S108;
    }
    float2 seed_0 = position_3 * float2(0.6180340051651001f) ;
    float tri_0 = fract(sin(dot(seed_0, float2(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + fract(sin(dot(seed_0, float2(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    _S108.xyz = _S108.xyz + float3((tri_0 * 2.0f / 255.0f)) ;
    _S108.w = _S108.w + tri_0 * 3.0f / 255.0f;
    return _S108;
}

float4 gradient_color_0(uint paint_id_4, const Background_0 thread* background_7, float2 position_4, const Bounds_0 thread* bounds_5, float4 solid_color_0, KernelContext_0 thread* kernelContext_10)
{
    thread float4 _S109 = solid_color_0;
    thread Bounds_0 box_1 = *bounds_5;
    uint _S110 = background_7->flags_1;
    float2 _S111;
    if(((background_7->flags_1) & 2U) != 0U)
    {
        thread float2 tile_size_0 = float2(background_7->tile_0[int(0)], background_7->tile_0[int(1)]);
        if((_S110 & 128U) != 0U)
        {
            tile_size_0.x = tile_size_0.x * bounds_5->size_0.x;
        }
        if((_S110 & 256U) != 0U)
        {
            tile_size_0.y = tile_size_0.y * bounds_5->size_0.y;
        }
        tile_size_0 = max(tile_size_0, float2(0.0010000000474974513f) );
        thread float2 tile_offset_0 = float2(background_7->tile_0[int(2)], background_7->tile_0[int(3)]);
        if((_S110 & 512U) != 0U)
        {
            tile_offset_0.x = tile_offset_0.x * (bounds_5->size_0.x - tile_size_0.x);
        }
        if((_S110 & 1024U) != 0U)
        {
            tile_offset_0.y = tile_offset_0.y * (bounds_5->size_0.y - tile_size_0.y);
        }
        float2 _S112 = bounds_5->origin_0;
        float2 relative_0 = position_4 - bounds_5->origin_0 - tile_offset_0;
        float _S113 = relative_0.x;
        float _S114 = relative_0.y;
        if((((_S110 & 8U) != 0U) & ((_S113 < 0.0f) | (_S113 >= (tile_size_0.x)))) | (((_S110 & 16U) != 0U) & ((_S114 < 0.0f) | (_S114 >= (tile_size_0.y)))))
        {
            return float4(0.0f, 0.0f, 0.0f, 0.0f);
        }
        float2 _S115 = _S112 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        (&box_1)->size_0 = tile_size_0;
        _S111 = _S115;
    }
    else
    {
        _S111 = position_4;
    }
    float t_3;
    float line_length_2;
    switch(background_7->tag_0)
    {
    default:
        {
            return _S109;
        }
    case 1U:
        {
            float _S116 = background_7->gradient_angle_or_pattern_height_0;
            if((_S110 & 4U) != 0U)
            {
                t_3 = gradient_corner_angle_0(uint(_S116), (&box_1)->size_0);
            }
            else
            {
                t_3 = _S116;
            }
            float radians_0 = fmod(t_3, 360.0f) * 0.01745329238474369f;
            float _S117 = sin(radians_0);
            float _S118 = cos(radians_0);
            float line_length_3 = abs((&box_1)->size_0.x * _S117) + abs((&box_1)->size_0.y * _S118);
            t_3 = dot(_S111 - ((&box_1)->origin_0 + (&box_1)->size_0 * float2(0.5f) ), float2(_S117, - _S118)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
            break;
        }
    case 4U:
        {
            thread Bounds_0 _S119 = box_1;
            float2 _S120 = gradient_center_0(background_7, &_S119);
            thread Bounds_0 _S121 = box_1;
            float2 _S122 = radial_radii_0(background_7, _S120, &_S121);
            float2 _S123 = max(_S122, float2(9.99999997475242708e-07f) );
            float _S124 = max(_S123.x, _S123.y);
            t_3 = length((_S111 - _S120) / _S123);
            line_length_2 = _S124;
            break;
        }
    case 5U:
        {
            thread Bounds_0 _S125 = box_1;
            float2 _S126 = gradient_center_0(background_7, &_S125);
            float2 spoke_0 = _S111 - _S126;
            t_3 = fract((atan2(spoke_0.x, - spoke_0.y) - background_7->gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
            break;
        }
    case 2U:
        {
            float pattern_width_0 = background_7->gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            float pattern_height_0 = pattern_width_0 + fmod(background_7->gradient_angle_or_pattern_height_0, 65535.0f) / 255.0f;
            float _S127 = sin(0.78539818525314331f);
            float pattern_period_0 = pattern_height_0 * _S127;
            float pattern_0 = fmod(dot(_S111 - bounds_5->origin_0, float2(cos(0.78539818525314331f), _S127)), pattern_period_0);
            _S109.w = _S109.w * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S109;
        }
    case 3U:
        {
            float2 relative_position_0 = _S111 - bounds_5->origin_0;
            _S109.w = _S109.w * saturate(fmod(floor(relative_position_0.x / background_7->gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_7->gradient_angle_or_pattern_height_0), 2.0f));
            return _S109;
        }
    }
    float4 _S128 = gradient_ramp_0(paint_id_4, background_7, t_3, line_length_2, kernelContext_10);
    return gradient_dither_0(_S128, _S111);
}

float mask_texel_0(uint base_0, uint index_4, KernelContext_0 thread* kernelContext_11)
{
    uint4 _S129 = uint4(*(kernelContext_11->segments_0+(base_0 + index_4 / 16U))) ;
    uint lane_0 = index_4 / 4U % 4U;
    uint bits_1;
    if(lane_0 == 0U)
    {
        bits_1 = _S129.x;
    }
    else
    {
        if(lane_0 == 1U)
        {
            bits_1 = _S129.y;
        }
        else
        {
            if(lane_0 == 2U)
            {
                bits_1 = _S129.z;
            }
            else
            {
                bits_1 = _S129.w;
            }
        }
    }
    return float((bits_1 >> (index_4 % 4U * 8U)) & 255U) / 255.0f;
}

float mask_image_0(uint base_1, float4 info_0, uint flags_2, float2 uv_0, float2 fit_0, KernelContext_0 thread* kernelContext_12)
{
    float _S130 = uv_0.x;
    float _S131 = uv_0.y;
    if((((flags_2 & 64U) == 0U) & ((_S130 < 0.0f) | (_S130 >= 1.0f))) | (((flags_2 & 128U) == 0U) & ((_S131 < 0.0f) | (_S131 >= 1.0f))))
    {
        return 0.0f;
    }
    float2 _S132 = float2(0.5f) ;
    float2 sample_uv_0 = (fract(uv_0) - _S132) * fit_0 + _S132;
    float2 _S133 = float2(1.0f) ;
    if((any(sample_uv_0 < (float2(0.0f) ))) | (any(sample_uv_0 >= _S133)))
    {
        return 0.0f;
    }
    float2 _S134 = info_0.yz;
    float2 q_2 = clamp(sample_uv_0 * _S134 - _S132, float2(0.0f) , _S134 - _S133);
    uint stride_0 = uint(info_0.y);
    float _S135 = q_2.y;
    uint _S136 = uint(_S135);
    uint _S137 = _S136 * stride_0;
    float _S138 = q_2.x;
    uint _S139 = uint(_S138);
    uint a_6 = _S137 + _S139;
    uint b_6 = min(_S139 + 1U, stride_0 - 1U) + _S137;
    uint dy_0;
    if((_S136 + 1U) < uint(info_0.z))
    {
        dy_0 = stride_0;
    }
    else
    {
        dy_0 = 0U;
    }
    float _S140 = mask_texel_0(base_1, a_6, kernelContext_12);
    float _S141 = mask_texel_0(base_1, b_6, kernelContext_12);
    float _S142 = fract(_S138);
    float _S143 = mix(_S140, _S141, _S142);
    float _S144 = mask_texel_0(base_1, a_6 + dy_0, kernelContext_12);
    float _S145 = mask_texel_0(base_1, b_6 + dy_0, kernelContext_12);
    return mix(_S143, mix(_S144, _S145, _S142), fract(_S135));
}

float mask_box_coverage_0(float2 position_5, const Hsla_0 thread* rect_0, float4 radii_1, float scale_0)
{
    float2 lo_2 = float2(rect_0->h_0, rect_0->s_0);
    float2 hi_3 = float2(rect_0->l_0, rect_0->a_0);
    float2 _S146 = float2(0.5f) ;
    float2 q_3 = position_5 - (lo_2 + hi_3) * _S146;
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
    float2 edge_0 = abs(q_3) - (hi_3 - lo_2) * _S146 + float2(radius_0) ;
    return saturate(0.5f + (radius_0 - length(max(edge_0, float2(0.0f) )) - min(max(edge_0.x, edge_0.y), 0.0f)) * scale_0);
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

void apply_backgrounds_0(const VnLayer_0 thread* layer_1, float2 p_2, float4 thread* color_7, float thread* coverage_1, KernelContext_0 thread* kernelContext_13)
{
    bool mask_stack_0 = ((layer_1->flags_0) & 8U) != 0U;
    uint _S147 = layer_1->segment_start_0 + layer_1->segment_count_0;
    float4 fill_0 = float4(0.0f) ;
    float band_0 = 0.0f;
    float dst_1 = 0.0f;
    uint i_4 = 0U;
    for(;;)
    {
        if(i_4 < layer_1->pad_0[int(2)])
        {
        }
        else
        {
            break;
        }
        uint _S148 = layer_1->pad_0[int(1)];
        VnTextBackground_0 _S149 = load_vn_text_background_0(layer_1->pad_0[int(1)], i_4, kernelContext_13);
        thread TransformationMatrix_0 _S150 = _S149.inverse_0;
        float2 _S151 = transform_position_0(p_2, &_S150);
        float2 local_5 = _S151 / float2(_S149.scale_factor_0) ;
        uint _S152 = _S148 + i_4;
        thread Hsla_0 _S153 = _S149.background_0.solid_0;
        float4 _S154 = hsla_to_rgba_0(&_S153);
        thread Background_0 _S155 = _S149.background_0;
        thread Bounds_0 _S156 = _S149.bounds_2;
        float4 _S157 = gradient_color_0(_S152, &_S155, local_5, &_S156, _S154, kernelContext_13);
        if(!mask_stack_0)
        {
            float _S158 = _S157.w;
            fill_0 = float4(_S157.xyz * float3(_S158) , _S158) + fill_0 * float4((1.0f - _S158)) ;
            i_4 = i_4 + 1U;
            continue;
        }
        uint _S159 = i_4 * 2U;
        float4 _S160 = segment_record_0(_S147, _S159, kernelContext_13);
        uint flags_4 = uint(_S160.x);
        float src_1 = _S157.w;
        float src_2;
        if((flags_4 & 32U) != 0U)
        {
            float _S161 = mask_image_0(_S147 + uint(_S160.w), _S160, flags_4, (local_5 - _S149.bounds_2.origin_0) / max(_S149.bounds_2.size_0, float2(9.99999997475242708e-07f) ), float2(_S149.background_0.tile_0[int(0)], _S149.background_0.tile_0[int(1)]), kernelContext_13);
            src_2 = _S161;
        }
        else
        {
            if((_S149.background_0.stop_count_0) == 0U)
            {
                src_2 = 0.0f;
            }
            else
            {
                if((flags_4 & 4U) != 0U)
                {
                    src_2 = src_1 * dot(_S157.xyz, float3(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f));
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
            float4 _S162 = segment_record_0(_S147, _S159 + 1U, kernelContext_13);
            thread Hsla_0 _S163 = _S149.background_0.solid_0;
            float _S164 = mask_box_coverage_0(local_5, &_S163, _S162, _S149.scale_factor_0);
            src_4 = band_1 * _S164;
        }
        else
        {
            src_4 = band_1;
        }
        float _S165 = compose_mask_0(dst_1, src_4, flags_4);
        band_0 = 0.0f;
        dst_1 = _S165;
        i_4 = i_4 + 1U;
    }
    if(mask_stack_0)
    {
        *coverage_1 = *coverage_1 * dst_1;
    }
    else
    {
        *color_7 = fill_0 * float4((*color_7).w) ;
    }
    return;
}

float4 matrix_row_0(const VnLayer_0 thread* layer_2, uint i_5)
{
    return float4(layer_2->color_matrix_0[i_5], layer_2->color_matrix_0[i_5 + 1U], layer_2->color_matrix_0[i_5 + 2U], layer_2->color_matrix_0[i_5 + 3U]);
}

float4 filter_color_0(const VnLayer_0 thread* layer_3, float4 color_8)
{
    thread float4 straight_0;
    float _S166 = color_8.w;
    float4 _S167;
    if(_S166 > 0.0f)
    {
        _S167 = float4(color_8.xyz / float3(_S166) , _S166);
    }
    else
    {
        _S167 = float4(0.0f) ;
    }
    straight_0 = _S167;
    bool _S168 = (layer_3->pad_0[int(0)]) == 1U;
    if(_S168)
    {
        straight_0.xyz = float3((vec<int,3>(sign((straight_0.xyz))))) * srgb_to_linear_0(abs(straight_0.xyz));
    }
    float4 _S169 = matrix_row_0(layer_3, 0U);
    float _S170 = dot(_S169, straight_0);
    float4 _S171 = matrix_row_0(layer_3, 4U);
    float _S172 = dot(_S171, straight_0);
    float4 _S173 = matrix_row_0(layer_3, 8U);
    float _S174 = dot(_S173, straight_0);
    float4 _S175 = matrix_row_0(layer_3, 12U);
    float4 _S176 = float4(_S170, _S172, _S174, dot(_S175, straight_0));
    float4 _S177 = matrix_row_0(layer_3, 16U);
    thread float4 filtered_0 = saturate(_S176 + _S177);
    if(_S168)
    {
        filtered_0.xyz = linear_to_srgb_0(filtered_0.xyz);
    }
    return float4(filtered_0.xyz * float3(filtered_0.w) , filtered_0.w);
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint layer_id_0 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_0 vn_layer_fragment(pixelInput_0 _S178 [[stage_in]], float4 position_6 [[position]], const VnLayer_natural_0 device* layers_1 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(3)]], texture2d<float, access::sample> layer_source_1 [[texture(4)]], const packed_uint4 device* segments_1 [[buffer(1)]], const VnTextBackground_natural_0 device* text_backgrounds_1 [[buffer(2)]], texture2d<float, access::sample> mask_source_1 [[texture(5)]])
{
    thread KernelContext_0 kernelContext_14;
    (&kernelContext_14)->layers_0 = layers_1;
    (&kernelContext_14)->Viewport_0 = Viewport_1;
    (&kernelContext_14)->layer_source_0 = layer_source_1;
    (&kernelContext_14)->segments_0 = segments_1;
    (&kernelContext_14)->text_backgrounds_0 = text_backgrounds_1;
    (&kernelContext_14)->mask_source_0 = mask_source_1;
    VnLayer_0 _S179 = load_vn_layer_0(_S178.layer_id_0, &kernelContext_14);
    float2 position_7 = position_6.xy;
    thread Bounds_0 _S180 = _S179.content_mask_0.bounds_0;
    thread Corners_0 _S181 = _S179.content_mask_0.corner_radii_0;
    thread CornerShapes_0 _S182 = _S179.content_mask_0.corner_shapes_0;
    float _S183 = content_mask_coverage_0(position_7, &_S180, &_S181, &_S182);
    if(((_S179.flags_0) & 1U) != 0U)
    {
        thread VnLayer_0 _S184 = _S179;
        float4 _S185 = snapshot_color_0(&_S184, position_7, _S183, &kernelContext_14);
        pixelOutput_0 _S186 = { _S185 };
        return _S186;
    }
    float _S187 = clip_coverage_0(position_7, _S179.segment_start_0, _S179.segment_count_0, (_S179.fill_rule_0) & 1U, &kernelContext_14);
    thread float coverage_2 = _S187 * _S183;
    int3 _S188 = int3(int2(position_7), int(0));
    thread float4 color_9 = (((&kernelContext_14)->layer_source_0).read(vec<uint,2>(((_S188)).xy), uint(((_S188)).z)));
    if((_S179.pad_0[int(2)]) != 0U)
    {
        thread VnLayer_0 _S189 = _S179;
        apply_backgrounds_0(&_S189, position_7, &color_9, &coverage_2, &kernelContext_14);
    }
    if((_S179.pad_0[int(0)]) != 0U)
    {
        thread VnLayer_0 _S190 = _S179;
        float4 _S191 = filter_color_0(&_S190, color_9);
        color_9 = _S191;
    }
    uint mask_mode_0 = (_S179.fill_rule_0) >> 1U;
    if(mask_mode_0 != 0U)
    {
        float4 value_1 = (((&kernelContext_14)->mask_source_0).read(vec<uint,2>(((_S188)).xy), uint(((_S188)).z)));
        float _S192;
        if(mask_mode_0 == 2U)
        {
            _S192 = dot(value_1.xyz, float3(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f));
        }
        else
        {
            _S192 = value_1.w;
        }
        color_9 = color_9 * float4(_S192) ;
    }
    pixelOutput_0 _S193 = { color_9 * float4((coverage_2 * _S179.opacity_0))  };
    return _S193;
}

struct vn_layer_vertex_Result_0
{
    float4 position_8 [[position]];
    uint layer_id_1 [[user(TEXCOORD)]];
};

struct LayerVarying_0
{
    float4 position_9;
    uint layer_id_2;
};

[[vertex]] vn_layer_vertex_Result_0 vn_layer_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const VnLayer_natural_0 device* layers_2 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(3)]], texture2d<float, access::sample> layer_source_2 [[texture(4)]], const packed_uint4 device* segments_2 [[buffer(1)]], const VnTextBackground_natural_0 device* text_backgrounds_2 [[buffer(2)]], texture2d<float, access::sample> mask_source_2 [[texture(5)]])
{
    thread KernelContext_0 kernelContext_15;
    (&kernelContext_15)->layers_0 = layers_2;
    (&kernelContext_15)->Viewport_0 = Viewport_2;
    (&kernelContext_15)->layer_source_0 = layer_source_2;
    (&kernelContext_15)->segments_0 = segments_2;
    (&kernelContext_15)->text_backgrounds_0 = text_backgrounds_2;
    (&kernelContext_15)->mask_source_0 = mask_source_2;
    uint _S194 = instance_id_2 - first_instance_2;
    thread LayerVarying_0 output_1;
    thread VertexIndices_0 _S195;
    (&_S195)->vertex_id_0 = vertex_id_2;
    (&_S195)->instance_id_1 = _S194;
    (&_S195)->first_instance_1 = first_instance_2;
    uint _S196 = instance_index_1(&_S195);
    (&output_1)->layer_id_2 = _S196;
    VnLayer_0 _S197 = load_vn_layer_0(_S196, &kernelContext_15);
    float4 _S198 = device_position_0(_S197.bounds_1.origin_0 + unit_vertex_0(vertex_id_2) * _S197.bounds_1.size_0, &kernelContext_15);
    (&output_1)->position_9 = _S198;
    thread vn_layer_vertex_Result_0 _S199;
    (&_S199)->position_8 = output_1.position_9;
    (&_S199)->layer_id_1 = output_1.layer_id_2;
    return _S199;
}
