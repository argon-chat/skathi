import { afterAll, expect, test } from "bun:test";
import { cpSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { EDITION, featureExe, launch, needs, packagedExe, REPO, type SkApp, WORK_DIR } from "../src/index";

const T = 120_000;
const WEBGPU = await needs("webgpu");
const FIXTURE = join(REPO, "packages", "test", "fixtures", "gpu-shader");

const apps: SkApp[] = [];
const dirs: string[] = [];
afterAll(async () => {
  for (const app of apps) await app.close();
  for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
});

async function check(app: SkApp) {
  await app.locator("#ready").waitFor();
  await app.eval("__SK_TEST_GPU_SHADER__.start(); 1");
  let raw = "null";
  for (const until = Date.now() + 30_000; raw === "null" && Date.now() < until; await Bun.sleep(50)) {
    raw = String(await app.eval("String(__SK_TEST_GPU_SHADER__.state.result)"));
  }
  const got = JSON.parse(raw);
  expect(got.failed).toBeUndefined();
  expect(got.validation).toBeNull();
  expect(got.layouts).toEqual(["frame", "surface"]);

  // The top row of 4: the first instance covers the right half, the second the left half at half the red.
  const near = (a: number[], b: number[]) => a.every((v, i) => Math.abs(v - b[i]!) <= 1);
  const pixels = [0, 1, 2, 3].map((i) => got.row.slice(i * 4, i * 4 + 4));
  for (const p of pixels.slice(0, 2)) expect(near(p, [128, 64, 0, 255])).toBe(true);
  for (const p of pixels.slice(2)) expect(near(p, [255, 64, 0, 255])).toBe(true);

  expect(got.size).toEqual([8, 4]);
  const [width, height] = got.size as [number, number];
  expect(got.cells).toEqual(
    Array.from({ length: width * height }, (_, i) => 7 + (i % width) + Math.floor(i / width) * 100),
  );
  expect(got.lastTexel).toEqual([width - 1, height - 1, 255, 255]);
  expect(got.missing).toBe("NotFoundError");
}

test.skipIf(!WEBGPU)(
  "in dev, a .slang import renders and computes through loadShader, its bind groups and its structs",
  async () => {
    const app = await launch({ app: join(FIXTURE, "src", "main.ts"), window: [320, 240], label: "gpu-shader" });
    apps.push(app);
    await check(app);
  },
  T,
);

test.skipIf(!WEBGPU || EDITION !== "desktop")(
  "a built app loads the same shader sets from its payload",
  async () => {
    const appDir = join(WORK_DIR, "gpu-shader", `app-${process.pid}`);
    dirs.push(appDir);
    mkdirSync(appDir, { recursive: true });
    cpSync(FIXTURE, appDir, { recursive: true });
    // A host from this tree: an installed workload may predate loadShader.
    const host = await featureExe({ features: ["prod"] });
    const p = await packagedExe({ app: appDir, host, label: "gpu-shader-packaged" });
    const app = await launch({ app: "gpu-shader", exe: p.exe, packaged: p.name, label: "gpu-shader-packaged" });
    apps.push(app);
    await check(app);
  },
  20 * 60_000,
);
