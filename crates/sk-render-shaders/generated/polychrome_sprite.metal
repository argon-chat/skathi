#include <metal_stdlib>
#include <metal_math>
#include <metal_texture>
using namespace metal;
constexpr sampler sk_atlas_sampler(mag_filter::linear, min_filter::linear);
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

struct AtlasTextureId_0
{
    uint index_0;
    uint kind_0;
};

struct AtlasBounds_0
{
    int2 origin_0;
    int2 size_0;
};

struct AtlasTile_0
{
    AtlasTextureId_0 texture_id_0;
    uint tile_id_0;
    uint padding_0;
    AtlasBounds_0 bounds_0;
};

struct Bounds_0
{
    float2 origin_1;
    float2 size_1;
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
    Bounds_0 bounds_1;
    Corners_0 corner_radii_0;
    CornerShapes_0 corner_shapes_0;
};

struct TransformationMatrix_0
{
    array<float2, int(2)> rotation_scale_0;
    float2 translation_0;
};

struct Hsla_0
{
    float h_0;
    float s_0;
    float l_0;
    float a_0;
};

struct PolychromeSprite_0
{
    uint order_0;
    uint pad_0;
    AtlasTile_0 tile_0;
    uint grayscale_0;
    float opacity_0;
    Bounds_0 bounds_2;
    ContentMask_0 content_mask_0;
    Corners_0 corner_radii_1;
    TransformationMatrix_0 transformation_0;
    Hsla_0 tint_0;
    CornerShapes_0 corner_shapes_1;
};

struct AtlasBounds_natural_0
{
    packed_int2 origin_0;
    packed_int2 size_0;
};

struct AtlasTile_natural_0
{
    AtlasTextureId_0 texture_id_0;
    uint tile_id_0;
    uint padding_0;
    AtlasBounds_natural_0 bounds_0;
};

struct Bounds_natural_0
{
    packed_float2 origin_1;
    packed_float2 size_1;
};

struct ContentMask_natural_0
{
    Bounds_natural_0 bounds_1;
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

struct PolychromeSprite_natural_0
{
    uint order_0;
    uint pad_0;
    AtlasTile_natural_0 tile_0;
    uint grayscale_0;
    float opacity_0;
    Bounds_natural_0 bounds_2;
    ContentMask_natural_0 content_mask_0;
    Corners_0 corner_radii_1;
    TransformationMatrix_natural_0 transformation_0;
    Hsla_0 tint_0;
    CornerShapes_0 corner_shapes_1;
};

struct SLANG_ParameterGroup_AtlasSize_0
{
    int2 atlas_size_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const PolychromeSprite_natural_0 device* sprites_0;
    const packed_float2 device* unit_vertices_0;
    SLANG_ParameterGroup_AtlasSize_0 constant* AtlasSize_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    texture2d<float, access::sample> atlas_texture_0;
};

PolychromeSprite_0 load_polychrome_sprite_0(uint index_1, KernelContext_0 thread* kernelContext_0)
{
    PolychromeSprite_natural_0 _S1 = kernelContext_0->sprites_0[index_1];
    AtlasBounds_0 _S2 = { int2(_S1.tile_0.bounds_0.origin_0) , int2(_S1.tile_0.bounds_0.size_0)  };
    AtlasTile_0 _S3 = { _S1.tile_0.texture_id_0, _S1.tile_0.tile_id_0, _S1.tile_0.padding_0, _S2 };
    Bounds_0 _S4 = { float2(_S1.bounds_2.origin_1) , float2(_S1.bounds_2.size_1)  };
    Bounds_0 _S5 = { float2(_S1.content_mask_0.bounds_1.origin_1) , float2(_S1.content_mask_0.bounds_1.size_1)  };
    ContentMask_0 _S6 = { _S5, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    array<float2, int(2)> _S7 = { { float2(_S1.transformation_0.rotation_scale_0.data_0[int(0)]) , float2(_S1.transformation_0.rotation_scale_0.data_0[int(1)])  } };
    TransformationMatrix_0 _S8 = { _S7, float2(_S1.transformation_0.translation_0)  };
    PolychromeSprite_0 _S9 = { _S1.order_0, _S1.pad_0, _S3, _S1.grayscale_0, _S1.opacity_0, _S4, _S6, _S1.corner_radii_1, _S8, _S1.tint_0, _S1.corner_shapes_1 };
    return _S9;
}

float2 unit_vertex_0(uint vertex_id_1, KernelContext_0 thread* kernelContext_1)
{
    return float2(*(kernelContext_1->unit_vertices_0+vertex_id_1)) ;
}

float2 vertex_atlas_size_0(KernelContext_0 thread* kernelContext_2)
{
    return float2(kernelContext_2->AtlasSize_0->atlas_size_0);
}

float2 transform_position_0(float2 local_0, const TransformationMatrix_0 thread* transform_0)
{
    return float2(dot(local_0, transform_0->rotation_scale_0[int(0)]), dot(local_0, transform_0->rotation_scale_0[int(1)])) + transform_0->translation_0;
}

float4 device_position_0(float2 position_0, KernelContext_0 thread* kernelContext_3)
{
    return float4(position_0 / float2(kernelContext_3->Viewport_0->viewport_size_0) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float4 tile_clamp_0(const AtlasTile_0 thread* tile_1, float2 size_2)
{
    float2 _S10 = float2((&tile_1->bounds_0)->origin_0);
    float2 _S11 = float2(0.5f) ;
    return float4(_S10 + _S11, _S10 + float2((&tile_1->bounds_0)->size_0) - _S11) / size_2.xyxy;
}

float4 clip_distances_0(float2 position_1, float2 origin_2, float2 size_3)
{
    float2 tl_0 = position_1 - origin_2;
    float2 br_0 = origin_2 + size_3 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, const Bounds_0 thread* mask_0)
{
    return clip_distances_0(position_2, mask_0->origin_1, mask_0->size_1);
}

float2 texture_size_0(KernelContext_0 thread* kernelContext_4)
{
    texture2d<float, access::sample> _S12 = kernelContext_4->atlas_texture_0;
    thread uint width_0;
    thread uint height_0;
    (*((&width_0)) = (_S12).get_width(0)),(*((&height_0)) = (_S12).get_height(0));
    return float2(float(width_0), float(height_0));
}

float4 surface_weights_0(float t_0, bool cubic_0)
{
    if(!cubic_0)
    {
        return float4(0.0f, 1.0f - t_0, t_0, 0.0f);
    }
    float t2_0 = t_0 * t_0;
    float t3_0 = t2_0 * t_0;
    float _S13 = 3.0f * t3_0;
    return float4(0.5f)  * float4(- t_0 + 2.0f * t2_0 - t3_0, 2.0f - 5.0f * t2_0 + _S13, t_0 + 4.0f * t2_0 - _S13, - t2_0 + t3_0);
}

float4 sample_surface_0(float2 uv_0, const AtlasTile_0 thread* tile_2, uint mode_0, KernelContext_0 thread* kernelContext_5)
{
    int2 _S14 = (&tile_2->bounds_0)->origin_0;
    int2 hi_0 = (&tile_2->bounds_0)->origin_0 + (&tile_2->bounds_0)->size_0 - int2(int(1)) ;
    float2 _S15 = texture_size_0(kernelContext_5);
    float2 pos_0 = uv_0 * _S15;
    if(mode_0 == 4U)
    {
        int3 _S16 = int3(clamp(int2(floor(pos_0)), _S14, hi_0), int(0));
        return ((kernelContext_5->atlas_texture_0).read(vec<uint,2>(((_S16)).xy), uint(((_S16)).z)));
    }
    float2 pos_1 = pos_0 - float2(0.5f) ;
    int2 _S17 = int2(floor(pos_1));
    float2 t_1 = pos_1 - float2(_S17);
    float _S18 = t_1.x;
    float4 _S19 = surface_weights_0(_S18, (mode_0 & 1U) != 0U);
    float _S20 = t_1.y;
    float4 _S21 = surface_weights_0(_S20, (mode_0 & 2U) != 0U);
    float4 _S22 = float4(0.0f) ;
    thread float4 low_0 = float4(65504.0f) ;
    thread float4 high_0 = float4(-65504.0f) ;
    int y_0 = int(0);
    float4 sum_0 = _S22;
    float4 bilinear_0 = _S22;
    for(;;)
    {
        if(y_0 < int(4))
        {
        }
        else
        {
            break;
        }
        int x_0 = int(0);
        float4 bilinear_1 = bilinear_0;
        for(;;)
        {
            if(x_0 < int(4))
            {
            }
            else
            {
                break;
            }
            int3 _S23 = int3(clamp(_S17 + int2(x_0 - int(1), y_0 - int(1)), _S14, hi_0), int(0));
            float4 c_0 = ((kernelContext_5->atlas_texture_0).read(vec<uint,2>(((_S23)).xy), uint(((_S23)).z)));
            float3 _S24 = c_0.xyz;
            float _S25 = c_0.w;
            float4 associated_0 = float4(_S24 * float3(_S25) , _S25);
            float4 sum_1 = sum_0 + associated_0 * float4((_S19[x_0] * _S21[y_0])) ;
            if((((x_0 >= int(1)) & (x_0 <= int(2))) & (y_0 >= int(1))) & (y_0 <= int(2)))
            {
                float _S26;
                if(x_0 == int(1))
                {
                    _S26 = 1.0f - _S18;
                }
                else
                {
                    _S26 = _S18;
                }
                float _S27;
                if(y_0 == int(1))
                {
                    _S27 = 1.0f - _S20;
                }
                else
                {
                    _S27 = _S20;
                }
                float4 bilinear_2 = bilinear_1 + associated_0 * float4((_S26 * _S27)) ;
                low_0.w = min(low_0.w, _S25);
                high_0.w = max(high_0.w, _S25);
                if(_S25 > 0.0f)
                {
                    low_0.xyz = min(low_0.xyz, _S24);
                    high_0.xyz = max(high_0.xyz, _S24);
                }
                bilinear_1 = bilinear_2;
            }
            x_0 = x_0 + int(1);
            sum_0 = sum_1;
        }
        y_0 = y_0 + int(1);
        bilinear_0 = bilinear_1;
    }
    float _S28 = sum_0.w;
    float alpha_0 = clamp(_S28, low_0.w, high_0.w);
    if(alpha_0 <= 0.0f)
    {
        return _S22;
    }
    if(_S28 <= 0.0f)
    {
        sum_0 = bilinear_0;
    }
    return float4(clamp(sum_0.xyz / float3(sum_0.w) , low_0.xyz, high_0.xyz), alpha_0);
}

float4 sample_atlas_0(texture2d<float, access::sample> atlas_0, float2 uv_1)
{
    float4 _S29 = ((atlas_0).sample(sk_atlas_sampler, (uv_1), level(0.0f)));
    return _S29;
}

float3 linear_to_srgb_0(float3 color_0)
{
    return mix(color_0 * float3(12.920000076293945f) , float3(1.0549999475479126f)  * pow(abs(color_0), float3(0.4166666567325592f) ) - float3(0.054999999701976776f) , step(float3(0.0031308000907301903f) , color_0));
}

float4 encode_sampled_texel_0(float4 color_1, uint word_0)
{
    uint code_0 = word_0 & 134217727U;
    uint headroom_0;
    if((word_0 & 2147483648U) != 0U)
    {
        if(code_0 == 0U)
        {
            headroom_0 = 0U;
        }
        else
        {
            headroom_0 = code_0 + 1065353215U;
        }
    }
    else
    {
        headroom_0 = word_0;
    }
    if(headroom_0 == 0U)
    {
        return color_1;
    }
    float3 _S30 = min(color_1.xyz, float3((as_type<float>((headroom_0)))) );
    float3 encoded_0;
    if((word_0 & 3221225472U) == 3221225472U)
    {
        encoded_0 = float3((vec<int,3>(sign((_S30))))) * linear_to_srgb_0(abs(_S30));
    }
    else
    {
        encoded_0 = linear_to_srgb_0(max(_S30, float3(0.0f) ));
    }
    return float4(encoded_0, saturate(color_1.w));
}

float4 hsla_to_rgba_0(const Hsla_0 thread* hsla_0)
{
    float h_1 = hsla_0->h_0 * 6.0f;
    float _S31 = hsla_0->a_0;
    float c_1 = (1.0f - abs(2.0f * hsla_0->l_0 - 1.0f)) * hsla_0->s_0;
    float x_1 = c_1 * (1.0f - abs(fmod(h_1, 2.0f) - 1.0f));
    float m_0 = hsla_0->l_0 - c_1 / 2.0f;
    float r_0;
    float g_0;
    float b_0;
    if((h_1 >= 0.0f) & (h_1 < 1.0f))
    {
        r_0 = c_1;
        g_0 = x_1;
        b_0 = 0.0f;
    }
    else
    {
        if((h_1 >= 1.0f) & (h_1 < 2.0f))
        {
            r_0 = x_1;
            g_0 = c_1;
            b_0 = 0.0f;
        }
        else
        {
            if((h_1 >= 2.0f) & (h_1 < 3.0f))
            {
                r_0 = 0.0f;
                g_0 = c_1;
                b_0 = x_1;
            }
            else
            {
                if((h_1 >= 3.0f) & (h_1 < 4.0f))
                {
                    r_0 = 0.0f;
                    g_0 = x_1;
                    b_0 = c_1;
                }
                else
                {
                    if((h_1 >= 4.0f) & (h_1 < 5.0f))
                    {
                        r_0 = x_1;
                        g_0 = c_1;
                    }
                    else
                    {
                        r_0 = c_1;
                        g_0 = x_1;
                    }
                    float _S32 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S32;
                }
            }
        }
    }
    thread float4 rgba_0;
    rgba_0.x = r_0 + m_0;
    rgba_0.y = g_0 + m_0;
    rgba_0.z = b_0 + m_0;
    rgba_0.w = _S31;
    return rgba_0;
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
    uint _S33;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S33 = shapes_0->top_left_1;
        }
        else
        {
            _S33 = shapes_0->bottom_left_1;
        }
        return _S33;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S33 = shapes_0->top_right_1;
    }
    else
    {
        _S33 = shapes_0->bottom_right_1;
    }
    return _S33;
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

float2 corner_shape_insets_0(uint word_1)
{
    return float2(float((word_1 >> 12U) & 1023U), float(word_1 >> 22U)) * float2(0.25f) ;
}

float shape_pow_0(float x_2, float e_0)
{
    float _S34;
    if(x_2 <= 0.0f)
    {
        _S34 = 0.0f;
    }
    else
    {
        _S34 = exp2(e_0 * log2(x_2));
    }
    return _S34;
}

float shaped_corner_piece_0(float2 q_0, float r_1, uint word_2, float2 inset_0)
{
    uint code_1 = word_2 & 4095U;
    if(((code_1 == 0U) | (code_1 == 4095U)) | (r_1 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    float h_2 = float(code_1 - 1U) / 4094.0f;
    bool convex_0 = h_2 >= 0.5f;
    float2 a_1 = float2(r_1, 0.0f);
    float2 b_1 = float2(0.0f, r_1);
    float _S35 = inset_0.x;
    float _S36 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_2;
    if((_S35 > 0.0f) | (_S36 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S35 - _S36, - r_1, r_1);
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
        float2 b_3 = b_1 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S35) ;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * float2(_S36) ;
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    float _S37 = a_2.x;
    float _S38 = b_2.x;
    float _S39 = _S37 - _S38;
    float _S40 = b_2.y;
    float _S41 = a_2.y;
    float _S42 = _S40 - _S41;
    float2 axes_0 = float2(_S39, _S42);
    if((_S39 <= 0.0f) | (_S42 <= 0.0f))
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
        a_2 = (float2(_S37, _S40) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S38, _S41)) / axes_0;
    }
    float2 _S43 = max(a_2, float2(0.0f) );
    float _S44 = _S43.x;
    float _S45 = _S43.y;
    float _S46 = max(_S44, _S45);
    if(_S46 <= 0.0f)
    {
        float _S47 = min(_S39, _S42);
        if(convex_0)
        {
            start_0 = - _S47;
        }
        else
        {
            start_0 = _S47;
        }
        return start_0;
    }
    float l_1 = _S46 * shape_pow_0(shape_pow_0(_S44 / _S46, n_0) + shape_pow_0(_S45 / _S46, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S48 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S44 / l_1, _S48), shape_pow_0(_S45 / l_1, _S48));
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_3, const Corners_0 thread* corner_radii_3, const CornerShapes_0 thread* shapes_1)
{
    float2 half_size_0 = bounds_3->size_1 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_3->origin_1 + half_size_0);
    float _S49 = pick_corner_radius_0(center_to_point_2, corner_radii_3);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S50 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((_S50 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S49) , _S49);
    }
    float2 inset_1 = corner_shape_insets_0(_S50);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, _S49, _S50, inset_1));
}

float content_mask_coverage_0(float2 position_3, const Bounds_0 thread* mask_1, const Corners_0 thread* radii_0, const CornerShapes_0 thread* shapes_2)
{
    if(((((radii_0->top_left_0) == 0.0f) & ((radii_0->top_right_0) == 0.0f)) & ((radii_0->bottom_right_0) == 0.0f)) & ((radii_0->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S51 = shaped_quad_sdf_0(position_3, mask_1, radii_0, shapes_2);
    return saturate(0.5f - _S51);
}

float4 blend_color_0(float4 color_2, float coverage_0)
{
    thread float4 _S52 = color_2;
    _S52.w = _S52.w * coverage_0;
    return _S52;
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint sprite_id_0 [[user(TEXCOORD)]];
    float2 tile_position_0 [[user(TEXCOORD_1)]];
    float2 local_position_0 [[user(TEXCOORD_2)]];
    [[flat]] float4 tile_clamp_1 [[user(TEXCOORD_3)]];
};

[[fragment]] pixelOutput_0 polychrome_sprite_fragment(pixelInput_0 _S53 [[stage_in]], float4 position_4 [[position]], const PolychromeSprite_natural_0 device* sprites_1 [[buffer(1)]], const packed_float2 device* unit_vertices_1 [[buffer(0)]], SLANG_ParameterGroup_AtlasSize_0 constant* AtlasSize_1 [[buffer(3)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]], texture2d<float, access::sample> atlas_texture_1 [[texture(4)]])
{
    thread KernelContext_0 kernelContext_6;
    (&kernelContext_6)->sprites_0 = sprites_1;
    (&kernelContext_6)->unit_vertices_0 = unit_vertices_1;
    (&kernelContext_6)->AtlasSize_0 = AtlasSize_1;
    (&kernelContext_6)->Viewport_0 = Viewport_1;
    (&kernelContext_6)->atlas_texture_0 = atlas_texture_1;
    PolychromeSprite_0 _S54 = load_polychrome_sprite_0(_S53.sprite_id_0, &kernelContext_6);
    uint mode_1;
    if(((_S54.pad_0) & 2147483648U) != 0U)
    {
        mode_1 = ((_S54.pad_0) >> 27U) & 7U;
    }
    else
    {
        mode_1 = 0U;
    }
    thread float4 color_3;
    if(mode_1 != 0U)
    {
        thread AtlasTile_0 _S55 = _S54.tile_0;
        float4 _S56 = sample_surface_0(_S53.tile_position_0, &_S55, mode_1, &kernelContext_6);
        color_3 = _S56;
    }
    else
    {
        float4 _S57 = sample_atlas_0((&kernelContext_6)->atlas_texture_0, clamp(_S53.tile_position_0, _S53.tile_clamp_1.xy, _S53.tile_clamp_1.zw));
        color_3 = _S57;
    }
    color_3 = encode_sampled_texel_0(color_3, _S54.pad_0);
    if((_S54.tint_0.a_0) > 0.0f)
    {
        thread Hsla_0 _S58 = _S54.tint_0;
        float4 _S59 = hsla_to_rgba_0(&_S58);
        color_3.xyz = mix(color_3.xyz, _S59.xyz, float3(_S59.w) );
    }
    if((_S54.grayscale_0) != 0U)
    {
        color_3.xyz = float3(dot(color_3.xyz, float3(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f))) ;
    }
    thread Bounds_0 _S60 = _S54.bounds_2;
    thread Corners_0 _S61 = _S54.corner_radii_1;
    thread CornerShapes_0 _S62 = _S54.corner_shapes_1;
    float _S63 = shaped_quad_sdf_0(_S53.local_position_0, &_S60, &_S61, &_S62);
    float2 _S64 = position_4.xy;
    thread Bounds_0 _S65 = _S54.content_mask_0.bounds_1;
    thread Corners_0 _S66 = _S54.content_mask_0.corner_radii_0;
    thread CornerShapes_0 _S67 = _S54.content_mask_0.corner_shapes_0;
    float _S68 = content_mask_coverage_0(_S64, &_S65, &_S66, &_S67);
    pixelOutput_0 _S69 = { blend_color_0(color_3, _S54.opacity_0 * saturate(0.5f - _S63) * _S68) };
    return _S69;
}

struct polychrome_sprite_vertex_Result_0
{
    float4 position_5 [[position]];
    uint sprite_id_1 [[user(TEXCOORD)]];
    float2 tile_position_1 [[user(TEXCOORD_1)]];
    float2 local_position_1 [[user(TEXCOORD_2)]];
    float4 tile_clamp_2 [[user(TEXCOORD_3)]];
    float clip_distance_0 [[clip_distance]][4];
};

struct ColorVarying_0
{
    float4 position_6;
    uint sprite_id_2;
    float2 tile_position_2;
    float2 local_position_2;
    float4 tile_clamp_3;
};

struct polychrome_sprite_vertex_Result_1
{
    float4 position_7;
    uint sprite_id_3;
    float2 tile_position_3;
    float2 local_position_3;
    float4 tile_clamp_4;
    float4 clip_distance_1;
};

[[vertex]] polychrome_sprite_vertex_Result_0 polychrome_sprite_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const PolychromeSprite_natural_0 device* sprites_2 [[buffer(1)]], const packed_float2 device* unit_vertices_2 [[buffer(0)]], SLANG_ParameterGroup_AtlasSize_0 constant* AtlasSize_2 [[buffer(3)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]], texture2d<float, access::sample> atlas_texture_2 [[texture(4)]])
{
    thread KernelContext_0 kernelContext_7;
    (&kernelContext_7)->sprites_0 = sprites_2;
    (&kernelContext_7)->unit_vertices_0 = unit_vertices_2;
    (&kernelContext_7)->AtlasSize_0 = AtlasSize_2;
    (&kernelContext_7)->Viewport_0 = Viewport_2;
    (&kernelContext_7)->atlas_texture_0 = atlas_texture_2;
    uint _S70 = instance_id_2 - first_instance_2;
    thread ColorVarying_0 output_1;
    thread VertexIndices_0 _S71;
    (&_S71)->vertex_id_0 = vertex_id_2;
    (&_S71)->instance_id_1 = _S70;
    (&_S71)->first_instance_1 = first_instance_2;
    uint _S72 = instance_index_1(&_S71);
    (&output_1)->sprite_id_2 = _S72;
    PolychromeSprite_0 _S73 = load_polychrome_sprite_0(_S72, &kernelContext_7);
    float2 _S74 = unit_vertex_0(vertex_id_2, &kernelContext_7);
    float2 _S75 = vertex_atlas_size_0(&kernelContext_7);
    float2 _S76 = _S73.bounds_2.origin_1 + _S74 * _S73.bounds_2.size_1;
    (&output_1)->local_position_2 = _S76;
    thread TransformationMatrix_0 _S77 = _S73.transformation_0;
    float2 _S78 = transform_position_0(_S76, &_S77);
    float4 _S79 = device_position_0(_S78, &kernelContext_7);
    (&output_1)->position_6 = _S79;
    (&output_1)->tile_position_2 = (float2(_S73.tile_0.bounds_0.origin_0) + _S74 * float2(_S73.tile_0.bounds_0.size_0)) / _S75;
    thread AtlasTile_0 _S80 = _S73.tile_0;
    float4 _S81 = tile_clamp_0(&_S80, _S75);
    (&output_1)->tile_clamp_3 = _S81;
    thread Bounds_0 _S82 = _S73.content_mask_0.bounds_1;
    float4 _S83 = clip_distances_1(_S78, &_S82);
    thread polychrome_sprite_vertex_Result_1 _S84;
    (&_S84)->position_7 = output_1.position_6;
    (&_S84)->sprite_id_3 = output_1.sprite_id_2;
    (&_S84)->tile_position_3 = output_1.tile_position_2;
    (&_S84)->local_position_3 = output_1.local_position_2;
    (&_S84)->tile_clamp_4 = output_1.tile_clamp_3;
    (&_S84)->clip_distance_1 = _S83;
    thread polychrome_sprite_vertex_Result_0 _S85;
    (&_S85)->position_5 = _S84.position_7;
    (&_S85)->sprite_id_1 = _S84.sprite_id_3;
    (&_S85)->tile_position_1 = _S84.tile_position_3;
    (&_S85)->local_position_1 = _S84.local_position_3;
    (&_S85)->tile_clamp_2 = _S84.tile_clamp_4;
    (&_S85)->clip_distance_0[int(0)] = _S84.clip_distance_1[int(0)];
    (&_S85)->clip_distance_0[int(1)] = _S84.clip_distance_1[int(1)];
    (&_S85)->clip_distance_0[int(2)] = _S84.clip_distance_1[int(2)];
    (&_S85)->clip_distance_0[int(3)] = _S84.clip_distance_1[int(3)];
    return _S85;
}
