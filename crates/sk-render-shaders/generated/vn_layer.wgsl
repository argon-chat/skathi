@binding(0) @group(1) var<storage, read> words_0 : array<u32>;

struct WgpuGlobals_0
{
     viewport_size_0 : vec2<f32>,
     premultiplied_alpha_0 : u32,
     path_tile_base_0 : u32,
     path_curve_base_0 : u32,
     path_paint_base_0 : u32,
};

@binding(0) @group(0) var<uniform> globals_0 : WgpuGlobals_0;
@binding(1) @group(2) var layer_sampler_0 : sampler;

@binding(0) @group(2) var layer_source_0 : texture_2d<f32>;

@binding(0) @group(3) var mask_source_0 : texture_2d<f32>;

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

struct Bounds_0
{
     origin_0 : vec2<f32>,
     size_0 : vec2<f32>,
};

fn read_bounds_0( base_0 : u32) -> Bounds_0
{
    var value_0 : Bounds_0;
    value_0.origin_0 = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_0), read_word_0(base_0 + u32(1))))));
    value_0.size_0 = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_0 + u32(2)), read_word_0(base_0 + u32(3))))));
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
    value_1.top_left_0 = (bitcast<f32>((read_word_0(base_1))));
    value_1.top_right_0 = (bitcast<f32>((read_word_0(base_1 + u32(1)))));
    value_1.bottom_right_0 = (bitcast<f32>((read_word_0(base_1 + u32(2)))));
    value_1.bottom_left_0 = (bitcast<f32>((read_word_0(base_1 + u32(3)))));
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
    value_2.top_left_1 = read_word_0(base_2);
    value_2.top_right_1 = read_word_0(base_2 + u32(1));
    value_2.bottom_right_1 = read_word_0(base_2 + u32(2));
    value_2.bottom_left_1 = read_word_0(base_2 + u32(3));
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
    value_3.bounds_0 = read_bounds_0(base_3);
    value_3.corner_radii_0 = read_corners_0(base_3 + u32(4));
    value_3.corner_shapes_0 = read_corner_shapes_0(base_3 + u32(8));
    return value_3;
}

struct VnLayer_0
{
     order_0 : u32,
     group_0 : u32,
     segment_start_0 : u32,
     segment_count_0 : u32,
     fill_rule_0 : u32,
     pad_0 : array<u32, i32(3)>,
     color_matrix_0 : array<f32, i32(20)>,
     bounds_1 : Bounds_0,
     content_mask_0 : ContentMask_0,
     snapshot_0 : array<u32, i32(2)>,
     flags_0 : u32,
     opacity_0 : f32,
     source_rect_0 : array<f32, i32(4)>,
     source_transform_0 : array<f32, i32(8)>,
};

fn read_vn_layer_0( base_4 : u32) -> VnLayer_0
{
    var value_4 : VnLayer_0;
    value_4.order_0 = read_word_0(base_4);
    value_4.group_0 = read_word_0(base_4 + u32(1));
    value_4.segment_start_0 = read_word_0(base_4 + u32(2));
    value_4.segment_count_0 = read_word_0(base_4 + u32(3));
    value_4.fill_rule_0 = read_word_0(base_4 + u32(4));
    value_4.pad_0[i32(0)] = read_word_0(base_4 + u32(5));
    value_4.pad_0[i32(1)] = read_word_0(base_4 + u32(6));
    value_4.pad_0[i32(2)] = read_word_0(base_4 + u32(7));
    value_4.color_matrix_0[i32(0)] = (bitcast<f32>((read_word_0(base_4 + u32(8)))));
    value_4.color_matrix_0[i32(1)] = (bitcast<f32>((read_word_0(base_4 + u32(9)))));
    value_4.color_matrix_0[i32(2)] = (bitcast<f32>((read_word_0(base_4 + u32(10)))));
    value_4.color_matrix_0[i32(3)] = (bitcast<f32>((read_word_0(base_4 + u32(11)))));
    value_4.color_matrix_0[i32(4)] = (bitcast<f32>((read_word_0(base_4 + u32(12)))));
    value_4.color_matrix_0[i32(5)] = (bitcast<f32>((read_word_0(base_4 + u32(13)))));
    value_4.color_matrix_0[i32(6)] = (bitcast<f32>((read_word_0(base_4 + u32(14)))));
    value_4.color_matrix_0[i32(7)] = (bitcast<f32>((read_word_0(base_4 + u32(15)))));
    value_4.color_matrix_0[i32(8)] = (bitcast<f32>((read_word_0(base_4 + u32(16)))));
    value_4.color_matrix_0[i32(9)] = (bitcast<f32>((read_word_0(base_4 + u32(17)))));
    value_4.color_matrix_0[i32(10)] = (bitcast<f32>((read_word_0(base_4 + u32(18)))));
    value_4.color_matrix_0[i32(11)] = (bitcast<f32>((read_word_0(base_4 + u32(19)))));
    value_4.color_matrix_0[i32(12)] = (bitcast<f32>((read_word_0(base_4 + u32(20)))));
    value_4.color_matrix_0[i32(13)] = (bitcast<f32>((read_word_0(base_4 + u32(21)))));
    value_4.color_matrix_0[i32(14)] = (bitcast<f32>((read_word_0(base_4 + u32(22)))));
    value_4.color_matrix_0[i32(15)] = (bitcast<f32>((read_word_0(base_4 + u32(23)))));
    value_4.color_matrix_0[i32(16)] = (bitcast<f32>((read_word_0(base_4 + u32(24)))));
    value_4.color_matrix_0[i32(17)] = (bitcast<f32>((read_word_0(base_4 + u32(25)))));
    value_4.color_matrix_0[i32(18)] = (bitcast<f32>((read_word_0(base_4 + u32(26)))));
    value_4.color_matrix_0[i32(19)] = (bitcast<f32>((read_word_0(base_4 + u32(27)))));
    value_4.bounds_1 = read_bounds_0(base_4 + u32(28));
    value_4.content_mask_0 = read_content_mask_0(base_4 + u32(32));
    value_4.snapshot_0[i32(0)] = read_word_0(base_4 + u32(44));
    value_4.snapshot_0[i32(1)] = read_word_0(base_4 + u32(45));
    value_4.flags_0 = read_word_0(base_4 + u32(46));
    value_4.opacity_0 = (bitcast<f32>((read_word_0(base_4 + u32(47)))));
    value_4.source_rect_0[i32(0)] = (bitcast<f32>((read_word_0(base_4 + u32(48)))));
    value_4.source_rect_0[i32(1)] = (bitcast<f32>((read_word_0(base_4 + u32(49)))));
    value_4.source_rect_0[i32(2)] = (bitcast<f32>((read_word_0(base_4 + u32(50)))));
    value_4.source_rect_0[i32(3)] = (bitcast<f32>((read_word_0(base_4 + u32(51)))));
    value_4.source_transform_0[i32(0)] = (bitcast<f32>((read_word_0(base_4 + u32(52)))));
    value_4.source_transform_0[i32(1)] = (bitcast<f32>((read_word_0(base_4 + u32(53)))));
    value_4.source_transform_0[i32(2)] = (bitcast<f32>((read_word_0(base_4 + u32(54)))));
    value_4.source_transform_0[i32(3)] = (bitcast<f32>((read_word_0(base_4 + u32(55)))));
    value_4.source_transform_0[i32(4)] = (bitcast<f32>((read_word_0(base_4 + u32(56)))));
    value_4.source_transform_0[i32(5)] = (bitcast<f32>((read_word_0(base_4 + u32(57)))));
    value_4.source_transform_0[i32(6)] = (bitcast<f32>((read_word_0(base_4 + u32(58)))));
    value_4.source_transform_0[i32(7)] = (bitcast<f32>((read_word_0(base_4 + u32(59)))));
    return value_4;
}

fn load_vn_layer_0( index_1 : u32) -> VnLayer_0
{
    return read_vn_layer_0(index_1 * u32(60));
}

fn unit_vertex_0( vertex_id_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_1 & (u32(1)))), 0.5f * f32((vertex_id_1 & (u32(2)))));
}

fn device_position_0( position_0 : vec2<f32>) -> vec4<f32>
{
    return vec4<f32>(position_0 / globals_0.viewport_size_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct LayerVarying_0
{
    @builtin(position) position_1 : vec4<f32>,
    @interpolate(flat) @location(0) layer_id_0 : u32,
};

@vertex
fn vn_layer_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> LayerVarying_0
{
    var _S1 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var output_0 : LayerVarying_0;
    var _S2 : u32 = instance_index_1(_S1);
    output_0.layer_id_0 = _S2;
    var _S3 : VnLayer_0 = load_vn_layer_0(_S2);
    output_0.position_1 = device_position_0(_S3.bounds_1.origin_0 + unit_vertex_0(vertex_id_2) * _S3.bounds_1.size_0);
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
    var _S4 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S4 = shapes_0.top_left_1;
        }
        else
        {
            _S4 = shapes_0.bottom_left_1;
        }
        return _S4;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S4 = shapes_0.top_right_1;
    }
    else
    {
        _S4 = shapes_0.bottom_right_1;
    }
    return _S4;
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

fn shape_pow_0( x_0 : f32,  e_0 : f32) -> f32
{
    var _S5 : f32;
    if((x_0 <= 0.0f))
    {
        _S5 = 0.0f;
    }
    else
    {
        _S5 = exp2(e_0 * log2(x_0));
    }
    return _S5;
}

fn shaped_corner_piece_0( q_0 : vec2<f32>,  r_0 : f32,  word_1 : u32,  inset_0 : vec2<f32>) -> f32
{
    var code_0 : u32 = (word_1 & (u32(4095)));
    if(((((code_0 == u32(0)) | ((code_0 == u32(4095))))) | ((r_0 <= 0.0f))))
    {
        return -3.00000000549775576e+38f;
    }
    var h_0 : f32 = f32(code_0 - u32(1)) / 4094.0f;
    var convex_0 : bool = (h_0 >= 0.5f);
    var a_0 : vec2<f32> = vec2<f32>(r_0, 0.0f);
    var b_0 : vec2<f32> = vec2<f32>(0.0f, r_0);
    var _S6 : f32 = inset_0.x;
    var _S7 : f32 = inset_0.y;
    var start_0 : f32;
    var a_1 : vec2<f32>;
    var b_1 : vec2<f32>;
    if(((_S6 > 0.0f) | ((_S7 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_0 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S6 - _S7, - r_0, r_0);
        if(((h_0 <= 0.5f) & (((abs(d_0)) >= r_0))))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_0 != 0.0f)
        {
            var s_0 : f32 = sqrt(2.0f * r_0 * r_0 - d_0 * d_0);
            var bevel_0 : f32 = (s_0 - d_0) / (2.0f * s_0);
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
        var b_2 : vec2<f32> = b_0 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S6);
        a_1 = a_0 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S7);
        b_1 = b_2;
    }
    else
    {
        a_1 = a_0;
        b_1 = b_0;
    }
    var _S8 : f32 = a_1.x;
    var _S9 : f32 = b_1.x;
    var _S10 : f32 = _S8 - _S9;
    var _S11 : f32 = b_1.y;
    var _S12 : f32 = a_1.y;
    var _S13 : f32 = _S11 - _S12;
    var axes_0 : vec2<f32> = vec2<f32>(_S10, _S13);
    if(((_S10 <= 0.0f) | ((_S13 <= 0.0f))))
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
    var n_0 : f32 = -0.69314718246459961f / min(log(start_0), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_1 = (vec2<f32>(_S8, _S11) - q_0) / axes_0;
    }
    else
    {
        a_1 = (q_0 - vec2<f32>(_S9, _S12)) / axes_0;
    }
    var _S14 : vec2<f32> = max(a_1, vec2<f32>(0.0f));
    var _S15 : f32 = _S14.x;
    var _S16 : f32 = _S14.y;
    var _S17 : f32 = max(_S15, _S16);
    if((_S17 <= 0.0f))
    {
        var _S18 : f32 = min(_S10, _S13);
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
    var l_0 : f32 = _S17 * shape_pow_0(shape_pow_0(_S15 / _S17, n_0) + shape_pow_0(_S16 / _S17, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S19 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S15 / l_0, _S19), shape_pow_0(_S16 / l_0, _S19));
    }
    else
    {
        slope_0 = vec2<f32>(1.0f, 1.0f);
    }
    var distance_0 : f32 = (l_0 - 1.0f) / max(length(slope_0 / axes_0), 9.99999997475242708e-07f);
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

fn content_mask_coverage_0( position_2 : vec2<f32>,  mask_0 : Bounds_0,  radii_0 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    if((((((((radii_0.top_left_0) == 0.0f) & (((radii_0.top_right_0) == 0.0f)))) & (((radii_0.bottom_right_0) == 0.0f)))) & (((radii_0.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_2, mask_0, radii_0, shapes_2));
}

fn sample_snapshot_0( source_0 : texture_2d<f32>,  uv_0 : vec2<f32>) -> vec4<f32>
{
    return (textureSampleLevel((source_0), (layer_sampler_0), (uv_0), (0.0f)));
}

fn snapshot_color_0( layer_0 : VnLayer_0,  position_3 : vec2<f32>,  mask_1 : f32) -> vec4<f32>
{
    var local_0 : vec2<f32> = vec2<f32>(dot(vec2<f32>(layer_0.source_transform_0[i32(0)], layer_0.source_transform_0[i32(1)]), position_3) + layer_0.source_transform_0[i32(2)], dot(vec2<f32>(layer_0.source_transform_0[i32(4)], layer_0.source_transform_0[i32(5)]), position_3) + layer_0.source_transform_0[i32(6)]) - vec2<f32>(layer_0.source_rect_0[i32(0)], layer_0.source_rect_0[i32(1)]);
    var _S20 : f32 = local_0.x;
    var _S21 : f32 = local_0.y;
    return sample_snapshot_0(layer_source_0, local_0 / vec2<f32>(layer_0.source_rect_0[i32(2)], layer_0.source_rect_0[i32(3)])) * vec4<f32>((saturate(min(min(_S20, _S21), min(layer_0.source_rect_0[i32(2)] - _S20, layer_0.source_rect_0[i32(3)] - _S21)) + 0.5f) * mask_1 * layer_0.opacity_0));
}

fn segment_record_0( start_1 : u32,  index_2 : u32) -> vec4<f32>
{
    var base_5 : u32 = start_1 + index_2 * u32(4);
    return (bitcast<vec4<f32>>((vec4<u32>(read_word_0(base_5), read_word_0(base_5 + u32(1)), read_word_0(base_5 + u32(2)), read_word_0(base_5 + u32(3))))));
}

fn clip_coverage_0( p_0 : vec2<f32>,  start_2 : u32,  count_0 : u32,  fill_rule_1 : u32) -> f32
{
    var nearest_0 : f32 = 3.00000000549775576e+38f;
    var i_0 : u32 = u32(0);
    var winding_0 : i32 = i32(0);
    loop
    {
        if((i_0 < count_0))
        {
        }
        else
        {
            break;
        }
        var segment_0 : vec4<f32> = segment_record_0(start_2, i_0);
        var a_2 : vec2<f32> = segment_0.xy;
        var b_3 : vec2<f32> = segment_0.zw;
        var _S22 : f32 = a_2.y;
        var _S23 : f32 = p_0.y;
        var _S24 : f32 = b_3.y;
        if((_S22 <= _S23) != (_S24 <= _S23))
        {
            var _S25 : f32 = a_2.x;
            var winding_1 : i32;
            if(((p_0.x) < (_S25 + (_S23 - _S22) / (_S24 - _S22) * (b_3.x - _S25))))
            {
                if((_S24 > _S22))
                {
                    winding_1 = i32(1);
                }
                else
                {
                    winding_1 = i32(-1);
                }
                winding_1 = winding_0 + winding_1;
            }
            else
            {
                winding_1 = winding_0;
            }
            winding_0 = winding_1;
        }
        var ab_0 : vec2<f32> = b_3 - a_2;
        var ap_0 : vec2<f32> = p_0 - a_2;
        var len2_0 : f32 = dot(ab_0, ab_0);
        var t_0 : f32;
        if((len2_0 > 0.0f))
        {
            t_0 = saturate(dot(ap_0, ab_0) / len2_0);
        }
        else
        {
            t_0 = 0.0f;
        }
        var q_1 : vec2<f32> = ap_0 - vec2<f32>(t_0) * ab_0;
        var _S26 : f32 = min(nearest_0, dot(q_1, q_1));
        var i_1 : u32 = i_0 + u32(1);
        nearest_0 = _S26;
        i_0 = i_1;
    }
    var inside_0 : bool;
    if(fill_rule_1 == u32(1))
    {
        inside_0 = ((winding_0 & (i32(1)))) != i32(0);
    }
    else
    {
        inside_0 = winding_0 != i32(0);
    }
    var distance_1 : f32 = sqrt(nearest_0);
    if(inside_0)
    {
        nearest_0 = distance_1;
    }
    else
    {
        nearest_0 = - distance_1;
    }
    return saturate(0.5f + nearest_0);
}

struct Hsla_0
{
     h_1 : f32,
     s_1 : f32,
     l_1 : f32,
     a_3 : f32,
};

fn read_hsla_0( base_6 : u32) -> Hsla_0
{
    var value_5 : Hsla_0;
    value_5.h_1 = (bitcast<f32>((read_word_0(base_6))));
    value_5.s_1 = (bitcast<f32>((read_word_0(base_6 + u32(1)))));
    value_5.l_1 = (bitcast<f32>((read_word_0(base_6 + u32(2)))));
    value_5.a_3 = (bitcast<f32>((read_word_0(base_6 + u32(3)))));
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
     flags_1 : u32,
     params_0 : array<f32, i32(4)>,
     tile_0 : array<f32, i32(4)>,
};

fn read_background_0( base_7 : u32) -> Background_0
{
    var value_6 : Background_0;
    value_6.tag_0 = read_word_0(base_7);
    value_6.color_space_0 = read_word_0(base_7 + u32(1));
    value_6.solid_0 = read_hsla_0(base_7 + u32(2));
    value_6.gradient_angle_or_pattern_height_0 = (bitcast<f32>((read_word_0(base_7 + u32(6)))));
    value_6.stop_base_0 = base_7 + u32(7);
    value_6.stop_count_0 = read_word_0(base_7 + u32(47));
    value_6.flags_1 = read_word_0(base_7 + u32(48));
    value_6.params_0[i32(0)] = (bitcast<f32>((read_word_0(base_7 + u32(49)))));
    value_6.params_0[i32(1)] = (bitcast<f32>((read_word_0(base_7 + u32(50)))));
    value_6.params_0[i32(2)] = (bitcast<f32>((read_word_0(base_7 + u32(51)))));
    value_6.params_0[i32(3)] = (bitcast<f32>((read_word_0(base_7 + u32(52)))));
    value_6.tile_0[i32(0)] = (bitcast<f32>((read_word_0(base_7 + u32(53)))));
    value_6.tile_0[i32(1)] = (bitcast<f32>((read_word_0(base_7 + u32(54)))));
    value_6.tile_0[i32(2)] = (bitcast<f32>((read_word_0(base_7 + u32(55)))));
    value_6.tile_0[i32(3)] = (bitcast<f32>((read_word_0(base_7 + u32(56)))));
    return value_6;
}

struct TransformationMatrix_0
{
     rotation_scale_0 : array<vec2<f32>, i32(2)>,
     translation_0 : vec2<f32>,
};

fn read_transformation_matrix_0( base_8 : u32) -> TransformationMatrix_0
{
    var value_7 : TransformationMatrix_0;
    value_7.rotation_scale_0[i32(0)] = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_8), read_word_0(base_8 + u32(1))))));
    value_7.rotation_scale_0[i32(1)] = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_8 + u32(2)), read_word_0(base_8 + u32(3))))));
    value_7.translation_0 = (bitcast<vec2<f32>>((vec2<u32>(read_word_0(base_8 + u32(4)), read_word_0(base_8 + u32(5))))));
    return value_7;
}

struct VnTextBackground_0
{
     background_0 : Background_0,
     bounds_3 : Bounds_0,
     inverse_0 : TransformationMatrix_0,
     scale_factor_0 : f32,
     pad_1 : f32,
};

fn read_vn_text_background_0( base_9 : u32) -> VnTextBackground_0
{
    var value_8 : VnTextBackground_0;
    value_8.background_0 = read_background_0(base_9);
    value_8.bounds_3 = read_bounds_0(base_9 + u32(57));
    value_8.inverse_0 = read_transformation_matrix_0(base_9 + u32(61));
    value_8.scale_factor_0 = (bitcast<f32>((read_word_0(base_9 + u32(67)))));
    value_8.pad_1 = (bitcast<f32>((read_word_0(base_9 + u32(68)))));
    return value_8;
}

fn load_vn_text_background_0( start_3 : u32,  index_3 : u32) -> VnTextBackground_0
{
    return read_vn_text_background_0(start_3 + index_3 * u32(69));
}

fn transform_position_0( local_1 : vec2<f32>,  transform_0 : TransformationMatrix_0) -> vec2<f32>
{
    return vec2<f32>(dot(local_1, transform_0.rotation_scale_0[i32(0)]), dot(local_1, transform_0.rotation_scale_0[i32(1)])) + transform_0.translation_0;
}

fn hsla_to_rgba_0( hsla_0 : Hsla_0) -> vec4<f32>
{
    var h_2 : f32 = hsla_0.h_1 * 6.0f;
    var c_0 : f32 = (1.0f - abs(2.0f * hsla_0.l_1 - 1.0f)) * hsla_0.s_1;
    var x_1 : f32 = c_0 * (1.0f - abs(((((h_2)) % ((2.0f)))) - 1.0f));
    var m_0 : f32 = hsla_0.l_1 - c_0 / 2.0f;
    var r_1 : f32;
    var g_0 : f32;
    var b_4 : f32;
    if(((h_2 >= 0.0f) & ((h_2 < 1.0f))))
    {
        r_1 = c_0;
        g_0 = x_1;
        b_4 = 0.0f;
    }
    else
    {
        if(((h_2 >= 1.0f) & ((h_2 < 2.0f))))
        {
            r_1 = x_1;
            g_0 = c_0;
            b_4 = 0.0f;
        }
        else
        {
            if(((h_2 >= 2.0f) & ((h_2 < 3.0f))))
            {
                r_1 = 0.0f;
                g_0 = c_0;
                b_4 = x_1;
            }
            else
            {
                if(((h_2 >= 3.0f) & ((h_2 < 4.0f))))
                {
                    r_1 = 0.0f;
                    g_0 = x_1;
                    b_4 = c_0;
                }
                else
                {
                    if(((h_2 >= 4.0f) & ((h_2 < 5.0f))))
                    {
                        r_1 = x_1;
                        g_0 = c_0;
                    }
                    else
                    {
                        r_1 = c_0;
                        g_0 = x_1;
                    }
                    var _S27 : f32 = g_0;
                    g_0 = 0.0f;
                    b_4 = _S27;
                }
            }
        }
    }
    var rgba_0 : vec4<f32>;
    rgba_0[i32(0)] = r_1 + m_0;
    rgba_0[i32(1)] = g_0 + m_0;
    rgba_0[i32(2)] = b_4 + m_0;
    rgba_0[i32(3)] = hsla_0.a_3;
    return rgba_0;
}

fn gradient_corner_angle_0( corner_0 : u32,  size_1 : vec2<f32>) -> f32
{
    var a_4 : f32 = degrees(atan2(size_1.x, size_1.y));
    if(corner_0 == u32(0))
    {
        return a_4;
    }
    if(corner_0 == u32(1))
    {
        return 180.0f - a_4;
    }
    if(corner_0 == u32(2))
    {
        return 180.0f + a_4;
    }
    return 360.0f - a_4;
}

fn gradient_center_0( background_1 : Background_0,  box_0 : Bounds_0) -> vec2<f32>
{
    var c_1 : vec2<f32> = vec2<f32>(background_1.params_0[i32(0)], background_1.params_0[i32(1)]);
    var _S28 : vec2<f32>;
    if((((background_1.flags_1) & (u32(32)))) != u32(0))
    {
        _S28 = c_1;
    }
    else
    {
        _S28 = c_1 * box_0.size_0;
    }
    return box_0.origin_0 + _S28;
}

fn radial_radii_0( background_2 : Background_0,  center_0 : vec2<f32>,  bounds_4 : Bounds_0) -> vec2<f32>
{
    var corner_1 : vec2<f32>;
    if(((background_2.params_0[i32(2)]) >= 0.0f))
    {
        var r_2 : vec2<f32> = vec2<f32>(background_2.params_0[i32(2)], background_2.params_0[i32(3)]);
        if((((background_2.flags_1) & (u32(64)))) != u32(0))
        {
            corner_1 = r_2;
        }
        else
        {
            corner_1 = r_2 * bounds_4.size_0;
        }
        return corner_1;
    }
    var keyword_0 : u32 = u32(- background_2.params_0[i32(2)] + 0.5f);
    var ellipse_0 : bool = ((background_2.params_0[i32(3)]) > 0.5f);
    var to_start_0 : vec2<f32> = abs(center_0 - bounds_4.origin_0);
    var to_end_0 : vec2<f32> = abs(bounds_4.origin_0 + bounds_4.size_0 - center_0);
    var _S29 : vec2<f32> = min(to_start_0, to_end_0);
    var _S30 : vec2<f32> = max(to_start_0, to_end_0);
    if(keyword_0 == u32(1))
    {
        if(ellipse_0)
        {
            corner_1 = _S29;
        }
        else
        {
            corner_1 = vec2<f32>(min(_S29.x, _S29.y));
        }
        return corner_1;
    }
    if(keyword_0 == u32(2))
    {
        if(ellipse_0)
        {
            corner_1 = _S30;
        }
        else
        {
            corner_1 = vec2<f32>(max(_S30.x, _S30.y));
        }
        return corner_1;
    }
    var _S31 : bool = keyword_0 == u32(3);
    if(_S31)
    {
        corner_1 = _S29;
    }
    else
    {
        corner_1 = _S30;
    }
    if(!ellipse_0)
    {
        return vec2<f32>(length(corner_1));
    }
    var _S32 : vec2<f32>;
    if(_S31)
    {
        _S32 = _S29;
    }
    else
    {
        _S32 = _S30;
    }
    var _S33 : vec2<f32> = max(_S32, vec2<f32>(9.99999997475242708e-07f));
    return _S33 * vec2<f32>(sqrt(dot(corner_1 / _S33, corner_1 / _S33)));
}

struct LinearColorStop_0
{
     color_0 : Hsla_0,
     percentage_0 : f32,
};

fn read_linear_color_stop_0( base_10 : u32) -> LinearColorStop_0
{
    var value_9 : LinearColorStop_0;
    value_9.color_0 = read_hsla_0(base_10);
    value_9.percentage_0 = (bitcast<f32>((read_word_0(base_10 + u32(4)))));
    return value_9;
}

fn gradient_stop_0( background_3 : Background_0,  index_4 : u32) -> LinearColorStop_0
{
    return read_linear_color_stop_0(background_3.stop_base_0 + index_4 * u32(5));
}

fn load_gradient_stop_0( paint_id_0 : u32,  background_4 : Background_0,  index_5 : u32) -> LinearColorStop_0
{
    return gradient_stop_0(background_4, index_5);
}

fn gradient_stop_position_0( paint_id_1 : u32,  background_5 : Background_0,  i_2 : u32,  line_length_0 : f32) -> f32
{
    var _S34 : LinearColorStop_0 = load_gradient_stop_0(paint_id_1, background_5, i_2);
    var p_1 : f32;
    if((((background_5.flags_1) & (((u32(1) << ((u32(16) + i_2))))))) != u32(0))
    {
        if((line_length_0 > 9.99999997475242708e-07f))
        {
            p_1 = _S34.percentage_0 / line_length_0;
        }
        else
        {
            p_1 = 0.0f;
        }
    }
    else
    {
        if((((background_5.flags_1) & (((u32(1) << ((u32(24) + i_2))))))) != u32(0))
        {
            var bits_0 : u32 = (bitcast<u32>((_S34.percentage_0)));
            var px_0 : f32 = (unpack2x16float((bits_0)).x);
            var _S35 : f32 = (unpack2x16float(((bits_0 >> (u32(16))))).x);
            if((line_length_0 > 9.99999997475242708e-07f))
            {
                p_1 = px_0 / line_length_0;
            }
            else
            {
                p_1 = 0.0f;
            }
            p_1 = _S35 + p_1;
        }
        else
        {
            p_1 = _S34.percentage_0;
        }
    }
    return p_1;
}

fn srgb_to_linear_0( color_1 : vec3<f32>) -> vec3<f32>
{
    return mix(color_1 / vec3<f32>(12.920000076293945f), pow((color_1 + vec3<f32>(0.054999999701976776f)) / vec3<f32>(1.0549999475479126f), vec3<f32>(2.4000000953674316f)), step(vec3<f32>(0.040449999272823334f), color_1));
}

fn srgb_to_oklab_0( color_2 : vec4<f32>) -> vec4<f32>
{
    var _S36 : vec4<f32> = vec4<f32>(srgb_to_linear_0(color_2.xyz), color_2.w);
    var _S37 : f32 = _S36.x;
    var _S38 : f32 = _S36.y;
    var _S39 : f32 = _S36.z;
    var l_2 : f32 = pow(0.41222146153450012f * _S37 + 0.53633254766464233f * _S38 + 0.051445994526147842f * _S39, 0.3333333432674408f);
    var m_1 : f32 = pow(0.21190349757671356f * _S37 + 0.68069952726364136f * _S38 + 0.10739696025848389f * _S39, 0.3333333432674408f);
    var s_2 : f32 = pow(0.088302463293075562f * _S37 + 0.28171885013580322f * _S38 + 0.6299787163734436f * _S39, 0.3333333432674408f);
    return vec4<f32>(0.21045425534248352f * l_2 + 0.79361778497695923f * m_1 - 0.0040720468387007713f * s_2, 1.9779984951019287f * l_2 - 2.4285922050476074f * m_1 + 0.45059370994567871f * s_2, 0.025904037058353424f * l_2 + 0.7827717661857605f * m_1 - 0.80867576599121094f * s_2, _S36.w);
}

fn gradient_stop_color_0( paint_id_2 : u32,  background_6 : Background_0,  i_3 : u32) -> vec4<f32>
{
    var _S40 : LinearColorStop_0 = load_gradient_stop_0(paint_id_2, background_6, i_3);
    if(((background_6.color_space_0) >= u32(2)))
    {
        return vec4<f32>(_S40.color_0.h_1, _S40.color_0.s_1, _S40.color_0.l_1, _S40.color_0.a_3);
    }
    var c_2 : vec4<f32> = hsla_to_rgba_0(_S40.color_0);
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

fn css_borrow_0( a_5 : f32,  b_5 : f32) -> f32
{
    if((a_5 > -9.99999998050644787e+18f))
    {
        return a_5;
    }
    if((b_5 > -9.99999998050644787e+18f))
    {
        return b_5;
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
    var _S41 : f32 = lab_1.x;
    if((_S41 >= 1.0f))
    {
        return vec3<f32>(1.0f);
    }
    if((_S41 <= 0.0f))
    {
        return vec3<f32>(0.0f);
    }
    if(((distance(css_to_ok_0(clipped_0), lab_1)) < 0.019999999552965164f))
    {
        return clipped_0;
    }
    var _S42 : vec2<f32> = lab_1.yz;
    var hi_0 : f32 = length(_S42);
    var _S43 : vec2<f32> = _S42 / vec2<f32>(max(hi_0, 9.99999993922529029e-09f));
    var hi_1 : f32 = hi_0;
    var lo_0 : f32 = 0.0f;
    var inside_1 : bool = true;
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
        var candidate_0 : vec3<f32> = vec3<f32>(_S41, _S43 * vec2<f32>(mid_0));
        var test_rgb_0 : vec3<f32> = css_from_ok_0(candidate_0);
        var _S44 : vec3<f32> = saturate(test_rgb_0);
        if((inside_1 & ((all((test_rgb_0 == _S44))))))
        {
            lo_0 = mid_0;
            j_0 = j_0 + u32(1);
            continue;
        }
        var delta_0 : f32 = distance(css_to_ok_0(_S44), candidate_0);
        var hi_2 : f32;
        var lo_1 : f32;
        var inside_2 : bool;
        if((delta_0 < 0.019999999552965164f))
        {
            if(((0.019999999552965164f - delta_0) < 9.9999997473787516e-05f))
            {
                clipped_1 = _S44;
                break;
            }
            hi_2 = hi_1;
            lo_1 = mid_0;
            inside_2 = false;
        }
        else
        {
            hi_2 = mid_0;
            lo_1 = lo_0;
            inside_2 = inside_1;
        }
        hi_1 = hi_2;
        lo_0 = lo_1;
        inside_1 = inside_2;
        clipped_1 = _S44;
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
        var _S45 : vec3<f32> = vec3<f32>(1.0f);
        var hue_0 : vec3<f32> = saturate(abs(fract(vec3<f32>((value_10.z / 360.0f)) + vec3<f32>(0.0f, 0.66666668653488159f, 0.3333333432674408f)) * vec3<f32>(6.0f) - vec3<f32>(3.0f)) - _S45);
        var x_2 : f32 = 0.0099999997764825821f * value_10.x;
        var y_0 : f32 = 0.0099999997764825821f * value_10.y;
        if(space_0 == u32(8))
        {
            return vec3<f32>(y_0) + (hue_0 * vec3<f32>(2.0f) - _S45) * vec3<f32>((x_2 * min(y_0, 1.0f - y_0)));
        }
        var _S46 : f32 = x_2 + y_0;
        if((_S46 >= 1.0f))
        {
            return vec3<f32>((x_2 / _S46));
        }
        return hue_0 * vec3<f32>((1.0f - x_2 - y_0)) + vec3<f32>(x_2);
    }
    var v_3 : vec3<f32>;
    if((space_0 >= u32(6)))
    {
        var h_3 : f32 = value_10.z * 0.01745329238474369f;
        var _S47 : f32 = value_10.y;
        v_3 = vec3<f32>(value_10.x, _S47 * cos(h_3), _S47 * sin(h_3));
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

fn css_pair_0( left_0 : vec4<f32>,  right_0 : vec4<f32>,  t_1 : f32,  space_1 : u32,  method_0 : u32) -> vec4<f32>
{
    var _S48 : f32 = left_0.x;
    var _S49 : f32 = right_0.x;
    var _S50 : f32 = css_borrow_0(_S48, _S49);
    var _S51 : f32 = left_0.y;
    var _S52 : f32 = right_0.y;
    var _S53 : f32 = css_borrow_0(_S51, _S52);
    var _S54 : f32 = left_0.z;
    var _S55 : f32 = right_0.z;
    var _S56 : f32 = css_borrow_0(_S54, _S55);
    var _S57 : f32 = left_0.w;
    var _S58 : f32 = right_0.w;
    var _S59 : f32 = css_borrow_0(_S57, _S58);
    var _S60 : f32 = css_borrow_0(_S49, _S48);
    var _S61 : f32 = css_borrow_0(_S52, _S51);
    var _S62 : f32 = css_borrow_0(_S55, _S54);
    var _S63 : f32 = css_borrow_0(_S58, _S57);
    var alpha_0 : f32 = mix(_S59, _S63, t_1);
    if((alpha_0 <= 0.0f))
    {
        return vec4<f32>(0.0f);
    }
    var v_4 : vec3<f32> = mix(vec3<f32>(_S50, _S53, _S56) * vec3<f32>(_S59), vec3<f32>(_S60, _S61, _S62) * vec3<f32>(_S63), vec3<f32>(t_1)) / vec3<f32>(alpha_0);
    if(((space_1 >= u32(6)) & ((((_S54 > -9.99999998050644787e+18f) | ((_S55 > -9.99999998050644787e+18f)))))))
    {
        var d_1 : f32 = _S62 - _S56;
        var _S64 : bool = method_0 == u32(0);
        var _S65 : bool = method_0 == u32(1);
        var _S66 : bool = (d_1 > 0.0f);
        var d_2 : f32;
        if((((((_S64 & ((d_1 > 180.0f)))) | (((((_S65 & (_S66))) & ((d_1 < 180.0f))))))) | ((((method_0 == u32(3)) & (_S66))))))
        {
            d_2 = d_1 - 360.0f;
        }
        else
        {
            if((((((_S64 & ((d_1 < -180.0f)))) | (((((_S65 & ((d_1 > -180.0f)))) & ((d_1 <= 0.0f))))))) | ((((method_0 == u32(2)) & ((d_1 < 0.0f)))))))
            {
                d_2 = d_1 + 360.0f;
            }
            else
            {
                d_2 = d_1;
            }
        }
        v_4[i32(2)] = _S56 + t_1 * d_2;
    }
    if((space_1 >= u32(2)))
    {
        v_4 = css_rgb_0(v_4, space_1);
    }
    return vec4<f32>(v_4, alpha_0);
}

fn oklab_to_srgb_0( color_4 : vec4<f32>) -> vec4<f32>
{
    var _S67 : f32 = color_4.x;
    var _S68 : f32 = color_4.y;
    var _S69 : f32 = color_4.z;
    var l_3 : f32 = _S67 + 0.39633777737617493f * _S68 + 0.21580375730991364f * _S69;
    var m_2 : f32 = _S67 - 0.10556134581565857f * _S68 - 0.063854172825813293f * _S69;
    var s_3 : f32 = _S67 - 0.089484177529811859f * _S68 - 1.2914855480194092f * _S69;
    var l_4 : f32 = l_3 * l_3 * l_3;
    var m_3 : f32 = m_2 * m_2 * m_2;
    var s_4 : f32 = s_3 * s_3 * s_3;
    return vec4<f32>(linear_to_srgb_0(vec3<f32>(4.0767416954040527f * l_4 - 3.3077116012573242f * m_3 + 0.23096993565559387f * s_4, -1.2684379816055298f * l_4 + 2.6097574234008789f * m_3 - 0.34131938219070435f * s_4, -0.0041960864327847958f * l_4 - 0.70341861248016357f * m_3 + 1.7076146602630615f * s_4)), color_4.w);
}

fn gradient_ramp_0( paint_id_3 : u32,  background_7 : Background_0,  t_2 : f32,  line_length_1 : f32) -> vec4<f32>
{
    var _S70 : u32 = min(background_7.stop_count_0, u32(8));
    if(_S70 == u32(0))
    {
        return vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f);
    }
    var first_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, u32(0), line_length_1);
    var _S71 : f32;
    if((((background_7.flags_1) & (u32(1)))) != u32(0))
    {
        var span_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, _S70 - u32(1), line_length_1) - first_0;
        if((span_0 > 9.99999997475242708e-07f))
        {
            _S71 = first_0 + fract((t_2 - first_0) / span_0) * span_0;
        }
        else
        {
            _S71 = t_2;
        }
    }
    else
    {
        _S71 = t_2;
    }
    var _S72 : u32 = min(u32(1), _S70 - u32(1));
    var prev_0 : f32;
    var local_2 : f32;
    var local_3 : f32;
    var start_4 : u32;
    var low_0 : u32;
    var high_0 : u32;
    if((((background_7.flags_1) & (u32(16384)))) != u32(0))
    {
        start_4 = u32(0);
        prev_0 = first_0;
        low_0 = u32(0);
        high_0 = _S72;
        local_2 = 0.0f;
        var j_1 : u32 = u32(1);
        loop
        {
            if((j_1 < u32(8)))
            {
            }
            else
            {
                local_3 = local_2;
                break;
            }
            if((j_1 >= _S70))
            {
                local_3 = local_2;
                break;
            }
            if(((load_gradient_stop_0(paint_id_3, background_7, j_1).color_0.h_1) < -1.50000003006131601e+20f))
            {
                local_3 = local_2;
                var _S73 : u32 = j_1 + u32(1);
                local_2 = local_3;
                j_1 = _S73;
                continue;
            }
            var end_pos_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, j_1, line_length_1);
            var _S74 : f32 = _S71 + 9.99999997475242708e-07f;
            if((_S74 >= end_pos_0))
            {
                local_3 = 1.0f;
            }
            else
            {
                if((_S71 > prev_0))
                {
                    var _S75 : f32 = end_pos_0 - prev_0;
                    var local_4 : f32 = (_S71 - prev_0) / _S75;
                    if((j_1 > (start_4 + u32(1))))
                    {
                        var hint_0 : f32 = (gradient_stop_position_0(paint_id_3, background_7, j_1 - u32(1), line_length_1) - prev_0) / _S75;
                        if((hint_0 <= 0.0f))
                        {
                            local_3 = 1.0f;
                        }
                        else
                        {
                            if((hint_0 >= 1.0f))
                            {
                                local_3 = 0.0f;
                            }
                            else
                            {
                                local_3 = pow(local_4, -1.0f / log2(hint_0));
                            }
                        }
                    }
                    else
                    {
                        local_3 = local_4;
                    }
                }
                else
                {
                    local_3 = 0.0f;
                }
            }
            if((_S74 < end_pos_0))
            {
                low_0 = start_4;
                high_0 = j_1;
                break;
            }
            var _S76 : u32 = start_4;
            start_4 = j_1;
            prev_0 = end_pos_0;
            low_0 = _S76;
            high_0 = j_1;
            var _S73 : u32 = j_1 + u32(1);
            local_2 = local_3;
            j_1 = _S73;
        }
    }
    else
    {
        prev_0 = first_0;
        start_4 = u32(0);
        low_0 = _S72;
        local_2 = 0.0f;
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
            if(((high_0 >= _S70) | (((_S71 + 9.99999997475242708e-07f) < prev_0))))
            {
                break;
            }
            var pos_0 : f32 = gradient_stop_position_0(paint_id_3, background_7, high_0, line_length_1);
            var _S77 : u32 = high_0 - u32(1);
            if((pos_0 > (prev_0 + 9.99999997475242708e-07f)))
            {
                local_2 = saturate((_S71 - prev_0) / (pos_0 - prev_0));
            }
            else
            {
                local_2 = 1.0f;
            }
            var _S78 : u32 = high_0 + u32(1);
            prev_0 = pos_0;
            start_4 = _S77;
            low_0 = high_0;
            high_0 = _S78;
        }
        var _S79 : u32 = low_0;
        low_0 = start_4;
        high_0 = _S79;
        local_3 = local_2;
    }
    var color_5 : vec4<f32> = css_pair_0(gradient_stop_color_0(paint_id_3, background_7, low_0), gradient_stop_color_0(paint_id_3, background_7, high_0), local_3, background_7.color_space_0, ((((background_7.flags_1) >> (u32(12)))) & (u32(3))));
    if((background_7.color_space_0) == u32(1))
    {
        return oklab_to_srgb_0(color_5);
    }
    return color_5;
}

fn gradient_dither_0( color_6 : vec4<f32>,  position_4 : vec2<f32>) -> vec4<f32>
{
    var _S80 : vec4<f32> = color_6;
    if(((color_6.w) <= 0.0f))
    {
        return _S80;
    }
    var seed_0 : vec2<f32> = position_4 * vec2<f32>(0.6180340051651001f);
    var tri_0 : f32 = fract(sin(dot(seed_0, vec2<f32>(12.989800453186035f, 78.233001708984375f))) * 43758.546875f) + fract(sin(dot(seed_0, vec2<f32>(39.346000671386719f, 11.135000228881836f))) * 24634.634765625f) - 1.0f;
    var _S81 : vec3<f32> = _S80.xyz + vec3<f32>((tri_0 * 2.0f / 255.0f));
    _S80.x = _S81.x;
    _S80.y = _S81.y;
    _S80.z = _S81.z;
    _S80[i32(3)] = _S80[i32(3)] + tri_0 * 3.0f / 255.0f;
    return _S80;
}

fn gradient_color_0( paint_id_4 : u32,  background_8 : Background_0,  position_5 : vec2<f32>,  bounds_5 : Bounds_0,  solid_color_0 : vec4<f32>) -> vec4<f32>
{
    var _S82 : vec4<f32> = solid_color_0;
    var box_1 : Bounds_0 = bounds_5;
    var _S83 : vec2<f32>;
    if((((background_8.flags_1) & (u32(2)))) != u32(0))
    {
        var tile_size_0 : vec2<f32> = vec2<f32>(background_8.tile_0[i32(0)], background_8.tile_0[i32(1)]);
        if((((background_8.flags_1) & (u32(128)))) != u32(0))
        {
            tile_size_0[i32(0)] = tile_size_0[i32(0)] * bounds_5.size_0.x;
        }
        if((((background_8.flags_1) & (u32(256)))) != u32(0))
        {
            tile_size_0[i32(1)] = tile_size_0[i32(1)] * bounds_5.size_0.y;
        }
        tile_size_0 = max(tile_size_0, vec2<f32>(0.0010000000474974513f));
        var tile_offset_0 : vec2<f32> = vec2<f32>(background_8.tile_0[i32(2)], background_8.tile_0[i32(3)]);
        if((((background_8.flags_1) & (u32(512)))) != u32(0))
        {
            tile_offset_0[i32(0)] = tile_offset_0[i32(0)] * (bounds_5.size_0.x - tile_size_0.x);
        }
        if((((background_8.flags_1) & (u32(1024)))) != u32(0))
        {
            tile_offset_0[i32(1)] = tile_offset_0[i32(1)] * (bounds_5.size_0.y - tile_size_0.y);
        }
        var relative_0 : vec2<f32> = position_5 - bounds_5.origin_0 - tile_offset_0;
        var _S84 : f32 = relative_0.x;
        var _S85 : f32 = relative_0.y;
        if((((((((background_8.flags_1) & (u32(8)))) != u32(0)) & ((((_S84 < 0.0f) | ((_S84 >= (tile_size_0.x)))))))) | (((((((background_8.flags_1) & (u32(16)))) != u32(0)) & ((((_S85 < 0.0f) | ((_S85 >= (tile_size_0.y)))))))))))
        {
            return vec4<f32>(0.0f, 0.0f, 0.0f, 0.0f);
        }
        var _S86 : vec2<f32> = bounds_5.origin_0 + (relative_0 - tile_size_0 * floor(relative_0 / tile_size_0));
        box_1.size_0 = tile_size_0;
        _S83 = _S86;
    }
    else
    {
        _S83 = position_5;
    }
    var t_3 : f32;
    var line_length_2 : f32;
    switch(background_8.tag_0)
    {
    default :
        {
            return _S82;
        }
    case u32(1):
        {
            if((((background_8.flags_1) & (u32(4)))) != u32(0))
            {
                t_3 = gradient_corner_angle_0(u32(background_8.gradient_angle_or_pattern_height_0), box_1.size_0);
            }
            else
            {
                t_3 = background_8.gradient_angle_or_pattern_height_0;
            }
            var radians_0 : f32 = ((((t_3)) % ((360.0f)))) * 0.01745329238474369f;
            var _S87 : f32 = sin(radians_0);
            var _S88 : f32 = cos(radians_0);
            var line_length_3 : f32 = abs(box_1.size_0.x * _S87) + abs(box_1.size_0.y * _S88);
            t_3 = dot(_S83 - (box_1.origin_0 + box_1.size_0 * vec2<f32>(0.5f)), vec2<f32>(_S87, - _S88)) / max(line_length_3, 9.99999997475242708e-07f) + 0.5f;
            line_length_2 = line_length_3;
        }
    case u32(4):
        {
            var center_1 : vec2<f32> = gradient_center_0(background_8, box_1);
            var _S89 : vec2<f32> = max(radial_radii_0(background_8, center_1, box_1), vec2<f32>(9.99999997475242708e-07f));
            var _S90 : f32 = max(_S89.x, _S89.y);
            t_3 = length((_S83 - center_1) / _S89);
            line_length_2 = _S90;
        }
    case u32(5):
        {
            var spoke_0 : vec2<f32> = _S83 - gradient_center_0(background_8, box_1);
            t_3 = fract((atan2(spoke_0.x, - spoke_0.y) - background_8.gradient_angle_or_pattern_height_0 * 0.01745329238474369f) / 6.2831854820251465f + 1.0f);
            line_length_2 = 1.0f;
        }
    case u32(2):
        {
            var pattern_width_0 : f32 = background_8.gradient_angle_or_pattern_height_0 / 65535.0f / 255.0f;
            var pattern_height_0 : f32 = pattern_width_0 + ((((background_8.gradient_angle_or_pattern_height_0)) % ((65535.0f)))) / 255.0f;
            var _S91 : f32 = sin(0.78539818525314331f);
            var pattern_period_0 : f32 = pattern_height_0 * _S91;
            var pattern_0 : f32 = ((((dot(_S83 - bounds_5.origin_0, vec2<f32>(cos(0.78539818525314331f), _S91)))) % ((pattern_period_0))));
            _S82[i32(3)] = _S82[i32(3)] * saturate(0.5f - (min(pattern_0, pattern_period_0 - pattern_0) - pattern_period_0 * (pattern_width_0 / pattern_height_0) * 0.5f));
            return _S82;
        }
    case u32(3):
        {
            var relative_position_0 : vec2<f32> = _S83 - bounds_5.origin_0;
            _S82[i32(3)] = _S82[i32(3)] * saturate(((((floor(relative_position_0.x / background_8.gradient_angle_or_pattern_height_0) + floor(relative_position_0.y / background_8.gradient_angle_or_pattern_height_0))) % ((2.0f)))));
            return _S82;
        }
    }
    return gradient_dither_0(gradient_ramp_0(paint_id_4, background_8, t_3, line_length_2), _S83);
}

fn mask_texel_0( base_11 : u32,  index_6 : u32) -> f32
{
    return f32(((((read_word_0(base_11 + index_6 / u32(4))) >> ((index_6 % u32(4) * u32(8))))) & (u32(255)))) / 255.0f;
}

fn mask_image_0( base_12 : u32,  info_0 : vec4<f32>,  flags_2 : u32,  uv_1 : vec2<f32>,  fit_0 : vec2<f32>) -> f32
{
    var _S92 : f32 = uv_1.x;
    var _S93 : f32 = uv_1.y;
    if(((((((flags_2 & (u32(64)))) == u32(0)) & ((((_S92 < 0.0f) | ((_S92 >= 1.0f))))))) | ((((((flags_2 & (u32(128)))) == u32(0)) & ((((_S93 < 0.0f) | ((_S93 >= 1.0f))))))))))
    {
        return 0.0f;
    }
    var _S94 : vec2<f32> = vec2<f32>(0.5f);
    var sample_uv_0 : vec2<f32> = (fract(uv_1) - _S94) * fit_0 + _S94;
    var _S95 : vec2<f32> = vec2<f32>(1.0f);
    if(((any(((sample_uv_0 < vec2<f32>(0.0f))))) | ((any(((sample_uv_0 >= _S95)))))))
    {
        return 0.0f;
    }
    var _S96 : vec2<f32> = info_0.yz;
    var q_2 : vec2<f32> = clamp(sample_uv_0 * _S96 - _S94, vec2<f32>(0.0f), _S96 - _S95);
    var stride_0 : u32 = u32(info_0.y);
    var _S97 : f32 = q_2.y;
    var _S98 : u32 = u32(_S97);
    var _S99 : u32 = _S98 * stride_0;
    var _S100 : f32 = q_2.x;
    var _S101 : u32 = u32(_S100);
    var a_6 : u32 = _S99 + _S101;
    var b_6 : u32 = min(_S101 + u32(1), stride_0 - u32(1)) + _S99;
    var dy_0 : u32;
    if(((_S98 + u32(1)) < u32(info_0.z)))
    {
        dy_0 = stride_0;
    }
    else
    {
        dy_0 = u32(0);
    }
    var _S102 : f32 = fract(_S100);
    return mix(mix(mask_texel_0(base_12, a_6), mask_texel_0(base_12, b_6), _S102), mix(mask_texel_0(base_12, a_6 + dy_0), mask_texel_0(base_12, b_6 + dy_0), _S102), fract(_S97));
}

fn mask_box_coverage_0( position_6 : vec2<f32>,  rect_0 : Hsla_0,  radii_1 : vec4<f32>,  scale_0 : f32) -> f32
{
    var lo_2 : vec2<f32> = vec2<f32>(rect_0.h_1, rect_0.s_1);
    var hi_3 : vec2<f32> = vec2<f32>(rect_0.l_1, rect_0.a_3);
    var _S103 : vec2<f32> = vec2<f32>(0.5f);
    var q_3 : vec2<f32> = position_6 - (lo_2 + hi_3) * _S103;
    var radius_0 : f32;
    if(((q_3.y) < 0.0f))
    {
        if(((q_3.x) < 0.0f))
        {
            radius_0 = radii_1.x;
        }
        else
        {
            radius_0 = radii_1.y;
        }
    }
    else
    {
        if(((q_3.x) < 0.0f))
        {
            radius_0 = radii_1.w;
        }
        else
        {
            radius_0 = radii_1.z;
        }
    }
    var edge_0 : vec2<f32> = abs(q_3) - (hi_3 - lo_2) * _S103 + vec2<f32>(radius_0);
    return saturate(0.5f + (radius_0 - length(max(edge_0, vec2<f32>(0.0f))) - min(max(edge_0.x, edge_0.y), 0.0f)) * scale_0);
}

fn compose_mask_0( dst_0 : f32,  src_0 : f32,  flags_3 : u32) -> f32
{
    if(((flags_3 & (u32(256)))) != u32(0))
    {
        return dst_0 * (1.0f - src_0);
    }
    var op_0 : u32 = (flags_3 & (u32(3)));
    if(op_0 == u32(1))
    {
        return src_0 * (1.0f - dst_0);
    }
    if(op_0 == u32(2))
    {
        return src_0 * dst_0;
    }
    if(op_0 == u32(3))
    {
        return src_0 * (1.0f - dst_0) + dst_0 * (1.0f - src_0);
    }
    return src_0 + dst_0 * (1.0f - src_0);
}

fn apply_backgrounds_0( layer_1 : VnLayer_0,  p_2 : vec2<f32>,  color_7 : ptr<function, vec4<f32>>,  coverage_0 : ptr<function, f32>)
{
    var mask_stack_0 : bool = (((layer_1.flags_0) & (u32(8)))) != u32(0);
    var _S104 : u32 = layer_1.segment_start_0 + layer_1.segment_count_0 * u32(4);
    var fill_0 : vec4<f32> = vec4<f32>(0.0f);
    var band_0 : f32 = 0.0f;
    var dst_1 : f32 = 0.0f;
    var i_4 : u32 = u32(0);
    loop
    {
        if((i_4 < (layer_1.pad_0[i32(2)])))
        {
        }
        else
        {
            break;
        }
        var text_0 : VnTextBackground_0 = load_vn_text_background_0(layer_1.pad_0[i32(1)], i_4);
        var local_5 : vec2<f32> = transform_position_0(p_2, text_0.inverse_0) / vec2<f32>(text_0.scale_factor_0);
        var paint_0 : vec4<f32> = gradient_color_0(layer_1.pad_0[i32(1)] + i_4, text_0.background_0, local_5, text_0.bounds_3, hsla_to_rgba_0(text_0.background_0.solid_0));
        if(!mask_stack_0)
        {
            var _S105 : f32 = paint_0.w;
            fill_0 = vec4<f32>(paint_0.xyz * vec3<f32>(_S105), _S105) + fill_0 * vec4<f32>((1.0f - _S105));
            i_4 = i_4 + u32(1);
            continue;
        }
        var _S106 : u32 = i_4 * u32(2);
        var info_1 : vec4<f32> = segment_record_0(_S104, _S106);
        var flags_4 : u32 = u32(info_1.x);
        var src_1 : f32 = paint_0.w;
        var src_2 : f32;
        if(((flags_4 & (u32(32)))) != u32(0))
        {
            src_2 = mask_image_0(_S104 + u32(info_1.w) * u32(4), info_1, flags_4, (local_5 - text_0.bounds_3.origin_0) / max(text_0.bounds_3.size_0, vec2<f32>(9.99999997475242708e-07f)), vec2<f32>(text_0.background_0.tile_0[i32(0)], text_0.background_0.tile_0[i32(1)]));
        }
        else
        {
            if((text_0.background_0.stop_count_0) == u32(0))
            {
                src_2 = 0.0f;
            }
            else
            {
                if(((flags_4 & (u32(4)))) != u32(0))
                {
                    src_2 = src_1 * dot(paint_0.xyz, vec3<f32>(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f));
                }
                else
                {
                    src_2 = src_1;
                }
            }
        }
        var src_3 : f32 = saturate(src_2);
        var band_1 : f32 = src_3 + band_0 * (1.0f - src_3);
        if(((flags_4 & (u32(8)))) != u32(0))
        {
            band_0 = band_1;
            i_4 = i_4 + u32(1);
            continue;
        }
        var src_4 : f32;
        if(((flags_4 & (u32(16)))) != u32(0))
        {
            src_4 = band_1 * mask_box_coverage_0(local_5, text_0.background_0.solid_0, segment_record_0(_S104, _S106 + u32(1)), text_0.scale_factor_0);
        }
        else
        {
            src_4 = band_1;
        }
        var _S107 : f32 = compose_mask_0(dst_1, src_4, flags_4);
        band_0 = 0.0f;
        dst_1 = _S107;
        i_4 = i_4 + u32(1);
    }
    if(mask_stack_0)
    {
        (*coverage_0) = (*coverage_0) * dst_1;
    }
    else
    {
        (*color_7) = fill_0 * vec4<f32>((*color_7).w);
    }
    return;
}

fn matrix_row_0( layer_2 : VnLayer_0,  i_5 : u32) -> vec4<f32>
{
    return vec4<f32>(layer_2.color_matrix_0[i_5], layer_2.color_matrix_0[i_5 + u32(1)], layer_2.color_matrix_0[i_5 + u32(2)], layer_2.color_matrix_0[i_5 + u32(3)]);
}

fn filter_color_0( layer_3 : VnLayer_0,  color_8 : vec4<f32>) -> vec4<f32>
{
    var straight_0 : vec4<f32>;
    var _S108 : f32 = color_8.w;
    var _S109 : vec4<f32>;
    if((_S108 > 0.0f))
    {
        _S109 = vec4<f32>(color_8.xyz / vec3<f32>(_S108), _S108);
    }
    else
    {
        _S109 = vec4<f32>(0.0f);
    }
    straight_0 = _S109;
    var _S110 : bool = (layer_3.pad_0[i32(0)]) == u32(1);
    if(_S110)
    {
        var _S111 : vec3<f32> = vec3<f32>((vec3<i32>(sign((straight_0.xyz))))) * srgb_to_linear_0(abs(straight_0.xyz));
        straight_0.x = _S111.x;
        straight_0.y = _S111.y;
        straight_0.z = _S111.z;
    }
    var filtered_0 : vec4<f32> = saturate(vec4<f32>(dot(matrix_row_0(layer_3, u32(0)), straight_0), dot(matrix_row_0(layer_3, u32(4)), straight_0), dot(matrix_row_0(layer_3, u32(8)), straight_0), dot(matrix_row_0(layer_3, u32(12)), straight_0)) + matrix_row_0(layer_3, u32(16)));
    if(_S110)
    {
        var _S112 : vec3<f32> = linear_to_srgb_0(filtered_0.xyz);
        filtered_0.x = _S112.x;
        filtered_0.y = _S112.y;
        filtered_0.z = _S112.z;
    }
    return vec4<f32>(filtered_0.xyz * vec3<f32>(filtered_0.w), filtered_0.w);
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) layer_id_1 : u32,
};

@fragment
fn vn_layer_fragment( _S113 : pixelInput_0, @builtin(position) position_7 : vec4<f32>) -> pixelOutput_0
{
    var layer_4 : VnLayer_0 = load_vn_layer_0(_S113.layer_id_1);
    var position_8 : vec2<f32> = position_7.xy;
    var mask_2 : f32 = content_mask_coverage_0(position_8, layer_4.content_mask_0.bounds_0, layer_4.content_mask_0.corner_radii_0, layer_4.content_mask_0.corner_shapes_0);
    if((((layer_4.flags_0) & (u32(1)))) != u32(0))
    {
        var _S114 : pixelOutput_0 = pixelOutput_0( snapshot_color_0(layer_4, position_8, mask_2) );
        return _S114;
    }
    var coverage_1 : f32 = clip_coverage_0(position_8, layer_4.segment_start_0, layer_4.segment_count_0, ((layer_4.fill_rule_0) & (u32(1)))) * mask_2;
    var _S115 : vec3<i32> = vec3<i32>(vec2<i32>(position_8), i32(0));
    var color_9 : vec4<f32> = (textureLoad((layer_source_0), ((_S115)).xy, ((_S115)).z));
    if((layer_4.pad_0[i32(2)]) != u32(0))
    {
        apply_backgrounds_0(layer_4, position_8, &(color_9), &(coverage_1));
    }
    if((layer_4.pad_0[i32(0)]) != u32(0))
    {
        color_9 = filter_color_0(layer_4, color_9);
    }
    var mask_mode_0 : u32 = ((layer_4.fill_rule_0) >> (u32(1)));
    if(mask_mode_0 != u32(0))
    {
        var value_11 : vec4<f32> = (textureLoad((mask_source_0), ((_S115)).xy, ((_S115)).z));
        var _S116 : f32;
        if(mask_mode_0 == u32(2))
        {
            _S116 = dot(value_11.xyz, vec3<f32>(0.2125999927520752f, 0.71520000696182251f, 0.072200000286102295f));
        }
        else
        {
            _S116 = value_11.w;
        }
        color_9 = color_9 * vec4<f32>(_S116);
    }
    var _S117 : pixelOutput_0 = pixelOutput_0( color_9 * vec4<f32>((coverage_1 * layer_4.opacity_0)) );
    return _S117;
}
