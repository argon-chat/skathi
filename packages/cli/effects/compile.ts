// Effect shader compiler: `.slang` -> a fragment stage per renderer and a reflected schema. Apps ship WGSL
// and the target's native binaries. The built-in reference shaders keep the intermediate text.
// `sk build`, `sk dev` and `sk check` run it over an app's shaders/*.slang; scripts/shaders.ts over the
// built-ins.
//
// An effect author writes one struct (`[SkEffect("ripple")] struct Ripple : IEffect { ... }`); see css/schema.ts.
// The renderer supplies the shared vertex stage for all effects.

import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { basename, join, relative } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { currentPlatform, type Platform } from "../cli/platform";
import { EffectsError, type Problem } from "./common/problem";
import { byText, codeOf, posix, readText, sha256, withoutStrings } from "./common/text";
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
import { finalColorBlobs } from "./final-color";
import type { DeclaredModule } from "./gpu/reflection";
import { ShaderInputs } from "./inputs";
import { type Apple, metallib } from "./metallib";
import {
  type CompilerMessage,
  compilerStamp,
  compilerVersion,
  compileShaders,
  PIN,
  runCompiler,
  ShaderCompilerError,
} from "./redslangc";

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
export type EffectTarget = "windows" | Apple | "wgpu";
export const APP_EFFECT_SCHEMA = 18;
type EffectFormat = D3DFormat | "metallib" | "wgsl";
const D3D_FORMATS = ["dxil", "dxbc"] as const;

export const effectTarget = (platform: Platform = currentPlatform()): EffectTarget =>
  platform === "linux" ? "wgpu" : platform;

export function effectFormats(target: EffectTarget): readonly EffectFormat[] {
  if (target === "windows") return [...D3D_FORMATS, "wgsl"];
  return target === "wgpu" ? ["wgsl"] : ["metallib", "wgsl"];
}

export interface EffectWatch {
  visit: (file: string) => void;
  previous: Map<string, { id: string; inputs: ShaderInputs; compiled: Compiled }>;
}

interface EffectOptions {
  formats?: readonly D3DFormat[];
  metal?: Apple | undefined;
  renderer?: boolean;
  app?: boolean;
  watch?: EffectWatch | undefined;
  inputs?: ShaderInputs;
}

export type Compiled = {
  file: string;
  effect: EffectSchema;
  /** The generated source per target, in `TARGETS` order. */
  outputs: Array<{ target: TargetName; code: string }>;
  bytecode?: Partial<Record<D3DFormat | "metallib", Buffer>>;
  reflection: unknown;
  sourceSha256: string;
  warnings: Problem[];
};

interface RunResult {
  modules: DeclaredModule[];
  ok: boolean;
  code: Partial<Record<TargetName, string>>;
  bytecode?: Partial<Record<D3DFormat | "metallib", Buffer>>;
  reflection: Reflection | null;
  messages: CompilerMessage[];
  diagnostics: string;
}

let library: Record<string, string> | undefined;

async function redslangc(
  compiler: string,
  s: EffectSource,
  source: string,
  entry: string,
  targets: Target[],
  includes: string[],
  options: EffectOptions,
): Promise<RunResult> {
  const probe = entry === PROBE_ENTRY;
  const formats = probe ? [] : (options.formats ?? []);
  library ??= Object.fromEntries([
    ["sk", readText(PRELUDE)],
    ...STD_MODULES.map(([name, file]) => [name, readText(file)]),
  ]);
  const request = {
    source,
    module: stemOf(s.file).replace(/[^A-Za-z0-9_]/g, "_"),
    "source-name": s.sourceName,
    import: library,
    include: includes,
    target: [...targets.map((t) => t.spec), ...formats],
    entry: [entry],
    "matrix-layout": "row-major",
    declarations: probe,
    "no-line-directives": options.app === true,
  };
  const run = (input: object) => {
    const compile = () => runCompiler(compiler, input);
    return options.inputs ? options.inputs.run(compile) : compile();
  };
  let out = await run(request);
  // Native compilers diagnose generated code. Only pay for line directives on a failure.
  const located = () => run({ ...request, "no-line-directives": false });
  if (!out.ok && formats.length && options.app) {
    const mapped = await located();
    if (!mapped.ok) out = mapped;
  }
  const code: Partial<Record<TargetName, string>> = {};
  for (const t of targets) {
    const text = out.json[t.name];
    if (typeof text === "string") code[t.name] = text;
  }
  const modules = (out.json.declarations as { modules: DeclaredModule[] } | null)?.modules ?? [];
  const result: RunResult = { ...out, modules, code, reflection: (out.json.reflection as Reflection | null) ?? null };
  if (!probe && out.ok && options.metal && code.metal) {
    try {
      result.bytecode = { metallib: metallib(options.metal, code.metal) };
    } catch (e) {
      if (e instanceof ShaderCompilerError && e.message.includes("shader.metal:")) {
        const mapped = await located();
        if (mapped.ok && typeof mapped.json.metal === "string") metallib(options.metal, mapped.json.metal);
      }
      throw e;
    }
  }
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
    .sort((a, b) => byText(posix(a), posix(b)))
    .map((f) => join(dir, f));
}

/** The effects under `dir`: every `.slang` that declares an `[SkEffect]`; the rest are modules they import. */
export function discover(
  dir: string,
  sourceName: (file: string) => string,
): { sources: EffectSource[]; problems: Problem[] } {
  const sources: EffectSource[] = [];
  const problems: Problem[] = [];
  const stems = new Map<string, string>();
  for (const file of existsSync(dir) ? slangFiles(dir) : []) {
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
    options,
  );
  if (!probe.ok) throw failure(probe, s, userLines);
  await reflectEnums(s, probe.reflection, probe.modules, STD_MODULES, async (declaration) => {
    const source = `${s.source}\n${declaration}\n${probeWrapper("sk_EnumCases")}`;
    const values = await redslangc(compiler, s, source, PROBE_ENTRY, [TARGETS[0]!], includes, options);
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
    options,
  );
  if (!real.ok) throw failure(real, s, userLines);
  const top = options.renderer || options.app ? "" : header(effect, s);
  const outputs = TARGETS.map((target) => {
    const body = real.code[target.name];
    if (body === undefined) throw new ShaderCompilerError(`redslangc returned no ${target.name} for ${s.file}`);
    target.check(body, s.file, entry);
    return {
      target: target.name,
      code: top ? `${top}${target.note}\n${body}` : body.replaceAll("\r\n", "\n"),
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
  const { watch } = options;
  if (watch) {
    const current = new Set(sources.map((s) => s.file));
    for (const file of watch.previous.keys()) if (!current.has(file)) watch.previous.delete(file);
  }
  const build = async (s: EffectSource) => {
    if (!watch) return compile(compiler, s, includes, options);
    const id = JSON.stringify([
      compilerStamp(compiler),
      process.env.REDSLANG_DXC,
      options.formats,
      options.metal,
      sha256(s.source),
    ]);
    const before = watch.previous.get(s.file);
    const inputs = new ShaderInputs(before?.inputs, watch.visit);
    if (before?.id === id && inputs.unchanged) return before.compiled;
    const compiled = await compile(compiler, s, includes, { ...options, inputs });
    watch.previous.set(s.file, { id, inputs, compiled });
    return compiled;
  };
  const results = await compileShaders(sources, async (s) => {
    try {
      return await build(s);
    } catch (e) {
      if (e instanceof EffectsError) return e.problems;
      if (e instanceof SchemaError) return [schemaProblem(s.file, s.source, e)];
      throw e;
    }
  });
  const problems = results.flatMap((r) => (Array.isArray(r) ? r : []));
  if (problems.length) throw new EffectsError(problems);
  return results as Compiled[];
}

export interface EffectFile {
  name: string;
  text: string;
}

const outputName = (c: Compiled, target: string) => `${stemOf(c.file)}.${target}`;
const codeFor = (c: Compiled, language: TargetName) => c.outputs.find((o) => o.target === language)!.code;

function nativeSourceHash(c: Compiled, target: EffectTarget): string {
  const code = codeFor(c, target === "windows" ? "hlsl" : "metal");
  return sha256(code);
}

function generatedFiles<T extends string | Buffer>(
  kind: "builtin" | "user",
  compiled: Compiled[],
  sourceOf: (file: string) => string,
  outputsOf: (c: Compiled) => { target: string; code: T }[],
  app?: {
    target: EffectTarget;
    version: string;
    slang: string;
    finalColor?: Awaited<ReturnType<typeof finalColorBlobs>>["manifest"];
  },
) {
  const files: { name: string; data: T }[] = [];
  const manifest = {
    schema: app ? APP_EFFECT_SCHEMA : SCHEMA,
    slang: app?.slang ?? PIN.slang,
    compiler: `redslangc ${app?.version ?? PIN.version}`,
    kind,
    ...(app && { target: app.target }),
    ...(app?.finalColor && { finalColor: app.finalColor }),
    preludeSha256: sha256([PRELUDE, ...STD_MODULES.map(([, file]) => file)].map(readText).join("\0")),
    effects: compiled.map((c, id) => {
      const e = c.effect;
      const outputs = outputsOf(c);
      for (const o of outputs) files.push({ name: outputName(c, o.target), data: o.code });
      return {
        id,
        name: e.name,
        struct: e.struct,
        doc: e.doc,
        backdrop: e.backdrop,
        content: e.content,
        history: e.history,
        backdropLinear: e.backdropLinear,
        ...Object.fromEntries(outputs.map((o) => [o.target, outputName(c, o.target)])),
        source: sourceOf(c.file),
        sourceSha256: c.sourceSha256,
        ...(app &&
          app.target !== "wgpu" && {
            nativeSourceSha256: nativeSourceHash(c, app.target),
          }),
        generatedSha256: Object.fromEntries(outputs.map((o) => [o.target, sha256(o.code)])),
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
  return { files, manifest: `${JSON.stringify(manifest, null, 2)}\n` };
}

/** Source references for the built-ins and renderer tests. */
export function effectFiles(
  kind: "builtin" | "user",
  compiled: Compiled[],
  sourceOf: (file: string) => string,
): EffectFile[] {
  const { files, manifest } = generatedFiles(kind, compiled, sourceOf, (c) => c.outputs);
  return [...files.map(({ name, data }) => ({ name, text: data })), { name: "effects.json", text: manifest }];
}

export const appShadersDir = (appRoot: string) => join(appRoot, "shaders");

function outputHook(dir: string) {
  const file = join(dir, "render.slang");
  return existsSync(file) && /\bfinalColor\s*\(/.test(withoutStrings(codeOf(readText(file)))) ? file : undefined;
}

/** Whether the app declares a CSS effect or a window output hook. */
export function hasAppEffects(appRoot: string): boolean {
  const dir = appShadersDir(appRoot);
  try {
    return (
      statSync(dir).isDirectory() && (!!outputHook(dir) || slangFiles(dir).some((f) => declaresEffect(readText(f))))
    );
  } catch {
    return false;
  }
}

export interface AppEffects {
  compiled: Compiled[];
  names: string[];
  files: { name: string; data: Buffer }[];
  warnings: Problem[];
}

function readPrebuilt(dir: string, name: string): Buffer {
  try {
    return readFileSync(join(dir, name));
  } catch (e) {
    throw new ShaderCompilerError(`--prebuilt-effects cannot read ${name}. Copy the complete effects directory. ${e}`);
  }
}

/** Compile native app fragments or verify a matching set built on the target OS. */
export async function compileEffectBlobs(
  compiler: string,
  sources: EffectSource[],
  includes: string[],
  sourceOf: (file: string) => string,
  target: EffectTarget = effectTarget(),
  prebuilt?: string,
  hook?: string,
  watch?: EffectWatch,
): Promise<AppEffects> {
  const host =
    target === "wgpu"
      ? "any supported OS"
      : target === "windows"
        ? "Windows"
        : "a Mac with Xcode and its Metal Toolchain";
  if (!prebuilt && target !== "wgpu" && process.platform !== (target === "windows" ? "win32" : "darwin")) {
    throw new ShaderCompilerError(
      `Building ${target} app effects requires ${host}. Run sk build --payload-only there, then pass ` +
        "the resulting dist/debug/.sk/effects directory to this build with --prebuilt-effects <dir>.",
    );
  }
  const version = compilerVersion(compiler);
  if (prebuilt && (version.version !== PIN.version || version.slang !== PIN.slang)) {
    throw new ShaderCompilerError(`--prebuilt-effects requires redslangc ${PIN.version} (Slang ${PIN.slang}).`);
  }
  const compiled = await compileEffects(compiler, sources, includes, {
    app: true,
    watch,
    formats: target === "windows" && !prebuilt ? D3D_FORMATS : [],
    metal: target !== "windows" && target !== "wgpu" && !prebuilt ? target : undefined,
  });
  const blob = (c: Compiled, format: EffectFormat): Buffer => {
    const name = outputName(c, format);
    if (format === "wgsl") {
      const code = Buffer.from(codeFor(c, "wgsl"));
      if (prebuilt && !readPrebuilt(prebuilt, name).equals(code)) {
        throw new ShaderCompilerError(`--prebuilt-effects has a stale ${name}. Rebuild the app effects on ${host}.`);
      }
      return code;
    }
    const data = prebuilt ? readPrebuilt(prebuilt, name) : c.bytecode?.[format];
    const magic = format === "metallib" ? "MTLB" : "DXBC";
    if (!data || data.toString("utf8", 0, 4) !== magic) {
      throw new ShaderCompilerError(`Invalid or missing ${name}. Rebuild the app effects on ${host}.`);
    }
    return data;
  };
  const output = hook
    ? await finalColorBlobs(
        compiler,
        hook,
        target,
        prebuilt ? (name) => readPrebuilt(prebuilt, name) : undefined,
        watch && new ShaderInputs(undefined, watch.visit),
      )
    : undefined;
  const { files, manifest } = generatedFiles(
    "user",
    compiled,
    sourceOf,
    (c) => effectFormats(target).map((format) => ({ target: format, code: blob(c, format) })),
    { target, ...version, ...(output && { finalColor: output.manifest }) },
  );
  const names = compiled.map((c) => c.effect.name);
  if (output) {
    for (const file of output.files) {
      if (files.some((f) => f.name.toLowerCase() === file.name)) {
        throw new ShaderCompilerError(
          `The app's effects and finalColor both produce ${file.name}. Rename the CSS effect file.`,
        );
      }
      files.push(file);
    }
    names.push("finalColor");
  }
  if (prebuilt) {
    const text = readPrebuilt(prebuilt, "effects.json").toString("utf8");
    let expected: unknown;
    try {
      expected = JSON.parse(text);
    } catch {
      throw new ShaderCompilerError("--prebuilt-effects needs a directory with a valid effects.json.");
    }
    // Both the native input (including imports) and the portable WGSL come from this build.
    if (!isDeepStrictEqual(expected, JSON.parse(manifest))) {
      throw new ShaderCompilerError(
        `--prebuilt-effects does not match the ${target} target, compiler, sources or binary hashes. ` +
          `Rebuild the effects on ${host} with this CLI and copy the complete effects directory.`,
      );
    }
  }
  files.push({ name: "effects.json", data: Buffer.from(manifest) });
  return { compiled, names, files, warnings: compiled.flatMap((c) => c.warnings) };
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
export async function compileAppEffects(
  appRoot: string,
  compiler: string,
  target?: EffectTarget,
  prebuilt?: string,
  watch?: EffectWatch,
): Promise<AppEffects> {
  const dir = appShadersDir(appRoot);
  const sourceOf = (file: string) => posix(relative(appRoot, file));
  const { sources, problems } = discover(dir, (file) => `${sourceOf(file)}+wrapper`);
  if (problems.length) throw new EffectsError(problems);
  const result = await compileEffectBlobs(compiler, sources, [dir], sourceOf, target, prebuilt, outputHook(dir), watch);
  const seen = new Map<string, string>();
  for (const c of result.compiled) {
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
  return result;
}

/** Write effects.json last. Only prune stale shaders in directories owned by the build. */
export function writeEffectFiles(dir: string, files: EffectFile[] | AppEffects["files"], { prune = true } = {}): void {
  mkdirSync(dir, { recursive: true });
  if (prune) {
    const keep = new Set(files.map((f) => f.name));
    for (const name of readdirSync(dir)) {
      if (!keep.has(name) && /\.(hlsl|wgsl|metal|dxil|dxbc|metallib)$/.test(name))
        rmSync(join(dir, name), { force: true });
    }
  }
  const write = (f: EffectFile | AppEffects["files"][number]) =>
    writeFileSync(join(dir, f.name), "text" in f ? f.text : f.data);
  for (const f of files) if (f.name !== "effects.json") write(f);
  const manifest = files.find((f) => f.name === "effects.json");
  if (manifest) write(manifest);
}
