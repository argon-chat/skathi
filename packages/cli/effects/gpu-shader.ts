// window.gpu shaders: a `.slang` file with `[SkShader]` functions or a pass struct, imported from JS. redslangc
// compiles it to WGSL; the reflection of the WGSL target gives names and attributes, and the emitted WGSL gives
// the binding types and, by WGSL's layout rules, every offset. The result is a shader set (the WGSL, a
// reflection file and the backend blobs redslangc translates the WGSL into, all keyed by the import), the module
// the import evaluates to and its `.d.ts`.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, sep } from "node:path";
import { codeOf, EffectsError, formatProblems, parseDefault, STD_MODULES, type Problem } from "./compile";
import { resolveCompiler, ShaderCompilerError } from "./redslangc";
import {
  callsOf,
  elementOf,
  type IoVar,
  Layout,
  namesIn,
  parseEntryPoints,
  parseFunctions,
  parseType,
  parseWgsl,
  type WGlobal,
  type WType,
} from "./wgsl-layout";

/** The reflection file's format; a host refuses another. */
export const SET_VERSION = 1;
/** The binding maps a set without blobs would be built with; a set with blobs carries the number redslangc reports. */
export const BINDING_SCHEME = 1;

/** A blob format: SPIR-V for Vulkan, DXIL for DX12, a metallib for Metal. */
export type Backend = "spirv" | "dxil" | "metallib";
export const BACKENDS: readonly Backend[] = ["spirv", "dxil", "metallib"];
const BLOB_EXT: Record<Backend, string> = { spirv: "spv", dxil: "dxil", metallib: "metallib" };
const BLOB_NAME: Record<Backend, string> = { spirv: "SPIR-V", dxil: "DXIL", metallib: "metallib" };
const BLOB_API: Record<Backend, string> = { spirv: "Vulkan", dxil: "DX12", metallib: "Metal" };

/**
 * The blobs `sk build` makes for a target platform by default: those its host runs. Metallibs only on a Mac, the one
 * system with the Metal toolchain.
 */
export const platformBackends = (platform: string, host: string = process.platform): Backend[] =>
  platform === "linux"
    ? ["spirv"]
    : platform === "windows"
      ? ["dxil"]
      : platform === "macos" && host === "darwin"
        ? ["metallib"]
        : [];

/** The blobs to build, and whether they were asked for rather than a platform's default. */
export interface BlobBackends {
  backends: Backend[];
  asked: boolean;
}

/**
 * The blobs to build: `defaults`, unless `SK_SHADER_BLOBS` (or the flag that passes it on) says otherwise:
 * `0` for none, or a list such as `spirv,dxil`. `sk dev` builds none by default, so a save recompiles only the WGSL.
 */
export function shaderBackends(defaults: readonly Backend[], env = process.env.SK_SHADER_BLOBS): BlobBackends {
  const text = env?.trim().toLowerCase();
  if (text === undefined || text === "") return { backends: [...defaults], asked: false };
  if (text === "0" || text === "off" || text === "none") return { backends: [], asked: true };
  const named = text.split(",").map((s) => s.trim());
  const unknown = named.filter((n) => !(BACKENDS as readonly string[]).includes(n));
  if (unknown.length) {
    throw new Error(
      `SK_SHADER_BLOBS=${env}: ${unknown.join(", ")} ${unknown.length > 1 ? "are" : "is"} not a blob format; ` +
        `set it to 0, or to a list of ${BACKENDS.join(", ")}`,
    );
  }
  return { backends: BACKENDS.filter((b) => named.includes(b)), asked: true };
}

export const GPU_PRELUDE = join(import.meta.dir, "sk.gpu.slang");

/** The modules only window.gpu shaders import: `sk/gpu/pack.slang` is `import sk.gpu.pack;`. */
export const GPU_MODULES: Array<[name: string, file: string]> = readdirSync(join(import.meta.dir, "sk", "gpu"))
  .filter((f) => f.endsWith(".slang"))
  .sort()
  .map((f) => [`sk.gpu.${f.slice(0, -".slang".length)}`, join(import.meta.dir, "sk", "gpu", f)]);

export type SlangKind = "effect" | "shader" | "module";
export type Stage = "vertex" | "fragment" | "compute";

const ALL_STAGES = 1 | 2 | 4;
const NOT_VERTEX = 2 | 4;

const readText = (file: string): string => readFileSync(file, "utf8").replace(/\r\n/g, "\n");
const sha256 = (data: string | Uint8Array): string => createHash("sha256").update(data).digest("hex");
const posix = (p: string) => p.split(sep).join("/");
const escape = (name: string) => name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const byText = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/** Splits `a, f(b, c), d` at its top-level commas. */
function topLevel(text: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "(") depth++;
    else if (text[i] === ")") depth--;
    else if (text[i] === "," && depth === 0) {
      out.push(text.slice(start, i).trim());
      start = i + 1;
    }
  }
  out.push(text.slice(start).trim());
  return out;
}

function position(source: string, index: number): { line: number; column: number } {
  const before = source.slice(0, Math.max(0, index));
  const line = before.split("\n").length;
  return { line, column: index - before.lastIndexOf("\n") };
}

const problemAt = (file: string, source: string, index: number, message: string): Problem => ({
  severity: "error",
  file,
  ...(index < 0 ? { line: 0, column: 0 } : position(source, index)),
  message,
});

const EFFECT = /\[\s*SkEffect\s*\(/;
const SHADER = /\[\s*SkShader\s*\(/;
const PRELUDE_IMPORT = /\bimport\s+(sk|sk\.sample)\s*;/g;

export type PassKind = "fullscreen" | "compute";
const PASS_INTERFACES: Record<string, PassKind> = { IFullscreenPass: "fullscreen", IComputeKernel: "compute" };

interface DeclaredPass {
  struct: string;
  kind: PassKind;
  /** Where its `struct` keyword is. */
  index: number;
  /** Why the build cannot write stages for it, if it cannot. */
  refused?: string;
}

/** `code` (from `codeOf`) with the text of its string literals blanked too. */
const withoutStrings = (code: string): string =>
  code.replace(/"(?:[^"\\\n]|\\.)*"/g, (m) => `"${" ".repeat(m.length - 2)}"`);

/** The structs (and extensions) that conform to a pass interface, once per interface. */
function declaredPasses(code: string): DeclaredPass[] {
  const out: DeclaredPass[] = [];
  const bare = withoutStrings(code);
  const re = /\b(struct|extension)\s+([A-Za-z_]\w*)\s*(<[^{};]*>)?\s*:\s*([^{};]*)\{/g;
  for (const m of bare.matchAll(re)) {
    const [keyword, struct, generic] = [m[1]!, m[2]!, m[3]];
    const depth = [...bare.slice(0, m.index)].reduce((d, c) => d + (c === "{" ? 1 : c === "}" ? -1 : 0), 0);
    const refused =
      keyword === "extension"
        ? `an extension cannot make ${struct} a pass: declare \`struct ${struct} : …\` with the pass interface itself`
        : generic
          ? `${struct} is generic, and a pass struct is not: the build needs one concrete type to bind and run`
          : depth > 0
            ? `${struct} is declared inside a namespace or another type: declare a pass struct at the top level of the file`
            : undefined;
    for (const base of topLevel(m[4]!)) {
      const kind = PASS_INTERFACES[base.replace(/^sk\.gpu\./, "")];
      if (kind) out.push({ struct, kind, index: m.index, ...(refused ? { refused } : {}) });
    }
  }
  return out;
}

const GPU_ATTRIBUTE =
  /\[\s*(SkShader|SkWorkgroup|SkFormat|SkUnfilterable|SkNonFiltering|SkDynamic|SkVertex|SkInstance|SkNormalized)\b/g;

/**
 * An app's `.slang` by its content: an `[SkEffect]` struct is a CSS effect, `[SkShader]` functions or a pass
 * struct a window.gpu shader, neither a module others import. The problems are the rules every app file keeps.
 */
export function classify(file: string, source: string): { kind: SlangKind; problems: Problem[] } {
  const code = codeOf(source);
  const effect = EFFECT.exec(code);
  const shader = SHADER.exec(code);
  const passes = declaredPasses(code);
  const problems: Problem[] = [];
  if (effect && (shader || passes.length)) {
    problems.push(
      problemAt(
        file,
        source,
        shader?.index ?? passes[0]!.index,
        shader
          ? "this file declares a CSS effect ([SkEffect]) and window.gpu entry points ([SkShader]); put each in a file of its own"
          : `this file declares a CSS effect ([SkEffect]) and a window.gpu pass (${passes[0]!.struct}); put each in a file of its own`,
      ),
    );
  }
  for (const p of passes) if (p.refused) problems.push(problemAt(file, source, p.index, p.refused));
  for (const p of passes.slice(1)) {
    problems.push(
      problemAt(
        file,
        source,
        p.index,
        p.index === passes[0]!.index
          ? `${p.struct} is an IFullscreenPass and an IComputeKernel; a pass struct is one of them`
          : `${p.struct} is a second pass in this file, after ${passes[0]!.struct}: a file holds one pass struct, in every #if branch too, so move it to a file of its own`,
      ),
    );
  }
  for (const m of code.matchAll(/\[\s*shader\s*\(/g)) {
    problems.push(
      problemAt(
        file,
        source,
        m.index,
        'Slang\'s [shader(...)] does not make an entry point here: mark the function [SkShader("vertex")], [SkShader("fragment")] or [SkShader("compute")] (import sk.gpu)',
      ),
    );
  }
  for (const m of code.matchAll(/\[\s*numthreads\s*\(/g)) {
    problems.push(
      problemAt(
        file,
        source,
        m.index,
        "Slang's [numthreads(...)] is not read here: give the compute entry point [SkWorkgroup(x, y, z)] (import sk.gpu)",
      ),
    );
  }
  if (!effect && !/\bimport\s+sk\.gpu\s*;/.test(code)) {
    for (const m of code.matchAll(GPU_ATTRIBUTE)) {
      problems.push(
        problemAt(
          file,
          source,
          m.index,
          `[${m[1]}] is declared by sk.gpu, and without \`import sk.gpu;\` in this file Slang drops it silently: add the import`,
        ),
      );
    }
  }
  const kind: SlangKind = effect ? "effect" : shader || passes.length ? "shader" : "module";
  if (kind === "shader") {
    for (const m of code.matchAll(PRELUDE_IMPORT))
      problems.push(problemAt(file, source, m.index, preludeMessage(m[1]!)));
  }
  return { kind, problems };
}

function preludeMessage(module: string): string {
  return module === "sk"
    ? "`sk` is the prelude of CSS effects and a window.gpu shader cannot import it: import sk.gpu, and sk.math, sk.color, sk.blend, sk.ease, sk.light, sk.noise, sk.sdf or sk.tone for their functions"
    : "`sk.sample` reads the inputs of a CSS effect and a window.gpu shader cannot import it";
}

interface ScannedEntry {
  name: string;
  stage: Stage;
  index: number;
  /** Where the `[SkShader(...)]` attribute ends. */
  markerEnd: number;
  /** Where the function's name is. */
  nameIndex: number;
  /** Written by the build for a pass struct; the indices are the struct's. */
  generated?: boolean;
}

/** The global the build declares for a pass struct's fields. */
const PASS_BLOCK = "sk_pass";

interface ScannedPass extends DeclaredPass {
  /** Its bind group's name in JS. */
  group: string;
  entries: Array<{ name: string; stage: Stage }>;
  /** The `[SkWorkgroup(...)]` on a kernel, its sizes as written. */
  workgroup: { index: number; length: number; size: string[] } | null;
}

/** `HDRTone` → `hdrTone`. */
const lowerCamel = (name: string): string => {
  const head = /^[A-Z]+(?=[A-Z][a-z]|[^A-Za-z]|$)|^[A-Z]/.exec(name)?.[0] ?? "";
  return head.toLowerCase() + name.slice(head.length);
};

const WORKGROUP = /\[\s*SkWorkgroup\s*\(((?:[^()]|\([^()]*\))*)\)\s*\]/g;

/** The file's pass struct, if it has one, with the names of the entry points the build writes for it. */
function scanPass(file: string, source: string): { pass: ScannedPass | null; problems: Problem[] } {
  const code = withoutStrings(codeOf(source));
  const declared = declaredPasses(code)[0];
  if (!declared) return { pass: null, problems: [] };
  const problems: Problem[] = [];
  const at = (index: number, message: string) => problems.push(problemAt(file, source, index, message));
  const before = Math.max(code.lastIndexOf(";", declared.index), code.lastIndexOf("}", declared.index)) + 1;
  const attribute = [...code.slice(before, declared.index).matchAll(WORKGROUP)].at(-1);
  let workgroup: ScannedPass["workgroup"] = null;
  if (attribute) {
    const index = before + attribute.index;
    const size = topLevel(attribute[1]!);
    if (declared.kind === "fullscreen") {
      at(index, `[SkWorkgroup] is for compute, and ${declared.struct} is an IFullscreenPass`);
    } else if (size.length > 3 || size.some((a) => !a)) {
      at(index, "[SkWorkgroup(x, y, z)] takes one to three sizes");
    } else {
      while (size.length < 3) size.push("1");
      workgroup = { index, length: attribute[0].length, size };
    }
  } else if (declared.kind === "compute") {
    at(
      declared.index,
      `${declared.struct} is an IComputeKernel and needs [SkWorkgroup(x, y, z)] on the struct: whole numbers of 1 or more (y and z default to 1)`,
    );
  }
  const group = lowerCamel(declared.struct);
  const entries: ScannedPass["entries"] =
    declared.kind === "fullscreen"
      ? [
          { name: `${group}Vertex`, stage: "vertex" },
          { name: `${group}Fragment`, stage: "fragment" },
        ]
      : [{ name: `${group}Kernel`, stage: "compute" }];
  return { pass: { ...declared, group, entries, workgroup }, problems };
}

/** The global names the build declares or imports for a pass, which the shader must leave to it. */
const injectedNames = (pass: ScannedPass): string[] =>
  pass.kind === "fullscreen" ? [PASS_BLOCK, "FullscreenVarying", "fullscreenVertex"] : [PASS_BLOCK];

/**
 * Where `code` declares `name` at module scope (a type, a function or a variable), or -1: a field or a local
 * of that name cannot clash with what the build declares. Any use of a reserved `sk_` name counts.
 */
function declarationOf(code: string, name: string): number {
  const n = escape(name);
  if (name.startsWith("sk_")) return new RegExp(`\\b${n}\\b`).exec(code)?.index ?? -1;
  const bare = withoutStrings(code);
  const patterns = [
    new RegExp(`\\b(?:struct|class|interface|enum|typealias|typedef|namespace)\\s+${n}\\b`, "g"),
    new RegExp(`(?<![\\w.])(?!(?:return|else|case)\\b)[A-Za-z_]\\w*(?:<[^<>;{}()]*>)?\\s+${n}\\s*[(;=\\[,:]`, "g"),
  ];
  // Braces and parentheses both: a parameter is no more module scope than a field.
  const depthAt = (index: number) => {
    let depth = 0;
    for (let i = 0; i < index; i++) depth += "{(".includes(bare[i]!) ? 1 : "})".includes(bare[i]!) ? -1 : 0;
    return depth;
  };
  const found = patterns
    .flatMap((re) => [...bare.matchAll(re)])
    .filter((m) => depthAt(m.index) === 0)
    .sort((a, b) => a.index - b.index)[0];
  return found ? found.index + found[0].lastIndexOf(name) : -1;
}

/** The stages the build writes for a pass, appended to the file after its last line. */
function passStages(pass: ScannedPass): string {
  if (pass.kind === "fullscreen") {
    const [vertex, fragment] = pass.entries;
    return (
      "\nimport sk.gpu.fullscreen;\n" +
      `[shader("vertex")]\nFullscreenVarying ${vertex!.name}(uint sk_vertex : SV_VertexID)\n{\n` +
      "    return fullscreenVertex(sk_vertex);\n}\n" +
      `[shader("fragment")]\nfloat4 ${fragment!.name}(FullscreenVarying sk_v) : SV_Target\n{\n` +
      `    PassInput sk_in;\n    sk_in.uv = sk_v.uv;\n    sk_in.px = sk_v.position.xy;\n    return ${PASS_BLOCK}.shade(sk_in);\n}\n`
    );
  }
  return (
    `\n[shader("compute")]\n[numthreads(${pass.workgroup?.size.join(", ") ?? "1, 1, 1"})]\n` +
    `void ${pass.entries[0]!.name}(uint3 sk_id : SV_DispatchThreadID)\n{\n    ${PASS_BLOCK}.run(sk_id);\n}\n`
  );
}

const ENTRY = /\[\s*SkShader\s*\(\s*"([^"]*)"\s*\)\s*\]((?:\s*\[[^\]]*\])*)\s*[^;{}()=]*?\b([A-Za-z_]\w*)\s*\(/g;
const MARKER = /^\[\s*SkShader\s*\(\s*"[^"]*"\s*\)\s*\]/;

/** The `[SkShader]` functions as written, before the preprocessor: a name may be marked in each branch of an `#if`. */
function scanEntries(file: string, source: string): { entries: ScannedEntry[]; problems: Problem[] } {
  const entries: ScannedEntry[] = [];
  const problems: Problem[] = [];
  for (const m of codeOf(source).matchAll(ENTRY)) {
    const stage = m[1]!;
    if (stage !== "vertex" && stage !== "fragment" && stage !== "compute") {
      problems.push(
        problemAt(file, source, m.index, `[SkShader("${stage}")]: the stage is "vertex", "fragment" or "compute"`),
      );
      continue;
    }
    const name = m[3]!;
    if (entries.some((e) => e.name === name && e.stage !== stage)) {
      problems.push(
        problemAt(file, source, m.index, `\`${name}\` is marked [SkShader] twice; an entry point has one stage`),
      );
      continue;
    }
    const markerEnd = m.index + MARKER.exec(m[0])![0].length;
    entries.push({ name, stage, index: m.index, markerEnd, nameIndex: m.index + m[0].lastIndexOf(name) });
  }
  return { entries, problems };
}

interface Insertion {
  line: number;
  column: number;
  length: number;
}

/** Where an attribute is written, by line and columns of the file as written. */
interface Span {
  line: number;
  from: number;
  to: number;
}

/** WebGPU's storage texture formats by the names Slang's `[format]` gives them. */
const SLANG_FORMAT: Record<string, string> = {
  rgba8unorm: "rgba8",
  rgba8snorm: "rgba8_snorm",
  rgba8uint: "rgba8ui",
  rgba8sint: "rgba8i",
  bgra8unorm: "bgra8",
  rgba16uint: "rgba16ui",
  rgba16sint: "rgba16i",
  rgba16float: "rgba16f",
  r32uint: "r32ui",
  r32sint: "r32i",
  r32float: "r32f",
  rg32uint: "rg32ui",
  rg32sint: "rg32i",
  rg32float: "rg32f",
  rgba32uint: "rgba32ui",
  rgba32sint: "rgba32i",
  rgba32float: "rgba32f",
};

/**
 * The source Slang compiles: `[shader]` after each `[SkShader]`, `[numthreads]` after the `[SkWorkgroup]` of
 * each compute entry point and `[format]` after each `[SkFormat]`, so Slang itself knows the entry points,
 * the workgroup size and the texel format. Each goes on the line of the attribute it follows; `insertions`
 * maps diagnostics back. A pass struct's block goes before the file, so it is bind group 0, and its stages
 * after the last line, where `wrapperLine` starts.
 */
function lower(
  file: string,
  source: string,
  entries: ScannedEntry[],
  pass: ScannedPass | null,
): { text: string; insertions: Insertion[]; workgroups: Span[]; problems: Problem[]; wrapperLine: number } {
  if (pass?.workgroup) {
    const { index, length } = pass.workgroup;
    source = source.slice(0, index) + " ".repeat(length) + source.slice(index + length);
  }
  const code = codeOf(source);
  const problems: Problem[] = [];
  const workgroups: Span[] = [];
  const adds: Array<{ at: number; text: string }> = entries.map((e) => ({
    at: e.markerEnd,
    text: `[shader("${e.stage}")]`,
  }));
  for (const m of code.matchAll(WORKGROUP)) {
    const end = m.index + m[0].length;
    const entry = entries
      .filter((e) => e.nameIndex > end && !/[;{}]/.test(code.slice(end, e.nameIndex)))
      .sort((a, b) => a.nameIndex - b.nameIndex)[0];
    if (entry?.stage !== "compute") continue;
    const size = topLevel(m[1]!);
    if (size.length > 3 || size.some((a) => !a)) {
      problems.push(problemAt(file, source, m.index, "[SkWorkgroup(x, y, z)] takes one to three sizes"));
      continue;
    }
    while (size.length < 3) size.push("1");
    const start = position(source, m.index);
    workgroups.push({ line: start.line, from: start.column, to: position(source, end).column });
    adds.push({ at: end, text: `[numthreads(${size.join(", ")})]` });
  }
  for (const m of code.matchAll(/\[\s*SkFormat\s*\(\s*"([^"]*)"\s*\)\s*\]/g)) {
    const slang = SLANG_FORMAT[m[1]!];
    if (!slang) {
      const supported = Object.keys(SLANG_FORMAT).join(", ");
      problems.push(
        problemAt(
          file,
          source,
          m.index,
          STORAGE_FORMATS.has(m[1]!)
            ? `[SkFormat("${m[1]}")]: WebGPU can store to ${m[1]} where the device allows it, but Slang's WGSL output cannot declare it; use one of ${supported}`
            : `[SkFormat("${m[1]}")] is not a storage texture format of WebGPU; use one of ${supported}`,
        ),
      );
      continue;
    }
    adds.push({ at: m.index + m[0].length, text: `[format("${slang}")]` });
  }
  adds.sort((a, b) => a.at - b.at);
  let text = "";
  let from = 0;
  const insertions: Insertion[] = [];
  for (const a of adds) {
    text += source.slice(from, a.at) + a.text;
    from = a.at;
    insertions.push({ ...position(source, a.at), length: a.text.length });
  }
  text += source.slice(from);
  const wrapperLine = text.split("\n").length + 1;
  if (!pass) return { text, insertions, workgroups, problems, wrapperLine };
  // Above the file's first line, so no `#if` or macro of the file can take it in, and first, so it is group 0;
  // `#line 1` gives the file its own line numbers back.
  const block = `ParameterBlock<${pass.struct}> ${PASS_BLOCK};\n#line 1\n`;
  return { text: block + text + passStages(pass), insertions, workgroups, problems, wrapperLine };
}

/** A column of the lowered source on `line`, as a column of the file as written. */
function columnOf(insertions: Insertion[], line: number, column: number): number {
  let shift = 0;
  for (const i of insertions) {
    if (i.line !== line || column - shift <= i.column) continue;
    if (column - shift < i.column + i.length) return i.column;
    shift += i.length;
  }
  return column - shift;
}

interface Attribute {
  name: string;
  arguments: unknown[];
}
interface RBinding {
  kind?: string;
  index?: number;
  offset?: number;
  size?: number;
}
interface RType {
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
  containerVarLayout?: { binding?: RBinding; bindings?: RBinding[] };
}
interface RField {
  name: string;
  type?: RType;
  binding?: RBinding;
  userAttribs?: Attribute[];
  semanticName?: string;
}
interface REntry {
  name: string;
  stage: string;
  parameters?: RField[];
  result?: RField;
  userAttribs?: Attribute[];
  threadGroupSize?: number[];
}
interface Reflection {
  parameters?: RField[];
  entryPoints?: REntry[];
}
interface Message {
  severity: Problem["severity"];
  file: string | null;
  line: number | null;
  column: number | null;
  code?: number | null;
  message: string;
  /** Located at the shader's call into a core module function that refused it. */
  call?: true;
}
interface RunResult {
  ok: boolean;
  wgsl: string | null;
  reflection: Reflection | null;
  messages: Message[];
  diagnostics: string;
  codegen: unknown;
}

const attr = (attrs: Attribute[] | undefined, name: string) => attrs?.find((a) => a.name === name);

const STUBS: Record<string, string> = {
  sk: '#error "sk is the CSS effect prelude"\nmodule sk;\n',
  "sk.sample": '#error "sk.sample is part of the CSS effect prelude"\nmodule "sk.sample";\n',
};

let library: Record<string, string> | null = null;

/**
 * What `import` finds by name: sk.gpu and its modules, the shared function modules, and stand-ins that refuse the
 * effect prelude.
 */
function libraryModules(): Record<string, string> {
  if (library) return library;
  library = { ...STUBS, "sk.gpu": readText(GPU_PRELUDE) };
  for (const [name, file] of [...STD_MODULES, ...GPU_MODULES]) if (name !== "sk.sample") library[name] = readText(file);
  return library;
}

const IMPORT =
  /(?:\b(?:__exported\s+)?import|\b__include)\s+(?:"([^"]+)"|([A-Za-z_][\w.]*))\s*;|#\s*include\s*"([^"]+)"/g;

/** The app's own modules a shader imports, directly or through each other, and the files it names that do not exist. */
export function shaderModules(file: string, source: string): { helpers: Map<string, string>; missing: string[] } {
  const known = libraryModules();
  const helpers = new Map<string, string>();
  const missing: string[] = [];
  const queue: Array<[string, string]> = [[file, source]];
  for (let next = queue.shift(); next; next = queue.shift()) {
    const [from, text] = next;
    const dirs = [...new Set([dirname(from), dirname(file)])];
    for (const m of codeOf(text).matchAll(IMPORT)) {
      const name = m[2];
      if (name && Object.hasOwn(known, name)) continue;
      const literal = m[1] ?? m[3];
      const stems = name ? [...new Set([name.replace(/\./g, "/"), name.replace(/\./g, "/").replace(/_/g, "-")])] : [];
      // As Slang searches: each spelling through every folder before the next spelling.
      const candidates = literal
        ? dirs.map((d) => join(d, literal))
        : stems.flatMap((s) => dirs.map((d) => join(d, `${s}.slang`)));
      const found = candidates.find((c) => existsSync(c));
      if (!found) {
        missing.push(candidates[0]!);
        continue;
      }
      if (found === file || helpers.has(found)) continue;
      const text = readText(found);
      helpers.set(found, text);
      queue.push([found, text]);
    }
  }
  return { helpers, missing };
}

const compilerIds = new Map<string, string>();

function compilerId(compiler: string): string {
  let id = compilerIds.get(compiler);
  if (id === undefined) {
    const r = spawnSync(compiler, ["--version"], { encoding: "utf8", windowsHide: true });
    id = r.status === 0 ? r.stdout.trim() : basename(compiler);
    compilerIds.set(compiler, id);
  }
  return id;
}

/** Everything the output depends on: the compiler, the source as compiled, the app's modules and the library. */
function sourceHash(compiler: string, file: string, compiled: string, helpers: Map<string, string>): string {
  const parts = [compilerId(compiler), compiled];
  for (const [path, text] of [...helpers].sort(([a], [b]) => byText(a, b))) {
    parts.push(posix(relative(dirname(file), path)), text);
  }
  const known = libraryModules();
  for (const name of Object.keys(known).sort(byText)) parts.push(name, known[name]!);
  return sha256(JSON.stringify(parts));
}

async function redslangc(compiler: string, request: object): Promise<RunResult> {
  const child = Bun.spawn([compiler, "--request", "-"], {
    stdin: new TextEncoder().encode(JSON.stringify(request)),
    // REDSLANG_DXC as this process has it now: Bun passes the environment it started with otherwise.
    env: process.env,
    stdout: "pipe",
    stderr: "pipe",
    windowsHide: true,
  });
  const [stdout, stderr, status] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  if (status !== 0 && status !== 1) {
    throw new ShaderCompilerError(`${compiler} failed (exit ${status}): ${stderr.trim() || stdout.trim()}`);
  }
  let json: Record<string, unknown>;
  try {
    json = JSON.parse(stdout) as Record<string, unknown>;
  } catch {
    throw new ShaderCompilerError(`${compiler} printed no JSON (exit ${status}): ${stderr.trim()}`);
  }
  return {
    ok: json.ok === true,
    wgsl: typeof json.wgsl === "string" ? json.wgsl : null,
    reflection: (json.reflection as Reflection | null) ?? null,
    messages: Array.isArray(json.messages) ? (json.messages as Message[]) : [],
    diagnostics: typeof json.diagnostics === "string" ? json.diagnostics : "",
    codegen: json.codegen ?? null,
  };
}

export interface ShaderSource {
  file: string;
  source: string;
  /** Its name in diagnostics: the app-relative path. */
  sourceName: string;
  /** The name of its set: `<key>.wgsl` and `<key>.json`. */
  key: string;
}

/** Where the stages the build writes for a pass start, and where diagnostics in them point. */
interface Wrapper {
  line: number;
  /** The line of their `[numthreads]`, whose problems are the `[SkWorkgroup]`'s. */
  numthreads: number | null;
  struct: { line: number; column: number };
  workgroup: { line: number; column: number } | null;
}

const CORE_MODULE = /\.meta\.slang$/;
/** Slang's E36107: an entry point uses a core module function the target does not have. */
const UNAVAILABLE_IN_ENTRY_POINT = 36107;

/**
 * Slang's core module checks how its functions are called with static assertions located in the module itself; such
 * an error is said at the first call in the shader's own file that its notes trace it to. An `Interlocked*` call,
 * which WGSL has no form of, is said at the call with what to write instead.
 */
function relocated(messages: Message[], sourceName: string): Message[] {
  const out: Message[] = [];
  for (let i = 0; i < messages.length; i++) {
    const m = messages[i]!;
    let end = i + 1;
    while (end < messages.length && messages[end]!.severity === "note") end++;
    const notes = messages.slice(i + 1, end);
    const used = m.code === UNAVAILABLE_IN_ENTRY_POINT ? notes.find((n) => n.file === sourceName) : undefined;
    const interlocked = used && /^see using of '(Interlocked\w+)'/.exec(used.message);
    if (used && interlocked) {
      out.push({
        ...used,
        severity: "error",
        message:
          `${interlocked[1]} cannot compile to WGSL, where an atomic is an atomic<T> value in storage or workgroup ` +
          "memory: declare the buffer RWStructuredBuffer<Atomic<uint>> (or a groupshared Atomic<uint>) and call " +
          ".add(), .load(), .store() or another Atomic<T> method on its elements",
      });
      i = end - 1;
      continue;
    }
    if (m.severity === "note" || !m.file || !CORE_MODULE.test(m.file)) {
      out.push(m);
      continue;
    }
    const call = notes.find((n) => n.file === sourceName);
    if (!call) {
      out.push(m);
      continue;
    }
    out.push({ ...m, file: call.file, line: call.line, column: call.column, call: true });
    i = end - 1;
  }
  return out;
}

function problemsOf(
  r: RunResult,
  s: ShaderSource,
  insertions: Insertion[],
  workgroups: Span[],
  wrapper: Wrapper | null,
  /** The field a method is called on at a position of the shader, for a core module's refusal of the call. */
  receiver?: (line: number, column: number, message: string) => Problem | null,
): Problem[] {
  let problems: Problem[] = [];
  const inWrapper = new Set<Problem>();
  for (const m of relocated(r.messages, s.sourceName)) {
    if ((m.file === "sk.slang" || m.file === "sk/sample.slang") && m.message.startsWith("#error")) continue;
    const ours = m.file === s.sourceName;
    const prelude = ours ? /import of module '(sk|sk\.sample)' failed/.exec(m.message) : null;
    const generated =
      ours && wrapper && (m.line ?? 0) >= wrapper.line
        ? m.line === wrapper.numthreads && wrapper.workgroup
          ? { ...wrapper.workgroup, kernel: true }
          : { ...wrapper.struct, kernel: false }
        : null;
    const line = generated?.line ?? m.line ?? 0;
    const column = generated?.column ?? (ours ? columnOf(insertions, line, m.column ?? 0) : (m.column ?? 0));
    const workgroup =
      generated?.kernel ?? (ours && workgroups.some((w) => w.line === line && column >= w.from && column <= w.to));
    const message = prelude
      ? preludeMessage(prelude[1]!)
      : workgroup && m.severity === "error"
        ? `[SkWorkgroup] takes whole numbers known when the shader compiles, written as literals or static const ints: ${m.message}`
        : m.message;
    const field = m.call && ours && !generated ? (receiver?.(line, column, message) ?? null) : null;
    if (field) {
      problems.push(field);
      continue;
    }
    if (problems.some((p) => p.file === s.file && p.line === line && p.message === message)) continue;
    const problem: Problem = {
      severity: m.severity,
      file: ours ? s.file : (m.file ?? "<unknown>"),
      line,
      column,
      message,
    };
    if (generated && !generated.kernel) inWrapper.add(problem);
    problems.push(problem);
  }
  // The stages of a pass call into its struct: what is wrong there is said where it is written. Slang's
  // summaries ("import failed", "compilation ceased") name no file and do not count as that.
  if (problems.some((p) => p.severity === "error" && !inWrapper.has(p) && p.file !== "<unknown>"))
    problems = problems.filter((p) => !inWrapper.has(p));
  if (problems.some((p) => p.severity === "error" && p.file === s.file)) {
    problems = problems.filter((p) => p.file !== "<unknown>");
  }
  if (!problems.some((p) => p.severity === "error")) {
    problems.push({ severity: "error", file: s.file, line: 0, column: 0, message: r.diagnostics.trim() });
  }
  return problems;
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

const HINTS = ["SkDefault", "SkRange", "SkColor"];
const HINT_SCALARS = new Set(["float32", "float16", "int32", "uint32"]);
const HINT_RANGE: Record<string, [low: number, high: number, what: string]> = {
  float32: [-3.4028234663852886e38, 3.4028234663852886e38, "finite numbers a float holds"],
  float16: [-65504, 65504, "finite numbers a half holds, within ±65504"],
  int32: [-(2 ** 31), 2 ** 31 - 1, "whole numbers an int holds"],
  uint32: [0, 2 ** 32 - 1, "whole numbers a uint holds, 0 or more"],
};

/** What the hint attributes on `f`, a field of `struct`, say of it; null without any. */
function fieldHint(struct: string, f: RField, refuse: (message: string) => void): FieldHint | null {
  const named = HINTS.filter((h) => attr(f.userAttribs, h));
  if (!named.length) return null;
  const where = `${struct}.${f.name}`;
  const t = f.type;
  const scalar = t?.kind === "scalar" ? t.scalarType : t?.kind === "vector" ? t.elementType?.scalarType : undefined;
  const components = t?.kind === "scalar" ? 1 : t?.kind === "vector" ? (t.elementCount ?? 0) : 0;
  if (!scalar || !HINT_SCALARS.has(scalar) || !components) {
    refuse(`${where}: [${named.join("], [")}] ${named.length > 1 ? "go" : "goes"} on a number or a vector of numbers`);
    return null;
  }
  const hint: FieldHint = {};
  if (attr(f.userAttribs, "SkColor")) {
    if (scalar !== "float32" || components < 3) {
      refuse(`${where}: [SkColor] goes on a float3 or float4, straight-alpha RGB(A) in 0..1`);
      return null;
    }
    hint.color = true;
  }
  const [low, high, what] = HINT_RANGE[scalar]!;
  const integer = scalar === "int32" || scalar === "uint32";
  const fits = (v: number) => Number.isFinite(v) && v >= low && v <= high && (!integer || Number.isInteger(v));
  const range = attr(f.userAttribs, "SkRange");
  if (range) {
    const [lo, hi] = [Number(range.arguments[0]), Number(range.arguments[1])];
    if (!fits(lo) || !fits(hi)) {
      refuse(`${where}: [SkRange(${range.arguments.join(", ")})] takes ${what}`);
      return null;
    }
    if (!(lo < hi)) {
      refuse(`${where}: [SkRange(${lo}, ${hi})] needs its low end below its high end`);
      return null;
    }
    hint.range = [lo, hi];
  }
  const given = attr(f.userAttribs, "SkDefault");
  if (given) {
    const text = String(given.arguments[0] ?? "").trim();
    if (text.startsWith("#")) {
      if (!hint.color) {
        refuse(`${where}: [SkDefault("${text}")] is a colour, and only an [SkColor] field takes one: give numbers`);
        return null;
      }
      if (components === 3 && (text.length === 5 || text.length === 9)) {
        refuse(`${where}: [SkDefault("${text}")] has an alpha, and a float3 colour holds none: write #rgb or #rrggbb`);
        return null;
      }
    }
    let values: number[];
    try {
      values = parseDefault(text, components, where).slice(0, components);
    } catch (e) {
      refuse(e instanceof Error ? e.message : String(e));
      return null;
    }
    if (!values.every(fits)) {
      refuse(`${where}: [SkDefault("${text}")] takes ${what}`);
      return null;
    }
    const bounds = hint.range;
    if (bounds && values.some((v) => v < bounds[0] || v > bounds[1])) {
      refuse(`${where}: [SkDefault("${String(given.arguments[0])}")] is outside its [SkRange]`);
      return null;
    }
    hint.default = values;
  }
  return hint;
}

/** What JS gets of a pass: the names of the entry points the build wrote, and its bind group (null without fields). */
export type SetPass =
  | { kind: "fullscreen"; group: string | null; vertex: string; fragment: string }
  | { kind: "compute"; group: string | null; entryPoint: string; workgroupSize: [number, number, number] };

function setPass(pass: ScannedPass, bound: boolean, entryPoints: SetEntryPoint[]): SetPass {
  const group = bound ? pass.group : null;
  const [first, second] = pass.entries;
  if (pass.kind === "fullscreen") return { kind: "fullscreen", group, vertex: first!.name, fragment: second!.name };
  const size = entryPoints.find((e) => e.name === first!.name)?.workgroupSize ?? [1, 1, 1];
  return { kind: "compute", group, entryPoint: first!.name, workgroupSize: size };
}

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

interface Varying {
  name: string;
  location?: number;
  builtin?: string;
  type: string;
}

export interface SetEntryPoint {
  name: string;
  stage: Stage;
  workgroupSize?: [number, number, number];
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
  entryPoints: Record<string, { stage: Stage; workgroupSize?: [number, number, number] }>;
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
  warnings: Problem[];
  /** The blob files the reflection lists, by `file`. */
  blobs: Array<{ file: string; code: Uint8Array }>;
  /** Why some backends have no blobs; the shader runs from its WGSL there. */
  advisories: string[];
  /** Why the compiler could not validate the WGSL, when it could not: a device may still refuse it. */
  unvalidated?: string;
}

export interface CompileOptions {
  /** The blobs to build besides the WGSL; none by default. */
  backends?: readonly Backend[] | undefined;
  /** The backends were asked for, not a platform's default: one this machine cannot build for is worth an advisory. */
  asked?: boolean | undefined;
}

/** The formats WebGPU lets one binding both read and write. */
const READ_WRITE_FORMATS = new Set(["r32float", "r32uint", "r32sint"]);

const STORAGE_FORMATS = new Set([
  "r8unorm",
  "r8snorm",
  "r8uint",
  "r8sint",
  "rg8unorm",
  "rg8snorm",
  "rg8uint",
  "rg8sint",
  "rgba8unorm",
  "rgba8snorm",
  "rgba8uint",
  "rgba8sint",
  "bgra8unorm",
  "r16uint",
  "r16sint",
  "r16float",
  "rg16uint",
  "rg16sint",
  "rg16float",
  "rgba16uint",
  "rgba16sint",
  "rgba16float",
  "r32uint",
  "r32sint",
  "r32float",
  "rg32uint",
  "rg32sint",
  "rg32float",
  "rgba32uint",
  "rgba32sint",
  "rgba32float",
  "rgb10a2uint",
  "rgb10a2unorm",
  "rg11b10ufloat",
]);

const NORMALIZED = new Set([
  "unorm8x2",
  "unorm8x4",
  "snorm8x2",
  "snorm8x4",
  "unorm16x2",
  "unorm16x4",
  "snorm16x2",
  "snorm16x4",
]);

const SCALAR: Record<string, string> = { float32: "f32", int32: "i32", uint32: "u32", float16: "f16" };

function reflectedText(t: RType | undefined): string | null {
  if (t?.kind === "scalar") return SCALAR[t.scalarType ?? ""] ?? null;
  if (t?.kind === "vector") {
    const scalar = SCALAR[t.elementType?.scalarType ?? ""];
    return scalar ? `vec${t.elementCount}<${scalar}>` : null;
  }
  return null;
}

const SHAPE: Record<string, string> = { texture1D: "1d", texture2D: "2d", texture3D: "3d", textureCube: "cube" };

/** A read of one scalar of `e`, a value of type `t`, as a uint; null when it holds none. */
function leaf(e: string, t: RType | undefined): string | null {
  switch (t?.kind) {
    case "scalar":
      return `uint(${e})`;
    case "vector":
      return `uint(${e}.x)`;
    case "matrix":
      return `uint(${e}[0][0])`;
    case "array":
      return leaf(`${e}[0]`, t.elementType);
    case "struct":
      for (const f of t.fields ?? []) {
        const read = leaf(`${e}.${f.name}`, f.type);
        if (read) return read;
      }
      return null;
    default:
      return null;
  }
}

const LAYOUT_ENTRY = "__sk_layout";

/**
 * A fragment entry point that reads from every buffer the blocks declare, so the WGSL compiled for it declares
 * each one with its full type: buffer sizes and struct layouts then follow the declaration, not what is used.
 */
function layoutEntry(parameters: RField[]): string | null {
  const reads: string[] = [];
  const counted: string[] = [];
  for (const p of parameters) {
    if (p.type?.kind !== "parameterBlock") continue;
    const fields = p.type.elementType?.fields ?? [];
    const data = fields.filter((f) => f.binding?.kind === "uniform");
    const first = data.map((f) => leaf(`${p.name}.${f.name}`, f.type)).find((r) => r !== null);
    if (first) reads.push(first);
    for (const f of fields) {
      const t = f.type;
      const e = `${p.name}.${f.name}`;
      if (t?.baseShape === "structuredBuffer") {
        counted.push(e);
        continue;
      }
      const read =
        t?.kind === "constantBuffer"
          ? leaf(e, t.elementType)
          : t?.baseShape === "byteAddressBuffer"
            ? `uint(${e}.Load(0))`
            : null;
      if (read) reads.push(read);
    }
  }
  if (!reads.length && !counted.length) return null;
  const sum = `${LAYOUT_ENTRY}_sum`;
  // The length of a buffer names its element type without reading an element, which an Atomic does not allow.
  const lengths = counted
    .map(
      (e, i) =>
        `    uint ${sum}_n${i}, ${sum}_s${i};\n    ${e}.GetDimensions(${sum}_n${i}, ${sum}_s${i});\n    ${sum} += ${sum}_n${i};\n`,
    )
    .join("");
  const body = reads.map((r) => `    ${sum} += ${r};\n`).join("") + lengths;
  return `\nfloat4 ${LAYOUT_ENTRY}() : SV_Target\n{\n    uint ${sum} = 0;\n${body}    return float4(float(${sum}), 0.0, 0.0, 1.0);\n}\n`;
}

/** WebGPU's default per-stage limits, which a device without raised limits enforces on a pipeline layout. */
const STAGE_LIMITS: Array<{ what: string; limit: string; max: number; count: (l: BindingLayout) => number }> = [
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

const STAGES: Array<[bit: number, stage: Stage]> = [
  [1, "vertex"],
  [2, "fragment"],
  [4, "compute"],
];

/** The attributes that shape a binding's layout, and what each is for. */
const LAYOUT_ATTRIBUTES: Record<string, string> = {
  SkDynamic: "buffers",
  SkFormat: "storage textures (RWTexture2D, WTexture2D, …)",
  SkUnfilterable: "float textures that are not depth textures",
  SkNonFiltering: "samplers (SamplerState)",
};

const visibilityOf = (l: BindingLayout): number =>
  ("buffer" in l && l.buffer.type === "storage") || ("storageTexture" in l && l.storageTexture.access !== "read-only")
    ? NOT_VERTEX
    : ALL_STAGES;

const roundUp = (to: number, n: number) => Math.ceil(n / to) * to;
const wrapperName = /^_(?:Array|MatrixStorage)_/;
const fieldName = (wgsl: string) => wgsl.replace(/_\d+$/, "");

/**
 * The textures and samplers the WGSL passes straight to a texture builtin: which sampler samples or gathers
 * which texture, and which textures are compared. Uses through a function parameter are not seen.
 */
function textureUse(wgsl: string, globals: WGlobal[]) {
  const opaque = new Map(
    globals.flatMap((g) => {
      const t = elementOf(g.type);
      return t.kind === "opaque" ? [[g.name, t.name] as const] : [];
    }),
  );
  const isSampler = (name: string) => opaque.get(name)!.startsWith("sampler");
  const pairs: Array<{ texture: string; sampler: string; call: string }> = [];
  const compared = new Set<string>();
  const bare = (arg: string) => {
    let t = arg.trim();
    while (/^\((?:[^()]|\([^()]*\))*\)$/.test(t)) t = t.slice(1, -1).trim();
    return t.replace(/^(\w+)\s*\[.*\]$/s, "$1");
  };
  for (const f of parseFunctions(wgsl)) {
    for (const call of callsOf(f.body, /texture\w+/)) {
      const named = call.args.map(bare).filter((a) => opaque.has(a));
      const texture = named.find((a) => !isSampler(a));
      const sampler = named.find(isSampler);
      if (!texture) continue;
      if (call.name.includes("Compare")) compared.add(texture);
      else if (sampler && /^texture(?:Sample|Gather)/.test(call.name))
        pairs.push({ texture, sampler, call: call.name });
    }
  }
  return { pairs, compared };
}

/** The names each entry point mentions, in its body and the functions it calls. */
function namesByEntry(wgsl: string): Map<string, Set<string>> {
  const functions = new Map(parseFunctions(wgsl).map((f) => [f.name, f]));
  const out = new Map<string, Set<string>>();
  for (const f of functions.values()) {
    if (!f.stage) continue;
    const names = new Set<string>();
    const visited = new Set<string>([f.name]);
    const queue = [f];
    for (let next = queue.shift(); next; next = queue.shift()) {
      for (const name of namesIn(next.body)) {
        names.add(name);
        const callee = functions.get(name);
        if (callee && !visited.has(name)) {
          visited.add(name);
          queue.push(callee);
        }
      }
    }
    out.set(f.name, names);
  }
  return out;
}

/** The bindings each entry point reaches through the functions it calls. */
function bindingsByEntry(
  reached: Map<string, Set<string>>,
  globals: WGlobal[],
): Map<string, Array<{ group: number; binding: number }>> {
  const out = new Map<string, Array<{ group: number; binding: number }>>();
  for (const [entry, names] of reached) {
    out.set(
      entry,
      globals
        .filter((g) => names.has(g.name))
        .map((g) => ({ group: g.group, binding: g.binding }))
        .sort((a, b) => a.group - b.group || a.binding - b.binding),
    );
  }
  return out;
}

/**
 * The workgroup memory each entry point uses, as wgpu counts it: each `var<workgroup>` it reaches, rounded up
 * to 16 bytes. An entry point whose size cannot be worked out is left out.
 */
function workgroupStorage(wgsl: string, reached: Map<string, Set<string>>, layout: Layout): Map<string, number> {
  const vars = [...wgsl.matchAll(/\bvar\s*<\s*workgroup\s*>\s*(\w+)\s*:\s*([^;]+);/g)].map((m) => ({
    name: m[1]!,
    type: m[2]!,
  }));
  const out = new Map<string, number>();
  for (const [entry, names] of reached) {
    try {
      out.set(
        entry,
        vars.filter((v) => names.has(v.name)).reduce((n, v) => n + roundUp(16, layout.size(parseType(v.type))), 0),
      );
    } catch {
      // An override-sized array: the size is known only to a pipeline.
    }
  }
  return out;
}

export async function compileGpuShader(
  compiler: string,
  s: ShaderSource,
  options: CompileOptions = {},
): Promise<CompiledShader> {
  const fail = (problems: Problem[]): never => {
    throw new EffectsError(problems);
  };
  const at = (index: number, message: string): Problem => problemAt(s.file, s.source, index, message);

  const { kind, problems: rules } = classify(s.file, s.source);
  if (rules.length) fail(rules);
  if (kind === "effect") {
    fail([
      at(
        EFFECT.exec(codeOf(s.source))?.index ?? -1,
        "this is a CSS effect ([SkEffect]): it is applied with `--shading` in CSS, not imported from JS",
      ),
    ]);
  }
  if (kind === "module") {
    fail([
      at(
        -1,
        'this file has no [SkShader("…")] function and no pass struct (IFullscreenPass, IComputeKernel), so there is no shader to import: import it from a window.gpu shader (`import name;`), or mark the entry points',
      ),
    ]);
  }
  const scanned = scanEntries(s.file, s.source);
  const { pass, problems: passProblems } = scanPass(s.file, s.source);
  if (scanned.problems.length || passProblems.length) fail([...scanned.problems, ...passProblems]);
  const lowered = lower(s.file, s.source, scanned.entries, pass);
  if (lowered.problems.length) fail(lowered.problems);
  const { insertions, workgroups } = lowered;
  const { helpers } = shaderModules(s.file, s.source);
  const sources: Array<[file: string, source: string]> = [[s.file, s.source], ...helpers];
  const entries: ScannedEntry[] = [...scanned.entries];
  let wrapper: Wrapper | null = null;
  if (pass) {
    const taken = pass.entries.find((e) => sources.some(([, source]) => declarationOf(codeOf(source), e.name) >= 0));
    if (taken) {
      fail([
        at(
          pass.index,
          `the build names the entry points of ${pass.struct} ${pass.entries.map((e) => e.name).join(" and ")}, ` +
            `and this shader has a \`${taken.name}\` already: rename it`,
        ),
      ]);
    }
    for (const [file, source] of sources) {
      const code = codeOf(source);
      for (const name of injectedNames(pass)) {
        const index = declarationOf(code, name);
        if (index < 0) continue;
        fail([
          problemAt(
            file,
            source,
            index,
            `the build declares \`${name}\` for the pass ${pass.struct}, and this shader declares one too: rename yours`,
          ),
        ]);
      }
    }
    for (const e of pass.entries) {
      entries.push({ ...e, index: pass.index, markerEnd: pass.index, nameIndex: pass.index, generated: true });
    }
    wrapper = {
      line: lowered.wrapperLine,
      // `passStages` puts it on the kernel's second line.
      numthreads: pass.workgroup ? lowered.wrapperLine + 1 : null,
      struct: position(s.source, pass.index),
      workgroup: pass.workgroup ? position(s.source, pass.workgroup.index) : null,
    };
  }

  /** The first declaration of `name` in the shader or the modules it imports. */
  const declaredAt = (name: string, message: string): Problem => {
    const re = new RegExp(`\\b${escape(name)}\\s*[;,({:\\[]`);
    for (const [file, source] of sources) {
      const m = re.exec(codeOf(source));
      if (m) return problemAt(file, source, m.index, message);
    }
    return at(-1, message);
  };
  const structBody = (name: string) => {
    for (const [file, source] of sources) {
      const code = codeOf(source);
      const m = new RegExp(`\\bstruct\\s+${escape(name)}\\b[^{;]*\\{`).exec(code);
      if (!m) continue;
      let depth = 0;
      let end = m.index + m[0].length - 1;
      for (; end < code.length; end++) {
        if (code[end] === "{") depth++;
        else if (code[end] === "}" && --depth === 0) break;
      }
      return {
        file,
        source,
        declared: m.index,
        start: m.index + m[0].length,
        body: code.slice(m.index + m[0].length, end),
      };
    }
    return null;
  };
  /** Where `field` of struct `struct` is declared, or the struct when the field cannot be found. */
  const fieldAt = (struct: string | undefined, field: string, message: string): Problem => {
    const body = struct ? structBody(struct) : null;
    if (!body) return declaredAt(field, message);
    const m = new RegExp(`\\b${escape(field)}\\s*[;:\\[,]`).exec(body.body);
    return problemAt(body.file, body.source, m ? body.start + m.index : body.declared, message);
  };
  const structAt = (struct: string, message: string): Problem => {
    const body = structBody(struct);
    return body ? problemAt(body.file, body.source, body.declared, message) : declaredAt(struct, message);
  };
  const aliases = new Map<string, string>();
  for (const [, source] of sources) {
    const code = codeOf(source);
    for (const m of code.matchAll(/\btypedef\s+(\w+)\b[^;{}]*?\s(\w+)\s*;/g)) aliases.set(m[2]!, m[1]!);
    for (const m of code.matchAll(/\btypealias\s+(\w+)\s*=\s*(\w+)/g)) aliases.set(m[1]!, m[2]!);
  }
  /** The type a field is declared with, through aliases, by its name without generic arguments: `SamplerComparisonState`. */
  const declaredType = (struct: string | undefined, field: string): string | null => {
    const body = struct ? structBody(struct) : null;
    const m = body ? new RegExp(`(\\w+)\\s*(?:<[^;{}]*>)?\\s+${escape(field)}\\s*[;:\\[]`).exec(body.body) : null;
    let name = m?.[1] ?? null;
    for (let seen = 0; name !== null && aliases.has(name) && seen < aliases.size; seen++) name = aliases.get(name)!;
    return name;
  };
  const receiverField = (line: number, column: number, message: string): Problem | null => {
    const text = codeOf(s.source).split("\n")[line - 1] ?? "";
    for (const call of text.matchAll(/\b(\w+(?:\s*\.\s*\w+)+)\s*\.\s*\w+\s*\(/g)) {
      const start = call.index + 1;
      if (column < start || column > start + call[0].length) continue;
      const [root, ...path] = call[1]!.split(".").map((p) => p.trim());
      const block = new RegExp(`\\b(?:ParameterBlock|ConstantBuffer)\\s*<\\s*(\\w+)\\s*>\\s+${escape(root!)}\\s*;`);
      let struct = sources.map(([, source]) => block.exec(codeOf(source))?.[1]).find((n) => n !== undefined) ?? null;
      for (const field of path.slice(0, -1)) struct = struct ? declaredType(struct, field) : null;
      return struct ? fieldAt(struct, path.at(-1)!, message) : null;
    }
    return null;
  };
  /** Slang refuses a read-write storage texture in a format WGSL cannot read and write without saying which one. */
  const readWriteAt = (p: Problem): Problem => {
    const format =
      p.file === "<unknown>" ? /texture format '(\w+)' does not support 'read_write'/.exec(p.message) : null;
    if (!format) return p;
    const declared = new RegExp(
      `\\[\\s*SkFormat\\s*\\(\\s*"${format[1]}"\\s*\\)\\s*\\]\\s*(?:\\[[^\\]]*\\]\\s*)*RW(Texture\\w*)`,
    );
    for (const [file, source] of sources) {
      const m = declared.exec(codeOf(source));
      if (!m) continue;
      return problemAt(
        file,
        source,
        m.index,
        `WebGPU reads and writes a storage texture only in ${[...READ_WRITE_FORMATS].join(", ")}, and this is ` +
          `${format[1]}: declare it W${m[1]} and write with .Store() if the shader only writes it, or read it ` +
          "through a second, sampled binding",
      );
    }
    return p;
  };

  const request = {
    "source-name": s.sourceName,
    module: basename(s.file)
      .replace(/\.slang$/i, "")
      .replace(/[^A-Za-z0-9_]/g, "_"),
    import: libraryModules(),
    include: [dirname(s.file)],
    target: ["wgsl"],
    "matrix-layout": "column-major",
  };
  const all = await redslangc(compiler, { ...request, source: lowered.text });
  if (!all.ok) fail(problemsOf(all, s, insertions, workgroups, wrapper, receiverField).map(readWriteAt));
  const warnings = problemsOf(all, s, insertions, workgroups, wrapper).filter((p) => p.severity !== "error");
  const reflection = all.reflection ?? {};
  const wgsl = all.wgsl ?? "";
  const parsed = parseWgsl(wgsl);
  const textures = textureUse(wgsl, parsed.globals);

  const probe = layoutEntry(reflection.parameters ?? []);
  const declaring = probe
    ? await redslangc(compiler, { ...request, source: lowered.text + probe, entry: [`${LAYOUT_ENTRY}:fragment`] })
    : null;
  if (declaring && !declaring.ok) {
    fail([
      at(
        -1,
        "sk could not lay out the buffers of this shader from their declarations, though the shader compiles; " +
          `please report it with the shader: ${declaring.diagnostics.trim()}`,
      ),
    ]);
  }
  const declared = parseWgsl(declaring?.wgsl ?? "");
  const layout = new Layout(declared.structs);
  const names = namesByEntry(wgsl);
  const reached = bindingsByEntry(names, parsed.globals);
  const workgroup = workgroupStorage(wgsl, names, new Layout(parsed.structs));
  const io = new Map(parseEntryPoints(wgsl, parsed.structs).map((e) => [e.name, e]));
  const problems: Problem[] = [];

  const entryPoints: SetEntryPoint[] = [];
  for (const r of reflection.entryPoints ?? []) {
    const e = entries.find((s) => s.name === r.name);
    if (!e) {
      problems.push(
        at(
          -1,
          `Slang compiles \`${r.name}\` as an entry point, and no [SkShader] is written on a function of that name: ` +
            "write the marker on the function itself, not through a macro",
        ),
      );
      continue;
    }
    for (const p of r.parameters ?? []) {
      if (p.binding?.kind !== "uniform") continue;
      const m = new RegExp(`\\buniform\\b[^,)]*?\\b${escape(p.name)}\\b`).exec(codeOf(s.source).slice(e.nameIndex));
      problems.push(
        at(
          m ? e.nameIndex + m.index : e.nameIndex,
          `\`${p.name}\` is a uniform parameter of \`${e.name}\`; an entry point takes its uniforms from a ParameterBlock: ` +
            "make it a field of a struct T declared as `ParameterBlock<T> name;`",
        ),
      );
    }
    const group = attr(r.userAttribs, "SkWorkgroup");
    const storage = workgroup.get(e.name);
    const point: SetEntryPoint = {
      name: e.name,
      stage: e.stage,
      names: { wgsl: e.name },
      inputs: varyings(r.parameters ?? [], "varyingInput"),
      outputs: r.result ? varyings([r.result], "varyingOutput") : [],
      bindings: reached.get(e.name) ?? [],
      interface: {
        inputs: io.get(e.name)?.inputs ?? [],
        outputs: io.get(e.name)?.outputs ?? [],
        ...(e.stage === "compute" && storage !== undefined ? { workgroupStorage: storage } : {}),
      },
    };
    if (e.stage === "compute") {
      const size = r.threadGroupSize ?? [];
      if ((!group && !e.generated) || size.length !== 3 || !size.every((n) => Number.isInteger(n) && n >= 1)) {
        problems.push(
          e.generated && pass
            ? at(
                pass.workgroup?.index ?? pass.index,
                `${pass.struct} needs [SkWorkgroup(x, y, z)] of whole numbers of 1 or more (y and z default to 1)`,
              )
            : at(
                e.index,
                `the compute entry point \`${e.name}\` needs [SkWorkgroup(x, y, z)], whole numbers of 1 or more (y and z default to 1)`,
              ),
        );
        continue;
      }
      const [x, y, z] = [size[0]!, size[1]!, size[2]!];
      if (x > 256 || y > 256 || z > 64 || x * y * z > 256) {
        problems.push(
          at(
            e.generated && pass ? (pass.workgroup?.index ?? pass.index) : e.index,
            `[SkWorkgroup(${x}, ${y}, ${z})] is ${x * y * z} invocations, past WebGPU's default limits of 256 a ` +
              "workgroup and 256, 256 and 64 along x, y and z, which a device need not raise: use a smaller " +
              "workgroup and more of them",
          ),
        );
        continue;
      }
      point.workgroupSize = [x, y, z];
    } else if (group) {
      problems.push(at(e.index, `[SkWorkgroup] is for compute entry points; \`${e.name}\` is a ${e.stage} one`));
    }
    entryPoints.push(point);
  }

  const structs = new Map<string, StructSpec>();
  const registerStruct = (r: RType, wgslName: string, tag: "uniform" | "storage"): void => {
    const name = r.name ?? wgslName;
    const placed = layout.struct(wgslName);
    const byName = new Map(placed.members.map((m) => [fieldName(m.name), m]));
    const fields: StructSpec["fields"] = [];
    const hints: Record<string, FieldHint> = {};
    for (const f of r.fields ?? []) {
      if (f.binding?.kind && f.binding.kind !== "uniform") continue;
      const m = byName.get(f.name);
      if (!m) continue;
      const type = typeSpec(f.type, m.type, tag, name, f.name);
      if (type === null) continue;
      fields.push([f.name, type, m.offset]);
      const hint = fieldHint(name, f, (message) => problems.push(fieldAt(name, f.name, message)));
      if (hint) hints[f.name] = hint;
    }
    const spec: StructSpec = {
      layout: tag,
      size: placed.size,
      align: placed.align,
      fields,
      ...(Object.keys(hints).length ? { hints } : {}),
    };
    const known = structs.get(name);
    if (known) {
      const same = JSON.stringify({ ...known, layout: tag }) === JSON.stringify(spec);
      if (!same) {
        problems.push(
          structAt(
            name,
            `struct ${name} is laid out one way in a uniform buffer and another in a storage buffer, so one JS struct ` +
              "cannot write both: pad its arrays and vectors to 16 bytes (float4, uint4), or use a struct of its own for each",
          ),
        );
      }
      if (known.layout === "uniform") return;
    }
    structs.set(name, spec);
  };
  const unwrap = (t: WType): WType => {
    if (t.kind !== "struct" || !wrapperName.test(t.name)) return t;
    const members = declared.structs.get(t.name);
    return members?.length === 1 ? members[0]!.type : t;
  };
  const typeSpec = (
    r: RType | undefined,
    w: WType,
    tag: "uniform" | "storage",
    struct: string,
    field: string,
  ): TypeSpec | null => {
    const u = unwrap(w);
    const refuse = (message: string) => {
      problems.push(fieldAt(struct, field, message));
      return null;
    };
    if (r?.kind === "scalar" && r.scalarType === "bool") {
      return refuse(`${struct}.${field} is a bool, which a GPU buffer cannot hold: make it a uint`);
    }
    if (r?.kind === "scalar" || r?.kind === "vector") {
      return reflectedText(r) ?? refuse(`${struct}.${field}: this type cannot be in a buffer`);
    }
    if (r?.kind === "matrix") {
      if (w.kind === "struct" && w.name.startsWith("_MatrixStorage_") && !w.name.includes("_ColMajor")) {
        return refuse(
          `${struct}.${field} is a row_major matrix, and a window.gpu buffer holds column-major ones: drop row_major, ` +
            "and write the matrix column by column from JS",
        );
      }
      const rows = r.rowCount ?? 0;
      // Element i is column i. A uniform buffer pads each column to 16 bytes, so a 2-row matrix there is
      // an array of vec2 columns 16 bytes apart rather than a WGSL matrix.
      if (u.kind === "array" && u.element.kind === "vector" && u.element.scalar === "f32" && u.count !== null) {
        if (u.element.length >= rows) {
          const stride = layout.stride(u);
          if (stride === (rows === 2 ? 8 : 16)) return `mat${u.count}x${rows}<f32>`;
          return { array: `vec${rows}<f32>`, count: u.count, stride };
        }
      }
      return refuse(`${struct}.${field}: this matrix type cannot be in a buffer; use float matrices`);
    }
    if (r?.kind === "array" && u.kind === "array") {
      const element = typeSpec(r.elementType, u.element, tag, struct, field);
      return element === null ? null : { array: element, count: u.count, stride: layout.stride(u) };
    }
    if (r?.kind === "struct" && u.kind === "struct") {
      registerStruct(r, u.name, tag);
      return { struct: r.name ?? u.name };
    }
    return refuse(`${struct}.${field}: this type cannot be in a buffer`);
  };

  const groups: SetGroup[] = [];
  const expected = new Set<string>();
  const globalAt = (globals: WGlobal[], group: number, binding: number): WGlobal | undefined =>
    globals.find((g) => g.group === group && g.binding === binding);
  /** Each binding, the WGSL global the shader uses it through, if any, and a problem at its declaration. */
  const bound: Array<{
    path: string;
    entry: SetEntry;
    used: WGlobal | undefined;
    attrs: Attribute[] | undefined;
    problem: (message: string) => Problem;
  }> = [];
  let passBound = false;
  for (const p of reflection.parameters ?? []) {
    if (p.type?.kind !== "parameterBlock") {
      problems.push(
        declaredAt(
          p.name,
          `\`${p.name}\` is declared at global scope: the resources and uniforms of a window.gpu shader are fields of a ` +
            "struct T declared as `ParameterBlock<T> name;`, one per bind group",
        ),
      );
      continue;
    }
    // A block of a struct with no fields binds nothing and takes no group.
    if (!p.binding) continue;
    if (p.name === PASS_BLOCK) passBound = true;
    const group = p.binding.index ?? 0;
    const element = p.type.elementType;
    const block = element?.name;
    const ownName = p.name === PASS_BLOCK && pass ? pass.group : p.name;
    const blockAt = (message: string) =>
      p.name === PASS_BLOCK && pass ? structAt(pass.struct, message) : declaredAt(p.name, message);
    const entries: SetEntry[] = [];
    const container = [p.type.containerVarLayout?.binding, ...(p.type.containerVarLayout?.bindings ?? [])].find(
      (b) => b?.kind === "descriptorTableSlot",
    );
    const data = (element?.fields ?? []).filter((f) => f.binding?.kind === "uniform");
    const dynamicData = data.filter((f) => attr(f.userAttribs, "SkDynamic"));
    if (dynamicData.length && dynamicData.length < data.length) {
      const plain = data.filter((f) => !attr(f.userAttribs, "SkDynamic")).map((f) => f.name);
      problems.push(
        fieldAt(
          block,
          dynamicData[0]!.name,
          `${block}.${dynamicData[0]!.name}: the plain-data fields of ${ownName} share one uniform buffer, so [SkDynamic] on one ` +
            `makes all of it dynamic, and ${plain.join(", ")} ${plain.length > 1 ? "are" : "is"} not marked: mark every ` +
            "plain-data field [SkDynamic], or move the dynamic data into a field `[SkDynamic] ConstantBuffer<T> name;`",
        ),
      );
    }
    const add = (
      name: string,
      binding: number,
      field: RField | null,
      attrs: Attribute[] | undefined,
      held: RType | undefined,
      count?: number,
    ) => {
      expected.add(`${group}:${binding}`);
      const global = globalAt(parsed.globals, group, binding);
      const used = global && count !== undefined ? { ...global, type: elementOf(global.type) } : global;
      const buffer = globalAt(declared.globals, group, binding);
      const path = `${ownName}.${name}`;
      const problem = (message: string) => (field ? fieldAt(block, field.name, message) : blockAt(message));
      const refuse = (message: string) => {
        problems.push(problem(message));
        return null;
      };
      const typeName = field ? declaredType(block, field.name) : null;
      const made = bindingLayout(field, attrs, path, refuse, typeName, used, buffer);
      if (!made) return;
      const entry: SetEntry = {
        name,
        binding,
        visibility: visibilityOf(made),
        layout: made,
        ...(count !== undefined ? { count } : {}),
      };
      if (buffer && "buffer" in made) {
        const inner = buffer.type.kind === "array" ? buffer.type.element : buffer.type;
        if (held?.kind === "struct" && inner.kind === "struct") {
          registerStruct(held, inner.name, buffer.space === "uniform" ? "uniform" : "storage");
          entry.struct = held.name ?? inner.name;
        }
      }
      entries.push(entry);
      bound.push({ path, entry, used, attrs, problem });
    };
    if (container && data.length) {
      add(ownName, container.index ?? 0, null, dynamicData.length ? dynamicData[0]!.userAttribs : undefined, element);
    }
    for (const f of element?.fields ?? []) {
      const kind = f.binding?.kind;
      if (kind === "uniform") continue;
      const element = f.type?.kind === "array" ? f.type.elementType : undefined;
      const arrayable =
        element?.kind === "samplerState" ||
        (element?.kind === "resource" && SHAPE[element.baseShape ?? ""] !== undefined && !element.multisample);
      if (kind !== "descriptorTableSlot" || (element && !arrayable) || f.type?.kind === "struct") {
        problems.push(
          fieldAt(
            block,
            f.name,
            `${ownName}.${f.name}: a bind group holds buffers, textures, samplers and acceleration structures ` +
              "directly, and arrays of textures or samplers; arrays of buffers and structs of resources are not supported",
          ),
        );
        continue;
      }
      if (element && !f.type?.elementCount) {
        problems.push(
          fieldAt(
            block,
            f.name,
            `${ownName}.${f.name}: give the array a size, such as \`${f.name}[8]\`: a bind group layout counts the ` +
              "elements of a binding array",
          ),
        );
        continue;
      }
      const hinted = HINTS.filter((h) => attr(f.userAttribs, h));
      if (hinted.length) {
        problems.push(
          fieldAt(
            block,
            f.name,
            `${ownName}.${f.name}: [${hinted.join("], [")}] ${hinted.length > 1 ? "go" : "goes"} on a field of data, and ` +
              `${f.name} is a resource`,
          ),
        );
      }
      const held = f.type?.kind === "constantBuffer" ? f.type.elementType : f.type?.resultType;
      if (element)
        add(f.name, f.binding?.index ?? 0, { ...f, type: element }, f.userAttribs, held, f.type?.elementCount);
      else add(f.name, f.binding?.index ?? 0, f, f.userAttribs, held);
    }
    for (const name of new Set(entries.map((e) => e.name))) {
      if (entries.filter((e) => e.name === name).length > 1) {
        problems.push(
          blockAt(
            `${ownName}: \`${name}\` names a field and the block's own uniform data, which binds as \`${ownName}\`; rename the field`,
          ),
        );
      }
    }
    const array = entries.find((e) => e.count !== undefined);
    const refused = entries.find(
      (e) => "buffer" in e.layout && (e.layout.buffer.type === "uniform" || e.layout.buffer.hasDynamicOffset),
    );
    if (array && refused && "buffer" in refused.layout) {
      const other =
        refused.name === ownName
          ? `the plain-data fields of ${ownName}, which bind as one uniform buffer`
          : `${ownName}.${refused.name}, a ${refused.layout.buffer.type === "uniform" ? "uniform buffer" : "buffer with a dynamic offset"}`;
      problems.push(
        fieldAt(
          block,
          array.name,
          `${ownName}.${array.name} is a binding array, and wgpu refuses a bind group that also holds ${other}: ` +
            `move ${refused.name === ownName ? "that data" : refused.name} into a ParameterBlock of its own`,
        ),
      );
    }
    groups.push({ name: ownName, group, entries: entries.sort((a, b) => a.binding - b.binding) });
  }
  if (pass && groups.filter((g) => g.name === pass.group).length > 1) {
    problems.push(
      at(
        pass.index,
        `the bind group of ${pass.struct} is named \`${pass.group}\`, and so is a ParameterBlock of this shader: rename one`,
      ),
    );
  }
  for (const g of problems.length ? [] : parsed.globals) {
    if (!expected.has(`${g.group}:${g.binding}`)) {
      problems.push(
        at(
          -1,
          `the WGSL binds ${g.name} at @group(${g.group}) @binding(${g.binding}), which no ParameterBlock field explains`,
        ),
      );
    }
  }
  const byWgsl = new Map(bound.flatMap((b) => (b.used ? [[b.used.name, b] as const] : [])));
  const paired = new Set<string>();
  for (const { texture, sampler, call } of textures.pairs) {
    const t = byWgsl.get(texture);
    const by = byWgsl.get(sampler);
    if (!t || !by || !attr(t.attrs, "SkUnfilterable") || paired.has(`${texture} ${sampler}`)) continue;
    if (!("sampler" in by.entry.layout) || by.entry.layout.sampler.type !== "filtering") continue;
    paired.add(`${texture} ${sampler}`);
    problems.push(
      t.problem(
        `${t.path} is [SkUnfilterable], and \`${call}\` uses it with ${by.path}, a filtering sampler, which WebGPU ` +
          `refuses: mark ${by.path} [SkNonFiltering], or drop [SkUnfilterable] if the texture's format can be filtered`,
      ),
    );
  }
  for (const { what, limit, max, count } of STAGE_LIMITS) {
    for (const [bit, stage] of STAGES) {
      // Binding arrays count against the native limits of their features instead.
      const seen = bound.filter((b) => b.entry.visibility & bit && b.entry.count === undefined);
      const total = seen.reduce((n, b) => n + count(b.entry.layout), 0);
      if (total <= max) continue;
      let n = 0;
      const over = seen.find((b) => (n += count(b.entry.layout)) > max)!;
      problems.push(
        over.problem(
          `${over.path} brings this shader's bind groups to ${total} ${what} in the ${stage} stage, over WebGPU's ` +
            `default ${limit} of ${max}, so a device with default limits refuses the layout (every binding is ` +
            "counts in each stage, used there or not; only writable storage is left out of the vertex stage): " +
            "split the bindings across shaders, or combine them (array textures, fewer and larger buffers)",
        ),
      );
      break;
    }
  }

  const vertexIn = new Map<string, { struct: RType; locations: Record<string, number> }>();
  /** Each vertex entry point's [SkVertex] structs, one vertex buffer each, in parameter order. */
  const vertexBuffers = new Map<string, string[]>();
  for (const e of reflection.entryPoints ?? []) {
    if (e.stage !== "vertex") continue;
    const buffers: string[] = [];
    vertexBuffers.set(e.name, buffers);
    for (const p of e.parameters ?? []) {
      const t = p.type;
      if (t?.kind !== "struct" || !t.name || !attr(t.userAttribs, "SkVertex")) continue;
      buffers.push(t.name);
      // A field's index counts from its own parameter's first location.
      const base = p.binding?.kind === "varyingInput" ? (p.binding.index ?? 0) : 0;
      const locations: Record<string, number> = {};
      for (const f of t.fields ?? []) {
        if (f.binding?.kind === "varyingInput" && f.binding.index !== undefined) {
          locations[f.name] = base + f.binding.index;
        }
      }
      const seen = vertexIn.get(t.name);
      if (seen && JSON.stringify(seen.locations) !== JSON.stringify(locations)) {
        problems.push(
          structAt(
            t.name,
            `[SkVertex] struct ${t.name} is at other shader locations in \`${e.name}\` than in another vertex entry ` +
              "point; take it at the same parameter position in each",
          ),
        );
      }
      vertexIn.set(t.name, { struct: t, locations });
    }
  }
  for (const [name, { struct, locations }] of vertexIn) {
    const spec = vertexStruct(struct, locations, (field, message) => problems.push(fieldAt(name, field, message)));
    const hints: Record<string, FieldHint> = {};
    for (const f of struct.fields ?? []) {
      const hint = fieldHint(name, f, (message) => problems.push(fieldAt(name, f.name, message)));
      if (hint) hints[f.name] = hint;
    }
    if (Object.keys(hints).length) spec.hints = hints;
    if (structs.has(name)) {
      problems.push(
        structAt(name, `struct ${name} is both a vertex buffer ([SkVertex]) and buffer data; use one struct for each`),
      );
    }
    structs.set(name, spec);
  }

  // A struct registered for several buffers is checked once for each.
  if (problems.length) fail([...new Map(problems.map((p) => [JSON.stringify(p), p])).values()]);

  const sortedStructs = Object.fromEntries([...structs].sort(([a], [b]) => byText(a, b)));
  const output = `// Generated by sk from ${s.sourceName}. Do not edit.\n${wgsl}`;
  const passInfo = pass ? setPass(pass, passBound, entryPoints) : null;
  const setReflection: SetReflection = {
    version: SET_VERSION,
    header: {
      sourceSha256: sourceHash(compiler, s.file, lowered.text, helpers),
      wgslSha256: sha256(output),
      naga: null,
      bindingScheme: BINDING_SCHEME,
      targets: [],
    },
    key: s.key,
    entryPoints,
    groups,
    structs: sortedStructs,
    ...(passInfo ? { pass: passInfo } : {}),
    blobs: [],
  };
  const result = await nagaCheck(compiler, output, setReflection);
  if ("refused" in result) {
    return fail([
      at(
        -1,
        "Slang compiled this shader to WGSL that wgpu refuses, so no device can create it. Where the shader writes " +
          `WGSL itself (__intrinsic_asm), fix that code; otherwise please report it with the shader. naga says: ${result.refused}`,
      ),
    ]);
  }
  if ("unsupported" in result) {
    return fail([at(-1, `No WebGPU device in Skathi can run this shader: ${result.unsupported}`)]);
  }
  // What redslangc could not validate for another reason than the WGSL, `sk build` reports with the blobs.
  const checked = "unvalidated" in result ? result.needs : result;
  const features = new Set(checked.features);
  for (const m of codeOf(s.source).matchAll(/\[\s*SkFeature\s*\(\s*"([^"]*)"\s*\)\s*\]/g)) {
    if (GPU_FEATURES.has(m[1]!)) features.add(m[1]!);
    else {
      problems.push(
        at(
          m.index,
          `[SkFeature] takes a feature as requiredFeatures names it, such as "float32-filterable"; ` +
            `"${m[1]}" is not one`,
        ),
      );
    }
  }
  if (problems.length) fail(problems);
  if (features.size) setReflection.features = [...features].sort();
  const boundAs = new Map<string, Set<"uniform" | "storage">>();
  for (const e of groups.flatMap((g) => g.entries)) {
    if (!e.struct || !("buffer" in e.layout)) continue;
    const kinds = boundAs.get(e.struct) ?? new Set();
    kinds.add(e.layout.buffer.type === "uniform" ? "uniform" : "storage");
    boundAs.set(e.struct, kinds);
  }
  const descriptor: DescriptorSpec = {
    key: s.key,
    revision: setReflection.header.sourceSha256,
    entryPoints: Object.fromEntries(
      entryPoints.map((e) => [
        e.name,
        e.workgroupSize ? { stage: e.stage, workgroupSize: e.workgroupSize } : { stage: e.stage },
      ]),
    ),
    structs: Object.fromEntries(
      Object.entries(sortedStructs).map(([name, spec]) => {
        const kinds = boundAs.get(name);
        return [name, kinds ? { ...spec, bound: [...kinds].sort() } : spec];
      }),
    ),
    bindGroups: Object.fromEntries(groups.map((g) => [g.name, g.entries.map((e) => e.name)])),
    bufferStructs: Object.fromEntries(
      groups.flatMap((g) => {
        const held = g.entries.flatMap((e) => (e.struct ? [[e.name, e.struct] as const] : []));
        return held.length ? [[g.name, Object.fromEntries(held)] as const] : [];
      }),
    ),
    ...(passInfo ? { pass: passInfo } : {}),
  };
  const backends = options.backends ?? [];
  const built = backends.length
    ? await buildBlobs(compiler, s, output, setReflection, checked, backends, vertexBuffers, options.asked === true)
    : { blobs: [], advisories: [] };
  return {
    file: s.file,
    key: s.key,
    wgsl: output,
    reflection: setReflection,
    descriptor,
    dts: declarations(s.sourceName, descriptor, groups),
    warnings,
    ...built,
    ...("unvalidated" in result ? { unvalidated: result.unvalidated } : {}),
  };

  /**
   * A binding's layout from its declaration: `buffer` is the binding in the WGSL compiled to declare every buffer,
   * `used` the one in the shader's own WGSL, against which the declaration is checked.
   */
  function bindingLayout(
    field: RField | null,
    attrs: Attribute[] | undefined,
    path: string,
    refuse: (message: string) => null,
    typeName: string | null,
    used: WGlobal | undefined,
    buffer: WGlobal | undefined,
  ): BindingLayout | null {
    const only = (...allowed: string[]) => {
      const wrong = (attrs ?? []).find((a) => LAYOUT_ATTRIBUTES[a.name] && !allowed.includes(a.name));
      return wrong ? refuse(`${path}: [${wrong.name}] is for ${LAYOUT_ATTRIBUTES[wrong.name]}`) : undefined;
    };
    const t = field?.type;
    if (
      !field ||
      t?.kind === "constantBuffer" ||
      t?.baseShape === "structuredBuffer" ||
      t?.baseShape === "byteAddressBuffer"
    ) {
      if (only("SkDynamic") === null) return null;
      if (!buffer) return refuse(`${path}: this buffer holds no data, so it has no size; give its type a field`);
      const type =
        !field || t?.kind === "constantBuffer"
          ? "uniform"
          : t?.access === "readWrite"
            ? "storage"
            : "read-only-storage";
      const hasDynamicOffset = attr(attrs, "SkDynamic") !== undefined;
      return { buffer: { type, hasDynamicOffset, minBindingSize: layout.size(buffer.type) } };
    }
    if (t?.kind === "samplerState") {
      if (only("SkNonFiltering") === null) return null;
      const nonFiltering = attr(attrs, "SkNonFiltering") !== undefined;
      const comparison =
        typeName === "SamplerComparisonState" ||
        (used?.type.kind === "opaque" && used.type.name === "sampler_comparison");
      if (comparison && nonFiltering) {
        return refuse(`${path}: [SkNonFiltering] is for a SamplerState, and this is a SamplerComparisonState`);
      }
      return { sampler: { type: comparison ? "comparison" : nonFiltering ? "non-filtering" : "filtering" } };
    }
    if (used?.type.kind === "opaque" && used.type.name === "texture_external") {
      return only() === null ? null : { externalTexture: {} };
    }
    if (t?.kind === "resource" && t.baseShape === "accelerationStructure") {
      return only() === null ? null : { accelerationStructure: {} };
    }
    const shape = t?.kind === "resource" ? SHAPE[t.baseShape ?? ""] : undefined;
    if (!t || !shape) return refuse(`${path}: this binding has no WebGPU layout`);
    const viewDimension = t.array ? `${shape}-array` : shape;
    const emitted = used?.type.kind === "opaque" ? used.type : null;

    if (t.access === "write" || t.access === "readWrite") {
      if (only("SkFormat") === null) return null;
      const named = attr(attrs, "SkFormat");
      const wanted = named ? String(named.arguments[0] ?? "") : null;
      const compiled = emitted?.params[0] ?? null;
      if (wanted && compiled && wanted !== compiled) {
        return refuse(`${path}: Slang compiled the texture as ${compiled}, not [SkFormat("${wanted}")]`);
      }
      const format = wanted ?? compiled;
      if (!format) {
        return refuse(
          `${path}: no entry point of this shader uses the storage texture, so its texel format is not known: ` +
            'name it with [SkFormat("rgba8unorm")] or another storage format',
        );
      }
      if (!STORAGE_FORMATS.has(format)) {
        return refuse(`${path}: ${format} is not a storage texture format of WebGPU; name one with [SkFormat]`);
      }
      const access = t.access === "write" ? "write-only" : "read-write";
      if (access === "read-write" && !READ_WRITE_FORMATS.has(format)) {
        return refuse(
          `${path}: WebGPU reads and writes a storage texture only in ${[...READ_WRITE_FORMATS].join(", ")}, and this ` +
            `is ${format}: declare it W${t.baseShape === "texture3D" ? "Texture3D" : "Texture2D"} and write with ` +
            `.Store() if the shader only writes it, or read it through a second, sampled binding`,
        );
      }
      return { storageTexture: { access, format, viewDimension } };
    }

    if (only("SkUnfilterable") === null) return null;
    const unfilterable = attr(attrs, "SkUnfilterable") !== undefined;
    const multisampled = !!t.multisample;
    const result = t.resultType;
    const scalar = result?.kind === "vector" ? result.elementType?.scalarType : result?.scalarType;
    const integer = scalar === "uint32" ? "uint" : scalar === "int32" ? "sint" : null;
    // Slang types a texture as depth in WGSL only when it is declared as a DepthTexture type.
    const depth = (typeName?.startsWith("Depth") ?? false) || (emitted?.name.startsWith("texture_depth") ?? false);
    if (integer || depth) {
      if (unfilterable) {
        const what = depth ? "a depth texture, which binds as depth" : `a texture of ${scalar}`;
        return refuse(`${path}: [SkUnfilterable] is for float textures, and this is ${what}; drop it`);
      }
      return { texture: { sampleType: integer ?? "depth", viewDimension, multisampled } };
    }
    if (used && textures.compared.has(used.name)) {
      return refuse(
        `${path} is sampled with a comparison sampler, which takes a depth texture: declare it as DepthTexture2D ` +
          "(or another DepthTexture type)",
      );
    }
    const sampleType = unfilterable || multisampled ? "unfilterable-float" : "float";
    return { texture: { sampleType, viewDimension, multisampled } };
  }
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

const VERTEX_FORMATS: Record<string, string> = {
  f32: "float32",
  "vec2<f32>": "float32x2",
  "vec3<f32>": "float32x3",
  "vec4<f32>": "float32x4",
  i32: "sint32",
  "vec2<i32>": "sint32x2",
  "vec3<i32>": "sint32x3",
  "vec4<i32>": "sint32x4",
  u32: "uint32",
  "vec2<u32>": "uint32x2",
  "vec3<u32>": "uint32x3",
  "vec4<u32>": "uint32x4",
  "vec2<f16>": "float16x2",
  "vec4<f16>": "float16x4",
};

/** The vertex buffer layout a `[SkVertex]` struct's `vertexLayout()` gives. */
export function vertexBufferLayout(spec: StructSpec) {
  const attributes = spec.fields
    .flatMap(([name, type, offset]) => {
      const location = spec.locations?.[name];
      const format = typeof type === "string" ? (NORMALIZED.has(type) ? type : VERTEX_FORMATS[type]) : undefined;
      return location === undefined || !format ? [] : [{ format, offset, shaderLocation: location }];
    })
    .sort((a, b) => a.shaderLocation - b.shaderLocation);
  return { arrayStride: spec.size, stepMode: spec.stepMode ?? "vertex", attributes };
}

/**
 * Where the interface sk read from the WGSL differs from what redslangc's naga says of the entry point: a host
 * checks pipelines against the interface before it runs a blob, so blobs of an entry point it misreads are dropped.
 */
export function interfaceDisagreement(point: SetEntryPoint | undefined, e: Record<string, unknown>): string | null {
  if (!point) return "the compiler reports an entry point sk did not read";
  if (e.stage !== point.stage) return `the compiler reports a ${String(e.stage)} stage, and sk read ${point.stage}`;
  const size = e["workgroup-size"];
  const want = point.workgroupSize ?? null;
  if (JSON.stringify(Array.isArray(size) ? size.map(Number) : null) !== JSON.stringify(want)) {
    return "the workgroup size the compiler reports is not the one sk read";
  }
  if ("input-locations" in e) {
    const reported = list(e["input-locations"])
      .map(Number)
      .sort((a, b) => a - b);
    const read = point.interface.inputs.flatMap((v) => ("location" in v ? [v.location] : [])).sort((a, b) => a - b);
    if (JSON.stringify(reported) !== JSON.stringify(read)) {
      return "the input locations the compiler reports are not the ones sk read";
    }
  }
  return null;
}

/**
 * Whether DXIL is a container DXC did not sign: its hash, bytes 4 to 20, left zero. D3D12 refuses to run it.
 */
export function unsignedDxil(code: Uint8Array): boolean {
  return code.length >= 20 && code.subarray(4, 20).every((b) => b === 0);
}

/**
 * Why redslangc may give an entry point no blob for what the shader does, with nothing to change about it: worth
 * saying only when the blobs were asked for.
 */
const SHADER_NO_BLOB = new Set(["workgroup-memory", "runtime-sized-array", "buffer-sizes"]);

/**
 * Whether `compiler` builds `backend` blobs on this machine: it compiles one. A toolchain can be found and still
 * fail every compile, as Xcode does without its Metal toolchain component.
 */
export async function buildsBlobs(compiler: string, backend: Backend): Promise<boolean> {
  const request = {
    codegen: {
      wgsl: "@compute @workgroup_size(1) fn main() {}",
      backends: [backend],
      layout: { bindGroupLayouts: [], immediateSize: 0 },
    },
  };
  const out = (await redslangc(compiler, request).catch(() => null))?.codegen;
  if (!isRecord(out) || out.ok !== true) return false;
  return list(out["entry-points"]).some((e) => isRecord(e) && list(e[backend]).length > 0);
}

const takesShaderModels = new Map<string, Promise<boolean>>();

/** Whether `compiler` builds DXIL at a shader model it is given; redslangc 0.3.0 and older build only 6.0. */
export function takesShaderModel(compiler: string): Promise<boolean> {
  let takes = takesShaderModels.get(compiler);
  if (!takes) {
    const request = {
      codegen: {
        wgsl: "@compute @workgroup_size(1) fn main() {}",
        backends: ["dxil"],
        "shader-model": "6.5",
        layout: { bindGroupLayouts: [], immediateSize: 0 },
      },
    };
    takes = redslangc(compiler, request)
      .then((r) => isRecord(r.codegen) && r.codegen.ok === true)
      .catch(() => false);
    takesShaderModels.set(compiler, takes);
  }
  return takes;
}

/** The naga capability each WGSL `enable` extension needs before naga parses it, as naga's frontend asks. */
const EXTENSION_CAPABILITY: Record<string, string> = {
  f16: "SHADER_FLOAT16",
  dual_source_blending: "DUAL_SOURCE_BLENDING",
  clip_distances: "CLIP_DISTANCES",
  primitive_index: "PRIMITIVE_INDEX",
  draw_index: "DRAW_INDEX",
  wgpu_mesh_shader: "MESH_SHADER",
  wgpu_ray_query: "RAY_QUERY",
  wgpu_ray_query_vertex_return: "RAY_HIT_VERTEX_POSITION",
  wgpu_per_vertex: "PER_VERTEX",
  wgpu_int16: "SHADER_INT16",
  wgpu_f64: "FLOAT64",
};

/** The names `requiredFeatures` takes in Skathi: WebGPU's and wgpu's native ones, as redjs's `WEB_FEATURES`. */
export const GPU_FEATURES: ReadonlySet<string> = new Set([
  "core-features-and-limits",
  "depth-clip-control",
  "depth32float-stencil8",
  "texture-compression-bc",
  "texture-compression-bc-sliced-3d",
  "texture-compression-etc2",
  "texture-compression-astc",
  "texture-compression-astc-sliced-3d",
  "timestamp-query",
  "indirect-first-instance",
  "shader-f16",
  "rg11b10ufloat-renderable",
  "bgra8unorm-storage",
  "float32-filterable",
  "float32-blendable",
  "clip-distances",
  "dual-source-blending",
  "subgroups",
  "primitive-index",
  "texture-component-swizzle",
  "immediates",
  "wgpu-texture-format-16-bit-norm",
  "wgpu-texture-format-nv12",
  "wgpu-texture-format-p010",
  "wgpu-texture-adapter-specific-format-features",
  "wgpu-texture-atomic",
  "wgpu-texture-int64-atomic",
  "wgpu-shader-i16",
  "wgpu-shader-int64",
  "wgpu-shader-int64-atomic-min-max",
  "wgpu-shader-int64-atomic-all-ops",
  "wgpu-shader-barycentrics",
  "wgpu-shader-per-vertex",
  "wgpu-shader-early-depth-test",
  "wgpu-memory-decoration-coherent",
  "wgpu-unrestricted-bytes-per-row",
  "wgpu-vertex-writable-storage",
  "wgpu-mappable-primary-buffers",
  "wgpu-polygon-mode-line",
  "wgpu-conservative-rasterization",
  "wgpu-address-mode-clamp-to-border",
  "wgpu-address-mode-clamp-to-zero",
  "wgpu-clear-texture",
  "wgpu-timestamp-query-inside-encoders",
  "wgpu-timestamp-query-inside-passes",
  "wgpu-multi-draw-indirect-count",
  "wgpu-multiview",
  "wgpu-selective-multiview",
  "wgpu-texture-binding-array",
  "wgpu-storage-resource-binding-array",
  "wgpu-sampled-texture-and-storage-buffer-array-non-uniform-indexing",
  "wgpu-storage-texture-array-non-uniform-indexing",
  "wgpu-partially-bound-binding-array",
  "wgpu-ray-query",
  "wgpu-extended-acceleration-structure-vertex-formats",
  "wgpu-acceleration-structure-binding-array",
  "wgpu-mesh-shader",
  "wgpu-mesh-shader-multiview",
]);

/** The device features that grant a naga capability, by wgpu's mapping of features to capabilities. */
const CAPABILITY_FEATURES: Record<string, string[]> = {
  IMMEDIATES: ["immediates"],
  SHADER_FLOAT16: ["shader-f16"],
  DUAL_SOURCE_BLENDING: ["dual-source-blending"],
  CLIP_DISTANCES: ["clip-distances"],
  PRIMITIVE_INDEX: ["primitive-index"],
  SUBGROUP: ["subgroups"],
  RAY_QUERY: ["wgpu-ray-query"],
  MESH_SHADER: ["wgpu-mesh-shader"],
  PER_VERTEX: ["wgpu-shader-per-vertex"],
  SHADER_INT16: ["wgpu-shader-i16"],
  SHADER_INT64: ["wgpu-shader-int64"],
  SHADER_INT64_ATOMIC_MIN_MAX: ["wgpu-shader-int64-atomic-min-max"],
  SHADER_INT64_ATOMIC_ALL_OPS: ["wgpu-shader-int64-atomic-all-ops"],
  TEXTURE_ATOMIC: ["wgpu-texture-atomic"],
  TEXTURE_INT64_ATOMIC: ["wgpu-texture-int64-atomic"],
  SHADER_BARYCENTRICS: ["wgpu-shader-barycentrics"],
  MULTIVIEW: ["wgpu-multiview"],
  EARLY_DEPTH_TEST: ["wgpu-shader-early-depth-test"],
  MEMORY_DECORATION_COHERENT: ["wgpu-memory-decoration-coherent"],
  STORAGE_TEXTURE_16BIT_NORM_FORMATS: ["wgpu-texture-format-16-bit-norm"],
  TEXTURE_AND_SAMPLER_BINDING_ARRAY: ["wgpu-texture-binding-array"],
  STORAGE_TEXTURE_BINDING_ARRAY: ["wgpu-texture-binding-array", "wgpu-storage-resource-binding-array"],
  TEXTURE_AND_SAMPLER_BINDING_ARRAY_NON_UNIFORM_INDEXING: [
    "wgpu-sampled-texture-and-storage-buffer-array-non-uniform-indexing",
  ],
  STORAGE_TEXTURE_BINDING_ARRAY_NON_UNIFORM_INDEXING: ["wgpu-storage-texture-array-non-uniform-indexing"],
  ACCELERATION_STRUCTURE_BINDING_ARRAY: ["wgpu-acceleration-structure-binding-array"],
};

/** The pipeline layout of a set as redslangc's `codegen` takes it. */
function codegenLayout(reflection: SetReflection) {
  const count = reflection.groups.reduce((n, g) => Math.max(n, g.group + 1), 0);
  const bindGroupLayouts = Array.from({ length: count }, (_, i) => {
    const g = reflection.groups.find((g) => g.group === i);
    return g
      ? {
          entries: g.entries.map((e) => ({
            binding: e.binding,
            visibility: e.visibility,
            ...e.layout,
            ...(e.count !== undefined ? { count: e.count } : {}),
          })),
        }
      : null;
  });
  return { bindGroupLayouts, immediateSize: 0 };
}

/** naga capabilities wgpu grants from the adapter's downlevel flags, which every WebGPU adapter has. */
const DOWNLEVEL_CAPABILITIES = new Set(["CUBE_ARRAY_TEXTURES", "MULTISAMPLED_SHADING", "LINEAR_INTERPOLATION"]);

export interface NagaCheck {
  /** The naga capabilities beyond its defaults the WGSL needs, as wgpu grants them from device features. */
  capabilities: string[];
  subgroups: boolean;
  /** The device features that grant them. */
  features: string[];
}

/**
 * Of validating a set's WGSL: what it needs; naga's report of why no device takes it (`refused`); what it needs
 * that no device Skathi makes can have (`unsupported`); or why it could not be validated (`unvalidated`), such as
 * a layout redslangc does not take, with what its `enable` directives and binding arrays need.
 */
export type NagaResult =
  NagaCheck | { refused: string } | { unsupported: string } | { unvalidated: string; needs: NagaCheck };

/** naga's own reports start so; redslangc's layout and request errors do not. */
const fromNaga = (error: string) => error.startsWith("error: ");

/**
 * Validates the set's WGSL with naga, as wgpu does when a device creates its module, with the least
 * capabilities it needs: those its `enable` directives and binding arrays ask for, then each one naga reports
 * missing. A capability that no feature Skathi offers to JS grants is refused.
 */
export async function nagaCheck(compiler: string, wgsl: string, reflection: SetReflection): Promise<NagaResult> {
  const capabilities = new Set<string>();
  let subgroups = false;
  for (const m of wgsl.matchAll(/^\s*enable\s+([^;]+);/gm)) {
    for (const name of m[1]!.split(",").map((n) => n.trim())) {
      if (name === "subgroups") subgroups = true;
      const capability = EXTENSION_CAPABILITY[name];
      if (capability) capabilities.add(capability);
    }
  }
  for (const e of reflection.groups.flatMap((g) => g.entries)) {
    // wgpu refuses a layout with an acceleration structure without the feature, used by the WGSL or not.
    if ("accelerationStructure" in e.layout) capabilities.add("RAY_QUERY");
    if (e.count === undefined) continue;
    capabilities.add(
      "storageTexture" in e.layout ? "STORAGE_TEXTURE_BINDING_ARRAY" : "TEXTURE_AND_SAMPLER_BINDING_ARRAY",
    );
  }
  const layout = codegenLayout(reflection);
  const needs = (): NagaCheck => {
    const granted = [...capabilities].sort();
    const features = new Set(granted.flatMap((c) => CAPABILITY_FEATURES[c] ?? []));
    if (subgroups) features.add("subgroups");
    return { capabilities: granted, subgroups, features: [...features].sort() };
  };
  for (let attempt = 0; attempt < 8; attempt++) {
    const request = {
      codegen: { wgsl, backends: ["spirv"], layout, capabilities: [...capabilities], subgroups },
    };
    let out: unknown;
    try {
      out = (await redslangc(compiler, request)).codegen;
    } catch (e) {
      if (!(e instanceof ShaderCompilerError)) throw e;
      return { unvalidated: e.message, needs: needs() };
    }
    if (!isRecord(out)) return { unvalidated: "the compiler did not validate the WGSL", needs: needs() };
    if (out.ok === true) {
      const granted = [...capabilities].sort();
      if (capabilities.has("RAY_HIT_VERTEX_POSITION")) {
        return {
          unsupported:
            "it reads the vertex positions of a ray hit (wgpu_ray_query_vertex_return), and Skathi builds " +
            "acceleration structures without them",
        };
      }
      const unoffered = granted.find((c) => !CAPABILITY_FEATURES[c] && !DOWNLEVEL_CAPABILITIES.has(c));
      if (unoffered) {
        return {
          unsupported: `it needs naga's ${unoffered} capability, and no WebGPU feature Skathi offers grants it`,
        };
      }
      return needs();
    }
    const error = String(out.error ?? "");
    if (!fromNaga(error)) return { unvalidated: error || "the compiler could not translate the WGSL", needs: needs() };
    const missing = [...error.matchAll(/Capabilities(?:\(([A-Z0-9_ |]+)\)|::([A-Z0-9_]+))/g)].flatMap((m) =>
      (m[1] ?? m[2]!).split("|").map((c) => c.trim()),
    );
    if (!missing.length || missing.every((c) => capabilities.has(c))) return { refused: error };
    for (const c of missing) capabilities.add(c);
  }
  return { refused: "naga asked for more capabilities than a device has" };
}

function blobPipeline(b: Record<string, unknown>): BlobPipeline {
  if ("fragment-inputs" in b) {
    const inputs = b["fragment-inputs"];
    return { fragmentInputs: Array.isArray(inputs) ? inputs.map(Number) : null };
  }
  if ("multisampled" in b) return { multisampled: b.multisampled === true };
  if ("buffers" in b) return { buffers: list(b.buffers), points: b.points === true };
  return {};
}

/** The shader models a set gets DXIL blobs for, `5.1` as FXC's DXBC; a D3D12 device runs the highest it covers. */
const DXIL_SHADER_MODELS = ["5.1", "6.0", "6.5"];

/** The lowest shader model at which wgpu-hal gives a D3D12 device the feature that grants each naga capability. */
const CAPABILITY_SHADER_MODEL: Record<string, string> = {
  SUBGROUP: "6.0",
  SUBGROUP_BARRIER: "6.0",
  SUBGROUP_VERTEX_STAGE: "6.0",
  SHADER_INT64: "6.0",
  SHADER_BARYCENTRICS: "6.1",
  PER_VERTEX: "6.1",
  MULTIVIEW: "6.1",
  SHADER_FLOAT16: "6.2",
  SHADER_INT16: "6.2",
  RAY_QUERY: "6.5",
  RAY_HIT_VERTEX_POSITION: "6.5",
  MESH_SHADER: "6.5",
  SHADER_INT64_ATOMIC_MIN_MAX: "6.6",
  SHADER_INT64_ATOMIC_ALL_OPS: "6.6",
  TEXTURE_INT64_ATOMIC: "6.6",
};

/** The DXIL facts of the compiler and the shader model; the others must agree between shader models. */
const MODEL_FACTS = new Set(["shader-model", "arguments", "fxc-flags", "dxc"]);

const modelNumber = (m: string) => {
  const [major, minor] = m.split(".").map(Number);
  return major! * 10 + minor!;
};

/** The shader models a set's DXIL blobs are built for: those at which a device can have what it needs. */
function dxilShaderModels(checked: Pick<NagaCheck, "capabilities" | "subgroups">): string[] {
  const needs = checked.capabilities.flatMap((c) => (CAPABILITY_SHADER_MODEL[c] ? [CAPABILITY_SHADER_MODEL[c]!] : []));
  if (checked.subgroups) needs.push("6.0");
  const lowest = Math.max(0, ...needs.map(modelNumber));
  return DXIL_SHADER_MODELS.filter((m) => modelNumber(m) >= lowest);
}

/**
 * Has redslangc translate the set's WGSL into a blob per entry point for each of `backends`, with the binding
 * maps of the set's own pipeline layout, and lists them in the reflection. DXIL comes at each of
 * `DXIL_SHADER_MODELS` the set's features allow. A backend or an entry point redslangc cannot build for gets no
 * blob and an advisory: the shader runs from its WGSL there.
 */
async function buildBlobs(
  compiler: string,
  s: ShaderSource,
  wgsl: string,
  reflection: SetReflection,
  checked: NagaCheck,
  backends: readonly Backend[],
  vertexBuffers: Map<string, string[]>,
  asked: boolean,
): Promise<{ blobs: CompiledShader["blobs"]; advisories: string[] }> {
  const advisories: string[] = [];
  const none = (why: string) => {
    advisories.push(`${s.sourceName} has no precompiled blobs and runs from its WGSL: ${why}`);
    return { blobs: [], advisories };
  };
  const vertex: Record<string, Record<string, unknown>> = {};
  if (backends.includes("dxil")) {
    // A DX12 vertex blob is trimmed to the locations its fragment stage reads, as wgpu-hal trims the HLSL:
    // redslangc builds one per distinct set the fragment entry points read, and one with every output.
    const fragments = reflection.entryPoints.filter((e) => e.stage === "fragment").map((e) => e.name);
    for (const v of reflection.entryPoints.filter((e) => e.stage === "vertex")) {
      vertex[v.name] = { fragments, "depth-only": true };
    }
  }
  if (backends.includes("metallib")) {
    for (const [entry, structs] of vertexBuffers) {
      const metal = [{ buffers: structs.map((name) => vertexBufferLayout(reflection.structs[name]!)) }];
      vertex[entry] = { ...vertex[entry], metal };
    }
  }
  const codegen = {
    wgsl,
    layout: codegenLayout(reflection),
    capabilities: checked.capabilities,
    subgroups: checked.subgroups,
    ...(Object.keys(vertex).length ? { vertex } : {}),
  };
  // The default request builds DXIL at 6.0; each other shader model takes a request of its own.
  const models = !backends.includes("dxil")
    ? []
    : (await takesShaderModel(compiler))
      ? dxilShaderModels(checked)
      : ["6.0"];
  const requests: Array<{ backends: Backend[]; model?: string }> = [];
  const main = backends.filter((b) => b !== "dxil" || models.includes("6.0"));
  if (main.length) requests.push({ backends: main });
  for (const model of models) if (model !== "6.0") requests.push({ backends: ["dxil"], model });
  if (backends.includes("dxil") && !models.length && asked) {
    advisories.push(
      `${s.sourceName} has no DXIL blobs and runs from its WGSL on DX12: it uses a feature of a shader model ` +
        `above ${DXIL_SHADER_MODELS.at(-1)}, the highest sk builds DXIL for`,
    );
  }
  if (!requests.length) return { blobs: [], advisories };

  const run = async (request: (typeof requests)[number]): Promise<Record<string, unknown> | string> => {
    let result: RunResult;
    try {
      result = await redslangc(compiler, {
        codegen: {
          ...codegen,
          backends: request.backends,
          ...(request.model ? { "shader-model": request.model } : {}),
        },
      });
    } catch (e) {
      if (!(e instanceof ShaderCompilerError)) throw e;
      return e.message;
    }
    const out = result.codegen;
    if (!isRecord(out)) return result.diagnostics.trim() || "the compiler returned none";
    if (out.ok !== true) return String(out.error ?? "the compiler could not translate the WGSL");
    return out;
  };
  const dxilFacts = (out: Record<string, unknown>) =>
    isRecord(out.targets) && isRecord(out.targets.dxil) ? out.targets.dxil : undefined;
  const sameFacts = (a: Record<string, unknown>, b: Record<string, unknown>) => {
    const rest = (f: Record<string, unknown>) =>
      JSON.stringify(
        Object.entries(f)
          .filter(([k]) => !MODEL_FACTS.has(k))
          .sort(([x], [y]) => (x < y ? -1 : 1)),
      );
    return rest(a) === rest(b);
  };

  const ran = await Promise.all(requests.map(run));
  const responses: Array<{ backends: Backend[]; model?: string; out: Record<string, unknown> }> = [];
  let base: Record<string, unknown> | undefined;
  let mainFailed: { backends: Backend[]; why: string } | undefined;
  for (const [i, request] of requests.entries()) {
    const out = ran[i]!;
    if (typeof out === "string") {
      if (!request.model) mainFailed = { backends: request.backends, why: out };
      else if (asked) advisories.push(`${s.sourceName} has no DXIL blobs for shader model ${request.model}: ${out}`);
      continue;
    }
    const facts = dxilFacts(out);
    if (request.model) {
      // A redslangc without the shader-model key refuses the request; one that built another model is not used.
      const why =
        !facts || facts["shader-model"] !== request.model
          ? `the compiler built shader model ${String(facts?.["shader-model"])}`
          : base && !sameFacts(base, facts)
            ? "the compiler translated it with other options"
            : undefined;
      if (why) {
        if (asked) advisories.push(`${s.sourceName} has no DXIL blobs for shader model ${request.model}: ${why}`);
        continue;
      }
    }
    base ??= facts;
    responses.push({ ...request, out });
  }
  if (!responses.length) {
    return none(mainFailed?.why ?? ran.find((r): r is string => typeof r === "string") ?? "the compiler returned none");
  }
  if (mainFailed) {
    const lost = mainFailed.backends.map((b) => (b === "dxil" ? "DXIL for shader model 6.0" : BLOB_NAME[b]));
    advisories.push(
      `${s.sourceName} has no ${lost.join(", ")} blobs, and runs from its WGSL where no other blob fits the device: ` +
        mainFailed.why,
    );
  }
  const first = responses[0]!.out;

  const blobs: CompiledShader["blobs"] = [];
  const listed: SetBlob[] = [];
  const lacking = new Map<Backend, { entries: string[]; why: Set<string> }>();
  /** Each distinct blob's file, by sha256: keys whose blobs come out byte for byte the same share one. */
  const files = new Map<string, string>();
  const disagreed = new Set<string>();
  let unsigned = false;
  for (const r of responses) {
    const model = r.model ?? String(dxilFacts(r.out)?.["shader-model"] ?? "6.0");
    for (const e of list(r.out["entry-points"])) {
      if (!isRecord(e) || typeof e.name !== "string") continue;
      const name = e.name;
      if (disagreed.has(name)) continue;
      const disagreement = interfaceDisagreement(
        reflection.entryPoints.find((p) => p.name === name),
        e,
      );
      if (disagreement) {
        disagreed.add(name);
        advisories.push(
          `${s.sourceName}: ${name} has no precompiled blobs and runs from its WGSL: ${disagreement}. ` +
            "This is a Skathi bug; please report it with the shader",
        );
        continue;
      }
      for (const backend of r.backends) {
        const shaderModel = backend === "dxil" ? model : undefined;
        const variant = shaderModel && shaderModel !== "6.0" ? `.sm${shaderModel.replace(".", "")}` : "";
        let n = 0;
        for (const b of list(e[backend])) {
          if (!isRecord(b) || typeof b.code !== "string" || typeof b.function !== "string") continue;
          const code = new Uint8Array(Buffer.from(b.code, "base64"));
          if (backend === "dxil" && unsignedDxil(code)) {
            unsigned = true;
            continue;
          }
          const hash = sha256(code);
          let file = files.get(hash);
          if (file === undefined) {
            file = `${s.key}.${name}${variant}${n ? `.${n}` : ""}.${BLOB_EXT[backend]}`;
            n++;
            files.set(hash, file);
            blobs.push({ file, code });
          }
          listed.push({
            entryPoint: name,
            backend,
            pipeline: blobPipeline(b),
            function: b.function,
            file,
            sha256: hash,
            ...(shaderModel ? { shaderModel } : {}),
          });
        }
      }
      for (const n of list(e["no-blob"])) {
        if (!isRecord(n) || !r.backends.includes(n.backend as Backend)) continue;
        if (!asked && SHADER_NO_BLOB.has(String(n.reason))) continue;
        const backend = n.backend as Backend;
        const missing = lacking.get(backend) ?? { entries: [], why: new Set<string>() };
        if (!missing.entries.includes(name)) missing.entries.push(name);
        missing.why.add(String(n.message ?? n.reason));
        lacking.set(backend, missing);
      }
    }
  }
  // An entry point with DXIL of one shader model runs it where a device covers that model.
  const dxilLacking = lacking.get("dxil");
  if (dxilLacking) {
    dxilLacking.entries = dxilLacking.entries.filter(
      (name) => !listed.some((b) => b.backend === "dxil" && b.entryPoint === name),
    );
    if (!dxilLacking.entries.length) lacking.delete("dxil");
  }
  for (const backend of backends) {
    const whys = responses.flatMap((r) => {
      const why = isRecord(r.out.unavailable) ? r.out.unavailable[backend] : undefined;
      return typeof why === "string" ? [{ model: r.model ?? "6.0", why }] : [];
    });
    if (!whys.length) continue;
    if (listed.some((b) => b.backend === backend)) {
      if (asked) {
        for (const { model, why } of whys) {
          advisories.push(`window.gpu shaders get no DXIL blobs for shader model ${model} on this machine: ${why}`);
        }
      }
      continue;
    }
    const why = whys[0]!.why;
    // A Mac without the Metal toolchain is worth saying even in a default build.
    if (asked || (backend === "metallib" && process.platform === "darwin")) {
      advisories.push(
        `window.gpu shaders get no ${BLOB_NAME[backend]} blobs on this machine and run from their WGSL on ${BLOB_API[backend]}: ${why}`,
      );
    }
  }
  const dxc = process.env.REDSLANG_DXC;
  if (unsigned && (asked || dxc)) {
    advisories.push(
      `window.gpu shaders get no DXIL blobs and run from their WGSL on DX12: the DXC that ${compiler} loaded` +
        `${dxc ? ` (REDSLANG_DXC=${dxc})` : ""} did not sign them, and D3D12 runs only signed DXIL; ` +
        "use the dxcompiler that comes with redslangc",
    );
  }
  for (const [backend, missing] of lacking) {
    const one = missing.entries.length === 1;
    advisories.push(
      `${s.sourceName}: ${missing.entries.join(", ")} ${one ? "has" : "have"} no ${BLOB_NAME[backend]} blob and ` +
        `${one ? "runs" : "run"} from its WGSL on ${BLOB_API[backend]} (${[...missing.why].join("; ")})`,
    );
  }
  const targets = backends.filter((b) => listed.some((x) => x.backend === b));
  if (!targets.length) return { blobs: [], advisories };
  const facts = (backend: Backend): Record<string, unknown> => {
    if (backend !== "dxil") {
      const of = responses.find((r) => r.backends.includes(backend))!.out.targets;
      return isRecord(of) && isRecord(of[backend]) ? of[backend] : {};
    }
    // Each DXIL blob names its shader model; the facts hold how each compiler was run.
    const merged: Record<string, unknown> = { ...base };
    delete merged["shader-model"];
    for (const r of responses) {
      const f = dxilFacts(r.out);
      if (!f || !listed.some((b) => b.backend === "dxil" && b.shaderModel === f["shader-model"])) continue;
      for (const k of ["arguments", "fxc-flags", "dxc"]) if (k in f) merged[k] = f[k];
    }
    return merged;
  };
  reflection.header = {
    ...reflection.header,
    naga: String(first.naga),
    bindingScheme: Number(first["binding-scheme"]),
    targets,
    layoutHash: String(first["layout-hash"]),
    capabilities: list(first.capabilities).map(String),
    facts: Object.fromEntries(targets.map((b) => [b, facts(b)])),
  };
  reflection.blobs = listed;
  return { blobs, advisories };
}

function varyings(fields: RField[], kind: "varyingInput" | "varyingOutput"): Varying[] {
  const out: Varying[] = [];
  const one = (f: RField, name: string, base: number) => {
    const type = reflectedText(f.type) ?? f.type?.name ?? f.type?.kind ?? "?";
    if (f.semanticName?.startsWith("SV_") && f.semanticName !== "SV_TARGET") {
      out.push({ name, builtin: f.semanticName.toLowerCase(), type });
    } else if (f.binding?.kind === kind || f.semanticName === "SV_TARGET") {
      out.push({ name, location: base + (f.binding?.index ?? 0), type });
    }
  };
  for (const f of fields) {
    if (f.type?.kind === "struct") {
      const base = f.binding?.kind === kind ? (f.binding.index ?? 0) : 0;
      const prefix = f.name ? `${f.name}.` : "";
      for (const inner of f.type.fields ?? []) one(inner, `${prefix}${inner.name}`, base);
    } else one(f, f.name ?? "", 0);
  }
  return out;
}

const VERTEX_SCALARS = new Set(["f32", "i32", "u32"]);

/** A vertex struct packs its fields one after another, each at a multiple of its size up to 4 as WebGPU wants; the stride is a multiple of 4. */
function vertexStruct(
  struct: RType,
  locations: Record<string, number>,
  refuse: (field: string, message: string) => void,
): StructSpec {
  const fields: StructSpec["fields"] = [];
  let end = 0;
  for (const f of struct.fields ?? []) {
    const text = reflectedText(f.type);
    const normalized = attr(f.userAttribs, "SkNormalized");
    const length = f.type?.kind === "vector" ? (f.type.elementCount ?? 1) : 1;
    let type: string;
    let unit: number;
    let size: number;
    if (normalized) {
      const named = String(normalized.arguments[0] ?? "");
      const format = named || `unorm8x${length}`;
      if (text !== `vec${length}<f32>` || !NORMALIZED.has(format) || !format.endsWith(`x${length}`)) {
        refuse(
          f.name,
          `${struct.name}.${f.name}: [SkNormalized] goes on a float2 or float4 and names unorm8, snorm8, unorm16 or snorm16 ` +
            `formats of that width (${[...NORMALIZED].join(", ")})`,
        );
        continue;
      }
      type = format;
      unit = format.includes("16") ? 2 : 1;
      size = unit * length;
    } else {
      const scalar = text?.replace(/^vec\d<(\w+)>$/, "$1") ?? "";
      const f16 = scalar === "f16" && (length === 2 || length === 4);
      if (!text || (!VERTEX_SCALARS.has(scalar) && !f16)) {
        refuse(
          f.name,
          `${struct.name}.${f.name}: a vertex field is a float, int or uint scalar or vector, or a half2 or half4`,
        );
        continue;
      }
      type = text;
      unit = f16 ? 2 : 4;
      size = unit * length;
    }
    const offset = roundUp(Math.min(4, size), end);
    fields.push([f.name, type, offset]);
    end = offset + size;
  }
  return {
    layout: "vertex",
    size: roundUp(4, end),
    align: 1,
    fields,
    locations,
    stepMode: attr(struct.userAttribs, "SkInstance") ? "instance" : "vertex",
  };
}

function fieldTypeText(spec: StructSpec, type: TypeSpec): string {
  return typeof type === "object" && "struct" in type && spec.layout !== "vertex" ? "Struct" : "WgslType";
}

const quote = (s: string) => JSON.stringify(s);

/** The `.d.ts` beside the `.slang` file: entry points, structs and bind group fields for tsc. */
function declarations(sourceName: string, d: DescriptorSpec, groups: SetGroup[]): string {
  const native = groups
    .map((g) => {
      const fields = g.entries.flatMap((e) => {
        const kind =
          "accelerationStructure" in e.layout
            ? "tlas"
            : e.count === undefined
              ? null
              : "sampler" in e.layout
                ? "samplers"
                : "textures";
        return kind ? [`readonly ${quote(e.name)}: ${quote(kind)}`] : [];
      });
      return fields.length ? `    readonly ${quote(g.name)}: { ${fields.join("; ")} };\n` : "";
    })
    .join("");
  const entries = Object.entries(d.entryPoints)
    .map(
      ([name, e]) =>
        `    readonly ${quote(name)}: { readonly stage: ${quote(e.stage)}` +
        (e.workgroupSize ? `; readonly workgroupSize: readonly [${e.workgroupSize.join(", ")}]` : "") +
        " };\n",
    )
    .join("");
  const structs = Object.entries(d.structs)
    .map(
      ([name, s]) =>
        `    readonly ${quote(name)}: Struct<{ ${s.fields.map(([f, t]) => `${quote(f)}: ${fieldTypeText(s, t)}`).join("; ")} }, ${quote(name)}>;\n`,
    )
    .join("");
  const bound = Object.entries(d.bindGroups)
    .map(
      ([name, fields]) => `    readonly ${quote(name)}: ${fields.length ? fields.map(quote).join(" | ") : "never"};\n`,
    )
    .join("");
  const pass = d.pass
    ? `{\n${Object.entries(d.pass)
        .map(([k, v]) => `    readonly ${k}: ${Array.isArray(v) ? `readonly [${v.join(", ")}]` : JSON.stringify(v)};\n`)
        .join("")}  }`
    : "null";
  const held = Object.entries(d.bufferStructs)
    .map(
      ([name, fields]) =>
        `    readonly ${quote(name)}: { ${Object.entries(fields)
          .map(([f, s]) => `readonly ${quote(f)}: ${quote(s)}`)
          .join("; ")} };\n`,
    )
    .join("");
  return (
    `// Generated by sk from ${sourceName}. Do not edit: it is written again when the shader compiles.\n` +
    `import type { ShaderDescriptor, Struct, WgslType } from "skathi:gpu";\n\n` +
    `declare const shader: ShaderDescriptor<\n  {\n${entries}  },\n  {\n${structs}  },\n  {\n${bound}  },\n  ${pass},\n  {\n${held}  }${native ? `,\n  {\n${native}  }` : ""}\n>;\nexport default shader;\n`
  );
}

/** The set's name for a `.slang` file: its app-relative path without the extension. */
export function shaderKey(appRoot: string, file: string): string {
  const rel = posix(relative(appRoot, file)).replace(/\.slang$/i, "");
  if (rel && !rel.startsWith("../") && rel !== ".." && !isAbsolute(rel)) return rel;
  return `external/${sha256(rel).slice(0, 16)}/${basename(file).replace(/\.slang$/i, "")}`;
}

export const SHADERS_DIR = "shaders";

/** A set's files on disk; `blobs` by their name relative to the sets' folder. */
export interface SetFiles {
  wgsl: string;
  json: string;
  blobs: Array<{ file: string; path: string }>;
}

/** The blobs first and the reflection last: a host that reads the reflection finds every file it lists. */
export function writeShaderSet(dir: string, c: CompiledShader): SetFiles {
  const wgsl = join(dir, `${c.key}.wgsl`);
  const json = join(dir, `${c.key}.json`);
  mkdirSync(dirname(wgsl), { recursive: true });
  const blobs = c.blobs.map((b) => {
    const path = join(dir, b.file);
    writeFileSync(path, b.code);
    return { file: b.file, path };
  });
  writeFileSync(wgsl, c.wgsl);
  writeFileSync(json, `${JSON.stringify(c.reflection, null, 2)}\n`);
  return { wgsl, json, blobs };
}

export function writeShaderTypes(c: CompiledShader): void {
  const path = `${c.file}.d.ts`;
  if (existsSync(path) && readFileSync(path, "utf8") === c.dts) return;
  writeFileSync(path, c.dts);
}

/** The module a `.slang` import evaluates to. */
export const shaderModule = (c: CompiledShader): string =>
  `import { defineShader } from "skathi:gpu";\nexport default defineShader(${JSON.stringify(c.descriptor)});\n`;

export interface ShaderOptions {
  appRoot: string;
  /** Where the sets go: `<outDir>/<key>.wgsl` and `.json`. */
  outDir: string;
  /** The redslangc to run; the pinned release (or SK_REDSLANGC) without one. */
  compiler?: string | undefined;
  /** Called with each shader compiled, and the set files written for it. */
  built?: ((c: CompiledShader, files: SetFiles) => void) | undefined;
  /** The blobs to build besides the WGSL; none by default. */
  backends?: readonly Backend[] | undefined;
  /** See {@link CompileOptions.asked}. */
  asked?: boolean | undefined;
  /** Each advisory about blobs once: why a shader runs from its WGSL on some backend. */
  advisory?: ((line: string) => void) | undefined;
  /** The shader, each of the app's modules it imports, and each it names that does not exist yet: a watcher rebuilds the importer when one changes. */
  depends?: ((file: string) => void) | undefined;
  /** A broken shader that sk check compiles on its own, or one with no compiler to build it, becomes an empty module. */
  lenient?: boolean | undefined;
}

/** What the bundler plugins call for a `.slang` import; they stay free of the compiler's Bun-only modules. */
export interface ShaderImports {
  load(file: string): Promise<string>;
}

export const shaderImports = (o: ShaderOptions): ShaderImports => ({ load: (file) => slangImport(o, file) });

let compilerPath: Promise<string> | null = null;
const compiled = new Map<string, Promise<CompiledShader>>();
/** The newest compile of each set: an older one that ends after it does not write over its files. */
const newest = new Map<string, number>();
let compiles = 0;
/** Advisories already given: the same backend is missing for every shader of a build. */
const advised = new Set<string>();

/** Compiles an imported `.slang` file, writes its set and `.d.ts`, and returns the module the import evaluates to. */
export async function slangImport(o: ShaderOptions, file: string): Promise<string> {
  const source = readText(file);
  const { helpers, missing } = shaderModules(file, source);
  for (const dependency of [file, ...helpers.keys(), ...missing]) o.depends?.(dependency);
  const lenient = o.lenient === true && checkedByApp(o.appRoot, file);
  let compiler: string;
  try {
    compiler = o.compiler ?? (await (compilerPath ??= resolveCompiler().then((c) => c.path)));
  } catch (e) {
    compilerPath = null;
    if (lenient) return "export default {};\n";
    throw e;
  }
  const key = shaderKey(o.appRoot, file);
  const set = join(o.outDir, key);
  const helperIds = [...helpers].map(([f, t]) => `${f}\0${sha256(t)}`);
  const backends = o.backends ?? [];
  const id = [file, key, compiler, sha256(source), ...helperIds, o.outDir, backends.join(","), o.asked].join("\0");
  let pending = compiled.get(id);
  if (!pending) {
    pending = compileGpuShader(
      compiler,
      { file, source, sourceName: `${key}.slang`, key },
      { backends, asked: o.asked },
    );
    compiled.set(id, pending);
  }
  const mine = ++compiles;
  newest.set(set, mine);
  let c: CompiledShader;
  try {
    c = await pending;
  } catch (e) {
    compiled.delete(id);
    if (!(e instanceof EffectsError) && !(e instanceof ShaderCompilerError)) throw e;
    if (lenient) return "export default {};\n";
    if (e instanceof ShaderCompilerError) throw e;
    throw new Error(`the shader does not compile:\n${formatProblems(e.problems)}`);
  }
  if (newest.get(set) === mine) {
    const files = writeShaderSet(o.outDir, c);
    writeShaderTypes(c);
    for (const line of c.advisories) {
      if (advised.has(line)) continue;
      advised.add(line);
      o.advisory?.(line);
    }
    o.built?.(c, files);
  }
  return shaderModule(c);
}

const SKIPPED_DIRS = new Set(["node_modules", "dist", "target"]);

/** Whether `appSlangFiles` lists the file, so sk check compiles it. */
function checkedByApp(appRoot: string, file: string): boolean {
  const rel = relative(appRoot, file);
  if (!rel || isAbsolute(rel)) return false;
  return rel.split(sep).every((part) => part !== ".." && !part.startsWith(".") && !SKIPPED_DIRS.has(part));
}

/** Every `.slang` of the app, outside node_modules, dist and hidden folders. */
export function appSlangFiles(appRoot: string): string[] {
  const out: string[] = [];
  const walk = (dir: string) => {
    let entries: import("node:fs").Dirent[];
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (entry.name.startsWith(".") || SKIPPED_DIRS.has(entry.name)) continue;
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.name.endsWith(".slang")) out.push(path);
    }
  };
  walk(appRoot);
  return out.sort();
}

/**
 * Checks every `.slang` of the app as sk build would treat it: the rules for all, a compile for each window.gpu
 * shader. `unavailable` is why some shaders were not compiled: the compiler could not be found, or it failed.
 * `unvalidated` lists the shaders that compiled to WGSL the compiler could not validate, with the reason.
 */
export async function checkAppShaders(
  appRoot: string,
  compiler: () => Promise<string>,
): Promise<{
  problems: Problem[];
  unavailable: ShaderCompilerError | null;
  unvalidated: Array<{ file: string; reason: string }>;
}> {
  const problems: Problem[] = [];
  const unvalidated: Array<{ file: string; reason: string }> = [];
  const shaders: string[] = [];
  for (const file of appSlangFiles(appRoot)) {
    const source = readText(file);
    const c = classify(file, source);
    problems.push(...c.problems);
    if (c.kind === "shader" && !c.problems.length) shaders.push(file);
  }
  if (!shaders.length) return { problems, unavailable: null, unvalidated };
  let path: string;
  try {
    path = await compiler();
  } catch (e) {
    if (!(e instanceof ShaderCompilerError)) throw e;
    return { problems, unavailable: e, unvalidated };
  }
  let unavailable: ShaderCompilerError | null = null;
  for (const file of shaders) {
    try {
      const source = readText(file);
      const key = shaderKey(appRoot, file);
      const compiled = await compileGpuShader(path, { file, source, sourceName: `${key}.slang`, key });
      writeShaderTypes(compiled);
      if (compiled.unvalidated !== undefined) unvalidated.push({ file, reason: compiled.unvalidated });
    } catch (e) {
      if (e instanceof ShaderCompilerError) unavailable ??= e;
      else if (e instanceof EffectsError) problems.push(...e.problems.filter((p) => p.severity === "error"));
      else throw e;
    }
  }
  return { problems, unavailable, unvalidated };
}
