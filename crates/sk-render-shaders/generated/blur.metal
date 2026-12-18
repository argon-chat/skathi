#include <metal_stdlib>
#include <metal_math>
#include <metal_texture>
using namespace metal;
constexpr sampler sk_backdrop_sampler(address::clamp_to_edge, mag_filter::linear, min_filter::linear);
struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct EntryPointParams_0
{
    float limit_0;
};

struct KernelContext_0
{
    EntryPointParams_0 constant* entryPointParams_0;
    texture2d<float, access::sample> processed_0;
};

[[fragment]] pixelOutput_0 vn_light_limit_fragment(EntryPointParams_0 constant* entryPointParams_1 [[buffer(0)]], texture2d<float, access::sample> processed_1 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_0;
    (&kernelContext_0)->entryPointParams_0 = entryPointParams_1;
    (&kernelContext_0)->processed_0 = processed_1;
    pixelOutput_0 _S1 = { float4(entryPointParams_1->limit_0)  };
    return _S1;
}

struct BlurPassVarying_0
{
    float4 position_0;
    float2 uv_0;
};

BlurPassVarying_0 blur_vertex_0(uint vertex_id_0)
{
    float2 unit_0 = float2(float(vertex_id_0 & 1U), 0.5f * float(vertex_id_0 & 2U));
    thread BlurPassVarying_0 output_1;
    (&output_1)->position_0 = float4(unit_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
    (&output_1)->uv_0 = unit_0;
    return output_1;
}

bool extended_backdrop_0()
{
    return false;
}

float4 clamp_premultiplied_0(float4 color_0, bool extended_0)
{
    float alpha_0 = saturate(color_0.w);
    float bound_0;
    if(extended_0)
    {
        bound_0 = 65504.0f;
    }
    else
    {
        bound_0 = alpha_0;
    }
    return float4(clamp(color_0.xyz, float3(0.0f) , float3(bound_0) ), alpha_0);
}

float4 blur_0(float2 uv_1, bool upsample_0, bool extended_1, KernelContext_0 thread* kernelContext_1)
{
    texture2d<float, access::sample> _S2 = kernelContext_1->processed_0;
    thread uint width_0;
    thread uint height_0;
    (*((&width_0)) = (_S2).get_width(0)),(*((&height_0)) = (_S2).get_height(0));
    float2 texel_0 = float2(1.0f)  / float2(float(width_0), float(height_0));
    float4 color_1;
    if(upsample_0)
    {
        float2 _S3 = float2(texel_0.x, 0.0f);
        float4 _S4 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 - _S3), level(0.0f)));
        float4 _S5 = float4(0.125f) ;
        float4 color_2 = _S4 * _S5;
        float4 _S6 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 + _S3), level(0.0f)));
        float4 color_3 = color_2 + _S6 * _S5;
        float2 _S7 = float2(0.0f, texel_0.y);
        float4 _S8 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 - _S7), level(0.0f)));
        float4 color_4 = color_3 + _S8 * _S5;
        float4 _S9 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 + _S7), level(0.0f)));
        color_1 = color_4 + _S9 * _S5;
    }
    else
    {
        float4 _S10 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1), level(0.0f)));
        color_1 = _S10 * float4(0.5f) ;
    }
    float4 _S11 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 - texel_0), level(0.0f)));
    float4 _S12 = float4(0.125f) ;
    float4 color_5 = color_1 + _S11 * _S12;
    float _S13 = texel_0.x;
    float _S14 = texel_0.y;
    float4 _S15 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 + float2(_S13, - _S14)), level(0.0f)));
    float4 color_6 = color_5 + _S15 * _S12;
    float4 _S16 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 + float2(- _S13, _S14)), level(0.0f)));
    float4 color_7 = color_6 + _S16 * _S12;
    float4 _S17 = ((kernelContext_1->processed_0).sample(sk_backdrop_sampler, (uv_1 + texel_0), level(0.0f)));
    return clamp_premultiplied_0(color_7 + _S17 * _S12, extended_1);
}

struct pixelOutput_1
{
    float4 output_2 [[color(0)]];
};

struct pixelInput_0
{
    float2 uv_2 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_1 blur_downsample_fragment(pixelInput_0 _S18 [[stage_in]], float4 position_1 [[position]], texture2d<float, access::sample> processed_2 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_2;
    (&kernelContext_2)->processed_0 = processed_2;
    float4 _S19 = blur_0(_S18.uv_2, false, extended_backdrop_0(), &kernelContext_2);
    pixelOutput_1 _S20 = { _S19 };
    return _S20;
}

struct pixelOutput_2
{
    float4 output_3 [[color(0)]];
};

struct pixelInput_1
{
    float2 uv_3 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_2 blur_upsample_fragment(pixelInput_1 _S21 [[stage_in]], float4 position_2 [[position]], texture2d<float, access::sample> processed_3 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_3;
    (&kernelContext_3)->processed_0 = processed_3;
    float4 _S22 = blur_0(_S21.uv_3, true, extended_backdrop_0(), &kernelContext_3);
    pixelOutput_2 _S23 = { _S22 };
    return _S23;
}

struct pixelOutput_3
{
    float4 output_4 [[color(0)]];
};

struct pixelInput_2
{
    float2 uv_4 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_3 blur_downsample_extended_fragment(pixelInput_2 _S24 [[stage_in]], float4 position_3 [[position]], texture2d<float, access::sample> processed_4 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_4;
    (&kernelContext_4)->processed_0 = processed_4;
    float4 _S25 = blur_0(_S24.uv_4, false, true, &kernelContext_4);
    pixelOutput_3 _S26 = { _S25 };
    return _S26;
}

struct pixelOutput_4
{
    float4 output_5 [[color(0)]];
};

struct pixelInput_3
{
    float2 uv_5 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_4 blur_upsample_extended_fragment(pixelInput_3 _S27 [[stage_in]], float4 position_4 [[position]], texture2d<float, access::sample> processed_5 [[texture(0)]])
{
    thread KernelContext_0 kernelContext_5;
    (&kernelContext_5)->processed_0 = processed_5;
    float4 _S28 = blur_0(_S27.uv_5, true, true, &kernelContext_5);
    pixelOutput_4 _S29 = { _S28 };
    return _S29;
}

struct pixelOutput_5
{
    float4 output_6 [[color(0)]];
};

struct pixelInput_4
{
    float2 uv_6 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_5 frame_copy_fragment(pixelInput_4 _S30 [[stage_in]], float4 position_5 [[position]], texture2d<float, access::sample> processed_6 [[texture(0)]])
{
    int3 _S31 = int3(int2(position_5.xy), int(0));
    pixelOutput_5 _S32 = { ((processed_6).read(vec<uint,2>(((_S31)).xy), uint(((_S31)).z))) };
    return _S32;
}

float3 srgb_decode_signed_0(float3 encoded_0)
{
    float3 m_0 = abs(encoded_0);
    return float3((vec<int,3>(sign((encoded_0))))) * select(m_0 / float3(12.920000076293945f) , exp2(float3(2.4000000953674316f)  * log2(max((m_0 + float3(0.054999999701976776f) ) / float3(1.0549999475479126f) , float3(1.00000000317107685e-30f) ))), m_0 > (float3(0.040449999272823334f) ));
}

struct pixelOutput_6
{
    float4 output_7 [[color(0)]];
};

struct pixelInput_5
{
    float2 uv_7 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_6 backdrop_linear_fragment(pixelInput_5 _S33 [[stage_in]], float4 position_6 [[position]], texture2d<float, access::sample> processed_7 [[texture(0)]])
{
    int3 _S34 = int3(int2(position_6.xy), int(0));
    float4 frame_0 = ((processed_7).read(vec<uint,2>(((_S34)).xy), uint(((_S34)).z)));
    float _S35 = frame_0.w;
    float a_0 = saturate(_S35);
    bool _S36 = a_0 > 0.0f;
    float safe_0;
    if(_S36)
    {
        safe_0 = a_0;
    }
    else
    {
        safe_0 = 1.0f;
    }
    float3 _S37 = frame_0.xyz;
    float3 low_0 = srgb_decode_signed_0(_S37);
    float3 _S38 = float3(a_0) ;
    float3 high_0 = float3(srgb_decode_signed_0(_S38).x)  + (srgb_decode_signed_0(_S37 / float3(safe_0) ) - float3(1.0f) ) * _S38;
    float3 light_0;
    if(_S36)
    {
        light_0 = select(low_0, high_0, _S37 > _S38);
    }
    else
    {
        light_0 = low_0;
    }
    pixelOutput_6 _S39 = { float4(light_0, _S35) };
    return _S39;
}

struct backdrop_pass_vertex_Result_0
{
    float4 position_7 [[position]];
    float2 uv_8 [[user(TEXCOORD)]];
};

[[vertex]] backdrop_pass_vertex_Result_0 backdrop_pass_vertex(uint id_0 [[vertex_id]], texture2d<float, access::sample> processed_8 [[texture(0)]])
{
    BlurPassVarying_0 _S40 = blur_vertex_0(id_0);
    thread backdrop_pass_vertex_Result_0 _S41;
    (&_S41)->position_7 = _S40.position_0;
    (&_S41)->uv_8 = _S40.uv_0;
    return _S41;
}
