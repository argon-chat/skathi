import { afterAll, expect, test } from "bun:test";
import { type Bounds, launch, type SkApp, ON_SCREEN, readPng, SCREENSHOTS } from "../src/index";

const W = 480;
let app: SkApp;
let stepsUrl: string;
if (SCREENSHOTS) {
  app = await launch({
    app: "packages/test/fixtures/lottie/src/main.ts",
    window: [W, 240],
    label: "lottie",
  });

  const steps = await Bun.file(new URL("../fixtures/lottie/src/steps.json", import.meta.url)).text();
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(req) {
      if (new URL(req.url).pathname !== "/steps.json") return new Response("no", { status: 404 });
      return new Response(steps, { headers: { "content-type": "application/json" } });
    },
  });
  stepsUrl = `http://127.0.0.1:${server.port}/steps.json`;
  afterAll(async () => {
    server.stop(true);
    await app.close();
  });
}

const T = 60_000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
type Rgb = [number, number, number];

async function box(selector: string): Promise<Bounds> {
  const { nodes } = await app.query(selector);
  const b = nodes[0]?.bounds;
  if (!b) throw new Error(`${selector} has no box`);
  return b;
}

async function centres(boxes: Bounds[]): Promise<Rgb[]> {
  const shot = readPng(await app.screenshot(undefined, ON_SCREEN));
  const k = shot.width / W;
  return boxes.map((b) => shot.at(Math.round((b.x + b.w / 2) * k), Math.round((b.y + b.h / 2) * k)));
}

const near = (got: Rgb, want: Rgb, tol = 10) => got.every((v, i) => Math.abs(v - want[i]!) <= tol);
/** Which second of `steps.json` a pixel shows: "r", "g", "b", or "?" for anything else. */
const step = ([r, g, b]: Rgb) =>
  r > 200 && g < 60 && b < 60 ? "r" : g > 200 && r < 60 && b < 60 ? "g" : b > 200 && r < 60 && g < 60 ? "b" : "?";

const events = async () => JSON.parse(String(await app.eval("JSON.stringify(__SK_TEST_LOTTIE__.events)"))) as string[];
async function until(what: string, ok: () => Promise<boolean>, ms = 15_000) {
  const end = Date.now() + ms;
  while (!(await ok())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(100);
  }
}

async function observeColors(selector: string, count: number) {
  const b = await box(selector);
  const seen = new Set<string>();
  await until(
    `${count} different frames on ${selector}`,
    async () => {
      const color = step((await centres([b]))[0]!);
      if (color !== "?") seen.add(color);
      return seen.size >= count;
    },
    5000,
  );
  return [...seen].sort().join("");
}

test.skipIf(!SCREENSHOTS)(
  "a <lottie> paints once its load, off the UI thread, lands",
  async () => {
    await until("#play painted", async () => step((await centres([await box("#play")]))[0]!) !== "?");
  },
  T,
);

test.skipIf(!SCREENSHOTS)(
  "a playing <lottie> moves through its loop, by presents and not builds",
  async () => {
    expect(await observeColors("#play", 3)).toBe("bgr");

    type Perf = { frames: number; uptimeMs: number; builds: number; presents: number };
    const perf = async () => (await app.send("perf")) as Perf;
    const a = await perf();
    const f0 = Number(await app.eval("__SK_TEST_LOTTIE__.frames.play"));
    // At most one enterFrame can fire per host tick. Only the host clock can extend the sample.
    const deadline = performance.now() + 5000;
    await sleep(1000);
    let z = await perf();
    while (z.frames - a.frames < 30 && performance.now() < deadline) {
      await sleep(100);
      z = await perf();
    }
    const f1 = Number(await app.eval("__SK_TEST_LOTTIE__.frames.play"));
    console.log(
      `[lottie] ${z.uptimeMs - a.uptimeMs} ms, ${z.frames - a.frames} host frames, ` +
        `${z.presents - a.presents} presents, ${z.builds - a.builds} builds, ${f1 - f0} enterFrame`,
    );
    expect(z.presents - a.presents).toBeGreaterThanOrEqual(10);
    // Other hosts' windows on the shared desktop can cost a build each; playback must cost none.
    expect(z.builds - a.builds).toBeLessThanOrEqual(Math.max(1, (z.presents - a.presents) / 10));
    expect(f1 - f0).toBeGreaterThanOrEqual(20);
  },
  T,
);

test.skipIf(!SCREENSHOTS)(
  'loop="1" plays twice, then completes: one loopComplete, one complete',
  async () => {
    await until("complete:count", async () => (await events()).some((e) => e.startsWith("complete:count")), 10_000);
    await sleep(300);
    const mine = (await events()).filter((e) => e.includes(":count"));
    expect(mine).toEqual(["loopComplete:count:1", "complete:count:1"]);
    expect(step((await centres([await box("#count")]))[0]!)).toBe("b");
  },
  T,
);

test.skipIf(!SCREENSHOTS)(
  "no autoplay holds the first frame; a segment plays only its frames; pixels are straight alpha",
  async () => {
    const [still, seg, half] = await centres(await Promise.all(["#still", "#seg", "#half"].map(box)));
    expect(step(still!)).toBe("r");
    expect(step(seg!)).toBe("g");
    // 50% black over white: a premultiplied pipeline that skipped the divide would read ~64.
    expect(near(half!, [128, 128, 128])).toBe(true);
  },
  T,
);

test.skipIf(!SCREENSHOTS)(
  "autoplay is edge-triggered: a change plays, a change back pauses where it is",
  async () => {
    const b = await box("#toggle");
    expect(step((await centres([b]))[0]!)).toBe("r");
    await app.eval("__SK_TEST_LOTTIE__.state.toggle = true; 'ok'");
    await until("#toggle left red", async () => step((await centres([b]))[0]!) !== "r", 5000);
    await app.eval("__SK_TEST_LOTTIE__.state.toggle = false; 'ok'");
    // The pause lands with the next frame that syncs the element, which a slow host can take a
    // while to reach; the frame it stops on is drawn and presented after that.
    const entered = async () => Number(await app.eval("__SK_TEST_LOTTIE__.frames.toggle"));
    let last = await entered();
    let still = 0;
    await until("#toggle stopped entering frames", async () => {
      const now = await entered();
      still = now === last ? still + 1 : 0;
      last = now;
      return still >= 3;
    });
    const held = step((await centres([b]))[0]!);
    await sleep(1200);
    expect(await entered()).toBe(last);
    expect(step((await centres([b]))[0]!)).toBe(held);
  },
  T,
);

test.skipIf(!SCREENSHOTS)(
  "an http(s) src loads, off the UI thread, and plays",
  async () => {
    await app.eval(`__SK_TEST_LOTTIE__.add("net", "${stepsUrl}", 100); 'ok'`);
    expect(await observeColors("#net", 2)).toHaveLength(2);
  },
  T,
);

test.skipIf(!SCREENSHOTS)(
  "an expression timeout fires error once and stops only the affected element",
  async () => {
    const steps = await Bun.file(new URL("../fixtures/lottie/src/steps.json", import.meta.url)).text();
    const doc = JSON.parse(steps) as { layers: [{ ks: { o: { x?: string } } }] };
    for (const [id, left, code] of [
      ["immediate", 180, "while (true) {}"],
      ["delayed", 260, "if (time > 0.3) { for (;;) {} } var $bm_rt = 100;"],
    ] as const) {
      doc.layers[0].ks.o.x = code;
      const src = "data:application/json;base64," + Buffer.from(JSON.stringify(doc)).toString("base64");
      await app.eval(`__SK_TEST_LOTTIE__.add("${id}", "${src}", ${left}); 'ok'`);
    }
    const failures = async () => (await events()).filter((e) => e.startsWith("error:")).sort();
    await until("both errors", async () => (await failures()).length >= 2);
    const entered = async () => Number(await app.eval("__SK_TEST_LOTTIE__.frames.delayed"));
    const stopped = await entered();
    expect(stopped).toBeGreaterThan(0);
    expect(await observeColors("#play", 2)).toHaveLength(2);
    expect(await entered()).toBe(stopped);
    expect(await failures()).toEqual(["error:delayed", "error:immediate"]);
  },
  T,
);
