// `sk create --template fluidsim`: the water scene bakes, loads and simulates on the GPU, and another
// material swaps its own scene in.

import { mkdirSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join, relative } from "node:path";
import { afterAll, describe, expect as bunExpect } from "bun:test";
import { create } from "../../cli/cli/create";
import { compileAppEffects, writeEffectFiles } from "../../cli/effects/compile";
import { resolveCompiler } from "../../cli/effects/redslangc";
import { appDataDir, expect, launch, REPO, type SkApp, WORK_DIR } from "../src/index";
import { requires, webgpu } from "./_capabilities";

// A cold bake compiles the bake worker's pipelines and meshes the scene before the first frame.
// On WARP the water bake alone has taken over two minutes.
const T = 420_000;
mkdirSync(WORK_DIR, { recursive: true });
const dir = join(WORK_DIR, `fluidsim-template-${process.pid}`);
rmSync(dir, { recursive: true, force: true });
const profile = `sk-test-${basename(dir)}`;
const compiler = (await resolveCompiler().catch(() => null))?.path ?? null;
const missing = compiler
  ? await webgpu({ highPerformance: true, features: ["float32-filterable"], timestamps: true })
  : "shader compiler unavailable";
const test = requires(missing);

let app: SkApp | null = null;
if (compiler !== null && !missing) {
  create(dir, { name: "fluidsim-template", template: "fluidsim", platforms: ["windows"] });
  const entry = relative(REPO, join(dir, "src/main.ts")).split("\\").join("/");
  const effectsDir = join(dir, "effects");
  writeEffectFiles(effectsDir, (await compileAppEffects(dir, compiler)).files);
  app = await launch({
    app: entry,
    window: [1440, 900],
    // Compiling the first frame on software Vulkan can block the command loop.
    timeout: 30_000,
    label: "fluidsim-template",
    env: { SK_EFFECTS_DIR: effectsDir, SK_APP_NAME: profile },
  });
}

/** The bake cache sits in the app's cache folder, which is outside its data folder on macOS and Linux. */
const cacheDir = (name: string): string =>
  process.platform === "darwin"
    ? join(homedir(), "Library", "Caches", name)
    : join(process.env.XDG_CACHE_HOME || join(homedir(), ".cache"), name);

afterAll(async () => {
  await app?.close();
  rmSync(dir, { recursive: true, force: true });
  const folders = process.platform === "win32" ? [appDataDir(profile)] : [appDataDir(profile), cacheDir(profile)];
  for (const folder of folders) {
    // Windows releases the files a host had open a moment after it exits.
    const deadline = Date.now() + 5_000;
    for (;;) {
      try {
        rmSync(folder, { recursive: true, force: true });
        break;
      } catch (error) {
        if (Date.now() >= deadline) throw error;
        await Bun.sleep(100);
      }
    }
  }
});

const attr = async (name: string): Promise<string> =>
  String(await app!.eval(`document.querySelector("#fluidsim")?.getAttribute("data-${name}")`));
const particles = async (): Promise<number> => Number(await attr("particles"));

async function until<V>(read: () => Promise<V>, done: (value: V) => boolean, ms: number): Promise<V> {
  let value = await read();
  for (const end = Date.now() + ms; !done(value) && Date.now() < end; value = await read()) await Bun.sleep(200);
  if (!done(value)) throw new Error(`fluidsim stayed at ${JSON.stringify(value)}\n${await app!.tailLogs()}`);
  return value;
}

describe("the fluidsim template", () => {
  test(
    "the water scene bakes, loads and puts its particles in the solver",
    async () => {
      await until(
        () =>
          app!.eval(`if (globalThis.fluidsim) fluidsim.view.renderScale = 0.5;
            document.querySelector("#fluidsim")?.getAttribute("data-ready")`),
        (ready) => ready === "true",
        300_000,
      );
      bunExpect(await attr("scene")).toBe("water");
      await until(particles, (n) => n > 0, 30_000);
      await expect(app!.locator('[role="alert"]')).toHaveCount(0);
    },
    T,
  );

  test(
    "Lava swaps in its own scene and seeds it",
    async () => {
      // Stop rendering water while the worker bakes lava, so the water emitter cannot satisfy the count check.
      await app!.eval("fluidsim.budget.frames = 0");
      const water = await particles();
      await app!.locator(".scenes .scene").nth(2).click();
      await until(
        () => app!.eval("fluidsim.renderer.lastLoad?.scene"),
        (scene) => scene === "lava",
        300_000,
      );
      bunExpect(await attr("scene")).toBe("lava");
      await app!.eval("fluidsim.budget.frames = Infinity");
      await until(particles, (n) => n > 0 && n !== water, 30_000);
      await app!.expectNoErrors();
    },
    T,
  );
});
