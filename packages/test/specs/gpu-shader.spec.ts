import { afterAll, expect } from "bun:test";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { buildsBlobs } from "../../cli/effects/gpu-shader";
import { resolveCompiler } from "../../cli/effects/redslangc";
import { EDITION, featureExe, launch, packagedExe, REPO, type SkApp, WORK_DIR } from "../src/index";
import { requires, webgpu } from "./_capabilities";

const T = 120_000;
const native = await webgpu();
const vulkan = await webgpu({ backend: "vulkan" });
const compiler = (await resolveCompiler().catch(() => null))?.path ?? null;
/** Whether redslangc builds DXIL here: it does not on Windows arm64. */
const DXIL = process.platform === "win32" && compiler !== null && (await buildsBlobs(compiler, "dxil"));
/** Whether redslangc builds metallib here: it needs the Metal toolchain. */
const METAL = process.platform === "darwin" && compiler !== null && (await buildsBlobs(compiler, "metallib"));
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
  // Every workgroup of `stamp` ran, each invocation at its own texel.
  expect(got.stamped).toEqual(
    Array.from({ length: width * height }, (_, i) => [i % width, Math.floor(i / width), 7, 255]).flat(),
  );
  expect(got.missing).toBe("NotFoundError");

  // The fullscreen pass: uv across the target, the source at the same pixel, and the defaults the writer starts from.
  const unit = (n: number) => Math.round(((n + 0.5) / 4) * 255);
  for (let i = 0; i < 16; i++) {
    const [x, y] = [i % 4, Math.floor(i / 4)];
    expect(near((got.graded as number[]).slice(i * 4, i * 4 + 4), [unit(x), 16 * i, 128, unit(y)])).toBe(true);
    // The pass bound its parameters as a writer; half the gain, uploaded, halves the blue.
    expect(near((got.regraded as number[]).slice(i * 4, i * 4 + 4), [unit(x), 16 * i, 64, unit(y)])).toBe(true);
  }
  expect(got.sameBuffer).toBe(true);
  // The kernel: every cell of the 6x3 grid once, nothing past it, and the library's conversions within float error.
  expect(got.dispatch).toEqual([2, 2, 1]);
  // Workgroups of 4x2x1: a fractional size rounds up first, and a missing size is 1.
  expect(got.dispatchRounded).toEqual([
    [2, 2, 2],
    [3, 1, 1],
    [0, 1, 1],
  ]);
  expect(got.dispatchRefused).toBe("TypeError");
  // Each loaded shader has the stages of its own kind of pass, and only a kernel has dispatchSize.
  expect(got.kernelHas).toEqual(["dispatchSize", "compute"]);
  expect(got.passHas).toEqual(["vertex", "fragment"]);
  // Per kernel, cells whose response to a lone texel misses its published weights.
  expect(got.impulseMisses).toEqual([0, 0, 0, 0, 0, 0, 0, 0]);
  expect(got.probed).toEqual(
    Array.from({ length: 64 }, (_, i) => (i < 18 ? (i % 6) + 100 * Math.floor(i / 6) + 1 : 0)),
  );
  // Cells whose depth, normal, packing, grid, filter-kernel and tone/colour/phase checks miss.
  expect(got.misses).toEqual([0, 0, 0, 0, 0, 0]);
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

/** The platform's own device, whatever backend the runner's shell names. */
const OWN: Record<string, string> = process.platform === "darwin" ? { SK_GPU_BACKEND: "metal" } : {};

/** The fixture's results and how its pipelines were made. */
async function checked(options: Parameters<typeof launch>[0]) {
  const app = await launch(options);
  apps.push(app);
  const got = await check(app);
  const stats = ((await app.send("mem", {})) as { webgpuShaderSets: ShaderSetStats }).webgpuShaderSets;
  await app.close();
  return { got, stats };
}

/** Four render pipelines (one of them the fullscreen pass) and three compute pipelines (one the kernel). */
const FROM_BLOBS: ShaderSetStats = {
  blobPipelines: 7,
  wgslPipelines: 0,
  fallbacks: 0,
};
const FROM_WGSL: ShaderSetStats = {
  blobPipelines: 0,
  wgslPipelines: 7,
  fallbacks: 0,
};
/**
 * `fillCells` and the kernel write storage buffers, whose sizes Metal gives no passthrough module: they have no
 * metallib. The fullscreen pass takes no vertex buffers and binds no storage buffer, so both its stages do.
 */
const FROM_METALLIB: ShaderSetStats = {
  blobPipelines: 5,
  wgslPipelines: 2,
  fallbacks: 0,
};

const ENTRY = join(FIXTURE, "src", "main.ts");

/** The fixture as `sk dev` builds it with `SK_SHADER_BLOBS=blobs`; the blob files of `ext` it holds. */
function devBuild(blobs: string, ext: string) {
  const dist = join(WORK_DIR, "gpu-shader", `${blobs}-${process.pid}`);
  dirs.push(dist);
  const built = spawnSync("bun", ["--no-install", "build.ts", ENTRY, dist], {
    windowsHide: true,
    cwd: join(REPO, "packages", "cli"),
    env: { ...process.env, SK_SHADER_BLOBS: blobs },
    encoding: "utf8",
  });
  expect(built.status, `${built.stdout}${built.stderr}`).toBe(0);
  const files = readdirSync(join(dist, "shaders"), { recursive: true }).filter((f) => String(f).endsWith(ext));
  return { dist, files };
}

requires(vulkan)(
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

requires(DXIL ? native : "DXIL compiler unavailable")(
  "DXIL blobs on the renderer's D3D12 device give what the WGSL gives, and SK_GPU_PASSTHROUGH=0 runs the WGSL",
  async () => {
    const { dist } = devBuild("dxil", ".dxil");
    // A vertex blob per set of locations a fragment stage reads; reading them all is the all-outputs blob.
    const set = JSON.parse(readFileSync(join(dist, "shaders", "src", "shaders", "triangle.json"), "utf8")) as {
      blobs: Array<{
        entryPoint: string;
        pipeline: { fragmentInputs?: number[] | null };
        file: string;
        shaderModel?: string;
      }>;
    };
    const vertex = set.blobs
      .filter((b) => b.entryPoint === "vertexMain" && b.shaderModel === "6.0")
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

requires(METAL ? native : "metallib compiler unavailable")(
  "metallib blobs on Metal give what the WGSL gives, and SK_GPU_PASSTHROUGH=0 runs the WGSL",
  async () => {
    const { dist, files } = devBuild("metallib", ".metallib");
    expect(files.length).toBeGreaterThan(0);
    // One vertex blob, for the buffers the [SkVertex] parameters give, as the fixture passes them.
    const set = JSON.parse(readFileSync(join(dist, "shaders", "src", "shaders", "triangle.json"), "utf8")) as {
      blobs: Array<{ entryPoint: string; pipeline: { buffers?: unknown[]; points?: boolean } }>;
    };
    const vertex = set.blobs.filter((b) => b.entryPoint === "vertexMain").map((b) => b.pipeline);
    expect(vertex).toHaveLength(1);
    expect(vertex[0]?.buffers).toHaveLength(2);
    expect(vertex[0]?.points).toBe(false);

    const run = (env: Record<string, string>, label: string) =>
      checked({
        app: ENTRY,
        dist,
        window: [320, 240],
        label,
        env: { ...OWN, SK_GPU_PASSTHROUGH: "1", ...env },
      });
    const blobs = await run({}, "gpu-shader-metallib");
    const wgsl = await run({ SK_GPU_PASSTHROUGH: "0" }, "gpu-shader-metallib-wgsl");
    expect(blobs.got).toEqual(wgsl.got);
    expect(blobs.stats).toEqual(FROM_METALLIB);
    expect(wgsl.stats).toEqual(FROM_WGSL);
  },
  T,
);

interface PipelineCacheStats {
  supported: number;
  devices: number;
  loadedBytes: number;
  savedBytes: number;
  rejected: number;
}

/** The host's header before a cache file's data. */
const CACHE_FILE_HEADER = 36;
/** Longer than the host waits after the last pipeline before it saves. */
const SAVE_SETTLED_MS = 2_500;

/**
 * The fixture's results on a standalone Vulkan device keeping its data in `data`, and its pipeline cache.
 * `quit` closes the app the way a user does, right after; `settled` waits until the cache was written and
 * no write followed for a while, then kills the host; `kill` kills it at once. Returns after the host ended.
 */
async function cachedRun(data: string, label: string, end: "quit" | "settled" | "kill") {
  const app = await launch({
    app: ENTRY,
    window: [320, 240],
    label,
    env: { ...VULKAN, SK_DATA_DIR: data },
  });
  apps.push(app);
  const got = await check(app);
  const stats = async () =>
    ((await app.send("mem", {})) as { webgpuPipelineCache: PipelineCacheStats }).webgpuPipelineCache;
  let cache = await stats();
  if (end === "settled") {
    let since = Date.now();
    for (const until = Date.now() + 30_000; Date.now() < until;) {
      await Bun.sleep(100);
      const now = await stats();
      if (now.savedBytes !== cache.savedBytes) since = Date.now();
      cache = now;
      if (cache.savedBytes > 0 && Date.now() - since > SAVE_SETTLED_MS) break;
    }
  }
  if (end === "quit") {
    // The reply may never come: the host is gone by then.
    void app.eval("close(); 1").catch(() => {});
  } else {
    await app.close();
  }
  for (const until = Date.now() + 15_000; app.child.exitCode === null && app.child.signalCode === null;) {
    if (Date.now() > until) throw new Error(`${label}: the host did not end`);
    await Bun.sleep(25);
  }
  await app.close();
  return { got, cache };
}

requires(vulkan)(
  "a Vulkan device keeps its pipeline cache between launches, and a damaged cache is dropped and written again",
  async () => {
    const data = join(WORK_DIR, "gpu-shader", `pipeline-cache-${process.pid}`);
    rmSync(data, { recursive: true, force: true });
    mkdirSync(data, { recursive: true });
    dirs.push(data);
    const folder = join(data, "cache", "shaders", "pipelines");
    // One file per adapter; a write a kill cut short may leave a temporary file beside it.
    const caches = () => readdirSync(folder).filter((f) => f.endsWith(".bin"));
    const dataBytes = (file: string) => statSync(file).size - CACHE_FILE_HEADER;

    const cold = await cachedRun(data, "gpu-shader-cache-cold", "quit");
    if (cold.cache.supported === 0) {
      console.warn("[gpu-shader] this Vulkan device has no pipeline cache support; its checks are skipped");
      return;
    }
    expect(cold.cache.devices).toBeGreaterThan(0);
    expect(cold.cache.loadedBytes).toBe(0);
    const files = caches();
    expect(files).toHaveLength(1);
    const file = join(folder, files[0]!);
    const coldBytes = dataBytes(file);
    expect(coldBytes).toBeGreaterThan(0);

    const warm = await cachedRun(data, "gpu-shader-cache-warm", "kill");
    expect(warm.got).toEqual(cold.got);
    expect(warm.cache.loadedBytes).toBe(coldBytes);
    expect(warm.cache.rejected).toBe(0);

    const bytes = readFileSync(file);
    const middle = bytes.length >> 1;
    bytes[middle] = (bytes[middle] ?? 0) ^ 0xff;
    writeFileSync(file, bytes);
    const damaged = await cachedRun(data, "gpu-shader-cache-damaged", "settled");
    expect(damaged.got).toEqual(cold.got);
    expect(damaged.cache.rejected).toBeGreaterThan(0);
    expect(damaged.cache.loadedBytes).toBe(0);
    expect(damaged.cache.savedBytes).toBeGreaterThan(0);
    const rewritten = dataBytes(file);

    const healed = await cachedRun(data, "gpu-shader-cache-healed", "kill");
    expect(healed.got).toEqual(cold.got);
    expect(healed.cache.loadedBytes).toBe(rewritten);
    expect(caches()).toEqual(files);
  },
  4 * T,
);

requires(native)(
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

requires(
  EDITION === "desktop" ? (native ?? (process.platform === "darwin" ? null : vulkan)) : "requires a desktop package",
)(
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
      env: { ...OWN, SK_GPU_PASSTHROUGH: "1" },
    });
    const wgsl = await checked({
      ...packaged,
      label: "gpu-shader-packaged-wgsl",
      env: { ...OWN, SK_GPU_PASSTHROUGH: "0" },
    });
    expect(wgsl.got).toEqual(plain.got);
    expect(wgsl.stats).toEqual(FROM_WGSL);
    if (process.platform === "darwin") {
      // A macOS build packs metallib for Metal when this Mac has the Metal toolchain.
      expect(plain.stats).toEqual(METAL ? FROM_METALLIB : FROM_WGSL);
      return;
    }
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
  },
  20 * 60_000,
);
