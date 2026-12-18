#include "common.slang"

#if defined(SK_STRUCTURED_INSTANCES)
#if defined(SK_D3D12)
StructuredBuffer<PathTile> path_tiles : register(t1);
StructuredBuffer<PathCurve> path_curves : register(t11);
StructuredBuffer<PathPaint> path_paints : register(t12);
#else
[[vk::binding(0, 0)]] StructuredBuffer<PathTile> path_tiles : register(t0);
[[vk::binding(1, 0)]] StructuredBuffer<PathCurve> path_curves : register(t1);
[[vk::binding(2, 0)]] StructuredBuffer<PathPaint> path_paints : register(t2);
#endif

PathTile load_path_tile(uint index) { return path_tiles[index]; }
PathCurve load_path_curve(uint index) { return path_curves[index]; }
PathPaint load_path_paint(uint index) { return path_paints[index]; }
#endif

struct PathTileVarying {
    float4 position : SV_Position;
    nointerpolation uint tile_id : TEXCOORD0;
    nointerpolation float4 curve_box : TEXCOORD1;
    nointerpolation float4 background_solid : TEXCOORD2;
};

[shader("vertex")]
PathTileVarying path_tile_vertex(VertexIndices indices) {
    uint tile_index = instance_index(indices);
    PathTile tile = load_path_tile(tile_index);
    PathPaint paint = load_path_paint(tile.paint);

    // Clamping shared edges independently keeps adjacent tiles bit-identical.
    float2 mask_top_left = paint.content_mask.bounds.origin;
    float2 mask_bottom_right = paint.content_mask.bounds.origin + paint.content_mask.bounds.size;
    float2 top_left = clamp(tile.top_left, mask_top_left, mask_bottom_right);
    float2 bottom_right = clamp(tile.bottom_right, top_left, mask_bottom_right);
    float2 position = float2(
        (indices.vertex_id & 1u) != 0u ? bottom_right.x : top_left.x,
        (indices.vertex_id & 2u) != 0u ? bottom_right.y : top_left.y);

    PathTileVarying output;
    output.position = device_position(position);
    output.tile_id = tile_index;
    output.curve_box = float4(tile.curves_top_left, tile.curves_bottom_right);
    output.background_solid = hsla_to_rgba(paint.color.solid);
    return output;
}

float monotone_quadratic_root(float a, float b, float c, float direction) {
    float discriminant = max(b * b - 4.0 * a * c, 0.0);
    float denominator = b + direction * sqrt(discriminant);
    if (denominator == 0.0) {
        return 0.0;
    }
    return saturate(-2.0 * c / denominator);
}

// Coverage estimate adapted from https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/SlugPixelShader.hlsl
// Copyright (c) 2017 Eric Lengyel.
// Licensed under the MIT license.

void add_curve_winding(PathCurve curve, float2 center, inout float2 winding, inout float2 weight) {
    float min_x = min(curve.p0.x, curve.p1.x);
    float max_x = max(curve.p0.x, curve.p1.x);

    if (curve.p0.y <= center.y & center.y < curve.p1.y) {
        if (max_x <= center.x - 0.5) {
            winding.x += curve.sign;
        } else {
            float t = monotone_quadratic_root(curve.a.y, curve.b.y, curve.p0.y - center.y, 1.0);
            float x = (curve.a.x * t + curve.b.x) * t + curve.p0.x;
            float distance = center.x - x;
            winding.x += curve.sign * saturate(distance + 0.5);
            weight.x = max(weight.x, saturate(1.0 - 2.0 * abs(distance)));
        }
    }

    if (min_x <= center.x & center.x < max_x) {
        float direction = curve.p1.x > curve.p0.x ? 1.0 : -1.0;
        if (curve.p1.y <= center.y - 0.5) {
            winding.y -= curve.sign * direction;
        } else if (curve.p0.y < center.y + 0.5) {
            float t = monotone_quadratic_root(curve.a.x, curve.b.x, curve.p0.x - center.x, direction);
            float y = (curve.a.y * t + curve.b.y) * t + curve.p0.y;
            float distance = center.y - y;
            winding.y -= curve.sign * direction * saturate(distance + 0.5);
            weight.y = max(weight.y, saturate(1.0 - 2.0 * abs(distance)));
        }
    }
}

// Crossing an endpoint between the tile's reference ray and the pixel changes the winding.
void correct_for_endpoint(float2 endpoint, float step, float2 reference, float2 center,
                          inout float2 winding) {
    if (endpoint.x <= reference.x) {
        winding.x -= step * (float(endpoint.y <= center.y) - float(endpoint.y <= reference.y));
    }
    if (endpoint.y <= reference.y & endpoint.x <= center.x) {
        winding.y += step;
    }
}

[shader("fragment")]
float4 path_tile_fragment(PathTileVarying input) : SV_Target {
    PathTile tile = load_path_tile(input.tile_id);
    PathPaint paint = load_path_paint(tile.paint);
    float2 center = floor(input.position.xy) + 0.5;

    float coverage = 1.0;
    if (all(center >= input.curve_box.xy) & all(center <= input.curve_box.zw)) {
        float2 winding = float(tile.backdrop);
        float2 weight = float2(0.0, 0.0);

        for (uint i = 0u; i < tile.curve_count; i++) {
            PathCurve curve = load_path_curve(tile.curve_start + i);
            if (min(curve.p0.x, curve.p1.x) >= center.x + 0.5) {
                break;
            }
            if (curve.p0.y < center.y + 0.5) {
                add_curve_winding(curve, center, winding, weight);
                correct_for_endpoint(curve.p0, curve.sign, tile.reference, center, winding);
                correct_for_endpoint(curve.p1, -curve.sign, tile.reference, center, winding);
            }
        }

        coverage = max(
            abs(dot(winding, weight)) / max(weight.x + weight.y, 1.0 / 65536.0),
            min(abs(winding.x), abs(winding.y)));
        coverage = paint.even_odd != 0u
            ? 1.0 - abs(1.0 - frac(coverage * 0.5) * 2.0)
            : saturate(coverage);
    }

    coverage *= content_mask_coverage(input.position.xy, paint.content_mask);
    if (coverage == 0.0) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float4 color = gradient_color(tile.paint, paint.color, input.position.xy, paint.bounds, input.background_solid);
    return blend_color(color, coverage);
}
