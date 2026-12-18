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

struct PathTile_natural_0
{
    uint paint_0;
    uint curve_start_0;
    uint curve_count_0;
    int backdrop_0;
    packed_float2 top_left_0;
    packed_float2 bottom_right_0;
    packed_float2 reference_0;
    packed_float2 curves_top_left_0;
    packed_float2 curves_bottom_right_0;
};

struct Bounds_natural_0
{
    packed_float2 origin_0;
    packed_float2 size_0;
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

struct PathPaint_natural_0
{
    Bounds_natural_0 bounds_1;
    ContentMask_natural_0 content_mask_0;
    Background_0 color_1;
    uint even_odd_0;
    uint pad_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct PathCurve_natural_0
{
    packed_float2 p0_0;
    packed_float2 p1_0;
    packed_float2 a_1;
    packed_float2 b_0;
    float sign_0;
    uint pad_1;
};

struct KernelContext_0
{
    const PathTile_natural_0 device* path_tiles_0;
    const PathPaint_natural_0 device* path_paints_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    const PathCurve_natural_0 device* path_curves_0;
};

PathTile_0 load_path_tile_0(uint index_0, KernelContext_0 thread* kernelContext_0)
{
    PathTile_natural_0 _S1 = kernelContext_0->path_tiles_0[index_0];
    PathTile_0 _S2 = { _S1.paint_0, _S1.curve_start_0, _S1.curve_count_0, _S1.backdrop_0, float2(_S1.top_left_0) , float2(_S1.bottom_right_0) , float2(_S1.reference_0) , float2(_S1.curves_top_left_0) , float2(_S1.curves_bottom_right_0)  };
    return _S2;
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

struct PathPaint_0
{
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Background_0 color_1;
    uint even_odd_0;
    uint pad_0;
};

PathPaint_0 load_path_paint_0(uint index_1, KernelContext_0 thread* kernelContext_1)
{
    PathPaint_natural_0 _S3 = kernelContext_1->path_paints_0[index_1];
    Bounds_0 _S4 = { float2(_S3.bounds_1.origin_0) , float2(_S3.bounds_1.size_0)  };
    Bounds_0 _S5 = { float2(_S3.content_mask_0.bounds_0.origin_0) , float2(_S3.content_mask_0.bounds_0.size_0)  };
    ContentMask_0 _S6 = { _S5, _S3.content_mask_0.corner_radii_0, _S3.content_mask_0.corner_shapes_0 };
    PathPaint_0 _S7 = { _S4, _S6, _S3.color_1, _S3.even_odd_0, _S3.pad_0 };
    return _S7;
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
    float b_1;
    if((h_1 >= 0.0f) & (h_1 < 1.0f))
    {
        r_0 = c_0;
        g_0 = x_1;
        b_1 = 0.0f;
    }
    else
    {
        if((h_1 >= 1.0f) & (h_1 < 2.0f))
        {
            r_0 = x_1;
            g_0 = c_0;
            b_1 = 0.0f;
        }
        else
        {
            if((h_1 >= 2.0f) & (h_1 < 3.0f))
            {
                r_0 = 0.0f;
                g_0 = c_0;
                b_1 = x_1;
            }
            else
            {
                if((h_1 >= 3.0f) & (h_1 < 4.0f))
                {
                    r_0 = 0.0f;
                    g_0 = x_1;
                    b_1 = c_0;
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
                    b_1 = _S9;
                }
            }
        }
    }
    thread float4 rgba_0;
    rgba_0.x = r_0 + m_0;
    rgba_0.y = g_0 + m_0;
    rgba_0.z = b_1 + m_0;
    rgba_0.w = _S8;
    return rgba_0;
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

PathCurve_0 load_path_curve_0(uint index_2, KernelContext_0 thread* kernelContext_3)
{
    PathCurve_natural_0 _S10 = kernelContext_3->path_curves_0[index_2];
    PathCurve_0 _S11 = { float2(_S10.p0_0) , float2(_S10.p1_0) , float2(_S10.a_1) , float2(_S10.b_0) , _S10.sign_0, _S10.pad_1 };
    return _S11;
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

void add_curve_winding_0(const PathCurve_0 thread* curve_0, float2 center_0, float2 thread* winding_0, float2 thread* weight_0)
{
    float _S12 = curve_0->p0_0.x;
    float _S13 = curve_0->p1_0.x;
    float _S14 = min(_S12, _S13);
    float _S15 = max(_S12, _S13);
    float _S16 = curve_0->p0_0.y;
    float _S17 = center_0.y;
    float _S18 = curve_0->p1_0.y;
    if((_S16 <= _S17) & (_S17 < _S18))
    {
        float _S19 = center_0.x;
        if(_S15 <= (_S19 - 0.5f))
        {
            (*winding_0).x = (*winding_0).x + curve_0->sign_0;
        }
        else
        {
            float t_0 = monotone_quadratic_root_0(curve_0->a_1.y, curve_0->b_0.y, _S16 - _S17, 1.0f);
            float distance_0 = _S19 - ((curve_0->a_1.x * t_0 + curve_0->b_0.x) * t_0 + _S12);
            (*winding_0).x = (*winding_0).x + curve_0->sign_0 * saturate(distance_0 + 0.5f);
            (*weight_0).x = max((*weight_0).x, saturate(1.0f - 2.0f * abs(distance_0)));
        }
    }
    float _S20 = center_0.x;
    if((_S14 <= _S20) & (_S20 < _S15))
    {
        float direction_1;
        if(_S13 > _S12)
        {
            direction_1 = 1.0f;
        }
        else
        {
            direction_1 = -1.0f;
        }
        if(_S18 <= (_S17 - 0.5f))
        {
            (*winding_0).y = (*winding_0).y - curve_0->sign_0 * direction_1;
        }
        else
        {
            if(_S16 < (_S17 + 0.5f))
            {
                float t_1 = monotone_quadratic_root_0(curve_0->a_1.x, curve_0->b_0.x, _S12 - _S20, direction_1);
                float distance_1 = _S17 - ((curve_0->a_1.y * t_1 + curve_0->b_0.y) * t_1 + _S16);
                (*winding_0).y = (*winding_0).y - curve_0->sign_0 * direction_1 * saturate(distance_1 + 0.5f);
                (*weight_0).y = max((*weight_0).y, saturate(1.0f - 2.0f * abs(distance_1)));
            }
        }
    }
    return;
}

void correct_for_endpoint_0(float2 endpoint_0, float step_0, float2 reference_1, float2 center_1, float2 thread* winding_1)
{
    float _S21 = endpoint_0.x;
    if(_S21 <= (reference_1.x))
    {
        float _S22 = endpoint_0.y;
        (*winding_1).x = (*winding_1).x - step_0 * (float(_S22 <= (center_1.y)) - float(_S22 <= (reference_1.y)));
    }
    if(((endpoint_0.y) <= (reference_1.y)) & (_S21 <= (center_1.x)))
    {
        (*winding_1).y = (*winding_1).y + step_0;
    }
    return;
}

float pick_corner_radius_0(float2 center_to_point_0, const Corners_0 thread* corner_radii_1)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1->top_left_1;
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
            return corner_radii_1->bottom_right_1;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, const CornerShapes_0 thread* shapes_0)
{
    uint _S23;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S23 = shapes_0->top_left_2;
        }
        else
        {
            _S23 = shapes_0->bottom_left_1;
        }
        return _S23;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S23 = shapes_0->top_right_1;
    }
    else
    {
        _S23 = shapes_0->bottom_right_2;
    }
    return _S23;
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
    float _S24;
    if(x_2 <= 0.0f)
    {
        _S24 = 0.0f;
    }
    else
    {
        _S24 = exp2(e_0 * log2(x_2));
    }
    return _S24;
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
    float _S25 = inset_0.x;
    float _S26 = inset_0.y;
    float start_0;
    float2 a_4;
    float2 b_4;
    if((_S25 > 0.0f) | (_S26 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S25 - _S26, - r_1, r_1);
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
        float2 b_5 = b_3 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S25) ;
        a_4 = a_3 + normalize(float2(1.0f - start_0, start_0)) * float2(_S26) ;
        b_4 = b_5;
    }
    else
    {
        a_4 = a_3;
        b_4 = b_3;
    }
    float _S27 = a_4.x;
    float _S28 = b_4.x;
    float _S29 = _S27 - _S28;
    float _S30 = b_4.y;
    float _S31 = a_4.y;
    float _S32 = _S30 - _S31;
    float2 axes_0 = float2(_S29, _S32);
    if((_S29 <= 0.0f) | (_S32 <= 0.0f))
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
        a_4 = (float2(_S27, _S30) - q_0) / axes_0;
    }
    else
    {
        a_4 = (q_0 - float2(_S28, _S31)) / axes_0;
    }
    float2 _S33 = max(a_4, float2(0.0f) );
    float _S34 = _S33.x;
    float _S35 = _S33.y;
    float _S36 = max(_S34, _S35);
    if(_S36 <= 0.0f)
    {
        float _S37 = min(_S29, _S32);
        if(convex_0)
        {
            start_0 = - _S37;
        }
        else
        {
            start_0 = _S37;
        }
        return start_0;
    }
    float l_1 = _S36 * shape_pow_0(shape_pow_0(_S34 / _S36, n_0) + shape_pow_0(_S35 / _S36, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S38 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S34 / l_1, _S38), shape_pow_0(_S35 / l_1, _S38));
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_2, const Corners_0 thread* corner_radii_2, const CornerShapes_0 thread* shapes_1)
{
    float2 half_size_0 = bounds_2->size_0 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_2->origin_0 + half_size_0);
    float _S39 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S40 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((_S40 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S39) , _S39);
    }
    float2 inset_1 = corner_shape_insets_0(_S40);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, _S39, _S40, inset_1));
}

float content_mask_coverage_0(float2 position_1, const Bounds_0 thread* mask_0, const Corners_0 thread* radii_0, const CornerShapes_0 thread* shapes_2)
{
    if(((((radii_0->top_left_1) == 0.0f) & ((radii_0->top_right_0) == 0.0f)) & ((radii_0->bottom_right_1) == 0.0f)) & ((radii_0->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S41 = shaped_quad_sdf_0(position_1, mask_0, radii_0, shapes_2);
    return saturate(0.5f - _S41);
}

float content_mask_coverage_1(float2 position_2, const ContentMask_0 thread* mask_1)
{
    float _S42 = content_mask_coverage_0(position_2, &mask_1->bounds_0, &mask_1->corner_radii_0, &mask_1->corner_shapes_0);
    return _S42;
}

float gradient_corner_angle_0(uint corner_0, float2 size_1)
{
    float a_5 = degrees_0(atan2(size_1.x, size_1.y));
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

float2 gradient_center_0(const Background_0 thread* background_0, const Bounds_0 thread* box_0)
{
    float2 c_2 = float2(background_0->params_0[int(0)], background_0->params_0[int(1)]);
    float2 _S43 = box_0->origin_0;
    float2 _S44;
    if(((background_0->flags_0) & 32U) != 0U)
    {
        _S44 = c_2;
    }
    else
    {
        _S44 = c_2 * box_0->size_0;
    }
    return _S43 + _S44;
}

float2 radial_radii_0(const Background_0 thread* background_1, float2 center_2, const Bounds_0 thread* bounds_3)
{
    float _S45 = background_1->params_0[int(2)];
    float2 corner_1;
    if((background_1->params_0[int(2)]) >= 0.0f)
    {
        float2 r_2 = float2(_S45, background_1->params_0[int(3)]);
        if(((background_1->flags_0) & 64U) != 0U)
        {
            corner_1 = r_2;
        }
        else
        {
            corner_1 = r_2 * bounds_3->size_0;
        }
        return corner_1;
    }
    uint keyword_0 = uint(- _S45 + 0.5f);
    bool ellipse_0 = (background_1->params_0[int(3)]) > 0.5f;
    float2 to_start_0 = abs(center_2 - bounds_3->origin_0);
    float2 to_end_0 = abs(bounds_3->origin_0 + bounds_3->size_0 - center_2);
    float2 _S46 = min(to_start_0, to_end_0);
    float2 _S47 = max(to_start_0, to_end_0);
    if(keyword_0 == 1U)
    {
        if(ellipse_0)
        {
            corner_1 = _S46;
        }
        else
        {
            corner_1 = float2(min(_S46.x, _S46.y)) ;
        }
        return corner_1;
    }
    if(keyword_0 == 2U)
    {
        if(ellipse_0)
        {
            corner_1 = _S47;
        }
        else
        {
            corner_1 = float2(max(_S47.x, _S47.y)) ;
        }
        return corner_1;
    }
    bool _S48 = keyword_0 == 3U;
    if(_S48)
    {
        corner_1 = _S46;
    }
    else
    {
        corner_1 = _S47;
    }
    if(!ellipse_0)
    {
        return float2(length(corner_1)) ;
    }
    float2 _S49;
    if(_S48)
    {
        _S49 = _S46;
    }
    else
    {
        _S49 = _S47;
    }
    float2 _S50 = max(_S49, float2(9.99999997475242708e-07f) );
    return _S50 * float2(sqrt(dot(corner_1 / _S50, corner_1 / _S50))) ;
}

LinearColorStop_0 load_gradient_stop_0(uint paint_id_0, const Background_0 thread* background_2, uint index_3, KernelContext_0 thread* kernelContext_4)
{
    return (&(kernelContext_4->path_paints_0+paint_id_0)->color_1)->colors_0[index_3];
}

float gradient_stop_position_0(uint paint_id_1, const Background_0 thread* background_3, uint i_0, float line_length_0, KernelContext_0 thread* kernelContext_5)
{
    LinearColorStop_0 _S51 = load_gradient_stop_0(paint_id_1, background_3, i_0, kernelContext_5);
    uint _S52 = background_3->flags_0;
    float p_0;
    if(((background_3->flags_0) & (1U << (16U + i_0))) != 0U)
    {
        if(line_length_0 > 9.99999997475242708e-07f)
        {
            p_0 = _S51.percentage_0 / line_length_0;
        }
        else
        {
            p_0 = 0.0f;
        }
    }
    else
    {
        if((_S52 & (1U << (24U + i_0))) != 0U)
        {
            uint bits_0 = (as_type<uint>((_S51.percentage_0)));
            float px_0 = (float(as_type<half>((ushort)((bits_0)))));
            float _S53 = (float(as_type<half>((ushort)((bits_0 >> 16U)))));
            if(line_length_0 > 9.99999997475242708e-07f)
            {
                p_0 = px_0 / line_length_0;
            }
            else
            {
                p_0 = 0.0f;
            }
            p_0 = _S53 + p_0;
        }
        else
        {
            p_0 = _S51.percentage_0;
        }
    }
    return p_0;
}

float3 srgb_to_linear_0(float3 color_2)
{
    return mix(color_2 / float3(12.920000076293945f) , pow((color_2 + float3(0.054999999701976776f) ) / float3(1.0549999475479126f) , float3(2.4000000953674316f) ), step(float3(0.040449999272823334f) , color_2));
}

float4 srgb_to_oklab_0(float4 color_3)
{
    float4 _S54 = float4(srgb_to_linear_0(color_3.xyz), color_3.w);
    float _S55 = _S54.x;
    float _S56 = _S54.y;
    float _S57 = _S54.z;
    float l_2 = pow(0.41222146153450012f * _S55 + 0.53633254766464233f * _S56 + 0.051445994526147842f * _S57, 0.3333333432674408f);
    float m_1 = pow(0.21190349757671356f * _S55 + 0.68069952726364136f * _S56 + 0.10739696025848389f * _S57, 0.3333333432674408f);
    float s_2 = pow(0.088302463293075562f * _S55 + 0.28171885013580322f * _S56 + 0.6299787163734436f * _S57, 0.3333333432674408f);
    return float4(0.21045425534248352f * l_2 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_2, 1.9779984951019287f * l_2 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_2, 0.025904037058353424f * l_2 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_2, _S54.w);
}

float4 gradient_stop_color_0(uint paint_id_2, const Background_0 thread* background_4, uint i_1, KernelContext_0 thread* kernelContext_6)
{
    LinearColorStop_0 _S58 = load_gradient_stop_0(paint_id_2, background_4, i_1, kernelContext_6);
    uint _S59 = background_4->color_space_0;
    if((background_4->color_space_0) >= 2U)
    {
        return float4(_S58.color_0.h_0, _S58.color_0.s_0, _S58.color_0.l_0, _S58.color_0.a_0);
    }
    thread Hsla_0 _S60 = _S58.color_0;
    float4 _S61 = hsla_to_rgba_0(&_S60);
    float4 c_3;
    if(_S59 == 1U)
    {
        c_3 = srgb_to_oklab_0(_S61);
    }
    else
    {
        c_3 = _S61;
    }
    return c_3;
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
    float _S62 = lab_1.x;
    if(_S62 >= 1.0f)
    {
        return float3(1.0f) ;
    }
    if(_S62 <= 0.0f)
    {
        return float3(0.0f) ;
    }
    if((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f)
    {
        return clipped_0;
    }
    float2 _S63 = lab_1.yz;
    float hi_0 = length(_S63);
    float2 _S64 = _S63 / float2(max(hi_0, 9.99999993922529029e-09f)) ;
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
        float3 candidate_0 = float3(_S62, _S64 * float2(mid_0) );
        float3 test_rgb_0 = css_from_ok_0(candidate_0);
        float3 _S65 = saturate(test_rgb_0);
        if(inside_0 & (all(test_rgb_0 == _S65)))
        {
            lo_0 = mid_0;
            j_0 = j_0 + 1U;
            continue;
        }
        float delta_0 = distance(css_to_ok_0(_S65), candidate_0);
        float hi_2;
        float lo_1;
        bool inside_1;
        if(delta_0 < 0.019999999552965164f)
        {
            if((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f)
            {
                clipped_1 = _S65;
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
        clipped_1 = _S65;
        j_0 = j_0 + 1U;
    }
    return clipped_1;
}

float3 linear_to_srgb_0(float3 color_4)
{
    return mix(color_4 * float3(12.920000076293945f) , float3(1.0549999475479126f)  * pow(abs(color_4), float3(0.4166666567325592f) ) - float3(0.054999999701976776f) , step(float3(0.0031308000907301903f) , color_4));
}

float3 css_rgb_0(float3 value_0, uint space_0)
{
    if(space_0 >= 8U)
    {
        float3 _S66 = float3(1.0f) ;
        float3 hue_0 = saturate(abs(fract(float3((value_0.z / 360.0f))  + float3(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * float3(6.0f)  - float3(3.0f) ) - _S66);
        float x_3 = 0.0099999997764825821f * value_0.x;
        float y_0 = 0.0099999997764825821f * value_0.y;
        if(space_0 == 8U)
        {
            return float3(y_0)  + (hue_0 * float3(2.0f)  - _S66) * float3((x_3 * min(y_0, 1.0f - y_0))) ;
        }
        float _S67 = x_3 + y_0;
        if(_S67 >= 1.0f)
        {
            return float3((x_3 / _S67)) ;
        }
        return hue_0 * float3((1.0f - x_3 - y_0))  + float3(x_3) ;
    }
    float3 v_3;
    if(space_0 >= 6U)
    {
        float h_3 = value_0.z * 0.01745329238474369f;
        float _S68 = value_0.y;
        v_3 = float3(value_0.x, _S68 * cos(h_3), _S68 * sin(h_3));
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

float4 css_pair_0(float4 left_0, float4 right_0, float t_2, uint space_1, uint method_0)
{
    float _S69 = left_0.x;
    float _S70 = right_0.x;
    float _S71 = css_borrow_0(_S69, _S70);
    float _S72 = left_0.y;
    float _S73 = right_0.y;
    float _S74 = css_borrow_0(_S72, _S73);
    float _S75 = left_0.z;
    float _S76 = right_0.z;
    float _S77 = css_borrow_0(_S75, _S76);
    float _S78 = left_0.w;
    float _S79 = right_0.w;
    float _S80 = css_borrow_0(_S78, _S79);
    float _S81 = css_borrow_0(_S70, _S69);
    float _S82 = css_borrow_0(_S73, _S72);
    float _S83 = css_borrow_0(_S76, _S75);
    float _S84 = css_borrow_0(_S79, _S78);
    float alpha_0 = mix(_S80, _S84, t_2);
    if(alpha_0 <= 0.0f)
    {
        return float4(0.0f) ;
    }
    thread float3 v_4 = mix(float3(_S71, _S74, _S77) * float3(_S80) , float3(_S81, _S82, _S83) * float3(_S84) , float3(t_2) ) / float3(alpha_0) ;
    if((space_1 >= 6U) & ((_S75 > -9.99999998050644787e+18f) | (_S76 > -9.99999998050644787e+18f)))
    {
        float d_1 = _S83 - _S77;
        bool _S85 = method_0 == 0U;
        bool _S86 = method_0 == 1U;
        bool _S87 = d_1 > 0.0f;
        float d_2;
        if(((_S85 & (d_1 > 180.0f)) | ((_S86 & _S87) & (d_1 < 180.0f))) | ((method_0 == 3U) & _S87))
        {
            d_2 = d_1 - 360.0f;
        }
        else
        {
            if(((_S85 & (d_1 < -180.0f)) | ((_S86 & (d_1 > -180.0f)) & (d_1 <= 0.0f))) | ((method_0 == 2U) & (d_1 < 0.0f)))
            {
                d_2 = d_1 + 360.0f;
            }
            else
            {
                d_2 = d_1;
            }
        }
        v_4.z = _S77 + t_2 * d_2;
    }
    if(space_1 >= 2U)
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return float4(v_4, alpha_0);
}

float4 oklab_to_srgb_0(float4 color_5)
{
    float _S88 = color_5.x;
    float _S89 = color_5.y;
    float _S90 = color_5.z;
    float l_3 = _S88 + 0.39633777737617493f * _S89 + 0.21580375730991364f * _S90;
    float m_2 = _S88 - 0.10556134581565857f * _S89 - 0.063854172825813293f * _S90;
    float s_3 = _S88 - 0.089484177529811859f * _S89 - 1.2914855480194092f * _S90;
    float l_4 = l_3 * l_3 * l_3;
    float m_3 = m_2 * m_2 * m_2;
    float s_4 = s_3 * s_3 * s_3;
    return float4(linear_to_srgb_0(float3(4.0767416954040527f * l_4 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_4, -1.2684379816055298f * l_4 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_4, -0.0041960864327847958f * l_4 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_4)), color_5.w);
}

float4 gradient_ramp_0(uint paint_id_3, const Background_0 thread* background_5, float t_3, float line_length_1, KernelContext_0 thread* kernelContext_7)
{
    uint _S91 = min(background_5->stop_count_0, 8U);
    if(_S91 == 0U)
    {
        return float4(0.0f, 0.0f, 0.0f, 0.0f);
    }
    float _S92 = gradient_stop_position_0(paint_id_3, background_5, 0U, line_length_1, kernelContext_7);
    uint _S93 = background_5->flags_0;
    float _S94;
    if(((background_5->flags_0) & 1U) != 0U)
    {
        float _S95 = gradient_stop_position_0(paint_id_3, background_5, _S91 - 1U, line_length_1, kernelContext_7);
        float span_0 = _S95 - _S92;
        if(span_0 > 9.99999997475242708e-07f)
        {
            _S94 = _S92 + fract((t_3 - _S92) / span_0) * span_0;
        }
        else
        {
            _S94 = t_3;
        }
    }
    else
    {
        _S94 = t_3;
    }
    uint _S96 = min(1U, _S91 - 1U);
    float prev_0;
    float local_0;
    float local_1;
    uint start_1;
    uint low_0;
    uint high_0;
    if((_S93 & 16384U) != 0U)
    {
        start_1 = 0U;
        prev_0 = _S92;
        low_0 = 0U;
        high_0 = _S96;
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
            if(j_1 >= _S91)
            {
                local_1 = local_0;
                break;
            }
            LinearColorStop_0 _S97 = load_gradient_stop_0(paint_id_3, background_5, j_1, kernelContext_7);
            if((_S97.color_0.h_0) < -1.50000003006131601e+20f)
            {
                local_1 = local_0;
                uint _S98 = j_1 + 1U;
                local_0 = local_1;
                j_1 = _S98;
                continue;
            }
            float _S99 = gradient_stop_position_0(paint_id_3, background_5, j_1, line_length_1, kernelContext_7);
            float _S100 = _S94 + 9.99999997475242708e-07f;
            if(_S100 >= _S99)
            {
                local_1 = 1.0f;
            }
            else
            {
                if(_S94 > prev_0)
                {
                    float _S101 = _S99 - prev_0;
                    float local_2 = (_S94 - prev_0) / _S101;
                    if(j_1 > (start_1 + 1U))
                    {
                        float _S102 = gradient_stop_position_0(paint_id_3, background_5, j_1 - 1U, line_length_1, kernelContext_7);
                        float hint_0 = (_S102 - prev_0) / _S101;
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
            if(_S100 < _S99)
            {
                low_0 = start_1;
                high_0 = j_1;
                break;
            }
            uint _S103 = start_1;
            start_1 = j_1;
            prev_0 = _S99;
            low_0 = _S103;
            high_0 = j_1;
            uint _S98 = j_1 + 1U;
            local_0 = local_1;
            j_1 = _S98;
        }
    }
    else
    {
        prev_0 = _S92;
        start_1 = 0U;
        low_0 = _S96;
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
            if((high_0 >= _S91) | ((_S94 + 9.99999997475242708e-07f) < prev_0))
            {
                break;
            }
            float _S104 = gradient_stop_position_0(paint_id_3, background_5, high_0, line_length_1, kernelContext_7);
            uint _S105 = high_0 - 1U;
            if(_S104 > (prev_0 + 9.99999997475242708e-07f))
            {
                local_0 = saturate((_S94 - prev_0) / (_S104 - prev_0));
            }
            else
            {
                local_0 = 1.0f;
            }
            uint _S106 = high_0 + 1U;
            prev_0 = _S104;
            start_1 = _S105;
            low_0 = high_0;
            high_0 = _S106;
        }
        uint _S107 = low_0;
        low_0 = start_1;
        high_0 = _S107;
        local_1 = local_0;
    }
    float4 _S108 = gradient_stop_color_0(paint_id_3, background_5, low_0, kernelContext_7);
    float4 _S109 = gradient_stop_color_0(paint_id_3, background_5, high_0, kernelContext_7);
    float4 color_6 = css_pair_0(_S108, _S109, local_1, background_5->color_space_0, (_S93 >> 12U) & 3U);
    if((background_5->color_space_0) == 1U)
    {
        return oklab_to_srgb_0(color_6);
    }
    return color_6;
}

float4 gradient_dither_0(float4 color_7, float2 position_3)
{
    thread float4 _S110 = color_7;
    if((color_7.w) <= 0.0f)
    {
        return _S110;
    }
    float2 seed_0 = position_3 * float2(0.6180340051651001f) ;
    float tri_0 = fract(sin(dot(seed_0, float2(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + fract(sin(dot(seed_0, float2(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    _S110.xyz = _S110.xyz + float3((tri_0 * 2.0f / 255.0f)) ;
    _S110.w = _S110.w + tri_0 * 3.0f / 255.0f;
    return _S110;
}

float4 gradient_color_0(uint paint_id_4, const Background_0 thread* background_6, float2 position_4, const Bounds_0 thread* bounds_4, float4 solid_color_0, KernelContext_0 thread* kernelContext_8)
{
    thread float4 _S111 = solid_color_0;
    thread Bounds_0 box_1 = *bounds_4;
    uint _S112 = background_6->flags_0;
    float2 _S113;
    if(((background_6->flags_0) & 2U) != 0U)
    {
        thread float2 tile_size_0 = float2(background_6->tile_0[int(0)], background_6->tile_0[int(1)]);
        if((_S112 & 128U) != 0U)
        {
            tile_size_0.x = tile_size_0.x * bounds_4->size_0.x;
        }
        if((_S112 & 256U) != 0U)
        {
            tile_size_0.y = tile_size_0.y * bounds_4->size_0.y;
        }
        tile_size_0 = max(tile_size_0, float2(0.0010000000474974513f) );
        thread float2 tile_offset_0 = float2(background_6->tile_0[int(2)], background_6->tile_0[int(3)]);
        if((_S112 & 512U) != 0U)
        {
            tile_offset_0.x = tile_offset_0.x * (bounds_4->size_0.x - tile_size_0.x);
        }
        if((_S112 & 1024U) != 0U)
        {
            tile_offset_0.y = tile_offset_0.y * (bounds_4->size_0.y - tile_size_0.y);
        }
        float2 _S114 = bounds_4->origin_0;
        float2 relative_0 = position_4 - bounds_4->origin_0 - tile_offset_0;
        float _S115 = relative_0.x;
        float _S116 = relative_0.y;
        if((((_S112 & 8U) != 0U) & ((_S115 < 0.0f) | (_S115 >= (tile_size_0.x)))) | (((_S112 & 16U) != 0U) & ((_S116 < 0.0f) | (_S116 >= (tile_size_0.y)))))
        {
            return float4(0.0f, 0.0f, 0.0f, 0.0f);
        }
        float2 _S117 = _S114 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        (&box_1)->size_0 = tile_size_0;
        _S113 = _S117;
    }
    else
    {
        _S113 = position_4;
    }
    float t_4;
    float line_length_2;
    switch(background_6->tag_0)
    {
    default:
        {
            return _S111;
        }
    case 1U:
        {
            float _S118 = background_6->gradient_angle_or_pattern_height_0;
            if((_S112 & 4U) != 0U)
            {
                t_4 = gradient_corner_angle_0(uint(_S118), (&box_1)->size_0);
            }
            else
            {
                t_4 = _S118;
            }
            float radians_0 = fmod(t_4, 360.0f) * 0.01745329238474369f;
            float _S119 = sin(radians_0);
            float _S120 = cos(radians_0);
            float line_length_3 = abs((&box_1)->size_0.x * _S119) + abs((&box_1)->size_0.y * _S120);
            t_4 = dot(_S113 - ((&box_1)->origin_0 + (&box_1)->size_0 * float2(0.5f) ), float2(_S119, - _S120)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
            break;
        }
    case 4U:
        {
            thread Bounds_0 _S121 = box_1;
            float2 _S122 = gradient_center_0(background_6, &_S121);
            thread Bounds_0 _S123 = box_1;
            float2 _S124 = radial_radii_0(background_6, _S122, &_S123);
            float2 _S125 = max(_S124, float2(9.99999997475242708e-07f) );
            float _S126 = max(_S125.x, _S125.y);
            t_4 = length((_S113 - _S122) / _S125);
            line_length_2 = _S126;
            break;
        }
    case 5U:
        {
            thread Bounds_0 _S127 = box_1;
            float2 _S128 = gradient_center_0(background_6, &_S127);
            float2 spoke_0 = _S113 - _S128;
            t_4 = fract((atan2(spoke_0.x, - spoke_0.y) - background_6->gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
            break;
        }
    case 2U:
        {
            float pattern_width_0 = background_6->gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            float pattern_height_0 = pattern_width_0 + fmod(background_6->gradient_angle_or_pattern_height_0, 65535.0f) / 255.0f;
            float _S129 = sin(0.78539818525314331f);
            float pattern_period_0 = pattern_height_0 * _S129;
            float pattern_0 = fmod(dot(_S113 - bounds_4->origin_0, float2(cos(0.78539818525314331f), _S129)), pattern_period_0);
            _S111.w = _S111.w * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S111;
        }
    case 3U:
        {
            float2 relative_position_0 = _S113 - bounds_4->origin_0;
            _S111.w = _S111.w * saturate(fmod(floor(relative_position_0.x / background_6->gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_6->gradient_angle_or_pattern_height_0), 2.0f));
            return _S111;
        }
    }
    float4 _S130 = gradient_ramp_0(paint_id_4, background_6, t_4, line_length_2, kernelContext_8);
    return gradient_dither_0(_S130, _S113);
}

float4 blend_color_0(float4 color_8, float coverage_0)
{
    thread float4 _S131 = color_8;
    _S131.w = _S131.w * coverage_0;
    return _S131;
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint tile_id_0 [[user(TEXCOORD)]];
    [[flat]] float4 curve_box_0 [[user(TEXCOORD_1)]];
    [[flat]] float4 background_solid_0 [[user(TEXCOORD_2)]];
};

[[fragment]] pixelOutput_0 path_tile_fragment(pixelInput_0 _S132 [[stage_in]], float4 position_5 [[position]], const PathTile_natural_0 device* path_tiles_1 [[buffer(0)]], const PathPaint_natural_0 device* path_paints_1 [[buffer(2)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(3)]], const PathCurve_natural_0 device* path_curves_1 [[buffer(1)]])
{
    thread KernelContext_0 kernelContext_9;
    (&kernelContext_9)->path_tiles_0 = path_tiles_1;
    (&kernelContext_9)->path_paints_0 = path_paints_1;
    (&kernelContext_9)->Viewport_0 = Viewport_1;
    (&kernelContext_9)->path_curves_0 = path_curves_1;
    PathTile_0 _S133 = load_path_tile_0(_S132.tile_id_0, &kernelContext_9);
    PathPaint_0 _S134 = load_path_paint_0(_S133.paint_0, &kernelContext_9);
    float2 _S135 = position_5.xy;
    float2 center_3 = floor(_S135) + float2(0.5f) ;
    float coverage_1;
    if((all(center_3 >= (_S132.curve_box_0.xy))) & (all(center_3 <= (_S132.curve_box_0.zw))))
    {
        thread float2 winding_2 = float2(float(_S133.backdrop_0)) ;
        thread float2 weight_1 = float2(0.0f, 0.0f);
        uint i_2 = 0U;
        for(;;)
        {
            if(i_2 < (_S133.curve_count_0))
            {
            }
            else
            {
                break;
            }
            PathCurve_0 _S136 = load_path_curve_0(_S133.curve_start_0 + i_2, &kernelContext_9);
            if((min(_S136.p0_0.x, _S136.p1_0.x)) >= (center_3.x + 0.5f))
            {
                break;
            }
            if((_S136.p0_0.y) < (center_3.y + 0.5f))
            {
                thread PathCurve_0 _S137 = _S136;
                add_curve_winding_0(&_S137, center_3, &winding_2, &weight_1);
                correct_for_endpoint_0(_S136.p0_0, _S136.sign_0, _S133.reference_0, center_3, &winding_2);
                correct_for_endpoint_0(_S136.p1_0, - _S136.sign_0, _S133.reference_0, center_3, &winding_2);
            }
            i_2 = i_2 + 1U;
        }
        float _S138 = max(abs(dot(winding_2, weight_1)) / max(weight_1.x + weight_1.y, 1.52587890625e-05f), min(abs(winding_2.x), abs(winding_2.y)));
        if((_S134.even_odd_0) != 0U)
        {
            coverage_1 = 1.0f - abs(1.0f - fract(_S138 * 0.5f) * 2.0f);
        }
        else
        {
            coverage_1 = saturate(_S138);
        }
    }
    else
    {
        coverage_1 = 1.0f;
    }
    thread ContentMask_0 _S139 = _S134.content_mask_0;
    float _S140 = content_mask_coverage_1(_S135, &_S139);
    float coverage_2 = coverage_1 * _S140;
    if(coverage_2 == 0.0f)
    {
        pixelOutput_0 _S141 = { float4(0.0f, 0.0f, 0.0f, 0.0f) };
        return _S141;
    }
    thread Background_0 _S142 = _S134.color_1;
    thread Bounds_0 _S143 = _S134.bounds_1;
    float4 _S144 = gradient_color_0(_S133.paint_0, &_S142, _S135, &_S143, _S132.background_solid_0, &kernelContext_9);
    pixelOutput_0 _S145 = { blend_color_0(_S144, coverage_2) };
    return _S145;
}

struct path_tile_vertex_Result_0
{
    float4 position_6 [[position]];
    uint tile_id_1 [[user(TEXCOORD)]];
    float4 curve_box_1 [[user(TEXCOORD_1)]];
    float4 background_solid_1 [[user(TEXCOORD_2)]];
};

struct PathTileVarying_0
{
    float4 position_7;
    uint tile_id_2;
    float4 curve_box_2;
    float4 background_solid_2;
};

[[vertex]] path_tile_vertex_Result_0 path_tile_vertex(uint vertex_id_1 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const PathTile_natural_0 device* path_tiles_2 [[buffer(0)]], const PathPaint_natural_0 device* path_paints_2 [[buffer(2)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(3)]], const PathCurve_natural_0 device* path_curves_2 [[buffer(1)]])
{
    thread KernelContext_0 kernelContext_10;
    (&kernelContext_10)->path_tiles_0 = path_tiles_2;
    (&kernelContext_10)->path_paints_0 = path_paints_2;
    (&kernelContext_10)->Viewport_0 = Viewport_2;
    (&kernelContext_10)->path_curves_0 = path_curves_2;
    uint _S146 = instance_id_2 - first_instance_2;
    thread VertexIndices_0 _S147;
    (&_S147)->vertex_id_0 = vertex_id_1;
    (&_S147)->instance_id_1 = _S146;
    (&_S147)->first_instance_1 = first_instance_2;
    uint _S148 = instance_index_1(&_S147);
    PathTile_0 _S149 = load_path_tile_0(_S148, &kernelContext_10);
    PathPaint_0 _S150 = load_path_paint_0(_S149.paint_0, &kernelContext_10);
    float2 mask_bottom_right_0 = _S150.content_mask_0.bounds_0.origin_0 + _S150.content_mask_0.bounds_0.size_0;
    float2 top_left_3 = clamp(_S149.top_left_0, _S150.content_mask_0.bounds_0.origin_0, mask_bottom_right_0);
    float2 bottom_right_3 = clamp(_S149.bottom_right_0, top_left_3, mask_bottom_right_0);
    float _S151;
    if((vertex_id_1 & 1U) != 0U)
    {
        _S151 = bottom_right_3.x;
    }
    else
    {
        _S151 = top_left_3.x;
    }
    float _S152;
    if((vertex_id_1 & 2U) != 0U)
    {
        _S152 = bottom_right_3.y;
    }
    else
    {
        _S152 = top_left_3.y;
    }
    thread PathTileVarying_0 output_1;
    float4 _S153 = device_position_0(float2(_S151, _S152), &kernelContext_10);
    (&output_1)->position_7 = _S153;
    (&output_1)->tile_id_2 = _S148;
    (&output_1)->curve_box_2 = float4(_S149.curves_top_left_0, _S149.curves_bottom_right_0);
    thread Hsla_0 _S154 = _S150.color_1.solid_0;
    float4 _S155 = hsla_to_rgba_0(&_S154);
    (&output_1)->background_solid_2 = _S155;
    PathTileVarying_0 _S156 = output_1;
    thread path_tile_vertex_Result_0 _S157;
    (&_S157)->position_6 = _S156.position_7;
    (&_S157)->tile_id_1 = _S156.tile_id_2;
    (&_S157)->curve_box_1 = _S156.curve_box_2;
    (&_S157)->background_solid_1 = _S156.background_solid_2;
    return _S157;
}
