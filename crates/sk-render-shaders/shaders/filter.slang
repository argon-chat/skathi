#if defined(SK_D3D12)
StructuredBuffer<uint4> segments : register(t9);
#elif defined(SK_METAL) && defined(SK_BLUR_RECT)
[[vk::binding(3, 0)]] StructuredBuffer<uint4> segments : register(t3);
#elif defined(SK_METAL)
[[vk::binding(1, 0)]] StructuredBuffer<uint4> segments : register(t1);
#endif

// wgpu rebases every run to a word offset in one buffer. Native buffers use record indices.
#if defined(SK_STRUCTURED_INSTANCES)
static const uint SEGMENT_STEP = 1u;
#else
static const uint SEGMENT_STEP = 4u;
#endif

float4 segment_record(uint start, uint index) {
#if defined(SK_STRUCTURED_INSTANCES)
    return asfloat(segments[start + index]);
#else
    uint base = start + index * SEGMENT_STEP;
    return asfloat(uint4(read_word(base), read_word(base + 1u), read_word(base + 2u), read_word(base + 3u)));
#endif
}

static const uint COLOR_STAGE_ROWS = 5u;

// Colour matrices over unpremultiplied RGBA: four coefficient rows and a bias each. The next
// stage reads the clamped result of the one before it.
float4 color_stages(float4 color, uint start, uint first, uint count, float light) {
    for (uint i = first; i < first + count; ++i) {
        uint row = i * COLOR_STAGE_ROWS;
        float4 mapped = float4(
            dot(segment_record(start, row), color), dot(segment_record(start, row + 1u), color),
            dot(segment_record(start, row + 2u), color), dot(segment_record(start, row + 3u), color));
        color = clamp(mapped + segment_record(start, row + 4u), 0.0, float4(light, light, light, 1.0));
    }
    return color;
}

uint color_stage_start(uint start, uint stage) {
    return start + stage * COLOR_STAGE_ROWS * SEGMENT_STEP;
}

// The colour part of a stage that keeps alpha and has no bias: linear, so it applies to a
// premultiplied colour as it is.
float3x3 color_stage_matrix(uint start, uint stage) {
    uint row = stage * COLOR_STAGE_ROWS;
    return float3x3(
        segment_record(start, row).rgb, segment_record(start, row + 1u).rgb, segment_record(start, row + 2u).rgb);
}

// Stages that keep alpha, over a premultiplied colour.
float4 filter_premultiplied(float4 color, uint start, uint first, uint count, float light) {
    // HDR frames may hold light without alpha.
    float alpha = color.a > 0.0 ? color.a : 1.0;
    float4 filtered = color_stages(float4(color.rgb / alpha, color.a), start, first, count, light);
    return float4(filtered.rgb * alpha, color.a);
}
