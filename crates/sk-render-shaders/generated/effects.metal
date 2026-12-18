#include <metal_stdlib>
#include <metal_math>
#include <metal_texture>
using namespace metal;
uint instance_index_0(uint instance_id_0, uint first_instance_0)
{
    return instance_id_0 + first_instance_0;
}

struct VertexIndices_0
{
    uint vertex_id_0;
    uint instance_id_1;
    uint first_instance_1;
};

uint instance_index_1(const VertexIndices_0 thread* input_0)
{
    return instance_index_0(input_0->instance_id_1, input_0->first_instance_1);
}

struct Bounds_0
{
    float2 origin_0;
    float2 size_0;
};

struct Corners_0
{
    float top_left_0;
    float top_right_0;
    float bottom_right_0;
    float bottom_left_0;
};

struct CornerShapes_0
{
    uint top_left_1;
    uint top_right_1;
    uint bottom_right_1;
    uint bottom_left_1;
};

struct ContentMask_0
{
    Bounds_0 bounds_0;
    Corners_0 corner_radii_0;
    CornerShapes_0 corner_shapes_0;
};

struct EffectQuad_0
{
    uint order_0;
    uint effect_id_0;
    Bounds_0 bounds_1;
    ContentMask_0 content_mask_0;
    Corners_0 corner_radii_1;
    array<float, int(32)> params_0;
    float opacity_0;
    float time_0;
    float bleed_0;
    float backdrop_blur_radius_0;
    float scale_0;
    uint flags_0;
    CornerShapes_0 corner_shapes_1;
    float backdrop_reach_0;
    uint pad_0;
};

struct Bounds_natural_0
{
    packed_float2 origin_0;
    packed_float2 size_0;
};

struct ContentMask_natural_0
{
    Bounds_natural_0 bounds_0;
    Corners_0 corner_radii_0;
    CornerShapes_0 corner_shapes_0;
};

struct EffectQuad_natural_0
{
    uint order_0;
    uint effect_id_0;
    Bounds_natural_0 bounds_1;
    ContentMask_natural_0 content_mask_0;
    Corners_0 corner_radii_1;
    array<float, int(32)> params_0;
    float opacity_0;
    float time_0;
    float bleed_0;
    float backdrop_blur_radius_0;
    float scale_0;
    uint flags_0;
    CornerShapes_0 corner_shapes_1;
    float backdrop_reach_0;
    uint pad_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const EffectQuad_natural_0 device* effect_quads_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
    texture2d<float, access::sample> content_0;
    sampler clamp_sampler_0;
};

EffectQuad_0 load_effect_quad_0(uint index_0, KernelContext_0 thread* kernelContext_0)
{
    EffectQuad_natural_0 _S1 = kernelContext_0->effect_quads_0[index_0];
    Bounds_0 _S2 = { float2(_S1.bounds_1.origin_0) , float2(_S1.bounds_1.size_0)  };
    Bounds_0 _S3 = { float2(_S1.content_mask_0.bounds_0.origin_0) , float2(_S1.content_mask_0.bounds_0.size_0)  };
    ContentMask_0 _S4 = { _S3, _S1.content_mask_0.corner_radii_0, _S1.content_mask_0.corner_shapes_0 };
    EffectQuad_0 _S5 = { _S1.order_0, _S1.effect_id_0, _S2, _S4, _S1.corner_radii_1, _S1.params_0, _S1.opacity_0, _S1.time_0, _S1.bleed_0, _S1.backdrop_blur_radius_0, _S1.scale_0, _S1.flags_0, _S1.corner_shapes_1, _S1.backdrop_reach_0, _S1.pad_0 };
    return _S5;
}

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

float4 device_position_0(float2 position_0, KernelContext_0 thread* kernelContext_1)
{
    return float4(position_0 / float2(kernelContext_1->Viewport_0->viewport_size_0) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

float pick_corner_radius_0(float2 center_to_point_0, const Corners_0 thread* corner_radii_2)
{
    if((center_to_point_0.x) < 0.0f)
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2->top_left_0;
        }
        else
        {
            return corner_radii_2->bottom_left_0;
        }
    }
    else
    {
        if((center_to_point_0.y) < 0.0f)
        {
            return corner_radii_2->top_right_0;
        }
        else
        {
            return corner_radii_2->bottom_right_0;
        }
    }
}

float effect_coverage_0(float2 position_1, const Bounds_0 thread* bounds_2, const Corners_0 thread* radii_0)
{
    float2 half_size_0 = bounds_2->size_0 * float2(0.5f) ;
    float2 p_0 = position_1 - (bounds_2->origin_0 + half_size_0);
    float _S6 = pick_corner_radius_0(p_0, radii_0);
    float _S7 = min(_S6, min(half_size_0.x, half_size_0.y));
    float2 q_0 = abs(p_0) - half_size_0 + float2(_S7) ;
    return saturate(0.5f - (length(max(q_0, float2(0.0f) )) + min(max(q_0.x, q_0.y), 0.0f) - _S7));
}

struct pixelOutput_0
{
    float4 output_0 [[color(0)]];
};

struct pixelInput_0
{
    [[flat]] uint effect_quad_id_0 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_0 punch_fragment(pixelInput_0 _S8 [[stage_in]], float4 position_2 [[position]], const EffectQuad_natural_0 device* effect_quads_1 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]], texture2d<float, access::sample> content_1 [[texture(7)]], sampler clamp_sampler_1 [[sampler(1)]])
{
    thread KernelContext_0 kernelContext_2;
    (&kernelContext_2)->effect_quads_0 = effect_quads_1;
    (&kernelContext_2)->Viewport_0 = Viewport_1;
    (&kernelContext_2)->content_0 = content_1;
    (&kernelContext_2)->clamp_sampler_0 = clamp_sampler_1;
    EffectQuad_0 _S9 = load_effect_quad_0(_S8.effect_quad_id_0, &kernelContext_2);
    float2 _S10 = position_2.xy;
    thread Bounds_0 _S11 = _S9.bounds_1;
    thread Corners_0 _S12 = _S9.corner_radii_1;
    float _S13 = effect_coverage_0(_S10, &_S11, &_S12);
    thread Bounds_0 _S14 = _S9.content_mask_0.bounds_0;
    thread Corners_0 _S15 = _S9.content_mask_0.corner_radii_0;
    float _S16 = effect_coverage_0(_S10, &_S14, &_S15);
    pixelOutput_0 _S17 = { float4(0.0f, 0.0f, 0.0f, _S13 * _S16 * _S9.opacity_0) };
    return _S17;
}

struct pixelOutput_1
{
    float4 output_1 [[color(0)]];
};

struct pixelInput_1
{
    [[flat]] uint effect_quad_id_1 [[user(TEXCOORD)]];
};

[[fragment]] pixelOutput_1 content_fragment(pixelInput_1 _S18 [[stage_in]], float4 position_3 [[position]], const EffectQuad_natural_0 device* effect_quads_2 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]], texture2d<float, access::sample> content_2 [[texture(7)]], sampler clamp_sampler_2 [[sampler(1)]])
{
    thread KernelContext_0 kernelContext_3;
    (&kernelContext_3)->effect_quads_0 = effect_quads_2;
    (&kernelContext_3)->Viewport_0 = Viewport_2;
    (&kernelContext_3)->content_0 = content_2;
    (&kernelContext_3)->clamp_sampler_0 = clamp_sampler_2;
    EffectQuad_0 _S19 = load_effect_quad_0(_S18.effect_quad_id_1, &kernelContext_3);
    float2 _S20 = position_3.xy;
    thread Bounds_0 _S21 = _S19.content_mask_0.bounds_0;
    thread Corners_0 _S22 = _S19.content_mask_0.corner_radii_0;
    float _S23 = effect_coverage_0(_S20, &_S21, &_S22);
    pixelOutput_1 _S24 = { (((&kernelContext_3)->content_0).sample(((&kernelContext_3)->clamp_sampler_0), (_S20 / float2((&kernelContext_3)->Viewport_0->viewport_size_0)), level((0.0f)))) * float4((_S19.opacity_0 * _S23))  };
    return _S24;
}

struct effect_vertex_Result_0
{
    uint effect_quad_id_2 [[user(TEXCOORD)]];
    float4 position_4 [[position]];
};

struct EffectVarying_0
{
    uint effect_quad_id_3;
    float4 position_5;
};

[[vertex]] effect_vertex_Result_0 effect_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const EffectQuad_natural_0 device* effect_quads_3 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_3 [[buffer(2)]], texture2d<float, access::sample> content_3 [[texture(7)]], sampler clamp_sampler_3 [[sampler(1)]])
{
    thread KernelContext_0 kernelContext_4;
    (&kernelContext_4)->effect_quads_0 = effect_quads_3;
    (&kernelContext_4)->Viewport_0 = Viewport_3;
    (&kernelContext_4)->content_0 = content_3;
    (&kernelContext_4)->clamp_sampler_0 = clamp_sampler_3;
    uint _S25 = instance_id_2 - first_instance_2;
    thread EffectVarying_0 output_2;
    thread VertexIndices_0 _S26;
    (&_S26)->vertex_id_0 = vertex_id_2;
    (&_S26)->instance_id_1 = _S25;
    (&_S26)->first_instance_1 = first_instance_2;
    uint _S27 = instance_index_1(&_S26);
    (&output_2)->effect_quad_id_3 = _S27;
    EffectQuad_0 _S28 = load_effect_quad_0(_S27, &kernelContext_4);
    float2 unit_0 = unit_vertex_0(vertex_id_2);
    float2 _S29 = max(_S28.bounds_1.origin_0, _S28.content_mask_0.bounds_0.origin_0);
    float2 position_6 = _S29 + unit_0 * max(min(_S28.bounds_1.origin_0 + _S28.bounds_1.size_0, _S28.content_mask_0.bounds_0.origin_0 + _S28.content_mask_0.bounds_0.size_0) - _S29, float2(0.0f) );
    float4 _S30;
    if(((_S28.flags_0) & 8U) != 0U)
    {
        _S30 = float4(unit_0 * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
    }
    else
    {
        float4 _S31 = device_position_0(position_6, &kernelContext_4);
        _S30 = _S31;
    }
    (&output_2)->position_5 = _S30;
    EffectVarying_0 _S32 = output_2;
    thread effect_vertex_Result_0 _S33;
    (&_S33)->effect_quad_id_2 = _S32.effect_quad_id_3;
    (&_S33)->position_4 = _S32.position_5;
    return _S33;
}
