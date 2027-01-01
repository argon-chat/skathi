// bun benches/aot/paired/report.ts <run directory>
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { join } from "node:path";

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
  data.sort((a, b) => a - b);
  const at = (p: number) => data[Math.ceil(data.length * p) - 1]!;
  return [(at(0.5) + data[Math.floor(data.length / 2)]!) / 2, at(0.95), at(0.99), at(1)];
}

const path = Bun.argv[2];
assert(path, "Pass the run directory containing results.json");
const rows: Run[] = JSON.parse(readFileSync(join(path, "results.json"), "utf8"));
const apps = ["vue", "svelte", "sequencer"];
const pairs = rows.length / 6;
assert(Number.isInteger(pairs) && pairs > 0, "Incomplete rounds");
console.log("First uses a fresh installation and profile. Windows, driver and storage caches are uncontrolled.");
console.log({ pairs, maxCpu: Math.max(...rows.flatMap((row) => [row.cpu, row.cpuBefore])) });
console.log("app metric n/engine JSC[p50 p95 p99 max] Mini[p50 p95 p99 max] Mini-JSC[p50 p95 p99 max]");
const format = (values: number[]) => values.map((v) => v.toFixed(3)).join(" ");
for (const app of apps) {
  const groups = ["jsc", "mini"].map((engine) => rows.filter((r) => r.app === app && r.engine === engine));
  for (const group of groups) {
    assert(group.length === pairs && group.every((row, i) => row.round === i + 1));
    const faults = (phase: "first" | "warm") => stats(group.map((row) => row[phase].hardFaults))[0]!;
    if (faults("first") <= faults("warm")) {
      console.warn(app, group[0]!.engine, "No extra median hard faults on first launch. Treat cache state as unknown.");
    }
  }
  function line(label: string, get: (r: Run) => number | number[]) {
    const [jsc, mini] = groups.map((group) => group.flatMap(get));
    assert(jsc && mini && jsc.length === mini.length);
    const a = stats(jsc),
      b = stats(mini);
    console.log(app, label, jsc.length, format(a), format(b), format(b.map((v, i) => v - a[i]!)));
  }
  for (const phase of ["first", "warm"] as const) {
    line(phase + "Ms", (r) => r[phase].launchMs);
    line(phase + "HardFaults", (r) => r[phase].hardFaults);
  }
  for (const key of ["peakWs", "steadyWs", "steadyPrivate"] as const) line(key + "MiB", (r) => r.warm[key] / 2 ** 20);
  for (const key of ["activeUs", "idleUs"] as const)
    line(key.slice(0, -2) + "Ms", (r) => r.warm[key].map((us) => us / 1000));
}
