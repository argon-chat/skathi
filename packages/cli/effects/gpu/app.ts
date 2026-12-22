// window.gpu shaders in an app: the `.slang` import the bundlers call, the set files it writes, and `sk check`.

import { type Dirent, existsSync, mkdirSync, readdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, sep } from "node:path";
import { EffectsError, formatProblems, type Problem } from "../common/problem";
import { posix, readText, samePath, sha256 } from "../common/text";
import { resolveCompiler, ShaderCompilerError } from "../redslangc";
import type { Backend } from "./backends";
import { compileGpuShader } from "./compile";
import { shaderModule } from "./descriptor";
import { shaderModules } from "./library";
import { classify } from "./scan";
import type { CompiledShader, CompileOptions } from "./types";

export const SHADERS_DIR = "shaders";

const EMPTY_MODULE = "export default {};\n";

/** The set's name for a `.slang` file: its app-relative path without the extension. */
export function shaderKey(appRoot: string, file: string): string {
  const rel = posix(relative(appRoot, file)).replace(/\.slang$/i, "");
  if (rel && !rel.startsWith("../") && rel !== ".." && !isAbsolute(rel)) return rel;
  return `external/${sha256(rel).slice(0, 16)}/${basename(file).replace(/\.slang$/i, "")}`;
}

const compileFile = (
  compiler: string,
  appRoot: string,
  file: string,
  source: string,
  options?: CompileOptions,
  also?: Iterable<string>,
) => {
  const key = shaderKey(appRoot, file);
  return compileGpuShader(compiler, { file, source, sourceName: `${key}.slang`, key, also }, options);
};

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
  const blobs = writeBlobs(dir, c);
  writeFileSync(wgsl, c.wgsl);
  writeFileSync(json, reflectionText(c));
  return { wgsl, json, blobs };
}

const reflectionText = (c: CompiledShader) => `${JSON.stringify(c.reflection, null, 2)}\n`;

const writeBlobs = (dir: string, c: CompiledShader): SetFiles["blobs"] =>
  c.blobs.map((b) => {
    const path = join(dir, b.file);
    writeFileSync(path, b.code);
    return { file: b.file, path };
  });

export function writeShaderTypes(c: CompiledShader): void {
  const path = `${c.file}.d.ts`;
  if (existsSync(path) && readFileSync(path, "utf8") === c.dts) return;
  writeFileSync(path, c.dts);
}

export interface ShaderOptions {
  appRoot: string;
  /** Where the sets go: `<outDir>/<key>.wgsl` and `.json`. */
  outDir: string;
  /** The redslangc to run; the pinned release (or SK_REDSLANGC) without one. */
  compiler?: string | undefined;
  /** Called with each shader compiled and the set files written for it, and again once `background` added blobs. */
  built?: ((c: CompiledShader, files: SetFiles) => void) | undefined;
  /** The blobs to build besides the WGSL; none by default. */
  backends?: readonly Backend[] | undefined;
  /** See {@link CompileOptions.asked}. */
  asked?: boolean | undefined;
  /** The blobs to add to a set once it is written and the app's shaders have settled, for the next start. */
  background?: readonly Backend[] | undefined;
  /** Each advisory about blobs once: why a shader runs from its WGSL on some backend. */
  advisory?: ((line: string) => void) | undefined;
  /** Each file the shader is made of, before it is read, and each path where a new file would become one: a watcher rebuilds the importer when one changes. */
  depends?: ((file: string) => void) | undefined;
  /** Called when a shader fails because there is no compiler for it. */
  noCompiler?: (() => void) | undefined;
  /** A broken shader that sk check compiles on its own, or one with no compiler to build it, becomes an empty module. */
  lenient?: boolean | undefined;
}

/** What the bundler plugins call for a `.slang` import; they stay free of the compiler's Bun-only modules. */
export interface ShaderImports {
  /** `depends` gets what `ShaderOptions.depends` gets, for this import alone. */
  load(file: string, depends?: (file: string) => void): Promise<string>;
}

export const shaderImports = (o: ShaderOptions): ShaderImports => ({
  load: (file, depends) => slangImport(o, file, depends),
});

let compilerPath: Promise<string> | null = null;
const compiled = new Map<string, Promise<CompiledShader>>();
/** The newest compile of each set: an older one that ends after it does not write over its files. */
const newest = new Map<string, number>();
let compiles = 0;
/** How long no shader was imported before the blobs of those imported are built. */
const SETTLE_MS = 2000;
/** The compilers that build them at once. */
const BUILDERS = 2;

const waiting = new Map<string, () => Promise<void>>();
let builders = 0;
let settle: ReturnType<typeof setTimeout> | undefined;

function whenSettled(set: string, build: () => Promise<void>): void {
  waiting.set(set, build);
  clearTimeout(settle);
  settle = setTimeout(() => {
    while (builders < BUILDERS && waiting.size) void buildWaiting();
  }, SETTLE_MS);
}

async function buildWaiting(): Promise<void> {
  builders++;
  for (const [set, build] of waiting) {
    waiting.delete(set);
    // Without its blobs a shader runs from its WGSL, and the next compile tries again.
    await build().catch(() => {});
  }
  builders--;
}

/** Per shader, the files its compiles read that the scan of its `import` lines misses: a module named by a macro. */
const unscanned = new Map<string, Set<string>>();
/** Advisories already given: the same backend is missing for every shader of a build. */
const advised = new Set<string>();

const holds = (file: string, text: string): boolean => {
  try {
    return readText(file) === text;
  } catch {
    return false;
  }
};

/** Compiles an imported `.slang` file, writes its set and `.d.ts`, and returns the module the import evaluates to. */
export async function slangImport(o: ShaderOptions, file: string, depends?: (file: string) => void): Promise<string> {
  const visit = (path: string) => {
    o.depends?.(path);
    depends?.(path);
  };
  visit(file);
  const source = readText(file);
  let also = unscanned.get(file) ?? new Set<string>();
  let helpers = shaderModules(file, source, { also, visit });
  const lenient = o.lenient === true && checkedByApp(o.appRoot, file);
  let compiler: string;
  try {
    compiler = o.compiler ?? (await (compilerPath ??= resolveCompiler().then((c) => c.path)));
  } catch (e) {
    compilerPath = null;
    if (lenient) return EMPTY_MODULE;
    o.noCompiler?.();
    throw e;
  }
  const key = shaderKey(o.appRoot, file);
  const set = join(o.outDir, key);
  const backends = o.backends ?? [];
  const background = o.background ?? [];
  const blobs = [backends.join(","), background.join(","), o.asked];
  const mine = ++compiles;
  newest.set(set, mine);
  /** The files among `files` the scan missed, remembered for the next one. */
  const missed = (files: string[]): boolean => {
    const seen = new Set([file, ...helpers.keys(), ...also].map(samePath));
    const found = files.filter((f) => isAbsolute(f) && !seen.has(samePath(f)));
    if (!found.length) return false;
    also = new Set([...also, ...found]);
    unscanned.set(file, also);
    helpers = shaderModules(file, source, { also, visit });
    return true;
  };
  let c: CompiledShader;
  let id = "";
  try {
    // A file the scan missed may have changed since the compiler read it, so the shader compiles once more, with
    // that file seen first.
    do {
      const helperIds = [...helpers].map(([f, t]) => `${f}\0${sha256(t)}`);
      id = [file, key, compiler, sha256(source), ...helperIds, o.outDir, ...blobs].join("\0");
      let pending = compiled.get(id);
      if (!pending) {
        pending = compileFile(compiler, o.appRoot, file, source, { backends, background, asked: o.asked }, also);
        compiled.set(id, pending);
      }
      c = await pending;
      // Compiled from what the files held by then, which is not what `id` says.
      if ([...helpers].some(([f, t]) => !holds(f, t))) compiled.delete(id);
    } while (missed(c.modules));
  } catch (e) {
    compiled.delete(id);
    if (e instanceof EffectsError) missed(e.problems.map((p) => p.file));
    if (!(e instanceof EffectsError) && !(e instanceof ShaderCompilerError)) throw e;
    if (lenient) return EMPTY_MODULE;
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
    const { later } = c;
    if (later) {
      whenSettled(set, async () => {
        const current = () => newest.get(set) === mine;
        if (!current()) return;
        const full = await later();
        if (!current()) return;
        if (compiled.has(id)) compiled.set(id, Promise.resolve(full));
        const written = writeBlobs(o.outDir, full);
        // The app may be reading the reflection now.
        const partial = `${files.json}.partial`;
        writeFileSync(partial, reflectionText(full));
        renameSync(partial, files.json);
        o.built?.(full, { ...files, blobs: written });
      });
    }
  }
  return shaderModule(c);
}

const SKIPPED_DIRS = new Set(["node_modules", "dist", "target"]);

const skipped = (name: string) => name.startsWith(".") || SKIPPED_DIRS.has(name);

/** Whether `appSlangFiles` lists the file, so sk check compiles it. */
function checkedByApp(appRoot: string, file: string): boolean {
  const rel = relative(appRoot, file);
  if (!rel || isAbsolute(rel)) return false;
  return rel.split(sep).every((part) => part !== ".." && !skipped(part));
}

/** Every `.slang` of the app, outside node_modules, dist and hidden folders. */
export function appSlangFiles(appRoot: string): string[] {
  const out: string[] = [];
  const walk = (dir: string) => {
    let entries: Dirent[];
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (skipped(entry.name)) continue;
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
    const c = classify(file, readText(file));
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
      const compiled = await compileFile(path, appRoot, file, readText(file));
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
