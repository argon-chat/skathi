// bun benches/aot/sequence.ts [--probe <mini-probe>]
import { strict as assert } from "node:assert";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { runInNewContext } from "node:vm";
import { compilerInfo, repoSkAot } from "../../packages/cli/aot/native";
import { loadPin, verifyCompilerInfo } from "../../packages/cli/aot/pin";
import { buildMiniProbe, execute } from "../../scripts/mini/run";

const { values } = parseArgs({ options: { probe: { type: "string" } } });
const root = resolve(import.meta.dir, "../..");
const compiler = resolve(process.env.SK_AOT_COMPILER ?? repoSkAot(root));
verifyCompilerInfo({ ...(await compilerInfo(compiler)) }, loadPin());
const steps = 10_000;
const tempo = 173;
const swing = 0.375;
const start = 0.06;
const lookahead = 0.12;
const end = start + ((steps - 0.5) * 15) / tempo - lookahead;
const pattern = {
  a: { kick: "X...x...", snare: "....X...", hat: "x" },
  b: { kick: "X..x..x", snare: "....X..x....X...", hat: "xxXx" },
};
const file = join(root, "templates/sequencer/src/lib/sequencer.svelte.ts");
const scheduler = new Bun.Transpiler({ loader: "ts" })
  .transformSync(readFileSync(file, "utf8"))
  .replace(/^import .*$/gm, "")
  .replace(/^export /gm, "");

// Keep the template clock and pattern logic. Replace the sound graph with a recorder at the voice boundary.
const source = `
const $state = x => x;
$state.raw = $state;
const localStorage = { getItem() {} };
const Frequency = { hz: hz => ({ period: { totalSeconds: 1 / hz } }) };
const TOML = { parse: () => (${JSON.stringify({ tempo, swing, pattern })}) };
let now = 0, wake, period;
function setInterval(fn, ms) { wake = fn; period = ms; }
function clearInterval() {}
function noiseBuffer() { return {}; }
class AudioContext {
  sampleRate = 48000;
  get currentTime() { return now / 1000; }
  resume() {}
  createGain() { return { gain: {}, connect: node => node }; }
  createWaveShaper() { return this.createGain(); }
  createDynamicsCompressor() { return { ...this.createGain(), threshold: {}, ratio: {} }; }
  createDelay() { return { ...this.createGain(), delayTime: {} }; }
  createAnalyser() { return this.createGain(); }
  createConvolver() { return this.createGain(); }
  createBuffer() { return { getChannelData: () => [] }; }
}
const events = [];
const VOICES = ["kick", "snare", "hat"].map(id => ({
  id,
  play(context, accent, time) {
    if (time < context.currentTime) throw Error("Late " + id + " at " + time);
    events.push(id + ":" + accent.gain.value + ":" + time);
  }
}));
${scheduler}
sequencer.read("");
sequencer.chain = true;
sequencer.play();
if (period !== 25) throw Error("Unexpected timer interval");
const end = ${end * 1000};
for (let i = 0; now < end; i++) {
  now = Math.min(end, now + period * (i % 7 === 0 ? 4 : 1));
  wake();
}
sequencer.stop();
globalThis.__sk_aot_probe = JSON.stringify(events);
`;

const trace: unknown = runInNewContext(source);
assert.ok(typeof trace === "string");
const events: unknown = JSON.parse(trace);
assert.ok(Array.isArray(events));
let index = 0;
let maxDriftSeconds = 0;
for (let tick = 0; tick < steps; tick++) {
  const rows = tick % 32 < 16 ? pattern.a : pattern.b;
  const expected = start + ((tick + (tick % 2) * swing) * 15) / tempo;
  for (const [voice, row] of Object.entries(rows)) {
    const hit = row[tick % row.length];
    if (hit === ".") continue;
    const event: unknown = events[index++];
    assert.ok(typeof event === "string", `Missing ${voice} at step ${tick}`);
    const [id, gain, time] = event.split(":");
    assert.equal(id, voice, `Step ${tick}, event ${index}`);
    assert.equal(Number(gain), hit === "X" ? 1 : 0.62, `Accent at step ${tick}`);
    const drift = Math.abs(Number(time) - expected);
    assert.ok(drift < 1e-9, `Drift of ${drift}s at step ${tick}`);
    maxDriftSeconds = Math.max(maxDriftSeconds, drift);
  }
}
assert.equal(events.length, index, "Extra events");

const probe = values.probe ? resolve(values.probe) : buildMiniProbe(true);
const cache = join(root, ".sk-test-artifacts");
mkdirSync(cache, { recursive: true });
const dir = mkdtempSync(join(cache, "sequence-"));
try {
  const result = await execute(dir, { id: "sequence", source, count: index }, probe, 120_000);
  if (result.status !== "pass") throw Error(JSON.stringify(result).slice(0, 1000));
  console.log(JSON.stringify({ steps, events: index, tempo, swing, maxDriftSeconds }));
} finally {
  rmSync(dir, { recursive: true, force: true });
}
