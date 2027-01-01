// Windows x64. bun benches/aot/audio.ts [--seconds 30] [--hosts <previous probe build>]
import { strict as assert } from "node:assert";
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { cpus, release } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { buildApp } from "../../packages/cli/cli/build-app";
import { create } from "../../packages/cli/cli/create";
import { resolveHost } from "../../packages/cli/cli/host";
import { report, type Trace } from "./audio/report";

process.env.SK_TEST_ARTIFACTS_READY = "1";
const { launch, ARTIFACTS_DIR } = await import("../../packages/test/src/index");
const { values } = parseArgs({ options: { hosts: { type: "string" }, seconds: { type: "string", default: "30" } } });
const seconds = Number(values.seconds);
assert(Number.isInteger(seconds) && seconds >= 1 && seconds <= 120, "Use --seconds between 1 and 120");
const hosts = values.hosts ? resolve(values.hosts) : (await import("./audio/build")).out;
for (const key of Object.keys(process.env)) {
  if (key.startsWith("SK_GC_") || key === "SK_AUDIO_SILENT" || key === "SK_PERF") delete process.env[key];
}
const name = "audio-bench";
const machine = { cpu: cpus()[0]?.model, os: release(), arch: process.arch, bun: Bun.version };
mkdirSync(ARTIFACTS_DIR, { recursive: true });
const dir = mkdtempSync(join(ARTIFACTS_DIR, "audio-run-"));
console.log({ hosts, dir, ...machine, seconds });
const target = join(dir, "source");
create(target, { name, template: "sequencer", platforms: ["windows"], agents: "none", keepDevtools: true });

// Closing the context joins the WASAPI thread and flushes its samples before process exit.
const scheduler = join(target, "src/lib/sequencer.svelte.ts");
const text = readFileSync(scheduler, "utf8");
assert(text.includes("clearInterval(this.#timer);"));
writeFileSync(scheduler, text.replace("clearInterval(this.#timer);", "$& void this.#context?.close();"));

// Only the displayed pattern changes under load. The audio clock keeps scheduling A.
const impulses = [1, 127, 128, 129, 479, 480, 1023, 1024, 1025, 2047, 3073, 4095];
appendFileSync(
  join(target, "src/main.ts"),
  `
import { sequencer } from "./lib/sequencer.svelte";
import { gc } from "skathi:runtime";
async function offline() {
  const ctx = new OfflineAudioContext(1, 4096, 48000);
  const pulse = ctx.createBuffer(1, 1, 48000);
  pulse.getChannelData(0)[0] = 1;
  for (const index of ${JSON.stringify(impulses)}) {
    const source = ctx.createBufferSource();
    source.buffer = pulse;
    source.connect(ctx.destination);
    source.start(index / 48000);
  }
  const data = (await ctx.startRendering()).getChannelData(0);
  const hits: number[] = [];
  for (let i = 0; i < data.length; i++) if (data[i]! > 0.5) hits.push(i);
  console.log("offline=" + hits.join(","));
}
void offline();
let flips = 0;
window.addEventListener("keydown", event => {
  if (event.key === "u") setInterval(() => { sequencer.pattern = ++flips % 2; }, 25);
  if (event.key === "s") console.log("playback=" + [sequencer.tick, sequencer.sounding, flips].join(","));
  if (event.key === "q") {
    gc.stats();
    setTimeout(() => window.close(), 50);
  }
});
`,
);

async function run(engine: "mini" | "jsc", exe: string, load: boolean) {
  const prefix = join(dir, engine + (load ? "-ui" : "-idle"));
  const app = await launch({
    app: name,
    packaged: name,
    exe,
    label: engine,
    window: [1200, 820],
    env: {
      SK_BENCH_AUDIO: prefix + ".callbacks",
      SK_BENCH_GC: prefix + ".pauses",
      SK_BENCH_DEVICE: prefix + ".device",
      SK_DATA_DIR: prefix + "-data",
      SK_DEVTOOLS_SETTINGS: prefix + "-settings.json",
      SK_SINGLE_INSTANCE: "0",
      SK_WINDOW_FOCUS: "never",
    },
  });
  try {
    const ping: { features: string[] } = await app.send("ping");
    assert.equal(ping.features.includes("mini-aot"), engine === "mini");
    const play = app.locator(".play");
    await play.click();
    if (load) await app.press("u");
    await Bun.sleep(2000);
    await app.press("s");
    await app.send("trace", { op: "start" });
    await Bun.sleep(seconds * 1000);
    const trace: Trace = await app.send("trace", { op: "stop", frames: true });
    await app.press("s");
    await play.click();
    writeFileSync(prefix + ".json", JSON.stringify(trace));
    await app.expectNoErrors();
    const logs = (await app.logs()).entries.map((e) => e.text).join("\n");
    const offline = /offline=([\d,]*)/.exec(logs)?.[1];
    const [before, after] = logs.matchAll(/playback=(\d+),(\d+),(\d+)/g);
    assert.equal(offline, impulses.join(","), logs.slice(-1000));
    assert(before && after && before[2] === "0" && after[2] === "0", logs.slice(-1000));
    const steps = Number(after[1]) - Number(before[1]);
    const flips = Number(after[3]) - Number(before[3]);
    assert(steps > 0, "The playhead did not advance");
    assert(load ? flips > 0 : flips === 0, "UI activity did not match the scenario");
    await app.press("q");
    const deadline = Date.now() + 10000;
    while (app.child.exitCode === null && app.child.signalCode === null && Date.now() < deadline) await Bun.sleep(20);
    assert.equal(app.child.exitCode, 0, app.hostLog);
    const summary = report(prefix, trace, engine === "mini");
    return { engine, pid: app.pid, load, offline, steps, flips, startEpochMs: trace.startEpochMs, ...summary };
  } catch (error) {
    console.error(app.hostLog, await app.tailLogs());
    throw error;
  } finally {
    await app.close();
  }
}

const apps = [];
let commonFeatures;
for (const engine of ["mini", "jsc"] as const) {
  const aot = engine === "mini";
  const host = join(hosts, engine + ".exe");
  const { info } = resolveHost({ host, variant: aot ? "mini" : "standard" });
  assert(info.devtools && info.profile === "release");
  const features = info.features.filter((f) => !["native-aot", "no-jsc", "no-jit", "no-wasm"].includes(f)).sort();
  commonFeatures ??= features;
  assert.deepEqual(features, commonFeatures, "The hosts have different Web API features");
  const bytes = readFileSync(host);
  assert(bytes.includes("SK_BENCH_AUDIO"), "Use the muted WASAPI hosts from audio/build.ts");
  const hash = new Bun.CryptoHasher("sha256").update(bytes).digest("hex");
  console.log({ engine, hash, version: info.skathi, profile: info.profile });
  const { exe, native } = await buildApp({ target, host, aot, mode: "release", trim: false, out: join(dir, engine) });
  assert(exe && Boolean(native) === aot);
  apps.push({ engine, exe, hash, version: info.skathi, profile: info.profile });
}
const runs = [];
for (const load of [false, true]) {
  for (const { engine, exe } of apps) {
    const current = await run(engine, exe, load);
    runs.push(current);
    console.log(JSON.stringify(current));
    assert.deepEqual(current.device, runs[0]!.device, "The output device or format changed between runs");
  }
  apps.reverse();
}
writeFileSync(join(dir, "results.json"), JSON.stringify({ machine, apps, runs }, null, 2));
