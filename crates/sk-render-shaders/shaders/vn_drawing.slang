#include "common.slang"
#include "quad_shape.slang"
#include "shadow_shape.slang"
#include "underline_shape.slang"

// A picture kept on the GPU. An instance draws up to 16 item slots of 32 bytes as quads, so one
// draw keeps the order the items were written in.

#if defined(SK_D3D12)
StructuredBuffer<VnDrawPart> parts : register(t12);
StructuredBuffer<VnDrawGlyph> glyphs : register(t10);
StructuredBuffer<VnDrawChunk> chunks : register(t11);
StructuredBuffer<VnDrawView> views : register(t9);
Texture2D<float4> glyph_texture : register(t0);
Texture2D<float4> image0 : register(t2);
Texture2D<float4> image1 : register(t7);
Texture2D<float4> image2 : register(t8);
Texture2D<float4> image3 : register(t13);
SamplerState drawing_sampler : register(s1);
#define SK_GAMMA globals
#elif defined(SK_METAL)
[[vk::binding(1, 0)]] StructuredBuffer<VnDrawPart> parts : register(t1);
[[vk::binding(2, 0)]] StructuredBuffer<VnDrawGlyph> glyphs : register(t2);
[[vk::binding(4, 0)]] StructuredBuffer<VnDrawChunk> chunks : register(t4);
[[vk::binding(5, 0)]] StructuredBuffer<VnDrawView> views : register(t5);
[[vk::binding(6, 0)]] Texture2D<float4> glyph_texture : register(t6);
[[vk::binding(7, 0)]] Texture2D<float4> image0 : register(t7);
[[vk::binding(8, 0)]] Texture2D<float4> image1 : register(t8);
[[vk::binding(9, 0)]] Texture2D<float4> image2 : register(t9);
[[vk::binding(10, 0)]] Texture2D<float4> image3 : register(t10);
#else
// The other records follow the items in their buffer, from these rows on: a GPU of the Vulkan
// baseline may have no more than one storage buffer for a stage.
struct DrawViews { VnDrawView view[64]; uint4 rows; };
[[vk::binding(1, 1)]] ConstantBuffer<DrawViews> views;
[[vk::binding(0, 2)]] Texture2D<float4> glyph_texture;
[[vk::binding(1, 2)]] SamplerState drawing_sampler;
[[vk::binding(2, 2)]] Texture2D<float4> image0;
[[vk::binding(3, 2)]] Texture2D<float4> image1;
[[vk::binding(4, 2)]] Texture2D<float4> image2;
[[vk::binding(5, 2)]] Texture2D<float4> image3;
[[vk::binding(1, 0)]] ConstantBuffer<GammaParams> glyph_gamma;
#define SK_GAMMA glyph_gamma
#endif

#if !defined(SK_METAL)
#include "glyph.slang"
#endif

#define ITEM_GLYPH 1u
#define ITEM_BOX 2u
// The second slot of the item before it.
#define ITEM_TAIL 3u
#define ITEM_SHADOW 4u
#define ITEM_LINE 5u
#define ITEM_WIRE 6u
// The page's own record, kept beside the items.
#define ITEM_QUAD 7u
#define ITEM_WIDE_SHADOW 8u
#define ITEM_UNDERLINE 9u
#define ITEM_IMAGE 10u
// An image with its halves, in a page of its element's.
#define ITEM_PICTURE 11u

#define PICTURE_NEAREST 0x100u

#define VIEW_AT_REST 1u
#define VIEW_TURNED 2u
#define VIEW_FLOORS_PHASES 4u

#define SCOPE_CLIPPED 1u
#define SCOPE_PINNED 2u

#define GLYPH_EXACT 0x80000u
#define GLYPH_COLOR 0x100000u

#define BOX_CENTERED 0x1000u

#define END_JOINED 1u
#define START_JOINED 2u

struct ItemVarying {
    float4 position : SV_Position;
    // Slot, kind, view, scope.
    nointerpolation uint4 item : TEXCOORD0;
    // Where the item's coordinates start on the device, and their scale.
    nointerpolation float4 place : TEXCOORD1;
    float2 local : TEXCOORD2;
    nointerpolation float opacity : TEXCOORD3;
    nointerpolation float4 color : TEXCOORD4;
    nointerpolation float4 a : TEXCOORD5;
    nointerpolation float4 b : TEXCOORD6;
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD7;
#endif
};

VnDrawView load_view(uint index) {
#if defined(SK_WGPU)
    return views.view[index];
#else
    return views[index];
#endif
}

#if defined(SK_WGPU)
VnDrawPart load_part(uint index) {
    uint4 row = items[views.rows.x + index];
    VnDrawPart part = { asfloat(row.xy), asfloat(row.z), row.w };
    return part;
}
VnDrawGlyph load_glyph(uint index) {
    uint4 row = items[views.rows.y + index];
    VnDrawGlyph glyph = { row.x, row.y, row.z, row.w };
    return glyph;
}
VnDrawChunk load_chunk(uint index) {
    uint4 row = items[views.rows.z + (index >> 1u)];
    uint2 pair = (index & 1u) != 0u ? row.zw : row.xy;
    VnDrawChunk chunk = { pair.x, pair.y };
    return chunk;
}
#else
VnDrawPart load_part(uint index) { return parts[index]; }
VnDrawGlyph load_glyph(uint index) { return glyphs[index]; }
VnDrawChunk load_chunk(uint index) { return chunks[index]; }
#endif

float2 unpack_pair(uint v) { return float2(f16tof32(v & 0xffffu), f16tof32(v >> 16)); }
float4 unpack_color(uint2 v) { return float4(unpack_pair(v.x), unpack_pair(v.y)); }
float2 signed_pair(uint v) { return float2(float(int(v << 16) >> 16), float(int(v) >> 16)); }
float2 unsigned_pair(uint v) { return float2(float(v & 0xffffu), float(v >> 16)); }

Corners corner_values(uint bits, float radius) {
    Corners r = {
        (bits & 1u) != 0u ? radius : 0.0, (bits & 2u) != 0u ? radius : 0.0,
        (bits & 4u) != 0u ? radius : 0.0, (bits & 8u) != 0u ? radius : 0.0
    };
    return r;
}

Edges side_values(uint bits, float width) {
    Edges e = {
        (bits & 1u) != 0u ? width : 0.0, (bits & 2u) != 0u ? width : 0.0,
        (bits & 4u) != 0u ? width : 0.0, (bits & 8u) != 0u ? width : 0.0
    };
    return e;
}

float2 round_half_down(float2 v) { return ceil(v - 0.5); }

// At rest an edge sits on a whole pixel, as the page's do.
Bounds place_box(float4 rect, float4 place, bool at_rest) {
    Bounds b;
    b.origin = place.xy + rect.xy * place.zw;
    b.size = rect.zw * place.zw;
    if (at_rest) {
        float2 end = round_half_down(b.origin + b.size);
        b.origin = round_half_down(b.origin);
        b.size = max(end - b.origin, 0.0);
    }
    return b;
}

Bounds cover_box(float4 rect, float4 place, bool at_rest) {
    Bounds b;
    b.origin = place.xy + rect.xy * place.zw;
    b.size = rect.zw * place.zw;
    if (at_rest) {
        bool empty = any(b.size <= 0.0);
        float2 end = ceil(b.origin + b.size - 0.001);
        b.origin = floor(b.origin + 0.001);
        b.size = empty ? float2(0.0) : max(end - b.origin, 0.0);
    }
    return b;
}

// A negative width is in pixels of the screen, whatever the zoom.
float stroke_width(float width, float size, float unit, bool at_rest) {
    float w = width < 0.0 ? -width * unit : width * size;
    return at_rest & w > 0.0 ? max(1.0, ceil(w - 0.5)) : w;
}

float4 as_rect(Bounds b) { return float4(b.origin, b.size); }

TransformationMatrix place_transform(TransformationMatrix t, float4 place) {
    float2 origin = place.xy;
    t.translation = t.translation * place.zw + origin
        - float2(dot(t.rotation_scale[0], origin), dot(t.rotation_scale[1], origin));
    return t;
}

// The insets of a corner's shape are quarters of a pixel in the upper 20 bits of its word.
uint4 scale_shape_words(uint4 w, float s) {
    uint4 x = uint4(min(float4((w >> 12u) & 0x3ffu) * s + 0.5, 1023.0));
    uint4 y = uint4(min(float4(w >> 22u) * s + 0.5, 1023.0));
    return (w & 0xfffu) | (x << 12u) | (y << 22u);
}

CornerShapes scale_shapes(CornerShapes c, float s) {
    uint4 w = scale_shape_words(uint4(c.top_left, c.top_right, c.bottom_right, c.bottom_left), s);
    CornerShapes o = { w.x, w.y, w.z, w.w };
    return o;
}

Corners scale_corners(Corners r, float s) {
    Corners o = { r.top_left * s, r.top_right * s, r.bottom_right * s, r.bottom_left * s };
    return o;
}

// `Background::scale_lengths`. The stops stay in the buffer; `gradient_scale` is theirs.
Background scale_background(Background b, float s) {
    gradient_scale = s;
    if ((b.flags & BG_TILED) != 0u) {
        if ((b.flags & BG_TILE_W_FRACTION) == 0u) b.tile[0] *= s;
        if ((b.flags & BG_TILE_H_FRACTION) == 0u) b.tile[1] *= s;
        if ((b.flags & BG_TILE_X_FRACTION) == 0u) b.tile[2] *= s;
        if ((b.flags & BG_TILE_Y_FRACTION) == 0u) b.tile[3] *= s;
    }
    if ((b.flags & BG_CENTER_PX) != 0u) {
        b.params[0] *= s;
        b.params[1] *= s;
    }
    if ((b.flags & BG_RADIUS_PX) != 0u) {
        b.params[2] *= s;
        b.params[3] *= s;
    }
    return b;
}

float2 cubic(float2 p0, float2 p1, float2 p2, float2 p3, float t) {
    float u = 1.0 - t;
    return u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
}

float2 cubic_slope(float2 p0, float2 p1, float2 p2, float2 p3, float t) {
    float u = 1.0 - t;
    return 3.0 * (u * u * (p1 - p0) + 2.0 * u * t * (p2 - p1) + t * t * (p3 - p2));
}

struct Wire {
    float2 p0;
    float2 p1;
    float2 p2;
    float2 p3;
    float2 before;
    float2 after;
    float width;
    uint segments;
    uint ends;
};

Wire load_wire(uint slot, float4 place) {
    uint4 a = items[slot * 2u];
    uint4 b = items[slot * 2u + 1u];
    uint4 c = items[slot * 2u + 2u];
    uint4 d = items[slot * 2u + 3u];
    Wire w;
    w.width = asfloat(a.y);
    w.p0 = place.xy + asfloat(a.zw) * place.zw;
    w.p3 = place.xy + asfloat(b.xy) * place.zw;
    w.p1 = place.xy + asfloat(c.yz) * place.zw;
    w.p2 = place.xy + asfloat(uint2(c.w, d.x)) * place.zw;
    w.before = unpack_pair(d.y) * place.zw;
    w.after = unpack_pair(d.z) * place.zw;
    w.segments = (d.w >> 24u) & 15u;
    w.ends = d.w >> 28u;
    return w;
}

float2 direction_of(float2 v, float2 fallback) {
    float l = length(v);
    return l > 1e-5 ? v / l : fallback;
}

float2 end_tangent(float2 near, float2 mid, float2 far, float2 fallback) {
    float2 a = near;
    if (dot(a, a) < 1e-6) a = mid;
    if (dot(a, a) < 1e-6) a = far;
    return direction_of(a, fallback);
}

// How much of a stroke's end is on this side of it. Strokes joined there meet at the line that
// halves the angle, and exactly one of them owns a pixel. Pixel centres often lie on that line,
// where rounding would give one to both, so the border is a hair off it.
#define SEAM 0.0031
float end_coverage(float2 from_end, float2 inward, float2 neighbour, bool joined) {
    if (!joined) return saturate(dot(from_end, inward) + 0.5);
    float2 half_way = inward + direction_of(neighbour, inward);
    if (dot(half_way, half_way) < 1e-6) half_way = inward;
    float side = dot(from_end, half_way);
    return side >= SEAM ? 1.0 : 0.0;
}

[shader("vertex")]
ItemVarying vn_drawing_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    ItemVarying output = (ItemVarying)0;
#if defined(SK_SOFT_CLIP)
    output.clip_distance = float4(1.0);
#else
    clip_distance = float4(1.0);
#endif
    // All four corners in one place outside the picture: nothing is rasterized.
    output.position = float4(-2.0, -2.0, 0.0, 1.0);

    VnDrawChunk chunk = load_chunk(instance_index(indices));
    uint at = indices.vertex_id >> 2u;
    if (at >= chunk.count) return output;
    uint slot = chunk.start + at;
    uint4 head = items[slot * 2u];
    uint kind = head.x & 15u;
    if (kind == 0u | kind == ITEM_TAIL) return output;
    VnDrawPart part = load_part(head.x >> 8u);
    if (part.opacity <= 0.0) return output;

    uint4 rest = items[slot * 2u + 1u];
    uint segment = (head.x >> 4u) & 15u;
    uint scope = head.z;
    if (kind == ITEM_GLYPH) {
        scope = rest.y & 0xffffffu;
    } else if (kind == ITEM_WIRE) {
        slot -= segment;
        scope = items[slot * 2u + 3u].w & 0xffffffu;
    } else if (kind <= ITEM_LINE) {
        scope = items[slot * 2u + 2u].x >> 8u;
    }

    VnDrawView view = load_view(part.view);
    bool at_rest = (view.flags.x & VIEW_AT_REST) != 0u;
    bool turned = (view.flags.x & VIEW_TURNED) != 0u;
    float unit = view.shift.w;
    float4 place = float4(view.place.zw + part.offset * view.place.xy, view.place.xy);
    uint made_for = view.flags.y;
    if (scope != 0u) {
        uint4 limits = items[scope * 2u + 3u];
        uint flags = items[scope * 2u + 4u].x;
        float zoom = min(place.z, place.w) / unit;
        if (zoom < asfloat(limits.z) | zoom > asfloat(limits.w)) return output;
        if ((flags & SCOPE_PINNED) != 0u) {
            place = float4(place.xy + asfloat(limits.xy) * place.zw, unit, unit);
            made_for = view.flags.z;
        }
    }
    float size = min(place.z, place.w);

    float4 rect = asfloat(uint4(head.zw, rest.xy));
    float2 corner = unit_vertex(indices.vertex_id & 3u);
    output.item = uint4(slot, kind, part.view, scope);
    output.place = place;
    output.opacity = part.opacity * view.shift.z;
    output.color = unpack_color(rest.zw);

    float2 low = float2(0.0);
    float2 high = float2(0.0);
    float2 position;
    if (kind == ITEM_GLYPH) {
        float2 pen = place.xy + rect.xy * place.zw + float2(rect.z * size, 0.0);
        VnDrawGlyph glyph = load_glyph(head.y);
        float2 tile = unsigned_pair(glyph.size);
        float k = size / f16tof32(glyph.info & 0xffffu);
        // A picture made for nearly this size is off by less than a pixel at its far end.
        float off = abs(k - 1.0);
        bool near = view.flags.w != 0u & off <= f16tof32(view.flags.w) & off * max(tile.x, tile.y) <= 1.0;
        bool exact = (glyph.info & GLYPH_EXACT) != 0u & (near | (at_rest & (glyph.info & 0xffffu) == made_for));
        if (exact) {
            float q = float((glyph.info >> 16u) & 7u);
            bool floors = (view.flags.x & VIEW_FLOORS_PHASES) != 0u;
            float steps = floors ? floor((pen.x + 0.001) * q) : ceil((pen.x - 0.001) * q - 0.5);
            float whole = floor(steps / q);
            glyph = load_glyph(head.y + uint(steps - whole * q + 0.5));
            pen = float2(whole, ceil(pen.y - 0.001 - 0.5));
            tile = unsigned_pair(glyph.size);
            k = 1.0;
        }
        if (tile.x == 0.0) return output;
        float gutter = exact ? 0.0 : 1.0;
        low = pen + (signed_pair(glyph.raster) - gutter) * k;
        high = low + (tile + 2.0 * gutter) * k;
        float2 texel = unsigned_pair(glyph.origin);
        output.local = texel - gutter + corner * (tile + 2.0 * gutter);
        output.a = float4(texel + 0.5, texel + tile - 0.5);
        output.b = float4(float(rest.y >> 30u), (glyph.info & GLYPH_COLOR) != 0u ? tile.x : 0.0, 0.0, 0.0);
        position = lerp(low, high, corner);
    } else if (kind == ITEM_WIRE | kind == ITEM_LINE) {
        float2 along;
        float width;
        if (kind == ITEM_LINE) {
            float2 from = place.xy + rect.xy * place.zw;
            float2 to = place.xy + rect.zw * place.zw;
            low = from;
            high = to;
            along = direction_of(to - from, float2(1.0, 0.0));
            width = asfloat(head.y);
            output.a = float4(from, to);
        } else {
            Wire w = load_wire(slot, place);
            float n = float(w.segments);
            float2 t = float2(float(segment), float(segment + 1u)) / n;
            float2 q0 = cubic(w.p0, w.p1, w.p2, w.p3, t.x);
            float2 q3 = cubic(w.p0, w.p1, w.p2, w.p3, t.y);
            float2 q1 = q0 + cubic_slope(w.p0, w.p1, w.p2, w.p3, t.x) / (3.0 * n);
            float2 q2 = q3 - cubic_slope(w.p0, w.p1, w.p2, w.p3, t.y) / (3.0 * n);
            along = direction_of(q3 - q0, direction_of(q1 - q0, float2(1.0, 0.0)));
            float2 across = float2(-along.y, along.x);
            float2 e1 = float2(dot(q1 - q0, along), dot(q1 - q0, across));
            float2 e2 = float2(dot(q2 - q0, along), dot(q2 - q0, across));
            float2 e3 = float2(dot(q3 - q0, along), 0.0);
            low = min(min(float2(0.0), e1), min(e2, e3));
            high = max(max(float2(0.0), e1), max(e2, e3));
            // A box around the piece, turned with it.
            low = q0 + along * low.x + across * low.y;
            high = q0 + along * high.x + across * high.y;
            width = w.width;
            output.color = unpack_color(items[slot * 2u + 1u].zw);
            output.a = float4(t, float2(0.0));
        }
        float drawn = width < 0.0 ? -width * unit : width * size;
        // Below a pixel a stroke keeps its width and loses strength.
        output.b = float4(0.5 * max(drawn, 1.0), min(drawn, 1.0), 0.0, 0.0);
        float reach = output.b.x + 1.0;
        float2 across = float2(-along.y, along.x);
        float2 from_low = high - low;
        float2 extent = float2(dot(from_low, along), dot(from_low, across));
        position = low + along * lerp(-reach, extent.x + reach, corner.x)
            + across * lerp(-reach, extent.y + reach, corner.y);
        output.local = position;
        low = min(low, high) - extent.x - extent.y - reach;
        high = max(low, high) + extent.x + extent.y + reach;
    } else if (kind == ITEM_BOX) {
        uint4 tail = items[slot * 2u + 2u];
        uint4 more = items[slot * 2u + 3u];
        uint flags = head.y;
        float width = stroke_width(f16tof32(tail.y & 0xffffu), size, unit, at_rest);
        float radius = asfloat(more.z) * size;
        Bounds b;
        if ((flags & BOX_CENTERED) != 0u) {
            b = place_box(rect, place, false);
            b.origin -= 0.5 * width;
            b.size += width;
            if (at_rest) b = place_box(as_rect(b), float4(0.0, 0.0, 1.0, 1.0), true);
            radius += radius > 0.0 ? 0.5 * width : 0.0;
        } else {
            b = place_box(rect, place, at_rest);
        }
        bool plain = (flags & 0xffu) == 0u;
        bool off_grid = turned | (!at_rest & any(frac(as_rect(b)) != 0.0));
        float grow = plain & !off_grid ? 0.0 : 1.0;
        low = b.origin - grow;
        high = b.origin + b.size + grow;
        output.a = as_rect(b);
        output.b = float4(radius, width, off_grid ? 1.0 : 0.0, 0.0);
        position = lerp(low, high, corner);
        output.local = position;
    } else if (kind == ITEM_SHADOW) {
        uint4 tail = items[slot * 2u + 2u];
        uint4 more = items[slot * 2u + 3u];
        Bounds b = cover_box(rect, place, at_rest);
        float reach = asfloat(tail.y) * size * 3.0 + 1.0;
        low = b.origin - reach;
        high = b.origin + b.size + reach;
        output.a = as_rect(b);
        output.b = as_rect(cover_box(asfloat(uint4(tail.zw, more.xy)), place, at_rest));
        position = lerp(low, high, corner);
        output.local = position;
    } else {
        Bounds b;
        TransformationMatrix transform;
        float grow = 0.0;
        if (kind == ITEM_QUAD) {
            Quad quad = read_quad(head.y);
            b = place_box(as_rect(quad.bounds), place, at_rest);
            transform = quad.transformation;
            bool on_grid = !turned & !is_off_grid(transform) & (at_rest | all(frac(as_rect(b)) == 0.0));
            grow = is_plain_rect(quad) & on_grid ? 0.0 : 1.0;
            output.color = hsla_to_rgba(quad.background.solid);
        } else if (kind == ITEM_WIDE_SHADOW) {
            Shadow shadow = read_shadow(head.y);
            b = cover_box(as_rect(shadow.shape_bounds), place, at_rest);
            transform = shadow.transformation;
            grow = shadow.blur_radius * size * 3.0 + 1.0;
            output.color = hsla_to_rgba(shadow.color);
        } else if (kind == ITEM_UNDERLINE) {
            Underline u = read_underline(head.y);
            b = place_box(as_rect(u.bounds), place, at_rest);
            float thickness = stroke_width(u.thickness, size, unit, at_rest);
            b.size = float2(stroke_width(u.bounds.size.x, place.z, unit, at_rest),
                thickness * round(u.bounds.size.y / u.thickness));
            transform = u.transformation;
            output.color = hsla_to_rgba(u.color);
        } else if (kind == ITEM_PICTURE) {
            uint row = head.y >> 2u;
            uint levels = items[row + 2u].z & 15u;
            if (levels == 0u) return output;
            b = place_box(asfloat(items[row]), place, at_rest);
            float2 density = asfloat(items[row + 1u]).zw / max(b.size, 1e-6);
            float smaller = max(density.x, density.y);
            output.color = float4(smaller, clamp(log2(smaller), 0.0, float(levels - 1u)), 0.0, 0.0);
            transform.rotation_scale[0] = float2(1.0, 0.0);
            transform.rotation_scale[1] = float2(0.0, 1.0);
            transform.translation = float2(0.0);
            grow = turned | (!at_rest & any(frac(as_rect(b)) != 0.0)) ? 1.0 : 0.0;
        } else {
            PolychromeSprite sprite = read_polychrome_sprite(head.y);
            b = place_box(as_rect(sprite.bounds), place, at_rest);
            transform = sprite.transformation;
        }
        output.a = as_rect(b);
        low = b.origin - grow;
        high = b.origin + b.size + grow;
        output.local = lerp(low, high, corner);
        transform = place_transform(transform, place);
        position = transform_position(output.local, transform);
        if (is_off_grid(transform)) {
            low = view.clip.xy;
            high = view.clip.xy + view.clip.zw;
        }
    }

    if (turned) {
        position = float2(dot(view.turn.xy, position), dot(view.turn.zw, position)) + view.shift.xy;
    } else if (any(high < view.clip.xy) | any(low > view.clip.xy + view.clip.zw)) {
        return output;
    }
    output.position = device_position(position);
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, view.clip.xy, view.clip.zw);
#else
    clip_distance = clip_distances(position, view.clip.xy, view.clip.zw);
#endif
    return output;
}

float4 sample_drawing(Texture2D<float4> source, float2 texel) {
    uint width, height;
    source.GetDimensions(width, height);
    float2 uv = texel / float2(width, height);
#if defined(SK_METAL)
    return sample_linear(source, uv);
#else
    return source.SampleLevel(drawing_sampler, uv, 0.0);
#endif
}

float4 sample_image(uint page, float2 texel, bool aligned) {
    if (aligned) {
        int3 at = int3(int2(floor(texel)), 0);
        if (page == 0u) return image0.Load(at);
        if (page == 1u) return image1.Load(at);
        if (page == 2u) return image2.Load(at);
        return image3.Load(at);
    }
    if (page == 0u) return sample_drawing(image0, texel);
    if (page == 1u) return sample_drawing(image1, texel);
    if (page == 2u) return sample_drawing(image2, texel);
    return sample_drawing(image3, texel);
}

float4 sample_level(Texture2D<float4> source, float2 texel, uint level, float k) {
    uint width, height;
    source.GetDimensions(width, height);
    float2 uv = texel / (float2(width, height) * k);
#if defined(SK_METAL)
    return sample_linear_level(source, uv, float(level));
#else
    return source.SampleLevel(drawing_sampler, uv, float(level));
#endif
}

// A texel of a level of the picture that starts at `origin`, kept between `low` and `high` texels of
// its full size.
float4 sample_picture(uint page, float2 origin, float2 texel, float2 low, float2 high, uint level) {
    float k = 1.0 / float(1u << level);
    float2 from = low * k + 0.5;
    float2 at = origin * k + clamp(texel * k, from, max(high * k - 0.5, from));
    if (page == 0u) return sample_level(image0, at, level, k);
    if (page == 1u) return sample_level(image1, at, level, k);
    if (page == 2u) return sample_level(image2, at, level, k);
    return sample_level(image3, at, level, k);
}

// `smaller` and `level` come from the vertex stage: a GPU may sample four pixels with the level of
// the first, and one outside the picture reads nothing from `items`.
float4 picture_color(uint page, uint row, float2 along, float2 size, bool at_rest, float smaller, float level) {
    float4 source = asfloat(items[row + 1u]);
    uint4 tile = items[row + 2u];
    float2 origin = unsigned_pair(tile.x);
    float2 low = clamp(source.xy, 0.0, unsigned_pair(tile.y));
    float2 high = clamp(source.xy + source.zw, 0.0, unsigned_pair(tile.y));
    float2 texel = source.xy + along * source.zw;
    float2 density = source.zw / max(size, 1e-6);
    float4 color;
    if (smaller <= 1.0 & ((tile.z & PICTURE_NEAREST) != 0u | (at_rest & all(density == 1.0) & all(frac(source.xy) == 0.0)))) {
        color = sample_image(page, origin + clamp(floor(texel), floor(low), max(ceil(high) - 1.0, floor(low))) + 0.5, true);
    } else {
        uint whole = uint(level);
        color = sample_picture(page, origin, texel, low, high, whole);
        float rest = level - float(whole);
        if (rest > 0.0) color = lerp(color, sample_picture(page, origin, texel, low, high, whole + 1u), rest);
    }
    // The pixels are premultiplied, so that clear ones lend no colour to their neighbours.
    return float4(color.rgb / max(color.a, 1.0 / 512.0), color.a * asfloat(tile.w));
}

float4 glyph_color(ItemVarying input) {
    float2 texel = clamp(input.local, input.a.xy, input.a.zw);
    float2 fade = saturate(1.0 - abs(input.local - texel));
    float strength = fade.x * fade.y;
    float plane = input.b.y;
    float first = sample_drawing(glyph_texture, texel).r;
    if (plane > 0.0) {
        float green = sample_drawing(glyph_texture, texel + float2(plane, 0.0)).r;
        float blue = sample_drawing(glyph_texture, texel + float2(plane * 2.0, 0.0)).r;
        float alpha = sample_drawing(glyph_texture, texel + float2(plane * 3.0, 0.0)).r;
        return float4(first, green, blue, alpha * input.color.a * strength);
    }
    float coverage = first * strength;
#if !defined(SK_METAL)
    uint mode = uint(input.b.x);
    if (mode != 1u) coverage = correct_glyph(float3(coverage), input.color.rgb, mode).r;
#endif
    return float4(input.color.rgb, input.color.a * coverage);
}

float line_coverage(ItemVarying input, uint ends, float2 before, float2 after) {
    float2 along = input.a.zw - input.a.xy;
    float2 from = input.local - input.a.xy;
    float2 inward = direction_of(along, float2(1.0, 0.0));
    float t = saturate(dot(from, along) / max(dot(along, along), 1e-6));
    return saturate(input.b.x + 0.5 - length(from - along * t))
        * end_coverage(from, inward, before, (ends & START_JOINED) != 0u)
        * (1.0 - end_coverage(input.local - input.a.zw, inward, after, (ends & END_JOINED) != 0u));
}

float wire_coverage(ItemVarying input) {
    Wire w = load_wire(input.item.x, input.place);
    float2 range = input.a.xy;
    float2 from = cubic(w.p0, w.p1, w.p2, w.p3, range.x);
    float2 chord = cubic(w.p0, w.p1, w.p2, w.p3, range.y) - from;
    float t = lerp(range.x, range.y, saturate(dot(input.local - from, chord) / max(dot(chord, chord), 1e-6)));
    for (uint i = 0u; i < 4u; i++) {
        float2 off = input.local - cubic(w.p0, w.p1, w.p2, w.p3, t);
        float2 slope = cubic_slope(w.p0, w.p1, w.p2, w.p3, t);
        t = clamp(t + dot(off, slope) / max(dot(slope, slope), 1e-6), 0.0, 1.0);
    }
    // The pieces share the pixels between them by where the nearest point lies.
    float seam = t - SEAM / max(length(cubic_slope(w.p0, w.p1, w.p2, w.p3, t)), 1.0);
    if ((seam < range.x & range.x > 0.0) | (seam >= range.y & range.y < 1.0)) return 0.0;
    float coverage = saturate(input.b.x + 0.5 - distance(input.local, cubic(w.p0, w.p1, w.p2, w.p3, t)));
    if (range.x == 0.0) {
        float2 inward = end_tangent(w.p1 - w.p0, w.p2 - w.p0, w.p3 - w.p0, float2(1.0, 0.0));
        coverage *= end_coverage(input.local - w.p0, inward, w.before, (w.ends & START_JOINED) != 0u);
    }
    if (range.y == 1.0) {
        float2 inward = end_tangent(w.p3 - w.p2, w.p3 - w.p1, w.p3 - w.p0, float2(1.0, 0.0));
        coverage *= 1.0 - end_coverage(input.local - w.p3, inward, w.after, (w.ends & END_JOINED) != 0u);
    }
    return coverage;
}

[shader("fragment")]
float4 vn_drawing_fragment(ItemVarying input) : SV_Target {
    float2 local_step = fwidth(input.local);
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) return float4(0.0);
#endif
    uint slot = input.item.x;
    uint kind = input.item.y;
    uint scope = input.item.w;
    VnDrawView view = load_view(input.item.z);
    bool at_rest = (view.flags.x & VIEW_AT_REST) != 0u;
    float unit = view.shift.w;
    float4 place = input.place;
    float size = min(place.z, place.w);

    float2 at = input.position.xy;
    if ((view.flags.x & VIEW_TURNED) != 0u) {
        float2 from = at - view.shift.xy;
        float4 t = view.turn;
        float det = t.x * t.w - t.y * t.z;
        if (abs(det) < 1e-9) return float4(0.0);
        at = float2(t.w * from.x - t.y * from.y, t.x * from.y - t.z * from.x) / det;
    }

    float mask = input.opacity
        * flat_mask_coverage(input.position.xy, view.clip, view.clip_radii, view.clip_shapes);
    if (scope != 0u) {
        if ((items[scope * 2u + 4u].x & SCOPE_CLIPPED) != 0u) {
            Bounds clip = cover_box(asfloat(items[scope * 2u]), place, at_rest);
            float2 near = at - clip.origin;
            float2 far = clip.origin + clip.size - at;
            if (min(min(near.x, near.y), min(far.x, far.y)) < 0.0) return float4(0.0);
            mask *= flat_mask_coverage(at, as_rect(clip), asfloat(items[scope * 2u + 1u]) * size,
                scale_shape_words(items[scope * 2u + 2u], size));
        }
    }

    if (kind == ITEM_GLYPH) return blend_color(glyph_color(input), mask);
    // Neighbours that share a joint need the same place for a pixel; interpolation rounds.
    if (kind == ITEM_LINE | kind == ITEM_WIRE) input.local = at;
    if (kind == ITEM_LINE) {
        uint4 head = items[slot * 2u];
        uint4 tail = items[slot * 2u + 2u];
        float coverage = line_coverage(input, (head.x >> 4u) & 15u, unpack_pair(tail.y) * place.zw,
            unpack_pair(tail.z) * place.zw);
        return blend_color(input.color, coverage * input.b.y * mask);
    }
    if (kind == ITEM_WIRE) return blend_color(input.color, wire_coverage(input) * input.b.y * mask);

    uint4 head = items[slot * 2u];
    Bounds b = { input.a.xy, input.a.zw };
    if (kind == ITEM_SHADOW | kind == ITEM_WIDE_SHADOW) {
        Shadow shadow;
        if (kind == ITEM_SHADOW) {
            uint4 tail = items[slot * 2u + 2u];
            uint4 more = items[slot * 2u + 3u];
            shadow = (Shadow)0;
            shadow.blur_radius = asfloat(tail.y) * size;
            shadow.corner_radii = corner_values(head.y & 15u, asfloat(more.z) * size);
            shadow.shape_corner_radii = corner_values(head.y & 15u, asfloat(more.w) * size);
            shadow.inset = head.y >> 4u;
            shadow.element_bounds.origin = input.b.xy;
            shadow.element_bounds.size = input.b.zw;
        } else {
            shadow = read_shadow(head.y);
            shadow.blur_radius *= size;
            shadow.corner_radii = scale_corners(shadow.corner_radii, size);
            shadow.shape_corner_radii = scale_corners(shadow.shape_corner_radii, size);
            shadow.element_bounds = cover_box(as_rect(shadow.element_bounds), place, at_rest);
        }
        shadow.shape_bounds = b;
        PreparedBlurredRoundedRect blur = prepare_blurred_rounded_rect(
            shadow.shape_bounds.size, shadow.shape_corner_radii, shadow.blur_radius);
        return blend_color(input.color, shadow_coverage(shadow, blur, input.local) * mask);
    }
    if (kind == ITEM_UNDERLINE) {
        Underline underline = read_underline(head.y);
        underline.bounds = b;
        underline.thickness = stroke_width(underline.thickness, size, unit, at_rest);
        return blend_color(input.color, underline_coverage(underline, input.local) * mask);
    }
    if (kind == ITEM_IMAGE) {
        AtlasTile tile = read_atlas_tile(head.y + 2u);
        float2 tile_size = float2(tile.bounds.size);
        float2 low = float2(tile.bounds.origin) + 0.5;
        float2 texel = float2(tile.bounds.origin) + (input.local - b.origin) / max(b.size, 1e-6) * tile_size;
        bool aligned = at_rest & all(b.size == tile_size);
        float4 color = sample_image(head.w & 3u, clamp(texel, low, low + tile_size - 1.0), aligned);
        PolychromeSprite sprite = read_polychrome_sprite(head.y);
        color = encode_sampled_texel(color, sprite.pad);
        if (sprite.tint.a > 0.0) {
            float4 tint = hsla_to_rgba(sprite.tint);
            color.rgb = lerp(color.rgb, tint.rgb, tint.a);
        }
        if (sprite.grayscale != 0u) color.rgb = dot(color.rgb, float3(0.2126, 0.7152, 0.0722));
        float distance = shaped_quad_sdf(input.local, b, scale_corners(sprite.corner_radii, size),
            scale_shapes(sprite.corner_shapes, size));
        return blend_color(color, sprite.opacity * saturate(0.5 - distance) * mask);
    }

    if (kind == ITEM_PICTURE) {
        float2 along = (input.local - b.origin) / max(b.size, 1e-6);
        float4 color = picture_color(head.w & 3u, head.y >> 2u, along, b.size, at_rest, input.color.x, input.color.y);
        float2 edge = min(input.local - b.origin, b.origin + b.size - input.local) + 0.5;
        return blend_color(color, saturate(edge.x) * saturate(edge.y) * mask);
    }

    Quad quad;
    float4 background;
    float4 border;
    if (kind == ITEM_BOX) {
        uint4 tail = items[slot * 2u + 2u];
        uint4 more = items[slot * 2u + 3u];
        uint flags = head.y;
        quad = (Quad)0;
        quad.bounds = b;
        quad.corner_radii = corner_values(flags & 15u, input.b.x);
        quad.border_widths = side_values((flags >> 4u) & 15u, input.b.y);
        quad.transformation.rotation_scale[0] = float2(1.0, 0.0);
        quad.transformation.rotation_scale[1] = float2(0.0, 1.0);
        quad.transformation.translation = input.b.z != 0.0 ? float2(0.5) : float2(0.0);
        border = unpack_color(more.xy);
        background = input.color;
        uint space = (flags >> 8u) & 15u;
        if (space != 0u) {
            float radians = f16tof32(tail.y >> 16u) * (M_PI_F / 180.0);
            float2 direction = float2(sin(radians), -cos(radians));
            float line_length = abs(b.size.x * direction.x) + abs(b.size.y * direction.y);
            float t = dot(input.local - (b.origin + b.size * 0.5), direction) / max(line_length, 1e-6) + 0.5;
            float2 stops = unpack_pair(more.w);
            float along = stops.y > stops.x + 1e-6 ? saturate((t - stops.x) / (stops.y - stops.x)) : step(stops.x, t);
            background = gradient_dither(
                css_pair(input.color, unpack_color(tail.zw), along, space == 15u ? 0u : space, 0u), input.local);
        }
    } else {
        quad = read_quad(head.y);
        quad.bounds = b;
        quad.corner_radii = scale_corners(quad.corner_radii, size);
        quad.corner_shapes = scale_shapes(quad.corner_shapes, size);
        quad.border_widths.top = stroke_width(quad.border_widths.top, size, unit, at_rest);
        quad.border_widths.right = stroke_width(quad.border_widths.right, size, unit, at_rest);
        quad.border_widths.bottom = stroke_width(quad.border_widths.bottom, size, unit, at_rest);
        quad.border_widths.left = stroke_width(quad.border_widths.left, size, unit, at_rest);
        if ((view.flags.x & VIEW_TURNED) != 0u | (!at_rest & any(frac(input.a) != 0.0))) {
            quad.transformation.translation += 0.5;
        }
        border = hsla_to_rgba(quad.border_color);
        background = gradient_color(0u, scale_background(quad.background, size), input.local, b, input.color);
    }
    return blend_color(quad_shape_color(quad, background, border, input.local, local_step), mask);
}
