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
// A pass is one struct, and the build writes its entry points:
//
//     struct Grade : IFullscreenPass {
//         Texture2D<float4> source;
//         SamplerState linear;
//         [SkRange(0, 2)] [SkDefault("1")] float gain;
//         float4 shade(PassInput input) { ... }
//     }
//
//     [SkWorkgroup(8, 8)]
//     struct Step : IComputeKernel {
//         WTexture2D<float4> cells;
//         void run(uint3 id) { ... }
//     }
//
// Rules:
//   * A file holds at most one pass struct. Its fields are bind group 0,
//     named after the struct (`grade`, `step`) by the rules of a
//     ParameterBlock below; the blocks the file declares follow it. A pass
//     struct without fields takes no group, so the first block is group 0.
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
//   * Every binding is visible to every stage, but read-write storage
//     buffers and writable storage textures are hidden from the vertex
//     stage; the bind groups together stay within WebGPU's default
//     per-stage limits.
//   * Resources and uniforms live in a `ParameterBlock`, never at global scope.
//   * A buffer holds no `bool`: use `uint`.
//   * `[SkDefault]`, `[SkRange]` and `[SkColor]` on a data field are what a
//     struct's writer starts from and what tools offer; they change no layout.
//   * `sk` and `sk.sample` are the CSS effect prelude and cannot be imported;
//     `sk.math`, `sk.color`, `sk.blend`, `sk.ease`, `sk.light`, `sk.noise`,
//     `sk.sdf`, `sk.tone` and `sk.filter` can, and `sk.gpu.fullscreen`, `sk.gpu.sample`,
//     `sk.gpu.pack` and `sk.gpu.grid` are for these shaders alone.

module "sk.gpu";

__exported import sk.attributes;

/// An entry point: `[SkShader("vertex")]`, `[SkShader("fragment")]` or
/// `[SkShader("compute")]` on a function. Its name is the `entryPoint` in JS.
/// Slang's own `[shader]` does the same.
public __attributeTarget(FuncDecl) attribute_syntax [SkShader(stage : string)] : EntryPointAttribute;

/// The workgroup size of a compute entry point, as Slang's `[numthreads]`;
/// `y` and `z` default to 1, and without it the workgroup is one invocation.
public __attributeTarget(FuncDecl) attribute_syntax [SkWorkgroup(x : int, y : int = 1, z : int = 1)] : NumThreadsAttribute;

/// The workgroup size of an `IComputeKernel`, on the struct; `y` and `z` default to 1.
[__AttributeUsage(_AttributeTargets.Struct)]
public struct SkWorkgroupAttribute
{
    public int x;
    public int y = 1;
    public int z = 1;
};

/// A device feature the shader needs that the build cannot tell from its code,
/// such as `[SkFeature("float32-filterable")]` for a filtering sampler used on
/// an r32float texture. `loadShader` refuses a device created without it. Goes
/// on an entry point, or on the `shade` method of a pass struct.
[__AttributeUsage(_AttributeTargets.Function)]
public struct SkFeatureAttribute
{
    public string name;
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
public __attributeTarget(VarDeclBase) attribute_syntax [SkFormat(format : string)] : WGSLFormatAttribute;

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

/// The pixel an `IFullscreenPass` shades.
public struct PassInput
{
    /// 0..1 across the target, (0, 0) at its top-left corner, as texture
    /// coordinates run.
    public float2 uv;
    /// The pixel's centre in the target's pixels: (0.5, 0.5) for the top-left one.
    public float2 px;
};

/// A pass over every pixel of its target. The build writes its vertex stage
/// (`fullscreenVertex` of `sk.gpu.fullscreen`) and a fragment stage that
/// returns `shade`; `loadShader` gives them as `shader.vertex` and
/// `shader.fragment`. Draw it with `draw(3)` and no vertex buffers.
public interface IFullscreenPass
{
    /// The colour of the pixel, written to the first colour target.
    float4 shade(PassInput input);
};

/// A compute kernel, with `[SkWorkgroup(x, y, z)]` on the struct. The build
/// writes its entry point; `loadShader` gives it as `shader.compute`, and
/// `shader.dispatchSize(width, height, depth)` the workgroups that cover a
/// grid of that size.
public interface IComputeKernel
{
    /// Runs once per invocation: `id` is its global invocation id. The last
    /// workgroups reach past the grid; check `inGrid` of `sk.gpu.grid`.
    void run(uint3 id);
};
