import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";

export type Trace = {
  startEpochMs: number;
  elapsedMs: number;
  framesIdle: number;
  dropped: number;
  frames: { t: number; pump: number; dom?: { total: number } }[];
};

const phases = ["root", "mark", "remark", "weak", "sweep", "cleanup"];

export function report(prefix: string, trace: Trace, mini: boolean) {
  assert.equal(trace.dropped, 0);
  // Subtract the epoch before narrowing nanosecond timestamps to JS numbers.
  const epoch = BigInt(Math.trunc(trace.startEpochMs)) * 1_000_000n;
  const fraction = trace.startEpochMs % 1;
  function sample(line: string, width: number) {
    const [stamp, ...fields] = line.split(" ");
    const [duration, ...values] = fields.map(Number);
    assert(stamp && duration !== undefined && values.length === width && fields.every((s) => /^\d+$/.test(s)), line);
    return { t: Number(BigInt(stamp) - epoch) / 1e6 - fraction, ms: duration / 1e6, values };
  }
  const lines = (suffix: string) =>
    readFileSync(prefix + suffix, "utf8")
      .trim()
      .split(/\r?\n/);
  const [header, ...raw] = lines(".callbacks");
  assert(header && raw.length >= 2, "Missing WASAPI callbacks");
  const [rate, period, buffer, channels] = header.split(" ").map(Number);
  assert(rate && period && buffer && channels && rate > 0 && period > 0 && buffer >= period && channels > 0);
  const device = { name: readFileSync(prefix + ".device", "utf8"), rate, period, buffer, channels };
  const inside = (t: number) => t >= 0 && t < trace.elapsedMs;
  const callbacks = raw.map((line) => {
    const {
      t,
      ms,
      values: [frames, active],
    } = sample(line, 2);
    assert(frames && frames <= buffer && (active === 0 || active === 1), line);
    return { t, ms, frames, active };
  });
  assert(callbacks[0]!.t < 0 && callbacks.at(-1)!.t >= trace.elapsedMs, "Audio did not span the UI trace");
  const lateStarts = callbacks.filter(({ t }, i) => {
    const prev = callbacks[i - 1];
    return inside(t) && prev && t - prev.t > (1500 * prev.frames) / rate;
  }).length;
  const measured = callbacks.filter((c) => inside(c.t)).sort((a, b) => a.ms - b.ms);
  const signal = measured.filter((c) => c.active).length;
  assert(signal > 0, "No signal reached WASAPI");
  const at = (p: number) => measured[Math.ceil(measured.length * p) - 1]!.ms;
  const budgetMs = (1000 * period) / rate;
  const gc = mini
    ? lines(".pauses").map((line) => {
        const { t, ms, values } = sample(line, phases.length);
        return { start: t - ms, end: t, work: values };
      })
    : [];
  const p99 = at(0.99);
  const ui = trace.frames.filter((f) => f.pump > 0).map((f) => ({ start: f.t, end: f.t + f.pump }));
  // Both streams are chronological, so compare against all callbacks without a quadratic scan.
  function overlaps(spans: { start: number; end: number; work?: number[] }[]) {
    let cursor = 0;
    let total = 0;
    let outliers = 0;
    const seen = new Set<string>();
    for (const { t, ms } of callbacks) {
      if (!inside(t)) continue;
      while (cursor < spans.length && spans[cursor]!.end <= t) cursor++;
      if (cursor < spans.length && spans[cursor]!.start < t + ms) {
        total++;
        if (ms < p99) continue;
        outliers++;
        for (let j = cursor; j < spans.length && spans[j]!.start < t + ms; j++) {
          spans[j]!.work?.forEach((ns, i) => {
            if (ns > 0) seen.add(phases[i]!);
          });
        }
      }
    }
    return { total, outliers, phases: phases.filter((name) => seen.has(name)) };
  }
  const duringPump = overlaps(ui);
  const duringPause = overlaps(gc);
  return {
    device,
    budgetMs,
    durationMs: trace.elapsedMs,
    callbacks: measured.length,
    signal,
    callbackFrames: [...new Set(measured.map((c) => c.frames))],
    callbackMs: { p50: at(0.5), p95: at(0.95), p99, worst: at(1) },
    overPeriod: measured.filter((c) => c.ms > budgetMs).length,
    overBlock: measured.filter((c) => c.ms * rate > 1000 * c.frames).length,
    // redjs infers underflow from the start gap. WASAPI reports padding, not audible glitches.
    lateStarts,
    emptyQueue: measured.filter((c) => c.frames === buffer).length,
    uiFrames: trace.frames.length,
    uiIdleFramesOmitted: trace.framesIdle,
    domOps: trace.frames.reduce((n, f) => n + (f.dom?.total ?? 0), 0),
    pauses: mini ? gc.filter((p) => inside(p.end)).length : null,
    pumpOverlapNote:
      "duringPump and tail.duringPump estimate overlap with stored active frames only. " +
      "The trace omits idle frames even when the pump ran. It rounds frame starts to 0.1 ms " +
      "and pump durations to 0.01 ms after subtracting replay time.",
    duringPump: duringPump.total,
    duringPause: mini ? duringPause.total : null,
    tail: {
      count: measured.filter((c) => c.ms >= p99).length,
      duringPump: duringPump.outliers,
      duringPause: mini ? duringPause.outliers : null,
      // A pause may contain multiple phases. The counters give work per pause, not subphase timestamps.
      pausePhases: mini ? duringPause.phases : null,
    },
  };
}
