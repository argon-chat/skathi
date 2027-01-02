import { registration } from "./registration";
// vitecompat.ts (the Vite behaviours the builders reproduce) and prod.ts over test/fixtures/vite-app, which uses every
// one of them.

import { afterAll, describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { pruneVendorPrefixes } from "../css-prefixes";
import { generate, tailwindProblem } from "../tailwind";
import { packageDir } from "../runtime-path";
import {
  GLOB_TRIPWIRE,
  SFC_FS,
  appDefines,
  assetKey,
  expandGlobs,
  frameworkDep,
  inlineCssImports,
  htmlPreludeModule,
  rebaseCssUrls,
  liftIndexHtml,
  rewriteWorkerUrls,
  scriptAsset,
  stubSharedWorkerUrls,
  svgAsSfc,
  svgDefaultOf,
  tagModuleNamespaces,
  takeDefineArgs,
  transformSource,
  workerConstructorModule,
  type ScriptKind,
} from "../vitecompat";
import { createContext, runInContext } from "node:vm";
import { collectAssets } from "../cli/assets";
import { buildApp } from "../cli/build-app";
import { readPayload } from "../cli/payload";
import { KIND } from "../cli/skpk";
import { resolveCompiler } from "../effects/redslangc";
import { createRuntime } from "../../runtime/test/runtime-harness";

const HERE = dirname(fileURLToPath(import.meta.url));
const PKG_DIR = resolve(HERE, "..");
const FIXTURE = join(HERE, "fixtures", "vite-app");
const TRIPLE_SLANG = readFileSync(join(HERE, "fixtures", "gpu-shader", "triple.slang"), "utf8");
const shaderCompiler = (await resolveCompiler().catch(() => null))?.path ?? null;

const tmpDirs: string[] = [];
afterAll(() => {
  for (const dir of tmpDirs) rmSync(dir, { recursive: true, force: true });
});
function scratch(files: Record<string, string>): string {
  const root = mkdtempSync(join(tmpdir(), "sk-vitecompat-"));
  tmpDirs.push(root);
  for (const [rel, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, rel)), { recursive: true });
    writeFileSync(join(root, rel), text);
  }
  return root;
}

describe("define", () => {
  test("a string is an expression and anything else is serialized, as Vite's define", () => {
    const { defines, errors } = appDefines(
      { __A__: '"v1"', __B__: "true", __C__: { branch: "sk", n: 2 }, __D__: 3, "process.env.X": "null" },
      [],
    );
    expect(errors).toEqual([]);
    expect(defines).toEqual({
      __A__: '"v1"',
      __B__: "true",
      __C__: '{"branch":"sk","n":2}',
      __D__: "3",
      "process.env.X": "null",
    });
  });

  test("--define wins over the file; Bun-unsafe values and builder-owned keys are refused", () => {
    const ok = appDefines({ __A__: '"file"' }, ['__A__="cli"', "__E__=window.foo"]);
    expect(ok.defines).toEqual({ __A__: '"cli"', __E__: "window.foo" });
    const bad = appDefines({ "import.meta.env": "{}", "a b": "1" }, ["NOVALUE", "__X__=1 + 1"]);
    expect(bad.errors).toHaveLength(4);
  });

  test("takeDefineArgs pulls both spellings out of an argv and leaves the positionals", () => {
    expect(takeDefineArgs(["a.ts", "--define", "K=1", "out.js", '--define=J="x=y"'])).toEqual({
      defines: ["K=1", 'J="x=y"'],
      rest: ["a.ts", "out.js"],
    });
  });
});

describe("compiler-sfc's file system", () => {
  test("fileExists answers for files only — a directory named like the import must not win", () => {
    const root = scratch({ "types/index.ts": "export {}", "types.ts": "export type A = 1" });
    expect(SFC_FS.fileExists(join(root, "types"))).toBe(false);
    expect(SFC_FS.fileExists(join(root, "types.ts"))).toBe(true);
    expect(SFC_FS.readFile(join(root, "missing.ts"))).toBeUndefined();
  });
});

describe("asset URLs", () => {
  test("inside the document root the key is the root-relative path; outside, a content-addressed one", () => {
    const root = resolve("/app");
    expect(assetKey(join(root, "src/assets/a b.png"), root)).toEqual({
      key: "src/assets/a b.png",
      url: "/src/assets/a%20b.png",
    });
    const outside = assetKey(resolve("/elsewhere/node_modules/x/logo.svg"), root);
    expect(outside.key).toMatch(/^_vn\/fs\/[0-9a-f]{1,8}\/logo\.svg$/);
  });
});

describe("import.meta.glob", () => {
  const root = scratch({
    "src/main.ts": "",
    "src/kinds/a.ts": "",
    "src/kinds/b.ts": "",
    "src/kinds/deep/c.ts": "",
    "src/node_modules/m/x.ts": "",
    "src/other.vue": "",
  });
  const ctx = { file: join(root, "src/main.ts"), docRoot: root };

  test("eager with a named import becomes hoisted static imports, keyed and sorted as Vite keys them", () => {
    const r = expandGlobs(`const k = import.meta.glob("./kinds/*.ts", { eager: true, import: "name" });`, ctx)!;
    expect(r.count).toBe(1);
    expect(r.files).toBe(2);
    expect(r.code).toMatch(/^import \{ name as __sk_glob_0_0 \} from ".*\/src\/kinds\/a\.ts";/);
    expect(r.code).toContain(`({ "./kinds/a.ts": __sk_glob_0_0, "./kinds/b.ts": __sk_glob_0_1 })`);
  });

  test("lazy entries are dynamic imports; negative patterns, ** and the importer itself", () => {
    const r = expandGlobs(`import.meta.glob(["./**/*.ts", "!./kinds/b.ts"])`, ctx)!;
    expect(r.code).toContain(`"./kinds/a.ts": () => import(`);
    expect(r.code).toContain(`"./kinds/deep/c.ts": () => import(`);
    expect(r.code).not.toContain("kinds/b.ts");
    expect(r.code).not.toContain("main.ts"); // the importer never matches itself
    expect(r.code).not.toContain("node_modules"); // skipped unless named
  });

  test("root patterns key from the document root; query and the deprecated `as`", () => {
    const r = expandGlobs(`import.meta.glob("/src/*.vue", { query: "?raw", import: "default" })`, ctx)!;
    expect(r.code).toContain(`"/src/other.vue": () => import(`);
    expect(r.code).toContain(`other.vue?raw").then((m) => m["default"])`);
    const as = expandGlobs(`import.meta.glob("./kinds/a.ts", { as: "url", eager: true })`, ctx)!;
    expect(as.code).toMatch(/import \{ default as __sk_glob_0_0 \} from ".*a\.ts\?url"/);
  });

  test("what Vite refuses is refused with the file and line", () => {
    expect(() => expandGlobs(`\nimport.meta.glob("./x/*.ts", { eagr: true })`, ctx)).toThrow(/main\.ts:2:/);
    expect(() => expandGlobs(`import.meta.glob("@/kinds/*.ts")`, ctx)).toThrow();
    expect(() => expandGlobs(`import.meta.glob(pattern)`, ctx)).toThrow();
    expect(expandGlobs(`type G = typeof import.meta.glob;`, ctx)).toBeNull();
  });
});

describe("workers and svg", () => {
  test("new Worker(new URL(…)): the URL becomes the bundle's, the options stay, a literal type picks the kind", () => {
    const seen: { spec: string; module: boolean }[] = [];
    const url = (spec: string, module: () => boolean) => (
      seen.push({ spec, module: module() }),
      JSON.stringify(`/${spec}`)
    );
    const r = rewriteWorkerUrls(
      [
        `const a = new Worker(new URL("./a.ts", import.meta.url));`,
        `const b = new Worker(new URL("./b.ts", import.meta.url).href, { type: "module", name: "b" });`,
        `const c = new Worker(new URL('./c.js', import.meta.url), { name: \`c\`, type: 'classic' });`,
        `const d = new Worker(new URL("./d.ts", import.meta.url), { type: "module", name });`,
        `const e = new Worker("/e.js");`,
        `const f = new Worker(new URL("./f.ts", import.meta.url) /* the worker, */, { type: "module" });`,
        `const g = new Worker(new URL("./g.ts", import.meta.url), // options`,
        `  { name: kind === "module" ? "a" : "b", "type": \`module\` } as WorkerOptions,`,
        `);`,
        `const h = new Worker(new URL("./h.ts", import.meta.url), { name: 'type: "module"' });`,
        `const i = new Worker<Map<string, Ask>, Reply>(new URL("./i.ts", import.meta.url), { type: "module" });`,
        `const j = new Worker<({ id: number }), (r: Reply) => void>(new URL("./j.ts", import.meta.url), { type: "module" });`,
        `const k = "new Worker<T>(new URL('./k.ts', import.meta.url))";`,
        `// new Worker(new URL("./l.ts", import.meta.url))`,
      ].join("\n"),
      "src/a.ts",
      url,
    )!;
    expect(r.count).toBe(9);
    expect(seen).toEqual([
      { spec: "./a.ts", module: false },
      { spec: "./b.ts", module: true },
      { spec: "./c.js", module: false },
      { spec: "./d.ts", module: true },
      { spec: "./f.ts", module: true },
      { spec: "./g.ts", module: true },
      { spec: "./h.ts", module: false },
      { spec: "./i.ts", module: true },
      { spec: "./j.ts", module: true },
    ]);
    expect(r.code).toContain(`"new Worker<T>(new URL('./k.ts', import.meta.url))"`);
    expect(r.code).toContain(`new Worker<Map<string, Ask>, Reply>("/./i.ts", { type: "module" })`);
    expect(r.code).toContain(`new Worker("/./b.ts", { type: "module", name: "b" })`);
    expect(r.code).toContain(`new Worker("/e.js")`);
    expect(rewriteWorkerUrls(`new Worker(new URL("./a.ts", import.meta.url))`, "src/a.ts", () => null)).toBeNull();
  });

  test("options the build cannot read fail with the file and line, as Vite's do", () => {
    const opts = (o: string) => () =>
      rewriteWorkerUrls(`\nnew Worker(new URL("./w.ts", import.meta.url), ${o});`, "src/a.ts", (_spec, module) =>
        module() ? '"/m.js"' : '"/w.js"',
      );
    expect(opts("options")).toThrow(/src\/a\.ts:2:/);
    expect(opts("{ ...options }")).toThrow(/src\/a\.ts:2:/);
    expect(opts("{ type: kind }")).toThrow(/src\/a\.ts:2:/);
    expect(opts('{ type: "classic" === kind ? "module" : "classic" }')).toThrow(/src\/a\.ts:2:/);
    expect(opts('{ [key]: "module" }')).toThrow(/src\/a\.ts:2:/);
    expect(opts('{ type: "shared" }')).toThrow(/src\/a\.ts:2:/);
  });

  test("a worker the build leaves to its URL keeps options the build cannot read", () => {
    const code = `new Worker(new URL("/w.js", import.meta.url), options);`;
    expect(rewriteWorkerUrls(code, "src/a.ts", () => null)).toBeNull();
  });

  test("new SharedWorker(new URL(…)) constructs a class that throws a named error", () => {
    const r = stubSharedWorkerUrls(`const w = new SharedWorker(new URL("./w.ts", import.meta.url));`, "src/a.ts")!;
    expect(r.count).toBe(1);
    expect(r.code).toContain("NotSupportedError");
    expect(stubSharedWorkerUrls(`new Worker(new URL("./w.ts", import.meta.url))`, "src/a.ts")).toBeNull();
    const typed = `new SharedWorker<(a: Ask) => void>(new URL("./w.ts", import.meta.url));`;
    expect(stubSharedWorkerUrls(typed, "src/a.ts")!.count).toBe(1);
    const quoted = `const s = "new SharedWorker<T>(new URL('./w.ts', import.meta.url))";`;
    expect(stubSharedWorkerUrls(quoted, "src/a.ts")).toBeNull();
  });

  test("a bare .svg is a component exactly when the app uses vite-svg-loader", () => {
    expect(svgDefaultOf({ devDependencies: { "vite-svg-loader": "^5" } })).toBe("component");
    expect(svgDefaultOf({ dependencies: {} })).toBe("url");
    expect(svgDefaultOf(null)).toBe("url");
    const sfc = svgAsSfc(`<?xml version="1.0"?><!-- c --><svg><style>.a{}</style><rect/></svg>`);
    expect(sfc).toBe(`<template><svg><component is="style">.a{}</component><rect/></svg></template>`);
  });
});

describe("module namespaces", () => {
  const MINIFIED =
    "var p=Object.defineProperty;var s=(o)=>o;function x(o,t){this[o]=s.bind(null,t)}" +
    "var n=(o,t)=>{for(var e in t)p(o,e,{get:t[e],enumerable:!0,configurable:!0,set:x.bind(t,e)})};" +
    'var c={};n(c,{default:()=>u});var u={name:"B"};globalThis.__nsUnit=c;';

  test("Bun's __export helper gives every namespace the Module tag and a null prototype", () => {
    const r = tagModuleNamespaces(MINIFIED);
    expect(r.count).toBe(1);
    new Function(r.code)();
    const ns = (globalThis as any).__nsUnit;
    expect(ns[Symbol.toStringTag]).toBe("Module");
    expect(Object.getPrototypeOf(ns)).toBe(null);
    expect(ns.default.name).toBe("B");
    const plain =
      "var __export = (target, all) => {\n  for (var name in all)\n    __defProp(target, name, {\n" +
      "      get: all[name],\n      enumerable: true,\n      configurable: true,\n      set: __exportSetter.bind(all, name)\n    });\n};";
    expect(tagModuleNamespaces(plain).count).toBe(1);
  });

  test("a helper in a shape it does not know fails the build; a bundle with none passes", () => {
    const changed = MINIFIED.replace("for(var e in t)", "for(const e of Object.keys(t))");
    expect(() => tagModuleNamespaces(changed)).toThrow();
    expect(tagModuleNamespaces("console.log(1)")).toEqual({ code: "console.log(1)", count: 0 });
  });
});

describe("CSS @import inlining", () => {
  test("relative, rooted and nested imports inline; a media list wraps; a cycle stops; remote stays", () => {
    const root = scratch({
      "a.css": `@import "./b.css" screen;\n@import "/c.css";\n@import url("https://x.invalid/r.css");\n.a{}`,
      "b.css": `@import "./a.css";\n.b{}`,
      "c.css": `.c{}`,
    });
    const warned: string[] = [];
    const css = inlineCssImports(readFileSync(join(root, "a.css"), "utf8"), join(root, "a.css"), root, (m) =>
      warned.push(m),
    );
    expect(css).toContain("@media screen {\n\n.b{}\n}");
    expect(css).toContain(".c{}");
    expect(css).toContain(`@import url("https://x.invalid/r.css");`);
    expect(css.match(/\.a\{\}/g)?.length).toBe(1);
    expect(warned).toEqual([]);
    inlineCssImports(`@import "./nope.css";`, join(root, "a.css"), root, (m) => warned.push(m));
    expect(warned).toHaveLength(1);
  });

  test("imports preserve independent layer and condition scopes", () => {
    const root = scratch({ "b.css": ".b{}" });
    const css = inlineCssImports(
      '@import "./b.css" /*a*/layer(a.b) /*b*/supports(/*c*/display/*d*/: grid) screen; @import "./b.css" layer; @import "./b.css" layer(c);',
      join(root, "a.css"),
      root,
      () => {},
    );
    expect(css.replace(/\s+/g, " ")).toBe(
      "@layer a.b { @supports (display : grid) { @media screen { .b{} } } } @layer { .b{} } @layer c { .b{} }",
    );
  });

  test("a sheet's relative url()s are rebased against its own file, an imported sheet's against its own", () => {
    const root = scratch({
      "packages/assets/fonts/fonts.css": [
        `@font-face { font-family: Lato; src: url('./Lato/Lato-Bold.ttf') format('truetype'); }`,
        `@font-face { font-family: Tengwar; src: url(AlcarinTengwar/a.woff2?v=2#x); }`,
        `.k { background: url("../img/k.png"), url(data:image/png;base64,AA==), url(/rooted.png), url(#f), url(var(--u)); }`,
        `@import url("./more.css");`,
      ].join("\n"),
      "packages/assets/fonts/more.css": `.m { background: url(./m.png) }`,
    });
    const from = join(root, "packages/assets/fonts/fonts.css");
    const css = inlineCssImports(readFileSync(from, "utf8"), from, root, () => {});
    expect(css).toContain(`url('/packages/assets/fonts/Lato/Lato-Bold.ttf') format('truetype')`);
    expect(css).toContain(`url("/packages/assets/fonts/AlcarinTengwar/a.woff2?v=2#x")`);
    expect(css).toContain(`url("/packages/assets/img/k.png")`);
    expect(css).toContain(`url(data:image/png;base64,AA==), url(/rooted.png), url(#f), url(var(--u))`);
    expect(css).toContain(`.m { background: url("/packages/assets/fonts/m.png") }`);
    const out = rebaseCssUrls(`a{b:url(../up.png)}`, join(root, "x.css"), root);
    expect(out).toMatch(/^a\{b:url\("file:\/\/\/.*\/up\.png"\)\}$/);
  });

  test("an escaped quote in a selector does not hide a later font URL", () => {
    const root = scratch({ "src/text.woff2": "font bytes" });
    const from = join(root, "src/main.css");
    for (const quote of ['"', "'"]) {
      const css = `.foo\\${quote}bar {} @font-face { src: url(${quote}./text.woff2${quote}) }`;
      const assets = new Map<string, string>();
      expect(rebaseCssUrls(css, from, root, assets)).toBe(css.replace("./text", "/src/text"));
      expect([...assets]).toEqual([["src/text.woff2", join(root, "src/text.woff2")]]);
    }
  });

  test("CSS assets are collected through nested imports; comments, strings and remote URLs are not files", () => {
    const base = scratch({
      "app/main.css": [
        `@import "./styles/fonts.css";`,
        `.image { background: url(./icon%20one.png?v=2#preview), url(/root.png); }`,
        `/* url(./ignored.png) */ .literal { content: "url(./ignored.png)"; }`,
        `.remote { background: url(https://example.invalid/image.png), url(data:image/png;base64,AA==), url(#filter), url(var(--image)); }`,
      ].join("\n"),
      "app/styles/fonts.css": `@font-face { font-family: Pack; src: url('../../shared/font.woff2?v=3#face'); }`,
      "app/icon one.png": "image bytes",
      "app/root.png": "root image",
      "app/ignored.png": "must not be collected",
      "shared/font.woff2": "font bytes",
    });
    const root = join(base, "app");
    const from = join(root, "main.css");
    const assets = new Map<string, string>();
    const css = inlineCssImports(readFileSync(from, "utf8"), from, root, () => {}, undefined, assets);
    const outside = assetKey(join(base, "shared/font.woff2"), root);
    expect([...assets.keys()].sort()).toEqual([outside.key, "icon one.png", "root.png"].sort());
    expect(assets.get(outside.key)).toBe(join(base, "shared/font.woff2"));
    expect(css).toContain(`url('${outside.url}?v=3#face')`);
    expect(css).toContain(`url("/icon%20one.png?v=2#preview")`);
    expect(css).toContain(`/* url(./ignored.png) */ .literal { content: "url(./ignored.png)"; }`);
    expect(css).toContain("url(https://example.invalid/image.png)");
    expect(css).toContain("url(data:image/png;base64,AA==), url(#filter), url(var(--image))");
  });
});

describe("packaged CSS fonts", () => {
  test("sk build packs actual TTF and WOFF2 bytes referenced only by @font-face", async () => {
    const target = resolve(PKG_DIR, "../test/fixtures/fonts");
    const out = mkdtempSync(join(tmpdir(), "sk-css-font-payload-"));
    tmpDirs.push(out);
    const result = await buildApp({ target, out, payloadOnly: true, log: () => {} });
    const payload = readPayload(readFileSync(result.skpk));
    for (const name of ["src/fonts/PressStart2P-Regular.ttf", "src/fonts/AlcarinTengwarVF.woff2"]) {
      const entry = payload.find(KIND.ASSET, name);
      expect(entry).toBeDefined();
      expect(Buffer.from(payload.bytes(entry!))).toEqual(readFileSync(join(target, name)));
    }
  }, 30_000);
});

describe("index.html", () => {
  test("lifted SVG definitions become queryable native nodes with case, namespaces and literal text intact", () => {
    const values = "1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 1 0";
    const filters = Array.from(
      { length: 6 },
      (_, index) => `<filter id="filter-${index}"><feColorMatrix type="matrix" values="${values}" /></filter>`,
    ).join("");
    const root = scratch({
      "index.html": `<body><svg style="display:none" viewBox="0 0 10 10" xmlns:xlink="http://www.w3.org/1999/xlink"><defs>${filters}</defs><use xlink:href="#shape" xml:lang="ru"/><title>A &amp; B {{literal}}</title></svg><div id="app"></div></body>`,
    });
    const lifted = liftIndexHtml(join(root, "index.html"), root);
    const rt = createRuntime();
    const document = rt.global.document as unknown as Document;
    const source = htmlPreludeModule(lifted, import.meta.dir).replace(/^import "@skathi-native\/runtime";\s*/m, "");
    new Function("document", source)(document);
    const all = (node: Node): Element[] =>
      Array.from(node.childNodes).flatMap((child) => (child.nodeType === 1 ? [child as Element, ...all(child)] : []));
    const nodes = all(document.body);
    const svg = nodes.find((node) => node.localName === "svg")!;
    expect(svg.namespaceURI).toBe("http://www.w3.org/2000/svg");
    expect(svg.getAttribute("viewBox")).toBe("0 0 10 10");
    expect(nodes.filter((node) => node.localName === "filter")).toHaveLength(6);
    const primitives = nodes.filter((node) => node.localName === "feColorMatrix");
    expect(primitives).toHaveLength(6);
    expect(
      primitives.every((node) => node.namespaceURI === svg.namespaceURI && node.getAttribute("values") === values),
    ).toBe(true);
    expect(rt.host.props.filter((prop) => prop.key === "values")).toHaveLength(6);
    const use = nodes.find((node) => node.localName === "use")!;
    expect(use.getAttributeNS("http://www.w3.org/1999/xlink", "href")).toBe("#shape");
    expect(use.getAttributeNS("http://www.w3.org/XML/1998/namespace", "lang")).toBe("ru");
    expect(nodes.find((node) => node.localName === "title")!.textContent).toBe("A & B {{literal}}");
  });
  test("app classes and attributes stay separate from html/body theme classes", () => {
    const root = scratch({
      "index.html": `<html lang="ja" class="dark"><body class="body-theme"><main id="app" class="app-layout" vaul-drawer-wrapper style="height:100%"></main></body></html>`,
    });
    const lifted = liftIndexHtml(join(root, "index.html"), root);
    expect(lifted.rootClasses).toEqual(["dark", "body-theme"]);
    expect(lifted.rootAttrs).toEqual({ lang: "ja" });
    expect(lifted.mountElement).toEqual({
      tag: "main",
      attrs: {
        id: "app",
        class: "app-layout",
        "vaul-drawer-wrapper": "",
        style: "height:100%",
      },
    });
  });
  test("head and body CSS, the classic script, the mount element's attributes, and what is not carried", () => {
    const lifted = liftIndexHtml(join(FIXTURE, "index.html"), FIXTURE);
    expect(lifted.headCss.map((p) => p.text.trim().split("\n")[0])).toEqual([
      ".from-head { color: red; }",
      `@import "./src/styles/tokens.css";`,
    ]);
    expect(lifted.bodyCss).toEqual([]);
    expect(lifted.scripts.map((s) => s.text.trim())).toEqual([`window.__fixTheme = "dark";`]);
    expect(lifted.rootClasses).toEqual(["body-cls"]);
    expect(lifted.rootAttrs).toEqual({ lang: "en" });
    expect(lifted.mountElement).toEqual({ tag: "div", attrs: { id: "app", "data-wrapper": "" } });
    expect(lifted.advisories.join("\n")).toContain("https://example.invalid/remote.css");
    expect(lifted.svgDefinitions).toEqual(['<svg width="0" height="0"><filter id="f"></filter></svg>']);
    expect(lifted.advisories.join("\n")).not.toContain("<svg>");
  });
});

describe("framework packages", () => {
  test("both builders use the app's installed copy and have none to fall back to", () => {
    const root = scratch({
      "app/node_modules/pinia/package.json": JSON.stringify({ name: "pinia", version: "3.0.4" }),
      "app/node_modules/pinia/index.js": "",
    });
    const own = frameworkDep("pinia", () => join(root, "app/node_modules/pinia/index.js"));
    expect(own).toEqual({ path: join(root, "app/node_modules/pinia/index.js"), version: "3.0.4" });
    const missing = frameworkDep("pinia", () => {
      throw new Error("not installed");
    });
    expect(missing).toBeNull();
  });
});

describe("Tailwind runs in the config's directory", () => {
  test("a relative content glob scans the app, not the builder's cwd, and cwd is restored", async () => {
    const root = scratch({
      "tailwind.config.ts": `export default { content: ["./src/**/*.vue"], corePlugins: { preflight: false } };`,
      "src/A.vue": `<template><div class="pt-7 text-center"></div></template>`,
    });
    mkdirSync(join(root, "node_modules"));
    symlinkSync(packageDir("tailwindcss", import.meta.dir)!, join(root, "node_modules/tailwindcss"), "junction");
    const before = process.cwd();
    const [a, b] = await Promise.all([
      generate(join(root, "tailwind.config.ts")),
      generate(join(root, "tailwind.config.ts")),
    ]);
    expect(process.cwd()).toBe(before);
    for (const css of [a, b]) {
      expect(css).toContain(".pt-7");
      expect(css).toContain(".text-center");
    }
    expect(tailwindProblem(join(root, "tailwind.config.ts"))).toBeNull();
  });

  test("production preserves the Tailwind 3 PostCSS sheet byte for byte", async () => {
    const root = scratch({
      "tailwind.config.js": 'module.exports={content:["./src/**/*.ts"],corePlugins:{preflight:false}}',
      "src/main.ts": 'console.log("pt-7 text-center");',
    });
    mkdirSync(join(root, "node_modules"));
    symlinkSync(packageDir("tailwindcss", import.meta.dir)!, join(root, "node_modules/tailwindcss"), "junction");
    const file = join(root, "dist/app.prod.js");
    const prod = Bun.spawnSync([process.execPath, "prod.ts", join(root, "src/main.ts"), file], { cwd: PKG_DIR });
    expect(prod.exitCode, prod.stderr.toString()).toBe(0);
    const sheet = readFileSync(file, "utf8").match(/__SK_CSS__.*?\.push\((.*)\);/);
    const expected = await generate(join(root, "tailwind.config.js"));
    expect(JSON.parse(sheet![1]!)).toEqual(pruneVendorPrefixes(expected));
  }, 30000);

  test("a missing Tailwind package or a v4 install without an integration is diagnosed", () => {
    const missing = scratch({ "tailwind.config.js": "module.exports = {};" });
    expect(tailwindProblem(join(missing, "tailwind.config.js"))).not.toBeNull();
    const v4 = scratch({
      "tailwind.config.js": "module.exports = {};",
      "node_modules/tailwindcss/package.json": JSON.stringify({ name: "tailwindcss", version: "4.1.0" }),
    });
    expect(tailwindProblem(join(v4, "tailwind.config.js"))).not.toBeNull();
  });
});

describe("publicDir", () => {
  test("public/x is packaged as x; an undeclared public/ is a warning", () => {
    const withIt = collectAssets(FIXTURE, ["assets"], false, "public");
    expect(withIt.files.map((f) => f.key)).toEqual(["robots.txt"]);
    const without = collectAssets(FIXTURE, ["assets"], false, null);
    expect(without.files).toEqual([]);
    expect(without.warnings).toHaveLength(1);
  });
});

describe("prod.ts over test/fixtures/vite-app", () => {
  const out = mkdtempSync(join(tmpdir(), "sk-viteapp-"));
  tmpDirs.push(out);
  const proc = Bun.spawnSync(["bun", "prod.ts", join(FIXTURE, "src/main.ts"), join(out, "app.prod.js")], {
    cwd: PKG_DIR,
  });
  const log = proc.stdout.toString() + proc.stderr.toString();
  const body = proc.exitCode === 0 ? readFileSync(join(out, "app.prod.js"), "utf8") : "";
  const has = (s: string) => body.includes(s);

  test("builds", () => {
    if (proc.exitCode !== 0) throw new Error(log);
    expect(body.length).toBeGreaterThan(0);
  });

  test("?raw, asset URLs, ?url, .svg as a component, and assets.json lists what to pack", () => {
    expect(has("hello from a ?raw import")).toBe(true);
    expect(has(`"/src/assets/logo.png"`)).toBe(true);
    expect(has(`"/src/assets/icon.svg"`)).toBe(true);
    expect(log).toContain(".svg as a component: 1");
    const assets = (
      JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { key: string; path: string }[]
    ).filter((a) => !a.key.startsWith("_vn/fs/"));
    expect(assets.map((a) => a.key)).toEqual(["src/assets/icon.svg", "src/assets/logo.png"]);
    expect(resolve(assets[1]!.path)).toBe(join(FIXTURE, "src/assets/logo.png"));
  });

  test("import.meta.glob in a .ts and in an SFC's <script>, and no survivor", () => {
    expect(log).toContain("import.meta.glob calls expanded: 3");
    expect(has("kind-a")).toBe(true);
    expect(has(GLOB_TRIPWIRE)).toBe(false);
  });

  test('?worker and new Worker(new URL(…), { type: "module" }) start one module worker bundle; wasm is a named failure', () => {
    const { key, url } = scriptAsset(join(FIXTURE, "src/work.ts"), FIXTURE, "module-worker");
    expect(has(JSON.stringify(url))).toBe(true);
    const scripts = JSON.parse(readFileSync(join(out, "scripts.json"), "utf8")) as { key: string }[];
    expect(scripts.map((s) => s.key)).toEqual([key]);
    expect(has("sk-unsupported:wasm/packages/cli/test/fixtures/vite-app/src/mod.wasm")).toBe(true);
  });

  test("sk.config.json define, including an import.meta.env key", () => {
    expect(/branch:"sk"/.test(body)).toBe(true);
    expect(/greeting:"hi"/.test(body)).toBe(true);
    expect(has("__FIX_BUILD__")).toBe(false);
    expect(has("__FIX_FLAG__")).toBe(false);
  });

  test("index.html: its CSS ahead of the bundle's, the classic script and the root attributes", () => {
    const head = body.indexOf(".from-head");
    const tokens = body.indexOf(".tokens"); // global.css's own @import, inlined
    const global = body.indexOf(".global {");
    const sfc = body.indexOf(".app-root[data-v-");
    expect(head).toBeGreaterThan(-1);
    expect(head < tokens && tokens < global && global < sfc).toBe(true);
    expect(has("__fixTheme")).toBe(true);
    expect(/setAttribute\("data-wrapper",\s*""\)/.test(body)).toBe(true);
  });

  test("an SFC <style>: @import inlined and scoped, @apply expanded, Tailwind's relative content glob found", () => {
    expect(/\.imported-into-scoped\[data-v-[0-9a-f]+\]/.test(body)).toBe(true);
    expect(/\.app-root\[data-v-[0-9a-f]+\] \{ margin-top: 0\.5rem;/.test(body)).toBe(true);
    expect(/\.p-4 \{\\n\s+padding: 1rem/.test(body)).toBe(true);
    const v = /color: var\(--(v?[0-9a-f]{8})\)/.exec(body)?.[1];
    expect(v).toBeTruthy();
    expect(has(`${v}:`)).toBe(true);
  });

  test("template comments are dropped, so a comment before the root keeps it the single root", () => {
    // Kept, the comment made App.vue's root a Fragment, which the prod runtime
    // does not see through: no fallthrough attrs, no parent scope id.
    expect(has("A root comment, which a production build drops")).toBe(false);
    expect(has(".app-root[data-v-")).toBe(true);
  });

  test("a define the builder cannot express fails the build with a sentence", () => {
    const bad = Bun.spawnSync(
      ["bun", "prod.ts", join(FIXTURE, "src/main.ts"), join(out, "bad.js"), "--define", "__X__=1 + 1"],
      { cwd: PKG_DIR },
    );
    expect(bad.exitCode).toBe(1);
  });
});

describe("build.ts (dev) over test/fixtures/vite-dev-app", () => {
  const dist = mkdtempSync(join(tmpdir(), "sk-vitedev-"));
  tmpDirs.push(dist);
  const proc = Bun.spawnSync(["bun", "build.ts", join(HERE, "fixtures/vite-dev-app/src/main.ts"), dist], {
    cwd: PKG_DIR,
  });
  const mod = (rel: string) =>
    readFileSync(join(dist, "modules", `packages__cli__test__fixtures__vite-dev-app__src__${rel}.js`), "utf8");

  test("the app's define and an SFC <style> through @import, Tailwind and the scoped transform", () => {
    if (proc.exitCode !== 0) throw new Error(proc.stdout.toString() + proc.stderr.toString());
    expect(mod("main.ts").includes("__devFix = { on: true }.on")).toBe(true);
    const app = mod("App.vue");
    expect(/\.dev-part\[data-v-[0-9a-f]+\] \{ color: teal;/.test(app)).toBe(true);
    expect(/\.dev-root\[data-v-[0-9a-f]+\] \{ margin-bottom: 1rem;/.test(app)).toBe(true);
  });

  test("an import.meta.glob it cannot expand fails the build with a sentence, not at eval", () => {
    const root = mkdtempSync(join(HERE, "fixtures", "glob-mention-"));
    tmpDirs.push(root);
    mkdirSync(join(root, "src"), { recursive: true });
    writeFileSync(join(root, "src/main.ts"), "const glob = import.meta.glob;\nconsole.log(glob);\n");
    const glob = Bun.spawnSync(["bun", "build.ts", join(root, "src/main.ts"), join(dist, "glob")], { cwd: PKG_DIR });
    expect(glob.exitCode).not.toBe(0);
  });
});

describe("build.ts (dev) over test/fixtures/vite-app", () => {
  const dist = mkdtempSync(join(tmpdir(), "sk-viteapp-dev-"));
  tmpDirs.push(dist);
  const proc = Bun.spawnSync(["bun", "build.ts", join(FIXTURE, "src/main.ts"), dist], { cwd: PKG_DIR });
  const log = proc.stdout.toString() + proc.stderr.toString();
  const main =
    proc.exitCode === 0
      ? readFileSync(join(dist, "modules", "packages__cli__test__fixtures__vite-app__src__main.ts.js"), "utf8")
      : "";
  const has = (s: string) => !!main && registration(main)[1].includes(s);

  test("builds, with every import resolved", () => {
    if (proc.exitCode !== 0) throw new Error(log);
    expect(log).not.toContain("resolves to no built module");
    expect(log).not.toContain("cannot resolve");
  });

  test("?raw, asset URLs, ?url and .svg as a component", () => {
    expect(has("hello from a ?raw import")).toBe(true);
    expect(has(`"/src/assets/logo.png"`)).toBe(true);
    expect(has(`"/src/assets/icon.svg"`)).toBe(true);
    expect(log).toContain(".svg as a component: 1");
  });

  test("an .svg component compiled inside an SFC's build leaves that SFC's <style> alone", () => {
    const root = mkdtempSync(join(HERE, "fixtures", "svg-sfc-"));
    tmpDirs.push(root);
    mkdirSync(join(root, "src"), { recursive: true });
    writeFileSync(
      join(root, "package.json"),
      JSON.stringify({ private: true, devDependencies: { "vite-svg-loader": "*" } }),
    );
    writeFileSync(join(root, "src/i.svg"), '<svg viewBox="0 0 1 1"><path d="M0 0h1"/></svg>');
    writeFileSync(
      join(root, "src/App.vue"),
      '<script setup>\nimport Icon from "./i.svg";\n</script>\n<template><Icon class="mark" /></template>\n<style>\n.mark { color: red; }\n</style>\n',
    );
    writeFileSync(join(root, "src/main.ts"), 'import App from "./App.vue";\nexport default App;\n');
    const out = join(dist, "svg-sfc");
    const p = Bun.spawnSync(["bun", "build.ts", join(root, "src/main.ts"), out], { cwd: PKG_DIR });
    if (p.exitCode !== 0) throw new Error(p.stdout.toString() + p.stderr.toString());
    const name = "packages/cli/test/fixtures/" + root.split(/[\\/]/).pop() + "/src/App.vue";
    const app = readFileSync(join(out, "modules", name.split("/").join("__") + ".js"), "utf8");
    expect(registration(app)[1]).toContain('d: "M0 0h1"');
    expect(/__SK__\.setCss\([^)]*\.mark \{/.test(app)).toBe(true);
  });

  test("workers are bundled and served as prod packs them; wasm is the named failure prod gives", () => {
    const { key } = scriptAsset(join(FIXTURE, "src/work.ts"), FIXTURE, "module-worker");
    const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as {
      assetFiles: Record<string, string>;
    };
    expect(readFileSync(manifest.assetFiles[key]!, "utf8")).toContain("self.onmessage");
    expect(has("sk-unsupported:wasm/packages/cli/test/fixtures/vite-app/src/mod.wasm")).toBe(true);
  });
});

describe("audio worklet modules", () => {
  const WORKLET_APP = {
    "sk.config.json": "{}",
    "src/main.ts": [
      'import meterUrl from "./meter.worklet.ts?worklet";',
      "declare const ctx: { audioWorklet: { addModule(url: unknown): Promise<void> } };",
      "ctx.audioWorklet.addModule(meterUrl);",
      'ctx.audioWorklet.addModule(new URL("./gate.worklet.ts", import.meta.url));',
      "",
    ].join("\n"),
    "src/meter.worklet.ts":
      'import { scale } from "./dsp";\n' +
      'registerProcessor("meter", class extends AudioWorkletProcessor { level: number = scale(2); });\n',
    "src/gate.worklet.ts":
      'import { scale } from "./dsp";\n' +
      'registerProcessor("gate", class extends AudioWorkletProcessor { level: number = scale(3); });\n',
    "src/dsp.ts": "export const scale = (n: number): number => n * 21;\n",
  };

  /** Evaluates a built module the way the worklet scope does: a classic script in a function, with the scope's names. */
  function register(script: string): Record<string, number> {
    const levels: Record<string, number> = {};
    new Function("registerProcessor", "AudioWorkletProcessor", script)(
      (name: string, processor: new () => { level: number }) => (levels[name] = new processor().level),
      class {},
    );
    return levels;
  }

  test("only the argument of addModule() is rewritten; another script URL stays as written", () => {
    const options = { docRoot: PKG_DIR, wsRoot: PKG_DIR, notes: new Map<string, number>() };
    const other = 'const u = new URL("./plain.ts", import.meta.url);';
    expect(transformSource(other, join(PKG_DIR, "a.ts"), options)).toBeNull();
    const code = transformSource(
      other + '\nctx.audioWorklet.addModule(new URL("./w.ts", import.meta.url).href);',
      join(PKG_DIR, "a.ts"),
      options,
    );
    expect(code).toContain(other);
    expect(code).not.toContain('new URL("./w.ts"');
    expect(code).toContain("w.ts?worklet");
  });

  test("prod.ts builds each module into one classic script with its imports inlined, and lists it as an asset", () => {
    const root = scratch(WORKLET_APP);
    const out = join(root, "out");
    const proc = Bun.spawnSync(["bun", "prod.ts", join(root, "src/main.ts"), join(out, "app.prod.js")], {
      cwd: PKG_DIR,
    });
    if (proc.exitCode !== 0) throw new Error(proc.stdout.toString() + proc.stderr.toString());
    const assets = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { key: string; path: string }[];
    const body = readFileSync(join(out, "app.prod.js"), "utf8");
    const levels: Record<string, number> = {};
    for (const asset of assets) {
      expect(body).toContain(`"/${asset.key}"`);
      expect(resolve(asset.path).startsWith(resolve(root, "src"))).toBe(false);
      Object.assign(levels, register(readFileSync(asset.path, "utf8")));
    }
    expect(levels).toEqual({ meter: 42, gate: 63 });
  });

  test("build.ts (dev) maps each module's URL to its built script", () => {
    const root = scratch(WORKLET_APP);
    const dist = join(root, "dist");
    const proc = Bun.spawnSync(["bun", "build.ts", join(root, "src/main.ts"), dist], { cwd: PKG_DIR });
    if (proc.exitCode !== 0) throw new Error(proc.stdout.toString() + proc.stderr.toString());
    const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as {
      assetFiles: Record<string, string>;
    };
    const levels: Record<string, number> = {};
    for (const path of Object.values(manifest.assetFiles)) Object.assign(levels, register(readFileSync(path, "utf8")));
    expect(levels).toEqual({ meter: 42, gate: 63 });
  });

  test("a module that cannot be bundled fails the build and is named", () => {
    const root = scratch({
      ...WORKLET_APP,
      "src/meter.worklet.ts": 'import { scale } from "./missing";\nregisterProcessor("meter", scale);\n',
    });
    for (const builder of ["prod.ts", "build.ts"]) {
      const proc = Bun.spawnSync(["bun", builder, join(root, "src/main.ts"), join(root, builder, "app.prod.js")], {
        cwd: PKG_DIR,
      });
      expect(proc.exitCode).not.toBe(0);
      expect(proc.stdout.toString() + proc.stderr.toString()).toContain("meter.worklet.ts");
    }
  });

  test("sk build packs the built modules and keeps them out of the AOT inputs", async () => {
    const target = scratch({
      ...WORKLET_APP,
      "sk.config.json": JSON.stringify({ name: "worklet-pack", version: "1.0.0" }),
    });
    const out = join(target, "dist");
    const result = await buildApp({ target, out, payloadOnly: true, aotInputs: true, log: () => {} });
    const payload = readPayload(readFileSync(result.skpk));
    const levels: Record<string, number> = {};
    for (const entry of payload.entries) {
      if (entry.kind === KIND.ASSET) Object.assign(levels, register(new TextDecoder().decode(payload.bytes(entry))));
    }
    expect(levels).toEqual({ meter: 42, gate: 63 });
    const inputs = JSON.parse(readFileSync(result.aotInputs!, "utf8")) as { files: { path: string }[] };
    expect(inputs.files.some((file) => file.path === "src/main.ts")).toBe(true);
    expect(inputs.files.some((file) => /worklet|dsp/.test(file.path))).toBe(false);
  }, 60_000);
});

describe("workers", () => {
  const WORKER_APP = {
    "sk.config.json": "{}",
    "src/main.ts": [
      'import Imported from "./imported.worker.ts?worker";',
      'import importedUrl from "./imported.worker.ts?worker&url";',
      "const g = globalThis as unknown as Record<string, unknown>;",
      'g.classic = () => new Worker(new URL("./shared.worker.ts", import.meta.url));',
      'g.module = () => new Worker(new URL("./shared.worker.ts", import.meta.url), { type: "module", name: "m" });',
      'g.outer = () => new Worker(new URL("./outer.worker.ts", import.meta.url).href, { type: "module" });',
      'g.failing = () => new Worker(new URL("./failing.worker.ts", import.meta.url), { type: "module" });',
      "g.Imported = Imported;",
      "g.importedUrl = importedUrl;",
      "",
    ].join("\n"),
    "src/math.ts": "export const add = (values: number[]): number => values.reduce((a, b) => a + b, 0);\n",
    "src/note.txt": "a note\n",
    "src/shared.worker.ts": [
      'import { add } from "./math";',
      'import note from "./note.txt?raw";',
      'var leaked = "top-level";',
      "const strict = (function (this: unknown) { return this === undefined; })();",
      "self.onmessage = (e: { data: number[] }) => self.postMessage({ sum: add(e.data), note, url: import.meta.url, strict, leaked });",
      "",
    ].join("\n"),
    "src/outer.worker.ts": [
      "const offset = await Promise.resolve(40);",
      'const inner = new Worker(new URL("./inner.worker.ts", import.meta.url));',
      "export const outer = true;",
      "self.onmessage = () => self.postMessage({ offset, inner: inner.url, self: this });",
      "",
    ].join("\n"),
    "src/inner.worker.ts": 'self.onmessage = () => self.postMessage("inner");\n',
    "src/imported.worker.ts":
      "self.onmessage = (e: { data: unknown }) => self.postMessage({ name: self.name, echo: e.data });\n",
    "src/failing.worker.ts": 'await Promise.resolve();\nthrow new Error("boom");\n',
  };

  /** Evaluates a bundle as a worker does: one classic script in a global scope of its own. */
  async function runWorker(code: string, url: string, name = "") {
    const posted: unknown[] = [];
    const errors: unknown[] = [];
    const self: Record<string, unknown> = {
      location: { href: url },
      name,
      onmessage: null,
      postMessage: (m: unknown) => posted.push(m),
    };
    const context = createContext({
      self,
      reportError: (e: unknown) => errors.push(e),
      Worker: class {
        constructor(readonly url: string) {}
      },
    });
    runInContext(code, context);
    await Bun.sleep(10);
    const send = async (data: unknown) => {
      (self.onmessage as (e: { data: unknown }) => void)({ data });
      await Bun.sleep(0);
    };
    return { posted, errors, send, context };
  }

  const key = (root: string, file: string, kind: ScriptKind) => scriptAsset(join(root, "src", file), root, kind);

  test("prod.ts bundles each worker into a script with module semantics or a classic one, nested workers too", async () => {
    const root = scratch(WORKER_APP);
    const out = join(root, "out");
    const proc = Bun.spawnSync(["bun", "prod.ts", join(root, "src/main.ts"), join(out, "app.prod.js"), "--no-minify"], {
      cwd: PKG_DIR,
    });
    if (proc.exitCode !== 0) throw new Error(proc.stdout.toString() + proc.stderr.toString());
    const body = readFileSync(join(out, "app.prod.js"), "utf8");
    const assets = new Map(
      (JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { key: string; path: string }[]).map((a) => [
        a.key,
        a.path,
      ]),
    );
    const scripts = JSON.parse(readFileSync(join(out, "scripts.json"), "utf8")) as { kind: string; key: string }[];
    const bundle = (file: string, kind: ScriptKind) => {
      const { key: k, url } = key(root, file, kind);
      expect(scripts).toContainEqual(expect.objectContaining({ kind, key: k }));
      return { code: readFileSync(assets.get(k)!, "utf8"), url };
    };

    const classic = bundle("shared.worker.ts", "worker");
    const module = bundle("shared.worker.ts", "module-worker");
    expect(classic.url).not.toBe(module.url);
    for (const url of [classic.url, module.url, key(root, "outer.worker.ts", "module-worker").url])
      expect(body).toContain(JSON.stringify(url));
    expect(body).toContain(`{ type: "module", name: "m" }`);

    const asModule = await runWorker(module.code, module.url);
    await asModule.send([1, 2, 3]);
    expect(asModule.posted).toEqual([{ sum: 6, note: "a note\n", url: module.url, strict: true, leaked: "top-level" }]);
    expect(asModule.context.leaked).toBeUndefined();
    const asClassic = await runWorker(classic.code, classic.url);
    await asClassic.send([4, 5]);
    expect(asClassic.posted).toEqual([
      { sum: 9, note: "a note\n", url: classic.url, strict: false, leaked: "top-level" },
    ]);

    const outer = bundle("outer.worker.ts", "module-worker");
    expect(outer.code).not.toMatch(/^export\b/m);
    const nested = await runWorker(outer.code, outer.url);
    await nested.send(null);
    const inner = bundle("inner.worker.ts", "worker");
    expect(nested.posted).toEqual([{ offset: 40, inner: inner.url, self: undefined }]);
    expect(nested.errors).toEqual([]);

    const imported = bundle("imported.worker.ts", "module-worker");
    expect(body).toContain(JSON.stringify(imported.url));
    const named = await runWorker(imported.code, imported.url, "w");
    await named.send({ deep: [1] });
    expect(named.posted).toEqual([{ name: "w", echo: { deep: [1] } }]);

    const failing = await runWorker(bundle("failing.worker.ts", "module-worker").code, "/failing.js");
    expect(failing.errors.map((e) => (e as Error).message)).toEqual(["boom"]);
  });

  test("a classic worker's top-level this is its global, and a worker imports through the app's aliases", () => {
    const root = scratch({
      "sk.config.json": JSON.stringify({ aliases: { "worker-math": "./src/math.ts" } }),
      "src/main.ts": 'new Worker(new URL("./this.worker.ts", import.meta.url));\n',
      "src/math.ts": WORKER_APP["src/math.ts"],
      "src/this.worker.ts":
        'import { add } from "worker-math";\nthis.onmessage = (e: { data: number[] }) => this.postMessage(add(e.data));\n',
    });
    const out = join(root, "out");
    const proc = Bun.spawnSync(["bun", "prod.ts", join(root, "src/main.ts"), join(out, "app.prod.js")], {
      cwd: PKG_DIR,
    });
    if (proc.exitCode !== 0) throw new Error(proc.stdout.toString() + proc.stderr.toString());
    const assets = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { key: string; path: string }[];
    const bundle = assets.find((a) => a.key === key(root, "this.worker.ts", "worker").key)!;
    const posted: unknown[] = [];
    const scope = createContext({ onmessage: null, postMessage: (m: unknown) => posted.push(m) });
    runInContext(readFileSync(bundle.path, "utf8"), scope);
    (scope.onmessage as (e: { data: number[] }) => void)({ data: [2, 3] });
    expect(posted).toEqual([5]);
  });

  test("?worker is Vite's constructor: new W({ name }) starts a module worker from the bundle's URL", () => {
    const started: unknown[][] = [];
    const W = new Function("Worker", workerConstructorModule("/w.js").replace("export default ", "return "))(
      class {
        constructor(...args: unknown[]) {
          started.push(args);
        }
      },
    ) as new (options?: { name?: string }) => unknown;
    new W({ name: "n" });
    new W();
    expect(started).toEqual([
      ["/w.js", { type: "module", name: "n" }],
      ["/w.js", { type: "module", name: undefined }],
    ]);
  });

  test("build.ts (dev) serves every bundle under the URL the app has", () => {
    const root = scratch(WORKER_APP);
    const dist = join(root, "dist");
    const proc = Bun.spawnSync(["bun", "build.ts", join(root, "src/main.ts"), dist], { cwd: PKG_DIR });
    if (proc.exitCode !== 0) throw new Error(proc.stdout.toString() + proc.stderr.toString());
    const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as {
      assetFiles: Record<string, string>;
    };
    const served = (file: string, kind: ScriptKind) => manifest.assetFiles[key(root, file, kind).key];
    expect(readFileSync(served("shared.worker.ts", "module-worker")!, "utf8")).toContain('"use strict"');
    expect(served("shared.worker.ts", "worker")).toBeDefined();
    expect(served("inner.worker.ts", "worker")).toBeDefined();
    expect(served("imported.worker.ts", "module-worker")).toBeDefined();
  });

  const STD_WORKER_APP = {
    "sk.config.json": "{}",
    "src/main.ts": 'new Worker(new URL("./std.worker.ts", import.meta.url), { type: "module" });\n',
    "src/settings.toml": 'title = "x"\n',
    "src/std.worker.ts": [
      'import { Base64 } from "skathi:encoding";',
      'import settings from "./settings.toml";',
      'self.onmessage = () => self.postMessage([Base64.encode("a"), settings]);',
      "",
    ].join("\n"),
  };

  const GPU_WORKER_FILES = {
    "src/std.worker.ts": [
      'import { loadShader } from "skathi:gpu";',
      'import triple from "./triple.slang";',
      "self.onmessage = () => self.postMessage([typeof loadShader, triple.key]);",
      "",
    ].join("\n"),
    "src/triple.slang": TRIPLE_SLANG,
  };

  test("a worker bundles the skathi: modules a worker has and .toml files, with dev and prod", async () => {
    const root = scratch(STD_WORKER_APP);
    const { key: k, url } = key(root, "std.worker.ts", "module-worker");
    const out = join(root, "out");
    const prod = Bun.spawnSync(["bun", "prod.ts", join(root, "src/main.ts"), join(out, "app.prod.js")], {
      cwd: PKG_DIR,
    });
    if (prod.exitCode !== 0) throw new Error(prod.stdout.toString() + prod.stderr.toString());
    const assets = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { key: string; path: string }[];
    const dist = join(root, "dist");
    const dev = Bun.spawnSync(["bun", "build.ts", join(root, "src/main.ts"), dist], { cwd: PKG_DIR });
    if (dev.exitCode !== 0) throw new Error(dev.stdout.toString() + dev.stderr.toString());
    const manifest = JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as {
      assetFiles: Record<string, string>;
    };
    for (const path of [assets.find((a) => a.key === k)!.path, manifest.assetFiles[k]!]) {
      const posted: unknown[] = [];
      const self: Record<string, unknown> = { location: { href: url }, postMessage: (m: unknown) => posted.push(m) };
      const scope = createContext({
        self,
        __sk_std: {
          encoding: { Base64: { encode: (text: string) => `base64 of ${text}` } },
          TOML: { parse: (text: string) => ({ parsed: text }) },
        },
      });
      runInContext(readFileSync(path, "utf8"), scope);
      await Bun.sleep(10);
      (self.onmessage as (e: unknown) => void)({});
      expect(posted).toEqual([["base64 of a", { parsed: 'title = "x"\n' }]]);
    }
  });

  test("a worker bundles skathi:fs, image, process, network and ffi, with dev and prod", () => {
    const source = [
      'import { fs } from "skathi:fs";',
      'import { ImageDecoder } from "skathi:image";',
      'import { Process } from "skathi:process";',
      'import { network, TcpSocket } from "skathi:network";',
      'import { dlopen } from "skathi:ffi";',
      "self.onmessage = () => self.postMessage([typeof fs, typeof ImageDecoder, typeof Process, typeof network, typeof TcpSocket, typeof dlopen]);",
      "",
    ].join("\n");
    const root = scratch({ ...STD_WORKER_APP, "src/std.worker.ts": source });
    for (const builder of ["prod.ts", "build.ts"]) {
      const proc = Bun.spawnSync(["bun", builder, join(root, "src/main.ts"), join(root, builder, "app.prod.js")], {
        cwd: PKG_DIR,
      });
      expect(proc.exitCode, proc.stdout.toString() + proc.stderr.toString()).toBe(0);
    }
  });

  test.skipIf(!shaderCompiler)(
    "a worker imports skathi:gpu and a .slang shader: dev and prod write its set, with blobs",
    () => {
      const root = scratch({ ...STD_WORKER_APP, ...GPU_WORKER_FILES });
      for (const [builder, out, shaders] of [
        ["prod.ts", join(root, "prod", "app.prod.js"), join(root, "prod", "shaders")],
        ["build.ts", join(root, "dist"), join(root, "dist", "shaders")],
      ] as const) {
        const proc = Bun.spawnSync(["bun", builder, join(root, "src/main.ts"), out], {
          cwd: PKG_DIR,
          env: { ...process.env, SK_SHADER_BLOBS: "spirv" },
        });
        expect(proc.exitCode, proc.stdout.toString() + proc.stderr.toString()).toBe(0);
        const set = JSON.parse(readFileSync(join(shaders, "src", "triple.json"), "utf8")) as {
          blobs: Array<{ file: string }>;
        };
        expect(set.blobs.length, builder).toBeGreaterThan(0);
        for (const blob of set.blobs) expect(existsSync(join(shaders, blob.file)), blob.file).toBe(true);
      }
    },
    120_000,
  );

  test("an audio worklet module that imports a .slang shader fails the build, naming both files", () => {
    const root = scratch({
      "sk.config.json": "{}",
      "src/main.ts": 'import meterUrl from "./meter.worklet.ts?worklet";\nconsole.log(meterUrl);\n',
      "src/meter.worklet.ts": 'import tone from "./tone.slang";\nconsole.log(tone);\n',
      "src/tone.slang": TRIPLE_SLANG,
    });
    for (const builder of ["prod.ts", "build.ts"]) {
      const proc = Bun.spawnSync(["bun", builder, join(root, "src/main.ts"), join(root, builder, "app.prod.js")], {
        cwd: PKG_DIR,
      });
      expect(proc.exitCode).not.toBe(0);
      const output = proc.stdout.toString() + proc.stderr.toString();
      expect(output).toContain("meter.worklet.ts");
      expect(output).toContain("tone.slang");
    }
  });

  test.each([
    ["a skathi: module a worker does not have", 'import { app } from "skathi:app";\nconsole.log(app);\n', "skathi:app"],
    ["a device module", 'import { serial } from "skathi:serial";\nconsole.log(serial);\n', "skathi:serial"],
    ["a module of the embedding program", 'import { open } from "native:vault";\nconsole.log(open);\n', "native:vault"],
  ])("a worker importing %s fails the build, naming the module and the file", (_, source, spec) => {
    const root = scratch({ ...STD_WORKER_APP, "src/std.worker.ts": source });
    for (const builder of ["prod.ts", "build.ts"]) {
      const proc = Bun.spawnSync(["bun", builder, join(root, "src/main.ts"), join(root, builder, "app.prod.js")], {
        cwd: PKG_DIR,
      });
      expect(proc.exitCode).not.toBe(0);
      const output = proc.stdout.toString() + proc.stderr.toString();
      expect(output).toContain(spec);
      expect(output).toContain("std.worker.ts");
    }
  });

  test("a worker that cannot be bundled fails the build and is named", () => {
    const root = scratch({ ...WORKER_APP, "src/inner.worker.ts": 'import { x } from "./missing";\nconsole.log(x);\n' });
    for (const builder of ["prod.ts", "build.ts"]) {
      const proc = Bun.spawnSync(["bun", builder, join(root, "src/main.ts"), join(root, builder, "app.prod.js")], {
        cwd: PKG_DIR,
      });
      expect(proc.exitCode).not.toBe(0);
      expect(proc.stdout.toString() + proc.stderr.toString()).toContain("inner.worker.ts");
    }
  });
});
