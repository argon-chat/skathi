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

void pack_mask_0(const ContentMask_natural_0 thread* mask_0, float4 thread* bounds_1, float4 thread* radii_0, uint4 thread* shapes_0)
{
    *bounds_1 = float4(float2((&mask_0->bounds_0)->origin_0) , float2((&mask_0->bounds_0)->size_0) );
    *radii_0 = float4((&mask_0->corner_radii_0)->top_left_0, (&mask_0->corner_radii_0)->top_right_0, (&mask_0->corner_radii_0)->bottom_right_0, (&mask_0->corner_radii_0)->bottom_left_0);
    *shapes_0 = uint4((&mask_0->corner_shapes_0)->top_left_1, (&mask_0->corner_shapes_0)->top_right_1, (&mask_0->corner_shapes_0)->bottom_right_1, (&mask_0->corner_shapes_0)->bottom_left_1);
    return;
}

struct SurfaceBounds_natural_0
{
    Bounds_natural_0 bounds_2;
    ContentMask_natural_0 content_mask_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const SurfaceBounds_natural_0 device* surfaces_0;
    const packed_float2 device* unit_vertices_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    texture2d<float, access::sample> y_texture_0;
    texture2d<float, access::sample> cb_cr_texture_0;
};

float2 unit_vertex_0(uint vertex_id_1, KernelContext_0 thread* kernelContext_0)
{
    return float2(*(kernelContext_0->unit_vertices_0+vertex_id_1)) ;
}

float4 device_position_0(float2 position_0, KernelContext_0 thread* kernelContext_1)
{
    return float4(position_0 / float2(kernelContext_1->Viewport_0->viewport_size_0) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float4 clip_distances_0(float2 position_1, float2 origin_1, float2 size_1)
{
    float2 tl_0 = position_1 - origin_1;
    float2 br_0 = origin_1 + size_1 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, const Bounds_natural_0 thread* mask_1)
{
    return clip_distances_0(position_2, float2(mask_1->origin_0) , float2(mask_1->size_0) );
}

struct Bounds_0
{
    float2 origin_0;
    float2 size_0;
};

Bounds_0 Bounds_x24init_0(float2 origin_2, float2 size_2)
{
    thread Bounds_0 _S1;
    (&_S1)->origin_0 = origin_2;
    (&_S1)->size_0 = size_2;
    return _S1;
}

Corners_0 Corners_x24init_0(float top_left_2, float top_right_2, float bottom_right_2, float bottom_left_2)
{
    thread Corners_0 _S2;
    (&_S2)->top_left_0 = top_left_2;
    (&_S2)->top_right_0 = top_right_2;
    (&_S2)->bottom_right_0 = bottom_right_2;
    (&_S2)->bottom_left_0 = bottom_left_2;
    return _S2;
}

CornerShapes_0 CornerShapes_x24init_0(uint top_left_3, uint top_right_3, uint bottom_right_3, uint bottom_left_3)
{
    thread CornerShapes_0 _S3;
    (&_S3)->top_left_1 = top_left_3;
    (&_S3)->top_right_1 = top_right_3;
    (&_S3)->bottom_right_1 = bottom_right_3;
    (&_S3)->bottom_left_1 = bottom_left_3;
    return _S3;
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
    uint _S4;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S4 = shapes_1->top_left_1;
        }
        else
        {
            _S4 = shapes_1->bottom_left_1;
        }
        return _S4;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S4 = shapes_1->top_right_1;
    }
    else
    {
        _S4 = shapes_1->bottom_right_1;
    }
    return _S4;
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
    float _S5;
    if(x_0 <= 0.0f)
    {
        _S5 = 0.0f;
    }
    else
    {
        _S5 = exp2(e_0 * log2(x_0));
    }
    return _S5;
}

float shaped_corner_piece_0(float2 q_0, float r_0, uint word_1, float2 inset_0)
{
    uint code_0 = word_1 & 4095U;
    if(((code_0 == 0U) | (code_0 == 4095U)) | (r_0 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    float h_0 = float(code_0 - 1U) / 4094.0f;
    bool convex_0 = h_0 >= 0.5f;
    float2 a_0 = float2(r_0, 0.0f);
    float2 b_0 = float2(0.0f, r_0);
    float _S6 = inset_0.x;
    float _S7 = inset_0.y;
    float start_0;
    float2 a_1;
    float2 b_1;
    if((_S6 > 0.0f) | (_S7 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_0 - 0.70710676908493042f);
        float d_0 = clamp(_S6 - _S7, - r_0, r_0);
        if((h_0 <= 0.5f) & ((abs(d_0)) >= r_0))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_0 != 0.0f)
        {
            float s_0 = sqrt(2.0f * r_0 * r_0 - d_0 * d_0);
            float bevel_0 = (s_0 - d_0) / (2.0f * s_0);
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
        float2 b_2 = b_0 + normalize(float2(end_0, 1.0f - end_0)) * float2(_S6) ;
        a_1 = a_0 + normalize(float2(1.0f - start_0, start_0)) * float2(_S7) ;
        b_1 = b_2;
    }
    else
    {
        a_1 = a_0;
        b_1 = b_0;
    }
    float _S8 = a_1.x;
    float _S9 = b_1.x;
    float _S10 = _S8 - _S9;
    float _S11 = b_1.y;
    float _S12 = a_1.y;
    float _S13 = _S11 - _S12;
    float2 axes_0 = float2(_S10, _S13);
    if((_S10 <= 0.0f) | (_S13 <= 0.0f))
    {
        return -3.00000000549775576e+38f;
    }
    if(convex_0)
    {
        start_0 = h_0;
    }
    else
    {
        start_0 = 1.0f - h_0;
    }
    float n_0 = -0.69314718246459961f / min(log(start_0), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_1 = (float2(_S8, _S11) - q_0) / axes_0;
    }
    else
    {
        a_1 = (q_0 - float2(_S9, _S12)) / axes_0;
    }
    float2 _S14 = max(a_1, float2(0.0f) );
    float _S15 = _S14.x;
    float _S16 = _S14.y;
    float _S17 = max(_S15, _S16);
    if(_S17 <= 0.0f)
    {
        float _S18 = min(_S10, _S13);
        if(convex_0)
        {
            start_0 = - _S18;
        }
        else
        {
            start_0 = _S18;
        }
        return start_0;
    }
    float l_0 = _S17 * shape_pow_0(shape_pow_0(_S15 / _S17, n_0) + shape_pow_0(_S16 / _S17, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S19 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S15 / l_0, _S19), shape_pow_0(_S16 / l_0, _S19));
    }
    else
    {
        slope_0 = float2(1.0f, 1.0f);
    }
    float distance_0 = (l_0 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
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

float shaped_quad_sdf_0(float2 pt_0, const Bounds_0 thread* bounds_3, const Corners_0 thread* corner_radii_2, const CornerShapes_0 thread* shapes_2)
{
    float2 half_size_0 = bounds_3->size_0 / float2(2.0f) ;
    float2 center_to_point_2 = pt_0 - (bounds_3->origin_0 + half_size_0);
    float _S20 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint _S21 = pick_corner_shape_0(center_to_point_2, shapes_2);
    if((_S21 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + float2(_S20) , _S20);
    }
    float2 inset_1 = corner_shape_insets_0(_S21);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, _S20, _S21, inset_1));
}

float content_mask_coverage_0(float2 position_3, const Bounds_0 thread* mask_2, const Corners_0 thread* radii_1, const CornerShapes_0 thread* shapes_3)
{
    if(((((radii_1->top_left_0) == 0.0f) & ((radii_1->top_right_0) == 0.0f)) & ((radii_1->bottom_right_0) == 0.0f)) & ((radii_1->bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    float _S22 = shaped_quad_sdf_0(position_3, mask_2, radii_1, shapes_3);
    return saturate(0.5f - _S22);
}

float flat_mask_coverage_0(float2 position_4, float4 rect_0, float4 radii_2, uint4 shapes_4)
{
    Corners_0 r_1 = Corners_x24init_0(radii_2.x, radii_2.y, radii_2.z, radii_2.w);
    CornerShapes_0 s_1 = CornerShapes_x24init_0(shapes_4.x, shapes_4.y, shapes_4.z, shapes_4.w);
    thread Bounds_0 _S23 = Bounds_x24init_0(rect_0.xy, rect_0.zw);
    thread Corners_0 _S24 = r_1;
    thread CornerShapes_0 _S25 = s_1;
    float _S26 = content_mask_coverage_0(position_4, &_S23, &_S24, &_S25);
    return _S26;
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    float2 uv_0 [[user(TEXCOORD)]];
    [[flat]] float4 mask_bounds_0 [[user(TEXCOORD_1)]];
    [[flat]] float4 mask_radii_0 [[user(TEXCOORD_2)]];
    [[flat]] uint4 mask_shapes_0 [[user(TEXCOORD_3)]];
};

[[fragment]] pixelOutput_0 surface_fragment(pixelInput_0 _S27 [[stage_in]], float4 position_5 [[position]], const SurfaceBounds_natural_0 device* surfaces_1 [[buffer(1)]], const packed_float2 device* unit_vertices_1 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]], texture2d<float, access::sample> y_texture_1 [[texture(4)]], texture2d<float, access::sample> cb_cr_texture_1 [[texture(5)]])
{
    thread KernelContext_0 kernelContext_2;
    (&kernelContext_2)->surfaces_0 = surfaces_1;
    (&kernelContext_2)->unit_vertices_0 = unit_vertices_1;
    (&kernelContext_2)->Viewport_0 = Viewport_1;
    (&kernelContext_2)->y_texture_0 = y_texture_1;
    (&kernelContext_2)->cb_cr_texture_0 = cb_cr_texture_1;
    float4 _S28 = ((y_texture_1).sample(sk_atlas_sampler, (_S27.uv_0), level(0.0f)));
    float y_0 = _S28.x;
    float4 _S29 = ((cb_cr_texture_1).sample(sk_atlas_sampler, (_S27.uv_0), level(0.0f)));
    float2 chroma_0 = _S29.xy;
    pixelOutput_0 _S30 = { float4(float3(y_0)  + float3(chroma_0.x)  * float3(0.0f, -0.34409999847412109f, 1.7719999551773071f) + float3(chroma_0.y)  * float3(1.4019999504089355f, -0.71410000324249268f, 0.0f) + float3(-0.70099997520446777f, 0.52910000085830688f, -0.88599997758865356f), flat_mask_coverage_0(position_5.xy, _S27.mask_bounds_0, _S27.mask_radii_0, _S27.mask_shapes_0)) };
    return _S30;
}

struct surface_vertex_Result_0
{
    float4 position_6 [[position]];
    float2 uv_1 [[user(TEXCOORD)]];
    float4 mask_bounds_1 [[user(TEXCOORD_1)]];
    float4 mask_radii_1 [[user(TEXCOORD_2)]];
    uint4 mask_shapes_1 [[user(TEXCOORD_3)]];
    float clip_distance_0 [[clip_distance]][4];
};

struct SurfaceVarying_0
{
    float4 position_7;
    float2 uv_2;
    float4 mask_bounds_2;
    float4 mask_radii_2;
    uint4 mask_shapes_2;
};

struct surface_vertex_Result_1
{
    float4 position_8;
    float2 uv_3;
    float4 mask_bounds_3;
    float4 mask_radii_3;
    uint4 mask_shapes_3;
    float4 clip_distance_1;
};

[[vertex]] surface_vertex_Result_0 surface_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const SurfaceBounds_natural_0 device* surfaces_2 [[buffer(1)]], const packed_float2 device* unit_vertices_2 [[buffer(0)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]], texture2d<float, access::sample> y_texture_2 [[texture(4)]], texture2d<float, access::sample> cb_cr_texture_2 [[texture(5)]])
{
    thread KernelContext_0 kernelContext_3;
    (&kernelContext_3)->surfaces_0 = surfaces_2;
    (&kernelContext_3)->unit_vertices_0 = unit_vertices_2;
    (&kernelContext_3)->Viewport_0 = Viewport_2;
    (&kernelContext_3)->y_texture_0 = y_texture_2;
    (&kernelContext_3)->cb_cr_texture_0 = cb_cr_texture_2;
    uint _S31 = instance_id_2 - first_instance_2;
    thread VertexIndices_0 _S32;
    (&_S32)->vertex_id_0 = vertex_id_2;
    (&_S32)->instance_id_1 = _S31;
    (&_S32)->first_instance_1 = first_instance_2;
    uint _S33 = instance_index_1(&_S32);
    thread SurfaceBounds_natural_0 _S34 = surfaces_2[_S33];
    thread SurfaceVarying_0 output_1;
    pack_mask_0(&(&_S34)->content_mask_0, &(&output_1)->mask_bounds_2, &(&output_1)->mask_radii_2, &(&output_1)->mask_shapes_2);
    float2 _S35 = unit_vertex_0(vertex_id_2, &kernelContext_3);
    (&output_1)->uv_2 = _S35;
    float2 position_9 = float2((&(&_S34)->bounds_2)->origin_0)  + _S35 * float2((&(&_S34)->bounds_2)->size_0) ;
    float4 _S36 = device_position_0(position_9, &kernelContext_3);
    (&output_1)->position_7 = _S36;
    float4 _S37 = clip_distances_1(position_9, &(&(&_S34)->content_mask_0)->bounds_0);
    thread surface_vertex_Result_1 _S38;
    (&_S38)->position_8 = output_1.position_7;
    (&_S38)->uv_3 = output_1.uv_2;
    (&_S38)->mask_bounds_3 = output_1.mask_bounds_2;
    (&_S38)->mask_radii_3 = output_1.mask_radii_2;
    (&_S38)->mask_shapes_3 = output_1.mask_shapes_2;
    (&_S38)->clip_distance_1 = _S37;
    thread surface_vertex_Result_0 _S39;
    (&_S39)->position_6 = _S38.position_8;
    (&_S39)->uv_1 = _S38.uv_3;
    (&_S39)->mask_bounds_1 = _S38.mask_bounds_3;
    (&_S39)->mask_radii_1 = _S38.mask_radii_3;
    (&_S39)->mask_shapes_1 = _S38.mask_shapes_3;
    (&_S39)->clip_distance_0[int(0)] = _S38.clip_distance_1[int(0)];
    (&_S39)->clip_distance_0[int(1)] = _S38.clip_distance_1[int(1)];
    (&_S39)->clip_distance_0[int(2)] = _S38.clip_distance_1[int(2)];
    (&_S39)->clip_distance_0[int(3)] = _S38.clip_distance_1[int(3)];
    return _S39;
}
