// A number that shares its line with other elements: it rolls as it does alone, and what is beside it
// glides. Every paragraph is there three times: `rolls` in 120 ms, `plain` has no transition and is what a
// roll must end in, `holds` stands half-way.
import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";

setDefaultTimeout(30_000);

const WIDTH = 720;
const app = await launch({
  app: "packages/test/fixtures/text-transition-lines/src/main.ts",
  window: [WIDTH, 730],
  label: "text-transition-lines",
});
afterAll(() => app.close());

const NAMES: string[] = await app.eval(
  `[...document.querySelectorAll("section.plain p")].map((p) => p.className.split(" ")[0])`,
);

async function transition(selector: string, value: "none" | "") {
  await app.eval(`(document.querySelectorAll("${selector}").forEach((e) => (e.style.textTransition = "${value}")), 0)`);
  await drawn();
}

const change = (a: string, b: string) => app.eval(`(values.value = ${JSON.stringify({ a, b })}, 0)`);

/** Waits for `count` frames; after three the last change is drawn. */
const drawn = (count = 3) =>
  app.eval(
    `new Promise((done) => {
    let left = ${count};
    const step = () => (left-- > 0 ? requestAnimationFrame(step) : done(0));
    step();
  })`,
    { await: true },
  );

/** Shows two numbers without a roll. */
async function reset(a: string, b: string) {
  await transition(".n", "none");
  await change(a, b);
  await drawn();
  await transition(".n", "");
}

interface Frame {
  build?: { elements: number };
  draw?: { n: number };
  restyle?: { nodes: number };
}

/** The frames that drew, out of `count` after `action`. */
async function trace(action: () => Promise<unknown>, count: number): Promise<Frame[]> {
  await app.send("trace", { op: "start" });
  await action();
  await drawn(count);
  const { frames }: { frames: Frame[] } = await app.send("trace", { op: "stop", frames: true });
  return frames.filter((frame) => (frame.draw?.n ?? 0) > 0);
}

async function still() {
  const deadline = Date.now() + 10_000;
  while ((await trace(async () => {}, 10)).length > 0)
    if (Date.now() > deadline) throw new Error("the page keeps drawing");
}

type Box = [left: number, top: number, right: number];

/** The boxes of the elements of a paragraph, from its corner. */
const boxes = (name: string, kind: string): Promise<Box[]> =>
  app.eval(`(() => {
    const p = document.getElementById("${name}-${kind}");
    const o = p.getBoundingClientRect();
    return [...p.querySelectorAll("*")].map((e) => {
      const r = e.getBoundingClientRect();
      return [r.left - o.left, r.top - o.top, r.right - o.left];
    });
  })()`);

/** Red, green and blue of a part of the window in CSS pixels, row by row. */
async function capture() {
  const shot = readPng(await app.screenshot());
  const scale = shot.width / WIDTH;
  return (x: number, y: number, width: number, height: number): number[] => {
    const out: number[] = [];
    for (let row = Math.round(y * scale); row < Math.round((y + height) * scale); row++)
      for (let column = Math.round(x * scale); column < Math.round((x + width) * scale); column++)
        out.push(...shot.at(column, row).slice(0, 3));
    return out;
  };
}

/** How many values differ. The same glyph elsewhere in the window may come out a level off, in still text too. */
const differing = (a: number[], b: number[]) => a.filter((v, i) => Math.abs(v - b[i]!) > 2).length;
const ink = (pixels: number[]) => pixels.reduce((sum, v) => sum + 255 - v, 0);

/** The top and the height of each paragraph. */
const places: Record<string, [number, number]> = await app.eval(`Object.fromEntries(
  [...document.querySelectorAll("section.plain p")].map((p) => {
    const r = p.getBoundingClientRect();
    return [p.className.split(" ")[0], [r.top, r.height]];
  }),
)`);

const STEPS: [string, string][] = [
  ["10", "95"],
  ["1,204", "7"],
  ["1,000,000", "1,250"],
  ["8", "88"],
  ["99", "99"],
  ["100", "100"],
];

test("a roll in a line ends in the picture of plain text", async () => {
  await reset("9", "120");
  await transition(".holds .n", "none");
  for (const [a, b] of STEPS) {
    await change(a, b);
    await Bun.sleep(200);
    await still();
    for (const name of NAMES) expect(await boxes(name, "rolls"), `${name} at ${a}`).toEqual(await boxes(name, "plain"));
    if (!SCREENSHOTS) continue;
    const at = await capture();
    for (const name of NAMES) {
      const [top, height] = places[name]!;
      const plain = at(240, top, 200, height);
      expect(ink(plain), `${name} shows ${a}`).toBeGreaterThan(5000);
      expect(differing(at(0, top, 200, height), plain), `${name} at the end of ${a}`).toBe(0);
    }
  }
});

test("what is beside the number is half-way when the roll is", async () => {
  for (const [from, to] of [
    ["9", "10,204"],
    ["10,204", "9"],
  ] as const) {
    await reset(from, "120");
    const before = new Map<string, Box[]>();
    for (const name of NAMES) before.set(name, await boxes(name, "plain"));
    await change(to, "7");
    await drawn();
    for (const name of ["left", "center", "right", "nested", "beside", "two", "atoms", "badge", "shadow"]) {
      const after = await boxes(name, "plain");
      const half = await boxes(name, "holds");
      for (const [i, box] of half.entries()) {
        const [was, is] = [before.get(name)![i]!, after[i]!];
        expect(is[1], `${name} ${i} stays on its line in this font`).toBe(was[1]);
        // Boxes stand on whole pixels, so an odd distance has its middle half a pixel off.
        for (const side of [0, 2] as const)
          expect(
            Math.abs(box[side] - (was[side] + is[side]) / 2),
            `${name} ${i} from ${from} to ${to}`,
          ).toBeLessThanOrEqual(1);
      }
    }
  }
});

test("a number in a box that a block splits moves its own line only", async () => {
  // The fragment above the block, the row of the block and the fragment below it, then the words around.
  const rects = (name: string, kind: string): Promise<Box[]> =>
    app.eval(`(() => {
      const p = document.getElementById("${name}-${kind}");
      const o = p.getBoundingClientRect();
      return [p.querySelector(".part"), ...p.querySelectorAll(".word")].flatMap((e) =>
        [...e.getClientRects()].map((r) => [r.left - o.left, r.top - o.top, r.right - o.left]));
    })()`);
  for (const [name, fragment] of [
    ["above", 0],
    ["below", 2],
  ] as const) {
    await reset("9", "120");
    const before = await rects(name, "plain");
    await change("10,204", "120");
    await drawn();
    const [after, half] = [await rects(name, "plain"), await rects(name, "holds")];
    expect(half.length).toBe(6);
    const moved = (ix: number) => before[ix]!.some((v, side) => Math.abs(v - after[ix]![side]!) > 10);
    expect([0, 1, 2].filter(moved), name).toEqual([fragment]);
    for (const [ix, box] of half.entries())
      for (const side of [0, 2] as const)
        expect(
          Math.abs(box[side] - (before[ix]![side] + after[ix]![side]) / 2),
          `${name} ${ix}: ${box}, from ${before[ix]} to ${after[ix]}`,
        ).toBeLessThanOrEqual(1);
    if (!SCREENSHOTS) continue;
    const at = await capture();
    const [top] = places[name]!;
    const yellow = (x: number, y: number) => {
      const [r = 0, g = 0, b = 255] = at(480 + x, top + y, 1, 1);
      return r > 200 && g > 150 && b < 100;
    };
    for (const ix of [0, 2]) {
      const [left, y, right] = half[ix]!;
      expect(
        [left - 2, left + 2, right - 2, right + 2].map((x) => yellow(x, y + 1)),
        `the background of ${name} ${ix}`,
      ).toEqual([false, true, true, false]);
    }
  }
});

test("a box that goes to another line does not cross the page", async () => {
  // "and" is on the first line beside a short number, and on the second beside a long one.
  await reset("9", "120");
  const [, short] = await boxes("wraps", "plain");
  await change("1,000,000", "120");
  await drawn();
  const [, long] = await boxes("wraps", "plain");
  expect(long![1]).toBeGreaterThan(short![1]);
  expect((await boxes("wraps", "holds"))[1]).toEqual(long!);

  await reset("1,000,000", "120");
  await change("9", "120");
  await drawn();
  expect((await boxes("wraps", "plain"))[1]).toEqual(short!);
  if (!SCREENSHOTS) return;
  // A word that came back to the line stays in the paragraph.
  const [top] = places["wraps"]!;
  expect(ink((await capture())(480 + 191, top, 28, 60))).toBe(0);
});

test.skipIf(!SCREENSHOTS)("a line of elements rolls like the same line in one text", async () => {
  for (const [from, to] of [
    ["124", "131"],
    ["9", "10,204"],
    ["10,204", "9"],
  ] as const) {
    await reset(from, "120");
    await change(to, "120");
    await drawn();
    const at = await capture();
    for (const x of [0, 240, 480]) {
      const one = at(x, 560, 220, 30);
      expect(ink(one)).toBeGreaterThan(5000);
      expect(differing(at(x, 590, 220, 30), one), `from ${from} to ${to} at ${x}`).toBe(0);
    }
  }
});

test.skipIf(!SCREENSHOTS)("a selected number is marked where it is painted", async () => {
  await reset("9", "120");
  await change("10,204", "120");
  await drawn();
  await app.eval(`(getSelection().selectAllChildren(document.querySelector("#right-holds .n")), 0)`);
  await drawn();
  const { left, right, top } = await app.eval(
    `(({ left, right, top }) => ({ left, right, top }))(document.querySelector("#right-holds .n").getBoundingClientRect())`,
  );
  const at = await capture();
  const marked = (x: number) => ink(at(x, top + 1, 1, 1)) > 60;
  expect([marked(left - 2), marked(left + 1), marked(right - 2), marked(right + 1)]).toEqual([
    false,
    true,
    true,
    false,
  ]);
  await app.eval(`(getSelection().removeAllRanges(), 0)`);
});

test.skipIf(!SCREENSHOTS)("the ellipsis stays in the paragraph", async () => {
  await reset("10,204", "120");
  await change("9", "120");
  await drawn();
  const at = await capture();
  for (const name of ["clamp", "ellipsis"]) {
    const [top] = places[name]!;
    expect(ink(at(480 + 175, top, 15, 20)), name).toBeGreaterThan(200);
    expect(ink(at(480 + 191, top, 8, 20)), name).toBe(0);
  }
});

test("a paragraph made narrower during the roll keeps the line in it", async () => {
  await reset("10,204", "120");
  await change("9", "120");
  await drawn();
  // Its padding is 10px, and the line without a roll fits.
  const end = (await boxes("left", "plain")).at(-1)![2];
  const width = Math.ceil(end) + 12;
  expect((await boxes("left", "holds")).at(-1)![2]).toBeGreaterThan(width - 10);
  await app.eval(`(document.getElementById("left-holds").style.width = "${width}px", 0)`);
  await drawn();
  const [moved] = (await boxes("left", "holds")).slice(-1);
  await app.eval(`(document.getElementById("left-holds").style.width = "", 0)`);
  expect(moved![2]).toBeGreaterThan(end);
  expect(moved![2]).toBeLessThanOrEqual(width - 10 + 0.5);
});

test("reduced motion changes the number at once", async () => {
  await reset("9", "120");
  await app.send("emulate", { feature: "prefers-reduced-motion", value: "reduce" });
  await drawn();
  await change("10,204", "7");
  await drawn();
  for (const name of NAMES) expect(await boxes(name, "holds"), name).toEqual(await boxes(name, "plain"));
  await app.send("emulate", { feature: "prefers-reduced-motion", value: "no-preference" });
});

test("the document has the new text at once", async () => {
  await reset("9", "120");
  await change("42", "120");
  expect(await app.eval(`document.getElementById("left-holds").textContent`)).toBe("You have 42 new mails");
});

test("a roll draws without styling or building more than the changed paragraph", async () => {
  await transition(".holds .n", "none");
  await app.eval(`(document.getElementById("cell-0").animate([{ opacity: 1 }, { opacity: 0.5 }], 600), 0)`);
  await Bun.sleep(650);
  await still();
  // However slow the machine, the roll takes ten frames.
  await app.send("emulate", { frame: 40 });
  // A Wayland compositor that activates another window has this one drawn whole once, in any frame. What the roll
  // itself builds is the same in each of them, so every frame counts at its smallest.
  let built: number[] | undefined;
  for (const value of ["8", "9", "6"]) {
    const frames = await trace(() => app.eval(`(document.getElementById("cell-7").textContent = "${value}", 0)`), 15);
    expect(frames.length).toBeGreaterThan(8);
    expect(frames.filter((frame) => frame.restyle?.nodes).length).toBeLessThanOrEqual(1);
    // From the frame of the change on: one drawn before it would set the rolls against each other.
    const changed = frames.findIndex((frame) => frame.restyle?.nodes);
    expect(changed).toBeGreaterThanOrEqual(0);
    const roll = frames.slice(changed).map((frame) => frame.build?.elements ?? 0);
    built = built?.slice(0, roll.length).map((elements, i) => Math.min(elements, roll[i]!)) ?? roll;
    await still();
    if (Math.max(...built) < 400) break;
  }
  await app.send("emulate", { frame: 0 });
  // Of 1200 nodes in 300 paragraphs, those near the changed one.
  expect(Math.max(...built!), built!.join(" ")).toBeLessThan(400);
  await app.expectNoErrors();
});
