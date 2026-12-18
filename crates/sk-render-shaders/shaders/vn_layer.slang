#include "common.slang"

#if defined(SK_D3D12)
StructuredBuffer<VnLayer> layers : register(t1);
StructuredBuffer<uint4> segments : register(t9);
StructuredBuffer<VnTextBackground> text_backgrounds : register(t10);
Texture2D<float4> layer_source : register(t0);
Texture2D<float4> mask_source : register(t2);
SamplerState layer_sampler : register(s1);
#elif defined(SK_METAL)
[[vk::binding(0, 0)]] StructuredBuffer<VnLayer> layers : register(t0);
[[vk::binding(1, 0)]] StructuredBuffer<uint4> segments : register(t1);
[[vk::binding(2, 0)]] StructuredBuffer<VnTextBackground> text_backgrounds : register(t2);
[[vk::binding(4, 0)]] Texture2D<float4> layer_source : register(t4);
[[vk::binding(5, 0)]] Texture2D<float4> mask_source : register(t5);
#else
[[vk::binding(0, 2)]] Texture2D<float4> layer_source;
[[vk::binding(1, 2)]] SamplerState layer_sampler;
[[vk::binding(0, 3)]] Texture2D<float4> mask_source;
#endif

// wgpu rebases both runs to word offsets in one buffer. Native buffers use record indices.
#if defined(SK_STRUCTURED_INSTANCES)
static const uint SEGMENT_STEP = 1u;

VnLayer load_vn_layer(uint index) {
    return layers[index];
}

VnTextBackground load_vn_text_background(uint start, uint index) {
    return text_backgrounds[start + index];
}
#else
static const uint SEGMENT_STEP = 4u;
#endif

struct LayerVarying {
    float4 position : SV_Position;
    nointerpolation uint layer_id : TEXCOORD0;
};

[shader("vertex")]
LayerVarying vn_layer_vertex(VertexIndices indices) {
    LayerVarying output;
    output.layer_id = instance_index(indices);
    Bounds bounds = load_vn_layer(output.layer_id).bounds;
    output.position = device_position(bounds.origin + unit_vertex(indices.vertex_id) * bounds.size);
    return output;
}

float4 segment_record(uint start, uint index) {
#if defined(SK_STRUCTURED_INSTANCES)
    return asfloat(segments[start + index]);
#else
    uint base = start + index * SEGMENT_STEP;
    return asfloat(uint4(read_word(base), read_word(base + 1u), read_word(base + 2u), read_word(base + 3u)));
#endif
}

float clip_coverage(float2 p, uint start, uint count, uint fill_rule) {
    int winding = 0;
    float nearest = 3.0e38;
    for (uint i = 0; i < count; ++i) {
        float4 segment = segment_record(start, i);
        float2 a = segment.xy;
        float2 b = segment.zw;
        if ((a.y <= p.y) != (b.y <= p.y)) {
            float x = a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
            if (p.x < x) winding += b.y > a.y ? 1 : -1;
        }
        float2 ab = b - a;
        float2 ap = p - a;
        float len2 = dot(ab, ab);
        float t = len2 > 0.0 ? saturate(dot(ap, ab) / len2) : 0.0;
        float2 q = ap - t * ab;
        nearest = min(nearest, dot(q, q));
    }
    bool inside = fill_rule == 1u ? (winding & 1) != 0 : winding != 0;
    float distance = sqrt(nearest);
    return saturate(0.5 + (inside ? distance : -distance));
}

float4 sample_snapshot(Texture2D<float4> source, float2 uv) {
#if defined(SK_METAL)
    __requirePrelude("constexpr sampler sk_layer_sampler(mag_filter::linear, min_filter::linear, address::clamp_to_edge);");
    __intrinsic_asm "$0.sample(sk_layer_sampler, $1, level(0.0f))";
#else
    return source.SampleLevel(layer_sampler, uv, 0.0);
#endif
}

float4 snapshot_color(VnLayer layer, float2 position, float mask) {
    float2 q = float2(
        dot(float2(layer.source_transform[0], layer.source_transform[1]), position) + layer.source_transform[2],
        dot(float2(layer.source_transform[4], layer.source_transform[5]), position) + layer.source_transform[6]);
    float2 local = q - float2(layer.source_rect[0], layer.source_rect[1]);
    float2 size = float2(layer.source_rect[2], layer.source_rect[3]);
    float edge = min(min(local.x, local.y), min(size.x - local.x, size.y - local.y));
    float coverage = saturate(edge + 0.5) * mask;
    return sample_snapshot(layer_source, local / size) * (coverage * layer.opacity);
}

float mask_texel(uint base, uint index) {
#if defined(SK_STRUCTURED_INSTANCES)
    // FXC rejects a dynamic component index on a StructuredBuffer.Load result.
    uint4 packed = segments[base + index / 16u];
    uint lane = (index / 4u) % 4u;
    uint bits = lane == 0u ? packed.x : lane == 1u ? packed.y : lane == 2u ? packed.z : packed.w;
#else
    uint bits = read_word(base + index / 4u);
#endif
    return float((bits >> ((index % 4u) * 8u)) & 255u) / 255.0;
}

float mask_image(uint base, float4 info, uint flags, float2 uv, float2 fit) {
    if (((flags & 64u) == 0u & (uv.x < 0.0 | uv.x >= 1.0)) |
        ((flags & 128u) == 0u & (uv.y < 0.0 | uv.y >= 1.0))) return 0.0;
    float2 sample_uv = (frac(uv) - 0.5) * fit + 0.5;
    if (any(sample_uv < 0.0) | any(sample_uv >= 1.0)) return 0.0;
    float2 q = clamp(sample_uv * info.yz - 0.5, 0.0, info.yz - 1.0);
    uint stride = uint(info.y);
    uint a = uint(q.y) * stride + uint(q.x);
    uint b = min(uint(q.x) + 1u, stride - 1u) + uint(q.y) * stride;
    uint dy = uint(q.y) + 1u < uint(info.z) ? stride : 0u;
    return lerp(lerp(mask_texel(base, a), mask_texel(base, b), frac(q.x)),
                lerp(mask_texel(base, a + dy), mask_texel(base, b + dy), frac(q.x)), frac(q.y));
}

float mask_box_coverage(float2 position, Hsla rect, float4 radii, float scale) {
    float2 lo = float2(rect.h, rect.s);
    float2 hi = float2(rect.l, rect.a);
    float2 q = position - (lo + hi) * 0.5;
    float radius = q.y < 0.0 ? (q.x < 0.0 ? radii.x : radii.y) : (q.x < 0.0 ? radii.w : radii.z);
    float2 edge = abs(q) - (hi - lo) * 0.5 + radius;
    return saturate(0.5 + (radius - length(max(edge, 0.0)) - min(max(edge.x, edge.y), 0.0)) * scale);
}

float compose_mask(float dst, float src, uint flags) {
    if ((flags & 256u) != 0u) return dst * (1.0 - src);
    uint op = flags & 3u;
    if (op == 1u) return src * (1.0 - dst);
    if (op == 2u) return src * dst;
    if (op == 3u) return src * (1.0 - dst) + dst * (1.0 - src);
    return src + dst * (1.0 - src);
}

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

void apply_backgrounds(VnLayer layer, float2 p, inout float4 color, inout float coverage) {
    bool mask_stack = (layer.flags & 8u) != 0u;
    uint base = layer.segment_start + layer.segment_count * SEGMENT_STEP;
    float dst = 0.0;
    float band = 0.0;
    float4 fill = 0.0;
    for (uint i = 0u; i < layer.pad[2]; ++i) {
        VnTextBackground text = load_vn_text_background(layer.pad[1], i);
        float2 local = transform_position(p, text.inverse) / text.scale_factor;
        float4 paint = gradient_color(layer.pad[1] + i, text.background, local, text.bounds, hsla_to_rgba(text.background.solid));
        if (!mask_stack) {
            fill = float4(paint.rgb * paint.a, paint.a) + fill * (1.0 - paint.a);
            continue;
        }
        float4 info = segment_record(base, i * 2u);
        uint flags = uint(info.x);
        float src = paint.a;
        if ((flags & 32u) != 0u) {
            float2 uv = (local - text.bounds.origin) / max(text.bounds.size, 1e-6);
            float2 fit = float2(text.background.tile[0], text.background.tile[1]);
            src = mask_image(base + uint(info.w) * SEGMENT_STEP, info, flags, uv, fit);
        } else if (text.background.stop_count == 0u) {
            src = 0.0;
        } else if ((flags & 4u) != 0u) {
            src *= dot(paint.rgb, LUMA);
        }
        src = saturate(src);
        band = src + band * (1.0 - src);
        if ((flags & 8u) != 0u) continue;
        src = band;
        band = 0.0;
        if ((flags & 16u) != 0u) {
            float4 radii = segment_record(base, i * 2u + 1u);
            src *= mask_box_coverage(local, text.background.solid, radii, text.scale_factor);
        }
        dst = compose_mask(dst, src, flags);
    }
    if (mask_stack) coverage *= dst;
    else color = fill * color.a;
}

float4 matrix_row(VnLayer layer, uint i) {
    return float4(layer.color_matrix[i], layer.color_matrix[i+1], layer.color_matrix[i+2], layer.color_matrix[i+3]);
}

float4 filter_color(VnLayer layer, float4 color) {
    float4 straight = color.a > 0.0 ? float4(color.rgb / color.a, color.a) : float4(0.0);
    if (layer.pad[0] == 1u) straight.rgb = sign(straight.rgb) * srgb_to_linear(abs(straight.rgb));
    float4 filtered = saturate(float4(
        dot(matrix_row(layer, 0u), straight), dot(matrix_row(layer, 4u), straight),
        dot(matrix_row(layer, 8u), straight), dot(matrix_row(layer, 12u), straight)) + matrix_row(layer, 16u));
    if (layer.pad[0] == 1u) filtered.rgb = linear_to_srgb(filtered.rgb);
    return float4(filtered.rgb * filtered.a, filtered.a);
}

[shader("fragment")]
float4 vn_layer_fragment(LayerVarying input) : SV_Target {
    VnLayer layer = load_vn_layer(input.layer_id);
    float2 position = input.position.xy;
    float mask = content_mask_coverage(position, layer.content_mask.bounds, layer.content_mask.corner_radii, layer.content_mask.corner_shapes);
    if ((layer.flags & 1u) != 0u) return snapshot_color(layer, position, mask);
    float coverage = clip_coverage(position, layer.segment_start, layer.segment_count, layer.fill_rule & 1u) * mask;
    float4 color = layer_source.Load(int3(int2(position), 0));
    if (layer.pad[2] != 0u) apply_backgrounds(layer, position, color, coverage);
    if (layer.pad[0] != 0u) color = filter_color(layer, color);
    uint mask_mode = layer.fill_rule >> 1u;
    if (mask_mode != 0u) {
        float4 value = mask_source.Load(int3(int2(position), 0));
        color *= mask_mode == 2u ? dot(value.rgb, LUMA) : value.a;
    }
    return color * (coverage * layer.opacity);
}

#if defined(SK_D3D12)
[shader("fragment")]
float4 clip_layer_fragment(LayerVarying input) : SV_Target {
    VnLayer layer = load_vn_layer(input.layer_id);
    float2 position = input.position.xy;
    float coverage = clip_coverage(position, layer.segment_start, layer.segment_count, layer.fill_rule & 1u);
    return layer_source.Load(int3(int2(position), 0)) * (coverage * layer.opacity);
}
#endif
