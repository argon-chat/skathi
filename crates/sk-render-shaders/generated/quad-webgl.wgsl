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
fn unit_vertex_0( vertex_id_0 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_0 & (u32(1)))), 0.5f * f32((vertex_id_0 & (u32(2)))));
}

fn instance_index_0( instance_id_0 : u32,  first_instance_0 : u32) -> u32
{
    return instance_id_0;
}

struct VertexIndices_0
{
     vertex_id_1 : u32,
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

struct Background_0
{
     tag_0 : u32,
     color_space_0 : u32,
     solid_0 : Hsla_0,
     gradient_angle_or_pattern_height_0 : f32,
     stop_base_0 : u32,
     stop_count_0 : u32,
     flags_0 : u32,
     params_0 : array<f32, i32(4)>,
     tile_0 : array<f32, i32(4)>,
};

fn read_background_0( base_5 : u32) -> Background_0
{
    var value_5 : Background_0;
    var _S24 : u32 = read_word_0(base_5);
    value_5.tag_0 = _S24;
    var _S25 : u32 = read_word_0(base_5 + u32(1));
    value_5.color_space_0 = _S25;
    var _S26 : Hsla_0 = read_hsla_0(base_5 + u32(2));
    value_5.solid_0 = _S26;
    var _S27 : u32 = read_word_0(base_5 + u32(6));
    value_5.gradient_angle_or_pattern_height_0 = (bitcast<f32>((_S27)));
    value_5.stop_base_0 = base_5 + u32(7);
    var _S28 : u32 = read_word_0(base_5 + u32(47));
    value_5.stop_count_0 = _S28;
    var _S29 : u32 = read_word_0(base_5 + u32(48));
    value_5.flags_0 = _S29;
    var _S30 : u32 = read_word_0(base_5 + u32(49));
    value_5.params_0[i32(0)] = (bitcast<f32>((_S30)));
    var _S31 : u32 = read_word_0(base_5 + u32(50));
    value_5.params_0[i32(1)] = (bitcast<f32>((_S31)));
    var _S32 : u32 = read_word_0(base_5 + u32(51));
    value_5.params_0[i32(2)] = (bitcast<f32>((_S32)));
    var _S33 : u32 = read_word_0(base_5 + u32(52));
    value_5.params_0[i32(3)] = (bitcast<f32>((_S33)));
    var _S34 : u32 = read_word_0(base_5 + u32(53));
    value_5.tile_0[i32(0)] = (bitcast<f32>((_S34)));
    var _S35 : u32 = read_word_0(base_5 + u32(54));
    value_5.tile_0[i32(1)] = (bitcast<f32>((_S35)));
    var _S36 : u32 = read_word_0(base_5 + u32(55));
    value_5.tile_0[i32(2)] = (bitcast<f32>((_S36)));
    var _S37 : u32 = read_word_0(base_5 + u32(56));
    value_5.tile_0[i32(3)] = (bitcast<f32>((_S37)));
    return value_5;
}

struct Edges_0
{
     top_0 : f32,
     right_0 : f32,
     bottom_0 : f32,
     left_0 : f32,
};

fn read_edges_0( base_6 : u32) -> Edges_0
{
    var value_6 : Edges_0;
    var _S38 : u32 = read_word_0(base_6);
    value_6.top_0 = (bitcast<f32>((_S38)));
    var _S39 : u32 = read_word_0(base_6 + u32(1));
    value_6.right_0 = (bitcast<f32>((_S39)));
    var _S40 : u32 = read_word_0(base_6 + u32(2));
    value_6.bottom_0 = (bitcast<f32>((_S40)));
    var _S41 : u32 = read_word_0(base_6 + u32(3));
    value_6.left_0 = (bitcast<f32>((_S41)));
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
    var _S42 : u32 = read_word_0(base_7);
    var _S43 : u32 = read_word_0(base_7 + u32(1));
    value_7.rotation_scale_0[i32(0)] = (bitcast<vec2<f32>>((vec2<u32>(_S42, _S43))));
    var _S44 : u32 = read_word_0(base_7 + u32(2));
    var _S45 : u32 = read_word_0(base_7 + u32(3));
    value_7.rotation_scale_0[i32(1)] = (bitcast<vec2<f32>>((vec2<u32>(_S44, _S45))));
    var _S46 : u32 = read_word_0(base_7 + u32(4));
    var _S47 : u32 = read_word_0(base_7 + u32(5));
    value_7.translation_0 = (bitcast<vec2<f32>>((vec2<u32>(_S46, _S47))));
    return value_7;
}

struct Quad_0
{
     order_0 : u32,
     border_style_0 : u32,
     bounds_1 : Bounds_0,
     content_mask_0 : ContentMask_0,
     background_0 : Background_0,
     border_color_0 : Hsla_0,
     corner_radii_1 : Corners_0,
     border_widths_0 : Edges_0,
     transformation_0 : TransformationMatrix_0,
     corner_shapes_1 : CornerShapes_0,
};

fn read_quad_0( base_8 : u32) -> Quad_0
{
    var value_8 : Quad_0;
    var _S48 : u32 = read_word_0(base_8);
    value_8.order_0 = _S48;
    var _S49 : u32 = read_word_0(base_8 + u32(1));
    value_8.border_style_0 = _S49;
    var _S50 : Bounds_0 = read_bounds_0(base_8 + u32(2));
    value_8.bounds_1 = _S50;
    var _S51 : ContentMask_0 = read_content_mask_0(base_8 + u32(6));
    value_8.content_mask_0 = _S51;
    var _S52 : Background_0 = read_background_0(base_8 + u32(18));
    value_8.background_0 = _S52;
    var _S53 : Hsla_0 = read_hsla_0(base_8 + u32(75));
    value_8.border_color_0 = _S53;
    var _S54 : Corners_0 = read_corners_0(base_8 + u32(79));
    value_8.corner_radii_1 = _S54;
    var _S55 : Edges_0 = read_edges_0(base_8 + u32(83));
    value_8.border_widths_0 = _S55;
    var _S56 : TransformationMatrix_0 = read_transformation_matrix_0(base_8 + u32(87));
    value_8.transformation_0 = _S56;
    var _S57 : CornerShapes_0 = read_corner_shapes_0(base_8 + u32(93));
    value_8.corner_shapes_1 = _S57;
    return value_8;
}

fn load_quad_0( index_1 : u32) -> Quad_0
{
    var _S58 : Quad_0 = read_quad_0(index_1 * u32(97));
    return _S58;
}

fn is_plain_rect_0( quad_0 : Quad_0) -> bool
{
    return (((((((((((((((quad_0.border_widths_0.top_0) == 0.0f) & (((quad_0.border_widths_0.left_0) == 0.0f)))) & (((quad_0.border_widths_0.right_0) == 0.0f)))) & (((quad_0.border_widths_0.bottom_0) == 0.0f)))) & (((quad_0.corner_radii_1.top_left_0) == 0.0f)))) & (((quad_0.corner_radii_1.top_right_0) == 0.0f)))) & (((quad_0.corner_radii_1.bottom_left_0) == 0.0f)))) & (((quad_0.corner_radii_1.bottom_right_0) == 0.0f)));
}

fn is_off_grid_0( transformation_1 : TransformationMatrix_0) -> bool
{
    return ((((any(((transformation_1.rotation_scale_0[i32(0)]) != vec2<f32>(1.0f, 0.0f)))) | ((any(((transformation_1.rotation_scale_0[i32(1)]) != vec2<f32>(0.0f, 1.0f))))))) | ((any(((transformation_1.translation_0) != (round(transformation_1.translation_0)))))));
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
                    var _S59 : f32 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S59;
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

struct QuadVarying_0
{
    @builtin(position) position_3 : vec4<f32>,
    @interpolate(flat) @location(0) quad_id_0 : u32,
    @location(1) local_position_0 : vec2<f32>,
    @interpolate(flat) @location(2) border_color_1 : vec4<f32>,
    @interpolate(flat) @location(3) background_solid_0 : vec4<f32>,
    @location(4) clip_distance_0 : vec4<f32>,
};

@vertex
fn quad_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> QuadVarying_0
{
    var _S60 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var unit_0 : vec2<f32> = unit_vertex_0(vertex_id_2);
    var quad_id_1 : u32 = instance_index_1(_S60);
    var quad_1 : Quad_0 = load_quad_0(quad_id_1);
    var bounds_2 : Bounds_0 = quad_1.bounds_1;
    if(((is_plain_rect_0(quad_1)) & ((is_off_grid_0(quad_1.transformation_0)))))
    {
        bounds_2.origin_0 = bounds_2.origin_0 - vec2<f32>(1.0f);
        bounds_2.size_0 = bounds_2.size_0 + vec2<f32>(2.0f);
    }
    var output_0 : QuadVarying_0;
    output_0.quad_id_0 = quad_id_1;
    var _S61 : vec2<f32> = unit_0 * bounds_2.size_0 + bounds_2.origin_0;
    output_0.local_position_0 = _S61;
    var position_4 : vec2<f32> = transform_position_0(_S61, quad_1.transformation_0);
    output_0.position_3 = device_position_0(position_4);
    output_0.border_color_1 = hsla_to_rgba_0(quad_1.border_color_0);
    output_0.background_solid_0 = hsla_to_rgba_0(quad_1.background_0.solid_0);
    output_0.clip_distance_0 = clip_distances_1(position_4, quad_1.content_mask_0.bounds_0);
    return output_0;
}

fn gradient_corner_angle_0( corner_0 : u32,  size_2 : vec2<f32>) -> f32
{
    var a_1 : f32 = degrees(atan2(size_2.x, size_2.y));
    if(corner_0 == u32(0))
    {
        return a_1;
    }
    if(corner_0 == u32(1))
    {
        return 180.0f - a_1;
    }
    if(corner_0 == u32(2))
    {
        return 180.0f + a_1;
    }
    return 360.0f - a_1;
}

fn gradient_center_0( background_1 : Background_0,  box_0 : Bounds_0) -> vec2<f32>
{
    var c_1 : vec2<f32> = vec2<f32>(background_1.params_0[i32(0)], background_1.params_0[i32(1)]);
    var _S62 : vec2<f32>;
    if((((background_1.flags_0) & (u32(32)))) != u32(0))
    {
        _S62 = c_1;
    }
    else
    {
        _S62 = c_1 * box_0.size_0;
    }
    return box_0.origin_0 + _S62;
}

fn radial_radii_0( background_2 : Background_0,  center_0 : vec2<f32>,  bounds_3 : Bounds_0) -> vec2<f32>
{
    var corner_1 : vec2<f32>;
    if(((background_2.params_0[i32(2)]) >= 0.0f))
    {
        var r_1 : vec2<f32> = vec2<f32>(background_2.params_0[i32(2)], background_2.params_0[i32(3)]);
        if((((background_2.flags_0) & (u32(64)))) != u32(0))
        {
            corner_1 = r_1;
        }
        else
        {
            corner_1 = r_1 * bounds_3.size_0;
        }
        return corner_1;
    }
    var keyword_0 : u32 = u32(- background_2.params_0[i32(2)] + 0.5f);
    var ellipse_0 : bool = ((background_2.params_0[i32(3)]) > 0.5f);
    var to_start_0 : vec2<f32> = abs(center_0 - bounds_3.origin_0);
    var to_end_0 : vec2<f32> = abs(bounds_3.origin_0 + bounds_3.size_0 - center_0);
    var _S63 : vec2<f32> = min(to_start_0, to_end_0);
    var _S64 : vec2<f32> = max(to_start_0, to_end_0);
    if(keyword_0 == u32(1))
    {
        if(ellipse_0)
        {
            corner_1 = _S63;
        }
        else
        {
            corner_1 = vec2<f32>(min(_S63.x, _S63.y));
        }
        return corner_1;
    }
    if(keyword_0 == u32(2))
    {
        if(ellipse_0)
        {
            corner_1 = _S64;
        }
        else
        {
            corner_1 = vec2<f32>(max(_S64.x, _S64.y));
        }
        return corner_1;
    }
    var _S65 : bool = keyword_0 == u32(3);
    if(_S65)
    {
        corner_1 = _S63;
    }
    else
    {
        corner_1 = _S64;
    }
    if(!ellipse_0)
    {
        return vec2<f32>(length(corner_1));
    }
    var _S66 : vec2<f32>;
    if(_S65)
    {
        _S66 = _S63;
    }
    else
    {
        _S66 = _S64;
    }
    var _S67 : vec2<f32> = max(_S66, vec2<f32>(9.99999997475242708e-07f));
    return _S67 * vec2<f32>(sqrt(dot(corner_1 / _S67, corner_1 / _S67)));
}

struct LinearColorStop_0
{
     color_0 : Hsla_0,
     percentage_0 : f32,
};

fn read_linear_color_stop_0( base_9 : u32) -> LinearColorStop_0
{
    var value_9 : LinearColorStop_0;
    var _S68 : Hsla_0 = read_hsla_0(base_9);
    value_9.color_0 = _S68;
    var _S69 : u32 = read_word_0(base_9 + u32(4));
    value_9.percentage_0 = (bitcast<f32>((_S69)));
    return value_9;
}

fn gradient_stop_0( background_3 : Background_0,  index_2 : u32) -> LinearColorStop_0
{
    var _S70 : LinearColorStop_0 = read_linear_color_stop_0(background_3.stop_base_0 + index_2 * u32(5));
    return _S70;
}

fn load_gradient_stop_0( paint_id_0 : u32,  background_4 : Background_0,  index_3 : u32) -> LinearColorStop_0
{
    var _S71 : LinearColorStop_0 = gradient_stop_0(background_4, index_3);
    return _S71;
}

fn gradient_stop_position_0( paint_id_1 : u32,  background_5 : Background_0,  i_0 : u32,  line_length_0 : f32) -> f32
{
    var _S72 : LinearColorStop_0 = load_gradient_stop_0(paint_id_1, background_5, i_0);
    var p_0 : f32;
    if((((background_5.flags_0) & (((u32(1) << ((u32(16) + i_0))))))) != u32(0))
    {
        if((line_length_0 > 9.99999997475242708e-07f))
        {
            p_0 = _S72.percentage_0 / line_length_0;
        }
        else
        {
            p_0 = 0.0f;
        }
    }
    else
    {
        if((((background_5.flags_0) & (((u32(1) << ((u32(24) + i_0))))))) != u32(0))
        {
            var bits_0 : u32 = (bitcast<u32>((_S72.percentage_0)));
            var px_0 : f32 = (unpack2x16float((bits_0)).x);
            var _S73 : f32 = (unpack2x16float(((bits_0 >> (u32(16))))).x);
            if((line_length_0 > 9.99999997475242708e-07f))
            {
                p_0 = px_0 / line_length_0;
            }
            else
            {
                p_0 = 0.0f;
            }
            p_0 = _S73 + p_0;
        }
        else
        {
            p_0 = _S72.percentage_0;
        }
    }
    return p_0;
}

fn srgb_to_linear_0( color_1 : vec3<f32>) -> vec3<f32>
{
    return mix(color_1 / vec3<f32>(12.920000076293945f), pow((color_1 + vec3<f32>(0.054999999701976776f)) / vec3<f32>(1.0549999475479126f), vec3<f32>(2.4000000953674316f)), step(vec3<f32>(0.040449999272823334f), color_1));
}

fn srgb_to_oklab_0( color_2 : vec4<f32>) -> vec4<f32>
{
    var _S74 : vec4<f32> = vec4<f32>(srgb_to_linear_0(color_2.xyz), color_2.w);
    var _S75 : f32 = _S74.x;
    var _S76 : f32 = _S74.y;
    var _S77 : f32 = _S74.z;
    var l_1 : f32 = pow(0.41222146153450012f * _S75 + 0.53633254766464233f * _S76 + 0.051445994526147842f * _S77, 0.3333333432674408f);
    var m_1 : f32 = pow(0.21190349757671356f * _S75 + 0.68069952726364136f * _S76 + 0.10739696025848389f * _S77, 0.3333333432674408f);
    var s_1 : f32 = pow(0.088302463293075562f * _S75 + 0.28171885013580322f * _S76 + 0.6299787163734436f * _S77, 0.3333333432674408f);
    return vec4<f32>(0.21045425534248352f * l_1 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_1, 1.9779984951019287f * l_1 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_1, 0.025904037058353424f * l_1 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_1, _S74.w);
}

fn gradient_stop_color_0( paint_id_2 : u32,  background_6 : Background_0,  i_1 : u32) -> vec4<f32>
{
    var _S78 : LinearColorStop_0 = load_gradient_stop_0(paint_id_2, background_6, i_1);
    if(((background_6.color_space_0) >= u32(2)))
    {
        return vec4<f32>(_S78.color_0.h_0, _S78.color_0.s_0, _S78.color_0.l_0, _S78.color_0.a_0);
    }
    var c_2 : vec4<f32> = hsla_to_rgba_0(_S78.color_0);
    var c_3 : vec4<f32>;
    if((background_6.color_space_0) == u32(1))
    {
        c_3 = srgb_to_oklab_0(c_2);
    }
    else
    {
        c_3 = c_2;
    }
    return c_3;
}

fn css_borrow_0( a_2 : f32,  b_1 : f32) -> f32
{
    if((a_2 > -9.99999998050644787e+18f))
    {
        return a_2;
    }
    if((b_1 > -9.99999998050644787e+18f))
    {
        return b_1;
    }
    return 0.0f;
}

fn css_from_ok_0( lab_0 : vec3<f32>) -> vec3<f32>
{
    var v_0 : vec3<f32> = vec3<f32>(lab_0.x) + vec3<f32>(lab_0.y) * vec3<f32>(0.39633777737617493f, -0.10556135326623917f, -0.089484177529811859f) + vec3<f32>(lab_0.z) * vec3<f32>(0.21580375730991364f, -0.063854172825813293f, -1.2914855480194092f);
    var lms_0 : vec3<f32> = v_0 * v_0 * v_0;
    return vec3<f32>(dot(lms_0, vec3<f32>(4.0767416954040527f, -3.3077116012573242f, 0.23096993565559387f)), dot(lms_0, vec3<f32>(-1.2684379816055298f, 2.6097574234008789f, -0.34131941199302673f)), dot(lms_0, vec3<f32>(-0.0041960901580750942f, -0.70341861248016357f, 1.7076146602630615f)));
}

fn css_lab_inverse_0( v_1 : f32) -> f32
{
    if((v_1 > 0.20689655840396881f))
    {
        return v_1 * v_1 * v_1;
    }
    return (116.0f * v_1 - 16.0f) * 0.0011070565087720752f;
}

fn css_to_ok_0( rgb_0 : vec3<f32>) -> vec3<f32>
{
    var lms_1 : vec3<f32> = vec3<f32>(dot(rgb_0, vec3<f32>(0.41222146153450012f, 0.53633254766464233f, 0.051445990800857544f)), dot(rgb_0, vec3<f32>(0.21190349757671356f, 0.68069952726364136f, 0.10739696025848389f)), dot(rgb_0, vec3<f32>(0.088302463293075562f, 0.28171885013580322f, 0.6299787163734436f)));
    var v_2 : vec3<f32> = vec3<f32>((vec3<i32>(sign((lms_1))))) * pow(abs(lms_1), vec3<f32>(0.3333333432674408f));
    return vec3<f32>(dot(v_2, vec3<f32>(0.21045425534248352f, 0.79361778497695923f, -0.0040720500983297825f)), dot(v_2, vec3<f32>(1.9779984951019287f, -2.4285922050476074f, 0.45059370994567871f)), dot(v_2, vec3<f32>(0.025904040783643723f, 0.7827717661857605f, -0.80867576599121094f)));
}

fn css_gamut_0( rgb_1 : vec3<f32>) -> vec3<f32>
{
    var clipped_0 : vec3<f32> = saturate(rgb_1);
    if((all((rgb_1 == clipped_0))))
    {
        return clipped_0;
    }
    var lab_1 : vec3<f32> = css_to_ok_0(rgb_1);
    var _S79 : f32 = lab_1.x;
    if((_S79 >= 1.0f))
    {
        return vec3<f32>(1.0f);
    }
    if((_S79 <= 0.0f))
    {
        return vec3<f32>(0.0f);
    }
    if(((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f))
    {
        return clipped_0;
    }
    var _S80 : vec2<f32> = lab_1.yz;
    var hi_0 : f32 = length(_S80);
    var _S81 : vec2<f32> = _S80 / vec2<f32>(max(hi_0, 9.99999993922529029e-09f));
    var hi_1 : f32 = hi_0;
    var lo_0 : f32 = 0.0f;
    var inside_0 : bool = true;
    var clipped_1 : vec3<f32> = clipped_0;
    var j_0 : u32 = u32(0);
    loop
    {
        if((j_0 < u32(32)))
        {
        }
        else
        {
            break;
        }
        if(((hi_1 - lo_0) <= 9.9999997473787516e-05f))
        {
            break;
        }
        var mid_0 : f32 = (lo_0 + hi_1) * 0.5f;
        var candidate_0 : vec3<f32> = vec3<f32>(_S79, _S81 * vec2<f32>(mid_0));
        var test_rgb_0 : vec3<f32> = css_from_ok_0(candidate_0);
        var _S82 : vec3<f32> = saturate(test_rgb_0);
        if((inside_0 & ((all((test_rgb_0 == _S82))))))
        {
            lo_0 = mid_0;
            j_0 = j_0 + u32(1);
            continue;
        }
        var delta_0 : f32 = distance(css_to_ok_0(_S82), candidate_0);
        var hi_2 : f32;
        var lo_1 : f32;
        var inside_1 : bool;
        if((delta_0 < 0.019999999552965164f))
        {
            if(((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f))
            {
                clipped_1 = _S82;
                break;
            }
            hi_2 = hi_1;
            lo_1 = mid_0;
            inside_1 = false;
        }
        else
        {
            hi_2 = mid_0;
            lo_1 = lo_0;
            inside_1 = inside_0;
        }
        hi_1 = hi_2;
        lo_0 = lo_1;
        inside_0 = inside_1;
        clipped_1 = _S82;
        j_0 = j_0 + u32(1);
    }
    return clipped_1;
}

fn linear_to_srgb_0( color_3 : vec3<f32>) -> vec3<f32>
{
    return mix(color_3 * vec3<f32>(12.920000076293945f), vec3<f32>(1.0549999475479126f) * pow(abs(color_3), vec3<f32>(0.4166666567325592f)) - vec3<f32>(0.054999999701976776f), step(vec3<f32>(0.0031308000907301903f), color_3));
}

fn css_rgb_0( value_10 : vec3<f32>,  space_0 : u32) -> vec3<f32>
{
    if((space_0 >= u32(8)))
    {
        var _S83 : vec3<f32> = vec3<f32>(1.0f);
        var hue_0 : vec3<f32> = saturate(abs(fract(vec3<f32>((value_10.z / 360.0f)) + vec3<f32>(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * vec3<f32>(6.0f) - vec3<f32>(3.0f)) - _S83);
        var x_1 : f32 = 0.0099999997764825821f * value_10.x;
        var y_0 : f32 = 0.0099999997764825821f * value_10.y;
        if(space_0 == u32(8))
        {
            return vec3<f32>(y_0) + (hue_0 * vec3<f32>(2.0f) - _S83) * vec3<f32>((x_1 * min(y_0, 1.0f - y_0)));
        }
        var _S84 : f32 = x_1 + y_0;
        if((_S84 >= 1.0f))
        {
            return vec3<f32>((x_1 / _S84));
        }
        return hue_0 * vec3<f32>((1.0f - x_1 - y_0)) + vec3<f32>(x_1);
    }
    var v_3 : vec3<f32>;
    if((space_0 >= u32(6)))
    {
        var h_2 : f32 = value_10.z * 0.01745329238474369f;
        var _S85 : f32 = value_10.y;
        v_3 = vec3<f32>(value_10.x, _S85 * cos(h_2), _S85 * sin(h_2));
    }
    else
    {
        v_3 = value_10;
    }
    var rgb_2 : vec3<f32>;
    if(space_0 == u32(2))
    {
        rgb_2 = vec3<f32>((vec3<i32>(sign((v_3))))) * srgb_to_linear_0(abs(v_3));
    }
    else
    {
        if(((space_0 == u32(4)) | ((space_0 == u32(6)))))
        {
            rgb_2 = css_from_ok_0(v_3);
        }
        else
        {
            if(((space_0 == u32(5)) | ((space_0 == u32(7)))))
            {
                var fy_0 : f32 = (v_3.x + 16.0f) / 116.0f;
                var xyz_0 : vec3<f32> = vec3<f32>(css_lab_inverse_0(fy_0 + v_3.y / 500.0f) * 0.96429568529129028f, css_lab_inverse_0(fy_0), css_lab_inverse_0(fy_0 - v_3.z / 200.0f) * 0.82510459423065186f);
                rgb_2 = vec3<f32>(dot(xyz_0, vec3<f32>(3.1341359615325928f, -1.6173859834671021f, -0.49066221714019775f)), dot(xyz_0, vec3<f32>(-0.97879546880722046f, 1.9162544012069702f, 0.033442869782447815f)), dot(xyz_0, vec3<f32>(0.071955390274524689f, -0.22897675633430481f, 1.4053860902786255f)));
            }
            else
            {
                rgb_2 = v_3;
            }
        }
    }
    return linear_to_srgb_0(css_gamut_0(rgb_2));
}

fn css_pair_0( left_1 : vec4<f32>,  right_1 : vec4<f32>,  t_0 : f32,  space_1 : u32,  method_0 : u32) -> vec4<f32>
{
    var _S86 : f32 = left_1.x;
    var _S87 : f32 = right_1.x;
    var _S88 : f32 = css_borrow_0(_S86, _S87);
    var _S89 : f32 = left_1.y;
    var _S90 : f32 = right_1.y;
    var _S91 : f32 = css_borrow_0(_S89, _S90);
    var _S92 : f32 = left_1.z;
    var _S93 : f32 = right_1.z;
    var _S94 : f32 = css_borrow_0(_S92, _S93);
    var _S95 : f32 = left_1.w;
    var _S96 : f32 = right_1.w;
    var _S97 : f32 = css_borrow_0(_S95, _S96);
    var _S98 : f32 = css_borrow_0(_S87, _S86);
    var _S99 : f32 = css_borrow_0(_S90, _S89);
    var _S100 : f32 = css_borrow_0(_S93, _S92);
    var _S101 : f32 = css_borrow_0(_S96, _S95);
    var alpha_0 : f32 = mix(_S97, _S101, t_0);
    if((alpha_0 <= 0.0f))
    {
        return vec4<f32>(0.0f);
    }
    var v_4 : vec3<f32> = mix(vec3<f32>(_S88, _S91, _S94) * vec3<f32>(_S97), vec3<f32>(_S98, _S99, _S100) * vec3<f32>(_S101), vec3<f32>(t_0)) / vec3<f32>(alpha_0);
    if(((space_1 >= u32(6)) & ((((_S92 > -9.99999998050644787e+18f) | ((_S93 > -9.99999998050644787e+18f)))))))
    {
        var d_0 : f32 = _S100 - _S94;
        var _S102 : bool = method_0 == u32(0);
        var _S103 : bool = method_0 == u32(1);
        var _S104 : bool = (d_0 > 0.0f);
        var d_1 : f32;
        if((((((_S102 & ((d_0 > 180.0f)))) | (((((_S103 & (_S104))) & ((d_0 < 180.0f))))))) | ((((method_0 == u32(3)) & (_S104))))))
        {
            d_1 = d_0 - 360.0f;
        }
        else
        {
            if((((((_S102 & ((d_0 < -180.0f)))) | (((((_S103 & ((d_0 > -180.0f)))) & ((d_0 <= 0.0f))))))) | ((((method_0 == u32(2)) & ((d_0 < 0.0f)))))))
            {
                d_1 = d_0 + 360.0f;
            }
            else
            {
                d_1 = d_0;
            }
        }
        v_4[i32(2)] = _S94 + t_0 * d_1;
    }
    if((space_1 >= u32(2)))
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return vec4<f32>(v_4, alpha_0);
}

fn oklab_to_srgb_0( color_4 : vec4<f32>) -> vec4<f32>
{
    var _S105 : f32 = color_4.x;
    var _S106 : f32 = color_4.y;
    var _S107 : f32 = color_4.z;
    var l_2 : f32 = _S105 + 0.39633777737617493f * _S106 + 0.21580375730991364f * _S107;
    var m_2 : f32 = _S105 - 0.10556134581565857f * _S106 - 0.063854172825813293f * _S107;
    var s_2 : f32 = _S105 - 0.089484177529811859f * _S106 - 1.2914855480194092f * _S107;
    var l_3 : f32 = l_2 * l_2 * l_2;
    var m_3 : f32 = m_2 * m_2 * m_2;
    var s_3 : f32 = s_2 * s_2 * s_2;
    return vec4<f32>(linear_to_srgb_0(vec3<f32>(4.0767416954040527f * l_3 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_3, -1.2684379816055298f * l_3 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_3, -0.0041960864327847958f * l_3 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_3)), color_4.w);
}

fn gradient_ramp_0( paint_id_3 : u32,  background_7 : Background_0,  t_1 : f32,  line_length_1 : f32) -> vec4<f32>
{
    var _S108 : u32 = min(background_7.stop_count_0, u32(8));
    if(_S108 == u32(0))
    {
        return vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f);
    }
    var first_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, u32(0), line_length_1);
    var _S109 : f32;
    if((((background_7.flags_0) & (u32(1)))) != u32(0))
    {
        var last_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, _S108 - u32(1), line_length_1);
        var span_0 : f32 = last_0 - first_0;
        if((span_0 > 9.99999997475242708e-07f))
        {
            _S109 = first_0 + fract((t_1 - first_0) / span_0) * span_0;
        }
        else
        {
            _S109 = t_1;
        }
    }
    else
    {
        _S109 = t_1;
    }
    var _S110 : u32 = min(u32(1), _S108 - u32(1));
    var prev_0 : f32;
    var local_1 : f32;
    var local_2 : f32;
    var start_0 : u32;
    var low_0 : u32;
    var high_0 : u32;
    if((((background_7.flags_0) & (u32(16384)))) != u32(0))
    {
        start_0 = u32(0);
        prev_0 = first_0;
        low_0 = u32(0);
        high_0 = _S110;
        local_1 = 0.0f;
        var j_1 : u32 = u32(1);
        loop
        {
            if((j_1 < u32(8)))
            {
            }
            else
            {
                local_2 = local_1;
                break;
            }
            if((j_1 >= _S108))
            {
                local_2 = local_1;
                break;
            }
            var _S111 : LinearColorStop_0 = load_gradient_stop_0(paint_id_3, background_7, j_1);
            if(((_S111.color_0.h_0) < -1.50000003006131601e+20f))
            {
                local_2 = local_1;
                var _S112 : u32 = j_1 + u32(1);
                local_1 = local_2;
                j_1 = _S112;
                continue;
            }
            var end_pos_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, j_1, line_length_1);
            var _S113 : f32 = _S109 + 9.99999997475242708e-07f;
            if((_S113 >= end_pos_0))
            {
                local_2 = 1.0f;
            }
            else
            {
                if((_S109 > prev_0))
                {
                    var _S114 : f32 = end_pos_0 - prev_0;
                    var local_3 : f32 = (_S109 - prev_0) / _S114;
                    if((j_1 > (start_0 + u32(1))))
                    {
                        var _S115 : f32 = gradient_stop_position_0(paint_id_3, background_7, j_1 - u32(1), line_length_1);
                        var hint_0 : f32 = (_S115 - prev_0) / _S114;
                        if((hint_0 <= 0.0f))
                        {
                            local_2 = 1.0f;
                        }
                        else
                        {
                            if((hint_0 >= 1.0f))
                            {
                                local_2 = 0.0f;
                            }
                            else
                            {
                                local_2 = pow(local_3, -1.0f / log2(hint_0));
                            }
                        }
                    }
                    else
                    {
                        local_2 = local_3;
                    }
                }
                else
                {
                    local_2 = 0.0f;
                }
            }
            if((_S113 < end_pos_0))
            {
                low_0 = start_0;
                high_0 = j_1;
                break;
            }
            var _S116 : u32 = start_0;
            start_0 = j_1;
            prev_0 = end_pos_0;
            low_0 = _S116;
            high_0 = j_1;
            var _S112 : u32 = j_1 + u32(1);
            local_1 = local_2;
            j_1 = _S112;
        }
    }
    else
    {
        prev_0 = first_0;
        start_0 = u32(0);
        low_0 = _S110;
        local_1 = 0.0f;
        high_0 = u32(1);
        loop
        {
            if((high_0 < u32(8)))
            {
            }
            else
            {
                break;
            }
            if(((high_0 >= _S108) | (((_S109 + 9.99999997475242708e-07f) < prev_0))))
            {
                break;
            }
            var pos_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, high_0, line_length_1);
            var _S117 : u32 = high_0 - u32(1);
            if((pos_0 > (prev_0 + 9.99999997475242708e-07f)))
            {
                local_1 = saturate((_S109 - prev_0) / (pos_0 - prev_0));
            }
            else
            {
                local_1 = 1.0f;
            }
            var _S118 : u32 = high_0 + u32(1);
            prev_0 = pos_0;
            start_0 = _S117;
            low_0 = high_0;
            high_0 = _S118;
        }
        var _S119 : u32 = low_0;
        low_0 = start_0;
        high_0 = _S119;
        local_2 = local_1;
    }
    var _S120 : vec4<f32> = gradient_stop_color_0(paint_id_3, background_7, low_0);
    var _S121 : vec4<f32> = gradient_stop_color_0(paint_id_3, background_7, high_0);
    var color_5 : vec4<f32> = css_pair_0(_S120, _S121, local_2, background_7.color_space_0, ((((background_7.flags_0) >> (u32(12)))) & (u32(3))));
    if((background_7.color_space_0) == u32(1))
    {
        return oklab_to_srgb_0(color_5);
    }
    return color_5;
}

fn gradient_dither_0( color_6 : vec4<f32>,  position_5 : vec2<f32>) -> vec4<f32>
{
    var _S122 : vec4<f32> = color_6;
    if(((color_6.w) <= 0.0f))
    {
        return _S122;
    }
    var seed_0 : vec2<f32> = position_5 * vec2<f32>(0.6180340051651001f);
    var tri_0 : f32 = fract(sin(dot(seed_0, vec2<f32>(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + fract(sin(dot(seed_0, vec2<f32>(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    var _S123 : vec3<f32> = _S122.xyz + vec3<f32>((tri_0 * 2.0f / 255.0f));
    _S122.x = _S123.x;
    _S122.y = _S123.y;
    _S122.z = _S123.z;
    _S122[i32(3)] = _S122[i32(3)] + tri_0 * 3.0f / 255.0f;
    return _S122;
}

fn gradient_color_0( paint_id_4 : u32,  background_8 : Background_0,  position_6 : vec2<f32>,  bounds_4 : Bounds_0,  solid_color_0 : vec4<f32>) -> vec4<f32>
{
    var _S124 : vec4<f32> = solid_color_0;
    var box_1 : Bounds_0 = bounds_4;
    var _S125 : vec2<f32>;
    if((((background_8.flags_0) & (u32(2)))) != u32(0))
    {
        var tile_size_0 : vec2<f32> = vec2<f32>(background_8.tile_0[i32(0)], background_8.tile_0[i32(1)]);
        if((((background_8.flags_0) & (u32(128)))) != u32(0))
        {
            tile_size_0[i32(0)] = tile_size_0[i32(0)] * bounds_4.size_0.x;
        }
        if((((background_8.flags_0) & (u32(256)))) != u32(0))
        {
            tile_size_0[i32(1)] = tile_size_0[i32(1)] * bounds_4.size_0.y;
        }
        tile_size_0 = max(tile_size_0, vec2<f32>(0.0010000000474974513f));
        var tile_offset_0 : vec2<f32> = vec2<f32>(background_8.tile_0[i32(2)], background_8.tile_0[i32(3)]);
        if((((background_8.flags_0) & (u32(512)))) != u32(0))
        {
            tile_offset_0[i32(0)] = tile_offset_0[i32(0)] * (bounds_4.size_0.x - tile_size_0.x);
        }
        if((((background_8.flags_0) & (u32(1024)))) != u32(0))
        {
            tile_offset_0[i32(1)] = tile_offset_0[i32(1)] * (bounds_4.size_0.y - tile_size_0.y);
        }
        var relative_0 : vec2<f32> = position_6 - bounds_4.origin_0 - tile_offset_0;
        var _S126 : f32 = relative_0.x;
        var _S127 : f32 = relative_0.y;
        if((((((((background_8.flags_0) & (u32(8)))) != u32(0)) & ((((_S126 < 0.0f) | ((_S126 >= (tile_size_0.x)))))))) | (((((((background_8.flags_0) & (u32(16)))) != u32(0)) & ((((_S127 < 0.0f) | ((_S127 >= (tile_size_0.y)))))))))))
        {
            return vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f);
        }
        var _S128 : vec2<f32> = bounds_4.origin_0 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        box_1.size_0 = tile_size_0;
        _S125 = _S128;
    }
    else
    {
        _S125 = position_6;
    }
    var t_2 : f32;
    var line_length_2 : f32;
    switch(background_8.tag_0)
    {
    default :
        {
            return _S124;
        }
    case u32(1):
        {
            if((((background_8.flags_0) & (u32(4)))) != u32(0))
            {
                t_2 = gradient_corner_angle_0(u32(background_8.gradient_angle_or_pattern_height_0), box_1.size_0);
            }
            else
            {
                t_2 = background_8.gradient_angle_or_pattern_height_0;
            }
            var radians_0 : f32 = ((((t_2)) % ((360.0f)))) * 0.01745329238474369f;
            var _S129 : f32 = sin(radians_0);
            var _S130 : f32 = cos(radians_0);
            var line_length_3 : f32 = abs(box_1.size_0.x * _S129) + abs(box_1.size_0.y * _S130);
            t_2 = dot(_S125 - (box_1.origin_0 + box_1.size_0 * vec2<f32>(0.5f)), vec2<f32>(_S129, - _S130)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
        }
    case u32(4):
        {
            var center_1 : vec2<f32> = gradient_center_0(background_8, box_1);
            var _S131 : vec2<f32> = max(radial_radii_0(background_8, center_1, box_1), vec2<f32>(9.99999997475242708e-07f));
            var _S132 : f32 = max(_S131.x, _S131.y);
            t_2 = length((_S125 - center_1) / _S131);
            line_length_2 = _S132;
        }
    case u32(5):
        {
            var spoke_0 : vec2<f32> = _S125 - gradient_center_0(background_8, box_1);
            t_2 = fract((atan2(spoke_0.x, - spoke_0.y) - background_8.gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
        }
    case u32(2):
        {
            var pattern_width_0 : f32 = background_8.gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            var pattern_height_0 : f32 = pattern_width_0 + ((((background_8.gradient_angle_or_pattern_height_0)) % ((65535.0f)))) / 255.0f;
            var _S133 : f32 = sin(0.78539818525314331f);
            var pattern_period_0 : f32 = pattern_height_0 * _S133;
            var pattern_0 : f32 = ((((dot(_S125 - bounds_4.origin_0, vec2<f32>(cos(0.78539818525314331f), _S133)))) % ((pattern_period_0))));
            _S124[i32(3)] = _S124[i32(3)] * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S124;
        }
    case u32(3):
        {
            var relative_position_0 : vec2<f32> = _S125 - bounds_4.origin_0;
            _S124[i32(3)] = _S124[i32(3)] * saturate(((((floor(relative_position_0.x / background_8.gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_8.gradient_angle_or_pattern_height_0))) % ((2.0f)))));
            return _S124;
        }
    }
    var _S134 : vec4<f32> = gradient_ramp_0(paint_id_4, background_8, t_2, line_length_2);
    return gradient_dither_0(_S134, _S125);
}

fn plain_rect_coverage_0( local_position_1 : vec2<f32>,  local_step_0 : vec2<f32>,  bounds_5 : Bounds_0) -> f32
{
    var coverage_0 : vec2<f32> = saturate(min(local_position_1 - bounds_5.origin_0, bounds_5.origin_0 + bounds_5.size_0 - local_position_1) / max(local_step_0, vec2<f32>(9.9999997473787516e-05f)) + vec2<f32>(0.5f));
    return coverage_0.x * coverage_0.y;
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
    var _S135 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S135 = shapes_0.top_left_1;
        }
        else
        {
            _S135 = shapes_0.bottom_left_1;
        }
        return _S135;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S135 = shapes_0.top_right_1;
    }
    else
    {
        _S135 = shapes_0.bottom_right_1;
    }
    return _S135;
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

fn shape_pow_0( x_2 : f32,  e_0 : f32) -> f32
{
    var _S136 : f32;
    if((x_2 <= 0.0f))
    {
        _S136 = 0.0f;
    }
    else
    {
        _S136 = exp2(e_0 * log2(x_2));
    }
    return _S136;
}

fn shaped_corner_piece_0( q_0 : vec2<f32>,  r_2 : f32,  word_0 : u32,  inset_0 : vec2<f32>) -> f32
{
    var code_0 : u32 = (word_0 & (u32(4095)));
    if(((((code_0 == u32(0)) | ((code_0 == u32(4095))))) | ((r_2 <= 0.0f))))
    {
        return -3.00000000549775576e+38f;
    }
    var h_3 : f32 = f32(code_0 - u32(1)) / 4094.0f;
    var convex_0 : bool = (h_3 >= 0.5f);
    var a_3 : vec2<f32> = vec2<f32>(r_2, 0.0f);
    var b_2 : vec2<f32> = vec2<f32>(0.0f, r_2);
    var _S137 : f32 = inset_0.x;
    var _S138 : f32 = inset_0.y;
    var start_1 : f32;
    var a_4 : vec2<f32>;
    var b_3 : vec2<f32>;
    if(((_S137 > 0.0f) | ((_S138 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_3 - 0.70710676908493042f);
        var d_2 : f32 = clamp(_S137 - _S138, - r_2, r_2);
        if(((h_3 <= 0.5f) & (((abs(d_2)) >= r_2))))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_2 != 0.0f)
        {
            var s_4 : f32 = sqrt(2.0f * r_2 * r_2 - d_2 * d_2);
            var bevel_0 : f32 = (s_4 - d_2) / (2.0f * s_4);
            if(convex_0)
            {
                start_1 = 1.0f - (1.0f - bevel_0) * 2.0f * (1.0f - cp_0);
            }
            else
            {
                start_1 = bevel_0 * 2.0f * cp_0;
            }
        }
        else
        {
            start_1 = cp_0;
        }
        var end_0 : f32 = 2.0f * cp_0 - start_1;
        var b_4 : vec2<f32> = b_2 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S137);
        a_4 = a_3 + normalize(vec2<f32>(1.0f - start_1, start_1)) * vec2<f32>(_S138);
        b_3 = b_4;
    }
    else
    {
        a_4 = a_3;
        b_3 = b_2;
    }
    var _S139 : f32 = a_4.x;
    var _S140 : f32 = b_3.x;
    var _S141 : f32 = _S139 - _S140;
    var _S142 : f32 = b_3.y;
    var _S143 : f32 = a_4.y;
    var _S144 : f32 = _S142 - _S143;
    var axes_0 : vec2<f32> = vec2<f32>(_S141, _S144);
    if(((_S141 <= 0.0f) | ((_S144 <= 0.0f))))
    {
        return -3.00000000549775576e+38f;
    }
    if(convex_0)
    {
        start_1 = h_3;
    }
    else
    {
        start_1 = 1.0f - h_3;
    }
    var n_0 : f32 = -0.69314718246459961f / min(log(start_1), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_4 = (vec2<f32>(_S139, _S142) - q_0) / axes_0;
    }
    else
    {
        a_4 = (q_0 - vec2<f32>(_S140, _S143)) / axes_0;
    }
    var _S145 : vec2<f32> = max(a_4, vec2<f32>(0.0f));
    var _S146 : f32 = _S145.x;
    var _S147 : f32 = _S145.y;
    var _S148 : f32 = max(_S146, _S147);
    if((_S148 <= 0.0f))
    {
        var _S149 : f32 = min(_S141, _S144);
        if(convex_0)
        {
            start_1 = - _S149;
        }
        else
        {
            start_1 = _S149;
        }
        return start_1;
    }
    var l_4 : f32 = _S148 * shape_pow_0(shape_pow_0(_S146 / _S148, n_0) + shape_pow_0(_S147 / _S148, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S150 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S146 / l_4, _S150), shape_pow_0(_S147 / l_4, _S150));
    }
    else
    {
        slope_0 = vec2<f32>(1.0f, 1.0f);
    }
    var distance_0 : f32 = (l_4 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
    if(convex_0)
    {
        start_1 = distance_0;
    }
    else
    {
        start_1 = - distance_0;
    }
    return start_1;
}

fn quarter_ellipse_sdf_0( pt_0 : vec2<f32>,  radii_0 : vec2<f32>) -> f32
{
    return (length(pt_0 / radii_0) - 1.0f) * (radii_0.x + radii_0.y) * -0.5f;
}

fn dot_coverage_0( along_0 : f32,  depth_0 : f32,  span_1 : f32,  w_0 : f32,  r0_0 : f32,  r1_0 : f32) -> f32
{
    var radius_0 : f32 = 0.5f * w_0;
    var _S151 : f32 = max(radius_0, r0_0);
    var _S152 : f32 = max(_S151, span_1 - max(radius_0, r1_0));
    var a_5 : f32 = _S151 - radius_0;
    var _S153 : f32 = max(0.0f, r1_0 - radius_0);
    var arc0_0 : f32 = 0.78539818525314331f * a_5;
    var arc1_0 : f32 = 0.78539818525314331f * _S153;
    var total_0 : f32 = arc0_0 + _S152 - _S151 + arc1_0;
    var _S154 : f32 = arc0_0 + along_0 - _S151;
    var s_5 : f32;
    if(((along_0 < _S151) & ((a_5 > 0.0f))))
    {
        s_5 = arc0_0 - a_5 * atan2(_S151 - along_0, max(0.0f, r0_0 - depth_0));
    }
    else
    {
        if(((along_0 > _S152) & ((_S153 > 0.0f))))
        {
            s_5 = total_0 - arc1_0 + _S153 * atan2(along_0 - _S152, max(0.0f, r1_0 - depth_0));
        }
        else
        {
            s_5 = _S154;
        }
    }
    var _S155 : bool = (total_0 <= w_0);
    if((((_S155 & ((a_5 == 0.0f)))) & ((_S153 == 0.0f))))
    {
        return saturate(radius_0 + 0.5f - distance(vec2<f32>(along_0, depth_0), vec2<f32>(span_1 * 0.5f, radius_0)));
    }
    var _S156 : f32 = max(1.0f, floor(total_0 / (2.0f * w_0) + 0.5f));
    var _S157 : f32 = max(9.9999997473787516e-06f, total_0 / _S156);
    var at_0 : f32;
    if(_S155)
    {
        at_0 = total_0 * 0.5f;
    }
    else
    {
        at_0 = clamp(floor(s_5 / _S157 + 0.5f), 0.0f, _S156) * _S157;
    }
    var _S158 : vec2<f32> = vec2<f32>(_S151 + at_0 - arc0_0, radius_0);
    var center_2 : vec2<f32>;
    if((at_0 < arc0_0))
    {
        var angle_0 : f32 = (arc0_0 - at_0) / max(a_5, 9.9999997473787516e-06f);
        center_2 = vec2<f32>(_S151 - a_5 * sin(angle_0), r0_0 - a_5 * cos(angle_0));
    }
    else
    {
        if((at_0 > (total_0 - arc1_0)))
        {
            var angle_1 : f32 = (at_0 - total_0 + arc1_0) / max(_S153, 9.9999997473787516e-06f);
            center_2 = vec2<f32>(_S152 + _S153 * sin(angle_1), r1_0 - _S153 * cos(angle_1));
        }
        else
        {
            center_2 = _S158;
        }
    }
    return saturate(radius_0 + 0.5f - distance(vec2<f32>(along_0, depth_0), center_2));
}

fn inset_edge_0( q_1 : vec2<f32>,  r_3 : f32,  shape_0 : u32,  inset_1 : vec2<f32>) -> f32
{
    var _S159 : f32 = inset_1.x;
    var _S160 : f32 = inset_1.y;
    var _S161 : f32 = max(q_1.x + _S159, q_1.y + _S160);
    if(shape_0 != u32(0))
    {
        return max(_S161, shaped_corner_piece_0(- q_1, r_3, shape_0, inset_1));
    }
    var _S162 : vec2<f32> = vec2<f32>(r_3);
    var d_3 : vec2<f32> = q_1 + _S162;
    if((((((d_3.x) > 0.0f) & (((d_3.y) > 0.0f)))) & ((r_3 > (max(_S159, _S160))))))
    {
        return - quarter_ellipse_sdf_0(d_3, _S162 - inset_1);
    }
    return _S161;
}

fn corner_dash_velocity_0( dv1_0 : f32,  dv2_0 : f32) -> f32
{
    if(dv1_0 == 0.0f)
    {
        return dv2_0;
    }
    else
    {
        if(dv2_0 == 0.0f)
        {
            return dv1_0;
        }
        else
        {
            return min(dv1_0, dv2_0);
        }
    }
}

fn corner_shapes_round_0( shapes_1 : CornerShapes_0) -> bool
{
    return (((((((((shapes_1.top_left_1) | ((shapes_1.top_right_1)))) | ((shapes_1.bottom_right_1)))) | ((shapes_1.bottom_left_1)))) & (u32(4095)))) == u32(0);
}

fn shaped_corner_length_0( r_4 : f32,  word_1 : u32) -> f32
{
    var h_4 : f32 = f32(((word_1 & (u32(4095)))) - u32(1)) / 4094.0f;
    var _S163 : f32 = 1.0f - h_4;
    return 2.0f * r_4 * sqrt(h_4 * h_4 + _S163 * _S163);
}

fn dash_alpha_0( t_3 : f32,  period_0 : f32,  length_0 : f32,  dash_velocity_0 : f32,  antialias_threshold_0 : f32) -> f32
{
    var half_period_0 : f32 = period_0 / 2.0f;
    var half_length_0 : f32 = length_0 / 2.0f;
    return saturate(antialias_threshold_0 - (abs(((((t_3 + half_period_0 - half_length_0)) % ((period_0)))) - half_period_0) - half_length_0) / dash_velocity_0);
}

fn over_0( below_0 : vec4<f32>,  above_0 : vec4<f32>) -> vec4<f32>
{
    var _S164 : f32 = above_0.w;
    var _S165 : f32 = below_0.w;
    var _S166 : f32 = 1.0f - _S164;
    var alpha_1 : f32 = _S164 + _S165 * _S166;
    var premultiplied_0 : vec3<f32> = above_0.xyz * vec3<f32>(_S164) + below_0.xyz * vec3<f32>(_S165) * vec3<f32>(_S166);
    var _S167 : f32;
    if(alpha_1 == 0.0f)
    {
        _S167 = 1.0f;
    }
    else
    {
        _S167 = alpha_1;
    }
    return vec4<f32>(premultiplied_0 / vec3<f32>(_S167), alpha_1);
}

fn quad_color_0( quad_2 : Quad_0,  input_1 : QuadVarying_0,  local_step_1 : vec2<f32>) -> vec4<f32>
{
    var background_color_0 : vec4<f32> = gradient_color_0(input_1.quad_id_0, quad_2.background_0, input_1.local_position_0, quad_2.bounds_1, input_1.background_solid_0);
    var interior_color_0 : vec4<f32>;
    var _S168 : bool = (((quad_2.background_0.flags_0) & (u32(2048)))) != u32(0);
    var color_7 : vec4<f32>;
    if(_S168)
    {
        color_7 = vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f);
    }
    else
    {
        color_7 = background_color_0;
    }
    interior_color_0 = color_7;
    var unrounded_0 : bool = (((((((quad_2.corner_radii_1.top_left_0) == 0.0f) & (((quad_2.corner_radii_1.top_right_0) == 0.0f)))) & (((quad_2.corner_radii_1.bottom_left_0) == 0.0f)))) & (((quad_2.corner_radii_1.bottom_right_0) == 0.0f)));
    if(is_plain_rect_0(quad_2))
    {
        if(is_off_grid_0(quad_2.transformation_0))
        {
            interior_color_0[i32(3)] = interior_color_0[i32(3)] * plain_rect_coverage_0(input_1.local_position_0, local_step_1, quad_2.bounds_1);
        }
        return interior_color_0;
    }
    var half_size_0 : vec2<f32> = quad_2.bounds_1.size_0 / vec2<f32>(2.0f);
    var the_point_0 : vec2<f32> = input_1.local_position_0 - quad_2.bounds_1.origin_0;
    var center_to_point_2 : vec2<f32> = the_point_0 - half_size_0;
    var corner_radius_1 : f32 = pick_corner_radius_0(center_to_point_2, quad_2.corner_radii_1);
    var _S169 : f32 = center_to_point_2.x;
    var _S170 : bool = (_S169 < 0.0f);
    var max_t_0 : f32;
    if(_S170)
    {
        max_t_0 = quad_2.border_widths_0.left_0;
    }
    else
    {
        max_t_0 = quad_2.border_widths_0.right_0;
    }
    var _S171 : f32 = center_to_point_2.y;
    var _S172 : bool = (_S171 < 0.0f);
    var dv_r_0 : f32;
    if(_S172)
    {
        dv_r_0 = quad_2.border_widths_0.top_0;
    }
    else
    {
        dv_r_0 = quad_2.border_widths_0.bottom_0;
    }
    var border_0 : vec2<f32> = vec2<f32>(max_t_0, dv_r_0);
    var _S173 : bool = max_t_0 == 0.0f;
    var inner_sdf_0 : f32;
    if(_S173)
    {
        inner_sdf_0 = -0.5f;
    }
    else
    {
        inner_sdf_0 = max_t_0;
    }
    var _S174 : bool = dv_r_0 == 0.0f;
    var dv_b_0 : f32;
    if(_S174)
    {
        dv_b_0 = -0.5f;
    }
    else
    {
        dv_b_0 = dv_r_0;
    }
    var reduced_border_0 : vec2<f32> = vec2<f32>(inner_sdf_0, dv_b_0);
    var corner_to_point_0 : vec2<f32> = abs(center_to_point_2) - half_size_0;
    if((((unrounded_0 & (((quad_2.border_style_0) == u32(0))))) & (((input_1.border_color_1.w) == 1.0f))))
    {
        var edge_0 : vec2<f32> = corner_to_point_0 + reduced_border_0;
        var _S175 : f32 = max(edge_0.x, edge_0.y);
        if((_S175 < -0.5f))
        {
            return interior_color_0;
        }
        if(((_S175 >= 0.5f) & (((max(corner_to_point_0.x, corner_to_point_0.y)) <= -0.5f))))
        {
            return input_1.border_color_1;
        }
    }
    var _S176 : vec2<f32> = - corner_to_point_0;
    var corner_shape_0 : u32;
    if(((corner_radius_1 > 0.0f) & ((all(((_S176 < vec2<f32>((corner_radius_1 + max(max_t_0, dv_r_0))))))))))
    {
        corner_shape_0 = ((pick_corner_shape_0(center_to_point_2, quad_2.corner_shapes_1)) & (u32(4095)));
    }
    else
    {
        corner_shape_0 = u32(0);
    }
    var corner_center_to_point_1 : vec2<f32> = corner_to_point_0 + vec2<f32>(corner_radius_1);
    var _S177 : f32 = corner_center_to_point_1.x;
    var _S178 : f32 = corner_center_to_point_1.y;
    var is_near_rounded_corner_0 : bool = ((_S177 >= 0.0f) & ((_S178 >= 0.0f)));
    var straight_border_inner_corner_to_point_0 : vec2<f32> = corner_to_point_0 + reduced_border_0;
    var _S179 : f32 = straight_border_inner_corner_to_point_0.x;
    var _S180 : f32 = straight_border_inner_corner_to_point_0.y;
    var is_beyond_inner_straight_border_0 : bool = ((_S179 > 0.0f) | ((_S180 > 0.0f)));
    var _S181 : bool = corner_shape_0 != u32(0);
    if(((((_S179 < -0.5f) & ((_S180 < -0.5f)))) & ((!((is_near_rounded_corner_0 | (_S181)))))))
    {
        return interior_color_0;
    }
    var outer_sdf_0 : f32;
    if(corner_shape_0 == u32(0))
    {
        outer_sdf_0 = quad_sdf_impl_0(corner_center_to_point_1, corner_radius_1);
    }
    else
    {
        outer_sdf_0 = max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(_S176, corner_radius_1, corner_shape_0, vec2<f32>(0.0f, 0.0f)));
    }
    if(_S181)
    {
        if((_S173 & (_S174)))
        {
            inner_sdf_0 = - (outer_sdf_0 + inner_sdf_0);
        }
        else
        {
            inner_sdf_0 = - max(max(_S179, _S180), shaped_corner_piece_0(_S176, corner_radius_1, corner_shape_0, border_0));
        }
    }
    else
    {
        if(((_S177 <= 0.0f) | ((_S178 <= 0.0f))))
        {
            inner_sdf_0 = - max(_S179, _S180);
        }
        else
        {
            if(is_beyond_inner_straight_border_0)
            {
                inner_sdf_0 = -1.0f;
            }
            else
            {
                if(inner_sdf_0 == dv_b_0)
                {
                    inner_sdf_0 = - (outer_sdf_0 + inner_sdf_0);
                }
                else
                {
                    inner_sdf_0 = quarter_ellipse_sdf_0(corner_center_to_point_1, max(vec2<f32>(0.0f, 0.0f), vec2<f32>(corner_radius_1, corner_radius_1) - reduced_border_0));
                }
            }
        }
    }
    var _S182 : vec4<f32> = interior_color_0;
    if(((max(inner_sdf_0, outer_sdf_0)) < 0.5f))
    {
        var border_color_2 : vec4<f32> = input_1.border_color_1;
        var dv_l_0 : f32;
        var c_tr_0 : f32;
        var c_br_0 : f32;
        var c_bl_0 : f32;
        var c_tl_0 : f32;
        var style_0 : u32;
        if(((quad_2.border_style_0) >= u32(2)))
        {
            var _S183 : f32 = corner_to_point_0.x;
            var _S184 : f32 = corner_to_point_0.y;
            var _S185 : f32 = the_point_0.x;
            var _S186 : f32 = - _S184;
            var _S187 : f32 = quad_2.bounds_1.size_0.x;
            var side_0 : u32;
            if(((_S183 * dv_r_0) <= (_S184 * max_t_0)))
            {
                if((_S171 >= 0.0f))
                {
                    side_0 = u32(2);
                    dv_b_0 = quad_2.corner_radii_1.bottom_left_0;
                    dv_l_0 = quad_2.corner_radii_1.bottom_right_0;
                }
                else
                {
                    side_0 = u32(0);
                    dv_b_0 = quad_2.corner_radii_1.top_left_0;
                    dv_l_0 = quad_2.corner_radii_1.top_right_0;
                }
                var _S188 : f32 = dv_b_0;
                var _S189 : f32 = dv_l_0;
                dv_b_0 = dv_r_0;
                dv_l_0 = _S185;
                c_tr_0 = _S186;
                c_br_0 = _S187;
                c_bl_0 = _S188;
                c_tl_0 = _S189;
            }
            else
            {
                var _S190 : f32 = the_point_0.y;
                var _S191 : f32 = - _S183;
                var _S192 : f32 = quad_2.bounds_1.size_0.y;
                if((_S169 >= 0.0f))
                {
                    side_0 = u32(1);
                    dv_b_0 = quad_2.corner_radii_1.top_right_0;
                    dv_l_0 = quad_2.corner_radii_1.bottom_right_0;
                }
                else
                {
                    side_0 = u32(3);
                    dv_b_0 = quad_2.corner_radii_1.top_left_0;
                    dv_l_0 = quad_2.corner_radii_1.bottom_left_0;
                }
                var _S193 : f32 = dv_b_0;
                var _S194 : f32 = dv_l_0;
                dv_b_0 = max_t_0;
                dv_l_0 = _S190;
                c_tr_0 = _S191;
                c_br_0 = _S192;
                c_bl_0 = _S193;
                c_tl_0 = _S194;
            }
            if(((quad_2.border_style_0) >= u32(256)))
            {
                style_0 = ((((quad_2.border_style_0) >> ((side_0 * u32(2))))) & (u32(3)));
            }
            else
            {
                style_0 = quad_2.border_style_0;
            }
            if(((style_0 == u32(2)) & ((dv_b_0 > 0.0f))))
            {
                border_color_2[i32(3)] = border_color_2[i32(3)] * dot_coverage_0(dv_l_0, c_tr_0, c_br_0, dv_b_0, c_bl_0, c_tl_0);
            }
            else
            {
                if(style_0 == u32(3))
                {
                    if(corner_radius_1 == 0.0f)
                    {
                        border_color_2[i32(3)] = border_color_2[i32(3)] * saturate(0.5f + abs(c_tr_0 - dv_b_0 * 0.5f) - dv_b_0 / 6.0f);
                    }
                    else
                    {
                        border_color_2[i32(3)] = border_color_2[i32(3)] * saturate(0.5f + max(inset_edge_0(corner_to_point_0, corner_radius_1, corner_shape_0, border_0 / vec2<f32>(3.0f)), - inset_edge_0(corner_to_point_0, corner_radius_1, corner_shape_0, border_0 * vec2<f32>(0.66666668653488159f))));
                    }
                }
            }
        }
        else
        {
            style_0 = quad_2.border_style_0;
        }
        if(style_0 == u32(1))
        {
            var dash_velocity_1 : f32;
            var t_4 : f32;
            if(unrounded_0)
            {
                var is_horizontal_0 : bool = ((corner_to_point_0.x * dv_r_0) <= (corner_to_point_0.y * max_t_0));
                if(is_horizontal_0)
                {
                    max_t_0 = dv_r_0;
                }
                var dash_velocity_2 : f32 = 0.3333333432674408f / max(max_t_0, 9.9999997473787516e-06f);
                if(is_horizontal_0)
                {
                    t_4 = the_point_0.x;
                }
                else
                {
                    t_4 = the_point_0.y;
                }
                var t_5 : f32 = t_4 * dash_velocity_2;
                if(is_horizontal_0)
                {
                    max_t_0 = quad_2.bounds_1.size_0.x;
                }
                else
                {
                    max_t_0 = quad_2.bounds_1.size_0.y;
                }
                var max_t_1 : f32 = max_t_0 * dash_velocity_2;
                dash_velocity_1 = dash_velocity_2;
                max_t_0 = max_t_1;
                t_4 = t_5;
            }
            else
            {
                if(((quad_2.border_widths_0.top_0) <= 0.0f))
                {
                    max_t_0 = 0.0f;
                }
                else
                {
                    max_t_0 = 0.3333333432674408f / quad_2.border_widths_0.top_0;
                }
                if(((quad_2.border_widths_0.right_0) <= 0.0f))
                {
                    dv_r_0 = 0.0f;
                }
                else
                {
                    dv_r_0 = 0.3333333432674408f / quad_2.border_widths_0.right_0;
                }
                if(((quad_2.border_widths_0.bottom_0) <= 0.0f))
                {
                    dv_b_0 = 0.0f;
                }
                else
                {
                    dv_b_0 = 0.3333333432674408f / quad_2.border_widths_0.bottom_0;
                }
                if(((quad_2.border_widths_0.left_0) <= 0.0f))
                {
                    dv_l_0 = 0.0f;
                }
                else
                {
                    dv_l_0 = 0.3333333432674408f / quad_2.border_widths_0.left_0;
                }
                var _S195 : f32 = quad_2.bounds_1.size_0.x;
                var s_t_0 : f32 = (_S195 - quad_2.corner_radii_1.top_left_0 - quad_2.corner_radii_1.top_right_0) * max_t_0;
                var _S196 : f32 = quad_2.bounds_1.size_0.y;
                var s_r_0 : f32 = (_S196 - quad_2.corner_radii_1.top_right_0 - quad_2.corner_radii_1.bottom_right_0) * dv_r_0;
                var s_b_0 : f32 = (_S195 - quad_2.corner_radii_1.bottom_right_0 - quad_2.corner_radii_1.bottom_left_0) * dv_b_0;
                var s_l_0 : f32 = (_S196 - quad_2.corner_radii_1.bottom_left_0 - quad_2.corner_radii_1.top_left_0) * dv_l_0;
                var corner_dash_velocity_tr_0 : f32 = corner_dash_velocity_0(max_t_0, dv_r_0);
                var corner_dash_velocity_br_0 : f32 = corner_dash_velocity_0(dv_b_0, dv_r_0);
                var corner_dash_velocity_bl_0 : f32 = corner_dash_velocity_0(dv_b_0, dv_l_0);
                var corner_dash_velocity_tl_0 : f32 = corner_dash_velocity_0(max_t_0, dv_l_0);
                var _S197 : f32 = quad_2.corner_radii_1.top_right_0 * 1.5707963705062866f * corner_dash_velocity_tr_0;
                var _S198 : f32 = quad_2.corner_radii_1.bottom_right_0 * 1.5707963705062866f * corner_dash_velocity_br_0;
                var _S199 : f32 = quad_2.corner_radii_1.bottom_left_0 * 1.5707963705062866f * corner_dash_velocity_bl_0;
                var _S200 : f32 = quad_2.corner_radii_1.top_left_0 * 1.5707963705062866f * corner_dash_velocity_tl_0;
                if(!corner_shapes_round_0(quad_2.corner_shapes_1))
                {
                    if((((quad_2.corner_shapes_1.top_right_1) & (u32(4095)))) != u32(0))
                    {
                        c_tr_0 = shaped_corner_length_0(quad_2.corner_radii_1.top_right_0, quad_2.corner_shapes_1.top_right_1) * corner_dash_velocity_tr_0;
                    }
                    else
                    {
                        c_tr_0 = _S197;
                    }
                    if((((quad_2.corner_shapes_1.bottom_right_1) & (u32(4095)))) != u32(0))
                    {
                        c_br_0 = shaped_corner_length_0(quad_2.corner_radii_1.bottom_right_0, quad_2.corner_shapes_1.bottom_right_1) * corner_dash_velocity_br_0;
                    }
                    else
                    {
                        c_br_0 = _S198;
                    }
                    if((((quad_2.corner_shapes_1.bottom_left_1) & (u32(4095)))) != u32(0))
                    {
                        c_bl_0 = shaped_corner_length_0(quad_2.corner_radii_1.bottom_left_0, quad_2.corner_shapes_1.bottom_left_1) * corner_dash_velocity_bl_0;
                    }
                    else
                    {
                        c_bl_0 = _S199;
                    }
                    if((((quad_2.corner_shapes_1.top_left_1) & (u32(4095)))) != u32(0))
                    {
                        c_tl_0 = shaped_corner_length_0(quad_2.corner_radii_1.top_left_0, quad_2.corner_shapes_1.top_left_1) * corner_dash_velocity_tl_0;
                    }
                    else
                    {
                        c_tl_0 = _S200;
                    }
                }
                else
                {
                    c_tr_0 = _S197;
                    c_br_0 = _S198;
                    c_bl_0 = _S199;
                    c_tl_0 = _S200;
                }
                var upto_r_0 : f32 = s_t_0 + c_tr_0;
                var upto_br_0 : f32 = upto_r_0 + s_r_0;
                var upto_bl_0 : f32 = upto_br_0 + c_br_0 + s_b_0;
                var upto_l_0 : f32 = upto_bl_0 + c_bl_0;
                var upto_tl_0 : f32 = upto_l_0 + s_l_0;
                var _S201 : f32 = upto_tl_0 + c_tl_0;
                if(is_near_rounded_corner_0)
                {
                    var radians_1 : f32 = atan2(_S178, _S177);
                    var _S202 : f32 = radians_1 * corner_radius_1;
                    if(_S181)
                    {
                        dash_velocity_1 = radians_1 / 1.5707963705062866f * shaped_corner_length_0(corner_radius_1, corner_shape_0);
                    }
                    else
                    {
                        dash_velocity_1 = _S202;
                    }
                    var t_6 : f32;
                    if((_S169 >= 0.0f))
                    {
                        if(_S172)
                        {
                            var _S203 : f32 = upto_r_0 - dash_velocity_1 * corner_dash_velocity_tr_0;
                            t_4 = corner_dash_velocity_tr_0;
                            t_6 = _S203;
                        }
                        else
                        {
                            var _S204 : f32 = upto_br_0 + dash_velocity_1 * corner_dash_velocity_br_0;
                            t_4 = corner_dash_velocity_br_0;
                            t_6 = _S204;
                        }
                    }
                    else
                    {
                        if((_S171 >= 0.0f))
                        {
                            var _S205 : f32 = upto_l_0 - dash_velocity_1 * corner_dash_velocity_bl_0;
                            t_4 = corner_dash_velocity_bl_0;
                            t_6 = _S205;
                        }
                        else
                        {
                            var _S206 : f32 = upto_tl_0 + dash_velocity_1 * corner_dash_velocity_tl_0;
                            t_4 = corner_dash_velocity_tl_0;
                            t_6 = _S206;
                        }
                    }
                    dash_velocity_1 = t_4;
                    t_4 = t_6;
                }
                else
                {
                    if((_S177 < _S178))
                    {
                        if(_S172)
                        {
                            var _S207 : f32 = (the_point_0.x - quad_2.corner_radii_1.top_left_0) * max_t_0;
                            dash_velocity_1 = max_t_0;
                            t_4 = _S207;
                        }
                        else
                        {
                            var _S208 : f32 = upto_bl_0 - (the_point_0.x - quad_2.corner_radii_1.bottom_left_0) * dv_b_0;
                            dash_velocity_1 = dv_b_0;
                            t_4 = _S208;
                        }
                    }
                    else
                    {
                        if(_S170)
                        {
                            var _S209 : f32 = upto_tl_0 - (the_point_0.y - quad_2.corner_radii_1.top_left_0) * dv_l_0;
                            dash_velocity_1 = dv_l_0;
                            t_4 = _S209;
                        }
                        else
                        {
                            var _S210 : f32 = upto_r_0 + (the_point_0.y - quad_2.corner_radii_1.top_right_0) * dv_r_0;
                            dash_velocity_1 = dv_r_0;
                            t_4 = _S210;
                        }
                    }
                }
                max_t_0 = _S201;
            }
            if(unrounded_0)
            {
                dv_r_0 = 0.66666668653488159f;
            }
            else
            {
                dv_r_0 = 0.0f;
            }
            var max_t_2 : f32 = max_t_0 - dv_r_0;
            if((max_t_2 >= 1.0f))
            {
                border_color_2[i32(3)] = border_color_2[i32(3)] * dash_alpha_0(t_4, max_t_2 / floor(max_t_2), 0.66666668653488159f, dash_velocity_1, 0.5f);
            }
            else
            {
                if(unrounded_0)
                {
                    var dash_gap_0 : f32 = max_t_2 - 0.66666668653488159f;
                    if((dash_gap_0 > 0.0f))
                    {
                        border_color_2[i32(3)] = border_color_2[i32(3)] * dash_alpha_0(t_4, 0.66666668653488159f + dash_gap_0, 0.66666668653488159f, dash_velocity_1, 0.5f);
                    }
                }
            }
        }
        var inner_coverage_0 : f32 = saturate(0.5f - inner_sdf_0);
        var below_1 : vec4<f32> = background_color_0;
        if(_S168)
        {
            below_1[i32(3)] = below_1[i32(3)] * inner_coverage_0;
        }
        border_color_2[i32(3)] = border_color_2[i32(3)] * inner_coverage_0;
        color_7 = over_0(below_1, border_color_2);
    }
    else
    {
        color_7 = _S182;
    }
    return color_7 * vec4<f32>(1.0f, 1.0f, 1.0f, saturate(0.5f - outer_sdf_0));
}

fn corner_shape_insets_0( word_2 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((((word_2 >> (u32(12)))) & (u32(1023)))), f32((word_2 >> (u32(22))))) * vec2<f32>(0.25f);
}

fn shaped_quad_sdf_0( pt_1 : vec2<f32>,  bounds_6 : Bounds_0,  corner_radii_3 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    var half_size_1 : vec2<f32> = bounds_6.size_0 / vec2<f32>(2.0f);
    var center_to_point_3 : vec2<f32> = pt_1 - (bounds_6.origin_0 + half_size_1);
    var corner_radius_2 : f32 = pick_corner_radius_0(center_to_point_3, corner_radii_3);
    var corner_to_point_1 : vec2<f32> = abs(center_to_point_3) - half_size_1;
    var word_3 : u32 = pick_corner_shape_0(center_to_point_3, shapes_2);
    if(((word_3 & (u32(4095)))) == u32(0))
    {
        return quad_sdf_impl_0(corner_to_point_1 + vec2<f32>(corner_radius_2), corner_radius_2);
    }
    var inset_2 : vec2<f32> = corner_shape_insets_0(word_3);
    return max(max(corner_to_point_1.x, corner_to_point_1.y), shaped_corner_piece_0(inset_2 - corner_to_point_1, corner_radius_2, word_3, inset_2));
}

fn content_mask_coverage_0( position_7 : vec2<f32>,  mask_1 : Bounds_0,  radii_1 : Corners_0,  shapes_3 : CornerShapes_0) -> f32
{
    if((((((((radii_1.top_left_0) == 0.0f) & (((radii_1.top_right_0) == 0.0f)))) & (((radii_1.bottom_right_0) == 0.0f)))) & (((radii_1.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_7, mask_1, radii_1, shapes_3));
}

fn content_mask_coverage_1( position_8 : vec2<f32>,  mask_2 : ContentMask_0) -> f32
{
    return content_mask_coverage_0(position_8, mask_2.bounds_0, mask_2.corner_radii_0, mask_2.corner_shapes_0);
}

fn blend_color_0( color_8 : vec4<f32>,  coverage_1 : f32) -> vec4<f32>
{
    var _S211 : vec4<f32> = color_8;
    _S211[i32(3)] = _S211[i32(3)] * coverage_1;
    if((globals_0.premultiplied_alpha_0) != u32(0))
    {
        var _S212 : vec3<f32> = _S211.xyz * vec3<f32>(_S211.w);
        _S211.x = _S212.x;
        _S211.y = _S212.y;
        _S211.z = _S212.z;
    }
    return _S211;
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) quad_id_2 : u32,
    @location(1) local_position_2 : vec2<f32>,
    @interpolate(flat) @location(2) border_color_3 : vec4<f32>,
    @interpolate(flat) @location(3) background_solid_1 : vec4<f32>,
    @location(4) clip_distance_1 : vec4<f32>,
};

@fragment
fn quad_fragment( _S213 : pixelInput_0, @builtin(position) position_9 : vec4<f32>) -> pixelOutput_0
{
    var _S214 : QuadVarying_0 = QuadVarying_0( position_9, _S213.quad_id_2, _S213.local_position_2, _S213.border_color_3, _S213.background_solid_1, _S213.clip_distance_1 );
    var local_step_2 : vec2<f32> = (fwidth((_S213.local_position_2)));
    if((any((((_S213.clip_distance_1) < vec4<f32>(0.0f))))))
    {
        var _S215 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f) );
        return _S215;
    }
    var quad_3 : Quad_0 = load_quad_0(_S213.quad_id_2);
    var color_9 : vec4<f32> = quad_color_0(quad_3, _S214, local_step_2);
    var _S216 : pixelOutput_0 = pixelOutput_0( blend_color_0(color_9, content_mask_coverage_1(position_9.xy, quad_3.content_mask_0)) );
    return _S216;
}
