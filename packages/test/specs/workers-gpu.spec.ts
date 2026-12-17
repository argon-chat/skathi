import { afterAll, expect } from "bun:test";
import { launch, type SkApp } from "../src/index";
import { requires, webgpu } from "./_capabilities";

const test = requires(await webgpu());
const T = 60_000;

const apps: SkApp[] = [];
afterAll(async () => {
  for (const app of apps) await app.close();
});

test(
  "a worker runs an imported .slang compute shader on its own device and transfers the values to the page",
  async () => {
    const app = await launch({
      app: "packages/test/fixtures/workers-gpu/src/main.ts",
      window: [360, 200],
      label: "workers-gpu",
    });
    apps.push(app);
    let raw = "";
    for (const until = Date.now() + 30_000; !raw && Date.now() < until; await Bun.sleep(50)) {
      raw = String(
        await app.eval(
          "(() => { const f = globalThis.__SK_TEST_WORKERS_GPU__; " +
            "return f && (f.result || f.error) ? JSON.stringify({ result: f.result, error: f.error }) : ''; })()",
        ),
      );
    }
    expect(raw).not.toBe("");
    expect(JSON.parse(raw)).toEqual({
      result: {
        values: Array.from({ length: 12 }, (_, i) => i * 3 + 1),
        workgroup: 4,
        validation: null,
      },
      error: null,
    });
  },
  T,
);
