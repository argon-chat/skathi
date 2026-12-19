import { afterAll, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { PackageMapError, packageSubpath } from "../package-maps";
import { buildGraph } from "../check/graph";
import { createLoader } from "../../runtime/test/loader-harness";

const root = mkdtempSync(join(import.meta.dir, "fixtures/maps-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));
const cli = dirname(import.meta.dir);
const exports = {
  "./*": "./src/components/*.vue",
  "./icons/*": "./icons/*.js",
  "./icons/*.svg": "./svg/*.js",
  "./config": { node: "./server.js", default: "./src/config.ts", browser: "./wrong.js" },
  "./private/*": null,
  "./mixed": { browser: { types: "./unreachable.ts" }, import: "./icons/menu.js", default: null },
  "./blocked": { import: null, default: "./icons/menu.js" },
  "./escape": "./src/../file.js",
  "./nested": "./node_modules/other/index.js",
  "./empty": "./src//file.js",
  "./fallback": ["../invalid", "./node_modules/other.js", { import: "./icons/menu.js" }],
  "./dual": { require: "./require.cjs", import: "./icons/menu.js" },
  "./only-cjs": { require: "./require.js" },
};

function put(file: string, value: string) {
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, value);
}

for (const workspace of [false, true]) {
  const app = join(root, workspace ? "workspace" : "installed");
  const link = join(app, "node_modules/@acme/ui");
  const pkg = workspace ? join(app, "packages/ui") : link;
  put(join(app, "package.json"), JSON.stringify({ name: "app", imports: { "#ui/*": "@acme/ui/*" } }));
  put(
    join(app, "node_modules/limited/package.json"),
    JSON.stringify({
      name: "limited",
      exports: { "./config": "./config.js", "./items/*": "./lib/*.js" },
    }),
  );
  put(
    join(pkg, "package.json"),
    JSON.stringify({
      name: "@acme/ui",
      exports,
      imports: { "#*": "./bad.js", "#internal/*": "./internal/*.js", "#internal/other": null },
    }),
  );
  put(join(pkg, "src/config.ts"), 'export { theme } from "#internal/theme";');
  put(join(pkg, "internal/theme.js"), 'export const theme = "mapped-theme";');
  put(join(pkg, "svg/home.js"), 'export default "mapped-home";');
  put(join(pkg, "icons/menu.js"), 'export default "mapped-menu";');
  put(join(pkg, "require.cjs"), 'module.exports = "other";');
  put(join(pkg, "require.js"), 'export const key = "require-target";');
  put(join(app, "node_modules/consumer/package.json"), JSON.stringify({ name: "consumer", main: "index.cjs" }));
  put(join(app, "node_modules/consumer/index.cjs"), 'module.exports = require("@acme/ui/only-cjs").key;');
  if (workspace) {
    mkdirSync(dirname(link), { recursive: true });
    symlinkSync(pkg, link, "junction");
  }
  const entry = join(app, "src/main.ts");
  put(
    entry,
    `import { theme } from "@acme/ui/config";
    import menu from "#ui/icons/menu";
    import home from "@acme/ui/icons/home.svg";
    import cjs from "consumer";
    globalThis.result = [theme, menu, home, cjs];`,
  );

  test(`exact, prefix, suffix, ordered conditions and imports (${workspace ? "workspace" : "installed"})`, () => {
    for (const [spec, file] of Object.entries({
      "@acme/ui/config": "src/config.ts",
      "@acme/ui/icons/menu": "icons/menu.js",
      "@acme/ui/icons/home.svg": "svg/home.js",
      "@acme/ui/mixed": "icons/menu.js",
      "@acme/ui/fallback": "icons/menu.js",
      "@acme/ui/dual": "icons/menu.js",
      "#ui/icons/menu": "icons/menu.js",
    }))
      expect(packageSubpath(spec, app)).toBe(realpathSync(join(pkg, file)));
    expect(() => packageSubpath("@acme/ui/private/a", app)).toThrow(PackageMapError);
    expect(() => packageSubpath("@acme/ui/blocked", app)).toThrow(PackageMapError);
    for (const key of ["escape", "nested", "empty", "icons/../menu", "icons//menu"])
      expect(() => packageSubpath("@acme/ui/" + key, app)).toThrow(PackageMapError);
    expect(packageSubpath("@acme/ui/dual", app, [], "require-call")).toBe(realpathSync(join(pkg, "require.cjs")));
    expect(() => packageSubpath("#internal/other", pkg)).toThrow(PackageMapError);
    expect(packageSubpath("@acme/ui/config", join(pkg, "src"))).toBe(realpathSync(join(pkg, "src/config.ts")));
    for (const [spec, packageName, field, subpath, keys] of [
      ["#missing", "app", "imports", "#missing", ["#ui/*"]],
      ["limited/missing", "limited", "exports", "./missing", ["./config", "./items/*"]],
    ] as const) {
      let failure: unknown;
      try {
        packageSubpath(spec, app);
      } catch (error) {
        failure = error;
      }
      expect(failure).toBeInstanceOf(PackageMapError);
      expect(failure).toMatchObject({ packageName, field, subpath, keys });
    }
  });

  test(`dev, production and check agree on mapped entries (workspace: ${workspace})`, async () => {
    const dist = join(app, "dist");
    if (workspace) put(join(app, "vite.config.mjs"), "export default {}");
    const dev = Bun.spawnSync([process.execPath, join(cli, "build.ts"), entry, dist, "--app-root=" + app], {
      windowsHide: true,
    });
    expect(dev.exitCode, dev.stderr.toString()).toBe(0);
    const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as {
      entry: string;
      modules: string[];
    };
    const world = createLoader();
    for (const id of manifest.modules) {
      const source = readFileSync(join(dist, "modules", id.replaceAll("/", "__") + ".js"), "utf8");
      new Function("__SK__", source)(world.SK);
    }
    await world.SK.importModule(manifest.entry);
    expect(world.sandbox).toMatchObject({ result: ["mapped-theme", "mapped-menu", "mapped-home", "require-target"] });
    const prodTs = join(cli, "prod.ts");
    const output = join(dist, "app.prod.js");
    const archive = join(dist, "aot-inputs");
    const prod = Bun.spawnSync([process.execPath, prodTs, entry, output, "--aot-inputs=" + archive], {
      windowsHide: true,
    });
    expect(prod.exitCode, prod.stderr.toString()).toBe(0);
    const inventory = JSON.parse(readFileSync(join(archive, "manifest.json"), "utf8")) as { files: { path: string }[] };
    expect(inventory.files.some((file) => file.path.endsWith("/src/config.ts"))).toBe(true);
    const page: { result: string[] } = { result: [] };
    new Function("globalThis", readFileSync(output, "utf8"))(page);
    expect(page.result).toEqual(["mapped-theme", "mapped-menu", "mapped-home", "require-target"]);
    const graph = await buildGraph({ prodTs, entry, appRoot: app, configPath: null });
    expect(graph.errors).toEqual([]);
    expect(graph.modules).toContain(realpathSync(join(pkg, "internal/theme.js")));
  }, 60000);
}

test.each([false, true])(
  "tsconfig paths override exact and unexported package subpaths (Vite: %p)",
  async (vite) => {
    const app = join(root, "paths-" + vite);
    const entry = join(app, "src/main.ts");
    const dist = join(app, "dist");
    put(join(app, "package.json"), "{}");
    put(join(app, "tsconfig.json"), JSON.stringify({ compilerOptions: { paths: { "@acme/ui/*": ["./local/*"] } } }));
    put(
      join(app, "node_modules/@acme/ui/package.json"),
      JSON.stringify({ name: "@acme/ui", exports: { "./config": "./dist.js" } }),
    );
    put(join(app, "node_modules/@acme/ui/dist.js"), 'export default "from-installed";');
    put(join(app, "local/config.ts"), 'export default "from-local";');
    put(join(app, "local/private.ts"), 'export default "from-private";');
    put(entry, 'import a from "@acme/ui/config"; import b from "@acme/ui/private"; globalThis.values=[a,b];');
    if (vite) put(join(app, "vite.config.mjs"), "export default {}");
    const dev = Bun.spawnSync([process.execPath, join(cli, "build.ts"), entry, dist], { windowsHide: true });
    expect(dev.exitCode, dev.stderr.toString()).toBe(0);
    const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as { modules: string[] };
    const source = manifest.modules
      .map((id) => readFileSync(join(dist, "modules", id.replaceAll("/", "__") + ".js"), "utf8"))
      .join("");
    expect(source).toContain("from-local");
    expect(source).toContain("from-private");
    expect(source).not.toContain("from-installed");
    const graph = await buildGraph({ prodTs: join(cli, "prod.ts"), entry, appRoot: app, configPath: null });
    expect(graph.errors).toEqual([]);
    expect(graph.bundle?.code).toContain("from-local");
    expect(graph.bundle?.code).toContain("from-private");
    expect(graph.bundle?.code).not.toContain("from-installed");
  },
  30000,
);

test("Vite keeps package sideEffects metadata for subpaths", async () => {
  const app = join(root, "tree");
  const entry = join(app, "src/main.ts");
  put(join(app, "vite.config.mjs"), "export default {}");
  const pkg = join(app, "node_modules/kit");
  put(
    join(pkg, "package.json"),
    JSON.stringify({ name: "kit", type: "module", sideEffects: ["./keep.js"], exports: { "./*": "./*.js" } }),
  );
  put(join(pkg, "keep.js"), 'console.log("kept-effect");');
  put(join(pkg, "drop.js"), 'console.log("dropped-effect");');
  put(
    join(app, "node_modules/pure/package.json"),
    JSON.stringify({ name: "pure", type: "module", sideEffects: false, exports: { "./info": "./info.js" } }),
  );
  put(join(app, "node_modules/pure/info.js"), 'console.log("unused-info");');
  put(entry, 'import "kit/drop"; import "kit/keep"; import "pure/info";');
  const graph = await buildGraph({ prodTs: join(cli, "prod.ts"), entry, appRoot: app, configPath: null });
  expect(graph.bundle?.code).toContain("kept-effect");
  expect(graph.bundle?.code).not.toContain("dropped-effect");
  expect(graph.bundle?.code).not.toContain("unused-info");
}, 30000);
