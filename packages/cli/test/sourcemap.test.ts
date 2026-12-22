// The source map `prod.ts --source-map` writes beside the shipped bundle, and the debug ID that names both.

import { afterAll, describe, expect, test } from "bun:test";
import { cpSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { debugIdOf } from "../debug-id";
import { packageDir } from "../runtime-path";
import { decodeMappings, LineIndex, mapperOf, type RawSourceMap } from "../sourcemap";

const PKG_DIR = resolve(import.meta.dir, "..");
const FIXTURE = join(import.meta.dir, "fixtures", "sourcemap-app");
const out = mkdtempSync(join(tmpdir(), "sk-sourcemap-"));
afterAll(() => rmSync(out, { recursive: true, force: true }));

test("the debug ID is the UUID the host derives from the script's SHA-256", () => {
  expect(debugIdOf("console.log(1);\n")).toBe("b603d946-eb2b-496c-a4ec-f65c223daff6");
  expect(debugIdOf(new TextEncoder().encode("console.log(1);\n"))).toBe("b603d946-eb2b-496c-a4ec-f65c223daff6");
});

test("sk dev names the map of each module in it, counted from the text the loader evaluates", () => {
  const dist = join(out, "dev");
  const r = Bun.spawnSync(["bun", "build.ts", join(FIXTURE, "src", "main.ts"), dist], { cwd: PKG_DIR });
  if (r.exitCode !== 0) throw new Error(r.stdout.toString() + r.stderr.toString());
  const { modules } = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as { modules: string[] };
  for (const [file, token] of [
    ["App.vue", "sk-map-vue-token"],
    ["Widget.svelte", "sk-map-svelte-token"],
    ["counter.svelte.ts", "sk-map-rune-token"],
    ["plain.ts", "sk-map-plain-token"],
  ] as const) {
    const id = modules.find((m) => m.endsWith(`/${file}`))!;
    const path = join(dist, "modules", id.split("/").join("__") + ".js");
    let body = "";
    const registry = { setCss() {}, setDeps() {}, defineModule: (_id: string, text: string) => (body = text) };
    new Function("__SK__", readFileSync(path, "utf8"))(registry);
    const lines = body.split("\n");
    const line = lines.findIndex((text) => text.includes(token));
    const name = lines.at(-1)!.replace("//# sourceMappingURL=", "");
    const map = JSON.parse(readFileSync(join(dirname(path), name), "utf8")) as RawSourceMap;
    const origin = mapperOf(map, (source) => resolve(source!))(line + 3, lines[line]!.indexOf(token));
    const source = join(FIXTURE, "src", file);
    const text = readFileSync(source, "utf8");
    const expected = text.split("\n").findIndex((line) => line.includes(token));
    expect(origin && { source: origin.source, line: origin.line }).toEqual({ source, line: expected });
    expect(map.sourcesContent).toContain(text);
  }
});

test("a map of sk dev counts the columns after an import() as the loader calls it", () => {
  const app = join(out, "dynamic-app");
  mkdirSync(join(app, "src"), { recursive: true });
  const text = 'export const after = import("./other").then(() => late());\nfunction late() {}\n';
  writeFileSync(join(app, "package.json"), '{ "name": "dynamic-app" }');
  writeFileSync(join(app, "src", "main.ts"), text);
  writeFileSync(join(app, "src", "other.ts"), "export {};\n");
  const dist = join(out, "dynamic");
  const r = Bun.spawnSync(["bun", "build.ts", join(app, "src", "main.ts"), dist], { cwd: PKG_DIR });
  if (r.exitCode !== 0) throw new Error(r.stdout.toString() + r.stderr.toString());
  const modules = join(dist, "modules");
  const name = readdirSync(modules).find((file) => file.includes("main.ts.js.") && file.endsWith(".map"))!;
  const { mappings } = JSON.parse(readFileSync(join(modules, name), "utf8")) as RawSourceMap;
  const late = decodeMappings(mappings)
    .flat()
    .filter(([, , line, column]) => line === 0 && column === text.indexOf("late()"));
  expect(late.map(([column]) => column).at(0)).toBeGreaterThan(
    text.indexOf("late()") + "__skBinding.importFrom".length,
  );
});

/** The fixture as a Vite app: its own config and the packages Vite resolves from the app. */
function viteApp(): string {
  const app = join(out, "vite-app");
  cpSync(FIXTURE, app, { recursive: true });
  writeFileSync(join(app, "vite.config.mjs"), "export default {};");
  for (const name of ["vue", "vite", "svelte", "@vitejs/plugin-vue"]) {
    const link = join(app, "node_modules", name);
    mkdirSync(dirname(link), { recursive: true });
    symlinkSync(packageDir(name, import.meta.dir)!, link, "junction");
  }
  return app;
}

describe.each([
  ["Bun", () => FIXTURE],
  ["Vite", viteApp],
])("prod.ts --source-map, %s backend", (backend, appDir) => {
  const app = appDir();
  const prod = (name: string, ...args: string[]) => {
    const file = join(out, backend, name, "app.prod.js");
    const r = Bun.spawnSync(["bun", "prod.ts", join(app, "src", "main.ts"), file, ...args], { cwd: PKG_DIR });
    if (r.exitCode !== 0) throw new Error(r.stdout.toString() + r.stderr.toString());
    return readFileSync(file, "utf8");
  };
  const mapPath = join(out, backend, "symbols", "app.prod.js.map");
  const plain = prod("plain");
  const script = prod("mapped", "--source-map", mapPath);
  const map = JSON.parse(readFileSync(mapPath, "utf8")) as RawSourceMap;
  const lookup = mapperOf(map, (source) => resolve(dirname(mapPath), source!));
  const lines = new LineIndex(script);

  test("leaves the shipped script byte for byte as a build without a map", () => {
    expect(script).toBe(plain);
  });

  test("carries the debug ID of the script it describes", () => {
    expect(map.debugId).toBe(debugIdOf(script));
    expect(map.debug_id).toBe(debugIdOf(script));
  });

  test.each([
    ["App.vue", "sk-map-vue-token"],
    ["Widget.svelte", "sk-map-svelte-token"],
    ["counter.svelte.ts", "sk-map-rune-token"],
    ["plain.ts", "sk-map-plain-token"],
  ])("a throw in %s maps back to its line", (file, token) => {
    const at = script.indexOf(token);
    expect(at).toBeGreaterThan(0);
    const generated = lines.position(at);
    // The escaped non-ASCII text ahead of the throw is what shifts its column.
    expect(script.slice(lines.starts[generated.line], at)).toContain("\\u");
    const origin = lookup(generated.line, generated.column);
    const source = join(app, "src", file);
    const expected = readFileSync(source, "utf8")
      .split("\n")
      .findIndex((line) => line.includes(token));
    expect(origin && { source: resolve(origin.source), line: origin.line }).toEqual({ source, line: expected });
  });
});
