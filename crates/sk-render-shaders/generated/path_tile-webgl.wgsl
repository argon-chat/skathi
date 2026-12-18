struct WgpuGlobals_0
{
     viewport_size_0 : vec2<f32>,
     premultiplied_alpha_0 : u32,
     path_tile_base_0 : u32,
     path_curve_base_0 : u32,
     path_paint_base_0 : u32,
};

@binding(0) @group(0) var<uniform> globals_0 : WgpuGlobals_0;
@binding(0) @group(1) var texels_0 : texture_2d<u32>;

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

struct PathTile_0
{
     paint_0 : u32,
     curve_start_0 : u32,
     curve_count_0 : u32,
     backdrop_0 : i32,
     top_left_0 : vec2<f32>,
     bottom_right_0 : vec2<f32>,
     reference_0 : vec2<f32>,
     curves_top_left_0 : vec2<f32>,
     curves_bottom_right_0 : vec2<f32>,
};

fn read_path_tile_0( base_0 : u32) -> PathTile_0
{
    var value_0 : PathTile_0;
    var _S5 : u32 = read_word_0(base_0);
    value_0.paint_0 = _S5;
    var _S6 : u32 = read_word_0(base_0 + u32(1));
    value_0.curve_start_0 = _S6;
    var _S7 : u32 = read_word_0(base_0 + u32(2));
    value_0.curve_count_0 = _S7;
    var _S8 : u32 = read_word_0(base_0 + u32(3));
    value_0.backdrop_0 = (bitcast<i32>((_S8)));
    var _S9 : u32 = read_word_0(base_0 + u32(4));
    var _S10 : u32 = read_word_0(base_0 + u32(5));
    value_0.top_left_0 = (bitcast<vec2<f32>>((vec2<u32>(_S9, _S10))));
    var _S11 : u32 = read_word_0(base_0 + u32(6));
    var _S12 : u32 = read_word_0(base_0 + u32(7));
    value_0.bottom_right_0 = (bitcast<vec2<f32>>((vec2<u32>(_S11, _S12))));
    var _S13 : u32 = read_word_0(base_0 + u32(8));
    var _S14 : u32 = read_word_0(base_0 + u32(9));
    value_0.reference_0 = (bitcast<vec2<f32>>((vec2<u32>(_S13, _S14))));
    var _S15 : u32 = read_word_0(base_0 + u32(10));
    var _S16 : u32 = read_word_0(base_0 + u32(11));
    value_0.curves_top_left_0 = (bitcast<vec2<f32>>((vec2<u32>(_S15, _S16))));
    var _S17 : u32 = read_word_0(base_0 + u32(12));
    var _S18 : u32 = read_word_0(base_0 + u32(13));
    value_0.curves_bottom_right_0 = (bitcast<vec2<f32>>((vec2<u32>(_S17, _S18))));
    return value_0;
}

fn load_path_tile_0( index_1 : u32) -> PathTile_0
{
    var _S19 : PathTile_0 = read_path_tile_0(globals_0.path_tile_base_0 + index_1 * u32(14));
    return _S19;
}

struct Bounds_0
{
     origin_0 : vec2<f32>,
     size_0 : vec2<f32>,
};

fn read_bounds_0( base_1 : u32) -> Bounds_0
{
    var value_1 : Bounds_0;
    var _S20 : u32 = read_word_0(base_1);
    var _S21 : u32 = read_word_0(base_1 + u32(1));
    value_1.origin_0 = (bitcast<vec2<f32>>((vec2<u32>(_S20, _S21))));
    var _S22 : u32 = read_word_0(base_1 + u32(2));
    var _S23 : u32 = read_word_0(base_1 + u32(3));
    value_1.size_0 = (bitcast<vec2<f32>>((vec2<u32>(_S22, _S23))));
    return value_1;
}

struct Corners_0
{
     top_left_1 : f32,
     top_right_0 : f32,
     bottom_right_1 : f32,
     bottom_left_0 : f32,
};

fn read_corners_0( base_2 : u32) -> Corners_0
{
    var value_2 : Corners_0;
    var _S24 : u32 = read_word_0(base_2);
    value_2.top_left_1 = (bitcast<f32>((_S24)));
    var _S25 : u32 = read_word_0(base_2 + u32(1));
    value_2.top_right_0 = (bitcast<f32>((_S25)));
    var _S26 : u32 = read_word_0(base_2 + u32(2));
    value_2.bottom_right_1 = (bitcast<f32>((_S26)));
    var _S27 : u32 = read_word_0(base_2 + u32(3));
    value_2.bottom_left_0 = (bitcast<f32>((_S27)));
    return value_2;
}

struct CornerShapes_0
{
     top_left_2 : u32,
     top_right_1 : u32,
     bottom_right_2 : u32,
     bottom_left_1 : u32,
};

fn read_corner_shapes_0( base_3 : u32) -> CornerShapes_0
{
    var value_3 : CornerShapes_0;
    var _S28 : u32 = read_word_0(base_3);
    value_3.top_left_2 = _S28;
    var _S29 : u32 = read_word_0(base_3 + u32(1));
    value_3.top_right_1 = _S29;
    var _S30 : u32 = read_word_0(base_3 + u32(2));
    value_3.bottom_right_2 = _S30;
    var _S31 : u32 = read_word_0(base_3 + u32(3));
    value_3.bottom_left_1 = _S31;
    return value_3;
}

struct ContentMask_0
{
     bounds_0 : Bounds_0,
     corner_radii_0 : Corners_0,
     corner_shapes_0 : CornerShapes_0,
};

fn read_content_mask_0( base_4 : u32) -> ContentMask_0
{
    var value_4 : ContentMask_0;
    var _S32 : Bounds_0 = read_bounds_0(base_4);
    value_4.bounds_0 = _S32;
    var _S33 : Corners_0 = read_corners_0(base_4 + u32(4));
    value_4.corner_radii_0 = _S33;
    var _S34 : CornerShapes_0 = read_corner_shapes_0(base_4 + u32(8));
    value_4.corner_shapes_0 = _S34;
    return value_4;
}

struct Hsla_0
{
     h_0 : f32,
     s_0 : f32,
     l_0 : f32,
     a_0 : f32,
};

fn read_hsla_0( base_5 : u32) -> Hsla_0
{
    var value_5 : Hsla_0;
    var _S35 : u32 = read_word_0(base_5);
    value_5.h_0 = (bitcast<f32>((_S35)));
    var _S36 : u32 = read_word_0(base_5 + u32(1));
    value_5.s_0 = (bitcast<f32>((_S36)));
    var _S37 : u32 = read_word_0(base_5 + u32(2));
    value_5.l_0 = (bitcast<f32>((_S37)));
    var _S38 : u32 = read_word_0(base_5 + u32(3));
    value_5.a_0 = (bitcast<f32>((_S38)));
    return value_5;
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

fn read_background_0( base_6 : u32) -> Background_0
{
    var value_6 : Background_0;
    var _S39 : u32 = read_word_0(base_6);
    value_6.tag_0 = _S39;
    var _S40 : u32 = read_word_0(base_6 + u32(1));
    value_6.color_space_0 = _S40;
    var _S41 : Hsla_0 = read_hsla_0(base_6 + u32(2));
    value_6.solid_0 = _S41;
    var _S42 : u32 = read_word_0(base_6 + u32(6));
    value_6.gradient_angle_or_pattern_height_0 = (bitcast<f32>((_S42)));
    value_6.stop_base_0 = base_6 + u32(7);
    var _S43 : u32 = read_word_0(base_6 + u32(47));
    value_6.stop_count_0 = _S43;
    var _S44 : u32 = read_word_0(base_6 + u32(48));
    value_6.flags_0 = _S44;
    var _S45 : u32 = read_word_0(base_6 + u32(49));
    value_6.params_0[i32(0)] = (bitcast<f32>((_S45)));
    var _S46 : u32 = read_word_0(base_6 + u32(50));
    value_6.params_0[i32(1)] = (bitcast<f32>((_S46)));
    var _S47 : u32 = read_word_0(base_6 + u32(51));
    value_6.params_0[i32(2)] = (bitcast<f32>((_S47)));
    var _S48 : u32 = read_word_0(base_6 + u32(52));
    value_6.params_0[i32(3)] = (bitcast<f32>((_S48)));
    var _S49 : u32 = read_word_0(base_6 + u32(53));
    value_6.tile_0[i32(0)] = (bitcast<f32>((_S49)));
    var _S50 : u32 = read_word_0(base_6 + u32(54));
    value_6.tile_0[i32(1)] = (bitcast<f32>((_S50)));
    var _S51 : u32 = read_word_0(base_6 + u32(55));
    value_6.tile_0[i32(2)] = (bitcast<f32>((_S51)));
    var _S52 : u32 = read_word_0(base_6 + u32(56));
    value_6.tile_0[i32(3)] = (bitcast<f32>((_S52)));
    return value_6;
}

struct PathPaint_0
{
     bounds_1 : Bounds_0,
     content_mask_0 : ContentMask_0,
     color_0 : Background_0,
     even_odd_0 : u32,
     pad_0 : u32,
};

fn read_path_paint_0( base_7 : u32) -> PathPaint_0
{
    var value_7 : PathPaint_0;
    var _S53 : Bounds_0 = read_bounds_0(base_7);
    value_7.bounds_1 = _S53;
    var _S54 : ContentMask_0 = read_content_mask_0(base_7 + u32(4));
    value_7.content_mask_0 = _S54;
    var _S55 : Background_0 = read_background_0(base_7 + u32(16));
    value_7.color_0 = _S55;
    var _S56 : u32 = read_word_0(base_7 + u32(73));
    value_7.even_odd_0 = _S56;
    var _S57 : u32 = read_word_0(base_7 + u32(74));
    value_7.pad_0 = _S57;
    return value_7;
}

fn load_path_paint_0( index_2 : u32) -> PathPaint_0
{
    var _S58 : PathPaint_0 = read_path_paint_0(globals_0.path_paint_base_0 + index_2 * u32(75));
    return _S58;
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

struct PathTileVarying_0
{
    @builtin(position) position_1 : vec4<f32>,
    @interpolate(flat) @location(0) tile_id_0 : u32,
    @interpolate(flat) @location(1) curve_box_0 : vec4<f32>,
    @interpolate(flat) @location(2) background_solid_0 : vec4<f32>,
};

@vertex
fn path_tile_vertex(@builtin(vertex_index) vertex_id_1 : u32, @builtin(instance_index) instance_id_2 : u32) -> PathTileVarying_0
{
    var _S60 : VertexIndices_0 = VertexIndices_0( vertex_id_1, instance_id_2 );
    var tile_index_0 : u32 = instance_index_1(_S60);
    var tile_1 : PathTile_0 = load_path_tile_0(tile_index_0);
    var paint_1 : PathPaint_0 = load_path_paint_0(tile_1.paint_0);
    var mask_bottom_right_0 : vec2<f32> = paint_1.content_mask_0.bounds_0.origin_0 + paint_1.content_mask_0.bounds_0.size_0;
    var top_left_3 : vec2<f32> = clamp(tile_1.top_left_0, paint_1.content_mask_0.bounds_0.origin_0, mask_bottom_right_0);
    var bottom_right_3 : vec2<f32> = clamp(tile_1.bottom_right_0, top_left_3, mask_bottom_right_0);
    var _S61 : f32;
    if(((vertex_id_1 & (u32(1)))) != u32(0))
    {
        _S61 = bottom_right_3.x;
    }
    else
    {
        _S61 = top_left_3.x;
    }
    var _S62 : f32;
    if(((vertex_id_1 & (u32(2)))) != u32(0))
    {
        _S62 = bottom_right_3.y;
    }
    else
    {
        _S62 = top_left_3.y;
    }
    var output_0 : PathTileVarying_0;
    output_0.position_1 = device_position_0(vec2<f32>(_S61, _S62));
    output_0.tile_id_0 = tile_index_0;
    output_0.curve_box_0 = vec4<f32>(tile_1.curves_top_left_0, tile_1.curves_bottom_right_0);
    output_0.background_solid_0 = hsla_to_rgba_0(paint_1.color_0.solid_0);
    return output_0;
}

struct PathCurve_0
{
     p0_0 : vec2<f32>,
     p1_0 : vec2<f32>,
     a_1 : vec2<f32>,
     b_1 : vec2<f32>,
     sign_0 : f32,
     pad_1 : u32,
};

fn read_path_curve_0( base_8 : u32) -> PathCurve_0
{
    var value_8 : PathCurve_0;
    var _S63 : u32 = read_word_0(base_8);
    var _S64 : u32 = read_word_0(base_8 + u32(1));
    value_8.p0_0 = (bitcast<vec2<f32>>((vec2<u32>(_S63, _S64))));
    var _S65 : u32 = read_word_0(base_8 + u32(2));
    var _S66 : u32 = read_word_0(base_8 + u32(3));
    value_8.p1_0 = (bitcast<vec2<f32>>((vec2<u32>(_S65, _S66))));
    var _S67 : u32 = read_word_0(base_8 + u32(4));
    var _S68 : u32 = read_word_0(base_8 + u32(5));
    value_8.a_1 = (bitcast<vec2<f32>>((vec2<u32>(_S67, _S68))));
    var _S69 : u32 = read_word_0(base_8 + u32(6));
    var _S70 : u32 = read_word_0(base_8 + u32(7));
    value_8.b_1 = (bitcast<vec2<f32>>((vec2<u32>(_S69, _S70))));
    var _S71 : u32 = read_word_0(base_8 + u32(8));
    value_8.sign_0 = (bitcast<f32>((_S71)));
    var _S72 : u32 = read_word_0(base_8 + u32(9));
    value_8.pad_1 = _S72;
    return value_8;
}

fn load_path_curve_0( index_3 : u32) -> PathCurve_0
{
    var _S73 : PathCurve_0 = read_path_curve_0(globals_0.path_curve_base_0 + index_3 * u32(10));
    return _S73;
}

fn monotone_quadratic_root_0( a_2 : f32,  b_2 : f32,  c_1 : f32,  direction_0 : f32) -> f32
{
    var denominator_0 : f32 = b_2 + direction_0 * sqrt(max(b_2 * b_2 - 4.0f * a_2 * c_1, 0.0f));
    if(denominator_0 == 0.0f)
    {
        return 0.0f;
    }
    return saturate(-2.0f * c_1 / denominator_0);
}

fn add_curve_winding_0( curve_0 : PathCurve_0,  center_0 : vec2<f32>,  winding_0 : ptr<function, vec2<f32>>,  weight_0 : ptr<function, vec2<f32>>)
{
    var _S74 : f32 = curve_0.p0_0.x;
    var _S75 : f32 = curve_0.p1_0.x;
    var _S76 : f32 = min(_S74, _S75);
    var _S77 : f32 = max(_S74, _S75);
    var _S78 : f32 = curve_0.p0_0.y;
    var _S79 : f32 = center_0.y;
    var _S80 : f32 = curve_0.p1_0.y;
    if(((_S78 <= _S79) & ((_S79 < _S80))))
    {
        var _S81 : f32 = center_0.x;
        if((_S77 <= (_S81 - 0.5f)))
        {
            (*winding_0)[i32(0)] = (*winding_0)[i32(0)] + curve_0.sign_0;
        }
        else
        {
            var t_0 : f32 = monotone_quadratic_root_0(curve_0.a_1.y, curve_0.b_1.y, _S78 - _S79, 1.0f);
            var distance_0 : f32 = _S81 - ((curve_0.a_1.x * t_0 + curve_0.b_1.x) * t_0 + _S74);
            (*winding_0)[i32(0)] = (*winding_0)[i32(0)] + curve_0.sign_0 * saturate(distance_0 + 0.5f);
            (*weight_0)[i32(0)] = max((*weight_0).x, saturate(1.0f - 2.0f * abs(distance_0)));
        }
    }
    var _S82 : f32 = center_0.x;
    if(((_S76 <= _S82) & ((_S82 < _S77))))
    {
        var direction_1 : f32;
        if((_S75 > _S74))
        {
            direction_1 = 1.0f;
        }
        else
        {
            direction_1 = -1.0f;
        }
        if((_S80 <= (_S79 - 0.5f)))
        {
            (*winding_0)[i32(1)] = (*winding_0)[i32(1)] - curve_0.sign_0 * direction_1;
        }
        else
        {
            if((_S78 < (_S79 + 0.5f)))
            {
                var t_1 : f32 = monotone_quadratic_root_0(curve_0.a_1.x, curve_0.b_1.x, _S74 - _S82, direction_1);
                var distance_1 : f32 = _S79 - ((curve_0.a_1.y * t_1 + curve_0.b_1.y) * t_1 + _S78);
                (*winding_0)[i32(1)] = (*winding_0)[i32(1)] - curve_0.sign_0 * direction_1 * saturate(distance_1 + 0.5f);
                (*weight_0)[i32(1)] = max((*weight_0).y, saturate(1.0f - 2.0f * abs(distance_1)));
            }
        }
    }
    return;
}

fn correct_for_endpoint_0( endpoint_0 : vec2<f32>,  step_0 : f32,  reference_1 : vec2<f32>,  center_1 : vec2<f32>,  winding_1 : ptr<function, vec2<f32>>)
{
    var _S83 : f32 = endpoint_0.x;
    if((_S83 <= (reference_1.x)))
    {
        var _S84 : f32 = endpoint_0.y;
        (*winding_1)[i32(0)] = (*winding_1)[i32(0)] - step_0 * (f32((_S84 <= (center_1.y))) - f32((_S84 <= (reference_1.y))));
    }
    if((((endpoint_0.y) <= (reference_1.y)) & ((_S83 <= (center_1.x)))))
    {
        (*winding_1)[i32(1)] = (*winding_1)[i32(1)] + step_0;
    }
    return;
}

fn pick_corner_radius_0( center_to_point_0 : vec2<f32>,  corner_radii_1 : Corners_0) -> f32
{
    if(((center_to_point_0.x) < 0.0f))
    {
        if(((center_to_point_0.y) < 0.0f))
        {
            return corner_radii_1.top_left_1;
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
            return corner_radii_1.bottom_right_1;
        }
    }
}

fn pick_corner_shape_0( center_to_point_1 : vec2<f32>,  shapes_0 : CornerShapes_0) -> u32
{
    var _S85 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S85 = shapes_0.top_left_2;
        }
        else
        {
            _S85 = shapes_0.bottom_left_1;
        }
        return _S85;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S85 = shapes_0.top_right_1;
    }
    else
    {
        _S85 = shapes_0.bottom_right_2;
    }
    return _S85;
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
    var _S86 : f32;
    if((x_1 <= 0.0f))
    {
        _S86 = 0.0f;
    }
    else
    {
        _S86 = exp2(e_0 * log2(x_1));
    }
    return _S86;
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
    var a_3 : vec2<f32> = vec2<f32>(r_1, 0.0f);
    var b_3 : vec2<f32> = vec2<f32>(0.0f, r_1);
    var _S87 : f32 = inset_0.x;
    var _S88 : f32 = inset_0.y;
    var start_0 : f32;
    var a_4 : vec2<f32>;
    var b_4 : vec2<f32>;
    if(((_S87 > 0.0f) | ((_S88 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S87 - _S88, - r_1, r_1);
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
        var b_5 : vec2<f32> = b_3 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S87);
        a_4 = a_3 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S88);
        b_4 = b_5;
    }
    else
    {
        a_4 = a_3;
        b_4 = b_3;
    }
    var _S89 : f32 = a_4.x;
    var _S90 : f32 = b_4.x;
    var _S91 : f32 = _S89 - _S90;
    var _S92 : f32 = b_4.y;
    var _S93 : f32 = a_4.y;
    var _S94 : f32 = _S92 - _S93;
    var axes_0 : vec2<f32> = vec2<f32>(_S91, _S94);
    if(((_S91 <= 0.0f) | ((_S94 <= 0.0f))))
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
        a_4 = (vec2<f32>(_S89, _S92) - q_0) / axes_0;
    }
    else
    {
        a_4 = (q_0 - vec2<f32>(_S90, _S93)) / axes_0;
    }
    var _S95 : vec2<f32> = max(a_4, vec2<f32>(0.0f));
    var _S96 : f32 = _S95.x;
    var _S97 : f32 = _S95.y;
    var _S98 : f32 = max(_S96, _S97);
    if((_S98 <= 0.0f))
    {
        var _S99 : f32 = min(_S91, _S94);
        if(convex_0)
        {
            start_0 = - _S99;
        }
        else
        {
            start_0 = _S99;
        }
        return start_0;
    }
    var l_1 : f32 = _S98 * shape_pow_0(shape_pow_0(_S96 / _S98, n_0) + shape_pow_0(_S97 / _S98, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S100 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S96 / l_1, _S100), shape_pow_0(_S97 / l_1, _S100));
    }
    else
    {
        slope_0 = vec2<f32>(1.0f, 1.0f);
    }
    var distance_2 : f32 = (l_1 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
    if(convex_0)
    {
        start_0 = distance_2;
    }
    else
    {
        start_0 = - distance_2;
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

fn content_mask_coverage_0( position_2 : vec2<f32>,  mask_0 : Bounds_0,  radii_0 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    if((((((((radii_0.top_left_1) == 0.0f) & (((radii_0.top_right_0) == 0.0f)))) & (((radii_0.bottom_right_1) == 0.0f)))) & (((radii_0.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_2, mask_0, radii_0, shapes_2));
}

fn content_mask_coverage_1( position_3 : vec2<f32>,  mask_1 : ContentMask_0) -> f32
{
    return content_mask_coverage_0(position_3, mask_1.bounds_0, mask_1.corner_radii_0, mask_1.corner_shapes_0);
}

fn gradient_corner_angle_0( corner_0 : u32,  size_1 : vec2<f32>) -> f32
{
    var a_5 : f32 = degrees(atan2(size_1.x, size_1.y));
    if(corner_0 == u32(0))
    {
        return a_5;
    }
    if(corner_0 == u32(1))
    {
        return 180.0f - a_5;
    }
    if(corner_0 == u32(2))
    {
        return 180.0f + a_5;
    }
    return 360.0f - a_5;
}

fn gradient_center_0( background_0 : Background_0,  box_0 : Bounds_0) -> vec2<f32>
{
    var c_2 : vec2<f32> = vec2<f32>(background_0.params_0[i32(0)], background_0.params_0[i32(1)]);
    var _S101 : vec2<f32>;
    if((((background_0.flags_0) & (u32(32)))) != u32(0))
    {
        _S101 = c_2;
    }
    else
    {
        _S101 = c_2 * box_0.size_0;
    }
    return box_0.origin_0 + _S101;
}

fn radial_radii_0( background_1 : Background_0,  center_2 : vec2<f32>,  bounds_3 : Bounds_0) -> vec2<f32>
{
    var corner_1 : vec2<f32>;
    if(((background_1.params_0[i32(2)]) >= 0.0f))
    {
        var r_2 : vec2<f32> = vec2<f32>(background_1.params_0[i32(2)], background_1.params_0[i32(3)]);
        if((((background_1.flags_0) & (u32(64)))) != u32(0))
        {
            corner_1 = r_2;
        }
        else
        {
            corner_1 = r_2 * bounds_3.size_0;
        }
        return corner_1;
    }
    var keyword_0 : u32 = u32(- background_1.params_0[i32(2)] + 0.5f);
    var ellipse_0 : bool = ((background_1.params_0[i32(3)]) > 0.5f);
    var to_start_0 : vec2<f32> = abs(center_2 - bounds_3.origin_0);
    var to_end_0 : vec2<f32> = abs(bounds_3.origin_0 + bounds_3.size_0 - center_2);
    var _S102 : vec2<f32> = min(to_start_0, to_end_0);
    var _S103 : vec2<f32> = max(to_start_0, to_end_0);
    if(keyword_0 == u32(1))
    {
        if(ellipse_0)
        {
            corner_1 = _S102;
        }
        else
        {
            corner_1 = vec2<f32>(min(_S102.x, _S102.y));
        }
        return corner_1;
    }
    if(keyword_0 == u32(2))
    {
        if(ellipse_0)
        {
            corner_1 = _S103;
        }
        else
        {
            corner_1 = vec2<f32>(max(_S103.x, _S103.y));
        }
        return corner_1;
    }
    var _S104 : bool = keyword_0 == u32(3);
    if(_S104)
    {
        corner_1 = _S102;
    }
    else
    {
        corner_1 = _S103;
    }
    if(!ellipse_0)
    {
        return vec2<f32>(length(corner_1));
    }
    var _S105 : vec2<f32>;
    if(_S104)
    {
        _S105 = _S102;
    }
    else
    {
        _S105 = _S103;
    }
    var _S106 : vec2<f32> = max(_S105, vec2<f32>(9.99999997475242708e-07f));
    return _S106 * vec2<f32>(sqrt(dot(corner_1 / _S106, corner_1 / _S106)));
}

struct LinearColorStop_0
{
     color_1 : Hsla_0,
     percentage_0 : f32,
};

fn read_linear_color_stop_0( base_9 : u32) -> LinearColorStop_0
{
    var value_9 : LinearColorStop_0;
    var _S107 : Hsla_0 = read_hsla_0(base_9);
    value_9.color_1 = _S107;
    var _S108 : u32 = read_word_0(base_9 + u32(4));
    value_9.percentage_0 = (bitcast<f32>((_S108)));
    return value_9;
}

fn gradient_stop_0( background_2 : Background_0,  index_4 : u32) -> LinearColorStop_0
{
    var _S109 : LinearColorStop_0 = read_linear_color_stop_0(background_2.stop_base_0 + index_4 * u32(5));
    return _S109;
}

fn load_gradient_stop_0( paint_id_0 : u32,  background_3 : Background_0,  index_5 : u32) -> LinearColorStop_0
{
    var _S110 : LinearColorStop_0 = gradient_stop_0(background_3, index_5);
    return _S110;
}

fn gradient_stop_position_0( paint_id_1 : u32,  background_4 : Background_0,  i_0 : u32,  line_length_0 : f32) -> f32
{
    var _S111 : LinearColorStop_0 = load_gradient_stop_0(paint_id_1, background_4, i_0);
    var p_0 : f32;
    if((((background_4.flags_0) & (((u32(1) << ((u32(16) + i_0))))))) != u32(0))
    {
        if((line_length_0 > 9.99999997475242708e-07f))
        {
            p_0 = _S111.percentage_0 / line_length_0;
        }
        else
        {
            p_0 = 0.0f;
        }
    }
    else
    {
        if((((background_4.flags_0) & (((u32(1) << ((u32(24) + i_0))))))) != u32(0))
        {
            var bits_0 : u32 = (bitcast<u32>((_S111.percentage_0)));
            var px_0 : f32 = (unpack2x16float((bits_0)).x);
            var _S112 : f32 = (unpack2x16float(((bits_0 >> (u32(16))))).x);
            if((line_length_0 > 9.99999997475242708e-07f))
            {
                p_0 = px_0 / line_length_0;
            }
            else
            {
                p_0 = 0.0f;
            }
            p_0 = _S112 + p_0;
        }
        else
        {
            p_0 = _S111.percentage_0;
        }
    }
    return p_0;
}

fn srgb_to_linear_0( color_2 : vec3<f32>) -> vec3<f32>
{
    return mix(color_2 / vec3<f32>(12.920000076293945f), pow((color_2 + vec3<f32>(0.054999999701976776f)) / vec3<f32>(1.0549999475479126f), vec3<f32>(2.4000000953674316f)), step(vec3<f32>(0.040449999272823334f), color_2));
}

fn srgb_to_oklab_0( color_3 : vec4<f32>) -> vec4<f32>
{
    var _S113 : vec4<f32> = vec4<f32>(srgb_to_linear_0(color_3.xyz), color_3.w);
    var _S114 : f32 = _S113.x;
    var _S115 : f32 = _S113.y;
    var _S116 : f32 = _S113.z;
    var l_2 : f32 = pow(0.41222146153450012f * _S114 + 0.53633254766464233f * _S115 + 0.051445994526147842f * _S116, 0.3333333432674408f);
    var m_1 : f32 = pow(0.21190349757671356f * _S114 + 0.68069952726364136f * _S115 + 0.10739696025848389f * _S116, 0.3333333432674408f);
    var s_2 : f32 = pow(0.088302463293075562f * _S114 + 0.28171885013580322f * _S115 + 0.6299787163734436f * _S116, 0.3333333432674408f);
    return vec4<f32>(0.21045425534248352f * l_2 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_2, 1.9779984951019287f * l_2 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_2, 0.025904037058353424f * l_2 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_2, _S113.w);
}

fn gradient_stop_color_0( paint_id_2 : u32,  background_5 : Background_0,  i_1 : u32) -> vec4<f32>
{
    var _S117 : LinearColorStop_0 = load_gradient_stop_0(paint_id_2, background_5, i_1);
    if(((background_5.color_space_0) >= u32(2)))
    {
        return vec4<f32>(_S117.color_1.h_0, _S117.color_1.s_0, _S117.color_1.l_0, _S117.color_1.a_0);
    }
    var c_3 : vec4<f32> = hsla_to_rgba_0(_S117.color_1);
    var c_4 : vec4<f32>;
    if((background_5.color_space_0) == u32(1))
    {
        c_4 = srgb_to_oklab_0(c_3);
    }
    else
    {
        c_4 = c_3;
    }
    return c_4;
}

fn css_borrow_0( a_6 : f32,  b_6 : f32) -> f32
{
    if((a_6 > -9.99999998050644787e+18f))
    {
        return a_6;
    }
    if((b_6 > -9.99999998050644787e+18f))
    {
        return b_6;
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
    var _S118 : f32 = lab_1.x;
    if((_S118 >= 1.0f))
    {
        return vec3<f32>(1.0f);
    }
    if((_S118 <= 0.0f))
    {
        return vec3<f32>(0.0f);
    }
    if(((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f))
    {
        return clipped_0;
    }
    var _S119 : vec2<f32> = lab_1.yz;
    var hi_0 : f32 = length(_S119);
    var _S120 : vec2<f32> = _S119 / vec2<f32>(max(hi_0, 9.99999993922529029e-09f));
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
        var candidate_0 : vec3<f32> = vec3<f32>(_S118, _S120 * vec2<f32>(mid_0));
        var test_rgb_0 : vec3<f32> = css_from_ok_0(candidate_0);
        var _S121 : vec3<f32> = saturate(test_rgb_0);
        if((inside_0 & ((all((test_rgb_0 == _S121))))))
        {
            lo_0 = mid_0;
            j_0 = j_0 + u32(1);
            continue;
        }
        var delta_0 : f32 = distance(css_to_ok_0(_S121), candidate_0);
        var hi_2 : f32;
        var lo_1 : f32;
        var inside_1 : bool;
        if((delta_0 < 0.019999999552965164f))
        {
            if(((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f))
            {
                clipped_1 = _S121;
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
        clipped_1 = _S121;
        j_0 = j_0 + u32(1);
    }
    return clipped_1;
}

fn linear_to_srgb_0( color_4 : vec3<f32>) -> vec3<f32>
{
    return mix(color_4 * vec3<f32>(12.920000076293945f), vec3<f32>(1.0549999475479126f) * pow(abs(color_4), vec3<f32>(0.4166666567325592f)) - vec3<f32>(0.054999999701976776f), step(vec3<f32>(0.0031308000907301903f), color_4));
}

fn css_rgb_0( value_10 : vec3<f32>,  space_0 : u32) -> vec3<f32>
{
    if((space_0 >= u32(8)))
    {
        var _S122 : vec3<f32> = vec3<f32>(1.0f);
        var hue_0 : vec3<f32> = saturate(abs(fract(vec3<f32>((value_10.z / 360.0f)) + vec3<f32>(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * vec3<f32>(6.0f) - vec3<f32>(3.0f)) - _S122);
        var x_2 : f32 = 0.0099999997764825821f * value_10.x;
        var y_0 : f32 = 0.0099999997764825821f * value_10.y;
        if(space_0 == u32(8))
        {
            return vec3<f32>(y_0) + (hue_0 * vec3<f32>(2.0f) - _S122) * vec3<f32>((x_2 * min(y_0, 1.0f - y_0)));
        }
        var _S123 : f32 = x_2 + y_0;
        if((_S123 >= 1.0f))
        {
            return vec3<f32>((x_2 / _S123));
        }
        return hue_0 * vec3<f32>((1.0f - x_2 - y_0)) + vec3<f32>(x_2);
    }
    var v_3 : vec3<f32>;
    if((space_0 >= u32(6)))
    {
        var h_3 : f32 = value_10.z * 0.01745329238474369f;
        var _S124 : f32 = value_10.y;
        v_3 = vec3<f32>(value_10.x, _S124 * cos(h_3), _S124 * sin(h_3));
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

fn css_pair_0( left_0 : vec4<f32>,  right_0 : vec4<f32>,  t_2 : f32,  space_1 : u32,  method_0 : u32) -> vec4<f32>
{
    var _S125 : f32 = left_0.x;
    var _S126 : f32 = right_0.x;
    var _S127 : f32 = css_borrow_0(_S125, _S126);
    var _S128 : f32 = left_0.y;
    var _S129 : f32 = right_0.y;
    var _S130 : f32 = css_borrow_0(_S128, _S129);
    var _S131 : f32 = left_0.z;
    var _S132 : f32 = right_0.z;
    var _S133 : f32 = css_borrow_0(_S131, _S132);
    var _S134 : f32 = left_0.w;
    var _S135 : f32 = right_0.w;
    var _S136 : f32 = css_borrow_0(_S134, _S135);
    var _S137 : f32 = css_borrow_0(_S126, _S125);
    var _S138 : f32 = css_borrow_0(_S129, _S128);
    var _S139 : f32 = css_borrow_0(_S132, _S131);
    var _S140 : f32 = css_borrow_0(_S135, _S134);
    var alpha_0 : f32 = mix(_S136, _S140, t_2);
    if((alpha_0 <= 0.0f))
    {
        return vec4<f32>(0.0f);
    }
    var v_4 : vec3<f32> = mix(vec3<f32>(_S127, _S130, _S133) * vec3<f32>(_S136), vec3<f32>(_S137, _S138, _S139) * vec3<f32>(_S140), vec3<f32>(t_2)) / vec3<f32>(alpha_0);
    if(((space_1 >= u32(6)) & ((((_S131 > -9.99999998050644787e+18f) | ((_S132 > -9.99999998050644787e+18f)))))))
    {
        var d_1 : f32 = _S139 - _S133;
        var _S141 : bool = method_0 == u32(0);
        var _S142 : bool = method_0 == u32(1);
        var _S143 : bool = (d_1 > 0.0f);
        var d_2 : f32;
        if((((((_S141 & ((d_1 > 180.0f)))) | (((((_S142 & (_S143))) & ((d_1 < 180.0f))))))) | ((((method_0 == u32(3)) & (_S143))))))
        {
            d_2 = d_1 - 360.0f;
        }
        else
        {
            if((((((_S141 & ((d_1 < -180.0f)))) | (((((_S142 & ((d_1 > -180.0f)))) & ((d_1 <= 0.0f))))))) | ((((method_0 == u32(2)) & ((d_1 < 0.0f)))))))
            {
                d_2 = d_1 + 360.0f;
            }
            else
            {
                d_2 = d_1;
            }
        }
        v_4[i32(2)] = _S133 + t_2 * d_2;
    }
    if((space_1 >= u32(2)))
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return vec4<f32>(v_4, alpha_0);
}

fn oklab_to_srgb_0( color_5 : vec4<f32>) -> vec4<f32>
{
    var _S144 : f32 = color_5.x;
    var _S145 : f32 = color_5.y;
    var _S146 : f32 = color_5.z;
    var l_3 : f32 = _S144 + 0.39633777737617493f * _S145 + 0.21580375730991364f * _S146;
    var m_2 : f32 = _S144 - 0.10556134581565857f * _S145 - 0.063854172825813293f * _S146;
    var s_3 : f32 = _S144 - 0.089484177529811859f * _S145 - 1.2914855480194092f * _S146;
    var l_4 : f32 = l_3 * l_3 * l_3;
    var m_3 : f32 = m_2 * m_2 * m_2;
    var s_4 : f32 = s_3 * s_3 * s_3;
    return vec4<f32>(linear_to_srgb_0(vec3<f32>(4.0767416954040527f * l_4 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_4, -1.2684379816055298f * l_4 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_4, -0.0041960864327847958f * l_4 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_4)), color_5.w);
}

fn gradient_ramp_0( paint_id_3 : u32,  background_6 : Background_0,  t_3 : f32,  line_length_1 : f32) -> vec4<f32>
{
    var _S147 : u32 = min(background_6.stop_count_0, u32(8));
    if(_S147 == u32(0))
    {
        return vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f);
    }
    var first_0 : f32 = gradient_stop_position_0(paint_id_3, background_6, u32(0), line_length_1);
    var _S148 : f32;
    if((((background_6.flags_0) & (u32(1)))) != u32(0))
    {
        var last_0 : f32 = gradient_stop_position_0(paint_id_3, background_6, _S147 - u32(1), line_length_1);
        var span_0 : f32 = last_0 - first_0;
        if((span_0 > 9.99999997475242708e-07f))
        {
            _S148 = first_0 + fract((t_3 - first_0) / span_0) * span_0;
        }
        else
        {
            _S148 = t_3;
        }
    }
    else
    {
        _S148 = t_3;
    }
    var _S149 : u32 = min(u32(1), _S147 - u32(1));
    var prev_0 : f32;
    var local_0 : f32;
    var local_1 : f32;
    var start_1 : u32;
    var low_0 : u32;
    var high_0 : u32;
    if((((background_6.flags_0) & (u32(16384)))) != u32(0))
    {
        start_1 = u32(0);
        prev_0 = first_0;
        low_0 = u32(0);
        high_0 = _S149;
        local_0 = 0.0f;
        var j_1 : u32 = u32(1);
        loop
        {
            if((j_1 < u32(8)))
            {
            }
            else
            {
                local_1 = local_0;
                break;
            }
            if((j_1 >= _S147))
            {
                local_1 = local_0;
                break;
            }
            var _S150 : LinearColorStop_0 = load_gradient_stop_0(paint_id_3, background_6, j_1);
            if(((_S150.color_1.h_0) < -1.50000003006131601e+20f))
            {
                local_1 = local_0;
                var _S151 : u32 = j_1 + u32(1);
                local_0 = local_1;
                j_1 = _S151;
                continue;
            }
            var end_pos_0 : f32 = gradient_stop_position_0(paint_id_3, background_6, j_1, line_length_1);
            var _S152 : f32 = _S148 + 9.99999997475242708e-07f;
            if((_S152 >= end_pos_0))
            {
                local_1 = 1.0f;
            }
            else
            {
                if((_S148 > prev_0))
                {
                    var _S153 : f32 = end_pos_0 - prev_0;
                    var local_2 : f32 = (_S148 - prev_0) / _S153;
                    if((j_1 > (start_1 + u32(1))))
                    {
                        var _S154 : f32 = gradient_stop_position_0(paint_id_3, background_6, j_1 - u32(1), line_length_1);
                        var hint_0 : f32 = (_S154 - prev_0) / _S153;
                        if((hint_0 <= 0.0f))
                        {
                            local_1 = 1.0f;
                        }
                        else
                        {
                            if((hint_0 >= 1.0f))
                            {
                                local_1 = 0.0f;
                            }
                            else
                            {
                                local_1 = pow(local_2, -1.0f / log2(hint_0));
                            }
                        }
                    }
                    else
                    {
                        local_1 = local_2;
                    }
                }
                else
                {
                    local_1 = 0.0f;
                }
            }
            if((_S152 < end_pos_0))
            {
                low_0 = start_1;
                high_0 = j_1;
                break;
            }
            var _S155 : u32 = start_1;
            start_1 = j_1;
            prev_0 = end_pos_0;
            low_0 = _S155;
            high_0 = j_1;
            var _S151 : u32 = j_1 + u32(1);
            local_0 = local_1;
            j_1 = _S151;
        }
    }
    else
    {
        prev_0 = first_0;
        start_1 = u32(0);
        low_0 = _S149;
        local_0 = 0.0f;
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
            if(((high_0 >= _S147) | (((_S148 + 9.99999997475242708e-07f) < prev_0))))
            {
                break;
            }
            var pos_0 : f32 = gradient_stop_position_0(paint_id_3, background_6, high_0, line_length_1);
            var _S156 : u32 = high_0 - u32(1);
            if((pos_0 > (prev_0 + 9.99999997475242708e-07f)))
            {
                local_0 = saturate((_S148 - prev_0) / (pos_0 - prev_0));
            }
            else
            {
                local_0 = 1.0f;
            }
            var _S157 : u32 = high_0 + u32(1);
            prev_0 = pos_0;
            start_1 = _S156;
            low_0 = high_0;
            high_0 = _S157;
        }
        var _S158 : u32 = low_0;
        low_0 = start_1;
        high_0 = _S158;
        local_1 = local_0;
    }
    var _S159 : vec4<f32> = gradient_stop_color_0(paint_id_3, background_6, low_0);
    var _S160 : vec4<f32> = gradient_stop_color_0(paint_id_3, background_6, high_0);
    var color_6 : vec4<f32> = css_pair_0(_S159, _S160, local_1, background_6.color_space_0, ((((background_6.flags_0) >> (u32(12)))) & (u32(3))));
    if((background_6.color_space_0) == u32(1))
    {
        return oklab_to_srgb_0(color_6);
    }
    return color_6;
}

fn gradient_dither_0( color_7 : vec4<f32>,  position_4 : vec2<f32>) -> vec4<f32>
{
    var _S161 : vec4<f32> = color_7;
    if(((color_7.w) <= 0.0f))
    {
        return _S161;
    }
    var seed_0 : vec2<f32> = position_4 * vec2<f32>(0.6180340051651001f);
    var tri_0 : f32 = fract(sin(dot(seed_0, vec2<f32>(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + fract(sin(dot(seed_0, vec2<f32>(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    var _S162 : vec3<f32> = _S161.xyz + vec3<f32>((tri_0 * 2.0f / 255.0f));
    _S161.x = _S162.x;
    _S161.y = _S162.y;
    _S161.z = _S162.z;
    _S161[i32(3)] = _S161[i32(3)] + tri_0 * 3.0f / 255.0f;
    return _S161;
}

fn gradient_color_0( paint_id_4 : u32,  background_7 : Background_0,  position_5 : vec2<f32>,  bounds_4 : Bounds_0,  solid_color_0 : vec4<f32>) -> vec4<f32>
{
    var _S163 : vec4<f32> = solid_color_0;
    var box_1 : Bounds_0 = bounds_4;
    var _S164 : vec2<f32>;
    if((((background_7.flags_0) & (u32(2)))) != u32(0))
    {
        var tile_size_0 : vec2<f32> = vec2<f32>(background_7.tile_0[i32(0)], background_7.tile_0[i32(1)]);
        if((((background_7.flags_0) & (u32(128)))) != u32(0))
        {
            tile_size_0[i32(0)] = tile_size_0[i32(0)] * bounds_4.size_0.x;
        }
        if((((background_7.flags_0) & (u32(256)))) != u32(0))
        {
            tile_size_0[i32(1)] = tile_size_0[i32(1)] * bounds_4.size_0.y;
        }
        tile_size_0 = max(tile_size_0, vec2<f32>(0.0010000000474974513f));
        var tile_offset_0 : vec2<f32> = vec2<f32>(background_7.tile_0[i32(2)], background_7.tile_0[i32(3)]);
        if((((background_7.flags_0) & (u32(512)))) != u32(0))
        {
            tile_offset_0[i32(0)] = tile_offset_0[i32(0)] * (bounds_4.size_0.x - tile_size_0.x);
        }
        if((((background_7.flags_0) & (u32(1024)))) != u32(0))
        {
            tile_offset_0[i32(1)] = tile_offset_0[i32(1)] * (bounds_4.size_0.y - tile_size_0.y);
        }
        var relative_0 : vec2<f32> = position_5 - bounds_4.origin_0 - tile_offset_0;
        var _S165 : f32 = relative_0.x;
        var _S166 : f32 = relative_0.y;
        if((((((((background_7.flags_0) & (u32(8)))) != u32(0)) & ((((_S165 < 0.0f) | ((_S165 >= (tile_size_0.x)))))))) | (((((((background_7.flags_0) & (u32(16)))) != u32(0)) & ((((_S166 < 0.0f) | ((_S166 >= (tile_size_0.y)))))))))))
        {
            return vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f);
        }
        var _S167 : vec2<f32> = bounds_4.origin_0 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        box_1.size_0 = tile_size_0;
        _S164 = _S167;
    }
    else
    {
        _S164 = position_5;
    }
    var t_4 : f32;
    var line_length_2 : f32;
    switch(background_7.tag_0)
    {
    default :
        {
            return _S163;
        }
    case u32(1):
        {
            if((((background_7.flags_0) & (u32(4)))) != u32(0))
            {
                t_4 = gradient_corner_angle_0(u32(background_7.gradient_angle_or_pattern_height_0), box_1.size_0);
            }
            else
            {
                t_4 = background_7.gradient_angle_or_pattern_height_0;
            }
            var radians_0 : f32 = ((((t_4)) % ((360.0f)))) * 0.01745329238474369f;
            var _S168 : f32 = sin(radians_0);
            var _S169 : f32 = cos(radians_0);
            var line_length_3 : f32 = abs(box_1.size_0.x * _S168) + abs(box_1.size_0.y * _S169);
            t_4 = dot(_S164 - (box_1.origin_0 + box_1.size_0 * vec2<f32>(0.5f)), vec2<f32>(_S168, - _S169)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
        }
    case u32(4):
        {
            var center_3 : vec2<f32> = gradient_center_0(background_7, box_1);
            var _S170 : vec2<f32> = max(radial_radii_0(background_7, center_3, box_1), vec2<f32>(9.99999997475242708e-07f));
            var _S171 : f32 = max(_S170.x, _S170.y);
            t_4 = length((_S164 - center_3) / _S170);
            line_length_2 = _S171;
        }
    case u32(5):
        {
            var spoke_0 : vec2<f32> = _S164 - gradient_center_0(background_7, box_1);
            t_4 = fract((atan2(spoke_0.x, - spoke_0.y) - background_7.gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
        }
    case u32(2):
        {
            var pattern_width_0 : f32 = background_7.gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            var pattern_height_0 : f32 = pattern_width_0 + ((((background_7.gradient_angle_or_pattern_height_0)) % ((65535.0f)))) / 255.0f;
            var _S172 : f32 = sin(0.78539818525314331f);
            var pattern_period_0 : f32 = pattern_height_0 * _S172;
            var pattern_0 : f32 = ((((dot(_S164 - bounds_4.origin_0, vec2<f32>(cos(0.78539818525314331f), _S172)))) % ((pattern_period_0))));
            _S163[i32(3)] = _S163[i32(3)] * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S163;
        }
    case u32(3):
        {
            var relative_position_0 : vec2<f32> = _S164 - bounds_4.origin_0;
            _S163[i32(3)] = _S163[i32(3)] * saturate(((((floor(relative_position_0.x / background_7.gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_7.gradient_angle_or_pattern_height_0))) % ((2.0f)))));
            return _S163;
        }
    }
    var _S173 : vec4<f32> = gradient_ramp_0(paint_id_4, background_7, t_4, line_length_2);
    return gradient_dither_0(_S173, _S164);
}

fn blend_color_0( color_8 : vec4<f32>,  coverage_0 : f32) -> vec4<f32>
{
    var _S174 : vec4<f32> = color_8;
    _S174[i32(3)] = _S174[i32(3)] * coverage_0;
    if((globals_0.premultiplied_alpha_0) != u32(0))
    {
        var _S175 : vec3<f32> = _S174.xyz * vec3<f32>(_S174.w);
        _S174.x = _S175.x;
        _S174.y = _S175.y;
        _S174.z = _S175.z;
    }
    return _S174;
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) tile_id_1 : u32,
    @interpolate(flat) @location(1) curve_box_1 : vec4<f32>,
    @interpolate(flat) @location(2) background_solid_1 : vec4<f32>,
};

@fragment
fn path_tile_fragment( _S176 : pixelInput_0, @builtin(position) position_6 : vec4<f32>) -> pixelOutput_0
{
    var tile_2 : PathTile_0 = load_path_tile_0(_S176.tile_id_1);
    var paint_2 : PathPaint_0 = load_path_paint_0(tile_2.paint_0);
    var _S177 : vec2<f32> = position_6.xy;
    var center_4 : vec2<f32> = floor(_S177) + vec2<f32>(0.5f);
    var coverage_1 : f32;
    if(((all(((center_4 >= (_S176.curve_box_1.xy))))) & ((all(((center_4 <= (_S176.curve_box_1.zw))))))))
    {
        var winding_2 : vec2<f32> = vec2<f32>(f32(tile_2.backdrop_0));
        var weight_1 : vec2<f32> = vec2<f32>(0.0f, 0.0f);
        var i_2 : u32 = u32(0);
        loop
        {
            if((i_2 < (tile_2.curve_count_0)))
            {
            }
            else
            {
                break;
            }
            var curve_1 : PathCurve_0 = load_path_curve_0(tile_2.curve_start_0 + i_2);
            if(((min(curve_1.p0_0.x, curve_1.p1_0.x)) >= (center_4.x + 0.5f)))
            {
                break;
            }
            if(((curve_1.p0_0.y) < (center_4.y + 0.5f)))
            {
                add_curve_winding_0(curve_1, center_4, &(winding_2), &(weight_1));
                correct_for_endpoint_0(curve_1.p0_0, curve_1.sign_0, tile_2.reference_0, center_4, &(winding_2));
                correct_for_endpoint_0(curve_1.p1_0, - curve_1.sign_0, tile_2.reference_0, center_4, &(winding_2));
            }
            i_2 = i_2 + u32(1);
        }
        var _S178 : f32 = max(abs(dot(winding_2, weight_1)) / max(weight_1.x + weight_1.y, 1.52587890625e-05f), min(abs(winding_2.x), abs(winding_2.y)));
        if((paint_2.even_odd_0) != u32(0))
        {
            coverage_1 = 1.0f - abs(1.0f - fract(_S178 * 0.5f) * 2.0f);
        }
        else
        {
            coverage_1 = saturate(_S178);
        }
    }
    else
    {
        coverage_1 = 1.0f;
    }
    var coverage_2 : f32 = coverage_1 * content_mask_coverage_1(_S177, paint_2.content_mask_0);
    if(coverage_2 == 0.0f)
    {
        var _S179 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f) );
        return _S179;
    }
    var color_9 : vec4<f32> = gradient_color_0(tile_2.paint_0, paint_2.color_0, _S177, paint_2.bounds_1, _S176.background_solid_1);
    var _S180 : pixelOutput_0 = pixelOutput_0( blend_color_0(color_9, coverage_2) );
    return _S180;
}
