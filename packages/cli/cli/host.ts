// Where `sk build` gets the prebuilt bare host it stamps: `cargo build --release -p sk-app
// --features prod,icu-root` (the whole engine, no app, the root ICU locale), built once per Skathi version and
// variant: standard or Mini, each with or without devtools.
//
// Resolution, first hit wins: 1. `--workload <exe>` or `SK_HOST`; 2. in-repo
// target/x86_64-pc-windows-msvc/release/sk-app.exe, when that is a prod host of this variant and
// version; 3. the local cache (`sk workload add <exe>`, `sk workload build`, or a download from this
// version's GitHub release: host-fetch.ts); 4. an error naming them. Paths per OS are in platform.ts.
// For an app of another edition (sk.config.json "edition"), each step looks for that edition's host: the
// checkout's is the cargo package of EDITION_PACKAGES, the cache folder carries the edition.
//
// A host for another OS cannot be run to ask what it is: only `--workload` / `SK_HOST` names one, its
// format is sniffed, and what it is comes from a `host.json` beside it or is taken on trust, with a warning.
//
// A host and a bundle must come from the same Skathi version (the bundle carries the JS half of
// the `__sk_*` protocol): the CLI refuses a host whose `--sk-host-info` disagrees on the version or
// the runtime protocol (protocol.ts; `--allow-workload-mismatch` is for maintainers).

import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import type { CompilerInfo } from "../aot/pin";
import type { HostCpu } from "../intrinsics";
import type { TrimPart } from "./trim/cut";
import {
  cargoFeatureArgs,
  DESKTOP,
  type Edition,
  EDITIONS,
  ENGINE_FEATURES,
  miniVariant,
  platformVariants,
  requireBuildableEdition,
  variantList,
  VARIANTS,
  type Variant,
} from "./config";
import { appendedPayloadOf, elfMachineOf } from "./elf";
import { bundlePayloadPath, machOArchs } from "./macos-bundle";
import { readPe, RT } from "./pe";
import { currentPlatform, hostsFor, repoHostExe, type Platform } from "./platform";
import { TEMPLATE_NAME } from "./image-sections";
import { MACHO_TEMPLATE_NAME } from "./image-macho";
import { PAYLOAD_NAME } from "./stamp";
import { protocolMismatch } from "./protocol";
import { SKBANK_FORMAT } from "./skbank";

export { protocolMismatch };

export const PKG_DIR = resolve(import.meta.dir, "..");
const PKG: { version: string; engines: { bun: string } } = JSON.parse(
  readFileSync(join(PKG_DIR, "package.json"), "utf8"),
);
export const CLI_VERSION = PKG.version;
export const BUN_RANGE = PKG.engines.bun;

export const REPO_ROOT: string | null = (() => {
  const root = resolve(PKG_DIR, "../..");
  return existsSync(join(root, "Cargo.toml")) && existsSync(join(root, "crates", "sk-app")) ? root : null;
})();

export const REPO_RELEASE_EXE = REPO_ROOT ? repoHostExe(REPO_ROOT, hostsFor(currentPlatform()), "release") : null;

/** The cargo package a checkout builds the host of each edition but desktop from. */
export const EDITION_PACKAGES: Readonly<Partial<Record<Edition, string>>> = { iot: "sk-iot-host" };

export const editionPackage = (edition: Edition): string => EDITION_PACKAGES[edition] ?? "sk-app";

/** The checkout's host of `edition` as cargo builds it for this OS; null outside a checkout. */
export function repoEditionExe(edition: Edition, profile: "release" | "debug"): string | null {
  if (!REPO_ROOT) return null;
  const desktop = repoHostExe(REPO_ROOT, hostsFor(currentPlatform()), profile);
  if (edition === DESKTOP) return desktop;
  return join(dirname(desktop), `${editionPackage(edition)}${currentPlatform() === "windows" ? ".exe" : ""}`);
}

/** The cargo command that builds the checkout's dev host of `edition`. */
export const repoDevBuildCommand = (edition: Edition): string =>
  ["cargo build -p", editionPackage(edition), ...hostsFor(currentPlatform()).cargoTarget].join(" ");

export interface HostInfo {
  mode: "prod" | "dev";
  skathi: string;
  /** The runtime protocol it was built against (protocol.ts); absent on older hosts. */
  protocol?: string;
  crate: string;
  variant: Variant;
  /** Absent on older hosts, which are all desktop. */
  edition?: string;
  devtools: boolean;
  features: string[];
  /** Every `skathi:*` module name it serves, its embedder's included; absent on older hosts. */
  stdModules?: string[];
  cpu?: HostCpu;
  /** The version of the serialized f32 kernel graph understood by this workload. */
  kernelF32Format?: number;
  /** Version 2 adds i32 and masks, 3 adds reductions, 4 adds scalars, 5 adds f64. */
  kernel32Format?: number;
  /** The version of the Windows AVX2 kernel section this workload emits and loads. */
  kernelF32Avx2?: number;
  /** The version of the macOS NEON kernel section this workload emits and loads. */
  kernelF32Neon?: number;
  jscPin: string;
  payloadFormat: number;
  profile: string;
  /** What a dev host reloads in place from `sk dev` besides JS modules; absent on older hosts. */
  devReload?: string[];
  /** A host built with the native AOT loader: what an app image must be compiled against. */
  aot?: HostAot | null;
  /** The ICU data it links; absent on older hosts, which link every locale. */
  icu?: HostIcu;
  /** The parts that can be cut out of it, and whether they are; {@link trimTablePath} says where they lie. */
  trim?: (TrimPart & { removed: boolean })[];
}

export interface HostIcu {
  /** `root`: the root locale only, the rest ships beside the app as icu.skpk (`sk.config.json` "intl"). */
  linked: "full" | "root" | "system";
  /** `icudt79l`; null with the system ICU. */
  package: string | null;
}

/** Where a host that links only the root ICU locale keeps the full data (`<package>.dat` beside it); null for any other host. */
export function icuDataPath(host: { exe: string; info: HostInfo }): string | null {
  const icu = host.info.icu;
  return icu?.linked === "root" && icu.package ? join(dirname(host.exe), `${icu.package}.dat`) : null;
}

/** The empty native image container beside a host (scripts/release-hosts.ts, `cargoBuildHost`). */
export const imageTemplatePath = (host: { exe: string }, platform = currentPlatform()): string =>
  join(dirname(host.exe), platform === "macos" ? MACHO_TEMPLATE_NAME : TEMPLATE_NAME);

/** The table of a host that `sk publish` can cut parts out of (scripts/trim/table.ts). */
export const trimTablePath = (host: { exe: string }): string => join(dirname(host.exe), "trim.json");

export interface HostAot extends CompilerInfo {
  transform: string;
  preludeSha256: string;
  preludeScripts?: readonly [string, string];
}

export interface ResolvedHost {
  exe: string;
  info: HostInfo;
  source: "--workload" | "SK_HOST" | "SK_MINI_HOST" | "repo" | "cache";
  unverified?: string;
}

export function workloadCpu({ exe, info: { cpu }, unverified }: ResolvedHost, platform: Platform): HostCpu | undefined {
  if (!cpu) return;
  // A universal binary answers for one slice, but all slices share the same bundle.
  if (platform === "macos") {
    const slices = machOArchs(exe);
    return slices?.length === 1 && slices[0] === (cpu.arch === "x64" ? "x86_64" : "arm64") ? cpu : undefined;
  }
  if (!unverified) return cpu;
  if (platform === "linux") return elfMachineOf(exe) === (cpu.arch === "x64" ? "x86_64" : "aarch64") ? cpu : undefined;
  try {
    return readPe(exe).machine === (cpu.arch === "x64" ? 0x8664 : 0xaa64) ? cpu : undefined;
  } catch {
    return undefined;
  }
}

export class HostError extends Error {}

export function requireHostArch(platform: Platform, arch: string): void {
  if (platform === "macos" && arch === "x64") {
    throw new HostError(
      "Skathi publishes macOS hosts for Apple silicon only. Run the arm64 CLI on an Apple silicon Mac.",
    );
  }
}

/** True when `exe` already carries an app (asking it for host info would launch it): a stamped resource on Windows, `Contents/Resources/app.skpk` on macOS, an appended payload on Linux. */
export function isStamped(exe: string): boolean {
  const bundled = bundlePayloadPath(exe);
  if (bundled && existsSync(bundled)) return true;
  if (appendedPayloadOf(exe)) return true;
  try {
    return readPe(exe).resources.some((r) => r.type === RT.RCDATA && r.name === PAYLOAD_NAME);
  } catch {
    return false;
  }
}

function formatProblem(exe: string, platform: Platform): string | null {
  if (platform === "windows") return null;
  if (platform === "linux") {
    const machine = elfMachineOf(exe);
    if (!machine) return `${exe} is not an ELF executable — a Linux build needs a Linux workload (sk-app)`;
    if (machine !== "x86_64" && machine !== "aarch64") return `${exe} is an ELF for ${machine}, not x86_64 or aarch64`;
    return null;
  }
  const archs = machOArchs(exe);
  if (!archs) return `${exe} is not a Mach-O executable — a macOS bundle needs a macOS workload (sk-app)`;
  if (!archs.some((a) => a === "arm64" || a === "x86_64"))
    return `${exe} is a Mach-O for ${archs.join(", ")}, not arm64 or x86_64`;
  return null;
}

export function crossHostInfo(
  exe: string,
  variant: Variant,
  platform: Platform,
  edition: Edition = DESKTOP,
): { info: HostInfo; unverified: string } {
  const problem = formatProblem(exe, platform);
  if (problem) throw new HostError(problem);
  const sidecar = join(dirname(exe), "host.json");
  if (existsSync(sidecar)) {
    try {
      const info = JSON.parse(readFileSync(sidecar, "utf8")) as HostInfo;
      if (info.mode && info.skathi && info.variant) {
        return {
          info,
          unverified: `${platform} workload described by ${sidecar}, not run (this is ${process.platform})`,
        };
      }
    } catch {}
  }
  const devtools = variant !== "no-devtools";
  const info: HostInfo = {
    mode: "prod",
    skathi: CLI_VERSION,
    crate: "unknown",
    variant,
    ...(edition === DESKTOP ? {} : { edition }),
    devtools,
    features: ["prod", ...(devtools ? [] : ["no-devtools"]), ...(edition === DESKTOP ? ENGINE_FEATURES : [])],
    jscPin: "unknown",
    payloadFormat: 1,
    profile: "unknown",
  };
  return {
    info,
    unverified:
      `a ${platform} workload cannot be run on ${process.platform} to check it — ${exe} is taken to be a prod ${variant} ${edition} workload ` +
      `of Skathi ${CLI_VERSION}. Put its \`--sk-host-info\` output in ${sidecar} to have it checked.`,
  };
}

export function hostInfo(exe: string, env: NodeJS.ProcessEnv = process.env): HostInfo {
  if (!existsSync(exe)) throw new HostError(`${exe} does not exist`);
  if (isStamped(exe)) {
    throw new HostError(`${exe} is a packaged app, not a bare workload (it already carries a SKPAYLOAD)`);
  }
  const r = spawnSync(resolve(exe), ["--sk-host-info"], { env, encoding: "utf8", timeout: 30_000, windowsHide: true });
  if (r.error) throw new HostError(`${exe} could not be run: ${r.error.message}`);
  const line = (r.stdout ?? "").trim().split(/\r?\n/).pop() ?? "";
  try {
    const info = JSON.parse(line) as HostInfo;
    if (!info.mode || !info.skathi) throw new Error("missing fields");
    return info;
  } catch {
    throw new HostError(
      `${exe} did not answer --sk-host-info (exit ${r.status}). Workloads older than this CLI do not know the flag — ` +
        `rebuild it.\n${(r.stderr ?? "").trim().split(/\r?\n/).slice(-5).join("\n")}`,
    );
  }
}

export function cacheRoot(platform: Platform = currentPlatform()): string {
  return hostsFor(platform).cacheRoot();
}

/** The cache folder of a host of one version: its variant, after its edition for any edition but desktop (`iot-dev`). */
export const workloadDir = (variant: Variant, edition: string = DESKTOP): string =>
  edition === DESKTOP ? variant : `${edition}-${variant}`;

export function parseWorkloadDir(dir: string): { edition: string; variant: Variant } {
  const edition = EDITIONS.find((e) => e !== DESKTOP && dir.startsWith(`${e}-`));
  return edition ? { edition, variant: dir.slice(edition.length + 1) } : { edition: DESKTOP, variant: dir };
}

export const cachedHost = (
  version: string,
  variant: Variant,
  platform: Platform = currentPlatform(),
  edition: string = DESKTOP,
) => join(cacheRoot(platform), version, workloadDir(variant, edition), hostsFor(platform).cachedFile);

/** The host `sk dev` runs: every part, built without `prod`, so it reads a dev dist and hot-reloads. Cached and released beside the prod variants under this name. */
export const DEV_HOST: Variant = "dev";

export const hostEdition = (info: HostInfo): string => info.edition ?? DESKTOP;

/** `sk workload build` for one variant of `edition`, in a checkout. */
export const buildCommand = (variant: Variant, edition: string = DESKTOP): string =>
  `sk workload build ${edition === DESKTOP ? "" : `--edition ${edition} `}${variant}`;

/** `sk workload install` for one variant of `edition`. */
export const installCommand = (variant: Variant, edition: string = DESKTOP): string =>
  `sk workload install ${edition === DESKTOP ? "" : `--edition ${edition} `}${variant}`;

function editionMismatch(exe: string, info: HostInfo, edition: string): string | null {
  const reported = hostEdition(info);
  return reported === edition
    ? null
    : `${exe} is a ${reported} host and the app is built for the ${edition} edition — use a ${edition} workload, ` +
        `or set "edition": "${reported}" in sk.config.json`;
}

/** Whether `info` is a host `sk build` (or `sk dev`, for {@link DEV_HOST}) can use for an app of `edition`; the problem when not. */
export function checkHost(
  exe: string,
  info: HostInfo,
  variant: Variant | null,
  allowMismatch: boolean,
  edition: string = DESKTOP,
): string | null {
  const mismatch = versionMismatch(exe, info, allowMismatch);
  const wrongEdition = editionMismatch(exe, info, edition);
  if (wrongEdition) return wrongEdition;
  if (variant === DEV_HOST) {
    return info.mode === "dev"
      ? mismatch
      : `${exe} is a ${info.mode} workload — sk dev needs one built without --features prod`;
  }
  if (info.mode !== "prod") return `${exe} is a ${info.mode} workload — sk build needs one built with --features prod`;
  if (variant && info.variant !== variant) {
    if (miniVariant(variant) && !miniVariant(info.variant))
      return `${exe} is a ${info.variant} workload. Mini AOT requires ${variant}. Use a Mini workload or build with --no-aot.`;
    if (miniVariant(info.variant) && !miniVariant(variant))
      return `${exe} is a ${info.variant} workload. Build with --aot or select a ${variant} workload.`;
    return `${exe} is the ${info.variant} variant, not ${variant}`;
  }
  if (miniVariant(info.variant)) {
    if (edition !== DESKTOP) return "Mini AOT requires the desktop edition.";
    if (
      !Array.isArray(info.features) ||
      !info.features.includes("no-jsc") ||
      !info.features.includes("native-aot") ||
      !info.aot ||
      typeof info.devtools !== "boolean" ||
      info.devtools === info.features.includes("no-devtools") ||
      (info.variant === "mini-no-devtools" && info.devtools) ||
      info.payloadFormat !== SKBANK_FORMAT
    )
      return `${exe} cannot run Mini AOT images. Use a Mini workload with native-aot, no-jsc and SkBank v${SKBANK_FORMAT}.`;
    return mismatch;
  }
  // Only desktop's composition is known here; another edition's host is taken at its own report.
  if (edition !== DESKTOP) return mismatch;
  if (!VARIANTS.includes(info.variant)) {
    return `${exe} is the ${info.variant} variant, which leaves engine parts out — sk build stamps only ${variantList(VARIANTS)} workloads`;
  }
  const missing = ENGINE_FEATURES.filter((f) => !info.features?.includes(f));
  if (missing.length) return `${exe} lacks ${missing.join(", ")} — rebuild or replace the cached workload`;
  return mismatch;
}

function versionMismatch(exe: string, info: HostInfo, allowMismatch: boolean): string | null {
  if (allowMismatch) return null;
  if (info.skathi !== CLI_VERSION) {
    return (
      `${exe} is Skathi ${info.skathi}, this CLI is ${CLI_VERSION} — the bundle carries the JS half of the ` +
      `workload protocol, so the two must match (--allow-workload-mismatch overrides, for maintainers)`
    );
  }
  const stale = protocolMismatch(exe, info);
  return stale && `${stale} (--allow-workload-mismatch overrides, for maintainers)`;
}

function requireMiniExe(exe: string): void {
  if (currentPlatform() === "linux") {
    if (elfMachineOf(exe) !== "x86_64") throw new HostError(`${exe} must be a Linux x64 Mini workload.`);
    return;
  }
  if (currentPlatform() === "macos") {
    const slices = machOArchs(exe);
    if (slices?.length !== 1 || slices[0] !== "arm64")
      throw new HostError(`${exe} must be a macOS arm64 Mini workload.`);
    return;
  }
  const pe = readPe(exe);
  if (!pe.is64 || pe.machine !== 0x8664) throw new HostError(`${exe} must be a Windows x64 Mini workload.`);
}

/** @deprecated Use resolveHost with the Mini variant for the build. */
export function resolveMiniHost(host?: string, allowMismatch = false): ResolvedHost {
  return resolveHost({ host, variant: "mini", acceptNamedMini: true, allowMismatch });
}

function newestHostSource(): number {
  if (!REPO_ROOT) return 0;
  let newest = 0;
  const visit = (dir: string) => {
    let names: string[];
    try {
      names = readdirSync(dir);
    } catch {
      return;
    }
    for (const name of names) {
      if (name === "node_modules" || name === "target" || name.startsWith(".")) continue;
      const abs = join(dir, name);
      let st;
      try {
        st = statSync(abs);
      } catch {
        continue;
      }
      if (st.isDirectory()) visit(abs);
      else if (/\.(rs|toml|ts|vue|json)$/.test(name)) newest = Math.max(newest, st.mtimeMs);
    }
  };
  visit(join(REPO_ROOT, "crates"));
  visit(join(REPO_ROOT, "apps", "devtools"));
  visit(join(REPO_ROOT, "packages", "runtime", "src"));
  for (const f of ["Cargo.toml", "Cargo.lock"]) {
    try {
      newest = Math.max(newest, statSync(join(REPO_ROOT, f)).mtimeMs);
    } catch {}
  }
  return newest;
}

export interface ResolveOptions {
  host?: string | undefined;
  variant: Variant;
  /** A named Mini host can supply either devtools configuration unless --variant pinned one. */
  acceptNamedMini?: boolean;
  allowMismatch?: boolean | undefined;
  platform?: Platform | undefined;
  /** The app's edition; desktop when absent. */
  edition?: Edition | undefined;
  log?: (line: string) => void;
  onBytes?: ((done: number, total: number) => void) | undefined;
}

export function resolveHost(options: ResolveOptions): ResolvedHost {
  const log = options.log ?? (() => {});
  const allow = options.allowMismatch ?? false;
  const platform = options.platform ?? currentPlatform();
  const edition = options.edition ?? DESKTOP;
  const cross = platform !== currentPlatform();
  const mini = miniVariant(options.variant);
  if (mini && (edition !== DESKTOP || cross || !platformVariants(platform).includes(options.variant)))
    throw new HostError(
      "Mini AOT requires a native desktop build on Windows x64, Linux x64 or macOS arm64. Build with --no-aot on other targets.",
    );
  const envMini = mini ? process.env.SK_MINI_HOST : undefined;
  const explicit = options.host ?? envMini ?? process.env.SK_HOST;
  if (explicit) {
    const exe = resolve(explicit);
    const source = options.host ? "--workload" : envMini ? "SK_MINI_HOST" : "SK_HOST";
    if (cross) {
      if (!existsSync(exe)) throw new HostError(`${exe} does not exist`);
      if (isStamped(exe))
        throw new HostError(`${exe} is a packaged app, not a bare workload (it already carries an app payload)`);
      const { info, unverified } = crossHostInfo(exe, options.variant, platform, edition);
      const problem = checkHost(exe, info, options.variant, allow, edition);
      if (problem) throw new HostError(problem);
      return { exe, info, source, unverified };
    }
    const format = existsSync(exe) ? formatProblem(exe, platform) : null;
    if (format) throw new HostError(format);
    if (mini && existsSync(exe)) requireMiniExe(exe);
    const info = hostInfo(exe);
    const variant = mini && options.acceptNamedMini && miniVariant(info.variant) ? info.variant : options.variant;
    const problem = checkHost(exe, info, variant, allow, edition);
    if (problem) throw new HostError(problem);
    return { exe, info, source };
  }
  if (cross) {
    throw new HostError(
      `a ${platform} build on ${process.platform} needs the workload named: --workload <path to a ${platform} sk-app> ` +
        `(or SK_HOST). This machine's checkout and cache hold ${currentPlatform()} workloads.`,
    );
  }

  const tried: string[] = [];
  const candidates = [repoEditionExe(edition, "release")];
  if (mini && REPO_ROOT) candidates.push(repoHostExe(REPO_ROOT, hostsFor(platform), "compact"));
  for (const repoExe of candidates) {
    if (repoExe && existsSync(repoExe)) {
      try {
        if (mini) requireMiniExe(repoExe);
        const info = hostInfo(repoExe);
        const problem = checkHost(repoExe, info, options.variant, allow, edition);
        if (!problem) {
          if (edition === DESKTOP && statSync(repoExe).mtimeMs < newestHostSource()) {
            log(
              `warning: ${repoExe} is older than the sources it is built from — ` +
                `Run ${buildCommand(options.variant, edition)} to rebuild it.`,
            );
          }
          return { exe: repoExe, info, source: "repo" };
        }
        tried.push(`in-repo: ${problem}`);
      } catch (e) {
        tried.push(`in-repo: ${(e as Error).message}`);
      }
    } else if (repoExe) {
      tried.push(`in-repo: ${repoExe} has not been built`);
    }
  }
  const cached = cachedHost(CLI_VERSION, options.variant, platform, edition);
  if (existsSync(cached)) {
    if (mini) requireMiniExe(cached);
    const info = hostInfo(cached);
    const problem = checkHost(cached, info, options.variant, allow, edition);
    if (!problem) return { exe: cached, info, source: "cache" };
    tried.push(`cache: ${problem}`);
  } else {
    tried.push(`cache: ${cached} does not exist`);
  }

  const build: [string, string][] =
    REPO_ROOT && checkoutBuilds(edition)
      ? [[buildCommand(options.variant, edition), "build it from this checkout (cargo)"]]
      : [];
  const remedies: [string, string][] = [
    [`--workload <${hostsFor(platform).exeFile}>`, "(or SK_HOST=<exe>) a prod workload built from this version"],
    [installCommand(options.variant, edition), `download it from the Skathi ${CLI_VERSION} release`],
    ["sk workload add <exe>", "import one into the local cache"],
    ...build,
  ];
  const width = Math.max(...remedies.map(([how]) => how.length));
  throw new HostError(
    `no ${options.variant} ${edition === DESKTOP ? "" : `${edition} `}Skathi ${CLI_VERSION} workload found.\n` +
      tried.map((t) => `  - ${t}`).join("\n") +
      "\nSupply one of:\n" +
      remedies.map(([how, what]) => `  ${how.padEnd(width)}  ${what}\n`).join(""),
  );
}

export function addHost(exe: string, log: (line: string) => void = () => {}): { path: string; info: HostInfo } {
  const src = resolve(exe);
  const info = hostInfo(src);
  const edition = hostEdition(info);
  const problem = checkHost(src, info, null, true, edition);
  if (problem) throw new HostError(problem);
  if (miniVariant(info.variant)) requireMiniExe(src);
  const dest = cachedHost(info.skathi, info.variant, currentPlatform(), edition);
  mkdirSync(dirname(dest), { recursive: true });
  const tmp = `${dest}.partial`;
  copyFileSync(src, tmp);
  // A POSIX host must stay runnable whatever mode the source had.
  if (process.platform !== "win32") chmodSync(tmp, 0o755);
  rmSync(dest, { force: true });
  renameSync(tmp, dest);
  const icu = icuDataPath({ exe: src, info });
  if (icu && existsSync(icu)) copyFileSync(icu, icuDataPath({ exe: dest, info })!);
  if (miniVariant(info.variant) && currentPlatform() !== "linux" && existsSync(imageTemplatePath({ exe: src })))
    copyFileSync(imageTemplatePath({ exe: src }), imageTemplatePath({ exe: dest }));
  const [table, cachedTable] = [trimTablePath({ exe: src }), trimTablePath({ exe: dest })];
  if (resolve(table) !== resolve(cachedTable)) {
    rmSync(cachedTable, { force: true });
    if (existsSync(table)) copyFileSync(table, cachedTable);
  }
  writeFileSync(join(dirname(dest), "host.json"), JSON.stringify(info, null, 2) + "\n");
  log(`cached ${workloadDir(info.variant, edition)} workload ${info.skathi} (${info.profile}) → ${dest}`);
  return { path: dest, info };
}

function cargo(): string {
  const which = Bun.which("cargo");
  if (which) return which;
  const home = process.env.CARGO_HOME ?? join(process.env.USERPROFILE ?? homedir(), ".cargo");
  const exe = join(home, "bin", process.platform === "win32" ? "cargo.exe" : "cargo");
  if (existsSync(exe)) return exe;
  throw new HostError("cargo is not on PATH — building a workload needs the Rust toolchain (sk build does not)");
}

/** The cargo command line for `variant` of `edition`, plus extra features. */
export function hostCargoArgs(variant: Variant, extra: string[] = [], edition: Edition = DESKTOP): string[] {
  if (miniVariant(variant) && (edition !== DESKTOP || !platformVariants(currentPlatform()).includes(variant)))
    throw new HostError("Build Mini workloads on Windows x64, Linux x64 or macOS arm64 for the desktop edition.");
  const args = variant === DEV_HOST ? [] : cargoFeatureArgs(variant, edition);
  const at = args.indexOf("--features");
  if (extra.length) {
    if (at < 0) args.push("--features", extra.join(","));
    else args[at + 1] = [args[at + 1], ...extra].join(",");
  }
  const platform = currentPlatform();
  // rust-lld ships with rustc; sk-app/build.rs gives it /OPT:SAFEICF, which link.exe lacks (~5 MB).
  const linker = platform === "windows" ? ["--config", 'target.x86_64-pc-windows-msvc.linker="rust-lld"'] : [];
  return ["build", "--release", "-p", editionPackage(edition), ...hostsFor(platform).cargoTarget, ...linker, ...args];
}

export interface CargoExtras {
  features?: string[];
  env?: Record<string, string>;
  edition?: Edition;
  /** `KEY=VALUE` of cargo's configuration. */
  config?: string[];
}

/** A checkout builds the host of every edition but desktop on Linux only, where that host runs. */
const checkoutBuilds = (edition: Edition): boolean => edition === DESKTOP || currentPlatform() === "linux";

/** Throws unless this checkout can build the host of `edition`. */
export function requireCheckoutBuild(edition: Edition): void {
  requireBuildableEdition(edition);
  if (!checkoutBuilds(edition)) {
    throw new HostError(`the ${edition} host runs on Linux only: build it on Linux x64 or arm64`);
  }
}

/** MAINTAINERS ONLY, in a checkout: cargo-builds the bare host for `variant` into the checkout's target/; returns its path. */
export function cargoBuildHost(
  variant: Variant,
  log: (line: string) => void = console.log,
  extras: CargoExtras = {},
): { exe: string; ms: number } {
  if (!REPO_ROOT || !REPO_RELEASE_EXE) {
    throw new HostError(
      "sk workload build runs from a Skathi checkout; elsewhere, use sk workload install or sk workload add <exe>",
    );
  }
  const edition = extras.edition ?? DESKTOP;
  requireCheckoutBuild(edition);
  const args = [
    ...hostCargoArgs(variant, extras.features, edition),
    ...(extras.config ?? []).flatMap((c) => ["--config", c]),
  ];
  log(`cargo ${args.join(" ")}`);
  const t0 = performance.now();
  const r = spawnSync(cargo(), args, {
    cwd: REPO_ROOT,
    stdio: "inherit",
    env: { ...process.env, ...extras.env },
  });
  if (r.status !== 0) throw new HostError(`cargo ${args.join(" ")} failed (exit ${r.status})`);
  const platform = currentPlatform();
  if (miniVariant(variant) && platform !== "linux") {
    // Its own workspace (it needs panic = "abort"), built into the same folder as the host.
    const template = [
      "build",
      "--release",
      "--manifest-path",
      join(REPO_ROOT, "crates", "sk-image", "Cargo.toml"),
      "--target",
      hostsFor(platform).triple,
      "--target-dir",
      dirname(dirname(dirname(REPO_RELEASE_EXE))),
    ];
    log(`cargo ${template.join(" ")}`);
    const t = spawnSync(cargo(), template, {
      cwd: REPO_ROOT,
      stdio: "inherit",
      env: { ...process.env, ...extras.env },
    });
    if (t.status !== 0) throw new HostError(`cargo ${template.join(" ")} failed (exit ${t.status})`);
  }
  return { exe: repoEditionExe(edition, "release") ?? REPO_RELEASE_EXE, ms: Math.round(performance.now() - t0) };
}

/** MAINTAINERS ONLY, in a checkout: builds the bare host for `variant` of `edition` and imports it into the cache. */
export function buildHost(
  variant: Variant,
  log: (line: string) => void = console.log,
  edition: Edition = DESKTOP,
): { path: string; info: HostInfo; ms: number } {
  const { exe, ms } = cargoBuildHost(variant, log, { edition });
  const added = addHost(exe, log);
  if (added.info.variant !== variant) {
    throw new HostError(`built the ${variant} variant but the exe reports ${added.info.variant}`);
  }
  return { ...added, ms };
}
