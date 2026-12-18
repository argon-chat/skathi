@binding(0) @group(1) var texels_0 : texture_2d<u32>;

struct WgpuGlobals_0
{
     viewport_size_0 : vec2<f32>,
     premultiplied_alpha_0 : u32,
     path_tile_base_0 : u32,
     path_curve_base_0 : u32,
     path_paint_base_0 : u32,
};

@binding(0) @group(0) var<uniform> globals_0 : WgpuGlobals_0;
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

struct Bounds_0
{
     origin_0 : vec2<f32>,
     size_0 : vec2<f32>,
};

fn read_bounds_0( base_0 : u32) -> Bounds_0
{
    var value_0 : Bounds_0;
    var _S5 : u32 = read_word_0(base_0);
    var _S6 : u32 = read_word_0(base_0 + u32(1));
    value_0.origin_0 = (bitcast<vec2<f32>>((vec2<u32>(_S5, _S6))));
    var _S7 : u32 = read_word_0(base_0 + u32(2));
    var _S8 : u32 = read_word_0(base_0 + u32(3));
    value_0.size_0 = (bitcast<vec2<f32>>((vec2<u32>(_S7, _S8))));
    return value_0;
}

struct Corners_0
{
     top_left_0 : f32,
     top_right_0 : f32,
     bottom_right_0 : f32,
     bottom_left_0 : f32,
};

fn read_corners_0( base_1 : u32) -> Corners_0
{
    var value_1 : Corners_0;
    var _S9 : u32 = read_word_0(base_1);
    value_1.top_left_0 = (bitcast<f32>((_S9)));
    var _S10 : u32 = read_word_0(base_1 + u32(1));
    value_1.top_right_0 = (bitcast<f32>((_S10)));
    var _S11 : u32 = read_word_0(base_1 + u32(2));
    value_1.bottom_right_0 = (bitcast<f32>((_S11)));
    var _S12 : u32 = read_word_0(base_1 + u32(3));
    value_1.bottom_left_0 = (bitcast<f32>((_S12)));
    return value_1;
}

struct CornerShapes_0
{
     top_left_1 : u32,
     top_right_1 : u32,
     bottom_right_1 : u32,
     bottom_left_1 : u32,
};

fn read_corner_shapes_0( base_2 : u32) -> CornerShapes_0
{
    var value_2 : CornerShapes_0;
    var _S13 : u32 = read_word_0(base_2);
    value_2.top_left_1 = _S13;
    var _S14 : u32 = read_word_0(base_2 + u32(1));
    value_2.top_right_1 = _S14;
    var _S15 : u32 = read_word_0(base_2 + u32(2));
    value_2.bottom_right_1 = _S15;
    var _S16 : u32 = read_word_0(base_2 + u32(3));
    value_2.bottom_left_1 = _S16;
    return value_2;
}

struct ContentMask_0
{
     bounds_0 : Bounds_0,
     corner_radii_0 : Corners_0,
     corner_shapes_0 : CornerShapes_0,
};

fn read_content_mask_0( base_3 : u32) -> ContentMask_0
{
    var value_3 : ContentMask_0;
    var _S17 : Bounds_0 = read_bounds_0(base_3);
    value_3.bounds_0 = _S17;
    var _S18 : Corners_0 = read_corners_0(base_3 + u32(4));
    value_3.corner_radii_0 = _S18;
    var _S19 : CornerShapes_0 = read_corner_shapes_0(base_3 + u32(8));
    value_3.corner_shapes_0 = _S19;
    return value_3;
}

struct Hsla_0
{
     h_0 : f32,
     s_0 : f32,
     l_0 : f32,
     a_0 : f32,
};

fn read_hsla_0( base_4 : u32) -> Hsla_0
{
    var value_4 : Hsla_0;
    var _S20 : u32 = read_word_0(base_4);
    value_4.h_0 = (bitcast<f32>((_S20)));
    var _S21 : u32 = read_word_0(base_4 + u32(1));
    value_4.s_0 = (bitcast<f32>((_S21)));
    var _S22 : u32 = read_word_0(base_4 + u32(2));
    value_4.l_0 = (bitcast<f32>((_S22)));
    var _S23 : u32 = read_word_0(base_4 + u32(3));
    value_4.a_0 = (bitcast<f32>((_S23)));
    return value_4;
}

struct TransformationMatrix_0
{
     rotation_scale_0 : array<vec2<f32>, i32(2)>,
     translation_0 : vec2<f32>,
};

fn read_transformation_matrix_0( base_5 : u32) -> TransformationMatrix_0
{
    var value_5 : TransformationMatrix_0;
    var _S24 : u32 = read_word_0(base_5);
    var _S25 : u32 = read_word_0(base_5 + u32(1));
    value_5.rotation_scale_0[i32(0)] = (bitcast<vec2<f32>>((vec2<u32>(_S24, _S25))));
    var _S26 : u32 = read_word_0(base_5 + u32(2));
    var _S27 : u32 = read_word_0(base_5 + u32(3));
    value_5.rotation_scale_0[i32(1)] = (bitcast<vec2<f32>>((vec2<u32>(_S26, _S27))));
    var _S28 : u32 = read_word_0(base_5 + u32(4));
    var _S29 : u32 = read_word_0(base_5 + u32(5));
    value_5.translation_0 = (bitcast<vec2<f32>>((vec2<u32>(_S28, _S29))));
    return value_5;
}

struct Underline_0
{
     order_0 : u32,
     pad_0 : u32,
     bounds_1 : Bounds_0,
     content_mask_0 : ContentMask_0,
     color_0 : Hsla_0,
     thickness_0 : f32,
     style_0 : u32,
     transformation_0 : TransformationMatrix_0,
};

fn read_underline_0( base_6 : u32) -> Underline_0
{
    var value_6 : Underline_0;
    var _S30 : u32 = read_word_0(base_6);
    value_6.order_0 = _S30;
    var _S31 : u32 = read_word_0(base_6 + u32(1));
    value_6.pad_0 = _S31;
    var _S32 : Bounds_0 = read_bounds_0(base_6 + u32(2));
    value_6.bounds_1 = _S32;
    var _S33 : ContentMask_0 = read_content_mask_0(base_6 + u32(6));
    value_6.content_mask_0 = _S33;
    var _S34 : Hsla_0 = read_hsla_0(base_6 + u32(18));
    value_6.color_0 = _S34;
    var _S35 : u32 = read_word_0(base_6 + u32(22));
    value_6.thickness_0 = (bitcast<f32>((_S35)));
    var _S36 : u32 = read_word_0(base_6 + u32(23));
    value_6.style_0 = _S36;
    var _S37 : TransformationMatrix_0 = read_transformation_matrix_0(base_6 + u32(24));
    value_6.transformation_0 = _S37;
    return value_6;
}

fn load_underline_0( index_1 : u32) -> Underline_0
{
    var _S38 : Underline_0 = read_underline_0(index_1 * u32(30));
    return _S38;
}

fn unit_vertex_0( vertex_id_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_1 & (u32(1)))), 0.5f * f32((vertex_id_1 & (u32(2)))));
}

fn transform_position_0( local_0 : vec2<f32>,  transform_0 : TransformationMatrix_0) -> vec2<f32>
{
    return vec2<f32>(dot(local_0, transform_0.rotation_scale_0[i32(0)]), dot(local_0, transform_0.rotation_scale_0[i32(1)])) + transform_0.translation_0;
}

fn device_position_0( position_0 : vec2<f32>) -> vec4<f32>
{
    return vec4<f32>(position_0 / globals_0.viewport_size_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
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
                    var _S39 : f32 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S39;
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

fn clip_distances_0( position_1 : vec2<f32>,  origin_1 : vec2<f32>,  size_1 : vec2<f32>) -> vec4<f32>
{
    var tl_0 : vec2<f32> = position_1 - origin_1;
    var br_0 : vec2<f32> = origin_1 + size_1 - position_1;
    return vec4<f32>(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

fn clip_distances_1( position_2 : vec2<f32>,  mask_0 : Bounds_0) -> vec4<f32>
{
    return clip_distances_0(position_2, mask_0.origin_0, mask_0.size_0);
}

struct UnderlineVarying_0
{
    @builtin(position) position_3 : vec4<f32>,
    @interpolate(flat) @location(0) underline_id_0 : u32,
    @location(1) local_position_0 : vec2<f32>,
    @interpolate(flat) @location(2) color_1 : vec4<f32>,
    @location(3) clip_distance_0 : vec4<f32>,
};

@vertex
fn underline_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> UnderlineVarying_0
{
    var _S40 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var index_2 : u32 = instance_index_1(_S40);
    var underline_0 : Underline_0 = load_underline_0(index_2);
    var output_0 : UnderlineVarying_0;
    output_0.underline_id_0 = index_2;
    var _S41 : vec2<f32> = unit_vertex_0(vertex_id_2) * underline_0.bounds_1.size_0 + underline_0.bounds_1.origin_0;
    output_0.local_position_0 = _S41;
    var position_4 : vec2<f32> = transform_position_0(_S41, underline_0.transformation_0);
    output_0.position_3 = device_position_0(position_4);
    output_0.color_1 = hsla_to_rgba_0(underline_0.color_0);
    output_0.clip_distance_0 = clip_distances_1(position_4, underline_0.content_mask_0.bounds_0);
    return output_0;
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

fn pick_corner_shape_0( center_to_point_1 : vec2<f32>,  shapes_0 : CornerShapes_0) -> u32
{
    var _S42 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S42 = shapes_0.top_left_1;
        }
        else
        {
            _S42 = shapes_0.bottom_left_1;
        }
        return _S42;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S42 = shapes_0.top_right_1;
    }
    else
    {
        _S42 = shapes_0.bottom_right_1;
    }
    return _S42;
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
    var _S43 : f32;
    if((x_1 <= 0.0f))
    {
        _S43 = 0.0f;
    }
    else
    {
        _S43 = exp2(e_0 * log2(x_1));
    }
    return _S43;
}

fn shaped_corner_piece_0( q_0 : vec2<f32>,  r_1 : f32,  word_1 : u32,  inset_0 : vec2<f32>) -> f32
{
    var code_0 : u32 = (word_1 & (u32(4095)));
    if(((((code_0 == u32(0)) | ((code_0 == u32(4095))))) | ((r_1 <= 0.0f))))
    {
        return -3.00000000549775576e+38f;
    }
    var h_2 : f32 = f32(code_0 - u32(1)) / 4094.0f;
    var convex_0 : bool = (h_2 >= 0.5f);
    var a_1 : vec2<f32> = vec2<f32>(r_1, 0.0f);
    var b_1 : vec2<f32> = vec2<f32>(0.0f, r_1);
    var _S44 : f32 = inset_0.x;
    var _S45 : f32 = inset_0.y;
    var start_0 : f32;
    var a_2 : vec2<f32>;
    var b_2 : vec2<f32>;
    if(((_S44 > 0.0f) | ((_S45 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S44 - _S45, - r_1, r_1);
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
        var b_3 : vec2<f32> = b_1 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S44);
        a_2 = a_1 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S45);
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    var _S46 : f32 = a_2.x;
    var _S47 : f32 = b_2.x;
    var _S48 : f32 = _S46 - _S47;
    var _S49 : f32 = b_2.y;
    var _S50 : f32 = a_2.y;
    var _S51 : f32 = _S49 - _S50;
    var axes_0 : vec2<f32> = vec2<f32>(_S48, _S51);
    if(((_S48 <= 0.0f) | ((_S51 <= 0.0f))))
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
        a_2 = (vec2<f32>(_S46, _S49) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - vec2<f32>(_S47, _S50)) / axes_0;
    }
    var _S52 : vec2<f32> = max(a_2, vec2<f32>(0.0f));
    var _S53 : f32 = _S52.x;
    var _S54 : f32 = _S52.y;
    var _S55 : f32 = max(_S53, _S54);
    if((_S55 <= 0.0f))
    {
        var _S56 : f32 = min(_S48, _S51);
        if(convex_0)
        {
            start_0 = - _S56;
        }
        else
        {
            start_0 = _S56;
        }
        return start_0;
    }
    var l_1 : f32 = _S55 * shape_pow_0(shape_pow_0(_S53 / _S55, n_0) + shape_pow_0(_S54 / _S55, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S57 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S53 / l_1, _S57), shape_pow_0(_S54 / l_1, _S57));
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

fn shaped_quad_sdf_0( pt_0 : vec2<f32>,  bounds_2 : Bounds_0,  corner_radii_2 : Corners_0,  shapes_1 : CornerShapes_0) -> f32
{
    var half_size_0 : vec2<f32> = bounds_2.size_0 / vec2<f32>(2.0f);
    var center_to_point_2 : vec2<f32> = pt_0 - (bounds_2.origin_0 + half_size_0);
    var corner_radius_1 : f32 = pick_corner_radius_0(center_to_point_2, corner_radii_2);
    var corner_to_point_0 : vec2<f32> = abs(center_to_point_2) - half_size_0;
    var word_2 : u32 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if(((word_2 & (u32(4095)))) == u32(0))
    {
        return quad_sdf_impl_0(corner_to_point_0 + vec2<f32>(corner_radius_1), corner_radius_1);
    }
    var inset_1 : vec2<f32> = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, corner_radius_1, word_2, inset_1));
}

fn content_mask_coverage_0( position_5 : vec2<f32>,  mask_1 : Bounds_0,  radii_0 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    if((((((((radii_0.top_left_0) == 0.0f) & (((radii_0.top_right_0) == 0.0f)))) & (((radii_0.bottom_right_0) == 0.0f)))) & (((radii_0.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_1, radii_0, shapes_2));
}

fn content_mask_coverage_1( position_6 : vec2<f32>,  mask_2 : ContentMask_0) -> f32
{
    return content_mask_coverage_0(position_6, mask_2.bounds_0, mask_2.corner_radii_0, mask_2.corner_shapes_0);
}

fn dot_coverage_0( along_0 : f32,  depth_0 : f32,  span_0 : f32,  w_0 : f32,  r0_0 : f32,  r1_0 : f32) -> f32
{
    var radius_0 : f32 = 0.5f * w_0;
    var _S58 : f32 = max(radius_0, r0_0);
    var _S59 : f32 = max(_S58, span_0 - max(radius_0, r1_0));
    var a_3 : f32 = _S58 - radius_0;
    var _S60 : f32 = max(0.0f, r1_0 - radius_0);
    var arc0_0 : f32 = 0.78539818525314331f * a_3;
    var arc1_0 : f32 = 0.78539818525314331f * _S60;
    var total_0 : f32 = arc0_0 + _S59 - _S58 + arc1_0;
    var _S61 : f32 = arc0_0 + along_0 - _S58;
    var s_2 : f32;
    if(((along_0 < _S58) & ((a_3 > 0.0f))))
    {
        s_2 = arc0_0 - a_3 * atan2(_S58 - along_0, max(0.0f, r0_0 - depth_0));
    }
    else
    {
        if(((along_0 > _S59) & ((_S60 > 0.0f))))
        {
            s_2 = total_0 - arc1_0 + _S60 * atan2(along_0 - _S59, max(0.0f, r1_0 - depth_0));
        }
        else
        {
            s_2 = _S61;
        }
    }
    var _S62 : bool = (total_0 <= w_0);
    if((((_S62 & ((a_3 == 0.0f)))) & ((_S60 == 0.0f))))
    {
        return saturate(radius_0 + 0.5f - distance(vec2<f32>(along_0, depth_0), vec2<f32>(span_0 * 0.5f, radius_0)));
    }
    var _S63 : f32 = max(1.0f, floor(total_0 / (2.0f * w_0) + 0.5f));
    var _S64 : f32 = max(9.9999997473787516e-06f, total_0 / _S63);
    var at_0 : f32;
    if(_S62)
    {
        at_0 = total_0 * 0.5f;
    }
    else
    {
        at_0 = clamp(floor(s_2 / _S64 + 0.5f), 0.0f, _S63) * _S64;
    }
    var _S65 : vec2<f32> = vec2<f32>(_S58 + at_0 - arc0_0, radius_0);
    var center_0 : vec2<f32>;
    if((at_0 < arc0_0))
    {
        var angle_0 : f32 = (arc0_0 - at_0) / max(a_3, 9.9999997473787516e-06f);
        center_0 = vec2<f32>(_S58 - a_3 * sin(angle_0), r0_0 - a_3 * cos(angle_0));
    }
    else
    {
        if((at_0 > (total_0 - arc1_0)))
        {
            var angle_1 : f32 = (at_0 - total_0 + arc1_0) / max(_S60, 9.9999997473787516e-06f);
            center_0 = vec2<f32>(_S59 + _S60 * sin(angle_1), r1_0 - _S60 * cos(angle_1));
        }
        else
        {
            center_0 = _S65;
        }
    }
    return saturate(radius_0 + 0.5f - distance(vec2<f32>(along_0, depth_0), center_0));
}

fn decoration_coverage_0( style_1 : u32,  pos_0 : vec2<f32>,  width_1 : f32,  t_0 : f32) -> f32
{
    if(style_1 == u32(2))
    {
        var _S66 : f32 = min(width_1, 3.0f * t_0);
        var _S67 : f32 = width_1 - _S66;
        var _S68 : f32 = max(0.0010000000474974513f, _S67 / max(1.0f, floor(_S67 / (5.0f * t_0) + 0.5f)));
        var _S69 : f32 = 0.5f * _S66;
        var x_2 : f32 = pos_0.x - _S69;
        return saturate(0.5f + _S69 - abs(x_2 - _S68 * floor(x_2 / _S68 + 0.5f)));
    }
    if(style_1 == u32(3))
    {
        return dot_coverage_0(pos_0.x, pos_0.y, width_1, t_0, 0.0f, 0.0f);
    }
    return saturate(0.5f + abs(pos_0.y - 1.5f * t_0) - 0.5f * t_0);
}

fn blend_color_0( color_2 : vec4<f32>,  coverage_0 : f32) -> vec4<f32>
{
    var _S70 : vec4<f32> = color_2;
    _S70[i32(3)] = _S70[i32(3)] * coverage_0;
    if((globals_0.premultiplied_alpha_0) != u32(0))
    {
        var _S71 : vec3<f32> = _S70.xyz * vec3<f32>(_S70.w);
        _S70.x = _S71.x;
        _S70.y = _S71.y;
        _S70.z = _S71.z;
    }
    return _S70;
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) underline_id_1 : u32,
    @location(1) local_position_1 : vec2<f32>,
    @interpolate(flat) @location(2) color_3 : vec4<f32>,
    @location(3) clip_distance_1 : vec4<f32>,
};

@fragment
fn underline_fragment( _S72 : pixelInput_0, @builtin(position) position_7 : vec4<f32>) -> pixelOutput_0
{
    if((any((((_S72.clip_distance_1) < vec4<f32>(0.0f))))))
    {
        var _S73 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f) );
        return _S73;
    }
    var underline_1 : Underline_0 = load_underline_0(_S72.underline_id_1);
    var mask_3 : f32 = content_mask_coverage_1(position_7.xy, underline_1.content_mask_0);
    var mask_4 : f32;
    if(((underline_1.style_0) >= u32(2)))
    {
        mask_4 = mask_3 * decoration_coverage_0(underline_1.style_0, _S72.local_position_1 - underline_1.bounds_1.origin_0, underline_1.bounds_1.size_0.x, underline_1.thickness_0);
    }
    else
    {
        mask_4 = mask_3;
    }
    if((underline_1.style_0) == u32(1))
    {
        var half_thickness_0 : f32 = underline_1.thickness_0 * 0.5f;
        var _S74 : f32 = underline_1.bounds_1.size_0.y;
        var st_0 : vec2<f32> = (_S72.local_position_1 - underline_1.bounds_1.origin_0) / vec2<f32>(_S74) - vec2<f32>(0.0f, 0.5f);
        var frequency_0 : f32 = 6.2831854820251465f * underline_1.thickness_0 / _S74;
        var amplitude_0 : f32 = underline_1.thickness_0 * 0.80000001192092896f / _S74;
        var _S75 : f32 = st_0.x * frequency_0;
        var dSine_0 : f32 = cos(_S75) * amplitude_0 * frequency_0;
        var distance_in_pixels_0 : f32 = (st_0.y - sin(_S75) * amplitude_0) / sqrt(1.0f + dSine_0 * dSine_0) * _S74;
        var _S76 : pixelOutput_0 = pixelOutput_0( blend_color_0(_S72.color_3, saturate(0.5f - max(- (distance_in_pixels_0 + half_thickness_0), distance_in_pixels_0 - half_thickness_0)) * mask_4) );
        return _S76;
    }
    else
    {
        var _S77 : pixelOutput_0 = pixelOutput_0( blend_color_0(_S72.color_3, mask_4) );
        return _S77;
    }
}
