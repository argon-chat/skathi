// A mouse-wheel notch (line deltas, as gpui_platform_windows reports WM_MOUSEWHEEL): WheelEvent says what
// Chromium says, and the app's own scrolling moves by that times `wheelScrollScale`. The fixture's
// sk.config.json sets the scale to 2.

import { afterAll, describe, expect, test } from "bun:test";
import { launch, type SkApp, WINDOWS } from "../src/index";

let app: SkApp;
if (WINDOWS) {
  app = await launch({
    app: "packages/test/fixtures/wheel-notch/src/main.ts",
    window: [640, 420],
    label: "wheel-notch",
    env: { SK_WINDOW_FOCUS: "never" },
  });
  afterAll(() => app.close());
}

const T = 30_000;
const W = "globalThis.__SK_TEST_WHEEL__";
const BOXES = ["#scroller", "#area", "#ed"] as const;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

type Wheel = { deltaX: number; deltaY: number; deltaMode: number };

const areaTop = async () => Number((await app.send("scroll", { selector: "#area", dy: 0 })).scrollTop);

async function positions(): Promise<Record<string, number>> {
  return {
    "#scroller": Number(await app.eval("document.querySelector('#scroller').scrollTop")),
    "#area": Number(await app.eval("document.querySelector('#area').scrollTop")),
    "#ed": Number(await app.eval("document.querySelector('#ed').scrollTop")),
  };
}

/** One notch down, at the system default of 3 lines, over each box from the top; how far each moved, and the `wheel` events. */
async function notchEach(distance: number): Promise<{ moved: Record<string, number>; wheels: Wheel[] }> {
  await app.eval(
    `(() => { document.querySelector('#scroller').scrollTop = 0; document.querySelector('#ed').scrollTop = 0; document.querySelector('#area').setSelectionRange(0, 0); ${W}.wheels.length = 0; return 0 })()`,
  );
  await sleep(100);
  const area = await areaTop();
  if (area) await app.send("scroll", { selector: "#area", dy: -area });
  await sleep(100);
  for (const selector of BOXES) await app.send("wheel", { selector, dy: 3, lines: true });
  const deadline = Date.now() + 3000;
  for (;;) {
    await sleep(40);
    const moved = await positions();
    const wheels = (await app.eval(`${W}.wheels`)) as Wheel[];
    if ((wheels.length >= BOXES.length && BOXES.every((b) => moved[b] === distance)) || Date.now() >= deadline)
      return { moved, wheels };
  }
}

const each = (n: number) => Object.fromEntries(BOXES.map((b) => [b, n]));
const notchEvents = Array(BOXES.length).fill({ deltaX: 0, deltaY: 100, deltaMode: 0 });

describe.skipIf(!WINDOWS)("a wheel notch", () => {
  test(
    "moves every kind of box twice as far under the config's scale 2, and the event still says 100",
    async () => {
      expect(await app.eval(`${W}.app.wheelScrollScale`)).toBe(2);
      const { moved, wheels } = await notchEach(200);
      expect(wheels).toEqual(notchEvents);
      expect(moved).toEqual(each(200));
    },
    T,
  );

  test(
    "at scale 1 set at run time is deltaY 100 and moves every kind of box by 100",
    async () => {
      await app.eval(`(() => {
        ${W}.app.wheelScrollScale = 1;
        for (const id of ['#area', '#ed']) document.querySelector(id).style.overflow = 'auto';
        return 0;
      })()`);
      const { moved, wheels } = await notchEach(100);
      expect(wheels).toEqual(notchEvents);
      expect(moved).toEqual(each(100));
    },
    T,
  );

  test(
    "a blocking ancestor cancels just its notch, then the remaining steps accumulate",
    async () => {
      await app.eval(`(() => {
        ${W}.app.wheelScrollScale = 1;
        document.querySelector('#scroller').scrollTop = 0;
        document.addEventListener('wheel', e => e.preventDefault(), { once:true, capture:true, passive:false });
        return 0;
      })()`);
      for (let i = 0; i < 3; i++) await app.send("wheel", { selector: "#scroller", dy: 3, lines: true });
      await sleep(350);
      expect(await app.eval("document.querySelector('#scroller').scrollTop")).toBe(200);
    },
    T,
  );

  test(
    "a passive listener sees the move and cannot undo it",
    async () => {
      await app.eval(`(() => {
        ${W}.app.wheelScrollScale = 1;
        ${W}.app.smoothWheel = false;
        const el = document.querySelector('#scroller');
        el.scrollTop = 0;
        el.addEventListener('wheel', e => { e.preventDefault(); ${W}.seen = [el.scrollTop, e.deltaY, e.defaultPrevented] },
          { once:true, passive:true });
        return 0;
      })()`);
      try {
        await app.send("wheel", { selector: "#scroller", dy: 3, lines: true });
        await sleep(250);
        expect(await app.eval(`${W}.seen`)).toEqual([100, 100, false]);
      } finally {
        await app.eval(`(${W}.app.smoothWheel = true, 0)`);
      }
    },
    T,
  );

  test(
    "a second notch chains when the first already targets the inner edge",
    async () => {
      await app.eval(`(() => {
        ${W}.app.wheelScrollScale = 1;
        const outer = document.querySelector('#scroller');
        outer.scrollTop = 0;
        const inner = document.createElement('div');
        inner.id = 'inner';
        inner.style.cssText = 'height:120px;overflow:auto';
        const child = document.createElement('div');
        child.style.height = '180px';
        inner.appendChild(child);
        outer.firstElementChild.appendChild(inner);
        return 0;
      })()`);
      try {
        await sleep(100);
        for (let i = 0; i < 2; i++) await app.send("wheel", { selector: "#inner", dy: 3, lines: true });
        await sleep(350);
        expect(await app.eval("['#inner','#scroller'].map(s => document.querySelector(s).scrollTop)")).toEqual([
          60, 100,
        ]);
      } finally {
        await app.eval("document.querySelector('#inner').remove()");
      }
    },
    T,
  );

  test(
    "the setter refuses what is not a number above 0 and clamps the rest",
    async () => {
      const refused = await app.eval(
        `[0, -1, NaN, Infinity, "2", null].map((v) => { try { ${W}.app.wheelScrollScale = v; return null } catch (e) { return e.name } })`,
      );
      expect(refused).toEqual(Array(6).fill("TypeError"));
      expect(await app.eval(`${W}.app.wheelScrollScale`)).toBe(1);
      expect(await app.eval(`(${W}.app.wheelScrollScale = 1000, ${W}.app.wheelScrollScale)`)).toBe(10);
      await app.eval(`(${W}.app.wheelScrollScale = 1, 0)`);
    },
    T,
  );
});
