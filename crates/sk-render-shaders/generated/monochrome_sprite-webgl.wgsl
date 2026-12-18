@binding(0) @group(1) var texels_0 : texture_2d<u32>;

@binding(0) @group(2) var atlas_texture_0 : texture_2d<f32>;

struct WgpuGlobals_0
{
     viewport_size_0 : vec2<f32>,
     premultiplied_alpha_0 : u32,
     path_tile_base_0 : u32,
     path_curve_base_0 : u32,
     path_paint_base_0 : u32,
};

@binding(0) @group(0) var<uniform> globals_0 : WgpuGlobals_0;
@binding(1) @group(2) var atlas_sampler_0 : sampler;

struct GammaParams_std140_0
{
    @align(16) gamma_ratios_0 : vec4<f32>,
    @align(16) grayscale_enhanced_contrast_0 : f32,
    @align(4) subpixel_enhanced_contrast_0 : f32,
    @align(8) is_bgr_0 : u32,
    @align(4) _pad_0 : u32,
};

@binding(1) @group(0) var<uniform> glyph_gamma_0 : GammaParams_std140_0;
fn instance_index_0( instance_id_0 : u32,  first_instance_0 : u32) -> u32
{
    return instance_id_0;
}

struct VertexIndices_0
{
     vertex_id_0 : u32,
     instance_id_1 : u32,
};

fn instance_index_1( input_0 : VertexIndices_0) -> u32
{
    return instance_index_0(input_0.instance_id_1, u32(0));
}

fn read_word_0( index_0 : u32) -> u32
{
    var width_0 : u32;
    var height_0 : u32;
    {var dim = textureDimensions((texels_0));((width_0)) = dim.x;((height_0)) = dim.y;};
    var address_0 : u32 = (index_0 >> (u32(2)));
    var _S1 : u32 = address_0 % width_0;
    var _S2 : i32 = i32(_S1);
    var _S3 : u32 = address_0 / width_0;
    var _S4 : vec3<i32> = vec3<i32>(_S2, i32(_S3), i32(0));
    return (textureLoad((texels_0), ((_S4)).xy, ((_S4)).z))[(index_0 & (u32(3)))];
}

struct AtlasTextureId_0
{
     index_1 : u32,
     kind_0 : u32,
};

fn read_atlas_texture_id_0( base_0 : u32) -> AtlasTextureId_0
{
    var value_0 : AtlasTextureId_0;
    var _S5 : u32 = read_word_0(base_0);
    value_0.index_1 = _S5;
    var _S6 : u32 = read_word_0(base_0 + u32(1));
    value_0.kind_0 = _S6;
    return value_0;
}

struct AtlasBounds_0
{
     origin_0 : vec2<i32>,
     size_0 : vec2<i32>,
};

fn read_atlas_bounds_0( base_1 : u32) -> AtlasBounds_0
{
    var value_1 : AtlasBounds_0;
    var _S7 : u32 = read_word_0(base_1);
    var _S8 : u32 = read_word_0(base_1 + u32(1));
    value_1.origin_0 = (bitcast<vec2<i32>>((vec2<u32>(_S7, _S8))));
    var _S9 : u32 = read_word_0(base_1 + u32(2));
    var _S10 : u32 = read_word_0(base_1 + u32(3));
    value_1.size_0 = (bitcast<vec2<i32>>((vec2<u32>(_S9, _S10))));
    return value_1;
}

struct AtlasTile_0
{
     texture_id_0 : AtlasTextureId_0,
     tile_id_0 : u32,
     padding_0 : u32,
     bounds_0 : AtlasBounds_0,
};

fn read_atlas_tile_0( base_2 : u32) -> AtlasTile_0
{
    var value_2 : AtlasTile_0;
    var _S11 : AtlasTextureId_0 = read_atlas_texture_id_0(base_2);
    value_2.texture_id_0 = _S11;
    var _S12 : u32 = read_word_0(base_2 + u32(2));
    value_2.tile_id_0 = _S12;
    var _S13 : u32 = read_word_0(base_2 + u32(3));
    value_2.padding_0 = _S13;
    var _S14 : AtlasBounds_0 = read_atlas_bounds_0(base_2 + u32(4));
    value_2.bounds_0 = _S14;
    return value_2;
}

struct Bounds_0
{
     origin_1 : vec2<f32>,
     size_1 : vec2<f32>,
};

fn read_bounds_0( base_3 : u32) -> Bounds_0
{
    var value_3 : Bounds_0;
    var _S15 : u32 = read_word_0(base_3);
    var _S16 : u32 = read_word_0(base_3 + u32(1));
    value_3.origin_1 = (bitcast<vec2<f32>>((vec2<u32>(_S15, _S16))));
    var _S17 : u32 = read_word_0(base_3 + u32(2));
    var _S18 : u32 = read_word_0(base_3 + u32(3));
    value_3.size_1 = (bitcast<vec2<f32>>((vec2<u32>(_S17, _S18))));
    return value_3;
}

struct Corners_0
{
     top_left_0 : f32,
     top_right_0 : f32,
     bottom_right_0 : f32,
     bottom_left_0 : f32,
};

fn read_corners_0( base_4 : u32) -> Corners_0
{
    var value_4 : Corners_0;
    var _S19 : u32 = read_word_0(base_4);
    value_4.top_left_0 = (bitcast<f32>((_S19)));
    var _S20 : u32 = read_word_0(base_4 + u32(1));
    value_4.top_right_0 = (bitcast<f32>((_S20)));
    var _S21 : u32 = read_word_0(base_4 + u32(2));
    value_4.bottom_right_0 = (bitcast<f32>((_S21)));
    var _S22 : u32 = read_word_0(base_4 + u32(3));
    value_4.bottom_left_0 = (bitcast<f32>((_S22)));
    return value_4;
}

struct CornerShapes_0
{
     top_left_1 : u32,
     top_right_1 : u32,
     bottom_right_1 : u32,
     bottom_left_1 : u32,
};

fn read_corner_shapes_0( base_5 : u32) -> CornerShapes_0
{
    var value_5 : CornerShapes_0;
    var _S23 : u32 = read_word_0(base_5);
    value_5.top_left_1 = _S23;
    var _S24 : u32 = read_word_0(base_5 + u32(1));
    value_5.top_right_1 = _S24;
    var _S25 : u32 = read_word_0(base_5 + u32(2));
    value_5.bottom_right_1 = _S25;
    var _S26 : u32 = read_word_0(base_5 + u32(3));
    value_5.bottom_left_1 = _S26;
    return value_5;
}

struct ContentMask_0
{
     bounds_1 : Bounds_0,
     corner_radii_0 : Corners_0,
     corner_shapes_0 : CornerShapes_0,
};

fn read_content_mask_0( base_6 : u32) -> ContentMask_0
{
    var value_6 : ContentMask_0;
    var _S27 : Bounds_0 = read_bounds_0(base_6);
    value_6.bounds_1 = _S27;
    var _S28 : Corners_0 = read_corners_0(base_6 + u32(4));
    value_6.corner_radii_0 = _S28;
    var _S29 : CornerShapes_0 = read_corner_shapes_0(base_6 + u32(8));
    value_6.corner_shapes_0 = _S29;
    return value_6;
}

struct Hsla_0
{
     h_0 : f32,
     s_0 : f32,
     l_0 : f32,
     a_0 : f32,
};

fn read_hsla_0( base_7 : u32) -> Hsla_0
{
    var value_7 : Hsla_0;
    var _S30 : u32 = read_word_0(base_7);
    value_7.h_0 = (bitcast<f32>((_S30)));
    var _S31 : u32 = read_word_0(base_7 + u32(1));
    value_7.s_0 = (bitcast<f32>((_S31)));
    var _S32 : u32 = read_word_0(base_7 + u32(2));
    value_7.l_0 = (bitcast<f32>((_S32)));
    var _S33 : u32 = read_word_0(base_7 + u32(3));
    value_7.a_0 = (bitcast<f32>((_S33)));
    return value_7;
}

struct TransformationMatrix_0
{
     rotation_scale_0 : array<vec2<f32>, i32(2)>,
     translation_0 : vec2<f32>,
};

fn read_transformation_matrix_0( base_8 : u32) -> TransformationMatrix_0
{
    var value_8 : TransformationMatrix_0;
    var _S34 : u32 = read_word_0(base_8);
    var _S35 : u32 = read_word_0(base_8 + u32(1));
    value_8.rotation_scale_0[i32(0)] = (bitcast<vec2<f32>>((vec2<u32>(_S34, _S35))));
    var _S36 : u32 = read_word_0(base_8 + u32(2));
    var _S37 : u32 = read_word_0(base_8 + u32(3));
    value_8.rotation_scale_0[i32(1)] = (bitcast<vec2<f32>>((vec2<u32>(_S36, _S37))));
    var _S38 : u32 = read_word_0(base_8 + u32(4));
    var _S39 : u32 = read_word_0(base_8 + u32(5));
    value_8.translation_0 = (bitcast<vec2<f32>>((vec2<u32>(_S38, _S39))));
    return value_8;
}

struct MonochromeSprite_0
{
     order_0 : u32,
     raw_coverage_0 : u32,
     tile_0 : AtlasTile_0,
     bounds_2 : Bounds_0,
     content_mask_0 : ContentMask_0,
     color_0 : Hsla_0,
     transformation_0 : TransformationMatrix_0,
     animation_0 : u32,
     pad_0 : u32,
};

fn read_monochrome_sprite_0( base_9 : u32) -> MonochromeSprite_0
{
    var value_9 : MonochromeSprite_0;
    var _S40 : u32 = read_word_0(base_9);
    value_9.order_0 = _S40;
    var _S41 : u32 = read_word_0(base_9 + u32(1));
    value_9.raw_coverage_0 = _S41;
    var _S42 : AtlasTile_0 = read_atlas_tile_0(base_9 + u32(2));
    value_9.tile_0 = _S42;
    var _S43 : Bounds_0 = read_bounds_0(base_9 + u32(10));
    value_9.bounds_2 = _S43;
    var _S44 : ContentMask_0 = read_content_mask_0(base_9 + u32(14));
    value_9.content_mask_0 = _S44;
    var _S45 : Hsla_0 = read_hsla_0(base_9 + u32(26));
    value_9.color_0 = _S45;
    var _S46 : TransformationMatrix_0 = read_transformation_matrix_0(base_9 + u32(30));
    value_9.transformation_0 = _S46;
    var _S47 : u32 = read_word_0(base_9 + u32(36));
    value_9.animation_0 = _S47;
    var _S48 : u32 = read_word_0(base_9 + u32(37));
    value_9.pad_0 = _S48;
    return value_9;
}

fn load_monochrome_sprite_0( index_2 : u32) -> MonochromeSprite_0
{
    var _S49 : MonochromeSprite_0 = read_monochrome_sprite_0(index_2 * u32(38));
    return _S49;
}

fn unit_vertex_0( vertex_id_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_1 & (u32(1)))), 0.5f * f32((vertex_id_1 & (u32(2)))));
}

fn texture_size_0() -> vec2<f32>
{
    var width_1 : u32;
    var height_1 : u32;
    {var dim = textureDimensions((atlas_texture_0));((width_1)) = dim.x;((height_1)) = dim.y;};
    return vec2<f32>(f32(width_1), f32(height_1));
}

fn vertex_atlas_size_0() -> vec2<f32>
{
    return texture_size_0();
}

fn transform_position_0( local_0 : vec2<f32>,  transform_0 : TransformationMatrix_0) -> vec2<f32>
{
    return vec2<f32>(dot(local_0, transform_0.rotation_scale_0[i32(0)]), dot(local_0, transform_0.rotation_scale_0[i32(1)])) + transform_0.translation_0;
}

fn device_position_0( position_0 : vec2<f32>) -> vec4<f32>
{
    return vec4<f32>(position_0 / globals_0.viewport_size_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
}

fn tile_clamp_0( tile_1 : AtlasTile_0,  size_2 : vec2<f32>) -> vec4<f32>
{
    var _S50 : vec2<f32> = vec2<f32>(tile_1.bounds_0.origin_0);
    var _S51 : vec2<f32> = vec2<f32>(0.5f);
    return vec4<f32>(_S50 + _S51, _S50 + vec2<f32>(tile_1.bounds_0.size_0) - _S51) / size_2.xyxy;
}

fn hsla_to_rgba_0( hsla_0 : Hsla_0) -> vec4<f32>
{
    var h_1 : f32 = hsla_0.h_0 * 6.0f;
    var c_0 : f32 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    var x_0 : f32 = c_0 * (1.0f - abs(((((h_1)) % ((2.0f)))) - 1.0f));
    var m_0 : f32 = hsla_0.l_0 - c_0 / 2.0f;
    var r_0 : f32;
    var g_0 : f32;
    var b_0 : f32;
    if(((h_1 >= 0.0f) & ((h_1 < 1.0f))))
    {
        r_0 = c_0;
        g_0 = x_0;
        b_0 = 0.0f;
    }
    else
    {
        if(((h_1 >= 1.0f) & ((h_1 < 2.0f))))
        {
            r_0 = x_0;
            g_0 = c_0;
            b_0 = 0.0f;
        }
        else
        {
            if(((h_1 >= 2.0f) & ((h_1 < 3.0f))))
            {
                r_0 = 0.0f;
                g_0 = c_0;
                b_0 = x_0;
            }
            else
            {
                if(((h_1 >= 3.0f) & ((h_1 < 4.0f))))
                {
                    r_0 = 0.0f;
                    g_0 = x_0;
                    b_0 = c_0;
                }
                else
                {
                    if(((h_1 >= 4.0f) & ((h_1 < 5.0f))))
                    {
                        r_0 = x_0;
                        g_0 = c_0;
                    }
                    else
                    {
                        r_0 = c_0;
                        g_0 = x_0;
                    }
                    var _S52 : f32 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S52;
                }
            }
        }
    }
    var rgba_0 : vec4<f32>;
    rgba_0[i32(0)] = r_0 + m_0;
    rgba_0[i32(1)] = g_0 + m_0;
    rgba_0[i32(2)] = b_0 + m_0;
    rgba_0[i32(3)] = hsla_0.a_0;
    return rgba_0;
}

fn pack_mask_0( mask_0 : ContentMask_0,  bounds_3 : ptr<function, vec4<f32>>,  radii_0 : ptr<function, vec4<f32>>,  shapes_0 : ptr<function, vec4<u32>>)
{
    (*bounds_3) = vec4<f32>(mask_0.bounds_1.origin_1, mask_0.bounds_1.size_1);
    (*radii_0) = vec4<f32>(mask_0.corner_radii_0.top_left_0, mask_0.corner_radii_0.top_right_0, mask_0.corner_radii_0.bottom_right_0, mask_0.corner_radii_0.bottom_left_0);
    (*shapes_0) = vec4<u32>(mask_0.corner_shapes_0.top_left_1, mask_0.corner_shapes_0.top_right_1, mask_0.corner_shapes_0.bottom_right_1, mask_0.corner_shapes_0.bottom_left_1);
    return;
}

fn clip_distances_0( position_1 : vec2<f32>,  origin_2 : vec2<f32>,  size_3 : vec2<f32>) -> vec4<f32>
{
    var tl_0 : vec2<f32> = position_1 - origin_2;
    var br_0 : vec2<f32> = origin_2 + size_3 - position_1;
    return vec4<f32>(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

fn clip_distances_1( position_2 : vec2<f32>,  mask_1 : Bounds_0) -> vec4<f32>
{
    return clip_distances_0(position_2, mask_1.origin_1, mask_1.size_1);
}

struct GlyphVarying_0
{
    @builtin(position) position_3 : vec4<f32>,
    @location(0) tile_position_0 : vec2<f32>,
    @interpolate(flat) @location(1) color_1 : vec4<f32>,
    @interpolate(flat) @location(2) tile_clamp_1 : vec4<f32>,
    @location(3) clip_distance_0 : vec4<f32>,
    @interpolate(flat) @location(4) mask_bounds_0 : vec4<f32>,
    @interpolate(flat) @location(5) mask_radii_0 : vec4<f32>,
    @interpolate(flat) @location(6) mask_shapes_0 : vec4<u32>,
    @interpolate(flat) @location(7) coverage_mode_0 : u32,
};

@vertex
fn monochrome_sprite_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> GlyphVarying_0
{
    var _S53 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var sprite_0 : MonochromeSprite_0 = load_monochrome_sprite_0(instance_index_1(_S53));
    var gutter_0 : f32;
    if(((((all(((sprite_0.transformation_0.rotation_scale_0[i32(0)]) == vec2<f32>(1.0f, 0.0f)))) & ((all(((sprite_0.transformation_0.rotation_scale_0[i32(1)]) == vec2<f32>(0.0f, 1.0f))))))) & ((all(((sprite_0.transformation_0.translation_0) == vec2<f32>(0.0f)))))))
    {
        gutter_0 = 0.0f;
    }
    else
    {
        gutter_0 = 1.0f;
    }
    var unit_0 : vec2<f32> = unit_vertex_0(vertex_id_2);
    var size_4 : vec2<f32> = vertex_atlas_size_0();
    var _S54 : vec2<f32> = vec2<f32>(sprite_0.tile_0.bounds_0.size_0);
    var inset_0 : vec2<f32> = sprite_0.bounds_2.size_1 / _S54 * vec2<f32>(gutter_0);
    var position_4 : vec2<f32> = transform_position_0(sprite_0.bounds_2.origin_1 - inset_0 + unit_0 * (sprite_0.bounds_2.size_1 + vec2<f32>(2.0f) * inset_0), sprite_0.transformation_0);
    var output_0 : GlyphVarying_0;
    output_0.position_3 = device_position_0(position_4);
    output_0.tile_position_0 = (vec2<f32>(sprite_0.tile_0.bounds_0.origin_0) - vec2<f32>(gutter_0) + unit_0 * (_S54 + vec2<f32>((2.0f * gutter_0)))) / size_4;
    output_0.tile_clamp_1 = tile_clamp_0(sprite_0.tile_0, size_4);
    output_0.color_1 = hsla_to_rgba_0(sprite_0.color_0);
    var _S55 : vec4<f32> = output_0.mask_bounds_0;
    var _S56 : vec4<f32> = output_0.mask_radii_0;
    var _S57 : vec4<u32> = output_0.mask_shapes_0;
    pack_mask_0(sprite_0.content_mask_0, &(_S55), &(_S56), &(_S57));
    output_0.mask_bounds_0 = _S55;
    output_0.mask_radii_0 = _S56;
    output_0.mask_shapes_0 = _S57;
    var _S58 : u32;
    if((sprite_0.pad_0) == u32(1))
    {
        _S58 = u32(2);
    }
    else
    {
        _S58 = u32(0);
    }
    output_0.coverage_mode_0 = _S58;
    if((sprite_0.raw_coverage_0) != u32(0))
    {
        output_0.coverage_mode_0 = u32(1);
    }
    output_0.clip_distance_0 = clip_distances_1(position_4, sprite_0.content_mask_0.bounds_1);
    return output_0;
}

fn sample_atlas_0( atlas_0 : texture_2d<f32>,  uv_0 : vec2<f32>) -> vec4<f32>
{
    return (textureSampleLevel((atlas_0), (atlas_sampler_0), (uv_0), (0.0f)));
}

fn glyph_sample_0( input_1 : GlyphVarying_0) -> vec4<f32>
{
    var uv_1 : vec2<f32> = clamp(input_1.tile_position_0, input_1.tile_clamp_1.xy, input_1.tile_clamp_1.zw);
    var fade_0 : vec2<f32> = saturate(vec2<f32>(1.0f) - abs(input_1.tile_position_0 - uv_1) * texture_size_0());
    return sample_atlas_0(atlas_texture_0, uv_1) * vec4<f32>((fade_0.x * fade_0.y));
}

fn srgb_to_linear_0( color_2 : vec3<f32>) -> vec3<f32>
{
    return mix(color_2 / vec3<f32>(12.920000076293945f), pow((color_2 + vec3<f32>(0.054999999701976776f)) / vec3<f32>(1.0549999475479126f), vec3<f32>(2.4000000953674316f)), step(vec3<f32>(0.040449999272823334f), color_2));
}

fn correct_glyph_0( coverage_0 : vec3<f32>,  color_3 : vec3<f32>,  mode_0 : u32) -> vec3<f32>
{
    var _S59 : vec3<f32> = saturate(color_3);
    var brightness_0 : f32 = dot(_S59, vec3<f32>(0.30000001192092896f, 0.5899999737739563f, 0.10999999940395355f));
    var _S60 : f32 = saturate(4.0f * (0.75f - brightness_0));
    var multiplier_0 : f32;
    if(mode_0 == u32(2))
    {
        multiplier_0 = 1.0f + 0.86000001430511475f * (floor(4.0f * dot(srgb_to_linear_0(_S59), vec3<f32>(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f)) + 0.5f) / 4.0f);
    }
    else
    {
        multiplier_0 = _S60;
    }
    var contrast_0 : f32 = glyph_gamma_0.grayscale_enhanced_contrast_0 * multiplier_0;
    var b_1 : vec3<f32> = vec3<f32>(brightness_0);
    var _S61 : vec3<f32> = vec3<f32>(1.0f);
    var a_1 : vec3<f32> = coverage_0 * vec3<f32>((contrast_0 + 1.0f)) / (coverage_0 * vec3<f32>(contrast_0) + _S61);
    return a_1 + a_1 * (_S61 - a_1) * ((vec3<f32>(glyph_gamma_0.gamma_ratios_0.x) * b_1 + vec3<f32>(glyph_gamma_0.gamma_ratios_0.y)) * a_1 + (vec3<f32>(glyph_gamma_0.gamma_ratios_0.z) * b_1 + vec3<f32>(glyph_gamma_0.gamma_ratios_0.w)));
}

fn Bounds_x24init_0( origin_3 : vec2<f32>,  size_5 : vec2<f32>) -> Bounds_0
{
    var _S62 : Bounds_0;
    _S62.origin_1 = origin_3;
    _S62.size_1 = size_5;
    return _S62;
}

fn Corners_x24init_0( top_left_2 : f32,  top_right_2 : f32,  bottom_right_2 : f32,  bottom_left_2 : f32) -> Corners_0
{
    var _S63 : Corners_0;
    _S63.top_left_0 = top_left_2;
    _S63.top_right_0 = top_right_2;
    _S63.bottom_right_0 = bottom_right_2;
    _S63.bottom_left_0 = bottom_left_2;
    return _S63;
}

fn CornerShapes_x24init_0( top_left_3 : u32,  top_right_3 : u32,  bottom_right_3 : u32,  bottom_left_3 : u32) -> CornerShapes_0
{
    var _S64 : CornerShapes_0;
    _S64.top_left_1 = top_left_3;
    _S64.top_right_1 = top_right_3;
    _S64.bottom_right_1 = bottom_right_3;
    _S64.bottom_left_1 = bottom_left_3;
    return _S64;
}

fn pick_corner_radius_0( center_to_point_0 : vec2<f32>,  corner_radii_1 : Corners_0) -> f32
{
    if(((center_to_point_0.x) < 0.0f))
    {
        if(((center_to_point_0.y) < 0.0f))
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
        if(((center_to_point_0.y) < 0.0f))
        {
            return corner_radii_1.top_right_0;
        }
        else
        {
            return corner_radii_1.bottom_right_0;
        }
    }
}

fn pick_corner_shape_0( center_to_point_1 : vec2<f32>,  shapes_1 : CornerShapes_0) -> u32
{
    var _S65 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S65 = shapes_1.top_left_1;
        }
        else
        {
            _S65 = shapes_1.bottom_left_1;
        }
        return _S65;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S65 = shapes_1.top_right_1;
    }
    else
    {
        _S65 = shapes_1.bottom_right_1;
    }
    return _S65;
}

fn quad_sdf_impl_0( corner_center_to_point_0 : vec2<f32>,  corner_radius_0 : f32) -> f32
{
    if(corner_radius_0 == 0.0f)
    {
        return max(corner_center_to_point_0.x, corner_center_to_point_0.y);
    }
    else
    {
        return length(max(vec2<f32>(0.0f, 0.0f), corner_center_to_point_0)) + min(0.0f, max(corner_center_to_point_0.x, corner_center_to_point_0.y)) - corner_radius_0;
    }
}

fn corner_shape_insets_0( word_0 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((((word_0 >> (u32(12)))) & (u32(1023)))), f32((word_0 >> (u32(22))))) * vec2<f32>(0.25f);
}

fn shape_pow_0( x_1 : f32,  e_0 : f32) -> f32
{
    var _S66 : f32;
    if((x_1 <= 0.0f))
    {
        _S66 = 0.0f;
    }
    else
    {
        _S66 = exp2(e_0 * log2(x_1));
    }
    return _S66;
}

fn shaped_corner_piece_0( q_0 : vec2<f32>,  r_1 : f32,  word_1 : u32,  inset_1 : vec2<f32>) -> f32
{
    var code_0 : u32 = (word_1 & (u32(4095)));
    if(((((code_0 == u32(0)) | ((code_0 == u32(4095))))) | ((r_1 <= 0.0f))))
    {
        return -3.00000000549775576e+38f;
    }
    var h_2 : f32 = f32(code_0 - u32(1)) / 4094.0f;
    var convex_0 : bool = (h_2 >= 0.5f);
    var a_2 : vec2<f32> = vec2<f32>(r_1, 0.0f);
    var b_2 : vec2<f32> = vec2<f32>(0.0f, r_1);
    var _S67 : f32 = inset_1.x;
    var _S68 : f32 = inset_1.y;
    var start_0 : f32;
    var a_3 : vec2<f32>;
    var b_3 : vec2<f32>;
    if(((_S67 > 0.0f) | ((_S68 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S67 - _S68, - r_1, r_1);
        if(((h_2 <= 0.5f) & (((abs(d_0)) >= r_1))))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_0 != 0.0f)
        {
            var s_1 : f32 = sqrt(2.0f * r_1 * r_1 - d_0 * d_0);
            var bevel_0 : f32 = (s_1 - d_0) / (2.0f * s_1);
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
        var end_0 : f32 = 2.0f * cp_0 - start_0;
        var b_4 : vec2<f32> = b_2 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S67);
        a_3 = a_2 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S68);
        b_3 = b_4;
    }
    else
    {
        a_3 = a_2;
        b_3 = b_2;
    }
    var _S69 : f32 = a_3.x;
    var _S70 : f32 = b_3.x;
    var _S71 : f32 = _S69 - _S70;
    var _S72 : f32 = b_3.y;
    var _S73 : f32 = a_3.y;
    var _S74 : f32 = _S72 - _S73;
    var axes_0 : vec2<f32> = vec2<f32>(_S71, _S74);
    if(((_S71 <= 0.0f) | ((_S74 <= 0.0f))))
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
    var n_0 : f32 = -0.69314718246459961f / min(log(start_0), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_3 = (vec2<f32>(_S69, _S72) - q_0) / axes_0;
    }
    else
    {
        a_3 = (q_0 - vec2<f32>(_S70, _S73)) / axes_0;
    }
    var _S75 : vec2<f32> = max(a_3, vec2<f32>(0.0f));
    var _S76 : f32 = _S75.x;
    var _S77 : f32 = _S75.y;
    var _S78 : f32 = max(_S76, _S77);
    if((_S78 <= 0.0f))
    {
        var _S79 : f32 = min(_S71, _S74);
        if(convex_0)
        {
            start_0 = - _S79;
        }
        else
        {
            start_0 = _S79;
        }
        return start_0;
    }
    var l_1 : f32 = _S78 * shape_pow_0(shape_pow_0(_S76 / _S78, n_0) + shape_pow_0(_S77 / _S78, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S80 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S76 / l_1, _S80), shape_pow_0(_S77 / l_1, _S80));
    }
    else
    {
        slope_0 = vec2<f32>(1.0f, 1.0f);
    }
    var distance_0 : f32 = (l_1 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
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

fn shaped_quad_sdf_0( pt_0 : vec2<f32>,  bounds_4 : Bounds_0,  corner_radii_2 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    var half_size_0 : vec2<f32> = bounds_4.size_1 / vec2<f32>(2.0f);
    var center_to_point_2 : vec2<f32> = pt_0 - (bounds_4.origin_1 + half_size_0);
    var corner_radius_1 : f32 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    var corner_to_point_0 : vec2<f32> = abs(center_to_point_2) - half_size_0;
    var word_2 : u32 = pick_corner_shape_0(center_to_point_2, shapes_2);
    if(((word_2 & (u32(4095)))) == u32(0))
    {
        return quad_sdf_impl_0(corner_to_point_0 + vec2<f32>(corner_radius_1), corner_radius_1);
    }
    var inset_2 : vec2<f32> = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_2 - corner_to_point_0, corner_radius_1, word_2, inset_2));
}

fn content_mask_coverage_0( position_5 : vec2<f32>,  mask_2 : Bounds_0,  radii_1 : Corners_0,  shapes_3 : CornerShapes_0) -> f32
{
    if((((((((radii_1.top_left_0) == 0.0f) & (((radii_1.top_right_0) == 0.0f)))) & (((radii_1.bottom_right_0) == 0.0f)))) & (((radii_1.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_2, radii_1, shapes_3));
}

fn flat_mask_coverage_0( position_6 : vec2<f32>,  rect_0 : vec4<f32>,  radii_2 : vec4<f32>,  shapes_4 : vec4<u32>) -> f32
{
    return content_mask_coverage_0(position_6, Bounds_x24init_0(rect_0.xy, rect_0.zw), Corners_x24init_0(radii_2.x, radii_2.y, radii_2.z, radii_2.w), CornerShapes_x24init_0(shapes_4.x, shapes_4.y, shapes_4.z, shapes_4.w));
}

fn glyph_mask_0( input_2 : GlyphVarying_0) -> f32
{
    return flat_mask_coverage_0(input_2.position_3.xy, input_2.mask_bounds_0, input_2.mask_radii_0, input_2.mask_shapes_0);
}

fn blend_color_0( color_4 : vec4<f32>,  coverage_1 : f32) -> vec4<f32>
{
    var _S81 : vec4<f32> = color_4;
    _S81[i32(3)] = _S81[i32(3)] * coverage_1;
    if((globals_0.premultiplied_alpha_0) != u32(0))
    {
        var _S82 : vec3<f32> = _S81.xyz * vec3<f32>(_S81.w);
        _S81.x = _S82.x;
        _S81.y = _S82.y;
        _S81.z = _S82.z;
    }
    return _S81;
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @location(0) tile_position_1 : vec2<f32>,
    @interpolate(flat) @location(1) color_5 : vec4<f32>,
    @interpolate(flat) @location(2) tile_clamp_2 : vec4<f32>,
    @location(3) clip_distance_1 : vec4<f32>,
    @interpolate(flat) @location(4) mask_bounds_1 : vec4<f32>,
    @interpolate(flat) @location(5) mask_radii_1 : vec4<f32>,
    @interpolate(flat) @location(6) mask_shapes_1 : vec4<u32>,
    @interpolate(flat) @location(7) coverage_mode_1 : u32,
};

@fragment
fn monochrome_sprite_fragment( _S83 : pixelInput_0, @builtin(position) position_7 : vec4<f32>) -> pixelOutput_0
{
    var _S84 : GlyphVarying_0 = GlyphVarying_0( position_7, _S83.tile_position_1, _S83.color_5, _S83.tile_clamp_2, _S83.clip_distance_1, _S83.mask_bounds_1, _S83.mask_radii_1, _S83.mask_shapes_1, _S83.coverage_mode_1 );
    if((any((((_S83.clip_distance_1) < vec4<f32>(0.0f))))))
    {
        var _S85 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f) );
        return _S85;
    }
    var coverage_2 : f32 = glyph_sample_0(_S84).x;
    var coverage_3 : f32;
    if((_S83.coverage_mode_1) != u32(1))
    {
        coverage_3 = correct_glyph_0(vec3<f32>(coverage_2), _S83.color_5.xyz, _S83.coverage_mode_1).x;
    }
    else
    {
        coverage_3 = coverage_2;
    }
    var _S86 : pixelOutput_0 = pixelOutput_0( blend_color_0(_S83.color_5, coverage_3 * glyph_mask_0(_S84)) );
    return _S86;
}
