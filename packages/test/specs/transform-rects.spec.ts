import { afterAll, describe, expect as bunExpect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/transform-rects/src/main.ts",
  window: [720, 520],
  label: "transform-rects",
});
afterAll(() => app.close());

const T = 30_000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
type Rgb = [number, number, number];
type Rect = [number, number, number, number];

async function until<V>(read: () => Promise<V>, ok: (v: V) => boolean, ms = 5_000): Promise<V> {
  const deadline = Date.now() + ms;
  let v = await read();
  while (!ok(v) && Date.now() < deadline) {
    await sleep(50);
    v = await read();
  }
  return v;
}

const js = <V>(src: string) => app.eval(src) as Promise<V>;
const state = <V>(path: string) =>
  js<V>(`JSON.parse(JSON.stringify(globalThis.__SK_TEST_TRANSFORM__.${path} ?? null))`);
const bcr = (id: string) =>
  js<Rect>(
    `(() => { const r = document.getElementById(${JSON.stringify(id)}).getBoundingClientRect(); return [r.left, r.top, r.width, r.height].map((v) => Math.round(v * 10) / 10); })()`,
  );
const layout = (id: string) =>
  js<number[]>(
    `(() => { const e = document.getElementById(${JSON.stringify(id)}); return [e.offsetLeft, e.offsetTop, e.offsetWidth, e.offsetHeight, e.clientWidth, e.clientHeight]; })()`,
  );

const shoot = async () => {
  const shot = readPng(await app.screenshot());
  const k = shot.width / 720;
  return (x: number, y: number): Rgb => shot.at(Math.floor((x + 0.5) * k), Math.floor((y + 0.5) * k));
};
const red = ([r, g, b]: Rgb) => r > 200 && g < 60 && b < 60;
const lime = ([r, g, b]: Rgb) => g > 200 && r < 60 && b < 60;

describe("a popper moved by `translate`, and one anchored inside it", () => {
  test(
    "the wrapper and what is inside it report where they are drawn",
    async () => {
      await until(
        () => state<Rect | null>("anchors.pop"),
        (a) => a !== null,
      );
      bunExpect(await bcr("pop")).toEqual([520, 56, 160, 100]);
      const [ol, ot, ow, oh] = await layout("menu-btn");
      bunExpect([ol, ot, ow, oh]).toEqual([110, 10, 30, 30]);
      bunExpect(await bcr("menu-btn")).toEqual([630, 66, 30, 30]);
      const rects = await js<number[]>(
        `(() => { const r = document.getElementById("menu-btn").getClientRects(); return [r.length, r[0].left, r[0].top]; })()`,
      );
      bunExpect(rects).toEqual([1, 630, 66]);
    },
    T,
  );

  test.skipIf(!SCREENSHOTS)(
    "the menu it opens is placed under the button, not the window's corner",
    async () => {
      await app.locator("#menu-btn").click({ real: true });
      const anchor = await until(
        () => state<Rect | null>("anchors.menu"),
        (a) => a !== null,
      );
      bunExpect(anchor).toEqual([630, 66, 30, 30]);
      bunExpect(await bcr("menu")).toEqual([630, 100, 60, 40]);
      const at = await until(shoot, (at) => red(at(660, 120)));
      bunExpect(red(at(660, 120))).toBe(true);
      // Where the layout box would have put it.
      bunExpect(red(at(140, 64))).toBe(false);
    },
    T,
  );
});

describe("a dialog centred with `translate(-50%, -50%)`, with a select inside", () => {
  test(
    "the dialog and its trigger report the centred box",
    async () => {
      bunExpect((await layout("dialog")).slice(2, 4)).toEqual([300, 200]);
      bunExpect(await bcr("dialog")).toEqual([210, 160, 300, 200]);
      bunExpect(await bcr("select-trigger")).toEqual([230, 180, 120, 28]);
    },
    T,
  );

  test.skipIf(!SCREENSHOTS)(
    "the select's list opens under its trigger",
    async () => {
      await app.locator("#select-trigger").click({ real: true });
      const anchor = await until(
        () => state<Rect | null>("anchors.select"),
        (a) => a !== null,
      );
      bunExpect(anchor).toEqual([230, 180, 120, 28]);
      bunExpect(await bcr("select")).toEqual([230, 212, 120, 60]);
      const at = await until(shoot, (at) => lime(at(290, 240)));
      bunExpect(lime(at(290, 240))).toBe(true);
    },
    T,
  );
});

describe("a `scale(0.95)` open animation", () => {
  test(
    "offsetWidth and ResizeObserver keep the layout box while the drawn one grows",
    async () => {
      await js(`globalThis.__SK_TEST_TRANSFORM__.startZoom()`);
      type Sample = { offsetWidth: number; clientWidth: number; rect: Rect; clientRectWidth: number };
      const sample = () => js<Sample>(`globalThis.__SK_TEST_TRANSFORM__.sampleZoom()`);
      const s = await until(sample, (s) => s.rect[2] < 199.5);
      bunExpect(s.offsetWidth).toBe(200);
      bunExpect(s.clientWidth).toBe(200);
      bunExpect(s.rect[2]).toBeLessThan(199.5);
      bunExpect(s.rect[2]).toBeGreaterThan(188);
      bunExpect(s.rect[0]).toBeGreaterThan(40);
      bunExpect(s.clientRectWidth).toBeCloseTo(s.rect[2], 0);
      await sleep(400);
      bunExpect((await sample()).offsetWidth).toBe(200);
      bunExpect(await state<number>("zoomResizes")).toBe(0);
    },
    T,
  );
});

describe("IntersectionObserver", () => {
  test(
    "a target translated out of the window does not intersect it",
    async () => {
      type Io = { isIntersecting: boolean; rect: Rect };
      const io = await until(
        () => state<Record<string, Io>>("io"),
        (io) => !!io && "far" in io && "near" in io,
      );
      bunExpect(io.far!.isIntersecting).toBe(false);
      bunExpect(io.far!.rect).toEqual([840, 330, 40, 40]);
      bunExpect(io.near!.isIntersecting).toBe(true);
    },
    T,
  );
});

test(
  "nested zoom scales layout, translations and hit testing while preserving CSS lengths",
  async () => {
    await js(`(() => {
      const outer = document.createElement("div");
      outer.id = "zoom-outer";
      outer.style.cssText = "position:absolute;left:20px;top:15px;width:120px;height:80px;font-size:10px;zoom:2;z-index:999";
      const inner = document.createElement("div");
      inner.id = "zoom-inner";
      inner.style.cssText = "width:50%;height:2em;zoom:150%;transform:translate(5px, 10px);background:red";
      inner.addEventListener("click", () => inner.setAttribute("data-hit", "true"));
      outer.appendChild(inner);
      document.body.appendChild(outer);
      return 0;
  })()`);
    try {
      bunExpect(await bcr("zoom-outer")).toEqual([40, 30, 240, 160]);
      bunExpect(await bcr("zoom-inner")).toEqual([55, 60, 120, 60]);
      bunExpect((await layout("zoom-inner")).slice(2)).toEqual([40, 20, 40, 20]);
      bunExpect(
        await js<string[]>(`(() => {
          const css = getComputedStyle(document.getElementById("zoom-inner"));
          return [css.zoom, css.width, css.height, css.fontSize];
        })()`),
      ).toEqual(["1.5", "40px", "20px", "10px"]);
      await app.send("mouse", { kind: "click", x: 165, y: 110 });
      bunExpect(await js<string | null>('document.getElementById("zoom-inner").getAttribute("data-hit")')).toBe("true");
      await js('document.getElementById("zoom-outer").style.setProperty("zoom","1")');
      bunExpect(await bcr("zoom-inner")).toEqual([27.5, 30, 60, 30]);
    } finally {
      await js('document.getElementById("zoom-outer").remove()');
    }
  },
  T,
);

test(
  "zoomed scroll extents and offsets use local CSS pixels",
  async () => {
    await js(`(() => {
        const scroller = document.createElement("div");
        scroller.id = "zoom-scroll";
        scroller.style.cssText = "position:absolute;width:100px;height:80px;zoom:2;overflow:auto;scrollbar-width:none";
        document.body.appendChild(scroller);
    })()`);
    try {
      const measure = () =>
        js<number[]>(`(() => {
            const n=document.getElementById("zoom-scroll");
            return [n.clientWidth,n.scrollWidth,n.clientHeight,n.scrollHeight,n.scrollTop];
        })()`);
      bunExpect(await measure()).toEqual([100, 100, 80, 80, 0]);
      await js(`(() => {
            const n=document.getElementById("zoom-scroll");
            const child=document.createElement("div");
            child.style.cssText="width:160px;height:160px;flex-shrink:0";
            n.appendChild(child);
            n.scrollTop=30;
            n.scrollBy(0,20);
        })()`);
      bunExpect(await measure()).toEqual([100, 160, 80, 160, 50]);
    } finally {
      await js('document.getElementById("zoom-scroll").remove()');
    }
  },
  T,
);
