/** bun benches/intrinsics/bench.ts --host <JIT host> --mini-host <Mini host> [--compiler <sk-aot>] [--runs 3] [--kernel scaleBias] */
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { buildApp } from "../../packages/cli/cli/build-app";
import { hostInfo } from "../../packages/cli/cli/host";
import { WORK_DIR } from "../../packages/test/src/dist";

const { values } = parseArgs({
  options: {
    host: { type: "string" },
    "mini-host": { type: "string" },
    compiler: { type: "string" },
    runs: { type: "string", default: "3" },
    kernel: { type: "string", default: "mulAddF32" },
  },
});
const runs = Number(values.runs);
if (!Number.isSafeInteger(runs) || runs < 1) throw Error("--runs must be a positive integer");
const { kernel } = values;
const kernels = [
  "mulAddF32",
  "magnitude",
  "relativeDifference",
  "selectI32",
  "sumAbsDifference",
  "scaleBias",
  "squaredDistanceF64",
];
if (!kernels.includes(kernel)) throw Error(`Use --kernel with one of ${kernels.join(", ")}`);
if (!values.host || !values["mini-host"]) throw Error("Pass --host <JIT workload> and --mini-host <Mini workload>");
const hosts = { jit: resolve(values.host), aot: resolve(values["mini-host"]) };
const info = { jit: hostInfo(hosts.jit), aot: hostInfo(hosts.aot) };
for (const workload of Object.values(info)) {
  if (!workload.stdModules?.includes("intrinsics")) throw Error("Use workloads with skathi:intrinsics");
  if (kernel === "selectI32" && (workload.kernel32Format ?? 0) < 2)
    throw Error("Use workloads with support for Simd.kernelI32 and comparisons");
  if (kernel === "sumAbsDifference" && (workload.kernel32Format ?? 0) < 3)
    throw Error("Use workloads with support for SIMD kernel reductions");
  if (kernel === "scaleBias" && (workload.kernel32Format ?? 0) < 4)
    throw Error("Use workloads with support for scalar operands in SIMD kernels");
  if (kernel === "squaredDistanceF64" && (workload.kernel32Format ?? 0) < 5)
    throw Error("Use workloads with support for double-precision SIMD kernels");
}

const out = join(WORK_DIR, kernel === "mulAddF32" ? "intrinsics" : `intrinsics-${kernel}`);
type Engine = "jit" | "aot";
type Sample = Record<string, number>;

async function build(engine: Engine) {
  const result = await buildApp({
    target: join(import.meta.dir, "app"),
    out: join(out, engine),
    host: hosts[engine],
    mode: "release",
    variant: info[engine].variant,
    aot: engine === "aot",
    defines: [`__BENCH_KERNEL__=${JSON.stringify(kernel)}`],
    aotCompiler: engine === "aot" && values.compiler ? resolve(values.compiler) : undefined,
    console: true,
  });
  if (!result.exe || !!result.native !== (engine === "aot")) throw Error(`Unexpected ${engine} build`);
  return result.exe;
}
const exe = { jit: await build("jit"), aot: await build("aot") };

async function once(engine: Engine): Promise<Sample> {
  const child = Bun.spawn([exe[engine]], {
    env: {
      ...process.env,
      SK_WINDOW_FOCUS: "never",
      SK_OCCLUSION: "0",
      SK_SINGLE_INSTANCE: "0",
      SK_LAUNCH_RAISE: "off",
      SK_DIALOGS: "scripted",
    },
    stdout: "pipe",
    stderr: "pipe",
    timeout: 120_000,
  });
  const [stdout, stderr, status] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  const log = stdout + stderr;
  const json = /SIMDBENCH (\{.*\})/.exec(log)?.[1];
  if (!json || status !== 0) throw Error(`${engine} exited with ${status}\n${log.slice(-3000)}`);
  const report = JSON.parse(json) as Record<string, unknown>;
  if (report.error) throw Error(String(report.error));
  const measured = report.kernel ?? "mulAddF32";
  if (report.engine !== engine || measured !== kernel || !report.results || typeof report.results !== "object")
    throw Error(`Expected ${kernel} results under ${engine}, received ${json}`);
  const sample: Sample = {};
  for (const [key, ns] of Object.entries(report.results)) {
    if (typeof ns !== "number" || !Number.isFinite(ns) || ns <= 0) throw Error(`Invalid time for ${key}: ${ns}`);
    sample[key] = ns;
  }
  return sample;
}

const samples: Record<Engine, Sample[]> = { jit: [], aot: [] };
for (let run = 0; run < runs; run++) {
  const order: Engine[] = run % 2 ? ["jit", "aot"] : ["aot", "jit"];
  for (const engine of order) samples[engine].push(await once(engine));
}

const median = (engine: Engine, key: string) => {
  const sorted = samples[engine].map((s) => s[key]!).sort((a, b) => a - b);
  const i = (sorted.length - 1) / 2;
  return (sorted[Math.floor(i)]! + sorted[Math.ceil(i)]!) / 2;
};
const keys = Object.keys(samples.jit[0]!);
if (
  !keys.length ||
  [...samples.jit, ...samples.aot].some((s) => Object.keys(s).length !== keys.length || keys.some((key) => !(key in s)))
)
  throw Error("The set of measured methods changed between runs");
console.log(
  `\n${kernel}, median ns/call over ${runs} processes each (JIT ${info.jit.profile}, Mini ${info.aot.profile})`,
);
console.log("elements/method".padEnd(30), "JIT".padStart(12), "Mini AOT".padStart(12));
for (const key of keys) {
  console.log(key.padEnd(30), median("jit", key).toFixed(1).padStart(12), median("aot", key).toFixed(1).padStart(12));
}
const report = join(out, "results.json");
writeFileSync(
  report,
  JSON.stringify(
    {
      hosts,
      profile: { jit: info.jit.profile, aot: info.aot.profile },
      cpu: info.jit.cpu,
      runs,
      kernel: kernel === "mulAddF32" ? undefined : kernel,
      nsPerCall: samples,
    },
    null,
    2,
  ),
);
console.log(`Samples saved to ${report}`);
