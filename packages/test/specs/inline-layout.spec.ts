// Paragraphs of text and inline boxes, laid out as Chromium lays them out: `chromium.json` holds the bounding
// boxes the fixture's `MEASURE` reads there, and those of the lines of an element that is on several, or of the
// words of a text that wraps and is not on the left. Then paragraphs that change, against ones built anew.

import { afterAll, describe, expect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";
import { cases, type Item } from "../fixtures/inline-layout/src/cases";
import { MEASURE, WORDS, type Boxes } from "../fixtures/inline-layout/src/measure";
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
        if (key.endsWith(" words")) continue;
        const [box, ...lines] = got[name]?.[key] ?? [];
        const boxes = box ? [box, ...(want.length > 1 ? lines : [])] : [];
        // A fragment that nothing is in, at a block, only has to be there.
        const near = want.every((w, n) =>
          w.every((v, i) => (n > 0 && !w[2] && !w[3] && i < 2) || Math.abs(v - (boxes[n]?.[i] ?? NaN)) <= SNAP),
        );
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

test(
  "the words of an aligned text that wraps are where Chromium puts them",
  async () => {
    const got: Boxes = JSON.parse(String(await app.eval(WORDS)));
    const wrong: string[] = [];
    for (const [name, boxes] of Object.entries(expected))
      for (const [key, want] of Object.entries(boxes)) {
        if (!key.endsWith(" words")) continue;
        const words = got[name]?.[key] ?? [];
        const near = want.every((w, n) => w.every((v, i) => Math.abs(v - (words[n]?.[i] ?? NaN)) <= SNAP));
        if (!near || words.length !== want.length)
          wrong.push(`${name} ${key}: ${JSON.stringify(want)} in Chromium, ${JSON.stringify(words)} here`);
      }
    expect(wrong).toEqual([]);
  },
  T,
);

describe.each([
  ["center", "normal", [10, 20]],
  ["right", "normal", [20, 40]],
  ["right", "pre-wrap", [20, 40]],
  ["center", "break-spaces", [5, 20]],
] as const)("a text that wraps with text-align: %s and white-space: %s", (align, space, lefts) => {
  // "one two three four five" over "six seven eight nine", underlined; "fi" is one glyph.
  const show = async () => {
    await app.eval(`(() => {
      const p = document.createElement("p");
      p.id = "aligned";
      p.style.cssText = "text-align:${align};white-space:${space};text-decoration:underline #f00;background:#fff";
      p.append("one two three four five six seven eight nine");
      document.getElementById("root").prepend(p);
      getSelection().removeAllRanges();
    })()`);
    await Bun.sleep(150);
  };
  const hide = () => app.eval(`(document.getElementById("aligned").remove(), getSelection().removeAllRanges(), 0)`);

  test(
    "a drag selects the words it is over",
    async () => {
      await show();
      try {
        const [first, second] = lefts;
        const drag = async (from: [number, number], to: [number, number]) => {
          const mouse = (kind: string, [x, y]: [number, number], extra = {}) =>
            app.send("mouse", { x, y, kind, ...extra });
          await mouse("down", from);
          await mouse("move", [(from[0] + to[0]) / 2, (from[1] + to[1]) / 2], { held: true });
          await Bun.sleep(30);
          await mouse("move", to, { held: true });
          await Bun.sleep(30);
          await mouse("up", to);
          await Bun.sleep(120);
          return app.eval("String(getSelection())");
        };
        expect(await drag([first + 41, 10], [first + 69, 10])).toBe("two");
        expect(await drag([second + 41, 30], [second + 89, 30])).toBe("seven");
        expect(await drag([first + 191, 10], [second + 29, 30])).toBe("five six");
      } finally {
        await hide();
      }
    },
    T,
  );

  test.skipIf(!SCREENSHOTS)(
    "the underline and the selection are under the glyphs",
    async () => {
      await show();
      try {
        const ends = async (line: number, painted: (r: number, g: number, b: number) => boolean) => {
          const shot = readPng(await app.screenshot());
          const scale = shot.width / 480;
          const columns = Array.from({ length: Math.round(240 * scale) }, (_, x) => x).filter((x) =>
            Array.from({ length: Math.round(18 * scale) }, (_, y) =>
              shot.at(x, Math.round((line * 20 + 1) * scale) + y),
            ).some(([r, g, b]) => painted(r, g, b)),
          );
          return [columns[0]! / scale, (columns.at(-1)! + 1) / scale];
        };
        const near = (got: number[], want: number[]) =>
          expect(Math.max(...got.map((v, i) => Math.abs(v - want[i]!))), `${got} and ${want}`).toBeLessThanOrEqual(1);
        const red = (r: number, g: number, b: number) => r > 200 && g < 90 && b < 90;
        // The spaces that count in the width of a line are underlined too.
        const wide = space === "break-spaces" ? 230 : 220;
        near(await ends(0, red), [lefts[0], lefts[0] + wide]);
        near(await ends(1, red), [lefts[1], lefts[1] + 200]);
        await app.eval(`(() => {
          const text = document.getElementById("aligned").firstChild;
          const range = document.createRange();
          range.setStart(text, 4);
          range.setEnd(text, 27);
          getSelection().removeAllRanges();
          getSelection().addRange(range);
          text.parentElement.style.textDecoration = "none";
          text.parentElement.style.color = "transparent";
        })()`);
        await Bun.sleep(200);
        const marked = (r: number, g: number, b: number) => Math.min(r, g, b) < 250;
        near([(await ends(0, marked))[0]!], [lefts[0] + 40]);
        near(await ends(1, marked), [lefts[1], lefts[1] + 30]);
      } finally {
        await hide();
      }
    },
    T,
  );
});

describe("an element a state shows", () => {
  /** The boxes in a row of its own at rest, in the state, and with the state's rules always on. */
  async function shown(what: string, state: ":hover" | ":active"): Promise<Record<"rest" | "held" | "on", string>> {
    // What splits the inline box around it is in one.
    const inside = /split|generated/.test(what);
    const boxes = (then: string) =>
      app.eval(`(() => {
        const row = document.querySelector(".row");
        ${then}
        const o = row.getBoundingClientRect();
        return JSON.stringify([...row.querySelectorAll("*")].map((e) => {
          const at = (r) => [r.x - o.x, r.y - o.y, r.width, r.height];
          return [e.className, getComputedStyle(e).display, at(e.getBoundingClientRect()), [...e.getClientRects()].map(at)];
        }));
      })()`);
    await app.eval(`(() => {
      const row = document.createElement("div");
      row.className = "row";
      row.append("Row ", document.createElement("span"), " ", document.createElement("i"), " tail");
      row.children[0].className = ${JSON.stringify(what)};
      row.children[0].append("Edit");
      row.children[1].append("after");
      if (${inside}) {
        const around = document.createElement("b");
        row.children[0].replaceWith(around);
        around.append("a ", ${JSON.stringify(what)} === "generated" ? "" : row.ownerDocument.createElement("span"), " z");
        around.className = ${JSON.stringify(what)} === "generated" ? "generated" : "";
        if (around.children[0]) { around.children[0].className = ${JSON.stringify(what)}; around.children[0].append("Edit"); }
      }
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
    [":hover", "split"],
    [":hover", "generated"],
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

/** Puts a tree at the top of the page, as `#ranged`. */
const BUILD = `(tree) => {
  const build = (t) => {
    if (typeof t === "string") return document.createTextNode(t);
    const [tag, style, ...children] = t;
    const e = document.createElement(tag);
    e.setAttribute("style", style);
    e.append(...children.map(build));
    return e;
  };
  const p = build(tree);
  p.id = "ranged";
  document.getElementById("root").prepend(p);
  return p;
}`;

describe("an inline box split by a block", () => {
  // Lines at 0 and 50, the block 50px wide between them with a margin of 10px above and below.
  const SPLIT: Item = [
    "div",
    "",
    "x ",
    ["b", "background:#f00;border:solid #00f;border-width:0 4px", "a", ["p", "width:50px;margin:10px 0", "in"], "b"],
    " y",
  ];
  async function inPage<R>(tree: Item, read: (at: { x: number; y: number }) => Promise<R>): Promise<R> {
    const [x = NaN, y = NaN] = JSON.parse(
      String(
        await app.eval(`(() => {
          const r = (${BUILD})(${JSON.stringify(tree)}).getBoundingClientRect();
          return JSON.stringify([r.x, r.y]);
        })()`),
      ),
    ) as number[];
    try {
      await Bun.sleep(100);
      return await read({ x, y });
    } finally {
      await app.eval(`document.getElementById("ranged").remove()`);
    }
  }

  test(
    "the pointer finds the box on its lines and in the row of the block, as in Chromium",
    () =>
      inPage(SPLIT, async ({ x, y }) => {
        const tag = (dx: number, dy: number) =>
          app.eval(`(() => {
            const e = document.elementFromPoint(${x + dx}, ${y + dy});
            return e.id === "ranged" ? "outside" : e.tagName;
          })()`);
        const at: [number, number, string][] = [
          [25, 10, "B"],
          [100, 10, "outside"],
          [100, 25, "outside"],
          [20, 40, "P"],
          [100, 40, "B"],
          [5, 70, "B"],
          [100, 70, "outside"],
        ];
        expect(await Promise.all(at.map(([dx, dy]) => tag(dx, dy)))).toEqual(at.map(([, , tag]) => tag));
        await app.send("mouse", { x: x + 20, y: y + 40, kind: "move" });
        const hovered = () => app.eval(`document.querySelector("#ranged b").matches(":hover")`);
        for (const until = Date.now() + 5000; !(await hovered()) && Date.now() < until;) await Bun.sleep(10);
        expect(await hovered()).toBe(true);
        await app.send("mouse", { x: x + 5, y: y + 500, kind: "move" });
      }),
    T,
  );

  test(
    "paints its background on its lines only, with the start edge on the first and the end edge on the last",
    () =>
      inPage(SPLIT, async ({ x, y }) => {
        const k = Number(await app.eval("devicePixelRatio"));
        const shot = readPng(await app.screenshot());
        const at = (dx: number, dy: number) => {
          const [r, g, b] = shot.at(Math.floor((x + dx) * k), Math.floor((y + dy) * k));
          return r > 200 && g < 60 && b < 60 ? "background" : b > 200 && r < 60 && g < 60 ? "border" : "none";
        };
        // The descent is 0, so the bottom row of a glyph's box is all background.
        expect([at(22, 14.5), at(33, 14.5), at(36, 14.5)]).toEqual(["border", "background", "none"]);
        expect([at(60, 40), at(2, 32), at(150, 40)]).toEqual(["none", "none", "none"]);
        expect([at(9, 74.5), at(12, 74.5), at(16, 74.5)]).toEqual(["background", "border", "none"]);
      }),
    T,
  );

  test(
    "an outline goes round its lines, not round the block or an end without a line",
    () =>
      inPage(
        ["div", "padding:5px", ["b", "outline:2px solid #f00", ["div", "", "block"], "text"]],
        async ({ x, y }) => {
          const k = Number(await app.eval("devicePixelRatio"));
          const shot = readPng(await app.screenshot());
          const red = (top: number, bottom: number) => {
            let count = 0;
            for (let py = Math.ceil((y + top) * k); py < Math.floor((y + bottom) * k); py++)
              for (let px = Math.ceil(x * k); px < Math.floor((x + 240) * k); px++) {
                const [r, g, b] = shot.at(px, py);
                if (r > 200 && g < 60 && b < 60) count++;
              }
            return count;
          };
          // The block's row ends at 25, and the outline of the text starts at 28.
          expect(red(0, 27)).toBe(0);
          expect(red(27, 43)).toBeGreaterThan(0);
        },
      ),
    T,
  );

  test(
    "a selection goes across the block, with line breaks around it in the copied text",
    () =>
      inPage(
        ["div", "", "x ", ["b", "", ["i", "", "one ", ["span", "display:block", "block"], " two"]], " y"],
        async ({ x, y }) => {
          const mouse = (kind: string, dx: number, dy: number, extra = {}) =>
            app.send("mouse", { x: x + dx, y: y + dy, kind, ...extra });
          await mouse("down", 31, 10);
          for (const [dx, dy] of [
            [40, 20],
            [30, 30],
            [18, 50],
          ] as const) {
            await mouse("move", dx, dy, { held: true });
            await Bun.sleep(30);
          }
          await mouse("up", 18, 50);
          await Bun.sleep(120);
          expect(String(await app.eval("String(getSelection())"))).toBe("ne\nblock\ntw");
          await app.eval("getSelection().removeAllRanges()");
        },
      ),
    T,
  );

  test(
    "keeps its computed display",
    () =>
      inPage(SPLIT, async () => {
        expect(await app.eval(`getComputedStyle(document.querySelector("#ranged b")).display`)).toBe("inline");
      }),
    T,
  );
});

test(
  "an inline-block under an ellipsis takes the click, one past a line clamp does not",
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
    expect([await clicks(CUT.ellipsis), await clicks(CUT.clamp), await clicks(CUT.none)]).toEqual([1, 0, 1]);
  },
  T,
);

test(
  "an element :hover showed stays until its display transition ends",
  async () => {
    const shown = async () =>
      JSON.parse(
        String(
          await app.eval(`(() => {
            const row = document.querySelector(".row");
            const s = row.children[0];
            return JSON.stringify([row.matches(":hover"), getComputedStyle(s).display, s.offsetWidth]);
          })()`),
        ),
      ) as [boolean, string, number];
    const until = async (ok: (state: [boolean, string, number]) => boolean) => {
      const deadline = Date.now() + 8000;
      for (;;) {
        const state = await shown();
        if (ok(state) || Date.now() > deadline) return state;
        await Bun.sleep(20);
      }
    };
    await app.send("mouse", { x: 5, y: 500, kind: "move" });
    await app.eval(`(() => {
      const row = document.createElement("div");
      row.className = "row";
      const s = document.createElement("span");
      s.className = "lingers";
      s.append("Edit");
      row.append(s, " tail");
      document.getElementById("root").prepend(row);
    })()`);
    try {
      expect(await shown()).toEqual([false, "none", 0]);
      await app.send("mouse", { x: 100, y: 10, kind: "move" });
      expect(await until(([, display]) => display !== "none")).toEqual([true, "inline-block", 40]);
      await app.send("mouse", { x: 100, y: 500, kind: "move" });
      expect(await until(([hovered]) => !hovered)).toEqual([false, "inline-block", 40]);
      // The style is read at this moment, the width from the last frame.
      expect(await until(([, display, width]) => display === "none" && width === 0)).toEqual([false, "none", 0]);
    } finally {
      await app.eval(`document.querySelector(".row").remove()`);
    }
  },
  T,
);

describe("the rectangles of a range", () => {
  /** A text by its number in the paragraph, or -1 for the paragraph, and an offset. */
  type At = [node: number, offset: number];
  const NESTED: Item = ["p", "", "one ", ["b", "", "two three four five"], " six ", ["i", "", "seven eight"]];
  const WRAPS: Item = ["p", "", "one two three four five six seven"];
  const PRE: Item = ["p", "white-space:pre", "one\ntwo"];
  const MIXED: Item = [
    "p",
    "",
    "one ",
    ["button", "", "two"],
    " three ",
    ["span", "display:inline-block;width:10px;height:10px"],
    " x",
  ];
  // The rectangles Chromium answers, and last the one around them.
  const RANGES: [what: string, tree: Item, from: At, to: At, want: number[][]][] = [
    [
      "inside a text",
      NESTED,
      [0, 1],
      [0, 3],
      [
        [10, 5, 20, 10],
        [10, 5, 20, 10],
      ],
    ],
    [
      "from a text to the next",
      NESTED,
      [0, 1],
      [1, 6],
      [
        [10, 5, 30, 10],
        [40, 5, 60, 10],
        [10, 5, 90, 10],
      ],
    ],
    [
      "over a line's end",
      NESTED,
      [1, 4],
      [2, 2],
      [
        [80, 5, 140, 10],
        [0, 25, 10, 10],
        [0, 5, 220, 30],
      ],
    ],
    [
      "elements between two texts",
      NESTED,
      [0, 2],
      [2, 1],
      [
        [20, 5, 20, 10],
        [40, 5, 180, 10],
        [40, 5, 180, 10],
        [0, 25, 0, 10],
        [20, 5, 200, 10],
      ],
    ],
    [
      "an element of its parent",
      NESTED,
      [-1, 1],
      [-1, 2],
      [
        [40, 5, 180, 10],
        [40, 5, 180, 10],
        [40, 5, 180, 10],
      ],
    ],
    [
      "a caret",
      NESTED,
      [1, 4],
      [1, 4],
      [
        [80, 5, 0, 10],
        [80, 5, 0, 10],
      ],
    ],
    ["a point between elements", NESTED, [-1, 1], [-1, 1], [[0, 0, 0, 0]]],
    [
      "a text alone on two lines",
      WRAPS,
      [0, 4],
      [0, 28],
      [
        [40, 5, 180, 10],
        [0, 25, 40, 10],
        [0, 5, 220, 30],
      ],
    ],
    [
      "the space a line ends with",
      WRAPS,
      [0, 20],
      [0, 24],
      [
        [195, 5, 25, 10],
        [195, 5, 25, 10],
      ],
    ],
    [
      "a caret at a line's start",
      WRAPS,
      [0, 24],
      [0, 24],
      [
        [0, 25, 0, 10],
        [0, 25, 0, 10],
      ],
    ],
    [
      "a centred text",
      ["p", "text-align:center", "one two"],
      [0, 4],
      [0, 5],
      [
        [125, 5, 10, 10],
        [125, 5, 10, 10],
      ],
    ],
    [
      "a justified text",
      ["p", "text-align:justify", "one two three four five six seven"],
      [0, 4],
      [0, 7],
      [
        [45, 5, 30, 10],
        [45, 5, 30, 10],
      ],
    ],
    [
      "a line break",
      PRE,
      [0, 1],
      [0, 6],
      [
        [10, 5, 20, 10],
        [30, 5, 0, 10],
        [0, 25, 20, 10],
        [0, 5, 30, 30],
      ],
    ],
    [
      "a line of preformatted text",
      PRE,
      [0, 0],
      [0, 3],
      [
        [0, 5, 30, 10],
        [0, 5, 30, 10],
      ],
    ],
    [
      "collapsed white space",
      ["p", "", "  one   two "],
      [0, 1],
      [0, 9],
      [
        [0, 5, 50, 10],
        [0, 5, 50, 10],
      ],
    ],
    [
      "a tall line",
      ["p", "line-height:40px", "one two"],
      [0, 0],
      [0, 3],
      [
        [0, 15, 30, 10],
        [0, 15, 30, 10],
      ],
    ],
    [
      "a transformed text",
      ["p", "transform:scale(2);transform-origin:0 0", "one two"],
      [0, 4],
      [0, 6],
      [
        [80, 10, 40, 20],
        [80, 10, 40, 20],
      ],
    ],
    [
      "atomic boxes",
      MIXED,
      [0, 1],
      [3, 1],
      [
        [10, 8, 30, 10],
        [40, 0, 40, 26],
        [45, 8, 30, 10],
        [80, 8, 70, 10],
        [150, 8, 10, 10],
        [160, 8, 10, 10],
        [10, 0, 160, 26],
      ],
    ],
  ];
  const READ = `(p, o) => {
    const near = (r) => [r.left - o.left, r.top - o.top, r.width, r.height].map((v) => Math.round(v));
    return (from, to) => {
      const texts = [];
      const walk = (n) => n.nodeType === 3 ? texts.push(n) : n.childNodes.forEach(walk);
      walk(p);
      const range = document.createRange();
      range.setStart(from[0] < 0 ? p : texts[from[0]], from[1]);
      range.setEnd(to[0] < 0 ? p : texts[to[0]], to[1]);
      const box = range.getBoundingClientRect();
      const nowhere = box.width === 0 && box.height === 0;
      return [...[...range.getClientRects()].map(near), nowhere ? [0, 0, 0, 0] : near(box)];
    };
  }`;
  for (const [what, tree, from, to, want] of RANGES)
    test(
      what,
      async () => {
        const got = JSON.parse(
          String(
            await app.eval(`(() => {
              const p = (${BUILD})(${JSON.stringify(tree)});
              const got = (${READ})(p, p.getBoundingClientRect())(${JSON.stringify(from)}, ${JSON.stringify(to)});
              p.remove();
              return JSON.stringify(got);
            })()`),
          ),
        ) as number[][];
        const near =
          got.length === want.length && got.every((r, i) => r.every((v, j) => Math.abs(v - want[i]![j]!) <= 1));
        expect(near ? want : got).toEqual(want);
      },
      T,
    );

  test(
    "follow the text as the page moves and changes under them",
    async () => {
      const read = async (change: string) =>
        JSON.parse(
          String(
            await app.eval(`(() => {
              const p = document.getElementById("ranged");
              ${change}
              return JSON.stringify((${READ})(p, document.getElementById("root").getBoundingClientRect())([0, 4], [0, 7]));
            })()`),
          ),
        ) as number[][];
      await app.eval(`void (${BUILD})(["p", "", "one two three"])`);
      try {
        expect(await read("")).toEqual([
          [40, 5, 30, 10],
          [40, 5, 30, 10],
        ]);
        // Long enough for the paragraph to be drawn from what an earlier frame recorded.
        await Bun.sleep(400);
        const above = `const d = document.createElement("div"); d.id = "above"; d.style.height = "30px"; p.before(d);`;
        expect(await read(above)).toEqual([
          [40, 35, 30, 10],
          [40, 35, 30, 10],
        ]);
        expect(await read(`p.firstChild.data = "on  two"; p.style.paddingLeft = "7px";`)).toEqual([
          [37, 35, 30, 10],
          [37, 35, 30, 10],
        ]);
        expect(await read(`p.style.display = "none";`)).toEqual([[0, 0, 0, 0]]);
      } finally {
        await app.eval(`document.getElementById("ranged").remove(), document.getElementById("above")?.remove()`);
      }
    },
    T,
  );
});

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
              const at = (r) => [r.left - o.left, r.top - o.top, r.width, r.height].join(" ");
              return [e.tagName, at(e.getBoundingClientRect()), ...[...e.getClientRects()].map(at)].join(", ");
            });
          };
          const p = c.firstElementChild;
          const kept = p.cloneNode(true);
          const before = boxes();
          ((p) => { ${change} })(p);
          const after = boxes();
          const copy = p.cloneNode(true);
          p.replaceWith(copy);
          const fresh = boxes();
          copy.replaceWith(kept);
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
    [
      "a block put into an inline box",
      "wraps-nested",
      `const d = document.createElement("div"); d.append("new block"); p.querySelector("u").before(d)`,
    ],
    ["a block taken out of an inline box", "block-splits", `p.querySelector("div").remove()`],
    ["one of several blocks taken out", "block-several", `p.querySelectorAll("div")[1].remove()`],
    ["a block in an inline box that is hidden", "block-nested", `p.querySelector("div").style.display = "none"`],
    ["a block in an inline box that joins its line", "block-splits", `p.querySelector("div").style.display = "inline"`],
    [
      "an inline box in an inline box that becomes a block",
      "wraps-nested",
      `p.querySelector("u").style.display = "block"`,
    ],
    [
      "the content of a block in an inline box",
      "block-nested",
      `p.querySelector("div").append(" and more words than fit")`,
    ],
    [
      "the text under a block",
      "block-splits",
      `p.querySelector("span").lastChild.data = " a longer text on several lines"`,
    ],
    ["the edges of a split box", "block-edges", `p.querySelector("b").style.padding = "0 20px"`],
    ["the offset of a split box", "block-relative", `p.querySelector("b").style.left = "30px"`],
    ["the text before the only block of a box", "block-alone", `p.querySelector("b").prepend("now ")`],
    [
      "a block put before one whose line is trimmed",
      "trim-nested",
      `const d = document.createElement("div"); d.append("new"); p.prepend(d)`,
    ],
    ["the block whose line is trimmed taken out", "trim-nested", `p.firstChild.remove()`],
    ["the trim of the block around", "trim-nested", `p.style.textBoxTrim = "trim-end"`],
    ["the padding of a block whose line is trimmed", "trim-nested", `p.firstChild.style.paddingTop = "3px"`],
    ["the text of a block whose line is trimmed", "trim-nested-deep", `p.querySelector("b").firstChild.data = "x"`],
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
