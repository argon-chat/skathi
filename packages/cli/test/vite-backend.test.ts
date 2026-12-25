import { afterAll, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import {
  existsSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { createContext, runInContext } from "node:vm";
import { readPayload } from "../cli/payload";
import { KIND, NAMES } from "../cli/skpk";
import type { SymbolsManifest } from "../cli/symbols";
import type { CheckReport } from "../check/schema";
import cliPackage from "../package.json";
import { resolveCompiler } from "../effects/redslangc";
import { packageDir } from "../runtime-path";
import type { RawSourceMap } from "../sourcemap";

const scratch = mkdtempSync(join(tmpdir(), "sk-vite-backend-"));
const shaderCompiler = (await resolveCompiler().catch(() => null))?.path ?? null;
const cli = resolve(import.meta.dir, "../cli/sk.ts");
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

function appWith(files: Record<string, string>): string {
  const app = mkdtempSync(join(scratch, "app-"));
  for (const [name, contents] of Object.entries(files)) {
    const path = join(app, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, contents);
  }
  return app;
}

function run(...args: string[]) {
  return Bun.spawnSync([process.execPath, cli, ...args], {
    cwd: scratch,
    stdout: "pipe",
    stderr: "pipe",
  });
}

function linkPackages(app: string, ...names: string[]): void {
  for (const name of names) {
    const installed = packageDir(name, import.meta.dir);
    if (!installed) throw new Error(`test dependency ${name} is not installed`);
    const link = join(app, "node_modules", name);
    mkdirSync(dirname(link), { recursive: true });
    symlinkSync(installed, link, "junction");
  }
}

test.each([
  ["Bun inline import", false, 'import data from "./linked.dat?inline"; globalThis.data = data;'],
  ["Vite emitted import", true, 'import data from "./linked.dat?url&no-inline"; globalThis.data = data;'],
  ["Vite inline glob", true, 'globalThis.data = import.meta.glob("./*.dat", { eager: true, query: "?inline" });'],
  ["Vite asset URL", true, 'globalThis.data = new URL("./linked.dat?inline", import.meta.url);'],
  ["Vite automatic asset URL", true, 'globalThis.data = new URL("./linked.dat", import.meta.url);'],
  ["Vite CSS URL", true, 'import "./style.css";'],
] as const)(
  "%s rejects an imported signing key before writing the bundle",
  (_, vite, entry) => {
    const app = appWith({
      "sk.config.json": JSON.stringify({ windows: { sign: { provider: "pfx", file: "release.pfx" } } }),
      "release.pfx": "fixture key bytes",
      "src/main.ts": entry,
      "src/style.css": '.sample { background-image: url("./linked.dat?inline"); }',
      ...(vite ? { "vite.config.mjs": "export default {};" } : {}),
    });
    linkSync(join(app, "release.pfx"), join(app, "src", "linked.dat"));
    const out = join(app, "out");
    const result = run("build", app, "--out", out, "--payload-only", "--no-sign");
    expect(result.exitCode).not.toBe(0);
    expect(result.stderr.toString()).toContain("A signing key is imported");
    expect(existsSync(join(out, ".sk", "app.prod.js"))).toBe(false);
    expect(existsSync(join(out, ".sk", "app.skpk"))).toBe(false);
  },
  30_000,
);

test("CLI PFX overrides and file-backed notary keys are excluded from imports", () => {
  const app = appWith({
    "sk.config.json": "{}",
    "src/main.ts": 'import key from "./release.dat?raw"; globalThis.key = key;',
    "src/release.dat": "private test fixture",
  });
  const args = ["build", app, "--payload-only", "--platform", "windows"];
  const key = join(app, "src", "release.dat");
  const pfx = run(...args, "--pfx", key);
  expect(pfx.exitCode).not.toBe(0);
  expect(pfx.stderr.toString()).toContain("A signing key is imported");

  writeFileSync(join(app, "vite.config.mjs"), "export default {};");
  writeFileSync(
    join(app, "sk.config.json"),
    JSON.stringify({
      package: { macos: { dmg: { notarize: { apiKey: "env:SK_TEST_NOTARY_FILE" } } } },
    }),
  );
  const notary = Bun.spawnSync([process.execPath, cli, ...args, "--no-sign"], {
    cwd: scratch,
    env: { ...process.env, SK_TEST_NOTARY_FILE: key },
    stdout: "pipe",
    stderr: "pipe",
  });
  expect(notary.exitCode).not.toBe(0);
  expect(notary.stderr.toString()).toContain("A signing key is imported");
}, 30_000);

test("sk build uses the target app's Vite config, Vue plugin and assets in the native payload", () => {
  const app = appWith({
    "sk.config.json": JSON.stringify({
      name: "vite-test",
      version: "1.0.0",
      window: { title: "Native payload" },
      assets: ["assets"],
      packs: [{ name: "media", match: ["assets/media/**"] }],
    }),
    "package.json": JSON.stringify({ name: "vite-test", type: "module", dependencies: { vue: "^3.5" } }),
    "web-dist/keep.txt": "existing web build",
    "mode.txt": "plugin-ran",
    "src/asset.dat": "binary asset from Vite",
    "assets/media/sticker.tgs": "sticker pack bytes",
    "src/label.ts": 'export const label = "user-vite-alias";',
    "src/main.ts": 'import {createApp} from "vue"; import App from "./App.vue"; createApp(App).mount();',
    "src/App.vue": `
      <script setup>
        import { label } from "@app/label";
        import generated from "virtual:native-fixture";
        import asset from "./asset.dat?url&no-inline";
      </script>
      <template><div class="native-fixture" :data-plugin="generated" :data-asset="asset">[[ label ]]<lottie src="assets/media/sticker.tgs" /></div></template>
      <style scoped>.native-fixture { padding-top: 1px; }</style>
    `,
    "vite.config.mts": `
      import { readFileSync } from "node:fs";
      import { fileURLToPath } from "node:url";
      import vue from "@vitejs/plugin-vue";
      export default async ({ command, mode }) => ({
        resolve: { alias: { "@app": fileURLToPath(new URL("./src", import.meta.url)) } },
        build: { outDir: "web-dist", emptyOutDir: true, rollupOptions: { input: "only-on-web.html" } },
        css: { postcss: { plugins: [{
          postcssPlugin: "fixture-padding",
          Declaration: { "padding-top": decl => { decl.value = "17px"; } },
        }] } },
        plugins: [
          vue({ template: { compilerOptions: { delimiters: ["[[", "]]"] } } }),
          {
            name: "fixture-virtual",
            apply: "build",
            resolveId(id) { if (id === "virtual:native-fixture") return "\\0native-fixture"; },
            load(id) {
              if (id === "\\0native-fixture") return "export default " + JSON.stringify(readFileSync("mode.txt", "utf8") + "-" + command + "-" + mode + "-" + process.env.SKATHI_BUILD);
            },
          },
        ],
      });
    `,
  });
  linkPackages(app, "vue", "vite", "@vitejs/plugin-vue");
  writeFileSync(join(scratch, "vite.config.mjs"), 'throw new Error("Vite loaded the caller config");');

  const out = join(scratch, "native");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  expect(script).toContain("user-vite-alias");
  expect(script).toContain("plugin-ran-build-production-1");
  expect(script).not.toContain("[[ label ]]");
  expect(script).toContain("__sk_create_root");
  expect(script).toContain("__SK_CSS__");
  expect(script).toMatch(/\.native-fixture\[data-v-[\da-z]+\]\s*\{(?:\s|\\n)*padding-top:\s*17px/);

  const asset = payload.entries.find((entry) => entry.kind === KIND.ASSET && entry.name.endsWith(".dat"));
  expect(asset).toBeDefined();
  expect(new TextDecoder().decode(payload.bytes(asset!))).toBe("binary asset from Vite");
  expect(script).toContain("/" + asset!.name);
  const pack = readPayload(readFileSync(join(out, ".sk", "media.skpk")));
  const sticker = pack.find(KIND.ASSET, "assets/media/sticker.tgs");
  expect(sticker).toBeDefined();
  expect(new TextDecoder().decode(pack.bytes(sticker!))).toBe("sticker pack bytes");
  expect(script).toContain("assets/media/sticker.tgs");
  expect(payload.entries.some((entry) => entry.name.endsWith(".tgs"))).toBe(false);
  expect(readdirSync(join(app, "web-dist"))).toEqual(["keep.txt"]);
  expect(readFileSync(join(app, "web-dist", "keep.txt"), "utf8")).toBe("existing web build");
}, 120_000);

test("plugin files keep their URLs in the payload and the dev manifest", async () => {
  const app = appWith({
    "sk.config.json": "{}",
    "public/robots.txt": "public",
    "vite.config.mjs": `
      import { writeFileSync } from "node:fs";
      import { join } from "node:path";
      let out;
      export default { plugins: [{
        name: "build-info",
        configResolved(config) { out = config.build.outDir; },
        buildStart() { this.emitFile({ type:"asset", fileName:"start.txt", source:"start" }); },
        generateBundle() { this.emitFile({ type:"asset", fileName:"meta/info.json", source:'{"build":true}' }); },
        writeBundle() {
          writeFileSync("wrote-bundle", "yes");
          this.emitFile({ type:"asset", fileName:"late.dat", source:new Uint8Array([65,66]) });
        },
        closeBundle() { writeFileSync(join(out, "closed.txt"), "closed"); },
        transformIndexHtml() {},
        configureServer(server) {
          server.middlewares.use((req, res, next) => {
            if (req.url !== "/served.json") return next();
            res.setHeader("Content-Type", "application/json");
            res.end('{"dev":true}');
          });
        },
      }, { name:"empty", configureServer() { return () => {}; } },
      { name:"post-only", configureServer(server) {
        return () => server.middlewares.use("/post.txt", (_req, res) => res.end("post"));
      } }] };`,
    "src/main.ts": `globalThis.requests = [
      fetch("start.txt"), fetch(new URL("./meta/info.json", import.meta.url)),
      fetch("late.dat"), fetch("closed.txt"), fetch("/robots.txt"),
      ...(import.meta.env.DEV ? [fetch("/served.json"), fetch("post.txt")] : []),
    ];`,
  });
  const out = join(app, "dist");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  const key = (url: string | URL) => new URL(url, "app://redjs/").pathname.slice(1);
  const page: { requests: string[] } = { requests: [] };
  new Function("globalThis", "fetch", script)(page, (url: string | URL) =>
    new TextDecoder().decode(payload.bytes(payload.find(KIND.ASSET, key(url))!)),
  );
  const expected = ["start", '{"build":true}', "AB", "closed", "public"];
  expect(page.requests).toEqual(expected);
  expect(payload.find(KIND.ASSET, "app.js")).toBeFalsy();
  expect(payload.find(KIND.ASSET, "app.js.map")).toBeFalsy();

  const dev = join(out, "dev");
  const built = Bun.spawnSync(
    [process.execPath, resolve(import.meta.dir, "../build.ts"), join(app, "src/main.ts"), dev],
    { windowsHide: true },
  );
  expect(built.exitCode, built.stdout.toString() + built.stderr.toString()).toBe(0);
  const manifest = JSON.parse(readFileSync(join(dev, "manifest.json"), "utf8")) as {
    entry: string;
    projectAssets: Record<string, string>;
  };
  const module = readFileSync(join(dev, "modules", manifest.entry.replaceAll("/", "__") + ".js"), "utf8");
  const { registration } = await import("./registration");
  const body = registration(module)[1];
  new Function("globalThis", "fetch", body)(page, (url: string | URL) =>
    readFileSync(manifest.projectAssets[key(url)]!, "utf8"),
  );
  expect(page.requests).toEqual([...expected, '{"dev":true}', "post"]);
  rmSync(join(app, "wrote-bundle"));
  const { buildGraph } = await import("../check/graph");
  const graph = await buildGraph({
    prodTs: resolve(import.meta.dir, "../prod.ts"),
    entry: join(app, "src/main.ts"),
    appRoot: app,
    configPath: null,
  });
  expect(graph.viteHooks).toContainEqual({ plugin: "build-info", hook: "transformIndexHtml", files: ["index.html"] });
  expect(graph.viteHooks?.filter((entry) => entry.hook === "configureServer")).toEqual([
    { plugin: "build-info", hook: "configureServer", files: [] },
    { plugin: "post-only", hook: "configureServer", files: [] },
  ]);
  expect(existsSync(join(app, "wrote-bundle"))).toBe(false);
}, 60000);

test.each(["load", "buildEnd", "renderChunk"])(
  "dev collects assets from a plugin with only %s",
  async (hook) => {
    const app = appWith({
      "src/main.ts": "console.log(1);",
      "vite.config.mjs": `let emitted = false;
      export default { plugins: [{
        name: "only-${hook}",
        ${hook}() {
          if (emitted) return;
          emitted = true;
          this.emitFile({type:"asset",fileName:"info.txt",source:"${hook}"});
        },
      }] };`,
    });
    const entry = join(app, "src/main.ts");
    const { devViteAssets } = await import("../vite/dev-assets");
    const { assets } = await devViteAssets(app, entry, join(app, "dist"), [entry], new Map(), () => {});
    expect(readFileSync(assets.get("info.txt")!, "utf8")).toBe(hook);
  },
  30000,
);

test("the watcher publishes edits before refreshing assets and recovers from plugin failures", async () => {
  const source = (n: number) => `console.log(${n}); fetch("/from-server"); fetch("/other");`;
  const app = appWith({
    "src/main.ts": source(1),
    "vite.config.mjs": `
      import { appendFileSync, existsSync, readFileSync } from "node:fs";
      const version = () => readFileSync("src/main.ts","utf8").match(/log\\((\\d+)/)[1];
      export default { plugins: [{
        name: "asset-watch",
        transform(code, id) {
          if (!id.endsWith("/src/main.ts")) return;
          const rev = existsSync("dist/manifest.json") ? JSON.parse(readFileSync("dist/manifest.json","utf8")).rev : 0;
          appendFileSync("runs.txt", rev + "\\n");
          if (version() === "4") throw new Error("fixture");
          this.emitFile({ type:"asset", fileName:"from-transform", source:version() });
        },
        configureServer(server) {
          server.middlewares.use((req,res,next) => {
            if (req.url === "/from-server" && version() === "3") return next(new Error("fixture"));
            res.end(version());
          });
        },
      }] };`,
  });
  const entry = join(app, "src/main.ts");
  const dist = join(app, "dist");
  const child = Bun.spawn([process.execPath, resolve(import.meta.dir, "../build.ts"), entry, dist, "--watch"], {
    stdout: "pipe",
    stderr: "pipe",
    windowsHide: true,
    env: { ...process.env, SK_OWNER_PID: String(process.pid) },
  });
  let log = "";
  for (const stream of [child.stdout, child.stderr])
    void (async () => {
      for await (const bytes of stream) log += new TextDecoder().decode(bytes);
    })();
  function manifest() {
    return JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as {
      rev: number;
      projectAssets: Record<string, string>;
    };
  }
  const asset = (key: string) => readFileSync(manifest().projectAssets[key]!, "utf8");
  /** The revision published when each asset build ran. */
  const runs = () => readFileSync(join(app, "runs.txt"), "utf8").trim().split("\n").map(Number);
  async function until(done: () => boolean) {
    for (const end = Date.now() + 20000; !done(); await Bun.sleep(25))
      if (Date.now() > end || child.exitCode !== null) throw new Error(log);
  }
  try {
    await until(() => log.includes("watching"));
    expect(asset("from-transform")).toBe("1");
    const first = manifest().rev;
    writeFileSync(entry, source(2));
    await until(() => manifest().rev !== first);
    writeFileSync(entry, source(3));
    await until(() => asset("other") === "3");
    const third = manifest().rev;
    expect(runs()).toEqual([0, third]);
    expect(asset("from-transform")).toBe("3");
    expect(asset("from-server")).toBe("1");
    writeFileSync(entry, source(4));
    await until(() => runs().length === 3);
    expect(runs()).toEqual([0, third, manifest().rev]);
    expect(manifest().rev).toBeGreaterThan(third);
    expect(asset("from-transform")).toBe("3");
    writeFileSync(entry, source(5));
    await until(() => asset("from-server") === "5");
    expect(asset("from-transform")).toBe("5");
  } finally {
    child.kill();
    await child.exited;
  }
}, 90000);

test("new URL resolves an emitted Vite asset on the native page origin", () => {
  const image = "packed bytes".repeat(500);
  const app = appWith({
    "vite.config.mjs": "export default {};",
    "src/main.ts": 'globalThis.result = [import.meta.url, new URL("./image.png", import.meta.url).href];',
    "src/image.png": image,
  });
  const out = join(scratch, "native-url");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  const globals = {} as { result: [string, string] };
  new Function("globalThis", script)(globals);
  const [moduleUrl, assetUrl] = globals.result;
  expect(moduleUrl).toBe("app://redjs/app.prod.js");
  expect(assetUrl).toStartWith("app://redjs/assets/");
  const asset = payload.find(KIND.ASSET, new URL(assetUrl).pathname.slice(1));
  expect(asset).toBeDefined();
  expect(new TextDecoder().decode(payload.bytes(asset!))).toBe(image);
}, 120_000);

test("a Svelte-only install builds the native payload without bringing in Vue", () => {
  // An installed Vue adapter would auto-install its required Vue peer on a clean Bun install.
  expect(cliPackage.dependencies).not.toHaveProperty("@vitejs/plugin-vue");
  expect(cliPackage.dependencies).not.toHaveProperty("vue");
  const app = appWith({
    "package.json": JSON.stringify({ type: "module", dependencies: { svelte: "^5" } }),
    "main.ts": 'import {mount} from "@skathi-native/runtime/svelte"; import App from "./App.svelte"; mount(App);',
    "App.svelte": "<button>svelte-only-fixture</button>",
    "vite.config.mjs": `export default { plugins: [{
      name: "check-renderer",
      generateBundle(_, bundle) {
        for (const chunk of Object.values(bundle)) {
          if (chunk.type !== "chunk") continue;
          const vue = Object.keys(chunk.modules).filter(id => /[/\\\\]node_modules[/\\\\](?:vue|@vue)[/\\\\]/.test(id));
          if (vue.length) this.error("Unexpected Vue modules: " + vue.join(", "));
        }
      },
    }] };`,
  });
  linkPackages(app, "svelte");
  const out = join(scratch, "svelte-only");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  expect(script).toContain("svelte-only-fixture");
}, 120_000);

test("serve-only Vue and Svelte plugins leave their native build compilers active", () => {
  const app = appWith({
    "package.json": JSON.stringify({ type: "module", dependencies: { vue: "^3.5", svelte: "^5" } }),
    "main.ts": 'import App from "./App.vue"; import Panel from "./Panel.svelte"; globalThis.pair = [App, Panel];',
    "App.vue": '<template><div class="native-fallback-vue">Vue</div></template>',
    "Panel.svelte": "<button>native-fallback-svelte</button>",
    "vite.config.mjs": `import vue from "@vitejs/plugin-vue";
      const environments = new WeakSet();
      export default { plugins: [
        Object.assign(vue(), {apply:"serve"}),
        { name:"vite-plugin-svelte:config", configureServer() {}, hotUpdate() {}, apply(config,env) {
          if (environments.has(env)) throw new Error("apply already evaluated for this environment");
          environments.add(env);
          return env.command === "serve";
        } },
      ] };`,
  });
  linkPackages(app, "vue", "vite", "@vitejs/plugin-vue", "svelte");
  const out = join(scratch, "serve-only-frameworks");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  expect(script).toContain("native-fallback-vue");
  expect(script).toContain("native-fallback-svelte");
  const checked = run("check", app, "--format", "json", "--no-deps");
  expect(checked.exitCode, checked.stdout.toString() + checked.stderr.toString()).toBe(0);
  expect((JSON.parse(checked.stdout.toString()) as CheckReport).diagnostics.filter((d) => d.code === "SK0008")).toEqual(
    [],
  );
}, 120_000);

test("sk uses the Vite+ build API from the target app and checks CSS generated by its plugins", () => {
  const app = appWith({
    "package.json": JSON.stringify({ name: "plus-app", type: "module", devDependencies: { "vite-plus": "^1.7.0" } }),
    "main.ts": 'import "./style.css"; console.log(APP_TOOLCHAIN);',
    "style.css": ".card { color: red; }",
    "vite.config.ts": `import { defineConfig } from "vite-plus";
      export default defineConfig({ css: { postcss: { plugins: [{
        postcssPlugin: "fixture", Declaration: { color(decl) { decl.replaceWith({ prop: "float", value: "left" }); } }
      }] } } });`,
    "node_modules/vite-plus/package.json": JSON.stringify({
      name: "vite-plus",
      type: "module",
      version: "1.7.0",
      exports: { ".": "./index.js", "./package.json": "./package.json" },
    }),
    "node_modules/vite-plus/index.js": `import { build as viteBuild } from "vite";
      export * from "vite";
      export function build(config) {
        return viteBuild({ ...config, define: { ...config.define, APP_TOOLCHAIN: '"app-local-toolchain"' } });
      }`,
  });
  symlinkSync(packageDir("vite", import.meta.dir)!, join(app, "node_modules/vite"), "junction");
  const out = join(scratch, "vite-plus-api");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  expect(script).toContain("app-local-toolchain");
  const checked = run("check", app, "--format", "json", "--no-deps");
  expect(checked.exitCode, checked.stdout.toString() + checked.stderr.toString()).toBe(0);
  const diagnostics = (JSON.parse(checked.stdout.toString()) as CheckReport).diagnostics;
  expect(diagnostics).toContainEqual(expect.objectContaining({ code: "SK4001", file: "main.ts" }));
}, 60_000);

test("the native output uses the ESM hooks and asset names from a multi-output Vite config", () => {
  const app = appWith({
    "main.ts": 'import sample from "./file.dat?url&no-inline"; console.log(sample);',
    "file.dat": "sample",
    "web/keep.txt": "existing",
    "vite.config.mjs": `
      const nativeOutput = {
        format: "es", dir: "web", entryFileNames: "browser-only.js", assetFileNames: "media/[name][extname]",
        banner: 'globalThis.nativeBanner = true;', footer: 'globalThis.nativeFooter = true;',
        plugins: [{
          name: "output-hook",
          generateBundle(options) {
            this.emitFile({type:"asset", fileName:"styles.json", source:"output hook " + options.format});
          }
        }]
      };
      export default {
        build: {outDir: "web", emptyOutDir: true, write: true, rolldownOptions: {
          output: [{format: "iife", banner:"globalThis.browserOutput = true;"}, nativeOutput]
        }},
        plugins: [{name:"web-output", configEnvironment() {return {build:{outDir:"web", write:true, emptyOutDir:true}}}}]
      };
    `,
  });
  const out = join(scratch, "output-hooks");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const read = (kind: number, name: string) => new TextDecoder().decode(payload.bytes(payload.find(kind, name)!));
  const script = read(KIND.SCRIPT, NAMES.SCRIPT);
  expect(script).toContain("nativeBanner");
  expect(script).toContain("nativeFooter");
  expect(script).not.toContain("browserOutput");
  expect(script).toContain("/media/file.dat");
  expect(read(KIND.ASSET, "media/file.dat")).toBe("sample");
  expect(read(KIND.ASSET, "styles.json")).toBe("output hook es");
  expect(JSON.parse(readFileSync(join(out, ".sk", "styles.json"), "utf8")).compiledCss).toBe("");
  expect(readdirSync(join(app, "web"))).toEqual(["keep.txt"]);
});

test.each([true, false])("the packaged entry awaits its imported module (Vite %p)", async (vite) => {
  const app = appWith({
    "src/dep.ts": "export let n = await Promise.resolve(40); export function inc() { n++; }",
    "src/main.ts":
      'import {n, inc} from "./dep"; inc(); const ns = await import("./dep"); globalThis.esmResult = n + (ns.n === n ? 1 : 0); globalThis.caption = "готово"; globalThis.moduleThis = (() => this)(); globalThis.bound = ({ fn() { return this.value; }, value: 9 }).fn();',
    ...(vite ? { "vite.config.mjs": "export default {};" } : {}),
  });
  const out = join(app, "out");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  const { SourceTextModule, createContext } = await import("node:vm");
  const context = createContext({});
  const module = new SourceTextModule(script, { context });
  await module.link(() => {
    throw Error("unexpected external import");
  });
  await module.evaluate();
  expect(context.esmResult).toBe(42);
  expect(context.caption).toBe("готово");
  expect(context.moduleThis).toBeUndefined();
  expect(context.bound).toBe(9);
});

test("Vite can bundle its CommonJS browser shim for a Node builtin", () => {
  const app = appWith({
    "main.ts": 'import fs from "node:fs"; console.log(typeof fs.readFile);',
    "vite.config.mjs": "export default {};",
  });
  const out = join(app, "out");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stderr.toString()).toBe(0);
  expect(existsSync(join(out, ".sk", "app.skpk"))).toBe(true);
});

test.each([true, false])("CommonJS application sources report an ESM diagnostic (Vite %p)", (vite) => {
  const app = appWith({
    "main.ts": 'import answer from "./legacy.cjs"; console.log(answer);',
    "legacy.cjs": "module.exports = 42;",
    ...(vite ? { "vite.config.mjs": "export default {};" } : {}),
  });
  const result = run("build", app, "--out", join(app, "out"), "--payload-only");
  expect(result.exitCode).not.toBe(0);
  expect(result.stdout.toString() + result.stderr.toString()).toContain("only ES modules");
});

test("a CJS-only Vite output config fails before writing the payload", () => {
  const app = appWith({
    "main.ts": "console.log(42);",
    "vite.config.mjs": 'export default {build:{rolldownOptions:{output:{format:"cjs"}}}};',
  });
  const out = join(app, "out");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode).not.toBe(0);
  expect(result.stdout.toString() + result.stderr.toString()).toContain("only ES modules");
  expect(existsSync(join(out, ".sk", "app.skpk"))).toBe(false);
});

test("an output plugin cannot switch the native payload to CommonJS", () => {
  const app = appWith({
    "main.ts": "console.log(123);",
    "vite.config.mjs": `export default { plugins: [{name:"browser-format",outputOptions(o){return {...o,format:"cjs"};}}] };`,
  });
  const out = join(scratch, "browser-format");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode).not.toBe(0);
  expect(result.stdout.toString() + result.stderr.toString()).toContain("only ES modules");
  expect(existsSync(join(out, ".sk", "app.skpk"))).toBe(false);
});

test("an app plugin cannot add a second JavaScript entry to the native payload", () => {
  const app = appWith({
    "main.ts": 'console.log("main");',
    "web-entry.ts": 'console.log("web entry");',
    "vite.config.mjs": `import { fileURLToPath } from "node:url";
      export default {plugins:[{name:"extra-entry",buildStart(){
        this.emitFile({type:"chunk",id:fileURLToPath(new URL("./web-entry.ts",import.meta.url)),fileName:"web-entry.js"});
      }}]};`,
  });
  const out = join(scratch, "extra-entry");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode).not.toBe(0);
  expect(result.stdout.toString() + result.stderr.toString()).toMatch(/multiple|self-contained|code.splitting/i);
  expect(existsSync(join(out, ".sk", "app.skpk"))).toBe(false);
});

test("sk build reports a failing app Vite config even when its entry can build without plugins", () => {
  const app = appWith({
    "main.ts": 'console.log("plain entry");',
    "vite.config.mjs": 'throw new Error("fixture Vite config rejected this build");',
  });
  const out = join(scratch, "failed-native");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode).not.toBe(0);
  expect(result.stdout.toString() + result.stderr.toString()).toContain("fixture Vite config rejected this build");
  expect(existsSync(join(out, ".sk", "app.skpk"))).toBe(false);
}, 30_000);

test("sk check reports the Vite plugin error when an app module cannot be transformed", () => {
  const app = appWith({
    "main.ts": 'console.log("valid without plugin");',
    "vite.config.mjs": `
      export default { plugins: [{
        name: "reject-main",
        transform(_code, id) { if (id.endsWith("/main.ts")) this.error("fixture failed to transform main.ts"); },
      }] };
    `,
  });
  const checked = run("check", app, "--format", "json", "--no-deps");
  expect(checked.exitCode, checked.stdout.toString() + checked.stderr.toString()).toBe(2);
  const report = JSON.parse(checked.stdout.toString()) as CheckReport;
  expect(
    report.diagnostics.some(
      (d) => d.code === "SK0004" && (d.message + d.help).includes("fixture failed to transform main.ts"),
    ),
  ).toBe(true);
}, 30_000);

test("sk check distinguishes a live built-in write from Svelte's removed development patches", () => {
  const app = appWith({
    "package.json": JSON.stringify({ type: "module", dependencies: { svelte: "^5.59" } }),
    "vite.config.mjs": "export default {};",
    "src/main.ts": `import { mount } from "@skathi-native/runtime/svelte";
      import { strict_equals } from "svelte/internal/client";
      import App from "./App.svelte";
      mount(App);
      console.log(strict_equals(globalThis, {}));
      Array.prototype.includes = () => false;`,
    "src/App.svelte": "<p>Native Svelte app</p>",
  });
  linkPackages(app, "svelte", "@skathi-native/runtime");
  for (const nodeEnv of ["production", "development"]) {
    const checked = Bun.spawnSync([process.execPath, cli, "check", app, "--format", "json"], {
      cwd: scratch,
      env: { ...process.env, NODE_ENV: nodeEnv },
    });
    expect(checked.exitCode, checked.stdout.toString() + checked.stderr.toString()).toBe(1);
    const report = JSON.parse(checked.stdout.toString()) as CheckReport;
    expect(report.diagnostics.filter((d) => d.code === "SK1001").map((d) => d.file)).toEqual(["src/main.ts"]);
  }
}, 60_000);

test("sk check keeps built-in writes when a Vite plugin maps only lines", () => {
  const app = appWith({
    "src/main.ts": `console.log(1);
      Array.prototype.indexOf = () => -1;
      delete String.prototype.padStart;
      if (false) Array.prototype.includes = () => false;`,
    "vite.config.mjs": `export default { plugins: [{
      name: "line-map",
      enforce: "pre",
      transform(code, id) {
        if (!id.endsWith("/main.ts")) return null;
        const map = { version: 3, sources: [id], sourcesContent: [code], names: [], mappings: "AAAA;AACA;AACA;AACA" };
        return { code: code + "\\n", map };
      },
    }] };`,
  });
  const checked = run("check", app, "--format", "json", "--no-deps");
  expect(checked.exitCode, checked.stdout.toString() + checked.stderr.toString()).toBe(1);
  const report = JSON.parse(checked.stdout.toString()) as CheckReport;
  expect(report.diagnostics.filter((d) => d.code === "SK1001").map((d) => d.range.start.line + 1)).toEqual([2, 3]);
}, 30_000);

test.each([false, true])(
  "Unicode source stays ASCII in the packaged script and AOT input (Vite: %s)",
  (vite) => {
    const app = appWith({
      "main.ts": [
        "/*! Привет */",
        "const слово = 'ёж'; const re = /[ёж]+/u;",
        "globalThis.answer = [re.test(слово), re.source, `текст: ${слово}`, String.raw`пароль\\ж`];",
      ].join("\n"),
      ...(vite ? { "vite.config.mjs": "export default {};" } : {}),
    });
    const out = join(scratch, "unicode-aot-" + vite);
    const result = run("build", app, "--out", out, "--payload-only", "--aot-inputs");
    expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
    const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
    const bytes = payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!);
    expect(bytes.every((b) => b < 0x80)).toBe(true);
    const script = new TextDecoder().decode(bytes);
    expect(new Function("globalThis", script + "\nreturn globalThis.answer;")({})).toEqual([
      true,
      "[ёж]+",
      "текст: ёж",
      "пароль\\ж",
    ]);
    const manifest = JSON.parse(readFileSync(join(out, ".sk", "aot-inputs", "manifest.json"), "utf8"));
    expect(manifest.script.sha256).toBe(createHash("sha256").update(bytes).digest("hex"));
  },
  60_000,
);

test("sk check and --aot-inputs see a typed source imported only by a Vite plugin", () => {
  const app = appWith({
    "sk.config.json": JSON.stringify({ name: "vite-graph-test", version: "1.0.0" }),
    "package.json": '{"type":"module"}',
    "src/main.ts": `import "virtual:bootstrap";
      import logo from "./logo.svg?url";
      import example from "./example.ts?raw";
      console.log(logo, example);`,
    "src/logo.svg": '<svg xmlns="http://www.w3.org/2000/svg"/>',
    "src/example.ts": "this is displayed as text",
    "src/reachable.ts": 'export const timeout: number = 10; setTimeout("tick()", timeout);',
    "src/unreachable.ts": 'setTimeout("never()", 20);',
    "vite.config.mjs": `
      export default { plugins: [{
        name: "native-bootstrap",
        resolveId(id) { if (id === "virtual:bootstrap") return "\\0bootstrap"; },
        load(id) { if (id === "\\0bootstrap") return 'import "/src/reachable.ts";'; },
      }] };
    `,
  });
  const checked = run("check", app, "--format", "json", "--no-deps");
  expect(checked.exitCode, checked.stdout.toString() + checked.stderr.toString()).toBe(0);
  const report = JSON.parse(checked.stdout.toString()) as CheckReport;
  expect(report.diagnostics).toContainEqual(expect.objectContaining({ code: "SK2003", file: "src/reachable.ts" }));
  expect(report.diagnostics.some((d) => d.file === "src/example.ts")).toBe(false);
  expect(report.diagnostics.some((d) => d.file === "src/unreachable.ts")).toBe(false);
  const out = join(scratch, "native-aot");
  const result = run("build", app, "--out", out, "--payload-only", "--aot-inputs");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const archive = join(out, ".sk", "aot-inputs");
  const manifest = JSON.parse(readFileSync(join(archive, "manifest.json"), "utf8")) as {
    script: { sha256: string };
    files: { path: string; kind: string; blob: string }[];
  };
  const source = manifest.files.find((f) => f.path === "src/reachable.ts" && f.kind === "source");
  expect(source).toBeDefined();
  expect(readFileSync(join(archive, source!.blob), "utf8")).toBe(readFileSync(join(app, "src/reachable.ts"), "utf8"));
  expect(manifest.files.some((f) => f.path === "src/unreachable.ts")).toBe(false);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const bytes = payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!);
  expect(manifest.script.sha256).toBe(createHash("sha256").update(bytes).digest("hex"));
}, 120_000);

test("audio worklet modules are built into classic scripts and packed under the URLs the app has", () => {
  const app = appWith({
    "vite.config.mjs": "export default {};",
    "src/main.ts": `import meterUrl from "./meter.worklet.ts?worklet";
      globalThis.urls.push(meterUrl);
      globalThis.ctx.audioWorklet.addModule(new URL("./gate.worklet.ts", import.meta.url));`,
    "src/meter.worklet.ts":
      'import { scale } from "./dsp";\n' +
      'registerProcessor("meter", class extends AudioWorkletProcessor { level: number = scale(2); });\n',
    "src/gate.worklet.ts":
      'import { scale } from "./dsp";\n' +
      'registerProcessor("gate", class extends AudioWorkletProcessor { level: number = scale(3); });\n',
    "src/dsp.ts": "export const scale = (n: number): number => n * 21;\n",
  });
  const out = join(scratch, "native-worklets");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  const urls: string[] = [];
  const globals = { urls, ctx: { audioWorklet: { addModule: (url: string) => urls.push(String(url)) } } };
  new Function("globalThis", script)(globals);
  const levels: Record<string, number> = {};
  for (const url of globals.urls) {
    const asset = payload.find(KIND.ASSET, url.slice(1));
    expect(asset).toBeDefined();
    new Function("registerProcessor", "AudioWorkletProcessor", new TextDecoder().decode(payload.bytes(asset!)))(
      (name: string, processor: new () => { level: number }) => (levels[name] = new processor().level),
      class {},
    );
  }
  expect(levels).toEqual({ meter: 42, gate: 63 });
}, 120_000);

test("workers are built into scripts, module workers with module semantics, nested ones too", async () => {
  const app = appWith({
    "vite.config.mjs": "export default {};",
    "src/main.ts": `import Imported from "./imported.worker.ts?worker";
      import importedUrl from "./imported.worker.ts?worker&url";
      new Worker(new URL("./classic.worker.ts", import.meta.url));
      new Worker(new URL("./module.worker.ts", import.meta.url), { type: "module", name: "m" });
      new Imported({ name: "i" });
      globalThis.importedUrl = importedUrl;`,
    "src/math.ts": "export const add = (values: number[]): number => values.reduce((a, b) => a + b, 0);\n",
    "src/classic.worker.ts":
      'import { add } from "./math";\nconst scope = this;\nself.onmessage = (e) => self.postMessage(scope && add(e.data));\n',
    "src/module.worker.ts":
      'import { add } from "./math";\nconst offset = await Promise.resolve(10);\n' +
      'const inner = new Worker(new URL("./inner.worker.ts", import.meta.url));\nexport const unused = 1;\n' +
      "self.onmessage = (e) => self.postMessage({ sum: add(e.data) + offset, url: import.meta.url, inner: inner.url, self: this });\n",
    "src/inner.worker.ts": 'self.onmessage = () => self.postMessage("inner");\n',
    "src/imported.worker.ts": "self.onmessage = () => self.postMessage(self.name);\n",
  });
  const out = join(scratch, "native-workers");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const text = (url: string) => {
    const asset = payload.find(KIND.ASSET, url.slice(1));
    expect(asset).toBeDefined();
    return new TextDecoder().decode(payload.bytes(asset!));
  };
  const main = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  const started: { url: string; options?: unknown }[] = [];
  const globals: Record<string, unknown> = {};
  new Function("globalThis", "Worker", main)(
    globals,
    class {
      constructor(url: string, options?: unknown) {
        started.push({ url, ...(options === undefined ? {} : { options }) });
      }
    },
  );
  expect(started.map((s) => s.options)).toEqual([
    undefined,
    { type: "module", name: "m" },
    { type: "module", name: "i" },
  ]);
  expect(globals.importedUrl).toBe(started[2]!.url);
  expect(new Set(started.map((s) => s.url)).size).toBe(3);

  const runWorker = async (url: string, name = "") => {
    const posted: unknown[] = [];
    const self: Record<string, unknown> = {
      location: { href: url },
      name,
      postMessage: (m: unknown) => posted.push(m),
    };
    const context = createContext({
      self,
      reportError: (e: unknown) => posted.push(e),
      Worker: class {
        constructor(readonly url: string) {}
      },
    });
    runInContext(text(url), context);
    await Bun.sleep(10);
    (self.onmessage as (e: { data: unknown }) => void)({ data: [1, 2, 3] });
    return { posted, context };
  };
  expect((await runWorker(started[0]!.url)).posted).toEqual([6]);
  const module = await runWorker(started[1]!.url);
  const inner = (module.posted[0] as { inner: string }).inner;
  expect(module.posted).toEqual([{ sum: 16, url: started[1]!.url, inner, self: undefined }]);
  expect(text(inner)).toContain("inner");
  expect((await runWorker(started[2]!.url, "i")).posted).toEqual(["i"]);

  const symbols = join(out, ".sk", "symbols");
  const { files } = JSON.parse(readFileSync(join(symbols, "manifest.json"), "utf8")) as SymbolsManifest;
  const sources = files.slice(1).map((file) => {
    expect(readFileSync(join(symbols, file.path), "utf8")).toBe(text(file.url.slice("app://redjs".length)));
    const map = JSON.parse(readFileSync(join(symbols, file.sourceMap!), "utf8")) as RawSourceMap & { debugId: string };
    expect(map.debugId).toBe(file.debugId);
    return map.sources.map((source) => basename(source!)).sort();
  });
  expect(sources.sort()).toEqual([
    ["classic.worker.ts", "math.ts"],
    ["imported.worker.ts"],
    ["inner.worker.ts"],
    ["math.ts", "module.worker.ts"],
  ]);
}, 120_000);

test.each([
  ["Bun", false],
  ["Vite", true],
] as const)(
  "sk check (%s) checks worker and worklet modules and what they import as app code",
  (_, vite) => {
    const app = appWith({
      "sk.config.json": JSON.stringify({ name: "worker-check-test", version: "1.0.0" }),
      "src/main.ts": `declare const ctx: { audioWorklet: { addModule(url: URL): Promise<void> } };
        new Worker(new URL("./w.worker.ts", import.meta.url), { type: "module" });
        void ctx.audioWorklet.addModule(new URL("./tone.worklet.ts", import.meta.url));`,
      "src/w.worker.ts": 'import "./helper";\nsetTimeout("tick()", 1);\n',
      "src/helper.ts": 'setTimeout("helper()", 1);\n',
      "src/tone.worklet.ts": 'setTimeout("tone()", 1);\n',
      ...(vite ? { "vite.config.mjs": "export default {};" } : {}),
    });
    const checked = run("check", app, "--format", "json", "--no-deps");
    const report = JSON.parse(checked.stdout.toString()) as CheckReport;
    for (const file of ["src/w.worker.ts", "src/helper.ts", "src/tone.worklet.ts"])
      expect(report.diagnostics).toContainEqual(expect.objectContaining({ code: "SK2003", file }));
    expect(report.diagnostics.some((d) => d.code === "SK2011")).toBe(false);
  },
  120_000,
);

test("a .toml import in a Vite build is TOML.parse of its text, and invalid TOML fails at its line and column", () => {
  const settings = 'big = 9007199254740993\n[window]\ntitle = "x"\n';
  const app = appWith({
    "vite.config.mjs": "export default {};",
    "src/main.ts": 'import settings from "./settings.toml"; globalThis.settings = settings;',
    "src/settings.toml": settings,
  });
  const out = join(scratch, "native-toml");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const script = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  const globals: Record<string, unknown> = {};
  new Function("globalThis", "__sk_std", script)(globals, { TOML: { parse: (text: string) => ({ parsed: text }) } });
  expect(globals.settings).toEqual({ parsed: settings });

  writeFileSync(join(app, "src", "settings.toml"), 'big = 9007199254740993\n\n  title "x"\n');
  const broken = run("build", app, "--out", join(scratch, "native-toml-broken"), "--payload-only");
  expect(broken.exitCode).not.toBe(0);
  expect(broken.stdout.toString() + broken.stderr.toString()).toContain("settings.toml:3:9");
}, 120_000);

test("a Vite worker bundles the skathi: modules a worker has and .toml files; other modules fail the build by name", async () => {
  const files = {
    "vite.config.mjs": "export default {};",
    "src/main.ts": 'new Worker(new URL("./std.worker.ts", import.meta.url), { type: "module" });',
    "src/settings.toml": 'title = "x"\n',
    "src/std.worker.ts":
      'import { Base64 } from "skathi:encoding";\nimport settings from "./settings.toml";\n' +
      'self.onmessage = () => self.postMessage([Base64.encode("a"), settings]);\n',
  };
  const app = appWith(files);
  const out = join(scratch, "native-std-worker");
  const result = run("build", app, "--out", out, "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
  const main = new TextDecoder().decode(payload.bytes(payload.find(KIND.SCRIPT, NAMES.SCRIPT)!));
  const started: string[] = [];
  new Function("globalThis", "Worker", main)(
    {},
    class {
      constructor(url: string) {
        started.push(url);
      }
    },
  );
  const posted: unknown[] = [];
  const self: Record<string, unknown> = { location: { href: started[0] }, postMessage: (m: unknown) => posted.push(m) };
  runInContext(
    new TextDecoder().decode(payload.bytes(payload.find(KIND.ASSET, started[0]!.slice(1))!)),
    createContext({
      self,
      __sk_std: {
        encoding: { Base64: { encode: (text: string) => `base64 of ${text}` } },
        TOML: { parse: (text: string) => ({ parsed: text }) },
      },
    }),
  );
  await Bun.sleep(10);
  (self.onmessage as (e: unknown) => void)({});
  expect(posted).toEqual([["base64 of a", { parsed: 'title = "x"\n' }]]);

  for (const [source, spec] of [
    ['import { app } from "skathi:app";\nconsole.log(app);\n', "skathi:app"],
    ['import { open } from "native:vault";\nconsole.log(open);\n', "native:vault"],
  ] as const) {
    const refused = appWith({ ...files, "src/std.worker.ts": source });
    const failed = run("build", refused, "--out", join(refused, "out"), "--payload-only");
    expect(failed.exitCode).not.toBe(0);
    const output = failed.stdout.toString() + failed.stderr.toString();
    expect(output).toContain(spec);
    expect(output).toContain("std.worker.ts");
  }
}, 180_000);

test("a Vite worker bundles skathi:fs, image, process, network and ffi", () => {
  const app = appWith({
    "vite.config.mjs": "export default {};",
    "src/main.ts": 'new Worker(new URL("./io.worker.ts", import.meta.url), { type: "module" });',
    "src/io.worker.ts": [
      'import { fs } from "skathi:fs";',
      'import { ImageDecoder } from "skathi:image";',
      'import { Process } from "skathi:process";',
      'import { network, TcpSocket } from "skathi:network";',
      'import { dlopen } from "skathi:ffi";',
      "self.onmessage = () => self.postMessage([typeof fs, typeof ImageDecoder, typeof Process, typeof network, typeof TcpSocket, typeof dlopen]);",
      "",
    ].join("\n"),
  });
  const result = run("build", app, "--out", join(scratch, "native-io-worker"), "--payload-only");
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
}, 180_000);

test.skipIf(!shaderCompiler).each([
  ["Bun", false],
  ["Vite", true],
])(
  "a %s-built worker imports skathi:gpu and a .slang shader, and the payload packs its set and blobs",
  (name, vite) => {
    const app = appWith({
      ...(vite ? { "vite.config.mjs": "export default {};" } : {}),
      "src/main.ts": 'new Worker(new URL("./gpu.worker.ts", import.meta.url), { type: "module" });',
      "src/gpu.worker.ts": [
        'import { loadShader } from "skathi:gpu";',
        'import triple from "./triple.slang";',
        "self.onmessage = () => self.postMessage([typeof loadShader, triple.key]);",
        "",
      ].join("\n"),
      "src/triple.slang": readFileSync(join(import.meta.dir, "fixtures", "gpu-shader", "triple.slang"), "utf8"),
    });
    const out = join(scratch, `native-gpu-worker-${name}`);
    const result = Bun.spawnSync([process.execPath, cli, "build", app, "--out", out, "--payload-only"], {
      cwd: scratch,
      env: { ...process.env, SK_SHADER_BLOBS: "spirv" },
      stdout: "pipe",
      stderr: "pipe",
    });
    expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
    const payload = readPayload(readFileSync(join(out, ".sk", "app.skpk")));
    const shader = (file: string) => payload.find(KIND.SHADER, `${NAMES.SHADERS_DIR}${file}`);
    expect(shader("src/triple.wgsl")).toBeDefined();
    const set = JSON.parse(new TextDecoder().decode(payload.bytes(shader("src/triple.json")!))) as {
      blobs: Array<{ file: string }>;
    };
    expect(set.blobs.length).toBeGreaterThan(0);
    for (const blob of set.blobs) expect(shader(blob.file), blob.file).toBeDefined();
  },
  180_000,
);

test("a Vite audio worklet module that imports a .slang shader fails the build, naming both files", () => {
  const app = appWith({
    "vite.config.mjs": "export default {};",
    "src/main.ts": 'import meterUrl from "./meter.worklet.ts?worklet"; globalThis.url = meterUrl;',
    "src/meter.worklet.ts": 'import tone from "./tone.slang";\nconsole.log(tone);\n',
    "src/tone.slang": readFileSync(join(import.meta.dir, "fixtures", "gpu-shader", "triple.slang"), "utf8"),
  });
  const result = run("build", app, "--out", join(scratch, "native-worklet-shader"), "--payload-only");
  expect(result.exitCode).not.toBe(0);
  const output = result.stdout.toString() + result.stderr.toString();
  expect(output).toContain("meter.worklet.ts");
  expect(output).toContain("tone.slang");
}, 120_000);

test("a worklet module Vite cannot bundle fails the build and is named", () => {
  const app = appWith({
    "vite.config.mjs": "export default {};",
    "src/main.ts": 'import meterUrl from "./meter.worklet.ts?worklet"; globalThis.url = meterUrl;',
    "src/meter.worklet.ts": 'import { scale } from "./missing";\nregisterProcessor("meter", scale);\n',
  });
  const result = run("build", app, "--out", join(scratch, "native-worklet-broken"), "--payload-only");
  expect(result.exitCode).not.toBe(0);
  expect(result.stdout.toString() + result.stderr.toString()).toContain("meter.worklet.ts");
}, 120_000);
