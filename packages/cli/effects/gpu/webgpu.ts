// WebGPU's tables and default limits, as the shader checks need them.

import type { BindingLayout, Stage } from "./types";

/** GPUShaderStage bits. */
export const STAGE_BITS: Array<[bit: number, stage: Stage]> = [
  [1, "vertex"],
  [2, "fragment"],
  [4, "compute"],
];
export const ALL_STAGES = 1 | 2 | 4;
export const NOT_VERTEX = 2 | 4;

/** WebGPU's storage texture formats. */
export const STORAGE_FORMATS: ReadonlySet<string> = new Set([
  ...["r8", "rg8", "rgba8"].flatMap((c) => ["unorm", "snorm", "uint", "sint"].map((t) => `${c}${t}`)),
  "bgra8unorm",
  ...["r16", "rg16", "rgba16"].flatMap((c) => ["uint", "sint", "float"].map((t) => `${c}${t}`)),
  ...["r32", "rg32", "rgba32"].flatMap((c) => ["uint", "sint", "float"].map((t) => `${c}${t}`)),
  "rgb10a2uint",
  "rgb10a2unorm",
  "rg11b10ufloat",
]);

/** The formats WebGPU lets one binding both read and write. */
export const READ_WRITE_FORMATS: ReadonlySet<string> = new Set(["r32float", "r32uint", "r32sint"]);

/** The storage texture formats Slang's WGSL output can declare, which `[SkFormat]` takes. */
export const SLANG_FORMATS: readonly string[] = [
  ...["rgba8unorm", "rgba8snorm", "rgba8uint", "rgba8sint", "bgra8unorm"],
  ...["rgba16uint", "rgba16sint", "rgba16float"],
  ...["r32", "rg32", "rgba32"].flatMap((c) => ["uint", "sint", "float"].map((t) => `${c}${t}`)),
];

/** The normalized vertex formats `[SkNormalized]` names. */
export const NORMALIZED_VERTEX_FORMATS: ReadonlySet<string> = new Set(
  ["unorm8", "snorm8", "unorm16", "snorm16"].flatMap((f) => [`${f}x2`, `${f}x4`]),
);

/** The vertex format of each WGSL type a vertex field may have. */
export const VERTEX_FORMATS: Record<string, string> = {
  ...Object.fromEntries(
    [
      ["f32", "float32"],
      ["i32", "sint32"],
      ["u32", "uint32"],
    ].flatMap(([wgsl, format]) => [[wgsl, format], ...[2, 3, 4].map((n) => [`vec${n}<${wgsl}>`, `${format}x${n}`])]),
  ),
  "vec2<f16>": "float16x2",
  "vec4<f16>": "float16x4",
};

/** The texture shapes a binding can have, by Slang's base shape. */
export const VIEW_DIMENSION: Record<string, string> = {
  texture1D: "1d",
  texture2D: "2d",
  texture3D: "3d",
  textureCube: "cube",
};

/** WebGPU's default compute workgroup limits, which a device need not raise. */
export const WORKGROUP_LIMITS = { x: 256, y: 256, z: 64, invocations: 256 };

/** WebGPU's default per-stage limits, which a device without raised limits enforces on a pipeline layout. */
export const STAGE_LIMITS: Array<{ what: string; limit: string; max: number; count: (l: BindingLayout) => number }> = [
  {
    what: "sampled textures",
    limit: "maxSampledTexturesPerShaderStage",
    max: 16,
    count: (l) => ("texture" in l ? 1 : "externalTexture" in l ? 4 : 0),
  },
  {
    what: "samplers",
    limit: "maxSamplersPerShaderStage",
    max: 16,
    count: (l) => ("sampler" in l || "externalTexture" in l ? 1 : 0),
  },
  {
    what: "storage buffers",
    limit: "maxStorageBuffersPerShaderStage",
    max: 8,
    count: (l) => ("buffer" in l && l.buffer.type !== "uniform" ? 1 : 0),
  },
  {
    what: "storage textures",
    limit: "maxStorageTexturesPerShaderStage",
    max: 4,
    count: (l) => ("storageTexture" in l ? 1 : 0),
  },
  {
    what: "uniform buffers",
    limit: "maxUniformBuffersPerShaderStage",
    max: 12,
    count: (l) => (("buffer" in l && l.buffer.type === "uniform") || "externalTexture" in l ? 1 : 0),
  },
];

/** Writable storage is left out of the vertex stage; every other binding is visible to all of them. */
export const visibilityOf = (l: BindingLayout): number =>
  ("buffer" in l && l.buffer.type === "storage") || ("storageTexture" in l && l.storageTexture.access !== "read-only")
    ? NOT_VERTEX
    : ALL_STAGES;
