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

float2 unit_vertex_0(uint vertex_id_1)
{
    return float2(float(vertex_id_1 & 1U), 0.5f * float(vertex_id_1 & 2U));
}

struct Bounds_natural_0
{
    packed_float2 origin_0;
    packed_float2 size_0;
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

struct ContentMask_natural_0
{
    Bounds_natural_0 bounds_0;
    Corners_0 corner_radii_0;
    CornerShapes_0 corner_shapes_0;
};

struct SurfaceBounds_natural_0
{
    Bounds_natural_0 bounds_1;
    ContentMask_natural_0 content_mask_0;
};

struct SLANG_ParameterGroup_Viewport_0
{
    int2 viewport_size_0;
};

struct KernelContext_0
{
    const SurfaceBounds_natural_0 device* native_views_0;
    SLANG_ParameterGroup_Viewport_0 constant* Viewport_0;
};

float4 device_position_0(float2 position_0, KernelContext_0 thread* kernelContext_0)
{
    return float4(position_0 / float2(kernelContext_0->Viewport_0->viewport_size_0) * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
}

struct vertexOutput_0
{
    float4 output_0 [[position]];
};

[[vertex]] vertexOutput_0 native_view_vertex(uint vertex_id_2 [[vertex_id]], uint instance_id_2 [[instance_id]], uint first_instance_2 [[base_instance]], const SurfaceBounds_natural_0 device* native_views_1 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_1 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_1;
    (&kernelContext_1)->native_views_0 = native_views_1;
    (&kernelContext_1)->Viewport_0 = Viewport_1;
    uint _S1 = instance_id_2 - first_instance_2;
    thread VertexIndices_0 _S2;
    (&_S2)->vertex_id_0 = vertex_id_2;
    (&_S2)->instance_id_1 = _S1;
    (&_S2)->first_instance_1 = first_instance_2;
    uint _S3 = instance_index_1(&_S2);
    SurfaceBounds_natural_0 view_0 = native_views_1[_S3];
    float2 _S4 = float2(view_0.bounds_1.origin_0) ;
    float2 _S5 = float2(view_0.content_mask_0.bounds_0.origin_0) ;
    float2 _S6 = max(_S4, _S5);
    float4 _S7 = device_position_0(_S6 + unit_vertex_0(vertex_id_2) * max(min(_S4 + float2(view_0.bounds_1.size_0) , _S5 + float2(view_0.content_mask_0.bounds_0.size_0) ) - _S6, float2(0.0f) ), &kernelContext_1);
    vertexOutput_0 _S8 = { _S7 };
    return _S8;
}

struct pixelOutput_0
{
    float4 output_1 [[color(0)]];
};

[[fragment]] pixelOutput_0 native_view_fragment(const SurfaceBounds_natural_0 device* native_views_2 [[buffer(1)]], SLANG_ParameterGroup_Viewport_0 constant* Viewport_2 [[buffer(2)]])
{
    thread KernelContext_0 kernelContext_2;
    (&kernelContext_2)->native_views_0 = native_views_2;
    (&kernelContext_2)->Viewport_0 = Viewport_2;
    pixelOutput_0 _S9 = { float4(0.0f)  };
    return _S9;
}
