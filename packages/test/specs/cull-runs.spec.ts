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

test.each(["culled", "replayed from the cache"])(
  "a box on the baseline of one that is %s stays",
  async (how) => {
    const app = await launch({
      app: "packages/test/fixtures/inline-layout/src/main.ts",
      window: [480, 600],
      label: "cull-baseline",
      env: { [how === "culled" ? "SK_NO_CACHE" : "SK_NO_CULL"]: "1" },
    });
    try {
      await app.eval(`(() => {
      const el = (tag, css, ...content) => {
        const e = document.createElement(tag);
        e.style.cssText = css;
        e.append(...content);
        return e;
      };
      const items = (n) => Array.from({ length: n }, (_, i) => el("div", "padding:" + (i % 3) * 6 + "px 9px", "item " + i));
      const line = (...content) => el("p", "", "one ", ...content, " two");
      globalThis.read = el("p", "", "read me");
      globalThis.list = el("div", "display:flex;flex-direction:column;align-items:baseline;height:80px;width:200px;overflow-y:scroll", ...items(600));
      document.getElementById("root").replaceChildren(
        read,
        el("div", "display:flex;align-items:baseline", el("div", "", "list"), list),
        el("div", "display:flex;flex-wrap:wrap;align-items:baseline", ...items(90)),
        line(el("span", "display:inline-flex;gap:5px", el("b", "", "a"), el("i", "", "b"))),
        line(el("span", "display:inline-grid", el("b", "", "a"), el("i", "", "b"))),
        line(el("span", "display:inline-block", el("div", "display:flex", el("div", "padding:6px", "a"), "b"))),
        line(el("span", "display:inline-flex", el("img", "width:9px;height:9px"), el("div", "display:grid", el("b", "", "a")))),
      );
    })()`);
      const boxes = (): Promise<string[]> =>
        app.eval(`[...document.querySelectorAll("#root *")].map((e) => {
        const { x, y, width, height } = e.getBoundingClientRect();
        return [e.textContent.slice(0, 12), x, y, width, height].join(" ");
      })`);
      // Four glyphs of the 10px web font are 40px wide; the fallback before it is not.
      for (const until = Date.now() + 10_000; Date.now() < until; await Bun.sleep(50))
        if ((await boxes()).some((box) => /^list 0 \S+ 40 /.test(box))) break;
      await Bun.sleep(400);
      // The first frame of a page has nothing to put in place of a box.
      const before = await boxes();
      for (const change of [
        `(() => { const r = document.createRange(); r.selectNodeContents(read); return r.getClientRects().length; })()`,
        `(getSelection().selectAllChildren(read), 0)`,
        `(read.style.color = "red", 0)`,
      ]) {
        await app.eval(change);
        await Bun.sleep(150);
        expect(await boxes(), change).toEqual(before);
      }

      if (how !== "culled") return;
      // The rows of a list still are, though the line it is in stands on the first one.
      await app.send("trace", { op: "start" });
      await app.eval(`(document.documentElement.style.color = "blue", 0)`);
      await Bun.sleep(300);
      const { frames }: { frames: { build?: { elements: number }; restyle?: { nodes: number } }[] } = await app.send(
        "trace",
        { op: "stop", frames: true },
      );
      const built = frames.find((frame) => (frame.restyle?.nodes ?? 0) > 500)?.build?.elements;
      expect(built).toBeDefined();
      expect(built!).toBeLessThan(700);
      await app.expectNoErrors();
    } finally {
      await app.close();
    }
  },
  60000,
);
