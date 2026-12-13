import { afterAll, expect, test } from "bun:test";
import { launch, needs } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/events/src/main.ts",
  window: [480, 320],
  label: "audio-channels",
});
afterAll(() => app.close());

const T = 60_000;
const SPATIAL_AUDIO = await needs("spatial-audio");

async function inPage(body: string): Promise<unknown> {
  await app.eval(
    `globalThis.__ach = undefined; (async () => { ${body} })().then(` +
      `v => { globalThis.__ach = JSON.stringify({ ok: v }); }, ` +
      `e => { globalThis.__ach = JSON.stringify({ err: (e && e.name) + ': ' + (e && e.message) }); }); 'started'`,
  );
  const until = Date.now() + 20_000;
  while (Date.now() < until) {
    const raw = await app.eval("globalThis.__ach === undefined ? '' : globalThis.__ach");
    if (raw) return JSON.parse(String(raw));
    await Bun.sleep(50);
  }
  throw new Error("the page body never settled");
}

async function inAudioPage(body: string): Promise<unknown> {
  const offset = Bun.file(app.hostLog).size;
  const result = await inPage(`
    const output = new AudioContext();
    const sleep = ms => new Promise(r => setTimeout(r, ms));
    async function advance(seconds) {
      const target = output.currentTime + seconds;
      const deadline = performance.now() + 3000;
      // The audio clock is published at the start of a callback. Wait for the next one to read its samples.
      let end;
      while (performance.now() < deadline) {
        const now = output.currentTime;
        if (end !== undefined && now > end) return true;
        if (now >= target) end = now;
        await sleep(20);
      }
      if (target === 0 && output.currentTime === 0) return false;
      throw new Error('Audio clock stalled at ' + output.currentTime + 's waiting for ' + target + 's');
    }
    try {
      const live = await advance(0);
      const duration = 0.6;
      const ctx = live ? output : new OfflineAudioContext(2, duration * 48000, 48000);
      const render = () => live ? advance(duration) : ctx.startRendering();
      ${body}
    } finally {
      await output.close();
    }
  `);
  const log = await Bun.file(app.hostLog).slice(offset).text();
  if (!log.includes("[audio] AudioContext: output stream failed")) {
    expect(result, "Audio output opened but its clock never advanced").not.toMatchObject({ ok: { live: false } });
  }
  return result;
}

test(
  "a six-channel graph keeps its channels through a splitter, and the destination takes the device's width",
  async () => {
    const got = await inAudioPage(`
    const max = output.destination.maxChannelCount;
    const want = Math.min(6, max);
    output.destination.channelCount = want;
    const mute = ctx.createGain(); mute.gain.value = 0; mute.connect(ctx.destination);
    const buf = ctx.createBuffer(6, ctx.sampleRate, ctx.sampleRate);
    for (let k = 0; k < 6; k++) buf.copyToChannel(new Float32Array(ctx.sampleRate).fill((k + 1) / 10), k);
    const src = ctx.createBufferSource(); src.buffer = buf; src.loop = true;
    const split = ctx.createChannelSplitter(6), merge = ctx.createChannelMerger(6);
    src.connect(split);
    const meters = [];
    for (let k = 0; k < 6; k++) {
      const an = ctx.createAnalyser(); split.connect(an, k); meters.push(an);
      split.connect(merge, k, k);
    }
    merge.connect(mute);
    src.start();
    await render();
    const b = new Float32Array(256);
    const levels = meters.map(an => { an.getFloatTimeDomainData(b); return Math.round(b[b.length - 1] * 10); });
    const dest = output.destination;
    const shape = [buf.numberOfChannels, split.numberOfOutputs, merge.numberOfInputs, merge.channelCount,
      dest.channelCount === want, dest.channelCountMode, dest.channelInterpretation];
    return { max: max >= 1, shape, live, levels };
  `);
    console.log(`[audio-channels] ${JSON.stringify(got)}`);
    expect(got).toEqual({
      ok: {
        max: true,
        shape: [6, 6, 6, 1, true, "explicit", "speakers"],
        live: expect.any(Boolean),
        levels: [1, 2, 3, 4, 5, 6],
      },
    });
  },
  T,
);

test(
  "channel attributes keep the spec's rules",
  async () => {
    const got = await inPage(`
    const ctx = new AudioContext();
    const name = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };
    const g = ctx.createGain();
    const r = {
      defaults: [g.channelCount, g.channelCountMode, g.channelInterpretation],
      overMax: name(() => { ctx.destination.channelCount = ctx.destination.maxChannelCount + 1; }),
      zero: name(() => { g.channelCount = 0; }),
      pannerWide: name(() => { ctx.createPanner().channelCount = 3; }),
      stereoMax: name(() => { ctx.createStereoPanner().channelCountMode = 'max'; }),
    };
    g.channelInterpretation = 'nonsense';
    r.ignored = g.channelInterpretation;
    await ctx.close();
    return r;
  `);
    expect(got).toEqual({
      ok: {
        defaults: [2, "max", "speakers"],
        overMax: "IndexSizeError",
        zero: "NotSupportedError",
        pannerWide: "NotSupportedError",
        stereoMax: "NotSupportedError",
        ignored: "speakers",
      },
    });
  },
  T,
);

test.skipIf(!SPATIAL_AUDIO)(
  "a 'spatial' panner either gets a spatial renderer or says why it renders with HRTF",
  async () => {
    const got = await inPage(`
    const ctx = new AudioContext();
    const before = ctx.spatialAudio;
    const silent = ctx.createGain(); silent.gain.value = 0;
    const osc = ctx.createOscillator();
    const p = ctx.createPanner();
    p.panningModel = 'spatial';
    p.positionX.value = 1;
    osc.connect(silent).connect(p).connect(ctx.destination);
    osc.start();
    await new Promise(r => setTimeout(r, 300));
    const s = ctx.spatialAudio;
    const plain = new AudioContext();
    const other = plain.spatialAudio;
    await plain.close();
    await ctx.close();
    return {
      before: [before.active, before.requested, before.reason],
      model: p.panningModel,
      requested: s.requested,
      consistent: s.active
        ? typeof s.format === 'string' && s.maxObjects > 0 && s.objectsInUse === 1 && s.reason === null
        : s.format === null && typeof s.reason === 'string' && s.reason.length > 0,
      active: s.active,
      reason: s.reason,
      format: s.format,
      other: [other.active, other.requested],
      illegal: (() => { try { return Object.getOwnPropertyDescriptor(AudioContext.prototype, 'spatialAudio').get.call({}); } catch (e) { return e.name; } })(),
    };
  `);
    console.log(`[audio-channels] spatial ${JSON.stringify(got)}`);
    expect(got).toMatchObject({
      ok: {
        before: [false, false, null],
        model: "spatial",
        requested: true,
        consistent: true,
        other: [false, false],
        illegal: "TypeError",
      },
    });
  },
  T,
);

test(
  "a periodic wave through a shaper, a delay loop, a convolver and a compressor is heard, and suspend() stops the clock",
  async () => {
    const got = await inAudioPage(`
    const osc = ctx.createOscillator();
    osc.setPeriodicWave(ctx.createPeriodicWave([0, 0, 0.5], [0, 1, 0]));
    const shaper = new WaveShaperNode(ctx, { curve: new Float32Array([-0.8, 0, 0.8]), oversample: '2x' });
    const delay = ctx.createDelay(0.5); delay.delayTime.value = 0.05;
    const feedback = ctx.createGain(); feedback.gain.value = 0.4;
    const ir = ctx.createBuffer(2, 4800, ctx.sampleRate);
    for (let k = 0; k < 2; k++) ir.copyToChannel(new Float32Array(4800).map((_, i) => Math.exp(-i / 600) * (i % (7 + k) ? 0.1 : 1)), k);
    const conv = new ConvolverNode(ctx, { buffer: ir });
    const comp = new DynamicsCompressorNode(ctx, { threshold: -40 });
    const meter = ctx.createAnalyser();
    const mute = ctx.createGain(); mute.gain.value = 0;
    osc.connect(shaper).connect(delay).connect(conv).connect(comp).connect(meter).connect(mute).connect(ctx.destination);
    delay.connect(feedback).connect(delay);
    osc.start();
    await render();
    const b = new Float32Array(1024);
    meter.getFloatTimeDomainData(b);
    const rms = Math.sqrt(b.reduce((a, v) => a + v * v, 0) / b.length);
    await output.suspend();
    const held = output.currentTime;
    await sleep(200);
    const frozen = output.currentTime === held && output.state === 'suspended';
    await output.resume();
    if (live) await advance(0);
    return { type: osc.type, live, rms, heard: Number.isFinite(rms) && rms > 0.001, frozen, state: output.state };
  `);
    console.log(`[audio-channels] effects ${JSON.stringify(got)}`);
    expect(got).toMatchObject({
      ok: { type: "custom", heard: true, frozen: true, state: "running" },
    });
  },
  T,
);
