// Dev builder: two-tier output for Vue HMR.
// Usage: bun build.ts [app-entry.js] [dist-dir] [--watch]
//
//   dist/vendor.js           IIFE: src/runtime.ts (src/dom.ts for an app without vue) + src/loader.ts.
//   dist/modules/<enc>.js    registration for one ES module; <enc> is the id with "/" -> "__".
//   dist/modules/<enc>.js.<hash>.map   the source map of one version of an app module, named in its body.
//   dist/manifest.json       { rev, vendorRev, entry, appRoot, modules, deps }
//   dist/changes.json        { rev, vendorRev, changed: [{ id, kind }], history: [{ id, kind, rev }] }
//
// Module ids are workspace-relative POSIX paths. Change kind: script or <style> scoped/module/lang
// shape changed -> "reload"; template -> "rerender" (state survives); <style> text only ->
// "css-only"; non-.vue source -> "reload"; an npm module already loaded that now belongs to a
// rebuilt package group, or a module whose worker's files changed -> "restart".
// hoistStatic and inlineTemplate are forced off: the host has no insertStaticContent, and an inline
// render inside setup() could not be swapped without losing state.
// npm dependencies are one shared module per package entry (inlining per importer breaks
// module-scope identity such as reka-ui's Symbol() injection keys); vue, @skathi-native/runtime, vue-router
// and pinia stay external so libraries land on our runtime.

import type { BindingMetadata, SFCBlock, SFCDescriptor } from "vue/compiler-sfc";
import { createRequire } from "module";
import { basename, resolve, dirname, isAbsolute, join, relative, sep } from "path";
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, statSync, rmSync } from "fs";

import { installedV4, Tailwind4, needsV4 } from "./tailwind4";
import { TW_ID, declaresUtilities, findConfig, generate as generateTailwind, needsTailwindPass } from "./tailwind";
import { pruneVendorPrefixes } from "./css-prefixes";
import {
  DOM_ENTRY,
  FRAMEWORK_LIBS,
  LOADER_ENTRY,
  RUNTIME_ENTRY,
  RUNTIME_SRC_DIR,
  VUE_MISSING,
  appVue,
  isPreseeded,
  packageDir,
  sfcCompiler,
  type SfcCompiler,
} from "./runtime-path";
import {
  GLOB_TRIPWIRE,
  TEMPLATE_ASSET_URLS,
  LEAF_IMPORT,
  SFC_FS,
  appDefines,
  type BuiltScript,
  bundleScripts,
  devImportsPlugin,
  frameworkDep,
  importerDir,
  inlineCssImports,
  readPackageJson,
  resolveImport,
  svgDefaultOf,
  tagModuleNamespaces,
  takeDefineArgs,
  templateJsonUrls,
  transformSource,
  viteShapesPlugin,
  type ScriptKind,
} from "./vitecompat";
import { browserImportEntry, checkAppModules, defineModule, moduleReferences } from "./esm";
import { colorEnabled, paint } from "./cli/term";
import { parseCheckConfig } from "./check/config";
import { CssWarnings } from "./check/css";
import { FrameworkWarnings } from "./check/frameworks";
import { diagnosticLine } from "./check/finding";
import { SVELTE_SOURCE, compileSvelte } from "./svelte";
import { packageMaps, packageSubpath } from "./package-maps";
import {
  alignment,
  applyEdits,
  composeBundleMap,
  decodeMappings,
  encodeMappings,
  mapperOf,
  type Edit,
  type Mapper,
  type RawSourceMap,
} from "./sourcemap";
import {
  assetSettings,
  viteConfigFile,
  nativeSvelteRenderer,
  readPermissions,
  SHADER_MODELS,
  type ShaderModel,
} from "./cli/config";
import { collectAssets } from "./cli/assets";
import { currentPlatform } from "./cli/platform";
import { runtimeStamp } from "./cli/protocol";
import { checkElementNames, customElementTest, NATIVE_ELEMENTS_FILE, nativeElements } from "./native-elements";
import { protectHapticPatterns } from "./haptic-patterns";
import { writeAtomic } from "./atomic";
import { SHADERS_DIR, shaderBackends, shaderImports } from "./effects/gpu-shader";
import { type FileWatch, POLLS, watchFiles } from "./effects/watch";
import { STARTUP_BUILT, STARTUP_FAILED, STARTUP_NO_COMPILER } from "./cli/dev-messages";

const C = paint(colorEnabled(process.stdout));
const styled = (rest: (text: string) => string) => (text: string) => {
  const m = /^(\[[^\]]*\]) ([\s\S]*)$/.exec(text);
  return m ? `${C.dim(m[1]!)} ${rest(m[2]!)}` : rest(text);
};
const say = (text: string) => console.log(styled((t) => t)(text));
const warn = (text: string) => console.warn(styled(C.yellow)(text));
const fail = (text: string, ...rest: unknown[]) => console.error(styled(C.red)(text), ...rest);

const { defines: cliDefines, rest: argv } = takeDefineArgs(process.argv.slice(2));
const positional = argv.filter((a) => !a.startsWith("--"));
const WATCH = argv.includes("--watch");

const PKG_DIR = import.meta.dir; // .../packages/cli
const WS_ROOT = resolve(PKG_DIR, "../.."); // the checkout root, when this package is in one

const ENTRY_ABS = resolve(positional[0] ?? join(WS_ROOT, "apps/hello/src/main.ts"));
const APP_SRC_DIR = dirname(ENTRY_ABS);
const DIST = resolve(positional[1] ?? join(PKG_DIR, "dist"));
const MODULES_DIR = join(DIST, "modules");

const SOURCE_EXT = /\.(vue|svelte|js|ts|mjs)$/;

// The window block of sk.config.json is copied verbatim into the manifest: the host reads it
// before the window opens, the only time creation-time options can be set without a flash.
const appRootArg = argv.find((arg) => arg.startsWith("--app-root="))?.slice("--app-root=".length);
const SK_CONFIG_DIR = appRootArg
  ? resolve(appRootArg)
  : APP_SRC_DIR.endsWith(`${sep}src`)
    ? dirname(APP_SRC_DIR)
    : APP_SRC_DIR;
const SK_CONFIG_PATH = join(SK_CONFIG_DIR, "sk.config.json");

/** The app's permissions as the JSON the host reads; a bad list is reported and allows nothing. */
function devPermissions(): string | undefined {
  try {
    const permissions = readPermissions(readSkConfig()?.permissions, currentPlatform());
    return permissions && JSON.stringify(permissions);
  } catch (e) {
    console.error(`[sk] ${(e as Error).message}`);
    return undefined;
  }
}

function readSkConfig(): Record<string, unknown> | undefined {
  if (!existsSync(SK_CONFIG_PATH)) return undefined;
  try {
    const cfg = JSON.parse(readFileSync(SK_CONFIG_PATH, "utf8"));
    return cfg && typeof cfg === "object" ? cfg : undefined;
  } catch (e) {
    // A malformed config must not fail the build, but must not be silently ignored either.
    fail(`[build] ${SK_CONFIG_PATH}: ${e}`);
    return undefined;
  }
}

// Top-level "devtools": false goes inside the window block (the host reads it before the window
// exists); a window block that sets it itself wins.
function foldDevtoolsFlag(
  cfg: Record<string, unknown> | undefined,
  win: Record<string, unknown> | undefined,
): Record<string, unknown> | undefined {
  if (!cfg || typeof cfg.devtools !== "boolean") return win;
  if (win && typeof win.devtools === "boolean") return win;
  return { ...(win ?? {}), devtools: cfg.devtools };
}

function foldHttpCache(
  cfg: Record<string, unknown> | undefined,
  win: Record<string, unknown> | undefined,
): Record<string, unknown> | undefined {
  if (!cfg || cfg.httpCache === undefined) return win;
  if (win && win.httpCache !== undefined) return win;
  return { ...(win ?? {}), httpCache: cfg.httpCache };
}

function foldColorPicker(
  cfg: Record<string, unknown> | undefined,
  win: Record<string, unknown> | undefined,
): Record<string, unknown> | undefined {
  if (!cfg || cfg.colorPicker === undefined) return win;
  if (win && win.colorPicker !== undefined) return win;
  return { ...(win ?? {}), colorPicker: cfg.colorPicker };
}

function foldInput(
  cfg: Record<string, unknown> | undefined,
  win: Record<string, unknown> | undefined,
): Record<string, unknown> | undefined {
  if (!cfg || cfg.input === undefined) return win;
  if (win && win.input !== undefined) return win;
  return { ...(win ?? {}), input: cfg.input };
}

function foldEffects(
  cfg: Record<string, unknown> | undefined,
  win: Record<string, unknown> | undefined,
): Record<string, unknown> | undefined {
  if (!cfg || cfg.effects === undefined) return win;
  if (win && win.effects !== undefined) return win;
  return { ...(win ?? {}), effects: cfg.effects };
}

/** The program's own tags, as this build compiles templates with them. */
let elements: { text: string; tags: string[] } | undefined;

/** Reads the list again: `true` when it is another than the last one. */
function refreshElements(): boolean {
  const path = join(APP_SRC_DIR, NATIVE_ELEMENTS_FILE);
  const text = existsSync(path) ? readFileSync(path, "utf8") : "";
  if (elements?.text === text) return false;
  elements = { text, tags: nativeElements(APP_SRC_DIR) };
  return true;
}

function readWindowConfig(): Record<string, unknown> | undefined {
  const cfg = readSkConfig();
  const win = cfg && typeof cfg.window === "object" && cfg.window ? (cfg.window as Record<string, unknown>) : undefined;
  const folded = foldEffects(cfg, foldInput(cfg, foldColorPicker(cfg, foldHttpCache(cfg, foldDevtoolsFlag(cfg, win)))));
  return elements?.tags.length ? { ...folded, elements: elements.tags } : folded;
}

function readAppName(): string | undefined {
  const cfg = readSkConfig();
  const name = cfg?.name;
  return typeof name === "string" && name.trim() ? name.trim() : undefined;
}

function readAppVersion(): string | undefined {
  for (const version of [readSkConfig()?.version, readPackageJson(SK_CONFIG_DIR)?.version]) {
    if (typeof version === "string" && version.trim()) return version.trim();
  }
  return undefined;
}

// Launch keys the host reads before anything else; only well-typed keys are copied (`sk build`
// is where a wrong one is an error).
function readLaunchConfig(): Record<string, unknown> | undefined {
  const cfg = readSkConfig();
  if (!cfg) return undefined;
  const out: Record<string, unknown> = {};
  if (typeof cfg.id === "string" && cfg.id.trim()) out.id = cfg.id.trim();
  if (typeof cfg.singleInstance === "boolean") out.singleInstance = cfg.singleInstance;
  if (typeof cfg.raiseOnSecondInstance === "boolean") out.raiseOnSecondInstance = cfg.raiseOnSecondInstance;
  if (Array.isArray(cfg.protocols)) {
    out.protocols = cfg.protocols.filter((p): p is string => typeof p === "string" && p.trim() !== "");
  }
  for (const key of ["id", "singleInstance", "raiseOnSecondInstance", "protocols"]) {
    if (cfg[key] !== undefined && out[key] === undefined) {
      fail(`[build] ${SK_CONFIG_PATH}: "${key}" has the wrong type and was ignored`);
    }
  }
  return Object.keys(out).length ? out : undefined;
}

function readShaderModel(): ShaderModel | undefined {
  const windows = readSkConfig()?.windows;
  const model = windows && typeof windows === "object" ? (windows as Record<string, unknown>).shaderModel : undefined;
  if (model === undefined) return undefined;
  if (SHADER_MODELS.includes(model as ShaderModel)) return model as ShaderModel;
  fail(
    `[build] ${SK_CONFIG_PATH}: "windows.shaderModel" must be one of ${SHADER_MODELS.map((m) => `"${m}"`).join(", ")}; ` +
      "the app runs at the default shader model until it is fixed",
  );
  return undefined;
}

// Ids are relative to the checkout for its own apps, else to the app: an app elsewhere (or a package
// installed outside its tree) must not get ids that climb out of it. A file on another drive keeps its
// absolute path, minus the drive's colon, which a module file name cannot hold.
const toId = (abs: string) =>
  relative(ID_ROOT, abs)
    .split(sep)
    .join("/")
    .replace(/^([A-Za-z]):/, "$1");
const encId = (id: string) => id.split("/").join("__") + ".js";
const J = (v: unknown) => JSON.stringify(v);

function findAppRoot(startDir: string, stopDir: string): string {
  let dir = startDir;
  for (;;) {
    // The workspace root's package.json is the SDK's, not an app's.
    if (dir === stopDir) return startDir;
    if (existsSync(join(dir, "package.json")) || existsSync(join(dir, "node_modules"))) return dir;
    const parent = dirname(dir);
    if (parent === dir) return startDir;
    dir = parent;
  }
}
const APP_ROOT = appRootArg ? resolve(appRootArg) : findAppRoot(APP_SRC_DIR, WS_ROOT);
if (appRootArg && !existsSync(join(APP_ROOT, "package.json"))) {
  throw new Error(`--app-root must name an application with package.json: ${APP_ROOT}`);
}
const inside = (dir: string, root: string) => {
  const rel = relative(root, dir);
  return !rel.startsWith("..") && !isAbsolute(rel);
};
const ID_ROOT = inside(APP_ROOT, WS_ROOT) ? WS_ROOT : APP_ROOT;
const appRequire = createRequire(join(APP_ROOT, "package.json"));
const APP_PKG = APP_ROOT === PKG_DIR ? null : readPackageJson(APP_ROOT);
const FRAMEWORK = new Map(
  FRAMEWORK_LIBS.flatMap((name) => {
    const dep = packageDir(name, APP_ROOT) && frameworkDep(name, (spec) => appRequire.resolve(spec));
    return dep ? [[name, dep] as const] : [];
  }),
);
const APP_VUE = appVue(APP_ROOT);
const NATIVE_SVELTE = nativeSvelteRenderer(readSkConfig()?.svelte);
const SVELTE_CONDITIONS = ["development", ...(NATIVE_SVELTE ? ["svelte-custom-renderer"] : [])];

/** Resolves a bare specifier from the app root with browser/ESM conditions; createRequire cannot see ESM-only `exports` maps. */
function resolveFromApp(spec: string, kind?: Bun.ImportKind): string {
  const mapped = packageSubpath(spec, APP_ROOT, SVELTE_CONDITIONS, kind);
  if (mapped) return mapped;
  try {
    return Bun.resolveSync(spec, APP_ROOT);
  } catch {
    return appRequire.resolve(spec);
  }
}

/** Prefer the browser import condition. Keep installed package fallbacks for legacy exports maps. */
async function entryCandidates(spec: string, from = APP_ROOT, kind?: Bun.ImportKind): Promise<string[]> {
  const mapped = packageSubpath(spec, from, SVELTE_CONDITIONS, kind);
  if (mapped) return [mapped];
  const hit = await browserImportEntry(spec, from, SVELTE_CONDITIONS);
  const out: string[] = hit ? [hit] : [];
  try {
    const req = from === APP_ROOT ? appRequire : createRequire(join(from, "package.json"));
    const cjs = req.resolve(spec);
    if (isAbsolute(cjs) && !out.includes(cjs)) out.push(cjs);
  } catch {}
  try {
    const esm = Bun.resolveSync(spec, from);
    if (isAbsolute(esm) && !out.includes(esm)) out.push(esm);
  } catch {}
  return out;
}

// compileScript needs `fs` (Bun is not detected as Node) and `registerTS` (cross-package type
// resolution loads typescript from the app's node_modules). SFC_FS answers fileExists for files
// only: compiler-sfc probes ./types before ./types.ts.

const APP_TS = (() => {
  try {
    return appRequire("typescript") as typeof import("typescript");
  } catch {
    return null;
  }
})();

let compiler: SfcCompiler | null = null;
/** The app's own `vue/compiler-sfc`, loaded with the first .vue file. */
function vueCompiler(): SfcCompiler {
  if (compiler) return compiler;
  compiler = sfcCompiler(APP_ROOT);
  if (APP_TS) compiler.registerTS(() => APP_TS);
  return compiler;
}

{
  const aliases = readSkConfig()?.aliases;
  if (aliases && typeof aliases === "object" && Object.keys(aliases).length) {
    warn(
      `[build] sk.config.json "aliases" (${Object.keys(aliases).join(", ")}) apply to Tailwind CSS imports and production builds. Dev JavaScript resolves modules from node_modules`,
    );
  }
}

// The app's defines: sk.config.json "define" plus `--define K=V`, with Vite semantics.
const APP_DEFINES = appDefines(readSkConfig()?.define, cliDefines, SK_CONFIG_PATH);
if (APP_DEFINES.errors.length) {
  for (const e of APP_DEFINES.errors) fail(`[build] ${e}`);
  process.exit(1);
}

const VITE_ENV_DEV: Record<string, unknown> = {
  MODE: "development",
  DEV: true,
  PROD: false,
  SSR: false,
  BASE_URL: "/",
  SK: true,
};
for (const [k, v] of Object.entries(APP_DEFINES.defines)) {
  if (!k.startsWith("import.meta.env.")) continue;
  try {
    VITE_ENV_DEV[k.slice("import.meta.env.".length)] = JSON.parse(v);
  } catch {}
}

const DEFINES: Record<string, string> = {
  __DEV__: "true",
  __SK_SVELTE_NATIVE__: String(NATIVE_SVELTE),
  "process.env.NODE_ENV": '"development"',
  __FEATURE_SUSPENSE__: "true",
  __COMPAT__: "false",
  __BROWSER__: "false",
  __ESM_BUNDLER__: "true",
  __GLOBAL__: "false",
  __NODE_JS__: "false",
  __SSR__: "false",
  __TEST__: "false",
  __VERSION__: '"3.5"',
  // Provide the same build-time metadata as Vite.
  // Dotted forms first (Bun matches the longest key). Object values are JSON.stringify'd: Bun
  // parses a define value as JSON or an identifier and inserts anything else as a string.
  "import.meta.env.MODE": '"development"',
  "import.meta.env.DEV": "true",
  "import.meta.env.PROD": "false",
  "import.meta.env.SSR": "false",
  "import.meta.env.BASE_URL": '"/"',
  // `true` in every Skathi build, undefined under Vite: `if (!import.meta.env.SK)` is dropped
  // by Bun while parsing.
  "import.meta.env.SK": "true",
  "import.meta.env": JSON.stringify(VITE_ENV_DEV),
  // Undefined in the vendor bundle and npm modules (library code guards on it); an app module gets its own
  // (`MODULE_DEFINES`).
  "import.meta.hot": "undefined",
  "import.meta.url": '"sk://module"',
  // Leftover import.meta.glob calls are defined to a findable name so buildModule can fail clearly.
  "import.meta.glob": GLOB_TRIPWIRE,
  "import.meta": JSON.stringify({ env: VITE_ENV_DEV, url: "sk://module" }),
  ...APP_DEFINES.defines,
};

// An app module's `import.meta.hot` is the loader's per-module HMR context.
const MODULE_DEFINES: Record<string, string> = { ...DEFINES };
for (const key of ["import.meta", "import.meta.hot", "import.meta.url"]) delete MODULE_DEFINES[key];

function ensureDirs() {
  mkdirSync(MODULES_DIR, { recursive: true });
}

async function buildVendor() {
  const result = await Bun.build({
    entrypoints: [LOADER_ENTRY],
    format: "iife",
    target: "browser",
    define: { ...DEFINES, __SK_DEV_ENV__: JSON.stringify(VITE_ENV_DEV) },
    plugins: [
      {
        // "vue" is our runtime, built on the app's @vue/runtime-core; without vue the loader gets dom.ts. Exact-match
        // filters only: bun 1.4 crashes on catch-all onResolve filters.
        name: "vendor-vue-alias",
        setup(b: Bun.PluginBuilder) {
          b.onResolve({ filter: /^vue$/ }, () => ({ path: RUNTIME_ENTRY }));
          if (APP_VUE) {
            const core = APP_VUE.runtimeCore;
            b.onResolve({ filter: /^@vue\/runtime-core$/ }, () => ({ path: core }));
          } else {
            b.onResolve({ filter: /^\.\/runtime$/ }, (args: Bun.OnResolveArgs) =>
              resolve(args.importer) === LOADER_ENTRY ? { path: DOM_ENTRY } : undefined,
            );
          }
        },
      },
    ],
  });
  if (!result.success) {
    for (const log of result.logs) console.error(log);
    throw new Error("vendor build failed");
  }
  const text = await result.outputs[0]!.text();
  // The pre-seeded "vue" namespace must still carry the compiler helpers; if Bun tree-shakes the
  // `export *` re-export, templates die with "not a function".
  for (const sym of APP_VUE ? ["openBlock", "createElementBlock", "createElementVNode", "toDisplayString"] : []) {
    if (!text.includes(sym)) throw new Error(`vendor bundle is missing ${sym}`);
  }
  writeAtomic(join(DIST, "vendor.js"), text);
  // vendorRev is a CONTENT hash: restarting the watcher must not make a running host believe its
  // already-evaluated vendor.js is stale.
  vendorRev = Number(BigInt.asUintN(48, BigInt(Bun.hash(text))));
  return text.length;
}

const scopeIdOf = (id: string) => Bun.hash(id).toString(16).slice(0, 8);

let capturedCss: string | null = null;

const devAdvised = new Set<string>();
function devAdvise(m: string) {
  if (devAdvised.has(m)) return;
  devAdvised.add(m);
  warn(`${stamp()} advisory: ${m}`);
}

/** Every .css file the dev build has read, @imports too: what the CSS warnings watch. */
const styleSheets = new Set<string>();

function inlineImports(text: string, from: string): string {
  const seen = new Set([resolve(from)]);
  const css = inlineCssImports(text, from, SK_CONFIG_DIR, devAdvise, seen);
  for (const file of seen) if (/\.css$/i.test(file)) styleSheets.add(file);
  return css;
}

async function viteCss(text: string, from: string, label: string): Promise<string> {
  if (TW4 && needsV4(text)) {
    if (/\.css$/i.test(from)) styleSheets.add(from);
    return TW4.process(text, from, readSkConfig()?.aliases, DEV_ASSET_FILES, (file) => {
      if (!file.includes("node_modules")) {
        styleSheets.add(file);
        noteInlined(file);
      }
    });
  }
  const css = inlineImports(text, from);
  if (!TW_CONFIG || !needsTailwindPass(css)) return css;
  try {
    return await generateTailwind(TW_CONFIG, { text: css, from });
  } catch (e) {
    fail(`${stamp()} ${label}: tailwind pass failed — emitting the source verbatim`, e);
    return css;
  }
}

/** How the text of the module being built that Bun was given maps back to its file, for the files a plugin compiled. */
const MODULE_MAPS = new Map<string, Mapper>();
/** The files of `MODULE_MAPS` as they were read. */
const MODULE_TEXTS = new Map<string, string>();

/** `MODULE_MAPS` of a file whose compiled text was rewritten once more. */
function rewritten(file: string, before: string, after: string) {
  const compiled = MODULE_MAPS.get(resolve(file));
  if (!compiled || before === after) return;
  const back = alignment(before, after);
  MODULE_MAPS.set(resolve(file), (line, column) => {
    const at = back(line, column);
    return at && compiled(at.line, at.column);
  });
}

async function compileVue(
  absPath: string,
  source: string,
  captureCss = true,
): Promise<{ contents: string; loader: "js" | "ts" }> {
  const id = toId(absPath);
  const { parse, compileScript, compileTemplate, compileStyle } = vueCompiler();
  const { descriptor, errors } = parse(source, { filename: absPath });
  if (errors.length) {
    throw new Error(`${id}: ${errors.map((e) => e.message).join("; ")}`);
  }
  const shortId = scopeIdOf(id);
  const scopeId = `data-v-${shortId}`;
  const hasScoped = descriptor.styles.some((s) => s.scoped);
  // compileScript leaves TS syntax in place, so the loader must follow the block's lang. RETURNED,
  // not stashed: the style pass awaits and compiles can interleave.
  const isTS = /^tsx?$/.test(descriptor.scriptSetup?.lang ?? descriptor.script?.lang ?? "");

  const chunks: string[] = [];
  const maps: { line: number; lookup: Mapper }[] = [];
  const mapNext = (map: object | undefined) => {
    if (!map) return;
    const line = chunks.length ? chunks.join("\n").split("\n").length : 0;
    maps.push({ line, lookup: mapperOf({ ...(map as RawSourceMap), version: 3 }, () => resolve(absPath)) });
  };
  let bindings: BindingMetadata | undefined;

  if (descriptor.scriptSetup || descriptor.script) {
    const compiled = compileScript(descriptor, {
      id: shortId,
      inlineTemplate: false, // REQUIRED for rerender-based HMR
      genDefaultAs: "_sfc_main",
      fs: SFC_FS, // imported-type resolution — see SFC_FS above
    });
    bindings = compiled.bindings;
    checkElementNames(descriptor, bindings, elements?.tags ?? [], id);
    mapNext(compiled.map);
    chunks.push(compiled.content);
  } else {
    chunks.push("const _sfc_main = {};");
  }

  if (descriptor.template) {
    const t = compileTemplate({
      source: descriptor.template.content,
      filename: absPath,
      ...(descriptor.template.map && { inMap: descriptor.template.map }),
      id: shortId,
      scoped: hasScoped,
      slotted: descriptor.slotted,
      transformAssetUrls: TEMPLATE_ASSET_URLS,
      compilerOptions: {
        hoistStatic: false, // compileTemplate force-sets true; our spread wins (F7)
        ...(bindings && { bindingMetadata: bindings }),
        expressionPlugins: isTS ? ["typescript"] : [],
        // Otherwise the SFC compiler warns on every render.
        isCustomElement: customElementTest(elements?.tags ?? []),
      },
    });
    if (t.errors.length) {
      throw new Error(`${id} <template>: ${t.errors.map(String).join("; ")}`);
    }
    mapNext(t.map);
    chunks.push(templateJsonUrls(t.code));
    chunks.push("_sfc_main.render = render;");
  }

  if (hasScoped) chunks.push(`_sfc_main.__scopeId = ${J(scopeId)};`);
  chunks.push(`_sfc_main.__file = ${J(id)};`);

  // Replaces plugin-vue's import.meta.hot epilogue; createRecord is idempotent, so re-evaluating a
  // module keeps the record that holds the live instances.
  chunks.push(`_sfc_main.__hmrId = ${J(id)};`);
  chunks.push(`if (typeof __VUE_HMR_RUNTIME__ !== "undefined") __VUE_HMR_RUNTIME__.createRecord(${J(id)}, _sfc_main);`);
  chunks.push("export default _sfc_main;");

  const cssChunks: string[] = [];
  for (const style of descriptor.styles) {
    let text = style.content;
    if (!style.lang || style.lang === "css" || style.lang === "postcss") {
      text = await viteCss(text, absPath, `${id} <style>`);
    } else {
      devAdvise(`${id}: <style lang="${style.lang}"> is not preprocessed by Skathi — it is compiled as plain CSS`);
    }
    if (style.module) {
      devAdvise(`${id}: <style module> — CSS modules are not supported yet; useCssModule() answers {}`);
    }
    // `isProd` left at its default (false) on both this and compileScript:
    // they hash a `v-bind()` variable's name from it and must agree.
    const patterns = protectHapticPatterns(text);
    const out = compileStyle({
      source: patterns.css,
      filename: absPath,
      id: scopeId,
      scoped: style.scoped ?? false,
    });
    if (out.errors.length) throw new Error(`${id} <style>: ${out.errors.join("; ")}`);
    cssChunks.push(patterns.restore(out.code));
  }
  if (captureCss) capturedCss = cssChunks.length ? pruneVendorPrefixes(cssChunks.join("\n")) : null;

  MODULE_TEXTS.set(resolve(absPath), source);
  MODULE_MAPS.set(resolve(absPath), (line, column) => {
    const part = maps.findLast((m) => m.line <= line);
    return part ? part.lookup(line - part.line, column) : null;
  });
  return { contents: chunks.join("\n"), loader: isTS ? "ts" : "js" };
}

const vuePlugin = {
  name: "vue-sfc",
  setup(build: Bun.PluginBuilder) {
    build.onLoad({ filter: /\.vue$/ }, async (args: Bun.OnLoadArgs) => {
      const source = await Bun.file(args.path).text();
      return compileVue(args.path, source);
    });
    // A package's Svelte components (the runtime's `<SkWindow>`, a component library), compiled as the app's are,
    // without HMR: a package module is rebuilt whole.
    build.onLoad({ filter: SVELTE_SOURCE }, async (args: Bun.OnLoadArgs) => {
      const id = toId(args.path);
      const out = await compileSvelte(APP_ROOT, args.path, await Bun.file(args.path).text(), {
        dev: false,
        native: NATIVE_SVELTE,
        filename: id,
      });
      for (const w of out.warnings) devAdvise(w);
      if (out.css) devAdvise(`${id}: a package component's <style> is applied by sk build, not by sk dev`);
      return { contents: out.js, loader: "js" as const };
    });
  },
};

// Vite import shapes (vitecompat.ts), shared with prod.ts. In dev, import.meta.glob imports by
// importer-relative path.

const SHAPE_NOTES = new Map<string, number>();
/** Files a build read, each as it was before it was read: one that changed since makes the build stale. */
type Inputs = Map<string, string>;
let inlinedNow: Inputs | null = null;
/** The files of the workers the module being built starts: an edit to one restarts the app, as Vite reloads it. */
let workerInputsNow: Inputs | null = null;

/** A file's identity on disk, "" without one: an editor that saves by replacing the file changes it too. */
const stateOf = (abs: string): string => {
  try {
    const s = statSync(abs);
    return `${s.mtimeMs}:${s.size}:${s.ino}`;
  } catch {
    return "";
  }
};
const noteInput = (inputs: Inputs | null, abs: string) => {
  if (inputs && !inputs.has(abs)) inputs.set(abs, stateOf(abs));
};
const noteInlined = (abs: string) => noteInput(inlinedNow, abs);
const noteScriptInput = (abs: string, kind: ScriptKind) =>
  noteInput(kind === "worklet" ? inlinedNow : workerInputsNow, abs);

const DEV_ASSET_FILES = new Map<string, string>();
let viteFiles = new Map<string, string>();
let publishedImports = new Map<string, string>();
let refreshViteOnEdit = false;
let assetTimer: ReturnType<typeof setTimeout> | undefined;
let assetQueue = Promise.resolve();

function refreshViteFiles(files: string[], revision?: number) {
  if (!viteConfigFile(SK_CONFIG_DIR)) return;
  assetQueue = assetQueue
    .then(async () => {
      if (revision !== undefined && revision !== rev) return;
      const { devViteAssets } = await import("./vite/dev-assets");
      const { assets, rebuild } = await devViteAssets(SK_CONFIG_DIR, ENTRY_ABS, DIST, files, viteFiles, devAdvise);
      if (revision !== undefined && revision !== rev) return;
      refreshViteOnEdit = rebuild;
      if (viteFiles.size === assets.size && [...assets].every(([key, file]) => viteFiles.get(key) === file)) return;
      if (revision !== undefined) {
        // Only replace the published asset list. The next module build may already be in progress.
        const path = join(DIST, "manifest.json");
        const manifest = JSON.parse(readFileSync(path, "utf8")) as { projectAssets: Record<string, string> };
        manifest.projectAssets = projectAssets(assets, publishedImports);
        writeAtomic(path, JSON.stringify(manifest, null, 2) + "\n");
        writeChanges([]);
      }
      viteFiles = assets;
    })
    .catch((error: unknown) => {
      refreshViteOnEdit = true;
      devAdvise(`Could not refresh Vite assets. Keeping the last successful files. ${String(error)}`);
    });
  return assetQueue;
}

function scheduleViteRefresh(files: string[]) {
  if (!refreshViteOnEdit) return;
  clearTimeout(assetTimer);
  const revision = rev;
  assetTimer = setTimeout(() => void refreshViteFiles(files, revision), 350);
}

/** `MODULE_MAPS` and `MODULE_TEXTS` of the files in the bundles of workers. */
const SCRIPT_MAPS = new Map<string, Mapper>();
const SCRIPT_TEXTS = new Map<string, string>();

const noteTransformed =
  (maps: Map<string, Mapper>, texts: Map<string, string>) => (file: string, source: string, transformed: string) => {
    // It may have been transformed before the last edit.
    if (source === transformed) {
      maps.delete(resolve(file));
      texts.delete(resolve(file));
      return;
    }
    const back = alignment(source, transformed);
    texts.set(resolve(file), source);
    maps.set(resolve(file), (line, column) => {
      const at = back(line, column);
      return at && { source: resolve(file), ...at };
    });
  };

const DEV_SCRIPTS = {
  outDir: DIST,
  minify: false,
  define: DEFINES,
  sourceLoaded: noteTransformed(SCRIPT_MAPS, SCRIPT_TEXTS),
  mapped: (key: string, script: string, { code, map }: { code: string; map: RawSourceMap }) =>
    writeModuleMap(
      key,
      script,
      debugMap(
        { map, code, prefix: script.indexOf(code), steps: [], output: script, file: key, modules: SCRIPT_MAPS },
        SCRIPT_TEXTS,
      ),
    ),
  pending: new Map<string, { file: string; kind: ScriptKind }>(),
};
/** Every file the app's shaders are made of, which may lie outside the source root. */
let shaderWatch: FileWatch | null = null;
/** The files of the shaders the npm module being built compiles. */
let npmShadersNow: Inputs | null = null;
/** This build found no compiler for a shader the app imports. */
let compilerMissing = false;
/** The files written for each shader and each worker or worklet, which the running app loads by path. */
const loadedFiles = new Map<string, string[]>();
const DEV_BLOBS = shaderBackends([]);
const DEV_SHADERS = shaderImports({
  appRoot: SK_CONFIG_DIR,
  outDir: join(DIST, SHADERS_DIR),
  ...DEV_BLOBS,
  // DXC takes seconds over what Direct3D 12 runs, and the host has it do so at every start without blobs.
  background: WATCH && process.platform === "win32" && !DEV_BLOBS.asked ? ["dxil"] : [],
  advisory: devAdvise,
  depends: (abs: string) => {
    noteInlined(abs);
    noteInput(npmShadersNow, abs);
    shaderWatch?.add(abs);
  },
  built: ({ key }, { wgsl, json, blobs }) =>
    loadedFiles.set(`shader ${key}`, [wgsl, json, ...blobs.map((b) => b.path)]),
  noCompiler: () => (compilerMissing = true),
});
const shapesOptions = (dev: boolean) => ({
  conditions: SVELTE_CONDITIONS,
  viteAssets: !!viteConfigFile(SK_CONFIG_DIR),
  shaders: DEV_SHADERS,
  docRoot: SK_CONFIG_DIR,
  wsRoot: ID_ROOT,
  svgDefault: svgDefaultOf(APP_PKG),
  compileSfc: (absPath: string, source: string) => compileVue(absPath, source, false),
  assets: DEV_ASSET_FILES,
  notes: SHAPE_NOTES,
  scripts: DEV_SCRIPTS,
  dev,
  inlined: dev ? noteInlined : undefined,
});
const DEV_SHAPES = {
  ...shapesOptions(true),
  sourceLoaded: noteTransformed(MODULE_MAPS, MODULE_TEXTS),
};
const devShapesPlugin = viteShapesPlugin(DEV_SHAPES);
const npmShapesPlugin = viteShapesPlugin(shapesOptions(false));
const devImports = devImportsPlugin({
  conditions: SVELTE_CONDITIONS,
  srcDir: APP_SRC_DIR,
  preseeded: isPreseeded,
  inlined: noteInlined,
  npmId: npmIdOf,
});

const appModulePlugin = {
  name: "sk-dev-app-module",
  setup(build: Bun.PluginBuilder) {
    build.onLoad({ filter: /\.vue$/ }, async (args: Bun.OnLoadArgs) => {
      const out = await compileVue(args.path, await Bun.file(args.path).text());
      const code = transformSource(out.contents, args.path, DEV_SHAPES);
      if (code === null) return out;
      rewritten(args.path, out.contents, code);
      return { ...out, contents: code };
    });
    build.onLoad({ filter: SVELTE_SOURCE }, async (args: Bun.OnLoadArgs) => {
      const id = toId(args.path);
      const source = await Bun.file(args.path).text();
      MODULE_TEXTS.set(resolve(args.path), source);
      const out = await compileSvelte(APP_ROOT, args.path, source, {
        dev: true,
        ...(TW4 && { style: (text: string) => viteCss(text, args.path, id) }),
        native: NATIVE_SVELTE,
        filename: id,
        sourceMap: true,
      });
      for (const w of out.warnings) devAdvise(w);
      capturedCss = out.css ? pruneVendorPrefixes(await viteCss(out.css, args.path, `${id} <style>`)) : null;
      const contents = transformSource(out.js, args.path, DEV_SHAPES) ?? out.js;
      if (out.map)
        MODULE_MAPS.set(
          resolve(args.path),
          mapperOf(out.map, () => resolve(args.path)),
        );
      rewritten(args.path, out.js, contents);
      return { contents, loader: "js" as const };
    });
  },
};

// External imports become edges in the dev module graph.

const CANDIDATE_EXTS = [
  "",
  ".js",
  ".ts",
  ".mjs",
  ".vue",
  ".svelte",
  ".svelte.ts",
  ".svelte.js",
  "/index.js",
  "/index.ts",
  "/index.vue",
  "/index.svelte",
];

function normalizeId(path: string): string {
  const out: string[] = [];
  for (const seg of path.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (out.length && out[out.length - 1] !== "..") out.pop();
      else out.push("..");
      continue;
    }
    out.push(seg);
  }
  return out.join("/");
}

function depsOf(id: string, specs: string[], ids: Set<string>, skip: Set<string>): string[] {
  const slash = id.lastIndexOf("/");
  const dir = slash < 0 ? "" : id.slice(0, slash);
  const found: string[] = [];
  for (const spec of specs) {
    if (spec.charCodeAt(0) !== 46 /* . */) continue; // bare -> vendor
    if (skip.has(spec)) continue; // a stylesheet: its own synthetic module
    const base = normalizeId((dir ? dir + "/" : "") + spec);
    // TypeScript's ESM spelling: `./x.js` names `x.ts`.
    const hit = CANDIDATE_EXTS.map((ext) => base + ext)
      .concat(base.endsWith(".js") ? [base.slice(0, -3) + ".ts"] : [])
      .find((cand) => ids.has(cand));
    if (!hit) {
      warn(`${stamp()} ${id}: import ${J(spec)} resolves to no built module — ` + `require() will throw at runtime`);
      continue;
    }
    if (hit !== id && !found.includes(hit)) found.push(hit);
  }
  return found;
}

function bareOf(specs: string[], skip: Set<string>): string[] {
  const found: string[] = [];
  for (const spec of specs) {
    const c = spec.charCodeAt(0);
    if (c === 46 /* . */ || c === 47 /* / */) continue; // relative/absolute -> graph
    if ((isPreseeded(spec) && !FRAMEWORK_LIBS.includes(spec)) || found.includes(spec) || skip.has(spec)) continue;
    found.push(spec);
  }
  return found;
}

const moduleDeps = new Map<string, string[]>(); // id -> dep ids
const moduleBare = new Map<string, string[]>(); // app module id -> npm module ids it requires

// CSS entries are emitted as css-only synthetic modules (the Tailwind transport), not into a JS body.

const cssModules = new Map<string, string>();
const cssEmitted = new Map<string, string>();
/** The sheets as of the last revision published. */
let cssPublished = new Map<string, string>();

function cssImportsOf(absPath: string, specs: string[], cssSpecs: Set<string>): string[] {
  const dir = dirname(absPath);
  const found: string[] = [];
  for (const spec of specs) {
    const relative_ = spec.charCodeAt(0) === 46; /* . */
    let abs: string;
    if (relative_) {
      if (!spec.endsWith(".css")) continue;
      abs = resolve(dir, spec);
    } else {
      if (isPreseeded(spec)) continue;
      try {
        abs = resolveFromApp(spec);
      } catch {
        continue;
      }
      if (!abs.endsWith(".css")) continue;
    }
    if (!existsSync(abs)) {
      warn(`${stamp()} ${toId(absPath)}: import ${J(spec)} names no file — skipped`);
      continue;
    }
    cssSpecs.add(spec);
    const id = relative_ ? toId(abs) : spec;
    cssModules.set(id, abs);
    if (!found.includes(id)) found.push(id);
  }
  return found;
}

const cssIds = () => Array.from(cssModules.keys());

/**
 * Writes one CSS-only module script when the sheet moved. With a Tailwind config the sheet
 * goes through Tailwind with itself as the entry, otherwise it is emitted byte-for-byte.
 */
async function buildCssModule(id: string): Promise<void> {
  const abs = cssModules.get(id)!;
  let css = await viteCss(readFileSync(abs, "utf-8"), abs, id);
  say(`${stamp()} css ${id}: ${(css.length / 1024).toFixed(1)} KB`);
  css = pruneVendorPrefixes(css);
  moduleDeps.set(id, []);
  if (cssEmitted.get(id) === css) return;
  cssEmitted.set(id, css);
  writeAtomic(
    join(MODULES_DIR, encId(id)),
    [
      `// Skathi module: ${id} (synthetic — CSS entry)`,
      `// source: ${toId(abs)}; do not edit`,
      `__SK__.setCss(${J(id)}, ${J(css)});`,
      `__SK__.setDeps && __SK__.setDeps(${J(id)}, []);`,
      // The empty ES module preserves imports and keeps the body hash stable across CSS edits.
      defineModule(id, ""),
    ].join("\n"),
  );
}

async function syncCssModules() {
  for (const id of cssIds()) await buildCssModule(id);
  for (const [id, css] of cssEmitted) if (cssPublished.get(id) !== css) markChanged(id, "css-only");
}

const appOwnsUtilities = () =>
  Array.from(cssEmitted.keys()).some((id) => {
    const abs = cssModules.get(id);
    return !!abs && declaresUtilities(readFileSync(abs, "utf-8"));
  });

const moduleInlined = new Map<string, Inputs>();
const moduleWorkerInputs = new Map<string, Inputs>();

const moved = (files: Map<string, Inputs>, key: string): boolean => {
  for (const [file, state] of files.get(key) ?? []) if (stateOf(file) !== state) return true;
  return false;
};
const inlinedMoved = (abs: string) => moved(moduleInlined, abs);
const workerInputsMoved = (abs: string) => moved(moduleWorkerInputs, abs);

/** Lines the dev loader puts before a module's body (`prepare` in packages/runtime/src/loader.ts). */
const LOADER_LINES = 3;

/** `body` with its dynamic imports as the dev loader calls them (`prepare` there), for the columns after them. */
function dynamicImports(id: string, body: string, refs: ReturnType<typeof moduleReferences>): Edit[] {
  let local = "__skBinding";
  while (body.includes(local)) local += "_";
  const text = `((specifier) => ${local}.importFrom(${J(id)}, specifier))`;
  return refs.filter((ref) => ref.dynamic).map(({ start, end }) => ({ start, end, text }));
}

/** The map of one module as the loader evaluates it. */
function moduleMap(id: string, map: RawSourceMap, code: string, steps: Edit[][], output: string): string {
  const file = encId(id);
  return debugMap({ map, code, prefix: 0, steps, output, file, modules: MODULE_MAPS }, MODULE_TEXTS, LOADER_LINES);
}

/** A map whose sources are absolute paths, which the devtools open. `before`: how many lines the app puts before the code. */
function debugMap(
  bundle: Omit<Parameters<typeof composeBundleMap>[0], "sourcePath" | "sourceName" | "readSource">,
  texts: Map<string, string>,
  before = 0,
): string {
  const composed = composeBundleMap({
    ...bundle,
    sourcePath: (source) => (existsSync(resolve(source)) ? resolve(source) : null),
    sourceName: (path) => path.split(sep).join("/"),
    readSource: (path) => texts.get(path) ?? null,
  });
  // Bun maps the indentation of a line to the end of the token before it, which would place code of the compiler there.
  const lines = bundle.output.split("\n");
  const tokens = decodeMappings(composed.mappings).map((segments, line) =>
    segments.filter(([column]) => /\S/.test(lines[line]?.[column] ?? "")),
  );
  return J({
    version: 3,
    file: composed.file,
    sources: composed.sources,
    sourcesContent: composed.sourcesContent,
    names: [],
    mappings: ";".repeat(before) + encodeMappings(tokens),
  });
}

/** How many versions of a module keep their map: code of an old one can run, or be paused, for long. */
const KEPT_MAPS = 50;
const moduleMapFiles = new Map<string, string[]>();

/** Names the map in the module, where the debugger finds the one of the version it stopped in. */
function writeModuleMap(id: string, body: string, map: string): string {
  const name = `${encId(id)}.${Bun.hash(body).toString(16)}.map`;
  writeAtomic(join(MODULES_DIR, name), map);
  const kept = [...(moduleMapFiles.get(id) ?? []).filter((file) => file !== name), name];
  for (const old of kept.splice(0, kept.length - KEPT_MAPS)) rmSync(join(MODULES_DIR, old), { force: true });
  moduleMapFiles.set(id, kept);
  return `${body}\n//# sourceMappingURL=${name}`;
}

/** Removes the maps of earlier runs. */
function pruneModuleMaps() {
  const day = Date.now() - 24 * 60 * 60 * 1000;
  for (const name of readdirSync(MODULES_DIR)) {
    const path = join(MODULES_DIR, name);
    if (name.endsWith(".map") && statSync(path).mtimeMs < day) rmSync(path, { force: true });
  }
}

/** By asset key: the ids of the app's files in the bundle of a worker. */
const workerModules = new Map<string, string[]>();
const noteScripts = (built: BuiltScript[]) => {
  for (const { key, path, kind, inputs } of built) {
    loadedFiles.set(`script ${key}`, [path]);
    if (kind === "worklet") continue;
    const own = inputs.filter((file) => file.startsWith(ID_ROOT + sep) && !file.includes(`${sep}node_modules${sep}`));
    workerModules.set(key, own.map(toId));
  }
};

async function buildModule(absPath: string, ids: Set<string>) {
  const id = toId(absPath);
  capturedCss = null;
  MODULE_MAPS.clear();
  MODULE_TEXTS.clear();
  const inlined: Inputs = (inlinedNow = new Map());
  const workerInputs: Inputs = (workerInputsNow = new Map());
  let result: Awaited<ReturnType<typeof Bun.build>>;
  try {
    result = await Bun.build({
      entrypoints: [absPath],
      metafile: true,
      format: "esm",
      target: "browser",
      external: ["*"],
      sourcemap: "external",
      plugins: [devShapesPlugin, devImports, appModulePlugin],
      define: MODULE_DEFINES,
    });
    if (result.success) noteScripts(await bundleScripts(DEV_SHAPES, noteScriptInput));
  } finally {
    inlinedNow = null;
    workerInputsNow = null;
    // A failed build is run again, and queues its scripts again.
    DEV_SCRIPTS.pending.clear();
  }
  if (!result.success) {
    for (const log of result.logs) console.error(log);
    throw new Error(`module build failed: ${id}`);
  }
  checkAppModules(result.metafile!.inputs);
  const tagged: Edit[] = [];
  // Without Bun's debug ID, which moves with the source and would make an unchanged module look new.
  const code = (await result.outputs[0]!.text()).replace(/\n\/\/# debugId=\w+\s*$/, "");
  let body = tagModuleNamespaces(code, tagged).code;
  const refs = moduleReferences(body);
  const specs = refs.map((ref) => ref.spec).filter(Boolean);
  if (!APP_VUE && specs.includes("vue")) throw new Error(id + ": " + VUE_MISSING);
  if (/\bcreateStaticVNode\b/.test(body)) {
    throw new Error(`${id}: emitted createStaticVNode — hoistStatic leaked back on (F7)`);
  }
  if (new RegExp(`\\b${GLOB_TRIPWIRE}\\b`).test(body)) {
    throw new Error(
      `${id}: an import.meta.glob the expansion did not see (not a call with literal arguments) — ` +
        `the dev builder would emit a call that throws at eval`,
    );
  }

  const cssSpecs = new Set<string>();
  const css = cssImportsOf(absPath, specs, cssSpecs);
  const deps = depsOf(id, specs, ids, cssSpecs).concat(css);
  moduleDeps.set(id, deps);
  moduleBare.set(id, bareOf(specs, cssSpecs));

  const map = result.outputs.find((o) => o.kind === "sourcemap");
  if (map) {
    const raw = JSON.parse(await map.text()) as RawSourceMap;
    const imports = dynamicImports(id, body, refs);
    body = writeModuleMap(id, body, moduleMap(id, raw, code, [tagged, imports], applyEdits(body, imports)));
  }
  const out: string[] = [`// Skathi module: ${id}`];
  if (capturedCss !== null) out.push(`__SK__.setCss(${J(id)}, ${J(capturedCss)});`);
  out.push(`__SK__.setDeps && __SK__.setDeps(${J(id)}, ${J(deps)});`);
  out.push(defineModule(id, body, refs));
  writeAtomic(join(MODULES_DIR, encId(id)), out.join("\n"));
  // Last: a build that failed above still owes the app what these files changed.
  moduleInlined.set(absPath, inlined);
  moduleWorkerInputs.set(absPath, workerInputs);
}

// npm modules: one per package ENTRY, keyed on the resolved directory (not the name), so every
// importer of a directory shares it and a nested copy at another version stays separate. The id
// is the specifier when the app resolves it to that directory, else `<spec>~<hash of the directory>`.
// Two or more entries of one package (`svelte`, `svelte/internal/client`) share module state through
// relative imports: they are bundled together into one group module, and each entry's module reads
// its namespace from it.

const npmBuilt = new Map<string, number>();
const npmFailed = new Set<string>();
const npmEntries = new Map<string, { spec: string; from: string; root: string | null; kind: Bun.ImportKind }>();
const npmBare = new Map<string, string[]>();
/** Package root -> its group module's id and members. */
const npmGroups = new Map<string, string[]>();
/** npm id -> the group module it was last built as a member of, "" when built alone. */
const npmShape = new Map<string, string>();
/** npm id -> the files of the shaders its build compiled: an edit to one builds the module again. */
const npmShaders = new Map<string, Inputs>();
/** npm id -> the files of the shaders its workers import. */
const npmWorkerShaders = new Map<string, Inputs>();

/** Runs an npm module build and records the shaders it compiled against the modules `ids` says it built. */
async function withNpmShaders<T>(build: () => Promise<T>, ids: (result: T) => readonly string[]): Promise<T> {
  const shaders: Inputs = (npmShadersNow = new Map());
  try {
    const result = await build();
    for (const id of ids(result)) {
      if (shaders.size) npmShaders.set(id, shaders);
      else npmShaders.delete(id);
    }
    return result;
  } finally {
    npmShadersNow = null;
  }
}

function splitSpec(spec: string): [string, string] {
  const parts = spec.split("/");
  const n = spec.startsWith("@") ? 2 : 1;
  const rest = parts.slice(n).join("/");
  return [parts.slice(0, n).join("/"), rest ? `./${rest}` : "."];
}

const pkgNameAt = new Map<string, string | null>();
function packageRootOf(file: string, name: string): string | null {
  for (let dir = dirname(file); ;) {
    let found = pkgNameAt.get(dir);
    if (found === undefined) {
      found = null;
      try {
        const n = JSON.parse(readFileSync(join(dir, "package.json"), "utf-8")).name;
        if (typeof n === "string") found = n;
      } catch {}
      pkgNameAt.set(dir, found);
    }
    if (found === name) return dir;
    const up = dirname(dir);
    if (up === dir) return null;
    dir = up;
  }
}

function npmKey(spec: string, abs: string): string {
  const [name, sub] = splitSpec(spec);
  const root = packageRootOf(abs, name);
  return root ? `${toId(root)}|${sub}` : toId(abs);
}

const appKeys = new Map<string, string | null>();

function npmIdOf(spec: string, abs: string, from: string, kind: Bun.ImportKind): string {
  const key = npmKey(spec, abs);
  const cjs = kind === "require-call" || kind === "require-resolve";
  const cacheKey = cjs ? "require:" + spec : spec;
  let appKey = appKeys.get(cacheKey);
  if (appKey === undefined) {
    let appAbs: string | null = null;
    try {
      appAbs = resolveFromApp(spec, kind);
    } catch {}
    appKey = appAbs && isAbsolute(appAbs) ? npmKey(spec, appAbs) : null;
    appKeys.set(cacheKey, appKey);
  }
  const id =
    !cjs && key === appKey
      ? spec
      : `${spec}~${Bun.hash(cjs ? "require:" + key : key)
          .toString(16)
          .slice(0, 8)}`;
  if (!npmEntries.has(id)) {
    npmEntries.set(id, {
      spec,
      kind,
      from: id === spec ? APP_ROOT : from,
      root: packageRootOf(abs, splitSpec(spec)[0]),
    });
  }
  return id;
}

/** A file of the package at `root` itself, not of one installed beneath it. */
function inPackage(abs: string, root: string): boolean {
  const rel = relative(root, abs);
  return !!rel && !rel.startsWith("..") && !isAbsolute(rel) && !rel.split(sep).includes("node_modules");
}

function npmSharePlugin(selfKey: string, selfRoot: string | null, found: Set<string>) {
  return {
    name: "sk-dev-npm-share",
    setup(build: Bun.PluginBuilder) {
      build.onResolve({ filter: /^(?!node:)[^./\\]/ }, (args: Bun.OnResolveArgs) => {
        if (args.kind === "entry-point-build" || isAbsolute(args.path)) return undefined;
        // Every importer lands on the one copy: the vendor bundle's, or the framework module built on demand.
        if (isPreseeded(args.path)) {
          if (args.path === "vue" && !APP_VUE) throw new Error(VUE_MISSING);
          if (FRAMEWORK_LIBS.includes(args.path)) found.add(args.path);
          return { path: args.path, external: true };
        }
        const from = importerDir(args, APP_ROOT);
        const abs = resolveImport(args.path, from, SVELTE_CONDITIONS, args.kind);
        if (abs === null || !isAbsolute(abs) || /\.css$/i.test(abs) || LEAF_IMPORT.test(abs)) return undefined;
        // An external require would need a synchronous loader in the ESM host.
        if (args.kind === "require-call") return { path: abs };
        // The package's own `#imports` and self-references are part of it, as its relative imports are.
        if (npmKey(args.path, abs) === selfKey || (selfRoot && inPackage(abs, selfRoot))) return undefined;
        const id = npmIdOf(args.path, abs, from, args.kind);
        found.add(id);
        return { path: id, external: true };
      });
    },
  };
}

function noteUnresolved(id: string, spec: string, from: string): void {
  if (npmFailed.has(id)) return;
  npmFailed.add(id);
  const alias = !/^(?:@[a-z0-9][\w.-]*\/)?[a-z0-9][\w.-]*(?:\/|$)/i.test(spec);
  warn(
    `${stamp()} cannot resolve ${J(spec)} from ${toId(from)} — ` +
      `importing ${J(id)} will fail at runtime ` +
      (alias
        ? "(an import alias resolves through tsconfig.json compilerOptions.paths, as in sk build; " +
          "a vite.config resolve.alias is not read)"
        : "(is it installed?)"),
  );
}

const npmHash = new Map<string, string>();

/** Writes an npm module script; true when its body differs from the last one written under this id. */
function writeNpmModule(id: string, what: string, body: string): boolean {
  moduleDeps.set(id, []);
  // Constant unless the package changes, so a rebuild never invalidates module-scope singletons.
  const hash = Bun.hash(body).toString(16);
  writeAtomic(
    join(MODULES_DIR, encId(id)),
    [
      `// Skathi module: ${id} (${what})`,
      `__SK__.setDeps && __SK__.setDeps(${J(id)}, []);`,
      defineModule(id, body),
    ].join("\n"),
  );
  npmBuilt.set(id, body.length);
  const changed = npmHash.get(id) !== hash;
  npmHash.set(id, hash);
  return changed;
}

async function buildNpmModule(id: string): Promise<boolean> {
  const { spec, from, kind } = npmEntries.get(id) ?? { spec: id, from: APP_ROOT, kind: undefined };
  // vue-router and pinia: the app's own install, one copy for the app and every library, as in the production bundle.
  const framework = FRAMEWORK.get(id);
  if (framework) say(`${stamp()} ${id} ${framework.version ?? "unknown"}: the app's copy`);
  const candidates = await entryCandidates(spec, from, kind);
  if (!candidates.length) {
    noteUnresolved(id, spec, from);
    return false;
  }
  const selfKey = npmKey(spec, candidates[0]!);
  const selfRoot = packageRootOf(candidates[0]!, splitSpec(spec)[0]);
  const requires = new Set<string>();
  let result: Awaited<ReturnType<typeof Bun.build>> | null = null;
  let failure: unknown = null;
  let entry = candidates[0]!;
  for (const [i, candidate] of candidates.entries()) {
    entry = candidate;
    requires.clear();
    result = await Bun.build({
      entrypoints: [candidate],
      format: "esm",
      target: "browser", // picks the browser/ESM conditions, not node builtins
      conditions: SVELTE_CONDITIONS,
      // Pre-seeded ids plus every other package entry stay external. A dependency can ship raw .vue
      // source: without the SFC plugin Bun treats it as an asset and the import silently renders
      // nothing.
      plugins: [
        npmShapesPlugin,
        npmSharePlugin(selfKey, selfRoot, requires),
        vuePlugin,
        packageMaps(SVELTE_CONDITIONS),
      ],
      define: DEFINES,
    }).catch((e: unknown) => ((failure = e), null));
    if (result?.success) break;
    if (i + 1 < candidates.length) {
      warn(`${stamp()} npm ${id}: ${toId(candidate)} did not build — retrying with ` + `${toId(candidates[i + 1]!)}`);
    }
  }
  if (!result?.success) {
    reportBuildFailure(result, failure);
    throw new Error(`npm module build failed: ${id}`);
  }
  npmBare.set(id, Array.from(requires).sort());
  npmShape.set(id, "");
  writeNpmModule(
    id,
    `npm dependency, bundled from ${toId(entry)}`,
    tagModuleNamespaces(await result.outputs[0]!.text()).code,
  );
  return true;
}

function reportBuildFailure(result: Awaited<ReturnType<typeof Bun.build>> | null, failure: unknown): void {
  for (const log of result?.logs ?? []) console.error(log);
  if (failure instanceof AggregateError) for (const e of failure.errors) console.error(e);
  else if (failure) console.error(failure);
}

/** Bundles the entries `members` of the package at `root` into one module: the members it built, and whether that module changed. */
async function buildNpmGroup(root: string, members: string[]): Promise<{ built: string[]; changed: boolean }> {
  const lists: string[][] = [];
  const built: string[] = [];
  for (const id of members) {
    const { spec, from, kind } = npmEntries.get(id)!;
    const candidates = await entryCandidates(spec, from, kind);
    if (!candidates.length) {
      noteUnresolved(id, spec, from);
      continue;
    }
    lists.push(candidates);
    built.push(id);
  }
  if (!built.length) return { built, changed: false };
  const gid = (pkgNameAt.get(root) ?? toId(root)) + "~pkg~" + Bun.hash(toId(root)).toString(16).slice(0, 8);
  const requires = new Set<string>();
  const entries = lists.map((list) => list[0]!);
  const result = await Bun.build({
    entrypoints: [...new Set(entries)],
    splitting: true,
    metafile: true,
    format: "esm",
    target: "browser",
    conditions: SVELTE_CONDITIONS,
    naming: { entry: "entry-[hash].js", chunk: "chunk-[hash].js" },
    plugins: [npmShapesPlugin, npmSharePlugin("", root, requires), vuePlugin, packageMaps(SVELTE_CONDITIONS)],
    define: DEFINES,
  });
  if (!result.success) throw new AggregateError(result.logs, "Could not bundle " + root);
  const names = new Map<string, string>();
  for (const [name, output] of Object.entries(result.metafile!.outputs)) {
    const index = output.entryPoint ? entries.indexOf(resolve(output.entryPoint)) : -1;
    names.set("./" + basename(name), index < 0 ? gid + "/" + basename(name) : built[index]!);
  }
  let changed = false;
  for (const asset of result.outputs) {
    const id = names.get("./" + asset.path.split(/[\\/]/).pop()!)!;
    let body = tagModuleNamespaces(await asset.text()).code;
    const imports = moduleReferences(body);
    const deps = new Set(requires);
    for (const ref of imports.reverse()) {
      const target = names.get(ref.spec);
      if (!target) continue;
      deps.add(target);
      const range = ref.dynamic ? ref.argument : ref;
      if (range) body = body.slice(0, range.start) + J(target) + body.slice(range.end);
    }
    npmBare.set(id, [...deps]);
    changed = writeNpmModule(id, "npm dependency from " + toId(root), body) || changed;
    npmShape.set(id, gid);
  }
  for (const [index, file] of entries.entries()) {
    const first = entries.indexOf(file);
    if (first === index) continue;
    const id = built[index]!;
    const from = built[first]!;
    const asset = result.outputs.find((a) => names.get("./" + basename(a.path)) === from)!;
    const hasDefault = new Bun.Transpiler().scan(await asset.text()).exports.includes("default");
    const body = "export * from " + J(from) + ";" + (hasDefault ? "export {default} from " + J(from) + ";" : "");
    npmBare.set(id, [from]);
    npmShape.set(id, gid);
    changed = writeNpmModule(id, "alias of " + from, body) || changed;
  }
  npmGroups.set(root, built);
  return { built, changed };
}

const npmIds = () => Array.from(npmBuilt.keys()).sort();

function wantedNpm(): Set<string> {
  const wanted = new Set<string>();
  const queue: string[] = [];
  for (const list of moduleBare.values()) queue.push(...list);
  for (let id = queue.pop(); id !== undefined; id = queue.pop()) {
    if (wanted.has(id)) continue;
    wanted.add(id);
    queue.push(...(npmBare.get(id) ?? []));
  }
  return wanted;
}

/** `added`: npm modules new to the build; `regrouped`: ones already built that now belong to a new group module (a running app holds the old copy). */
async function syncNpmModules(): Promise<{ added: string[]; regrouped: string[] }> {
  const previous = new Set(npmBuilt.keys());
  const regrouped: string[] = [];
  const tried = new Set<string>();
  /** The modules whose builds queued a worker or worklet: built again when those scripts do not get built. */
  const owners = new Set<string>();
  const queued = () => new Set(DEV_SCRIPTS.pending.values());
  const own = (before: Set<unknown>, ids: readonly string[]) => {
    if ([...DEV_SCRIPTS.pending.values()].some((job) => !before.has(job))) for (const id of ids) owners.add(id);
  };
  try {
    for (let progress = true; progress;) {
      progress = false;
      const wanted = wantedNpm();
      const byRoot = new Map<string, string[]>();
      for (const id of wanted) {
        const root = npmEntries.get(id)?.root;
        if (root) byRoot.set(root, [...(byRoot.get(root) ?? []), id]);
      }
      for (const [root, ids] of byRoot) {
        const known = npmGroups.get(root) ?? [];
        // A member that went away leaves the group as it is; a new one rebuilds it.
        if (ids.length < 2 && !known.length) continue;
        if (ids.every((id) => known.includes(id) && npmBuilt.has(id))) continue;
        const members = Array.from(new Set([...known, ...ids])).sort();
        const key = members.join("\n");
        if (tried.has(key)) continue;
        tried.add(key);
        progress = true;
        const before = new Set(members.filter((id) => npmBuilt.has(id)));
        const shapeBefore = new Map(members.map((id) => [id, npmShape.get(id)]));
        const t0 = Date.now();
        const pending = queued();
        const { built, changed } = await withNpmShaders(
          () => buildNpmGroup(root, members),
          (r) => r.built,
        );
        own(pending, built);
        for (const id of built) {
          if (before.has(id) && (changed || shapeBefore.get(id) !== npmShape.get(id))) regrouped.push(id);
        }
        if (built.length) say(`${stamp()} npm ${built.join(", ")}: bundled together in ${Date.now() - t0} ms`);
      }
      const grouped = (id: string) => {
        const root = npmEntries.get(id)?.root;
        return !!root && npmGroups.has(root);
      };
      const todo = Array.from(wanted)
        .filter((id) => !npmBuilt.has(id) && !tried.has(id) && !grouped(id))
        .sort();
      for (const id of todo) {
        tried.add(id);
        progress = true;
        const t0 = Date.now();
        const pending = queued();
        if (
          !(await withNpmShaders(
            () => buildNpmModule(id),
            (ok) => (ok ? [id] : []),
          ))
        )
          continue;
        own(pending, [id]);
        say(`${stamp()} npm ${id}: ${((npmBuilt.get(id) ?? 0) / 1024) | 0} KB in ${Date.now() - t0} ms`);
      }
    }
    const shaders: Inputs = (npmShadersNow = new Map());
    noteScripts(await bundleScripts(DEV_SHAPES));
    for (const id of owners) {
      if (shaders.size) npmWorkerShaders.set(id, shaders);
      else npmWorkerShaders.delete(id);
    }
  } catch (e) {
    DEV_SCRIPTS.pending.clear();
    for (const id of owners) npmBuilt.delete(id);
    for (const id of regrouped) markChanged(id, "restart");
    throw e;
  } finally {
    npmShadersNow = null;
  }

  const wanted = wantedNpm();
  for (const id of Array.from(npmBuilt.keys())) {
    if (wanted.has(id)) continue;
    npmBuilt.delete(id);
    npmBare.delete(id);
    npmShape.delete(id);
    npmShaders.delete(id);
    npmWorkerShaders.delete(id);
    moduleDeps.delete(id);
    try {
      rmSync(join(MODULES_DIR, encId(id)));
    } catch {}
  }
  for (const [root, members] of npmGroups) if (!members.some((id) => npmBuilt.has(id))) npmGroups.delete(root);
  return {
    added: [...npmBuilt.keys()].filter((id) => !previous.has(id)),
    regrouped: regrouped.filter((id) => npmBuilt.has(id)),
  };
}

const TW4 = installedV4(SK_CONFIG_DIR) ? new Tailwind4(SK_CONFIG_DIR, DIST, WATCH) : null;
const TW_CONFIG = TW4 ? null : findConfig(appRootArg ? APP_ROOT : APP_SRC_DIR, ID_ROOT);
let twCss: string | null = null;

async function buildTailwind(): Promise<boolean> {
  if (!TW_CONFIG) return false;
  const t0 = Date.now();
  const css = pruneVendorPrefixes(await generateTailwind(TW_CONFIG));
  moduleDeps.set(TW_ID, []);
  if (css === twCss) return false;
  twCss = css;
  cssEmitted.set(TW_ID, css);
  writeAtomic(
    join(MODULES_DIR, encId(TW_ID)),
    [
      `// Skathi module: ${TW_ID} (synthetic — Tailwind utilities, generated)`,
      `// source: ${toId(TW_CONFIG)}; do not edit`,
      `__SK__.setCss(${J(TW_ID)}, ${J(css)});`,
      `__SK__.setDeps && __SK__.setDeps(${J(TW_ID)}, []);`,
      defineModule(TW_ID, ""),
    ].join("\n"),
  );
  say(`${stamp()} tailwind: ${(css.length / 1024).toFixed(1)} KB of utilities in ${Date.now() - t0} ms`);
  return true;
}

type Blocks = { src: string; script: string; template: string; styleShape: string; styleText: string };
type Kind = "reload" | "rerender" | "css-only" | "restart";

const prevBlocks = new Map<string, Blocks>(); // abs path -> blocks

function blocksOf(absPath: string, src: string): Blocks {
  if (!absPath.endsWith(".vue")) {
    return { src, script: src, template: "", styleShape: "", styleText: "" };
  }
  let d: SFCDescriptor;
  try {
    d = vueCompiler().parse(src, { filename: absPath }).descriptor;
  } catch {
    return { src, script: src, template: "", styleShape: "", styleText: "" };
  }
  const blockKey = (b: SFCBlock | null) => (b ? JSON.stringify([b.content, b.lang ?? "", b.attrs]) : "");
  return {
    src,
    script: blockKey(d.script) + " " + blockKey(d.scriptSetup),
    template: d.template ? d.template.content : "",
    styleShape: JSON.stringify(d.styles.map((s) => [!!s.scoped, !!s.module, s.lang ?? ""])),
    styleText: d.styles.map((s) => s.content).join(" "),
  };
}

function classify(prev: Blocks | undefined, next: Blocks): Kind | null {
  if (!prev) return "reload"; // new file
  if (prev.src === next.src) return null;
  if (prev.script !== next.script || prev.styleShape !== next.styleShape) return "reload";
  if (prev.template !== next.template) return "rerender";
  // Else whitespace between the blocks, which moves the lines of the source map.
  return "css-only";
}

function scanSources(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    if (name === "node_modules" || name === "dist" || name.startsWith(".")) continue;
    const abs = join(dir, name);
    const st = statSync(abs);
    if (st.isDirectory()) scanSources(abs, out);
    else if (SOURCE_EXT.test(name) && !name.endsWith(".d.ts")) out.push(abs);
  }
  return out.sort();
}

/** The revisions this run published, which the log counts. */
let rev = 0;
/** The last one as the host compares it: above every earlier one, whichever builder of the folder published that. */
let publishedRev = 0;
function nextRevision() {
  rev++;
  publishedRev = Math.max(Date.now(), publishedRev + 1);
}
/** The start-up build is complete, and `sk dev` was told so. */
let started = false;
let vendorRev = 0; // content hash of vendor.js, set by buildVendor()

function projectAssets(vite: Map<string, string>, imports: Map<string, string>): Record<string, string> {
  const { assets, assetsDeclared, publicDir } = assetSettings(readSkConfig() ?? {}, SK_CONFIG_DIR, []);
  const paths = new Map(
    collectAssets(SK_CONFIG_DIR, assets, assetsDeclared, publicDir).files.map(({ key, path }) => [key, path]),
  );
  for (const [key, path] of vite) if (existsSync(path)) paths.set(key, path);
  for (const [key, path] of imports) if (existsSync(path)) paths.set(key, path);
  return Object.fromEntries([...paths].map(([key, path]) => [key, realpathSync(path)]));
}

/** The module files the published manifest names. */
let publishedModules: string[] = [];

/** Whether published output is gone: the running app loads it again at its next reload. */
function outputLost(): boolean {
  if (!publishedModules.length) return false;
  // One listing per folder: this runs every second.
  const wanted = new Map([
    [MODULES_DIR, [...publishedModules]],
    [DIST, ["manifest.json", "vendor.js"]],
  ]);
  for (const path of [...loadedFiles.values()].flat()) {
    const names = wanted.get(dirname(path));
    if (names) names.push(basename(path).toLowerCase());
    else wanted.set(dirname(path), [basename(path).toLowerCase()]);
  }
  for (const [dir, names] of wanted) {
    let present: Set<string>;
    try {
      present = new Set(readdirSync(dir).map((name) => name.toLowerCase()));
    } catch {
      return true;
    }
    if (names.some((name) => !present.has(name))) return true;
  }
  return false;
}

function writeManifest(files: string[]) {
  // Order matters: the host evals modules in order and cssOrder is first-setCss-wins. Tailwind
  // utilities, npm modules, app stylesheets, then component styles; an app stylesheet carrying
  // `@tailwind utilities` makes the synthetic module redundant.
  const wantTw = TW_CONFIG && !appOwnsUtilities();
  const ids = (wantTw ? [TW_ID] : []).concat(cssIds(), npmIds(), files.map(toId));
  const seen = new Set<string>();
  for (const id of ids) {
    const enc = encId(id);
    if (seen.has(enc)) throw new Error(`module filename collision for ${id} -> ${enc}`);
    seen.add(enc);
  }
  const deps: Record<string, string[]> = {};
  for (const id of ids) deps[id] = moduleDeps.get(id) ?? [];
  publishedImports = new Map(DEV_ASSET_FILES);
  writeAtomic(
    join(DIST, "manifest.json"),
    JSON.stringify(
      {
        rev: publishedRev,
        vendorRev,
        entry: toId(ENTRY_ABS),
        appRoot: appRootArg ? APP_ROOT : SK_CONFIG_DIR,
        name: readAppName(),
        version: readAppVersion(),
        runtime: runtimeStamp(),
        ...(readSkConfig()?.memory === "low" && { memory: "low" }),
        ...(typeof readSkConfig()?.gpu === "string" && { gpu: readSkConfig()?.gpu }),
        ...(typeof readSkConfig()?.textRendering === "string" && {
          textRendering: readSkConfig()?.textRendering,
        }),
        shaderModel: readShaderModel(),
        ...(devPermissions() && { permissions: devPermissions() }),
        modules: ids,
        workerModules: [...new Set([...workerModules.values()].flat())].sort(),
        projectAssets: projectAssets(viteFiles, publishedImports),
        assetFiles: Object.fromEntries(
          [...DEV_ASSET_FILES]
            .filter(([key, path]) => key.startsWith("_vn/fs/") && existsSync(path))
            .map(([key, path]): [string, string] => [key, realpathSync(path)])
            .sort(([a], [b]) => a.localeCompare(b)),
        ),
        deps,
        window: readWindowConfig(),
        launch: readLaunchConfig(),
      },
      null,
      2,
    ) + "\n",
  );
  publishedModules = ids.map((id) => encId(id).toLowerCase());
}

const isPublished = (id: string) => publishedModules.includes(encId(id).toLowerCase());

/** Every change of this run, once per module and kind, with the revision that last had it. */
const history = new Map<string, { id: string; kind: Kind; rev: number }>();

function writeChanges(changed: { id: string; kind: Kind }[]) {
  for (const { id, kind } of changed) {
    const key = `${kind} ${id}`;
    history.delete(key);
    history.set(key, { id, kind, rev: publishedRev });
  }
  // Written LAST, and it is the file the host watches: once it is replaced, every module script
  // and the manifest are already on disk. A host that missed a revision finds its changes in `history`.
  writeAtomic(
    join(DIST, "changes.json"),
    JSON.stringify({
      rev: publishedRev,
      vendorRev,
      changed,
      history: [...history.values()].filter((c) => isPublished(c.id)),
    }) + "\n",
  );
}

const KIND_ORDER: readonly Kind[] = ["css-only", "rerender", "reload", "restart"];
/** What was rebuilt since the last revision the host was told of: a pass that fails later publishes none of it. */
const unpublished = new Map<string, Kind>();
function markChanged(id: string, kind: Kind) {
  const before = unpublished.get(id);
  if (!before || KIND_ORDER.indexOf(kind) > KIND_ORDER.indexOf(before)) unpublished.set(id, kind);
}

const stamp = () => `[${new Date().toLocaleTimeString()}]`;

/** What `next`, the module at `abs` as it is now, changes in the running app; null for nothing. */
function changeOf(abs: string, next: Blocks): Kind | null {
  if (workerInputsMoved(abs)) return "restart";
  return inlinedMoved(abs) ? "reload" : classify(prevBlocks.get(abs), next);
}

async function fullBuild(reason: string) {
  const retagged = refreshElements();
  // The app keeps running unless vendor.js changed, so it still has to hear of what changed since the last revision.
  if (started) {
    for (const abs of scanSources(APP_SRC_DIR)) {
      const kind =
        retagged && abs.endsWith(".vue") ? "restart" : changeOf(abs, blocksOf(abs, readFileSync(abs, "utf8")));
      if (kind) markChanged(toId(abs), kind);
    }
    for (const id of npmShaders.keys()) if (moved(npmShaders, id)) markChanged(id, "reload");
    for (const id of npmWorkerShaders.keys()) if (moved(npmWorkerShaders, id)) markChanged(id, "restart");
  }
  DEV_ASSET_FILES.clear();
  ensureDirs();
  const t0 = Date.now();
  const bytes = await buildVendor(); // also refreshes vendorRev
  const files = scanSources(APP_SRC_DIR);
  const ids = new Set(files.map(toId));
  if (!started) {
    pruneModuleMaps();
    await refreshViteFiles(files);
  }
  prevBlocks.clear();
  moduleDeps.clear();
  moduleBare.clear();
  npmBuilt.clear(); // force a rewrite: the module files may not exist yet
  npmBare.clear();
  npmEntries.clear();
  npmGroups.clear();
  npmShape.clear();
  npmShaders.clear();
  npmWorkerShaders.clear();
  npmHash.clear();
  appKeys.clear();
  pkgNameAt.clear();
  cssModules.clear();
  cssEmitted.clear();
  moduleInlined.clear();
  moduleWorkerInputs.clear();
  loadedFiles.clear();
  SHAPE_NOTES.clear();
  twCss = null; // ditto
  await buildTailwind();
  for (const abs of files) {
    const src = await Bun.file(abs).text();
    await buildModule(abs, ids);
    prevBlocks.set(abs, blocksOf(abs, src));
  }
  const npm = await syncNpmModules(); // needs every module's `require`s to be known first
  for (const id of npm.added) if (!isPublished(id)) markChanged(id, "reload");
  await syncCssModules(); // ditto: discovered while scanning each module's body
  nextRevision();
  writeManifest(files);
  const changed = Array.from(unpublished, ([id, kind]) => ({ id, kind })).filter((c) => isPublished(c.id));
  writeChanges(started ? changed : []);
  if (started) scheduleViteRefresh(files);
  else {
    started = true;
    process.send?.(STARTUP_BUILT);
  }
  unpublished.clear();
  cssPublished = new Map(cssEmitted);
  const npmBytes = Array.from(npmBuilt.values()).reduce((a, b) => a + b, 0);
  say(
    `${stamp()} full build (${reason}): vendor ${(bytes / 1024) | 0} KB + ${files.length} modules` +
      (npmBuilt.size ? ` + ${npmBuilt.size} npm (${(npmBytes / 1024) | 0} KB)` : "") +
      (TW_CONFIG ? ` + tailwind (${toId(TW_CONFIG)})` : "") +
      // Cross-package `defineProps<T>()` silently depends on this; say so once per build.
      (APP_TS && compiler ? " [ts type resolution on]" : "") +
      ` in ${Date.now() - t0} ms`,
  );
  for (const [what, n] of SHAPE_NOTES) say(`${stamp()} ${what}: ${n}`);
  SHAPE_NOTES.clear(); // an incremental pass rebuilds one file: its counts would mislead
}

/** A bundle that fails says only that it did; its errors say why. */
const failureText = (e: unknown): string =>
  e instanceof AggregateError ? [e, ...(e.errors as unknown[])].map(String).join("\n") : String(e);

async function incrementalBuild() {
  // Every template is compiled with the list.
  if (refreshElements()) {
    elements = undefined;
    return fullBuild(`${NATIVE_ELEMENTS_FILE} changed`);
  }
  ensureDirs();
  const files = scanSources(APP_SRC_DIR);
  const ids = new Set(files.map(toId));
  let structural = false;

  for (const abs of files) {
    const src = await Bun.file(abs).text();
    const next = blocksOf(abs, src);
    const isNew = !prevBlocks.has(abs);
    const kind = changeOf(abs, next);
    if (!kind) {
      prevBlocks.set(abs, next);
      continue;
    }
    if (isNew) structural = true;
    try {
      await buildModule(abs, ids);
    } catch (e) {
      fail(`${stamp()} ${failureText(e)}`);
      return; // nothing is published; the app keeps running the last good build
    }
    prevBlocks.set(abs, next);
    markChanged(toId(abs), kind);
  }

  const alive = new Set(files);
  for (const abs of Array.from(prevBlocks.keys())) {
    if (alive.has(abs)) continue;
    prevBlocks.delete(abs);
    moduleDeps.delete(toId(abs));
    moduleBare.delete(toId(abs));
    moduleInlined.delete(abs);
    moduleWorkerInputs.delete(abs);
    unpublished.delete(toId(abs));
    try {
      rmSync(join(MODULES_DIR, encId(toId(abs))));
    } catch {}
    structural = true;
  }

  for (const id of new Set([...npmShaders.keys(), ...npmWorkerShaders.keys()])) {
    const restarts = moved(npmWorkerShaders, id);
    if (!restarts && !moved(npmShaders, id)) continue;
    npmShaders.delete(id);
    npmWorkerShaders.delete(id);
    npmBuilt.delete(id);
    if (restarts) markChanged(id, "restart");
  }
  const npm = await syncNpmModules();
  for (const id of npm.added) markChanged(id, "reload");
  for (const id of npm.regrouped) markChanged(id, "restart");
  if (npm.added.length || npm.regrouped.length) structural = true;

  // Always re-run Tailwind: any content file can add a utility, and a stylesheet that went
  // through Tailwind is re-emitted on the same signal.
  await syncCssModules();

  if (!unpublished.size && !structural) return;
  const changed = Array.from(unpublished, ([id, kind]) => ({ id, kind }));
  nextRevision();
  writeManifest(files);
  writeChanges(changed);
  scheduleViteRefresh(files);
  unpublished.clear();
  cssPublished = new Map(cssEmitted);
  say(
    `${stamp()} ${C.green(`rev ${rev}`)}: ` +
      (changed.map((c) => `${c.kind} ${c.id}`).join(", ") || "module set changed"),
  );
}

const cssWarnings = new CssWarnings({
  root: appRootArg ? APP_ROOT : SK_CONFIG_DIR,
  allow: parseCheckConfig(readSkConfig()?.check).allow,
  tailwind: !!TW4 || TW_CONFIG !== null,
});

const frameworkWarnings = new FrameworkWarnings({
  root: appRootArg ? APP_ROOT : SK_CONFIG_DIR,
  allow: parseCheckConfig(readSkConfig()?.check).allow,
});

/** CSS the engine does not apply and Vue or Svelte features that do not work, in the files that changed; each once per session. */
function reportCss() {
  const advisory = TW4?.advisory();
  if (advisory) devAdvise(advisory);
  const components = [...prevBlocks.keys()].filter((f) => /\.(vue|svelte)$/i.test(f));
  for (const d of cssWarnings.update([...components, ...styleSheets])) warn(`${stamp()} ${diagnosticLine(d)}`);
  for (const d of frameworkWarnings.update(prevBlocks.keys())) warn(`${stamp()} ${diagnosticLine(d)}`);
  writeDevDiagnostics();
}

/** The current CSS and framework findings, for the inspector's Issues panel. */
function writeDevDiagnostics() {
  const root = appRootArg ? APP_ROOT : SK_CONFIG_DIR;
  const diagnostics = [...cssWarnings.all, ...frameworkWarnings.all].map((d) => ({
    code: d.code,
    severity: d.severity,
    message: d.message,
    help: d.help,
    file: join(root, d.file),
    line: d.range.start.line + 1,
    column: d.range.start.character + 1,
  }));
  writeAtomic(
    join(DIST, "diagnostics.json"),
    JSON.stringify({ schema: "skathi.dev-diagnostics", version: 1, diagnostics }) + "\n",
  );
}

if (!WATCH) {
  await fullBuild("startup").then(reportCss, (e) => {
    console.error(e);
    process.exit(1);
  });
} else {
  const { watch, watchFile, unwatchFile } = await import("fs");
  let timer: ReturnType<typeof setTimeout> | undefined;
  /** Why the next pass builds everything: until one full build succeeds, the output is a previous run's. */
  let full: string | null = "startup";
  let passing = false;
  let again = false;
  const polled = new Set<string>();
  const externalStyles = new Set<string>();
  function watchSources() {
    if (TW4)
      for (const path of [...styleSheets, ...TW4.takeSources()]) {
        const rel = relative(APP_SRC_DIR, path);
        if ((rel.startsWith("..") || isAbsolute(rel)) && !externalStyles.has(path)) {
          externalStyles.add(path);
          watchFile(path, { interval: 500 }, () => schedule(false)("change", path));
        }
      }
    if (!POLLS) return;
    for (const file of polled) {
      if (prevBlocks.has(file)) continue;
      unwatchFile(file);
      polled.delete(file);
    }
    for (const file of prevBlocks.keys()) {
      if (polled.has(file)) continue;
      polled.add(file);
      watchFile(file, { interval: 2000 }, () => {
        try {
          if (prevBlocks.get(file)?.src === readFileSync(file, "utf8")) return;
        } catch {
          // A removed source also changes the module graph.
        }
        schedule(false)("change", file);
      });
    }
  }
  const build = async () => {
    if (!full && outputLost()) full = "compiled output was deleted";
    const reason = full;
    full = null;
    compilerMissing = false;
    try {
      if (reason) await fullBuild(reason);
      else await incrementalBuild();
    } catch (e) {
      full ??= reason;
      if (started) fail(`${stamp()} ${failureText(e)}`);
      else {
        console.error(e);
        process.send?.(compilerMissing ? STARTUP_NO_COMPILER : STARTUP_FAILED);
      }
      return;
    }
    try {
      watchSources();
      reportCss();
    } catch (e) {
      fail(`${stamp()} ${failureText(e)}`);
    }
  };
  /** One pass at a time: a pass collects what the module being built reads in shared state. */
  const pass = async () => {
    again = true;
    if (passing) return;
    passing = true;
    while (again) {
      again = false;
      await build();
      shaderWatch?.refresh();
    }
    passing = false;
  };
  const schedule = (isRuntime: boolean) => (_evt: string, file: string | null) => {
    const name = String(file ?? "");
    if (name.endsWith(".tmp")) return;
    // The output can be inside the source root, and each pass writes there.
    if (!isRuntime && name && inside(resolve(APP_SRC_DIR, name), DIST)) return;
    if (isRuntime) full ??= "runtime source changed";
    else if (name) TW4?.changed(resolve(APP_SRC_DIR, name));
    clearTimeout(timer);
    timer = setTimeout(() => void pass(), 60);
  };
  // Before the start-up build: an edit it did not see is built after it.
  watch(APP_SRC_DIR, { recursive: true }, schedule(false));
  watch(RUNTIME_SRC_DIR, { recursive: true }, schedule(true));
  shaderWatch = watchFiles((file) => schedule(false)("change", file), {
    covered: (dir) => inside(dir, APP_SRC_DIR),
    onError: (e) => devAdvise(`cannot watch the app's shaders: ${String(e)}`),
  });
  await pass();
  const watched = [APP_SRC_DIR, RUNTIME_SRC_DIR];
  if (TW_CONFIG) {
    // The config lives outside the source tree: one non-recursive watch on its directory,
    // filtered to the config file.
    const configDir = dirname(TW_CONFIG);
    const configName = relative(configDir, TW_CONFIG);
    watch(configDir, { recursive: false }, (evt, file) => {
      if (String(file ?? "") !== configName) return;
      schedule(false)(evt, file);
    });
    watched.push(TW_CONFIG);
  }
  console.log(`${C.green("watching")} ${C.dim(watched.join(", "))}`);
  // A restore can fail while the deletion is still going on, so it is tried a few times.
  let restores = 0;
  setInterval(() => {
    if (passing) return;
    if (!outputLost()) restores = 0;
    else if (restores++ < 5) void pass();
  }, 1000);
  // SK_OWNER_PID: exit once the process that started the watcher is gone, however it ended (the
  // host does the same, crates/sk-app/src/owner.rs).
  const owner = Number(process.env.SK_OWNER_PID);
  if (Number.isInteger(owner) && owner > 0) {
    setInterval(() => {
      try {
        process.kill(owner, 0);
      } catch (e) {
        if ((e as NodeJS.ErrnoException).code === "ESRCH") process.exit(0);
      }
    }, 1000);
  }
}
