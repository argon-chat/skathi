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
@binding(1) @group(2) var clamp_sampler_0 : sampler;

@binding(10) @group(2) var backdrop_page_0 : texture_2d<f32>;

@binding(0) @group(2) var processed_0 : texture_2d<f32>;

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
    value_4.h_0 = (bitcast<f32>((read_word_0(base_4))));
    value_4.s_0 = (bitcast<f32>((read_word_0(base_4 + u32(1)))));
    value_4.l_0 = (bitcast<f32>((read_word_0(base_4 + u32(2)))));
    value_4.a_0 = (bitcast<f32>((read_word_0(base_4 + u32(3)))));
    return value_4;
}

struct BackdropBlurRect_0
{
     order_0 : u32,
     saturation_0 : f32,
     bounds_1 : Bounds_0,
     content_mask_0 : ContentMask_0,
     corner_radii_1 : Corners_0,
     blur_radius_0 : f32,
     opacity_0 : f32,
     tint_0 : Hsla_0,
     corner_shapes_1 : CornerShapes_0,
};

fn read_backdrop_blur_rect_0( base_5 : u32) -> BackdropBlurRect_0
{
    var value_5 : BackdropBlurRect_0;
    value_5.order_0 = read_word_0(base_5);
    value_5.saturation_0 = (bitcast<f32>((read_word_0(base_5 + u32(1)))));
    value_5.bounds_1 = read_bounds_0(base_5 + u32(2));
    value_5.content_mask_0 = read_content_mask_0(base_5 + u32(6));
    value_5.corner_radii_1 = read_corners_0(base_5 + u32(18));
    value_5.blur_radius_0 = (bitcast<f32>((read_word_0(base_5 + u32(22)))));
    value_5.opacity_0 = (bitcast<f32>((read_word_0(base_5 + u32(23)))));
    value_5.tint_0 = read_hsla_0(base_5 + u32(24));
    value_5.corner_shapes_1 = read_corner_shapes_0(base_5 + u32(28));
    return value_5;
}

fn load_backdrop_blur_rect_0( index_1 : u32) -> BackdropBlurRect_0
{
    return read_backdrop_blur_rect_0(index_1 * u32(32));
}

fn unit_vertex_0( vertex_id_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_1 & (u32(1)))), 0.5f * f32((vertex_id_1 & (u32(2)))));
}

fn device_position_0( position_0 : vec2<f32>) -> vec4<f32>
{
    return vec4<f32>(position_0 / globals_0.viewport_size_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct BlurRectVarying_0
{
    @builtin(position) position_1 : vec4<f32>,
    @interpolate(flat) @location(0) blur_rect_id_0 : u32,
};

@vertex
fn blur_rect_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> BlurRectVarying_0
{
    var _S1 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var output_0 : BlurRectVarying_0;
    var _S2 : u32 = instance_index_1(_S1);
    output_0.blur_rect_id_0 = _S2;
    var rect_0 : BackdropBlurRect_0 = load_backdrop_blur_rect_0(_S2);
    var _S3 : vec2<f32> = max(rect_0.bounds_1.origin_0, rect_0.content_mask_0.bounds_0.origin_0);
    output_0.position_1 = device_position_0(_S3 + unit_vertex_0(vertex_id_2) * max(min(rect_0.bounds_1.origin_0 + rect_0.bounds_1.size_0, rect_0.content_mask_0.bounds_0.origin_0 + rect_0.content_mask_0.bounds_0.size_0) - _S3, vec2<f32>(0.0f)));
    return output_0;
}

fn extended_backdrop_0() -> bool
{
    return false;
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
    var h_1 : f32 = f32(code_0 - u32(1)) / 4094.0f;
    var convex_0 : bool = (h_1 >= 0.5f);
    var a_1 : vec2<f32> = vec2<f32>(r_0, 0.0f);
    var b_0 : vec2<f32> = vec2<f32>(0.0f, r_0);
    var _S6 : f32 = inset_0.x;
    var _S7 : f32 = inset_0.y;
    var start_0 : f32;
    var a_2 : vec2<f32>;
    var b_1 : vec2<f32>;
    if(((_S6 > 0.0f) | ((_S7 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_1 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S6 - _S7, - r_0, r_0);
        if(((h_1 <= 0.5f) & (((abs(d_0)) >= r_0))))
        {
            return -3.00000000549775576e+38f;
        }
        if(d_0 != 0.0f)
        {
            var s_1 : f32 = sqrt(2.0f * r_0 * r_0 - d_0 * d_0);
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
        var b_2 : vec2<f32> = b_0 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S6);
        a_2 = a_1 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S7);
        b_1 = b_2;
    }
    else
    {
        a_2 = a_1;
        b_1 = b_0;
    }
    var _S8 : f32 = a_2.x;
    var _S9 : f32 = b_1.x;
    var _S10 : f32 = _S8 - _S9;
    var _S11 : f32 = b_1.y;
    var _S12 : f32 = a_2.y;
    var _S13 : f32 = _S11 - _S12;
    var axes_0 : vec2<f32> = vec2<f32>(_S10, _S13);
    if(((_S10 <= 0.0f) | ((_S13 <= 0.0f))))
    {
        return -3.00000000549775576e+38f;
    }
    if(convex_0)
    {
        start_0 = h_1;
    }
    else
    {
        start_0 = 1.0f - h_1;
    }
    var n_0 : f32 = -0.69314718246459961f / min(log(start_0), -9.9999997473787516e-05f);
    if(convex_0)
    {
        a_2 = (vec2<f32>(_S8, _S11) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - vec2<f32>(_S9, _S12)) / axes_0;
    }
    var _S14 : vec2<f32> = max(a_2, vec2<f32>(0.0f));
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
    var l_1 : f32 = _S17 * shape_pow_0(shape_pow_0(_S15 / _S17, n_0) + shape_pow_0(_S16 / _S17, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S19 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S15 / l_1, _S19), shape_pow_0(_S16 / l_1, _S19));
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

fn shaped_quad_sdf_0( pt_0 : vec2<f32>,  bounds_2 : Bounds_0,  corner_radii_3 : Corners_0,  shapes_1 : CornerShapes_0) -> f32
{
    var half_size_0 : vec2<f32> = bounds_2.size_0 / vec2<f32>(2.0f);
    var center_to_point_2 : vec2<f32> = pt_0 - (bounds_2.origin_0 + half_size_0);
    var corner_radius_1 : f32 = pick_corner_radius_0(center_to_point_2, corner_radii_3);
    var corner_to_point_0 : vec2<f32> = abs(center_to_point_2) - half_size_0;
    var word_2 : u32 = pick_corner_shape_0(center_to_point_2, shapes_1);
    if(((word_2 & (u32(4095)))) == u32(0))
    {
        return quad_sdf_impl_0(corner_to_point_0 + vec2<f32>(corner_radius_1), corner_radius_1);
    }
    var inset_1 : vec2<f32> = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_1 - corner_to_point_0, corner_radius_1, word_2, inset_1));
}

fn sample_backdrop_0( source_0 : texture_2d<f32>,  uv_0 : vec2<f32>) -> vec4<f32>
{
    return (textureSampleLevel((source_0), (clamp_sampler_0), (uv_0), (0.0f)));
}

fn clamp_premultiplied_0( color_0 : vec4<f32>,  extended_0 : bool) -> vec4<f32>
{
    var alpha_0 : f32 = saturate(color_0.w);
    var bound_0 : f32;
    if(extended_0)
    {
        bound_0 = 65504.0f;
    }
    else
    {
        bound_0 = alpha_0;
    }
    return vec4<f32>(clamp(color_0.xyz, vec3<f32>(0.0f), vec3<f32>(bound_0)), alpha_0);
}

fn hsla_to_rgba_0( hsla_0 : Hsla_0) -> vec4<f32>
{
    var h_2 : f32 = hsla_0.h_0 * 6.0f;
    var c_0 : f32 = (1.0f - abs(2.0f * hsla_0.l_0 - 1.0f)) * hsla_0.s_0;
    var x_1 : f32 = c_0 * (1.0f - abs(((((h_2)) % ((2.0f)))) - 1.0f));
    var m_0 : f32 = hsla_0.l_0 - c_0 / 2.0f;
    var r_1 : f32;
    var g_0 : f32;
    var b_3 : f32;
    if(((h_2 >= 0.0f) & ((h_2 < 1.0f))))
    {
        r_1 = c_0;
        g_0 = x_1;
        b_3 = 0.0f;
    }
    else
    {
        if(((h_2 >= 1.0f) & ((h_2 < 2.0f))))
        {
            r_1 = x_1;
            g_0 = c_0;
            b_3 = 0.0f;
        }
        else
        {
            if(((h_2 >= 2.0f) & ((h_2 < 3.0f))))
            {
                r_1 = 0.0f;
                g_0 = c_0;
                b_3 = x_1;
            }
            else
            {
                if(((h_2 >= 3.0f) & ((h_2 < 4.0f))))
                {
                    r_1 = 0.0f;
                    g_0 = x_1;
                    b_3 = c_0;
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
                    var _S20 : f32 = g_0;
                    g_0 = 0.0f;
                    b_3 = _S20;
                }
            }
        }
    }
    var rgba_0 : vec4<f32>;
    rgba_0[i32(0)] = r_1 + m_0;
    rgba_0[i32(1)] = g_0 + m_0;
    rgba_0[i32(2)] = b_3 + m_0;
    rgba_0[i32(3)] = hsla_0.a_0;
    return rgba_0;
}

fn content_mask_coverage_0( position_2 : vec2<f32>,  mask_0 : Bounds_0,  radii_0 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    if((((((((radii_0.top_left_0) == 0.0f) & (((radii_0.top_right_0) == 0.0f)))) & (((radii_0.bottom_right_0) == 0.0f)))) & (((radii_0.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_2, mask_0, radii_0, shapes_2));
}

fn content_mask_coverage_1( position_3 : vec2<f32>,  mask_1 : ContentMask_0) -> f32
{
    return content_mask_coverage_0(position_3, mask_1.bounds_0, mask_1.corner_radii_0, mask_1.corner_shapes_0);
}

fn composite_blur_rect_0( input_1 : BlurRectVarying_0,  extended_1 : bool) -> vec4<f32>
{
    var rect_1 : BackdropBlurRect_0 = load_backdrop_blur_rect_0(input_1.blur_rect_id_0);
    var position_4 : vec2<f32> = input_1.position_1.xy;
    var uv_1 : vec2<f32> = position_4 / globals_0.viewport_size_0;
    var shape_alpha_0 : f32 = saturate(0.5f - shaped_quad_sdf_0(position_4, rect_1.bounds_1, rect_1.corner_radii_1, rect_1.corner_shapes_1));
    var original_0 : vec4<f32> = sample_backdrop_0(backdrop_page_0, uv_1);
    var blurred_0 : vec4<f32> = sample_backdrop_0(processed_0, uv_1);
    if((rect_1.saturation_0) != 1.0f)
    {
        var _S21 : vec3<f32> = vec3<f32>((blurred_0.y + 0.21299999952316284f * (blurred_0.x - blurred_0.y) + 0.071999996900558472f * (blurred_0.z - blurred_0.y)));
        var _S22 : vec3<f32> = _S21 + vec3<f32>(rect_1.saturation_0) * (blurred_0.xyz - _S21);
        blurred_0.x = _S22.x;
        blurred_0.y = _S22.y;
        blurred_0.z = _S22.z;
        blurred_0 = clamp_premultiplied_0(blurred_0, extended_1);
    }
    var tint_1 : vec4<f32> = hsla_to_rgba_0(rect_1.tint_0);
    var _S23 : f32 = tint_1.w;
    if((_S23 > 0.0f))
    {
        blurred_0 = clamp_premultiplied_0(vec4<f32>(tint_1.xyz * vec3<f32>(_S23), _S23) + blurred_0 * vec4<f32>((1.0f - _S23)), extended_1);
    }
    return clamp_premultiplied_0(mix(original_0, blurred_0, vec4<f32>((shape_alpha_0 * saturate(rect_1.opacity_0) * content_mask_coverage_1(position_4, rect_1.content_mask_0)))), extended_1);
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) blur_rect_id_1 : u32,
};

@fragment
fn blur_rect_fragment( _S24 : pixelInput_0, @builtin(position) position_5 : vec4<f32>) -> pixelOutput_0
{
    var _S25 : BlurRectVarying_0 = BlurRectVarying_0( position_5, _S24.blur_rect_id_1 );
    var _S26 : pixelOutput_0 = pixelOutput_0( composite_blur_rect_0(_S25, extended_backdrop_0()) );
    return _S26;
}

struct pixelOutput_1
{
    @location(0) output_2 : vec4<f32>,
};

struct pixelInput_1
{
    @interpolate(flat) @location(0) blur_rect_id_2 : u32,
};

@fragment
fn blur_rect_extended_fragment( _S27 : pixelInput_1, @builtin(position) position_6 : vec4<f32>) -> pixelOutput_1
{
    var _S28 : BlurRectVarying_0 = BlurRectVarying_0( position_6, _S27.blur_rect_id_2 );
    var _S29 : pixelOutput_1 = pixelOutput_1( composite_blur_rect_0(_S28, true) );
    return _S29;
}
