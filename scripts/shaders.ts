// The built-in effect manifest records the schemas and the hashes of all three target sources.
// The renderer ships the modules in .skrs.
//
//   bun scripts/shaders.ts                  regenerate the manifest and app-effect test fixtures
//   bun scripts/shaders.ts --out <dir>      dump standalone built-in effects for inspection or tests
//   bun scripts/shaders.ts --app-blobs --out <dir>   build the built-ins as app effects for renderer tests
//   bun scripts/shaders.ts --check          fail if the checked-in files differ from a fresh compile
//   bun scripts/shaders.ts --app <dir> --out <dir>
//                                           compile an app's shaders/ into <dir>, for SK_EFFECTS_DIR=<dir>
//
//   --compiler <exe>     run this redslangc (or SK_REDSLANGC) instead of the pinned release
//   --build-compiler     cargo build vendor/redslangc and run that

import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { basename, join, relative, resolve } from "node:path";
import {
  BUILTIN_EFFECTS,
  compileAppEffects,
  compileEffectBlobs,
  compileEffects,
  discover,
  EffectsError,
  effectFiles,
  formatProblems,
  stemOf,
  writeEffectFiles,
} from "../packages/cli/effects/compile";
import { resolveCompiler } from "../packages/cli/effects/redslangc";
import { currentPlatform, hostsFor } from "../packages/cli/cli/platform";

const REPO = resolve(import.meta.dir, "..");
const BUILTIN_SHADERS = join(REPO, "crates/sk-effects/shaders");
const GENERATED = join(REPO, "crates/sk-effects/generated");
const GPUI_CRATES = join(REPO, "vendor/gpui/crates");
// App effects (its shaders/) the D3D12 renderer tests install, compiled with the real prelude.
const TEST_SHADERS = join(REPO, "crates/sk-effects/renderer-tests");
const TEST_COPIES: { crate: string; wants: (name: string) => boolean }[] = [
  { crate: "gpui_platform_windows", wants: (name) => name.endsWith(".hlsl") || name === "effects.json" },
  { crate: "gpui_renderer_wgpu", wants: (name) => name.endsWith(".wgsl") },
  { crate: "gpui_platform_apple", wants: (name) => name.endsWith(".metal") },
];

function flag(name: string): string | undefined {
  const index = process.argv.indexOf(`--${name}`);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function buildCompiler(): string {
  const triple = hostsFor(currentPlatform()).triple;
  const manifest = join(REPO, "vendor/redslangc/Cargo.toml");
  if (!existsSync(manifest)) throw new Error("vendor/redslangc is not checked out (git submodule update --init)");
  const args = ["build", "--release", "--locked", "-p", "redslangc", "--manifest-path", manifest, "--target", triple];
  console.log(`cargo ${args.join(" ")}`);
  const r = spawnSync("cargo", args, { windowsHide: true, encoding: "utf8" });
  process.stdout.write(r.stdout ?? "");
  process.stderr.write(r.stderr ?? "");
  if (r.status !== 0) throw new Error(`cargo build of vendor/redslangc failed (exit ${r.status})`);
  return join(
    REPO,
    "vendor/redslangc/target",
    triple,
    "release",
    currentPlatform() === "windows" ? "redslangc.exe" : "redslangc",
  );
}

async function builtins(compiler: string, check: boolean) {
  const { sources, problems } = discover(BUILTIN_SHADERS, (f) => `crates/sk-effects/shaders/${basename(f)}+wrapper`);
  if (problems.length) throw new EffectsError(problems);
  const byName = new Map(sources.map((s) => [stemOf(s.file), s]));
  const missing = BUILTIN_EFFECTS.filter((n) => !byName.has(n));
  const extra = [...byName.keys()].filter((n) => !BUILTIN_EFFECTS.includes(n));
  if (missing.length || extra.length) {
    throw new Error(
      "the built-in effect set is a contract with `gpui::effect_id`, the " +
        "gpui_platform_windows and gpui_renderer_wgpu pipeline tables and crates/sk-effects.\n" +
        `  expected: ${BUILTIN_EFFECTS.join(", ")}\n` +
        (missing.length ? `  missing:  ${missing.join(", ")}\n` : "") +
        (extra.length
          ? `  extra:    ${extra.join(", ")}\n` +
            "  (adding a built-in means editing BUILTIN_EFFECTS in packages/cli/effects/compile.ts, gpui::effect_id,\n" +
            "   EffectShader::ALL in gpui_platform_windows and regenerating the renderer sets)\n"
          : ""),
    );
  }
  const ordered = BUILTIN_EFFECTS.map((n) => byName.get(n)!);
  const sourceOf = (file: string) => `crates/sk-effects/shaders/${basename(file)}`;
  const out = flag("out");
  if (process.argv.includes("--app-blobs")) {
    if (!out || check) throw new Error("Use --app-blobs with --out <dir> to build native test effects.");
    const app = await compileEffectBlobs(compiler, ordered, [], sourceOf);
    if (app.warnings.length) console.warn(formatProblems(app.warnings));
    writeEffectFiles(resolve(out), app.files, { prune: false });
    return;
  }
  const compiled = await compileEffects(compiler, ordered);
  for (const c of compiled) {
    if (c.effect.name !== stemOf(c.file)) {
      throw new Error(
        `${basename(c.file)}: [SkEffect("${c.effect.name}")] does not match the file name — a ` +
          "built-in's file name is part of the pipeline-table contract",
      );
    }
    if (c.warnings.length) console.warn(formatProblems(c.warnings));
  }
  const files = effectFiles("builtin", compiled, sourceOf);
  if (out) {
    if (check) throw new Error("Use --out to dump built-ins or --check to verify the checked-in manifest.");
    writeEffectFiles(resolve(out), files, { prune: false });
    return;
  }
  if (!existsSync(GPUI_CRATES)) throw new Error("GPUI sources are missing; restore the Skathi source checkout");
  const dir = join(TEST_SHADERS, "shaders");
  const posix = (file: string) => relative(TEST_SHADERS, file).split(/[\\/]/).join("/");
  const fixtures = discover(dir, (file) => `${posix(file)}+wrapper`);
  if (fixtures.problems.length) throw new EffectsError(fixtures.problems);
  const tests = effectFiles("user", await compileEffects(compiler, fixtures.sources, [dir]), posix);
  const outputs = [
    { dir: GENERATED, files: files.filter((f) => f.name === "effects.json") },
    ...TEST_COPIES.map((copy) => ({
      dir: join(GPUI_CRATES, copy.crate, "effects/test"),
      files: tests.filter((f) => copy.wants(f.name)),
    })),
  ];

  if (check) {
    const stale: string[] = [];
    for (const { dir, files } of outputs) {
      const names = new Set(files.map((f) => f.name));
      for (const f of files) {
        const path = join(dir, f.name);
        if (!existsSync(path) || readFileSync(path, "utf8") !== f.text) stale.push(path);
      }
      if (existsSync(dir)) {
        for (const name of readdirSync(dir)) {
          if (!names.has(name) && /\.(hlsl|wgsl|metal)$/.test(name)) stale.push(join(dir, name));
        }
      }
    }
    if (stale.length) {
      console.error("generated shader artifacts are stale — run `bun run shaders`:");
      for (const path of stale) console.error(`  ${path}`);
      process.exit(1);
    }
    console.log(`shaders: ${compiled.length} built-in effect(s) up to date`);
    return;
  }
  for (const { dir, files } of outputs) writeEffectFiles(dir, files);
  rmSync(join(GENERATED, "manifest.json"), { force: true });
  console.log(
    `shaders: wrote ${compiled.length} built-in effect(s) -> ${outputs.map((o) => o.dir).join(", ")}\n  ` +
      compiled.map((c) => c.effect.signature).join("\n  "),
  );
}

async function main() {
  const compiler = process.argv.includes("--build-compiler")
    ? buildCompiler()
    : (await resolveCompiler({ named: flag("compiler"), log: (line) => console.log(line) })).path;
  const appDir = flag("app");
  if (appDir) {
    const out = flag("out");
    if (!out) throw new Error("--app needs --out <dir>: where the compiled effects go (SK_EFFECTS_DIR=<dir>)");
    const app = await compileAppEffects(resolve(appDir), compiler);
    if (app.warnings.length) console.warn(formatProblems(app.warnings));
    writeEffectFiles(resolve(out), app.files, { prune: false });
    const signatures = app.names.map((name, i) => app.compiled[i]?.effect.signature ?? name);
    console.log(`shaders: wrote ${signatures.length} app shader(s) -> ${resolve(out)}\n  ` + signatures.join("\n  "));
    return;
  }
  await builtins(compiler, process.argv.includes("--check"));
}

main().catch((e: unknown) => {
  console.error(e instanceof Error ? e.message : String(e));
  process.exit(1);
});
