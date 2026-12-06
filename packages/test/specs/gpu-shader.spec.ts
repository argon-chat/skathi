import { afterAll, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, readdirSync, rmSync } from "node:fs";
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
  return got as Record<string, unknown>;
}

interface ShaderSetStats {
  blobPipelines: number;
  wgslPipelines: number;
  fallbacks: number;
}

/** A standalone Vulkan device: on Windows the shared one is the renderer's D3D12 device. */
const VULKAN = { SK_GPU_SHARED: "0", SK_GPU_BACKEND: "vulkan", SK_GPU_PASSTHROUGH: "1" };

/** The fixture's results and how its two pipelines were made. */
async function checked(options: Parameters<typeof launch>[0]) {
  const app = await launch(options);
  apps.push(app);
  const got = await check(app);
  const stats = ((await app.send("mem", {})) as { webgpuShaderSets: ShaderSetStats }).webgpuShaderSets;
  await app.close();
  return { got, stats };
}

const FROM_BLOBS: ShaderSetStats = { blobPipelines: 2, wgslPipelines: 0, fallbacks: 0 };
const FROM_WGSL: ShaderSetStats = { blobPipelines: 0, wgslPipelines: 2, fallbacks: 0 };

test.skipIf(!WEBGPU || process.platform === "darwin")(
  "SPIR-V blobs on Vulkan give what the WGSL gives, and SK_GPU_PASSTHROUGH=0 runs the WGSL",
  async () => {
    const entry = join(FIXTURE, "src", "main.ts");
    const dist = join(WORK_DIR, "gpu-shader", `blobs-${process.pid}`);
    dirs.push(dist);
    const built = spawnSync("bun", ["--no-install", "build.ts", entry, dist], {
      cwd: join(REPO, "packages", "cli"),
      env: { ...process.env, SK_SHADER_BLOBS: "spirv" },
      encoding: "utf8",
    });
    expect(built.status, `${built.stdout}${built.stderr}`).toBe(0);
    const spv = readdirSync(join(dist, "shaders"), { recursive: true }).filter((f) => String(f).endsWith(".spv"));
    expect(spv.length).toBeGreaterThan(0);

    const run = (env: Record<string, string>, label: string) =>
      checked({ app: entry, dist, window: [320, 240], label, env: { ...VULKAN, ...env } });
    const blobs = await run({}, "gpu-shader-blobs");
    const wgsl = await run({ SK_GPU_PASSTHROUGH: "0" }, "gpu-shader-wgsl");
    expect(blobs.got).toEqual(wgsl.got);
    expect(blobs.stats).toEqual(FROM_BLOBS);
    expect(wgsl.stats).toEqual(FROM_WGSL);
  },
  T,
);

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
  "a built app loads the same shader sets, and its SPIR-V blobs, from its payload",
  async () => {
    const appDir = join(WORK_DIR, "gpu-shader", `app-${process.pid}`);
    dirs.push(appDir);
    mkdirSync(appDir, { recursive: true });
    cpSync(FIXTURE, appDir, { recursive: true });
    // A host from this tree: an installed workload may predate loadShader.
    const host = await featureExe({ features: ["prod"] });
    const p = await packagedExe({ app: appDir, host, label: "gpu-shader-packaged", shaderBlobs: "spirv" });
    const packaged = { app: "gpu-shader", exe: p.exe, packaged: p.name };
    const plain = await checked({ ...packaged, label: "gpu-shader-packaged" });
    if (process.platform === "darwin") return;
    const vulkan = await checked({ ...packaged, label: "gpu-shader-packaged-vulkan", env: VULKAN });
    expect(vulkan.got).toEqual(plain.got);
    expect(vulkan.stats).toEqual(FROM_BLOBS);
    // The renderer's D3D12 device runs no SPIR-V.
    if (process.platform === "win32") expect(plain.stats).toEqual(FROM_WGSL);
  },
  20 * 60_000,
);
