/** Vue runtime work under the JIT and under app AOT, measured in benches/aot/app.
 * bun benches/aot/bench.ts [--runs 5] [--variants jit,aot,split-js,split-ts] [--vue-src <vuejs/core checkout>]
 *   [--host <standard host>] [--mini-host <Mini host with devtools>] [--compiler <sk-aot.exe>] [--out <dir>]
 *
 *   jit       the production bundle under JavaScriptCore
 *   aot       the minified production bundle compiled by sk-aot for Mini
 *   split-js  prebundle Vue separately from npm's dist ESM, then compile a single Mini image
 *   split-ts  the same, with Vue's TypeScript sources (--vue-src, checked out at node_modules/vue's version)
 */
import { dlopen, FFIType, ptr } from "bun:ffi";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { buildApp } from "../../packages/cli/cli/build-app";
import { expect, launch, REPO, WORK_DIR } from "../../packages/test/src/index";

const { values } = parseArgs({
  options: {
    runs: { type: "string", default: "5" },
    variants: { type: "string", default: "jit,aot" },
    "vue-src": { type: "string" },
    host: { type: "string" },
    "mini-host": { type: "string" },
    compiler: { type: "string" },
    out: { type: "string" },
  },
});
const runs = Number(values.runs);
if (!Number.isInteger(runs) || runs < 1) throw Error("--runs must be a positive integer");
const VARIANTS = ["jit", "aot", "split-js", "split-ts"] as const;
type VariantName = (typeof VARIANTS)[number];
const variants = values.variants.split(",") as VariantName[];
for (const v of variants) if (!VARIANTS.includes(v)) throw Error(`unknown variant ${v}; known: ${VARIANTS.join(",")}`);
const vueSrc = values["vue-src"] ? resolve(values["vue-src"]) : null;
if (variants.includes("split-ts") && !vueSrc) throw Error("split-ts needs --vue-src <vuejs/core checkout>");
if (process.platform !== "win32" || process.arch !== "x64") throw Error("This benchmark requires Windows x64");
const user32 = dlopen("user32.dll", {
  GetWindowTextW: { args: [FFIType.u64, FFIType.ptr, FFIType.i32], returns: FFIType.i32 },
});

const APP = join(REPO, "benches", "aot", "app");
const OUT = resolve(values.out ?? join(WORK_DIR, "aotbench"));
mkdirSync(OUT, { recursive: true });
const log = (line: string) => console.log(`[aotbench] ${line}`);
const hosts = { jit: values.host, aot: values["mini-host"] };
let compiler = values.compiler ? resolve(values.compiler) : undefined;

const VUE_PACKAGES = ["runtime-core", "reactivity", "shared"] as const;
const vueDist = (name: string) => join(REPO, "node_modules", "@vue", name, "dist", `${name}.esm-bundler.js`);
const vueVersion: string = JSON.parse(readFileSync(join(REPO, "node_modules", "vue", "package.json"), "utf8")).version;

const appConfig = JSON.parse(readFileSync(join(APP, "sk.config.json"), "utf8")) as Record<string, unknown>;

const VUE_DEFINES = {
  "process.env.NODE_ENV": '"production"',
  __VUE_OPTIONS_API__: "true",
  __VUE_PROD_DEVTOOLS__: "false",
  __VUE_PROD_HYDRATION_MISMATCH_DETAILS__: "false",
  // What vuejs/core's rollup.config.js sets for the esm-bundler build, in production.
  __DEV__: "false",
  __TEST__: "false",
  __BROWSER__: "false",
  __GLOBAL__: "false",
  __ESM_BUNDLER__: "true",
  __ESM_BROWSER__: "false",
  __CJS__: "false",
  __SSR__: "true",
  __COMPAT__: "false",
  __VERSION__: JSON.stringify(vueVersion),
  __FEATURE_SUSPENSE__: "true",
  __FEATURE_OPTIONS_API__: "true",
  __FEATURE_PROD_DEVTOOLS__: "false",
  __FEATURE_PROD_HYDRATION_MISMATCH_DETAILS__: "false",
};

async function splitConfig(flavor: "js" | "ts", out: string): Promise<string> {
  const sources = new Map(
    VUE_PACKAGES.map((name) => [
      `@vue/${name}`,
      flavor === "js" ? vueDist(name) : join(vueSrc!, "packages", name, "src", "index.ts"),
    ]),
  );
  const bundled = await Bun.build({
    entrypoints: [sources.get("@vue/runtime-core")!],
    target: "browser",
    format: "esm",
    define: VUE_DEFINES,
    plugins: [
      {
        name: "vue-sources",
        setup(build) {
          build.onResolve({ filter: /^@vue\/(reactivity|shared)$/ }, ({ path }) => ({ path: sources.get(path)! }));
        },
      },
    ],
  });
  const [core] = bundled.outputs;
  if (!bundled.success || !core) throw Error(`Failed to bundle Vue (${flavor}): ${bundled.logs.join("\n")}`);
  mkdirSync(out, { recursive: true });
  const path = join(out, "vue-core.js");
  await Bun.write(path, core);
  const config = join(out, "sk.config.json");
  writeFileSync(config, JSON.stringify({ ...appConfig, aliases: { "@vue/runtime-core": path } }));
  return config;
}

interface Built {
  exe: string;
  imageBytes: number | null;
}
const built = new Map<VariantName, Built>();
const name = String(appConfig.name);

for (const variant of variants) {
  const out = join(OUT, variant);
  const engine = variant === "jit" ? "jit" : "aot";
  const configPath =
    variant === "split-js" || variant === "split-ts"
      ? await splitConfig(variant === "split-js" ? "js" : "ts", out)
      : undefined;
  const result = await buildApp({
    target: APP,
    out,
    configPath,
    host: hosts[engine],
    variant: engine === "jit" ? "standard" : "mini",
    aot: engine === "aot",
    aotCompiler: engine === "aot" ? compiler : undefined,
    log,
  });
  if (!result.exe || !result.host?.info.devtools || !!result.native !== (engine === "aot"))
    throw Error(`Use a ${engine} workload with devtools`);
  hosts[engine] = result.host.exe;
  if (result.native) compiler = result.native.compiler;
  built.set(variant, { exe: result.exe, imageBytes: result.native?.imageBytes ?? null });
}

type Sample = Record<string, number>;
const samples = new Map<VariantName, Sample[]>(variants.map((v) => [v, []]));
const perfLine = (text: string, pattern: RegExp) => {
  const m = pattern.exec(text);
  return m ? Number(m[1]) : NaN;
};

async function once(variant: VariantName, run: number): Promise<Sample> {
  const b = built.get(variant)!;
  const t0 = performance.now();
  const app = await launch({
    app: `aotbench-${variant}`,
    exe: b.exe,
    packaged: name,
    label: `aotbench-${variant}-${run}`,
    window: [900, 700],
    env: { SK_PERF: "1" },
  });
  try {
    await expect(app.locator(".ready")).toHaveCount(1);
    const visible = performance.now() - t0;
    const ping: { features: string[] } = await app.send("ping");
    if (ping.features.includes("mini-aot") !== (variant !== "jit")) throw Error(`Wrong runtime for ${variant}`);
    const hwnd = await app.hwnd();
    const title = Buffer.alloc(8192);
    const deadline = Date.now() + 180_000;
    let state: { rounds: Sample[]; error: string | null } | undefined;
    while (Date.now() < deadline) {
      const length = user32.symbols.GetWindowTextW(hwnd, ptr(title), title.length / 2);
      const text = title.toString("utf16le", 0, length * 2);
      if (text.startsWith("AotBench {")) {
        state = JSON.parse(text.slice("AotBench ".length));
        break;
      }
      if (app.child.exitCode !== null) throw Error(`${variant} exited with code ${app.child.exitCode}`);
      await Bun.sleep(250);
    }
    if (state?.error) throw Error(`${variant}: ${state.error}`);
    if (state?.rounds.length !== 3) throw Error(`${variant}: the bench did not finish`);
    const hostLog = readFileSync(app.hostLog, "utf8");
    const sample: Sample = {
      "startup.spawnToMounted": visible,
      "startup.bootToFirstFrame": perfLine(hostLog, /boot->first-frame ([\d.]+)ms/),
      "startup.bootJs": perfLine(hostLog, /boot js ([\d.]+)ms/),
    };
    state.rounds.forEach((round, i) => {
      const tag = i === 0 ? "cold" : i === state!.rounds.length - 1 ? "warm" : null;
      if (tag) for (const [k, v] of Object.entries(round)) sample[`${tag}.${k}`] = v;
    });
    return sample;
  } finally {
    await app.close();
  }
}

for (let run = 0; run < runs; run++) {
  const order = run % 2 === 0 ? variants : [...variants].reverse();
  for (const variant of order) {
    const s = await once(variant, run);
    samples.get(variant)!.push(s);
    log(
      `run ${run + 1}/${runs} ${variant}: warm.total ${s["warm.total"]?.toFixed(0)} ms, cold.total ${s["cold.total"]?.toFixed(0)} ms`,
    );
  }
}

const quantile = (sorted: number[], q: number) => {
  const at = (sorted.length - 1) * q;
  const lo = Math.floor(at);
  return sorted[lo]! + (sorted[Math.min(lo + 1, sorted.length - 1)]! - sorted[lo]!) * (at - lo);
};
const metrics = [...new Set([...samples.values()].flatMap((list) => list.flatMap((s) => Object.keys(s))))];
interface Stat {
  median: number;
  p25: number;
  p75: number;
  min: number;
  max: number;
  n: number;
}
const summary: Record<string, Record<string, Stat>> = {};
for (const metric of metrics) {
  summary[metric] = {};
  for (const variant of variants) {
    const xs = samples
      .get(variant)!
      .map((s) => s[metric])
      .filter((x): x is number => Number.isFinite(x))
      .sort((a, b) => a - b);
    if (!xs.length) continue;
    summary[metric]![variant] = {
      median: quantile(xs, 0.5),
      p25: quantile(xs, 0.25),
      p75: quantile(xs, 0.75),
      min: xs[0]!,
      max: xs[xs.length - 1]!,
      n: xs.length,
    };
  }
}
const cell = (s: Stat | undefined) => (s ? `${s.median.toFixed(1)} [${s.p25.toFixed(0)}-${s.p75.toFixed(0)}]` : "-");
const header = ["metric, ms: median [p25-p75]", ...variants];
const lines = [header.join(" | "), header.map(() => "---").join(" | ")];
for (const metric of metrics) lines.push([metric, ...variants.map((v) => cell(summary[metric]![v]))].join(" | "));
console.log(`\n${lines.join("\n")}\n`);
const report = join(OUT, "results.json");
writeFileSync(
  report,
  JSON.stringify(
    {
      vue: vueVersion,
      hosts,
      compiler,
      images: Object.fromEntries([...built].map(([k, b]) => [k, b.imageBytes])),
      samples: Object.fromEntries(samples),
      summary,
    },
    null,
    2,
  ) + "\n",
);
log(`samples: ${report}`);
