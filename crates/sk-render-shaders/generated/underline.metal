#include <metal_stdlib>
#include <metal_math>
#include <metal_texture>
using namespace metal;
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

struct Hsla_0
{
    float h_0;
    float s_0;
    float l_0;
    float a_0;
};

struct TransformationMatrix_0
{
    array<float2, int(2)> rotation_scale_0;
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

struct _Array_natural_vectorx3Cfloatx2C2x3E2_0
{
    array<packed_float2, int(2)> data_0;
};

struct TransformationMatrix_natural_0
{
    _Array_natural_vectorx3Cfloatx2C2x3E2_0 rotation_scale_0;
    packed_float2 translation_0;
};

struct Underline_natural_0
{
    uint order_0;
    uint pad_0;
    Bounds_natural_0 bounds_1;
    ContentMask_natural_0 content_mask_0;
    Hsla_0 color_0;
    float thickness_0;
    uint style_0;
    TransformationMatrix_natural_0 transformation_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const Underline_natural_0 device* underlines_0;
    const packed_float2 device* unit_vertices_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
};

Underline_0 load_underline_0(uint index_0, KernelContext_0 thread* kernelContext_0)
{
    Underline_natural_0 _S1 = kernelContext_0->underlines_0[index_0];
    Bounds_0 _S2 = { float2(_S1.bounds_1.origin_0) , float2(_S1.bounds_1.size_0)  };
    Bounds_0 _S3 = { float2(_S1.content_mask_0.bounds_0.origin_0) , float2(_S1.content_mask_0.bounds_0.size_0)  };
    ContentMask_0 _S4 = { _S3, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    array<float2, int(2)> _S5 = { { float2(_S1.transformation_0.rotation_scale_0.data_0[int(0)]) , float2(_S1.transformation_0.rotation_scale_0.data_0[int(1)])  } };
    TransformationMatrix_0 _S6 = { _S5, float2(_S1.transformation_0.translation_0)  };
    Underline_0 _S7 = { _S1.order_0, _S1.pad_0, _S2, _S4, _S1.color_0, _S1.thickness_0, _S1.style_0, _S6 };
    return _S7;
}

float2 unit_vertex_0(uint vertex_id_1, KernelContext_0 thread* kernelContext_1)
{
    return float2(*(kernelContext_1->unit_vertices_0+vertex_id_1)) ;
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
    float x_0 = c_0 * (1.0f - abs(fmod(h_1, 2.0f) - 1.0f));
    float m_0 = hsla_0->l_0 - c_0 / 2.0f;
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
    uint _S10;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S10 = shapes_0->top_left_1;
        }
        else
        {
            _S10 = shapes_0->bottom_left_1;
        }
        return _S10;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S10 = shapes_0->top_right_1;
    }
    else
    {
        _S10 = shapes_0->bottom_right_1;
    }
    return _S10;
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
    float _S11;
    if(x_1 <= 0.0f)
    {
        _S11 = 0.0f;
    }
    else
    {
        _S11 = exp2(e_0 * log2(x_1));
    }
    return _S11;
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
    float _S12 = inset_0.x;
    float _S13 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_2;
    if((_S12 > 0.0f) | (_S13 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S12 - _S13, - r_1, r_1);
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
        float2 b_3 = b_1 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S12) ;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * float2(_S13) ;
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    float _S14 = a_2.x;
    float _S15 = b_2.x;
    float _S16 = _S14 - _S15;
    float _S17 = b_2.y;
    float _S18 = a_2.y;
    float _S19 = _S17 - _S18;
    float2 axes_0 = float2(_S16, _S19);
    if((_S16 <= 0.0f) | (_S19 <= 0.0f))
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
        a_2 = (float2(_S14, _S17) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S15, _S18)) / axes_0;
    }
    float2 _S20 = max(a_2, float2(0.0f) );
    float _S21 = _S20.x;
    float _S22 = _S20.y;
    float _S23 = max(_S21, _S22);
    if(_S23 <= 0.0f)
    {
        float _S24 = min(_S16, _S19);
        if(convex_0)
        {
            start_0 = - _S24;
        }
        else
        {
            start_0 = _S24;
        }
        return start_0;
    }
    float l_1 = _S23 * shape_pow_0(shape_pow_0(_S21 / _S23, n_0) + shape_pow_0(_S22 / _S23, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S25 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S21 / l_1, _S25), shape_pow_0(_S22 / l_1, _S25));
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_2, const Corners_0 thread* corner_radii_2, const CornerShapes_0 thread* shapes_1)
{
    float2 half_size_0 = bounds_2->size_0 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_2->origin_0 + half_size_0);
    float _S26 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S27 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((_S27 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S26) , _S26);
    }
    float2 inset_1 = corner_shape_insets_0(_S27);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, _S26, _S27, inset_1));
}

float content_mask_coverage_0(float2 position_3, const Bounds_0 thread* mask_1, const Corners_0 thread* radii_0, const CornerShapes_0 thread* shapes_2)
{
    if(((((radii_0->top_left_0) == 0.0f) & ((radii_0->top_right_0) == 0.0f)) & ((radii_0->bottom_right_0) == 0.0f)) & ((radii_0->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S28 = shaped_quad_sdf_0(position_3, mask_1, radii_0, shapes_2);
    return saturate(0.5f - _S28);
}

float content_mask_coverage_1(float2 position_4, const ContentMask_0 thread* mask_2)
{
    float _S29 = content_mask_coverage_0(position_4, &mask_2->bounds_0, &mask_2->corner_radii_0, &mask_2->corner_shapes_0);
    return _S29;
}

float dot_coverage_0(float along_0, float depth_0, float span_0, float w_0, float r0_0, float r1_0)
{
    float radius_0 = 0.5f * w_0;
    float _S30 = max(radius_0, r0_0);
    float _S31 = max(_S30, span_0 - max(radius_0, r1_0));
    float a_3 = _S30 - radius_0;
    float _S32 = max(0.0f, r1_0 - radius_0);
    float arc0_0 = 0.78539818525314331f * a_3;
    float arc1_0 = 0.78539818525314331f * _S32;
    float total_0 = arc0_0 + _S31 - _S30 + arc1_0;
    float _S33 = arc0_0 + along_0 - _S30;
    float s_2;
    if((along_0 < _S30) & (a_3 > 0.0f))
    {
        s_2 = arc0_0 - a_3 * atan2(_S30 - along_0, max(0.0f, r0_0 - depth_0));
    }
    else
    {
        if((along_0 > _S31) & (_S32 > 0.0f))
        {
            s_2 = total_0 - arc1_0 + _S32 * atan2(along_0 - _S31, max(0.0f, r1_0 - depth_0));
        }
        else
        {
            s_2 = _S33;
        }
    }
    bool _S34 = total_0 <= w_0;
    if((_S34 & (a_3 == 0.0f)) & (_S32 == 0.0f))
    {
        return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), float2(span_0 * 0.5f, radius_0)));
    }
    float _S35 = max(1.0f, floor(total_0 / (2.0f * w_0) + 0.5f));
    float _S36 = max(9.9999997473787516e-06f, total_0 / _S35);
    float at_0;
    if(_S34)
    {
        at_0 = total_0 * 0.5f;
    }
    else
    {
        at_0 = clamp(floor(s_2 / _S36 + 0.5f), 0.0f, _S35) * _S36;
    }
    float2 _S37 = float2(_S30 + at_0 - arc0_0, radius_0);
    float2 center_0;
    if(at_0 < arc0_0)
    {
        float angle_0 = (arc0_0 - at_0) / max(a_3, 9.9999997473787516e-06f);
        center_0 = float2(_S30 - a_3 * sin(angle_0), r0_0 - a_3 * cos(angle_0));
    }
    else
    {
        if(at_0 > (total_0 - arc1_0))
        {
            float angle_1 = (at_0 - total_0 + arc1_0) / max(_S32, 9.9999997473787516e-06f);
            center_0 = float2(_S31 + _S32 * sin(angle_1), r1_0 - _S32 * cos(angle_1));
        }
        else
        {
            center_0 = _S37;
        }
    }
    return saturate(radius_0 + 0.5f - distance(float2(along_0, depth_0), center_0));
}

float decoration_coverage_0(uint style_1, float2 pos_0, float width_0, float t_0)
{
    if(style_1 == 2U)
    {
        float _S38 = min(width_0, 3.0f * t_0);
        float _S39 = width_0 - _S38;
        float _S40 = max(0.0010000000474974513f, _S39 / max(1.0f, floor(_S39 / (5.0f * t_0) + 0.5f)));
        float _S41 = 0.5f * _S38;
        float x_2 = pos_0.x - _S41;
        return saturate(0.5f + _S41 - abs(x_2 - _S40 * floor(x_2 / _S40 + 0.5f)));
    }
    if(style_1 == 3U)
    {
        return dot_coverage_0(pos_0.x, pos_0.y, width_0, t_0, 0.0f, 0.0f);
    }
    return saturate(0.5f + abs(pos_0.y - 1.5f * t_0) - 0.5f * t_0);
}

float4 blend_color_0(float4 color_1, float coverage_0)
{
    thread float4 _S42 = color_1;
    _S42.w = _S42.w * coverage_0;
    return _S42;
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint underline_id_0 [[user(TEXCOORD)]];
    float2 local_position_0 [[user(TEXCOORD_1)]];
    [[flat]] float4 color_2 [[user(TEXCOORD_2)]];
};

[[fragment]] pixelOutput_0 underline_fragment(pixelInput_0 _S43 [[stage_in]], float4 position_5 [[position]], const Underline_natural_0 device* underlines_1 [[buffer(1)]], const packed_float2 device* unit_vertices_1 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_3;
    (&kernelContext_3)->underlines_0 = underlines_1;
    (&kernelContext_3)->unit_vertices_0 = unit_vertices_1;
    (&kernelContext_3)->Viewport_0 = Viewport_1;
    Underline_0 _S44 = load_underline_0(_S43.underline_id_0, &kernelContext_3);
    float2 _S45 = position_5.xy;
    thread ContentMask_0 _S46 = _S44.content_mask_0;
    float _S47 = content_mask_coverage_1(_S45, &_S46);
    float mask_3;
    if((_S44.style_0) >= 2U)
    {
        mask_3 = _S47 * decoration_coverage_0(_S44.style_0, _S43.local_position_0 - _S44.bounds_1.origin_0, _S44.bounds_1.size_0.x, _S44.thickness_0);
    }
    else
    {
        mask_3 = _S47;
    }
    if((_S44.style_0) == 1U)
    {
        float half_thickness_0 = _S44.thickness_0 * 0.5f;
        float _S48 = _S44.bounds_1.size_0.y;
        float2 st_0 = (_S43.local_position_0 - _S44.bounds_1.origin_0) / float2(_S48)  - float2(0.0f, 0.5f);
        float frequency_0 = 6.2831854820251465f * _S44.thickness_0 / _S48;
        float amplitude_0 = _S44.thickness_0 * 0.80000001192092896f / _S48;
        float _S49 = st_0.x * frequency_0;
        float dSine_0 = cos(_S49) * amplitude_0 * frequency_0;
        float distance_in_pixels_0 = (st_0.y - sin(_S49) * amplitude_0) / sqrt(1.0f + dSine_0 * dSine_0) * _S48;
        pixelOutput_0 _S50 = { blend_color_0(_S43.color_2, saturate(0.5f - max(- (distance_in_pixels_0 + half_thickness_0), distance_in_pixels_0 - half_thickness_0)) * mask_3) };
        return _S50;
    }
    else
    {
        pixelOutput_0 _S51 = { blend_color_0(_S43.color_2, mask_3) };
        return _S51;
    }
}

struct underline_vertex_Result_0
{
    float4 position_6 [[position]];
    uint underline_id_1 [[user(TEXCOORD)]];
    float2 local_position_1 [[user(TEXCOORD_1)]];
    float4 color_3 [[user(TEXCOORD_2)]];
    float clip_distance_0 [[clip_distance]][4];
};

struct UnderlineVarying_0
{
    float4 position_7;
    uint underline_id_2;
    float2 local_position_2;
    float4 color_4;
};

struct underline_vertex_Result_1
{
    float4 position_8;
    uint underline_id_3;
    float2 local_position_3;
    float4 color_5;
    float4 clip_distance_1;
};

[[vertex]] underline_vertex_Result_0 underline_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const Underline_natural_0 device* underlines_2 [[buffer(1)]], const packed_float2 device* unit_vertices_2 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_4;
    (&kernelContext_4)->underlines_0 = underlines_2;
    (&kernelContext_4)->unit_vertices_0 = unit_vertices_2;
    (&kernelContext_4)->Viewport_0 = Viewport_2;
    uint _S52 = instance_id_2 - first_instance_2;
    thread VertexIndices_0 _S53;
    (&_S53)->vertex_id_0 = vertex_id_2;
    (&_S53)->instance_id_1 = _S52;
    (&_S53)->first_instance_1 = first_instance_2;
    uint _S54 = instance_index_1(&_S53);
    Underline_0 _S55 = load_underline_0(_S54, &kernelContext_4);
    thread UnderlineVarying_0 output_1;
    (&output_1)->underline_id_2 = _S54;
    float2 _S56 = unit_vertex_0(vertex_id_2, &kernelContext_4);
    float2 _S57 = _S56 * _S55.bounds_1.size_0 + _S55.bounds_1.origin_0;
    (&output_1)->local_position_2 = _S57;
    thread TransformationMatrix_0 _S58 = _S55.transformation_0;
    float2 _S59 = transform_position_0(_S57, &_S58);
    float4 _S60 = device_position_0(_S59, &kernelContext_4);
    (&output_1)->position_7 = _S60;
    thread Hsla_0 _S61 = _S55.color_0;
    float4 _S62 = hsla_to_rgba_0(&_S61);
    (&output_1)->color_4 = _S62;
    thread Bounds_0 _S63 = _S55.content_mask_0.bounds_0;
    float4 _S64 = clip_distances_1(_S59, &_S63);
    thread underline_vertex_Result_1 _S65;
    (&_S65)->position_8 = output_1.position_7;
    (&_S65)->underline_id_3 = output_1.underline_id_2;
    (&_S65)->local_position_3 = output_1.local_position_2;
    (&_S65)->color_5 = output_1.color_4;
    (&_S65)->clip_distance_1 = _S64;
    thread underline_vertex_Result_0 _S66;
    (&_S66)->position_6 = _S65.position_8;
    (&_S66)->underline_id_1 = _S65.underline_id_3;
    (&_S66)->local_position_1 = _S65.local_position_3;
    (&_S66)->color_3 = _S65.color_5;
    (&_S66)->clip_distance_0[int(0)] = _S65.clip_distance_1[int(0)];
    (&_S66)->clip_distance_0[int(1)] = _S65.clip_distance_1[int(1)];
    (&_S66)->clip_distance_0[int(2)] = _S65.clip_distance_1[int(2)];
    (&_S66)->clip_distance_0[int(3)] = _S65.clip_distance_1[int(3)];
    return _S66;
}
