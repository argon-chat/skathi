// Where a background image is sized and positioned from, and what lies under the border, at whole and
// fractional display scales (CSS Backgrounds 3 §3.6 and §3.7, CSS Images 4 §3.2).
import { afterAll, describe, expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS, type SkApp, WINDOWS } from "../src/index";

setDefaultTimeout(30_000);

type Rgb = readonly [number, number, number];
/** Distances in CSS pixels from the left and the top of the border box. */
type Probe = readonly [x: number, y: number, color: Rgb];

const black: Rgb = [0, 0, 0];
const white: Rgb = [255, 255, 255];
const red: Rgb = [255, 0, 0];
const lime: Rgb = [0, 255, 0];
const blue: Rgb = [0, 0, 255];

const SVG = `url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/%3E")`;
const STRIPES = "linear-gradient(90deg, black 50%, white 50%) 0 0 / 20px 20px";
const HALVES = "linear-gradient(90deg, red 50%, blue 50%)";
const CLEAR = "border: 10px solid transparent";

const CASES: { name: string; css: string; probes: Probe[]; text?: boolean }[] = [
  {
    name: "tiles start inside the border",
    css: `border: 4px solid lime; background: ${STRIPES}`,
    probes: [
      [1, 20, lime],
      [5, 20, black],
      [12, 20, black],
      [15, 20, white],
      [22, 20, white],
      [25, 20, black],
    ],
  },
  {
    name: "a url() layer leaves the tiles where they are",
    css: `border: 4px solid lime; background: ${STRIPES}, ${SVG}`,
    probes: [
      [5, 20, black],
      [12, 20, black],
      [15, 20, white],
      [22, 20, white],
      [25, 20, black],
    ],
  },
  {
    name: "a gradient spans the padding box and repeats under the border",
    css: `${CLEAR}; background: ${HALVES}`,
    probes: [
      [2, 20, blue],
      [8, 20, blue],
      [12, 20, red],
      [57, 20, red],
      [62, 20, blue],
      [107, 20, blue],
      [112, 20, red],
      [118, 20, red],
    ],
  },
  {
    name: "the same with a url() layer",
    css: `${CLEAR}; background: ${HALVES}, ${SVG}`,
    probes: [
      [8, 20, blue],
      [12, 20, red],
      [57, 20, red],
      [62, 20, blue],
      [107, 20, blue],
      [112, 20, red],
    ],
  },
  {
    name: "no-repeat leaves the border area empty",
    css: `${CLEAR}; background: ${HALVES} no-repeat`,
    probes: [
      [8, 20, white],
      [60, 5, white],
      [12, 20, red],
      [107, 20, blue],
      [112, 20, white],
    ],
  },
  {
    name: "background-origin: border-box",
    css: `${CLEAR}; background: ${HALVES}; background-origin: border-box`,
    probes: [
      [2, 20, red],
      [57, 20, red],
      [62, 20, blue],
      [118, 20, blue],
    ],
  },
  {
    name: "background-origin: content-box",
    css: `${CLEAR}; padding: 0 0 0 20px; background: ${HALVES} no-repeat; background-origin: content-box`,
    probes: [
      [27, 20, white],
      [32, 20, red],
      [67, 20, red],
      [72, 20, blue],
      [107, 20, blue],
      [112, 20, white],
    ],
  },
  {
    name: "a box in the shorthand is both the origin and the clip",
    css: `${CLEAR}; background: linear-gradient(lime, lime) padding-box, ${HALVES} border-box`,
    probes: [
      [2, 20, red],
      [12, 20, lime],
      [57, 5, red],
      [62, 5, blue],
      [107, 20, lime],
      [118, 20, blue],
    ],
  },
  {
    name: "a hairline border does not wrap the gradient into the box",
    css: "border: 1px solid lime; background: linear-gradient(90deg, red 50%, blue 50%)",
    probes: [
      [2, 20, red],
      [57, 20, red],
      [62, 20, blue],
      [117, 20, blue],
    ],
  },
  {
    name: "a position in pixels moves a gradient of the default size",
    css: `${CLEAR}; background: ${HALVES} 20px 0 no-repeat`,
    probes: [
      [27, 20, white],
      [32, 20, red],
      [77, 20, red],
      [82, 20, blue],
      [107, 20, blue],
    ],
  },
  {
    name: "a radial centre in pixels across and per cent down",
    css: "background: radial-gradient(circle at 20px 50%, red 10px, white 10px)",
    probes: [
      [13, 20, red],
      [27, 20, red],
      [20, 13, red],
      [20, 27, red],
      [7, 20, white],
      [33, 20, white],
      [20, 7, white],
      [20, 33, white],
    ],
  },
  {
    name: "a radial centre in per cent across and pixels down",
    css: "background: radial-gradient(circle at 50% 30px, red 6px, white 6px)",
    probes: [
      [60, 30, red],
      [56, 30, red],
      [60, 26, red],
      [60, 22, white],
      [52, 30, white],
    ],
  },
  {
    name: "a mixed centre inside a border and a tile",
    css: `${CLEAR}; background: radial-gradient(circle at 75% 10px, red 4px, white 4px) 0 0 / 40px 20px no-repeat`,
    probes: [
      [40, 20, red],
      [37, 20, red],
      [34, 20, white],
      [46, 20, white],
      [80, 20, white],
    ],
  },
  {
    name: "a conic centre in pixels across and per cent down",
    css: "background: conic-gradient(from 0deg at 20px 50%, red 50%, blue 50%)",
    probes: [
      [23, 4, red],
      [23, 36, red],
      [17, 4, blue],
      [17, 36, blue],
    ],
  },
  {
    name: "a mixed centre in background-clip: text",
    css: "background: radial-gradient(circle at 20px 50%, red 10px, blue 10px); background-clip: text; color: transparent; font: 700 40px/40px sans-serif; white-space: nowrap",
    text: true,
    probes: [
      [20, 20, red],
      [27, 20, red],
      [34, 20, blue],
    ],
  },
  {
    name: "background-clip: text",
    css: `border-left: 20px solid transparent; background: ${HALVES}; background-clip: text; color: transparent; font: 700 40px/20px sans-serif; white-space: nowrap`,
    text: true,
    probes: [
      [30, 20, red],
      [67, 20, red],
      [72, 20, blue],
      [110, 20, blue],
    ],
  },
];

const WIDTH = 540;
const place = (i: number) => ({ x: 10 + (i % 4) * 130, y: 10 + Math.floor(i / 4) * 50 });

// Only Windows takes a scale other than the display's.
for (const scale of WINDOWS ? [1, 1.5] : [1]) {
  describe.skipIf(!SCREENSHOTS)(`at a display scale of ${scale}`, () => {
    let app: SkApp;
    let shot: ReturnType<typeof readPng>;
    let ready: Promise<void> | undefined;
    const prepare = async () => {
      app = await launch({
        app: "packages/test/fixtures/clip/src/main.ts",
        window: [WIDTH, 240],
        label: `background-origin-${scale}`,
        scale,
      });
      const boxes = CASES.map(({ css, text }, i) => {
        const { x, y } = place(i);
        return {
          css: `position:absolute;left:${x}px;top:${y}px;width:120px;height:40px;box-sizing:border-box;${css}`,
          text: text ? "████████" : "",
        };
      });
      await app.eval(`(() => {
        const page = document.createElement("div");
        page.id = "origins";
        page.style.cssText = "position:fixed;inset:0;z-index:300;background:white";
        for (const { css, text } of ${JSON.stringify(boxes)}) {
          const box = document.createElement("div");
          box.style.cssText = css;
          if (text) box.textContent = text;
          page.appendChild(box);
        }
        document.body.appendChild(page);
        return 0;
      })()`);
      await app.eval("new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(0))))", {
        await: true,
      });
      shot = readPng(await app.screenshot());
    };
    afterAll(() => app?.close());

    CASES.forEach(({ name, probes }, i) => {
      test(name, async () => {
        await (ready ??= prepare());
        const { x, y } = place(i);
        const k = shot.width / WIDTH;
        for (const [dx, dy, color] of probes) {
          const pixel = shot.at(Math.floor((x + dx + 0.5) * k), Math.floor((y + dy + 0.5) * k));
          const off = Math.max(...pixel.map((v, c) => Math.abs(v - color[c]!)));
          expect(off, `${dx},${dy} is ${pixel}, not ${color}`).toBeLessThanOrEqual(12);
        }
      });
    });
  });
}
