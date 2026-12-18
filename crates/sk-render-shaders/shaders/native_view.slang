#include "common.slang"

[[vk::binding(1, 0)]] StructuredBuffer<SurfaceBounds> native_views : register(t1);

[shader("vertex")]
float4 native_view_vertex(VertexIndices indices) : SV_Position {
    SurfaceBounds view = native_views[instance_index(indices)];
    Bounds mask = view.content_mask.bounds;
    float2 origin = max(view.bounds.origin, mask.origin);
    float2 end = min(view.bounds.origin + view.bounds.size, mask.origin + mask.size);
    return device_position(origin + unit_vertex(indices.vertex_id) * max(end - origin, 0.0));
}

[shader("fragment")]
float4 native_view_fragment() : SV_Target {
    return 0.0;
}
