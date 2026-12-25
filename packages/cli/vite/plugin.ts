import { packageSubpath } from "../package-maps";
import { appModuleError, normalizeModuleThis } from "../esm";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import type { Api as VuePluginApi } from "@vitejs/plugin-vue";
import {
  build as viteBuild,
  normalizePath,
  type Alias,
  type BuildOptions,
  type ConfigEnv,
  type Plugin,
  type PluginOption,
  type Rolldown,
  type UserConfig,
} from "vite";
import { bundlePart, type BundlePart } from "../check/graph";
import { rewriteMap, type Edit, type RawSourceMap } from "../sourcemap";
import type { AssetURLOptions, AssetURLTagConfig } from "vue/compiler-sfc";
import { protectHapticPatterns } from "../haptic-patterns";
import { checkElementNames, customElementTest, nativeElements } from "../native-elements";
import type { SigningSourceGuard } from "../cli/signing-files";
import {
  appVue,
  DOM_ENTRY,
  NATIVE_MODULES_ENTRY,
  RUNTIME_ENTRY,
  RUNTIME_SRC_DIR,
  sfcCompiler,
  STD_MODULES,
  stdModuleFile,
  workerModuleFile,
} from "../runtime-path";
import {
  moduleWorkerScript,
  rewriteWorkerUrls,
  rewriteWorkletUrls,
  SCRIPT_LABEL,
  withArticle,
  scriptAsset,
  sharedWorkerStubModule,
  stubSharedWorkerUrls,
  TEMPLATE_ASSET_URLS,
  templateJsonUrls,
  tomlError,
  tomlModule,
  wasmStubModule,
  workerConstructorModule,
  type ScriptKind,
} from "../vitecompat";
import type { ShaderImports } from "../effects/gpu-shader";
import type { IntrinsicsLowering } from "../intrinsics";

import type { NativeVitePluginOptions } from "./public";
export type { NativeVitePluginOptions } from "./public";

const NATIVE = "\0skathi:native:";
const HOST_STD = "\0skathi:host-std:";

/** The app's edition and the `skathi:*` names beyond Skathi's own its host serves; "any" when it may serve any. */
export interface HostStdModules {
  edition: string;
  served: readonly string[] | "any";
  intrinsics?: IntrinsicsLowering | undefined;
}

function foldIntrinsics(pass: IntrinsicsLowering): Plugin {
  return {
    name: "skathi:intrinsics",
    enforce: "post",
    async transform(code, id) {
      if (!code.includes("skathi:intrinsics")) return null;
      const file = sourceFile(id);
      if (!file || !/\.(?:[cm]?[jt]sx?|vue|svelte)$/.test(file)) return null;
      const target = await this.resolve("skathi:intrinsics", id);
      if (!target || target.external || resolve(target.id) !== resolve(stdModuleFile("skathi:intrinsics"))) return null;
      const edits: Edit[] = [];
      const lowered = pass.lower(file, code, edits);
      return lowered === null ? null : { code: lowered, map: rewriteMap(id, code, lowered, edits) };
    },
  };
}

const escapeRegExp = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const moduleAlias = (alias: Alias) => alias.find instanceof RegExp && /^\^(?:skathi|native):/.test(alias.find.source);
const MODULE_SPEC = /^(?:skathi|native):/;
const SCRIPT_ENTRY = "\0skathi:script-entry:";
const SVELTE_CSS = "?skathi-svelte.css";
const DEFAULT_VUE = Symbol.for("@skathi-native/cli/default-vue-plugin");
const OWN_PLUGINS = new Set(["skathi:modules", "skathi:package-maps", "skathi:svelte", "skathi:template-assets"]);

/** A worker or worklet bundle a Vite build emitted under `key`, and the modules in it. */
export interface ViteBuiltScript {
  kind: ScriptKind;
  key: string;
  file: string;
  inputs: string[];
  bundle?: BundlePart;
  /** Of a worker: its script, and the bundler's code in it with the map of that. */
  mapped?: { script: string; code: string; map: RawSourceMap };
}

export function viteBundlePart(chunk: Rolldown.OutputChunk, outDir: string, inputs: Iterable<string>): BundlePart {
  return bundlePart(chunk.code, chunk.map, inputs, (id) => sourceFile(resolve(outDir, dirname(chunk.fileName), id)));
}

export function sourceFile(id: string): string | null {
  const file = id.split("?", 1)[0]!;
  return isAbsolute(file) && existsSync(file) ? resolve(file) : null;
}

async function defaultVuePlugin(): Promise<Plugin> {
  const shipped = new URL("../dist/vue-adapter.mjs", import.meta.url);
  const specifier = existsSync(shipped) ? shipped.href : "@vitejs/plugin-vue";
  const { default: vue } = (await import(specifier)) as typeof import("@vitejs/plugin-vue");
  return vue();
}

export async function collectPlugins(options: PluginOption[], out: Plugin[]): Promise<void> {
  for (const option of options) {
    const plugin = await option;
    if (Array.isArray(plugin)) await collectPlugins(plugin, out);
    else if (plugin && !OWN_PLUGINS.has(plugin.name) && !(DEFAULT_VUE in plugin)) out.push(plugin);
  }
}

export function frameworkPlugin(plugin: Plugin): boolean {
  return (
    plugin.name === "vite:vue" ||
    plugin.name === "vite-plugin-svelte" ||
    plugin.name.startsWith("vite-plugin-svelte:") ||
    plugin.name.startsWith("@tailwindcss/vite:generate:")
  );
}

type CompilerFilter = (config: UserConfig, env: ConfigEnv) => boolean;

function compilerFilter(plugin: Plugin): CompilerFilter {
  const apply = plugin.apply;
  if (typeof apply !== "function") return (_config, env) => !apply || apply === env.command;
  // The SDK and Vite must use the same decision for the same config evaluation.
  const results = new WeakMap<ConfigEnv, boolean>();
  plugin.apply = (config, env) => {
    let result = results.get(env);
    if (result === undefined) {
      result = apply(config, env);
      results.set(env, result);
    }
    return result;
  };
  return plugin.apply;
}

function templateAssets(options: boolean | AssetURLTagConfig | AssetURLOptions | undefined) {
  if (options === false) return false;
  if (!options || options === true) return { ...TEMPLATE_ASSET_URLS, includeAbsolute: false };
  const isTagMap = Object.values(options).some(Array.isArray);
  const settings = isTagMap ? {} : (options as AssetURLOptions);
  const tags = isTagMap ? (options as AssetURLTagConfig) : settings.tags;
  return { includeAbsolute: false, ...settings, tags: { ...TEMPLATE_ASSET_URLS.tags, ...tags } };
}

function configureVue(plugin: Plugin, { appRoot, elementsDir }: NativeVitePluginOptions): void {
  const api = plugin.api as VuePluginApi | undefined;
  if (!api?.options)
    throw new Error("The configured Vue plugin must expose compiler options. Install @vitejs/plugin-vue 6.");
  const options = api.options;
  const compiler = options.compiler || sfcCompiler(appRoot);
  const original = options.template?.compilerOptions;
  const elements = nativeElements(elementsDir ?? join(appRoot, "src"));
  const isElement = customElementTest(elements);
  api.options = {
    ...options,
    compiler: {
      ...compiler,
      compileScript(descriptor, script) {
        const compiled = compiler.compileScript(descriptor, script);
        checkElementNames(descriptor, compiled, elements, normalizePath(relative(appRoot, descriptor.filename)));
        return compiled;
      },
      async compileStyleAsync(input) {
        const protectedStyle = protectHapticPatterns(input.source);
        const result = await compiler.compileStyleAsync({ ...input, source: protectedStyle.css });
        return { ...result, code: protectedStyle.restore(result.code) };
      },
    },
    template: {
      ...options.template,
      transformAssetUrls: templateAssets(options.template?.transformAssetUrls),
      compilerOptions: {
        // A kept comment makes a comment-first template a fragment root, which loses the parent's scope id.
        comments: false,
        ...original,
        hoistStatic: false,
        isCustomElement: (tag) => isElement(tag) || !!original?.isCustomElement?.(tag),
      },
    },
  };
}

function signingSources(appRoot: string, guard: SigningSourceGuard): Plugin {
  let publicDir = "";
  return {
    name: "skathi:signing-files",
    enforce: "pre",
    config(config) {
      const limit = config.build?.assetsInlineLimit;
      if (typeof limit === "number") return;
      return {
        build: {
          assetsInlineLimit(file, bytes) {
            // Force Vite to retain the source filename for the rejection in generateBundle.
            return guard.allows(file) ? limit?.(file, bytes) : false;
          },
        },
      };
    },
    configResolved(config) {
      publicDir = config.publicDir;
    },
    load: {
      order: "pre",
      handler(id) {
        const file = sourceFile(id);
        if (file) guard.checkSource(file);
        if (publicDir && id.startsWith("/")) {
          const publicFile = sourceFile(join(publicDir, id));
          if (publicFile) guard.checkSource(publicFile);
        }
        return null;
      },
    },
    generateBundle: {
      order: "post",
      handler(_, bundle) {
        for (const output of Object.values(bundle)) {
          if (output.type === "chunk") guard.checkInline(output.code);
          else {
            for (const name of output.originalFileNames) guard.checkSource(resolve(appRoot, name));
            guard.checkBytes(output.source);
            if (typeof output.source === "string") guard.checkInline(output.source);
            else if (output.fileName.endsWith(".css")) guard.checkInline(new TextDecoder().decode(output.source));
          }
        }
      },
    },
  };
}

function nativeModules(
  options: NativeVitePluginOptions,
  guard?: SigningSourceGuard,
  hostStd: HostStdModules = { edition: "desktop", served: [] },
  built?: ViteBuiltScript[],
  shaders?: ShaderImports,
): Plugin {
  const installedVue = appVue(options.appRoot);
  const stubs = new Map<string, string>();
  const files = {
    "@skathi-native/runtime": installedVue ? RUNTIME_ENTRY : DOM_ENTRY,
    "@skathi-native/runtime/svelte": join(RUNTIME_SRC_DIR, "svelte.ts"),
    "@skathi-native/runtime/svelte-renderer": join(RUNTIME_SRC_DIR, "svelte-renderer.ts"),
    ...Object.fromEntries(STD_MODULES.map((name) => [`skathi:${name}`, stdModuleFile(`skathi:${name}`)])),
    ...(installedVue && { vue: RUNTIME_ENTRY, "@vue/runtime-core": installedVue.runtimeCore }),
    ...options.aliases,
  };
  const alias: Alias[] = Object.entries(files).map(([name, file]) => ({
    find: new RegExp("^" + escapeRegExp(name) + "$"),
    replacement: normalizePath(file),
  }));
  alias.unshift({ find: /^native:(.+)$/, replacement: NATIVE + "$1.cjs" });
  if (hostStd.served === "any") alias.push({ find: /^skathi:(.+)$/, replacement: HOST_STD + "$1.cjs" });
  else {
    for (const name of hostStd.served)
      alias.push({ find: new RegExp("^skathi:" + escapeRegExp(name) + "$"), replacement: `${HOST_STD}${name}.cjs` });
  }
  const isToml = (id: string) => /\.toml$/i.test(id) && !id.startsWith("\0");
  const isSlang = (id: string) => /\.slang$/i.test(id) && !id.startsWith("\0");
  const loadShader = (context: { error(e: { id: string; message: string }): never }, id: string) => {
    if (!shaders)
      context.error({
        id,
        message:
          "this Vite build cannot compile a window.gpu shader (.slang): build the app with sk dev or sk build, which compile .slang imports",
      });
    return shaders.load(id);
  };
  /** A `.toml` import: `TOML.parse` of its text, or where the text is not TOML. */
  const loadToml = async (
    id: string,
  ): Promise<
    { code: string } | { error: { message: string; id: string; loc?: { file: string; line: number; column: number } } }
  > => {
    const text = await readFile(id, "utf8");
    const module = tomlModule(text);
    if (module.loader === "js") return { code: module.contents };
    const at = await tomlError(id, text);
    return {
      error: {
        message: `${normalizePath(relative(options.appRoot, id))}:${at?.line ?? 1}:${at?.column ?? 1}: ${at?.message ?? "invalid TOML"}`,
        id,
        ...(at && { loc: { file: id, line: at.line, column: at.column } }),
      },
    };
  };
  type Script = Pick<ViteBuiltScript, "inputs" | "bundle" | "mapped"> & { code: string };
  const jobs = new Map<string, { file: string; kind: ScriptKind; job: Promise<Script> }>();
  let scriptBuild: Pick<UserConfig, "define"> & { minify: BuildOptions["minify"]; alias: Alias[]; sourcemap: boolean } =
    {
      minify: true,
      alias: [],
      sourcemap: false,
    };
  // A worker or worklet scope evaluates one classic script, so each is built on its own and emitted as an asset.
  const bundleScript = async (file: string, kind: ScriptKind): Promise<Script> => {
    const name = normalizePath(relative(options.appRoot, file));
    const { minify, define, alias: aliases } = scriptBuild;
    const module = kind === "module-worker";
    const worker = kind !== "worklet";
    const outDir = join(options.appRoot, "dist");
    let chunk: Rolldown.OutputChunk;
    try {
      const result = await viteBuild({
        // A worker resolves `skathi:` and `native:` itself: only some of them exist there.
        resolve: { alias: worker ? aliases.filter((a) => !moduleAlias(a)) : aliases },
        define: kind === "worklet" ? (define ?? {}) : { ...define, "import.meta.url": "self.location.href" },
        configFile: false,
        root: options.appRoot,
        plugins: [
          ...(guard ? [signingSources(options.appRoot, guard)] : []),
          packageMapPlugin(),
          scriptPlugin(module ? file : null, kind === "worker" ? file : null, worker),
          ...(worker && hostStd.intrinsics ? [foldIntrinsics(hostStd.intrinsics)] : []),
        ],
        logLevel: "silent",
        build: {
          write: false,
          outDir,
          sourcemap: scriptBuild.sourcemap ? "hidden" : false,
          minify: minify ?? true,
          copyPublicDir: false,
          rolldownOptions: {
            input: module ? SCRIPT_ENTRY : file,
            output: { format: module ? "es" : "iife", entryFileNames: "script.js", codeSplitting: false },
          },
        },
      });
      if (Array.isArray(result) || !("output" in result)) throw new Error("the build produced no script");
      const chunks = result.output.flatMap((out) => (out.type === "chunk" ? [out] : []));
      if (chunks.length !== 1) throw new Error("it did not build into one script");
      chunk = chunks[0]!;
      const assets = result.output.filter((out) => out.type !== "chunk" && out.fileName !== chunk.sourcemapFileName);
      if (assets.length)
        throw new Error(
          `it imports a file that is not script or JSON (${assets.map((out) => out.fileName).join(", ")}), ` +
            `and a script built apart from the app has nowhere to load one from`,
        );
    } catch (error) {
      throw new Error(
        `${name}: the ${SCRIPT_LABEL[kind]} did not bundle: ${error instanceof Error ? error.message : String(error)}\n` +
          `${withArticle(SCRIPT_LABEL[kind], true)} is built into one self-contained script, so everything it imports must be inlinable.`,
      );
    }
    const code = module ? moduleWorkerScript(chunk.code) : chunk.code;
    if (module) {
      try {
        new Function(code);
      } catch (error) {
        throw new Error(
          `${name}: the module worker's bundle is not a script a worker can evaluate: ${(error as Error).message}`,
        );
      }
    }
    const inputs = Object.keys(chunk.modules).flatMap((id) => {
      const source = sourceFile(id);
      return source ? [source] : [];
    });
    const map =
      worker && chunk.map ? { script: code, code: chunk.code, map: { ...chunk.map, version: 3 as const } } : null;
    return {
      code,
      inputs,
      ...(built && { bundle: viteBundlePart(chunk, outDir, inputs) }),
      ...(built && map && { mapped: map }),
    };
  };
  /** The URL of a script's bundle; the bundle is built in the background and emitted with the app's. */
  const scriptUrl = (file: string, kind: ScriptKind): string => {
    const path = resolve(file);
    const { key, url } = scriptAsset(path, options.appRoot, kind);
    if (!jobs.has(key)) {
      const job = bundleScript(path, kind);
      // Awaited in generateBundle; until then a failure must not count as unhandled.
      job.catch(() => {});
      jobs.set(key, { file: path, kind, job });
    }
    return url;
  };
  const resolveScript = async (
    resolveFile: (path: string, importer: string | undefined) => Promise<{ id: string; external?: unknown } | null>,
    id: string,
    importer: string | undefined,
  ): Promise<string | null | undefined> => {
    if (!/[?&](?:sharedworker|worker|worklet)(?:[=&]|$)/i.test(id)) return undefined;
    const [path, query] = id.split("?", 2);
    if (!path) return null;
    const params = new Set(new URLSearchParams(query).keys());
    if (!params.has("worker") && !params.has("sharedworker") && !params.has("worklet")) return undefined;
    const file = await resolveFile(path, importer);
    if (!file || file.external) return null;
    const virtual = "\0skathi:stub:" + encodeURIComponent(file.id + "?" + (query ?? "")) + ".js";
    const name = normalizePath(relative(options.appRoot, file.id));
    if (params.has("sharedworker")) stubs.set(virtual, sharedWorkerStubModule(name, params.has("url")));
    else if (params.has("worker")) {
      const url = scriptUrl(file.id, "module-worker");
      stubs.set(virtual, params.has("url") ? `export default ${JSON.stringify(url)};\n` : workerConstructorModule(url));
    } else stubs.set(virtual, `export default ${JSON.stringify(scriptUrl(file.id, "worklet"))};\n`);
    return virtual;
  };
  const transformScripts = (code: string, id: string): string | null => {
    if (!/\.(?:[cm]?[jt]sx?|vue|svelte)(?:\?|$)/.test(id)) return null;
    const file = id.split("?", 1)[0]!;
    const name = normalizePath(relative(options.appRoot, file));
    const from = dirname(file);
    let out = code;
    // A Vite asset URL would read import.meta.url before the constructor can report the unsupported worker.
    if (out.includes("SharedWorker")) out = stubSharedWorkerUrls(out, name, false)?.code ?? out;
    // Vite's own asset URL would emit the script's source as written, not a script its scope can run.
    if (out.includes("Worker")) {
      out =
        rewriteWorkerUrls(out, name, (spec, module) => {
          const abs = resolve(from, spec);
          return existsSync(abs) ? JSON.stringify(scriptUrl(abs, module() ? "module-worker" : "worker")) : null;
        })?.code ?? out;
    }
    out = rewriteWorkletUrls(out, (spec) => JSON.stringify(scriptUrl(resolve(from, spec), "worklet")))?.code ?? out;
    return out === code ? null : out;
  };
  /**
   * The plugin of a script's own build: its nested workers, a module worker's entry, which exports nothing,
   * and a classic worker's, whose top-level `this` is the worker's global.
   */
  const scriptPlugin = (entry: string | null, classic: string | null, worker: boolean): Plugin => ({
    name: "skathi:scripts",
    enforce: "pre",
    async resolveId(id, importer) {
      if (entry && id === SCRIPT_ENTRY) return id;
      if (worker && MODULE_SPEC.test(id)) {
        const from = importer && sourceFile(importer);
        return normalizePath(workerModuleFile(id, from ? normalizePath(relative(options.appRoot, from)) : ""));
      }
      return (await resolveScript((path, from) => this.resolve(path, from, { skipSelf: true }), id, importer)) ?? null;
    },
    async load(id) {
      if (entry && id === SCRIPT_ENTRY) return `import ${JSON.stringify(normalizePath(entry))};\n`;
      if (isSlang(id)) {
        if (!worker)
          this.error({
            id,
            message:
              "an audio worklet module cannot import a window.gpu shader: it has no WebGPU, so import the .slang file on the page or in a worker and load it there",
          });
        return loadShader(this, id);
      }
      if (worker && isToml(id)) {
        const toml = await loadToml(id);
        if ("error" in toml) this.error(toml.error);
        else return toml.code;
      }
      return stubs.get(id) ?? null;
    },
    transform(code, id) {
      const file = id.split("?", 1)[0]!;
      const own = classic && resolve(file) === resolve(classic) ? normalizeModuleThis(code, file, "globalThis") : null;
      const out = transformScripts(own ?? code, id) ?? own;
      return out === null ? null : { code: out, map: rewriteMap(id, code, out) };
    },
  });
  return {
    name: "skathi:modules",
    enforce: "pre",
    config: {
      order: "post",
      handler() {
        return {
          resolve: { alias, dedupe: ["svelte", "vue-router", "pinia"] },
          ...(options.nativeSvelte && {
            environments: {
              client: { resolve: { conditions: ["svelte-custom-renderer", "browser", "module", "production"] } },
            },
          }),
        };
      },
    },
    configResolved: {
      order: "pre",
      handler(config) {
        scriptBuild = {
          minify: config.build.minify,
          sourcemap: !!built && !!config.build.sourcemap,
          define: config.define ?? {},
          alias: [...config.resolve.alias],
        };
        if (installedVue) {
          for (const plugin of config.plugins) if (plugin.name === "vite:vue") configureVue(plugin, options);
        }
      },
    },
    async generateBundle(output) {
      if (output.format !== "es")
        this.error("Skathi supports only ES modules (ESM). Set the Vite output format to es.");
      // A script's build can start more (a nested worker), so this runs until every one is in.
      const emitted = new Set<string>();
      for (;;) {
        const open = [...jobs].filter(([key]) => !emitted.has(key));
        if (!open.length) break;
        for (const [key, { file, kind, job }] of open) {
          const { code, ...script } = await job;
          emitted.add(key);
          this.emitFile({ type: "asset", fileName: key, source: code });
          built?.push({ kind, key, file, ...script });
        }
      }
    },
    moduleParsed(info) {
      const error = appModuleError(info.id, info.inputFormat);
      if (error && sourceFile(info.id)) this.error({ id: info.id, message: error });
    },
    async resolveId(id, importer) {
      if (id.startsWith(NATIVE) || id.startsWith(HOST_STD)) return id;
      const script = await resolveScript((path, from) => this.resolve(path, from, { skipSelf: true }), id, importer);
      if (script !== undefined) return script;
      const [path, query] = id.split("?", 2);
      if (!path?.toLowerCase().endsWith(".wasm")) return null;
      const file = await this.resolve(path, importer, { skipSelf: true });
      if (!file || file.external) return null;
      const virtual = "\0skathi:stub:" + encodeURIComponent(file.id + "?" + (query ?? "")) + ".js";
      stubs.set(
        virtual,
        wasmStubModule(normalizePath(relative(options.appRoot, file.id)), new Set(new URLSearchParams(query).keys())),
      );
      return virtual;
    },
    async load(id) {
      if (isSlang(id)) return loadShader(this, id);
      if (isToml(id)) {
        const toml = await loadToml(id);
        if ("error" in toml) this.error(toml.error);
        else return toml.code;
      }
      const entry = JSON.stringify(normalizePath(NATIVE_MODULES_ENTRY));
      if (id.startsWith(HOST_STD)) {
        const name = id.slice(HOST_STD.length, -".cjs".length);
        return `module.exports = require(${entry}).hostStdModuleOrStandIn(${JSON.stringify(name)}, ${JSON.stringify(hostStd.edition)});`;
      }
      if (!id.startsWith(NATIVE)) return stubs.get(id);
      const name = id.slice(NATIVE.length, -".cjs".length);
      return `module.exports = require(${entry}).nativeModule(${JSON.stringify(name)});`;
    },
    transform(code, id) {
      const out = transformScripts(code, id);
      return out === null ? null : { code: out, map: rewriteMap(id, code, out) };
    },
  };
}

function packageMapPlugin(): Plugin {
  return {
    name: "skathi:package-maps",
    enforce: "pre",
    async resolveId(id, importer, options) {
      if (!importer || !isAbsolute(importer)) return;
      const config = this.environment.config;
      const conditions = config.resolve.conditions.map((c) =>
        c === "development|production" ? (config.isProduction ? "production" : "development") : c,
      );
      const [spec] = id.split("?", 1);
      const path = packageSubpath(spec!, dirname(importer), conditions, options.kind);
      if (!path) return null;
      const target = normalizePath(path) + id.slice(spec!.length);
      return (await this.resolve(target, importer, { skipSelf: true })) ?? target;
    },
  };
}

function nativeSveltePlugin(options: NativeVitePluginOptions, configured?: Plugin): Plugin {
  if (configured) {
    const restoreStyles = new Map<string, (css: string) => string>();
    return {
      name: "skathi:svelte",
      enforce: "pre",
      configResolved: {
        order: "post",
        handler() {
          const api = configured.api as
            { options?: { emitCss?: boolean; compilerOptions?: Record<string, unknown> } } | undefined;
          if (!api?.options)
            throw new Error(
              "Use @sveltejs/vite-plugin-svelte 7 for native builds, or omit it to use Skathi’s Svelte compiler.",
            );
          const compiler = (api.options.compilerOptions ??= {});
          api.options.emitCss = true;
          compiler.fragments = "tree";
          compiler.css = "external";
          if (options.nativeSvelte) {
            compiler.experimental = {
              ...(typeof compiler.experimental === "object" && compiler.experimental),
              customRenderer: "@skathi-native/runtime/svelte-renderer",
            };
          }
        },
      },
      async transform(source, id) {
        if (!/@haptic-pattern\b/i.test(source)) return null;
        const [filename, query] = id.split("?", 2);
        if (!filename?.endsWith(".svelte")) return null;
        if (query) {
          return new URLSearchParams(query).get("type") === "style" ? restoreStyles.get(filename)?.(source) : null;
        }
        const { svelteCompiler } = await import("../svelte");
        const compiler = await svelteCompiler(options.appRoot);
        const transformed = await compiler.preprocess(
          source,
          {
            style({ content }) {
              const patterns = protectHapticPatterns(content);
              restoreStyles.set(filename, patterns.restore);
              return { code: patterns.css };
            },
          },
          { filename },
        );
        const map = transformed.map;
        return { code: transformed.code, map: map && typeof map === "object" ? JSON.stringify(map) : (map ?? null) };
      },
    };
  }
  const sheets = new Map<string, string>();
  return {
    name: "skathi:svelte",
    enforce: "pre",
    resolveId(id) {
      return id.endsWith(SVELTE_CSS) ? id : null;
    },
    load(id) {
      return id.endsWith(SVELTE_CSS) ? sheets.get(id) : null;
    },
    async transform(code, id) {
      if (!/\.svelte(?:\.[jt]s)?$/.test(id)) return;
      const { compileSvelte } = await import("../svelte");
      const output = await compileSvelte(options.appRoot, id, code, {
        dev: false,
        native: options.nativeSvelte ?? false,
        filename: relative(options.appRoot, id).split(sep).join("/"),
        sourceMap: !!this.environment.config.build.sourcemap,
      });
      for (const message of output.warnings) this.warn(message);
      if (!output.css) return { code: output.js, ...(output.map && { map: output.map }), moduleType: "js" };
      const styleId = id + SVELTE_CSS;
      sheets.set(styleId, output.css);
      return {
        code: `import ${JSON.stringify(styleId)};\n${output.js}`,
        ...(output.map && { map: { ...output.map, mappings: ";" + output.map.mappings } }),
        moduleType: "js",
      };
    },
  };
}

/** Assemble a native Vite plugin list around the plugins in the application's Vite config. */
export async function nativeVitePlugins(
  options: NativeVitePluginOptions,
  userPlugins: PluginOption[] = [],
  guard?: SigningSourceGuard,
  hostStd?: HostStdModules,
  scripts?: ViteBuiltScript[],
  shaders?: ShaderImports,
): Promise<Plugin[]> {
  const plugins: Plugin[] = [];
  await collectPlugins(userPlugins, plugins);
  const vuePlugins = plugins.filter((plugin) => plugin.name === "vite:vue");
  if (appVue(options.appRoot) && !vuePlugins.some((plugin) => !plugin.apply)) {
    const applies = vuePlugins.map(compilerFilter);
    const fallback = Object.assign(await defaultVuePlugin(), { [DEFAULT_VUE]: true });
    fallback.apply = (config, env) => !applies.some((matches) => matches(config, env));
    plugins.push(fallback);
  }
  const sveltePlugins = ["vite-plugin-svelte:config", "vite-plugin-svelte"].flatMap((name) =>
    plugins.filter((p) => p.name === name),
  );
  const choices = sveltePlugins.map((plugin) => ({ plugin, applies: compilerFilter(plugin) }));
  const svelte = [...sveltePlugins, undefined].map((plugin) => {
    const adapter = nativeSveltePlugin(options, plugin);
    if (choices.length) adapter.apply = (config, env) => choices.find((c) => c.applies(config, env))?.plugin === plugin;
    return adapter;
  });
  return [
    ...(guard ? [signingSources(options.appRoot, guard)] : []),
    nativeModules(options, guard, hostStd, scripts, shaders),
    ...plugins,
    packageMapPlugin(),
    ...svelte,
    ...(hostStd?.intrinsics ? [foldIntrinsics(hostStd.intrinsics)] : []),
    {
      name: "skathi:template-assets",
      enforce: "post",
      transform(code, id) {
        if (/\.vue(?:$|\?)/.test(id) && code.includes(".json")) {
          const result = templateJsonUrls(code);
          if (code !== result) return result;
        }
        return null;
      },
    },
  ];
}
