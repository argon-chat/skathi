#include <metal_stdlib>
#include <metal_math>
#include <metal_texture>
using namespace metal;
constexpr sampler sk_backdrop_sampler(address::clamp_to_edge, mag_filter::linear, min_filter::linear);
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

struct BackdropBlurRect_0
{
    uint order_0;
    float saturation_0;
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Corners_0 corner_radii_1;
    float blur_radius_0;
    float opacity_0;
    Hsla_0 tint_0;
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

struct BackdropBlurRect_natural_0
{
    uint order_0;
    float saturation_0;
    Bounds_natural_0 bounds_1;
    ContentMask_natural_0 content_mask_0;
    Corners_0 corner_radii_1;
    float blur_radius_0;
    float opacity_0;
    Hsla_0 tint_0;
    CornerShapes_0 corner_shapes_1;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const BackdropBlurRect_natural_0 device* blur_rects_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    texture2d<float, access::sample> backdrop_page_0;
    texture2d<float, access::sample> processed_0;
};

BackdropBlurRect_0 load_backdrop_blur_rect_0(uint index_0, KernelContext_0 thread* kernelContext_0)
{
    BackdropBlurRect_natural_0 _S1 = kernelContext_0->blur_rects_0[index_0];
    Bounds_0 _S2 = { float2(_S1.bounds_1.origin_0) , float2(_S1.bounds_1.size_0)  };
    Bounds_0 _S3 = { float2(_S1.content_mask_0.bounds_0.origin_0) , float2(_S1.content_mask_0.bounds_0.size_0)  };
    ContentMask_0 _S4 = { _S3, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    BackdropBlurRect_0 _S5 = { _S1.order_0, _S1.saturation_0, _S2, _S4, _S1.corner_radii_1, _S1.blur_radius_0, _S1.opacity_0, _S1.tint_0, _S1.corner_shapes_1 };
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

bool extended_backdrop_0()
{
    return false;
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

float shape_pow_0(float x_0, float e_0)
{
    float _S7;
    if(x_0 <= 0.0f)
    {
        _S7 = 0.0f;
    }
    else
    {
        _S7 = exp2(e_0 * log2(x_0));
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_2, const Corners_0 thread* corner_radii_3, const CornerShapes_0 thread* shapes_1)
{
    float2 half_size_0 = bounds_2->size_0 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_2->origin_0 + half_size_0);
    float _S22 = pick_corner_radius_0(center_to_point_2, corner_radii_3);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S23 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((_S23 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S22) , _S22);
    }
    float2 inset_1 = corner_shape_insets_0(_S23);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, _S22, _S23, inset_1));
}

float4 clamp_premultiplied_0(float4 color_0, bool extended_0)
{
    float alpha_0 = saturate(color_0.w);
    float bound_0;
    if(extended_0)
    {
        bound_0 = 65504.0f;
    }
    else
    {
        bound_0 = alpha_0;
    }
    return float4(clamp(color_0.xyz, float3(0.0f) , float3(bound_0) ), alpha_0);
}

float4 hsla_to_rgba_0(const Hsla_0 thread* hsla_0)
{
    float h_2 = hsla_0->h_0 * 6.0f;
    float _S24 = hsla_0->a_0;
    float c_0 = (1.0f - abs(2.0f * hsla_0->l_0 - 1.0f)) * hsla_0->s_0;
    float x_1 = c_0 * (1.0f - abs(fmod(h_2, 2.0f) - 1.0f));
    float m_0 = hsla_0->l_0 - c_0 / 2.0f;
    float r_1;
    float g_0;
    float b_3;
    if((h_2 >= 0.0f) & (h_2 < 1.0f))
    {
        r_1 = c_0;
        g_0 = x_1;
        b_3 = 0.0f;
    }
    else
    {
        if((h_2 >= 1.0f) & (h_2 < 2.0f))
        {
            r_1 = x_1;
            g_0 = c_0;
            b_3 = 0.0f;
        }
        else
        {
            if((h_2 >= 2.0f) & (h_2 < 3.0f))
            {
                r_1 = 0.0f;
                g_0 = c_0;
                b_3 = x_1;
            }
            else
            {
                if((h_2 >= 3.0f) & (h_2 < 4.0f))
                {
                    r_1 = 0.0f;
                    g_0 = x_1;
                    b_3 = c_0;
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
                    float _S25 = g_0;
                    g_0 = 0.0f;
                    b_3 = _S25;
                }
            }
        }
    }
    thread float4 rgba_0;
    rgba_0.x = r_1 + m_0;
    rgba_0.y = g_0 + m_0;
    rgba_0.z = b_3 + m_0;
    rgba_0.w = _S24;
    return rgba_0;
}

float content_mask_coverage_0(float2 position_1, const Bounds_0 thread* mask_0, const Corners_0 thread* radii_0, const CornerShapes_0 thread* shapes_2)
{
    if(((((radii_0->top_left_0) == 0.0f) & ((radii_0->top_right_0) == 0.0f)) & ((radii_0->bottom_right_0) == 0.0f)) & ((radii_0->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S26 = shaped_quad_sdf_0(position_1, mask_0, radii_0, shapes_2);
    return saturate(0.5f - _S26);
}

float content_mask_coverage_1(float2 position_2, const ContentMask_0 thread* mask_1)
{
    float _S27 = content_mask_coverage_0(position_2, &mask_1->bounds_0, &mask_1->corner_radii_0, &mask_1->corner_shapes_0);
    return _S27;
}

struct BlurRectVarying_0
{
    float4 position_3;
    uint blur_rect_id_0;
};

float4 composite_blur_rect_0(const BlurRectVarying_0 thread* input_1, bool extended_1, KernelContext_0 thread* kernelContext_2)
{
    BackdropBlurRect_0 _S28 = load_backdrop_blur_rect_0(input_1->blur_rect_id_0, kernelContext_2);
    float2 position_4 = input_1->position_3.xy;
    float2 uv_0 = position_4 / float2(kernelContext_2->Viewport_0->viewport_size_0);
    thread Bounds_0 _S29 = _S28.bounds_1;
    thread Corners_0 _S30 = _S28.corner_radii_1;
    thread CornerShapes_0 _S31 = _S28.corner_shapes_1;
    float _S32 = shaped_quad_sdf_0(position_4, &_S29, &_S30, &_S31);
    float shape_alpha_0 = saturate(0.5f - _S32);
    float4 original_0 = ((kernelContext_2->backdrop_page_0).sample(sk_backdrop_sampler, (uv_0), level(0.0f)));
    float4 _S33 = ((kernelContext_2->processed_0).sample(sk_backdrop_sampler, (uv_0), level(0.0f)));
    thread float4 blurred_0 = _S33;
    if((_S28.saturation_0) != 1.0f)
    {
        float3 _S34 = float3((blurred_0.y + 0.21299999952316284f * (blurred_0.x - blurred_0.y) + 0.071999996900558472f * (blurred_0.z - blurred_0.y))) ;
        blurred_0.xyz = _S34 + float3(_S28.saturation_0)  * (blurred_0.xyz - _S34);
        blurred_0 = clamp_premultiplied_0(blurred_0, extended_1);
    }
    thread Hsla_0 _S35 = _S28.tint_0;
    float4 _S36 = hsla_to_rgba_0(&_S35);
    float _S37 = _S36.w;
    if(_S37 > 0.0f)
    {
        blurred_0 = clamp_premultiplied_0(float4(_S36.xyz * float3(_S37) , _S37) + blurred_0 * float4((1.0f - _S37)) , extended_1);
    }
    float _S38 = shape_alpha_0 * saturate(_S28.opacity_0);
    thread ContentMask_0 _S39 = _S28.content_mask_0;
    float _S40 = content_mask_coverage_1(position_4, &_S39);
    return clamp_premultiplied_0(mix(original_0, blurred_0, float4((_S38 * _S40)) ), extended_1);
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint blur_rect_id_1 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_0 blur_rect_fragment(pixelInput_0 _S41 [[stage_in]], float4 position_5 [[position]], const BackdropBlurRect_natural_0 device* blur_rects_1 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]], texture2d<float, access::sample> backdrop_page_1 [[texture(13)]], texture2d<float, access::sample> processed_1 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_3;
    (&kernelContext_3)->blur_rects_0 = blur_rects_1;
    (&kernelContext_3)->Viewport_0 = Viewport_1;
    (&kernelContext_3)->backdrop_page_0 = backdrop_page_1;
    (&kernelContext_3)->processed_0 = processed_1;
    bool _S42 = extended_backdrop_0();
    thread BlurRectVarying_0 _S43;
    (&_S43)->position_3 = position_5;
    (&_S43)->blur_rect_id_0 = _S41.blur_rect_id_1;
    float4 _S44 = composite_blur_rect_0(&_S43, _S42, &kernelContext_3);
    pixelOutput_0 _S45 = { _S44 };
    return _S45;
}

struct pixelOutput_1
{
    float4 output_1 [[color(0)]];
};

struct pixelInput_1
{
    [[flat]] uint blur_rect_id_2 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_1 blur_rect_extended_fragment(pixelInput_1 _S46 [[stage_in]], float4 position_6 [[position]], const BackdropBlurRect_natural_0 device* blur_rects_2 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]], texture2d<float, access::sample> backdrop_page_2 [[texture(13)]], texture2d<float, access::sample> processed_2 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_4;
    (&kernelContext_4)->blur_rects_0 = blur_rects_2;
    (&kernelContext_4)->Viewport_0 = Viewport_2;
    (&kernelContext_4)->backdrop_page_0 = backdrop_page_2;
    (&kernelContext_4)->processed_0 = processed_2;
    thread BlurRectVarying_0 _S47;
    (&_S47)->position_3 = position_6;
    (&_S47)->blur_rect_id_0 = _S46.blur_rect_id_2;
    float4 _S48 = composite_blur_rect_0(&_S47, true, &kernelContext_4);
    pixelOutput_1 _S49 = { _S48 };
    return _S49;
}

struct blur_rect_vertex_Result_0
{
    float4 position_7 [[position]];
    uint blur_rect_id_3 [[user(TEXCOORD)]];
};

[[vertex]] blur_rect_vertex_Result_0 blur_rect_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const BackdropBlurRect_natural_0 device* blur_rects_3 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_3 [[buffer(2)]], texture2d<float, access::sample> backdrop_page_3 [[texture(13)]], texture2d<float, access::sample> processed_3 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_5;
    (&kernelContext_5)->blur_rects_0 = blur_rects_3;
    (&kernelContext_5)->Viewport_0 = Viewport_3;
    (&kernelContext_5)->backdrop_page_0 = backdrop_page_3;
    (&kernelContext_5)->processed_0 = processed_3;
    uint _S50 = instance_id_2 - first_instance_2;
    thread BlurRectVarying_0 output_2;
    thread VertexIndices_0 _S51;
    (&_S51)->vertex_id_0 = vertex_id_2;
    (&_S51)->instance_id_1 = _S50;
    (&_S51)->first_instance_1 = first_instance_2;
    uint _S52 = instance_index_1(&_S51);
    (&output_2)->blur_rect_id_0 = _S52;
    BackdropBlurRect_0 _S53 = load_backdrop_blur_rect_0(_S52, &kernelContext_5);
    float2 _S54 = max(_S53.bounds_1.origin_0, _S53.content_mask_0.bounds_0.origin_0);
    float4 _S55 = device_position_0(_S54 + unit_vertex_0(vertex_id_2) * max(min(_S53.bounds_1.origin_0 + _S53.bounds_1.size_0, _S53.content_mask_0.bounds_0.origin_0 + _S53.content_mask_0.bounds_0.size_0) - _S54, float2(0.0f) ), &kernelContext_5);
    (&output_2)->position_3 = _S55;
    thread blur_rect_vertex_Result_0 _S56;
    (&_S56)->position_7 = output_2.position_3;
    (&_S56)->blur_rect_id_3 = output_2.blur_rect_id_0;
    return _S56;
}
