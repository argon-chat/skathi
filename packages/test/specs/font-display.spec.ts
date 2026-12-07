// `font-display: block` on a face the app carries: it is loaded with its stylesheet, so the first
// layout already draws it; a `swap` face still loads when text asks and swaps in after.

import { afterAll, describe, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/font-display/src/main.ts",
  window: [480, 160],
  label: "font-display",
});
afterAll(() => app.close());

const T = 30_000;
const PIXEL = 128;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const width = async (sel: string) => (await app.query(sel)).nodes[0]?.bounds?.w ?? -1;

describe("font-display", () => {
  test(
    "a blocking face the app carries is loaded with its sheet and drawn from the first layout",
    async () => {
      const boot = JSON.parse(String(await app.eval("JSON.stringify(__SK_TEST_FONT_DISPLAY__.boot)")));
      expect(boot.block).toBe("loaded");
      expect(boot.blockWidth).toBe(PIXEL);
      expect(boot.swap).toBe("unloaded");
      expect(boot.swapWidth).not.toBe(PIXEL);
    },
    T,
  );

  test(
    "a swap face loads when text asks and swaps in",
    async () => {
      const deadline = Date.now() + 10_000;
      let w = await width("#swap");
      while (w !== PIXEL && Date.now() < deadline) {
        await sleep(50);
        w = await width("#swap");
      }
      expect(w).toBe(PIXEL);
      expect(await width("#block")).toBe(PIXEL);
    },
    T,
  );
});
