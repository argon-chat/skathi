// `sk build`: an app directory in, one exe out, no Rust toolchain.
//
//   sk.config.json + prod.ts (app.prod.js, window.json) + "assets" -> app.skpk -> stamp(copy of the bare host)
//   -> <appRoot>/dist/<exeName>.exe
//
// Intermediates go to `dist/.sk/` (`app.prod.js`, `window.json`, `assets.json`, `app.skpk`). The
// payload uses SkBank v3 for current workloads and SKPK v1 for older ones. By default the .skpk matches
// the stamped bytes. Embedders can request standalone alignment for their separate file mapping.
// On macOS (or `--platform macos` with `--host <mac sk-app>`) the last step is macos-bundle.ts:
// the host is copied into `<exeName>.app`, app.skpk goes in Contents/Resources, and the bundle
// is signed (ad hoc unless an identity is given). On Linux the payload is appended to a
// copy of the host ELF (elf.ts). `PACKAGERS` holds the three. With `--aot` (Windows x64), aot-build.ts compiles
// the app's native image: its manifest goes in the payload, the image into `app.image.dll` beside the payload (a copy
// of the workload's empty skimage.dll, image-sections.ts), and each worker's and worklet module's image into a
// container of its own (listed in sk/scripts.native.json). With `--aot` on macOS arm64
// the containers are dylibs (image-macho.ts) in the bundle's Contents/Frameworks. The app's effect shaders go in
// as `sk/effects/*` (effects.ts). A host that links only the root ICU locale gets the rest as `icu.skpk`
// beside the payload, unless sk.config.json says "intl": "invariant". `sk publish` with "publishSingleFile"
// writes nothing beside the exe: the ICU data and every asset go in the payload, the images into its own sections.

import { createHash } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { imageSymbols } from "../aot/native";
import type { RawSourceMap } from "../sourcemap";
import { parseCheckConfig } from "../check/config";
import { cssDiagnostics, readStyleSources } from "../check/css";
import { diagnosticLine } from "../check/finding";
import { frameworkBuildLines } from "../check/frameworks";
import type { BuildStyles } from "../check/graph";
import { removedFeatures } from "../aot/uses";
import { requireAppDependencies } from "./app-deps";
import {
  aotCheck,
  aotPlatformProblem,
  buildNative,
  buildScriptImages,
  checkMiniImage,
  compileKernels,
  hostAot,
  kernel32Target,
  kernelFormat,
  type NativeBuild,
  type ScriptImages,
  type ScriptSource,
} from "./aot-build";
import { collectAssets, excludeFiles, type AssetFile } from "./assets";
import { signingFileFilter, signingKeyPaths } from "./signing-files";
import { windowsSigningHook, type AzureSigningOptions, type WindowsSigningOptions } from "./windows-signing";
import { appSidecars, copyAppLibraries } from "./ffi-libs";
import {
  ConfigError,
  DESKTOP,
  loadAppConfig,
  NO_JIT_DEVTOOLS_VARIANT,
  NO_JIT_VARIANT,
  noJitVariant,
  parseVariant,
  requireBuildableEdition,
  type AppConfig,
  type PackConfig,
  type Variant,
} from "./config";
import { buildAppEffects, unknownPrewarmNames, type BuiltEffects } from "./effects";
import { effectFormats, effectTarget } from "../effects/compile";
import { SHADERS_DIR } from "../effects/gpu-shader";
import { stampElf, type ElfStampResult } from "./elf";
import {
  CLI_VERSION,
  HostError,
  hostEdition,
  icuDataPath,
  imageTemplatePath,
  installCommand,
  PKG_DIR,
  REPO_RELEASE_EXE,
  resolveEmbedderHost,
  resolveMiniHost,
  type ResolvedHost,
  workloadCpu,
} from "./host";
import { resolveOrFetchHost } from "./host-fetch";
import { runtimeStamp } from "./protocol";
import { iconImagesFrom } from "./icon";
import {
  APP_SECTIONS,
  appendImageSections,
  containerName,
  imageSectionsAddress,
  SCRIPT_CONTAINER,
  withUnwindTable,
} from "./image-sections";
import { appendMachOImage, machOImageAddress } from "./image-macho";
import {
  AD_HOC,
  entitlements,
  icnsFrom,
  ICON_NAME,
  infoPlist,
  plistXml,
  signBundle,
  signPlan,
  writeAppBundle,
  writeSignedImage,
  type AppBundleResult,
} from "./macos-bundle";
import { currentPlatform, type Platform } from "./platform";
import { readPayload } from "./payload";
import { fileAssociationsOf } from "./package/config";
import type { WindowsSigner } from "./package/types";
import { stamp, type StampOptions, type StampResult } from "./stamp";
import { SYMBOL_FILES, writeSymbols, type ImageSymbols } from "./symbols";
import { lineProgress, logTo, paint, progressFor, seconds, type Progress } from "./term";
import { cannotTrim, checkFeatureNames, openTrimmable, trimHost, trimLines, type Trimmed } from "./trim/plan";
import { buildVersionInfo, numericVersion } from "./versioninfo";
import { SKBANK_FORMAT, writeSkBank } from "./skbank";
import { FORMAT, KIND, NAMES, PAGE, readHeader, skewFor, writeSkpk, type SkpkInput } from "./skpk";

export const PROD_TS = join(PKG_DIR, "prod.ts");

const IOT_LICENCE =
  "the iot host is under the Business Source License 1.1, not Apache-2.0 or MIT: " +
  "https://github.com/argon-chat/skathi/blob/master/iot/LICENSE";

export const WARN_PAYLOAD_BYTES = 512 * 1024 * 1024;
export const MAX_PAYLOAD_BYTES = 1536 * 1024 * 1024;

export interface BuildOptions {
  target: string;
  /** Read this config instead of <appRoot>/sk.config.json; paths still belong to appRoot. */
  configPath?: string | undefined;
  out?: string | undefined;
  host?: string | undefined;
  /** The host variant; overrides the mode's for a stamped workload. */
  variant?: Variant | undefined;
  console?: boolean;
  payloadOnly?: boolean;
  /** Align dist/.sk/app.skpk for a standalone mapping even when the stamped copy uses a different RVA. */
  standaloneWorkPayload?: boolean;
  allowHostMismatch?: boolean;
  defines?: string[] | undefined;
  aotInputs?: boolean;
  /** Compile the app to a native image (over sk.config.json "aot"). */
  aot?: boolean | undefined;
  /** Embed the same AOT image without app.prod.js in a Windows x64 mini workload. */
  mini?: boolean;
  /** The sk-aot to use instead of the checkout's or the release's. */
  aotCompiler?: string | undefined;
  /** The redslangc that compiles the app's effect shaders instead of the pinned release. */
  shaderCompiler?: string | undefined;
  /** A target build's effects directory, including effects.json and native binaries. */
  prebuiltEffects?: string | undefined;
  /** The blobs window.gpu shaders get, as `SK_SHADER_BLOBS` names them, instead of the platform's default. */
  shaderBlobs?: string | undefined;
  /** `sk publish`: cut the features the app does not use out of the executable (over sk.config.json "trim"). */
  trim?: boolean | undefined;
  /** Colors in a report that refuses the build. */
  color?: boolean;
  platform?: Platform | undefined;
  /** macOS: a codesign identity (`-` = ad hoc), or false for none; over `macos.sign`. */
  sign?: string | false | undefined;
  /** Authenticode-sign the finished Windows executable and its shipped DLLs. */
  windowsSign?: WindowsSigner | undefined;
  windowsSigning?: WindowsSigningOptions | undefined;
  /** @deprecated Use windowsSigning. */
  azureSigning?: AzureSigningOptions | undefined;
  /**
   * `sk build` is "debug": devtools always in, the bundle not minified, <app>/dist/debug. `sk publish` is
   * "release": no devtools unless sk.config.json has "publishDevtools": true; <app>/dist/release. Unset:
   * the standard host into <app>/dist.
   */
  mode?: "debug" | "release" | undefined;
  /** Plain lines instead of the default progress on stderr. */
  log?: (line: string) => void;
  progress?: Progress;
}

/** The variant a mode builds when `--variant` names none. */
export function modeVariant(config: AppConfig, mode: BuildOptions["mode"], aot = false): Variant {
  if (mode !== "release") return "standard";
  if (aot && !config.publishJit) return config.publishDevtools ? NO_JIT_DEVTOOLS_VARIANT : NO_JIT_VARIANT;
  return config.publishDevtools ? "standard" : "no-devtools";
}

interface BuilderAsset {
  key: string;
  path: string;
}

interface BuilderScript {
  kind: "worklet" | "worker" | "module-worker";
  key: string;
  source: string;
}

/** The worker and worklet bundles among the builder's assets (`scripts.json`). */
function readBuilderScripts(path: string): BuilderScript[] {
  if (!existsSync(path)) return [];
  const list = JSON.parse(readFileSync(path, "utf8")) as unknown;
  if (!Array.isArray(list)) throw new Error(`${path}: not a list`);
  return list.filter(
    (s): s is BuilderScript =>
      !!s &&
      ["worklet", "worker", "module-worker"].includes((s as BuilderScript).kind) &&
      typeof (s as BuilderScript).key === "string" &&
      typeof (s as BuilderScript).source === "string",
  );
}

/** The window.gpu shader sets the bundle's `.slang` imports compiled (`shaders.json`), as payload entries. */
function shaderInputs(path: string): SkpkInput[] {
  if (!existsSync(path)) return [];
  const list = JSON.parse(readFileSync(path, "utf8")) as unknown;
  if (!Array.isArray(list)) throw new Error(`${path}: not a list`);
  return list.flatMap((s: { key?: unknown; wgsl?: unknown; json?: unknown; blobs?: unknown }) => {
    if (typeof s?.key !== "string" || typeof s.wgsl !== "string" || typeof s.json !== "string") return [];
    const blobs = (Array.isArray(s.blobs) ? s.blobs : []).flatMap((b: { file?: unknown; path?: unknown }) =>
      typeof b?.file === "string" && typeof b.path === "string"
        ? [{ name: `${NAMES.SHADERS_DIR}${b.file}`, kind: KIND.SHADER, data: new Uint8Array(readFileSync(b.path)) }]
        : [],
    );
    return [
      ...blobs,
      { name: `${NAMES.SHADERS_DIR}${s.key}.wgsl`, kind: KIND.SHADER, data: new Uint8Array(readFileSync(s.wgsl)) },
      { name: `${NAMES.SHADERS_DIR}${s.key}.json`, kind: KIND.SHADER, data: new Uint8Array(readFileSync(s.json)) },
    ];
  });
}

function readBuilderAssets(path: string): BuilderAsset[] {
  if (!existsSync(path)) return [];
  const list = JSON.parse(readFileSync(path, "utf8")) as unknown;
  if (!Array.isArray(list)) throw new Error(`${path}: not a list`);
  return list.filter(
    (a): a is BuilderAsset =>
      !!a && typeof (a as BuilderAsset).key === "string" && typeof (a as BuilderAsset).path === "string",
  );
}

/** SK4001–SK4005 over the CSS the bundle includes, one line each; `--aot` has them from its full check. */
function cssWarnings(config: AppConfig, styles: BuildStyles | undefined): string[] {
  if (!styles) return [];
  return cssDiagnostics({
    root: config.appRoot,
    sources: readStyleSources(styles.files),
    compiled: styles.compiledCss === undefined ? undefined : { css: styles.compiledCss, entry: config.entry },
    allow: parseCheckConfig(config.raw.check).allow,
    tailwind: styles.tailwind,
  }).map(diagnosticLine);
}

export interface MacBundle extends AppBundleResult {
  bundleId: string;
  iconSizes: number[];
  signed: string | null;
  signNote: string | null;
  entitlements: string;
}

export interface BuildResult {
  config: AppConfig;
  platform: Platform;
  variant: Variant;
  exe: string | null;
  skpk: string;
  host: ResolvedHost | null;
  stamp: StampResult | null;
  bundle: MacBundle | null;
  elf: ElfStampResult | null;
  assets: AssetFile[];
  bundleBytes: number;
  payloadBytes: number;
  packs: { name: string; path: string; bytes: number; assets: number }[];
  /** The full ICU data shipped beside the app (`"intl": "full"` on a host that links only the root locale). */
  icu: { path: string; bytes: number } | null;
  aotInputs: string | null;
  /** The manifest of the symbols folder in the output's `.sk/`, which never ships. */
  symbols: string;
  /** What `"trim": true` took out of the executable; null when it was off or nothing can be cut. */
  trim: Omit<Trimmed, "exe"> | null;
  /** The app's own --shading effects, compiled into the payload. */
  effects: { names: string[]; dir: string; compiler: string } | null;
  native: {
    manifest: string;
    imageBytes: number;
    /** The container beside the exe that holds the image; null when the image is sections of the exe. */
    container: string | null;
    entry: number;
    compiler: string;
    ms: number;
    /** The images of the app's workers and worklet modules, each in a container of its own beside the app's. */
    scripts: { manifest: string; imageBytes: number; containers: string[] } | null;
  } | null;
  warnings: string[];
  ms: { bundle: number; assets: number; stamp: number; total: number };
}

const enc = new TextEncoder();

function payloadFormat(host: ResolvedHost | null): number {
  return !host || host.info.payloadFormat >= SKBANK_FORMAT ? SKBANK_FORMAT : FORMAT;
}

function standalonePayload(inputs: SkpkInput[], format: number): Uint8Array {
  if (format >= SKBANK_FORMAT) return writeSkBank(inputs);
  const blob = writeSkpk(inputs);
  const skew = skewFor(0, readHeader(blob));
  return skew ? writeSkpk(inputs, { skew }) : blob;
}

function stampedPayload(inputs: SkpkInput[], host: ResolvedHost) {
  return payloadFormat(host) >= SKBANK_FORMAT
    ? (_skew: number, baseOffset: number) => writeSkBank(inputs, { baseOffset })
    : (skew: number) => writeSkpk(inputs, { skew });
}

function miniDevtools(config: AppConfig, host: ResolvedHost | null, mode: BuildOptions["mode"]): boolean {
  return host?.info.variant === "mini" && host.info.devtools && (mode !== "release" || config.publishDevtools);
}

/** The META entry. No timestamps — two builds of one tree are byte-identical. */
export function appMeta(
  config: AppConfig,
  variant: Variant,
  host: ResolvedHost | null,
  assetCount: number,
  packs: BuiltPack[] = [],
  mode?: BuildOptions["mode"],
): string {
  const entry = relative(config.appRoot, config.entry).split(sep).join("/");
  return JSON.stringify({
    format: payloadFormat(host),
    name: config.name,
    productName: config.productName,
    version: config.version,
    skathi: CLI_VERSION,
    host: { version: host?.info.skathi ?? CLI_VERSION, variant },
    runtime: runtimeStamp(),
    ...(host?.info.features.includes("no-jit") && { publishDevtools: config.publishDevtools }),
    ...(variant === "mini" && { publishDevtools: miniDevtools(config, host, mode) }),
    entry,
    assets: assetCount,
    launch: config.launch,
    intl: config.intl,
    ...(config.memory === "low" && { memory: config.memory }),
    ...(config.textRendering && { textRendering: config.textRendering }),
    ...(config.gpu && { gpu: config.gpu }),
    ...(config.windows.shaderModel && { shaderModel: config.windows.shaderModel }),
    ...(config.permissions && { permissions: JSON.stringify(config.permissions) }),
    ...(packs.length ? { packs: packs.map((p) => ({ name: p.name, file: p.file, id: p.id })) } : {}),
  });
}

export interface BuiltPack {
  name: string;
  file: string;
  id: string;
  blob: Uint8Array;
  assets: AssetFile[];
}

/** Deals the assets out to the packs in order; what no pack takes stays in the payload. */
export function splitPacks(
  files: AssetFile[],
  packs: PackConfig[],
): { own: AssetFile[]; packs: { name: string; files: AssetFile[] }[] } {
  let left = files;
  const dealt = packs.map((p) => {
    const globs = p.match?.map((m) => new Bun.Glob(m));
    const taken = globs ? left.filter((f) => globs.some((g) => g.match(f.key))) : left;
    left = left.filter((f) => !taken.includes(f));
    return { name: p.name, files: taken };
  });
  return { own: left, packs: dealt };
}

/** An asset pack's blob: assets only, data page-aligned in the file (the host maps it from offset 0), and its id. */
export function writePack(name: string, files: AssetFile[], format: number = SKBANK_FORMAT): BuiltPack {
  const inputs: SkpkInput[] = files.map((f) => ({
    name: f.key,
    kind: KIND.ASSET,
    data: new Uint8Array(readFileSync(f.path)),
  }));
  const blob = standalonePayload(inputs, format);
  const id = createHash("sha256").update(readPayload(blob).index).digest("hex");
  return { name, file: `${name}.skpk`, id, blob, assets: files };
}

/** Beside the payload, like the asset packs; the host reads it before the first JS runs. */
export const ICU_PACK = "icu.skpk";

/** The ICU pack: the full common data `datPath` as one entry, page-aligned in the file. */
export function writeIcuPack(datPath: string, format: number = SKBANK_FORMAT): Uint8Array {
  const inputs: SkpkInput[] = [
    {
      name: `${NAMES.ICU_DIR}${basename(datPath)}`,
      kind: KIND.ICU_DATA,
      data: new Uint8Array(readFileSync(datPath)),
      alignLog2: 12,
    },
  ];
  return standalonePayload(inputs, format);
}

/** What `sk build` writes beside the payload. A container this build has none of is null, and goes, like a stale ICU pack. */
interface Sidecars {
  packs: BuiltPack[];
  icu: Uint8Array | null;
  containers: Map<string, Uint8Array | null>;
}

function writeSidecars(dir: string, { packs, icu, containers }: Sidecars) {
  for (const p of packs) writeFileSync(join(dir, p.file), p.blob);
  if (icu) writeFileSync(join(dir, ICU_PACK), icu);
  else rmSync(join(dir, ICU_PACK), { force: true });
  for (const [file, bytes] of containers) {
    if (bytes) writeFileSync(join(dir, file), bytes);
    else rmSync(join(dir, file), { force: true });
  }
}

function readTemplate(host: ResolvedHost, platform: Platform): Uint8Array {
  const path = imageTemplatePath(host, platform);
  if (!existsSync(path) && host.info.variant === "mini") {
    const template = REPO_RELEASE_EXE && imageTemplatePath({ exe: REPO_RELEASE_EXE }, platform);
    if (template && existsSync(template)) return new Uint8Array(readFileSync(template));
    throw new HostError(
      `Worker and AudioWorklet images require ${basename(path)}. Copy the empty container from a Windows x64 AOT workload beside ${host.exe}.`,
    );
  }
  if (!existsSync(path)) {
    throw new HostError(
      `the workload has no ${basename(path)} beside ${host.exe}: the empty container a native image is written into — ` +
        `reinstall the workload (${installCommand(host.info.variant, hostEdition(host.info))})`,
    );
  }
  return new Uint8Array(readFileSync(path));
}

interface PackageInput {
  config: AppConfig;
  keepFile: ((path: string) => boolean) | undefined;
  host: ResolvedHost;
  inputs: SkpkInput[];
  sidecars: Sidecars;
  /** Native images that go into the exe's own sections ("publishSingleFile"). */
  images: NonNullable<StampOptions["images"]>;
  outDir: string;
  work: string;
  options: BuildOptions;
  windowsSign: WindowsSigner | undefined;
  warnings: string[];
  log: (line: string) => void;
}

interface Packaged {
  exe: string;
  payload: Uint8Array;
  stamp: StampResult | null;
  bundle: MacBundle | null;
  elf?: ElfStampResult;
}

function stampExe({ config, host, inputs, images, outDir, options, log }: PackageInput): Packaged {
  const fv = numericVersion(config.version);
  const exeFile = `${config.exeName}.exe`;
  const exe = join(outDir, exeFile);
  const w = config.windows;
  const stamped = stamp({
    host: host.exe,
    out: exe,
    payload: stampedPayload(inputs, host),
    icons: config.iconPath ? iconImagesFrom(config.iconPath) : undefined,
    versionInfo: buildVersionInfo({
      fileVersion: [fv[0], fv[1], fv[2], 0],
      strings: {
        // Task Manager names a process by its FileDescription, so it is the product name.
        FileDescription: config.productName,
        ProductName: config.productName,
        ProductVersion: config.version,
        FileVersion: `${fv[0]}.${fv[1]}.${fv[2]}.0`,
        InternalName: config.name,
        OriginalFilename: exeFile,
        CompanyName: w.company,
        LegalCopyright: w.copyright,
        Comments: w.description,
      },
    }),
    subsystem: options.console || w.console ? "console" : "gui",
    images,
    log,
  });
  return { exe, payload: stamped.payload, stamp: stamped, bundle: null };
}

async function windowsExe(input: PackageInput): Promise<Packaged> {
  const { config, outDir, sidecars, windowsSign: sign } = input;
  const dir = sign ? mkdtempSync(join(input.work, "windows-sign-")) : outDir;
  try {
    writeSidecars(dir, sidecars);
    const libraries = copyAppLibraries(config, dir, "windows", input.keepFile);
    const result = stampExe({ ...input, outDir: dir });
    if (!sign) return result;

    const exe = basename(result.exe);
    const names = [...libraries, ...[...sidecars.containers].filter(([, bytes]) => bytes).map(([file]) => file), exe];
    const binaries = new Map(names.map((file) => [file.toLowerCase(), file]));
    for (const file of binaries.values()) await sign(join(dir, file));

    const files = [
      ...sidecars.packs.map((pack) => pack.file),
      ...(sidecars.icu ? [ICU_PACK] : []),
      ...binaries.values(),
    ];
    for (const file of files) {
      const dest = join(outDir, file);
      mkdirSync(dirname(dest), { recursive: true });
      renameSync(join(dir, file), dest);
    }
    if (!sidecars.icu) rmSync(join(outDir, ICU_PACK), { force: true });
    for (const [file, bytes] of sidecars.containers) {
      if (!bytes && !binaries.has(file.toLowerCase())) rmSync(join(outDir, file), { force: true });
    }
    result.exe = join(outDir, exe);
    if (result.stamp) {
      result.stamp.out = result.exe;
      result.stamp.bytes = statSync(result.exe).size;
    }
    return result;
  } finally {
    if (sign) rmSync(dir, { recursive: true, force: true });
  }
}

export function macInfoFor(config: AppConfig, hasIcon: boolean) {
  const m = config.macos;
  const fv = numericVersion(config.version);
  return {
    bundleId: m.bundleId,
    name: config.productName,
    executable: m.exeName,
    // CFBundleShortVersionString is three integers; a prerelease tag has no place in it.
    version: `${fv[0]}.${fv[1]}.${fv[2]}`,
    iconFile: hasIcon ? ICON_NAME : null,
    minimumSystemVersion: m.minimumSystemVersion,
    category: m.category,
    copyright: m.copyright,
    microphoneUsageDescription: m.microphoneUsageDescription,
    cameraUsageDescription: m.cameraUsageDescription,
    urlSchemes: config.launch.protocols,
    documentTypes: fileAssociationsOf(config).map(({ name, extensions, mimeType, role }) => ({
      name,
      extensions,
      mimeType,
      role,
    })),
  };
}

function macBundle({
  config,
  host,
  inputs,
  sidecars,
  outDir,
  work,
  options,
  warnings,
  log,
  keepFile,
}: PackageInput): Packaged {
  const m = config.macos;
  if (m.bundleIdFrom === "id" && !m.bundleId.includes(".")) {
    warnings.push(
      `the bundle identifier is ${JSON.stringify(m.bundleId)} (from "id") — set sk.config.json "macos.bundleId" ` +
        'to a reverse-DNS id such as "com.example.app"; signing and notarisation expect one',
    );
  }
  const payload = standalonePayload(inputs, payloadFormat(host));

  const icon = m.iconPath ? icnsFrom(m.iconPath) : null;
  if (icon && !icon.verbatim && Math.max(...icon.sizes) < 512) {
    warnings.push(
      `${m.iconPath} is ${Math.max(...icon.sizes)} px at most — the Dock and Finder draw up to 1024 px (512@2x); a 1024 px PNG stays sharp`,
    );
  }
  const { files, programs } = appSidecars(config, "macos", keepFile);
  const info = macInfoFor(config, !!icon);
  const noJit = host.info.features.includes("no-jit");
  const entitlementsPath = join(work, "entitlements.plist");
  writeFileSync(entitlementsPath, plistXml({ ...entitlements(info, !noJit), ...m.entitlements }));

  const out = join(outDir, `${m.exeName}.app`);
  const onMac = process.platform === "darwin";
  const codesign = onMac ? Bun.which("codesign") : null;
  const plan = signPlan({ want: options.sign ?? m.sign, app: out, entitlements: entitlementsPath, codesign, onMac });
  if (files.length && !onMac) {
    warnings.push(
      `"permissions": ${files.join(", ")} went into Contents/Frameworks unsigned — on the Mac, codesign each of them before the bundle`,
    );
  }

  const written = writeAppBundle({
    host: host.exe,
    out,
    executable: m.exeName,
    payload,
    icns: icon?.bytes ?? null,
    infoPlist: plistXml(infoPlist(info)),
    finish(app) {
      writeSidecars(join(app, "Contents", "Resources"), { ...sidecars, containers: new Map() });
      for (const [file, bytes] of sidecars.containers) {
        if (!bytes) continue;
        const relativePath = join("Contents", "Frameworks", file);
        writeSignedImage(
          join(app, relativePath),
          bytes,
          join(out, relativePath),
          join(work, file + ".signature"),
          codesign,
          plan.identity,
          log,
        );
      }
      // Signed with the app's identity, so the hardened runtime's library validation accepts them.
      for (const file of files) {
        const relativePath = join("Contents", "Frameworks", file);
        writeSignedImage(
          join(app, relativePath),
          readFileSync(join(config.appRoot, file)),
          join(out, relativePath),
          join(work, file.replace(/[\\/]/g, "_") + ".signature"),
          codesign,
          plan.identity,
          log,
        );
        if (programs.includes(file)) chmodSync(join(app, relativePath), 0o755);
      }
      if (codesign && plan.identity) signBundle(codesign, app, plan.identity, entitlementsPath, log);
    },
    log,
  });
  return {
    exe: written.executable,
    payload,
    stamp: null,
    bundle: {
      ...written,
      bundleId: m.bundleId,
      iconSizes: icon?.sizes ?? [],
      signed: plan.identity,
      signNote: plan.note,
      entitlements: entitlementsPath,
    },
  };
}

function linuxExe({ config, host, inputs, sidecars, outDir, keepFile }: PackageInput): Packaged {
  writeSidecars(outDir, sidecars);
  copyAppLibraries(config, outDir, "linux", keepFile);
  const elf = stampElf({
    host: host.exe,
    out: join(outDir, config.exeName),
    payload: stampedPayload(inputs, host),
  });
  return { exe: elf.out, payload: elf.payload, stamp: null, bundle: null, elf };
}

const PACKAGERS: Record<Platform, (input: PackageInput) => Packaged | Promise<Packaged>> = {
  windows: windowsExe,
  macos: macBundle,
  linux: linuxExe,
};

export async function buildApp(options: BuildOptions): Promise<BuildResult> {
  const progress = options.progress ?? (options.log ? lineProgress(options.log, false) : progressFor(process.stderr));
  try {
    const result = await build(options, progress);
    if (!options.progress) progress.end();
    return result;
  } catch (e) {
    progress.fail();
    throw e;
  }
}

const kib = (n: number) => `${(n / 1024).toFixed(0)} KiB`;
const mib = (n: number) => `${(n / 2 ** 20).toFixed(1)} MiB`;

async function build(options: BuildOptions, progress: Progress): Promise<BuildResult> {
  const log = logTo(progress);
  const t0 = performance.now();
  const platform = options.platform ?? currentPlatform();
  const config = loadAppConfig(options.target, { configPath: options.configPath, platform });
  requireBuildableEdition(config.edition);
  if (config.edition === "iot" && !options.payloadOnly) progress.info(IOT_LICENCE);
  const signingOptions = options.windowsSigning ?? options.azureSigning;
  const windowsSign =
    (platform === "windows" ? options.windowsSign : undefined) ??
    windowsSigningHook(platform, config.windows.sign, signingOptions);
  requireAppDependencies(config.appRoot, dirname(config.entry));
  const warnings = [...config.warnings];
  const mini = options.mini === true;
  if (mini) {
    if (platform !== "windows" || process.platform !== "win32" || process.arch !== "x64" || config.edition !== DESKTOP)
      throw new ConfigError("--mini requires a Windows x64 desktop build on Windows x64.");
    if (options.aot === false || options.payloadOnly || options.variant !== undefined)
      throw new ConfigError("--mini requires an embedded AOT image. Omit --no-aot, --payload-only and --variant.");
  }
  const aot = mini || (options.aot ?? config.aot);
  let variant: Variant = mini
    ? "mini"
    : options.variant === undefined
      ? modeVariant(config, options.mode, aot)
      : parseVariant(options.variant, "--variant");
  if (noJitVariant(variant) && !aot) {
    throw new ConfigError(
      `the ${variant} workload has no JIT and runs only native images — build with --aot (or "aot": true in sk.config.json)`,
    );
  }
  if (!config.publishJit && options.mode === "release" && !aot) {
    warnings.push('"publishJit": false applies to AOT builds (--aot or "aot": true); this build keeps the JIT');
  }
  if (aot) {
    const problem = aotPlatformProblem(platform);
    if (problem) throw new ConfigError(problem);
    if (options.payloadOnly && !options.host)
      throw new ConfigError(
        "--aot --payload-only needs --workload <exe> to compile against your embedder's native AOT loader",
      );
  }
  const singleFile = mini || (config.publishSingleFile && options.mode === "release" && !options.payloadOnly);
  if (singleFile && platform === "macos") {
    throw new ConfigError(
      '"publishSingleFile": true has no macOS form. Distribute the .app bundle, which contains its resources and native image libraries. Remove this option for --platform macos.',
    );
  }
  const outDir = resolve(options.out ?? join(config.appRoot, "dist", ...(options.mode ? [options.mode] : [])));
  const work = join(outDir, ".sk");
  mkdirSync(work, { recursive: true });

  // The host first: a missing or mismatched host should fail before a bundle is spent on it.
  if (!options.payloadOnly || options.host) progress.step("workload");
  let host: ResolvedHost | null;
  if (mini) host = resolveMiniHost(options.host, options.allowHostMismatch);
  else if (aot && options.payloadOnly && options.host)
    host = resolveEmbedderHost(options.host, options.allowHostMismatch, config.edition);
  else if (options.payloadOnly && !options.host) host = null;
  else
    host = await resolveOrFetchHost({
      host: options.host,
      variant,
      allowMismatch: options.allowHostMismatch,
      platform,
      edition: config.edition,
      log,
      onBytes: (done, total) => progress.bytes(done, total),
    });
  if (host) {
    if (options.payloadOnly) variant = host.info.variant;
    progress.detail(`${host.info.variant} · Skathi ${host.info.skathi} ${host.info.profile} · ${host.source}`);
    if (host.unverified) warnings.push(host.unverified);
  }
  const trim = (options.trim ?? config.trim) && host && !options.payloadOnly ? host : null;
  const untrimmed = trim && cannotTrim(trim, platform, options.mode === "release");
  if (trim) checkFeatureNames(config, trim);
  if (untrimmed) progress.info(`trim: ${untrimmed}`);
  const trimmable = trim && !untrimmed ? openTrimmable(trim) : null;
  const format = payloadFormat(host);
  const hostNative = aot && host ? hostAot(host) : null;
  const noJit = host?.info.features.includes("no-jit") ?? false;
  if (mini && options.mode === "release" && config.publishDevtools && !host?.info.devtools) {
    throw new HostError(
      'This mini workload has no DevTools. Use a mini workload with DevTools or set "publishDevtools": false.',
    );
  }
  if (noJit && config.publishDevtools && !host?.info.devtools) {
    throw new HostError('this no-JIT host has no devtools — use a devtools workload or set "publishDevtools": false');
  }

  const effects: BuiltEffects | null = await buildAppEffects({
    appRoot: config.appRoot,
    out: join(work, "effects"),
    compiler: options.shaderCompiler,
    platform,
    prebuilt: options.prebuiltEffects,
    progress,
  });
  if (!effects) rmSync(join(work, "effects"), { recursive: true, force: true });
  warnings.push(...unknownPrewarmNames(config.raw.effects, effects));

  const jsOut = join(work, "app.prod.js");
  const assetsJson = join(work, "assets.json");
  const stylesJson = join(work, "styles.json");
  const scriptsJson = join(work, "scripts.json");
  const kernelPlans = join(work, "kernels.f32");
  const shadersJson = join(work, "shaders.json");
  const symbolsDir = join(work, "symbols");
  const sourceMap = join(symbolsDir, "app.prod.js.map");
  // A stale list from an older build must not survive a builder that wrote none.
  rmSync(assetsJson, { force: true });
  rmSync(stylesJson, { force: true });
  rmSync(scriptsJson, { force: true });
  rmSync(kernelPlans, { force: true });
  rmSync(shadersJson, { force: true });
  rmSync(join(work, SHADERS_DIR), { recursive: true, force: true });
  for (const file of SYMBOL_FILES) rmSync(join(symbolsDir, file), { recursive: true, force: true });
  const tb = performance.now();
  const defineArgs = (options.defines ?? []).map((d) => `--define=${d}`);
  const signingFiles = signingKeyPaths(config, signingOptions);
  const cpu = host && workloadCpu(host, platform);
  const formatKernels = kernelFormat(host?.info);
  const kernelTarget = hostNative && host && kernel32Target(platform, host.info, cpu?.arch);
  const pathArgs = [
    `--app-root=${config.appRoot}`,
    ...signingFiles.map((path) => `--exclude-signing-file=${path}`),
    ...(config.configPath ? [`--config=${config.configPath}`] : []),
    ...(options.aotInputs ? [`--aot-inputs=${join(work, "aot-inputs")}`] : []),
    ...(options.mode === "debug" ? ["--no-minify"] : []),
    ...(miniDevtools(config, host, options.mode) ? ["--define=__VUE_PROD_DEVTOOLS__=true"] : []),
    `--source-map=${sourceMap}`,
    ...(host?.info.stdModules ? [`--std-modules=${host.info.stdModules.join(",")}`] : []),
    ...(cpu ? [`--host-cpu=${JSON.stringify(cpu)}`] : []),
    ...(formatKernels ? [formatKernels === 1 ? "--kernel-f32=1" : `--kernel-32=${formatKernels}`] : []),
    ...(kernelTarget ? [`--kernel-f32-out=${kernelPlans}`] : []),
    ...(aot ? ["--aot-check"] : []),
    `--shader-platform=${platform}`,
    ...(options.shaderBlobs !== undefined ? [`--shader-backends=${options.shaderBlobs}`] : []),
  ];
  progress.step("bundle");
  const child = Bun.spawn([process.execPath, PROD_TS, config.entry, jsOut, ...pathArgs, ...defineArgs], {
    windowsHide: true,
    stdin: "ignore",
    cwd: PKG_DIR,
    stdout: "pipe",
    stderr: "pipe",
    ...(options.shaderCompiler ? { env: { ...process.env, SK_REDSLANGC: resolve(options.shaderCompiler) } } : {}),
  });
  const [stdout, stderr, status] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  if (status !== 0 || !existsSync(jsOut)) {
    throw new Error(`the production bundle of ${config.entry} failed\n${stdout}${stderr}`.trimEnd());
  }
  for (const line of `${stdout}${stderr}`.trim().split(/\r?\n/)) {
    if (!line) continue;
    const text = line.replace(/^\[prod\] /, "");
    const made = /^prod build: (.*?) -> /.exec(text);
    if (made) progress.detail(made[1]!);
    else if (text.startsWith("advisory: ")) progress.warn(text.slice("advisory: ".length));
    else progress.info(text);
  }
  const script = readFileSync(jsOut);
  const scripts = readBuilderScripts(scriptsJson);
  const windowJson = readFileSync(join(work, "window.json"));
  const styles: BuildStyles | undefined = existsSync(stylesJson)
    ? JSON.parse(readFileSync(stylesJson, "utf8"))
    : undefined;
  const msBundle = performance.now() - tb;
  if (aot) {
    const color = options.color ?? false;
    await aotCheck(
      options.target,
      options.configPath,
      progress,
      color,
      host?.info.stdModules,
      options.shaderCompiler,
      mini,
    );
  } else {
    const allow = parseCheckConfig(config.raw.check).allow;
    const framework = frameworkBuildLines({ appRoot: config.appRoot, entry: config.entry, styles, allow });
    for (const line of [...cssWarnings(config, styles), ...framework]) progress.warn(line);
  }

  progress.step("assets");
  const ta = performance.now();
  const collected = collectAssets(
    config.appRoot,
    config.assets,
    config.assetsDeclared,
    styles?.compiledCss !== undefined ? false : config.publicDir,
  );
  warnings.push(...collected.warnings);
  // What the bundle's imports referred to (`?url`, image imports): they live under src/ or in a
  // package, which the "assets" walk never packages, so they are added here.
  const known = new Map(collected.files.map((f) => [f.key, f]));
  for (const a of readBuilderAssets(assetsJson)) {
    const prev = known.get(a.key);
    if (prev) {
      if (resolve(prev.path) !== resolve(a.path)) {
        warnings.push(
          `${JSON.stringify(a.key)}: an import refers to ${a.path}, but "assets" packages ${prev.path} under that key — the import's file wins`,
        );
        prev.path = a.path;
        prev.size = statSync(a.path).size;
      }
      continue;
    }
    const file: AssetFile = { key: a.key, path: a.path, size: statSync(a.path).size };
    known.set(a.key, file);
    collected.files.push(file);
  }
  const keepAsset = signingFileFilter(signingFiles);
  if (keepAsset) collected.files = collected.files.filter((asset) => keepAsset(asset.path));
  if (mini && scripts.length) {
    const keys = new Set(scripts.map((s) => s.key));
    const keepAssetFile = excludeFiles(scripts.map((s) => s.source));
    collected.files = collected.files.filter((file) => !keys.has(file.key) && keepAssetFile(file.path));
  }
  collected.files.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  collected.totalBytes = collected.files.reduce((n, f) => n + f.size, 0);
  const msAssets = performance.now() - ta;
  if (collected.totalBytes > MAX_PAYLOAD_BYTES) {
    throw new Error(
      `the assets are ${(collected.totalBytes / 2 ** 20).toFixed(0)} MiB — more than a single exe should carry ` +
        `(limit ${MAX_PAYLOAD_BYTES / 2 ** 20} MiB). Ship large media beside the exe instead.`,
    );
  }
  if (collected.totalBytes > WARN_PAYLOAD_BYTES) {
    warnings.push(`the assets are ${(collected.totalBytes / 2 ** 20).toFixed(0)} MiB — every byte is inside the exe`);
  }

  const split = singleFile ? { own: collected.files, packs: [] } : splitPacks(collected.files, config.packs);
  const packs: BuiltPack[] = [];
  for (const p of split.packs) {
    if (!p.files.length) {
      warnings.push(`sk.config.json "packs": ${JSON.stringify(p.name)} takes no asset — no ${p.name}.skpk is written`);
      continue;
    }
    packs.push(writePack(p.name, p.files, format));
  }
  const inputs: SkpkInput[] = [
    {
      name: NAMES.META,
      kind: KIND.META,
      data: enc.encode(appMeta(config, variant, host, collected.files.length, packs, options.mode)),
    },
    { name: NAMES.WINDOW, kind: KIND.WINDOW, data: windowJson },
    ...(mini ? [] : [{ name: NAMES.SCRIPT, kind: KIND.SCRIPT, data: script }]),
    ...split.own.map((f) => ({ name: f.key, kind: KIND.ASSET, data: new Uint8Array(readFileSync(f.path)) })),
    ...(effects?.inputs ?? []),
    ...shaderInputs(shadersJson),
  ];
  const skpk = join(work, "app.skpk");
  const icuData = host ? icuDataPath(host) : null;
  let icu: Uint8Array | null = null;
  if (config.intl === "full" && icuData) {
    if (!existsSync(icuData)) {
      const restore =
        host?.source === "--workload"
          ? `Cargo writes it beside the exe it builds (target/<triple>/<profile>); copy it along with the exe`
          : `reinstall the workload (${installCommand(variant, config.edition)})`;
      throw new HostError(
        `the ${variant} workload links only the root ICU locale and the rest of its ICU data, ${icuData}, is missing — ` +
          `${restore}, or set "intl": "invariant" in sk.config.json to ship without it`,
      );
    }
    if (singleFile) {
      inputs.push({
        name: `${NAMES.ICU_DIR}${basename(icuData)}`,
        kind: KIND.ICU_DATA,
        data: new Uint8Array(readFileSync(icuData)),
        alignLog2: 12,
      });
    } else icu = writeIcuPack(icuData, format);
  } else if (config.intl === "invariant" && host && !icuData) {
    warnings.push(
      host.info.icu?.linked === "system"
        ? `"intl": "invariant" changes nothing on macOS, where the app uses the system's ICU`
        : '"intl": "invariant" ships no ICU data, but this workload links every locale itself, so Intl keeps them all',
    );
  }
  progress.detail(`${collected.files.length} files · ${kib(collected.totalBytes)}`);

  const appContainer = containerName(platform);
  const containers = new Map<string, Uint8Array | null>([[appContainer, null]]);
  for (const dir of [outDir, work]) {
    for (const file of existsSync(dir) ? readdirSync(dir) : [])
      if (SCRIPT_CONTAINER.test(file)) containers.set(file, null);
  }
  const images: PackageInput["images"] = [];
  let native: NativeBuild | null = null;
  let scriptImages: ScriptImages | null = null;
  const tn = performance.now();
  if (hostNative) {
    const kernels =
      kernelTarget && existsSync(kernelPlans) ? compileKernels(host!.exe, readFileSync(kernelPlans)) : undefined;
    if (kernels) {
      const label =
        formatKernels === 5
          ? `SIMD kernel code · ${kernelTarget}`
          : `${formatKernels === 1 ? "kernelF32" : "kernel32"} ${kernelTarget} code`;
      progress.info(`${label} · ${kernels.length} bytes`);
    }
    native = await buildNative({
      source: script,
      kernels,
      aot: hostNative,
      compilerPath: options.aotCompiler ?? (mini ? (process.env.SK_AOT_COMPILER ?? process.env.SK_AOT_EXE) : undefined),
      work: join(work, "aot"),
      removed: removedFeatures(host?.info.features ?? []),
      workload: host?.info.variant ?? variant,
      place: singleFile ? { place: "executable" } : { place: "beside", file: appContainer },
      progress,
      log,
    });
    inputs.push(...native.inputs);
    if (singleFile) images.push({ image: native.image, names: APP_SECTIONS, kernels });
    else if (platform === "macos") {
      containers.set(appContainer, appendMachOImage(readTemplate(host!, platform), native.image, kernels));
    } else {
      const container = appendImageSections(readTemplate(host!, platform), native.image, APP_SECTIONS, kernels);
      containers.set(appContainer, withUnwindTable(container, [APP_SECTIONS]));
    }
    if (scripts.length && singleFile && !mini) {
      progress.info(
        `the app's ${scripts.length} worker and worklet script(s) run from their JavaScript: ` +
          `"publishSingleFile" builds compile only the app into an image`,
      );
    } else if (scripts.length) {
      const sources = scripts.map((s): ScriptSource => {
        const asset = known.get(s.key);
        if (!asset) throw new Error(`${s.key}: the bundle of ${s.source} is not among the app's assets`);
        return {
          kind: s.kind === "worklet" ? "worklet" : "worker",
          key: s.key,
          bytes: new Uint8Array(readFileSync(asset.path)),
          name: relative(config.appRoot, s.source).split(sep).join("/"),
        };
      });
      scriptImages = await buildScriptImages({
        scripts: sources,
        compiler: native.compiler,
        work: join(work, "aot"),
        removed: removedFeatures(host?.info.features ?? []),
        workload: host?.info.variant ?? variant,
        platform,
        progress,
      });
      inputs.push(...scriptImages.inputs);
      const template = readTemplate(host!, platform);
      for (const { file, image } of scriptImages.images) {
        containers.set(
          file,
          platform === "macos"
            ? appendMachOImage(template, image)
            : withUnwindTable(appendImageSections(template, image, APP_SECTIONS), [APP_SECTIONS]),
        );
      }
    }
  }
  const msNative = performance.now() - tn;
  const sidecars: Sidecars = { packs, icu, containers };
  if (options.payloadOnly && platform === "windows" && windowsSign) {
    if (signingOptions && signingOptions.enabled !== false && ![...containers.values()].some(Boolean)) {
      throw new ConfigError(
        "this --payload-only build produced no Windows DLL to sign; build the executable to sign it",
      );
    }
    const dir = mkdtempSync(join(work, "windows-sign-"));
    try {
      for (const [file, bytes] of containers) {
        if (!bytes) continue;
        const path = join(dir, file);
        writeFileSync(path, bytes);
        await windowsSign(path);
        containers.set(file, readFileSync(path));
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
  writeSidecars(work, sidecars);
  if (mini) {
    if (!host || !native) throw new HostError("--mini requires a workload and a native AOT image.");
    progress.step("verify mini image");
    const warning = checkMiniImage(
      host.exe,
      native.manifestPath,
      scriptImages && { manifest: scriptImages.manifestPath, directory: work },
    );
    if (warning) warnings.push(warning);
  }
  // The host refuses an unsigned image library; an embedder who bundles it signs it again.
  if (options.payloadOnly && platform === "macos" && process.platform === "darwin") {
    const codesign = Bun.which("codesign");
    const want = options.sign ?? config.macos.sign;
    const identity = want === false ? null : (want ?? AD_HOC);
    for (const [file, bytes] of containers) {
      if (bytes && codesign && identity) signBundle(codesign, join(work, file), identity, null, log);
    }
  }

  let trimmed: Trimmed | null = null;
  let stampedHost = host;
  const cutExe = join(work, "sk-app.trimmed.exe");
  if (host && trimmable && options.mode === "release") {
    progress.step("trim");
    const map = JSON.parse(readFileSync(sourceMap, "utf8")) as RawSourceMap;
    trimmed = trimHost({
      config,
      host: trimmable,
      script: { name: basename(jsOut), code: script.toString("utf8"), map: { map, dir: dirname(sourceMap) } },
      assets: collected.files,
      warn: (line) => warnings.push(line),
    });
    for (const line of trimLines(trimmed)) progress.info(line);
    if (trimmed.removed.length) {
      writeFileSync(cutExe, trimmed.exe);
      stampedHost = { ...host, exe: cutExe };
    }
  }

  let packaged: Packaged | null = null;
  let workPayload: Uint8Array;
  const ts = performance.now();
  progress.step(options.payloadOnly || !host ? "payload" : platform === "macos" ? "app bundle" : "exe");
  if (options.payloadOnly || !stampedHost) {
    workPayload = standalonePayload(inputs, format);
  } else {
    packaged = await PACKAGERS[platform]({
      config,
      keepFile: keepAsset,
      host: stampedHost,
      inputs,
      sidecars,
      images,
      outDir,
      work,
      options,
      windowsSign,
      warnings,
      log,
    });
    workPayload = packaged.payload;
    if (options.standaloneWorkPayload) {
      const base = packaged.stamp?.payloadRva ?? packaged.elf?.payloadOffset ?? 0;
      const alignment =
        format >= SKBANK_FORMAT
          ? inputs.reduce((max, entry) => Math.max(max, 2 ** (entry.alignLog2 ?? 0)), PAGE)
          : PAGE;
      if (base % alignment !== 0) workPayload = standalonePayload(inputs, format);
    }
  }
  if (stampedHost !== host) rmSync(cutExe, { force: true });
  writeFileSync(skpk, workPayload);
  const payloadHash = createHash("sha256")
    .update(readPayload(packaged?.payload ?? workPayload).index)
    .digest("hex");
  let image: ImageSymbols | null = null;
  const holder = singleFile
    ? packaged && { module: basename(packaged.exe), bytes: new Uint8Array(readFileSync(packaged.exe)) }
    : { module: appContainer, bytes: containers.get(appContainer) };
  if (native && holder?.bytes) {
    const written = await imageSymbols(native.compiler.path, join(work, "aot"));
    const address =
      platform === "macos" ? machOImageAddress(holder.bytes) : imageSectionsAddress(holder.bytes, APP_SECTIONS);
    if ("problem" in written)
      warnings.push(`sk symbolicate will not name the functions of the native image: ${written.problem}`);
    else if (address !== null)
      image = { symbols: written.path, module: holder.module, address, lineOffset: native.lineOffset };
  }
  const about = {
    app: { name: config.name, version: config.version, build: payloadHash },
    host: { skathi: host?.info.skathi ?? CLI_VERSION, variant },
    platform,
    arch: process.arch,
    engine: native ? ("aot" as const) : ("jit" as const),
  };
  const workers = scripts.flatMap(({ kind, key }) => {
    const asset = kind === "worklet" ? undefined : known.get(key);
    return asset ? [{ key, script: new Uint8Array(readFileSync(asset.path)) }] : [];
  });
  const symbols = writeSymbols(symbolsDir, script, about, image, workers);
  const msStamp = performance.now() - ts;
  progress.detail(mib(workPayload.length));
  if (packaged?.bundle) progress.detail(mib(packaged.bundle.bytes));
  else if (packaged?.stamp) progress.detail(mib(packaged.stamp.bytes));
  else if (packaged?.elf) progress.detail(mib(packaged.elf.bytes));
  progress.end();

  for (const w of warnings) progress.warn(w);
  return {
    config,
    platform,
    variant,
    exe: packaged?.exe ?? null,
    skpk,
    host,
    stamp: packaged?.stamp ?? null,
    bundle: packaged?.bundle ?? null,
    elf: packaged?.elf ?? null,
    assets: collected.files,
    bundleBytes: script.length,
    aotInputs: options.aotInputs ? join(work, "aot-inputs", "manifest.json") : null,
    symbols,
    trim: trimmed && { removed: trimmed.removed, kept: trimmed.kept, saved: trimmed.saved },
    effects: effects && {
      names: effects.effects.names,
      dir: join(work, "effects"),
      compiler: effects.compiler.path,
    },
    native: native && {
      manifest: native.manifestPath,
      imageBytes: native.imageBytes,
      container: singleFile
        ? null
        : join(
            packaged?.bundle ? join(packaged.bundle.app, "Contents", "Frameworks") : packaged ? outDir : work,
            appContainer,
          ),
      entry: native.entry,
      compiler: native.compiler.path,
      ms: Math.round(msNative),
      scripts: scriptImages && {
        manifest: scriptImages.manifestPath,
        imageBytes: scriptImages.imageBytes,
        containers: scriptImages.images.map(({ file }) =>
          join(packaged?.bundle ? join(packaged.bundle.app, "Contents", "Frameworks") : packaged ? outDir : work, file),
        ),
      },
    },
    payloadBytes: workPayload.length,
    packs: packs.map((p) => ({
      name: p.name,
      path: join(work, p.file),
      bytes: p.blob.length,
      assets: p.assets.length,
    })),
    icu: icu && { path: join(work, ICU_PACK), bytes: icu.length },
    warnings,
    ms: {
      bundle: Math.round(msBundle),
      assets: Math.round(msAssets),
      stamp: Math.round(msStamp),
      total: Math.round(performance.now() - t0),
    },
  };
}

export function summary(r: BuildResult, color = false): string {
  const p = paint(color);
  const c = r.config;
  const storage =
    r.platform === "macos"
      ? `~/Library/Application Support/${c.name}/storage`
      : r.platform === "linux"
        ? `~/.local/share/${c.name}/storage`
        : `%LOCALAPPDATA%\\${c.name}\\storage`;
  const row = (label: string, text: string) => `  ${p.dim(label.padEnd(8))} ${text}`;
  const bad = (ok: boolean, yes: string, no: string) => (ok ? yes : p.yellow(no));
  const lines = [`${p.bold(`${c.productName} ${c.version}`)} ${p.dim(`name "${c.name}", storage ${storage}`)}`];
  if (r.stamp && r.exe) {
    const s = r.stamp;
    lines.push(
      row("exe", p.cyan(r.exe)),
      row(
        "",
        `${mib(s.bytes)}, ${r.variant} workload, subsystem ${s.subsystem === 2 ? "GUI" : "console"}, ` +
          `${s.iconCount ? `${s.iconCount} icon` : "no icon"}, ` +
          bad(s.dataAligned, "data page-aligned", "data NOT aligned"),
      ),
    );
  }
  if (r.elf) {
    const e = r.elf;
    lines.push(
      row("exe", p.cyan(e.out)),
      row(
        "",
        `${mib(e.bytes)}, ${r.variant} workload (${e.machine}), payload appended at ${e.payloadOffset}, ` +
          bad(e.dataAligned, "data page-aligned", "data NOT aligned"),
      ),
    );
  }
  if (r.bundle) {
    const b = r.bundle;
    const icon = b.iconSizes.length ? `icon ${b.iconSizes.join("/")} px` : "no icon";
    const signed =
      b.signed === "-" ? "signed ad hoc" : b.signed ? `signed as ${JSON.stringify(b.signed)}` : p.yellow("NOT signed");
    lines.push(
      row("app", p.cyan(b.app)),
      row("", `${mib(b.bytes)}, ${r.variant} workload, ${b.bundleId}, ${icon}, ${signed}`),
    );
    if (b.signNote) lines.push(row("", p.dim(b.signNote)));
  }
  lines.push(
    row(
      "bundle",
      `${kib(r.bundleBytes)} ${r.variant === "mini" ? "AOT input" : "script"}, ${r.assets.length} asset(s) ${kib(r.assets.reduce((n, a) => n + a.size, 0))}`,
    ),
    row("payload", `${kib(r.payloadBytes)} ${p.dim(r.skpk)}`),
  );
  if (r.effects) {
    lines.push(
      row("effects", `${r.effects.names.join(", ")} ${p.dim(effectFormats(effectTarget(r.platform)).join(" · "))}`),
    );
  }
  if (r.native) {
    lines.push(
      row(
        "native",
        `${mib(r.native.imageBytes)} image ${r.native.container ? `in ${basename(r.native.container)} beside the exe` : "in the exe"}, entry ${r.native.entry} ` +
          p.dim(r.native.manifest),
      ),
    );
    const scripts = r.native.scripts;
    if (scripts?.containers.length) {
      lines.push(
        row(
          "",
          `${mib(scripts.imageBytes)} in ${scripts.containers.length} worker/worklet image(s), each in its own container beside the app's ` +
            p.dim(scripts.manifest),
        ),
      );
    }
  }
  for (const pk of r.packs)
    lines.push(row("pack", `${pk.name}: ${pk.assets} asset(s), ${kib(pk.bytes)} ${p.dim(pk.path)}`));
  lines.push(row("symbols", `source map and debug ID, not shipped ${p.dim(dirname(r.symbols))}`));
  if (r.icu) lines.push(row("icu", `every locale, ${mib(r.icu.bytes)} ${p.dim(r.icu.path)}`));
  lines.push(`${p.green("done")} in ${seconds(r.ms.total)}`);
  return lines.join("\n");
}
