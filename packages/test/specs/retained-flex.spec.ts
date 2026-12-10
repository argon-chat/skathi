import { afterAll, describe, expect, test } from "bun:test";
import { launch, type SkApp } from "../src/index";

// A cache boundary pins its subtree to the box it last measured. That box must stand in for the
// subtree's size without changing how the subtree's own children are laid out: a flex column whose
// height is its content gives `flex: 1` items their own heights, and inside a pinned (definite)
// height the same items would split it evenly.
const T = 60_000;
const APP = "packages/test/fixtures/retained-flex/src/main.ts";

const cached = await launch({ app: APP, window: [480, 360], label: "retained-flex-on" });
const plain = await launch({
  app: APP,
  window: [480, 360],
  label: "retained-flex-off",
  env: { SK_NO_CACHE: "1" },
});
afterAll(() => Promise.all([cached.close(), plain.close()]));

const settle = (ms = 600) => new Promise((r) => setTimeout(r, ms));

const heights = (app: SkApp) =>
  app.eval(
    `Array.from(document.querySelectorAll(".opt"), (el) => Math.round(el.getBoundingClientRect().height))`,
  ) as Promise<number[]>;

describe("retained-render cache over a content-sized flex column", () => {
  test(
    "`flex: 1` items keep their own heights with the cache on and off",
    async () => {
      await settle();
      const reference = await heights(plain);
      // One line at its min-height, the rest wrapped: the case the pinned box got wrong.
      expect(reference[0]).toBe(30);
      expect(reference.slice(1).every((h) => h > 30)).toBe(true);
      // Sampled across frames: the boundary forms once the box measured the same twice, then replays.
      for (let i = 0; i < 5; i++) {
        expect(await heights(cached)).toEqual(reference);
        await settle(200);
      }
    },
    T,
  );

  test(
    "neither instance logs an error or a new advisory",
    async () => {
      await cached.expectNoErrors();
      await plain.expectNoErrors();
    },
    T,
  );
});
