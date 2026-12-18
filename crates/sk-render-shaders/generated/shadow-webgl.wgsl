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

struct Shadow_0
{
     order_0 : u32,
     blur_radius_0 : f32,
     bounds_1 : Bounds_0,
     corner_radii_1 : Corners_0,
     content_mask_0 : ContentMask_0,
     color_0 : Hsla_0,
     shape_bounds_0 : Bounds_0,
     shape_corner_radii_0 : Corners_0,
     inset_0 : u32,
     pad_0 : u32,
     transformation_0 : TransformationMatrix_0,
     element_bounds_0 : Bounds_0,
     corner_shapes_1 : CornerShapes_0,
};

fn read_shadow_0( base_6 : u32) -> Shadow_0
{
    var value_6 : Shadow_0;
    var _S30 : u32 = read_word_0(base_6);
    value_6.order_0 = _S30;
    var _S31 : u32 = read_word_0(base_6 + u32(1));
    value_6.blur_radius_0 = (bitcast<f32>((_S31)));
    var _S32 : Bounds_0 = read_bounds_0(base_6 + u32(2));
    value_6.bounds_1 = _S32;
    var _S33 : Corners_0 = read_corners_0(base_6 + u32(6));
    value_6.corner_radii_1 = _S33;
    var _S34 : ContentMask_0 = read_content_mask_0(base_6 + u32(10));
    value_6.content_mask_0 = _S34;
    var _S35 : Hsla_0 = read_hsla_0(base_6 + u32(22));
    value_6.color_0 = _S35;
    var _S36 : Bounds_0 = read_bounds_0(base_6 + u32(26));
    value_6.shape_bounds_0 = _S36;
    var _S37 : Corners_0 = read_corners_0(base_6 + u32(30));
    value_6.shape_corner_radii_0 = _S37;
    var _S38 : u32 = read_word_0(base_6 + u32(34));
    value_6.inset_0 = _S38;
    var _S39 : u32 = read_word_0(base_6 + u32(35));
    value_6.pad_0 = _S39;
    var _S40 : TransformationMatrix_0 = read_transformation_matrix_0(base_6 + u32(36));
    value_6.transformation_0 = _S40;
    var _S41 : Bounds_0 = read_bounds_0(base_6 + u32(42));
    value_6.element_bounds_0 = _S41;
    var _S42 : CornerShapes_0 = read_corner_shapes_0(base_6 + u32(46));
    value_6.corner_shapes_1 = _S42;
    return value_6;
}

fn load_shadow_0( index_1 : u32) -> Shadow_0
{
    var _S43 : Shadow_0 = read_shadow_0(index_1 * u32(50));
    return _S43;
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
                    var _S44 : f32 = g_0;
                    g_0 = 0.0f;
                    b_0 = _S44;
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

fn erf7_0( x_1 : f32) -> f32
{
    var _S45 : f32 = clamp(x_1, -10.0f, 10.0f) * (2.0f / sqrt(3.1415927410125732f));
    var xx_0 : f32 = _S45 * _S45;
    var _S46 : f32 = _S45 + (0.24295000731945038f + (0.033950001001358032f + 0.010400000028312206f * xx_0) * xx_0) * (_S45 * xx_0);
    return _S46 / sqrt(1.0f + _S46 * _S46);
}

struct PreparedBlurredRoundedRect_0
{
     shape_0 : vec4<f32>,
     r1_0 : vec4<f32>,
     exponent_0 : vec4<f32>,
     scale_0 : vec4<f32>,
};

fn prepare_blurred_rounded_rect_0( size_1 : vec2<f32>,  corner_radii_2 : Corners_0,  sigma_0 : f32) -> PreparedBlurredRoundedRect_0
{
    var _S47 : f32 = max(sigma_0 * sqrt(2.0f), 9.99999997475242708e-07f);
    var s_inv_0 : f32 = 1.0f / _S47;
    var _S48 : f32 = size_1.x;
    var _S49 : f32 = size_1.y;
    var _S50 : f32 = min(_S48, _S49);
    var radii_0 : vec4<f32> = vec4<f32>(corner_radii_2.top_left_0, corner_radii_2.top_right_0, corner_radii_2.bottom_right_0, corner_radii_2.bottom_left_0);
    var _S51 : vec4<f32> = radii_0 * radii_0;
    var _S52 : vec4<f32> = vec4<f32>((0.5f * _S50));
    var _S53 : vec4<f32> = min(sqrt(_S51 + vec4<f32>((1.3224999904632568f * _S47 * _S47))), _S52);
    var _S54 : vec4<f32> = min(sqrt(_S51 + vec4<f32>((4.0f * _S47 * _S47))), _S52);
    var half_extent_0 : vec2<f32> = vec2<f32>((0.5f * s_inv_0)) * size_1;
    var _S55 : f32 = half_extent_0.x;
    var _S56 : f32 = half_extent_0.y;
    var delta_0 : f32 = 1.25f * _S47 * (exp(- _S55 * _S55) - exp(- _S56 * _S56));
    var _S57 : f32 = _S48 + min(delta_0, 0.0f);
    var _S58 : f32 = _S49 - max(delta_0, 0.0f);
    var _S59 : vec4<f32> = vec4<f32>(0.5f);
    var peak_0 : vec4<f32> = vec4<f32>((s_inv_0 * 0.5f)) * (vec4<f32>(max(_S57, _S58)) - _S59 * radii_0);
    var output_0 : PreparedBlurredRoundedRect_0;
    output_0.shape_0 = vec4<f32>(vec2<f32>(0.5f) * vec2<f32>(_S57, _S58), s_inv_0, _S50);
    output_0.r1_0 = _S54;
    output_0.exponent_0 = vec4<f32>(2.0f) * _S54 / _S53;
    output_0.scale_0 = _S59 * vec4<f32>(erf7_0(peak_0.x), erf7_0(peak_0.y), erf7_0(peak_0.z), erf7_0(peak_0.w));
    return output_0;
}

fn clip_distances_0( position_1 : vec2<f32>,  origin_1 : vec2<f32>,  size_2 : vec2<f32>) -> vec4<f32>
{
    var tl_0 : vec2<f32> = position_1 - origin_1;
    var br_0 : vec2<f32> = origin_1 + size_2 - position_1;
    return vec4<f32>(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

fn clip_distances_1( position_2 : vec2<f32>,  mask_0 : Bounds_0) -> vec4<f32>
{
    return clip_distances_0(position_2, mask_0.origin_0, mask_0.size_0);
}

struct ShadowVarying_0
{
    @builtin(position) position_3 : vec4<f32>,
    @interpolate(flat) @location(0) shadow_id_0 : u32,
    @location(1) local_position_0 : vec2<f32>,
    @interpolate(flat) @location(2) color_1 : vec4<f32>,
    @interpolate(flat) @location(3) blur_shape_0 : vec4<f32>,
    @interpolate(flat) @location(4) blur_r1_0 : vec4<f32>,
    @interpolate(flat) @location(5) blur_exponent_0 : vec4<f32>,
    @interpolate(flat) @location(6) blur_scale_0 : vec4<f32>,
    @location(7) clip_distance_0 : vec4<f32>,
};

@vertex
fn shadow_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> ShadowVarying_0
{
    var _S60 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var index_2 : u32 = instance_index_1(_S60);
    var shadow_0 : Shadow_0 = load_shadow_0(index_2);
    var output_1 : ShadowVarying_0;
    output_1.shadow_id_0 = index_2;
    var _S61 : vec2<f32> = unit_vertex_0(vertex_id_2) * shadow_0.bounds_1.size_0 + shadow_0.bounds_1.origin_0;
    output_1.local_position_0 = _S61;
    var position_4 : vec2<f32> = transform_position_0(_S61, shadow_0.transformation_0);
    output_1.position_3 = device_position_0(position_4);
    output_1.color_1 = hsla_to_rgba_0(shadow_0.color_0);
    var blur_0 : PreparedBlurredRoundedRect_0 = prepare_blurred_rounded_rect_0(shadow_0.shape_bounds_0.size_0, shadow_0.shape_corner_radii_0, shadow_0.blur_radius_0);
    output_1.blur_shape_0 = blur_0.shape_0;
    output_1.blur_r1_0 = blur_0.r1_0;
    output_1.blur_exponent_0 = blur_0.exponent_0;
    output_1.blur_scale_0 = blur_0.scale_0;
    output_1.clip_distance_0 = clip_distances_1(position_4, shadow_0.content_mask_0.bounds_0);
    return output_1;
}

fn CornerShapes_x24init_0( top_left_2 : u32,  top_right_2 : u32,  bottom_right_2 : u32,  bottom_left_2 : u32) -> CornerShapes_0
{
    var _S62 : CornerShapes_0;
    _S62.top_left_1 = top_left_2;
    _S62.top_right_1 = top_right_2;
    _S62.bottom_right_1 = bottom_right_2;
    _S62.bottom_left_1 = bottom_left_2;
    return _S62;
}

fn corner_shapes_without_insets_0( shapes_0 : CornerShapes_0) -> CornerShapes_0
{
    return CornerShapes_x24init_0(((shapes_0.top_left_1) & (u32(4095))), ((shapes_0.top_right_1) & (u32(4095))), ((shapes_0.bottom_right_1) & (u32(4095))), ((shapes_0.bottom_left_1) & (u32(4095))));
}

fn pick_corner_radius_0( center_to_point_0 : vec2<f32>,  corner_radii_3 : Corners_0) -> f32
{
    if(((center_to_point_0.x) < 0.0f))
    {
        if(((center_to_point_0.y) < 0.0f))
        {
            return corner_radii_3.top_left_0;
        }
        else
        {
            return corner_radii_3.bottom_left_0;
        }
    }
    else
    {
        if(((center_to_point_0.y) < 0.0f))
        {
            return corner_radii_3.top_right_0;
        }
        else
        {
            return corner_radii_3.bottom_right_0;
        }
    }
}

fn pick_corner_shape_0( center_to_point_1 : vec2<f32>,  shapes_1 : CornerShapes_0) -> u32
{
    var _S63 : u32;
    if(((center_to_point_1.x) < 0.0f))
    {
        if(((center_to_point_1.y) < 0.0f))
        {
            _S63 = shapes_1.top_left_1;
        }
        else
        {
            _S63 = shapes_1.bottom_left_1;
        }
        return _S63;
    }
    if(((center_to_point_1.y) < 0.0f))
    {
        _S63 = shapes_1.top_right_1;
    }
    else
    {
        _S63 = shapes_1.bottom_right_1;
    }
    return _S63;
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

fn shape_pow_0( x_2 : f32,  e_0 : f32) -> f32
{
    var _S64 : f32;
    if((x_2 <= 0.0f))
    {
        _S64 = 0.0f;
    }
    else
    {
        _S64 = exp2(e_0 * log2(x_2));
    }
    return _S64;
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
    var a_1 : vec2<f32> = vec2<f32>(r_1, 0.0f);
    var b_1 : vec2<f32> = vec2<f32>(0.0f, r_1);
    var _S65 : f32 = inset_1.x;
    var _S66 : f32 = inset_1.y;
    var start_0 : f32;
    var a_2 : vec2<f32>;
    var b_2 : vec2<f32>;
    if(((_S65 > 0.0f) | ((_S66 > 0.0f))))
    {
        var cp_0 : f32 = saturate(2.4142136573791504f * h_2 - 0.70710676908493042f);
        var d_0 : f32 = clamp(_S65 - _S66, - r_1, r_1);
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
        var b_3 : vec2<f32> = b_1 + normalize(vec2<f32>(end_0, 1.0f - end_0)) * vec2<f32>(_S65);
        a_2 = a_1 + normalize(vec2<f32>(1.0f - start_0, start_0)) * vec2<f32>(_S66);
        b_2 = b_3;
    }
    else
    {
        a_2 = a_1;
        b_2 = b_1;
    }
    var _S67 : f32 = a_2.x;
    var _S68 : f32 = b_2.x;
    var _S69 : f32 = _S67 - _S68;
    var _S70 : f32 = b_2.y;
    var _S71 : f32 = a_2.y;
    var _S72 : f32 = _S70 - _S71;
    var axes_0 : vec2<f32> = vec2<f32>(_S69, _S72);
    if(((_S69 <= 0.0f) | ((_S72 <= 0.0f))))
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
        a_2 = (vec2<f32>(_S67, _S70) - q_0) / axes_0;
    }
    else
    {
        a_2 = (q_0 - vec2<f32>(_S68, _S71)) / axes_0;
    }
    var _S73 : vec2<f32> = max(a_2, vec2<f32>(0.0f));
    var _S74 : f32 = _S73.x;
    var _S75 : f32 = _S73.y;
    var _S76 : f32 = max(_S74, _S75);
    if((_S76 <= 0.0f))
    {
        var _S77 : f32 = min(_S69, _S72);
        if(convex_0)
        {
            start_0 = - _S77;
        }
        else
        {
            start_0 = _S77;
        }
        return start_0;
    }
    var l_1 : f32 = _S76 * shape_pow_0(shape_pow_0(_S74 / _S76, n_0) + shape_pow_0(_S75 / _S76, n_0), 1.0f / n_0);
    var slope_0 : vec2<f32>;
    if((n_0 > 1.0001000165939331f))
    {
        var _S78 : f32 = n_0 - 1.0f;
        slope_0 = vec2<f32>(shape_pow_0(_S74 / l_1, _S78), shape_pow_0(_S75 / l_1, _S78));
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

fn shaped_quad_sdf_0( pt_0 : vec2<f32>,  bounds_2 : Bounds_0,  corner_radii_4 : Corners_0,  shapes_2 : CornerShapes_0) -> f32
{
    var half_size_0 : vec2<f32> = bounds_2.size_0 / vec2<f32>(2.0f);
    var center_to_point_2 : vec2<f32> = pt_0 - (bounds_2.origin_0 + half_size_0);
    var corner_radius_1 : f32 = pick_corner_radius_0(center_to_point_2, corner_radii_4);
    var corner_to_point_0 : vec2<f32> = abs(center_to_point_2) - half_size_0;
    var word_2 : u32 = pick_corner_shape_0(center_to_point_2, shapes_2);
    if(((word_2 & (u32(4095)))) == u32(0))
    {
        return quad_sdf_impl_0(corner_to_point_0 + vec2<f32>(corner_radius_1), corner_radius_1);
    }
    var inset_2 : vec2<f32> = corner_shape_insets_0(word_2);
    return max(max(corner_to_point_0.x, corner_to_point_0.y), shaped_corner_piece_0(inset_2 - corner_to_point_0, corner_radius_1, word_2, inset_2));
}

fn PreparedBlurredRoundedRect_x24init_0( shape_1 : vec4<f32>,  r1_1 : vec4<f32>,  exponent_1 : vec4<f32>,  scale_1 : vec4<f32>) -> PreparedBlurredRoundedRect_0
{
    var _S79 : PreparedBlurredRoundedRect_0;
    _S79.shape_0 = shape_1;
    _S79.r1_0 = r1_1;
    _S79.exponent_0 = exponent_1;
    _S79.scale_0 = scale_1;
    return _S79;
}

fn Corners_x24init_0( top_left_3 : f32,  top_right_3 : f32,  bottom_right_3 : f32,  bottom_left_3 : f32) -> Corners_0
{
    var _S80 : Corners_0;
    _S80.top_left_0 = top_left_3;
    _S80.top_right_0 = top_right_3;
    _S80.bottom_right_0 = bottom_right_3;
    _S80.bottom_left_0 = bottom_left_3;
    return _S80;
}

fn pick_corner_0( center_to_point_3 : vec2<f32>,  values_0 : vec4<f32>) -> f32
{
    return pick_corner_radius_0(center_to_point_3, Corners_x24init_0(values_0.x, values_0.y, values_0.z, values_0.w));
}

fn blurred_rounded_rect_0( center_to_point_4 : vec2<f32>,  prepared_0 : PreparedBlurredRoundedRect_0) -> f32
{
    var r1_2 : f32 = pick_corner_0(center_to_point_4, prepared_0.r1_0);
    var exponent_2 : f32 = pick_corner_0(center_to_point_4, prepared_0.exponent_0);
    var scale_2 : f32 = pick_corner_0(center_to_point_4, prepared_0.scale_0);
    var s_inv_1 : f32 = prepared_0.shape_0.z;
    var min_edge_0 : f32 = prepared_0.shape_0.w;
    var p0_0 : vec2<f32> = abs(center_to_point_4) - (prepared_0.shape_0.xy - vec2<f32>(r1_2));
    var _S81 : vec2<f32> = max(p0_0, vec2<f32>(0.0f));
    var d_pos_0 : f32;
    if((all(((_S81 > vec2<f32>(0.0f))))))
    {
        d_pos_0 = pow(pow(_S81.x, exponent_2) + pow(_S81.y, exponent_2), 1.0f / exponent_2);
    }
    else
    {
        d_pos_0 = _S81.x + _S81.y;
    }
    var d_1 : f32 = d_pos_0 + min(max(p0_0.x, p0_0.y), 0.0f) - r1_2;
    return scale_2 * (erf7_0(s_inv_1 * (min_edge_0 + d_1)) - erf7_0(s_inv_1 * d_1));
}

fn content_mask_coverage_0( position_5 : vec2<f32>,  mask_1 : Bounds_0,  radii_1 : Corners_0,  shapes_3 : CornerShapes_0) -> f32
{
    if((((((((radii_1.top_left_0) == 0.0f) & (((radii_1.top_right_0) == 0.0f)))) & (((radii_1.bottom_right_0) == 0.0f)))) & (((radii_1.bottom_left_0) == 0.0f))))
    {
        return 1.0f;
    }
    return saturate(0.5f - shaped_quad_sdf_0(position_5, mask_1, radii_1, shapes_3));
}

fn content_mask_coverage_1( position_6 : vec2<f32>,  mask_2 : ContentMask_0) -> f32
{
    return content_mask_coverage_0(position_6, mask_2.bounds_0, mask_2.corner_radii_0, mask_2.corner_shapes_0);
}

fn blend_color_0( color_2 : vec4<f32>,  coverage_0 : f32) -> vec4<f32>
{
    var _S82 : vec4<f32> = color_2;
    _S82[i32(3)] = _S82[i32(3)] * coverage_0;
    if((globals_0.premultiplied_alpha_0) != u32(0))
    {
        var _S83 : vec3<f32> = _S82.xyz * vec3<f32>(_S82.w);
        _S82.x = _S83.x;
        _S82.y = _S83.y;
        _S82.z = _S83.z;
    }
    return _S82;
}

struct pixelOutput_0
{
    @location(0) output_2 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) shadow_id_1 : u32,
    @location(1) local_position_1 : vec2<f32>,
    @interpolate(flat) @location(2) color_3 : vec4<f32>,
    @interpolate(flat) @location(3) blur_shape_1 : vec4<f32>,
    @interpolate(flat) @location(4) blur_r1_1 : vec4<f32>,
    @interpolate(flat) @location(5) blur_exponent_1 : vec4<f32>,
    @interpolate(flat) @location(6) blur_scale_1 : vec4<f32>,
    @location(7) clip_distance_1 : vec4<f32>,
};

@fragment
fn shadow_fragment( _S84 : pixelInput_0, @builtin(position) position_7 : vec4<f32>) -> pixelOutput_0
{
    if((any((((_S84.clip_distance_1) < vec4<f32>(0.0f))))))
    {
        var _S85 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f) );
        return _S85;
    }
    var shadow_1 : Shadow_0 = load_shadow_0(_S84.shadow_id_1);
    var element_shapes_0 : CornerShapes_0 = corner_shapes_without_insets_0(shadow_1.corner_shapes_1);
    var alpha_0 : f32;
    if((shadow_1.blur_radius_0) == 0.0f)
    {
        alpha_0 = saturate(0.5f - shaped_quad_sdf_0(_S84.local_position_1, shadow_1.shape_bounds_0, shadow_1.shape_corner_radii_0, shadow_1.corner_shapes_1));
    }
    else
    {
        var center_to_point_5 : vec2<f32> = _S84.local_position_1 - (shadow_1.shape_bounds_0.origin_0 + shadow_1.shape_bounds_0.size_0 / vec2<f32>(2.0f));
        if((((pick_corner_shape_0(center_to_point_5, shadow_1.corner_shapes_1)) & (u32(4095)))) == u32(0))
        {
            alpha_0 = blurred_rounded_rect_0(center_to_point_5, PreparedBlurredRoundedRect_x24init_0(_S84.blur_shape_1, _S84.blur_r1_1, _S84.blur_exponent_1, _S84.blur_scale_1));
        }
        else
        {
            var d_2 : f32 = shaped_quad_sdf_0(_S84.local_position_1, shadow_1.shape_bounds_0, shadow_1.shape_corner_radii_0, shadow_1.corner_shapes_1);
            var s_inv_2 : f32 = _S84.blur_shape_1.z;
            alpha_0 = pick_corner_0(center_to_point_5, _S84.blur_scale_1) * (erf7_0(s_inv_2 * (_S84.blur_shape_1.w + d_2)) - erf7_0(s_inv_2 * d_2));
        }
    }
    if((shadow_1.inset_0) == u32(1))
    {
        alpha_0 = (1.0f - alpha_0) * saturate(0.5f - shaped_quad_sdf_0(_S84.local_position_1, shadow_1.element_bounds_0, shadow_1.corner_radii_1, element_shapes_0));
    }
    else
    {
        if((shadow_1.inset_0) == u32(0))
        {
            alpha_0 = alpha_0 * saturate(0.5f + shaped_quad_sdf_0(_S84.local_position_1, shadow_1.element_bounds_0, shadow_1.corner_radii_1, element_shapes_0));
        }
    }
    var _S86 : pixelOutput_0 = pixelOutput_0( blend_color_0(_S84.color_3, alpha_0 * content_mask_coverage_1(position_7.xy, shadow_1.content_mask_0)) );
    return _S86;
}
