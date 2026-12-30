// bun benches/aot/mini.ts [--exe SK-16.exe] [--runs 5] [--steps 2000]
import { strict as assert } from "node:assert";
import { rmSync } from "node:fs";
import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { build, inspect, miniWorkDir, sequencer, type Snapshot } from "../../packages/test/specs/_mini";

const { values } = parseArgs({
  options: {
    exe: { type: "string" },
    runs: { type: "string", default: "5" },
    steps: { type: "string", default: "2000" },
  },
});
const runs = Number(values.runs);
const steps = Number(values.steps);
if (!Number.isSafeInteger(runs) || runs < 1) throw Error("--runs must be a positive integer");
if (!Number.isSafeInteger(steps) || steps < 1 || steps > 3000) throw Error("--steps must be between 1 and 3000");

const actions = ["Play", ...Array.from({ length: steps }, () => "wait:16"), "Stop", "gc:full"];
const modes: Record<string, Record<string, string>> = {
  adaptive: {},
  atomic: { SK_GC_ATOMIC: "1" },
  full: { SK_GC_FULL_ONLY: "1" },
};
const metrics = [
  "collections",
  "minorCollections",
  "fullCollections",
  "audioMajors",
  "incrementalCollections",
  "markSlices",
  "gcMicros",
  "minorMicros",
  "fullMicros",
  "p99PauseMicros",
  "maxPauseMicros",
  "scannedRoots",
  "possibleRoots",
  "peakSlots",
  "live",
] as const;

async function compare(exe: string) {
  const order = Object.keys(modes);
  const samples = new Map<string, Record<string, number>[]>();
  let maxDelta = 0;
  for (let n = 0; n < runs; ++n) {
    let baseline: Snapshot[] | undefined;
    for (const mode of order) {
      const start = performance.now();
      const frames = await inspect(exe, actions, modes[mode]);
      const wallMs = Math.round(performance.now() - start);
      const end = frames.at(-1)!;
      assert.equal(end.timers, 0);
      assert.ok(end.labels.includes("Play"));
      assert.ok(
        frames.some((f) => f.peak > 0.1),
        "Missing audio",
      );
      if (mode === "full") assert.equal(end.minorCollections, 0);
      if (mode === "atomic") assert.equal(end.incrementalCollections, 0);
      baseline ??= frames;
      for (const [i, frame] of frames.entries()) {
        assert.deepEqual(frame.labels, baseline[i]!.labels);
        maxDelta = Math.max(maxDelta, Math.abs(frame.peak - baseline[i]!.peak));
      }
      assert.ok(maxDelta <= 1e-6, "Audio peaks diverged by " + maxDelta);
      const stats: Record<string, number> = { wallMs };
      for (const key of metrics) stats[key] = end[key];
      const group = samples.get(mode) ?? [];
      group.push(stats);
      samples.set(mode, group);
      console.log(JSON.stringify({ mode, steps, ...stats }));
    }
    order.push(order.shift()!);
  }
  for (const [mode, group] of samples) {
    const median: Record<string, number> = {};
    for (const key of Object.keys(group[0]!)) {
      const sorted = group.map((x) => x[key]!).sort((a, b) => a - b);
      median[key] = (sorted[Math.floor((runs - 1) / 2)]! + sorted[Math.floor(runs / 2)]!) / 2;
    }
    console.log(JSON.stringify({ mode, steps, runs, maxDelta, median }));
  }
}

if (values.exe) await compare(resolve(values.exe));
else {
  const work = miniWorkDir();
  try {
    await compare((await build(work, "sk16", sequencer(work))).out);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}
