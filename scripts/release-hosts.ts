// The hosts a skathi release carries (.github/workflows/release.yml; read by packages/cli/cli/host-fetch.ts).
//
//   bun scripts/release-hosts.ts --out <dir> [--edition <name>] [--variant <name>]... [--native-inspector <build.json>]
//       [--no-jit <dir>]
//     on each OS: cargo-build each variant of the edition (default: desktop; every published variant and the dev host),
//     gzip it into <dir> and describe it in <dir>/hosts-<platform>-<arch>-<edition>.json. The prod hosts link only the
//     root ICU locale; the full ICU data they leave out goes beside them, gzipped, for `sk build` to ship as icu.skpk. With --native-inspector (the
//     build.json of scripts/aot/prepare-inspector.ts), every host carries the native AOT loader (an app
//     built with --aot runs from its image), every host with devtools runs the inspector's native image
//     from its companion library, and the sk-aot that compiled it is published beside them
//     (<dir>/aot-<platform>-<arch>.json). A host with the loader comes with the empty container
//     `sk build` writes an app's image into (crates/sk-image), and the inspector's container is made from it.
//     With --no-jit too (the directory of scripts/aot/no-jit.ts --out), the aot-nojit workload is built.
//     Link maps for Windows and macOS AOT hosts enforce exclusion of the image compiler and of the
//     entry points in the JIT and WebAssembly inventories for the no-JIT workload.
//     A full desktop build also packages the shared engine and C header for this architecture.
//   bun scripts/release-hosts.ts --check-no-interpreter <exe> --map <link.map>
//     verify a Windows x64 experimental no-interpreter build locally.
//   bun scripts/release-hosts.ts --merge <dir>
//     once, over every OS's output: <dir>/hosts.json, desktop hosts in "hosts", the others in "editions"
//   bun scripts/release-hosts.ts --check-tag <tag>
//     fails unless <tag> is v<version> of every npm package the release publishes

import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import {
  DESKTOP,
  EDITIONS,
  isEdition,
  NO_JIT_DEVTOOLS_VARIANT,
  NO_JIT_VARIANT,
  noJitVariant,
  platformVariants,
} from "../packages/cli/cli/config";
import { inventoryPath, REMOVED, TRIMMABLE, type Inventory } from "./aot/no-jit";
import { writeInspectorContainer } from "./aot/inspector-container";
import { compilerInfo, compilerMismatch } from "../packages/cli/aot/native";
import {
  aotCompilerAssetName,
  hostAssetName,
  icuAssetName,
  imageTemplateAssetName,
  inspectorAssetName,
  MANIFEST_NAME,
  sha256,
  type AotCompilerEntry,
  groupManifest,
  type HostManifestEntry,
} from "../packages/cli/cli/host-fetch";
import {
  CLI_VERSION,
  cargoBuildHost,
  checkHost,
  DEV_HOST,
  hostEdition,
  hostInfo,
  icuDataPath,
  imageTemplatePath,
  inspectorContainerPath,
  workloadDir,
} from "../packages/cli/cli/host";
import { containerName } from "../packages/cli/cli/image-sections";
import { currentPlatform } from "../packages/cli/cli/platform";
import { capiHeaders, engineArchive, packageEngine } from "./build-capi";

const ROOT = resolve(import.meta.dir, "..");
const PUBLISHED = ["packages/runtime", "packages/cli", "packages/test", "packages/sentry", "packages/create-skathi"];

const { values } = parseArgs({
  options: {
    out: { type: "string" },
    edition: { type: "string" },
    merge: { type: "string" },
    variant: { type: "string", multiple: true },
    "native-inspector": { type: "string" },
    "no-jit": { type: "string" },
    "check-tag": { type: "string" },
    "check-no-interpreter": { type: "string" },
    map: { type: "string" },
  },
});

if (values["check-no-interpreter"] || values.map) {
  if (!values["check-no-interpreter"] || !values.map)
    throw new Error("--check-no-interpreter <exe> needs --map <link.map>");
  const exe = resolve(values["check-no-interpreter"]);
  const info = hostInfo(exe);
  const problem = checkHost(exe, info, NO_JIT_VARIANT, false);
  if (problem) throw new Error(problem);
  for (const feature of ["native-aot", "no-jit", "no-wasm", "no-interpreter"]) {
    if (!info.features.includes(feature)) throw new Error(`${exe} does not declare ${feature}`);
  }
  checkLink(NO_JIT_VARIANT, exe, resolve(values.map), true, false);
  process.exit(0);
}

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
  const beside = hosts.flatMap((h) => [h.icu, h.imageTemplate, h.inspector].filter((a) => a !== undefined));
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
    const actual = besideDigests.get(file) ?? sha256(Bun.gunzipSync(new Uint8Array(readFileSync(join(dir, file)))));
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
if (
  edition !== DESKTOP &&
  (values["native-inspector"] || values["no-jit"] || values.variant?.some((v) => noJitVariant(v)))
) {
  throw new Error(
    `the ${edition} hosts are built without the native AOT loader: drop --native-inspector, --no-jit and the aot-nojit variants`,
  );
}
const platform = currentPlatform();
const arch = process.arch;
// The receipt prepare-inspector.ts writes. Its paths go to every build, so redjs and the devtools
// bundle are not rebuilt between variants; only the hosts with devtools take the feature.
interface InspectorReceipt {
  schema: string;
  stage: string;
  manifest: string;
  bundle: string;
  table: string;
  compiler: string;
}
let inspector: InspectorReceipt | null = null;
if (values["native-inspector"]) {
  inspector = JSON.parse(readFileSync(resolve(values["native-inspector"]), "utf8")) as InspectorReceipt;
  if (inspector.schema !== "skathi.embedded-native-inspector" || inspector.stage !== "native-image") {
    throw new Error(`${values["native-inspector"]} is not a native inspector receipt from prepare-inspector.ts`);
  }
}
const inspectorEnv: Record<string, string> = inspector
  ? {
      REDJS_AOT_BUILTIN_TABLE_DIR: inspector.table,
      SK_DEVTOOLS_BUNDLE: inspector.bundle,
      SK_DEVTOOLS_NATIVE_MANIFEST: inspector.manifest,
      SK_DEVTOOLS_NATIVE_IMAGE_DLL: "",
      SK_DEVTOOLS_NATIVE_IMAGE_CONTAINER: containerName("inspector", platform),
    }
  : {};

// Every host must load what this sk-aot makes: `sk build --aot` downloads it to match them.
const aotCompiler = inspector ? { path: inspector.compiler, info: await compilerInfo(inspector.compiler) } : null;

const noJit = values["no-jit"] ? resolve(values["no-jit"]) : null;
const variants = values.variant ?? [
  ...platformVariants(platform).filter((v) => !noJitVariant(v) || (inspector && noJit)),
  DEV_HOST,
];
if (variants.some(noJitVariant) && !(inspector && noJit)) {
  throw new Error("the no-JIT workloads need --native-inspector and --no-jit <dir>");
}

const maps =
  platform === "windows" || (platform === "macos" && inspector) ? mkdtempSync(join(tmpdir(), "sk-host-maps-")) : null;
const exportsOf = new Map<string, string[]>();
function checkLink(
  variant: string,
  exe: string,
  map: string,
  noInterpreter: boolean,
  verifyFull: boolean,
  reference?: string[],
): string[] {
  const linked = readFileSync(map, "latin1");
  const has = (symbol: string) => linked.includes(` ${symbol} `);
  if (/\s\?compileProgram@AOT@JSC@@/.test(linked)) throw new Error(`${variant}: the host links the image compiler`);
  const entryUse = (noInterpreter ? TRIMMABLE : REMOVED).map((feature) => {
    const names = Object.keys((JSON.parse(readFileSync(inventoryPath(feature), "utf8")) as Inventory).entries);
    return { feature, names, kept: names.filter(has) };
  });
  for (const { feature, names, kept } of entryUse) {
    if (noInterpreter) {
      for (const stub of [feature.abort, feature.throws, feature.skips]) {
        if (stub && !has(stub)) throw new Error(`${variant}: ${map} does not contain ${stub}`);
      }
    }
    if (noJitVariant(variant) && kept.length) {
      throw new Error(`${variant}: the host links ${kept.length} ${feature.name} entry points, among them ${kept[0]}`);
    }
    if (variant === "no-devtools" && verifyFull && kept.length !== names.length) {
      throw new Error(
        `${variant}: ${names.length - kept.length} of scripts/aot/${feature.inventory} are not in the map; it names other symbols than the link`,
      );
    }
  }
  const listing = spawnSync("llvm-readobj", ["--coff-exports", exe], { encoding: "utf8" });
  if (listing.status !== 0) throw new Error(`llvm-readobj --coff-exports ${exe} failed: ${listing.stderr}`);
  const names = [...listing.stdout.matchAll(/^\s*Name: (\S+)\s*$/gm)].map((m) => m[1]!).sort();
  if (names.some((n) => n.startsWith("rjs_aot_compil")))
    throw new Error(`${variant}: the host exports the image compiler`);
  if (reference && reference.join("\n") !== names.join("\n")) {
    throw new Error(`${variant}: the host exports different symbols than its JIT counterpart: ${names.join(", ")}`);
  }
  const counts = entryUse.map(({ feature, names: all, kept }) => `${kept.length} of ${all.length} ${feature.name}`);
  console.log(`[release] ${variant}: ${counts.join(", ")} entry points linked, ${names.length} exports`);
  return names;
}

function checkMacLink(variant: string, map: string): void {
  const linked = readFileSync(map, "utf8");
  const live = linked.split(/^# Symbols:[ \t]*\r?\n/m)[1]?.split(/^# Dead Stripped Symbols:/m)[0];
  if (!live) throw Error(`${variant}: ${map} is missing its live symbol table`);
  const names = new Set(
    [...live.matchAll(/^0x[0-9a-f]+\s+0x[0-9a-f]+\s+\[\s*\d+\]\s+(\S+)/gim)].map((entry) => entry[1]!),
  );
  if (names.size === 0) throw Error(`${variant}: ${map} contains no live symbol records`);
  if (
    [...names].some((name) =>
      /^(__ZN3JSC3AOT(?:14compileProgram|28compileProgramWithMechanisms)|_rjs_aot_compil)/.test(name),
    )
  )
    throw Error(`${variant}: the host links the image compiler`);
  for (const feature of REMOVED) {
    const path = inventoryPath(feature, "macos-arm64");
    const inventory = JSON.parse(readFileSync(path, "utf8")) as Inventory;
    const entries = Object.keys(inventory.entries);
    const kept = entries.filter((name) => names.has(name));
    if (noJitVariant(variant) && kept.length)
      throw Error(`${variant}: the host links ${kept.length} ${feature.name} entry points, among them ${kept[0]}`);
    if (variant === "no-devtools" && kept.length === 0)
      throw Error(`${variant}: ${map} contains no entry points from ${path}`);
    if (noJitVariant(variant))
      for (const stub of [feature.abort, feature.throws, feature.skips]) {
        if (stub && !names.has(`_${stub}`)) throw Error(`${variant}: ${map} is missing ${stub}`);
      }
    console.log(`[release] ${variant}: ${kept.length} of ${entries.length} ${feature.name} entry points linked`);
  }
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

function inspectorImage(receipt: InspectorReceipt): string {
  const manifest = JSON.parse(readFileSync(receipt.manifest, "utf8")) as { image?: unknown };
  if (typeof manifest.image !== "string") throw new Error(`${receipt.manifest} names no image`);
  return join(dirname(receipt.manifest), manifest.image);
}

const entries: HostManifestEntry[] = [];
for (const variant of variants) {
  const devtools = variant === "standard" || variant === DEV_HOST || variant === NO_JIT_DEVTOOLS_VARIANT;
  const map = maps && join(maps, `${variant}.map`);
  const { exe, ms } = cargoBuildHost(variant, console.log, {
    env: {
      ...inspectorEnv,
      ...(noJitVariant(variant) && noJit ? { REDJS_NO_JIT_DIR: noJit } : {}),
      ...(map ? { SK_HOST_LINK_MAP: map } : {}),
    },
    features: inspector ? (devtools ? ["native-aot", "native-inspector"] : ["native-aot"]) : [],
    edition,
  });
  const info = hostInfo(exe);
  const counterpart = variant === NO_JIT_DEVTOOLS_VARIANT ? "standard" : "no-devtools";
  if (map && platform === "macos") checkMacLink(variant, map);
  if (map && platform === "windows")
    exportsOf.set(
      variant,
      checkLink(variant, exe, map, false, !!inspector, noJitVariant(variant) ? exportsOf.get(counterpart) : undefined),
    );
  const problem = checkHost(exe, info, variant, false, edition);
  if (problem) throw new Error(problem);
  if (aotCompiler) {
    const mismatch = info.aot ? compilerMismatch(aotCompiler.info, info.aot) : "the host has no native AOT loader";
    if (mismatch) throw new Error(`${exe} (${variant}) and ${aotCompiler.path} disagree: ${mismatch}`);
  }
  const bytes = new Uint8Array(readFileSync(exe));
  const file = hostAssetName(platform, arch, variant, hostEdition(info));
  writeFileSync(join(out, file), Bun.gzipSync(bytes, { level: 9 }));
  const entry: HostManifestEntry = { platform, arch, variant, file, sha256: sha256(bytes), size: bytes.length, info };
  const icu = icuDataPath({ exe, info });
  if (icu) {
    if (!existsSync(icu)) throw new Error(`${exe} links only the root ICU locale, but cargo left no ${icu} beside it`);
    entry.icu = besideAsset(icuAssetName(platform, arch), new Uint8Array(readFileSync(icu)));
  }
  if (info.aot) {
    const template = new Uint8Array(readFileSync(imageTemplatePath({ exe })));
    entry.imageTemplate = besideAsset(imageTemplateAssetName(platform, arch), template);
  }
  const container = inspectorContainerPath({ exe, info });
  if (container) {
    if (!inspector) throw new Error(`${exe} runs its inspector from ${container}, but no --native-inspector was given`);
    const containerBytes = writeInspectorContainer(
      container,
      new Uint8Array(readFileSync(imageTemplatePath({ exe }))),
      new Uint8Array(readFileSync(inspectorImage(inspector))),
    );
    entry.inspector = besideAsset(inspectorAssetName(platform, arch), containerBytes);
  }
  entries.push(entry);
  console.log(`[release] ${file}: ${(bytes.length / 1048576).toFixed(1)} MB, cargo ${(ms / 1000).toFixed(0)} s`);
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
