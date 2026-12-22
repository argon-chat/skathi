// What a frame loop leaves behind: young collections must be enough to keep its heap flat.
import { afterAll, expect, test } from "bun:test";
import { launch } from "../src/index";

const app = await launch({ app: "packages/test/fixtures/events/src/main.ts", window: [320, 200], label: "frames" });
afterAll(() => app.close());

test.each(["requestAnimationFrame", "setTimeout"])(
  "a %s loop leaves nothing behind that young collections keep",
  async (schedule) => {
    const steps = 600;
    await app.eval(`globalThis.kept = null; (async () => {
        const { gc } = __sk_std;
        const run = (steps) => new Promise((resolve) => {
          const step = () => {
            // Rare, because each one also makes old whatever the step in progress is using.
            if (steps % 200 === 0) gc.collect({ mode: "young" });
            if (--steps) ${schedule}(step);
            else resolve();
          };
          ${schedule}(step);
        });
        await run(50);
        gc.collect();
        const { objects } = gc.stats();
        await run(${steps});
        gc.collect({ mode: "young" });
        globalThis.kept = gc.stats().objects - objects;
      })(); 0`);
    let kept: unknown = null;
    while (kept === null) {
      await Bun.sleep(50);
      kept = await app.eval("kept");
    }
    expect(kept).toBeLessThan(steps / 5);
  },
  40_000,
);
