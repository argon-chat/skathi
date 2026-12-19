#include "common.slang"

#if defined(SK_STRUCTURED_INSTANCES)
[[vk::binding(1, 0)]] StructuredBuffer<Quad> quads : register(t1);

Quad load_quad(uint index) {
    return quads[index];
}
#endif

struct QuadVarying {
    float4 position : SV_Position;
    nointerpolation uint quad_id : TEXCOORD0;
    float2 local_position : TEXCOORD1;
    nointerpolation float4 border_color : TEXCOORD2;
    nointerpolation float4 background_solid : TEXCOORD3;
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD4;
#endif
};

bool is_plain_rect(Quad quad) {
    return quad.border_widths.top == 0.0 & quad.border_widths.left == 0.0 &
        quad.border_widths.right == 0.0 & quad.border_widths.bottom == 0.0 &
        quad.corner_radii.top_left == 0.0 & quad.corner_radii.top_right == 0.0 &
        quad.corner_radii.bottom_left == 0.0 & quad.corner_radii.bottom_right == 0.0;
}

bool is_off_grid(TransformationMatrix transformation) {
    return any(transformation.rotation_scale[0] != float2(1.0, 0.0))
        | any(transformation.rotation_scale[1] != float2(0.0, 1.0))
        | any(transformation.translation != round(transformation.translation));
}

float plain_rect_coverage(float2 local_position, float2 local_step, Bounds bounds) {
    float2 inside = min(local_position - bounds.origin, bounds.origin + bounds.size - local_position);
    float2 coverage = saturate(inside / max(local_step, 1e-4) + 0.5);
    return coverage.x * coverage.y;
}

[shader("vertex")]
QuadVarying quad_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    // Computing this first preserves the reference interpolation of rotated gradients on WARP.
    float2 unit = unit_vertex(indices.vertex_id);
    uint quad_id = instance_index(indices);
    Quad quad = load_quad(quad_id);
    Bounds bounds = quad.bounds;
    if (is_plain_rect(quad) & is_off_grid(quad.transformation)) {
        bounds.origin -= 1.0;
        bounds.size += 2.0;
    }

    QuadVarying output;
    output.quad_id = quad_id;
    output.local_position = unit * bounds.size + bounds.origin;
#if defined(SK_WGPU)
    // Separate dot products change rasterization at rotated edges on OpenGL.
    float2x2 rotation = float2x2(quad.transformation.rotation_scale[0], quad.transformation.rotation_scale[1]);
    float2 position = mul(output.local_position, transpose(rotation)) + quad.transformation.translation;
#else
    float2 position = transform_position(output.local_position, quad.transformation);
#endif
    output.position = device_position(position);
    output.border_color = hsla_to_rgba(quad.border_color);
    output.background_solid = hsla_to_rgba(quad.background.solid);
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, quad.content_mask.bounds);
#else
    clip_distance = clip_distances(position, quad.content_mask.bounds);
#endif
    return output;
}

float4 quad_color(Quad quad, QuadVarying input, float2 local_step) {
    float4 background_color = gradient_color(input.quad_id, quad.background, input.local_position,
                                             quad.bounds, input.background_solid);

    float4 interior_color = (quad.background.flags & BG_RING) != 0u
        ? float4(0.0, 0.0, 0.0, 0.0)
        : background_color;

    bool unrounded = quad.corner_radii.top_left == 0.0 &
        quad.corner_radii.top_right == 0.0 &
        quad.corner_radii.bottom_left == 0.0 &
        quad.corner_radii.bottom_right == 0.0;

    if (is_plain_rect(quad)) {
        if (is_off_grid(quad.transformation)) {
            interior_color.a *= plain_rect_coverage(input.local_position, local_step, quad.bounds);
        }
        return interior_color;
    }

    float2 size = quad.bounds.size;
    float2 half_size = size / 2.;
    float2 the_point = input.local_position - quad.bounds.origin;
    float2 center_to_point = the_point - half_size;

    const float antialias_threshold = 0.5;

    float corner_radius = pick_corner_radius(center_to_point, quad.corner_radii);

    float2 border = float2(
        center_to_point.x < 0.0 ? quad.border_widths.left : quad.border_widths.right,
        center_to_point.y < 0.0 ? quad.border_widths.top : quad.border_widths.bottom
    );

    float2 reduced_border = float2(
        border.x == 0.0 ? -antialias_threshold : border.x,
        border.y == 0.0 ? -antialias_threshold : border.y
    );

    float2 corner_to_point = abs(center_to_point) - half_size;

    if (unrounded & quad.border_style == 0u & input.border_color.a == 1.0) {
        float2 edge = corner_to_point + reduced_border;
        float inner = max(edge.x, edge.y);
        if (inner < -antialias_threshold) {
            return interior_color;
        }
        if (inner >= antialias_threshold & max(corner_to_point.x, corner_to_point.y) <= -antialias_threshold) {
            return input.border_color;
        }
    }

    uint corner_shape = 0u;
    if (corner_radius > 0.0 & all(-corner_to_point < corner_radius + max(border.x, border.y))) {
        corner_shape = pick_corner_shape(center_to_point, quad.corner_shapes) & 0xfffu;
    }

    float2 corner_center_to_point = corner_to_point + corner_radius;

    bool is_near_rounded_corner =
        corner_center_to_point.x >= 0.0 &
        corner_center_to_point.y >= 0.0;

    float2 straight_border_inner_corner_to_point = corner_to_point + reduced_border;

    bool is_beyond_inner_straight_border =
        straight_border_inner_corner_to_point.x > 0.0 |
        straight_border_inner_corner_to_point.y > 0.0;

    bool is_within_inner_straight_border =
        straight_border_inner_corner_to_point.x < -antialias_threshold &
        straight_border_inner_corner_to_point.y < -antialias_threshold;

    bool is_near_corner_curve = is_near_rounded_corner | corner_shape != 0u;

    if (is_within_inner_straight_border & !is_near_corner_curve) {
        return interior_color;
    }

    float outer_sdf = corner_shape == 0u
        ? quad_sdf_impl(corner_center_to_point, corner_radius)
        : max(max(corner_to_point.x, corner_to_point.y),
              shaped_corner_piece(-corner_to_point, corner_radius, corner_shape, float2(0., 0.)));

    float inner_sdf = 0.0;
    if (corner_shape != 0u) {
        inner_sdf = border.x == 0.0 & border.y == 0.0
            ? -(outer_sdf + reduced_border.x)
            : -max(max(straight_border_inner_corner_to_point.x, straight_border_inner_corner_to_point.y),
                   shaped_corner_piece(-corner_to_point, corner_radius, corner_shape, border));
    } else if (corner_center_to_point.x <= 0.0 | corner_center_to_point.y <= 0.0) {
        inner_sdf = -max(straight_border_inner_corner_to_point.x,
                        straight_border_inner_corner_to_point.y);
    } else if (is_beyond_inner_straight_border) {
        inner_sdf = -1.0;
    } else if (reduced_border.x == reduced_border.y) {
        inner_sdf = -(outer_sdf + reduced_border.x);
    } else {
        float2 ellipse_radii = max(float2(0.0, 0.0), float2(corner_radius, corner_radius) - reduced_border);
        inner_sdf = quarter_ellipse_sdf(corner_center_to_point, ellipse_radii);
    }

    float border_sdf = max(inner_sdf, outer_sdf);

    float4 color = interior_color;
    if (border_sdf < antialias_threshold) {
        float4 border_color = input.border_color;
        uint style = quad.border_style;
        if (style != 0u) {
            bool horizontal = corner_to_point.x * border.y <= corner_to_point.y * border.x;
            uint side = 0u;
            float w = border.y;
            float along = the_point.x;
            float depth = -corner_to_point.y;
            float span = size.x;
            float r0 = quad.corner_radii.top_left;
            float r1 = quad.corner_radii.top_right;
            if (horizontal) {
                if (center_to_point.y >= 0.0) {
                    side = 2u;
                    r0 = quad.corner_radii.bottom_left;
                    r1 = quad.corner_radii.bottom_right;
                }
            } else {
                w = border.x;
                along = the_point.y;
                depth = -corner_to_point.x;
                span = size.y;
                side = 3u;
                r1 = quad.corner_radii.bottom_left;
                if (center_to_point.x >= 0.0) {
                    side = 1u;
                    r0 = quad.corner_radii.top_right;
                    r1 = quad.corner_radii.bottom_right;
                }
            }
            if (style >= 256u) { style = (style >> (side * 2u)) & 3u; }
            if ((style == 1u | style == 2u) & w > 0.0) {
                border_color.a *= pattern_coverage(along, depth, span, w, r0, r1, style == 1u);
            } else if (style == 3u) {
                if (corner_radius == 0.0) {
                    border_color.a *= saturate(0.5 + abs(depth - w * 0.5) - w / 6.0);
                } else {
                    float outer = inset_edge(corner_to_point, corner_radius, corner_shape, border / 3.0);
                    float inner = inset_edge(corner_to_point, corner_radius, corner_shape, border * (2.0 / 3.0));
                    border_color.a *= saturate(0.5 + max(outer, -inner));
                }
            }
        }
        float inner_coverage = saturate(antialias_threshold - inner_sdf);
        float4 below = background_color;
        if ((quad.background.flags & BG_RING) != 0u) {
            below.a *= inner_coverage;
        }
        border_color.a *= inner_coverage;
        color = over(below, border_color);
    }

    return color * float4(1.0, 1.0, 1.0, saturate(antialias_threshold - outer_sdf));
}

[shader("fragment")]
float4 quad_fragment(QuadVarying input) : SV_Target {
    // Derivatives must be taken before the first divergent return.
    float2 local_step = fwidth(input.local_position);
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) {
        return float4(0.0);
    }
#endif
    Quad quad = load_quad(input.quad_id);
    float4 color = quad_color(quad, input, local_step);
    float mask = content_mask_coverage(input.position.xy, quad.content_mask);
    return blend_color(color, mask);
}
