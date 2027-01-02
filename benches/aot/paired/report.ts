// bun benches/aot/paired/report.ts <run directory> [more runs of the same packages...]
import { strict as assert } from "node:assert";
import { readFileSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";

interface Launch {
  launchMs: number;
  hardFaults: number;
}

interface Run {
  app: string;
  engine: string;
  round: number;
  cpu: number;
  cpuBefore: number;
  first: Launch;
  warm: Launch & {
    activeUs: number[];
    idleUs: number[];
    peakWs: number;
    steadyWs: number;
    steadyPrivate: number;
  };
}

function stats(data: number[]) {
  assert(data.length && data.every(Number.isFinite));
  const sorted = data.toSorted((a, b) => a - b);
  const at = (p: number) => sorted[Math.ceil(sorted.length * p) - 1]!;
  return [(at(0.5) + sorted[Math.floor(sorted.length / 2)]!) / 2, at(0.95), at(0.99), at(1)];
}

const paths = Bun.argv.slice(2).map((path) => realpathSync(path));
assert(paths.length, "Pass the run directory containing results.json");
assert.equal(new Set(paths).size, paths.length, "Duplicate run");
assert.equal(new Set(paths.map(dirname)).size, 1, "Runs must share the same package directory");
const apps = ["vue", "svelte", "sequencer"];
const engines = ["jsc", "mini"];
const rows = paths.flatMap((path) => {
  const batch: Run[] = JSON.parse(readFileSync(join(path, "results.json"), "utf8"));
  const rounds = batch.length / (apps.length * engines.length);
  assert(Number.isInteger(rounds) && rounds > 0, `Incomplete rounds in ${path}`);
  for (const app of apps) {
    for (const engine of engines) {
      const group = batch.filter((r) => r.app === app && r.engine === engine);
      assert(group.length === rounds && group.every((row, i) => row.round === i + 1), `Unpaired ${app} in ${path}`);
      for (const { warm } of group) {
        for (const trace of [warm.activeUs, warm.idleUs]) {
          assert(trace.length === 144 && trace.every((us) => us > 0), `Invalid frame trace in ${path}`);
        }
      }
    }
  }
  return batch;
});
const pairs = rows.length / (apps.length * engines.length);
console.log("First uses a fresh installation and profile. Windows, driver and storage caches are uncontrolled.");
console.log({ pairs, maxCpu: Math.max(...rows.flatMap((row) => [row.cpu, row.cpuBefore])) });
console.log(
  "app metric n/engine JSC[p50 p95 p99 max] Mini[p50 p95 p99 max] Mini-JSC[quantile differences] pairedMedianDelta",
);
const format = (values: number[]) => values.map((v) => v.toFixed(3)).join(" ");
for (const app of apps) {
  const groups = engines.map((engine) => rows.filter((r) => r.app === app && r.engine === engine));
  for (const group of groups) {
    const faults = (phase: "first" | "warm") => stats(group.map((row) => row[phase].hardFaults))[0]!;
    if (faults("first") <= faults("warm")) {
      console.warn(app, group[0]!.engine, "No extra median hard faults on first launch. Treat cache state as unknown.");
    }
  }
  function line(label: string, get: (r: Run) => number | number[]) {
    const [jsc, mini] = groups.map((group) => group.map(get));
    assert(jsc && mini);
    const median = (v: number | number[]) => (typeof v === "number" ? v : stats(v)[0]!);
    const paired = stats(mini.map((v, i) => median(v) - median(jsc[i]!)))[0]!;
    const samples = jsc.flat();
    const a = stats(samples),
      b = stats(mini.flat());
    console.log(
      app,
      label,
      samples.length,
      format(a),
      format(b),
      format(b.map((v, i) => v - a[i]!)),
      paired.toFixed(3),
    );
  }
  for (const phase of ["first", "warm"] as const) {
    line(phase + "Ms", (r) => r[phase].launchMs);
    line(phase + "HardFaults", (r) => r[phase].hardFaults);
  }
  for (const key of ["peakWs", "steadyWs", "steadyPrivate"] as const) line(key + "MiB", (r) => r.warm[key] / 2 ** 20);
  for (const key of ["activeUs", "idleUs"] as const)
    line(key.slice(0, -2) + "Ms", (r) => r.warm[key].map((us) => us / 1000));
}
