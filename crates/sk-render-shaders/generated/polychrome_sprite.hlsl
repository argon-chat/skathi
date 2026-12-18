#pragma pack_matrix(row_major)
#ifdef SLANG_HLSL_ENABLE_NVAPI
#include "nvHLSLExtns.h"
#endif

#ifndef __DXC_VERSION_MAJOR
// warning X3557: loop doesn't seem to do anything, forcing loop to unroll
#pragma warning(disable : 3557)
#endif

struct SLANG_ParameterGroup_BatchParams_0
{
    uint batch_start_index_0;
};

cbuffer BatchParams_0 : register(b1)
{
    SLANG_ParameterGroup_BatchParams_0 BatchParams_0;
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
    float2  rotation_scale_0[2L];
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

StructuredBuffer<PolychromeSprite_0 > sprites_0 : register(t1);

Texture2D<float4 > atlas_texture_0 : register(t0);

struct FrameGlobals_0
{
    float4 gamma_ratios_0;
    float2 viewport_size_0;
    float grayscale_enhanced_contrast_0;
    float subpixel_enhanced_contrast_0;
    uint is_bgr_0;
    uint extended_range_0;
    uint2 padding_1;
};

cbuffer globals_0 : register(b0)
{
    FrameGlobals_0 globals_0;
}
SamplerState atlas_sampler_0 : register(s0);

uint instance_index_0(uint instance_id_0, uint first_instance_0)
{
    return BatchParams_0.batch_start_index_0 + instance_id_0;
}

struct VertexIndices_0
{
    uint vertex_id_0 : SV_VertexID;
    uint instance_id_1 : SV_InstanceID;
};

uint instance_index_1(VertexIndices_0 input_0)
{
    return instance_index_0(input_0.instance_id_1, 0U);
}

PolychromeSprite_0 load_polychrome_sprite_0(uint index_1)
{
    return sprites_0.Load(index_1);
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float2 texture_size_0()
{
    uint width_0;
    uint height_0;
    atlas_texture_0.GetDimensions(width_0, height_0);
    return float2(float(width_0), float(height_0));
}

float2 vertex_atlas_size_0()
{
    return texture_size_0();
}

float2 transform_position_0(float2 local_0, TransformationMatrix_0 transform_0)
{
    return float2(dot(local_0, transform_0.rotation_scale_0[int(0)]), dot(local_0, transform_0.rotation_scale_0[1L])) + transform_0.translation_0;
}

float4 device_position_0(float2 position_0)
{
    return float4(position_0 / globals_0.viewport_size_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float4 tile_clamp_0(AtlasTile_0 tile_1, float2 size_2)
{
    float2 _S1 = float2(tile_1.bounds_0.origin_0);
    return float4(_S1 + 0.5f, _S1 + float2(tile_1.bounds_0.size_0) - 0.5f) / size_2.xyxy;
}

float4 clip_distances_0(float2 position_1, float2 origin_2, float2 size_3)
{
    float2 tl_0 = position_1 - origin_2;
    float2 br_0 = origin_2 + size_3 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, Bounds_0 mask_0)
{
    return clip_distances_0(position_2, mask_0.origin_1, mask_0.size_1);
}

struct ColorVarying_0
{
    float4 position_3 : SV_Position;
    nointerpolation uint sprite_id_0 : TEXCOORD0;
    float2 tile_position_0 : TEXCOORD1;
    float2 local_position_0 : TEXCOORD2;
    nointerpolation float4 tile_clamp_1 : TEXCOORD3;
};

ColorVarying_0 polychrome_sprite_vertex(VertexIndices_0 indices_0, out float4 clip_distance_0 : SV_ClipDistance)
{
    ColorVarying_0 output_0;
    uint _S2 = instance_index_1(indices_0);
    output_0.sprite_id_0 = _S2;
    PolychromeSprite_0 sprite_0 = load_polychrome_sprite_0(_S2);
    float2 unit_0 = unit_vertex_0(indices_0.vertex_id_0);
    float2 size_4 = vertex_atlas_size_0();
    float2 _S3 = sprite_0.bounds_2.origin_1 + unit_0 * sprite_0.bounds_2.size_1;
    output_0.local_position_0 = _S3;
    float2 position_4 = transform_position_0(_S3, sprite_0.transformation_0);
    output_0.position_3 = device_position_0(position_4);
    output_0.tile_position_0 = (float2(sprite_0.tile_0.bounds_0.origin_0) + unit_0 * float2(sprite_0.tile_0.bounds_0.size_0)) / size_4;
    output_0.tile_clamp_1 = tile_clamp_0(sprite_0.tile_0, size_4);
    clip_distance_0 = clip_distances_1(position_4, sprite_0.content_mask_0.bounds_1);
    return output_0;
}

float4 surface_weights_0(float t_0, bool cubic_0)
{
    if(!cubic_0)
    {
        return float4(0.0f, 1.0f - t_0, t_0, 0.0f);
    }
    float t2_0 = t_0 * t_0;
    float t3_0 = t2_0 * t_0;
    float _S4 = 3.0f * t3_0;
    return 0.5f * float4(- t_0 + 2.0f * t2_0 - t3_0, 2.0f - 5.0f * t2_0 + _S4, t_0 + 4.0f * t2_0 - _S4, - t2_0 + t3_0);
}

float4 sample_surface_0(float2 uv_0, AtlasTile_0 tile_2, uint mode_0)
{
    int2 hi_0 = tile_2.bounds_0.origin_0 + tile_2.bounds_0.size_0 - 1L;
    float2 pos_0 = uv_0 * texture_size_0();
    if(mode_0 == 4U)
    {
        return atlas_texture_0.Load(int3(clamp(int2(floor(pos_0)), tile_2.bounds_0.origin_0, hi_0), int(0)));
    }
    float2 pos_1 = pos_0 - 0.5f;
    int2 _S5 = int2(floor(pos_1));
    float2 t_1 = pos_1 - float2(_S5);
    float _S6 = t_1.x;
    float4 _S7 = surface_weights_0(_S6, (mode_0 & 1U) != 0U);
    float _S8 = t_1.y;
    float4 _S9 = surface_weights_0(_S8, (mode_0 & 2U) != 0U);
    float4 _S10 = (float4)0.0f;
    float4 low_0 = (float4)65504.0f;
    float4 high_0 = (float4)-65504.0f;
    int y_0 = int(0);
    float4 sum_0 = _S10;
    float4 bilinear_0 = _S10;
    [unroll]
    for(;;)
    {
        if(y_0 < 4L)
        {
        }
        else
        {
            break;
        }
        int x_0 = int(0);
        float4 bilinear_1 = bilinear_0;
        [unroll]
        for(;;)
        {
            if(x_0 < 4L)
            {
            }
            else
            {
                break;
            }
            float4 c_0 = atlas_texture_0.Load(int3(clamp(_S5 + int2(x_0 - 1L, y_0 - 1L), tile_2.bounds_0.origin_0, hi_0), int(0)));
            float3 _S11 = c_0.xyz;
            float _S12 = c_0.w;
            float4 associated_0 = float4(_S11 * _S12, _S12);
            float4 sum_1 = sum_0 + associated_0 * (_S7[x_0] * _S9[y_0]);
            if((((x_0 >= 1L) & (x_0 <= 2L)) & (y_0 >= 1L)) & (y_0 <= 2L))
            {
                float _S13;
                if(x_0 == 1L)
                {
                    _S13 = 1.0f - _S6;
                }
                else
                {
                    _S13 = _S6;
                }
                float _S14;
                if(y_0 == 1L)
                {
                    _S14 = 1.0f - _S8;
                }
                else
                {
                    _S14 = _S8;
                }
                float4 bilinear_2 = bilinear_1 + associated_0 * (_S13 * _S14);
                low_0[3L] = min(low_0.w, _S12);
                high_0[3L] = max(high_0.w, _S12);
                if(_S12 > 0.0f)
                {
                    low_0.xyz = min(low_0.xyz, _S11);
                    high_0.xyz = max(high_0.xyz, _S11);
                }
                bilinear_1 = bilinear_2;
            }
            x_0 = x_0 + 1L;
            sum_0 = sum_1;
        }
        y_0 = y_0 + 1L;
        bilinear_0 = bilinear_1;
    }
    float _S15 = sum_0.w;
    float alpha_0 = clamp(_S15, low_0.w, high_0.w);
    if(alpha_0 <= 0.0f)
    {
        return _S10;
    }
    if(_S15 <= 0.0f)
    {
        sum_0 = bilinear_0;
    }
    return float4(clamp(sum_0.xyz / sum_0.w, low_0.xyz, high_0.xyz), alpha_0);
}

float4 sample_atlas_0(Texture2D<float4 > atlas_0, float2 uv_1)
{
    return atlas_0.SampleLevel(atlas_sampler_0, uv_1, 0.0f);
}

float3 linear_to_srgb_0(float3 color_0)
{
    return lerp(color_0 * 12.920000076293945f, 1.0549999475479126f * pow(abs(color_0), (float3)0.4166666567325592f) - 0.054999999701976776f, step((float3)0.0031308000907301903f, color_0));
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
    float3 _S16 = min(color_1.xyz, (float3)asfloat(headroom_0));
    float3 encoded_0;
    if((word_0 & 3221225472U) == 3221225472U)
    {
        encoded_0 = float3(sign(_S16)) * linear_to_srgb_0(abs(_S16));
    }
    else
    {
        encoded_0 = linear_to_srgb_0(max(_S16, (float3)0.0f));
    }
    return float4(encoded_0, saturate(color_1.w));
}

float4 hsla_to_rgba_0(Hsla_0 hsla_0)
{
    float h_1 = hsla_0.h_0 * 6.0f;
    float c_1 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    float x_1 = c_1 * (1.0f - abs(fmod(h_1, 2.0f) - 1.0f));
    float m_0 = hsla_0.l_0 - c_1 / 2.0f;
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
                    float _S17 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S17;
                }
            }
        }
    }
    float4 rgba_0;
    rgba_0[int(0)] = r_0 + m_0;
    rgba_0[1L] = g_0 + m_0;
    rgba_0[2L] = b_0 + m_0;
    rgba_0[3L] = hsla_0.a_0;
    return rgba_0;
}

float pick_corner_radius_0(float2 center_to_point_0, Corners_0 corner_radii_2)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2.top_left_0;
        }
        else
        {
            return corner_radii_2.bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2.top_right_0;
        }
        else
        {
            return corner_radii_2.bottom_right_0;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, CornerShapes_0 shapes_0)
{
    uint _S18;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S18 = shapes_0.top_left_1;
        }
        else
        {
            _S18 = shapes_0.bottom_left_1;
        }
        return _S18;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S18 = shapes_0.top_right_1;
    }
    else
    {
        _S18 = shapes_0.bottom_right_1;
    }
    return _S18;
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
    return float2(float((word_1 >> 12L) & 1023U), float(word_1 >> 22L)) * 0.25f;
}

float shape_pow_0(float x_2, float e_0)
{
    float _S19;
    if(x_2 <= 0.0f)
    {
        _S19 = 0.0f;
    }
    else
    {
        _S19 = (exp2((e_0 * log2(x_2))));
    }
    return _S19;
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
    float _S20 = inset_0.x;
    float _S21 = inset_0.y;
    float start_0;
    float2 a_2;
    float2 b_2;
    if((_S20 > 0.0f) | (_S21 > 0.0f))
    {
        float cp_0 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        float d_0 = clamp(_S20 - _S21, - r_1, r_1);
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
        float2 b_3 = b_1 + normalize(float2(end_0, 1.0f - end_0)) * _S20;
        a_2 = a_1 + normalize(float2(1.0f - start_0, start_0)) * _S21;
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    float _S22 = a_2.x;
    float _S23 = b_2.x;
    float _S24 = _S22 - _S23;
    float _S25 = b_2.y;
    float _S26 = a_2.y;
    float _S27 = _S25 - _S26;
    float2 axes_0 = float2(_S24, _S27);
    if((_S24 <= 0.0f) | (_S27 <= 0.0f))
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
        a_2 = (float2(_S22, _S25) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - float2(_S23, _S26)) / axes_0;
    }
    float2 _S28 = max(a_2, (float2)0.0f);
    float _S29 = _S28.x;
    float _S30 = _S28.y;
    float _S31 = max(_S29, _S30);
    if(_S31 <= 0.0f)
    {
        float _S32 = min(_S24, _S27);
        if(convex_0)
        {
            start_0 = - _S32;
        }
        else
        {
            start_0 = _S32;
        }
        return start_0;
    }
    float l_1 = _S31 * shape_pow_0(shape_pow_0(_S29 / _S31, n_0) + shape_pow_0(_S30 / _S31, n_0), 1.0f / n_0);
    float2 slope_0;
    if(n_0 > 1.0001000165939331f)
    {
        float _S33 = n_0 - 1.0f;
        slope_0 = float2(shape_pow_0(_S29 / l_1, _S33), shape_pow_0(_S30 / l_1, _S33));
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

float shaped_quad_sdf_0(float2 pt_0, Bounds_0 bounds_3, Corners_0 corner_radii_3, CornerShapes_0 shapes_1)
{
    float2 half_size_0 = bounds_3.size_1 / 2.0f;
    float2 center_to_point_2 = pt_0 - (bounds_3.origin_1 + half_size_0);
    float corner_radius_1 = pick_corner_radius_0(center_to_point_2, corner_radii_3);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint word_3 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if((word_3 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + corner_radius_1, corner_radius_1);
    }
    float2 inset_1 = corner_shape_insets_0(word_3);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, corner_radius_1, word_3, inset_1));
}

float content_mask_coverage_0(float2 position_5, Bounds_0 mask_1, Corners_0 radii_0, CornerShapes_0 shapes_2)
{
    if(((((radii_0.top_left_0) == 0.0f) & ((radii_0.top_right_0) == 0.0f)) & ((radii_0.bottom_right_0) == 0.0f)) & ((radii_0.bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_1, radii_0, shapes_2));
}

float4 blend_color_0(float4 color_2, float coverage_0)
{
    float4 _S34 = color_2;
    _S34[3L] = _S34[3L] * coverage_0;
    return _S34;
}

float4 polychrome_sprite_fragment(ColorVarying_0 input_1) : SV_TARGET
{
    PolychromeSprite_0 sprite_1 = load_polychrome_sprite_0(input_1.sprite_id_0);
    uint mode_1;
    if(((sprite_1.pad_0) & 2147483648U) != 0U)
    {
        mode_1 = ((sprite_1.pad_0) >> 27L) & 7U;
    }
    else
    {
        mode_1 = 0U;
    }
    float4 color_3;
    if(mode_1 != 0U)
    {
        color_3 = sample_surface_0(input_1.tile_position_0, sprite_1.tile_0, mode_1);
    }
    else
    {
        color_3 = sample_atlas_0(atlas_texture_0, clamp(input_1.tile_position_0, input_1.tile_clamp_1.xy, input_1.tile_clamp_1.zw));
    }
    color_3 = encode_sampled_texel_0(color_3, sprite_1.pad_0);
    if((sprite_1.tint_0.a_0) > 0.0f)
    {
        float4 tint_1 = hsla_to_rgba_0(sprite_1.tint_0);
        color_3.xyz = lerp(color_3.xyz, tint_1.xyz, (float3)tint_1.w);
    }
    if((sprite_1.grayscale_0) != 0U)
    {
        color_3.xyz = (float3)dot(color_3.xyz, float3(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f));
    }
    return blend_color_0(color_3, sprite_1.opacity_0 * saturate(0.5f - shaped_quad_sdf_0(input_1.local_position_0, sprite_1.bounds_2, sprite_1.corner_radii_1, sprite_1.corner_shapes_1)) * content_mask_coverage_0(input_1.position_3.xy, sprite_1.content_mask_0.bounds_1, sprite_1.content_mask_0.corner_radii_0, sprite_1.content_mask_0.corner_shapes_0));
}
