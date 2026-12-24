#define GRADIENT_STOPS 8u

#define BG_REPEATING        1u
#define BG_TILED            2u
#define BG_CORNER           4u
#define BG_NO_REPEAT_X      8u
#define BG_NO_REPEAT_Y      16u
#define BG_CENTER_PX        32u
#define BG_RADIUS_PX        64u
#define BG_TILE_W_FRACTION  128u
#define BG_TILE_H_FRACTION  256u
#define BG_TILE_X_FRACTION  512u
#define BG_TILE_Y_FRACTION  1024u
#define BG_RING             2048u
#define BG_HUE_SHIFT        12u
#define BG_HINTS            16384u
#define BG_STOP_PX_SHIFT    16u
#define BG_STOP_CALC_SHIFT  24u

static const float M_PI_F = 3.141592653f;

float3 linear_to_srgb(float3 color) {
    return lerp(color * 12.92, 1.055 * pow(abs(color), 1.0 / 2.4) - 0.055,
        step(0.0031308, color));
}

float3 srgb_to_linear(float3 color) {
    return lerp(color / 12.92, pow((color + 0.055) / 1.055, 2.4), step(0.04045, color));
}

float4 encode_sampled_texel(float4 color, uint word) {
    uint code = word & 0x07ffffffu;
    uint headroom = (word & 0x80000000u) != 0u ? (code == 0u ? 0u : code + 0x3f7fffffu) : word;
    if (headroom == 0u) return color;
    float3 light = min(color.rgb, asfloat(headroom));
    bool signed_hdr = (word & 0xc0000000u) == 0xc0000000u;
    float3 encoded = signed_hdr ? sign(light) * linear_to_srgb(abs(light)) : linear_to_srgb(max(light, 0.0));
    return float4(encoded, saturate(color.a));
}

float4 hsla_to_rgba(Hsla hsla) {
    float h = hsla.h * 6.0;
    float s = hsla.s;
    float l = hsla.l;
    float a = hsla.a;

    float c = (1.0 - abs(2.0 * l - 1.0)) * s;
    float x = c * (1.0 - abs(fmod(h, 2.0) - 1.0));
    float m = l - c / 2.0;

    float r = 0.0;
    float g = 0.0;
    float b = 0.0;

    if (h >= 0.0 & h < 1.0) {
        r = c;
        g = x;
        b = 0.0;
    } else if (h >= 1.0 & h < 2.0) {
        r = x;
        g = c;
        b = 0.0;
    } else if (h >= 2.0 & h < 3.0) {
        r = 0.0;
        g = c;
        b = x;
    } else if (h >= 3.0 & h < 4.0) {
        r = 0.0;
        g = x;
        b = c;
    } else if (h >= 4.0 & h < 5.0) {
        r = x;
        g = 0.0;
        b = c;
    } else {
        r = c;
        g = 0.0;
        b = x;
    }

    float4 rgba;
    rgba.x = (r + m);
    rgba.y = (g + m);
    rgba.z = (b + m);
    rgba.w = a;
    return rgba;
}

float4 srgb_to_oklab(float4 color) {
    color = float4(srgb_to_linear(color.rgb), color.a);

    float l = 0.4122214708 * color.r + 0.5363325363 * color.g + 0.0514459929 * color.b;
    float m = 0.2119034982 * color.r + 0.6806995451 * color.g + 0.1073969566 * color.b;
    float s = 0.0883024619 * color.r + 0.2817188376 * color.g + 0.6299787005 * color.b;

    float l_ = pow(l, 1.0/3.0);
    float m_ = pow(m, 1.0/3.0);
    float s_ = pow(s, 1.0/3.0);

    return float4(
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
        color.a
    );
}

float4 oklab_to_srgb(float4 color) {
    float l_ = color.r + 0.3963377774 * color.g + 0.2158037573 * color.b;
    float m_ = color.r - 0.1055613458 * color.g - 0.0638541728 * color.b;
    float s_ = color.r - 0.0894841775 * color.g - 1.2914855480 * color.b;

    float l = l_ * l_ * l_;
    float m = m_ * m_ * m_;
    float s = s_ * s_ * s_;

    float3 linear_rgb = float3(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s
    );

    return float4(linear_to_srgb(linear_rgb), color.a);
}

float4 over(float4 below, float4 above) {
    float alpha = above.a + below.a * (1.0 - above.a);
    float3 premultiplied = above.rgb * above.a + below.rgb * below.a * (1.0 - above.a);
    return float4(premultiplied / (alpha == 0.0 ? 1.0 : alpha), alpha);
}

float3 css_to_ok(float3 rgb) {
    float3 lms = float3(dot(rgb, float3(0.41222147, 0.53633254, 0.05144599)),
        dot(rgb, float3(0.2119035, 0.68069955, 0.10739696)),
        dot(rgb, float3(0.08830246, 0.28171884, 0.6299787)));
    float3 v = sign(lms) * pow(abs(lms), (float3)(1.0 / 3.0));
    return float3(dot(v, float3(0.21045426, 0.79361779, -0.00407205)),
        dot(v, float3(1.9779985, -2.4285922, 0.45059371)),
        dot(v, float3(0.02590404, 0.78277177, -0.80867577)));
}

float3 css_from_ok(float3 lab) {
    float3 v = (float3)(lab.x) + lab.y * float3(0.39633778, -0.10556135, -0.08948418)
        + lab.z * float3(0.21580376, -0.06385417, -1.29148555);
    float3 lms = v * v * v;
    return float3(dot(lms, float3(4.07674166, -3.30771159, 0.23096993)),
        dot(lms, float3(-1.268438, 2.6097574, -0.3413194)),
        dot(lms, float3(-0.00419609, -0.70341861, 1.7076147)));
}

float3 css_gamut(float3 rgb) {
    float3 clipped = saturate(rgb);
    if (all(rgb == clipped)) { return clipped; }
    float3 lab = css_to_ok(rgb);
    if (lab.x >= 1.0) { return (float3)(1.0); }
    if (lab.x <= 0.0) { return (float3)(0.0); }
    if (distance(css_to_ok(clipped), lab) < 0.02) { return clipped; }
    float lo = 0.0;
    float hi = length(lab.yz);
    float2 axis = lab.yz / max(hi, 1e-8);
    bool inside = true;

    // CSS Color 4 local MINDE in OKLCH. Keep hue as a unit vector.
    for (uint j = 0u; j < 32u; j++) {
        if (hi - lo <= 0.0001) { break; }
        float mid = (lo + hi) * 0.5;
        float3 candidate = float3(lab.x, axis * mid);
        float3 test_rgb = css_from_ok(candidate);
        if (inside & all(test_rgb == saturate(test_rgb))) {
            lo = mid;
            continue;
        }
        clipped = saturate(test_rgb);
        float delta = distance(css_to_ok(clipped), candidate);
        if (delta < 0.02) {
            if (0.02 - delta < 0.0001) { break; }
            inside = false;
            lo = mid;
        } else {
            hi = mid;
        }
    }
    return clipped;
}

float css_lab_inverse(float v) {
    if (v > 6.0 / 29.0) { return v * v * v; }
    return (116.0 * v - 16.0) * (27.0 / 24389.0);
}

// `light` is the brightest encoded channel the paint may hold. Above SDR white the colour is
// clipped there instead of mapped into the sRGB gamut.
float3 css_rgb(float3 value, uint space, float light) {
    float3 v = value;
    if (space >= 8u) {
        float3 k = abs(frac((float3)(v.z / 360.0) + float3(0.0, 0.66666667, 0.33333333)) * 6.0 - (float3)(3.0));
        float3 hue = saturate(k - (float3)(1.0));
        float x = 0.01 * v.x;
        float y = 0.01 * v.y;
        if (space == 8u) {
            return (float3)(y) + (hue * 2.0 - (float3)(1.0)) * (x * min(y, 1.0 - y));
        }
        if (x + y >= 1.0) { return (float3)(x / (x + y)); }
        return hue * (1.0 - x - y) + (float3)(x);
    }
    if (space >= 6u) {
        float h = v.z * 0.01745329252;
        v = float3(v.x, v.y * cos(h), v.y * sin(h));
    }
    float3 rgb = v;
    if (space == 2u) {
        rgb = sign(v) * srgb_to_linear(abs(v));
    } else if (space == 4u | space == 6u) {
        rgb = css_from_ok(v);
    } else if (space == 5u | space == 7u) {
        float fy = (v.x + 16.0) / 116.0;
        float3 xyz = float3(css_lab_inverse(fy + v.y / 500.0) * 0.96429568,
            css_lab_inverse(fy), css_lab_inverse(fy - v.z / 200.0) * 0.8251046);

        rgb = float3(dot(xyz, float3(3.13413585, -1.61738600, -0.49066222)),
            dot(xyz, float3(-0.97879548, 1.91625438, 0.03344287)),
            dot(xyz, float3(0.07195539, -0.22897676, 1.40538604)));
    }
    if (light > 1.0) { return min(linear_to_srgb(max(rgb, 0.0)), light); }
    return linear_to_srgb(css_gamut(rgb));
}

float3 css_rgb(float3 value, uint space) {
    return css_rgb(value, space, 1.0);
}

float css_borrow(float a, float b) {
    if (a > -1e19) { return a; }
    if (b > -1e19) { return b; }
    return 0.0;
}

float4 css_pair(float4 left, float4 right, float t, uint space, uint method) {
    float4 a = float4(css_borrow(left.x, right.x), css_borrow(left.y, right.y),
        css_borrow(left.z, right.z), css_borrow(left.w, right.w));
    float4 b = float4(css_borrow(right.x, left.x), css_borrow(right.y, left.y),
        css_borrow(right.z, left.z), css_borrow(right.w, left.w));
    float alpha = lerp(a.a, b.a, t);
    if (alpha <= 0.0) { return (float4)(0.0); }
    float3 v = lerp(a.xyz * a.a, b.xyz * b.a, t) / alpha;
    if (space >= 6u & (left.z > -1e19 | right.z > -1e19)) {
        float d = b.z - a.z;
        if ((method == 0u & d > 180.0) | (method == 1u & d > 0.0 & d < 180.0) | (method == 3u & d > 0.0)) {
            d -= 360.0;
        } else if ((method == 0u & d < -180.0) | (method == 1u & d > -180.0 & d <= 0.0) | (method == 2u & d < 0.0)) {
            d += 360.0;
        }
        v.z = a.z + t * d;
    }
    if (space >= 2u) { v = css_rgb(v, space); }
    return float4(v, alpha);
}

// Index the buffer directly. FXC otherwise copies all eight stops into registers per pixel.
LinearColorStop load_gradient_stop(uint paint_id, Background background, uint index) {
#if defined(SK_STRUCTURED_INSTANCES) && defined(SK_QUAD)
    return quads[paint_id].background.colors[index];
#elif defined(SK_STRUCTURED_INSTANCES) && defined(SK_PATH_TILE)
    return path_paints[paint_id].color.colors[index];
#elif defined(SK_STRUCTURED_INSTANCES) && defined(SK_VN_LAYER)
    return text_backgrounds[paint_id].background.colors[index];
#else
    return gradient_stop(background, index);
#endif
}

float4 gradient_stop_color(uint paint_id, Background background, uint i) {
    Hsla stop = load_gradient_stop(paint_id, background, i).color;
    if (background.color_space >= 2u) {
        return float4(stop.h, stop.s, stop.l, stop.a);
    }
    float4 c = hsla_to_rgba(stop);
    if (background.color_space == 1) {
        c = srgb_to_oklab(c);
    }
    return c;
}

#if defined(SK_VN_DRAWING)
// Lengths of a kept paint are in the units of its world.
static float gradient_scale = 1.0;
#define SK_GRADIENT_SCALE gradient_scale
#else
#define SK_GRADIENT_SCALE 1.0
#endif

float gradient_stop_position(uint paint_id, Background background, uint i, float line_length) {
    float p = load_gradient_stop(paint_id, background, i).percentage;
    if ((background.flags & (1u << (BG_STOP_PX_SHIFT + i))) != 0u) {
        p = (line_length > 1e-6) ? (p * SK_GRADIENT_SCALE / line_length) : 0.0;
    } else if ((background.flags & (1u << (BG_STOP_CALC_SHIFT + i))) != 0u) {
        // The high half is a fraction of the line, the low half is pixels.
        uint bits = asuint(p);
        float px = f16tof32(bits) * SK_GRADIENT_SCALE;
        p = f16tof32(bits >> 16) + ((line_length > 1e-6) ? (px / line_length) : 0.0);
    }
    return p;
}

float4 gradient_ramp(uint paint_id, Background background, float t, float line_length) {
    uint n = min(background.stop_count, GRADIENT_STOPS);
    if (n == 0u) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float first = gradient_stop_position(paint_id, background, 0u, line_length);
    if ((background.flags & BG_REPEATING) != 0u) {
        float last = gradient_stop_position(paint_id, background, n - 1u, line_length);
        float span = last - first;
        if (span > 1e-6) {
            t = first + frac((t - first) / span) * span;
        }
    }

    uint low = 0u;
    uint high = min(1u, n - 1u);
    float prev = first;
    float local = 0.0;
    if ((background.flags & BG_HINTS) != 0u) {
        uint start = 0u;

        for (uint j = 1u; j < GRADIENT_STOPS; j++) {
            if (j >= n) { break; }
            if (load_gradient_stop(paint_id, background, j).color.h < -1.5e20) { continue; }
            float end_pos = gradient_stop_position(paint_id, background, j, line_length);
            low = start;
            high = j;
            local = 0.0;
            if (t + 1e-6 >= end_pos) {
                local = 1.0;
            } else if (t > prev) {
                local = (t - prev) / (end_pos - prev);
                if (j > start + 1u) {
                    float hint = (gradient_stop_position(paint_id, background, j - 1u, line_length) - prev) / (end_pos - prev);
                    if (hint <= 0.0) { local = 1.0; }
                    else if (hint >= 1.0) { local = 0.0; }
                    else { local = pow(local, -1.0 / log2(hint)); }
                }
            }
            if (t + 1e-6 < end_pos) { break; }
            start = j;
            prev = end_pos;
        }
    } else {
        for (uint i = 1u; i < GRADIENT_STOPS; i++) {
            if (i >= n | t + 1e-6 < prev) { break; }
            float pos = gradient_stop_position(paint_id, background, i, line_length);
            low = i - 1u;
            high = i;
            local = 1.0;
            if (pos > prev + 1e-6) { local = saturate((t - prev) / (pos - prev)); }
            prev = pos;
        }
    }
    float4 color = css_pair(gradient_stop_color(paint_id, background, low), gradient_stop_color(paint_id, background, high),
        local, background.color_space, (background.flags >> BG_HUE_SHIFT) & 3u);
    if (background.color_space == 1u) {
        return oklab_to_srgb(color);
    }
    return color;
}

float4 gradient_dither(float4 color, float2 position) {
    if (color.a <= 0.0) {
        return color;
    }
    float2 seed = position * 0.6180339887;
    float r1 = frac(sin(dot(seed, float2(12.9898, 78.233))) * 43758.5453);
    float r2 = frac(sin(dot(seed, float2(39.3460, 11.135))) * 24634.6345);
    float tri = r1 + r2 - 1.0;
    color.rgb += tri * 2.0 / 255.0;
    color.a   += tri * 3.0 / 255.0;
    return color;
}

// In CSS, both corners adjacent to the named corner lie on the 50% line.
float gradient_corner_angle(uint corner, float2 size) {
    float a = degrees(atan2(size.y, size.x));
    if (corner == 0u) return a;
    if (corner == 1u) return 180.0 - a;
    if (corner == 2u) return 180.0 + a;
    return 360.0 - a;
}

float2 gradient_center(Background background, Bounds box) {
    float2 c = float2(background.params[0], background.params[1]);
    return box.origin + (((background.flags & BG_CENTER_PX) != 0u) ? c : (c * box.size));
}

float2 radial_radii(Background background, float2 center, Bounds bounds) {
    if (background.params[2] >= 0.0) {
        float2 r = float2(background.params[2], background.params[3]);
        return ((background.flags & BG_RADIUS_PX) != 0u) ? r : (r * bounds.size);
    }
    uint keyword = (uint)(-background.params[2] + 0.5);
    bool ellipse = background.params[3] > 0.5;
    float2 to_start = abs(center - bounds.origin);
    float2 to_end = abs(bounds.origin + bounds.size - center);
    float2 nearest = min(to_start, to_end);
    float2 farthest = max(to_start, to_end);

    if (keyword == 1u) {
        return ellipse ? nearest : min(nearest.x, nearest.y).xx;
    }
    if (keyword == 2u) {
        return ellipse ? farthest : max(farthest.x, farthest.y).xx;
    }

    float2 corner = (keyword == 3u) ? nearest : farthest;
    if (!ellipse) {
        return length(corner).xx;
    }
    float2 sides = max((keyword == 3u) ? nearest : farthest, 1e-6);
    float scale = sqrt(dot(corner / sides, corner / sides));
    return sides * scale;
}

float4 gradient_color(uint paint_id,
                      Background background,
                      float2 position,
                      Bounds bounds,
                      float4 solid_color) {
    Bounds box = bounds;
    if ((background.flags & BG_TILED) != 0u) {
        float2 tile_size = float2(background.tile[0], background.tile[1]);
        if ((background.flags & BG_TILE_W_FRACTION) != 0u) tile_size.x *= bounds.size.x;
        if ((background.flags & BG_TILE_H_FRACTION) != 0u) tile_size.y *= bounds.size.y;
        tile_size = max(tile_size, 1e-3);
        float2 tile_offset = float2(background.tile[2], background.tile[3]);

        if ((background.flags & BG_TILE_X_FRACTION) != 0u)
            tile_offset.x *= (bounds.size.x - tile_size.x);
        if ((background.flags & BG_TILE_Y_FRACTION) != 0u)
            tile_offset.y *= (bounds.size.y - tile_size.y);
        float2 relative = position - bounds.origin - tile_offset;

        if (((background.flags & BG_NO_REPEAT_X) != 0u &
             (relative.x < 0.0 | relative.x >= tile_size.x)) |
            ((background.flags & BG_NO_REPEAT_Y) != 0u &
             (relative.y < 0.0 | relative.y >= tile_size.y))) {
            return float4(0.0, 0.0, 0.0, 0.0);
        }

        position = bounds.origin + (relative - tile_size * floor(relative / tile_size));
        box.size = tile_size;
    }

    float t;
    float line_length;
    switch (background.tag) {
        default:
            return solid_color;
        case 1: {
            float gradient_angle = background.gradient_angle_or_pattern_height;
            if ((background.flags & BG_CORNER) != 0u) {
                gradient_angle = gradient_corner_angle((uint)gradient_angle, box.size);
            }

            float radians = fmod(gradient_angle, 360.0) * (M_PI_F / 180.0);
            float2 direction = float2(sin(radians), -cos(radians));

            line_length = abs(box.size.x * sin(radians)) + abs(box.size.y * cos(radians));
            float2 center = box.origin + box.size * 0.5;
            t = dot(position - center, direction) / max(line_length, 1e-6) + 0.5;
            break;
        }
        case 4: {
            float2 center = gradient_center(background, box);
            float2 radii = max(radial_radii(background, center, box), 1e-6);

            t = length((position - center) / radii);
            line_length = max(radii.x, radii.y);
            break;
        }
        case 5: {
            float2 center = gradient_center(background, box);
            float2 spoke = position - center;

            float angle = atan2(spoke.x, -spoke.y);
            float from = background.gradient_angle_or_pattern_height * (M_PI_F / 180.0);

            t = frac((angle - from) / (2.0 * M_PI_F) + 1.0);
            line_length = 1.0;
            break;
        }
        case 2: {
            float gradient_angle_or_pattern_height = background.gradient_angle_or_pattern_height;
            float pattern_width = (gradient_angle_or_pattern_height / 65535.0f) / 255.0f;
            float pattern_interval = fmod(gradient_angle_or_pattern_height, 65535.0f) / 255.0f;
            float pattern_height = pattern_width + pattern_interval;
            float stripe_angle = M_PI_F / 4.0;
            float pattern_period = pattern_height * sin(stripe_angle);

            float2 relative_position = position - bounds.origin;
            float rotated_x = dot(relative_position, float2(cos(stripe_angle), sin(stripe_angle)));
            float pattern = fmod(rotated_x, pattern_period);
            float distance = min(pattern, pattern_period - pattern) - pattern_period * (pattern_width / pattern_height) * 0.5;
            solid_color.a *= saturate(0.5 - distance);
            return solid_color;
        }
        case 3: {
            float size = background.gradient_angle_or_pattern_height;
            float2 relative_position = position - bounds.origin;

            float x_index = floor(relative_position.x / size);
            float y_index = floor(relative_position.y / size);
            float should_be_colored = fmod(x_index + y_index, 2.0);

            solid_color.a *= saturate(should_be_colored);
            return solid_color;
        }
    }

    return gradient_dither(gradient_ramp(paint_id, background, t, line_length), position);
}
