import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";

setDefaultTimeout(30_000);

const app = await launch({
  app: "packages/test/fixtures/text-transition/src/main.ts",
  window: [640, 560],
  label: "text-transition",
});
afterAll(() => app.close());

const el = (id: string) => `document.getElementById("${id}")`;
const write = (id: string, text: string) => app.eval(`(${el(id)}.textContent = ${JSON.stringify(text)}, 0)`);
const left = (id: string): Promise<number> => app.eval(`${el(id)}.getBoundingClientRect().x`);

interface Frame {
  build?: { elements: number };
  draw?: { n: number };
  restyle?: { nodes: number };
}

/** The frames that drew, out of `count` after `change`. */
async function trace(change: string, count: number): Promise<Frame[]> {
  await app.send("trace", { op: "start" });
  await app.eval(
    `new Promise((done) => {
    ${change};
    let left = ${count};
    const step = () => (left-- > 0 ? requestAnimationFrame(step) : done(0));
    step();
  })`,
    { await: true },
  );
  const { frames }: { frames: Frame[] } = await app.send("trace", { op: "stop", frames: true });
  return frames.filter((frame) => (frame.draw?.n ?? 0) > 0);
}

/** Waits until nothing on the page moves. */
async function still() {
  const deadline = Date.now() + 10_000;
  while ((await trace("0", 10)).length > 0) if (Date.now() > deadline) throw new Error("the page keeps drawing");
}

/** Ends the transition of an element that stands half-way. */
const release = (id: string) => app.eval(`(${el(id)}.style.textTransition = "none", 0)`);

/** Red, green and blue of a part of the window in CSS pixels, row by row. */
async function capture() {
  const shot = readPng(await app.screenshot());
  const scale = shot.width / 640;
  return (x: number, y: number, width: number, height: number): number[] => {
    const out: number[] = [];
    for (let row = Math.round(y * scale); row < Math.round((y + height) * scale); row++)
      for (let column = Math.round(x * scale); column < Math.round((x + width) * scale); column++)
        out.push(...shot.at(column, row).slice(0, 3));
    return out;
  };
}

const ink = (pixels: number[]) => pixels.reduce((sum, v) => sum + 255 - v, 0);

const LOOKS = ["plain", "spaced", "centered", "shadow", "fill", "tabular", "underlined"];

test.skipIf(!SCREENSHOTS)("a transition ends in the picture of plain text", async () => {
  for (const text of ["$12.05", "$1,234.75", "-$8.40", "$999.99", "AV 7", "$9.50"]) {
    await app.eval(`(price.value = ${JSON.stringify(text)}, 0)`);
    await Bun.sleep(40);
    const moving = await capture();
    await Bun.sleep(150);
    await still();
    const at = await capture();
    await release("fill");
    await Bun.sleep(100);
    const bare = await capture();
    await app.eval(`(${el("fill")}.style.textTransition = "", 0)`);
    for (const [i, look] of LOOKS.entries()) {
      const twin = at(210, 10 + i * 44, 180, 40);
      expect(ink(twin), `${look} shows ${text}`).toBeGreaterThan(5000);
      // The noise of a gradient depends on the place in the window, so it is compared with itself.
      const same = look === "fill" ? bare(10, 10 + i * 44, 180, 40) : twin;
      expect(at(10, 10 + i * 44, 180, 40), `${look} at the end of ${text}`).toEqual(same);
      expect(moving(210, 10 + i * 44, 180, 40), `${look} without the property shows ${text} at once`).toEqual(twin);
    }
  }
});

test.skipIf(!SCREENSHOTS)(
  "the new digit comes from below when the number grows, from above when it falls",
  async () => {
    await write("half", "8");
    await write("other", "1");
    await Bun.sleep(200);
    const at = await capture();
    const [grown, fallen] = [at(420, 10, 80, 100), at(420, 130, 80, 100)];
    // Half-way both show the 1 above the 8, blended in the opposite order.
    expect(Math.max(...grown.map((v, i) => Math.abs(v - fallen[i]!)))).toBeLessThanOrEqual(2);
    const middle = grown.length / 2;
    expect(ink(grown.slice(middle))).toBeGreaterThan(ink(grown.slice(0, middle)) * 1.2);
    expect(ink(grown.slice(0, middle))).toBeGreaterThan(1000);
  },
);

test("the document has the new text at once", async () => {
  const seen = await app.eval(`(() => {
    const e = ${el("half")};
    e.textContent = "42";
    getSelection().selectAllChildren(e);
    const seen = [e.textContent, String(getSelection())];
    getSelection().removeAllRanges();
    return seen;
  })()`);
  expect(seen).toEqual(["42", "42"]);
  const widths = `[${el("plain")}, ${el("plain-twin")}].map((e) => {
    const range = document.createRange();
    range.selectNodeContents(e);
    return range.getBoundingClientRect().width;
  })`;
  const [rolling, plain]: [number, number] = await app.eval(`(price.value = "$1,000", 0, ${widths})`);
  expect(rolling).toBe(plain);
  await release("half");
  await release("other");
  await still();
});

test("the boxes beside the text move with it", async () => {
  const before = [await left("before"), await left("after")] as const;
  await write("count", "15");
  await Bun.sleep(200);
  const half = [await left("before"), await left("after")] as const;
  expect(half[0]).toBe(before[0]);
  if (SCREENSHOTS) {
    // The text node between the digits and the box moves along.
    const at = await capture();
    const pixels = at(half[1] - 4, 270, 3, 6);
    expect(Math.max(...pixels), "the block before the box").toBeLessThan(16);
  }

  await release("count");
  await still();
  const end = await left("after");
  expect(end - before[1]).toBeGreaterThan(15);
  // Boxes stand on whole pixels, so an odd distance has its middle half a pixel off.
  expect(Math.abs(half[1] - before[1] - (end - before[1]) / 2)).toBeLessThanOrEqual(0.5);
});

test("a roll draws without styling or building more than the changed line", async () => {
  // The rows are kept from one frame to the next only after some that did not change them.
  await app.eval(`(${el("cell-0")}.animate([{ opacity: 1 }, { opacity: 0.5 }], 600), 0)`);
  await Bun.sleep(650);
  await still();
  // However slow the machine, the roll takes ten frames.
  await app.send("emulate", { frame: 40 });
  // A Wayland compositor that activates another window has this one drawn whole once, in any frame. What the roll
  // itself builds is the same in each of them, so every frame counts at its smallest.
  let built: number[] | undefined;
  for (const text of ["701", "702", "703"]) {
    const frames = await trace(`${el("cell-700")}.textContent = "${text}"`, 15);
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
  // Of 1500 spans, those near the changed one.
  expect(Math.max(...built!), built!.join(" ")).toBeLessThan(400);
});

test("a counter that changes in every frame shows its last value soon after", async () => {
  await app.eval(
    `new Promise((done) => {
    let value = 0;
    const step = () => {
      ${el("counter")}.textContent = String(++value);
      if (value < 60) requestAnimationFrame(step);
      else done(0);
    };
    requestAnimationFrame(step);
  })`,
    { await: true },
  );
  await still();
  if (!SCREENSHOTS) return;
  const rolled = (await capture())(420, 330, 180, 40);
  await app.eval(`(${el("counter")}.style.textTransition = "none", 0)`);
  await Bun.sleep(100);
  expect((await capture())(420, 330, 180, 40)).toEqual(rolled);
  expect(ink(rolled)).toBeGreaterThan(1000);
});

test.skipIf(!SCREENSHOTS)("a text changed out of sight does not roll when it is shown", async () => {
  const shown = async () => (await capture())(520, 10, 80, 100);
  const display = (value: string) => app.eval(`(${el("hidden")}.style.display = "${value}", 0)`);
  await display("none");
  await Bun.sleep(100);
  await write("hidden", "8");
  await Bun.sleep(100);
  await display("block");
  await Bun.sleep(150);
  const back = await shown();
  await app.eval(`(${el("hidden")}.style.textTransition = "none", 0)`);
  await Bun.sleep(150);
  expect(back).toEqual(await shown());
  expect(ink(back)).toBeGreaterThan(1000);
});

test("CSS.supports() and the computed style know the property", async () => {
  const computed = (id: string) => app.eval(`getComputedStyle(${el(id)}).textTransition`);
  expect(await computed("plain")).toBe("numeric 0.12s ease-out");
  expect(await computed("plain-twin")).toBe("none");
  const supports = (value: string) => app.eval(`CSS.supports("text-transition", ${JSON.stringify(value)})`);
  for (const value of ["none", "numeric 300ms", "numeric 0.4s spring(0.2)"]) expect(await supports(value)).toBe(true);
  for (const value of ["numeric", "300ms", "words 300ms", "numeric 300ms 100ms"])
    expect(await supports(value)).toBe(false);
  await app.expectNoErrors();
});
