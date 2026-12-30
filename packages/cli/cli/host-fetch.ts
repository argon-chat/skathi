// Prebuilt bare hosts from the Skathi GitHub release of the CLI's own version, so `sk build`
// needs neither a checkout nor a Rust toolchain. The release (.github/workflows/release.yml,
// scripts/release-hosts.ts) carries one gzipped host per platform, arch and variant, plus
// `hosts.json`, which names each with its sha256 and its `--sk-host-info`: desktop hosts in `hosts`, the
// hosts of other editions in `editions`, by edition, where a CLI older than editions never looks. Cached beside a host: the full ICU data
// when it links only the root locale and the empty native image container when it has the AOT loader.
//
// Assets are read through the GitHub API, so a private repository works with GH_TOKEN or
// GITHUB_TOKEN set. SK_HOST_REPO (owner/name) and SK_HOST_API point elsewhere, a fork or a mirror.

import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import type { CompilerInfo } from "../aot/pin";
import { unpackSymbols } from "./breakpad";
import { DESKTOP, EDITIONS, type Edition, isEdition, miniVariant, type Variant } from "./config";
import {
  CLI_VERSION,
  cachedHost,
  cacheRoot,
  HostError,
  hostEdition,
  icuDataPath,
  imageTemplatePath,
  requireHostArch,
  resolveHost,
  trimTablePath,
  type HostInfo,
  type ResolvedHost,
  type ResolveOptions,
  workloadDir,
} from "./host";
import { currentPlatform, type Platform } from "./platform";

export const MANIFEST_NAME = "hosts.json";
export const DEFAULT_REPO = "argon-chat/skathi";

export interface HostManifestEntry {
  platform: Platform;
  arch: string;
  variant: Variant;
  /** The release asset: the host, gzipped. */
  file: string;
  /** Of the host itself, not of the gzip. */
  sha256: string;
  size: number;
  info: HostInfo;
  /** A host that links only the root ICU locale: the full data, gzipped (`<package>.dat` once cached). */
  icu?: { file: string; sha256: string; size: number };
  /** Mini's empty image container, gzipped (skimage.dll or libskimage.dylib). */
  imageTemplate?: { file: string; sha256: string; size: number };
  /** Where the parts of the host lie that `sk publish` can cut out, gzipped (`trim.json` once cached). */
  trim?: { file: string; sha256: string; size: number };
  /** What `sk symbolicate` reads for a crash report of this host, a Breakpad symbol file packed with zstd; `debugId` is the host's. */
  symbols?: { file: string; sha256: string; size: number; debugId: string };
}

/** sk-aot (`sk build --aot`), matching the release's hosts. */
export interface AotCompilerEntry {
  platform: Platform;
  arch: string;
  /** The release asset: sk-aot, gzipped. */
  file: string;
  /** Of sk-aot itself, not of the gzip. */
  sha256: string;
  size: number;
  /** What `sk-aot info` prints: the frontend, engine and builtin table it compiles for. */
  info: CompilerInfo;
}

export interface HostManifest {
  skathi: string;
  /** Desktop hosts only: a CLI that predates editions reads this list and must never get another edition's host. */
  hosts: HostManifestEntry[];
  aot?: AotCompilerEntry[];
  /** The hosts of every edition but desktop, by edition. */
  editions?: Partial<Record<Edition, HostManifestEntry[]>>;
}

/** The hosts of `edition` a manifest lists. */
export const manifestHosts = (manifest: HostManifest, edition: Edition = DESKTOP): HostManifestEntry[] =>
  (edition === DESKTOP ? manifest.hosts : manifest.editions?.[edition]) ?? [];

/** A manifest from release entries of any edition, each filed by the edition its host reports. */
export function groupManifest(skathi: string, entries: HostManifestEntry[], aot: AotCompilerEntry[]): HostManifest {
  const hosts: HostManifestEntry[] = [];
  const editions: Partial<Record<Edition, HostManifestEntry[]>> = {};
  for (const entry of entries) {
    const edition = hostEdition(entry.info);
    if (!isEdition(edition)) throw new HostError(`${entry.file} is a host of an unknown edition, ${edition}`);
    if (edition === DESKTOP) hosts.push(entry);
    else (editions[edition] ??= []).push(entry);
  }
  return {
    skathi,
    hosts,
    ...(aot.length ? { aot } : {}),
    ...(Object.keys(editions).length ? { editions } : {}),
  };
}

export const hostAssetName = (platform: Platform, arch: string, variant: Variant, edition: string = DESKTOP): string =>
  `sk-host-${platform}-${arch}-${workloadDir(variant, edition)}${platform === "windows" ? ".exe" : ""}.gz`;

export const symbolsAssetName = (platform: Platform, arch: string, variant: Variant, edition: string = DESKTOP) =>
  `sk-symbols-${platform}-${arch}-${workloadDir(variant, edition)}.sym.zst`;

export const trimAssetName = (platform: Platform, arch: string, variant: Variant, edition: string = DESKTOP) =>
  `sk-trim-${platform}-${arch}-${workloadDir(variant, edition)}.json.gz`;

export const icuAssetName = (platform: Platform, arch: string): string => `sk-icu-${platform}-${arch}.dat.gz`;

export const imageTemplateAssetName = (platform: Platform, arch: string): string =>
  `sk-image-template-${platform}-${arch}.${platform === "macos" ? "dylib" : "dll"}.gz`;

export const aotCompilerAssetName = (platform: Platform, arch: string): string =>
  `sk-aot-${platform}-${arch}${platform === "windows" ? ".exe" : ""}.gz`;

export const sha256 = (bytes: Uint8Array): string =>
  new Bun.CryptoHasher("sha256").update(new Uint8Array(bytes)).digest("hex");

interface ReleaseAsset {
  name: string;
  url: string;
  size: number;
}

export interface FetchOptions {
  variant: Variant;
  edition?: Edition | undefined;
  version?: string;
  platform?: Platform;
  arch?: string;
  log?: (line: string) => void;
  onBytes?: OnBytes | undefined;
}

function source() {
  const repo = process.env.SK_HOST_REPO || DEFAULT_REPO;
  const api = (process.env.SK_HOST_API || "https://api.github.com").replace(/\/+$/, "");
  const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;
  const headers: Record<string, string> = { "User-Agent": "skathi-cli", "X-GitHub-Api-Version": "2022-11-28" };
  if (token) headers.Authorization = `Bearer ${token}`;
  return { repo, api, headers };
}

export type OnBytes = (done: number, total: number) => void;

async function download(
  asset: ReleaseAsset,
  headers: Record<string, string>,
  onBytes?: OnBytes,
): Promise<Uint8Array<ArrayBuffer>> {
  const res = await fetch(asset.url, { headers: { ...headers, Accept: "application/octet-stream" } });
  if (!res.ok) throw new HostError(`downloading ${asset.name}: HTTP ${res.status}`);
  if (!onBytes || !res.body) return new Uint8Array(await res.arrayBuffer());
  const total = Number(res.headers.get("content-length")) || asset.size;
  const chunks: Uint8Array[] = [];
  let done = 0;
  for await (const chunk of res.body) {
    chunks.push(chunk);
    done += chunk.length;
    onBytes(done, total);
  }
  const bytes = new Uint8Array(done);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return bytes;
}

interface Release {
  tag: string;
  repo: string;
  headers: Record<string, string>;
  manifest: HostManifest;
  asset: (name: string) => ReleaseAsset | undefined;
}

async function readRelease(version: string): Promise<Release> {
  const { repo, api, headers } = source();
  const tag = `v${version}`;
  const res = await fetch(`${api}/repos/${repo}/releases/tags/${tag}`, {
    headers: { ...headers, Accept: "application/vnd.github+json" },
  });
  if (res.status === 404) {
    throw new HostError(
      `github.com/${repo} has no ${tag} release` +
        (headers.Authorization ? "" : " (a private repository needs GH_TOKEN or GITHUB_TOKEN)"),
    );
  }
  if (!res.ok) throw new HostError(`github.com/${repo} release ${tag}: HTTP ${res.status}`);
  const assets = ((await res.json()) as { assets?: ReleaseAsset[] }).assets ?? [];
  const asset = (name: string) => assets.find((a) => a.name === name);

  const manifestAsset = asset(MANIFEST_NAME);
  if (!manifestAsset) throw new HostError(`release ${tag} of github.com/${repo} has no ${MANIFEST_NAME}`);
  const manifest = JSON.parse(new TextDecoder().decode(await download(manifestAsset, headers))) as HostManifest;
  return { tag, repo, headers, manifest, asset };
}

/** The checked bytes of `name`, unpacked. */
async function fetchAsset(
  release: Release,
  name: string,
  size: number,
  digest: string,
  log: (line: string) => void,
  onBytes?: OnBytes,
): Promise<Uint8Array<ArrayBuffer>> {
  const asset = release.asset(name);
  if (!asset) throw new HostError(`release ${release.tag} lists ${name} in ${MANIFEST_NAME} but does not carry it`);
  log(`downloading ${name} (${(asset.size / 1048576).toFixed(1)} MB) from github.com/${release.repo} ${release.tag}`);
  const packed = await download(asset, release.headers, onBytes);
  const bytes = name.endsWith(".zst") ? unpackSymbols(packed) : Bun.gunzipSync(packed);
  if (bytes.length !== size || sha256(bytes) !== digest) {
    throw new HostError(`${name} does not match the sha256 in ${MANIFEST_NAME}; nothing was cached`);
  }
  return bytes;
}

/** Gunzips `name` and writes it to `dest` only when it matches `size` and `sha256`. */
async function cacheAsset(
  release: Release,
  name: string,
  size: number,
  digest: string,
  dest: string,
  log: (line: string) => void,
  onBytes?: OnBytes,
): Promise<void> {
  const bytes = await fetchAsset(release, name, size, digest, log, onBytes);
  mkdirSync(dirname(dest), { recursive: true });
  const tmp = `${dest}.partial`;
  writeFileSync(tmp, bytes);
  if (process.platform !== "win32") chmodSync(tmp, 0o755);
  rmSync(dest, { force: true });
  renameSync(tmp, dest);
}

/** Downloads the workload for `variant` from the release of `version` into the local cache, checked against `hosts.json`. */
export async function fetchHost(options: FetchOptions): Promise<{ path: string; info: HostInfo }> {
  const version = options.version ?? CLI_VERSION;
  const platform = options.platform ?? currentPlatform();
  const arch = options.arch ?? process.arch;
  requireHostArch(platform, arch);
  const log = options.log ?? (() => {});
  const edition = options.edition ?? DESKTOP;
  const release = await readRelease(version);
  const { manifest, tag } = release;
  const here = manifestHosts(manifest, edition).filter((h) => h.platform === platform && h.arch === arch);
  if (edition !== DESKTOP && !here.length) {
    const elsewhere = [...new Set(manifestHosts(manifest, edition).map((h) => `${h.platform}-${h.arch}`))];
    throw new HostError(
      `there is no ${edition} host for ${platform}-${arch} in Skathi ${version}` +
        (elsewhere.length
          ? `; it has ${edition} hosts for ${elsewhere.join(", ")}`
          : `; the release has no ${edition} hosts at all`),
    );
  }
  const entry = here.find((h) => h.variant === options.variant);
  if (!entry) {
    const offered = here.map((h) => h.variant).join(", ");
    throw new HostError(
      `release ${tag} has no ${workloadDir(options.variant, edition)} workload for ${platform}-${arch}` +
        (offered
          ? ` (it has: ${offered})` +
            (edition === DESKTOP ? "; other variants are built from a checkout with sk workload build" : "")
          : ""),
    );
  }
  const dest = cachedHost(version, options.variant, platform, edition);
  await cacheAsset(release, entry.file, entry.size, entry.sha256, dest, log, options.onBytes);
  const icu = icuDataPath({ exe: dest, info: entry.info });
  if (icu && entry.icu) await cacheAsset(release, entry.icu.file, entry.icu.size, entry.icu.sha256, icu, log);
  if (entry.imageTemplate) {
    const t = entry.imageTemplate;
    await cacheAsset(release, t.file, t.size, t.sha256, imageTemplatePath({ exe: dest }, platform), log);
  }
  rmSync(trimTablePath({ exe: dest }), { force: true });
  if (entry.trim) {
    await cacheAsset(release, entry.trim.file, entry.trim.size, entry.trim.sha256, trimTablePath({ exe: dest }), log);
  }
  writeFileSync(join(dirname(dest), "host.json"), JSON.stringify(entry.info, null, 2) + "\n");
  log(`cached ${workloadDir(options.variant, edition)} workload ${version} → ${dest}`);
  return { path: dest, info: entry.info };
}

/** The cache folder of a version's symbol files, by the debug id of the host they belong to. */
export const SYMBOLS_DIR = "symbols";
const cachedSymbols = (version: string, debugId: string) =>
  join(cacheRoot(currentPlatform()), version, SYMBOLS_DIR, `${debugId}.sym.zst`);

export type SymbolsAnswer =
  | { kind: "found"; debugId: string; file: Uint8Array }
  /** The release was made without symbols. */
  | { kind: "none" }
  /** No host of the release has any of the ids. */
  | { kind: "unknown" };

/** The symbols of the first host of the release of `version` that has one of `debugIds`, from the cache when they are there. */
export async function fetchSymbols(
  version: string,
  debugIds: readonly string[],
  log: (line: string) => void = () => {},
): Promise<SymbolsAnswer> {
  for (const debugId of debugIds) {
    const path = cachedSymbols(version, debugId);
    if (existsSync(path)) {
      return { kind: "found", debugId, file: unpackSymbols(new Uint8Array(readFileSync(path))) };
    }
  }
  const release = await readRelease(version);
  const listed = EDITIONS.flatMap((edition) => manifestHosts(release.manifest, edition)).flatMap(
    (h) => h.symbols ?? [],
  );
  if (!listed.length) return { kind: "none" };
  const entry = listed.find((s) => debugIds.includes(s.debugId));
  if (!entry) return { kind: "unknown" };
  const file = await fetchAsset(release, entry.file, entry.size, entry.sha256, log);
  const path = cachedSymbols(version, entry.debugId);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(`${path}.partial`, Bun.zstdCompressSync(file));
  renameSync(`${path}.partial`, path);
  return { kind: "found", debugId: entry.debugId, file };
}

/** Where the sk-aot of Skathi `version` is cached. */
export const cachedAotCompiler = (version: string, platform: Platform = currentPlatform()) =>
  join(cacheRoot(platform), version, "aot", `sk-aot${platform === "windows" ? ".exe" : ""}`);

/** Downloads sk-aot from the release of `version` into the local cache, checked against `hosts.json`. */
export async function fetchAotCompiler(
  options: Omit<FetchOptions, "variant"> = {},
): Promise<{ path: string; info: CompilerInfo }> {
  const version = options.version ?? CLI_VERSION;
  const platform = options.platform ?? currentPlatform();
  const arch = options.arch ?? process.arch;
  const log = options.log ?? (() => {});
  const release = await readRelease(version);
  const entry = release.manifest.aot?.find((c) => c.platform === platform && c.arch === arch);
  if (!entry) throw new HostError(`release ${release.tag} has no sk-aot for ${platform}-${arch}`);
  const dest = cachedAotCompiler(version, platform);
  await cacheAsset(release, entry.file, entry.size, entry.sha256, dest, log, options.onBytes);
  writeFileSync(join(dirname(dest), "compiler.json"), JSON.stringify(entry.info, null, 2) + "\n");
  log(`cached sk-aot ${version} → ${dest}`);
  return { path: dest, info: entry.info };
}

/**
 * {@link resolveHost}, and when it finds nothing for this OS and no host was named, a download into the
 * cache first. SK_HOST_OFFLINE=1 turns the download off.
 */
export async function resolveOrFetchHost(options: ResolveOptions): Promise<ResolvedHost> {
  try {
    return resolveHost(options);
  } catch (e) {
    const named =
      options.host ?? (miniVariant(options.variant) ? process.env.SK_MINI_HOST : undefined) ?? process.env.SK_HOST;
    const cross = (options.platform ?? currentPlatform()) !== currentPlatform();
    if (!(e instanceof HostError) || named || cross || process.env.SK_HOST_OFFLINE === "1") throw e;
    try {
      await fetchHost({
        variant: options.variant,
        edition: options.edition,
        onBytes: options.onBytes,
        ...(options.log && { log: options.log }),
      });
    } catch (f) {
      throw new HostError(`${e.message}\n(downloading it failed too: ${(f as Error).message})`);
    }
    return resolveHost(options);
  }
}
