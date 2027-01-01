import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, posix, relative, resolve } from "node:path";
import { normalizePath, type BuildOptions, type Plugin, type UserConfig } from "vite";
import type { AotInputs } from "../aot-inputs";
import { FRAMEWORK_FILE } from "../check/frameworks";
import { EXTERNAL_MODULE_URL, type BuildStyles, type BundlePart, type ModuleGraph } from "../check/graph";
import { inspectMiddleware, type DevAssets } from "./dev-assets";
import { collectAssets } from "../cli/assets";
import { nativeSvelteRenderer } from "../cli/config";
import type { SigningSourceGuard } from "../cli/signing-files";
import { pruneVendorPrefixes } from "../css-prefixes";
import { type BlobBackends, type SetFiles, SHADERS_DIR, shaderImports } from "../effects/gpu-shader";
import { installedV4, entry as tailwindEntry, noEntry } from "../tailwind4";
import { declaresDependency, packageDir, RUNTIME_SRC_DIR } from "../runtime-path";
import {
  declaresUtilities,
  findConfig,
  generate as generateTailwind,
  needsTailwindPass,
  tailwindProblem,
} from "../tailwind";
import { composeBundleMap, withDebugId, type BundleMapOptions, type Edit } from "../sourcemap";
import { workerSymbols } from "../cli/symbols";
import { htmlPreludeModule, liftIndexHtml, readPackageJson, scriptRecords, type CssPiece } from "../vitecompat";
import {
  collectPlugins,
  frameworkPlugin,
  nativeVitePlugins,
  sourceFile,
  viteBundlePart,
  type HostStdModules,
  type ViteBuiltScript,
} from "./plugin";

export interface NativeViteBuildOptions {
  appRoot: string;
  entry: string;
  outFile: string;
  configFile?: string | undefined;
  devAssets?: string[];
  skConfig: Record<string, unknown>;
  aliases: Record<string, string>;
  defines: Record<string, string>;
  windowJson: string;
  minify: boolean;
  graphOut?: string | undefined;
  /** The blobs window.gpu shaders get besides their WGSL. */
  shaderBlobs?: BlobBackends | undefined;
  /** Also write the script's source map here. */
  sourceMapOut?: string | undefined;
  aotInputs?: AotInputs | undefined;
  /** `skathi:*` names beyond Skathi's own that the host serves; "any" when it may serve any. */
  hostStdModules?: HostStdModules | undefined;
  /** `steps`, when given, receives the edit lists the rewrite applied, in order. */
  finishScript: (code: string, steps?: Edit[][]) => string;
  checkKernels?: (
    modules: ReadonlySet<string>,
    aliases: Record<string, string>,
    bundle: () => NonNullable<ModuleGraph["bundle"]>,
  ) => void;
  signingGuard?: SigningSourceGuard | undefined;
  finishAot?: (code: string, defines: Record<string, string>) => void;
}

const NATIVE_ENTRY = "virtual:skathi/application";
const PRELUDE = "virtual:skathi/document";
const STYLE = /\.(?:css|scss|sass|less|styl|stylus|pcss|postcss)$/i;
const COMPONENT = /\.(?:vue|svelte)$/i;

function atomicWrite(file: string, data: string | Uint8Array): void {
  mkdirSync(dirname(file), { recursive: true });
  const temp = `${file}.${process.pid}.tmp`;
  writeFileSync(temp, data);
  renameSync(temp, file);
}

function nativeBuildOptions(
  user: BuildOptions = {},
  entry: string,
  outDir: string,
  options: NativeViteBuildOptions,
): BuildOptions {
  const bundler = user.rolldownOptions ?? user.rollupOptions ?? {};
  const outputs = Array.isArray(bundler.output) ? bundler.output : [bundler.output];
  const formats = user.lib && user.lib.formats;
  if (formats && formats.length && !formats.includes("es") && !bundler.output) {
    throw new Error('Skathi supports only ES modules (ESM). Include "es" in build.lib.formats.');
  }
  const output = outputs.find((item) => !item?.format || ["es", "esm", "module"].includes(item.format));
  if (!output && outputs.some((item) => item?.format)) {
    throw new Error(
      `Skathi supports only ES modules (ESM). Set build.rolldownOptions.output.format to "es" (received: ${outputs.map((item) => item?.format).join(", ")}).`,
    );
  }
  return {
    ...user,
    outDir,
    write: !options.graphOut,
    copyPublicDir: false,
    emptyOutDir: false,
    watch: null,
    lib: false,
    ssr: false,
    manifest: false,
    ssrManifest: false,
    modulePreload: false,
    target: user.target ?? "esnext",
    cssCodeSplit: false,
    cssMinify: false,
    minify: options.minify ? (user.minify ?? true) : false,
    sourcemap: options.graphOut || options.sourceMapOut || options.checkKernels ? "hidden" : false,
    rolldownOptions: {
      ...bundler,
      platform: "browser",
      input: entry,
      external: [],
      output: {
        ...(output?.plugins && { plugins: output.plugins }),
        ...(output?.assetFileNames && { assetFileNames: output.assetFileNames }),
        ...(output?.banner && { banner: output.banner }),
        ...(output?.footer && { footer: output.footer }),
        ...(output?.postBanner && { postBanner: output.postBanner }),
        ...(output?.postFooter && { postFooter: output.postFooter }),
        ...(output?.intro && { intro: output.intro }),
        ...(output?.outro && { outro: output.outro }),
        ...(output?.charset && { charset: output.charset }),
        ...(output?.hashCharacters && { hashCharacters: output.hashCharacters }),
        ...(output?.comments !== undefined && { comments: output.comments }),
        format: "es",
        entryFileNames: "app.js",
        codeSplitting: false,
      },
    },
  };
}

async function viteForApp(appRoot: string): Promise<typeof import("vite")> {
  if (!declaresDependency(appRoot, "vite-plus")) return import("vite");
  const installed = packageDir("vite-plus", appRoot);
  if (!installed)
    throw new Error(
      "This app declares vite-plus but it is not installed. Install the app's dependencies and run sk again.",
    );
  // Bun expects a filesystem path for the parent; a file: URL can resolve into its global install cache.
  return import(import.meta.resolve("vite-plus", join(installed, "package.json")));
}

/** Compiles a project's Vite module graph into the script and sidecars consumed by the Skathi packager. */
export async function buildWithVite(options: NativeViteBuildOptions): Promise<void> {
  const dir = dirname(options.outFile);
  mkdirSync(dir, { recursive: true });
  const staging = mkdtempSync(join(dir, ".vite-output-"));
  try {
    await buildStaged(options, staging);
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

async function buildStaged(options: NativeViteBuildOptions, staging: string): Promise<void> {
  const { appRoot, entry, outFile } = options;
  const outDir = dirname(outFile);
  const vite = await viteForApp(appRoot);
  const { build, loadConfigFromFile } = vite;
  const user = options.configFile
    ? (await loadConfigFromFile({ command: "build", mode: "production" }, options.configFile, appRoot))?.config
    : {};
  if (!user) throw new Error(`Could not load ${options.configFile}`);
  const configured: Plugin[] = [];
  await collectPlugins(user.plugins ?? [], configured);
  const publicSetting =
    typeof options.skConfig.publicDir === "string" || options.skConfig.publicDir === false
      ? options.skConfig.publicDir
      : (user.publicDir ?? "public");
  const assetList = join(outDir, "assets.json");
  async function middleware(snapshot?: { out: string; urls: string[]; assets: DevAssets }) {
    if (!options.configFile) return new Set<string>();
    const dir = mkdtempSync(join(outDir, ".serve-"));
    const mode = process.env.NODE_ENV;
    try {
      process.env.NODE_ENV = "development";
      return await inspectMiddleware(vite, appRoot, options.configFile, dir, snapshot);
    } finally {
      if (mode === undefined) delete process.env.NODE_ENV;
      else process.env.NODE_ENV = mode;
      rmSync(dir, { recursive: true, force: true });
    }
  }
  async function writeDevAssets(files: DevAssets["files"], rebuild: boolean) {
    const assets: DevAssets = { files, rebuild, failures: [] };
    const names = await middleware({ out: outDir, urls: options.devAssets!, assets });
    assets.rebuild ||= names.size > 0;
    atomicWrite(assetList, JSON.stringify(assets));
  }
  if (options.devAssets) {
    const outputs = (user.build?.rolldownOptions ?? user.build?.rollupOptions)?.output;
    const needsBuild =
      !!(user.build?.rolldownOptions ?? user.build?.rollupOptions)?.plugins ||
      (Array.isArray(outputs) ? outputs : [outputs]).some((output) => output?.plugins) ||
      configured.some(
        (plugin) =>
          !frameworkPlugin(plugin) &&
          plugin.apply !== "serve" &&
          (plugin.buildStart ||
            plugin.load ||
            plugin.transform ||
            plugin.renderChunk ||
            plugin.buildEnd ||
            plugin.generateBundle ||
            plugin.writeBundle ||
            plugin.closeBundle),
      );
    if (!needsBuild) {
      const dir = publicSetting && resolve(appRoot, publicSetting);
      const files = dir ? collectAssets(dirname(dir), [], true, basename(dir)).files : [];
      return writeDevAssets(files, false);
    }
  }
  const scripts: ViteBuiltScript[] = [];
  const shaderSets = new Map<string, SetFiles>();
  const plugins = await nativeVitePlugins(
    {
      appRoot,
      aliases: options.aliases,
      nativeSvelte: nativeSvelteRenderer(options.skConfig.svelte),
      elementsDir: dirname(options.entry),
    },
    configured,
    options.signingGuard,
    options.hostStdModules,
    scripts,
    shaderImports({
      appRoot,
      outDir: join(dirname(options.graphOut ?? outFile), SHADERS_DIR),
      lenient: options.graphOut !== undefined,
      built: (c, files) => shaderSets.set(c.key, files),
      backends: options.shaderBlobs?.backends,
      asked: options.shaderBlobs?.asked,
      advisory: (line) => console.log(`[prod] advisory: ${line}`),
    }),
  );
  const htmlPath = join(appRoot, "index.html");
  const page = existsSync(htmlPath) ? liftIndexHtml(htmlPath, appRoot, options.signingGuard?.checkSource) : undefined;
  for (const warning of page?.advisories ?? []) console.log(`[prod] advisory: ${warning}`);
  const styles = new Set<string>();
  const htmlSheets = new Map<string, CssPiece>();
  // A CSS file ID beside the original sheet lets Vite resolve its imports and url() against the right directory.
  const sheetImports = (pieces: CssPiece[]) =>
    pieces.map((piece) => {
      const file = piece.from.startsWith(htmlPath + "?") ? htmlPath : piece.from;
      styles.add(file);
      const id = normalizePath(join(dirname(file), `.skathi-html-${htmlSheets.size}.css`)) + "?skathi-document";
      htmlSheets.set(id, piece);
      return `import ${JSON.stringify(id)};`;
    });
  const imports = [
    ...sheetImports(page?.headCss ?? []),
    ...(page ? [`import ${JSON.stringify(PRELUDE)};`] : []),
    `import ${JSON.stringify(normalizePath(entry))};`,
    ...sheetImports(page?.bodyCss ?? []),
  ].join("\n");
  const v4 = installedV4(appRoot);
  const tailwindConfig = v4 ? null : findConfig(dirname(entry), appRoot);
  const hasCssConfig =
    user.css?.postcss !== undefined ||
    plugins.some((plugin) => plugin.name.includes("tailwindcss")) ||
    readPackageJson(appRoot)?.postcss !== undefined ||
    new Bun.Glob("{postcss.config.*,.postcssrc,.postcssrc.*}").scanSync({ cwd: appRoot, dot: true }).next().done ===
      false;
  const tailwind = tailwindConfig && !hasCssConfig && !tailwindProblem(tailwindConfig) ? tailwindConfig : null;
  let appOwnsUtilities = false;
  let publicDir = "";
  let finalDefines: Record<string, string> = {};
  const aliases = { ...options.aliases };
  const settings = nativeBuildOptions(user.build, NATIVE_ENTRY, staging, options);
  const defines = { ...options.defines };
  // Vite expands globs, asset URLs, and the env object itself. Bun needs extra replacements for those.
  for (const key of ["import.meta", "import.meta.glob", "import.meta.env", "import.meta.hot"]) delete defines[key];
  // Vite keeps import.meta.url as the base of asset URLs. The bundled module uses Skathi's page origin.
  defines["import.meta.url"] = JSON.stringify("app://redjs/app.prod.js");
  const externalImports: NonNullable<BundlePart["externalImports"]> = [];
  const recordUrls: Plugin = {
    name: "skathi:external-imports",
    enforce: "pre",
    resolveId: {
      order: "pre",
      filter: { id: EXTERNAL_MODULE_URL },
      async handler(specifier, importer, options) {
        if (!importer || options.kind !== "import-statement") return null;
        const file = sourceFile(importer);
        if (!file) return null;
        const result = await this.resolve(specifier, importer, { ...options, skipSelf: true });
        if (result?.external) externalImports.push({ file, specifier, resolved: result.id });
        return result;
      },
    },
  };
  const target: Plugin = {
    name: "skathi:application",
    enforce: "post",
    config: {
      order: "post",
      handler(config) {
        config.root = appRoot;
        config.base = "/";
        config.build = nativeBuildOptions(config.build, NATIVE_ENTRY, staging, options);
        config.environments = { client: { ...config.environments?.client, consumer: "client", build: config.build } };
        config.define = { ...config.define, ...defines };
      },
    },
    configResolved(config) {
      publicDir = config.publicDir;
      for (const alias of config.resolve.alias) {
        if (typeof alias.find === "string" && isAbsolute(alias.replacement) && !alias.customResolver) {
          aliases[alias.find] ??= resolve(alias.replacement);
        }
      }
      finalDefines = Object.fromEntries(
        Object.entries(config.define ?? {}).map(([name, value]) => [
          name,
          typeof value === "string" ? value : JSON.stringify(value),
        ]),
      );
    },
    configEnvironment: {
      order: "post",
      handler(name, config) {
        if (name === "client") config.build = nativeBuildOptions(config.build, NATIVE_ENTRY, staging, options);
      },
    },
    buildStart() {
      if (resolve(this.environment.config.build.outDir) !== staging)
        throw new Error("A Vite plugin changed the native output directory. Leave build.outDir unchanged.");
    },
    resolveId(id) {
      if (id === NATIVE_ENTRY || id === PRELUDE) return "\0" + id;
      if (htmlSheets.has(id)) return id;
      return null;
    },
    load(id) {
      if (id === "\0" + NATIVE_ENTRY) return imports;
      if (id === "\0" + PRELUDE && page) return htmlPreludeModule(page, appRoot);
      return htmlSheets.get(id)?.text ?? null;
    },
    generateBundle(output) {
      if (output.file || !output.dir || resolve(output.dir) !== staging)
        this.error("A Vite plugin redirected the native output. Leave output.dir and output.file unchanged.");
      for (const id of this.getModuleIds()) {
        const file = sourceFile(id);
        if (file && (STYLE.test(file) || COMPONENT.test(file))) styles.add(file);
      }
    },
  };
  const scanCss: Plugin = {
    name: "skathi:tailwind",
    enforce: "pre",
    transform(code, id) {
      const file = id.split("?", 1)[0]!;
      if ((STYLE.test(file) || /[?&]type=style(?:&|$)/.test(id)) && declaresUtilities(code)) appOwnsUtilities = true;
      return null;
    },
  };
  const config: UserConfig = {
    ...user,
    root: appRoot,
    base: "/",
    publicDir: publicSetting,
    plugins: [
      ...(options.graphOut ? [recordUrls] : []),
      ...plugins,
      ...(tailwind ? [scanCss] : []),
      ...(options.aotInputs ? [(await import("./inventory")).viteInventory(options.aotInputs)] : []),
      target,
    ],
    build: settings,
  };
  const result = await build({ ...config, configFile: false });
  if (Array.isArray(result) || !("output" in result)) throw new Error("Skathi requires one non-watching Vite build");
  const outputs = result.output;
  const chunks = outputs.filter((output) => output.type === "chunk");
  const chunk = chunks[0];
  // Rolldown can list inlined dynamic imports of the entry itself in its chunk metadata.
  const external = chunk && [...chunk.imports, ...chunk.dynamicImports].some((name) => name !== chunk.fileName);
  let externalError: string | undefined;
  if (chunks.length !== 1 || !chunk?.isEntry || external) {
    const details = chunks
      .map((output) => {
        const imports = [...output.imports, ...output.dynamicImports];
        return imports.length ? `${output.fileName} imports ${imports.join(", ")}` : output.fileName;
      })
      .join("; ");
    const message = `Vite must emit one self-contained entry script for Skathi (emitted: ${details}). Check the app's output plugins and external imports.`;
    if (!options.graphOut || chunks.length !== 1 || !chunk?.isEntry) throw new Error(message);
    // Keep the source map so sk check can locate external imports before rejecting this entry.
    externalError = message;
  }
  const assets = outputs.filter((output) => output.type === "asset");
  // Vite emits its aggregate stylesheet with a synthetic original filename. A .css?url
  // import instead has an actual source path and must remain accessible as a payload asset.
  const sheet = assets.find(
    (asset) => asset.names.includes("style.css") && asset.originalFileNames.includes("style.css"),
  );
  let css = sheet ? (typeof sheet.source === "string" ? sheet.source : new TextDecoder().decode(sheet.source)) : "";
  if (tailwind) {
    if (needsTailwindPass(css)) css = await generateTailwind(tailwind, { text: css, from: join(appRoot, "index.css") });
    if (!appOwnsUtilities) css = (await generateTailwind(tailwind)) + "\n" + css;
  }
  css = pruneVendorPrefixes(css);
  const app = new Set<string>();
  for (const [id, info] of Object.entries(chunk.modules)) {
    const file = sourceFile(id);
    if (!file) continue;
    if (STYLE.test(file) || COMPONENT.test(file)) styles.add(file);
    if ((info.renderedLength || externalError) && FRAMEWORK_FILE.test(file) && !/[?&](?:raw|url)(?:&|$)/.test(id))
      app.add(file);
  }
  // Workers and worklet modules are bundled apart from the app, and checked as its code.
  const modules = new Set(app);
  for (const script of scripts) for (const file of script.inputs) if (FRAMEWORK_FILE.test(file)) modules.add(file);
  const bundle = () => ({
    ...viteBundlePart(chunk, staging, app),
    scripts: scripts.flatMap((script) => script.bundle ?? []),
  });
  if (options.graphOut) {
    const serving = await middleware();
    const graph: ModuleGraph = {
      schema: "skathi.module-graph",
      version: 1,
      entry,
      appRoot,
      aliases,
      declarations: [...new Bun.Glob("*.d.ts").scanSync({ cwd: RUNTIME_SRC_DIR, absolute: true })],
      modules: [...modules].sort(),
      styles: [...styles].sort(),
      tailwind: v4 || !!tailwind,
      compiledCss: css,
      viteHooks: [
        ...Array.from(serving, (plugin) => ({ plugin, hook: "configureServer", files: [] })),
        ...configured.flatMap((plugin) => {
          if (frameworkPlugin(plugin)) return [];
          const hooks = ["transformIndexHtml", "configurePreviewServer", "handleHotUpdate", "hotUpdate"] as const;
          return hooks
            .filter((hook) => plugin[hook])
            .map((hook) => ({
              plugin: plugin.name,
              hook,
              files: hook === "transformIndexHtml" ? ["index.html"] : [],
            }));
        }),
      ],
      errors: externalError ? [{ message: externalError, file: null, line: null, column: null, specifier: null }] : [],
      bundle: { ...bundle(), externalImports },
    };
    atomicWrite(options.graphOut, JSON.stringify(graph) + "\n");
    return;
  }
  options.checkKernels?.(modules, aliases, bundle);
  const head = css ? `(globalThis.__SK_CSS__ ??= []).push(${JSON.stringify(css)});\n` : "";
  const steps: Edit[][] | undefined = options.sourceMapOut ? [] : undefined;
  const code = options.finishScript(head + chunk.code, steps);
  if (options.sourceMapOut && steps) {
    if (!chunk.map) throw new Error("Vite wrote no source map for the application script");
    const writeMap = (
      out: string,
      from: string,
      bundle: Pick<BundleMapOptions, "map" | "code" | "prefix" | "steps" | "output">,
    ) => {
      const map = composeBundleMap({
        ...bundle,
        file: basename(out, ".map"),
        sourcePath: (id) => sourceFile(resolve(from, id)) ?? null,
        sourceName: (path) => normalizePath(relative(dirname(out), path)),
        readSource: (path) => (existsSync(path) ? readFileSync(path, "utf8").replace(/^\uFEFF/, "") : null),
      });
      atomicWrite(out, JSON.stringify(withDebugId(map, bundle.output)));
    };
    writeMap(options.sourceMapOut, resolve(staging, dirname(chunk.fileName)), {
      map: { ...chunk.map, version: 3 },
      code: chunk.code,
      prefix: head.length,
      steps,
      output: code,
    });
    for (const { key, mapped } of scripts) {
      if (!mapped) continue;
      const { script, ...bundle } = mapped;
      const out = join(dirname(options.sourceMapOut), `${workerSymbols(key)}.map`);
      writeMap(out, join(appRoot, "dist"), {
        ...bundle,
        prefix: script.indexOf(bundle.code),
        steps: [],
        output: script,
      });
    }
  }
  const packed = new Map<string, string>();
  if (publicDir) {
    const root = dirname(publicDir);
    for (const file of collectAssets(root, [], true, basename(publicDir)).files) packed.set(file.key, file.path);
  }
  function pack(key: string, source: string | Uint8Array) {
    if (
      !key ||
      isAbsolute(key) ||
      /[:\\\0]/.test(key) ||
      posix.normalize(key) !== key ||
      key.startsWith("../") ||
      key === ".." ||
      key === "."
    ) {
      throw new Error(`A Vite plugin emitted an invalid asset filename: ${JSON.stringify(key)}`);
    }
    // Payload keys are case-sensitive, including on file systems where file names are not.
    options.signingGuard?.checkBytes(source);
    const file = join(outDir, "vite-assets", createHash("sha256").update(source).digest("hex"));
    if (!existsSync(file)) atomicWrite(file, source);
    packed.set(key, file);
  }
  const internal = new Set([chunk.fileName, chunk.sourcemapFileName, sheet?.fileName]);
  const written = new Set<string>();
  function collectOutput(dir: string) {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const file = join(dir, entry.name);
      if (entry.isDirectory()) collectOutput(file);
      if (!entry.isFile()) continue;
      const key = normalizePath(relative(staging, file));
      if (internal.has(key)) continue;
      options.signingGuard?.checkSource(file);
      pack(key, readFileSync(file));
      written.add(key);
    }
  }
  collectOutput(staging);
  // Rolldown returns writeBundle emissions in memory even when the file write has already finished.
  for (const asset of assets) {
    if (!internal.has(asset.fileName) && !written.has(asset.fileName)) pack(asset.fileName, asset.source);
  }
  if (v4 && ![...styles].some((file) => existsSync(file) && tailwindEntry.test(readFileSync(file, "utf8"))))
    console.log(`[prod] advisory: ${noEntry}`);
  const styleInfo: BuildStyles = { files: [...styles].sort(), tailwind: v4 || !!tailwind, compiledCss: css };
  atomicWrite(join(outDir, "styles.json"), JSON.stringify(styleInfo) + "\n");
  const files = [...packed].sort(([a], [b]) => a.localeCompare(b)).map(([key, path]) => ({ key, path }));
  if (options.devAssets) return writeDevAssets(files, true);
  atomicWrite(assetList, JSON.stringify(files) + "\n");
  atomicWrite(join(outDir, "scripts.json"), JSON.stringify(scriptRecords(scripts), null, 2) + "\n");
  const shaders = [...shaderSets]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([key, files]) => ({ key, ...files }));
  atomicWrite(join(outDir, "shaders.json"), JSON.stringify(shaders, null, 2) + "\n");
  atomicWrite(join(outDir, "window.json"), options.windowJson + "\n");
  atomicWrite(outFile, code);
  options.finishAot?.(code, finalDefines);
  console.log(`prod build: ${Math.ceil(Buffer.byteLength(code) / 1024)} KB with Vite -> ${relative(appRoot, outFile)}`);
}
