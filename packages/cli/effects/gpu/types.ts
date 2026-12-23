// What a window.gpu shader compiles to: the shader set's reflection file, the descriptor of the module its import
// evaluates to, and the inputs of a compile.

import type { Problem } from "../common/problem";
import type { Backend } from "./backends";
import type { IoVar } from "./reflection";

/** The reflection file's format; a host refuses another. */
export const SET_VERSION = 1;
/** The binding maps a set without blobs would be built with; a set with blobs carries the number redslangc reports. */
export const BINDING_SCHEME = 1;

export type SlangKind = "effect" | "shader" | "module";
export type Stage = "vertex" | "fragment" | "compute";
export type PassKind = "fullscreen" | "compute";
export type WorkgroupSize = [number, number, number];

export interface ShaderSource {
  file: string;
  source: string;
  /** Its name in diagnostics: the app-relative path. */
  sourceName: string;
  /** The name of its set: `<key>.wgsl` and `<key>.json`. */
  key: string;
  /** Files its last compile read that its `import` lines do not show. */
  also?: Iterable<string> | undefined;
}

export interface CompileOptions {
  /** The blobs to build besides the WGSL; none by default. */
  backends?: readonly Backend[] | undefined;
  /** The backends were asked for, not a platform's default: one this machine cannot build for is worth an advisory. */
  asked?: boolean | undefined;
  /** Blobs to take from an earlier run, or to build with {@link CompiledShader.later}. */
  background?: readonly Backend[] | undefined;
}

/** A field type of a JS struct: a WGSL type, a vertex format, an array with its stride, or another struct. */
export type TypeSpec = string | { array: TypeSpec; count: number | null; stride: number } | { struct: string };

export interface StructSpec {
  layout: "uniform" | "storage" | "vertex";
  size: number;
  align: number;
  fields: Array<[name: string, type: TypeSpec, offset: number]>;
  /** A vertex struct's shader locations and step mode. */
  locations?: Record<string, number>;
  stepMode?: "vertex" | "instance";
  /** What `[SkDefault]`, `[SkRange]` and `[SkColor]` say of a field, by its name. */
  hints?: Record<string, FieldHint>;
  /** In the descriptor only: the kinds of buffer the shader binds the struct as, for its writer's buffer usage. */
  bound?: Array<"uniform" | "storage">;
}

export interface FieldHint {
  /** One number per component. */
  default?: number[];
  range?: [number, number];
  color?: true;
}

/** What JS gets of a pass: the names of the entry points the build wrote, and its bind group (null without fields). */
export type SetPass =
  | { kind: "fullscreen"; group: string | null; vertex: string; fragment: string }
  | { kind: "compute"; group: string | null; entryPoint: string; workgroupSize: WorkgroupSize };

export type BindingLayout =
  | { buffer: { type: "uniform" | "storage" | "read-only-storage"; hasDynamicOffset: boolean; minBindingSize: number } }
  | { sampler: { type: "filtering" | "non-filtering" | "comparison" } }
  | {
      texture: {
        sampleType: "float" | "unfilterable-float" | "depth" | "sint" | "uint";
        viewDimension: string;
        multisampled: boolean;
      };
    }
  | { storageTexture: { access: "write-only" | "read-only" | "read-write"; format: string; viewDimension: string } }
  | { externalTexture: Record<string, never> }
  | { accelerationStructure: Record<string, never> };

export interface SetEntry {
  name: string;
  binding: number;
  /** GPUShaderStage bits: every stage that may see the binding, whether or not an entry point of this set does. */
  visibility: number;
  /** The struct a buffer holds, when it holds one. */
  struct?: string;
  layout: BindingLayout;
  /** The elements of a binding array: the layout entry's `count`. */
  count?: number;
}

export interface SetGroup {
  name: string;
  group: number;
  entries: SetEntry[];
}

export interface Varying {
  name: string;
  location?: number;
  builtin?: string;
  type: string;
}

export interface SetEntryPoint {
  name: string;
  stage: Stage;
  workgroupSize?: WorkgroupSize;
  /** The entry point's name in each language its stages exist in. */
  names: { wgsl: string };
  inputs: Varying[];
  outputs: Varying[];
  /** The bindings the entry point reads or writes. */
  bindings: Array<{ group: number; binding: number }>;
  /** What the WGSL entry point takes and returns, and the workgroup memory it uses: what a host checks a pipeline against when it runs a blob. */
  interface: { inputs: IoVar[]; outputs: IoVar[]; workgroupStorage?: number };
}

/** The pipelines a blob was built for: any with the set's layout, or only those with these facts. */
export type BlobPipeline =
  | Record<string, never>
  | { fragmentInputs: number[] | null }
  | { multisampled: boolean }
  | { buffers: unknown[]; points: boolean };

export interface SetBlob {
  entryPoint: string;
  backend: Backend;
  pipeline: BlobPipeline;
  /** The entry point's name in the blob. */
  function: string;
  /** Relative to the sets' folder, like the key. */
  file: string;
  sha256: string;
  /** A DXIL blob's shader model, `5.1` for FXC's DXBC: a D3D12 device runs the highest it covers. */
  shaderModel?: string;
}

/** The reflection file of a shader set. Blobs are listed by entry point, backend and the pipeline they were built for. */
export interface SetReflection {
  version: number;
  header: {
    sourceSha256: string;
    /** Of the set's `.wgsl` as written: a reader can tell it has the pair from one build. */
    wgslSha256: string;
    /** The naga the blobs were translated with; null while a set has none. */
    naga: string | null;
    /** The version of wgpu-hal's binding maps the blobs follow. */
    bindingScheme: number;
    /** The backends with blobs. */
    targets: string[];
    /** Of the pipeline layout every blob is built for, as redslangc normalizes it. */
    layoutHash?: string;
    /** The naga capabilities the WGSL was validated with. */
    capabilities?: string[];
    /** Per backend in `targets`, the fixed translation targets its blobs were built for. */
    facts?: Record<string, Record<string, unknown>>;
  };
  key: string;
  /** The device features the set needs: `loadShader` refuses a device created without them. */
  features?: string[];
  entryPoints: SetEntryPoint[];
  groups: SetGroup[];
  structs: Record<string, StructSpec>;
  /** The file's pass struct. */
  pass?: SetPass;
  blobs: SetBlob[];
}

/** What `defineShader` of skathi:gpu turns into the import's frozen descriptor. */
export interface DescriptorSpec {
  key: string;
  /** The `sourceSha256` of the set compiled with it: in dev, the host refuses a set of another revision. */
  revision: string;
  entryPoints: Record<string, { stage: Stage; workgroupSize?: WorkgroupSize }>;
  structs: Record<string, StructSpec>;
  bindGroups: Record<string, string[]>;
  /** The struct each buffer holds, by group and field, for the groups that have one. */
  bufferStructs: Record<string, Record<string, string>>;
  pass?: SetPass;
}

export interface CompiledShader {
  file: string;
  key: string;
  wgsl: string;
  reflection: SetReflection;
  descriptor: DescriptorSpec;
  dts: string;
  /** The app's modules the compiler loaded, by absolute path. */
  modules: string[];
  warnings: Problem[];
  /** The blob files the reflection lists, by `file`. */
  blobs: Array<{ file: string; code: Uint8Array }>;
  /** Why some backends have no blobs; the shader runs from its WGSL there. */
  advisories: string[];
  /** Builds the blobs {@link CompileOptions.background} asks for, when no earlier run made them. */
  later?: () => Promise<CompiledShader>;
  /** Why the compiler could not validate the WGSL, when it could not: a device may still refuse it. */
  unvalidated?: string;
}
