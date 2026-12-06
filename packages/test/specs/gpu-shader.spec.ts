import { afterAll, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { buildsBlobs } from "../../cli/effects/gpu-shader";
import { resolveCompiler } from "../../cli/effects/redslangc";
import { EDITION, featureExe, launch, needs, packagedExe, REPO, type SkApp, WORK_DIR } from "../src/index";

const T = 120_000;
const WEBGPU = await needs("webgpu");
const compiler = (await resolveCompiler().catch(() => null))?.path ?? null;
/** Whether redslangc builds DXIL here: it does not on Windows arm64. */
const DXIL = process.platform === "win32" && compiler !== null && (await buildsBlobs(compiler, "dxil"));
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
  // The same vertex stage with fragment stages that read less of its outputs.
  const row = (key: string, at: number) => (got[key] as number[]).slice(at * 4, at * 4 + 4);
  for (const [at, red, alpha] of [
    [0, 128, 0],
    [3, 255, 255],
  ] as const) {
    expect(near(row("shaded", at), [red, 128, 0, alpha])).toBe(true);
    expect(near(row("colored", at), [0, 128, red, 255])).toBe(true);
  }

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
const VULKAN = {
  SK_GPU_SHARED: "0",
  SK_GPU_BACKEND: "vulkan",
  SK_GPU_PASSTHROUGH: "1",
};

/** The fixture's results and how its two pipelines were made. */
async function checked(options: Parameters<typeof launch>[0]) {
  const app = await launch(options);
  apps.push(app);
  const got = await check(app);
  const stats = ((await app.send("mem", {})) as { webgpuShaderSets: ShaderSetStats }).webgpuShaderSets;
  await app.close();
  return { got, stats };
}

/** Three render pipelines and a compute pipeline. */
const FROM_BLOBS: ShaderSetStats = {
  blobPipelines: 4,
  wgslPipelines: 0,
  fallbacks: 0,
};
const FROM_WGSL: ShaderSetStats = {
  blobPipelines: 0,
  wgslPipelines: 4,
  fallbacks: 0,
};

const ENTRY = join(FIXTURE, "src", "main.ts");

/** The fixture as `sk dev` builds it with `SK_SHADER_BLOBS=blobs`; the blob files of `ext` it holds. */
function devBuild(blobs: string, ext: string) {
  const dist = join(WORK_DIR, "gpu-shader", `${blobs}-${process.pid}`);
  dirs.push(dist);
  const built = spawnSync("bun", ["--no-install", "build.ts", ENTRY, dist], {
    cwd: join(REPO, "packages", "cli"),
    env: { ...process.env, SK_SHADER_BLOBS: blobs },
    encoding: "utf8",
  });
  expect(built.status, `${built.stdout}${built.stderr}`).toBe(0);
  const files = readdirSync(join(dist, "shaders"), { recursive: true }).filter((f) => String(f).endsWith(ext));
  return { dist, files };
}

test.skipIf(!WEBGPU || process.platform === "darwin")(
  "SPIR-V blobs on Vulkan give what the WGSL gives, and SK_GPU_PASSTHROUGH=0 runs the WGSL",
  async () => {
    const { dist, files } = devBuild("spirv", ".spv");
    expect(files.length).toBeGreaterThan(0);

    const run = (env: Record<string, string>, label: string) =>
      checked({
        app: ENTRY,
        dist,
        window: [320, 240],
        label,
        env: { ...VULKAN, ...env },
      });
    const blobs = await run({}, "gpu-shader-blobs");
    const wgsl = await run({ SK_GPU_PASSTHROUGH: "0" }, "gpu-shader-wgsl");
    expect(blobs.got).toEqual(wgsl.got);
    expect(blobs.stats).toEqual(FROM_BLOBS);
    expect(wgsl.stats).toEqual(FROM_WGSL);
  },
  T,
);

test.skipIf(!WEBGPU || process.platform !== "win32" || !DXIL)(
  "DXIL blobs on the renderer's D3D12 device give what the WGSL gives, and SK_GPU_PASSTHROUGH=0 runs the WGSL",
  async () => {
    const { dist } = devBuild("dxil", ".dxil");
    // A vertex blob per set of locations a fragment stage reads; reading them all is the all-outputs blob.
    const set = JSON.parse(readFileSync(join(dist, "shaders", "src", "shaders", "triangle.json"), "utf8")) as {
      blobs: Array<{
        entryPoint: string;
        pipeline: { fragmentInputs?: number[] | null };
        file: string;
      }>;
    };
    const vertex = set.blobs
      .filter((b) => b.entryPoint === "vertexMain")
      .map((b) => [b.pipeline.fragmentInputs, b.file]);
    expect(vertex).toEqual([
      [[0, 1], "src/shaders/triangle.vertexMain.dxil"],
      [[0], "src/shaders/triangle.vertexMain.1.dxil"],
      [null, "src/shaders/triangle.vertexMain.dxil"],
    ]);

    const run = (env: Record<string, string>, label: string) =>
      checked({
        app: ENTRY,
        dist,
        window: [320, 240],
        label,
        env: { SK_GPU_PASSTHROUGH: "1", ...env },
      });
    const blobs = await run({}, "gpu-shader-dxil");
    const wgsl = await run({ SK_GPU_PASSTHROUGH: "0" }, "gpu-shader-dxil-wgsl");
    expect(blobs.got).toEqual(wgsl.got);
    expect(blobs.stats).toEqual(FROM_BLOBS);
    expect(wgsl.stats).toEqual(FROM_WGSL);
  },
  T,
);

test.skipIf(!WEBGPU)(
  "in dev, a .slang import renders and computes through loadShader, its bind groups and its structs",
  async () => {
    const app = await launch({
      app: ENTRY,
      window: [320, 240],
      label: "gpu-shader",
    });
    apps.push(app);
    await check(app);
  },
  T,
);

test.skipIf(!WEBGPU || EDITION !== "desktop")(
  "a built app loads the same shader sets, and the blobs of its platform, from its payload",
  async () => {
    const appDir = join(WORK_DIR, "gpu-shader", `app-${process.pid}`);
    dirs.push(appDir);
    mkdirSync(appDir, { recursive: true });
    cpSync(FIXTURE, appDir, { recursive: true });
    // A host from this tree: an installed workload may predate loadShader.
    const host = await featureExe({ features: ["prod"] });
    const asked = process.env.SK_SHADER_BLOBS;
    delete process.env.SK_SHADER_BLOBS;
    const p = await packagedExe({
      app: appDir,
      host,
      label: "gpu-shader-packaged",
    }).finally(() => {
      if (asked !== undefined) process.env.SK_SHADER_BLOBS = asked;
    });
    const packaged = { app: "gpu-shader", exe: p.exe, packaged: p.name };
    const plain = await checked({
      ...packaged,
      label: "gpu-shader-packaged",
      env: { SK_GPU_PASSTHROUGH: "1" },
    });
    if (process.platform === "darwin") return;
    const vulkan = await checked({
      ...packaged,
      label: "gpu-shader-packaged-vulkan",
      env: VULKAN,
    });
    expect(vulkan.got).toEqual(plain.got);
    if (process.platform !== "win32") {
      expect(vulkan.stats).toEqual(FROM_BLOBS);
      return;
    }
    // A Windows build packs DXIL for the renderer's D3D12 device, and no SPIR-V.
    expect(plain.stats).toEqual(DXIL ? FROM_BLOBS : FROM_WGSL);
    expect(vulkan.stats).toEqual(FROM_WGSL);
    const wgsl = await checked({
      ...packaged,
      label: "gpu-shader-packaged-wgsl",
      env: { SK_GPU_PASSTHROUGH: "0" },
    });
    expect(wgsl.got).toEqual(plain.got);
    expect(wgsl.stats).toEqual(FROM_WGSL);
  },
  20 * 60_000,
);
