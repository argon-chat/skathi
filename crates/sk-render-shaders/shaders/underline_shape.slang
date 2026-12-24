float decoration_coverage(uint style, float2 pos, float width, float t) {
    if (style == 2u) {
        float dash = min(width, 3.0 * t);
        float intervals = max(1.0, floor((width - dash) / (5.0 * t) + 0.5));
        float pitch = max(0.001, (width - dash) / intervals);
        float x = pos.x - 0.5 * dash;
        return saturate(0.5 + 0.5 * dash - abs(x - pitch * floor(x / pitch + 0.5)));
    }
    if (style == 3u) {
        return pattern_coverage(pos.x, pos.y, width, t, 0.0, 0.0, false);
    }
    return saturate(0.5 + abs(pos.y - 1.5 * t) - 0.5 * t);
}

float wave_coverage(Underline underline, float2 position) {
    const float WAVE_FREQUENCY = 2.0;
    const float WAVE_HEIGHT_RATIO = 0.8;

    float half_thickness = underline.thickness * 0.5;
    float2 origin = underline.bounds.origin;

    float2 st = ((position - origin) / underline.bounds.size.y) - float2(0., 0.5);
    float frequency = (M_PI_F * WAVE_FREQUENCY * underline.thickness) / underline.bounds.size.y;
    float amplitude = (underline.thickness * WAVE_HEIGHT_RATIO) / underline.bounds.size.y;

    float sine = sin(st.x * frequency) * amplitude;
    float dSine = cos(st.x * frequency) * amplitude * frequency;
    float distance = (st.y - sine) / sqrt(1. + dSine * dSine);
    float distance_in_pixels = distance * underline.bounds.size.y;
    float distance_from_top_border = distance_in_pixels - half_thickness;
    float distance_from_bottom_border = distance_in_pixels + half_thickness;
    return saturate(0.5 - max(-distance_from_bottom_border, distance_from_top_border));
}

float underline_coverage(Underline underline, float2 position) {
    if (underline.style == 1u) return wave_coverage(underline, position);
    if (underline.style >= 2u) {
        return decoration_coverage(underline.style, position - underline.bounds.origin,
                                   underline.bounds.size.x, underline.thickness);
    }
    return 1.0;
}
