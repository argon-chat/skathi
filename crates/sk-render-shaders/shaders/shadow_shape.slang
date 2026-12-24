struct PreparedBlurredRoundedRect {
    float4 shape;
    float4 r1;
    float4 exponent;
    float4 scale;
};

float erf7(float x) {
    x = clamp(x, -10., 10.) * (2. / sqrt(M_PI_F));
    float xx = x * x;
    x = x + (0.24295 + (0.03395 + 0.0104 * xx) * xx) * (x * xx);
    return x / sqrt(1. + x * x);
}

// Raph Levien's blurred rounded rectangle approximation uses sigma * sqrt(2).
PreparedBlurredRoundedRect prepare_blurred_rounded_rect(float2 size, Corners corner_radii, float sigma) {
    float s = max(sigma * sqrt(2.), 1e-6);
    float s_inv = 1. / s;
    float min_edge = min(size.x, size.y);
    float r_max = 0.5 * min_edge;
    float4 radii = float4(corner_radii.top_left, corner_radii.top_right,
                          corner_radii.bottom_right, corner_radii.bottom_left);
    float4 r0 = min(sqrt(radii * radii + 1.15 * 1.15 * s * s), r_max);
    float4 r1 = min(sqrt(radii * radii + 4. * s * s), r_max);

    float2 half_extent = 0.5 * s_inv * size;
    float delta = 1.25 * s * (exp(-half_extent.x * half_extent.x) - exp(-half_extent.y * half_extent.y));
    float2 adjusted_size = float2(size.x + min(delta, 0.), size.y - max(delta, 0.));
    float4 peak = s_inv * 0.5 * (max(adjusted_size.x, adjusted_size.y) - 0.5 * radii);

    PreparedBlurredRoundedRect output;
    output.shape = float4(0.5 * adjusted_size, s_inv, min_edge);
    output.r1 = r1;
    output.exponent = 2. * r1 / r0;
    output.scale = 0.5 * float4(erf7(peak.x), erf7(peak.y), erf7(peak.z), erf7(peak.w));
    return output;
}

float pick_corner(float2 center_to_point, float4 values) {
    Corners corners = { values.x, values.y, values.z, values.w };
    return pick_corner_radius(center_to_point, corners);
}

float blurred_rounded_rect(float2 center_to_point, PreparedBlurredRoundedRect prepared) {
    float r1 = pick_corner(center_to_point, prepared.r1);
    float exponent = pick_corner(center_to_point, prepared.exponent);
    float scale = pick_corner(center_to_point, prepared.scale);
    float s_inv = prepared.shape.z;
    float min_edge = prepared.shape.w;

    float2 p0 = abs(center_to_point) - (prepared.shape.xy - r1);
    float2 p1 = max(p0, 0.);
    float d_pos;
    if (all(p1 > 0.)) {
        d_pos = pow(pow(p1.x, exponent) + pow(p1.y, exponent), 1. / exponent);
    } else {
        d_pos = p1.x + p1.y;
    }

    float d_neg = min(max(p0.x, p0.y), 0.);
    float d = d_pos + d_neg - r1;
    return scale * (erf7(s_inv * (min_edge + d)) - erf7(s_inv * d));
}

CornerShapes corner_shapes_without_insets(CornerShapes shapes) {
    CornerShapes plain = {
        shapes.top_left & 0xfffu, shapes.top_right & 0xfffu,
        shapes.bottom_right & 0xfffu, shapes.bottom_left & 0xfffu
    };
    return plain;
}

float shadow_coverage(Shadow shadow, PreparedBlurredRoundedRect blur, float2 position) {
    float alpha;
    CornerShapes element_shapes = corner_shapes_without_insets(shadow.corner_shapes);
#if defined(SK_D3D12)
    // Reject the part hidden by the element before evaluating the blur.
    float edge = 1.0;
    if (shadow.inset <= 1u) {
        float d = shaped_quad_sdf(position, shadow.element_bounds, shadow.corner_radii, element_shapes);
        edge = saturate(0.5 + (shadow.inset == 1u ? -d : d));
        if (edge == 0.0) return 0.0;
    }
#endif
    if (shadow.blur_radius == 0.) {
        float distance = shaped_quad_sdf(position, shadow.shape_bounds,
                                         shadow.shape_corner_radii, shadow.corner_shapes);
        alpha = saturate(0.5 - distance);
    } else {
        float2 center = shadow.shape_bounds.origin + shadow.shape_bounds.size / 2.;
        float2 center_to_point = position - center;
        if ((pick_corner_shape(center_to_point, shadow.corner_shapes) & 0xfffu) == 0u) {
            alpha = blurred_rounded_rect(center_to_point, blur);
        } else {
            float d = shaped_quad_sdf(position, shadow.shape_bounds,
                                      shadow.shape_corner_radii, shadow.corner_shapes);
            float scale = pick_corner(center_to_point, blur.scale);
            float s_inv = blur.shape.z;
            alpha = scale * (erf7(s_inv * (blur.shape.w + d)) - erf7(s_inv * d));
        }
    }

#if defined(SK_D3D12)
    alpha = edge * (shadow.inset == 1u ? 1.0 - alpha : alpha);
#else
    if (shadow.inset == 1u) {
        alpha = 1.0 - alpha;
        float element_distance = shaped_quad_sdf(position, shadow.element_bounds,
                                                 shadow.corner_radii, element_shapes);
        alpha *= saturate(0.5 - element_distance);
    } else if (shadow.inset == 0u) {
        float element_distance = shaped_quad_sdf(position, shadow.element_bounds,
                                                 shadow.corner_radii, element_shapes);
        alpha *= saturate(0.5 + element_distance);
    }
#endif
    return alpha;
}
