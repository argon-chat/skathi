---
name: skathi-gpu
description: Draw or compute on the GPU in a Skathi app — a WebGPU canvas, a render or compute pipeline, shaders written in Slang and imported from TypeScript with loadShader() of skathi:gpu, bind groups and buffers by name, compute in a worker. Use for 3D views, simulations, image processing, custom canvases and any work on a .slang file under src/, and when a pipeline, bind group or struct layout fails. Not for effects on an element from CSS; that is skathi-effects.
---

# The GPU from the app's code

WebGPU is the browser's API (`navigator.gpu`, `canvas.getContext("webgpu")`), typed by
`@webgpu/types`. There is no WebGL. What is Skathi's own is how the shaders an app ships are
written: a Slang file the app imports like a module, with the bind groups, struct layouts and types
worked out by the build.

## 1. Which way

| The shader is                                           | Write it as                                                  |
| ------------------------------------------------------- | ------------------------------------------------------------ |
| Part of the app                                         | A `.slang` file imported from TypeScript: a shader set       |
| WGSL generated at run time, ported from the web, a test | `device.createShaderModule({ code })`, layouts by hand       |
| A look on an element (glass, grain, glow)               | Not this skill: a `--shading` effect, the `skathi-effects` skill |
| Task and mesh stages                                    | WGSL with `enable wgpu_mesh_shader;`; Slang cannot emit them |

Do not write a shader set from memory of GLSL, HLSL or WGSL conventions: there are no global
uniforms, no explicit `@group`/`@binding` numbers and no hand-computed offsets.

## 2. A shader set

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

- A struct that implements `IFullscreenPass` is a whole pass; `IComputeKernel` with
  `[SkWorkgroup(x, y)]` is a compute kernel, with `shader.dispatchSize()` for the workgroup counts.
- A file with several stages or vertex buffers declares entry points itself:
  `[SkShader("vertex")]`, `[SkShader("fragment")]`, `[SkShader("compute")]`. The function's name is
  the `entryPoint`.

## 3. Rules of a set

- **Resources and uniforms live in `ParameterBlock<T>`, never at global scope.** Each block is one
  bind group, numbered in declaration order, after the pass struct if there is one.
  `shader.bindGroup("<block name>", { … })` takes the block's name.
- **A resource field is a binding named after the field.** The plain data fields of a block are one
  uniform buffer named after the block. A `ConstantBuffer<T>` field is a buffer of its own.
- **Write buffers with the struct's writer**, `set("field", value)` then `upload(device)`, and pass
  the writer to `bindGroup()` in place of a buffer. Do not compute offsets or padding by hand.
- **A value that changes at run time is a uniform.** A set declares no pipeline constants, and a
  pipeline per value costs a compile each. A few fixed variants are separate entry points.
- **Vertex buffers** are structs marked `[SkVertex]` (`[SkInstance]` per instance); take the layout
  from `structs.<Name>.vertexLayout()`.
- **Use `layout: shader.pipelineLayout`**, not `"auto"`. With another layout, or a stage from
  `createShaderModule()`, the pipeline still works but compiles from WGSL when created instead of
  running the precompiled blob.
- **Atomics** are `Atomic<uint>` values with methods (`add`, `load`, `store`). `InterlockedAdd()`
  fails the build.
- **Modules.** `sk.math`, `sk.color`, `sk.blend`, `sk.ease`, `sk.light`, `sk.noise`, `sk.sdf`,
  `sk.tone` and `sk.filter` work here; `sk.gpu.fullscreen`, `sk.gpu.sample`, `sk.gpu.pack` and
  `sk.gpu.grid` are for these shaders. `sk` and `sk.sample` belong to CSS effects and cannot be
  imported. A `.slang` file without entry points is a module: `import viewport;`.

Each compiled `.slang` gets a `.slang.d.ts` beside it that types the descriptor: entry points,
struct fields, group and binding names. Keep it in the repository and do not edit it. A typo in a
field or group name is then a type error, so run `typecheck` before running the app.

## 4. Features the GPU may not have

Read `adapter.features` first and request what the shader needs when creating the device.
`loadShader()` throws a `TypeError` naming the feature when the device was created without one.

```ts
const needs = ["wgpu-ray-query"] as const;
if (needs.every((f) => adapter.features.has(f))) {
  const device = await adapter.requestDevice({ requiredFeatures: needs });
}
```

Native wgpu features have `wgpu-…` names: ray queries, binding arrays, 64-bit integers, mesh
shaders. Always write the path for a GPU without the feature. On Windows, features above shader
model 5.1 need `"windows": { "shaderModel": "6.x" }` in `sk.config.json` or a `dxcompiler.dll`
beside the exe; read the shader-model section of the guide before relying on one.

## 5. The canvas and the frame

- `canvas.getContext("webgpu")`. A canvas keeps the first kind of context it was given; asking for
  the other returns `null`. `getContext("webgl")` returns `null`.
- `transferControlToOffscreen()` and `captureStream()` do not exist, and a worker has no canvas.
  A worker can run compute: it imports `skathi:gpu` and a `.slang` file, gets a device of its own
  and sends results back as transferred `ArrayBuffer`s. Its buffers and pipelines cannot be used by
  the page's device.
- `readBuffer()` and `readTexture()` of `skathi:gpu` read results back; `GpuTimer` times passes.

## 6. Check it

1. Run the `check` and `typecheck` scripts: `sk check` compiles every shader and writes the
   `.slang.d.ts`. A shader that does not compile reports the compiler's errors with file and line.
2. Run the app and look, with the `skathi-verify` skill: `bunx sk ctl screenshot shot.png`,
   `bunx sk ctl logs` for a WebGPU validation error.
3. `bunx sk ctl perf` or `trace` for the frame cost. In a built app, `bunx sk ctl mem` reports under
   `webgpuShaderSets` how many pipelines run from precompiled blobs and how many from WGSL.

## Reference

- https://skathi.land/guides/gpu-shaders.md: the whole of the above with every case.
- https://skathi.land/shaders.md: `sk.gpu` attributes and modules.
- https://skathi.land/elements/canvas.md: the element, sizing, limits.
- https://skathi.land/web-platform.md: what of WebGPU is implemented.
- https://skathi.land/guides/workers.md: WebGPU in a worker.
