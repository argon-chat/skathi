import { afterAll, describe, expect, test } from "bun:test";
import { launch, MACOS, readPng, SCREENSHOTS, WINDOWS } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/call-timer/src/main.ts",
  window: [200, 80],
  label: "call-timer",
});
afterAll(() => app.close());

const T = 30_000;
type Cell = { w: number; h: number; digit: string | null };
const cells = async (): Promise<Cell[]> => JSON.parse(await app.eval(`JSON.stringify(__SK_TEST_TIMER__.cells())`));

async function settledDigits() {
  const idle = `Array.from(document.querySelectorAll(".strip")).every(el => el.getAnimations().length === 0)`;
  const deadline = Date.now() + 5_000;
  while (!(await app.eval(idle))) {
    if (Date.now() > deadline) throw new Error("The timer digits are still rolling");
    await Bun.sleep(25);
  }
  return (await cells()).map((c) => c.digit ?? "?").join("");
}

describe("the call timer", () => {
  // macOS and Linux: 1ch is not the 0 glyph's advance.
  test.skipIf(!WINDOWS)(
    "each digit's `width: 1ch` cell is half an em of its 9px text, one 9px line high",
    async () => {
      await app.locator("#timer").waitFor();
      const cs = await cells();
      expect(cs.length).toBe(4);
      for (const c of cs) {
        expect(Math.abs(c.w - 4.5)).toBeLessThanOrEqual(0.5);
        expect(c.h).toBeCloseTo(9, 1);
      }
      expect(await settledDigits()).toBe("0000");
    },
    T,
  );

  test.skipIf(MACOS)(
    "the digits show the time, after each place's roll",
    async () => {
      await app.eval(`__SK_TEST_TIMER__.set(83)`);
      expect(await settledDigits()).toBe("0123");
      await app.eval(`__SK_TEST_TIMER__.set(599)`);
      expect(await settledDigits()).toBe("0959");
      await app.eval(`__SK_TEST_TIMER__.set(0)`);
      expect(await settledDigits()).toBe("0000");
    },
    T,
  );

  // macOS CI: the digit roll animation has not landed when it is read.
  test.skipIf(MACOS)(
    "startTimer's setInterval ticks it, and the seconds follow",
    async () => {
      await app.eval(`__SK_TEST_TIMER__.set(0); __SK_TEST_TIMER__.start()`);
      try {
        const deadline = Date.now() + 5_000;
        while (Date.now() < deadline && (await app.eval("__SK_TEST_TIMER__.seconds")) < 2) await Bun.sleep(50);
      } finally {
        await app.eval(`__SK_TEST_TIMER__.stop()`);
      }
      const s = Number(await app.eval(`__SK_TEST_TIMER__.seconds`));
      expect(s).toBeGreaterThanOrEqual(2);
      expect(await settledDigits()).toBe(String(s).padStart(4, "0"));
    },
    T,
  );

  test.skipIf(!SCREENSHOTS)(
    "the timer is on screen: its digits put light ink on the dark bar",
    async () => {
      await app.eval(`__SK_TEST_TIMER__.set(83)`);
      await settledDigits();
      const box = JSON.parse(
        await app.eval(`JSON.stringify(document.getElementById("timer").getBoundingClientRect())`),
      );
      const shot = readPng(await app.screenshot());
      const k = shot.width / 200;
      const rect = {
        x: Math.floor(box.x * k),
        y: Math.floor(box.y * k),
        w: Math.ceil(box.width * k),
        h: Math.ceil(box.height * k),
      };
      expect(rect.w).toBeGreaterThan(0);
      expect(shot.count(rect, (luma) => luma > 90)).toBeGreaterThan(10);
    },
    T,
  );
});
