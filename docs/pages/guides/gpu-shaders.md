---
title: Writing window.gpu shaders in Slang
label: GPU shaders
description: Write WebGPU shaders in Slang, import them from TypeScript, bind groups and buffers by name, and ship them as precompiled blobs that run without a WGSL compile.
section: Guides
group: Rendering and effects
order: 17.6
---

A WebGPU shader can be a [Slang](https://shader-slang.org/) file that the app imports like a module. The build
compiles it to WGSL, works out its bind groups and the layout of every struct it reads, and for a published app
compiles each entry point ahead of time for the GPU API of the platform. In TypeScript the import is a descriptor;
[`loadShader()`](/std/load-shader/) of `skathi:gpu` puts it on a device and binds its resources by the names the
shader gives them.

```ts
import { loadShader } from "skathi:gpu";
import tint from "./shaders/tint.slang";

const shader = loadShader(device, tint);
```

Every attribute and module is in the [shader library reference](/shaders/#skgpu); this guide shows how they fit
together.

## A first shader

```slang
// src/shaders/tint.slang
import sk.gpu;

struct Tint : IFullscreenPass
{
    Texture2D<float4> source;
    [SkColor] [SkDefault("1, 0.8, 0.6, 1")] float4 color;

    float4 shade(PassInput input)
    {
        return source.Load(int3(int2(input.px), 0)) * color;
    }
}
```

A struct that implements `IFullscreenPass` is a whole pass: the build writes its vertex and fragment stages, and its
fields are bind group 0, named `tint` after the struct. The texture is a binding of its own; the plain data fields,
here `color`, share one uniform buffer.

```ts
import { loadShader } from "skathi:gpu";
import tint from "./shaders/tint.slang";

const shader = loadShader(device, tint);
const params = tint.structs.Tint.writer(); // starts from the [SkDefault]s
const pipeline = device.createRenderPipeline({
  layout: shader.pipelineLayout,
  vertex: shader.vertex,
  fragment: { ...shader.fragment, targets: [{ format: "rgba8unorm" }] },
});
const group = shader.bindGroup("tint", { source: photo.createView(), tint: params });

params.set("color", [1, 0.5, 0.5, 1]).upload(device);
pass.setPipeline(pipeline);
pass.setBindGroup(0, group);
pass.draw(3);
```

A compute kernel is the same with `IComputeKernel`, `[SkWorkgroup(x, y)]` on the struct and `shader.dispatchSize()`
for the workgroup counts.

## Entry points

A shader with several stages, or with vertex buffers, declares its entry points itself:

```slang
[SkShader("vertex")]
Varying vs(Vertex v) { ... }

[SkShader("fragment")]
float4 fsSolid(Varying v) : SV_Target { ... }

[SkShader("compute")]
[SkWorkgroup(64)]
void simulate(uint3 id : SV_DispatchThreadID) { ... }
```

The function's name is the `entryPoint` of the pipeline stage. A file can hold many entry points of each stage; they
all share one module and one pipeline layout. `sk.gpu.fullscreen` has `fullscreenVertex`, the vertex half of a
fullscreen pass for a file whose fragment stages you write yourself.

## Bind groups by name

The resources and uniforms of a shader live in parameter blocks, never at global scope:

```slang
struct Scene
{
    float4x4 viewProjection;
    float4 light;
};

struct Material
{
    Texture2D<float4> albedo;
    SamplerState linear;
    ConstantBuffer<Surface> surface;
};

ParameterBlock<Scene> scene;       // group 0, "scene"
ParameterBlock<Material> material; // group 1, "material"
```

- **Each `ParameterBlock<T>` is one bind group**, numbered in the order the file declares them, after the pass struct
  if there is one. `bindGroup()` takes the block's name.
- **A resource field is a binding**, named after the field: `material.albedo`, `material.linear`.
- **The plain data fields of a block are one uniform buffer** at binding 0, named after the block: `scene` in group
  `scene`. A `ConstantBuffer<T>` field is a uniform buffer of its own, named after the field: `surface`.
- **The layout follows the declaration.** A `DepthTexture` is a depth binding; another float texture is `float`, or
  `unfilterable-float` with `[SkUnfilterable]`; a `SamplerState` is `filtering`, or `non-filtering` with
  `[SkNonFiltering]`. A writable storage texture that no entry point uses names its format with
  `[SkFormat("rgba8unorm")]`. `[SkDynamic]` binds a buffer with a dynamic offset.
- **Every field is in the layout**, whether an entry point uses it or not, and every binding is visible to every
  stage but read-write storage buffers and writable storage textures, which the vertex stage does not see.
- **A `RaytracingAccelerationStructure` field** binds a `GPUTlas`, and **an array of textures or samplers**
  (`Texture2D<float4> pages[8];`) is a binding array with that `count`, bound from an array of views or samplers.
  Both need native features; see [Native GPU features](#native-gpu-features).

That last rule makes blocks portable: two files that declare `ParameterBlock<Scene>` get the same layout for it, so one
bind group serves the pipelines of both. Put the shared struct in a module and import it from each shader.

```ts
import meshes from "./shaders/meshes.slang";
import outlines from "./shaders/outlines.slang";

const meshShader = loadShader(device, meshes);
const outlineShader = loadShader(device, outlines);
const sceneGroup = meshShader.bindGroup("scene", { scene: sceneBuffer });
// sceneGroup goes into the pipelines of both, each made with its own shader's pipelineLayout.
```

## Buffers and structs

`structs` of the descriptor holds every struct the shader reads from a buffer, with the offsets the compiled shader
uses. Its [`writer()`](/std/struct-class/) writes fields by name into the right bytes, padding and matrix columns
included, and `bindGroup()` takes the writer in place of a buffer where the binding holds that struct:

```ts
const sceneData = meshes.structs.Scene.writer();
const sceneGroup = meshShader.bindGroup("scene", { scene: sceneData });

function frame(camera: Float32Array) {
  sceneData.set("viewProjection", camera).upload(device);
}
```

The bind group binds the writer's own `GPUBuffer` on that device; `upload(device)` sends the writer's bytes to it. A
plain `GPUBuffer` works too, and `{ buffer, offset, size }` binds a range. `bufferStructs` of the descriptor says
which struct each buffer holds.

`[SkDefault]`, `[SkRange]` and `[SkColor]` on a data field change no layout: a writer starts from the defaults, and
tools read the ranges and colours from `struct.hints`.

## Vertex buffers

A struct marked `[SkVertex]` is a vertex buffer. Its fields are packed one after another, and `vertexLayout()` gives
the buffer layout with the shader locations of the entry point that takes it, so it needs no arguments:

```slang
[SkVertex]
struct Vertex
{
    float2 position;
    [SkNormalized] float4 color;            // unorm8x4: 4 bytes, a float4 in the shader
    [SkNormalized("snorm8x4")] float4 tilt; // -1..1
};

[SkVertex] [SkInstance]
struct Sprite
{
    float2 center;
    float size;
};

[SkShader("vertex")]
Varying vs(Vertex v, Sprite s) { ... }
```

```ts
const shader = loadShader(device, sprites);
const pipeline = device.createRenderPipeline({
  layout: shader.pipelineLayout,
  vertex: {
    module: shader.module,
    entryPoint: "vs",
    buffers: [sprites.structs.Vertex.vertexLayout(), sprites.structs.Sprite.vertexLayout()],
  },
  // ...
});
```

Each `[SkVertex]` parameter is one buffer, in parameter order. `[SkInstance]` steps a buffer once per instance.
`[SkNormalized]` goes on a `float2` or `float4` and stores it as `unorm8x2` or `unorm8x4` by default, or in the
format it names in full, of the field's width: `[SkNormalized("snorm8x4")]`, `[SkNormalized("unorm16x2")]`. A vertex field is otherwise a float, int or uint scalar or vector, or a
`half2` or `half4`. Take a vertex struct at the same parameter position in every entry point, so its locations are
the same everywhere. `size` is the stride, and a writer of the struct fills a vertex buffer as it fills a uniform.

## Your own modules

A `.slang` file without `[SkShader]` entry points or a pass struct is a module. `import viewport;` finds
`viewport.slang` beside the shader that imports it, and a dotted name a subfolder: `import math.curves;` is
`math/curves.slang`. Put the structs that several shaders bind in a module, along with the functions they share.

`sk.math`, `sk.color`, `sk.blend`, `sk.ease`, `sk.light`, `sk.noise`, `sk.sdf`, `sk.tone` and `sk.filter` work here as
in CSS effects. `sk.gpu.fullscreen`, `sk.gpu.sample`, `sk.gpu.pack` and `sk.gpu.grid` are for these shaders alone.
`sk` and `sk.sample` read the inputs of a CSS effect and cannot be imported.

## Compute in a worker

A [worker](/guides/workers/#webgpu-in-a-worker) imports a `.slang` file and `skathi:gpu` as the page does, so a long
compute job can run beside the UI thread. The worker gets a device of its own and loads the shader on it:

```slang
// src/shaders/series.slang
import sk.gpu;

struct Series
{
    uint stride;
    uint first;
    RWStructuredBuffer<uint> values;
};

ParameterBlock<Series> series;

[SkShader("compute")]
[SkWorkgroup(64)]
void fillSeries(uint3 id : SV_DispatchThreadID)
{
    series.values[id.x] = id.x * series.stride + series.first;
}
```

```ts
// src/series.worker.ts
import { loadShader, readBuffer } from "skathi:gpu";
import series from "./shaders/series.slang";

declare const self: DedicatedWorkerGlobalScope<number, ArrayBuffer>;

async function start() {
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("no GPU adapter");
  const device = await adapter.requestDevice();
  const shader = loadShader(device, series);
  const pipeline = device.createComputePipeline({
    layout: shader.pipelineLayout,
    compute: { module: shader.module, entryPoint: "fillSeries" },
  });
  const params = series.structs.Series.writer().setAll({ stride: 3, first: 1 });
  return { device, shader, pipeline, params };
}
const ready = start();

self.onmessage = async (event) => {
  const { device, shader, pipeline, params } = await ready;
  const count = event.data; // a multiple of the workgroup size
  const values = device.createBuffer({ size: count * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, shader.bindGroup("series", { series: params, values }));
  pass.dispatchWorkgroups(count / series.entryPoints.fillSeries.workgroupSize[0]);
  pass.end();
  device.queue.submit([encoder.finish()]);
  const bytes = await readBuffer(device, values);
  values.destroy();
  self.postMessage(bytes, [bytes]);
};
```

The page sends the job and gets the numbers back in the transferred buffer, without a copy:

```ts
const worker = new Worker<number, ArrayBuffer>(new URL("./series.worker.ts", import.meta.url), { type: "module" });
worker.onmessage = (event) => {
  const values = new Uint32Array(event.data);
  console.log(values.length, values[values.length - 1]);
};
worker.postMessage(1 << 20);
```

The worker's buffers, pipelines and bind groups belong to its device: the page cannot use them, and the worker
cannot use the page's. `sk build` packs the shader sets a worker imports, blobs included, as it packs the page's.
Under `sk dev`, saving a shader a worker imports, or a module that shader imports, restarts the app.

## TypeScript

Each `.slang` file the build compiles gets a `.slang.d.ts` beside it, written again when the shader changes. It types
the descriptor: the entry point names, the struct fields a writer takes, the groups and fields `bindGroup()` takes, and
the writer that fits each buffer. A typo in a field name is a type error, and so is a writer of the wrong struct. Keep
the file in the repository, so the app type-checks before its first build. `sk check` writes it as well.

## What sk dev and sk build do

`sk dev` compiles a shader when the app imports it and again on every save, and the app reloads with the new import.
Saving a module or an included file does the same for every shader that uses it, directly or through other modules.
A save waits for the WGSL only, so it costs one compile per shader. A shader that does not compile reports the compiler's
errors with file and line.

On Windows, `sk dev` then compiles the shaders to DXIL in the background at a low priority, once no shader has changed
for two seconds. The app picks the blobs up the next time it loads the shader, so later starts skip the WGSL compile
of every shader that did not change.

`sk build` and `sk publish` also compile every entry point ahead of time for the platform's GPU API: DXIL for
Direct3D 12 on Windows, SPIR-V for Vulkan on Linux, and a metallib for Metal when the macOS build runs on a Mac with
Xcode's Metal toolchain. A pipeline made from these blobs skips the WGSL compile when the app creates it.
`SK_SHADER_BLOBS` overrides the choice for either command: `SK_SHADER_BLOBS=0` builds none, and a list such as
`SK_SHADER_BLOBS=spirv,dxil` builds those. Set it for `sk dev` to have the blobs before the app starts.

Both commands keep the blobs they build in `skathi/shaders` in the user's cache folder, up to 256 MB, and reuse them
until the shader or the compiler changes. The folder can be deleted at any time.

When an entry point gets no blob, the build prints an advisory with the reason. A reason in the shader itself, such
as workgroup memory or a runtime-sized array on Metal, is printed only when `SK_SHADER_BLOBS` names the format.

## When a pipeline runs from WGSL

The WGSL of a shader is always in the app, and a pipeline runs from it whenever the blobs cannot be used. The image is
the same either way; what changes is the time it takes to create the pipeline. A pipeline runs from WGSL when:

- **The app has no blobs for this GPU API**: a dev build whose blobs are not built yet, `SK_SHADER_BLOBS=0`, a macOS build made on another system,
  a backend other than Direct3D 12, Vulkan or Metal, or an entry point the build reported without a blob.
- **The adapter cannot run precompiled shaders**: its wgpu backend does not offer passthrough shaders.
- **The pipeline's layout has other groups than the shader's**: `layout: "auto"`, or a layout whose groups differ.
  `shader.pipelineLayout` qualifies, and so does a layout made from `shader.bindGroupLayouts` in the same order.
- **A stage comes from another module**, such as one made with `createShaderModule()`, or the descriptor sets
  `constants`. A pipeline may mix a set's module with another; it then runs from WGSL.
- **The device cannot run the blobs**: a Direct3D 12 shader model below the lowest of the blobs', a shader with
  16-bit values on Direct3D 12, or a macOS older than the one the metallib was built for. A feature the set needs and
  the device was created without is not such a case: `loadShader()` throws (see
  [Native GPU features](#native-gpu-features)).
- **The pipeline is outside what the blobs cover**: vertex buffers that do not give exactly the shader's vertex inputs,
  alpha to coverage, dual-source blending, a colour target with no fragment output, more varyings or a larger
  workgroup than the device allows. On Metal, a vertex stage runs from a blob only with the buffers `vertexLayout()`
  gives, in parameter order; another stride, format or order runs from WGSL, as do a compute entry point that uses
  workgroup memory and an entry point that reads a storage buffer.
- **The blobs were translated by another naga version or binding scheme than the host's**: the host logs a warning.
  Build the app with the sk that matches the host it ships with.
- **The device refused a blob.** The pipeline runs from WGSL and the host logs a warning; the loaded shader remembers
  the refusal and does not try that blob again.

`SK_GPU_PASSTHROUGH=0` in the environment of the app runs every pipeline from WGSL, to compare the two.

To see what a running app does, ask it over the [devtools protocol](/devtools/scripting/), in a build with devtools:

```sh
bunx sk ctl mem
```

`webgpuShaderSets` in the reply counts the pipelines of shader sets that run from blobs (`blobPipelines`) and from
WGSL (`wgslPipelines`), and the pipelines that fell back after the device refused their blobs (`fallbacks`). A dev
build counts a pipeline as WGSL until its blobs are built; a built app should count none there unless one of the reasons
above applies.

## Create pipelines before the frame that needs them

The driver compiles a pipeline the first time it sees it, from a blob as well as from WGSL, and a large shader can take
it seconds. `createRenderPipeline()` and `createComputePipeline()` return at once and compile on other threads, several
pipelines at a time. The app waits only when it submits commands that use a pipeline still compiling, or calls
`getBindGroupLayout()` on one, and its window does not respond meanwhile.

`createRenderPipelineAsync()` and `createComputePipelineAsync()` never make it wait. Create every pipeline while the app
loads, and draw with each once it is there:

```ts
const pipelines = await Promise.all(passes.map((pass) => device.createRenderPipelineAsync(pass)));
requestAnimationFrame(frame);
```

A pipeline made inside the first frame that draws with it holds that frame until it has compiled. Prefer
`shader.pipelineLayout` to `layout: "auto"`: bind groups made from it do not need the pipeline.

## createShaderModule or a shader set

`device.createShaderModule({ code })` stays the way to run WGSL the app has as a string: shaders generated at run
time, code ported from the web, a quick experiment. Such a pipeline compiles its WGSL when the app creates it, its
layout is `"auto"` or written by hand, and so are the struct offsets of its buffers.

A `.slang` shader set is for the shaders an app ships. The build checks it, the bind groups and struct layouts come
from the shader, TypeScript knows them, and a published app can create its pipelines from precompiled blobs. A
pipeline can also mix a stage from a set with one from `createShaderModule()`; it then runs from WGSL.

## Native GPU features

Besides the standard WebGPU features, `adapter.features` lists the native features of wgpu under `wgpu-…` names:
ray queries, mesh shaders, binding arrays, 16- and 64-bit integers, texture atomics, barycentrics, multiview and
more. The [WebGPU reference](/web-platform/webgpu/) lists them in groups, with examples for binding arrays,
immediates, ray queries and mesh shaders. Availability depends on the GPU and driver, so read `adapter.features`
first and request what the shader needs:

```ts
const adapter = await navigator.gpu.requestAdapter();
if (adapter?.features.has("wgpu-ray-query")) {
  const device = await adapter.requestDevice({ requiredFeatures: ["wgpu-ray-query"] });
  // device.createBlas(), device.createTlas(), encoder.buildAccelerationStructures()
}
```

A shader set uses them from Slang:

- **Ray queries**: a `RaytracingAccelerationStructure` field and a local `RayQuery<…>` with `TraceRayInline()`,
  `Proceed()` and the candidate and committed accessors. The set needs `wgpu-ray-query`. A `RayQuery` is a local
  variable; Slang refuses one kept in a struct, an array or at global scope, and arrays of acceleration structures.
- **Binding arrays**: an array of textures or samplers needs `wgpu-texture-binding-array`, and indexing one with a
  value that differs between invocations also needs
  `wgpu-sampled-texture-and-storage-buffer-array-non-uniform-indexing`.
- **`half` values** need `shader-f16`, and other features that change the shader need theirs.

The build works out the features a set needs from its compiled code and lists them with the set. `loadShader()`
throws a `TypeError` naming the feature when the device was created without one, so request them when you create
the device:

```ts
const needs = ["wgpu-ray-query"] as const;
if (needs.every((f) => adapter.features.has(f))) {
  const device = await adapter.requestDevice({ requiredFeatures: needs });
  const shader = loadShader(device, rays);
  const group = shader.bindGroup("scene", { world: tlas, hits });
}
```

A feature the code does not show goes on an entry point, or on the `shade` method of a pass struct, with
`[SkFeature("…")]`: `[SkFeature("float32-filterable")]` for a filtering sampler used on an `r32float` texture, whose
format the shader does not name.

Mesh shaders are written in WGSL: Slang's WGSL output has no task and mesh entry points, so they are made with
`createShaderModule()` and `enable wgpu_mesh_shader;`, as the [WebGPU reference](/web-platform/webgpu/) shows. The
features that live in the API, such as the extra texture formats, `polygonMode`, `clamp-to-border` samplers,
`clearTexture()`, `writeTimestamp()` and `multiDrawIndirectCount()`, work with pipelines from a shader set as well.

## Atomics

WGSL keeps atomics in `atomic<T>` values in storage or workgroup memory, and has no form of HLSL's
`InterlockedAdd()` on a plain `uint`. Declare the values as `Atomic<uint>` or `Atomic<int>` and call their methods:

```slang
import sk.gpu;

struct Counters
{
    RWStructuredBuffer<Atomic<uint>> bins;
};

ParameterBlock<Counters> counters;
groupshared Atomic<uint> local;

[SkShader("compute")]
[SkWorkgroup(64)]
void histogram(uint3 id : SV_DispatchThreadID)
{
    local.add(1);
    counters.bins[id.x % 16].add(1);
    uint before = counters.bins[0].load();
    counters.bins[1].store(before);
}
```

`add`, `sub`, `min`, `max`, `and`, `or`, `xor`, `exchange`, `compareExchange`, `increment` and `decrement` return
the value before the change. An `Atomic<T>` field of a struct makes that struct's buffer a buffer of atomics, and
its writer fills it as any other. A call to `InterlockedAdd()` or another `Interlocked` function fails the build at
the call, with the `Atomic<T>` method to use instead.

## Shader models on Windows

On Direct3D 12, the shader compiler decides which features the adapter offers.

- **By default**, WGSL compiles with FXC, which every Windows has, at shader model 5.1. Features that need shader
  model 6 are not offered: `subgroups`, `shader-f16`, and native ones such as `wgpu-shader-int64`,
  `wgpu-shader-barycentrics`, `wgpu-multiview`, mesh shaders and ray queries. Precompiled blobs still run.
- **With a `dxcompiler.dll` beside the exe**, WGSL compiles with DXC at the highest shader model DXC and the GPU
  support, and those features are offered. Skathi does not ship one. Take `bin/x64/dxcompiler.dll` from a
  [DirectX Shader Compiler release](https://github.com/microsoft/DirectXShaderCompiler/releases), put it in the folder
  of the built exe and ship it with the app.
- **With `"windows": { "shaderModel": "6.5" }`** in `sk.config.json` and no `dxcompiler.dll`, WebGPU runs at that
  shader model, or at the GPU's highest if that is lower. The features of that model are offered and the blobs of a
  shader set run, as long as they were built for that model or a lower one. WGSL cannot be compiled then: a pipeline
  from `createShaderModule()`, or one that falls back to WGSL, fails with an error that says so. Skathi's own GPU
  work, such as showing a canvas or copying a video frame into a texture, runs as usual. Indirect draws and dispatches
  are not checked on the GPU before they run. On the renderer's device, `timestamp-query` is offered only where the
  GPU's timestamps already count nanoseconds; WebGPU on a device of its own, when it cannot share the renderer's,
  does not offer it. With a `dxcompiler.dll` beside the exe, the setting changes nothing. The accepted values are
  `"6.0"` to `"6.9"`.

`sk build` makes the DXIL of a shader set at shader models 5.1, 6.0 and 6.5, and a device runs the highest of them it
supports. The 5.1 blobs are compiled by FXC, which only Windows has, so only a build on Windows makes them; a GPU
without shader model 6 runs them. A set whose shader uses a feature from the table below gets only the models that
offer it: one with `subgroups` gets 6.0 and 6.5, one with ray queries only 6.5, and one with a 6.6 feature none, so
it runs from its WGSL. All stages of a pipeline run blobs of the same model.

A feature is offered from the shader model below, when the GPU and its driver support it as well:

| Shader model | Features                                                                                                                                             |
| ------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| 5.1          | `wgpu-texture-binding-array` and the other binding array features                                                                                    |
| 6.0          | `subgroups`, `wgpu-shader-int64`                                                                                                                     |
| 6.1          | `wgpu-shader-barycentrics`, `wgpu-shader-per-vertex`, `wgpu-multiview`, `wgpu-selective-multiview`, `wgpu-mesh-shader-multiview` (with mesh shaders) |
| 6.2          | `shader-f16`, `wgpu-shader-i16`                                                                                                                      |
| 6.5          | `wgpu-ray-query`, `wgpu-extended-acceleration-structure-vertex-formats`, `wgpu-acceleration-structure-binding-array`, `wgpu-mesh-shader`             |
| 6.6          | `wgpu-shader-int64-atomic-min-max`, `wgpu-shader-int64-atomic-all-ops`, `wgpu-texture-int64-atomic`                                                  |

Shader models 6.3, 6.4 and 6.7 to 6.9 add no feature of their own. The features that change a shader are WGSL features
(see above). A forced model offers them, and a shader set that uses one up to shader model 6.5 runs from its blobs,
except with 16-bit values; any other pipeline whose shader uses them needs a `dxcompiler.dll`.

`sk dev` runs the app with the `dxcompiler.dll` that comes with the effect shader compiler once `sk` has downloaded
it, for an app with effects or with `shaderModel`. In development the features of every shader model the GPU supports
are then offered and WGSL compiles, whatever the built app does.
