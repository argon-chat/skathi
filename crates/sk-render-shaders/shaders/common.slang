#include "layout.slang"

#if defined(SK_D3D12)
#if !defined(SK_VN_DRAWING)
#define SK_STRUCTURED_INSTANCES
#endif
ConstantBuffer<FrameGlobals> globals : register(b0);
cbuffer BatchParams : register(b1) {
    uint batch_start_index;
};
#elif defined(SK_METAL)
#if !defined(SK_VN_DRAWING)
#define SK_STRUCTURED_INSTANCES
#endif
#if defined(SK_PATH_TILE) || defined(SK_VN_LAYER) || defined(SK_VN_MESH) || defined(SK_VN_DRAWING)
[[vk::binding(3, 0)]] cbuffer Viewport : register(b3) { int2 viewport_size; };
#else
#if !defined(SK_EFFECTS) && !defined(SK_VN_UNDERLAY) && !defined(SK_BLUR_RECT) && !defined(SK_NATIVE_VIEW)
#define SK_UNIT_VERTICES
[[vk::binding(0, 0)]] StructuredBuffer<float2> unit_vertices : register(t0);
#endif
[[vk::binding(2, 0)]] cbuffer Viewport : register(b2) { int2 viewport_size; };
#endif
#else
#if defined(SK_EFFECTS)
[[vk::binding(0, 0)]] ConstantBuffer<FrameGlobals> globals;
#else
[[vk::binding(0, 0)]] ConstantBuffer<WgpuGlobals, ScalarDataLayout> globals;
#endif
#if defined(SK_SURFACE)
[[vk::binding(0, 1)]] ConstantBuffer<SurfaceBounds> surface_locals;
#elif !defined(SK_VN_DRAWING)
[[vk::binding(0, 1)]] StructuredBuffer<uint> words;
#endif
#endif

#if defined(SK_VN_DRAWING)
#if defined(SK_D3D12)
StructuredBuffer<uint4> items : register(t1);
#elif defined(SK_METAL)
[[vk::binding(0, 0)]] StructuredBuffer<uint4> items : register(t0);
#else
[[vk::binding(0, 1)]] StructuredBuffer<uint4> items;
#endif

uint read_word(uint index) {
    // The DXBC compiler fails on a dynamic index into a loaded vector.
    uint4 row = items[index >> 2u];
    uint2 pair = (index & 2u) != 0u ? row.zw : row.xy;
    return (index & 1u) != 0u ? pair.y : pair.x;
}
#endif

#if !defined(SK_SURFACE) && !defined(SK_NATIVE_VIEW)
#if !defined(SK_STRUCTURED_INSTANCES) && !defined(SK_VN_DRAWING)
uint read_word(uint index) {
    return words[index];
}
#endif

#include "records.slang"
#include "paint.slang"
#endif
#include "corners.slang"

struct VertexIndices {
    uint vertex_id : SV_VertexID;
    uint instance_id : SV_InstanceID;
#if defined(SK_METAL)
    uint first_instance : SV_StartInstanceLocation;
#endif
};

uint instance_index(uint instance_id, uint first_instance) {
#if defined(SK_D3D12)
    return batch_start_index + instance_id;
#elif defined(SK_METAL)
    // Slang makes SV_InstanceID relative to Metal's baseInstance.
    return instance_id + first_instance;
#else
    return instance_id;
#endif
}

uint instance_index(VertexIndices input) {
#if defined(SK_METAL)
    return instance_index(input.instance_id, input.first_instance);
#else
    return instance_index(input.instance_id, 0u);
#endif
}

float2 unit_vertex(uint vertex_id) {
#if defined(SK_UNIT_VERTICES)
    return unit_vertices[vertex_id];
#else
    return float2(float(vertex_id & 1u), 0.5 * float(vertex_id & 2u));
#endif
}

float2 transform_position(float2 local, TransformationMatrix transform) {
#if defined(SK_METAL) && defined(SK_QUAD)
    // The Metal pipelines round different products first at rotated edges.
    return float2(
        fma(local.y, transform.rotation_scale[0].y, fma(local.x, transform.rotation_scale[0].x, transform.translation.x)),
        fma(local.y, transform.rotation_scale[1].y, fma(local.x, transform.rotation_scale[1].x, transform.translation.y))
    );
#elif defined(SK_METAL) && defined(SK_UNDERLINE)
    return float2(
        fma(local.x, transform.rotation_scale[0].x, fma(local.y, transform.rotation_scale[0].y, transform.translation.x)),
        fma(local.x, transform.rotation_scale[1].x, fma(local.y, transform.rotation_scale[1].y, transform.translation.y))
    );
#elif defined(SK_METAL)
    return float2(
        local.x * transform.rotation_scale[0].x + local.y * transform.rotation_scale[0].y,
        local.x * transform.rotation_scale[1].x + local.y * transform.rotation_scale[1].y
    ) + transform.translation;
#else
    return float2(dot(local, transform.rotation_scale[0]), dot(local, transform.rotation_scale[1])) + transform.translation;
#endif
}

float4 device_position(float2 position) {
#if !defined(SK_METAL)
    float2 viewport = globals.viewport_size;
#else
    float2 viewport = float2(viewport_size);
#endif
    return float4(position / viewport * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float4 clip_distances(float2 position, float2 origin, float2 size) {
    float2 tl = position - origin;
    float2 br = origin + size - position;
    return float4(tl.x, br.x, tl.y, br.y);
}

float4 clip_distances(float2 position, Bounds mask) {
    return clip_distances(position, mask.origin, mask.size);
}

float content_mask_coverage(float2 position, Bounds mask, Corners radii, CornerShapes shapes) {
    // Slang lowers short-circuit logical operators to branches, including on WGSL.
    if ((radii.top_left == 0.) & (radii.top_right == 0.) & (radii.bottom_right == 0.) & (radii.bottom_left == 0.)) {
        return 1.;
    }
    return saturate(0.5 - shaped_quad_sdf(position, mask, radii, shapes));
}

float content_mask_coverage(float2 position, ContentMask mask) {
    return content_mask_coverage(position, mask.bounds, mask.corner_radii, mask.corner_shapes);
}

void pack_mask(ContentMask mask, out float4 bounds, out float4 radii, out uint4 shapes) {
    bounds = float4(mask.bounds.origin, mask.bounds.size);
    Corners r = mask.corner_radii;
    CornerShapes s = mask.corner_shapes;
    radii = float4(r.top_left, r.top_right, r.bottom_right, r.bottom_left);
    shapes = uint4(s.top_left, s.top_right, s.bottom_right, s.bottom_left);
}

float flat_mask_coverage(float2 position, float4 rect, float4 radii, uint4 shapes) {
    Bounds mask = { rect.xy, rect.zw };
    Corners r = { radii.x, radii.y, radii.z, radii.w };
    CornerShapes s = { shapes.x, shapes.y, shapes.z, shapes.w };
    return content_mask_coverage(position, mask, r, s);
}

#if defined(SK_METAL)
// Metal binds only the texture. The filter is part of the shader.
float4 sample_linear(Texture2D<float4> image, float2 uv) {
    __requirePrelude("constexpr sampler sk_atlas_sampler(mag_filter::linear, min_filter::linear);");
    __intrinsic_asm "$0.sample(sk_atlas_sampler, $1, level(0.0f))";
}

float4 sample_linear_level(Texture2D<float4> image, float2 uv, float at) {
    __requirePrelude("constexpr sampler sk_level_sampler(mag_filter::linear, min_filter::linear, mip_filter::nearest);");
    __intrinsic_asm "$0.sample(sk_level_sampler, $1, level($2))";
}
#endif

float4 blend_color(float4 color, float coverage) {
    color.a *= coverage;
#if defined(SK_WGPU) && !defined(SK_EFFECTS)
    if (globals.premultiplied_alpha != 0u) {
        color.rgb *= color.a;
    }
#endif
    return color;
}
