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

struct MonochromeSprite_0
{
    uint order_0;
    uint raw_coverage_0;
    AtlasTile_0 tile_0;
    Bounds_0 bounds_2;
    ContentMask_0 content_mask_0;
    Hsla_0 color_0;
    TransformationMatrix_0 transformation_0;
    uint animation_0;
    uint pad_0;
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

struct MonochromeSprite_natural_0
{
    uint order_0;
    uint raw_coverage_0;
    AtlasTile_natural_0 tile_0;
    Bounds_natural_0 bounds_2;
    ContentMask_natural_0 content_mask_0;
    Hsla_0 color_0;
    TransformationMatrix_natural_0 transformation_0;
    uint animation_0;
    uint pad_0;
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
    const MonochromeSprite_natural_0 device* sprites_0;
    const packed_float2 device* unit_vertices_0;
    SLANG_ParameterGroup_AtlasSize_0 constant* AtlasSize_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    texture2d<float, access::sample> atlas_texture_0;
};

MonochromeSprite_0 load_monochrome_sprite_0(uint index_1, KernelContext_0 thread* kernelContext_0)
{
    MonochromeSprite_natural_0 _S1 = kernelContext_0->sprites_0[index_1];
    AtlasBounds_0 _S2 = { int2(_S1.tile_0.bounds_0.origin_0) , int2(_S1.tile_0.bounds_0.size_0)  };
    AtlasTile_0 _S3 = { _S1.tile_0.texture_id_0, _S1.tile_0.tile_id_0, _S1.tile_0.padding_0, _S2 };
    Bounds_0 _S4 = { float2(_S1.bounds_2.origin_1) , float2(_S1.bounds_2.size_1)  };
    Bounds_0 _S5 = { float2(_S1.content_mask_0.bounds_1.origin_1) , float2(_S1.content_mask_0.bounds_1.size_1)  };
    ContentMask_0 _S6 = { _S5, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    array<float2, int(2)> _S7 = { { float2(_S1.transformation_0.rotation_scale_0.data_0[int(0)]) , float2(_S1.transformation_0.rotation_scale_0.data_0[int(1)])  } };
    TransformationMatrix_0 _S8 = { _S7, float2(_S1.transformation_0.translation_0)  };
    MonochromeSprite_0 _S9 = { _S1.order_0, _S1.raw_coverage_0, _S3, _S4, _S6, _S1.color_0, _S8, _S1.animation_0, _S1.pad_0 };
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

float4 hsla_to_rgba_0(const Hsla_0 thread* hsla_0)
{
    float h_1 = hsla_0->h_0 * 6.0f;
    float _S12 = hsla_0->a_0;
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
                    float _S13 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S13;
                }
            }
        }
    }
    thread float4 rgba_0;
    rgba_0.x = r_0 + m_0;
    rgba_0.y = g_0 + m_0;
    rgba_0.z = b_0 + m_0;
    rgba_0.w = _S12;
    return rgba_0;
}

void pack_mask_0(const ContentMask_0 thread* mask_0, float4 thread* bounds_3, float4 thread* radii_0, uint4 thread* shapes_0)
{
    *bounds_3 = float4((&mask_0->bounds_1)->origin_1, (&mask_0->bounds_1)->size_1);
    *radii_0 = float4((&mask_0->corner_radii_0)->top_left_0, (&mask_0->corner_radii_0)->top_right_0, (&mask_0->corner_radii_0)->bottom_right_0, (&mask_0->corner_radii_0)->bottom_left_0);
    *shapes_0 = uint4((&mask_0->corner_shapes_0)->top_left_1, (&mask_0->corner_shapes_0)->top_right_1, (&mask_0->corner_shapes_0)->bottom_right_1, (&mask_0->corner_shapes_0)->bottom_left_1);
    return;
}

float4 clip_distances_0(float2 position_1, float2 origin_2, float2 size_3)
{
    float2 tl_0 = position_1 - origin_2;
    float2 br_0 = origin_2 + size_3 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, const Bounds_0 thread* mask_1)
{
    return clip_distances_0(position_2, mask_1->origin_1, mask_1->size_1);
}

float2 texture_size_0(KernelContext_0 thread* kernelContext_4)
{
    texture2d<float, access::sample> _S14 = kernelContext_4->atlas_texture_0;
    thread uint width_0;
    thread uint height_0;
    (*((&width_0)) = (_S14).get_width(0)),(*((&height_0)) = (_S14).get_height(0));
    return float2(float(width_0), float(height_0));
}

float4 sample_atlas_0(texture2d<float, access::sample> atlas_0, float2 uv_0)
{
    float4 _S15 = ((atlas_0).sample(sk_atlas_sampler, (uv_0), level(0.0f)));
    return _S15;
}

struct GlyphVarying_0
{
    float4 position_3;
    float2 tile_position_0;
    float4 color_1;
    float4 tile_clamp_1;
    float4 clip_distance_0;
    float4 mask_bounds_0;
    float4 mask_radii_0;
    uint4 mask_shapes_0;
    uint coverage_mode_0;
};

float4 glyph_sample_0(const GlyphVarying_0 thread* input_1, KernelContext_0 thread* kernelContext_5)
{
    float2 uv_1 = clamp(input_1->tile_position_0, input_1->tile_clamp_1.xy, input_1->tile_clamp_1.zw);
    float2 _S16 = abs(input_1->tile_position_0 - uv_1);
    float2 _S17 = texture_size_0(kernelContext_5);
    float2 fade_0 = saturate(float2(1.0f)  - _S16 * _S17);
    float4 _S18 = sample_atlas_0(kernelContext_5->atlas_texture_0, uv_1);
    return _S18 * float4((fade_0.x * fade_0.y)) ;
}

Bounds_0 Bounds_x24init_0(float2 origin_3, float2 size_4)
{
    thread Bounds_0 _S19;
    (&_S19)->origin_1 = origin_3;
    (&_S19)->size_1 = size_4;
    return _S19;
}

Corners_0 Corners_x24init_0(float top_left_2, float top_right_2, float bottom_right_2, float bottom_left_2)
{
    thread Corners_0 _S20;
    (&_S20)->top_left_0 = top_left_2;
    (&_S20)->top_right_0 = top_right_2;
    (&_S20)->bottom_right_0 = bottom_right_2;
    (&_S20)->bottom_left_0 = bottom_left_2;
    return _S20;
}

CornerShapes_0 CornerShapes_x24init_0(uint top_left_3, uint top_right_3, uint bottom_right_3, uint bottom_left_3)
{
    thread CornerShapes_0 _S21;
    (&_S21)->top_left_1 = top_left_3;
    (&_S21)->top_right_1 = top_right_3;
    (&_S21)->bottom_right_1 = bottom_right_3;
    (&_S21)->bottom_left_1 = bottom_left_3;
    return _S21;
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

uint pick_corner_shape_0(float2 center_to_point_1, const CornerShapes_0 thread* shapes_1)
{
    uint _S22;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S22 = shapes_1->top_left_1;
        }
        else
        {
            _S22 = shapes_1->bottom_left_1;
        }
        return _S22;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S22 = shapes_1->top_right_1;
    }
    else
    {
        _S22 = shapes_1->bottom_right_1;
    }
    return _S22;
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
    float _S23;
    if(x_1 <= 0.0f)
    {
        _S23 = 0.0f;
    }
    else
    {
        _S23 = exp2(e_0 * log2(x_1));
    }
    return _S23;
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
    float _S24 = inset_0.x;
    float _S25 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_2;
    if((_S24 > 0.0f) | (_S25 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S24 - _S25, - r_1, r_1);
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
        float2 b_3 = b_1 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S24) ;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * float2(_S25) ;
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    float _S26 = a_2.x;
    float _S27 = b_2.x;
    float _S28 = _S26 - _S27;
    float _S29 = b_2.y;
    float _S30 = a_2.y;
    float _S31 = _S29 - _S30;
    float2 axes_0 = float2(_S28, _S31);
    if((_S28 <= 0.0f) | (_S31 <= 0.0f))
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
        a_2 = (float2(_S26, _S29) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S27, _S30)) / axes_0;
    }
    float2 _S32 = max(a_2, float2(0.0f) );
    float _S33 = _S32.x;
    float _S34 = _S32.y;
    float _S35 = max(_S33, _S34);
    if(_S35 <= 0.0f)
    {
        float _S36 = min(_S28, _S31);
        if(convex_0)
        {
            start_0 = - _S36;
        }
        else
        {
            start_0 = _S36;
        }
        return start_0;
    }
    float l_1 = _S35 * shape_pow_0(shape_pow_0(_S33 / _S35, n_0) + shape_pow_0(_S34 / _S35, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S37 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S33 / l_1, _S37), shape_pow_0(_S34 / l_1, _S37));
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_4, const Corners_0 thread* corner_radii_2, const CornerShapes_0 thread* shapes_2)
{
    float2 half_size_0 = bounds_4->size_1 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_4->origin_1 + half_size_0);
    float _S38 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S39 = pick_corner_shape_0(center_to_point_2, shapes_2);
    if((_S39 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S38) , _S38);
    }
    float2 inset_1 = corner_shape_insets_0(_S39);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, _S38, _S39, inset_1));
}

float content_mask_coverage_0(float2 position_4, const Bounds_0 thread* mask_2, const Corners_0 thread* radii_1, const CornerShapes_0 thread* shapes_3)
{
    if(((((radii_1->top_left_0) == 0.0f) & ((radii_1->top_right_0) == 0.0f)) & ((radii_1->bottom_right_0) == 0.0f)) & ((radii_1->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S40 = shaped_quad_sdf_0(position_4, mask_2, radii_1, shapes_3);
    return saturate(0.5f - _S40);
}

float flat_mask_coverage_0(float2 position_5, float4 rect_0, float4 radii_2, uint4 shapes_4)
{
    Corners_0 r_2 = Corners_x24init_0(radii_2.x, radii_2.y, radii_2.z, radii_2.w);
    CornerShapes_0 s_2 = CornerShapes_x24init_0(shapes_4.x, shapes_4.y, shapes_4.z, shapes_4.w);
    thread Bounds_0 _S41 = Bounds_x24init_0(rect_0.xy, rect_0.zw);
    thread Corners_0 _S42 = r_2;
    thread CornerShapes_0 _S43 = s_2;
    float _S44 = content_mask_coverage_0(position_5, &_S41, &_S42, &_S43);
    return _S44;
}

float glyph_mask_0(const GlyphVarying_0 thread* input_2)
{
    return flat_mask_coverage_0(input_2->position_3.xy, input_2->mask_bounds_0, input_2->mask_radii_0, input_2->mask_shapes_0);
}

float4 blend_color_0(float4 color_2, float coverage_0)
{
    thread float4 _S45 = color_2;
    _S45.w = _S45.w * coverage_0;
    return _S45;
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    float2 tile_position_1 [[user(TEXCOORD)]];
    [[flat]] float4 color_3 [[user(TEXCOORD_1)]];
    [[flat]] float4 tile_clamp_2 [[user(TEXCOORD_2)]];
    float4 clip_distance_1 [[user(TEXCOORD_3)]];
    [[flat]] float4 mask_bounds_1 [[user(TEXCOORD_4)]];
    [[flat]] float4 mask_radii_1 [[user(TEXCOORD_5)]];
    [[flat]] uint4 mask_shapes_1 [[user(TEXCOORD_6)]];
    [[flat]] uint coverage_mode_1 [[user(TEXCOORD_7)]];
};

[[fragment]] pixelOutput_0 monochrome_sprite_fragment(pixelInput_0 _S46 [[stage_in]], float4 position_6 [[position]], const MonochromeSprite_natural_0 device* sprites_1 [[buffer(1)]], const packed_float2 device* unit_vertices_1 [[buffer(0)]], SLANG_ParameterGroup_AtlasSize_0 constant* AtlasSize_1 [[buffer(3)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]], texture2d<float, access::sample> atlas_texture_1 [[texture(4)]])
{
    thread KernelContext_0 kernelContext_6;
    (&kernelContext_6)->sprites_0 = sprites_1;
    (&kernelContext_6)->unit_vertices_0 = unit_vertices_1;
    (&kernelContext_6)->AtlasSize_0 = AtlasSize_1;
    (&kernelContext_6)->Viewport_0 = Viewport_1;
    (&kernelContext_6)->atlas_texture_0 = atlas_texture_1;
    if(any((_S46.clip_distance_1) < (float4(0.0f) )))
    {
        pixelOutput_0 _S47 = { float4(0.0f)  };
        return _S47;
    }
    thread GlyphVarying_0 _S48;
    (&_S48)->position_3 = position_6;
    (&_S48)->tile_position_0 = _S46.tile_position_1;
    (&_S48)->color_1 = _S46.color_3;
    (&_S48)->tile_clamp_1 = _S46.tile_clamp_2;
    (&_S48)->clip_distance_0 = _S46.clip_distance_1;
    (&_S48)->mask_bounds_0 = _S46.mask_bounds_1;
    (&_S48)->mask_radii_0 = _S46.mask_radii_1;
    (&_S48)->mask_shapes_0 = _S46.mask_shapes_1;
    (&_S48)->coverage_mode_0 = _S46.coverage_mode_1;
    float4 _S49 = glyph_sample_0(&_S48, &kernelContext_6);
    float coverage_1 = _S49.w;
    thread GlyphVarying_0 _S50;
    (&_S50)->position_3 = position_6;
    (&_S50)->tile_position_0 = _S46.tile_position_1;
    (&_S50)->color_1 = _S46.color_3;
    (&_S50)->tile_clamp_1 = _S46.tile_clamp_2;
    (&_S50)->clip_distance_0 = _S46.clip_distance_1;
    (&_S50)->mask_bounds_0 = _S46.mask_bounds_1;
    (&_S50)->mask_radii_0 = _S46.mask_radii_1;
    (&_S50)->mask_shapes_0 = _S46.mask_shapes_1;
    (&_S50)->coverage_mode_0 = _S46.coverage_mode_1;
    float _S51 = glyph_mask_0(&_S50);
    pixelOutput_0 _S52 = { blend_color_0(_S46.color_3, coverage_1 * _S51) };
    return _S52;
}

struct monochrome_sprite_vertex_Result_0
{
    float4 position_7 [[position]];
    float2 tile_position_2 [[user(TEXCOORD)]];
    float4 color_4 [[user(TEXCOORD_1)]];
    float4 tile_clamp_3 [[user(TEXCOORD_2)]];
    float4 clip_distance_2 [[user(TEXCOORD_3)]];
    float4 mask_bounds_2 [[user(TEXCOORD_4)]];
    float4 mask_radii_2 [[user(TEXCOORD_5)]];
    uint4 mask_shapes_2 [[user(TEXCOORD_6)]];
    uint coverage_mode_2 [[user(TEXCOORD_7)]];
};

[[vertex]] monochrome_sprite_vertex_Result_0 monochrome_sprite_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const MonochromeSprite_natural_0 device* sprites_2 [[buffer(1)]], const packed_float2 device* unit_vertices_2 [[buffer(0)]], SLANG_ParameterGroup_AtlasSize_0 constant* AtlasSize_2 [[buffer(3)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]], texture2d<float, access::sample> atlas_texture_2 [[texture(4)]])
{
    thread KernelContext_0 kernelContext_7;
    (&kernelContext_7)->sprites_0 = sprites_2;
    (&kernelContext_7)->unit_vertices_0 = unit_vertices_2;
    (&kernelContext_7)->AtlasSize_0 = AtlasSize_2;
    (&kernelContext_7)->Viewport_0 = Viewport_2;
    (&kernelContext_7)->atlas_texture_0 = atlas_texture_2;
    uint _S53 = instance_id_2 - first_instance_2;
    thread VertexIndices_0 _S54;
    (&_S54)->vertex_id_0 = vertex_id_2;
    (&_S54)->instance_id_1 = _S53;
    (&_S54)->first_instance_1 = first_instance_2;
    uint _S55 = instance_index_1(&_S54);
    MonochromeSprite_0 _S56 = load_monochrome_sprite_0(_S55, &kernelContext_7);
    float gutter_0;
    if(((all((_S56.transformation_0.rotation_scale_0[int(0)]) == float2(1.0f, 0.0f))) & (all((_S56.transformation_0.rotation_scale_0[int(1)]) == float2(0.0f, 1.0f)))) & (all((_S56.transformation_0.translation_0) == (float2(0.0f) ))))
    {
        gutter_0 = 0.0f;
    }
    else
    {
        gutter_0 = 1.0f;
    }
    float2 _S57 = unit_vertex_0(vertex_id_2, &kernelContext_7);
    float2 _S58 = vertex_atlas_size_0(&kernelContext_7);
    float2 _S59 = float2(_S56.tile_0.bounds_0.size_0);
    float2 inset_2 = _S56.bounds_2.size_1 / _S59 * float2(gutter_0) ;
    float2 local_1 = _S56.bounds_2.origin_1 - inset_2 + _S57 * (_S56.bounds_2.size_1 + float2(2.0f)  * inset_2);
    thread TransformationMatrix_0 _S60 = _S56.transformation_0;
    float2 _S61 = transform_position_0(local_1, &_S60);
    thread GlyphVarying_0 output_1;
    float4 _S62 = device_position_0(_S61, &kernelContext_7);
    (&output_1)->position_3 = _S62;
    (&output_1)->tile_position_0 = (float2(_S56.tile_0.bounds_0.origin_0) - float2(gutter_0)  + _S57 * (_S59 + float2((2.0f * gutter_0)) )) / _S58;
    thread AtlasTile_0 _S63 = _S56.tile_0;
    float4 _S64 = tile_clamp_0(&_S63, _S58);
    (&output_1)->tile_clamp_1 = _S64;
    thread Hsla_0 _S65 = _S56.color_0;
    float4 _S66 = hsla_to_rgba_0(&_S65);
    (&output_1)->color_1 = _S66;
    thread ContentMask_0 _S67 = _S56.content_mask_0;
    pack_mask_0(&_S67, &(&output_1)->mask_bounds_0, &(&output_1)->mask_radii_0, &(&output_1)->mask_shapes_0);
    uint _S68;
    if((_S56.pad_0) == 1U)
    {
        _S68 = 2U;
    }
    else
    {
        _S68 = 0U;
    }
    (&output_1)->coverage_mode_0 = _S68;
    if((_S56.raw_coverage_0) != 0U)
    {
        (&output_1)->coverage_mode_0 = 1U;
    }
    thread Bounds_0 _S69 = _S56.content_mask_0.bounds_1;
    float4 _S70 = clip_distances_1(_S61, &_S69);
    (&output_1)->clip_distance_0 = _S70;
    GlyphVarying_0 _S71 = output_1;
    thread monochrome_sprite_vertex_Result_0 _S72;
    (&_S72)->position_7 = _S71.position_3;
    (&_S72)->tile_position_2 = _S71.tile_position_0;
    (&_S72)->color_4 = _S71.color_1;
    (&_S72)->tile_clamp_3 = _S71.tile_clamp_1;
    (&_S72)->clip_distance_2 = _S71.clip_distance_0;
    (&_S72)->mask_bounds_2 = _S71.mask_bounds_0;
    (&_S72)->mask_radii_2 = _S71.mask_radii_0;
    (&_S72)->mask_shapes_2 = _S71.mask_shapes_0;
    (&_S72)->coverage_mode_2 = _S71.coverage_mode_0;
    return _S72;
}
