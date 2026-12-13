// Touch, as a platform reports a finger (devtools `touch` dispatches gpui's TouchEvent): each contact is a pointer of
// its own, captured where it went down; the first of a sequence is primary and alone gets the mouse events and click.

import { afterAll, describe, expect, test } from "bun:test";
import { launch, type SkApp, MACOS } from "../src/index";

let app: SkApp;
if (!MACOS) {
  app = await launch({
    app: "packages/test/fixtures/touch/src/main.ts",
    window: [420, 520],
    label: "touch",
  });
  afterAll(() => app.close());
}

const T = 30_000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function touch(kind: string, id: number, x: number, y: number, extra: Record<string, unknown> = {}) {
  await app.send("touch", { x, y, kind, id, ...extra });
  // A second contact's moves are delivered once a frame.
  await sleep(80);
}

/** The log with pointer ids named by first appearance (A, B, ...): the host numbers contacts as it likes. */
async function log(): Promise<string[]> {
  const raw = JSON.parse(String(await app.eval("JSON.stringify(__SK_TEST_TOUCH__.log.splice(0))"))) as string[];
  const names = new Map<string, string>();
  return raw.map((line) =>
    line.replace(/(:|@\w+:)(\d+)(?=:|$)/g, (_, pre: string, id: string) => {
      if (!names.has(id)) names.set(id, String.fromCharCode(65 + names.size));
      return `${pre}${names.get(id)}`;
    }),
  );
}

async function set(key: "prevent" | "documentPrevents", value: string | boolean | null) {
  await app.eval(`__SK_TEST_TOUCH__.${key} = ${JSON.stringify(value)}`);
}

const tapPresses = (lines: string[]) => lines.filter((l) => /^(mousemove|mousedown|mouseup|click)@/.test(l));
const TAP_MOUSE = ["mouseover@left", "mousemove@left", "mousedown@left", "mouseup@left", "click@left"];

describe("touch input", () => {
  test.skipIf(MACOS)(
    "two fingers: own ids, implicit capture, TouchEvents at their own targets, no tap",
    async () => {
      await log();
      await touch("start", 1, 60, 60, { pressure: 0.4, width: 20, height: 24 });
      await touch("start", 2, 300, 60);
      await touch("move", 2, 100, 80);
      await touch("end", 2, 100, 80);
      await touch("end", 1, 60, 60);
      expect(await log()).toEqual([
        "pointerover@left:A",
        "pointerdown@left:touch:A:primary:b1:p0.40:20x24",
        "got@left:A",
        "touchstart@left:c:touches:A:target:A:changed:A:f0.40:r10x12",
        "pointerover@right:B",
        "pointerdown@right:touch:B:other:b1:p0.50:1x1",
        "got@right:B",
        "touchstart@right:c:touches:A:B:target:B:changed:B:f0.00:r0x0",
        "pointermove@right:touch:B:other:b1:p0.50:1x1",
        "touchmove@right:c:touches:A:B:target:B:changed:B:f0.00:r0x0",
        "pointerup@right:touch:B:other:b0:p0.00:1x1",
        "lost@right:B",
        "pointerout@right:B",
        "pointerleave@right:B",
        "touchend@right:c:touches:A:target:changed:B:f0.00:r0x0",
        "pointerup@left:touch:A:primary:b0:p0.00:20x24",
        "lost@left:A",
        "pointerout@left:A",
        "pointerleave@left:A",
        "touchend@left:c:touches:target:changed:A:f0.40:r10x12",
      ]);
    },
    T,
  );

  test.skipIf(MACOS)(
    "a tap: pointer events, then touchend, then the compatibility mouse events and click",
    async () => {
      await sleep(800);
      await log();
      await touch("start", 1, 60, 60);
      await touch("end", 1, 60, 60);
      expect(await log()).toEqual([
        "pointerover@left:A",
        "pointerdown@left:touch:A:primary:b1:p0.50:1x1",
        "got@left:A",
        "touchstart@left:c:touches:A:target:A:changed:A:f0.00:r0x0",
        "pointerup@left:touch:A:primary:b0:p0.00:1x1",
        "lost@left:A",
        "pointerout@left:A",
        "pointerleave@left:A",
        "touchend@left:c:touches:target:changed:A:f0.00:r0x0",
        ...TAP_MOUSE,
      ]);
    },
    T,
  );

  test.skipIf(MACOS)(
    "a cancelled touchstart or touchend stops the tap's mouse events and click; a passive listener cannot",
    async () => {
      for (const prevent of ["touchstart", "touchend"]) {
        await set("prevent", prevent);
        await sleep(800);
        await log();
        await touch("start", 1, 60, 60);
        await touch("end", 1, 60, 60);
        expect(tapPresses(await log())).toEqual([]);
      }
      await set("prevent", null);
      await set("documentPrevents", true);
      await sleep(800);
      await log();
      await touch("start", 1, 60, 60);
      await touch("end", 1, 60, 60);
      await set("documentPrevents", false);
      expect(tapPresses(await log())).toEqual(TAP_MOUSE.slice(1));
    },
    T,
  );

  test.skipIf(MACOS)(
    "a finger that wanders past the slop is no tap",
    async () => {
      await sleep(800);
      await log();
      await touch("start", 1, 60, 60);
      await touch("move", 1, 60, 120);
      await touch("end", 1, 60, 120);
      const seen = await log();
      expect(seen).toContain("touchmove@left:c:touches:A:target:A:changed:A:f0.00:r0x0");
      expect(tapPresses(seen)).toEqual([]);
    },
    T,
  );

  test.skipIf(MACOS)(
    "ten fingers at once: ten touches, each in its own changedTouches",
    async () => {
      await log();
      for (let i = 0; i < 10; i++) await touch("start", 10 + i, i % 2 ? 300 : 60, 40 + i * 15);
      for (let i = 0; i < 10; i++) await touch("end", 10 + i, i % 2 ? 300 : 60, 40 + i * 15);
      const seen = await log();
      const count = (l: string, list: string) =>
        (
          l
            .split(`:${list}`)[1]!
            .split(/:[a-z]/)[0]!
            .match(/:[A-Z]/g) ?? []
        ).length;
      const starts = seen.filter((l) => l.startsWith("touchstart"));
      const ends = seen.filter((l) => l.startsWith("touchend"));
      expect(starts.map((l) => count(l, "touches"))).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
      expect(ends.map((l) => count(l, "touches"))).toEqual([9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
      expect([...starts, ...ends].map((l) => count(l, "changed"))).toEqual(Array(20).fill(1));
    },
    T,
  );

  test.skipIf(MACOS)(
    "a cancelled contact gets pointercancel, loses its capture and hears touchcancel",
    async () => {
      await log();
      await touch("start", 1, 300, 60);
      await touch("start", 2, 60, 60);
      await touch("cancel", 2, 60, 60);
      await touch("cancel", 1, 300, 60);
      const seen = (await log()).filter((l) => /^(pointercancel|lost|touchcancel)/.test(l));
      expect(seen).toEqual([
        "pointercancel@left:B",
        "lost@left:B",
        "touchcancel@left:n:touches:A:target:changed:B:f0.00:r0x0",
        "pointercancel@right:A",
        "lost@right:A",
        "touchcancel@right:n:touches:target:changed:A:f0.00:r0x0",
      ]);
    },
    T,
  );
});

const scrollTop = async (id: string) =>
  Number(await app.eval(`document.getElementById(${JSON.stringify(id)}).scrollTop`));
const resetScroll = async () => {
  await app.eval(`for (const id of ["list", "snap"]) document.getElementById(id).scrollTop = 0`);
  await sleep(100);
};

describe("touch gestures", () => {
  test.skipIf(MACOS)(
    "a pan scrolls the list with the finger, cancels the pointer, leaves later touchmoves uncancelable, no click",
    async () => {
      await resetScroll();
      await sleep(800);
      await log();
      await touch("start", 1, 100, 300);
      await touch("move", 1, 100, 270);
      await touch("move", 1, 100, 230);
      await touch("move", 1, 100, 220);
      // Past the gap the release looks for, so nothing flings.
      await sleep(100);
      await touch("end", 1, 100, 220);
      expect(await scrollTop("list")).toBe(50);
      const seen = await log();
      expect(seen.filter((l) => /^(pointercancel|touchmove|touchend)/.test(l))).toEqual([
        "touchmove@list:c:touches:A:target:A:changed:A:f0.00:r0x0",
        "pointercancel@list:A",
        "touchmove@list:n:touches:A:target:A:changed:A:f0.00:r0x0",
        "touchmove@list:n:touches:A:target:A:changed:A:f0.00:r0x0",
        "touchend@list:n:touches:target:changed:A:f0.00:r0x0",
      ]);
      expect(tapPresses(seen)).toEqual([]);
    },
    T,
  );

  test.skipIf(MACOS)(
    "a cancelled touchmove keeps the list still and the pointer alive",
    async () => {
      await resetScroll();
      await set("prevent", "touchmove");
      await log();
      await touch("start", 1, 100, 300);
      await touch("move", 1, 100, 260);
      await touch("move", 1, 100, 220);
      await touch("end", 1, 100, 220);
      await set("prevent", null);
      expect(await scrollTop("list")).toBe(0);
      const seen = await log();
      expect(seen.some((l) => l.startsWith("pointercancel"))).toBe(false);
      expect(seen).toContain("pointerup@list:touch:A:primary:b0:p0.00:1x1");
    },
    T,
  );

  test.skipIf(MACOS)(
    "touch-action: none gets no pan and no pointercancel",
    async () => {
      await log();
      await touch("start", 1, 60, 60);
      await touch("move", 1, 60, 120);
      await touch("move", 1, 60, 160);
      await touch("end", 1, 60, 160);
      const seen = await log();
      expect(seen.some((l) => l.startsWith("pointercancel"))).toBe(false);
      expect(seen.filter((l) => l.startsWith("pointermove@left")).length).toBe(2);
    },
    T,
  );

  test.skipIf(MACOS)(
    "a fast swipe flings past the finger's travel, and a touch stops the fling",
    async () => {
      await resetScroll();
      await log();
      // A finger moving 10 px every 8 ms on its own clock, however long each command takes to arrive.
      let time = 0;
      await app.send("touch", { x: 100, y: 310, kind: "start", id: 1, time });
      for (let y = 300; y >= 250; y -= 10) {
        time += 8;
        await app.send("touch", { x: 100, y, kind: "move", id: 1, time });
      }
      await app.send("touch", { x: 100, y: 250, kind: "end", id: 1, time: time + 8 });
      const lifted = await scrollTop("list");
      await sleep(60);
      await touch("start", 2, 100, 280);
      const caught = await scrollTop("list");
      await sleep(300);
      expect(await scrollTop("list")).toBe(caught);
      await touch("end", 2, 100, 280);
      expect(caught).toBeGreaterThan(lifted);
      expect(tapPresses(await log())).toEqual([]);
    },
    T,
  );

  test.skipIf(MACOS)(
    "a pan of a mandatory snap container lands on a snap position",
    async () => {
      await resetScroll();
      await touch("start", 1, 300, 300);
      await touch("move", 1, 300, 270);
      await touch("move", 1, 300, 220);
      await sleep(100);
      await touch("end", 1, 300, 220);
      await sleep(700);
      expect(await scrollTop("snap")).toBe(80);
    },
    T,
  );

  test.skipIf(MACOS)(
    "a long press fires contextmenu and no click; moving first or a second finger stops it",
    async () => {
      await log();
      await touch("start", 1, 100, 380);
      await sleep(700);
      await touch("end", 1, 100, 380);
      let seen = await log();
      expect(seen).toContain("contextmenu@menu:b2");
      expect(tapPresses(seen)).toEqual([]);

      await sleep(800);
      await touch("start", 1, 100, 380);
      await touch("move", 1, 140, 380);
      await sleep(700);
      await touch("end", 1, 140, 380);
      expect((await log()).some((l) => l.startsWith("contextmenu"))).toBe(false);

      await sleep(800);
      await touch("start", 1, 60, 380);
      await touch("start", 2, 150, 380);
      await sleep(700);
      await touch("end", 2, 150, 380);
      await touch("end", 1, 60, 380);
      expect((await log()).some((l) => l.startsWith("contextmenu"))).toBe(false);
    },
    T,
  );

  test.skipIf(MACOS)(
    "two fingers spreading pinch as the trackpad does, unless touch-action leaves out pinch-zoom",
    async () => {
      await log();
      await touch("start", 1, 280, 380);
      await touch("start", 2, 320, 380);
      await touch("move", 2, 380, 380);
      await touch("end", 2, 380, 380);
      await touch("end", 1, 280, 380);
      const seen = (await log()).filter((l) => /^(gesture|wheel|pointercancel)/.test(l));
      expect(seen.slice(0, 3)).toEqual(["pointercancel@zoom:A", "pointercancel@zoom:B", "gesturestart@zoom:one"]);
      expect(seen).toContain("gesturechange@zoom:out");
      expect(seen).toContain("wheel@zoom:ctrl:-1");
      expect(seen.at(-1)).toBe("gestureend@zoom:out");

      await touch("start", 1, 280, 470);
      await touch("start", 2, 320, 470);
      await touch("move", 2, 380, 470);
      await touch("end", 2, 380, 470);
      await touch("end", 1, 280, 470);
      expect((await log()).filter((l) => /^(gesture|wheel)/.test(l))).toEqual([]);
    },
    T,
  );

  test.skipIf(MACOS)(
    "a two-finger pinchResize keeps a stationary finger fixed on screen",
    async () => {
      const read = async (): Promise<{ x: number; y: number; width: number }> =>
        JSON.parse(
          await app.eval(`(() => {
          __SK_WINDOW__.refresh();
          const w = __SK_WINDOW__.appWindow;
          const {x,y} = w.getBounds();
          return JSON.stringify({x,y,width:w.chrome.client.width});
        })()`),
        );
      const waitWidth = async (target: number) => {
        const deadline = Date.now() + 5000;
        let r = await read();
        while (Math.abs(r.width - target) > 1 && Date.now() < deadline) {
          await sleep(30);
          r = await read();
        }
        expect(Math.abs(r.width - target)).toBeLessThanOrEqual(1);
        return r;
      };
      await log();
      const start = await read();
      await app.eval("__SK_WINDOW__.appWindow.pinchResize = {}");
      try {
        await touch("start", 1, 240, 380);
        await touch("start", 2, 360, 380);
        await touch("move", 2, 336, 380);
        const next = await waitWidth(start.width * 0.8);
        await touch("move", 2, 360 + start.x - next.x, 380 + start.y - next.y);
        await waitWidth(start.width);
        await touch("end", 2, 360, 380);
        await touch("end", 1, 240, 380);
        expect((await log()).some((line) => line.startsWith("wheel@"))).toBe(false);
      } finally {
        await app.eval("__SK_WINDOW__.appWindow.pinchResize = null");
      }
    },
    T,
  );
});
