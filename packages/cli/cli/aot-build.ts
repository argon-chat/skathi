// Mini validates the application and script images before the CLI stamps the executable.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { dirname, join, resolve } from "node:path";
import {
  AotError,
  compileNative,
  compilerInfo,
  compilerMismatch,
  nativeManifest,
  removedFeatureProblem,
  repoSkAot,
  scriptsManifest,
  type ScriptImage,
} from "../aot/native";
import { scriptContainerName } from "./image-sections";
import { loadPin, pinnedCompilerInfo, type CompilerInfo } from "../aot/pin";
import { TRANSFORM } from "../aot/transform";
import { diagnosticLine } from "../check/finding";
import { exitCode, formatPretty, runCheck, type CheckReport } from "../check/index";
import type { KernelFormat } from "../intrinsics";
import { ConfigError, miniVariant } from "./config";
import { CLI_VERSION, HostError, REPO_ROOT, type HostAot, type ResolvedHost } from "./host";
import { cachedAotCompiler, fetchAotCompiler, type OnBytes } from "./host-fetch";
import type { Platform } from "./platform";
import { KIND, NAMES, type SkpkInput } from "./skpk";
import type { Progress } from "./term";

/** `--aot`, `--no-aot` and `--aot-compiler <exe>`; an unset `aot` leaves sk.config.json "aot" in charge. */
export function aotFlags(flags: Record<string, string | boolean>): {
  aot: boolean | undefined;
  aotCompiler: string | undefined;
} {
  if (flags.aot === true && flags["no-aot"] === true) throw new ConfigError("--aot and --no-aot contradict each other");
  const compiler = flags["aot-compiler"];
  if (compiler !== undefined && (typeof compiler !== "string" || !compiler.trim()))
    throw new ConfigError("--aot-compiler needs the path to the sk-aot executable");
  return {
    aot: flags["no-aot"] === true ? false : flags.aot === true ? true : undefined,
    aotCompiler: typeof compiler === "string" ? resolve(compiler.trim()) : undefined,
  };
}

/** Why this build cannot be AOT-compiled here, or null. */
export function aotPlatformProblem(
  target: Platform,
  here: { platform: string; arch: string } = { platform: process.platform, arch: process.arch },
): string | null {
  if (target === "windows" && here.platform === "win32" && here.arch === "x64") return null;
  if (target === "macos" && here.platform === "darwin" && here.arch === "arm64") return null;
  if (target === "linux" && here.platform === "linux" && here.arch === "x64") return null;
  const required = target === "macos" ? "macOS arm64" : target === "linux" ? "Linux x64" : "Windows x64";
  return `Mini AOT for ${target} requires ${required}. Build on ${required} or use --no-aot here.`;
}

/** The host's native AOT identity; an error when the host cannot load app images. */
export function hostAot(host: ResolvedHost): HostAot {
  const aot = host.info.aot;
  if (
    !miniVariant(host.info.variant) ||
    !host.info.features.includes("no-jsc") ||
    !host.info.features.includes("native-aot") ||
    !aot
  )
    throw new HostError(`${host.exe} cannot run Mini AOT images. Use a matching Mini workload or build with --no-aot.`);
  if (aot.transform !== TRANSFORM) {
    throw new HostError(
      `${host.exe} expects native images made with the ${aot.transform} transform and this sk makes ${TRANSFORM} — ` +
        "use the sk that matches the workload",
    );
  }
  if (aot.engine !== host.info.jscPin) {
    throw new HostError(`${host.exe} reports different JavaScriptCore pins in jscPin and its native AOT identity`);
  }
  const scripts = aot.preludeScripts;
  const mismatch = compilerMismatch(aot, pinnedCompilerInfo(loadPin()));
  if (mismatch || !scripts)
    throw new HostError(
      `${host.exe} ${mismatch ?? "does not provide AOT preludes"}. Use a Mini workload matching this SDK.`,
    );
  if (
    !Array.isArray(scripts) ||
    scripts.length !== 2 ||
    !scripts.every((s) => typeof s === "string") ||
    createHash("sha256").update(scripts.join("\0")).digest("hex") !== aot.preludeSha256
  )
    throw new HostError(`${host.exe} reports invalid AOT prelude scripts or a mismatched preludeSha256`);
  return aot;
}

export function checkMiniImage(
  exe: string,
  manifest: string,
  scripts?: { manifest: string; directory: string } | null,
): string {
  const image = join(dirname(manifest), "app.image");
  const args = ["--sk-check-image", image, manifest];
  if (scripts) args.push(scripts.manifest, scripts.directory);
  const checked = spawnSync(exe, args, {
    windowsHide: true,
    encoding: "utf8",
    timeout: 30_000,
  });
  if (checked.error || checked.status !== 0) {
    const reason = checked.stderr?.trim() || checked.error?.message || checked.signal || `exit ${checked.status}`;
    throw new HostError(`The mini workload could not validate the AOT image. No executable was written.\n${reason}`);
  }
  return checked.stdout.trim();
}

export interface CompilerChoice {
  path: string;
  info: CompilerInfo;
  source: "--aot-compiler" | "SK_AOT_COMPILER" | "SK_AOT_EXE" | "repo" | "cache" | "release";
}

/**
 * The sk-aot matching `aot`, first hit wins: --aot-compiler or SK_AOT_COMPILER (must match);
 * the checkout's own build; the cache; a download from this version's release.
 */
export async function resolveAotCompiler(
  aot: HostAot,
  named: string | undefined,
  log: (line: string) => void,
  onBytes?: OnBytes,
): Promise<CompilerChoice> {
  const explicit = named ?? process.env.SK_AOT_COMPILER ?? process.env.SK_AOT_EXE;
  if (explicit) {
    const info = await compilerInfo(explicit);
    const mismatch = compilerMismatch(info, aot);
    if (mismatch) throw new AotError(`${explicit} compiles for another workload: ${mismatch}`);
    return {
      path: explicit,
      info,
      source: named ? "--aot-compiler" : process.env.SK_AOT_COMPILER ? "SK_AOT_COMPILER" : "SK_AOT_EXE",
    };
  }
  const tried: string[] = [];
  const candidates: { path: string; source: "repo" | "cache" }[] = [];
  if (REPO_ROOT) candidates.push({ path: repoSkAot(REPO_ROOT), source: "repo" });
  candidates.push({ path: cachedAotCompiler(CLI_VERSION), source: "cache" });
  for (const c of candidates) {
    if (!existsSync(c.path)) continue;
    const info = await compilerInfo(c.path);
    const mismatch = compilerMismatch(info, aot);
    if (!mismatch) return { ...c, info };
    tried.push(`${c.path}: ${mismatch}`);
  }
  if (process.env.SK_HOST_OFFLINE === "1") {
    throw new AotError(
      `no sk-aot matches the workload${tried.length ? `:\n  ${tried.join("\n  ")}` : ""}\n` +
        "SK_HOST_OFFLINE=1 forbids downloading it. Pass --aot-compiler <path>.",
    );
  }
  const fetched = await fetchAotCompiler({ log, onBytes });
  const mismatch = compilerMismatch(fetched.info, aot);
  if (mismatch) throw new AotError(`the Skathi ${CLI_VERSION} release's sk-aot: ${mismatch}`);
  return { path: fetched.path, info: await compilerInfo(fetched.path), source: "release" };
}

/** `sk check` over the app: errors (and fatal findings) refuse the build with the report; warnings are printed. */
export async function aotCheck(
  target: string,
  configPath: string | undefined,
  progress: Progress,
  color: boolean,
  stdModules?: readonly string[],
  shaderCompiler?: string,
  sourceArgs: readonly string[] = [],
): Promise<CheckReport> {
  const report = await runCheck({
    target,
    configPath,
    toolVersion: CLI_VERSION,
    progress,
    stdModules,
    shaderCompiler,
    sourceArgs,
    aot: true,
  });
  const code = exitCode(report, false);
  if (code !== 0) {
    throw new ConfigError(
      `sk check found what a native image cannot run, so the AOT build stops here:\n\n${formatPretty(report, { color })}\n\n` +
        (report.diagnostics.some((d) => d.code === "SK7002" || d.code === "SK7003")
          ? "Fix the kernel errors before building. Run sk explain <CODE> for details."
          : "Fix the errors (sk explain <CODE> says how), or build with --no-aot."),
    );
  }
  for (const d of report.diagnostics) progress.warn(diagnosticLine(d));
  return report;
}

export interface NativeBuild {
  writeManifest(scripts: ScriptImages | null): SkpkInput;
  image: Uint8Array;
  manifestPath: string;
  imageBytes: number;
  entry: number;
  /** Lines of the image's input before app.prod.js. */
  lineOffset: number;
  compiler: CompilerChoice;
}

export function kernelFormat(info: ResolvedHost["info"] | undefined): KernelFormat | undefined {
  const version = info?.kernel32Format;
  if (version === 2 || version === 3 || version === 4 || version === 5) return version;
  return info?.kernelF32Format === 1 ? 1 : undefined;
}

export function kernel32Target(
  platform: Platform,
  info: ResolvedHost["info"],
  arch: "arm64" | "x64" | undefined,
): "AVX2" | "NEON" | undefined {
  if (!kernelFormat(info)) return;
  if ((platform === "windows" || platform === "linux") && arch === "x64" && info.kernelF32Avx2 === 1) return "AVX2";
  if (platform === "macos" && arch === "arm64" && info.kernelF32Neon === 1) return "NEON";
  return undefined;
}

/** A bare workload compiles all plans together. An empty reply means its built-in loops cover them all. */
export function compileKernels(exe: string, plans: Uint8Array): Uint8Array | undefined {
  if (!plans.length) return;
  if (plans.length > 4 << 20) throw new AotError("The SIMD kernel plans exceed 4 MiB. Reduce the number of kernels.");
  const maxBuffer = 32 << 20;
  const timeout = 30_000;
  const result = spawnSync(exe, ["--sk-compile-kernels"], {
    input: plans,
    maxBuffer,
    timeout,
    windowsHide: true,
  });
  const command = `${exe} --sk-compile-kernels`;
  const code = result.error && "code" in result.error ? result.error.code : undefined;
  if (code === "ENOBUFS" || result.stdout?.length > maxBuffer || result.stderr?.length > maxBuffer)
    throw new AotError(
      `${command} exceeded the ${maxBuffer >> 20} MiB output limit. Reduce the number of kernels or check for excessive workload diagnostics.`,
    );
  if (code === "ETIMEDOUT")
    throw new AotError(
      `${command} timed out after ${timeout / 1000} seconds. Reduce the number of kernels or check the workload if the timeout persists.`,
    );
  if (result.error || result.status !== 0) {
    const why = result.error?.message ?? result.signal ?? `exit ${result.status}`;
    const help = result.pid ? "" : " Check the workload path or reinstall the workload.";
    throw new AotError(`${command} failed (${why}).${help}\n${result.stderr?.toString().trim() ?? ""}`.trimEnd());
  }
  return result.stdout.length ? result.stdout : undefined;
}

/** The app's image and its manifest, written also to `work` for inspection. */
export async function buildNative(options: {
  source: Uint8Array;
  container: string | null;
  kernels?: Uint8Array | undefined;
  aot: HostAot;
  compilerPath: string | undefined;
  work: string;
  /** The engine features the workload leaves out, and its name. */
  removed: readonly string[];
  workload: string;
  progress: Progress;
  log: (line: string) => void;
}): Promise<NativeBuild> {
  const { progress, log, aot, work } = options;
  progress.step("AOT toolchain");
  const compiler = await resolveAotCompiler(aot, options.compilerPath, log, (done, total) =>
    progress.bytes(done, total),
  );
  progress.detail(`sk-aot (${compiler.source})`);
  progress.step("native image");
  const source = new TextDecoder().decode(options.source);
  const preludes = aot.preludeScripts;
  if (!preludes) throw new AotError("Mini requires both startup scripts. Use a matching Mini workload.");
  const native = await compileNative({ compiler: compiler.path, source, work, preludes });
  const problem = removedFeatureProblem(native, source, options.removed, options.workload, preludes);
  if (problem) throw new AotError(problem);
  progress.detail(`${(native.image.length / 2 ** 20).toFixed(1)} MiB`);
  const manifest = {
    ...nativeManifest(compiler.info, native, {
      image: options.container ?? "",
      preludeSha256: aot.preludeSha256,
      includesPreludes: true,
    }),
    place: options.container ? "beside" : "executable",
    sourceLineCount: source.split("\n").length - Number(source.endsWith("\n")),
    ...(options.kernels?.length ? { kernelF32Sha256: sha256(options.kernels) } : {}),
  };
  const manifestPath = join(work, "app.native.json");
  return {
    writeManifest(scripts) {
      const text = JSON.stringify(
        scripts ? { ...manifest, scriptsManifestSha256: sha256(scripts.manifest.data) } : manifest,
        null,
        2,
      );
      writeFileSync(manifestPath, text);
      return { name: NAMES.NATIVE_MANIFEST, kind: KIND.NATIVE_MANIFEST, data: new TextEncoder().encode(text) };
    },
    image: native.image,
    manifestPath,
    imageBytes: native.image.length,
    entry: native.entry,
    lineOffset: native.sourceLineOffset ?? 0,
    compiler,
  };
}

/** A worker's or worklet module's bundle, as the payload stores it. */
export interface ScriptSource {
  kind: "worker" | "worklet";
  /** Its asset key in the payload. */
  key: string;
  bytes: Uint8Array;
  /** Its entry file, for messages. */
  name: string;
}

export interface ScriptImages {
  /** The payload entry `sk/scripts.native.json`. */
  manifest: SkpkInput;
  /** The library filename or the image's slot in the executable. */
  images: { id: string; image: Uint8Array }[];
  manifestPath: string;
  imageBytes: number;
}

const sha256 = (bytes: Uint8Array | string) => createHash("sha256").update(bytes).digest("hex");

/** One image per worker and worklet module, compiled side by side (each compile is an sk-aot process of its own). */
export async function buildScriptImages(options: {
  scripts: readonly ScriptSource[];
  embedded: boolean;
  platform: Platform;
  compiler: CompilerChoice;
  work: string;
  removed: readonly string[];
  workload: string;
  progress: Progress;
}): Promise<ScriptImages> {
  const { embedded, compiler, work, progress } = options;
  const scripts = [...options.scripts].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  progress.step("script images");
  const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  const built: ScriptImage[] = [];
  const names = new Map<string, string>();
  const ids = scripts.map((script, i) => {
    if (embedded) return i.toString(16).padStart(4, "0");
    const file = scriptContainerName(script.kind, script.key, options.platform);
    const other = names.get(file.toLowerCase());
    if (other)
      throw new AotError(
        `${other} and ${script.name} would both be compiled into ${file}: an image is named after its file. Rename one of them.`,
      );
    names.set(file.toLowerCase(), script.name);
    return file;
  });
  let next = 0;
  const compileNext = async (): Promise<void> => {
    for (let i = next++; i < scripts.length; i = next++) {
      const { kind, key, bytes, name } = scripts[i]!;
      const label = `the ${kind === "worker" ? "worker" : "audio worklet module"} ${name}`;
      const image = ids[i]!;
      const source = decoder.decode(bytes);
      const native = await compileNative({
        compiler: compiler.path,
        source,
        work: join(work, "scripts", embedded ? image : `${kind}-${key.split("/")[2]}`),
        script: { file: key, label },
      });
      if (native.sourceBundleSha256 !== sha256(bytes))
        throw new AotError(`${label}: the image was compiled from other text than the payload stores under ${key}`);
      const problem = removedFeatureProblem(native, source, options.removed, options.workload, undefined, {
        file: key,
        label,
      });
      if (problem) throw new AotError(problem);
      built[i] = { kind, script: key, image, native };
    }
  };
  const lanes = Math.max(1, Math.min(scripts.length, Math.floor(availableParallelism() / 2)));
  await Promise.all(Array.from({ length: lanes }, compileNext));
  const imageBytes = built.reduce((n, s) => n + s.native.image.length, 0);
  progress.detail(`${built.length} · ${(imageBytes / 2 ** 20).toFixed(1)} MiB`);
  const text = JSON.stringify(scriptsManifest(compiler.info, built, embedded), null, 2);
  mkdirSync(work, { recursive: true });
  const manifestPath = join(work, "scripts.native.json");
  writeFileSync(manifestPath, text);
  return {
    manifest: { name: NAMES.SCRIPTS_NATIVE_MANIFEST, kind: KIND.NATIVE_MANIFEST, data: new TextEncoder().encode(text) },
    images: built
      .map((s) => ({ id: s.image, image: s.native.image }))
      .sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)),
    manifestPath,
    imageBytes,
  };
}
