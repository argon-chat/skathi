struct Bounds_std140_0
{
    @align(16) origin_0 : vec2<f32>,
    @align(8) size_0 : vec2<f32>,
};

struct Corners_std140_0
{
    @align(16) top_left_0 : f32,
    @align(4) top_right_0 : f32,
    @align(8) bottom_right_0 : f32,
    @align(4) bottom_left_0 : f32,
};

struct CornerShapes_std140_0
{
    @align(16) top_left_1 : u32,
    @align(4) top_right_1 : u32,
    @align(8) bottom_right_1 : u32,
    @align(4) bottom_left_1 : u32,
};

struct ContentMask_std140_0
{
    @align(16) bounds_0 : Bounds_std140_0,
    @align(16) corner_radii_0 : Corners_std140_0,
    @align(16) corner_shapes_0 : CornerShapes_std140_0,
};

struct SurfaceBounds_std140_0
{
    @align(16) bounds_1 : Bounds_std140_0,
    @align(16) content_mask_0 : ContentMask_std140_0,
};

@binding(0) @group(1) var<uniform> surface_locals_0 : SurfaceBounds_std140_0;
struct WgpuGlobals_0
{
     viewport_size_0 : vec2<f32>,
     premultiplied_alpha_0 : u32,
     path_tile_base_0 : u32,
     path_curve_base_0 : u32,
     path_paint_base_0 : u32,
};

@binding(0) @group(0) var<uniform> globals_0 : WgpuGlobals_0;
@binding(3) @group(1) var surface_sampler_0 : sampler;

@binding(1) @group(1) var y_texture_0 : texture_2d<f32>;

@binding(2) @group(1) var cb_cr_texture_0 : texture_2d<f32>;

fn unit_vertex_0( vertex_id_0 : u32) -> vec2<f32>
{
    return vec2<f32>(f32((vertex_id_0 & (u32(1)))), 0.5f * f32((vertex_id_0 & (u32(2)))));
}

fn device_position_0( position_0 : vec2<f32>) -> vec4<f32>
{
    return vec4<f32>(position_0 / globals_0.viewport_size_0 * vec2<f32>(2.0f, -2.0f) + vec2<f32>(-1.0f, 1.0f), 0.0f, 1.0f);
}

fn clip_distances_0( position_1 : vec2<f32>,  origin_1 : vec2<f32>,  size_1 : vec2<f32>) -> vec4<f32>
{
    var tl_0 : vec2<f32> = position_1 - origin_1;
    var br_0 : vec2<f32> = origin_1 + size_1 - position_1;
    return vec4<f32>(tl_0.x, br_0.x, tl_0.y, br_0.y);
}

struct SurfaceVarying_0
{
    @builtin(position) position_2 : vec4<f32>,
    @location(0) uv_0 : vec2<f32>,
    @location(4) clip_distance_0 : vec4<f32>,
};

@vertex
fn surface_vertex(@builtin(vertex_index) vertex_id_1 : u32, @builtin(instance_index) instance_id_0 : u32) -> SurfaceVarying_0
{
    var output_0 : SurfaceVarying_0;
    var _S1 : vec2<f32> = unit_vertex_0(vertex_id_1);
    output_0.uv_0 = _S1;
    var position_3 : vec2<f32> = surface_locals_0.bounds_1.origin_0 + _S1 * surface_locals_0.bounds_1.size_0;
    output_0.position_2 = device_position_0(position_3);
    output_0.clip_distance_0 = clip_distances_0(position_3, surface_locals_0.content_mask_0.bounds_0.origin_0, surface_locals_0.content_mask_0.bounds_0.size_0);
    return output_0;
}

fn sample_linear_0( image_0 : texture_2d<f32>,  uv_1 : vec2<f32>) -> vec4<f32>
{
    return (textureSampleLevel((image_0), (surface_sampler_0), (uv_1), (0.0f)));
}

struct pixelOutput_0
{
    @location(0) output_1 : vec4<f32>,
};

struct pixelInput_0
{
    @location(0) uv_2 : vec2<f32>,
    @location(4) clip_distance_1 : vec4<f32>,
};

@fragment
fn surface_fragment( _S2 : pixelInput_0, @builtin(position) position_4 : vec4<f32>) -> pixelOutput_0
{
    if((any((((_S2.clip_distance_1) < vec4<f32>(0.0f))))))
    {
        var _S3 : pixelOutput_0 = pixelOutput_0( vec4<f32>(0.0f) );
        return _S3;
    }
    var chroma_0 : vec2<f32> = sample_linear_0(cb_cr_texture_0, _S2.uv_2).xy;
    var _S4 : pixelOutput_0 = pixelOutput_0( vec4<f32>(vec3<f32>(sample_linear_0(y_texture_0, _S2.uv_2).x) + vec3<f32>(chroma_0.x) * vec3<f32>(0.0f, -0.34409999847412109f, 1.7719999551773071f) + vec3<f32>(chroma_0.y) * vec3<f32>(1.4019999504089355f, -0.71410000324249268f, 0.0f) + vec3<f32>(-0.70099997520446777f, 0.52910000085830688f, -0.88599997758865356f), 1.0f) );
    return _S4;
}
