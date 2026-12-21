// A wheel gesture stays with the elements its first event was for: content that scrolls under a
// still pointer does not take it over.

import { afterAll, beforeEach, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/wheel-latch/src/main.ts",
  window: [480, 420],
  label: "wheel-latch",
  env: { SK_WINDOW_FOCUS: "never" },
});
afterAll(() => app.close());

const T = 30_000;
const X = 200;
/** Over `#row`, 20 px above `#inner`. */
const Y = 100;
const PAUSE = 700;

type Step = { phase?: "start" | "move" | "end" | "cancel"; x?: number; y?: number; lines?: boolean };

async function wheel(dy: number, step: Step = {}): Promise<void> {
  await app.send("wheel", { x: X, y: Y, dy, ...step });
  await Bun.sleep(40);
}
async function swipe(events: number, step: Step = {}): Promise<void> {
  for (let i = 0; i < events; i++) await wheel(30, step);
}
const tops = () => app.eval("['outer', 'inner'].map((id) => document.getElementById(id).scrollTop)");
const targets = async () => [...new Set((await app.eval("__SK_TEST_LATCH__")) as string[])];

beforeEach(async () => {
  await Bun.sleep(PAUSE);
  await app.eval(`(() => {
    document.getElementById("inner").scrollTop = 0;
    document.getElementById("outer").scrollTop = 0;
    __SK_TEST_LATCH__.length = 0;
    return 0;
  })()`);
  await Bun.sleep(100);
});

test(
  "a wheel without phases scrolls the box it started over, and its events go there",
  async () => {
    await swipe(8);
    expect(await tops()).toEqual([240, 0]);
    expect(await targets()).toEqual(["row"]);
  },
  T,
);

test(
  "a pause or a pointer that moves away starts another gesture",
  async () => {
    await swipe(4);
    await Bun.sleep(PAUSE);
    await swipe(2);
    expect(await tops()).toEqual([120, 60]);
    await swipe(2, { y: 300 });
    expect(await tops()).toEqual([180, 60]);
    expect(await targets()).toEqual(["row", "text", "below"]);
  },
  T,
);

test(
  "a touchpad gesture holds through a rest, a moved pointer and momentum, until the next one",
  async () => {
    await wheel(30, { phase: "start" });
    await swipe(2);
    await Bun.sleep(PAUSE);
    await swipe(2);
    await wheel(0, { phase: "end" });
    await swipe(3, { y: Y + 30 });
    expect(await tops()).toEqual([240, 0]);
    await wheel(30, { phase: "start", y: 20 });
    await swipe(1, { y: 20 });
    expect(await tops()).toEqual([240, 60]);
  },
  T,
);

test(
  "a gesture over the inner box still chains to the outer one at its end",
  async () => {
    await app.eval("(document.getElementById('inner').scrollTop = 1800, 0)");
    await Bun.sleep(100);
    await swipe(4, { y: 200 });
    expect(await tops()).toEqual([60, 1840]);
  },
  T,
);

test(
  "a target removed under way leaves the gesture to the box around it",
  async () => {
    await swipe(4);
    await app.eval("(globalThis.__row = document.getElementById('row'), __row.remove(), 0)");
    try {
      await swipe(4);
      expect(await tops()).toEqual([240, 0]);
      expect(await targets()).toEqual(["row", "above"]);
    } finally {
      await app.eval("(document.getElementById('above').appendChild(__row), 0)");
    }
  },
  T,
);

test(
  "a target hidden under way hears no more of the gesture",
  async () => {
    await swipe(3);
    await app.eval("(document.getElementById('above').style.visibility = 'hidden', 0)");
    try {
      await swipe(3);
      expect(await tops()).toEqual([180, 0]);
      expect(await targets()).toEqual(["row", "outer"]);
    } finally {
      await app.eval("(document.getElementById('above').style.visibility = '', 0)");
    }
  },
  T,
);

test(
  "a pointer that left and came back between two steps starts another gesture; a shaking one does not",
  async () => {
    const move = (x: number) => app.send("mouse", { kind: "move", x, y: Y });
    await swipe(3);
    await move(X + 5);
    await move(X);
    await swipe(1);
    expect(await tops()).toEqual([120, 0]);
    await move(X + 60);
    await move(X);
    await swipe(2);
    expect(await tops()).toEqual([120, 60]);
  },
  T,
);

test(
  "a cancelled touchpad gesture ends at once",
  async () => {
    await wheel(30, { phase: "start" });
    await swipe(2);
    await wheel(0, { phase: "cancel" });
    await swipe(2);
    expect(await tops()).toEqual([90, 60]);
  },
  T,
);

test(
  "notches of a wheel glide the box they started over while the inner one passes under the pointer",
  async () => {
    for (let i = 0; i < 6; i++) await wheel(1, { lines: true });
    await Bun.sleep(300);
    const [outer, inner] = (await tops()) as [number, number];
    // The inner box is under the pointer from 20 px on; a line is 33 to 40 px.
    expect(outer).toBeGreaterThanOrEqual(199);
    expect(inner).toBe(0);
    expect(await targets()).toEqual(["row"]);
  },
  T,
);

for (const [kind, step, dy] of [
  ["pixels", {}, 30],
  ["notches", { lines: true }, 1],
] as const) {
  test(
    `the box a gesture of ${kind} started in still cancels and contains it once it left the pointer`,
    async () => {
      const at = { y: 250, ...step };
      const set = async (outer: number) => {
        await app.eval(`(document.getElementById("outer").scrollTop = ${outer}, 0)`);
        await Bun.sleep(60);
      };
      await app.eval(`(() => {
        const inner = document.getElementById("inner");
        inner.scrollTop = 1840;
        inner.style.overscrollBehavior = "contain";
        return 0;
      })()`);
      await Bun.sleep(100);
      try {
        await wheel(dy, at);
        await set(200);
        await wheel(dy, at);
        await Bun.sleep(150);
        expect(await tops()).toEqual([200, 1840]);

        await app.eval(`(() => {
          const inner = document.getElementById("inner");
          inner.style.overscrollBehavior = "";
          globalThis.__cancel = (e) => e.preventDefault();
          inner.addEventListener("wheel", globalThis.__cancel, { passive: false });
          return 0;
        })()`);
        await Bun.sleep(40);
        await wheel(dy, at);
        await wheel(-dy, at);
        await Bun.sleep(150);
        expect(await tops()).toEqual([200, 1840]);
        expect(await targets()).toEqual(["text"]);
      } finally {
        await app.eval(`(() => {
          const inner = document.getElementById("inner");
          inner.style.overscrollBehavior = "";
          inner.removeEventListener("wheel", globalThis.__cancel);
          return 0;
        })()`);
      }
    },
    T,
  );
}

test(
  "a removed scroll box gives the gesture to what is under the pointer",
  async () => {
    await swipe(1);
    await app.eval(`(() => {
      const outer = document.getElementById("outer");
      const next = outer.cloneNode(true);
      outer.remove();
      document.getElementById("root").appendChild(next);
      return 0;
    })()`);
    await Bun.sleep(100);
    await swipe(2);
    expect(await tops()).toEqual([60, 0]);
  },
  T,
);
