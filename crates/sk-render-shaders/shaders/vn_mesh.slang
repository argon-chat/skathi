#include "common.slang"
#include "quad_shape.slang"

#define MESH_LEFT     1u
#define MESH_TOP      2u
#define MESH_RIGHT    4u
#define MESH_BOTTOM   8u
#define MESH_TILED    16u

#if defined(SK_STRUCTURED_INSTANCES)
#if defined(SK_D3D12)
StructuredBuffer<VnMesh> meshes : register(t1);
StructuredBuffer<VnMeshPoint> mesh_points : register(t11);
#else
[[vk::binding(0, 0)]] StructuredBuffer<VnMesh> meshes : register(t0);
[[vk::binding(1, 0)]] StructuredBuffer<VnMeshPoint> mesh_points : register(t1);
#endif

VnMesh load_vn_mesh(uint index) { return meshes[index]; }
VnMeshPoint load_vn_mesh_point(uint index) { return mesh_points[index]; }
#endif

struct MeshVarying {
    float4 position : SV_Position;
    nointerpolation uint mesh_id : TEXCOORD0;
    nointerpolation uint2 cell : TEXCOORD1;
    nointerpolation float2 tile_origin : TEXCOORD2;
    float2 local_position : TEXCOORD3;
    float2 uv : TEXCOORD4;
#if defined(SK_SOFT_CLIP)
    float4 clip_distance : TEXCOORD5;
#endif
};

// Weights of the two ends' values and tangents. Exact at 0 and 1, so cells share their edges.
float4 hermite(float t) {
    float t2 = t * t;
    float t3 = t2 * t;
    float rise = 3.0 * t2 - 2.0 * t3;
    return float4(1.0 - rise, rise, t3 - 2.0 * t2 + t, t3 - t2);
}

struct MeshCell {
    VnMeshPoint a;
    VnMeshPoint b;
    VnMeshPoint c;
    VnMeshPoint d;
};

MeshCell load_mesh_cell(VnMesh mesh, uint2 cell) {
    uint start = mesh.point_start + cell.y * mesh.columns + cell.x;
    MeshCell value;
    value.a = load_vn_mesh_point(start);
    value.b = load_vn_mesh_point(start + 1u);
    value.c = load_vn_mesh_point(start + mesh.columns);
    value.d = load_vn_mesh_point(start + mesh.columns + 1u);
    return value;
}

float2 mesh_position(MeshCell cell, float2 uv) {
    float4 u = hermite(uv.x);
    float4 v = hermite(uv.y);
    return v.x * (u.x * cell.a.position + u.y * cell.b.position + u.z * cell.a.du + u.w * cell.b.du)
        + v.y * (u.x * cell.c.position + u.y * cell.d.position + u.z * cell.c.du + u.w * cell.d.du)
        + v.z * (u.x * cell.a.dv + u.y * cell.b.dv)
        + v.w * (u.x * cell.c.dv + u.y * cell.d.dv);
}

float4 mesh_color(MeshCell cell, float2 uv) {
    float4 u = hermite(uv.x);
    float4 v = hermite(uv.y);
    return v.x * (u.x * cell.a.color + u.y * cell.b.color + u.z * cell.a.color_du + u.w * cell.b.color_du)
        + v.y * (u.x * cell.c.color + u.y * cell.d.color + u.z * cell.c.color_du + u.w * cell.d.color_du)
        + v.z * (u.x * cell.a.color_dv + u.y * cell.b.color_dv)
        + v.w * (u.x * cell.c.color_dv + u.y * cell.d.color_dv);
}

// Moves a rim vertex one pixel out along its grid line; returns the parameter it lands on.
float extend_rim(float2 rim, float2 inner, float t, float step, inout float2 position) {
    float2 out_ward = rim - inner;
    float distance = length(out_ward);
    if (distance < 1e-3) { return t; }
    position += out_ward / distance;
    return t + step / distance;
}

[shader("vertex")]
MeshVarying vn_mesh_vertex(VertexIndices indices
#if !defined(SK_SOFT_CLIP)
    , out float4 clip_distance : SV_ClipDistance
#endif
) {
    uint instance = instance_index(indices);
    uint mesh_id = instance >> 16u;
    uint tile = instance & 0xffffu;
    VnMesh mesh = load_vn_mesh(mesh_id);

    uint n = mesh.subdivisions;
    uint corner = indices.vertex_id % 6u;
    uint piece = indices.vertex_id / 6u;
    uint cell_index = piece / (n * n);
    piece = piece % (n * n);
    uint2 cells = uint2(mesh.columns - 1u, mesh.rows - 1u);
    uint2 cell = uint2(cell_index % cells.x, cell_index / cells.x);
    uint2 at = uint2(piece % n, piece / n)
        + uint2((corner == 1u | corner >= 4u) ? 1u : 0u, (corner == 2u | corner == 3u | corner == 5u) ? 1u : 0u);
    // A division need not give exactly 1 at the far end.
    float2 uv = float2(at.x == n ? 1.0 : float(at.x) / float(n), at.y == n ? 1.0 : float(at.y) / float(n));

    MeshCell points = load_mesh_cell(mesh, cell);
    float2 on_patch = mesh_position(points, uv);
    float2 local = on_patch;
    float step = 1.0 / float(n);
    float2 param = uv;
    if (cell.x == 0u & at.x == 0u) {
        param.x = extend_rim(on_patch, mesh_position(points, float2(step, uv.y)), uv.x, -step, local);
    } else if (cell.x + 1u == cells.x & at.x == n) {
        param.x = extend_rim(on_patch, mesh_position(points, float2(1.0 - step, uv.y)), uv.x, step, local);
    }
    if (cell.y == 0u & at.y == 0u) {
        param.y = extend_rim(on_patch, mesh_position(points, float2(uv.x, step)), uv.y, -step, local);
    } else if (cell.y + 1u == cells.y & at.y == n) {
        param.y = extend_rim(on_patch, mesh_position(points, float2(uv.x, 1.0 - step)), uv.y, step, local);
    }

    MeshVarying output;
    output.mesh_id = mesh_id;
    output.cell = cell;
    output.uv = param;
    output.tile_origin = mesh.origin + float2(tile % mesh.tile_columns, tile / mesh.tile_columns) * mesh.size;
    output.local_position = output.tile_origin + local;
    float2 position = transform_position(output.local_position, mesh.quad.transformation);
    output.position = device_position(position);
#if defined(SK_SOFT_CLIP)
    output.clip_distance = clip_distances(position, mesh.quad.content_mask.bounds);
#else
    clip_distance = clip_distances(position, mesh.quad.content_mask.bounds);
#endif
    return output;
}

bool outside(float2 position, float2 origin, float2 size) {
    return any(position < origin) | any(position >= origin + size);
}

float mesh_rim_coverage(VnMesh mesh, uint2 cell, float2 uv, float2 uv_step) {
    float2 near = saturate(uv / uv_step + 0.5);
    float2 far = saturate((1.0 - uv) / uv_step + 0.5);
    float coverage = 1.0;
    if ((mesh.flags & MESH_LEFT) != 0u & cell.x == 0u) { coverage *= near.x; }
    if ((mesh.flags & MESH_TOP) != 0u & cell.y == 0u) { coverage *= near.y; }
    if ((mesh.flags & MESH_RIGHT) != 0u & cell.x + 2u == mesh.columns) { coverage *= far.x; }
    if ((mesh.flags & MESH_BOTTOM) != 0u & cell.y + 2u == mesh.rows) { coverage *= far.y; }
    return coverage;
}

[shader("fragment")]
float4 vn_mesh_fragment(MeshVarying input) : SV_Target {
    float2 local_step = fwidth(input.local_position);
    float2 uv_step = max(fwidth(input.uv), 1e-6);
#if defined(SK_SOFT_CLIP)
    if (any(input.clip_distance < 0.0)) { return float4(0.0); }
#endif
    VnMesh mesh = load_vn_mesh(input.mesh_id);
    Quad quad = mesh.quad;
    float2 position = input.local_position;
    if (((mesh.flags & MESH_TILED) != 0u & outside(position, input.tile_origin, mesh.size))
        | (!(is_plain_rect(quad) & is_off_grid(quad.transformation))
            & outside(position, quad.bounds.origin, quad.bounds.size))) {
        return float4(0.0);
    }

    float4 value = mesh_color(load_mesh_cell(mesh, input.cell), saturate(input.uv));
    float alpha = saturate(value.a);
    if (alpha <= 0.0) { return float4(0.0); }
    float3 paint = mesh.color_space >= 6u
        ? float3(value.xy / value.a, value.z)
        : value.xyz / value.a;
    float4 background = float4(css_rgb(paint, mesh.color_space, mesh.light), alpha);
    // The noise amplifies the last bit of its seed, so an interpolated position is no seed.
    float2 seed = is_off_grid(quad.transformation) ? input.position.xy : floor(position) + 0.5;
    background = gradient_dither(background, seed);
    background.a *= mesh_rim_coverage(mesh, input.cell, input.uv, uv_step);

    float4 color = quad_shape_color(quad, background, hsla_to_rgba(quad.border_color), position, local_step);
    return blend_color(color, content_mask_coverage(input.position.xy, quad.content_mask));
}
