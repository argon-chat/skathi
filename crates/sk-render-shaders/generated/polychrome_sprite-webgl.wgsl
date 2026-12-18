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

struct TransformationMatrix_0
{
     rotation_scale_0 : array<vec2<f32>, i32(2)>,
     translation_0 : vec2<f32>,
};

fn read_transformation_matrix_0( base_7 : u32) -> TransformationMatrix_0
{
    var value_7 : TransformationMatrix_0;
    var _S30 : u32 = read_word_0(base_7);
    var _S31 : u32 = read_word_0(base_7 + u32(1));
    value_7.rotation_scale_0[i32(0)] = (bitcast<vec2<f32>>((vec2<u32>(_S30, _S31))));
    var _S32 : u32 = read_word_0(base_7 + u32(2));
    var _S33 : u32 = read_word_0(base_7 + u32(3));
    value_7.rotation_scale_0[i32(1)] = (bitcast<vec2<f32>>((vec2<u32>(_S32, _S33))));
    var _S34 : u32 = read_word_0(base_7 + u32(4));
    var _S35 : u32 = read_word_0(base_7 + u32(5));
    value_7.translation_0 = (bitcast<vec2<f32>>((vec2<u32>(_S34, _S35))));
    return value_7;
}

struct Hsla_0
{
     h_0 : f32,
     s_0 : f32,
     l_0 : f32,
     a_0 : f32,
};

fn read_hsla_0( base_8 : u32) -> Hsla_0
{
    var value_8 : Hsla_0;
    var _S36 : u32 = read_word_0(base_8);
    value_8.h_0 = (bitcast<f32>((_S36)));
    var _S37 : u32 = read_word_0(base_8 + u32(1));
    value_8.s_0 = (bitcast<f32>((_S37)));
    var _S38 : u32 = read_word_0(base_8 + u32(2));
    value_8.l_0 = (bitcast<f32>((_S38)));
    var _S39 : u32 = read_word_0(base_8 + u32(3));
    value_8.a_0 = (bitcast<f32>((_S39)));
    return value_8;
}

struct PolychromeSprite_0
{
     order_0 : u32,
     pad_0 : u32,
     tile_0 : AtlasTile_0,
     grayscale_0 : u32,
     opacity_0 : f32,
     bounds_2 : Bounds_0,
     content_mask_0 : ContentMask_0,
     corner_radii_1 : Corners_0,
     transformation_0 : TransformationMatrix_0,
     tint_0 : Hsla_0,
     corner_shapes_1 : CornerShapes_0,
};

fn read_polychrome_sprite_0( base_9 : u32) -> PolychromeSprite_0
{
    var value_9 : PolychromeSprite_0;
    var _S40 : u32 = read_word_0(base_9);
    value_9.order_0 = _S40;
    var _S41 : u32 = read_word_0(base_9 + u32(1));
    value_9.pad_0 = _S41;
    var _S42 : AtlasTile_0 = read_atlas_tile_0(base_9 + u32(2));
    value_9.tile_0 = _S42;
    var _S43 : u32 = read_word_0(base_9 + u32(10));
    value_9.grayscale_0 = _S43;
    var _S44 : u32 = read_word_0(base_9 + u32(11));
    value_9.opacity_0 = (bitcast<f32>((_S44)));
    var _S45 : Bounds_0 = read_bounds_0(base_9 + u32(12));
    value_9.bounds_2 = _S45;
    var _S46 : ContentMask_0 = read_content_mask_0(base_9 + u32(16));
    value_9.content_mask_0 = _S46;
    var _S47 : Corners_0 = read_corners_0(base_9 + u32(28));
    value_9.corner_radii_1 = _S47;
    var _S48 : TransformationMatrix_0 = read_transformation_matrix_0(base_9 + u32(32));
    value_9.transformation_0 = _S48;
    var _S49 : Hsla_0 = read_hsla_0(base_9 + u32(38));
    value_9.tint_0 = _S49;
    var _S50 : CornerShapes_0 = read_corner_shapes_0(base_9 + u32(42));
    value_9.corner_shapes_1 = _S50;
    return value_9;
}

fn load_polychrome_sprite_0( index_2 : u32) -> PolychromeSprite_0
{
    var _S51 : PolychromeSprite_0 = read_polychrome_sprite_0(index_2 * u32(46));
    return _S51;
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
    var _S52 : vec2<f32> = vec2<f32>(tile_1.bounds_0.origin_0);
    var _S53 : vec2<f32> = vec2<f32>(0.5f);
    return vec4<f32>(_S52 + _S53, _S52 + vec2<f32>(tile_1.bounds_0.size_0) - _S53) / size_2.xyxy;
}

fn clip_distances_0( position_1 : vec2<f32>,  origin_2 : vec2<f32>,  size_3 : vec2<f32>) -> vec4<f32>
{
    var tl_0 : vec2<f32> = position_1 - origin_2;
    var br_0 : vec2<f32> = origin_2 + size_3 - position_1;
    return vec4<f32>(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

fn clip_distances_1( position_2 : vec2<f32>,  mask_0 : Bounds_0) -> vec4<f32>
{
    return clip_distances_0(position_2, mask_0.origin_1, mask_0.size_1);
}

struct ColorVarying_0
{
    @builtin(position) position_3 : vec4<f32>,
    @interpolate(flat) @location(0) sprite_id_0 : u32,
    @location(1) tile_position_0 : vec2<f32>,
    @location(2) local_position_0 : vec2<f32>,
    @interpolate(flat) @location(3) tile_clamp_1 : vec4<f32>,
    @location(4) clip_distance_0 : vec4<f32>,
};

@vertex
fn polychrome_sprite_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> ColorVarying_0
{
    var _S54 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var output_0 : ColorVarying_0;
    var _S55 : u32 = instance_index_1(_S54);
    output_0.sprite_id_0 = _S55;
    var sprite_0 : PolychromeSprite_0 = load_polychrome_sprite_0(_S55);
    var unit_0 : vec2<f32> = unit_vertex_0(vertex_id_2);
    var size_4 : vec2<f32> = vertex_atlas_size_0();
    var _S56 : vec2<f32> = sprite_0.bounds_2.origin_1 + unit_0 * sprite_0.bounds_2.size_1;
    output_0.local_position_0 = _S56;
    var position_4 : vec2<f32> = transform_position_0(_S56, sprite_0.transformation_0);
    output_0.position_3 = device_position_0(position_4);
    output_0.tile_position_0 = (vec2<f32>(sprite_0.tile_0.bounds_0.origin_0) + unit_0 * vec2<f32>(sprite_0.tile_0.bounds_0.size_0)) / size_4;
    output_0.tile_clamp_1 = tile_clamp_0(sprite_0.tile_0, size_4);
    output_0.clip_distance_0 = clip_distances_1(position_4, sprite_0.content_mask_0.bounds_1);
    return output_0;
}

fn surface_weights_0( t_0 : f32,  cubic_0 : bool) -> vec4<f32>
{
    if(!cubic_0)
    {
        return vec4<f32>(0.0f, 1.0f - t_0, t_0, 0.0f);
    }
    var t2_0 : f32 = t_0 * t_0;
    var t3_0 : f32 = t2_0 * t_0;
    var _S57 : f32 = 3.0f * t3_0;
    return vec4<f32>(0.5f) * vec4<f32>(- t_0 + 2.0f * t2_0 - t3_0, 2.0f - 5.0f * t2_0 + _S57, t_0 + 4.0f * t2_0 - _S57, - t2_0 + t3_0);
}

fn sample_surface_0( uv_0 : vec2<f32>,  tile_2 : AtlasTile_0,  mode_0 : u32) -> vec4<f32>
{
    var hi_0 : vec2<i32> = tile_2.bounds_0.origin_0 + tile_2.bounds_0.size_0 - vec2<i32>(i32(1));
    var pos_0 : vec2<f32> = uv_0 * texture_size_0();
    if(mode_0 == u32(4))
    {
        var _S58 : vec3<i32> = vec3<i32>(clamp(vec2<i32>(floor(pos_0)), tile_2.bounds_0.origin_0, hi_0), i32(0));
        return (textureLoad((atlas_texture_0), ((_S58)).xy, ((_S58)).z));
    }
    var pos_1 : vec2<f32> = pos_0 - vec2<f32>(0.5f);
    var _S59 : vec2<i32> = vec2<i32>(floor(pos_1));
    var t_1 : vec2<f32> = pos_1 - vec2<f32>(_S59);
    var _S60 : f32 = t_1.x;
    var _S61 : vec4<f32> = surface_weights_0(_S60, ((mode_0 & (u32(1)))) != u32(0));
    var _S62 : f32 = t_1.y;
    var _S63 : vec4<f32> = surface_weights_0(_S62, ((mode_0 & (u32(2)))) != u32(0));
    var _S64 : vec4<f32> = vec4<f32>(0.0f);
    var low_0 : vec4<f32> = vec4<f32>(65504.0f);
    var high_0 : vec4<f32> = vec4<f32>(-65504.0f);
    var y_0 : i32 = i32(0);
    var sum_0 : vec4<f32> = _S64;
    var bilinear_0 : vec4<f32> = _S64;
    loop
    {
        if((y_0 < i32(4)))
        {
        }
        else
        {
            break;
        }
        var x_0 : i32 = i32(0);
        var bilinear_1 : vec4<f32> = bilinear_0;
        loop
        {
            if((x_0 < i32(4)))
            {
            }
            else
            {
                break;
            }
            var _S65 : vec3<i32> = vec3<i32>(clamp(_S59 + vec2<i32>(x_0 - i32(1), y_0 - i32(1)), tile_2.bounds_0.origin_0, hi_0), i32(0));
            var c_0 : vec4<f32> = (textureLoad((atlas_texture_0), ((_S65)).xy, ((_S65)).z));
            var _S66 : vec3<f32> = c_0.xyz;
            var _S67 : f32 = c_0.w;
            var associated_0 : vec4<f32> = vec4<f32>(_S66 * vec3<f32>(_S67), _S67);
            var sum_1 : vec4<f32> = sum_0 + associated_0 * vec4<f32>((_S61[x_0] * _S63[y_0]));
            if(((((((x_0 >= i32(1)) & ((x_0 <= i32(2))))) & ((y_0 >= i32(1))))) & ((y_0 <= i32(2)))))
            {
                var _S68 : f32;
                if(x_0 == i32(1))
                {
                    _S68 = 1.0f - _S60;
                }
                else
                {
                    _S68 = _S60;
                }
                var _S69 : f32;
                if(y_0 == i32(1))
                {
                    _S69 = 1.0f - _S62;
                }
                else
                {
                    _S69 = _S62;
                }
                var bilinear_2 : vec4<f32> = bilinear_1 + associated_0 * vec4<f32>((_S68 * _S69));
                low_0[i32(3)] = min(low_0.w, _S67);
                high_0[i32(3)] = max(high_0.w, _S67);
                if((_S67 > 0.0f))
                {
                    var _S70 : vec3<f32> = min(low_0.xyz, _S66);
                    low_0.x = _S70.x;
                    low_0.y = _S70.y;
                    low_0.z = _S70.z;
                    var _S71 : vec3<f32> = max(high_0.xyz, _S66);
                    high_0.x = _S71.x;
                    high_0.y = _S71.y;
                    high_0.z = _S71.z;
                }
                bilinear_1 = bilinear_2;
            }
            x_0 = x_0 + i32(1);
            sum_0 = sum_1;
        }
        y_0 = y_0 + i32(1);
        bilinear_0 = bilinear_1;
    }
    var _S72 : f32 = sum_0.w;
    var alpha_0 : f32 = clamp(_S72, low_0.w, high_0.w);
    if((alpha_0 <= 0.0f))
    {
        return _S64;
    }
    if((_S72 <= 0.0f))
    {
        sum_0 = bilinear_0;
    }
    return vec4<f32>(clamp(sum_0.xyz / vec3<f32>(sum_0.w), low_0.xyz, high_0.xyz), alpha_0);
}

fn sample_atlas_0( atlas_0 : texture_2d<f32>,  uv_1 : vec2<f32>) -> vec4<f32>
{
    return (textureSampleLevel((atlas_0), (atlas_sampler_0), (uv_1), (0.0f)));
}

fn linear_to_srgb_0( color_0 : vec3<f32>) -> vec3<f32>
{
    return mix(color_0 * vec3<f32>(12.920000076293945f), vec3<f32>(1.0549999475479126f) * pow(abs(color_0), vec3<f32>(0.4166666567325592f)) - vec3<f32>(0.054999999701976776f), step(vec3<f32>(0.0031308000907301903f), color_0));
}

fn encode_sampled_texel_0( color_1 : vec4<f32>,  word_0 : u32) -> vec4<f32>
{
    var code_0 : u32 = (word_0 & (u32(134217727)));
    var headroom_0 : u32;
    if(((word_0 & (u32(2147483648)))) != u32(0))
    {
        if(code_0 == u32(0))
        {
            headroom_0 = u32(0);
        }
        else
        {
            headroom_0 = code_0 + u32(1065353215);
        }
    }
    else
    {
        headroom_0 = word_0;
    }
    if(headroom_0 == u32(0))
    {
        return color_1;
    }
    var _S73 : vec3<f32> = min(color_1.xyz, vec3<f32>((bitcast<f32>((headroom_0)))));
    var encoded_0 : vec3<f32>;
    if(((word_0 & (u32(3221225472)))) == u32(3221225472))
    {
        encoded_0 = vec3<f32>((vec3<i32>(sign((_S73))))) * linear_to_srgb_0(abs(_S73));
    }
    else
    {
        encoded_0 = linear_to_srgb_0(max(_S73, vec3<f32>(0.0f)));
    }
    return vec4<f32>(encoded_0, saturate(color_1.w));
}

fn hsla_to_rgba_0( hsla_0 : Hsla_0) -> vec4<f32>
{
    var h_1 : f32 = hsla_0.h_0 * 6.0f;
    var c_1 : f32 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    var x_1 : f32 = c_1 * (1.0f - abs(((((h_1)) % ((2.0f)))) - 1.0f));
    var m_0 : f32 = hsla_0.l_0 - c_1 / 2.0f;
    var r_0 : f32;
    var g_0 : f32;
    var b_0 : f32;
    if(((h_1 >= 0.0f) & ((h_1 < 1.0f))))
    {
        r_0 = c_1;
        g_0 = x_1;
        b_0 = 0.0f;
    }
    else
    {
        if(((h_1 >= 1.0f) & ((h_1 < 2.0f))))
        {
            r_0 = x_1;
            g_0 = c_1;
            b_0 = 0.0f;
        }
        else
        {
            if(((h_1 >= 2.0f) & ((h_1 < 3.0f))))
            {
                r_0 = 0.0f;
                g_0 = c_1;
                b_0 = x_1;
            }
            else
            {
                if(((h_1 >= 3.0f) & ((h_1 < 4.0f))))
                {
                    r_0 = 0.0f;
                    g_0 = x_1;
                    b_0 = c_1;
                }
                else
                {
                    if(((h_1 >= 4.0f) & ((h_1 < 5.0f))))
                    {
                        r_0 = x_1;
                        g_0 = c_1;
                    }
                    else
                    {
                        r_0 = c_1;
                        g_0 = x_1;
                    }
                    var _S74 : f32 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S74;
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

fn pick_corner_radius_0( center_to_point_0 : vec2<f32>,  corner_radii_2 : Corners_0) -> f32
{
    if(((center_to_point_0.x) < 0.0f))
    {
        if(((center_to_point_0.y) < 0.0f))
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
        if(((center_to_point_0.y) < 0.0f))
        {
            return corner_radii_2.top_right_0;
        }
        else
        {
            return corner_radii_2.bottom_right_0;
        }
    }
}

fn pick_corner_shape_0( center_to_point_1 : vec2<f32>,  shapes_0 : CornerShapes_0) -> u32
{
    var _S75 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S75 = shapes_0.top_left_1;
        }
        else
        {
            _S75 = shapes_0.bottom_left_1;
        }
        return _S75;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S75 = shapes_0.top_right_1;
    }
    else
    {
        _S75 = shapes_0.bottom_right_1;
    }
    return _S75;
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

fn corner_shape_insets_0( word_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((((word_1 >> (u32(12)))) & (u32(1023)))), f32((word_1 >> (u32(22))))) * vec2<f32>(0.25f);
}

fn shape_pow_0( x_2 : f32,  e_0 : f32) -> f32
{
    var _S76 : f32;
    if((x_2 <= 0.0f))
    {
        _S76 = 0.0f;
    }
    else
    {
        _S76 = exp2(e_0 * log2(x_2));
    }
    return _S76;
}

fn shaped_corner_piece_0( q_0 : vec2<f32>,  r_1 : f32,  word_2 : u32,  inset_0 : vec2<f32>) -> f32
{
    var code_1 : u32 = (word_2 & (u32(4095)));
    if(((((code_1 == u32(0)) | ((code_1 == u32(4095))))) | ((r_1 <= 0.0f))))
    {
        return -3.00000000549775576e+38f;
    }
    var h_2 : f32 = f32(code_1 - u32(1)) / 4094.0f;
    var convex_0 : bool = (h_2 >= 0.5f);
    var a_1 : vec2<f32> = vec2<f32>(r_1, 0.0f);
    var b_1 : vec2<f32> = vec2<f32>(0.0f, r_1);
    var _S77 : f32 = inset_0.x;
    var _S78 : f32 = inset_0.y;
    var start_0 : f32;
    var a_2 : vec2<f32>;
    var b_2 : vec2<f32>;
    if(((_S77 > 0.0f) | ((_S78 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S77 - _S78, - r_1, r_1);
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
        var b_3 : vec2<f32> = b_1 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S77);
        a_2 = a_1 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S78);
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    var _S79 : f32 = a_2.x;
    var _S80 : f32 = b_2.x;
    var _S81 : f32 = _S79 - _S80;
    var _S82 : f32 = b_2.y;
    var _S83 : f32 = a_2.y;
    var _S84 : f32 = _S82 - _S83;
    var axes_0 : vec2<f32> = vec2<f32>(_S81, _S84);
    if(((_S81 <= 0.0f) | ((_S84 <= 0.0f))))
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
        a_2 = (vec2<f32>(_S79, _S82) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - vec2<f32>(_S80, _S83)) / axes_0;
    }
    var _S85 : vec2<f32> = max(a_2, vec2<f32>(0.0f));
    var _S86 : f32 = _S85.x;
    var _S87 : f32 = _S85.y;
    var _S88 : f32 = max(_S86, _S87);
    if((_S88 <= 0.0f))
    {
        var _S89 : f32 = min(_S81, _S84);
        if(convex_0)
        {
            start_0 = - _S89;
        }
        else
        {
            start_0 = _S89;
        }
        return start_0;
    }
    var l_1 : f32 = _S88 * shape_pow_0(shape_pow_0(_S86 / _S88, n_0) + shape_pow_0(_S87 / _S88, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S90 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S86 / l_1, _S90), shape_pow_0(_S87 / l_1, _S90));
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

fn shaped_quad_sdf_0( pt_0 : vec2<f32>,  bounds_3 : Bounds_0,  corner_radii_3 : Corners_0,  shapes_1 : CornerShapes_0) -> f32
{
    var half_size_0 : vec2<f32> = bounds_3.size_1 / vec2<f32>(2.0f);
    var center_to_point_2 : vec2<f32> = pt_0 - (bounds_3.origin_1 + half_size_0);
    var corner_radius_1 : f32 = pick_corner_radius_0(center_to_point_2, corner_radii_3);
    var corner_to_point_0 : vec2<f32> = abs(center_to_point_2) - half_size_0;
    var word_3 : u32 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if(((word_3 & (u32(4095)))) == u32(0))
    {
        return quad_sdf_impl_0(corner_to_point_0 + vec2<f32>(corner_radius_1), corner_radius_1);
    }
    var inset_1 : vec2<f32> = corner_shape_insets_0(word_3);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, corner_radius_1, word_3, inset_1));
}

fn content_mask_coverage_0( position_5 : vec2<f32>,  mask_1 : Bounds_0,  radii_0 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    if((((((((radii_0.top_left_0) == 0.0f) & (((radii_0.top_right_0) == 0.0f)))) & (((radii_0.bottom_right_0) == 0.0f)))) & (((radii_0.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_1, radii_0, shapes_2));
}

fn blend_color_0( color_2 : vec4<f32>,  coverage_0 : f32) -> vec4<f32>
{
    var _S91 : vec4<f32> = color_2;
    _S91[i32(3)] = _S91[i32(3)] * coverage_0;
    if((globals_0.premultiplied_alpha_0) != u32(0))
    {
        var _S92 : vec3<f32> = _S91.xyz * vec3<f32>(_S91.w);
        _S91.x = _S92.x;
        _S91.y = _S92.y;
        _S91.z = _S92.z;
    }
    return _S91;
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) sprite_id_1 : u32,
    @location(1) tile_position_1 : vec2<f32>,
    @location(2) local_position_1 : vec2<f32>,
    @interpolate(flat) @location(3) tile_clamp_2 : vec4<f32>,
    @location(4) clip_distance_1 : vec4<f32>,
};

@fragment
fn polychrome_sprite_fragment( _S93 : pixelInput_0, @builtin(position) position_6 : vec4<f32>) -> pixelOutput_0
{
    if((any((((_S93.clip_distance_1) < vec4<f32>(0.0f))))))
    {
        var _S94 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f) );
        return _S94;
    }
    var sprite_1 : PolychromeSprite_0 = load_polychrome_sprite_0(_S93.sprite_id_1);
    var mode_1 : u32;
    if((((sprite_1.pad_0) & (u32(2147483648)))) != u32(0))
    {
        mode_1 = ((((sprite_1.pad_0) >> (u32(27)))) & (u32(7)));
    }
    else
    {
        mode_1 = u32(0);
    }
    var color_3 : vec4<f32>;
    if(mode_1 != u32(0))
    {
        color_3 = sample_surface_0(_S93.tile_position_1, sprite_1.tile_0, mode_1);
    }
    else
    {
        color_3 = sample_atlas_0(atlas_texture_0, clamp(_S93.tile_position_1, _S93.tile_clamp_2.xy, _S93.tile_clamp_2.zw));
    }
    color_3 = encode_sampled_texel_0(color_3, sprite_1.pad_0);
    if(((sprite_1.tint_0.a_0) > 0.0f))
    {
        var tint_1 : vec4<f32> = hsla_to_rgba_0(sprite_1.tint_0);
        var _S95 : vec3<f32> = mix(color_3.xyz, tint_1.xyz, vec3<f32>(tint_1.w));
        color_3.x = _S95.x;
        color_3.y = _S95.y;
        color_3.z = _S95.z;
    }
    if((sprite_1.grayscale_0) != u32(0))
    {
        var _S96 : vec3<f32> = vec3<f32>(dot(color_3.xyz, vec3<f32>(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f)));
        color_3.x = _S96.x;
        color_3.y = _S96.y;
        color_3.z = _S96.z;
    }
    var _S97 : pixelOutput_0 = pixelOutput_0( blend_color_0(color_3, sprite_1.opacity_0 * saturate(0.5f - shaped_quad_sdf_0(_S93.local_position_1, sprite_1.bounds_2, sprite_1.corner_radii_1, sprite_1.corner_shapes_1)) * content_mask_coverage_0(position_6.xy, sprite_1.content_mask_0.bounds_1, sprite_1.content_mask_0.corner_radii_0, sprite_1.content_mask_0.corner_shapes_0)) );
    return _S97;
}
