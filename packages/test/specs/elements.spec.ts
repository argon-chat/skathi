import { afterAll, describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { changedRegion, EXE_SUFFIX, launch, readPng, REPO, TARGET, WORK_DIR, type SkApp } from "../src/index";

const EXE = join(REPO, "target", TARGET, "debug", "examples", `node_graph${EXE_SUFFIX}`);
const build = spawnSync("cargo", ["build", "-p", "sk-app", "--target", TARGET, "--example", "node_graph"], {
  cwd: REPO,
  encoding: "utf8",
  timeout: 900_000,
  windowsHide: true,
});
if (build.status !== 0) throw new Error(`building the node_graph example failed:\n${build.stderr}`);

const T = 60_000;
const shots = join(WORK_DIR, "elements");

async function until<R>(what: string, probe: () => Promise<R | null | undefined | false>): Promise<R> {
  const deadline = Date.now() + 8000;
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await Bun.sleep(30);
  }
}

describe("a picture beside the same elements of the page", () => {
  let app: SkApp;
  afterAll(() => app.close());

  test(
    "is the same, under and over other elements, clipped, faded and scaled",
    async () => {
      app = await launch({
        app: "packages/test/fixtures/elements/src/main.ts",
        exe: EXE,
        window: [860, 480],
        label: "elements-twins",
        env: { NODE_GRAPH_PROBE: "1" },
      });
      const scale = Number(await app.eval("devicePixelRatio"));
      const box = (selector: string) => app.locator(selector).boundingBox();
      await app.locator(".scaled.page").waitFor();
      await Bun.sleep(200);
      const shot = readPng(await app.screenshot());
      for (const look of ["plain", "inside", "scaled"]) {
        const [program, page] = [await box(`.${look}.program`), await box(`.${look}.page`)];
        const [w, h] = [Math.round(program.w * scale), Math.round(program.h * scale)];
        const at = (b: typeof page, x: number, y: number) =>
          shot.at(Math.round(b.x * scale) + x, Math.round(b.y * scale) + y);
        const colors = new Set<string>();
        const different: string[] = [];
        let apart = 0;
        for (let y = 0; y < h; y++) {
          for (let x = 0; x < w; x++) {
            const [a, b] = [at(program, x, y), at(page, x, y)];
            colors.add(b.join());
            const most = Math.max(...a.map((v, i) => Math.abs(v - b[i]!)));
            apart += most;
            // Gradients are dithered.
            if (most > 8) different.push(`${x},${y}: ${a} / ${b}`);
          }
        }
        expect(colors.size).toBeGreaterThan(100);
        // At a scale the picture keeps its thin lines a pixel wide, and the page blurs them.
        if (look === "scaled") expect(apart / (w * h)).toBeLessThan(2);
        else expect({ look, different: different.slice(0, 5) }).toEqual({ look, different: [] });
      }
    },
    T,
  );

  test(
    "a listed element the program does not register is a plain box, and that is said",
    async () => {
      expect((await app.locator(".ghost").boundingBox()).w).toBe(120);
      expect(await app.tailLogs(50)).toContain("<ghost-box>");
    },
    T,
  );

  test(
    "an element rests while it is hidden, and a panic of its code ends it alone",
    async () => {
      await app.eval(`globalThis.frames = 0; globalThis.seen = [];
        const probe = document.querySelector(".probe");
        probe.addEventListener("frame", () => frames++);
        probe.addEventListener("visible", e => seen.push(e.detail));`);
      const frames = async (ms: number) => {
        await app.eval("globalThis.frames = 0");
        await Bun.sleep(ms);
        return Number(await app.eval("frames"));
      };
      expect(await frames(300)).toBeGreaterThan(3);
      await app.eval("showProbe(false)");
      await Bun.sleep(100);
      expect(await frames(300)).toBe(0);
      await app.eval("showProbe(true)");
      await until("the element to be seen again", async () => (await app.eval("seen.join()")) === "false,true");
      const box = await app.locator(".probe").boundingBox();
      const color = async () => readPng(await app.screenshot()).at(Math.round(box.x + 60), Math.round(box.y + 15));
      expect(await color()).toEqual([255, 51, 102]);
      await app.eval(`globalThis.hits = [];
        document.querySelector(".app").addEventListener("mousedown", e => hits.push(e.target.className));`);
      await app.send("mouse", { x: box.x + 5, y: box.y + 15, kind: "click" });
      expect(await color()).toEqual([255, 51, 102]);
      await app.send("mouse", { x: box.x + 60, y: box.y + 15, kind: "click" });
      expect(await app.eval("hits.join()")).toBe("pair,probe");
      await until("the picture to go", async () => (await color())[0] !== 255);
      expect(await app.tailLogs(50)).toContain("the probe was pressed");
      const node = await app.locator(".plain.program").boundingBox();
      const before = readPng(await app.screenshot());
      await app.send("mouse", { x: node.x + 10, y: node.y + 10, kind: "down" });
      await app.send("mouse", { x: node.x + 40, y: node.y + 10, kind: "move", held: true });
      await app.send("mouse", { x: node.x + 40, y: node.y + 10, kind: "up" });
      await until("the other element to answer", async () => changedRegion(before, readPng(await app.screenshot())));
    },
    T,
  );
});

describe("a picture on a page whose styles change", () => {
  let app: SkApp;
  afterAll(() => app.close());

  /** The program's picture and the page's elements, pixel by pixel. */
  async function twins(kind = ".pane") {
    await Bun.sleep(120);
    const shot = readPng(await app.screenshot());
    const scale = Number(await app.eval("devicePixelRatio"));
    const [program, page] = [
      await app.locator(`${kind}.program`).boundingBox(),
      await app.locator(`${kind}.page`).boundingBox(),
    ];
    const at = (box: typeof page, x: number, y: number) =>
      shot.at(Math.round(box.x * scale) + x, Math.round(box.y * scale) + y);
    const different: string[] = [];
    const colors = new Map<string, number>();
    for (let y = 0; y < Math.round(page.h * scale); y++)
      for (let x = 0; x < Math.round(page.w * scale); x++) {
        const [a, b] = [at(program, x, y), at(page, x, y)];
        colors.set(b.join(), (colors.get(b.join()) ?? 0) + 1);
        if (a.some((v, i) => Math.abs(v - b[i]!) > 8)) different.push(`${x},${y}: ${a} / ${b}`);
      }
    return { different: different.slice(0, 5), colors };
  }

  test(
    "follows its query container",
    async () => {
      app = await launch({
        app: "packages/test/fixtures/elements-styles/src/main.ts",
        exe: EXE,
        window: [700, 400],
        label: "elements-styles",
        env: { NODE_GRAPH_PROBE: "1" },
      });
      await until("the first face", async () =>
        app.eval("[...document.fonts].find(f => f.family === 'Twin').status === 'loaded'"),
      );
      const wide = await twins();
      expect(wide.different).toEqual([]);
      expect(wide.colors.has("128,48,64")).toBe(true);
      await app.eval("widen(false)");
      const narrow = await twins();
      expect(narrow.different).toEqual([]);
      expect(narrow.colors.has("128,48,64")).toBe(false);
    },
    T,
  );

  test(
    "takes a face of its font that comes later, and asks for one only it names",
    async () => {
      expect(await app.eval("[...document.fonts].find(f => f.family === 'Solo').status")).toBe("loaded");
      const before = readPng(await app.screenshot());
      await app.eval(`(async () => {
        const file = await fetch("/src/bold.woff2");
        const bold = new FontFace("Twin", await file.arrayBuffer(), { weight: "700" });
        document.fonts.add(await bold.load());
      })()`);
      await until("the page to use it", async () => changedRegion(before, readPng(await app.screenshot())));
      expect((await twins()).different).toEqual([]);
    },
    T,
  );

  test(
    "is after a change of its contents what a new element paints",
    async () => {
      await app.eval("grow(2)");
      const few = await twins(".tall");
      expect(few.different).toEqual([]);
      await app.eval("grow(6)");
      const more = await twins(".tall");
      expect(more.different).toEqual([]);
      expect(more.colors.get("95,107,128")).toBeGreaterThan(few.colors.get("95,107,128") ?? 0);
      await app.eval("grow(0)");
    },
    T,
  );

  test(
    "goes with its focused element, removed by a timer",
    async () => {
      const box = await app.locator(".focusable").boundingBox();
      const head = async () => readPng(await app.screenshot()).at(Math.round(box.x + 30), Math.round(box.y + 30));
      await app.locator(".focusable").focus();
      await until("the look of the focus", async () => (await head()).join() === "47,98,217");
      await app.eval("removeLater()");
      await until("it to go", async () => (await app.locator(".focusable").count()) === 0);
      await Bun.sleep(100);
      expect(await head()).toEqual([16, 18, 22]);
      await app.expectNoErrors();
    },
    T,
  );
});

test(
  "a Svelte page listens to an element with its own attributes",
  async () => {
    const app = await launch({
      app: "packages/test/fixtures/elements-svelte/src/main.ts",
      exe: EXE,
      window: [500, 400],
      label: "elements-svelte",
    });
    try {
      const { x, y } = await app.locator(".graph").boundingBox();
      await app.send("mouse", { x: x + 100, y: y + 80, kind: "down" });
      await app.send("mouse", { x: x + 130, y: y + 80, kind: "move", held: true });
      await app.send("mouse", { x: x + 130, y: y + 80, kind: "up" });
      await until("the move", async () => (await app.locator(".moved").textContent()) === "30");
      expect(await app.locator(".selected").textContent()).toBe("0");
      await app.expectNoErrors();
    } finally {
      await app.close();
    }
  },
  T,
);

describe("the node graph", () => {
  let app: SkApp;
  let left = 0;
  let top = 0;
  afterAll(() => app.close());

  type Mouse = { x: number; y: number; kind: string; held?: boolean; clicks?: number; shift?: boolean };
  /** At a point of the graph's box. */
  const mouse = (at: Mouse) => app.send("mouse", { ...at, x: at.x + left, y: at.y + top });
  const text = (selector: string) => app.locator(selector).textContent();
  const reads = (selector: string, wanted: string) =>
    until(
      `${selector} to read ${wanted}`,
      async () => (await app.locator(selector).count()) && (await text(selector)).trim() === wanted,
    );
  const heard = () => app.eval("JSON.stringify(globalThis.heard.splice(0))").then((raw) => JSON.parse(String(raw)));
  const shot = async (name: string) => {
    await Bun.sleep(120);
    return readPng(await app.screenshot(join(shots, `node-graph-${name}.png`)));
  };

  test(
    "is drawn at once, and a click selects a node with a typed event",
    async () => {
      app = await launch({ app: "apps/node-graph/src/main.ts", exe: EXE, window: [980, 640], label: "node-graph" });
      const box = await app.locator(".graph").boundingBox();
      [left, top] = [box.x, box.y];
      await app.eval(`globalThis.heard = [];
        const graph = document.querySelector(".graph");
        for (const type of ["select", "move", "view", "pointerdown", "mousedown", "wheel", "keydown", "lostpointercapture"])
          graph.addEventListener(type, e => heard.push([type, e.detail ?? null, e.defaultPrevented]));`);
      await mouse({ x: 100, y: 80, kind: "down" });
      await mouse({ x: 100, y: 80, kind: "up" });
      await reads(".selected", "0");
      const events = (await heard()).map((e: unknown[]) => e[0]);
      expect(events.indexOf("select")).toBeLessThan(events.indexOf("pointerdown"));
      expect(events).not.toContain("move");
    },
    T,
  );

  test(
    "a drag moves a node past the edge, and the wheel and Escape are the program's",
    async () => {
      const before = await shot("before");
      await mouse({ x: 100, y: 80, kind: "down" });
      await mouse({ x: 160, y: 120, kind: "move", held: true });
      const dragged = await shot("dragged");
      expect(changedRegion(before, dragged)).not.toBeNull();
      // Outside the element: the capture holds, and the edge pulls the view along.
      await mouse({ x: -left - 0 + 300, y: -top + 4, kind: "move", held: true });
      await until("the view to scroll by itself", async () =>
        (await heard()).some((e: [string, { y: number }]) => e[0] === "view" && e[1].y > 24),
      );
      await mouse({ x: 160, y: 120, kind: "move", held: true });
      await mouse({ x: 160, y: 120, kind: "up" });
      const [, moved] = (await heard()).find((e: unknown[]) => e[0] === "move");
      expect(moved).toMatchObject({ ids: [0], cancelled: false });
      expect(moved.dy).toBeLessThan(40);

      await mouse({ x: 160, y: 120, kind: "down" });
      await mouse({ x: 200, y: 160, kind: "move", held: true });
      await app.press("escape");
      await reads(".moved", "gave up 40, 40");
      await mouse({ x: 200, y: 160, kind: "up" });
    },
    T,
  );

  test(
    "wheel, pinch and double click change the view, each at its place",
    async () => {
      await heard();
      await app.send("wheel", { x: left + 300, y: top + 200, dy: 100, ctrl: true });
      type View = { scale: number; x: number; y: number };
      const view = async () => (await heard()).findLast((e: unknown[]) => e[0] === "view")?.[1] as View | undefined;
      const zoomed = await until("the zoom", view);
      expect(zoomed.scale).toBeCloseTo(Math.exp(-0.2), 3);
      await app.send("pinch", { x: left + 300, y: top + 200, scale: 2 });
      const pinched = await until("the pinch", view);
      expect(pinched.scale).toBeCloseTo(zoomed.scale * 2, 3);
      // The point between the fingers stays where it is.
      const under = (v: View) => (300 - v.x) / v.scale;
      expect(under(pinched)).toBeCloseTo(under(zoomed), 1);
      await app.send("wheel", { x: left + 300, y: top + 200, dy: 3000 });
      expect((await until("the pan", view)).y).toBeCloseTo(pinched.y - 3000, 0);
      await mouse({ x: 400, y: 300, kind: "click" });
      await mouse({ x: 400, y: 300, kind: "click", clicks: 2 });
      expect((await until("the whole graph", view)).scale).toBeLessThan(1);
    },
    T,
  );

  test(
    "an attribute, the theme and a box over it are shown without anything asked",
    async () => {
      const dark = await shot("dark");
      await app.locator("button.theme").click();
      const light = await shot("light");
      expect(changedRegion(dark, light, 12, { x: left, y: top, w: 700, h: 500 })?.w).toBe(700);
      // A locked node is selected and stays where it is.
      await app.locator("button.lock").click();
      await reads("button.lock", "Unlock");
      await heard();
      await mouse({ x: 5, y: 5, kind: "click" });
      await mouse({ x: 5, y: 5, kind: "click", clicks: 2 });
      await reads(".selected", "nothing");
      const still = await shot("locked");
      const [, node] = (await heard()).findLast((e: unknown[]) => e[0] === "view");
      const over = { x: node.x + 300 * node.scale, y: node.y + 60 * node.scale };
      await heard();
      await mouse({ ...over, kind: "down" });
      await mouse({ x: over.x + 50, y: over.y + 50, kind: "move", held: true });
      await mouse({ x: over.x + 50, y: over.y + 50, kind: "up" });
      await reads(".selected", "1");
      expect((await heard()).map((e: unknown[]) => e[0])).not.toContain("move");
      await mouse({ x: 5, y: 5, kind: "click" });
      await reads(".selected", "nothing");
      const graph = { x: left, y: top, w: 700, h: 500 };
      expect(changedRegion(still, await shot("still"), 12, graph)).toBeNull();
    },
    T,
  );

  test(
    "goes to a window of its own and back with what it holds",
    async () => {
      await app.locator("button.pop").click();
      const popped = await until("the window", async () => {
        const all = JSON.parse(String(await app.eval("__sk_window_popouts()"))) as { windowId: number }[];
        return all[0];
      });
      const path = join(shots, "node-graph-popout.png");
      await until("the picture in it", async () => {
        await app.send("screenshot", { path, window: popped.windowId });
        const image = readPng(path);
        const seen = new Set<string>();
        for (let x = 0; x < image.width; x += 3)
          for (let y = 0; y < image.height; y += 3) seen.add(image.at(x, y).join());
        return seen.size > 40;
      });
      await heard();
      await app.send("wheel", { x: 200, y: 200, dy: 100, window: popped.windowId });
      await until("its wheel", async () => (await heard()).some((e: unknown[]) => e[0] === "view"));
      await app.locator("button.pop").click();
      await until("it to come back", async () => {
        const image = await shot("back");
        const seen = new Set<string>();
        for (let x = 0; x < 600; x += 3) for (let y = 0; y < 400; y += 3) seen.add(image.at(left + x, top + y).join());
        return seen.size > 40;
      });
      await app.expectNoErrors();
    },
    T,
  );
});
