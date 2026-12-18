// Effect shader compiler: `.slang` -> one fragment stage per renderer target (`TARGETS`: HLSL for
// DirectX, WGSL for gpui_renderer_wgpu, MSL for Metal) + a reflected schema (`effects.json`), through redslangc.
// `sk build`, `sk dev` and `sk check` run it over an app's shaders/*.slang; scripts/shaders.ts over the
// built-ins.
//
// An effect author writes one struct (`[SkEffect("ripple")] struct Ripple : IEffect { ... }`); see css/schema.ts.
// The renderer supplies the shared vertex stage for all effects.

import { mkdirSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { basename, join, relative } from "node:path";
import { EffectsError, type Problem } from "./common/problem";
import { codeOf, readText, sha256 } from "./common/text";
import { reflectEnums } from "./css/enums";
import {
  buildSchema,
  type EffectSchema,
  findStruct,
  REFLECT_PARAM,
  type Reflection,
  SCHEMA,
  SchemaError,
  schemaProblem,
} from "./css/schema";
import { TARGETS, type Target, type TargetName } from "./css/targets";
import { ENTRY, PROBE_ENTRY, probeWrapper, realWrapper } from "./css/wrapper";
import type { DeclaredModule } from "./gpu/reflection";
import { type CompilerMessage, PIN, runCompiler, ShaderCompilerError } from "./redslangc";

export { EffectsError, formatProblems, type Problem } from "./common/problem";
export { codeOf } from "./common/text";
export { type EffectSchema, parseDefault, SCHEMA } from "./css/schema";
export type { TargetName } from "./css/targets";

export const PRELUDE = join(import.meta.dir, "sk.slang");

/**
 * The standard library beside the prelude: `effects/sk/color.slang` is `import sk.color;`. Served by name rather
 * than through a search path, so `#line` directives never carry a machine's path.
 */
export const STD_MODULES: Array<[name: string, file: string]> = readdirSync(join(import.meta.dir, "sk"))
  .filter((f) => f.endsWith(".slang"))
  .sort()
  .map((f) => [`sk.${f.slice(0, -".slang".length)}`, join(import.meta.dir, "sk", f)]);

/**
 * The built-in numbering is a contract: this list, `gpui::effect_id`, the pipeline tables in `gpui_platform_windows` and
 * `gpui_renderer_wgpu`, and the ids in `crates/sk-effects/generated/effects.json`. It is not alphabetical.
 */
export const BUILTIN_EFFECTS = ["frost", "noise", "glow"];

export interface EffectSource {
  /** The `.slang` file. */
  file: string;
  /** Its name in `#line` directives, diagnostics and the generated header: stable across machines. */
  sourceName: string;
  struct: string;
  source: string;
}

export type D3DFormat = "dxil" | "dxbc";

interface EffectOptions {
  formats?: readonly D3DFormat[];
  renderer?: boolean;
}

export type Compiled = {
  file: string;
  effect: EffectSchema;
  /** The generated source per target, in `TARGETS` order. */
  outputs: Array<{ target: TargetName; code: string }>;
  bytecode?: Partial<Record<D3DFormat, Buffer>>;
  reflection: unknown;
  sourceSha256: string;
  warnings: Problem[];
};

interface RunResult {
  modules: DeclaredModule[];
  ok: boolean;
  code: Partial<Record<TargetName, string>>;
  bytecode?: Partial<Record<D3DFormat, Buffer>>;
  reflection: Reflection | null;
  messages: CompilerMessage[];
  diagnostics: string;
}

async function redslangc(
  compiler: string,
  s: EffectSource,
  source: string,
  entry: string,
  targets: Target[],
  includes: string[],
  formats: readonly D3DFormat[] = [],
): Promise<RunResult> {
  const args = [
    "-",
    "--module",
    stemOf(s.file).replace(/[^A-Za-z0-9_]/g, "_"),
    "--source-name",
    s.sourceName,
    "--import",
    `sk=${PRELUDE}`,
    ...STD_MODULES.flatMap(([name, file]) => ["--import", `${name}=${file}`]),
    ...includes.flatMap((dir) => ["-I", dir]),
    ...targets.flatMap((t) => ["-t", t.spec]),
    ...formats.flatMap((format) => ["-t", format]),
    "-e",
    entry,
    // Pinned even though no effect takes a matrix yet: Slang 2026.14 flipped this default.
    "--matrix-layout",
    "row-major",
    ...(entry === PROBE_ENTRY ? ["--declarations"] : []),
  ];
  const out = await runCompiler(compiler, args, source);
  const code: Partial<Record<TargetName, string>> = {};
  for (const t of targets) {
    const text = out.json[t.name];
    if (typeof text === "string") code[t.name] = text;
  }
  const modules = (out.json.declarations as { modules: DeclaredModule[] } | null)?.modules ?? [];
  const result: RunResult = { ...out, modules, code, reflection: (out.json.reflection as Reflection | null) ?? null };
  if (out.ok && formats.length) {
    result.bytecode = {};
    for (const format of formats) {
      const encoded = out.json[format];
      if (typeof encoded !== "string") throw new ShaderCompilerError(`redslangc returned no ${format} for ${s.file}`);
      result.bytecode[format] = Buffer.from(encoded, "base64");
    }
  }
  return result;
}

/**
 * The register each top-level parameter landed on: the contract with the D3D11 renderer
 * (t0 backdrop, t1 instance buffer, t2 snapshot, b0 globals, s1 clamp).
 */
function bindings(reflection: Reflection | null): Array<Record<string, unknown>> {
  const params = Array.isArray(reflection?.parameters) ? reflection.parameters : [];
  return params
    .filter((p) => p?.name !== REFLECT_PARAM)
    .map((p) => ({ name: p?.name, kind: p?.binding?.kind, index: p?.binding?.index }));
}

export const stemOf = (file: string): string => basename(file).replace(/\.slang$/, "");

const DECLARES_EFFECT = /\[\s*SkEffect\s*\(/;

/** An `[SkEffect(...)]` outside comments: the file is a CSS effect. */
export const declaresEffect = (source: string): boolean => DECLARES_EFFECT.test(codeOf(source));

function slangFiles(dir: string): string[] {
  return (readdirSync(dir, { recursive: true }) as string[])
    .filter((f) => f.endsWith(".slang"))
    .map((f) => join(dir, f))
    .sort();
}

/** The effects under `dir`: every `.slang` that declares an `[SkEffect]`; the rest are modules they import. */
export function discover(
  dir: string,
  sourceName: (file: string) => string,
): { sources: EffectSource[]; problems: Problem[] } {
  const sources: EffectSource[] = [];
  const problems: Problem[] = [];
  const stems = new Map<string, string>();
  for (const file of slangFiles(dir)) {
    const source = readText(file);
    if (!declaresEffect(source)) continue;
    const f = relative(dir, file);
    try {
      if (stemOf(file) === "sk") {
        throw new SchemaError(`${f}: an effect cannot be named sk.slang — \`sk\` is the prelude's module`);
      }
      const other = stems.get(stemOf(file));
      if (other) throw new SchemaError(`${f}: ${other} is an effect file with the same name; rename one`);
      stems.set(stemOf(file), f);
      sources.push({ file, sourceName: sourceName(file), struct: findStruct(file, source), source });
    } catch (e) {
      if (!(e instanceof SchemaError)) throw e;
      problems.push(schemaProblem(file, source, e));
    }
  }
  return { sources, problems };
}

/** Messages at the author's lines; those in the appended wrapper count from its first line. */
function problemsOf(messages: CompilerMessage[], s: EffectSource, userLines: number): Problem[] {
  return messages.map((m) => {
    const line = m.line ?? 0;
    const ours = m.file === s.sourceName;
    const inUser = ours && line <= userLines;
    return {
      severity: m.severity,
      file: inUser ? s.file : ours ? "<engine wrapper>" : (m.file ?? "<unknown>"),
      line: ours && !inUser ? line - userLines : line,
      column: m.column ?? 0,
      message: m.message,
    };
  });
}

function failure(r: RunResult, s: EffectSource, userLines: number): EffectsError {
  let problems = problemsOf(r.messages, s, userLines);
  if (problems.some((p) => p.severity === "error" && p.file === s.file)) {
    problems = problems.filter((p) => p.file !== "<unknown>");
  }
  if (!problems.some((p) => p.severity === "error")) {
    problems.push({ severity: "error", file: s.file, line: 0, column: 0, message: r.diagnostics.trim() });
  }
  return new EffectsError(problems);
}

function header(effect: EffectSchema, s: EffectSource): string {
  const output = effect.backdrop
    ? "premultiplied RGBA, written with blending disabled (it owns its quad)"
    : "premultiplied RGBA, blended One, OneMinusSrcAlpha";
  return (
    `// GENERATED by the Skathi effect compiler — DO NOT EDIT.\n` +
    `//\n` +
    `//   effect:     ${effect.name}\n` +
    `//   struct:     ${effect.struct}\n` +
    `//   source:     ${s.sourceName}\n` +
    `//   signature:  ${effect.signature}\n` +
    `//   slang:      ${PIN.slang}\n` +
    `//   schema:     ${SCHEMA}\n` +
    `//   src-sha256: ${sha256(s.source)}\n` +
    `//   output:     ${output}\n` +
    `//\n`
  );
}

async function compile(
  compiler: string,
  s: EffectSource,
  includes: string[],
  options: EffectOptions,
): Promise<Compiled> {
  const userLines = s.source.split("\n").length;

  // Reflection only; the probe's cbuffer is dropped from the HLSL, which is discarded.
  const probe = await redslangc(
    compiler,
    s,
    `${s.source}\n${probeWrapper(s.struct)}`,
    PROBE_ENTRY,
    [TARGETS[0]!],
    includes,
  );
  if (!probe.ok) throw failure(probe, s, userLines);
  await reflectEnums(s, probe.reflection, probe.modules, STD_MODULES, async (declaration) => {
    const source = `${s.source}\n${declaration}\n${probeWrapper("sk_EnumCases")}`;
    const values = await redslangc(compiler, s, source, PROBE_ENTRY, [TARGETS[0]!], includes);
    if (!values.ok) throw failure(values, s, userLines);
    return values.reflection;
  });
  const { effect, fields } = buildSchema(probe.reflection, s.struct, basename(s.file));

  const entry = options.renderer ? `${effect.name}_fragment` : ENTRY;
  const real = await redslangc(
    compiler,
    s,
    `${s.source}\n${realWrapper(effect, fields, entry)}`,
    entry,
    TARGETS,
    includes,
    options.formats,
  );
  if (!real.ok) throw failure(real, s, userLines);
  const top = header(effect, s);
  const outputs = TARGETS.map((target) => {
    const body = real.code[target.name];
    if (body === undefined) throw new ShaderCompilerError(`redslangc returned no ${target.name} for ${s.file}`);
    target.check(body, s.file, entry);
    return {
      target: target.name,
      code: options.renderer ? body.replaceAll("\r\n", "\n") : `${top}${target.note}\n${body}`,
    };
  });

  return {
    file: s.file,
    effect,
    outputs,
    ...(real.bytecode && { bytecode: real.bytecode }),
    reflection: bindings(real.reflection),
    sourceSha256: sha256(s.source),
    warnings: problemsOf(real.messages, s, userLines).filter((p) => p.severity !== "error"),
  };
}

/** Compiles every source, in parallel; an `EffectsError` lists every effect's problems at once. */
export async function compileEffects(
  compiler: string,
  sources: EffectSource[],
  includes: string[] = [],
  options: EffectOptions = {},
): Promise<Compiled[]> {
  const results: Array<Compiled | Problem[]> = new Array(sources.length);
  let next = 0;
  const worker = async () => {
    while (next < sources.length) {
      const i = next++;
      const s = sources[i]!;
      try {
        results[i] = await compile(compiler, s, includes, options);
      } catch (e) {
        if (e instanceof EffectsError) results[i] = e.problems;
        else if (e instanceof SchemaError) results[i] = [schemaProblem(s.file, s.source, e)];
        else throw e;
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(sources.length, availableParallelism()) }, worker));
  const problems = results.flatMap((r) => (Array.isArray(r) ? r : []));
  if (problems.length) throw new EffectsError(problems);
  return results as Compiled[];
}

export interface EffectFile {
  name: string;
  text: string;
}

const outputName = (c: Compiled, target: TargetName) => `${stemOf(c.file)}.${target}`;

/** The generated sources and, last, the effects.json that lists them. */
export function effectFiles(
  kind: "builtin" | "user",
  compiled: Compiled[],
  sourceOf: (file: string) => string,
): EffectFile[] {
  const manifest = {
    schema: SCHEMA,
    slang: PIN.slang,
    compiler: `redslangc ${PIN.version}`,
    kind,
    preludeSha256: sha256([PRELUDE, ...STD_MODULES.map(([, file]) => file)].map(readText).join("\0")),
    effects: compiled.map((c, id) => {
      const e = c.effect;
      return {
        id,
        name: e.name,
        struct: e.struct,
        doc: e.doc,
        backdrop: e.backdrop,
        content: e.content,
        history: e.history,
        backdropLinear: e.backdropLinear,
        ...Object.fromEntries(c.outputs.map((o) => [o.target, outputName(c, o.target)])),
        source: sourceOf(c.file),
        sourceSha256: c.sourceSha256,
        generatedSha256: Object.fromEntries(c.outputs.map((o) => [o.target, sha256(o.code)])),
        signature: e.signature,
        backdropRadiusParam: e.backdropRadiusParam,
        backdropReachParam: e.backdropReachParam,
        bleedParam: e.bleedParam,
        animatedParam: e.animatedParam,
        pointerParam: e.pointerParam,
        pointerTimesParam: e.pointerTimesParam,
        pressParam: e.pressParam,
        releaseParam: e.releaseParam,
        qualityParam: e.qualityParam,
        clockSlots: e.clockSlots,
        clockWindow: e.clockWindow,
        params: e.params,
        bindings: c.reflection,
      };
    }),
  };
  return [
    ...compiled.flatMap((c) => c.outputs.map((o) => ({ name: outputName(c, o.target), text: o.code }))),
    { name: "effects.json", text: `${JSON.stringify(manifest, null, 2)}\n` },
  ];
}

export const appShadersDir = (appRoot: string) => join(appRoot, "shaders");

/** Whether the app has effects of its own: any `shaders/*.slang`. */
export function hasAppEffects(appRoot: string): boolean {
  const dir = appShadersDir(appRoot);
  try {
    return statSync(dir).isDirectory() && slangFiles(dir).some((f) => declaresEffect(readText(f)));
  } catch {
    return false;
  }
}

export interface AppEffects {
  compiled: Compiled[];
  files: EffectFile[];
  warnings: Problem[];
}

/** An error at the file's `[SkEffect]`. */
function effectProblem(c: Compiled, message: string): Problem {
  const lines = readText(c.file).split("\n");
  const at = lines.findIndex((l) => l.includes("SkEffect"));
  return {
    severity: "error",
    file: c.file,
    line: at + 1,
    column: at < 0 ? 0 : lines[at]!.indexOf("SkEffect") + 1,
    message,
  };
}

/** Compiles `<appRoot>/shaders/*.slang`; the app's shaders directory is an include path too, for shared helpers. */
export async function compileAppEffects(appRoot: string, compiler: string): Promise<AppEffects> {
  const dir = appShadersDir(appRoot);
  const posix = (file: string) => relative(appRoot, file).split(/[\\/]/).join("/");
  const { sources, problems } = discover(dir, (file) => `${posix(file)}+wrapper`);
  if (problems.length) throw new EffectsError(problems);
  const compiled = await compileEffects(compiler, sources, [dir]);
  const seen = new Map<string, string>();
  for (const c of compiled) {
    const name = c.effect.name;
    if (BUILTIN_EFFECTS.includes(name)) {
      problems.push(effectProblem(c, `[SkEffect("${name}")] shadows a built-in effect; pick another name`));
    }
    const previous = seen.get(name);
    if (previous) {
      problems.push(
        effectProblem(c, `[SkEffect("${name}")] is declared in ${basename(previous)} too; names must be unique`),
      );
    }
    seen.set(name, c.file);
  }
  if (problems.length) throw new EffectsError(problems);
  return { compiled, files: effectFiles("user", compiled, posix), warnings: compiled.flatMap((c) => c.warnings) };
}

/** Write effects.json last. Only prune stale shaders in directories owned by the build. */
export function writeEffectFiles(dir: string, files: EffectFile[], { prune = true } = {}): void {
  mkdirSync(dir, { recursive: true });
  if (prune) {
    const keep = new Set(files.map((f) => f.name));
    for (const name of readdirSync(dir)) {
      if (!keep.has(name) && /\.(hlsl|wgsl|metal)$/.test(name)) rmSync(join(dir, name), { force: true });
    }
  }
  for (const f of files) if (f.name !== "effects.json") writeFileSync(join(dir, f.name), f.text);
  const manifest = files.find((f) => f.name === "effects.json");
  if (manifest) writeFileSync(join(dir, manifest.name), manifest.text);
}
