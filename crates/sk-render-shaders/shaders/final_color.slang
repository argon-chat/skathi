struct RenderContext {
    float2 position;
    float2 windowSize;
    float scaleFactor;
    bool hdr;
    float time;
    float4 params[4];
};

float4 finalColor(float4 color, RenderContext ctx);
#include "render.slang"

[[vk::binding(0, 0)]] cbuffer OutputParams : register(b0) {
    float2 window_size;
    float scale_factor;
    uint hdr;
    float time;
    float pad0;
    float2 pad1;
    float4 params[4];
};
[[vk::binding(1, 0)]] Texture2D<float4> window_image : register(t0);

[shader("vertex")]
float4 final_color_vertex(uint id : SV_VertexID) : SV_Position {
    float2 at = float2(float((id << 1u) & 2u), float(id & 2u));
    return float4(at * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

[shader("fragment")]
float4 final_color_fragment(float4 position : SV_Position) : SV_Target {
    RenderContext ctx;
    ctx.position = position.xy;
    ctx.windowSize = window_size;
    ctx.scaleFactor = scale_factor;
    ctx.hdr = hdr != 0u;
    ctx.time = time;
    ctx.params = params;
    // The completed frame is premultiplied and already in the output colour space.
    return finalColor(window_image.Load(int3(int2(position.xy), 0)), ctx);
}
