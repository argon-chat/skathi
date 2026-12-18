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

struct VnUnderlay_0
{
    uint order_0;
    uint sampling_0;
    AtlasTile_0 tile_0;
    Bounds_0 bounds_1;
    Bounds_0 clip_0;
    Corners_0 corner_radii_0;
    Bounds_0 content_0;
    float opacity_0;
    uint flags_0;
    array<uint, int(2)> key_0;
    array<uint, int(2)> pad_0;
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

struct VnUnderlay_natural_0
{
    uint order_0;
    uint sampling_0;
    AtlasTile_natural_0 tile_0;
    Bounds_natural_0 bounds_1;
    Bounds_natural_0 clip_0;
    Corners_0 corner_radii_0;
    Bounds_natural_0 content_0;
    float opacity_0;
    uint flags_0;
    array<uint, int(2)> key_0;
    array<uint, int(2)> pad_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const VnUnderlay_natural_0 device* underlays_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    texture2d<float, access::sample> atlas_texture_0;
};

VnUnderlay_0 load_vn_underlay_0(uint index_1, KernelContext_0 thread* kernelContext_0)
{
    VnUnderlay_natural_0 _S1 = kernelContext_0->underlays_0[index_1];
    AtlasBounds_0 _S2 = { int2(_S1.tile_0.bounds_0.origin_0) , int2(_S1.tile_0.bounds_0.size_0)  };
    AtlasTile_0 _S3 = { _S1.tile_0.texture_id_0, _S1.tile_0.tile_id_0, _S1.tile_0.padding_0, _S2 };
    Bounds_0 _S4 = { float2(_S1.bounds_1.origin_1) , float2(_S1.bounds_1.size_1)  };
    Bounds_0 _S5 = { float2(_S1.clip_0.origin_1) , float2(_S1.clip_0.size_1)  };
    Bounds_0 _S6 = { float2(_S1.content_0.origin_1) , float2(_S1.content_0.size_1)  };
    VnUnderlay_0 _S7 = { _S1.order_0, _S1.sampling_0, _S3, _S4, _S5, _S1.corner_radii_0, _S6, _S1.opacity_0, _S1.flags_0, _S1.key_0, _S1.pad_0 };
    return _S7;
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float4 device_position_0(float2 position_0, KernelContext_0 thread* kernelContext_1)
{
    return float4(position_0 / float2(kernelContext_1->Viewport_0->viewport_size_0) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float2 texture_size_0(KernelContext_0 thread* kernelContext_2)
{
    texture2d<float, access::sample> _S8 = kernelContext_2->atlas_texture_0;
    thread uint width_0;
    thread uint height_0;
    (*((&width_0)) = (_S8).get_width(0)),(*((&height_0)) = (_S8).get_height(0));
    return float2(float(width_0), float(height_0));
}

float4 tile_clamp_0(const AtlasTile_0 thread* tile_1, float2 size_2)
{
    float2 _S9 = float2((&tile_1->bounds_0)->origin_0);
    float2 _S10 = float2(0.5f) ;
    return float4(_S9 + _S10, _S9 + float2((&tile_1->bounds_0)->size_0) - _S10) / size_2.xyxy;
}

float4 sample_atlas_0(texture2d<float, access::sample> atlas_0, float2 uv_0)
{
    float4 _S11 = ((atlas_0).sample(sk_atlas_sampler, (uv_0), level(0.0f)));
    return _S11;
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
    float3 _S12 = min(color_1.xyz, float3((as_type<float>((headroom_0)))) );
    float3 encoded_0;
    if((word_0 & 3221225472U) == 3221225472U)
    {
        encoded_0 = float3((vec<int,3>(sign((_S12))))) * linear_to_srgb_0(abs(_S12));
    }
    else
    {
        encoded_0 = linear_to_srgb_0(max(_S12, float3(0.0f) ));
    }
    return float4(encoded_0, saturate(color_1.w));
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

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint underlay_id_0 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_0 vn_underlay_fragment(pixelInput_0 _S13 [[stage_in]], float4 position_1 [[position]], const VnUnderlay_natural_0 device* underlays_1 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]], texture2d<float, access::sample> atlas_texture_1 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_3;
    (&kernelContext_3)->underlays_0 = underlays_1;
    (&kernelContext_3)->Viewport_0 = Viewport_1;
    (&kernelContext_3)->atlas_texture_0 = atlas_texture_1;
    VnUnderlay_0 _S14 = load_vn_underlay_0(_S13.underlay_id_0, &kernelContext_3);
    float2 position_2 = position_1.xy;
    float2 _S15 = position_2 - _S14.content_0.origin_1;
    float2 local_0 = _S15 / max(_S14.content_0.size_1, float2(0.0010000000474974513f) );
    float2 _S16 = texture_size_0(&kernelContext_3);
    thread AtlasTile_0 _S17 = _S14.tile_0;
    float4 _S18 = tile_clamp_0(&_S17, _S16);
    float4 _S19 = sample_atlas_0((&kernelContext_3)->atlas_texture_0, clamp((float2(_S14.tile_0.bounds_0.origin_0) + local_0 * float2(_S14.tile_0.bounds_0.size_0)) / _S16, _S18.xy, _S18.zw));
    float4 color_2 = encode_sampled_texel_0(_S19, _S14.sampling_0);
    float2 _S20 = min(_S15, _S14.content_0.origin_1 + _S14.content_0.size_1 - position_2);
    float2 half_size_0 = _S14.bounds_1.size_1 * float2(0.5f) ;
    float2 p_0 = position_2 - (_S14.bounds_1.origin_1 + half_size_0);
    thread Corners_0 _S21 = _S14.corner_radii_0;
    float _S22 = pick_corner_radius_0(p_0, &_S21);
    float alpha_0 = saturate(color_2.w) * (saturate(min(_S20.x, _S20.y) + 0.5f) * _S14.opacity_0 * saturate(0.5f - quad_sdf_impl_0(abs(p_0) - half_size_0 + float2(_S22) , _S22)));
    pixelOutput_0 _S23 = { float4(color_2.xyz * float3(alpha_0) , alpha_0) };
    return _S23;
}

struct vn_underlay_vertex_Result_0
{
    float4 position_3 [[position]];
    uint underlay_id_1 [[user(TEXCOORD)]];
};

struct UnderlayVarying_0
{
    float4 position_4;
    uint underlay_id_2;
};

[[vertex]] vn_underlay_vertex_Result_0 vn_underlay_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const VnUnderlay_natural_0 device* underlays_2 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]], texture2d<float, access::sample> atlas_texture_2 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_4;
    (&kernelContext_4)->underlays_0 = underlays_2;
    (&kernelContext_4)->Viewport_0 = Viewport_2;
    (&kernelContext_4)->atlas_texture_0 = atlas_texture_2;
    uint _S24 = instance_id_2 - first_instance_2;
    thread UnderlayVarying_0 output_1;
    thread VertexIndices_0 _S25;
    (&_S25)->vertex_id_0 = vertex_id_2;
    (&_S25)->instance_id_1 = _S24;
    (&_S25)->first_instance_1 = first_instance_2;
    uint _S26 = instance_index_1(&_S25);
    (&output_1)->underlay_id_2 = _S26;
    VnUnderlay_0 _S27 = load_vn_underlay_0(_S26, &kernelContext_4);
    float2 _S28 = max(_S27.bounds_1.origin_1, _S27.clip_0.origin_1);
    float4 _S29 = device_position_0(_S28 + unit_vertex_0(vertex_id_2) * max(min(_S27.bounds_1.origin_1 + _S27.bounds_1.size_1, _S27.clip_0.origin_1 + _S27.clip_0.size_1) - _S28, float2(0.0f) ), &kernelContext_4);
    (&output_1)->position_4 = _S29;
    thread vn_underlay_vertex_Result_0 _S30;
    (&_S30)->position_3 = output_1.position_4;
    (&_S30)->underlay_id_1 = output_1.underlay_id_2;
    return _S30;
}
