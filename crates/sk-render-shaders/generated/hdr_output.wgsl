@binding(1) @group(0) var hdr_scene_0 : texture_2d<f32>;

struct SLANG_ParameterGroup_HdrOutput_std140_0
{
    @align(16) sdr_white_0 : f32,
    @align(4) premultiplied_0 : u32,
    @align(8) light_limit_0 : f32,
    @align(4) pad_0 : u32,
};

@binding(0) @group(0) var<uniform> HdrOutput_0 : SLANG_ParameterGroup_HdrOutput_std140_0;
struct vertexOutput_0
{
    @builtin(position) output_0 : vec4<f32>,
};

@vertex
fn hdr_output_vertex(@builtin(vertex_index) id_0 : u32) -> vertexOutput_0
{
    var _S1 : vertexOutput_0 = vertexOutput_0( vec4<f32>(vec2<f32>(f32((((id_0 << (u32(1)))) & (u32(2)))), f32((id_0 & (u32(2))))) * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f) );
    return _S1;
}

fn hdr_decode_0( encoded_0 : vec3<f32>) -> vec3<f32>
{
    var magnitude_0 : vec3<f32> = abs(encoded_0);
    return vec3<f32>((vec3<i32>(sign((encoded_0))))) * select(pow((magnitude_0 + vec3<f32>(0.054999999701976776f)) / vec3<f32>(1.0549999475479126f), vec3<f32>(2.4000000953674316f)), magnitude_0 / vec3<f32>(12.920000076293945f), (magnitude_0 < vec3<f32>(0.040449999272823334f)));
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

@fragment
fn hdr_output_fragment(@builtin(position) position_0 : vec4<f32>) -> pixelOutput_0
{
    var _S2 : vec3<i32> = vec3<i32>(vec2<i32>(position_0.xy), i32(0));
    var color_0 : vec4<f32> = (textureLoad((hdr_scene_0), ((_S2)).xy, ((_S2)).z));
    var alpha_0 : f32 = saturate(color_0.w);
    var _S3 : f32 = max(HdrOutput_0.light_limit_0, 1.0f);
    if((HdrOutput_0.premultiplied_0) == u32(0))
    {
        var _S4 : vec3<f32> = color_0.xyz;
        var _S5 : vec3<f32> = vec3<f32>(1.0f);
        var _S6 : pixelOutput_0 = pixelOutput_0( vec4<f32>((hdr_decode_0(min(_S4, _S5)) + hdr_decode_0(min(max(_S4, _S5), vec3<f32>(_S3))) - vec3<f32>(1.0f)) * vec3<f32>(HdrOutput_0.sdr_white_0), alpha_0) );
        return _S6;
    }
    var _S7 : vec3<f32> = color_0.xyz;
    var _S8 : vec3<f32> = vec3<f32>(alpha_0);
    var _S9 : pixelOutput_0 = pixelOutput_0( vec4<f32>((hdr_decode_0(min(_S7, _S8)) + (hdr_decode_0(min(max(select(vec3<f32>(0.0f), _S7 / _S8, (alpha_0 > 0.0f)), vec3<f32>(1.0f)), vec3<f32>(_S3))) - vec3<f32>(1.0f)) * _S8) * vec3<f32>(HdrOutput_0.sdr_white_0), alpha_0) );
    return _S9;
}
