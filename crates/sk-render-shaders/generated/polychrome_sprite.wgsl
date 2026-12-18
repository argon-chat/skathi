@binding(0) @group(1) var<storage, read> words_0 : array<u32>;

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
    return words_0[index_0];
}

struct AtlasTextureId_0
{
     index_1 : u32,
     kind_0 : u32,
};

fn read_atlas_texture_id_0( base_0 : u32) -> AtlasTextureId_0
{
    var value_0 : AtlasTextureId_0;
    value_0.index_1 = read_word_0(base_0);
    value_0.kind_0 = read_word_0(base_0 + u32(1));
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
    value_1.origin_0 = (bitcast<vec2<i32>>((vec2<u32>(read_word_0(base_1), read_word_0(base_1 + u32(1))))));
    value_1.size_0 = (bitcast<vec2<i32>>((vec2<u32>(read_word_0(base_1 + u32(2)), read_word_0(base_1 + u32(3))))));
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
    value_2.texture_id_0 = read_atlas_texture_id_0(base_2);
    value_2.tile_id_0 = read_word_0(base_2 + u32(2));
    value_2.padding_0 = read_word_0(base_2 + u32(3));
    value_2.bounds_0 = read_atlas_bounds_0(base_2 + u32(4));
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
    value_3.origin_1 = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_3), read_word_0(base_3 + u32(1))))));
    value_3.size_1 = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_3 + u32(2)), read_word_0(base_3 + u32(3))))));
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
    value_4.top_left_0 = (bitcast<f32>((read_word_0(base_4))));
    value_4.top_right_0 = (bitcast<f32>((read_word_0(base_4 + u32(1)))));
    value_4.bottom_right_0 = (bitcast<f32>((read_word_0(base_4 + u32(2)))));
    value_4.bottom_left_0 = (bitcast<f32>((read_word_0(base_4 + u32(3)))));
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
    value_5.top_left_1 = read_word_0(base_5);
    value_5.top_right_1 = read_word_0(base_5 + u32(1));
    value_5.bottom_right_1 = read_word_0(base_5 + u32(2));
    value_5.bottom_left_1 = read_word_0(base_5 + u32(3));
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
    value_6.bounds_1 = read_bounds_0(base_6);
    value_6.corner_radii_0 = read_corners_0(base_6 + u32(4));
    value_6.corner_shapes_0 = read_corner_shapes_0(base_6 + u32(8));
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
    value_7.rotation_scale_0[i32(0)] = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_7), read_word_0(base_7 + u32(1))))));
    value_7.rotation_scale_0[i32(1)] = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_7 + u32(2)), read_word_0(base_7 + u32(3))))));
    value_7.translation_0 = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_7 + u32(4)), read_word_0(base_7 + u32(5))))));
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
    value_8.h_0 = (bitcast<f32>((read_word_0(base_8))));
    value_8.s_0 = (bitcast<f32>((read_word_0(base_8 + u32(1)))));
    value_8.l_0 = (bitcast<f32>((read_word_0(base_8 + u32(2)))));
    value_8.a_0 = (bitcast<f32>((read_word_0(base_8 + u32(3)))));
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
    value_9.order_0 = read_word_0(base_9);
    value_9.pad_0 = read_word_0(base_9 + u32(1));
    value_9.tile_0 = read_atlas_tile_0(base_9 + u32(2));
    value_9.grayscale_0 = read_word_0(base_9 + u32(10));
    value_9.opacity_0 = (bitcast<f32>((read_word_0(base_9 + u32(11)))));
    value_9.bounds_2 = read_bounds_0(base_9 + u32(12));
    value_9.content_mask_0 = read_content_mask_0(base_9 + u32(16));
    value_9.corner_radii_1 = read_corners_0(base_9 + u32(28));
    value_9.transformation_0 = read_transformation_matrix_0(base_9 + u32(32));
    value_9.tint_0 = read_hsla_0(base_9 + u32(38));
    value_9.corner_shapes_1 = read_corner_shapes_0(base_9 + u32(42));
    return value_9;
}

fn load_polychrome_sprite_0( index_2 : u32) -> PolychromeSprite_0
{
    return read_polychrome_sprite_0(index_2 * u32(46));
}

fn unit_vertex_0( vertex_id_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_1 & (u32(1)))), 0.5f * f32((vertex_id_1 & (u32(2)))));
}

fn texture_size_0() -> vec2<f32>
{
    var width_0 : u32;
    var height_0 : u32;
    {var dim = textureDimensions((atlas_texture_0));((width_0)) = dim.x;((height_0)) = dim.y;};
    return vec2<f32>(f32(width_0), f32(height_0));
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
    var _S1 : vec2<f32> = vec2<f32>(tile_1.bounds_0.origin_0);
    var _S2 : vec2<f32> = vec2<f32>(0.5f);
    return vec4<f32>(_S1 + _S2, _S1 + vec2<f32>(tile_1.bounds_0.size_0) - _S2) / size_2.xyxy;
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
    var _S3 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var output_0 : ColorVarying_0;
    var _S4 : u32 = instance_index_1(_S3);
    output_0.sprite_id_0 = _S4;
    var sprite_0 : PolychromeSprite_0 = load_polychrome_sprite_0(_S4);
    var unit_0 : vec2<f32> = unit_vertex_0(vertex_id_2);
    var size_4 : vec2<f32> = vertex_atlas_size_0();
    var _S5 : vec2<f32> = sprite_0.bounds_2.origin_1 + unit_0 * sprite_0.bounds_2.size_1;
    output_0.local_position_0 = _S5;
    var position_4 : vec2<f32> = transform_position_0(_S5, sprite_0.transformation_0);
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
    var _S6 : f32 = 3.0f * t3_0;
    return vec4<f32>(0.5f) * vec4<f32>(- t_0 + 2.0f * t2_0 - t3_0, 2.0f - 5.0f * t2_0 + _S6, t_0 + 4.0f * t2_0 - _S6, - t2_0 + t3_0);
}

fn sample_surface_0( uv_0 : vec2<f32>,  tile_2 : AtlasTile_0,  mode_0 : u32) -> vec4<f32>
{
    var hi_0 : vec2<i32> = tile_2.bounds_0.origin_0 + tile_2.bounds_0.size_0 - vec2<i32>(i32(1));
    var pos_0 : vec2<f32> = uv_0 * texture_size_0();
    if(mode_0 == u32(4))
    {
        var _S7 : vec3<i32> = vec3<i32>(clamp(vec2<i32>(floor(pos_0)), tile_2.bounds_0.origin_0, hi_0), i32(0));
        return (textureLoad((atlas_texture_0), ((_S7)).xy, ((_S7)).z));
    }
    var pos_1 : vec2<f32> = pos_0 - vec2<f32>(0.5f);
    var _S8 : vec2<i32> = vec2<i32>(floor(pos_1));
    var t_1 : vec2<f32> = pos_1 - vec2<f32>(_S8);
    var _S9 : f32 = t_1.x;
    var _S10 : vec4<f32> = surface_weights_0(_S9, ((mode_0 & (u32(1)))) != u32(0));
    var _S11 : f32 = t_1.y;
    var _S12 : vec4<f32> = surface_weights_0(_S11, ((mode_0 & (u32(2)))) != u32(0));
    var _S13 : vec4<f32> = vec4<f32>(0.0f);
    var low_0 : vec4<f32> = vec4<f32>(65504.0f);
    var high_0 : vec4<f32> = vec4<f32>(-65504.0f);
    var y_0 : i32 = i32(0);
    var sum_0 : vec4<f32> = _S13;
    var bilinear_0 : vec4<f32> = _S13;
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
            var _S14 : vec3<i32> = vec3<i32>(clamp(_S8 + vec2<i32>(x_0 - i32(1), y_0 - i32(1)), tile_2.bounds_0.origin_0, hi_0), i32(0));
            var c_0 : vec4<f32> = (textureLoad((atlas_texture_0), ((_S14)).xy, ((_S14)).z));
            var _S15 : vec3<f32> = c_0.xyz;
            var _S16 : f32 = c_0.w;
            var associated_0 : vec4<f32> = vec4<f32>(_S15 * vec3<f32>(_S16), _S16);
            var sum_1 : vec4<f32> = sum_0 + associated_0 * vec4<f32>((_S10[x_0] * _S12[y_0]));
            if(((((((x_0 >= i32(1)) & ((x_0 <= i32(2))))) & ((y_0 >= i32(1))))) & ((y_0 <= i32(2)))))
            {
                var _S17 : f32;
                if(x_0 == i32(1))
                {
                    _S17 = 1.0f - _S9;
                }
                else
                {
                    _S17 = _S9;
                }
                var _S18 : f32;
                if(y_0 == i32(1))
                {
                    _S18 = 1.0f - _S11;
                }
                else
                {
                    _S18 = _S11;
                }
                var bilinear_2 : vec4<f32> = bilinear_1 + associated_0 * vec4<f32>((_S17 * _S18));
                low_0[i32(3)] = min(low_0.w, _S16);
                high_0[i32(3)] = max(high_0.w, _S16);
                if((_S16 > 0.0f))
                {
                    var _S19 : vec3<f32> = min(low_0.xyz, _S15);
                    low_0.x = _S19.x;
                    low_0.y = _S19.y;
                    low_0.z = _S19.z;
                    var _S20 : vec3<f32> = max(high_0.xyz, _S15);
                    high_0.x = _S20.x;
                    high_0.y = _S20.y;
                    high_0.z = _S20.z;
                }
                bilinear_1 = bilinear_2;
            }
            x_0 = x_0 + i32(1);
            sum_0 = sum_1;
        }
        y_0 = y_0 + i32(1);
        bilinear_0 = bilinear_1;
    }
    var _S21 : f32 = sum_0.w;
    var alpha_0 : f32 = clamp(_S21, low_0.w, high_0.w);
    if((alpha_0 <= 0.0f))
    {
        return _S13;
    }
    if((_S21 <= 0.0f))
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
    var _S22 : vec3<f32> = min(color_1.xyz, vec3<f32>((bitcast<f32>((headroom_0)))));
    var encoded_0 : vec3<f32>;
    if(((word_0 & (u32(3221225472)))) == u32(3221225472))
    {
        encoded_0 = vec3<f32>((vec3<i32>(sign((_S22))))) * linear_to_srgb_0(abs(_S22));
    }
    else
    {
        encoded_0 = linear_to_srgb_0(max(_S22, vec3<f32>(0.0f)));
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
                    var _S23 : f32 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S23;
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
    var _S24 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S24 = shapes_0.top_left_1;
        }
        else
        {
            _S24 = shapes_0.bottom_left_1;
        }
        return _S24;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S24 = shapes_0.top_right_1;
    }
    else
    {
        _S24 = shapes_0.bottom_right_1;
    }
    return _S24;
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
    var _S25 : f32;
    if((x_2 <= 0.0f))
    {
        _S25 = 0.0f;
    }
    else
    {
        _S25 = exp2(e_0 * log2(x_2));
    }
    return _S25;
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
    var _S26 : f32 = inset_0.x;
    var _S27 : f32 = inset_0.y;
    var start_0 : f32;
    var a_2 : vec2<f32>;
    var b_2 : vec2<f32>;
    if(((_S26 > 0.0f) | ((_S27 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S26 - _S27, - r_1, r_1);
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
        var b_3 : vec2<f32> = b_1 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S26);
        a_2 = a_1 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S27);
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    var _S28 : f32 = a_2.x;
    var _S29 : f32 = b_2.x;
    var _S30 : f32 = _S28 - _S29;
    var _S31 : f32 = b_2.y;
    var _S32 : f32 = a_2.y;
    var _S33 : f32 = _S31 - _S32;
    var axes_0 : vec2<f32> = vec2<f32>(_S30, _S33);
    if(((_S30 <= 0.0f) | ((_S33 <= 0.0f))))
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
        a_2 = (vec2<f32>(_S28, _S31) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - vec2<f32>(_S29, _S32)) / axes_0;
    }
    var _S34 : vec2<f32> = max(a_2, vec2<f32>(0.0f));
    var _S35 : f32 = _S34.x;
    var _S36 : f32 = _S34.y;
    var _S37 : f32 = max(_S35, _S36);
    if((_S37 <= 0.0f))
    {
        var _S38 : f32 = min(_S30, _S33);
        if(convex_0)
        {
            start_0 = - _S38;
        }
        else
        {
            start_0 = _S38;
        }
        return start_0;
    }
    var l_1 : f32 = _S37 * shape_pow_0(shape_pow_0(_S35 / _S37, n_0) + shape_pow_0(_S36 / _S37, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S39 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S35 / l_1, _S39), shape_pow_0(_S36 / l_1, _S39));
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
    var _S40 : vec4<f32> = color_2;
    _S40[i32(3)] = _S40[i32(3)] * coverage_0;
    if((globals_0.premultiplied_alpha_0) != u32(0))
    {
        var _S41 : vec3<f32> = _S40.xyz * vec3<f32>(_S40.w);
        _S40.x = _S41.x;
        _S40.y = _S41.y;
        _S40.z = _S41.z;
    }
    return _S40;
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
fn polychrome_sprite_fragment( _S42 : pixelInput_0, @builtin(position) position_6 : vec4<f32>) -> pixelOutput_0
{
    if((any((((_S42.clip_distance_1) < vec4<f32>(0.0f))))))
    {
        var _S43 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f) );
        return _S43;
    }
    var sprite_1 : PolychromeSprite_0 = load_polychrome_sprite_0(_S42.sprite_id_1);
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
        color_3 = sample_surface_0(_S42.tile_position_1, sprite_1.tile_0, mode_1);
    }
    else
    {
        color_3 = sample_atlas_0(atlas_texture_0, clamp(_S42.tile_position_1, _S42.tile_clamp_2.xy, _S42.tile_clamp_2.zw));
    }
    color_3 = encode_sampled_texel_0(color_3, sprite_1.pad_0);
    if(((sprite_1.tint_0.a_0) > 0.0f))
    {
        var tint_1 : vec4<f32> = hsla_to_rgba_0(sprite_1.tint_0);
        var _S44 : vec3<f32> = mix(color_3.xyz, tint_1.xyz, vec3<f32>(tint_1.w));
        color_3.x = _S44.x;
        color_3.y = _S44.y;
        color_3.z = _S44.z;
    }
    if((sprite_1.grayscale_0) != u32(0))
    {
        var _S45 : vec3<f32> = vec3<f32>(dot(color_3.xyz, vec3<f32>(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f)));
        color_3.x = _S45.x;
        color_3.y = _S45.y;
        color_3.z = _S45.z;
    }
    var _S46 : pixelOutput_0 = pixelOutput_0( blend_color_0(color_3, sprite_1.opacity_0 * saturate(0.5f - shaped_quad_sdf_0(_S42.local_position_1, sprite_1.bounds_2, sprite_1.corner_radii_1, sprite_1.corner_shapes_1)) * content_mask_coverage_0(position_6.xy, sprite_1.content_mask_0.bounds_1, sprite_1.content_mask_0.corner_radii_0, sprite_1.content_mask_0.corner_shapes_0)) );
    return _S46;
}
