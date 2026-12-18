float pick_corner_radius(float2 center_to_point, Corners corner_radii) {
    if (center_to_point.x < 0.) {
        if (center_to_point.y < 0.) {
            return corner_radii.top_left;
        } else {
            return corner_radii.bottom_left;
        }
    } else {
        if (center_to_point.y < 0.) {
            return corner_radii.top_right;
        } else {
            return corner_radii.bottom_right;
        }
    }
}

float quad_sdf_impl(float2 corner_center_to_point, float corner_radius) {
    if (corner_radius == 0.0) {
        return max(corner_center_to_point.x, corner_center_to_point.y);
    } else {
        float signed_distance_to_inset_quad =
            length(max(float2(0.0, 0.0), corner_center_to_point)) +
            min(0.0, max(corner_center_to_point.x, corner_center_to_point.y));

        return signed_distance_to_inset_quad - corner_radius;
    }
}

uint pick_corner_shape(float2 center_to_point, CornerShapes shapes) {
    if (center_to_point.x < 0.) {
        return center_to_point.y < 0. ? shapes.top_left : shapes.bottom_left;
    }
    return center_to_point.y < 0. ? shapes.top_right : shapes.bottom_right;
}

float2 corner_shape_insets(uint word) {
    return float2(float((word >> 12) & 0x3ffu), float(word >> 22)) * 0.25;
}

float shape_pow(float x, float e) {
    return x <= 0. ? 0. : exp2(e * log2(x));
}

float shaped_corner_piece(float2 q, float r, uint word, float2 inset) {
    uint code = word & 0xfffu;
    if (code == 0u | code == 0xfffu | r <= 0.) {
        return -3.0e38;
    }
    float h = float(code - 1u) / 4094.;
    bool convex = h >= 0.5;
    float2 a = float2(r, 0.);
    float2 b = float2(0., r);
    if (inset.x > 0. | inset.y > 0.) {
        float cp = saturate(2.41421356 * h - 0.70710678);
        float d = clamp(inset.x - inset.y, -r, r);
        if (h <= 0.5 & abs(d) >= r) {
            return -3.0e38;
        }
        float start = cp;
        if (d != 0.) {
            float s = sqrt(2. * r * r - d * d);
            float bevel = (s - d) / (2. * s);
            start = convex ? 1. - (1. - bevel) * 2. * (1. - cp) : bevel * 2. * cp;
        }
        float end = 2. * cp - start;
        a += normalize(float2(1. - start, start)) * inset.y;
        b += normalize(float2(end, 1. - end)) * inset.x;
    }
    float2 axes = float2(a.x - b.x, b.y - a.y);
    if (axes.x <= 0. | axes.y <= 0.) {
        return -3.0e38;
    }
    float n = -0.69314718 / min(log(convex ? h : 1. - h), -1e-4);
    float2 uv = max(convex ? (float2(a.x, b.y) - q) / axes : (q - float2(b.x, a.y)) / axes, 0.);
    float m = max(uv.x, uv.y);
    if (m <= 0.) {
        float depth = min(axes.x, axes.y);
        return convex ? -depth : depth;
    }
    float l = m * shape_pow(shape_pow(uv.x / m, n) + shape_pow(uv.y / m, n), 1. / n);
    float2 slope = n > 1.0001
        ? float2(shape_pow(uv.x / l, n - 1.), shape_pow(uv.y / l, n - 1.))
        : float2(1., 1.);
    float distance = (l - 1.) / max(length(slope / axes), 1e-6);
    return convex ? distance : -distance;
}

float shaped_quad_sdf(float2 pt, Bounds bounds, Corners corner_radii, CornerShapes shapes) {
    float2 half_size = bounds.size / 2.;
    float2 center_to_point = pt - (bounds.origin + half_size);
    float corner_radius = pick_corner_radius(center_to_point, corner_radii);
    float2 corner_to_point = abs(center_to_point) - half_size;
    uint word = pick_corner_shape(center_to_point, shapes);
    if ((word & 0xfffu) == 0u) {
        return quad_sdf_impl(corner_to_point + corner_radius, corner_radius);
    }
    float2 inset = corner_shape_insets(word);
    return max(max(corner_to_point.x, corner_to_point.y),
        shaped_corner_piece(inset - corner_to_point, corner_radius, word, inset));
}

bool corner_shapes_round(CornerShapes shapes) {
    return ((shapes.top_left | shapes.top_right | shapes.bottom_right | shapes.bottom_left) & 0xfffu) == 0u;
}

float shaped_corner_length(float r, uint word) {
    float h = float((word & 0xfffu) - 1u) / 4094.;
    return 2. * r * sqrt(h * h + (1. - h) * (1. - h));
}

float corner_dash_velocity(float dv1, float dv2) {
    if (dv1 == 0.0) {
        return dv2;
    } else if (dv2 == 0.0) {
        return dv1;
    } else {
        return min(dv1, dv2);
    }
}

float dash_alpha(
    float t, float period, float length, float dash_velocity,
    float antialias_threshold
) {
    float half_period = period / 2.0;
    float half_length = length / 2.0;

    float centered = fmod(t + half_period - half_length, period) - half_period;

    float signed_distance = abs(centered) - half_length;

    return saturate(antialias_threshold - signed_distance / dash_velocity);
}

float quarter_ellipse_sdf(float2 pt, float2 radii) {
    float2 circle_vec = pt / radii;
    float unit_circle_sdf = length(circle_vec) - 1.0;

    return unit_circle_sdf * (radii.x + radii.y) * -0.5;
}

float inset_edge(float2 q, float r, uint shape, float2 inset) {
    float edge = max(q.x + inset.x, q.y + inset.y);
    if (shape != 0u) {
        return max(edge, shaped_corner_piece(-q, r, shape, inset));
    }
    float2 d = q + r;
    if (d.x > 0.0 & d.y > 0.0 & r > max(inset.x, inset.y)) {
        return -quarter_ellipse_sdf(d, r - inset);
    }
    return edge;
}

float dot_coverage(float along, float depth, float span, float w, float r0, float r1) {
    float radius = 0.5 * w;
    float start = max(radius, r0);
    float end_pos = max(start, span - max(radius, r1));
    float a = start - radius;
    float b = max(0.0, r1 - radius);
    float arc0 = 0.7853981634 * a;
    float arc1 = 0.7853981634 * b;
    float total = arc0 + end_pos - start + arc1;
    float s = arc0 + along - start;
    if (along < start & a > 0.0) {
        s = arc0 - a * atan2(start - along, max(0.0, r0 - depth));
    } else if (along > end_pos & b > 0.0) {
        s = total - arc1 + b * atan2(along - end_pos, max(0.0, r1 - depth));
    }
    if (total <= w & a == 0.0 & b == 0.0) {
        return saturate(radius + 0.5 - distance(float2(along, depth), float2(span * 0.5, radius)));
    }
    float count = max(1.0, floor(total / (2.0 * w) + 0.5));
    float pitch = max(1e-5, total / count);
    float at = total <= w ? total * 0.5 : clamp(floor(s / pitch + 0.5), 0.0, count) * pitch;
    float2 center = float2(start + at - arc0, radius);
    if (at < arc0) {
        float angle = (arc0 - at) / max(a, 1e-5);
        center = float2(start - a * sin(angle), r0 - a * cos(angle));
    } else if (at > total - arc1) {
        float angle = (at - total + arc1) / max(b, 1e-5);
        center = float2(end_pos + b * sin(angle), r1 - b * cos(angle));
    }
    return saturate(radius + 0.5 - distance(float2(along, depth), center));
}
