// bun benches/aot/mini-gc.ts [--probe <mini-probe>] [--workload dirty] [--whole-owner] [--atomic] [--runs 3]
// To reuse images across builds, run with --dir <path> --prepare once, then with --dir <path>.
import { strict as assert } from "node:assert";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { repoSkAot } from "../../packages/cli/aot/native";
import { loadPin, verifyCompilerInfo } from "../../packages/cli/aot/pin";
import { buildMiniProbe } from "../../scripts/mini/run";

const { values } = parseArgs({
  options: {
    dir: { type: "string" },
    prepare: { type: "boolean" },
    probe: { type: "string" },
    workload: { type: "string" },
    "whole-owner": { type: "boolean" },
    atomic: { type: "boolean" },
    runs: { type: "string", default: "1" },
  },
});
const runs = Number(values.runs);
if (!Number.isSafeInteger(runs) || runs < 1) throw Error("--runs must be a positive integer");
if (values.prepare && !values.dir) throw Error("--prepare needs --dir <path> to store the compiled images");

const width = 16384;
const stride = 24;
const steps = width * stride;
const cases = {
  array: ["[]", "owner.push([i])", "owner[i][0]"],
  map: ["new Map()", "owner.set(i, [i])", "owner.get(i)[0]"],
  properties: ["{}", 'owner["k" + i] = [i]', 'owner["k" + i][0]'],
  reactions: ["Promise.resolve(0)", "const box = [i]; owner.then(() => { sum += box[0]; })", ""],
  dirty: ["[]", "owner.push([i])", "owner[i][0]"],
} as const;
type Workload = keyof typeof cases;

function source(workload: Workload) {
  const [owner, add, read] = cases[workload];
  return `
const owner = ${owner};
let sum = 0;
for (let i = 0; i < ${width}; i++) { ${add}; }
for (let i = 0; i < ${steps}; i++) {
    const choices = [[i], [i + 1], [i + 2], [i + 3], [i + 4]];
    sum += choices[i % 5][0];
    ${workload === "dirty" ? `if (i % ${stride} === 0) owner[i / ${stride}] = [i / ${stride} + ${width}];` : ""}
}
${read ? `for (let i = 0; i < ${width}; i++) sum += ${read};` : ""}
Promise.resolve(0).then(() => { globalThis.__sk_aot_probe = String(sum); });
`;
}

function checksum(workload: Workload) {
  let sum = 0;
  for (let i = 0; i < steps; i++) sum += i + (i % 5);
  for (let i = 0; i < width; i++) sum += workload === "dirty" ? i + width : i;
  return String(sum);
}

const root = resolve(import.meta.dir, "../..");
const cache = join(root, ".sk-test-artifacts");
const workloads = (Object.keys(cases) as Workload[]).filter((name) => !values.workload || name === values.workload);
if (!workloads.length) throw Error("Choose --workload " + Object.keys(cases).join(", "));
if (!values.dir) mkdirSync(cache, { recursive: true });
const dir = values.dir ? resolve(values.dir) : mkdtempSync(join(cache, "mini-gc-"));
const env = { ...process.env };
for (const key of Object.keys(env)) if (key.startsWith("SK_GC_")) delete env[key];
if (values["whole-owner"]) env.SK_GC_WHOLE_OWNER = "1";
if (values.atomic) env.SK_GC_ATOMIC = "1";

function run(cmd: string[], cwd: string) {
  const result = Bun.spawnSync(cmd, { cwd, env, windowsHide: true, timeout: 120_000 });
  if (!result.success) throw Error(`${cmd[0]} failed in ${cwd} (${result.exitCode})\n${result.stderr}`);
  return result.stdout.toString().trim();
}

function prepare() {
  const compiler = resolve(process.env.SK_AOT_COMPILER ?? repoSkAot(root));
  verifyCompilerInfo(JSON.parse(run([compiler, "info"], root)), loadPin());
  for (const workload of workloads) {
    const cwd = join(dir, workload);
    mkdirSync(cwd, { recursive: true });
    writeFileSync(join(cwd, "entry.js"), source(workload));
    run([compiler, "compile", "entry.js", "entry.ir", "entry.image"], cwd);
  }
}

const metrics = [
  "p50PauseMicros",
  "p95PauseMicros",
  "p99PauseMicros",
  "maxPauseMicros",
  "pauses",
  "forcedCompletions",
  "peakDebtBytes",
  "rootMicros",
  "markMicros",
  "remarkMicros",
  "weakMicros",
  "sweepMicros",
  "cleanupMicros",
  "gcMicros",
  "peakSlots",
  "collections",
  "fullCollections",
  "minorCollections",
  "safepointCollections",
  "markSlices",
  "incrementalCollections",
  "rescanWrites",
  "shadedWrites",
  "cleanupSlices",
  "oldScans",
];
function measure(probe: string, workload: Workload, trial: number) {
  const start = performance.now();
  const [value, stats] = run([probe, "--inspect"], join(dir, workload)).split(/\r?\n/);
  const wallMs = Math.round(performance.now() - start);
  assert.equal(value, checksum(workload), workload + " checksum");
  if (!stats) throw Error("Build mini-probe with --inspect support");
  const frame: unknown = JSON.parse(stats);
  if (!frame || typeof frame !== "object") throw Error("Invalid --inspect output for " + workload);
  const results: Record<string, number> = {};
  for (const name of metrics) {
    const n: unknown = Reflect.get(frame, name);
    if (typeof n !== "number" || !Number.isSafeInteger(n) || n < 0) throw Error("Invalid metric " + name);
    results[name] = n;
  }
  assert.ok(results.safepointCollections! > 0, workload + " did not collect inside AOT code");
  assert.ok(
    results.p50PauseMicros! <= results.p95PauseMicros! &&
      results.p95PauseMicros! <= results.p99PauseMicros! &&
      results.p99PauseMicros! <= results.maxPauseMicros!,
    workload + " invalid pause percentiles",
  );
  console.log(
    JSON.stringify({
      workload,
      trial,
      wholeOwner: !!values["whole-owner"],
      atomic: !!values.atomic,
      width,
      steps,
      wallMs,
      ...results,
    }),
  );
}

try {
  if (values.prepare || !values.dir) prepare();
  if (!values.prepare) {
    const probe = values.probe ? resolve(values.probe) : buildMiniProbe(true);
    for (let trial = 1; trial <= runs; trial++) {
      for (const workload of workloads) measure(probe, workload, trial);
    }
  }
} finally {
  if (!values.dir) rmSync(dir, { recursive: true, force: true });
}
