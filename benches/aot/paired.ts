// Windows x64, outside CI. bun benches/aot/paired.ts <JSC exe> <Mini exe> <sk-aot exe>
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { cpus, release } from "node:os";
import { join, resolve, sep } from "node:path";
import type { BuildResult } from "../../packages/cli/cli/build-app";
import { create } from "../../packages/cli/cli/create";
import { hostInfo } from "../../packages/cli/cli/host";
import { APP_SECTIONS, Pe, readImageSections } from "../../packages/cli/cli/image-sections";
import { readPayload } from "../../packages/cli/cli/payload";
import { KIND } from "../../packages/cli/cli/skpk";

const [jsc, mini, compiler] = Bun.argv.slice(2);
assert(
  process.platform === "win32" && process.arch === "x64" && jsc && mini && compiler,
  "Expected Windows x64 and paths to JSC, Mini and sk-aot",
);
const root = resolve(import.meta.dir, "../..");
const cache = join(root, ".sk-test-artifacts");
mkdirSync(cache, { recursive: true });
const dir = mkdtempSync(join(cache, "paired-"));
console.log(dir);
const run = (exe: string, ...args: string[]) =>
  execFileSync(exe, args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] }).trim();
const machine = {
  cpu: cpus()[0]?.model,
  os: release(),
  bun: Bun.version,
  revision: run("git", "rev-parse", "HEAD"),
  modules: run("git", "submodule", "status"),
  compiler: run(resolve(compiler), "info"),
};
function size(data: Uint8Array) {
  return {
    bytes: data.length,
    gzip: Bun.gzipSync(new Uint8Array(data), { level: 9 }).length,
    sha256: new Bun.CryptoHasher("sha256").update(data).digest("hex"),
  };
}
const hosts = [jsc, mini].map((path) => {
  const info = hostInfo(path);
  assert(!info.devtools && info.profile === "release" && info.icu?.linked === "root");
  return { path: resolve(path), info, ...size(readFileSync(path)) };
});
const features = hosts.map(({ info }) =>
  info.features.filter((f) => !["native-aot", "no-jsc", "no-jit", "no-wasm"].includes(f)).sort(),
);
assert.deepEqual(features[0], features[1]);
assert.equal(hosts[0]!.info.skathi, hosts[1]!.info.skathi);

function inventory(out: string, build: Pick<BuildResult, "skpk" | "native" | "payloadBytes">) {
  const payload = readPayload(readFileSync(build.skpk));
  const entries = payload.entries.map((entry) => ({
    kind: entry.kind,
    name: entry.name,
    ...size(payload.bytes(entry)),
  }));
  const files = readdirSync(out, { recursive: true, withFileTypes: true })
    .filter((file) => file.isFile())
    .flatMap((file) => {
      const path = join(file.parentPath, file.name);
      const name = path.slice(out.length + 1);
      if (name.startsWith(".sk" + sep)) return [];
      const data = readFileSync(path);
      const pe = /\.(exe|dll)$/i.test(name);
      const image = pe ? readImageSections(data, APP_SECTIONS) : null;
      const unwind = pe ? new Pe(data).sections().find((s) => s.name === ".skpdata") : null;
      const extraUnwind = unwind && size(data.subarray(unwind.rawOffset, unwind.rawOffset + unwind.rawSize));
      const imports = pe
        ? [...run("llvm-readobj", "--coff-imports", path).matchAll(/^\s*Name: (\S+)/gm)].map((m) => m[1]!)
        : [];
      return [{ name, ...size(data), imports, extraUnwind, image: image && size(image) }];
    });
  const image = files.find((f) => f.name.endsWith(".exe"))?.image;
  assert.equal(image?.bytes, build.native?.imageBytes);
  assert.equal(
    files.filter((f) => f.name.endsWith(".dll")).reduce((n, f) => n + (f.image?.bytes ?? 0), 0),
    build.native?.scripts?.imageBytes ?? 0,
  );
  const pack = files.find((f) => f.name === "icu.skpk");
  const locales = pack ? readPayload(readFileSync(join(out, pack.name))) : payload;
  const icu = locales.entries.filter((e) => e.kind === KIND.ICU_DATA);
  assert.equal(icu.length, 1, "Expected full ICU data");
  const icuData = size(locales.bytes(icu[0]!));
  const bytes = files.reduce((n, f) => n + f.bytes, 0);
  const gzip = files.reduce((n, f) => n + f.gzip, 0);
  return { files, entries, bytes, gzip, icuData, payloadBytes: build.payloadBytes };
}

let icuHash: string | undefined;
const packages = [];
for (const template of ["minimal", "svelte", "sequencer"] as const) {
  const app = template === "minimal" ? "vue" : template;
  const source = join(dir, app);
  create(source, { name: app, template, platforms: ["windows"], agents: "none", keepDevtools: false });
  copyFileSync(join(import.meta.dir, "paired/probe.ts"), join(source, "src/probe.ts"));
  appendFileSync(
    join(source, "src/main.ts"),
    `\nimport { measure } from "./probe";\nmeasure(${app === "sequencer"});\n`,
  );
  let common;
  for (const [index, host] of hosts.entries()) {
    const engine = index ? "mini" : "jsc";
    const out = join(dir, app + "-" + engine);
    const args = [
      "packages/cli/cli/sk.ts",
      "publish",
      source,
      "--out",
      out,
      "--workload",
      host.path,
      "--no-trim",
      "--no-sign",
      "--json",
      ...(index ? ["--aot", "--aot-compiler", resolve(compiler)] : ["--no-aot"]),
    ];
    const build: Pick<BuildResult, "exe" | "skpk" | "variant" | "native" | "payloadBytes"> = JSON.parse(
      run(process.execPath, ...args),
    );
    assert(build.exe && Boolean(build.native) === Boolean(index));
    assert.equal(build.variant, index ? "mini-no-devtools" : "no-devtools");
    const sizes = inventory(out, build);
    const icu = sizes.icuData;
    icuHash ??= icu.sha256;
    assert.equal(icu.sha256, icuHash, "ICU data changed between packages");
    const assets = sizes.entries.filter((e) => [KIND.ASSET, KIND.EFFECT, KIND.SHADER].some((k) => k === e.kind));
    common ??= assets;
    assert.deepEqual(assets, common);
    packages.push({ app, engine, exe: build.exe, args, ...sizes });
    console.log({ app, engine, bytes: sizes.bytes, gzip: sizes.gzip });
    writeFileSync(join(dir, "packages.json"), JSON.stringify({ machine, hosts, packages }, null, 2));
  }
}
console.log(`pwsh -File benches/aot/paired/measure.ps1 -Packages "${dir}"`);
