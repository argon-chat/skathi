@binding(0) @group(0) var processed_0 : texture_2d<f32>;

@binding(1) @group(0) var clamp_sampler_0 : sampler;

struct BlurPassVarying_0
{
    @builtin(position) position_0 : vec4<f32>,
    @location(0) uv_0 : vec2<f32>,
};

fn blur_vertex_0( vertex_id_0 : u32) -> BlurPassVarying_0
{
    var unit_0 : vec2<f32> = vec2<f32>(f32((vertex_id_0 & (u32(1)))), 0.5f * f32((vertex_id_0 & (u32(2)))));
    var output_0 : BlurPassVarying_0;
    output_0.position_0 = vec4<f32>(unit_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
    output_0.uv_0 = unit_0;
    return output_0;
}

@vertex
fn backdrop_pass_vertex(@builtin(vertex_index) id_0 : u32) -> BlurPassVarying_0
{
    return blur_vertex_0(id_0);
}

fn extended_backdrop_0() -> bool
{
    return false;
}

fn sample_backdrop_0( source_0 : texture_2d<f32>,  uv_1 : vec2<f32>) -> vec4<f32>
{
    return (textureSampleLevel((source_0), (clamp_sampler_0), (uv_1), (0.0f)));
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

fn blur_0( uv_2 : vec2<f32>,  upsample_0 : bool,  extended_1 : bool) -> vec4<f32>
{
    var width_0 : u32;
    var height_0 : u32;
    {var dim = textureDimensions((processed_0));((width_0)) = dim.x;((height_0)) = dim.y;};
    var texel_0 : vec2<f32> = vec2<f32>(1.0f) / vec2<f32>(f32(width_0), f32(height_0));
    var color_1 : vec4<f32>;
    if(upsample_0)
    {
        var _S1 : vec2<f32> = vec2<f32>(texel_0.x, 0.0f);
        var _S2 : vec4<f32> = vec4<f32>(0.125f);
        var _S3 : vec2<f32> = vec2<f32>(0.0f, texel_0.y);
        color_1 = sample_backdrop_0(processed_0, uv_2 - _S1) * _S2 + sample_backdrop_0(processed_0, uv_2 + _S1) * _S2 + sample_backdrop_0(processed_0, uv_2 - _S3) * _S2 + sample_backdrop_0(processed_0, uv_2 + _S3) * _S2;
    }
    else
    {
        color_1 = sample_backdrop_0(processed_0, uv_2) * vec4<f32>(0.5f);
    }
    var _S4 : vec4<f32> = vec4<f32>(0.125f);
    var _S5 : f32 = texel_0.x;
    var _S6 : f32 = texel_0.y;
    return clamp_premultiplied_0(color_1 + sample_backdrop_0(processed_0, uv_2 - texel_0) * _S4 + sample_backdrop_0(processed_0, uv_2 + vec2<f32>(_S5, - _S6)) * _S4 + sample_backdrop_0(processed_0, uv_2 + vec2<f32>(- _S5, _S6)) * _S4 + sample_backdrop_0(processed_0, uv_2 + texel_0) * _S4, extended_1);
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @location(0) uv_3 : vec2<f32>,
};

@fragment
fn blur_downsample_fragment( _S7 : pixelInput_0, @builtin(position) position_1 : vec4<f32>) -> pixelOutput_0
{
    var _S8 : pixelOutput_0 = pixelOutput_0( blur_0(_S7.uv_3, false, extended_backdrop_0()) );
    return _S8;
}

struct pixelOutput_1
{
    @location(0) output_2 : vec4<f32>,
};

struct pixelInput_1
{
    @location(0) uv_4 : vec2<f32>,
};

@fragment
fn blur_upsample_fragment( _S9 : pixelInput_1, @builtin(position) position_2 : vec4<f32>) -> pixelOutput_1
{
    var _S10 : pixelOutput_1 = pixelOutput_1( blur_0(_S9.uv_4, true, extended_backdrop_0()) );
    return _S10;
}

struct pixelOutput_2
{
    @location(0) output_3 : vec4<f32>,
};

struct pixelInput_2
{
    @location(0) uv_5 : vec2<f32>,
};

@fragment
fn blur_downsample_extended_fragment( _S11 : pixelInput_2, @builtin(position) position_3 : vec4<f32>) -> pixelOutput_2
{
    var _S12 : pixelOutput_2 = pixelOutput_2( blur_0(_S11.uv_5, false, true) );
    return _S12;
}

struct pixelOutput_3
{
    @location(0) output_4 : vec4<f32>,
};

struct pixelInput_3
{
    @location(0) uv_6 : vec2<f32>,
};

@fragment
fn blur_upsample_extended_fragment( _S13 : pixelInput_3, @builtin(position) position_4 : vec4<f32>) -> pixelOutput_3
{
    var _S14 : pixelOutput_3 = pixelOutput_3( blur_0(_S13.uv_6, true, true) );
    return _S14;
}

struct pixelOutput_4
{
    @location(0) output_5 : vec4<f32>,
};

struct pixelInput_4
{
    @location(0) uv_7 : vec2<f32>,
};

@fragment
fn frame_copy_fragment( _S15 : pixelInput_4, @builtin(position) position_5 : vec4<f32>) -> pixelOutput_4
{
    var _S16 : vec3<i32> = vec3<i32>(vec2<i32>(position_5.xy), i32(0));
    var _S17 : pixelOutput_4 = pixelOutput_4( (textureLoad((processed_0), ((_S16)).xy, ((_S16)).z)) );
    return _S17;
}

fn srgb_decode_signed_0( encoded_0 : vec3<f32>) -> vec3<f32>
{
    var m_0 : vec3<f32> = abs(encoded_0);
    return vec3<f32>((vec3<i32>(sign((encoded_0))))) * select(m_0 / vec3<f32>(12.920000076293945f), exp2(vec3<f32>(2.4000000953674316f) * log2(max((m_0 + vec3<f32>(0.054999999701976776f)) / vec3<f32>(1.0549999475479126f), vec3<f32>(1.00000000317107685e-30f)))), (m_0 > vec3<f32>(0.040449999272823334f)));
}

struct pixelOutput_5
{
    @location(0) output_6 : vec4<f32>,
};

struct pixelInput_5
{
    @location(0) uv_8 : vec2<f32>,
};

@fragment
fn backdrop_linear_fragment( _S18 : pixelInput_5, @builtin(position) position_6 : vec4<f32>) -> pixelOutput_5
{
    var _S19 : vec3<i32> = vec3<i32>(vec2<i32>(position_6.xy), i32(0));
    var frame_0 : vec4<f32> = (textureLoad((processed_0), ((_S19)).xy, ((_S19)).z));
    var _S20 : f32 = frame_0.w;
    var a_0 : f32 = saturate(_S20);
    var _S21 : bool = (a_0 > 0.0f);
    var safe_0 : f32;
    if(_S21)
    {
        safe_0 = a_0;
    }
    else
    {
        safe_0 = 1.0f;
    }
    var _S22 : vec3<f32> = frame_0.xyz;
    var low_0 : vec3<f32> = srgb_decode_signed_0(_S22);
    var _S23 : vec3<f32> = vec3<f32>(a_0);
    var high_0 : vec3<f32> = vec3<f32>(srgb_decode_signed_0(_S23).x) + (srgb_decode_signed_0(_S22 / vec3<f32>(safe_0)) - vec3<f32>(1.0f)) * _S23;
    var light_0 : vec3<f32>;
    if(_S21)
    {
        light_0 = select(low_0, high_0, (_S22 > _S23));
    }
    else
    {
        light_0 = low_0;
    }
    var _S24 : pixelOutput_5 = pixelOutput_5( vec4<f32>(light_0, _S20) );
    return _S24;
}
