import { expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runCheck } from "../check";

async function fixture(main: string, run: (root: string) => Promise<void>) {
  const root = mkdtempSync(join(tmpdir(), "sk-load-"));
  try {
    mkdirSync(join(root, "src"));
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "load", version: "1.0.0" }));
    writeFileSync(join(root, "src/main.ts"), main);
    await run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const check = (target: string) => runCheck({ target, aot: true, toolVersion: "test" });

test("Mini rejects external module URLs at the original app and dependency specifiers", async () => {
  await fixture(
    `import { load, other } from "late";
import "https://cdn.invalid/side.js";
export * from "https://cdn.invalid/export.js";
const url = "https://cdn.invalid/mod.js";
import(url);
import("blob:sk://app/example").catch(console.log);
import("//cdn.invalid/local.js");
load("page"); other();
globalThis.get = name => import(name);
globalThis.get2 = name => require(name);
globalThis.local = (require) => require("https://cdn.invalid/shadow.js");
if (false) import("https://cdn.invalid/dead.js");
import("./local.ts");
require("./local.ts");
import.meta.glob("./*.ts");
import("data:text/javascript,export default 42");
const get = require;
get("https://cdn.invalid/aliased.js");
import type { Foo } from "https://cdn.invalid/types.d.ts";`,
    async (root) => {
      const pkg = join(root, "node_modules/late");
      mkdirSync(pkg, { recursive: true });
      writeFileSync(join(pkg, "package.json"), JSON.stringify({ name: "late", version: "1.2.3", main: "index.js" }));
      writeFileSync(
        join(pkg, "index.js"),
        `export function load(name) {
  return import("https://cdn.invalid/" + name);
}
export function other() {
  return require("https://cdn.invalid/dependency.js");
}`,
      );
      writeFileSync(join(root, "src/local.ts"), "export default 42;");
      const report = await check(root);
      const errors = report.diagnostics.filter((d) => d.severity === "error");
      expect(errors.map((d) => [d.code, d.file, d.range.start.line, d.range.start.character])).toEqual([
        ["SK2012", "node_modules/late/index.js", 1, 16],
        ["SK2012", "node_modules/late/index.js", 4, 17],
        ["SK2012", "src/main.ts", 1, 7],
        ["SK2012", "src/main.ts", 2, 14],
        ["SK2012", "src/main.ts", 4, 7],
        ["SK2012", "src/main.ts", 5, 7],
        ["SK2012", "src/main.ts", 6, 7],
        ["SK2012", "src/main.ts", 17, 4],
      ]);
      expect(errors[0]?.package).toEqual({ name: "late", version: "1.2.3" });
      expect(report.diagnostics.filter((d) => d.code === "SK2004").map((d) => d.range.start.line)).toEqual([8, 9]);
    },
  );
}, 60_000);

test("Vite maps external imports to source and accepts a plugin that bundles them", async () => {
  await fixture(
    `import "https://cdn.invalid/side.js";
globalThis.load1 = () => import("https://cdn.invalid/module.js");
globalThis.load2 = () => require("https://cdn.invalid/require.js");`,
    async (root) => {
      const config = join(root, "vite.config.mjs");
      writeFileSync(config, "export default {};");
      const report = await check(root);
      expect(report.diagnostics.filter((d) => d.code === "SK2012").map((d) => d.range.start)).toEqual([
        { line: 0, character: 7 },
        { line: 1, character: 32 },
        { line: 2, character: 33 },
      ]);
      writeFileSync(
        config,
        `export default { plugins: [{
  name: "bundle-url", enforce: "pre",
  resolveId(id) { if (id.startsWith("https://")) return "\\0replacement"; },
  load(id) { if (id === "\\0replacement") return "export default 42;"; }
}] };`,
      );
      expect((await check(root)).summary.errors).toBe(0);
    },
  );
}, 60_000);

test("Vite attributes retained URLs to their importers even when a plugin rewrites them", async () => {
  await fixture('import "./bundled"; import "./external";', async (root) => {
    writeFileSync(join(root, "src/bundled.ts"), 'import "https://cdn.invalid/shared.js"; console.log("bundled");');
    writeFileSync(
      join(root, "src/external.ts"),
      `import "https://cdn.invalid/shared.js";
import "https://cdn.invalid/old.js";
import "https://cdn.invalid/unused.js";
console.log("external");`,
    );
    writeFileSync(
      join(root, "vite.config.mjs"),
      `export default { plugins: [{
  name: "rewrite-url", enforce: "pre",
  resolveId(id, importer) {
    if (id === "https://cdn.invalid/shared.js" && importer.endsWith("/bundled.ts")) return "\\0local";
    if (id === "https://cdn.invalid/old.js") return { id: "https://cdn.invalid/new.js", external: true };
    if (id === "https://cdn.invalid/unused.js") return { id, external: true, moduleSideEffects: false };
  },
  load(id) { if (id === "\\0local") return "console.log('local');"; }
}] };`,
    );
    const report = await check(root);
    expect(report.diagnostics.filter((d) => d.code === "SK2012").map((d) => [d.file, d.range.start])).toEqual([
      ["src/external.ts", { line: 0, character: 7 }],
      ["src/external.ts", { line: 1, character: 7 }],
    ]);
  });
}, 60_000);
