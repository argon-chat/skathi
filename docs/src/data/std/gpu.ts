import { importLine, section, type Module } from "./shared";

const IN_WORKER: Module = {
  worker: true,
  workerNote:
    "There `loadShader()` makes the shader's module and layouts on the worker's own device, and structs, writers, `GpuTimer`, `readBuffer()` and `readTexture()` work as on the page. A worker imports `.slang` files as the page does.",
};

const LAYOUTS =
  '`"uniform"`, the default, follows the rules of a uniform buffer, and a struct declared with it is valid in a storage buffer too. `"storage"` allows what only a storage buffer does. `"vertex"` packs the fields for a vertex buffer.';

export const gpu = section("skathi:gpu", IN_WORKER, [
  {
    slug: "wgsl",
    name: "wgsl",
    kind: "object",
    summary: "The WGSL types a struct field can have, each with its size and alignment in a buffer.",
    syntax: `${importLine("skathi:gpu", "wgsl")}

wgsl.f32, wgsl.u32, wgsl.i32, wgsl.f16: WgslType
wgsl.vec2(scalar: WgslType): WgslType
wgsl.vec3(scalar: WgslType): WgslType
wgsl.vec4(scalar: WgslType): WgslType
wgsl.mat2x2f, wgsl.mat3x3f, wgsl.mat4x4f: WgslType
wgsl.unorm8x2, wgsl.unorm8x4, wgsl.snorm8x2, wgsl.snorm8x4: WgslType
wgsl.unorm16x2, wgsl.unorm16x4, wgsl.snorm16x2, wgsl.snorm16x4: WgslType
wgsl.atomic(scalar: WgslType): WgslType
wgsl.array(element: WgslType | Struct, count?: number): WgslType

readonly type.wgsl: string
readonly type.size: number
readonly type.align: number
readonly type.vertexFormat: string | null`,
    notes: [
      "A type is a value: `wgsl.vec3(wgsl.f32)` is the same object every time, and `type.wgsl` is its spelling in a shader, `vec3<f32>`.",
      "`size` and `align` are in bytes, as the WGSL specification gives them. A `vec3<f32>` takes 12 bytes and is aligned to 16; a `mat3x3<f32>` takes 48, three columns of 16.",
      "`wgsl.array(element, count)` is `array<T, N>`. Its elements stand a stride apart: the element's size rounded up to its alignment.",
      '`wgsl.array(element)` with no count is a runtime-sized array. It can only be the last field of a `"storage"` struct.',
      "`wgsl.atomic()` takes `wgsl.u32` or `wgsl.i32`.",
      "`wgsl.f16` needs `enable f16;` in the shader and the `shader-f16` feature on the device.",
      "`vertexFormat` is the `GPUVertexFormat` of a vertex attribute of the type, or `null` when the type cannot be one.",
      'The normalized types are vertex attributes only: the buffer holds 8- or 16-bit integers and the shader sees `vec2<f32>` or `vec4<f32>`, from 0 to 1 for `unorm` and from -1 to 1 for `snorm`. `wgsl.unorm8x4` holds a colour in 4 bytes instead of 16. A `"uniform"` or `"storage"` struct and an array refuse them.',
      "There is no `bool`: WGSL does not allow one in a buffer. Use `wgsl.u32`.",
    ],
    examples: [
      {
        title: "Sizes and alignments",
        lang: "ts",
        code: `import { wgsl } from "skathi:gpu";

const vec3f = wgsl.vec3(wgsl.f32);
vec3f.wgsl; // "vec3<f32>"
vec3f.size; // 12
vec3f.align; // 16
vec3f.vertexFormat; // "float32x3"

wgsl.mat3x3f.size; // 48
wgsl.array(wgsl.vec4(wgsl.f32), 8).size; // 128`,
      },
    ],
    related: ["struct", "struct-class", "struct-writer"],
    aliases: ["WgslType", "vec3", "mat4x4", "WGSL types", "alignment"],
  },
  {
    slug: "struct",
    name: "struct()",
    kind: "function",
    summary: "Declares a WGSL struct and computes where each field lies in a buffer.",
    syntax: `${importLine("skathi:gpu", "struct")}

struct(
  name: string,
  fields: Record<string, WgslType | Struct>,
  options?: { layout?: "uniform" | "storage" | "vertex" },
): Struct`,
    notes: [
      "The fields lie in the order of the object's keys. A field is a [`wgsl`](/std/wgsl/) type or another struct.",
      LAYOUTS,
      'In a `"uniform"` struct a field that is a struct or an array is aligned to 16 bytes, and the declaration `toWGSL()` writes says so with `@align` and `@size`, so the shader agrees.',
      'A `"uniform"` struct refuses what a uniform buffer cannot hold, and the error says the way out: an array whose elements do not take a multiple of 16 bytes, a runtime-sized array, a struct declared with another layout.',
      'A `"vertex"` struct holds scalars, vectors and the normalized types only. Each lies right after the one before, at a multiple of its component size, and the struct\'s size, the stride, is rounded up to 4.',
      "`struct()` throws a `TypeError` for a field that is not a type, a name WGSL does not accept, or a struct with no fields.",
    ],
    examples: [
      {
        title: "A uniform block",
        lang: "ts",
        code: `import { struct, wgsl } from "skathi:gpu";

const Light = struct("Light", {
  position: wgsl.vec3(wgsl.f32),
  power: wgsl.f32,
});

const Scene = struct("Scene", {
  viewProjection: wgsl.mat4x4f,
  normal: wgsl.mat3x3f,
  time: wgsl.f32,
  lights: wgsl.array(Light, 4),
});

Scene.size; // 192
Scene.offsets; // { viewProjection: 0, normal: 64, time: 112, lights: 128 }`,
      },
      {
        title: "A packed vertex",
        lang: "ts",
        code: `import { struct, wgsl } from "skathi:gpu";

const Vertex = struct(
  "Vertex",
  {
    position: wgsl.vec3(wgsl.f32),
    uv: wgsl.vec2(wgsl.f16),
    color: wgsl.unorm8x4,
  },
  { layout: "vertex" },
);

Vertex.size; // 20
Vertex.offsets; // { position: 0, uv: 12, color: 16 }
Vertex.vertexLayout({ color: 2 }).attributes; // [{ format: "unorm8x4", offset: 16, shaderLocation: 2 }]`,
      },
    ],
    related: ["wgsl", "struct-class", "struct-writer"],
    aliases: ["defineStruct", "uniform buffer", "std140", "std430", "struct layout", "padding"],
  },
  {
    slug: "struct-class",
    name: "Struct",
    kind: "class",
    summary: "A declared struct: its size, the offsets of its fields, its WGSL text, a vertex layout and writers.",
    syntax: `${importLine("skathi:gpu", "struct")}

readonly struct.name: string
readonly struct.layout: "uniform" | "storage" | "vertex"
readonly struct.size: number
readonly struct.align: number
readonly struct.offsets: { [field: string]: number }
readonly struct.fields: Record<string, WgslType | Struct>
readonly struct.hints: { [field: string]: { default?: number[]; range?: [number, number]; color?: true } }

struct.sizeOf(elements: number): number
struct.toWGSL(): string
struct.vertexLayout(locations?: { [field: string]: number }, stepMode?: "vertex" | "instance"): GPUVertexBufferLayout
struct.writer(target?: ArrayBuffer | ArrayBufferView | NativeBuffer, options?: { count?: number; byteOffset?: number; elements?: number }): StructWriter`,
    notes: [
      "A struct is made by [`struct()`](/std/struct/) and is immutable.",
      "`size` is in bytes with the padding at the end, so it is also the distance between two structs in an array. `offsets` gives each field's first byte.",
      "`toWGSL()` gives the declaration to paste into a shader, with the structs it holds declared first. The layout in JS and in the shader come from the same description, so they cannot drift apart.",
      "`vertexLayout()` gives a `GPUVertexBufferLayout` for a render pipeline: `arrayStride` is the struct's size, and each field named in `locations` becomes an attribute at that shader location. A field that cannot be an attribute throws a `TypeError`.",
      "A `[SkVertex]` struct imported from a `.slang` file knows the locations of the entry point that takes it, and `[SkInstance]` its step mode, so its `vertexLayout()` needs neither. Arguments given still win. A struct from `struct()` without `locations` throws a `TypeError`.",
      "`writer()` with no target makes a buffer for one struct, or for `count` of them. With a target it writes into that buffer, from `byteOffset`, which must be a multiple of 4; `count` defaults to as many structs as fit. A [`NativeBuffer`](/std/native-buffer/) target that is freed throws `InvalidStateError`; once it is freed later, the writer's writes go nowhere.",
      "For a struct that ends in a runtime-sized array, `size` counts no elements and `sizeOf(n)` gives the size with `n`. A writer over a target takes the array's length from the room there is; a writer with a buffer of its own takes it from `elements`.",
      "`hints` holds what a struct imported from a `.slang` file says of its fields with `[SkDefault]`, `[SkRange]` and `[SkColor]`: `default` has one number per component, `range` the low and high ends, `color` is `true` for a straight-alpha RGB or RGBA colour. A struct from `struct()` has none.",
      "A writer with a buffer of its own starts from the struct's `[SkDefault]` values, in nested structs and arrays of structs too; every other field starts at zero. A writer over a target leaves the target's bytes as they are.",
    ],
    examples: [
      {
        title: "One description for the shader and the buffer",
        lang: "ts",
        code: `import { struct, wgsl } from "skathi:gpu";

declare const device: GPUDevice;

const Params = struct("Params", {
  tint: wgsl.vec3(wgsl.f32),
  time: wgsl.f32,
});

const module = device.createShaderModule({
  code: \`\${Params.toWGSL()}
@group(0) @binding(0) var<uniform> params: Params;
// ...\`,
});

const buffer = device.createBuffer({
  size: Params.size,
  usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
});
const writer = Params.writer();

export function frame(seconds: number): void {
  writer.set("tint", [1, 0.5, 0.25]).set("time", seconds);
  device.queue.writeBuffer(buffer, 0, writer.buffer);
}`,
      },
      {
        title: "A vertex buffer layout",
        lang: "ts",
        code: `import { struct, wgsl } from "skathi:gpu";

const Instance = struct(
  "Instance",
  { offset: wgsl.vec2(wgsl.f32), color: wgsl.vec4(wgsl.f32) },
  { layout: "vertex" },
);

export const instances = Instance.vertexLayout({ offset: 2, color: 3 }, "instance");
// { arrayStride: 24, stepMode: "instance", attributes: [
//   { format: "float32x2", offset: 0, shaderLocation: 2 },
//   { format: "float32x4", offset: 8, shaderLocation: 3 } ] }`,
      },
    ],
    related: ["struct", "struct-writer", "wgsl"],
    aliases: ["toWGSL", "vertexLayout", "GPUVertexBufferLayout", "offsets", "StructDef"],
  },
  {
    slug: "struct-writer",
    name: "StructWriter",
    kind: "class",
    summary: "Writes the fields of a struct, or of an array of structs, into a buffer at the right offsets.",
    syntax: `${importLine("skathi:gpu", "struct")}

readonly writer.struct: Struct
readonly writer.buffer: ArrayBuffer
readonly writer.byteOffset: number
readonly writer.byteLength: number
readonly writer.count: number
readonly writer.elements: number

writer.set(field: string, value: FieldValue): this
writer.setAll(values: { [field: string]: FieldValue }): this
writer.at(index: number): this
writer.view(field: string, index?: number): StructWriter
writer.clear(): this
writer.reset(): this

writer.gpuBuffer(device: GPUDevice): GPUBuffer
writer.upload(device: GPUDevice): GPUBuffer`,
    notes: [
      "A writer comes from a struct's `writer()`. `buffer`, `byteOffset` and `byteLength` are what `queue.writeBuffer()` takes.",
      "`gpuBuffer(device)` is the writer's own `GPUBuffer` on `device`, made on the first call and holding the writer's bytes from then: `byteLength` rounded up to 4 bytes, with the usage of the struct's layout, `UNIFORM`, `STORAGE | COPY_SRC` or `VERTEX`, each with `COPY_DST`. Each device gets a buffer of its own, and a destroyed or lost device takes its buffer along. Do not destroy the buffer yourself while the writer is in use.",
      "`upload(device)` sends the writer's bytes to that buffer in one `writeBuffer()`, making the buffer first if there is none, and returns it. Writes reach the GPU only through `upload()`: call it after the `set()` calls of a frame. A loaded shader's `bindGroup()` takes the writer itself in place of a buffer.",
      "`set()` takes a number for a scalar. For a vector it takes the numbers in order, as an array or a typed array, or an object with `x`, `y`, `z` and `w`.",
      "A matrix takes its numbers column by column. Nine numbers for a `mat3x3f` are spread over its three padded columns; twelve are taken as the buffer holds them.",
      "An array of scalars, vectors or matrices takes one flat run of numbers, and the writer puts each element at its stride. A field that is a struct takes an object by field name, and an array of structs an array of such objects. Fields left out keep their bytes.",
      "A `u32` or `i32` field throws a `RangeError` for a number that is not a whole number in its range, instead of wrapping it.",
      "A normalized field takes the floats the shader will see, like a vector. Each is clamped to 0..1 (`unorm`) or -1..1 (`snorm`) and rounded to the nearest step, halves away from zero: `0.5` is stored as 128 in a `unorm8x4`. `NaN` throws a `RangeError`.",
      "`at(index)` moves the writer to another struct of the buffer; the calls after it write there.",
      "`view(field, index)` gives a writer over a struct inside this one, in the same buffer: the struct in `field`, or element `index` of an array of structs. Use it where one element changes each frame.",
      "`clear()` zeroes every struct of the writer. `reset()` puts every struct back to its `[SkDefault]` values and every other field to zero; for a struct without defaults it is `clear()`.",
      "The writer is JavaScript, not a host call: a `set()` is a store or two into typed arrays, which the JIT inlines.",
    ],
    examples: [
      {
        title: "Many structs in one buffer",
        lang: "ts",
        code: `import { struct, wgsl } from "skathi:gpu";

const Particle = struct(
  "Particle",
  { position: wgsl.vec2(wgsl.f32), velocity: wgsl.vec2(wgsl.f32), life: wgsl.f32 },
  { layout: "storage" },
);

const COUNT = 1024;
const particles = Particle.writer(undefined, { count: COUNT });

for (let i = 0; i < COUNT; i++) {
  particles.at(i).set("position", [Math.random(), Math.random()]).set("life", 1);
}

particles.byteLength; // 24576: 1024 of 24 bytes`,
      },
      {
        title: "Nested structs and a matrix",
        lang: "ts",
        code: `import { struct, wgsl } from "skathi:gpu";

const Light = struct("Light", { position: wgsl.vec3(wgsl.f32), power: wgsl.f32 });
const Scene = struct("Scene", { normal: wgsl.mat3x3f, lights: wgsl.array(Light, 2) });

const scene = Scene.writer();
scene.setAll({
  normal: [1, 0, 0, 0, 1, 0, 0, 0, 1],
  lights: [{ position: [0, 4, 0], power: 10 }, { power: 2 }],
});

// One element, without touching the others.
scene.view("lights", 1).set("position", { x: 3, y: 1, z: 0 });`,
      },
    ],
    related: ["struct-class", "struct", "wgsl"],
    aliases: [
      "set",
      "setAll",
      "writeBuffer",
      "uniform writer",
      "mat3x3 padding",
      "reset",
      "SkDefault",
      "gpuBuffer",
      "upload",
      "uniform buffer",
    ],
  },
  {
    slug: "load-shader",
    name: "loadShader()",
    kind: "function",
    summary:
      "Puts a shader imported from a `.slang` file on a device: its module, layouts, bind groups by name, and the stages of its pass struct.",
    syntax: `${importLine("skathi:gpu", "loadShader")}
import shader from "./shaders/blur.slang";

loadShader(device: GPUDevice, shader: ShaderDescriptor): LoadedShader

readonly shader.key: string
readonly shader.revision?: string
readonly shader.entryPoints: { [name: string]: { stage: "vertex" | "fragment" | "compute"; workgroupSize?: [number, number, number] } }
readonly shader.structs: { [name: string]: Struct }
readonly shader.bindGroups: { [group: string]: string[] }
readonly shader.bufferStructs: { [group: string]: { [field: string]: string } }
readonly shader.pass:
  | { kind: "fullscreen"; group: string | null; vertex: string; fragment: string }
  | { kind: "compute"; group: string | null; entryPoint: string; workgroupSize: [number, number, number] }
  | null

readonly loaded.module: GPUShaderModule
readonly loaded.pipelineLayout: GPUPipelineLayout
readonly loaded.bindGroupLayouts: { [group: string]: GPUBindGroupLayout }
loaded.bindGroup(group: string, resources: { [field: string]: GPUBindingResource | GPUBuffer | StructWriter | GPUTlas | Iterable<GPUTextureView> | Iterable<GPUSampler> }, label?: string): GPUBindGroup

readonly loaded.vertex: { module: GPUShaderModule; entryPoint: string }   // IFullscreenPass
readonly loaded.fragment: { module: GPUShaderModule; entryPoint: string } // IFullscreenPass
readonly loaded.compute: { module: GPUShaderModule; entryPoint: string }  // IComputeKernel
loaded.dispatchSize(width: number, height?: number, depth?: number): [number, number, number] // IComputeKernel`,
    notes: [
      "Importing a `.slang` file that declares `[SkShader]` entry points or a pass struct gives its descriptor: the entry points, the structs with the offsets the compiled shader uses (each with a `writer()`), and the fields of each bind group. `loadShader()` makes the module and layouts on a device; the build has compiled the shader already.",
      "The descriptor is the import's default export, and its only one. The build writes a `.slang.d.ts` beside the file that types it, so entry point names, group and field names and the writer each buffer takes are checked by TypeScript. `key` names the compiled set; `revision` is the hash of the source it was compiled from.",
      'Make pipelines with `layout: loaded.pipelineLayout`. A pipeline with that layout and both stages from `loaded.module` can run from the precompiled blobs of a built app; one with `layout: "auto"`, a stage from another module or pipeline `constants` runs from the WGSL. The [GPU shaders guide](/guides/gpu-shaders/#when-a-pipeline-runs-from-wgsl) lists every case.',
      "A block of the same struct has the same layout in every shader, so a bind group made by one loaded shader can be set in the pipelines of another.",
      'A shader that uses a ray query, an array of textures or samplers, `half` values or another feature beyond core WebGPU needs a device created with that feature in `requiredFeatures`; the build lists what it needs, and `[SkFeature("…")]` on an entry point adds one the build cannot tell from the code, such as `float32-filterable`.',
      "`loadShader()` throws a `TypeError` for an argument that is not the import of a `.slang` file, for a shader that binds more groups than the device's `maxBindGroups`, or for a device created without a feature the shader needs (the message names it), `NotFoundError` when the app has no compiled set for it, `NotSupportedError` for a set compiled by an sk of another format or on a host built without WebGPU, and `DataError` for a damaged reflection. Under `sk dev`, `InvalidStateError` means the compiled set and the JS that imported it do not match, as when a save lands while the app loads; the app reloads with the new import, or the message says what to save.",
      "`bindGroup()` takes a group by its name in the shader and its resources by field name. A bare `GPUBuffer` binds whole, or the size of its type where the binding takes a dynamic offset; `{ buffer, offset, size }` binds a range. A `RaytracingAccelerationStructure` field takes a `GPUTlas`, and an array field of textures or samplers an array of views or samplers, as many as the array declares; on a device created with `wgpu-partially-bound-binding-array`, at least one and at most that many.",
      "Where a buffer holds a struct (a block's plain data, a `ConstantBuffer<T>` or a structured buffer of structs, as `bufferStructs` lists them), `bindGroup()` also takes a writer of that struct: it binds the writer's `gpuBuffer(device)` and sends the writer's bytes first. Later writes go to the GPU with `writer.upload(device)`; the bind group stays as it is. TypeScript accepts a writer only of the struct the field holds.",
      "`pass` is the file's `IFullscreenPass` or `IComputeKernel` struct, or `null`. Its `group` is the bind group of the struct's fields, named after the struct in lower camel case (`Bloom` is `bloom`), and `null` for a struct without fields. The build writes the entry points it names.",
      "For an `IFullscreenPass`, `vertex` and `fragment` are the stages of a render pipeline: spread `fragment` and add `targets`. The vertex stage needs no vertex buffers; draw 3 vertices.",
      "For an `IComputeKernel`, `compute` is the stage of a compute pipeline, and `dispatchSize()` gives the workgroup counts that cover a grid of `width` x `height` x `depth` cells, for `dispatchWorkgroups(...counts)`. Each count is the size divided by the workgroup size, rounded up; `height` and `depth` default to 1. A fractional size rounds up as well, a size of 0 gives 0 workgroups, and a negative or non-finite size throws a `TypeError`.",
      "A stage or `dispatchSize()` is only there when the file has that kind of pass struct.",
    ],
    examples: [
      {
        title: "A compute kernel over an image-sized grid",
        lang: "ts",
        code: `import { loadShader } from "skathi:gpu";
import life from "./shaders/life.slang";

declare const device: GPUDevice;
declare const cells: { from: GPUBuffer; to: GPUBuffer };

const shader = loadShader(device, life);
const params = life.structs.Life.writer().set("size", [640, 360]);
const pipeline = device.createComputePipeline({ layout: shader.pipelineLayout, compute: shader.compute });
const group = shader.bindGroup("life", { life: params, from: cells.from, to: cells.to });

const encoder = device.createCommandEncoder();
const pass = encoder.beginComputePass();
pass.setPipeline(pipeline);
pass.setBindGroup(0, group);
pass.dispatchWorkgroups(...shader.dispatchSize(640, 360)); // [80, 45, 1] for [SkWorkgroup(8, 8)]
pass.end();
device.queue.submit([encoder.finish()]);`,
      },
      {
        title: "A fullscreen pass, its parameters changed each frame",
        lang: "ts",
        code: `import { loadShader } from "skathi:gpu";
import grade from "./shaders/grade.slang";

declare const device: GPUDevice;
declare const source: GPUTextureView;
declare const target: GPUTextureView;

const shader = loadShader(device, grade);
const params = grade.structs.Grade.writer(); // starts from the [SkDefault]s
const pipeline = device.createRenderPipeline({
  layout: shader.pipelineLayout,
  vertex: shader.vertex,
  fragment: { ...shader.fragment, targets: [{ format: "rgba8unorm" }] },
});
const group = shader.bindGroup("grade", { grade: params, source, nearest: device.createSampler() });

function frame(gain: number) {
  params.set("gain", gain).upload(device);
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginRenderPass({ colorAttachments: [{ view: target, loadOp: "clear", storeOp: "store" }] });
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, group);
  pass.draw(3);
  pass.end();
  device.queue.submit([encoder.finish()]);
}`,
      },
    ],
    related: ["struct-class", "struct-writer"],
    aliases: [
      "LoadedShader",
      "ShaderDescriptor",
      "dispatchSize",
      "IFullscreenPass",
      "IComputeKernel",
      ".slang import",
      ".slang.d.ts",
      "shader set",
      "pipelineLayout",
    ],
  },
  {
    slug: "gpu-timer",
    name: "GpuTimer",
    kind: "class",
    summary: "Measures how long render and compute passes take on the GPU, with timestamp queries.",
    syntax: `${importLine("skathi:gpu", "GpuTimer")}

new GpuTimer(device: GPUDevice, options?: { passes?: number })

readonly timer.enabled: boolean
timer.pass(label: string): { timestampWrites?: GPURenderPassTimestampWrites }
timer.resolve(encoder: GPUCommandEncoder): void
timer.collect(): Promise<GpuTimes | null>
timer.last: GpuTimes | null
timer.destroy(): void

interface GpuTimes {
  total: number;
  passes: { label: string; ms: number }[];
}`,
    notes: [
      "A timer on a device that was not requested with the `timestamp-query` feature is disabled: `enabled` is `false`, every call does nothing and `last` stays `null`. The same code runs where timing is possible and where it is not.",
      "A frame goes in three steps. `pass(label)` gives an object to spread into the descriptor of each pass to time. `resolve(encoder)` records the readout at the end of the frame, into an encoder that is submitted after it. `collect()`, called after `queue.submit()`, reads the times back.",
      "The times arrive a frame or two late, since reading from the GPU is asynchronous. `collect()` resolves with them and leaves them in `last`.",
      "`total` is the time from the start of the first timed pass to the end of the last, in milliseconds. `passes` has one entry for each label, the longest first; passes that share a label are summed.",
      "`passes` in the options is how many passes one frame can time, 64 by default. `pass()` gives an empty object past that, and the pass runs untimed.",
      "Up to three frames can be on their way back at once. A frame resolved while all three are still out is not timed.",
      "This is the time the GPU spent, which a clock in JS cannot see: `queue.submit()` returns before the work is done.",
    ],
    examples: [
      {
        title: "Time two passes of a frame",
        lang: "ts",
        code: `import { GpuTimer } from "skathi:gpu";

declare const adapter: GPUAdapter;
declare const view: GPUTextureView;
declare function drawScene(pass: GPURenderPassEncoder): void;
declare function drawUi(pass: GPURenderPassEncoder): void;

const timed = adapter.features.has("timestamp-query");
const device = await adapter.requestDevice({ requiredFeatures: timed ? ["timestamp-query"] : [] });
const timer = new GpuTimer(device);

export function frame(): void {
  const encoder = device.createCommandEncoder();

  const scene = encoder.beginRenderPass({
    colorAttachments: [{ view, loadOp: "clear", storeOp: "store" }],
    ...timer.pass("scene"),
  });
  drawScene(scene);
  scene.end();

  const ui = encoder.beginRenderPass({
    colorAttachments: [{ view, loadOp: "load", storeOp: "store" }],
    ...timer.pass("ui"),
  });
  drawUi(ui);
  ui.end();

  timer.resolve(encoder);
  device.queue.submit([encoder.finish()]);
  void timer.collect();

  const times = timer.last;
  if (times) console.log(times.total.toFixed(2), "ms on the GPU", times.passes);
}`,
      },
    ],
    related: ["read-texture", "struct"],
    aliases: ["timestamp-query", "GPU time", "profiler", "timestampWrites", "GPUQuerySet"],
  },
  {
    slug: "read-texture",
    name: "readTexture()",
    kind: "function",
    summary: "Copies the texels of a texture, or of a region of it, from the GPU to memory.",
    syntax: `${importLine("skathi:gpu", "readTexture")}

readTexture(
  device: GPUDevice,
  texture: GPUTexture,
  options?: {
    mipLevel?: number;
    origin?: { x?: number; y?: number; z?: number };
    size?: { width: number; height: number };
  },
): Promise<{ data: Uint8Array; width: number; height: number; bytesPerRow: number; format: GPUTextureFormat }>`,
    notes: [
      "The texture needs the `COPY_SRC` usage.",
      "`data` holds the rows one after another, `bytesPerRow` apart, in the texture's own format. A GPU copy puts each row at a multiple of 256 bytes; `readTexture()` takes that padding out.",
      "With no options it reads the whole first mip level. `origin` and `size` pick a region, and `origin.z` an array layer.",
      "It reads the uncompressed colour formats of 8, 16 and 32 bits to a channel, the packed `rgb10a2unorm`, `rg11b10ufloat` and `rgb9e5ufloat`, and `depth32float` and `depth16unorm`. Another format throws a `TypeError`.",
      "The copy is submitted on its own, after the commands the app has already submitted. Commands still in an encoder that is not submitted are not in the picture.",
    ],
    examples: [
      {
        title: "Save what a render target holds",
        lang: "ts",
        code: `import { readTexture } from "skathi:gpu";

declare const device: GPUDevice;
declare const target: GPUTexture; // rgba8unorm, RENDER_ATTACHMENT | COPY_SRC

export async function snapshot(): Promise<ImageData> {
  const { data, width, height } = await readTexture(device, target);
  return new ImageData(new Uint8ClampedArray(data.buffer), width, height);
}`,
      },
    ],
    related: ["read-buffer", "gpu-timer"],
    aliases: ["copyTextureToBuffer", "readback", "read pixels", "bytesPerRow", "screenshot of a texture"],
  },
  {
    slug: "read-buffer",
    name: "readBuffer()",
    kind: "function",
    summary: "Copies a range of a GPU buffer to memory.",
    syntax: `${importLine("skathi:gpu", "readBuffer")}

readBuffer(device: GPUDevice, buffer: GPUBuffer, byteOffset?: number, byteLength?: number): Promise<ArrayBuffer>`,
    notes: [
      "The buffer needs the `COPY_SRC` usage. It does not need `MAP_READ`: the bytes go through a staging buffer, so this reads a storage or a uniform buffer.",
      "With no range it reads the whole buffer. `byteOffset` must be a multiple of 4.",
      "The result is a copy the app owns. Wrap it in a typed array, or hand it to a struct's `writer()` to change fields in place.",
    ],
    examples: [
      {
        title: "Read what a compute shader wrote",
        lang: "ts",
        code: `import { readBuffer } from "skathi:gpu";

declare const device: GPUDevice;
declare const histogram: GPUBuffer; // STORAGE | COPY_SRC, 256 u32 counts

export async function counts(): Promise<Uint32Array> {
  return new Uint32Array(await readBuffer(device, histogram));
}`,
      },
    ],
    related: ["read-texture", "struct-writer"],
    aliases: ["mapAsync", "readback", "copyBufferToBuffer", "storage buffer"],
  },
]);
