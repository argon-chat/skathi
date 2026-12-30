// The hosts a skathi release carries (.github/workflows/release.yml; read by packages/cli/cli/host-fetch.ts).
//
//   bun scripts/release-hosts.ts --out <dir> [--edition <name>] [--variant <name>]... [--native-aot <toolchain-dir>]
//     on each OS: cargo-build each variant of the edition (default: desktop; every published variant and the dev host),
//     gzip it into <dir> and describe it in <dir>/hosts-<platform>-<arch>-<edition>.json. The prod hosts link only the
//     root ICU locale. The full ICU data goes beside them, gzipped, for `sk build` to ship as icu.skpk.
//     Each host is linked with line tables, which go into <dir> as its symbols (host-symbols.ts) and not into the host.
//     --native-aot adds the Mini workloads, matching sk-aot and native library template.
//     The Windows x64 no-devtools host is prepared for "trim": true when possible (trim/table.ts).
//     A full desktop build also packages the shared engine and C header for this architecture.
//   bun scripts/release-hosts.ts --merge <dir>
//     once, over every OS's output: <dir>/hosts.json, desktop hosts in "hosts", the others in "editions"
//   bun scripts/release-hosts.ts --check-tag <tag>
//     fails unless <tag> is v<version> of every npm package the release publishes

import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { DESKTOP, EDITIONS, isEdition, miniVariant, platformVariants } from "../packages/cli/cli/config";
import { loadPin, verifyCompilerInfo } from "./aot/toolchain";
import { compilerInfo, compilerMismatch } from "../packages/cli/aot/native";
import {
  aotCompilerAssetName,
  hostAssetName,
  icuAssetName,
  imageTemplateAssetName,
  MANIFEST_NAME,
  sha256,
  symbolsAssetName,
  trimAssetName,
  type AotCompilerEntry,
  groupManifest,
  type HostManifestEntry,
} from "../packages/cli/cli/host-fetch";
import {
  CLI_VERSION,
  cargoBuildHost,
  checkHost,
  DEV_HOST,
  editionPackage,
  hostEdition,
  hostInfo,
  icuDataPath,
  imageTemplatePath,
  workloadDir,
} from "../packages/cli/cli/host";
import { currentPlatform } from "../packages/cli/cli/platform";
import { unpackSymbols } from "../packages/cli/cli/breakpad";
import { capiHeaders, engineArchive, packageEngine } from "./build-capi";
import { requireDumpSyms, symbolBuild, takeSymbols } from "./host-symbols";
import { makeTrimmable } from "./trim/table";

const ROOT = resolve(import.meta.dir, "..");
const PUBLISHED = ["packages/runtime", "packages/cli", "packages/test", "packages/sentry", "packages/create-skathi"];

const { values } = parseArgs({
  options: {
    out: { type: "string" },
    edition: { type: "string" },
    merge: { type: "string" },
    variant: { type: "string", multiple: true },
    "native-aot": { type: "string" },
    "check-tag": { type: "string" },
  },
});

if (values["check-tag"] !== undefined) {
  const tag = values["check-tag"];
  const wrong = PUBLISHED.map((dir) => {
    const version = (JSON.parse(readFileSync(join(ROOT, dir, "package.json"), "utf8")) as { version?: unknown })
      .version;
    return `v${String(version)}` === tag ? null : `${dir}/package.json is ${String(version)}`;
  }).filter((w) => w !== null);
  if (wrong.length) {
    console.error(`tag ${tag} does not match the published packages: ${wrong.join(", ")}`);
    process.exit(1);
  }
  process.exit(0);
}

if (values.merge) {
  const dir = resolve(values.merge);
  const parts = readdirSync(dir).filter((n) => /^hosts-.+\.json$/.test(n));
  const hosts = parts.flatMap((n) => JSON.parse(readFileSync(join(dir, n), "utf8")) as HostManifestEntry[]);
  const aotParts = readdirSync(dir).filter((n) => /^aot-.+\.json$/.test(n));
  const aot = aotParts.flatMap((n) => JSON.parse(readFileSync(join(dir, n), "utf8")) as AotCompilerEntry[]);
  const beside = hosts.flatMap((h) => [h.icu, h.imageTemplate, h.symbols, h.trim].filter((a) => a !== undefined));
  for (const { file } of [...hosts, ...beside, ...aot]) {
    if (!existsSync(join(dir, file))) throw new Error(`${file} is listed but missing from ${dir}`);
  }
  if (readdirSync(dir).some((n) => n.startsWith("sk-capi-") && n.endsWith(".tar.gz"))) {
    const kits = new Set(
      hosts.filter((h) => hostEdition(h.info) === DESKTOP).map((h) => engineArchive(h.platform, h.arch)),
    );
    for (const name of capiHeaders()) {
      const header = readFileSync(join(ROOT, "crates/sk-capi/include", name));
      for (const kit of kits) {
        const archived = execFileSync("tar", ["-xOzf", join(dir, kit), name]);
        if (!header.equals(archived)) throw new Error(`The ${name} in ${kit} differs from the release header`);
      }
      writeFileSync(join(dir, name), header);
    }
  }
  // Two jobs may write an asset of one name; the download keeps one of them.
  const besideDigests = new Map<string, string>();
  for (const { file, sha256: digest } of beside) {
    const actual = besideDigests.get(file) ?? sha256(unpackSymbols(new Uint8Array(readFileSync(join(dir, file)))));
    besideDigests.set(file, actual);
    if (actual !== digest) throw new Error(`${file} differs between the hosts that list it`);
  }
  const manifest = groupManifest(CLI_VERSION, hosts, aot);
  writeFileSync(join(dir, MANIFEST_NAME), JSON.stringify(manifest, null, 2) + "\n");
  for (const n of [...parts, ...aotParts]) rmSync(join(dir, n));
  const names = hosts.map((h) => `${h.platform}-${h.arch}-${workloadDir(h.variant, hostEdition(h.info))}`);
  console.log(`[release] ${MANIFEST_NAME}: ${names.join(", ")}`);
  process.exit(0);
}

if (!values.out) {
  console.error("release-hosts.ts --out <dir> [--variant <name>]... | --merge <dir> | --check-tag <tag>");
  process.exit(1);
}

const out = resolve(values.out);
mkdirSync(out, { recursive: true });
const edition = values.edition ?? DESKTOP;
if (!isEdition(edition)) throw new Error(`--edition: ${edition} is not an edition — ${EDITIONS.join(", ")}`);
const platform = currentPlatform();
const arch = process.arch;
const compilerDir = values["native-aot"];
const variants = values.variant ?? [
  ...platformVariants(platform).filter((v) => !miniVariant(v) || compilerDir),
  DEV_HOST,
];
if (compilerDir && (edition !== DESKTOP || !platformVariants(platform).includes("mini"))) {
  throw new Error("--native-aot requires a desktop Windows x64, Linux x64 or macOS arm64 build");
}
if (!compilerDir && variants.some(miniVariant)) {
  throw new Error("Mini workloads require --native-aot <directory containing sk-aot>");
}

async function toolchain(dir: string) {
  const path = resolve(dir, platform === "windows" ? "sk-aot.exe" : "sk-aot");
  const info = await compilerInfo(path);
  verifyCompilerInfo({ ...info }, loadPin());
  return { path, info };
}

const aotCompiler = compilerDir ? await toolchain(compilerDir) : null;
const maps = platform === "windows" ? mkdtempSync(join(tmpdir(), "sk-host-maps-")) : null;
function checkLink(variant: string, exe: string, map: string): void {
  const linked = readFileSync(map, "latin1");
  if (/\s\?compileProgram@AOT@JSC@@/.test(linked)) throw new Error(`${variant}: the host links the image compiler`);
  if (miniVariant(variant) && /@JSC@@|JavaScriptCore(?:\.lib)?:/.test(linked)) {
    throw new Error(`${variant}: the host links JavaScriptCore`);
  }
  const listing = spawnSync("llvm-readobj", ["--coff-exports", exe], { encoding: "utf8" });
  if (listing.status !== 0) throw new Error(`llvm-readobj --coff-exports ${exe} failed: ${listing.stderr}`);
  const names = [...listing.stdout.matchAll(/^\s*Name: (\S+)\s*$/gm)].map((m) => m[1]!).sort();
  if (names.some((n) => n.startsWith("rjs_aot_compil")))
    throw new Error(`${variant}: the host exports the image compiler`);
}

/** A file every host of this platform keeps beside it, gzipped into `out` once. */
function besideAsset(file: string, bytes: Uint8Array): { file: string; sha256: string; size: number } {
  const digest = sha256(bytes);
  const path = join(out, file);
  if (existsSync(path) && sha256(Bun.gunzipSync(new Uint8Array(readFileSync(path)))) !== digest) {
    throw new Error(`${file} differs between two hosts of this release`);
  }
  if (!existsSync(path)) writeFileSync(path, Bun.gzipSync(new Uint8Array(bytes), { level: 9 }));
  return { file, sha256: digest, size: bytes.length };
}

const dumpSyms = requireDumpSyms();
const symbols = symbolBuild(platform, editionPackage(edition));
const trims = (variant: string) =>
  platform === "windows" && arch === "x64" && edition === DESKTOP && variant === "no-devtools";
const entries: HostManifestEntry[] = [];
for (const variant of variants) {
  const map = maps && join(maps, `${variant}.map`);
  const reproduce = maps && trims(variant) ? join(maps, `${variant}.tar`) : null;
  const { exe, ms } = cargoBuildHost(variant, console.log, {
    config: symbols.config,
    env: {
      ...symbols.env,
      ...(map ? { SK_HOST_LINK_MAP: map } : {}),
      ...(reproduce ? { SK_HOST_LINK_REPRODUCE: reproduce } : {}),
    },
    edition,
  });
  const table =
    map && reproduce
      ? makeTrimmable(
          { exe, map, reproduce },
          maps,
          (line) => console.log(`[release] ${variant}: ${line}`),
          (why) => {
            const what = `the ${variant} host ships without a trim table, so "trim": true removes nothing from it: ${why}`;
            // GitHub shows this form on the run's page.
            console.log(`::warning title=Trimming::${what.replaceAll("%", "%25").replaceAll(/\r?\n/g, "%0A")}`);
          },
        )
      : null;
  const linkedSize = statSync(exe).size;
  const taken = takeSymbols(dumpSyms, exe, platform, ROOT, variant === DEV_HOST);
  const info = hostInfo(exe);
  if (map) checkLink(variant, exe, map);
  const problem = checkHost(exe, info, variant, false, edition);
  if (problem) throw new Error(problem);
  if (miniVariant(variant) !== !!info.aot) throw new Error(`${variant}: only Mini workloads must report AOT support`);
  if (info.aot && aotCompiler) {
    const mismatch = compilerMismatch(aotCompiler.info, info.aot);
    if (mismatch) throw new Error(`${exe} (${variant}) and ${aotCompiler.path} disagree: ${mismatch}`);
  }
  const bytes = new Uint8Array(readFileSync(exe));
  const file = hostAssetName(platform, arch, variant, hostEdition(info));
  writeFileSync(join(out, file), Bun.gzipSync(bytes, { level: 9 }));
  const symbolsFile = symbolsAssetName(platform, arch, variant, hostEdition(info));
  const packed = Bun.zstdCompressSync(taken.file, { level: 19 });
  writeFileSync(join(out, symbolsFile), packed);
  const entry: HostManifestEntry = {
    platform,
    arch,
    variant,
    file,
    sha256: sha256(bytes),
    size: bytes.length,
    info,
    symbols: { file: symbolsFile, sha256: sha256(taken.file), size: taken.file.length, debugId: taken.debugId },
  };
  const icu = icuDataPath({ exe, info });
  if (icu) {
    if (!existsSync(icu)) throw new Error(`${exe} links only the root ICU locale, but cargo left no ${icu} beside it`);
    entry.icu = besideAsset(icuAssetName(platform, arch), new Uint8Array(readFileSync(icu)));
  }
  if (info.aot && platform !== "linux") {
    const template = new Uint8Array(readFileSync(imageTemplatePath({ exe })));
    entry.imageTemplate = besideAsset(imageTemplateAssetName(platform, arch), template);
  }
  if (table) {
    const digest = sha256(bytes);
    if (table.sha256 !== digest) throw new Error(`${exe} changed after its trim table was made`);
    entry.trim = besideAsset(
      trimAssetName(platform, arch, variant, hostEdition(info)),
      new TextEncoder().encode(JSON.stringify(table)),
    );
  }
  entries.push(entry);
  const mb = (n: number) => `${(n / 1048576).toFixed(1)} MB`;
  console.log(
    `[release] ${file}: ${mb(bytes.length)} (${mb(linkedSize)} as linked), symbols ${mb(packed.length)} packed, ` +
      `cargo ${(ms / 1000).toFixed(0)} s`,
  );
}
writeFileSync(join(out, `hosts-${platform}-${arch}-${edition}.json`), JSON.stringify(entries, null, 2) + "\n");
if (edition === DESKTOP && !values.variant) packageEngine(out);
if (aotCompiler) {
  const bytes = new Uint8Array(readFileSync(aotCompiler.path));
  const file = aotCompilerAssetName(platform, arch);
  writeFileSync(join(out, file), Bun.gzipSync(bytes, { level: 9 }));
  const entry: AotCompilerEntry = {
    platform,
    arch,
    file,
    sha256: sha256(bytes),
    size: bytes.length,
    info: aotCompiler.info,
  };
  writeFileSync(join(out, `aot-${platform}-${arch}.json`), JSON.stringify([entry], null, 2) + "\n");
  console.log(`[release] ${file}: ${(bytes.length / 1048576).toFixed(1)} MB`);
}
