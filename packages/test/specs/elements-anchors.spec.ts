// Children of <node-graph> that stand by the title of a node, a rectangle of its picture: a field that
// grows with it, and a note that keeps its size (crates/sk-app/examples/node_graph.rs).

import { afterAll, beforeEach, expect, setDefaultTimeout, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { EXE_SUFFIX, launch, readPng, REPO, TARGET } from "../src/index";

const EXE = join(REPO, "target", TARGET, "debug", "examples", `node_graph${EXE_SUFFIX}`);
const build = spawnSync("cargo", ["build", "-p", "sk-app", "--target", TARGET, "--example", "node_graph"], {
  cwd: REPO,
  encoding: "utf8",
  timeout: 900_000,
  windowsHide: true,
});
if (build.status !== 0) throw new Error(`building the node_graph example failed:\n${build.stderr}`);

setDefaultTimeout(60_000);

const app = await launch({
  app: "packages/test/fixtures/elements-anchors/src/main.ts",
  exe: EXE,
  window: [900, 560],
  label: "elements-anchors",
  // Longer than a slow machine takes for a screenshot.
  env: { SK_ANCHOR_REST_MS: "4000" },
});
afterAll(() => app.close());

type View = { scale: number; x: number; y: number };
const SIDES = ["x", "y", "width", "height"] as const;
type Box = Record<(typeof SIDES)[number], number>;
type Field = Box & { value: string; focused: boolean; from: number; to: number };

const { x: left, y: top } = await app.locator(".graph").boundingBox();
const dpr = Number(await app.eval("devicePixelRatio"));

/** What `js` gives, of the shape of `like`. */
async function read<T>(js: string, like: T): Promise<T> {
  const value: unknown = JSON.parse(String(await app.eval(`JSON.stringify(${js})`)));
  if (!isLike(value, like)) throw new Error(`${js} gave ${JSON.stringify(value)}`);
  return value;
}
function isLike<T>(value: unknown, like: T): value is T {
  if (typeof like !== "object" || like === null) return typeof value === typeof like;
  if (typeof value !== "object" || value === null) return false;
  if (Array.isArray(like) && !(Array.isArray(value) && value.length === like.length)) return false;
  const own = new Map<string, unknown>(Object.entries(value));
  return Object.entries(like).every(([key, wanted]) => isLike(own.get(key), wanted));
}
const BOX: Box = { x: 0, y: 0, width: 0, height: 0 };

const view = () => read<View>("page.heard.view", { scale: 0, x: 0, y: 0 });
const draws = async () => Number((await app.send("perf")).builds);
const field = () =>
  read<Field>(
    `(() => {
      const field = document.querySelector(".rename");
      const { x, y, width, height } = field.getBoundingClientRect();
      return { x, y, width, height, value: field.value, focused: document.activeElement === field,
        from: field.selectionStart, to: field.selectionEnd };
    })()`,
    { ...BOX, value: "", focused: false, from: 0, to: 0 },
  );
/** Several boxes at one moment. */
const boxes = (...of: string[]) =>
  read<Box[]>(
    `${JSON.stringify(of)}.map(at => {
      const { x, y, width, height } = document.querySelector(at).getBoundingClientRect();
      return { x, y, width, height };
    })`,
    of.map(() => BOX),
  );
const wheel = (dx: number, dy: number, ctrl = false) => app.send("wheel", { x: left + 90, y: top + 60, dx, dy, ctrl });
/** The press and the release are two inputs, as those of a mouse. */
async function click(x: number, y: number, clicks = 1) {
  for (const kind of ["down", "up"]) await app.send("mouse", { x, y, kind, clicks });
}
async function fill(text: string) {
  await app.eval("document.querySelector('.rename').select()");
  await app.locator(".rename").type(text);
}

async function until<R>(what: string, probe: () => Promise<R | null | undefined | false>): Promise<R> {
  const deadline = Date.now() + 8000;
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await Bun.sleep(20);
  }
}

/** Double-clicks the title of the first node, wherever the view shows it. */
async function openField() {
  const { scale, x, y } = await view();
  const at = [left + x + 100 * scale, top + y + 14 * scale] as const;
  await click(...at);
  await click(...at, 2);
  await until("the field and its focus", async () => (await app.locator(".rename").count()) && (await field()).focused);
  await Bun.sleep(200);
}
async function show(extra: string) {
  await app.eval(`page.show(${JSON.stringify(extra)})`);
  await until(extra, async () => (await app.locator(`.${extra}`).count()) > 0);
  await Bun.sleep(200);
}

beforeEach(async () => {
  await app.eval("page.reset()");
  await until("a graph without a field", async () => (await app.locator(".rename").count()) === 0);
  await Bun.sleep(200);
  await openField();
});

const NODE = [0, 0, 255];
const FIELD = [0, 255, 0];
const NOTE = [255, 0, 255];
const STRIPE = [0, 255, 255];

/** The first and last device column from `x` on in which `color` stands at `y`, in CSS px of the graph. */
function edges(shot: ReturnType<typeof readPng>, color: number[], x: number, y: number): [number, number] {
  const row = Math.round((top + y) * dpr);
  const found: number[] = [];
  for (let at = Math.round((left + x) * dpr); at < shot.width; at++)
    if (shot.at(at, row).every((v, i) => Math.abs(v - color[i]!) < 90)) found.push(at);
  return [found[0] ?? NaN, found.at(-1) ?? NaN];
}

async function look() {
  const path = await app.screenshot(undefined, "render_to_image");
  const [now, box] = await Promise.all([view(), field()]);
  return { shot: readPng(path), now, box };
}

/** Changes the view and looks at the frame that shows it, which no draw has repaired. */
async function caught(change: () => Promise<unknown>) {
  // The caret has the page drawn each time it blinks.
  await app.eval("document.querySelector('.rename').blur()");
  await Bun.sleep(100);
  for (let attempt = 0; attempt < 5; attempt++) {
    const before = await draws();
    await change();
    const seen = await look();
    if ((await draws()) === before) return seen;
    await Bun.sleep(250);
  }
  throw new Error("every change of the view was drawn again");
}

/** Has the page drawn, as it is once the view rests. */
async function drawn() {
  await app.send("mouse", { x: 2, y: 2, kind: "move" });
  await Bun.sleep(150);
}

/** Pans, and waits for the picture to be there. */
async function pan(dx: number, dy: number) {
  const { x, y } = await view();
  await wheel(dx, dy);
  await until("the pan", async () => {
    const now = await view();
    return Math.abs(now.x - x + dx) < 0.1 && Math.abs(now.y - y + dy) < 0.1;
  });
  await Bun.sleep(50);
}

function standsByTheTitle({ shot, now, box }: Awaited<ReturnType<typeof look>>) {
  const s = now.scale;
  expect(Math.abs(box.x - left - now.x - s)).toBeLessThan(0.6);
  expect(Math.abs(box.y - top - now.y - s)).toBeLessThan(0.6);
  expect(Math.abs(box.width - 198 * s)).toBeLessThan(0.6);
  expect(Math.abs(box.height - 28 * s)).toBeLessThan(0.6);
  // The node's border, the field's and the note, each as painted.
  const [node] = edges(shot, NODE, now.x - 6, now.y + 100 * s);
  const own = edges(shot, FIELD, now.x - 6, now.y + 15 * s);
  const note = edges(shot, NOTE, now.x - 6, now.y + 29 * s + 14);
  expect(Math.abs(own[0] - node - s * dpr)).toBeLessThan(1.6);
  expect(Math.abs(own[1] - own[0] - 198 * s * dpr)).toBeLessThan(2.6);
  expect(Math.abs(note[0] - own[0])).toBeLessThan(1.1);
  expect(note[1] - note[0] + 1).toBe(Math.round(60 * dpr));
}

test("a double click on a title puts a focused field on it", async () => {
  const box = await field();
  expect([box.x - left, box.y - top, box.width, box.height]).toEqual([25, 25, 198, 28]);
});

test("it pans and zooms with the picture in the same frame, without a draw", async () => {
  standsByTheTitle(await caught(() => wheel(-37, -21)));
  standsByTheTitle(await caught(() => wheel(0, -200, true)));
  standsByTheTitle(await caught(() => wheel(13, 9)));
  // A draw leaves it where the move put it.
  const moved = await field();
  await drawn();
  const seen = await look();
  standsByTheTitle(seen);
  for (const side of SIDES) expect(Math.abs(seen.box[side] - moved[side])).toBeLessThan(0.6);
});

test("a click, typing and a composition work in it while it is scaled", async () => {
  await wheel(0, -200, true);
  await Bun.sleep(300);
  const box = await field();
  expect(box.width).toBeGreaterThan(220);
  await fill("Wave");
  await click(box.x + 12, box.y + box.height / 2);
  await until("the caret at the start", async () => (await field()).to === 0);
  // Where the pointer finds the field is where the move put it, before any draw.
  await pan(-60, -30);
  const moved = await field();
  expect(Math.abs(moved.x - box.x - 60)).toBeLessThan(1);
  await click(moved.x + moved.width - 12, moved.y + moved.height / 2);
  await until("the caret at the end", async () => (await field()).from === 4);
  await app.locator(".rename").type("s");
  await app.send("ime", { selector: ".rename", text: "は", commit: true });
  expect((await field()).value).toBe("Wavesは");
});

for (const faded of [false, true])
  test(`it hides while its title is out of the picture${faded ? " in a group" : ""}, and keeps its focus and text`, async () => {
    await fill("Wave");
    if (faded) await app.eval("page.fade()");
    await Bun.sleep(300);
    await pan(4000, 0);
    expect(await field()).toMatchObject({ focused: true, value: "Wave" });
    await drawn();
    await app.press("s");
    await app.press("!");
    expect(await field()).toMatchObject({ focused: true, value: "Waves!" });
    await pan(-4000, 0);
    await drawn();
    const back = await look();
    expect(Math.abs(back.now.x - 24)).toBeLessThan(0.1);
    standsByTheTitle(back);
  });

test("what stands by the field stays by it", async () => {
  await show("hint");
  for (let step = 0; step < 12; step++) {
    await wheel(step % 2 ? 9 : -23, -7);
    for (let look = 0; look < 3; look++) {
      const [field, hint] = await boxes(".rename", ".hint");
      expect(Math.abs(hint!.x - field!.x - field!.width)).toBeLessThan(0.6);
      expect(Math.abs(hint!.y - field!.y - field!.height)).toBeLessThan(0.6);
    }
  }
});

test("the parts of a control are where a scaled child shows them", async () => {
  await show("panel");
  await wheel(0, -350, true);
  await Bun.sleep(300);
  const { scale } = await view();
  expect(scale).toBeGreaterThan(1.9);
  const value = (of: string) => app.eval(`document.querySelector(${JSON.stringify(of)}).value`);
  const [amount, share, scroller] = await boxes(".amount", ".share", ".scroller");
  await click(amount!.x + amount!.width - 17 * scale, amount!.y + amount!.height / 4);
  await until("a step up", async () => (await value(".amount")) === "1");
  await click(amount!.x + amount!.width - 17 * scale, amount!.y + (amount!.height * 3) / 4);
  await until("a step down", async () => (await value(".amount")) === "0");
  await click(share!.x + share!.width * 0.75, share!.y + share!.height / 2);
  expect(Math.abs(Number(await value(".share")) - 76)).toBeLessThan(4);
  const bar = [scroller!.x + scroller!.width - 4 * scale, scroller!.y + scroller!.height * 0.6] as const;
  // A bar shows, and takes a press, only for a while after its box scrolled.
  const scrolled = await until("the press to scroll", async () => {
    await app.eval("document.querySelector('.scroller').scrollTop += 1");
    await Bun.sleep(100);
    await app.send("mouse", { x: bar[0], y: bar[1], kind: "move" });
    await click(...bar);
    const now = Number(await app.eval("document.querySelector('.scroller').scrollTop"));
    return now > 100 && now;
  });
  // The middle of the thumb, 28 of the 72 px of the track, goes to the press; 648 px are out of sight.
  expect(scrolled).toBeCloseTo(((72 * 0.6 - 28 / 2) / (72 - 28)) * 648, 0);
});

test("a child taller than the window comes into sight whole, without a draw", async () => {
  await show("rows");
  let by = 2000;
  const { shot, now } = await caught(async () => {
    await wheel(0, by);
    by = 100;
  });
  const down = (y: number) => edges(shot, STRIPE, now.x + 60, y);
  for (const y of [10, 200, 400]) expect(down(y)[1] - down(y)[0] + 1).toBe(Math.round(60 * dpr));
});

test("Enter gives the node its new title", async () => {
  await fill("Renamed");
  await app.press("enter");
  await until("the field to go", async () => (await app.locator(".rename").count()) === 0);
  await openField();
  expect((await field()).value).toBe("Renamed");
  await app.expectNoErrors();
});

test("it goes with its node, which the arrow keys move", async () => {
  const now = await view();
  await click(left + now.x + 100 * now.scale, top + now.y + 90 * now.scale);
  await Bun.sleep(300);
  // A press that a draw came after is made again.
  let presses = 0;
  const { shot, box } = await caught(() => {
    presses++;
    return app.press("right");
  });
  const moved = box.x - left - now.x - now.scale;
  expect(Math.abs(moved - presses * 10 * now.scale)).toBeLessThan(0.6);
  standsByTheTitle({ shot, box, now: { ...now, x: now.x + moved } });
  await app.expectNoErrors();
});
