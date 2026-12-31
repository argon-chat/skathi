// bun benches/aot/mini-generations.ts [--runs 5] [--profile] [--verify] [--probe <mini-probe>]
// Reuse the same images with --dir <path> --prepare once, then --dir <path>.
// Measure pauses without --profile or --verify. Both perform extra tracing.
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
    profile: { type: "boolean" },
    verify: { type: "boolean" },
    runs: { type: "string", default: "1" },
  },
});
const runs = Number(values.runs);
if (!Number.isSafeInteger(runs) || runs < 1) throw Error("--runs must be a positive integer");
if (values.prepare && !values.dir) throw Error("--prepare needs --dir <path> to store the compiled images");

const turns = 513;
const cases = {
  ui: `
    let rows = [];
    globalThis.__sk_aot_turn = () => {
      const next = [];
      for (let i = 0; i < 192; i++) {
        const key = turn + i;
        const label = "Row " + key;
        const style = { x: 8, y: 24 * i, width: label.length * 8 };
        const row = { key, style, children: [label, "Open"] };
        next.push(row);
        if (i + 1 < rows.length) {
          const old = rows[i + 1];
          if (old.key !== key || old.children[0] !== label) throw "stale row";
          sum += old.style.y - style.y + old.style.width;
        }
      }
      rows = next;
      finish();
    };
  `,
  persistent: `
    const pages = [];
    globalThis.__sk_aot_turn = () => {
      const page = [];
      const slot = turn % 16;
      const old = pages[slot];
      for (let i = 0; i < 480; i++) {
        const id = slot * 480 + i;
        const revision = old ? old[i].revision + 1 : 0;
        if (old) sum += old[i].id + old[i].history[0] + old[i].history[1];
        page.push({ id, revision, history: [revision, turn] });
      }
      pages[slot] = page;
      finish();
    };
  `,
  streaming: `
    let last;
    let anchor;
    globalThis.__sk_aot_turn = () => {
      const buffer = new ArrayBuffer(192 * 1024);
      const data = new Uint8Array(buffer);
      const tail = new Uint8Array(buffer, data.length - 16);
      data[data.length - 1] = turn;
      if (last) {
        if (last.data.buffer !== last.tail.buffer) throw "lost alias";
        sum += last.tail[15] + anchor[15];
      }
      last = { data, tail };
      if (turn % 8 === 0) anchor = tail;
      finish();
    };
  `,
};
const sources = Object.entries(cases).map(([name, body]) => ({
  name,
  source: `
    let turn = 0;
    let sum = 0;
    function finish() {
      if (++turn === ${turns}) globalThis.__sk_aot_probe = String(sum);
    }
    ${body}
  `,
}));
const root = resolve(import.meta.dir, "../..");
const cache = join(root, ".sk-test-artifacts");
if (!values.dir) mkdirSync(cache, { recursive: true });
const dir = values.dir ? resolve(values.dir) : mkdtempSync(join(cache, "mini-generations-"));
const env = { ...process.env };
for (const key of Object.keys(env)) if (key.startsWith("SK_GC_")) delete env[key];
if (values.profile) env.SK_GC_PROFILE = "1";
if (values.verify) env.SK_GC_VERIFY = "1";

function run(cmd: string[], cwd: string, tenure = 1) {
  const result = Bun.spawnSync(cmd, {
    cwd,
    env: tenure === 1 ? env : { ...env, SK_GC_TENURE: "2" },
    windowsHide: true,
    timeout: 120_000,
  });
  if (!result.success) throw Error(`${cmd[0]} failed in ${cwd} (${result.exitCode})\n${result.stderr}`);
  return result.stdout.toString().trim();
}

function prepare() {
  const compiler = resolve(process.env.SK_AOT_COMPILER ?? repoSkAot(root));
  verifyCompilerInfo(JSON.parse(run([compiler, "info"], root)), loadPin());
  for (const { name, source } of sources) {
    const cwd = join(dir, name);
    mkdirSync(cwd, { recursive: true });
    writeFileSync(join(cwd, "entry.js"), source);
    run([compiler, "compile", "entry.js", "entry.ir", "entry.image"], cwd);
  }
}

function metric(object: unknown, name: string) {
  assert.ok(object && typeof object === "object");
  const n: unknown = Reflect.get(object, name);
  if (typeof n !== "number" || !Number.isSafeInteger(n) || n < 0) throw Error("Invalid metric " + name);
  return n;
}

function inspect(stats: string, workload: string, tenure: number) {
  const frame: unknown = JSON.parse(stats);
  assert.ok(frame && typeof frame === "object");
  assert.ok("tenure" in frame, "Build mini-probe with --features gc-profile");
  assert.equal(frame.tenure, tenure, "Unexpected promotion age");
  if (values.profile) {
    assert.ok("survival" in frame && frame.survival && typeof frame.survival === "object");
    const profile = frame.survival;
    assert.equal(metric(profile, "sweeps"), metric(frame, "collections"));
    assert.ok(
      "youngBytes" in profile && "oldBytes" in profile && "managedBytes" in profile && "backingBytes" in profile,
    );
    assert.equal(
      metric(profile.youngBytes, "sum") + metric(profile.oldBytes, "sum"),
      metric(profile.managedBytes, "sum"),
    );
    assert.equal(metric(profile.youngBytes, "peak") > 0, tenure === 2);
    assert.equal(metric(profile.backingBytes, "peak") > 0, workload === "streaming");
  }
  assert.ok(metric(frame, "minorCollections") > turns / 2, workload + " did not exercise enough minor collections");
  assert.equal(metric(frame, "safepointCollections"), 0, "Turn exceeded GC budget");
  if (process.platform === "win32") assert.ok(metric(frame, "peakCommitBytes") > 0);
  const pauses = ["p50PauseMicros", "p95PauseMicros", "p99PauseMicros", "maxPauseMicros"].map((key) =>
    metric(frame, key),
  );
  assert.ok(
    pauses.every((n, i) => i === 0 || pauses[i - 1]! <= n),
    "Invalid pause distribution",
  );
  return frame;
}

function compare(probe: string) {
  const workloads = sources.map(({ name, source }) => {
    const driver = `for (let i = 0; i < ${turns}; i++) globalThis.__sk_aot_turn(); console.log(globalThis.__sk_aot_probe);`;
    const expected = run([process.execPath, "-e", source + driver], root);
    assert.match(expected, /^[1-9]\d*$/);
    return { name, expected };
  });
  for (let trial = 1; trial <= runs; trial++) {
    for (const { name: workload, expected } of workloads) {
      for (const tenure of trial % 2 ? [1, 2] : [2, 1]) {
        const start = performance.now();
        const output = run([probe, "--inspect", "--turns", String(turns)], join(dir, workload), tenure);
        const wallMs = Math.round(performance.now() - start);
        const [checksum, stats] = output.split(/\r?\n/);
        assert.equal(checksum, expected, workload + " checksum");
        assert.ok(stats, "Build mini-probe with --inspect support");
        const frame = inspect(stats, workload, tenure);
        const profile = !!values.profile;
        const verify = !!values.verify;
        console.log(JSON.stringify({ workload, trial, turns, profile, verify, wallMs, ...frame }));
      }
    }
  }
}

try {
  if (values.prepare || !values.dir) prepare();
  if (!values.prepare) compare(values.probe ? resolve(values.probe) : buildMiniProbe(true, "gc-profile"));
} finally {
  if (!values.dir) rmSync(dir, { recursive: true, force: true });
}
