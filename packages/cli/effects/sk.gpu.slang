// sk.gpu — the attributes of a window.gpu shader.
//
//     import sk.gpu;
//     import sk.color;
//
//     [SkVertex]
//     struct Vertex {
//         float3 position;
//         [SkNormalized] float4 color;      // unorm8x4 in the buffer, float4 in the shader
//     }
//
//     struct Scene {
//         float4x4 viewProjection;
//         float4 tint;
//     }
//
//     ParameterBlock<Scene> scene;          // bind group 0, "scene" in JS
//
//     [SkShader("vertex")]
//     float4 vertexMain(Vertex v) : SV_Position { ... }
//
//     [SkShader("compute")]
//     [SkWorkgroup(8, 8)]
//     void simulate(uint3 id : SV_DispatchThreadID) { ... }
//
// `import scene from "./scene.slang"` in JS compiles the file and gives its
// entry points, structs and bind groups; `loadShader(device, scene)` from
// `skathi:gpu` gives the module, the layouts and bind groups by name.
//
// Rules:
//   * Each bind group is one `ParameterBlock<T>`, numbered in declaration
//     order. Its resource fields are its bindings, by field name in JS. Its
//     plain data fields are one uniform buffer at binding 0, named after the
//     block. Every field is in the layout, used or not, so blocks of the same
//     struct share bind groups across shaders.
//   * A binding's layout follows its declaration: a `DepthTexture` type is
//     `depth`, another float texture is `float` unless marked
//     `[SkUnfilterable]`, a `SamplerState` is `filtering` unless marked
//     `[SkNonFiltering]`, and a storage texture no entry point uses names its
//     format with `[SkFormat]`.
//   * Every binding is visible to the fragment and compute stages, so the
//     bind groups together stay within WebGPU's default per-stage limits.
//   * Resources and uniforms live in a `ParameterBlock`, never at global scope.
//   * A buffer holds no `bool`: use `uint`.
//   * `sk` and `sk.sample` are the CSS effect prelude and cannot be imported;
//     `sk.math`, `sk.color`, `sk.blend`, `sk.ease`, `sk.light`, `sk.noise`,
//     `sk.sdf` and `sk.tone` can.

module "sk.gpu";

__exported import sk.attributes;

/// An entry point: `[SkShader("vertex")]`, `[SkShader("fragment")]` or
/// `[SkShader("compute")]` on a function. Its name is the `entryPoint` in JS.
[__AttributeUsage(_AttributeTargets.Function)]
public struct SkShaderAttribute
{
    public string stage;
};

/// The workgroup size of a compute entry point; `y` and `z` default to 1.
[__AttributeUsage(_AttributeTargets.Function)]
public struct SkWorkgroupAttribute
{
    public int x;
    public int y = 1;
    public int z = 1;
};

/// A vertex buffer: its fields are packed one after another, and
/// `structs.<Name>.vertexLayout()` in JS gives the layout with the shader
/// locations of the entry point that takes it.
[__AttributeUsage(_AttributeTargets.Struct)]
public struct SkVertexAttribute
{
};

/// A vertex buffer stepped once per instance rather than per vertex.
[__AttributeUsage(_AttributeTargets.Struct)]
public struct SkInstanceAttribute
{
};

/// A `float2` or `float4` vertex field stored as normalized integers:
/// `unorm8x2` or `unorm8x4` by default, or the format named
/// (`[SkNormalized("snorm16x4")]`). The shader sees floats.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkNormalizedAttribute
{
    public string format = "";
};

/// A buffer bound with a dynamic offset (`hasDynamicOffset` in its layout). On
/// plain data fields it goes on every one of them: they share the block's buffer.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkDynamicAttribute
{
};

/// The texel format of a storage texture, as WebGPU names it:
/// `[SkFormat("rgba8unorm")] WTexture2D<float4> image;`.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkFormatAttribute
{
    public string format;
};

/// A float texture bound as `unfilterable-float`, for formats such as r32float;
/// the samplers that sample it are then `[SkNonFiltering]`.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkUnfilterableAttribute
{
};

/// A `SamplerState` bound as `non-filtering`, for `[SkUnfilterable]` textures.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkNonFilteringAttribute
{
};
