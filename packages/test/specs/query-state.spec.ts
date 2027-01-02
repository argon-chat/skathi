import { afterAll, describe, expect as bunExpect, test } from "bun:test";
import { type Bounds, launch, MACOS, readPng, SCREENSHOTS } from "../src/index";

const app = await launch({
  app: "packages/test/fixtures/query-state/src/main.ts",
  window: [460, 340],
  label: "query-state",
});
afterAll(() => app.close());

const T = 30_000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

type Rgb = [number, number, number];

async function js<V>(source: string): Promise<V> {
  return JSON.parse(String(await app.eval(`JSON.stringify((() => { ${source} })())`))) as V;
}

const matches = (pairs: [string, string][]) =>
  js<boolean[]>(`return ${JSON.stringify(pairs)}.map(([id, s]) => document.getElementById(id).matches(s))`);

const ids = (sel: string) =>
  js<string[]>(`return Array.from(document.querySelectorAll(${JSON.stringify(sel)}), (e) => e.id || e.tagName)`);

async function until<V>(read: () => Promise<V>, ok: (v: V) => boolean, ms = 5_000): Promise<V> {
  const deadline = Date.now() + ms;
  let v = await read();
  while (!ok(v) && Date.now() < deadline) {
    await sleep(50);
    v = await read();
  }
  return v;
}

const box = async (selector: string): Promise<Bounds> => {
  const b = (await app.query(selector)).nodes[0]?.bounds;
  if (!b) throw new Error(`${selector} has no box`);
  return b;
};

const sampleRings = async () => {
  const shot = readPng(await app.screenshot());
  const k = shot.width / 460;
  // Sample the middle of the fixture's 4px shadow at the left edge of the control.
  return ({ x, y, h }: Bounds): Rgb => shot.at(Math.floor((x - 2 + 0.5) * k), Math.floor((y + h / 2 + 0.5) * k));
};
const red = ([r, g, b]: Rgb) => r > 200 && g < 60 && b < 60;
const blue = ([r, g, b]: Rgb) => b > 200 && r < 60 && g < 60;

async function expectActive(id: string): Promise<void> {
  bunExpect(
    await until(
      () => js<string>("return document.activeElement.id"),
      (active) => active === id,
    ),
  ).toBe(id);
}

async function tabToButton(): Promise<Bounds> {
  await app.locator("#a").press("Tab");
  await expectActive("b");
  const b = await box("#b");
  const sample = await until(sampleRings, (at) => blue(at(b)));
  bunExpect(blue(sample(b)), `button focus ring RGB ${sample(b)}`).toBe(true);
  return b;
}

test(
  ":lang() tracks the root and the nearest language in styles and queries",
  async () => {
    const check = async (width: number, height: number, inherited: boolean) => {
      bunExpect(await matches([["pad-inner", ":lang(hy)"]])).toEqual([inherited]);
      bunExpect(await box("#pad-inner")).toMatchObject({ w: width, h: height });
    };
    try {
      await app.eval('document.documentElement.lang = "HY-am"');
      await check(64, 48, true);
      bunExpect(await ids(":root:lang(hy) #pad-inner")).toEqual(["pad-inner"]);
      await app.eval('document.getElementById("pad").lang = "en"');
      await check(64, 40, false);
      await app.eval('document.getElementById("pad").lang = ""');
      await check(64, 40, false);
      await app.eval('document.getElementById("pad").removeAttribute("lang")');
      await check(64, 48, true);
      await app.eval('document.documentElement.lang = "hye"');
      await check(40, 40, false);
    } finally {
      await app.eval(
        'document.getElementById("pad").removeAttribute("lang"); document.documentElement.removeAttribute("lang")',
      );
    }
  },
  T,
);

describe("focus in a query", () => {
  test(
    "a click focuses a button without showing it; the focus is the only :focus",
    async () => {
      await app.locator("#a").click({ real: true });
      await expectActive("a");
      bunExpect(
        await matches([
          ["a", ":focus"],
          ["a", ":focus-visible"],
          ["row", ":focus-within"],
          ["page", ":focus-within"],
          ["b", ":focus"],
          ["b", ":focus-within"],
        ]),
      ).toEqual([true, false, true, true, false, false]);
      bunExpect(await ids(":focus")).toEqual(["a"]);
      bunExpect(await ids("button:not(:focus)")).toEqual(["b"]);
      bunExpect(await js<string>('return document.getElementById("a").closest(":focus-within:not(:focus)").id')).toBe(
        "row",
      );
    },
    T,
  );

  test.skipIf(!SCREENSHOTS)(
    "Tab shows the focus, in the query and on screen",
    async () => {
      await tabToButton();
      bunExpect(
        await matches([
          ["b", ":focus-visible"],
          ["a", ":focus"],
        ]),
      ).toEqual([true, false]);
      bunExpect(await ids(":focus-visible")).toEqual(["b"]);
    },
    T,
  );

  test.skipIf(!SCREENSHOTS)(
    "a click into a text field shows its focus, as in Chromium",
    async () => {
      const b = await tabToButton();
      await app.locator("#field").click({ real: true });
      await expectActive("field");
      bunExpect(
        await matches([
          ["field", ":focus-visible"],
          ["b", ":focus-visible"],
        ]),
      ).toEqual([true, false]);
      const f = await box("#field");
      const sample = await until(sampleRings, (at) => red(at(f)));
      const pixel = sample(f);
      bunExpect(red(pixel), `text field focus ring RGB ${pixel}`).toBe(true);
      bunExpect(blue(sample(b)), `previous button focus ring RGB ${sample(b)}`).toBe(false);
    },
    T,
  );
});

describe("the pointer in a query", () => {
  // macOS CI: hover does not follow the harness's synthetic pointer.
  test.skipIf(MACOS)(
    ":hover is the element under the pointer and its ancestors",
    async () => {
      await app.locator("#pad-inner").hover();
      const hovered = await until(
        () => ids("#page :hover"),
        (v) => v.length === 2,
      );
      bunExpect(hovered).toEqual(["pad", "pad-inner"]);
      bunExpect(
        await matches([
          ["pad-inner", ":hover"],
          ["a", ":hover"],
          ["page", ":hover"],
        ]),
      ).toEqual([true, false, true]);
      bunExpect(await ids("#row > :not(:hover)")).toEqual(["a", "b"]);
      await app.locator("#pad-inner").unhover();
      bunExpect(
        await until(
          () => ids("#page :hover"),
          (v) => v.length === 0,
        ),
      ).toEqual([]);
    },
    T,
  );

  test(
    ":active is the pressed element and its ancestors, until the release",
    async () => {
      await app.send("mouse", { selector: "#pad-inner", index: 0, kind: "down" });
      bunExpect(
        await matches([
          ["pad-inner", ":active"],
          ["pad", ":active"],
          ["a", ":active"],
        ]),
      ).toEqual([true, true, false]);
      bunExpect(await ids("#page :active")).toEqual(["pad", "pad-inner"]);
      await app.send("mouse", { selector: "#pad-inner", index: 0, kind: "up" });
      bunExpect(await ids("#page :active")).toEqual([]);
    },
    T,
  );
});
