import { afterAll, expect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS, type SkApp } from "../src/index";

let app: SkApp;
if (SCREENSHOTS) {
  app = await launch({
    app: "packages/test/fixtures/css-paint/src/main.ts",
    window: [600, 520],
    label: "css-paint",
  });
  afterAll(() => app.close());
}
async function capture() {
  const shot = readPng(await app.screenshot());
  const scale = shot.width / 600;
  return (x: number, y: number) => shot.at(Math.floor((x + 0.5) * scale), Math.floor((y + 0.5) * scale));
}
type Pixels = Awaited<ReturnType<typeof capture>>;
function sample(at: Pixels, x: number, y: number, rgb: readonly number[], tol = 7) {
  const actual = at(x, y);
  for (let i = 0; i < 3; i++)
    expect(Math.abs(actual[i]! - rgb[i]!), `${x},${y} got ${actual} expected ${rgb}`).toBeLessThanOrEqual(tol);
}

test.skipIf(!SCREENSHOTS)("Tailwind gradient and mask ramps agree with Chromium", async () => {
  const at = await capture();
  // Samples of the 100px Tailwind swatches at 1x, in column order.
  const gradient = [
    [115, 96, 248],
    [147, 96, 228],
    [177, 92, 208],
    [205, 83, 188],
    [232, 66, 166],
  ];
  const reference = [
    [207, 105, 3, 0, 0, 207, 105, 3, 0, 0, 207, 105, 3, 0, 0, 207, 105, 3, 0, 0, 207, 105, 3, 0, 0],
    [158, 158, 158, 158, 158, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 148, 148, 148, 148, 148],
    [158, 72, 37, 69, 153, 72, 0, 0, 0, 66, 37, 0, 0, 0, 30, 69, 0, 0, 0, 63, 153, 66, 30, 63, 148],
    [128, 76, 2, 0, 0, 179, 128, 4, 0, 0, 253, 251, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  ];
  gradient.forEach((v, i) => sample(at, 9 + 20 * i, 50, v));
  reference.forEach((values, i) =>
    values.forEach((v, j) => {
      if (i === 3 && Math.floor(j / 5) === 2) return;
      sample(at, (i + 1) * 100 + 9 + 20 * Math.floor(j / 5), 9 + 20 * (j % 5), [v, v, v], 10);
    }),
  );
});

test.skipIf(!SCREENSHOTS)("two and three sources composite bottom up", async () => {
  const at = await capture();
  const ops = [
    (a: number, b: number) => a + b - a * b,
    (a: number, b: number) => a * (1 - b),
    (a: number, b: number) => a * b,
    (a: number, b: number) => a + b - 2 * a * b,
  ];
  for (const x of [10, 40, 80])
    for (const y of [10, 45, 75])
      ops.forEach((op, i) => {
        const a = 1 - (x + 0.5) / 100,
          b = (y + 0.5) / 100;
        for (const n of [2, 3]) {
          const v = 255 * (1 - op(a, n === 2 ? b : op(b, 0.4)));
          sample(at, i * 100 + x, (n - 1) * 100 + y, [v, v, v]);
        }
      });
});

test.skipIf(!SCREENSHOTS)("mask positioning and clipping respect border and padding", async () => {
  const at = await capture();
  for (const [i, inset] of [0, 10, 20, 20].entries()) {
    for (const x of [4, 14, 24, 44, 74, 84, 94]) {
      const v = x < inset || x >= 100 - inset ? 255 : (255 * (x + 0.5 - inset)) / (100 - 2 * inset);
      sample(at, 400 + (i % 2) * 100 + x, 150 + Math.floor(i / 2) * 100, [v, v, v]);
    }
  }
});

test.skipIf(!SCREENSHOTS)("CSS Color 4 midpoints, premultiplication and missing hue", async () => {
  const at = await capture();
  // CSS Color 4 sample conversions and local MINDE, rounded to sRGB bytes.
  const midpoints = [
    [128, 0, 128],
    [188, 0, 188],
    [140, 83, 162],
    [183, 0, 190],
    [0, 138, 14],
    [0, 138, 14],
    [183, 0, 190],
    [255, 0, 255],
    [255, 0, 255],
  ];
  midpoints.forEach((v, i) => sample(at, (i % 5) * 110 + 50, 314 + Math.floor(i / 5) * 24, v));
  sample(at, 160, 362, [255, 128, 128]);
  sample(at, 270, 362, at(380, 362));
});

test.skipIf(!SCREENSHOTS)("outer and inset rings follow color", async () => {
  for (const rgb of [
    [255, 0, 0],
    [0, 0, 255],
  ]) {
    const at = await capture();
    for (const x of [37, 42]) sample(at, x, 420, rgb);
    if (rgb[0]) await app.locator("#rings").click();
  }
});

test.skipIf(!SCREENSHOTS)("SVG mask mode, image coverage and a transparent middle layer", async () => {
  const at = await capture();
  sample(at, 190, 430, [255, 0, 0]);
  sample(at, 270, 430, [255, 255, 255]);
  sample(at, 370, 425, [129, 129, 129]);
  sample(at, 370, 475, [255, 255, 255]);
  sample(at, 490, 450, [255, 255, 255]);
});

test.skipIf(!SCREENSHOTS)("gradient hints, coincident stops and missing polar hues", async () => {
  const at = await capture();
  sample(at, 175, 388, [128, 0, 128]);
  sample(at, 207, 388, [64, 0, 191]);
  sample(at, 310, 388, [0, 255, 0]);
  sample(at, 420, 388, at(530, 388));
});

test.skipIf(!SCREENSHOTS)("grouped SVG masks fit the tile and destination-out respects luminance", async () => {
  const at = await capture();
  for (const x of [30, 75]) {
    sample(at, x, 475, [255, 255, 255]);
    sample(at, x, 490, [0, 0, 0]);
    sample(at, x, 505, [255, 255, 255]);
  }
  sample(at, 120, 490, [255, 255, 255]);
});

test.skipIf(!SCREENSHOTS)("mask size and luminance take effect before ring optimization", async () => {
  const at = await capture();
  sample(at, 180, 475, [0, 0, 0]);
  sample(at, 180, 490, [255, 255, 255]);
  sample(at, 257, 490, [255, 255, 255]);
  sample(at, 560, 490, [0, 0, 0]);
  sample(at, 595, 490, [255, 255, 255]);
  sample(at, 230, 490, [255, 255, 255]);
});
