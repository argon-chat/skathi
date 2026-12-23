// Paragraphs of text and inline boxes, laid out as Chromium lays them out: `chromium.json` holds the bounding
// boxes the fixture's `MEASURE` reads there, and those of the lines of an element that is on several. Then paragraphs that change, against ones built anew.

import { afterAll, describe, expect, test } from "bun:test";
import { launch } from "../src/index";
import { cases } from "../fixtures/inline-layout/src/cases";
import { MEASURE, type Boxes } from "../fixtures/inline-layout/src/measure";
import chromium from "../fixtures/inline-layout/chromium.json";

const app = await launch({
  app: "packages/test/fixtures/inline-layout/src/main.ts",
  window: [480, 900],
  label: "inline-layout",
});
afterAll(() => app.close());

const T = 30_000;
const expected: Record<string, Record<string, number[][]>> = chromium;
const measure = async (): Promise<Boxes> => JSON.parse(String(await app.eval(MEASURE)));

for (const until = Date.now() + 10_000; Date.now() < until; await Bun.sleep(50))
  if ((await measure())["wraps-inside"]?.["1 b"]?.[0]?.[2] === 220) break;

/** A snapped edge is off by up to half a pixel, and a height by that at each end. */
const SNAP = 1.01;

test(
  "every box of a paragraph is where Chromium puts it",
  async () => {
    const got = await measure();
    expect(Object.keys(got)).toEqual(Object.keys(cases));
    const wrong: string[] = [];
    for (const name of Object.keys(cases)) {
      for (const [key, want] of Object.entries(expected[name] ?? { missing: [] })) {
        const [box, ...lines] = got[name]?.[key] ?? [];
        const boxes = box ? [box, ...(want.length > 1 ? lines : [])] : [];
        const near = want.every((w, n) => w.every((v, i) => Math.abs(v - (boxes[n]?.[i] ?? NaN)) <= SNAP));
        if (!near || boxes.length !== want.length || lines.length !== Math.max(want.length - 1, 1))
          wrong.push(`${name} ${key}: ${JSON.stringify(want)} in Chromium, ${JSON.stringify([box, ...lines])} here`);
      }
    }
    expect(wrong).toEqual([]);
  },
  T,
);

describe("the lines of nested boxes", () => {
  // "one two three four five" over "six seven eight": the `<b>` is "three four five six".
  const NAME = "wraps-nested";
  const at = async (x: number, y: number): Promise<[number, number]> => {
    const [left = NaN, top = NaN] = JSON.parse(
      String(
        await app.eval(
          `(() => { const r = document.getElementById("${NAME}").getBoundingClientRect(); return JSON.stringify([r.left, r.top]); })()`,
        ),
      ),
    ) as number[];
    return [left + x, top + y];
  };

  test(
    "a point is in the element whose line it is on",
    async () => {
      const tag = async (x: number, y: number) => {
        const [left, top] = await at(x, y);
        return app.eval(`document.elementFromPoint(${left}, ${top})?.tagName`);
      };
      expect([await tag(60, 10), await tag(185, 10), await tag(15, 30)]).toEqual(["I", "U", "B"]);
      expect([await tag(65, 30), await tag(125, 30)]).toEqual(["I", "P"]);
    },
    T,
  );

  async function drag(from: [number, number], to: [number, number]): Promise<string> {
    const [a, b] = [await at(...from), await at(...to)];
    const mouse = (kind: string, [x, y]: [number, number], extra = {}) => app.send("mouse", { x, y, kind, ...extra });
    await mouse("down", a);
    for (const t of [0.3, 0.6, 1]) {
      await mouse("move", [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], { held: true });
      await Bun.sleep(30);
    }
    await mouse("up", b);
    await Bun.sleep(120);
    return String(await app.eval("String(getSelection())"));
  }

  test(
    "a drag selects from the text under it to the text under it",
    async () => {
      expect(await drag([41, 10], [88, 30])).toBe("two three four five six seven");
      expect(await drag([41, 30], [88, 30])).toBe("seven");
      expect(await drag([88, 38], [121, 2])).toBe("e four five six seven");
    },
    T,
  );
});

describe("an element a state shows", () => {
  /** The boxes in a row of its own at rest, in the state, and with the state's rules always on. */
  async function shown(what: string, state: ":hover" | ":active"): Promise<Record<"rest" | "held" | "on", string>> {
    const boxes = (then: string) =>
      app.eval(`(() => {
        const row = document.querySelector(".row");
        ${then}
        const o = row.getBoundingClientRect();
        return JSON.stringify([...row.querySelectorAll("*")].map((e) => {
          const r = e.getBoundingClientRect();
          return [e.className, getComputedStyle(e).display, r.x - o.x, r.y - o.y, r.width, r.height];
        }));
      })()`);
    await app.eval(`(() => {
      const row = document.createElement("div");
      row.className = "row";
      row.append("Row ", document.createElement("span"), " ", document.createElement("i"), " tail");
      row.children[0].className = ${JSON.stringify(what)};
      row.children[0].append("Edit");
      row.children[1].append("after");
      document.getElementById("root").prepend(row);
    })()`);
    const mouse = (kind: string, y: number, extra = {}) => app.send("mouse", { x: 5, y, kind, ...extra });
    const press = state === ":active";
    const holds = async (on: boolean) => {
      const deadline = Date.now() + 5000;
      while ((await app.eval(`document.querySelector(".row").matches("${state}")`)) !== on) {
        if (Date.now() > deadline) throw new Error(`${state} is not ${on}`);
        await Bun.sleep(10);
      }
    };
    try {
      await mouse("move", 500);
      await holds(false);
      const rest = String(await boxes(""));
      await mouse("move", 10);
      if (press) await mouse("down", 10);
      await holds(true);
      const held = String(await boxes(""));
      if (press) await mouse("up", 10);
      await mouse("move", 500);
      await holds(false);
      expect(String(await boxes(""))).toBe(rest);
      return { rest, held, on: String(await boxes(`row.classList.add("on");`)) };
    } finally {
      await app.eval(`document.querySelector(".row").remove()`);
    }
  }

  for (const [state, what] of [
    [":hover", "act flex"],
    [":hover", "act block"],
    [":hover", "act text"],
    [":hover", "out"],
    [":active", "act press"],
  ] as const)
    test(
      `${what} on ${state}`,
      async () => {
        const { rest, held, on } = await shown(what, state);
        expect(held).toBe(on);
        expect(held).not.toBe(rest);
      },
      T,
    );
});

test(
  "an inline-block an ellipsis or a line clamp cut off takes no click",
  async () => {
    const CUT = {
      ellipsis: "width:120px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis",
      clamp: "width:120px;display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:1;overflow:hidden",
      none: "width:240px",
    };
    const clicks = async (style: string) => {
      const x = Number(
        await app.eval(`(() => {
          const p = document.createElement("p");
          p.id = "cut";
          p.setAttribute("style", ${JSON.stringify(style)});
          const button = document.createElement("button");
          globalThis.clicks = 0;
          button.addEventListener("click", () => globalThis.clicks++);
          button.append("Delete");
          p.append("one two ", button, " and");
          document.getElementById("root").prepend(p);
          return button.getBoundingClientRect().x;
        })()`),
      );
      await Bun.sleep(100);
      for (const kind of ["move", "down", "up"]) await app.send("mouse", { x: Math.max(x, 80) + 15, y: 10, kind });
      await Bun.sleep(50);
      return app.eval(`document.getElementById("cut").remove(), globalThis.clicks`);
    };
    expect([await clicks(CUT.ellipsis), await clicks(CUT.clamp), await clicks(CUT.none)]).toEqual([0, 0, 1]);
  },
  T,
);

describe("a paragraph that changes", () => {
  /** The boxes in the case after `change`, and those of the same content in new elements. */
  async function changed(name: string, change: string): Promise<{ before: unknown; after: unknown; fresh: unknown }> {
    return JSON.parse(
      String(
        await app.eval(`(() => {
          const c = document.getElementById(${JSON.stringify(name)});
          const boxes = () => {
            const o = c.getBoundingClientRect();
            return [...c.querySelectorAll("*")].map((e) => {
              const r = e.getBoundingClientRect();
              return [e.tagName, r.left - o.left, r.top - o.top, r.width, r.height].join(" ");
            });
          };
          const p = c.firstElementChild;
          const before = boxes();
          ((p) => { ${change} })(p);
          const after = boxes();
          const copy = p.cloneNode(true);
          p.replaceWith(copy);
          const fresh = boxes();
          copy.replaceWith(p);
          return JSON.stringify({ before, after, fresh });
        })()`),
      ),
    );
  }

  const CHANGES: [what: string, name: string, change: string][] = [
    ["a text in the middle", "wraps-nested", `p.querySelector("u").firstChild.data = "a much longer run of words"`],
    ["the first text", "wraps-inside", `p.firstChild.data = "one "`],
    ["an element taken out", "wraps-nested", `p.querySelector("b").remove()`],
    [
      "an element put in",
      "wraps-inside",
      `const i = document.createElement("i"); i.append("new words here "); p.insertBefore(i, p.lastChild)`,
    ],
    ["the font size of a span", "wraps-inside", `p.querySelector("b").style.fontSize = "20px"`],
    ["the padding of a span", "wraps-inside", `p.querySelector("b").style.padding = "0 15px"`],
    ["the size of an image", "shift-middle", `p.querySelector("img").style.width = "70px"`],
    ["an inline box that becomes a block", "wraps-inside", `p.querySelector("b").style.display = "block"`],
  ];
  for (const [what, name, change] of CHANGES)
    test(
      what,
      async () => {
        const { before, after, fresh } = await changed(name, change);
        expect(after).toEqual(fresh);
        expect(after).not.toEqual(before);
      },
      T,
    );

  test(
    "a transform moves an inline-block and nothing around it",
    async () => {
      const [before, after] = JSON.parse(
        String(
          await app.eval(`(() => {
            const c = document.getElementById("inline-block");
            const boxes = () => [...c.querySelectorAll("*")].map((e) => e.getBoundingClientRect().x);
            const box = [...c.querySelectorAll("*")].find((e) => getComputedStyle(e).display === "inline-block");
            const at = [...c.querySelectorAll("*")].indexOf(box);
            const before = boxes();
            box.style.transform = "translateX(7px)";
            const after = boxes();
            box.style.transform = "";
            before[at] += 7;
            return JSON.stringify([before, after]);
          })()`),
        ),
      ) as [number[], number[]];
      expect(after).toEqual(before);
    },
    T,
  );
});
