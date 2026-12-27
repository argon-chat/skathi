import { afterAll, beforeAll, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { changedRegion, EXE_SUFFIX, launch, readPng, REPO, TARGET, type SkApp } from "../src/index";

const EXE = join(REPO, "target", TARGET, "debug", "examples", `node_graph${EXE_SUFFIX}`);
const build = spawnSync("cargo", ["build", "-p", "sk-app", "--target", TARGET, "--example", "node_graph"], {
  cwd: REPO,
  encoding: "utf8",
  timeout: 900_000,
  windowsHide: true,
});
if (build.status !== 0) throw new Error(`building the node_graph example failed:\n${build.stderr}`);

const T = 60_000;
type Counted = { paints: number; images: number };

let app: SkApp;
beforeAll(async () => {
  app = await launch({
    app: "packages/test/fixtures/elements-pictures/src/main.ts",
    exe: EXE,
    window: [600, 300],
    label: "elements-pictures",
    env: { NODE_GRAPH_PROBE: "1" },
  });
  await app.locator(".probe").waitFor();
}, T);
afterAll(() => app.close());

const set = (attributes: Record<string, string>) => app.eval(`set(${JSON.stringify(attributes)})`);
const shot = async () => readPng(await app.screenshot());
const counted = async () => JSON.parse(String(await app.eval("JSON.stringify(counted)"))) as Counted | null;

async function until<R>(what: string, probe: () => Promise<R | null | undefined | false>): Promise<R> {
  const deadline = Date.now() + 8000;
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await Bun.sleep(30);
  }
}

/** How much the brightness of the text changes from pixel to pixel. A blur lowers it. */
async function edges(image: ReturnType<typeof readPng>): Promise<number> {
  const scale = Number(await app.eval("devicePixelRatio"));
  let sum = 0;
  for (let y = Math.round(60 * scale); y < image.height - 1; y++)
    for (let x = 0; x < image.width - 1; x++) {
      const [here, right, below] = [image.at(x, y)[1], image.at(x + 1, y)[1], image.at(x, y + 1)[1]];
      sum += (here - right) ** 2 + (here - below) ** 2;
    }
  return sum;
}

test(
  "text that follows a zoom closely is as sharp after the last step as once it rests",
  async () => {
    // A rest that never comes keeps the frame after the last step on screen.
    await set({ step: "1.02", rest: "100000" });
    for (let scale = 1.2; scale < 1.48; scale += 0.02) {
      await set({ scale: String(scale) });
      await Bun.sleep(16);
    }
    await set({ scale: "1.48" });
    // The letters are made anew over some frames, a little different from those of the last step. Each
    // frame makes some of them until all are done, so half a second without a change is the end.
    const settled = (from?: Awaited<ReturnType<typeof shot>>) => {
      let last = from;
      return until("the text to settle", async () => {
        const now = await shot();
        const same = last && !changedRegion(last, now, 0) && (!from || changedRegion(from, now, 0));
        last = now;
        if (same) return now;
        await Bun.sleep(500);
        return null;
      });
    };
    const moving = await settled();
    await set({ rest: "1" });
    const resting = await settled(moving);
    expect((await edges(moving)) / (await edges(resting))).toBeGreaterThan(0.95);
  },
  T,
);

test(
  "an image comes from another thread, changes without a new picture and gives its memory back",
  async () => {
    const scale = Number(await app.eval("devicePixelRatio"));
    const at = async (x: number, y: number) => (await shot()).at(Math.round(x * scale), Math.round(y * scale)).join();
    const [red, blue, none] = ["255,0,0", "0,0,255", "0,0,0"];
    const images = (wanted: (bytes: number) => boolean) =>
      until("the memory of the images", async () => {
        const now = await counted();
        return now && wanted(now.images) && now;
      });

    await set({ image: "load" });
    await until("the image", async () => (await at(20, 20)) === red);
    expect(await at(40, 20)).toBe(red);
    const loaded = await images((bytes) => bytes > 0);

    await set({ image: "change" });
    await until("the change", async () => (await at(40, 20)) === blue);
    expect(await at(20, 20)).toBe(red);
    expect(await at(40, 40)).toBe(red);
    expect((await counted())?.paints).toBe(loaded.paints);

    await set({ image: "release" });
    await until("the image to go", async () => (await at(20, 20)) === none);
    expect((await images((bytes) => bytes === 0)).paints).toBe(loaded.paints);

    for (const _ of [1, 2, 3]) {
      await set({ image: "load" });
      expect((await images((bytes) => bytes > 0)).images).toBe(loaded.images);
      await app.eval("counted = null; show(false)");
      await set({ image: "" });
      await app.eval("show(true)");
      await images((bytes) => bytes === 0);
    }

    await set({ image: "load" });
    await images((bytes) => bytes > 0);
    await set({ image: "drop" });
    await images((bytes) => bytes === 0);
    await app.expectNoErrors();
  },
  T,
);

test(
  "a large image comes to a window that asks for no frame",
  async () => {
    const scale = Number(await app.eval("devicePixelRatio"));
    await set({ still: "", image: "" });
    await Bun.sleep(500);
    await set({ image: "large" });
    // Any command would bring a frame of its own, so there is none before the one that looks.
    await Bun.sleep(5000);
    const [red, green, blue] = (await shot()).at(Math.round(30 * scale), Math.round(30 * scale));
    expect([red, green, blue]).toEqual([255, 0, 0]);
    await app.expectNoErrors();
  },
  T,
);
