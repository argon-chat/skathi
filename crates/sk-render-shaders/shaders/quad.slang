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
        if (style >= 2u) {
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
            if (style == 2u & w > 0.0) {
                border_color.a *= dot_coverage(along, depth, span, w, r0, r1);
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
        if (style == 1u) {
            float t = 0.0;

            float max_t = 0.0;

            const float dash_length_per_width = 2.0;
            const float dash_gap_per_width = 1.0;
            const float dash_period_per_width = dash_length_per_width + dash_gap_per_width;

            float dash_velocity = 0.0;

            const float dv_numerator = 1.0 / dash_period_per_width;

            if (unrounded) {
                bool is_horizontal = corner_to_point.x * border.y <= corner_to_point.y * border.x;
                float border_width = max(is_horizontal ? border.y : border.x, 1e-5);
                dash_velocity = dv_numerator / border_width;
                t = is_horizontal ? the_point.x : the_point.y;
                t *= dash_velocity;
                max_t = is_horizontal ? size.x : size.y;
                max_t *= dash_velocity;
            } else {
                float r_tr = quad.corner_radii.top_right;
                float r_br = quad.corner_radii.bottom_right;
                float r_bl = quad.corner_radii.bottom_left;
                float r_tl = quad.corner_radii.top_left;

                float w_t = quad.border_widths.top;
                float w_r = quad.border_widths.right;
                float w_b = quad.border_widths.bottom;
                float w_l = quad.border_widths.left;

                float dv_t = w_t <= 0.0 ? 0.0 : dv_numerator / w_t;
                float dv_r = w_r <= 0.0 ? 0.0 : dv_numerator / w_r;
                float dv_b = w_b <= 0.0 ? 0.0 : dv_numerator / w_b;
                float dv_l = w_l <= 0.0 ? 0.0 : dv_numerator / w_l;

                float s_t = (size.x - r_tl - r_tr) * dv_t;
                float s_r = (size.y - r_tr - r_br) * dv_r;
                float s_b = (size.x - r_br - r_bl) * dv_b;
                float s_l = (size.y - r_bl - r_tl) * dv_l;

                float corner_dash_velocity_tr = corner_dash_velocity(dv_t, dv_r);
                float corner_dash_velocity_br = corner_dash_velocity(dv_b, dv_r);
                float corner_dash_velocity_bl = corner_dash_velocity(dv_b, dv_l);
                float corner_dash_velocity_tl = corner_dash_velocity(dv_t, dv_l);

                float c_tr = r_tr * (M_PI_F / 2.0) * corner_dash_velocity_tr;
                float c_br = r_br * (M_PI_F / 2.0) * corner_dash_velocity_br;
                float c_bl = r_bl * (M_PI_F / 2.0) * corner_dash_velocity_bl;
                float c_tl = r_tl * (M_PI_F / 2.0) * corner_dash_velocity_tl;
                CornerShapes shapes = quad.corner_shapes;
                if (!corner_shapes_round(shapes)) {
                    if ((shapes.top_right & 0xfffu) != 0u) {
                        c_tr = shaped_corner_length(r_tr, shapes.top_right) * corner_dash_velocity_tr;
                    }
                    if ((shapes.bottom_right & 0xfffu) != 0u) {
                        c_br = shaped_corner_length(r_br, shapes.bottom_right) * corner_dash_velocity_br;
                    }
                    if ((shapes.bottom_left & 0xfffu) != 0u) {
                        c_bl = shaped_corner_length(r_bl, shapes.bottom_left) * corner_dash_velocity_bl;
                    }
                    if ((shapes.top_left & 0xfffu) != 0u) {
                        c_tl = shaped_corner_length(r_tl, shapes.top_left) * corner_dash_velocity_tl;
                    }
                }

                float upto_tr = s_t;
                float upto_r = upto_tr + c_tr;
                float upto_br = upto_r + s_r;
                float upto_b = upto_br + c_br;
                float upto_bl = upto_b + s_b;
                float upto_l = upto_bl + c_bl;
                float upto_tl = upto_l + s_l;
                max_t = upto_tl + c_tl;

                if (is_near_rounded_corner) {
                    float radians = atan2(corner_center_to_point.y, corner_center_to_point.x);
                    float corner_t = radians * corner_radius;
                    if (corner_shape != 0u) {
                        corner_t = radians / (M_PI_F / 2.0) * shaped_corner_length(corner_radius, corner_shape);
                    }

                    if (center_to_point.x >= 0.0) {
                        if (center_to_point.y < 0.0) {
                            dash_velocity = corner_dash_velocity_tr;

                            t = upto_r - corner_t * dash_velocity;
                        } else {
                            dash_velocity = corner_dash_velocity_br;

                            t = upto_br + corner_t * dash_velocity;
                        }
                    } else {
                        if (center_to_point.y >= 0.0) {
                            dash_velocity = corner_dash_velocity_bl;

                            t = upto_l - corner_t * dash_velocity;
                        } else {
                            dash_velocity = corner_dash_velocity_tl;

                            t = upto_tl + corner_t * dash_velocity;
                        }
                    }
                } else {
                    bool is_horizontal = corner_center_to_point.x < corner_center_to_point.y;
                    if (is_horizontal) {
                        if (center_to_point.y < 0.0) {
                            dash_velocity = dv_t;
                            t = (the_point.x - r_tl) * dash_velocity;
                        } else {
                            dash_velocity = dv_b;
                            t = upto_bl - (the_point.x - r_bl) * dash_velocity;
                        }
                    } else {
                        if (center_to_point.x < 0.0) {
                            dash_velocity = dv_l;
                            t = upto_tl - (the_point.y - r_tl) * dash_velocity;
                        } else {
                            dash_velocity = dv_r;
                            t = upto_r + (the_point.y - r_tr) * dash_velocity;
                        }
                    }
                }
            }
            float dash_length = dash_length_per_width / dash_period_per_width;

            max_t -= unrounded ? dash_length : 0.0;
            if (max_t >= 1.0) {
                float dash_count = floor(max_t);
                float dash_period = max_t / dash_count;
                border_color.a *= dash_alpha(t, dash_period, dash_length, dash_velocity, antialias_threshold);
            } else if (unrounded) {
                float dash_gap = max_t - dash_length;
                if (dash_gap > 0.0) {
                    float dash_period = dash_length + dash_gap;
                    border_color.a *= dash_alpha(t, dash_period, dash_length, dash_velocity, antialias_threshold);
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

#if defined(SK_D3D12)
[shader("fragment")]
float4 solid_quad_fragment(QuadVarying input) : SV_Target {
    return input.background_solid;
}
#endif
