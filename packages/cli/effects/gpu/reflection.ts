// redslangc's request form for window.gpu shaders, and the parts of Slang's reflection the build reads.

import { type Attribute, type CompilerMessage, runCompiler, ShaderCompilerError } from "../redslangc";

export interface RBinding {
  kind?: string;
  index?: number;
  offset?: number;
  size?: number;
}

export interface RType {
  kind?: string;
  name?: string;
  scalarType?: string;
  elementType?: RType;
  elementCount?: number;
  rowCount?: number;
  columnCount?: number;
  fields?: RField[];
  userAttribs?: Attribute[];
  resultType?: RType;
  baseShape?: string;
  access?: string;
  array?: boolean;
  multisample?: boolean;
  /** A depth texture. */
  shadow?: boolean;
  containerVarLayout?: { binding?: RBinding; bindings?: RBinding[] };
}

export interface RField {
  name: string;
  type?: RType;
  binding?: RBinding;
  userAttribs?: Attribute[];
  semanticName?: string;
}

export interface REntry {
  name: string;
  stage: string;
  parameters?: RField[];
  result?: RField;
  userAttribs?: Attribute[];
  threadGroupSize?: number[];
}

export interface Reflection {
  parameters?: RField[];
  entryPoints?: REntry[];
}

/** A WGSL type as naga reads it. */
export type WType =
  | { kind: "scalar"; scalar: string }
  | { kind: "vector"; scalar: string; length: number }
  | { kind: "matrix"; columns: number; rows: number; scalar: string }
  | { kind: "atomic"; scalar: string }
  | { kind: "array"; element: WType; count: number | null; stride: number }
  | { kind: "binding-array"; element: WType; count: number | null }
  | { kind: "struct"; name: string }
  | { kind: "opaque"; name: string; params: string[] };

export interface WStruct {
  size: number;
  align: number;
  members: Array<{ name: string; type: WType; offset: number }>;
}

export interface WGlobal {
  name: string;
  /** `uniform`, `storage`, `workgroup`, …; null for a texture or sampler. */
  space: string | null;
  access: string | null;
  group: number | null;
  binding: number | null;
  type: WType;
  /** Bytes, a runtime-sized array counting one element; null when an override sizes it. */
  size: number | null;
}

/** A value an entry point takes or returns: a user-defined one at a location, or a builtin. */
export type IoVar =
  { location: number; type: string; interpolate?: string; blendSrc?: number } | { builtin: string; type: string };

export interface WEntryPoint {
  name: string;
  stage: string;
  inputs: IoVar[];
  outputs: IoVar[];
  bindings: Array<{ group: number; binding: number }>;
  /** As wgpu counts it: each workgroup variable it uses, rounded up to 16 bytes; null when an override sizes one. */
  "workgroup-storage": number | null;
}

/** A texture a sampling builtin reads, and the sampler it reads it with. */
export interface WSample {
  texture: string;
  sampler: string | null;
  function: string;
  compare: boolean;
}

/** What naga reads of the WGSL Slang emits. */
export interface WgslReflection {
  structs: Record<string, WStruct>;
  globals: WGlobal[];
  "entry-points": WEntryPoint[];
  samples: WSample[];
}

/** The type of one element of a binding array, or the type itself. */
export const elementOf = (t: WType): WType => (t.kind === "binding-array" ? t.element : t);

/** A declaration as Slang reads it, where it is written. */
export interface Declaration {
  kind: "struct" | "func" | "module" | "generic" | "variable" | "namespace" | "enum";
  name: string;
  file?: string;
  line?: number;
  column?: number;
  userAttribs?: Attribute[];
  /** A variable's type, by its full name through aliases. */
  type?: string;
  /** The requested interfaces a struct conforms to. */
  conforms?: string[];
  children?: Declaration[];
}

/** A module the compile loaded; `file` is the source name, a library module's path, or an absolute path. */
export interface DeclaredModule {
  name: string;
  file: string;
  declarations: Declaration[];
}

export interface Message extends CompilerMessage {
  /** Located at the shader's call into a core module function that refused it. */
  call?: true;
}

export interface RunResult {
  ok: boolean;
  wgsl: string | null;
  reflection: Reflection | null;
  /** What naga reads of `wgsl`, or why naga refuses it; null when the request did not ask for it. */
  wgslReflection: ({ ok: true } & WgslReflection) | { ok: false; error: string } | null;
  /** Null when the request did not ask for them. */
  declarations: DeclaredModule[] | null;
  messages: Message[];
  diagnostics: string;
  codegen: unknown;
}

/** Runs one redslangc request: a Slang compile, a `codegen` of WGSL into blobs, or both. */
export async function redslangc(compiler: string, request: object, idle = false): Promise<RunResult> {
  let out;
  try {
    out = await runCompiler(compiler, ["--request", "-"], JSON.stringify(request), idle);
  } catch (e) {
    if (
      e instanceof ShaderCompilerError &&
      /unknown field `(?:wgsl-reflection|declarations|interface)`/.test(e.message)
    ) {
      throw new ShaderCompilerError(
        `${compiler} is too old for window.gpu shaders, which need its declarations: update @skathi-native/cli, ` +
          "or unset SK_REDSLANGC if it points at an older redslangc",
      );
    }
    throw e;
  }
  return {
    ...out,
    wgsl: typeof out.json.wgsl === "string" ? out.json.wgsl : null,
    reflection: (out.json.reflection as Reflection | null) ?? null,
    wgslReflection: (out.json["wgsl-reflection"] as RunResult["wgslReflection"] | undefined) ?? null,
    declarations: (out.json.declarations as { modules: DeclaredModule[] } | null | undefined)?.modules ?? null,
    codegen: out.json.codegen ?? null,
  };
}

/** The smallest WGSL a codegen request can translate, for probing what a compiler builds. */
export const PROBE_WGSL = "@compute @workgroup_size(1) fn main() {}";
export const EMPTY_LAYOUT = { bindGroupLayouts: [], immediateSize: 0 };

const SCALAR: Record<string, string> = { float32: "f32", int32: "i32", uint32: "u32", float16: "f16" };

/** A reflected scalar or vector as its WGSL type; null for any other type. */
export function reflectedText(t: RType | undefined): string | null {
  if (t?.kind === "scalar") return SCALAR[t.scalarType ?? ""] ?? null;
  if (t?.kind === "vector") {
    const scalar = SCALAR[t.elementType?.scalarType ?? ""];
    return scalar ? `vec${t.elementCount}<${scalar}>` : null;
  }
  return null;
}
