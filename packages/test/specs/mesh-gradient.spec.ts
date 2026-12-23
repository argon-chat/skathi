import { afterAll, expect, setDefaultTimeout, test } from "bun:test";
import { launch, readPng, SCREENSHOTS } from "../src/index";

setDefaultTimeout(30_000);

const app = await launch({
  app: "packages/test/fixtures/mesh-gradient/src/main.ts",
  window: [610, 370],
  label: "mesh-gradient",
});
afterAll(() => app.close());

type Rgb = readonly [number, number, number];
const RED: Rgb = [255, 0, 0];
const BLUE: Rgb = [0, 0, 255];
const LIME: Rgb = [0, 255, 0];
const WHITE: Rgb = [255, 255, 255];

/** Reads the pixel `dx`, `dy` CSS pixels into the box of `#id`. */
async function capture() {
  const shot = readPng(await app.screenshot());
  const scale = shot.width / 610;
  const boxes: Record<string, { x: number; y: number }> = await app.eval(`Object.fromEntries(
    [...document.querySelectorAll(".cell")].map((e) => [e.id, { x: parseFloat(e.style.left), y: parseFloat(e.style.top) }]))`);
  return (id: string, dx: number, dy: number): Rgb => {
    const box = boxes[id]!;
    const [r, g, b] = shot.at(Math.floor((box.x + dx + 0.5) * scale), Math.floor((box.y + dy + 0.5) * scale));
    return [r, g, b];
  };
}

function shows(at: Awaited<ReturnType<typeof capture>>, id: string, want: Rgb, dx: number, dy: number, within = 12) {
  const got = at(id, dx, dy);
  const off = Math.max(...got.map((v, i) => Math.abs(v - want[i]!)));
  expect(off, `${id} at ${dx},${dy}: ${got} instead of ${want}`).toBeLessThanOrEqual(within);
}

const image = (id: string, property = "backgroundImage"): Promise<string> =>
  app.eval(`getComputedStyle(document.getElementById("${id}")).${property}`);

test.skipIf(!SCREENSHOTS)("a mesh fills its box, tiles and is cut to the shape", async () => {
  let at = await capture();
  // The page can be drawn before the image of `stack` is decoded.
  for (const deadline = Date.now() + 10_000; Date.now() < deadline; at = await capture()) {
    if (at("stack", 0, 50)[0] < 200) break;
    await Bun.sleep(50);
  }
  shows(at, "moved", RED, 1, 1);
  shows(at, "moved", BLUE, 70, 30);
  shows(at, "moved", LIME, 50, 98);
  for (const [x, y] of [
    [25, 0],
    [75, 50],
  ] as const) {
    shows(at, "tiled", RED, x, y);
    shows(at, "tiled", BLUE, x, y + 49);
  }
  shows(at, "rounded", WHITE, 5, 5, 0);
  shows(at, "rounded", RED, 50, 3);
  shows(at, "alpha", WHITE, 50, 0);
  shows(at, "alpha", [255, 127, 127], 50, 50);
  shows(at, "alpha", RED, 50, 99);
  shows(at, "stack", [51, 102, 153], 0, 50);
  shows(at, "stack", RED, 99, 50);
  shows(at, "generated", RED, 50, 0);
  shows(at, "generated", BLUE, 50, 99);
});

test.skipIf(!SCREENSHOTS)("positions take lengths and follow zoom", async () => {
  const at = await capture();
  for (const id of ["lengths", "zoomed"]) {
    shows(at, id, RED, 22, 12);
    shows(at, id, RED, 77, 87);
    shows(at, id, WHITE, 17, 50, 0);
    shows(at, id, WHITE, 50, 7, 0);
    shows(at, id, WHITE, 82, 92, 0);
  }
});

test.skipIf(!SCREENSHOTS)("a mesh masks an element and fills its text", async () => {
  const at = await capture();
  shows(at, "mask", BLUE, 0, 50);
  shows(at, "mask", [127, 127, 255], 50, 50);
  shows(at, "mask", WHITE, 99, 50);
  shows(at, "mask-boxes", BLUE, 50, 50);
  shows(at, "mask-boxes", WHITE, 17, 50, 0);
  shows(at, "text-fill", RED, 1, 50, 20);
  shows(at, "text-fill", BLUE, 98, 50, 20);
});

test("transitions and scripts move points and colors", async () => {
  await app.eval(`document.getElementById("fade").classList.add("on")`);
  expect(await image("fade")).toMatch(
    /^mesh-gradient\(2 2, rgb\(12\d, 0, 12\d\) (9\.\d+|10(\.\d+)?)% 0%, rgb\(12\d, 0, 12\d\) 100% 0%, /,
  );
  await app.eval(`(() => {
    const mesh = (color) => "mesh-gradient(2 2, " + Array(4).fill(color).join(", ") + ")";
    const animation = document.getElementById("script").animate(
      [{ backgroundImage: mesh("red") }, { backgroundImage: mesh("blue") }],
      { duration: 1000, fill: "both" },
    );
    animation.pause();
    animation.currentTime = 500;
  })()`);
  expect(await image("script")).toStartWith("mesh-gradient(2 2, rgb(128, 0, 128) 0% 0%, ");
  if (!SCREENSHOTS) return;
  const at = await capture();
  shows(at, "fade", [127, 0, 127], 50, 50);
  shows(at, "fade", WHITE, 4, 50, 0);
  shows(at, "script", [127, 0, 127], 50, 50);
});

test("an animated mesh repaints without a build or a layout", async () => {
  interface Frame {
    build?: { elements: number };
    draw?: { n: number };
  }
  const deadline = Date.now() + 15_000;
  for (;;) {
    await app.send("trace", { op: "start" });
    await Bun.sleep(300);
    const { frames }: { frames: Frame[] } = await app.send("trace", { op: "stop", frames: true });
    const drawn = frames.filter((frame) => (frame.draw?.n ?? 0) > 0);
    if (drawn.length > 3 && drawn.every((frame) => !frame.build)) break;
    if (Date.now() > deadline) throw new Error(`frames were built: ${JSON.stringify(frames.slice(0, 5))}`);
  }
  if (!SCREENSHOTS) return;
  const position = async () => {
    const at = await capture();
    const blue = Array.from({ length: 100 }, (_, x) => at("keyframes", x, 50)[2]);
    return blue.indexOf(Math.max(...blue));
  };
  const seen = new Set<number>();
  while (seen.size < 3 && Date.now() < deadline) seen.add(await position());
  expect(seen.size, "the point does not move on screen").toBeGreaterThanOrEqual(3);
});

test("CSS.supports() and the computed style know the function", async () => {
  expect(await image("moved")).toBe(
    "mesh-gradient(3 3, rgb(255, 0, 0) 0% 0%, rgb(255, 0, 0) 50% 0%, rgb(255, 0, 0) 100% 0%, " +
      "rgb(255, 0, 0) 0% 50%, rgb(0, 0, 255) 70% 30%, rgb(0, 255, 0) 100% 50%, " +
      "rgb(0, 255, 0) 0% 100%, rgb(0, 255, 0) 50% 100%, rgb(0, 255, 0) 100% 100%)",
  );
  expect(await image("mask", "maskImage")).toStartWith("mesh-gradient(2 2, rgb(0, 0, 0) 0% 0%, rgba(0, 0, 0, 0) ");
  expect(await image("script", "maskImage")).toBe("none");
  const supports = (property: string, value: string): Promise<boolean> =>
    app.eval(`CSS.supports(${JSON.stringify(property)}, ${JSON.stringify(value)})`);
  for (const property of ["background", "background-image", "mask", "mask-image"]) {
    expect(await supports(property, "mesh-gradient(2 2 in oklab, red, blue 100% 10%, lime, white)")).toBe(true);
    expect(await supports(property, "mesh-gradient(2 2, red, blue, lime)")).toBe(false);
    expect(await supports(property, "mesh-gradient(1 2, red, blue)")).toBe(false);
  }
});
