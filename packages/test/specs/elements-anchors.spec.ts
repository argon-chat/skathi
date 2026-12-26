// Children of <node-graph> that stand by the title of a node, a rectangle of its picture: a field that
// grows with it, and a note that keeps its size (crates/sk-app/examples/node_graph.rs).

import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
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
});
afterAll(() => app.close());

type View = { scale: number; x: number; y: number };

const { x: left, y: top } = await app.locator(".graph").boundingBox();
const dpr = Number(await app.eval("devicePixelRatio"));
await app.eval(`globalThis.view = { scale: 1, x: 24, y: 24 };
  document.querySelector(".graph").addEventListener("view", e => view = e.detail);`);

const view = async () => JSON.parse(String(await app.eval("JSON.stringify(view)"))) as View;
const draws = async () => Number((await app.send("perf")).builds);
const field = async () =>
  JSON.parse(
    String(
      await app.eval(`(() => {
        const field = document.querySelector(".rename");
        const { x, y, width, height } = field.getBoundingClientRect();
        return JSON.stringify({ x, y, width, height, value: field.value, focused: document.activeElement === field,
          from: field.selectionStart, to: field.selectionEnd });
      })()`),
    ),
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

const NODE = [0, 0, 255];
const FIELD = [0, 255, 0];
const NOTE = [255, 0, 255];

/** The first and last device column from `x` on in which `color` stands at `y`, in CSS px of the graph. */
function edges(shot: ReturnType<typeof readPng>, color: number[], x: number, y: number): [number, number] {
  const row = Math.round((top + y) * dpr);
  const found: number[] = [];
  for (let at = Math.round((left + x) * dpr); at < shot.width; at++)
    if (shot.at(at, row).every((v, i) => Math.abs(v - color[i]!) < 90)) found.push(at);
  return [found[0] ?? NaN, found.at(-1) ?? NaN];
}

/** Changes the view and looks at the frame that shows it, before a draw had the time to repair it. */
async function caught(change: () => Promise<unknown>) {
  for (let attempt = 0; attempt < 5; attempt++) {
    const before = await draws();
    await change();
    const [path, now, box, after] = await Promise.all([
      app.screenshot(undefined, "render_to_image"),
      view(),
      field(),
      draws(),
    ]);
    if (after === before) return { shot: readPng(path), now, box };
    await Bun.sleep(250);
  }
  throw new Error("every change of the view was drawn again");
}

function standsByTheTitle({ shot, now, box }: Awaited<ReturnType<typeof caught>>) {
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
  await click(left + 124, top + 38);
  await click(left + 124, top + 38, 2);
  const box = await until("the field", async () => (await app.locator(".rename").count()) && field());
  await until("its focus", async () => (await field()).focused);
  expect([box.x - left, box.y - top, box.width, box.height]).toEqual([25, 25, 198, 28]);
});

test("it pans and zooms with the picture in the same frame, without a draw", async () => {
  await Bun.sleep(300);
  standsByTheTitle(await caught(() => wheel(-37, -21)));
  standsByTheTitle(await caught(() => wheel(0, -200, true)));
  standsByTheTitle(await caught(() => wheel(13, 9)));
  // A draw leaves it where the move put it.
  const moved = await field();
  await Bun.sleep(400);
  const drawn = await field();
  for (const side of ["x", "y", "width", "height"]) expect(Math.abs(drawn[side] - moved[side])).toBeLessThan(0.6);
});

test("a click, typing and a composition work in it while it is scaled", async () => {
  const box = await field();
  expect(box.width).toBeGreaterThan(220);
  await fill("Wave");
  await click(box.x + 12, box.y + box.height / 2);
  await until("the caret at the start", async () => (await field()).to === 0);
  // Where the pointer finds the field is where the move put it, before any draw.
  const { box: moved } = await caught(() => wheel(-60, -30));
  await click(moved.x + moved.width - 12, moved.y + moved.height / 2);
  await until("the caret at the end", async () => (await field()).from === 4);
  await app.locator(".rename").type("s");
  await app.send("ime", { selector: ".rename", text: "は", commit: true });
  expect((await field()).value).toBe("Wavesは");
});

test("it hides while its title is out of the picture, and keeps its focus and text", async () => {
  const before = await view();
  const gone = await caught(() => wheel(4000, 0));
  expect(gone.box).toMatchObject({ focused: true, value: "Wavesは" });
  await Bun.sleep(300);
  await app.locator(".rename").type("!");
  expect(await field()).toMatchObject({ focused: true, value: "Wavesは!" });
  const back = await caught(() => wheel(-4000, 0));
  expect(back.now.x).toBeCloseTo(before.x, 1);
  standsByTheTitle(back);
});

test("Enter gives the node its new title", async () => {
  await fill("Renamed");
  await app.press("enter");
  await until("the field to go", async () => (await app.locator(".rename").count()) === 0);
  const now = await view();
  await click(left + now.x + 100 * now.scale, top + now.y + 14 * now.scale);
  await click(left + now.x + 100 * now.scale, top + now.y + 14 * now.scale, 2);
  await until("the field", async () => (await app.locator(".rename").count()) && field());
  expect((await field()).value).toBe("Renamed");
  await app.expectNoErrors();
});

test("it goes with its node, which the arrow keys move", async () => {
  const now = await view();
  await click(left + now.x + 100 * now.scale, top + now.y + 90 * now.scale);
  await Bun.sleep(300);
  const { shot, box } = await caught(() => app.press("right"));
  const moved = box.x - left - now.x - now.scale;
  // A press is ten of the graph, and one that a draw came after is made again.
  const presses = Math.round(moved / now.scale / 10);
  expect(presses).toBeGreaterThan(0);
  expect(Math.abs(moved - presses * 10 * now.scale)).toBeLessThan(0.6);
  standsByTheTitle({ shot, box, now: { ...now, x: now.x + moved } });
  await app.expectNoErrors();
});
