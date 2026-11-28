// Touch, as a platform reports a finger (devtools `touch` dispatches gpui's TouchEvent): each contact is a pointer of
// its own, captured where it went down; the first of a sequence is primary and alone gets the mouse events and click.

import { afterAll, describe, expect, test } from "bun:test";
import { launch, MACOS } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/touch/src/main.ts",
  window: [420, 320],
  label: "touch",
});
afterAll(async () => {
  await app.close();
});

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

const mouseOrClick = (lines: string[]) => lines.filter((l) => /^(mouse|click)/.test(l));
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
        expect(mouseOrClick(await log())).toEqual([]);
      }
      await set("prevent", null);
      await set("documentPrevents", true);
      await sleep(800);
      await log();
      await touch("start", 1, 60, 60);
      await touch("end", 1, 60, 60);
      await set("documentPrevents", false);
      expect(mouseOrClick(await log())).toEqual(TAP_MOUSE.filter((l) => l !== "mouseover@left"));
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
      expect(mouseOrClick(seen)).toEqual([]);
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
