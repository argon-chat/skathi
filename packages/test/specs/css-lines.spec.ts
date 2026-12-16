import { afterAll, expect, test } from "bun:test";
import { launch, readPng, SCREENSHOTS, type SkApp } from "../src/index";

let app: SkApp;
if (SCREENSHOTS) {
  app = await launch({ app: "packages/test/fixtures/css-lines/src/main.ts", window: [600, 520], label: "css-lines" });
  afterAll(() => app.close());
}
async function capture() {
  const shot = readPng(await app.screenshot());
  const scale = shot.width / 600;
  return (x: number, y: number) => shot.at(Math.floor((x + 0.5) * scale), Math.floor((y + 0.5) * scale));
}
type Pixels = Awaited<ReturnType<typeof capture>>;
const changes = (a: boolean[]) => a.slice(1).filter((v, i) => v !== a[i]).length;
const scan = (n: number, fn: (x: number) => boolean) => Array.from({ length: n }, (_, i) => fn(i));
const ink = (at: Pixels, x: number, y: number) => at(x, y)[0] < 128;

test.skipIf(!SCREENSHOTS)(
  "square and rounded borders keep the dot pitch and double rule at 1, 2, 4 and 8px",
  async () => {
    const at = await capture();
    for (const [i, w] of [1, 2, 4, 8].entries()) {
      const x = i * 96;
      for (const y of [0, 40]) {
        const n = changes(scan(56, (dx) => ink(at, x + 16 + dx, y + Math.floor(w / 2))));
        expect(Math.abs(n - 56 / w), `dots ${w} at ${y}: ${n}`).toBeLessThanOrEqual(3);
        expect(ink(at, x, y)).toBe(y === 0 && w <= 2);
      }
      for (const y of [80, 120]) {
        const cross = scan(w, (dy) => ink(at, x + 44, y + dy));
        expect(cross).toEqual(scan(w, (dy) => w < 3 || Math.abs(dy + 0.5 - w / 2) > w / 6));
        expect(ink(at, x, y)).toBe(y === 80);
      }
    }
  },
);

test.skipIf(!SCREENSHOTS)("outlines, mixed sides and transformed dots", async () => {
  const at = await capture();
  const count = (x: number, y: number) => changes(scan(72, (dx) => ink(at, x + dx, y)));
  expect(count(424, 6)).toBeGreaterThan(14);
  expect(scan(6, (i) => ink(at, 452, 58 + i))).toEqual([true, true, false, false, true, true]);
  expect(count(14, 188)).toBeGreaterThan(9);
  expect(scan(6, (i) => ink(at, 44, 216 + i))).toEqual([true, true, false, false, true, true]);
  expect(scan(6, (i) => ink(at, 6 + i, 200)).every(Boolean)).toBe(true);
  const rotated = scan(68, (i) => {
    const dx = i - 34;
    return ink(
      at,
      Math.round(458 + dx * Math.cos(Math.PI / 6) + 8),
      Math.round(146 + dx * 0.5 - 16 * Math.cos(Math.PI / 6)),
    );
  });
  expect(changes(rotated)).toBeGreaterThan(13);
  expect(changes(rotated)).toBeLessThan(21);
});

function decoration(at: Pixels, x: number, y: number) {
  return Array.from({ length: 44 }, (_, dy) =>
    scan(160, (dx) => {
      const [r, g] = at(x + dx, y + dy);
      return r > g + 96;
    }),
  );
}
test.skipIf(!SCREENSHOTS)("decoration patterns at two thicknesses", async () => {
  const at = await capture();
  for (const [j, t] of [2, 4].entries()) {
    const patterns = Array.from({ length: 5 }, (_, i) =>
      decoration(at, 10 + j * 280, 240 + i * 46).filter((row) => row.some(Boolean)),
    );
    const [solid, wave, dash, dot, double] = patterns.map((rows) => Math.max(...rows.map(changes)));
    expect(solid).toBe(0);
    expect(wave!).toBeGreaterThan(5);
    expect(Math.abs(dash! - 64 / t)).toBeLessThan(4);
    expect(Math.abs(dot! - 160 / t)).toBeLessThan(5);
    expect(double).toBe(0);
    expect(patterns[4]!.length).toBe(2 * t);
  }
});

test.skipIf(!SCREENSHOTS)(
  "overline shares decoration thickness and color with underline and line-through",
  async () => {
    const at = await capture();
    const rows = (x: number) => decoration(at, x, 470).flatMap((row, i) => (row.some(Boolean) ? [i] : []));
    const under = rows(10),
      strike = rows(290);
    expect(under).toHaveLength(4);
    expect(strike).toHaveLength(4);
    expect(under.slice(0, 2)).toEqual(strike.slice(0, 2));
    expect(under[2]! - strike[2]!).toBeGreaterThan(5);
    expect(strike[2]! - strike[0]!).toBeGreaterThan(5);
  },
);

test.skipIf(!SCREENSHOTS)("a textarea selects the same word at its natural and justified positions", async () => {
  await app.locator("#words").focus();
  const word = async (start: number, row: number) => {
    await app.eval(`(document.getElementById("words").setSelectionRange(${start},${start + 2}),0)`);
    const at = await capture();
    const selected = scan(96, (dx) =>
      scan(12, (dy) => {
        const [r, , b] = at(120 + dx, 175 + row * 22 + dy);
        return b > r + 30;
      }).some(Boolean),
    );
    return [selected.indexOf(true), selected.lastIndexOf(true)] as const;
  };
  const [a, b] = await word(3, 0);
  const [x, y] = await word(9, 1);
  expect(a).toBeGreaterThan(0);
  expect(b).toBeLessThan(80);
  expect(y).toBeGreaterThanOrEqual(92);
  expect(x).toBeGreaterThan(a);
  expect(Math.abs(y - x - (b - a))).toBeLessThanOrEqual(1);
});
