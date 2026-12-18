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

struct Hsla_0
{
    float h_0;
    float s_0;
    float l_0;
    float a_0;
};

struct TransformationMatrix_0
{
    float2  rotation_scale_0[2L];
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

StructuredBuffer<MonochromeSprite_0 > sprites_0 : register(t1);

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
Texture2D<float4 > atlas_texture_0 : register(t0);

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

MonochromeSprite_0 load_monochrome_sprite_0(uint index_1)
{
    return sprites_0.Load(index_1);
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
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

float4 hsla_to_rgba_0(Hsla_0 hsla_0)
{
    float h_1 = hsla_0.h_0 * 6.0f;
    float c_0 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    float x_0 = c_0 * (1.0f - abs(fmod(h_1, 2.0f) - 1.0f));
    float m_0 = hsla_0.l_0 - c_0 / 2.0f;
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
                    float _S2 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S2;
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

void pack_mask_0(ContentMask_0 mask_0, out float4 bounds_3, out float4 radii_0, out uint4 shapes_0)
{
    bounds_3 = float4(mask_0.bounds_1.origin_1, mask_0.bounds_1.size_1);
    radii_0 = float4(mask_0.corner_radii_0.top_left_0, mask_0.corner_radii_0.top_right_0, mask_0.corner_radii_0.bottom_right_0, mask_0.corner_radii_0.bottom_left_0);
    shapes_0 = uint4(mask_0.corner_shapes_0.top_left_1, mask_0.corner_shapes_0.top_right_1, mask_0.corner_shapes_0.bottom_right_1, mask_0.corner_shapes_0.bottom_left_1);
    return;
}

float4 clip_distances_0(float2 position_1, float2 origin_2, float2 size_3)
{
    float2 tl_0 = position_1 - origin_2;
    float2 br_0 = origin_2 + size_3 - position_1;
    return float4(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

float4 clip_distances_1(float2 position_2, Bounds_0 mask_1)
{
    return clip_distances_0(position_2, mask_1.origin_1, mask_1.size_1);
}

struct GlyphVarying_0
{
    float4 position_3 : SV_Position;
    float2 tile_position_0 : TEXCOORD0;
    nointerpolation float4 color_1 : TEXCOORD1;
    nointerpolation float4 tile_clamp_1 : TEXCOORD2;
    nointerpolation float4 mask_bounds_0 : TEXCOORD4;
    nointerpolation float4 mask_radii_0 : TEXCOORD5;
    nointerpolation uint4 mask_shapes_0 : TEXCOORD6;
    nointerpolation uint coverage_mode_0 : TEXCOORD7;
};

GlyphVarying_0 monochrome_sprite_vertex(VertexIndices_0 indices_0, out float4 clip_distance_0 : SV_ClipDistance)
{
    MonochromeSprite_0 sprite_0 = load_monochrome_sprite_0(instance_index_1(indices_0));
    float gutter_0;
    if(((all((sprite_0.transformation_0.rotation_scale_0[int(0)]) == float2(1.0f, 0.0f))) & (all((sprite_0.transformation_0.rotation_scale_0[1L]) == float2(0.0f, 1.0f)))) & (all((sprite_0.transformation_0.translation_0) == 0.0f)))
    {
        gutter_0 = 0.0f;
    }
    else
    {
        gutter_0 = 1.0f;
    }
    float2 unit_0 = unit_vertex_0(indices_0.vertex_id_0);
    float2 size_4 = (float2)1.0f;
    float2 _S3 = float2(sprite_0.tile_0.bounds_0.size_0);
    float2 inset_0 = sprite_0.bounds_2.size_1 / _S3 * gutter_0;
    float2 position_4 = transform_position_0(sprite_0.bounds_2.origin_1 - inset_0 + unit_0 * (sprite_0.bounds_2.size_1 + 2.0f * inset_0), sprite_0.transformation_0);
    GlyphVarying_0 output_0;
    output_0.position_3 = device_position_0(position_4);
    output_0.tile_position_0 = float2(sprite_0.tile_0.bounds_0.origin_0) - gutter_0 + unit_0 * (_S3 + 2.0f * gutter_0);
    output_0.tile_clamp_1 = tile_clamp_0(sprite_0.tile_0, size_4);
    output_0.color_1 = hsla_to_rgba_0(sprite_0.color_0);
    pack_mask_0(sprite_0.content_mask_0, output_0.mask_bounds_0, output_0.mask_radii_0, output_0.mask_shapes_0);
    uint _S4;
    if((sprite_0.pad_0) == 1U)
    {
        _S4 = 2U;
    }
    else
    {
        _S4 = 0U;
    }
    output_0.coverage_mode_0 = _S4;
    if((sprite_0.raw_coverage_0) != 0U)
    {
        output_0.coverage_mode_0 = 1U;
    }
    clip_distance_0 = clip_distances_1(position_4, sprite_0.content_mask_0.bounds_1);
    return output_0;
}

float2 texture_size_0()
{
    uint width_0;
    uint height_0;
    atlas_texture_0.GetDimensions(width_0, height_0);
    return float2(float(width_0), float(height_0));
}

float4 sample_atlas_0(Texture2D<float4 > atlas_0, float2 uv_0)
{
    return atlas_0.SampleLevel(atlas_sampler_0, uv_0, 0.0f);
}

float4 glyph_sample_0(GlyphVarying_0 input_1)
{
    float2 uv_1 = clamp(input_1.tile_position_0, input_1.tile_clamp_1.xy, input_1.tile_clamp_1.zw);
    float2 fade_0 = saturate(1.0f - abs(input_1.tile_position_0 - uv_1));
    return sample_atlas_0(atlas_texture_0, uv_1 / texture_size_0()) * (fade_0.x * fade_0.y);
}

float3 srgb_to_linear_0(float3 color_2)
{
    return lerp(color_2 / 12.920000076293945f, pow((color_2 + 0.054999999701976776f) / 1.0549999475479126f, (float3)2.4000000953674316f), step((float3)0.040449999272823334f, color_2));
}

float3 correct_glyph_0(float3 coverage_0, float3 color_3, uint mode_0)
{
    float3 _S5 = saturate(color_3);
    float brightness_0 = dot(_S5, float3(0.30000001192092896f, 0.5899999737739563f, 0.10999999940395355f));
    float _S6 = saturate(4.0f * (0.75f - brightness_0));
    float multiplier_0;
    if(mode_0 == 2U)
    {
        multiplier_0 = 1.0f + 0.86000001430511475f * (floor(4.0f * dot(srgb_to_linear_0(_S5), float3(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f)) + 0.5f) / 4.0f);
    }
    else
    {
        multiplier_0 = _S6;
    }
    float contrast_0 = globals_0.grayscale_enhanced_contrast_0 * multiplier_0;
    float3 b_1 = (float3)brightness_0;
    float3 a_1 = coverage_0 * (contrast_0 + 1.0f) / (coverage_0 * contrast_0 + 1.0f);
    return a_1 + a_1 * (1.0f - a_1) * ((globals_0.gamma_ratios_0.x * b_1 + globals_0.gamma_ratios_0.y) * a_1 + (globals_0.gamma_ratios_0.z * b_1 + globals_0.gamma_ratios_0.w));
}

Bounds_0 Bounds_x24init_0(float2 origin_3, float2 size_5)
{
    Bounds_0 _S7;
    _S7.origin_1 = origin_3;
    _S7.size_1 = size_5;
    return _S7;
}

Corners_0 Corners_x24init_0(float top_left_2, float top_right_2, float bottom_right_2, float bottom_left_2)
{
    Corners_0 _S8;
    _S8.top_left_0 = top_left_2;
    _S8.top_right_0 = top_right_2;
    _S8.bottom_right_0 = bottom_right_2;
    _S8.bottom_left_0 = bottom_left_2;
    return _S8;
}

CornerShapes_0 CornerShapes_x24init_0(uint top_left_3, uint top_right_3, uint bottom_right_3, uint bottom_left_3)
{
    CornerShapes_0 _S9;
    _S9.top_left_1 = top_left_3;
    _S9.top_right_1 = top_right_3;
    _S9.bottom_right_1 = bottom_right_3;
    _S9.bottom_left_1 = bottom_left_3;
    return _S9;
}

float pick_corner_radius_0(float2 center_to_point_0, Corners_0 corner_radii_1)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1.top_left_0;
        }
        else
        {
            return corner_radii_1.bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_1.top_right_0;
        }
        else
        {
            return corner_radii_1.bottom_right_0;
        }
    }
}

uint pick_corner_shape_0(float2 center_to_point_1, CornerShapes_0 shapes_1)
{
    uint _S10;
    if((center_to_point_1.x) < 0.0f)
    {
        if((center_to_point_1.y) < 0.0f)
        {
            _S10 = shapes_1.top_left_1;
        }
        else
        {
            _S10 = shapes_1.bottom_left_1;
        }
        return _S10;
    }
    if((center_to_point_1.y) < 0.0f)
    {
        _S10 = shapes_1.top_right_1;
    }
    else
    {
        _S10 = shapes_1.bottom_right_1;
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
    return float2(float((word_0 >> 12L) & 1023U), float(word_0 >> 22L)) * 0.25f;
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
        _S11 = (exp2((e_0 * log2(x_1))));
    }
    return _S11;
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
    float2 a_2 = float2(r_1, 0.0f);
    float2 b_2 = float2(0.0f, r_1);
    float _S12 = inset_1.x;
    float _S13 = inset_1.y;
    float start_0;
    float2 a_3;
    float2 b_3;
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
        float2 b_4 = b_2 + normalize(float2(end_0, 1.0f - end_0)) * _S12;
        a_3 = a_2 + normalize(float2(1.0f - start_0, start_0)) * _S13;
        b_3 = b_4;
    }
    else
    {
        a_3 = a_2;
        b_3 = b_2;
    }
    float _S14 = a_3.x;
    float _S15 = b_3.x;
    float _S16 = _S14 - _S15;
    float _S17 = b_3.y;
    float _S18 = a_3.y;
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
        a_3 = (float2(_S14, _S17) - q_0) / axes_0;
    }
    else
    {
        a_3 = (q_0 - float2(_S15, _S18)) / axes_0;
    }
    float2 _S20 = max(a_3, (float2)0.0f);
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

float shaped_quad_sdf_0(float2 pt_0, Bounds_0 bounds_4, Corners_0 corner_radii_2, CornerShapes_0 shapes_2)
{
    float2 half_size_0 = bounds_4.size_1 / 2.0f;
    float2 center_to_point_2 = pt_0 - (bounds_4.origin_1 + half_size_0);
    float corner_radius_1 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    float2 corner_to_point_0 = abs(center_to_point_2) - half_size_0;
    uint word_2 = pick_corner_shape_0(center_to_point_2, shapes_2);
    if((word_2 & 4095U) == 0U)
    {
        return quad_sdf_impl_0(corner_to_point_0 + corner_radius_1, corner_radius_1);
    }
    float2 inset_2 = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_2 - corner_to_point_0, corner_radius_1, word_2, inset_2));
}

float content_mask_coverage_0(float2 position_5, Bounds_0 mask_2, Corners_0 radii_1, CornerShapes_0 shapes_3)
{
    if(((((radii_1.top_left_0) == 0.0f) & ((radii_1.top_right_0) == 0.0f)) & ((radii_1.bottom_right_0) == 0.0f)) & ((radii_1.bottom_left_0) == 0.0f))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_2, radii_1, shapes_3));
}

float flat_mask_coverage_0(float2 position_6, float4 rect_0, float4 radii_2, uint4 shapes_4)
{
    return content_mask_coverage_0(position_6, Bounds_x24init_0(rect_0.xy, rect_0.zw), Corners_x24init_0(radii_2.x, radii_2.y, radii_2.z, radii_2.w), CornerShapes_x24init_0(shapes_4.x, shapes_4.y, shapes_4.z, shapes_4.w));
}

float glyph_mask_0(GlyphVarying_0 input_2)
{
    return flat_mask_coverage_0(input_2.position_3.xy, input_2.mask_bounds_0, input_2.mask_radii_0, input_2.mask_shapes_0);
}

float4 blend_color_0(float4 color_4, float coverage_1)
{
    float4 _S26 = color_4;
    _S26[3L] = _S26[3L] * coverage_1;
    return _S26;
}

float4 monochrome_sprite_fragment(GlyphVarying_0 input_3) : SV_TARGET
{
    float coverage_2 = glyph_sample_0(input_3).x;
    float coverage_3;
    if((input_3.coverage_mode_0) != 1U)
    {
        coverage_3 = correct_glyph_0((float3)coverage_2, input_3.color_1.xyz, input_3.coverage_mode_0).x;
    }
    else
    {
        coverage_3 = coverage_2;
    }
    return blend_color_0(input_3.color_1, coverage_3 * glyph_mask_0(input_3));
}
