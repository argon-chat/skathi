// Paragraphs of text and inline boxes, laid out as Chromium lays them out: `chromium.json` holds the bounding
// boxes the fixture's `MEASURE` reads there. Then paragraphs that change, against ones built anew.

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
const expected: Record<string, Record<string, number[]>> = chromium;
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
        const box = got[name]?.[key]?.[0];
        if (!box || want.some((v, i) => Math.abs(v - (box[i] ?? NaN)) > SNAP))
          wrong.push(`${name} ${key}: ${JSON.stringify(want)} in Chromium, ${JSON.stringify(box)} here`);
      }
    }
    expect(wrong).toEqual([]);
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
