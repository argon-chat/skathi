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
@binding(0) @group(2) var atlas_texture_0 : texture_2d<f32>;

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

struct VnUnderlay_0
{
     order_0 : u32,
     sampling_0 : u32,
     tile_0 : AtlasTile_0,
     bounds_1 : Bounds_0,
     clip_0 : Bounds_0,
     corner_radii_0 : Corners_0,
     content_0 : Bounds_0,
     opacity_0 : f32,
     flags_0 : u32,
     key_0 : array<u32, i32(2)>,
     pad_0 : array<u32, i32(2)>,
};

fn read_vn_underlay_0( base_5 : u32) -> VnUnderlay_0
{
    var value_5 : VnUnderlay_0;
    value_5.order_0 = read_word_0(base_5);
    value_5.sampling_0 = read_word_0(base_5 + u32(1));
    value_5.tile_0 = read_atlas_tile_0(base_5 + u32(2));
    value_5.bounds_1 = read_bounds_0(base_5 + u32(10));
    value_5.clip_0 = read_bounds_0(base_5 + u32(14));
    value_5.corner_radii_0 = read_corners_0(base_5 + u32(18));
    value_5.content_0 = read_bounds_0(base_5 + u32(22));
    value_5.opacity_0 = (bitcast<f32>((read_word_0(base_5 + u32(26)))));
    value_5.flags_0 = read_word_0(base_5 + u32(27));
    value_5.key_0[i32(0)] = read_word_0(base_5 + u32(28));
    value_5.key_0[i32(1)] = read_word_0(base_5 + u32(29));
    value_5.pad_0[i32(0)] = read_word_0(base_5 + u32(30));
    value_5.pad_0[i32(1)] = read_word_0(base_5 + u32(31));
    return value_5;
}

fn load_vn_underlay_0( index_2 : u32) -> VnUnderlay_0
{
    return read_vn_underlay_0(index_2 * u32(32));
}

fn unit_vertex_0( vertex_id_1 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_1 & (u32(1)))), 0.5f * f32((vertex_id_1 & (u32(2)))));
}

fn device_position_0( position_0 : vec2<f32>) -> vec4<f32>
{
    return vec4<f32>(position_0 / globals_0.viewport_size_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct UnderlayVarying_0
{
    @builtin(position) position_1 : vec4<f32>,
    @interpolate(flat) @location(0) underlay_id_0 : u32,
};

@vertex
fn vn_underlay_vertex(@builtin(vertex_index) vertex_id_2 : u32, @builtin(instance_index) instance_id_2 : u32) -> UnderlayVarying_0
{
    var _S1 : VertexIndices_0 = VertexIndices_0( vertex_id_2, instance_id_2 );
    var output_0 : UnderlayVarying_0;
    var _S2 : u32 = instance_index_1(_S1);
    output_0.underlay_id_0 = _S2;
    var underlay_0 : VnUnderlay_0 = load_vn_underlay_0(_S2);
    var _S3 : vec2<f32> = max(underlay_0.bounds_1.origin_1, underlay_0.clip_0.origin_1);
    output_0.position_1 = device_position_0(_S3 + unit_vertex_0(vertex_id_2) * max(min(underlay_0.bounds_1.origin_1 + underlay_0.bounds_1.size_1, underlay_0.clip_0.origin_1 + underlay_0.clip_0.size_1) - _S3, vec2<f32>(0.0f)));
    return output_0;
}

fn texture_size_0() -> vec2<f32>
{
    var width_0 : u32;
    var height_0 : u32;
    {var dim = textureDimensions((atlas_texture_0));((width_0)) = dim.x;((height_0)) = dim.y;};
    return vec2<f32>(f32(width_0), f32(height_0));
}

fn tile_clamp_0( tile_1 : AtlasTile_0,  size_2 : vec2<f32>) -> vec4<f32>
{
    var _S4 : vec2<f32> = vec2<f32>(tile_1.bounds_0.origin_0);
    var _S5 : vec2<f32> = vec2<f32>(0.5f);
    return vec4<f32>(_S4 + _S5, _S4 + vec2<f32>(tile_1.bounds_0.size_0) - _S5) / size_2.xyxy;
}

fn sample_atlas_0( atlas_0 : texture_2d<f32>,  uv_0 : vec2<f32>) -> vec4<f32>
{
    return (textureSampleLevel((atlas_0), (atlas_sampler_0), (uv_0), (0.0f)));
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
    var _S6 : vec3<f32> = min(color_1.xyz, vec3<f32>((bitcast<f32>((headroom_0)))));
    var encoded_0 : vec3<f32>;
    if(((word_0 & (u32(3221225472)))) == u32(3221225472))
    {
        encoded_0 = vec3<f32>((vec3<i32>(sign((_S6))))) * linear_to_srgb_0(abs(_S6));
    }
    else
    {
        encoded_0 = linear_to_srgb_0(max(_S6, vec3<f32>(0.0f)));
    }
    return vec4<f32>(encoded_0, saturate(color_1.w));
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

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @interpolate(flat) @location(0) underlay_id_1 : u32,
};

@fragment
fn vn_underlay_fragment( _S7 : pixelInput_0, @builtin(position) position_2 : vec4<f32>) -> pixelOutput_0
{
    var underlay_1 : VnUnderlay_0 = load_vn_underlay_0(_S7.underlay_id_1);
    var position_3 : vec2<f32> = position_2.xy;
    var _S8 : vec2<f32> = position_3 - underlay_1.content_0.origin_1;
    var size_3 : vec2<f32> = texture_size_0();
    var limits_0 : vec4<f32> = tile_clamp_0(underlay_1.tile_0, size_3);
    var color_2 : vec4<f32> = encode_sampled_texel_0(sample_atlas_0(atlas_texture_0, clamp((vec2<f32>(underlay_1.tile_0.bounds_0.origin_0) + _S8 / max(underlay_1.content_0.size_1, vec2<f32>(0.0010000000474974513f)) * vec2<f32>(underlay_1.tile_0.bounds_0.size_0)) / size_3, limits_0.xy, limits_0.zw)), underlay_1.sampling_0);
    var _S9 : vec2<f32> = min(_S8, underlay_1.content_0.origin_1 + underlay_1.content_0.size_1 - position_3);
    var half_size_0 : vec2<f32> = underlay_1.bounds_1.size_1 * vec2<f32>(0.5f);
    var p_0 : vec2<f32> = position_3 - (underlay_1.bounds_1.origin_1 + half_size_0);
    var radius_0 : f32 = pick_corner_radius_0(p_0, underlay_1.corner_radii_0);
    var alpha_0 : f32 = saturate(color_2.w) * (saturate(min(_S9.x, _S9.y) + 0.5f) * underlay_1.opacity_0 * saturate(0.5f - quad_sdf_impl_0(abs(p_0) - half_size_0 + vec2<f32>(radius_0), radius_0)));
    var _S10 : pixelOutput_0 = pixelOutput_0( vec4<f32>(color_2.xyz * vec3<f32>(alpha_0), alpha_0) );
    return _S10;
}
