@binding(0) @group(1) var<storage, read> words_0 : array<u32>;

struct FrameGlobals_std140_0
{
    @align(16) gamma_ratios_0 : vec4<f32>,
    @align(16) viewport_size_0 : vec2<f32>,
    @align(8) grayscale_enhanced_contrast_0 : f32,
    @align(4) subpixel_enhanced_contrast_0 : f32,
    @align(16) is_bgr_0 : u32,
    @align(4) extended_range_0 : u32,
    @align(8) padding_0 : vec2<u32>,
};

@binding(0) @group(0) var<uniform> globals_0 : FrameGlobals_std140_0;
@binding(7) @group(2) var content_0 : texture_2d<f32>;

@binding(1) @group(2) var clamp_sampler_0 : sampler;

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

struct EffectQuad_0
{
     order_0 : u32,
     effect_id_0 : u32,
     bounds_1 : Bounds_0,
     content_mask_0 : ContentMask_0,
     corner_radii_1 : Corners_0,
     params_0 : array<f32, i32(32)>,
     opacity_0 : f32,
     time_0 : f32,
     bleed_0 : f32,
     backdrop_blur_radius_0 : f32,
     scale_0 : f32,
     flags_0 : u32,
     corner_shapes_1 : CornerShapes_0,
     backdrop_reach_0 : f32,
     pad_0 : u32,
};

fn read_effect_quad_0( base_4 : u32) -> EffectQuad_0
{
    var value_4 : EffectQuad_0;
    value_4.order_0 = read_word_0(base_4);
    value_4.effect_id_0 = read_word_0(base_4 + u32(1));
    value_4.bounds_1 = read_bounds_0(base_4 + u32(2));
    value_4.content_mask_0 = read_content_mask_0(base_4 + u32(6));
    value_4.corner_radii_1 = read_corners_0(base_4 + u32(18));
    value_4.params_0[i32(0)] = (bitcast<f32>((read_word_0(base_4 + u32(22)))));
    value_4.params_0[i32(1)] = (bitcast<f32>((read_word_0(base_4 + u32(23)))));
    value_4.params_0[i32(2)] = (bitcast<f32>((read_word_0(base_4 + u32(24)))));
    value_4.params_0[i32(3)] = (bitcast<f32>((read_word_0(base_4 + u32(25)))));
    value_4.params_0[i32(4)] = (bitcast<f32>((read_word_0(base_4 + u32(26)))));
    value_4.params_0[i32(5)] = (bitcast<f32>((read_word_0(base_4 + u32(27)))));
    value_4.params_0[i32(6)] = (bitcast<f32>((read_word_0(base_4 + u32(28)))));
    value_4.params_0[i32(7)] = (bitcast<f32>((read_word_0(base_4 + u32(29)))));
    value_4.params_0[i32(8)] = (bitcast<f32>((read_word_0(base_4 + u32(30)))));
    value_4.params_0[i32(9)] = (bitcast<f32>((read_word_0(base_4 + u32(31)))));
    value_4.params_0[i32(10)] = (bitcast<f32>((read_word_0(base_4 + u32(32)))));
    value_4.params_0[i32(11)] = (bitcast<f32>((read_word_0(base_4 + u32(33)))));
    value_4.params_0[i32(12)] = (bitcast<f32>((read_word_0(base_4 + u32(34)))));
    value_4.params_0[i32(13)] = (bitcast<f32>((read_word_0(base_4 + u32(35)))));
    value_4.params_0[i32(14)] = (bitcast<f32>((read_word_0(base_4 + u32(36)))));
    value_4.params_0[i32(15)] = (bitcast<f32>((read_word_0(base_4 + u32(37)))));
    value_4.params_0[i32(16)] = (bitcast<f32>((read_word_0(base_4 + u32(38)))));
    value_4.params_0[i32(17)] = (bitcast<f32>((read_word_0(base_4 + u32(39)))));
    value_4.params_0[i32(18)] = (bitcast<f32>((read_word_0(base_4 + u32(40)))));
    value_4.params_0[i32(19)] = (bitcast<f32>((read_word_0(base_4 + u32(41)))));
    value_4.params_0[i32(20)] = (bitcast<f32>((read_word_0(base_4 + u32(42)))));
    value_4.params_0[i32(21)] = (bitcast<f32>((read_word_0(base_4 + u32(43)))));
    value_4.params_0[i32(22)] = (bitcast<f32>((read_word_0(base_4 + u32(44)))));
    value_4.params_0[i32(23)] = (bitcast<f32>((read_word_0(base_4 + u32(45)))));
    value_4.params_0[i32(24)] = (bitcast<f32>((read_word_0(base_4 + u32(46)))));
    value_4.params_0[i32(25)] = (bitcast<f32>((read_word_0(base_4 + u32(47)))));
    value_4.params_0[i32(26)] = (bitcast<f32>((read_word_0(base_4 + u32(48)))));
    value_4.params_0[i32(27)] = (bitcast<f32>((read_word_0(base_4 + u32(49)))));
    value_4.params_0[i32(28)] = (bitcast<f32>((read_word_0(base_4 + u32(50)))));
    value_4.params_0[i32(29)] = (bitcast<f32>((read_word_0(base_4 + u32(51)))));
    value_4.params_0[i32(30)] = (bitcast<f32>((read_word_0(base_4 + u32(52)))));
    value_4.params_0[i32(31)] = (bitcast<f32>((read_word_0(base_4 + u32(53)))));
    value_4.opacity_0 = (bitcast<f32>((read_word_0(base_4 + u32(54)))));
    value_4.time_0 = (bitcast<f32>((read_word_0(base_4 + u32(55)))));
    value_4.bleed_0 = (bitcast<f32>((read_word_0(base_4 + u32(56)))));
    value_4.backdrop_blur_radius_0 = (bitcast<f32>((read_word_0(base_4 + u32(57)))));
    value_4.scale_0 = (bitcast<f32>((read_word_0(base_4 + u32(58)))));
    value_4.flags_0 = read_word_0(base_4 + u32(59));
    value_4.corner_shapes_1 = read_corner_shapes_0(base_4 + u32(60));
    value_4.backdrop_reach_0 = (bitcast<f32>((read_word_0(base_4 + u32(64)))));
    value_4.pad_0 = read_word_0(base_4 + u32(65));
    return value_4;
}

fn load_effect_quad_0( index_1 : u32) -> EffectQuad_0
{
    return read_effect_quad_0(index_1 * u32(66));
}

fn unit_vertex_0( vertex_id_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_1 & (u32(1)))), 0.5f * f32((vertex_id_1 & (u32(2)))));
}

fn device_position_0( position_0 : vec2<f32>) -> vec4<f32>
{
    return vec4<f32>(position_0 / globals_0.viewport_size_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct EffectVarying_0
{
    @interpolate(flat) @location(0) effect_quad_id_0 : u32,
    @builtin(position) position_1 : vec4<f32>,
};

@vertex
fn effect_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> EffectVarying_0
{
    var _S1 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var output_0 : EffectVarying_0;
    var _S2 : u32 = instance_index_1(_S1);
    output_0.effect_quad_id_0 = _S2;
    var quad_0 : EffectQuad_0 = load_effect_quad_0(_S2);
    var unit_0 : vec2<f32> = unit_vertex_0(vertex_id_2);
    var _S3 : vec2<f32> = max(quad_0.bounds_1.origin_0, quad_0.content_mask_0.bounds_0.origin_0);
    var position_2 : vec2<f32> = _S3 + unit_0 * max(min(quad_0.bounds_1.origin_0 + quad_0.bounds_1.size_0, quad_0.content_mask_0.bounds_0.origin_0 + quad_0.content_mask_0.bounds_0.size_0) - _S3, vec2<f32>(0.0f));
    var _S4 : vec4<f32>;
    if((((quad_0.flags_0) & (u32(8)))) != u32(0))
    {
        _S4 = vec4<f32>(unit_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
    }
    else
    {
        _S4 = device_position_0(position_2);
    }
    output_0.position_1 = _S4;
    return output_0;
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

fn effect_coverage_0( position_3 : vec2<f32>,  bounds_2 : Bounds_0,  radii_0 : Corners_0) -> f32
{
    var half_size_0 : vec2<f32> = bounds_2.size_0 * vec2<f32>(0.5f);
    var p_0 : vec2<f32> = position_3 - (bounds_2.origin_0 + half_size_0);
    var _S5 : f32 = min(pick_corner_radius_0(p_0, radii_0), min(half_size_0.x, half_size_0.y));
    var q_0 : vec2<f32> = abs(p_0) - half_size_0 + vec2<f32>(_S5);
    return saturate(0.5f - (length(max(q_0, vec2<f32>(0.0f))) + min(max(q_0.x, q_0.y), 0.0f) - _S5));
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) effect_quad_id_1 : u32,
};

@fragment
fn punch_fragment( _S6 : pixelInput_0, @builtin(position) position_4 : vec4<f32>) -> pixelOutput_0
{
    var quad_1 : EffectQuad_0 = load_effect_quad_0(_S6.effect_quad_id_1);
    var _S7 : vec2<f32> = position_4.xy;
    var _S8 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f, 0.0f, 0.0f, effect_coverage_0(_S7, quad_1.bounds_1, quad_1.corner_radii_1) * effect_coverage_0(_S7, quad_1.content_mask_0.bounds_0, quad_1.content_mask_0.corner_radii_0) * quad_1.opacity_0) );
    return _S8;
}

struct pixelOutput_1
{
    @location(0) output_2 : vec4<f32>,
};

struct pixelInput_1
{
    @interpolate(flat) @location(0) effect_quad_id_2 : u32,
};

@fragment
fn content_fragment( _S9 : pixelInput_1, @builtin(position) position_5 : vec4<f32>) -> pixelOutput_1
{
    var quad_2 : EffectQuad_0 = load_effect_quad_0(_S9.effect_quad_id_2);
    var _S10 : vec2<f32> = position_5.xy;
    var _S11 : pixelOutput_1 = pixelOutput_1( (textureSampleLevel((content_0), (clamp_sampler_0), (_S10 / globals_0.viewport_size_0), (0.0f))) * vec4<f32>((quad_2.opacity_0 * effect_coverage_0(_S10, quad_2.content_mask_0.bounds_0, quad_2.content_mask_0.corner_radii_0))) );
    return _S11;
}
