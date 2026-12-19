import { expect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS, type SkApp } from "../src/index";

test("offscreen runs retain their geometry and stay culled through a root color change", async () => {
  const apps: SkApp[] = [];
  try {
    for (const cull of [true, false]) {
      const app = await launch({
        app: "listperf",
        window: [720, 480],
        env: { SK_SCENARIO: "320", SK_NO_CACHE: "1", SK_NO_CULL: cull ? "0" : "1" },
      });
      apps.push(app);
      await app.eval("document.querySelector('#list').style.scrollbarWidth = 'none'");
    }
    const snapshot = async (app: SkApp, top: number) => {
      await app.eval("document.querySelector('#list').scrollTop = " + top);
      await Bun.sleep(200);
      const rects: string = await app.eval(`JSON.stringify([document.querySelector("#list").scrollHeight,
        ...[0, 7, 77, 120, 302, 319].flatMap(i => {
          const row = document.querySelector('[data-row="' + i + '"]');
          return [row, row.querySelector(".label")].map(e => {
            const { x, y, width, height } = e.getBoundingClientRect();
            return [x, y, width, height];
          });
        })])`);
      const pixels = SCREENSHOTS ? readPng(await app.screenshot()).data : new Uint8Array();
      return { rects, pixels };
    };
    for (const top of [80, 320, 2540, 4800, 0]) {
      const [a, b] = await Promise.all(apps.map((app) => snapshot(app, top)));
      expect(a!.rects).toEqual(b!.rects);
      expect(Buffer.compare(a!.pixels, b!.pixels)).toBe(0);
    }
    for (const app of apps) {
      await app.send("trace", { op: "start" });
      await app.eval("document.documentElement.style.color = 'red'");
      await Bun.sleep(300);
      const report: { frames: { build?: { elements: number }; restyle?: { nodes: number } }[] } = await app.send(
        "trace",
        { op: "stop", frames: true },
      );
      const built = report.frames.find((f) => (f.restyle?.nodes ?? 0) > 1000)?.build?.elements;
      expect(built).toBeDefined();
      if (app === apps[0]) expect(built!).toBeLessThan(500);
      else expect(built!).toBeGreaterThan(1500);
      await app.expectNoErrors();
    }
  } finally {
    await Promise.all(apps.map((app) => app.close()));
  }
}, 60000);
