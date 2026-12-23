// A native renderer with a wgpu device of its own (crates/sk-app/examples/surface/gpu_setup.rs), under
// the D3D12 debug layer where Windows has it.
import { afterAll, describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { launch, readPng, REPO, SCREENSHOTS, TARGET, WINDOWS, type SkApp } from "../src/index";

type Adapter = { index: number; name: string; kind: string; luid: string };
type Setup = {
  adapters: Adapter[];
  active: Adapter | null;
  fallback: string | null;
  debugLayer: string;
  capture: string;
};

const T = 60_000;
const MISUSE = /\[ERROR (d3d12|wgpu_hal\S*)\] ID3D12Device\S*CreateCommittedResource/;

describe.skipIf(!WINDOWS || process.env.SK_GPU_SHARED === "0")("the GPU an embedder sets up", () => {
  const exe = join(REPO, "target", TARGET, "debug", "examples", "surface.exe");
  if (WINDOWS) {
    const build = spawnSync("cargo", ["build", "-p", "sk-app", "--target", TARGET, "--example", "surface"], {
      cwd: REPO,
      encoding: "utf8",
      timeout: 900_000,
      windowsHide: true,
    });
    if (build.status !== 0) throw new Error(`building the surface example failed:\n${build.stderr}`);
  }
  const apps: SkApp[] = [];
  afterAll(() => Promise.all(apps.map((app) => app.close())));

  const open = async (label: string, env: Record<string, string>) => {
    const app = await launch({
      app: "packages/test/fixtures/surface/src/main.ts",
      exe,
      window: [720, 540],
      label,
      env,
    });
    apps.push(app);
    return app;
  };

  const call = async (app: SkApp, name: string, ...args: unknown[]): Promise<unknown> => {
    await app.eval(
      `globalThis.__gs = undefined; globalThis.hostCall(${JSON.stringify(name)}, ...${JSON.stringify(args)}).then(` +
        `v => { globalThis.__gs = JSON.stringify({ ok: v }); }, e => { globalThis.__gs = JSON.stringify({ err: String(e && e.message) }); }); 0`,
    );
    const raw = await until(
      async () => String(await app.eval("globalThis.__gs ?? ''")),
      (v) => v !== "",
    );
    const settled = JSON.parse(raw) as { ok?: unknown; err?: string };
    if (settled.err !== undefined) throw new Error(`${name}: ${settled.err}`);
    return settled.ok;
  };

  async function until<V>(read: () => Promise<V>, ok: (v: V) => boolean, ms = 20_000): Promise<V> {
    const deadline = Date.now() + ms;
    let v = await read();
    while (!ok(v) && Date.now() < deadline) {
      await Bun.sleep(50);
      v = await read();
    }
    return v;
  }

  const setup = async (app: SkApp) => (await call(app, "gpuSetup")) as Setup;

  test(
    "a renderer's own device presents beside a WebGPU client, and a misuse reaches the log",
    async () => {
      const app = await open("gpu-own", { SURFACE_GPU_DEBUG: "layer", SK_LOG: "error" });
      await call(app, "present", "fill", "wgpu-own", [0, 128, 255, 255], 16, 16);
      const shown = await until(
        async () => (await call(app, "stats", "fill")) as { shown: number },
        (s) => s.shown >= 1,
      );
      expect(shown.shown).toBe(1);
      if (SCREENSHOTS) {
        const box = (await app.query("#fill")).nodes[0]!.bounds!;
        const scale = Number(await app.eval("devicePixelRatio"));
        const shot = readPng(await app.screenshot());
        const at = shot.at(Math.floor((box.x + box.w * 0.75) * scale), Math.floor((box.y + box.h * 0.75) * scale));
        [255, 128, 0].forEach((want, i) => expect(Math.abs(at[i]! - want)).toBeLessThanOrEqual(3));
      }

      await app.eval(`(async () => {
        const device = await (await navigator.gpu.requestAdapter()).requestDevice();
        globalThis.__limit = device.limits.maxStorageBuffersPerShaderStage;
      })(); 0`);
      expect(
        Number(
          await until(
            () => app.eval("globalThis.__limit ?? 0"),
            (v) => Number(v) > 0,
          ),
        ),
      ).toBe(8);

      const { adapter, limits } = (await call(app, "gpuImpossible")) as { adapter: string; limits: string[] };
      expect(adapter).toBe((await setup(app)).active!.name);
      expect(limits.sort()).toEqual(["max_bind_groups", "max_texture_dimension_2d"]);

      const { debugLayer } = await setup(app);
      if (debugLayer !== "on") return console.log(`no debug layer here: ${debugLayer}`);
      await call(app, "gpuMisuse");
      const log = await until(
        async () => readFileSync(app.hostLog, "utf8"),
        (text) => MISUSE.test(text),
        5_000,
      );
      expect(log).toMatch(MISUSE);
    },
    T,
  );

  test(
    "the program picks the adapter, and one that is not there falls back",
    async () => {
      const lost = await open("gpu-fallback", { SURFACE_GPU: "7" });
      const automatic = await setup(lost);
      expect(automatic.fallback).toBeTruthy();
      expect(automatic.active).toBeTruthy();
      const other = automatic.adapters.find((a) => a.luid !== automatic.active!.luid && a.kind !== "Software");
      if (!other) return console.log("one GPU here: picking another is not tested");
      const app = await open("gpu-picked", { SURFACE_GPU: other.luid });
      const picked = await setup(app);
      expect(picked.active!.luid).toBe(other.luid);
      expect(picked.fallback).toBeNull();

      const present = () => call(app, "present", "fill", "wgpu-own", [0, 128, 255, 255], 16, 16);
      await present();
      await call(app, "removeDevice", "fill");
      const back = await until(
        () => present().catch(() => null),
        (done) => done !== null,
      );
      expect(back).toBe(true);
      expect((await setup(app)).active!.name).toBe(other.name);
    },
    T,
  );
});
