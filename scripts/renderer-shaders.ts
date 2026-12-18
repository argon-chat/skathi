import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import {
  BUILTIN_EFFECTS,
  compileEffects,
  type Compiled,
  discover,
  EffectsError,
  stemOf,
} from "../packages/cli/effects/compile";
import { resolveCompiler, runCompiler } from "../packages/cli/effects/redslangc";
import { generateRendererLayout } from "./renderer-layout";
import { type Backend, primitives, rendererShaderRequest, rendererSources, rendererStages } from "./renderer-sources";

const root = resolve(import.meta.dir, "..");
const crate = join(root, "crates/sk-render-shaders");
const hooksVersion = 1;
const apple = {
  macos: ["macosx", "-mmacosx-version-min=12.0"],
  ios: ["iphoneos", "-mios-version-min=15.0"],
  simulator: ["iphonesimulator", "-mios-simulator-version-min=15.0"],
} as const;
type Apple = keyof typeof apple;
type Variant = "dxil" | "dxbc" | "storage" | "webgl" | Apple;
export type Module = { entries: string[]; code: Buffer } & (
  { variant: "storage" | "webgl"; source?: never } | { variant: Exclude<Variant, "storage" | "webgl">; source: string }
);

function sourceHash(sources: string[]): string {
  const hash = createHash("sha256");
  for (const text of new Set(sources)) hash.update(text);
  return hash.digest("hex");
}

export function pack(modules: Module[], compiler: string, layout: string): Buffer {
  if (!modules.length) throw new Error("No renderer shaders were compiled");
  const keys = new Set<string>();
  const blobs: Buffer[] = [];
  const table = modules.map(({ variant, entries, code }) => {
    if (!entries.length || !code.length) throw new Error(`Empty ${variant} shader module`);
    for (const entry of entries) {
      const key = `${variant}/${entry}`;
      if (keys.has(key)) throw new Error(`Duplicate shader entry ${key}`);
      keys.add(key);
    }
    let blob = blobs.findIndex((other) => other.equals(code));
    if (blob < 0) blob = blobs.push(code) - 1;
    return { variant, entries, blob };
  });
  const header = Buffer.from(
    JSON.stringify({
      layout,
      hooks: hooksVersion,
      compiler,
      source: sourceHash(modules.map(({ source, code }) => source ?? code.toString("utf8"))),
      blobs: blobs.map((blob) => blob.length),
      modules: table,
    }),
  );
  const prefix = Buffer.alloc(12);
  prefix.write("SKRS");
  prefix.writeUInt32LE(1, 4);
  prefix.writeUInt32LE(header.length, 8);
  return Buffer.concat([prefix, header, ...blobs]);
}

function readHeader(bytes: Buffer, target: string) {
  if (bytes.length < 12 || bytes.toString("utf8", 0, 4) !== "SKRS" || bytes.readUInt32LE(4) !== 1) return;
  const end = 12 + bytes.readUInt32LE(8);
  if (end >= bytes.length) return;
  try {
    const header: unknown = JSON.parse(bytes.toString("utf8", 12, end));
    if (
      !header ||
      typeof header !== "object" ||
      !("layout" in header && "compiler" in header && "source" in header) ||
      !("hooks" in header && header.hooks === hooksVersion) ||
      !("modules" in header && Array.isArray(header.modules))
    )
      return;
    const variants = new Set(target === "d3d12" ? ["dxil", "dxbc"] : [target]);
    const found = new Set<string>();
    for (const entry of header.modules as unknown[]) {
      if (!entry || typeof entry !== "object" || !("variant" in entry) || typeof entry.variant !== "string") return;
      if (!variants.has(entry.variant)) return;
      found.add(entry.variant);
    }
    if (found.size !== variants.size) return;
    return header;
  } catch {
    return;
  }
}

export function checkForeignSet(
  target: string,
  bytes: Buffer | undefined,
  compiler: string,
  layout: string,
  sources: readonly { backend: Backend; code: string }[],
): void {
  const host = target === "d3d12" ? "Windows" : "a Mac with Xcode";
  const rebuild = (reason: string): never => {
    throw new Error(`${target}.skrs ${reason}. Run bun run renderer-shaders on ${host}.`);
  };
  if (!bytes) return rebuild("is missing");
  const header = readHeader(bytes, target);
  if (!header) return rebuild("has an invalid header");
  if (header.compiler !== compiler) rebuild("was built with a different compiler version");
  if (header.layout !== layout) rebuild("has a stale layout hash");
  const backend = target === "d3d12" ? "hlsl" : "metal";
  const expected = sourceHash(sources.filter((s) => s.backend === backend).map((s) => s.code));
  if (header.source !== expected) rebuild(`has a stale ${backend === "metal" ? "Metal" : "HLSL"} source hash`);
}

function writeOutput(file: string, bytes: Buffer, check: boolean): void {
  if (existsSync(file) && readFileSync(file).equals(bytes)) return;
  if (check) throw new Error(`${file} is stale. Run bun run renderer-shaders.`);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, bytes);
}

function requiredEntries(check: boolean): void {
  const lines = ["// Generated by scripts/renderer-shaders.ts.", ""];
  const fragments = BUILTIN_EFFECTS.map((name) => `${name}_fragment`);
  lines.push(
    "/// Built-in effect names indexed by effect ID.",
    `pub const NAMES: [&str; ${BUILTIN_EFFECTS.length}] = [${BUILTIN_EFFECTS.map((n) => JSON.stringify(n)).join(", ")}];`,
    "/// Fragment entry points indexed by effect ID.",
    `pub const FRAGMENTS: [&str; ${fragments.length}] = [${fragments.map((n) => JSON.stringify(n)).join(", ")}];`,
    "",
  );
  for (const backend of ["hlsl", "metal", "wgsl", "webgl"] as const) {
    const names = new Set(primitives.flatMap((p) => entries(p, backend)));
    if (backend !== "webgl") for (const name of fragments) names.add(name);
    lines.push(`pub(super) const ${backend.toUpperCase()}: &[&str] = &[`);
    for (const name of names) lines.push(`    "${name}",`);
    lines.push("];", "");
  }
  lines.push("pub(super) const METAL_PAIRS: &[(&str, &str)] = &[");
  for (const primitive of primitives) {
    for (const { vertex, fragment } of rendererStages(primitive, "metal")) {
      lines.push(`    ("${vertex}", "${fragment}"),`);
    }
  }
  lines.push("];", "");
  writeOutput(
    join(root, "vendor/gpui/crates/gpui/src/render_shaders/entries.rs"),
    Buffer.from(lines.join("\n")),
    check,
  );
}

function run(cmd: string, args: string[], cwd = root): void {
  const result = spawnSync(cmd, args, { cwd, stdio: "inherit", windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${cmd} ${args.join(" ")} failed (exit ${result.status})`);
}

export function metallib(platform: Apple, source: string): Buffer {
  const [sdk, min] = apple[platform];
  const dir = mkdtempSync(join(tmpdir(), "sk-metal-"));
  try {
    writeFileSync(join(dir, "shader.metal"), source);
    run("xcrun", ["-sdk", sdk, "metal", min, "-c", "shader.metal", "-o", "shader.air"], dir);
    run("xcrun", ["-sdk", sdk, "metallib", "shader.air", "-o", "shader.metallib"], dir);
    return readFileSync(join(dir, "shader.metallib"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function entries(primitive: string, backend: Backend): string[] {
  return [...new Set(rendererStages(primitive, backend).flatMap(({ vertex, fragment }) => [vertex, fragment]))];
}

const formats = process.platform === "win32" ? (["dxbc", "dxil"] as const) : (["dxil"] as const);

async function builtinEffects(compiler: string, directx: boolean): Promise<Compiled[]> {
  const { sources, problems } = discover(
    join(root, "crates/sk-effects/shaders"),
    (f) => `crates/sk-effects/shaders/${basename(f)}+wrapper`,
  );
  if (problems.length) throw new EffectsError(problems);
  const ordered = BUILTIN_EFFECTS.map((name) => {
    const source = sources.find((s) => stemOf(s.file) === name);
    if (!source) throw new Error(`Missing built-in effect ${name}`);
    return source;
  });
  return compileEffects(compiler, ordered, [], { renderer: true, formats: directx ? formats : [] });
}

function effectSource(effect: Compiled, backend: Backend): string {
  const output = effect.outputs.find((output) => output.target === backend);
  if (!output) throw new Error(`Missing ${backend} for ${effect.effect.name}`);
  return output.code;
}

export async function compile(
  compiler: string,
  target: string,
  sources: Awaited<ReturnType<typeof rendererSources>>,
  effects: Compiled[],
): Promise<Module[]> {
  const modules: Module[] = [];
  for (const { primitive, code: source, backend } of sources) {
    const names = entries(primitive, backend);
    if (target === "d3d12") {
      if (backend !== "hlsl") continue;
      const request = await rendererShaderRequest(compiler, primitive, "hlsl");
      for (const entry of names) {
        const stage = { ...request, target: formats, entry: [entry] };
        const { ok, json, diagnostics } = await runCompiler(compiler, ["--request", "-"], JSON.stringify(stage));
        for (const variant of formats) {
          const encoded = json[variant];
          if (!ok || typeof encoded !== "string") {
            throw new Error(
              `${entry}: ${diagnostics || json.error || "missing shader code"}. Set SK_REDSLANGC to a build with DXBC and DXIL support.`,
            );
          }
          const code = Buffer.from(encoded, "base64");
          if (code.toString("ascii", 0, 4) !== "DXBC" || code.subarray(4, 20).every((b) => !b)) {
            throw new Error(`${entry}: invalid ${variant} container`);
          }
          modules.push({ variant, entries: [entry], code, source });
        }
      }
    } else if (target === "wgpu") {
      if (backend !== "wgsl" && backend !== "webgl") continue;
      modules.push({ variant: backend === "wgsl" ? "storage" : "webgl", entries: names, code: Buffer.from(source) });
    } else if (target === "macos" || target === "ios" || target === "simulator") {
      if (backend !== "metal") continue;
      modules.push({ variant: target, entries: names, code: metallib(target, source), source });
    } else {
      throw new Error(`Unknown renderer target ${target}`);
    }
  }
  for (const effect of effects) {
    const entries = [`${effect.effect.name}_fragment`];
    if (target === "d3d12") {
      for (const variant of formats) {
        const code = effect.bytecode?.[variant];
        if (!code) throw new Error(`Missing ${variant} for ${effect.effect.name}`);
        modules.push({ variant, entries, code, source: effectSource(effect, "hlsl") });
      }
    } else if (target === "wgpu") {
      modules.push({ variant: "storage", entries, code: Buffer.from(effectSource(effect, "wgsl")) });
    } else if (target === "macos" || target === "ios" || target === "simulator") {
      const source = effectSource(effect, "metal");
      modules.push({ variant: target, entries, code: metallib(target, source), source });
    }
  }
  return modules;
}

function flag(name: string): string | undefined {
  const i = process.argv.indexOf("--" + name);
  if (i < 0) return undefined;
  const value = process.argv[i + 1];
  if (!value || value.startsWith("--")) throw new Error(`--${name} needs a value`);
  return value;
}

function test(): void {
  const triple = /host: (\S+)/.exec(spawnSync("rustc", ["-vV"], { encoding: "utf8", windowsHide: true }).stdout)?.[1];
  if (!triple) throw new Error("Install Rust to run the renderer tests");
  const platforms = process.platform === "win32" ? ["windows"] : process.platform === "darwin" ? ["apple"] : [];
  for (const platform of [...platforms, "wgpu"]) {
    run("cargo", [
      "test",
      "--release",
      "--locked",
      "--manifest-path",
      "vendor/gpui/Cargo.toml",
      "--target-dir",
      "target",
      "--target",
      triple,
      "-p",
      `skathi-gpui-${platform}`,
      "--lib",
      "slang_quads",
      "--",
      "--ignored",
      "--nocapture",
      "--test-threads=1",
    ]);
  }
}

async function inputs(check: boolean, out: string | undefined) {
  const { path, version } = await resolveCompiler({ named: flag("compiler") });
  if (/^0\.[0-6]\./.test(version)) {
    throw new Error(`redslangc ${version} lacks per-target reflection. Set SK_REDSLANGC to redslangc 0.7.0 or later.`);
  }
  const layout = await generateRendererLayout(check, path);
  if (!out) requiredEntries(check);
  const dumpDir = process.argv.includes("--dump-sources") ? join(out ?? crate, "generated") : undefined;
  const sources = await rendererSources(path, dumpDir);
  return { path, version, layout, sources, dumpDir };
}

if (import.meta.main) {
  if (process.argv.includes("--test")) {
    test();
  } else {
    const check = process.argv.includes("--check");
    const target = flag("target");
    const out = flag("out-dir");
    const native = process.platform === "darwin" ? Object.keys(apple) : process.platform === "win32" ? ["d3d12"] : [];
    if (target && target in apple && process.platform !== "darwin") {
      throw new Error("Building a Metal shader library requires a Mac with Xcode.");
    }
    if (target === "d3d12" && process.platform !== "win32" && !out) {
      throw new Error("Use --out-dir for a DXIL-only set. Building the default DXBC fallback requires Windows.");
    }
    const { path, version, layout, sources, dumpDir } = await inputs(check, out);
    const targets = target ? [target] : ["wgpu", ...native];
    const effects = await builtinEffects(path, targets.includes("d3d12"));
    if (dumpDir) {
      let count = sources.length;
      for (const { effect, outputs } of effects) {
        for (const { target, code } of outputs) {
          writeFileSync(join(dumpDir, `${effect.name}.${target}`), code);
          count++;
        }
      }
      console.log(`Wrote ${count} shader sources and records.slang to ${dumpDir}`);
    }
    if (check && !target && !out) {
      for (const name of ["d3d12", ...Object.keys(apple)]) {
        if (native.includes(name)) continue;
        const file = join(crate, "sets", `${name}.skrs`);
        const backend = name === "d3d12" ? "hlsl" : "metal";
        const inputs = effects.map((effect) => ({ backend, code: effectSource(effect, backend) }) as const);
        checkForeignSet(name, existsSync(file) ? readFileSync(file) : undefined, version, layout, [
          ...sources,
          ...inputs,
        ]);
      }
    }
    for (const name of targets) {
      const modules = await compile(path, name, sources, effects);
      const bytes = pack(modules, version, layout);
      const file = join(out ?? join(crate, "sets"), `${name}.skrs`);
      writeOutput(file, bytes, check);
      console.log(`${name}: ${modules.length} modules, ${bytes.length} bytes`);
    }
  }
}
