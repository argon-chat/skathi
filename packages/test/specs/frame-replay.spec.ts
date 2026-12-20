import { expect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS, type SkApp, WAYLAND } from "../src/index";

interface Frame {
  build?: { elements: number };
  draw?: { n: number };
  restyle?: { nodes: number };
}

async function trace(app: SkApp, action: string | (() => Promise<unknown>)): Promise<Frame[]> {
  await app.send("trace", { op: "start" });
  if (typeof action === "string") await app.eval(action);
  else await action();
  await Bun.sleep(240);
  const report: { frames: Frame[] } = await app.send("trace", { op: "stop", frames: true });
  return report.frames;
}

const replayed = (frame: Frame) => (frame.draw?.n ?? 0) > 0 && !frame.build;

/** Waits out builds still pending from setup, so a traced change is the only one in its frames. */
async function settled(app: SkApp) {
  const deadline = Date.now() + 5000;
  while ((await trace(app, "0")).some((f) => f.build) && Date.now() < deadline);
}

test("transform and opacity replay keeps geometry, picking and pixels aligned, width needs layout", async () => {
  const app = await launch({ app: "packages/test/fixtures/events/src/main.ts", window: [640, 440] });
  try {
    await app.eval(`const sheet = document.createElement('style');
      sheet.textContent = '@keyframes drift { from { transform:translateX(100px) } to { transform:translateX(112px) } } ' +
        '@keyframes fade { from { opacity:.9 } to { opacity:.6 } } ' +
        '@keyframes grow { from { width:80px } to { width:130px } }';
      document.head.appendChild(sheet);
      const box = document.createElement('div'); box.id = 'probe';
      box.style.cssText = 'position:absolute; left:20px; top:260px; width:80px; height:60px; background:red; animation:drift 2s linear infinite';
      document.body.appendChild(box); 'ok'`);
    const frames = await trace(app, "'ready'");
    expect(frames.some(replayed)).toBe(true);
    const geometry: [number, boolean] = await app.eval(`(() => {
      const probe = document.querySelector('#probe');
      return [probe.getBoundingClientRect().x, document.elementFromPoint(150,280) === probe];
    })()`);
    expect(geometry[0]).toBeGreaterThanOrEqual(120);
    expect(geometry[0]).toBeLessThanOrEqual(132);
    expect(geometry[1]).toBe(true);
    if (SCREENSHOTS) {
      const shot = readPng(await app.screenshot());
      const k = shot.width / 640;
      expect(shot.at(Math.floor(150 * k), Math.floor(280 * k))).toEqual([255, 0, 0]);
    }
    const fade = await trace(app, "document.querySelector('#probe').style.animation = 'fade 2s linear infinite'");
    expect(fade.some(replayed)).toBe(true);
    const grow = await trace(app, "document.querySelector('#probe').style.animation = 'grow 2s linear infinite'");
    expect(grow.some(replayed)).toBe(false);
    expect(grow.filter((f) => f.build).length).toBeGreaterThan(1);
    await app.expectNoErrors();
  } finally {
    await app.close();
  }
}, 30000);

test("scroll-only replay shifts retained ink and hitboxes, missing ink falls back", async () => {
  const app = await launch({ app: "packages/test/fixtures/events/src/main.ts", window: [640, 440] });
  try {
    await app.eval(`const port = document.createElement('div'); port.id = 'port';
      port.style.cssText = 'position:absolute; left:20px; top:260px; width:80px; height:100px; overflow:scroll; scrollbar-width:none; display:flex; flex-direction:column';
      for (const color of ['red','lime']) {
        const bar = document.createElement('div'); bar.id = color;
        bar.style.cssText = 'height:80px; flex-shrink:0; background:' + color;
        port.appendChild(bar);
      }
      document.body.appendChild(port); 'ok'`);
    await settled(app);
    const frames = await trace(app, "document.querySelector('#port').scrollTop = 40");
    expect(frames.some(replayed)).toBe(true);
    expect(await app.eval("document.querySelector('#lime').getBoundingClientRect().y")).toBe(300);
    expect(await app.eval("document.elementFromPoint(50,320).id")).toBe("lime");
    if (SCREENSHOTS || WAYLAND) {
      const shot = readPng(await app.screenshot());
      const k = shot.width / 640;
      expect(shot.at(Math.floor(50 * k), Math.floor(320 * k))).toEqual([0, 255, 0]);
    }
    const wheel = await trace(app, () => app.send("wheel", { x: 50, y: 275, dy: -3, lines: true }));
    expect(wheel.some(replayed)).toBe(true);
    expect(await app.eval("document.querySelector('#port').scrollTop")).toBe(0);
    await app.eval("document.querySelector('#red').style.height='200px'");
    await Bun.sleep(180);
    const exposed = await trace(app, "document.querySelector('#port').scrollTop = 160");
    expect(exposed.some((f) => f.build)).toBe(true);
    expect(await app.eval("document.elementFromPoint(50,320).id")).toBe("lime");
    await app.expectNoErrors();
  } finally {
    await app.close();
  }
}, 30000);

test("crossing a stationary pointer rebuilds at the hover edges and replays between them", async () => {
  const app = await launch({ app: "packages/test/fixtures/events/src/main.ts", window: [640, 440] });
  try {
    await app.send("mouse", { kind: "move", x: 220, y: 280 });
    await app.eval(`const sheet = document.createElement('style');
      sheet.textContent = '@keyframes sweep { from { transform:translateX(10px) } to { transform:translateX(280px) } }';
      document.head.appendChild(sheet);
      const box = document.createElement('div'); box.id = 'sweeper';
      box.style.cssText = 'position:absolute; left:20px; top:260px; width:100px; height:60px; background:red; animation:sweep 1.5s linear infinite alternate';
      document.body.appendChild(box); 'ok'`);
    const hit = async () => app.eval("document.elementFromPoint(220,280)?.id === 'sweeper'") as Promise<boolean>;
    await Bun.sleep(150);
    expect(await hit()).toBe(false);
    for (const inside of [true, false]) {
      await app.send("trace", { op: "start" });
      const deadline = Date.now() + 5000;
      while ((await hit()) !== inside && Date.now() < deadline) await Bun.sleep(16);
      expect(await hit()).toBe(inside);
      await Bun.sleep(80);
      const report: { frames: Frame[] } = await app.send("trace", { op: "stop", frames: true });
      const edge = report.frames.findIndex((f) => (f.build?.elements ?? 0) > 0);
      expect(edge).toBeGreaterThan(0);
      expect(report.frames.slice(0, edge).some(replayed)).toBe(true);
      expect(report.frames.slice(edge + 1).some(replayed)).toBe(true);
    }
    await app.expectNoErrors();
  } finally {
    await app.close();
  }
}, 30000);
