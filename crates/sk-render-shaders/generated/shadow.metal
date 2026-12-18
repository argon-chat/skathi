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

struct Shadow_natural_0
{
    uint order_0;
    float blur_radius_0;
    Bounds_natural_0 bounds_1;
    Corners_0 corner_radii_1;
    ContentMask_natural_0 content_mask_0;
    Hsla_0 color_0;
    Bounds_natural_0 shape_bounds_0;
    Corners_0 shape_corner_radii_0;
    uint inset_0;
    uint pad_0;
    TransformationMatrix_natural_0 transformation_0;
    Bounds_natural_0 element_bounds_0;
    CornerShapes_0 corner_shapes_1;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const Shadow_natural_0 device* shadows_0;
    const packed_float2 device* unit_vertices_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
};

Shadow_0 load_shadow_0(uint index_0, KernelContext_0 thread* kernelContext_0)
{
    Shadow_natural_0 _S1 = kernelContext_0->shadows_0[index_0];
    Bounds_0 _S2 = { float2(_S1.bounds_1.origin_0) , float2(_S1.bounds_1.size_0)  };
    Bounds_0 _S3 = { float2(_S1.content_mask_0.bounds_0.origin_0) , float2(_S1.content_mask_0.bounds_0.size_0)  };
    ContentMask_0 _S4 = { _S3, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    Bounds_0 _S5 = { float2(_S1.shape_bounds_0.origin_0) , float2(_S1.shape_bounds_0.size_0)  };
    array<float2, int(2)> _S6 = { { float2(_S1.transformation_0.rotation_scale_0.data_0[int(0)]) , float2(_S1.transformation_0.rotation_scale_0.data_0[int(1)])  } };
    TransformationMatrix_0 _S7 = { _S6, float2(_S1.transformation_0.translation_0)  };
    Bounds_0 _S8 = { float2(_S1.element_bounds_0.origin_0) , float2(_S1.element_bounds_0.size_0)  };
    Shadow_0 _S9 = { _S1.order_0, _S1.blur_radius_0, _S2, _S1.corner_radii_1, _S4, _S1.color_0, _S5, _S1.shape_corner_radii_0, _S1.inset_0, _S1.pad_0, _S7, _S8, _S1.corner_shapes_1 };
    return _S9;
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
    float _S10 = hsla_0->a_0;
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
                    float _S11 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S11;
                }
            }
        }
    }
    thread float4 rgba_0;
    rgba_0.x = r_0 + m_0;
    rgba_0.y = g_0 + m_0;
    rgba_0.z = b_0 + m_0;
    rgba_0.w = _S10;
    return rgba_0;
}

float erf7_0(float x_1)
{
    float _S12 = clamp(x_1, -10.0f, 10.0f) * (2.0f / sqrt(3.1415927410125732f));
    float xx_0 = _S12 * _S12;
    float _S13 = _S12 + (0.24295000731945038f + (0.033950001001358032f + 0.010400000028312206f * xx_0) * xx_0) * (_S12 * xx_0);
    return _S13 / sqrt(1.0f + _S13 * _S13);
}

struct PreparedBlurredRoundedRect_0
{
    float4 shape_0;
    float4 r1_0;
    float4 exponent_0;
    float4 scale_0;
};

PreparedBlurredRoundedRect_0 prepare_blurred_rounded_rect_0(float2 size_1, const Corners_0 thread* corner_radii_2, float sigma_0)
{
    float _S14 = max(sigma_0 * sqrt(2.0f), 9.99999997475242708e-07f);
    float s_inv_0 = 1.0f / _S14;
    float _S15 = size_1.x;
    float _S16 = size_1.y;
    float _S17 = min(_S15, _S16);
    float4 radii_0 = float4(corner_radii_2->top_left_0, corner_radii_2->top_right_0, corner_radii_2->bottom_right_0, corner_radii_2->bottom_left_0);
    float4 _S18 = radii_0 * radii_0;
    float4 _S19 = float4((0.5f * _S17)) ;
    float4 _S20 = min(sqrt(_S18 + float4((1.3224999904632568f * _S14 * _S14)) ), _S19);
    float4 _S21 = min(sqrt(_S18 + float4((4.0f * _S14 * _S14)) ), _S19);
    float2 half_extent_0 = float2((0.5f * s_inv_0))  * size_1;
    float _S22 = half_extent_0.x;
    float _S23 = half_extent_0.y;
    float delta_0 = 1.25f * _S14 * (exp(- _S22 * _S22) - exp(- _S23 * _S23));
    float _S24 = _S15 + min(delta_0, 0.0f);
    float _S25 = _S16 - max(delta_0, 0.0f);
    float4 _S26 = float4(0.5f) ;
    float4 peak_0 = float4((s_inv_0 * 0.5f))  * (float4(max(_S24, _S25))  - _S26 * radii_0);
    thread PreparedBlurredRoundedRect_0 output_0;
    (&output_0)->shape_0 = float4(float2(0.5f)  * float2(_S24, _S25), s_inv_0, _S17);
    (&output_0)->r1_0 = _S21;
    (&output_0)->exponent_0 = float4(2.0f)  * _S21 / _S20;
    (&output_0)->scale_0 = _S26 * float4(erf7_0(peak_0.x), erf7_0(peak_0.y), erf7_0(peak_0.z), erf7_0(peak_0.w));
    return output_0;
}

float4 clip_distances_0(float2 position_1, float2 origin_1, float2 size_2)
{
    float2 tl_0 = position_1 - origin_1;
    float2 br_0 = origin_1 + size_2 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, const Bounds_0 thread* mask_0)
{
    return clip_distances_0(position_2, mask_0->origin_0, mask_0->size_0);
}

CornerShapes_0 CornerShapes_x24init_0(uint top_left_2, uint top_right_2, uint bottom_right_2, uint bottom_left_2)
{
    thread CornerShapes_0 _S27;
    (&_S27)->top_left_1 = top_left_2;
    (&_S27)->top_right_1 = top_right_2;
    (&_S27)->bottom_right_1 = bottom_right_2;
    (&_S27)->bottom_left_1 = bottom_left_2;
    return _S27;
}

CornerShapes_0 corner_shapes_without_insets_0(const CornerShapes_0 thread* shapes_0)
{
    return CornerShapes_x24init_0((shapes_0->top_left_1) & 4095U, (shapes_0->top_right_1) & 4095U, (shapes_0->bottom_right_1) & 4095U, (shapes_0->bottom_left_1) & 4095U);
}

float pick_corner_radius_0(float2 center_to_point_0, const Corners_0 thread* corner_radii_3)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_3->top_left_0;
        }
        else
        {
            return corner_radii_3->bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_3->top_right_0;
        }
        else
        {
            return corner_radii_3->bottom_right_0;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, const CornerShapes_0 thread* shapes_1)
{
    uint _S28;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S28 = shapes_1->top_left_1;
        }
        else
        {
            _S28 = shapes_1->bottom_left_1;
        }
        return _S28;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S28 = shapes_1->top_right_1;
    }
    else
    {
        _S28 = shapes_1->bottom_right_1;
    }
    return _S28;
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

float shape_pow_0(float x_2, float e_0)
{
    float _S29;
    if(x_2 <= 0.0f)
    {
        _S29 = 0.0f;
    }
    else
    {
        _S29 = exp2(e_0 * log2(x_2));
    }
    return _S29;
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
    float _S30 = inset_1.x;
    float _S31 = inset_1.y;
    float start_0;
    float2 a_2;
    float2 b_2;
    if((_S30 > 0.0f) | (_S31 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S30 - _S31, - r_1, r_1);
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
        float2 b_3 = b_1 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S30) ;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * float2(_S31) ;
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    float _S32 = a_2.x;
    float _S33 = b_2.x;
    float _S34 = _S32 - _S33;
    float _S35 = b_2.y;
    float _S36 = a_2.y;
    float _S37 = _S35 - _S36;
    float2 axes_0 = float2(_S34, _S37);
    if((_S34 <= 0.0f) | (_S37 <= 0.0f))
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
        a_2 = (float2(_S32, _S35) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S33, _S36)) / axes_0;
    }
    float2 _S38 = max(a_2, float2(0.0f) );
    float _S39 = _S38.x;
    float _S40 = _S38.y;
    float _S41 = max(_S39, _S40);
    if(_S41 <= 0.0f)
    {
        float _S42 = min(_S34, _S37);
        if(convex_0)
        {
            start_0 = - _S42;
        }
        else
        {
            start_0 = _S42;
        }
        return start_0;
    }
    float l_1 = _S41 * shape_pow_0(shape_pow_0(_S39 / _S41, n_0) + shape_pow_0(_S40 / _S41, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S43 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S39 / l_1, _S43), shape_pow_0(_S40 / l_1, _S43));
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_2, const Corners_0 thread* corner_radii_4, const CornerShapes_0 thread* shapes_2)
{
    float2 half_size_0 = bounds_2->size_0 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_2->origin_0 + half_size_0);
    float _S44 = pick_corner_radius_0(center_to_point_2, corner_radii_4);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S45 = pick_corner_shape_0(center_to_point_2, shapes_2);
    if((_S45 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S44) , _S44);
    }
    float2 inset_2 = corner_shape_insets_0(_S45);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_2 - corner_to_point_0, _S44, _S45, inset_2));
}

PreparedBlurredRoundedRect_0 PreparedBlurredRoundedRect_x24init_0(float4 shape_1, float4 r1_1, float4 exponent_1, float4 scale_1)
{
    thread PreparedBlurredRoundedRect_0 _S46;
    (&_S46)->shape_0 = shape_1;
    (&_S46)->r1_0 = r1_1;
    (&_S46)->exponent_0 = exponent_1;
    (&_S46)->scale_0 = scale_1;
    return _S46;
}

Corners_0 Corners_x24init_0(float top_left_3, float top_right_3, float bottom_right_3, float bottom_left_3)
{
    thread Corners_0 _S47;
    (&_S47)->top_left_0 = top_left_3;
    (&_S47)->top_right_0 = top_right_3;
    (&_S47)->bottom_right_0 = bottom_right_3;
    (&_S47)->bottom_left_0 = bottom_left_3;
    return _S47;
}

float pick_corner_0(float2 center_to_point_3, float4 values_0)
{
    thread Corners_0 _S48 = Corners_x24init_0(values_0.x, values_0.y, values_0.z, values_0.w);
    float _S49 = pick_corner_radius_0(center_to_point_3, &_S48);
    return _S49;
}

float blurred_rounded_rect_0(float2 center_to_point_4, const PreparedBlurredRoundedRect_0 thread* prepared_0)
{
    float r1_2 = pick_corner_0(center_to_point_4, prepared_0->r1_0);
    float exponent_2 = pick_corner_0(center_to_point_4, prepared_0->exponent_0);
    float scale_2 = pick_corner_0(center_to_point_4, prepared_0->scale_0);
    float s_inv_1 = prepared_0->shape_0.z;
    float min_edge_0 = prepared_0->shape_0.w;
    float2 p0_0 = abs(center_to_point_4) - (prepared_0->shape_0.xy - float2(r1_2) );
    float2 _S50 = max(p0_0, float2(0.0f) );
    float d_pos_0;
    if(all(_S50 > (float2(0.0f) )))
    {
        d_pos_0 = pow(pow(_S50.x, exponent_2) + pow(_S50.y, exponent_2), 1.0f / exponent_2);
    }
    else
    {
        d_pos_0 = _S50.x + _S50.y;
    }
    float d_1 = d_pos_0 + min(max(p0_0.x, p0_0.y), 0.0f) - r1_2;
    return scale_2 * (erf7_0(s_inv_1 * (min_edge_0 + d_1)) - erf7_0(s_inv_1 * d_1));
}

float content_mask_coverage_0(float2 position_3, const Bounds_0 thread* mask_1, const Corners_0 thread* radii_1, const CornerShapes_0 thread* shapes_3)
{
    if(((((radii_1->top_left_0) == 0.0f) & ((radii_1->top_right_0) == 0.0f)) & ((radii_1->bottom_right_0) == 0.0f)) & ((radii_1->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S51 = shaped_quad_sdf_0(position_3, mask_1, radii_1, shapes_3);
    return saturate(0.5f - _S51);
}

float content_mask_coverage_1(float2 position_4, const ContentMask_0 thread* mask_2)
{
    float _S52 = content_mask_coverage_0(position_4, &mask_2->bounds_0, &mask_2->corner_radii_0, &mask_2->corner_shapes_0);
    return _S52;
}

float4 blend_color_0(float4 color_1, float coverage_0)
{
    thread float4 _S53 = color_1;
    _S53.w = _S53.w * coverage_0;
    return _S53;
}

struct pixelOutput_0
{
    float4 output_1 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint shadow_id_0 [[user(TEXCOORD)]];
    float2 local_position_0 [[user(TEXCOORD_1)]];
    [[flat]] float4 color_2 [[user(TEXCOORD_2)]];
    [[flat]] float4 blur_shape_0 [[user(TEXCOORD_3)]];
    [[flat]] float4 blur_r1_0 [[user(TEXCOORD_4)]];
    [[flat]] float4 blur_exponent_0 [[user(TEXCOORD_5)]];
    [[flat]] float4 blur_scale_0 [[user(TEXCOORD_6)]];
};

[[fragment]] pixelOutput_0 shadow_fragment(pixelInput_0 _S54 [[stage_in]], float4 position_5 [[position]], const Shadow_natural_0 device* shadows_1 [[buffer(1)]], const packed_float2 device* unit_vertices_1 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_3;
    (&kernelContext_3)->shadows_0 = shadows_1;
    (&kernelContext_3)->unit_vertices_0 = unit_vertices_1;
    (&kernelContext_3)->Viewport_0 = Viewport_1;
    Shadow_0 _S55 = load_shadow_0(_S54.shadow_id_0, &kernelContext_3);
    thread CornerShapes_0 _S56 = _S55.corner_shapes_1;
    CornerShapes_0 _S57 = corner_shapes_without_insets_0(&_S56);
    float alpha_0;
    if((_S55.blur_radius_0) == 0.0f)
    {
        thread Bounds_0 _S58 = _S55.shape_bounds_0;
        thread Corners_0 _S59 = _S55.shape_corner_radii_0;
        thread CornerShapes_0 _S60 = _S55.corner_shapes_1;
        float _S61 = shaped_quad_sdf_0(_S54.local_position_0, &_S58, &_S59, &_S60);
        alpha_0 = saturate(0.5f - _S61);
    }
    else
    {
        float2 center_to_point_5 = _S54.local_position_0 - (_S55.shape_bounds_0.origin_0 + _S55.shape_bounds_0.size_0 / float2(2.0f) );
        thread CornerShapes_0 _S62 = _S55.corner_shapes_1;
        uint _S63 = pick_corner_shape_0(center_to_point_5, &_S62);
        if((_S63 & 4095U) == 0U)
        {
            thread PreparedBlurredRoundedRect_0 _S64 = PreparedBlurredRoundedRect_x24init_0(_S54.blur_shape_0, _S54.blur_r1_0, _S54.blur_exponent_0, _S54.blur_scale_0);
            float _S65 = blurred_rounded_rect_0(center_to_point_5, &_S64);
            alpha_0 = _S65;
        }
        else
        {
            thread Bounds_0 _S66 = _S55.shape_bounds_0;
            thread Corners_0 _S67 = _S55.shape_corner_radii_0;
            thread CornerShapes_0 _S68 = _S55.corner_shapes_1;
            float _S69 = shaped_quad_sdf_0(_S54.local_position_0, &_S66, &_S67, &_S68);
            float s_inv_2 = _S54.blur_shape_0.z;
            alpha_0 = pick_corner_0(center_to_point_5, _S54.blur_scale_0) * (erf7_0(s_inv_2 * (_S54.blur_shape_0.w + _S69)) - erf7_0(s_inv_2 * _S69));
        }
    }
    if((_S55.inset_0) == 1U)
    {
        float alpha_1 = 1.0f - alpha_0;
        thread Bounds_0 _S70 = _S55.element_bounds_0;
        thread Corners_0 _S71 = _S55.corner_radii_1;
        thread CornerShapes_0 _S72 = _S57;
        float _S73 = shaped_quad_sdf_0(_S54.local_position_0, &_S70, &_S71, &_S72);
        alpha_0 = alpha_1 * saturate(0.5f - _S73);
    }
    else
    {
        if((_S55.inset_0) == 0U)
        {
            thread Bounds_0 _S74 = _S55.element_bounds_0;
            thread Corners_0 _S75 = _S55.corner_radii_1;
            thread CornerShapes_0 _S76 = _S57;
            float _S77 = shaped_quad_sdf_0(_S54.local_position_0, &_S74, &_S75, &_S76);
            alpha_0 = alpha_0 * saturate(0.5f + _S77);
        }
    }
    float2 _S78 = position_5.xy;
    thread ContentMask_0 _S79 = _S55.content_mask_0;
    float _S80 = content_mask_coverage_1(_S78, &_S79);
    pixelOutput_0 _S81 = { blend_color_0(_S54.color_2, alpha_0 * _S80) };
    return _S81;
}

struct shadow_vertex_Result_0
{
    float4 position_6 [[position]];
    uint shadow_id_1 [[user(TEXCOORD)]];
    float2 local_position_1 [[user(TEXCOORD_1)]];
    float4 color_3 [[user(TEXCOORD_2)]];
    float4 blur_shape_1 [[user(TEXCOORD_3)]];
    float4 blur_r1_1 [[user(TEXCOORD_4)]];
    float4 blur_exponent_1 [[user(TEXCOORD_5)]];
    float4 blur_scale_1 [[user(TEXCOORD_6)]];
    float clip_distance_0 [[clip_distance]][4];
};

struct ShadowVarying_0
{
    float4 position_7;
    uint shadow_id_2;
    float2 local_position_2;
    float4 color_4;
    float4 blur_shape_2;
    float4 blur_r1_2;
    float4 blur_exponent_2;
    float4 blur_scale_2;
};

struct shadow_vertex_Result_1
{
    float4 position_8;
    uint shadow_id_3;
    float2 local_position_3;
    float4 color_5;
    float4 blur_shape_3;
    float4 blur_r1_3;
    float4 blur_exponent_3;
    float4 blur_scale_3;
    float4 clip_distance_1;
};

[[vertex]] shadow_vertex_Result_0 shadow_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const Shadow_natural_0 device* shadows_2 [[buffer(1)]], const packed_float2 device* unit_vertices_2 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_4;
    (&kernelContext_4)->shadows_0 = shadows_2;
    (&kernelContext_4)->unit_vertices_0 = unit_vertices_2;
    (&kernelContext_4)->Viewport_0 = Viewport_2;
    uint _S82 = instance_id_2 - first_instance_2;
    thread VertexIndices_0 _S83;
    (&_S83)->vertex_id_0 = vertex_id_2;
    (&_S83)->instance_id_1 = _S82;
    (&_S83)->first_instance_1 = first_instance_2;
    uint _S84 = instance_index_1(&_S83);
    Shadow_0 _S85 = load_shadow_0(_S84, &kernelContext_4);
    thread ShadowVarying_0 output_2;
    (&output_2)->shadow_id_2 = _S84;
    float2 _S86 = unit_vertex_0(vertex_id_2, &kernelContext_4);
    float2 _S87 = _S86 * _S85.bounds_1.size_0 + _S85.bounds_1.origin_0;
    (&output_2)->local_position_2 = _S87;
    thread TransformationMatrix_0 _S88 = _S85.transformation_0;
    float2 _S89 = transform_position_0(_S87, &_S88);
    float4 _S90 = device_position_0(_S89, &kernelContext_4);
    (&output_2)->position_7 = _S90;
    thread Hsla_0 _S91 = _S85.color_0;
    float4 _S92 = hsla_to_rgba_0(&_S91);
    (&output_2)->color_4 = _S92;
    thread Corners_0 _S93 = _S85.shape_corner_radii_0;
    PreparedBlurredRoundedRect_0 _S94 = prepare_blurred_rounded_rect_0(_S85.shape_bounds_0.size_0, &_S93, _S85.blur_radius_0);
    (&output_2)->blur_shape_2 = _S94.shape_0;
    (&output_2)->blur_r1_2 = _S94.r1_0;
    (&output_2)->blur_exponent_2 = _S94.exponent_0;
    (&output_2)->blur_scale_2 = _S94.scale_0;
    thread Bounds_0 _S95 = _S85.content_mask_0.bounds_0;
    float4 _S96 = clip_distances_1(_S89, &_S95);
    thread shadow_vertex_Result_1 _S97;
    (&_S97)->position_8 = output_2.position_7;
    (&_S97)->shadow_id_3 = output_2.shadow_id_2;
    (&_S97)->local_position_3 = output_2.local_position_2;
    (&_S97)->color_5 = output_2.color_4;
    (&_S97)->blur_shape_3 = output_2.blur_shape_2;
    (&_S97)->blur_r1_3 = output_2.blur_r1_2;
    (&_S97)->blur_exponent_3 = output_2.blur_exponent_2;
    (&_S97)->blur_scale_3 = output_2.blur_scale_2;
    (&_S97)->clip_distance_1 = _S96;
    thread shadow_vertex_Result_0 _S98;
    (&_S98)->position_6 = _S97.position_8;
    (&_S98)->shadow_id_1 = _S97.shadow_id_3;
    (&_S98)->local_position_1 = _S97.local_position_3;
    (&_S98)->color_3 = _S97.color_5;
    (&_S98)->blur_shape_1 = _S97.blur_shape_3;
    (&_S98)->blur_r1_1 = _S97.blur_r1_3;
    (&_S98)->blur_exponent_1 = _S97.blur_exponent_3;
    (&_S98)->blur_scale_1 = _S97.blur_scale_3;
    (&_S98)->clip_distance_0[int(0)] = _S97.clip_distance_1[int(0)];
    (&_S98)->clip_distance_0[int(1)] = _S97.clip_distance_1[int(1)];
    (&_S98)->clip_distance_0[int(2)] = _S97.clip_distance_1[int(2)];
    (&_S98)->clip_distance_0[int(3)] = _S97.clip_distance_1[int(3)];
    return _S98;
}
