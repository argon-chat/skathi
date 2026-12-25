// CSS anchor positioning. The rectangles are Chromium's, but for the two cases `RECTS` overrides.

import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";
import { cases, toTop, type Box, type Case } from "./_anchor-cases";
import { rects, type Rects } from "./_anchor-rects";

setDefaultTimeout(60_000);

const app = await launch({
  app: "packages/test/fixtures/anchor/src/main.ts",
  window: [800, 600],
  label: "anchor",
});
afterAll(() => app.close());

/** Where Chromium 153 departs from the specification. */
const RECTS: Record<string, Rects[]> = {
  "the nearest ancestor": [{ box: [120, 25, 60, 30] }],
  "match-parent": [{ menu: [250, 240, 200, 100], sub: [320, 170, 60, 30] }],
};

const call = (method: "show" | "change", args: unknown) =>
  app.eval(`(globalThis.__SK_TEST_ANCHOR__.${method}(${JSON.stringify(args)}), 0)`);
const show = (...boxes: Box[]) => call("show", boxes);
const change = (...changes: [string, string][]) => call("change", changes);

const read = async (ids: string[]): Promise<Rects> =>
  JSON.parse(
    (await app.eval(
      `JSON.stringify(Object.fromEntries(${JSON.stringify(ids)}.map((id) => {
        const r = document.getElementById(id)?.getBoundingClientRect();
        return [id, r ? [r.left, r.top, r.width, r.height] : []];
      })))`,
    )) as string,
  ) as Rects;

const near = (got: Rects, want: Rects) =>
  Object.entries(want).every(([id, rect]) => rect.every((v, i) => Math.abs(v - (got[id]?.[i] ?? NaN)) <= 0.51));

/** The boxes that are not where they should be, once they had time to get there. */
async function wrong(name: string, want: Rects): Promise<string[]> {
  const deadline = Date.now() + 1500;
  let got = await read(Object.keys(want));
  while (!near(got, want) && Date.now() < deadline) {
    await Bun.sleep(10);
    got = await read(Object.keys(want));
  }
  return near(got, want) ? [] : [`${name}: want ${JSON.stringify(want)}, got ${JSON.stringify(got)}`];
}

const scroll = (id: string, x: number, y: number) =>
  app.eval(`(document.getElementById(${JSON.stringify(id)}).scrollTo(${x}, ${y}), 0)`);

async function run({ name, tree, scroll: scrolls, tops, change: changes }: Case): Promise<string[]> {
  const wanted = [...(RECTS[name] ?? rects[name]!)];
  const failures: string[] = [];
  const check = async (step: string) => failures.push(...(await wrong(`${name}${step}`, wanted.shift()!)));
  const hide = ([id, style, ...children]: Box): Box => [
    id,
    id === "box" ? `${style}; display: none` : style,
    ...children.map(hide),
  ];
  await show(...(tops ? tree.map(hide) : tree));
  if (tops) failures.push(...(await wrong(`${name}, laid out`, { anchor: [100, 900, 100, 40] })));
  else await check("");
  for (const top of tops ?? []) {
    await scroll(...toTop(top));
    if (top === tops?.[0]) await change(["box", "display: block"]);
    // A frame takes the position from the one before.
    await Bun.sleep(40);
    await check(`, at ${top}`);
  }
  if (!scrolls && !changes) return failures;
  for (const step of scrolls ?? []) await scroll(...step);
  if (changes) await change(...changes);
  await check(", then");
  return failures;
}

test("boxes are where Chromium puts them", async () => {
  const failures: string[] = [];
  for (const one of cases) {
    await show();
    failures.push(...(await run(one)));
  }
  expect(failures).toEqual([]);
});

const RED = "background: rgb(255 0 0)";
const BLUE = "background: rgb(0 0 255)";
const STAGE = "position: relative; width: 800px; height: 600px; background: white";

/** The rows of the column `x` in which a colour is drawn, as `[first, last]`. */
const drawn = async (x: number) => {
  const shot = readPng(await app.screenshot());
  const k = shot.width / 800;
  const rows = (hit: (r: number, g: number, b: number) => boolean) => {
    const all = Array.from({ length: 600 }, (_, y) => y).filter((y) =>
      hit(...shot.at(Math.floor((x + 0.5) * k), Math.floor((y + 0.5) * k))),
    );
    return [all[0] ?? -1, all.at(-1) ?? -1] as const;
  };
  return { red: rows((r, g) => r > 200 && g < 60), blue: rows((r, _, b) => b > 200 && r < 60) };
};

test.skipIf(!SCREENSHOTS)("every frame of a scroll draws the box against its anchor", async () => {
  await show([
    "stage",
    STAGE,
    [
      "port",
      "position: absolute; left: 100px; top: 100px; width: 300px; height: 400px; overflow: scroll",
      [
        "long",
        "height: 9000px; padding-top: 300px",
        ["anchor", `width: 100px; height: 40px; anchor-name: --a; ${BLUE}`],
      ],
    ],
    ["box", `position: absolute; position-anchor: --a; position-area: bottom; width: 60px; height: 30px; ${RED}`],
  ]);
  expect(await wrong("shown", { box: [120, 440, 60, 30] })).toEqual([]);
  await app.eval('(document.getElementById("port").scrollTo({ top: 230, behavior: "smooth" }), 0)');
  const seen = new Set<number>();
  for (let i = 0; i < 6; i++) {
    const { red, blue } = await drawn(150);
    expect(red[0] - blue[1]).toBe(1);
    seen.add(blue[0]);
  }
  expect(await wrong("scrolled", { box: [120, 210, 60, 30] })).toEqual([]);
  expect(seen.size).toBeGreaterThan(1);
});

test.skipIf(!SCREENSHOTS)("a pseudo-element is placed by its element, over the clip of a scroller", async () => {
  await show([
    "stage",
    `${STAGE}; padding: 100px`,
    ["port", "width: 300px; height: 200px; overflow: hidden", ["tip", `width: 120px; height: 40px; ${BLUE}`]],
  ]);
  await Bun.sleep(100);
  expect(await drawn(160)).toEqual({ red: [80, 99], blue: [100, 139] });
});

test("the box follows an anchor whose transform animates", async () => {
  await show([
    "stage",
    STAGE,
    ["glide", `position: absolute; left: 100px; top: 200px; width: 100px; height: 40px; anchor-name: --a; ${BLUE}`],
    ["box", `position: absolute; position-anchor: --a; position-area: bottom; width: 60px; height: 30px; ${RED}`],
  ]);
  await app.eval(`(globalThis.seen = [], (function look() {
    const left = (id) => document.getElementById(id).getBoundingClientRect().left;
    if (seen.push([left("glide"), left("box")]) < 40) requestAnimationFrame(look);
  })(), 0)`);
  const deadline = Date.now() + 10_000;
  while ((await app.eval("seen.length")) < 40 && Date.now() < deadline) await Bun.sleep(50);
  const seen: [number, number][] = await app.eval("seen");
  expect(seen.length).toBe(40);
  expect(new Set(seen.map(([glide]) => glide)).size).toBeGreaterThan(10);
  expect(seen.filter(([glide, box]) => Math.abs(box - glide - 20) > 0.51)).toEqual([]);
});

test.skipIf(!SCREENSHOTS)("a pseudo-element in an unchanged part of the page follows an anchor elsewhere", async () => {
  await show([
    "stage",
    STAGE,
    ["anchor", "position: absolute; left: 100px; top: 100px; width: 100px; height: 40px; anchor-name: --far"],
    ["still", "", ["a", "height: 9px"], ["b", "height: 9px"], ["c", "height: 9px"], ["d", "height: 9px"]],
  ]);
  for (const top of [102, 104, 106, 100]) {
    await change(["anchor", `top: ${top}px`]);
    await Bun.sleep(100);
    expect((await drawn(150)).red).toEqual([top - 20, top - 1]);
  }
  await change(["anchor", "top: 300px"]);
  await Bun.sleep(100);
  expect((await drawn(150)).red).toEqual([280, 299]);
});

test("a name from a :hover rule moves the box to the hovered element", async () => {
  await show([
    "stage",
    STAGE,
    ["button", "position: absolute; left: 300px; top: 200px; width: 100px; height: 40px"],
    ["box", "position: absolute; top: anchor(--hovered bottom, 5px); left: 0; width: 60px; height: 30px"],
  ]);
  expect(await wrong("before", { box: [0, 5, 60, 30] })).toEqual([]);
  await app.locator("#button").hover();
  expect(await wrong("hovered", { box: [0, 240, 60, 30] })).toEqual([]);
  await app.locator("#button").unhover();
  expect(await wrong("after", { box: [0, 5, 60, 30] })).toEqual([]);
});

test("a fixed box inside another is not told to move to the root when an anchor places it", async () => {
  const { next } = await app.logs(0);
  await show([
    "stage",
    STAGE,
    ["anchor", "width: 100px; height: 40px; anchor-name: --a"],
    ["small", "width: 50px; height: 50px", ["box", "position: fixed; position-anchor: --a; position-area: bottom"]],
  ]);
  for (let width = 61; width < 67; width++) {
    await change(["box", `width: ${width}px`]);
    await Bun.sleep(40);
  }
  expect((await app.logs(next)).entries.filter((e) => /position: fixed/.test(e.text))).toEqual([]);
});

test("a box shown again starts from where its anchor is", async () => {
  await show([
    "stage",
    STAGE,
    [
      "port",
      "position: absolute; left: 0; top: 0; width: 300px; height: 400px; overflow: scroll",
      ["long", "height: 3000px; padding-top: 300px", ["anchor", "width: 100px; height: 40px; anchor-name: --a"]],
    ],
    ["box", "position: absolute; top: anchor(--a bottom); left: 0; width: 60px; height: 30px"],
  ]);
  expect(await wrong("shown", { box: [0, 340, 60, 30] })).toEqual([]);
  await change(["box", "display: none"]);
  expect(await wrong("hidden", { box: [0, 0, 0, 0] })).toEqual([]);
  await app.eval('(document.getElementById("port").scrollTo(0, 100), 0)');
  await change(["box", "display: block"]);
  expect(await wrong("shown again", { box: [0, 240, 60, 30] })).toEqual([]);
});

test("a box keeps its place while a display transition still shows it or its anchor", async () => {
  await show([
    "stage",
    STAGE,
    [
      "anchor",
      "position: absolute; left: 100px; top: 200px; width: 100px; height: 40px; anchor-name: --a; transition: display 20s allow-discrete",
    ],
    [
      "box",
      "position: absolute; position-anchor: --a; position-area: bottom; width: 60px; height: 30px; transition: display 20s allow-discrete",
    ],
  ]);
  const placed = { box: [120, 240, 60, 30] };
  expect(await wrong("shown", placed)).toEqual([]);
  for (const id of ["box", "anchor"]) {
    await change([id, "display: none"]);
    await Bun.sleep(100);
    expect(await wrong(`${id} leaves`, placed)).toEqual([]);
  }
});

test("a focused box is placed by its :focus rule, and a plain length after anchor() scrolls", async () => {
  await show([
    "stage",
    STAGE,
    ["anchor", "position: absolute; left: 100px; top: 200px; width: 100px; height: 40px; anchor-name: --a"],
    ["keyed", "position: absolute; top: anchor(--a bottom); width: 60px; height: 30px"],
    [
      "port",
      "position: absolute; left: 300px; top: 0; width: 100px; height: 100px; overflow: scroll",
      ["far", "position: absolute; top: anchor(--a bottom); top: 1500px; width: 10px; height: 10px"],
    ],
  ]);
  expect(await wrong("shown", { keyed: [0, 240, 60, 30] })).toEqual([]);
  expect(await app.eval('document.getElementById("port").scrollHeight')).toBe(1510);
  await app.eval('(document.getElementById("keyed").tabIndex = 0, document.getElementById("keyed").focus(), 0)');
  expect(await wrong("focused", { keyed: [80, 240, 60, 30] })).toEqual([]);
});

test("a box follows an anchor that follows another, also before the next frame", async () => {
  const beside = "position-area: bottom; width: 60px; height: 30px";
  await show([
    "stage",
    STAGE,
    [
      "port",
      "position: absolute; left: 0; top: 0; width: 300px; height: 400px; overflow: scroll",
      ["long", "height: 3000px; padding-top: 300px", ["anchor", "width: 100px; height: 40px; anchor-name: --a"]],
    ],
    ["second", `position: fixed; position-anchor: --a; anchor-name: --b; ${beside}`],
    ["third", `position: fixed; position-anchor: --b; ${beside}`],
  ]);
  expect(await wrong("shown", { third: [20, 370, 60, 30] })).toEqual([]);
  const tops = await app.eval(`(document.getElementById("port").scrollTo(0, 100),
    ["second", "third"].map((id) => document.getElementById(id).getBoundingClientRect().top))`);
  expect(tops).toEqual([240, 270]);
  expect(await wrong("scrolled", { second: [20, 240, 60, 30], third: [20, 270, 60, 30] })).toEqual([]);
});

test("a length that reads an anchor transitions when its anchor changes", async () => {
  await show([
    "stage",
    STAGE,
    ["one", "position: absolute; left: 100px; top: 10px; width: 50px; height: 20px; anchor-name: --one"],
    ["two", "position: absolute; left: 300px; top: 10px; width: 90px; height: 20px; anchor-name: --two"],
    ["mark", ""],
  ]);
  expect(await wrong("shown", { mark: [100, 30, 50, 4] })).toEqual([]);
  const slides = async (what: string, from: number, to: number, want: Rects) => {
    await app.eval(`(globalThis.seen = [], (function look() {
      const { left } = document.getElementById("mark").getBoundingClientRect();
      if (seen.push(left) < 1000 && left !== ${to}) requestAnimationFrame(look);
    })(), 0)`);
    await Bun.sleep(600);
    const seen: number[] = await app.eval("seen");
    expect(seen.every((left, i) => left >= (seen[i - 1] ?? from) && left <= to)).toBe(true);
    expect(seen.filter((left) => left > from && left < to).length).toBeGreaterThan(2);
    expect(await wrong(what, want)).toEqual([]);
  };
  await change(["mark", "position-anchor: --two"]);
  await slides("switched", 100, 300, { mark: [300, 30, 90, 4] });
  await change(["two", "left: 500px"]);
  await slides("moved", 300, 500, { mark: [500, 30, 90, 4] });
});

test("position-visibility hides a box with its anchor, and takes it from under the pointer", async () => {
  const port = (style: string): Box => [
    "stage",
    STAGE,
    [
      "port",
      "position: absolute; left: 0; top: 100px; width: 400px; height: 300px; overflow: scroll; scrollbar-width: none",
      [
        "long",
        "height: 3000px; padding-top: 300px",
        ["anchor", "width: 100px; height: 40px; margin-left: 100px; anchor-name: --a"],
      ],
    ],
    [
      "box",
      `position: absolute; position-anchor: --a; position-area: right; width: 60px; height: 100px; ${RED}; ${style}`,
      ["inner", "position: relative; z-index: 1; height: 50px"],
    ],
    ["next", "position: absolute; position-anchor: --b; position-area: right; width: 60px; height: 100px"],
  ];
  /** What is hit in the middle of the box and of the box anchored to it, with the anchor at `top`. */
  const hits = async (top: number) => {
    await scroll("port", 0, 400 - top);
    await Bun.sleep(60);
    return app.eval(`[230, 290].map((x) => [${top}, ${top + 50}].map((y) => document.elementFromPoint(x, y)?.id))`);
  };
  const shown = [
    ["inner", "box"],
    ["next", "next"],
  ];
  const behind = (y: number) => (y >= 100 && y < 400 ? "long" : "stage");
  const hidden = (top: number) => [230, 290].map(() => [behind(top), behind(top + 50)]);

  await show(port("anchor-name: --b"));
  expect(await hits(200)).toEqual(shown);
  expect(await hits(70)).toEqual(shown);
  expect(await hits(50)).toEqual(hidden(50));
  if (SCREENSHOTS) expect((await drawn(230)).red).toEqual([-1, -1]);
  expect(await hits(380)).toEqual(shown);
  await change(["anchor", "visibility: hidden"]);
  expect(await hits(200)).toEqual(hidden(200));
  await change(["box", "position-visibility: always"]);
  expect(await hits(200)).toEqual(shown);

  await change(
    ["box", "position-visibility: no-overflow; height: 100px; position-area: bottom"],
    ["anchor", "visibility: visible"],
  );
  await scroll("port", 0, 0);
  await Bun.sleep(60);
  expect(await app.eval("document.elementFromPoint(150, 500)?.id")).toBe("box");
  await change(["box", "height: 200px"]);
  await Bun.sleep(60);
  expect(await app.eval("document.elementFromPoint(150, 500)?.id")).toBe("stage");
});

test("an inset transition goes on when the box leaves its anchor or a state gives it another", async () => {
  const slow = "position: absolute; width: 60px; height: 30px; transition: left 20s linear";
  await show([
    "stage",
    STAGE,
    ["one", "position: absolute; left: 100px; top: 200px; width: 100px; height: 40px; anchor-name: --one"],
    ["two", "position: absolute; left: 600px; top: 200px; width: 100px; height: 40px; anchor-name: --two"],
    ["leaves", `${slow}; top: 0; left: anchor(--one left)`],
    ["swings", `${slow}; top: 40px`],
    ["jumps", "position: absolute; top: 80px; left: anchor(--one left); width: 60px; height: 30px"],
  ]);
  const shown = { leaves: [100, 0, 60, 30], swings: [100, 40, 60, 30], jumps: [100, 80, 60, 30] };
  expect(await wrong("shown", shown)).toEqual([]);
  const left = await app.eval(`(document.getElementById("jumps").style.left = "20px",
    getComputedStyle(document.getElementById("jumps")).left)`);
  expect(left).toBe("20px");
  await app.eval('(document.getElementById("swings").tabIndex = 0, document.getElementById("swings").focus(), 0)');
  await change(["leaves", "left: 600px"]);
  await Bun.sleep(300);
  const rects = await read(["leaves", "swings"]);
  for (const [x] of Object.values(rects)) {
    expect(x).toBeGreaterThan(100);
    expect(x).toBeLessThan(200);
  }
});

test.skipIf(!SCREENSHOTS)("a box with a layout-transition keeps to its anchor in a scroll", async () => {
  await show([
    "stage",
    STAGE,
    [
      "port",
      "position: absolute; left: 100px; top: 0; width: 300px; height: 500px; overflow: scroll",
      [
        "long",
        "height: 3000px; padding-top: 300px",
        ["anchor", `width: 100px; height: 40px; anchor-name: --a; ${BLUE}`],
      ],
    ],
    [
      "box",
      `position: absolute; position-anchor: --a; position-area: bottom; width: 60px; height: 30px; layout-transition: 20s linear; ${RED}`,
    ],
  ]);
  expect(await wrong("shown", { box: [120, 340, 60, 30] })).toEqual([]);
  await app.eval('(document.getElementById("port").scrollTo(0, 100), 0)');
  await Bun.sleep(100);
  expect(await drawn(150)).toEqual({ red: [240, 269], blue: [200, 239] });
});

test("getComputedStyle lays out before it reads a margin or a size bound, and gives a running one", async () => {
  await show([
    "stage",
    STAGE,
    ["anchor", "position: absolute; left: 100px; top: 200px; width: 100px; height: 40px; anchor-name: --a"],
    ["box", "position: absolute; position-anchor: --a; margin-left: anchor-size(width); max-width: anchor-size(width)"],
    ["slow", "position: absolute; min-width: anchor-size(--a width); transition: min-width 20s linear"],
  ]);
  const get = (id: string, name: string) => `getComputedStyle(document.getElementById("${id}"))["${name}"]`;
  expect(await wrong("shown", { slow: [0, 0, 100, 0] })).toEqual([]);
  const wider = (await app.eval(`(document.getElementById("anchor").style.width = "300px",
    [${get("box", "margin-left")}, ${get("box", "max-width")}])`)) as string[];
  expect(wider).toEqual(["300px", "300px"]);
  await Bun.sleep(200);
  const running = parseFloat((await app.eval(get("slow", "min-width"))) as string);
  expect(running).toBeGreaterThan(100);
  expect(running).toBeLessThan(290);
});

test("getComputedStyle gives the used lengths and the declared properties", async () => {
  await show([
    "stage",
    STAGE,
    ["anchor", "position: absolute; left: 300px; top: 200px; width: 100px; height: 40px; anchor-name: --a, --b"],
    [
      "box",
      "position: absolute; top: anchor(--a bottom); right: anchor(--none left); left: calc(anchor(--a left) + 5px); max-width: anchor-size(--b width); height: 30px; margin-top: anchor-size(--a height)",
    ],
    [
      "area",
      "position: absolute; position-anchor: --a; position-area: bottom span-right; align-self: safe anchor-center",
    ],
  ]);
  expect(await wrong("shown", { box: [305, 280, 0, 30] })).toEqual([]);
  const computed = async (id: string, names: string[]) =>
    app.eval(
      `((s) => ${JSON.stringify(names)}.map((n) => s.getPropertyValue(n)))(getComputedStyle(document.getElementById("${id}")))`,
    );
  expect(await computed("box", ["top", "left", "bottom", "max-width", "margin-top"])).toEqual([
    "240px",
    "305px",
    "290px",
    "100px",
    "40px",
  ]);
  expect(await computed("anchor", ["anchor-name", "anchor-scope", "position-area"])).toEqual([
    "--a, --b",
    "none",
    "none",
  ]);
  expect(await computed("area", ["position-anchor", "position-area", "align-self", "top"])).toEqual([
    "--a",
    "span-right bottom",
    "safe anchor-center",
    "0px",
  ]);
  await change(["area", "width: 60px; height: 380px; position-try: most-height flip-block, --right"]);
  expect(await wrong("flipped", { area: [400, 30, 60, 380] })).toEqual([]);
  expect(
    await computed("area", ["position-area", "position-try", "position-try-order", "position-visibility"]),
  ).toEqual(["right", "most-height flip-block, --right", "most-height", "anchors-visible"]);
  expect(
    await app.eval(
      '[["position-area", "top left"], ["position-area", "top bottom"], ["top", "anchor(--a bottom)"], ["width", "anchor(--a bottom)"]].map(([n, v]) => CSS.supports(n, v))',
    ),
  ).toEqual([true, false, true, false]);
});

/** Boxes that each stand right of the one before, stacked so that each is drawn before its anchor. */
const chain = (name: string, length: number, first: string, inLast: Box[] = []): Box[] =>
  Array.from({ length }, (_, i): Box => {
    const anchor = i ? `${name}${i - 1}` : first;
    const style = `position: absolute; width: 4px; height: 4px; left: anchor(--${anchor} right, 300px); top: 0`;
    const box: Box = [`${name}${i}`, `${style}; anchor-name: --${name}${i}; z-index: ${length - i}`];
    return i === length - 1 ? [...box, ...inLast] : box;
  });

test("a long chain of anchors holds, and nested ones do not end the app", async () => {
  const anchor: Box = ["a", "position: absolute; left: 10px; width: 4px; height: 4px; anchor-name: --a"];
  await show(["stage", STAGE, anchor, ...chain("one", 26, "a")]);
  expect(await wrong("one chain", { one0: [14, 0, 4, 4], one25: [114, 0, 4, 4] })).toEqual([]);
  const nested = ["p", "q", "r", "s"].reduceRight<Box[]>((inner, name) => chain(name, 26, "a", inner), []);
  await show(["stage", STAGE, anchor, ...nested]);
  expect(await wrong("the outermost", { p25: [114, 0, 4, 4] })).toEqual([]);
});

test("a box whose anchor is never drawn is placed without it, and still anchors others", async () => {
  await show(["stage", STAGE, ...chain("b", 4, "option")]);
  await app.eval(`(() => {
    const select = document.createElement("select");
    const option = select.appendChild(document.createElement("option"));
    option.setAttribute("style", "anchor-name: --option");
    document.getElementById("stage").prepend(select);
    return 0;
  })()`);
  await Bun.sleep(100);
  expect(await wrong("the chain", { b0: [300, 0, 4, 4], b3: [312, 0, 4, 4] })).toEqual([]);
});
